//! 实例：列表、设置、内容、侧栏固定、新建（按实例名安装）、补全、删除、改名、移到其他游戏目录、打开文件夹、
//! 存档备份与恢复，以及新建页要的版本清单、加载器版本与所需 Java。
//!
//! 会改动实例目录的操作（新建、整合包导入、补全、改名、删除、移动，启动与运行中的游戏，装、删、启停、
//! 更新、回滚 Mod 与装资源，以及备份、恢复、导出存档与删除存档备份）经 [`InstanceLocks`] 互斥，冲突时报 `instance_busy`
//! 并在 detail 里带上正在做的事。Mod 与资源的改动彼此之间、与启动和运行中的游戏、与存档备份之间可以并行
//! （运行中改不了的文件由门面的占用探测把关），与其余操作互斥。启动到游戏退出、补全、导入整合包与移动期间，实例继承链上的
//! 基底版本（客户端 jar 与 natives 所在的原版，导入时还有它要写的加载器版本）以 inherited 一并占住，启动、删除、
//! 改名、移动、补全基底报 `instance_busy` 并带上正在用它的实例；基底自己开着游戏时，这几件事反过来被基底挡住。
//! 移动只读基底，基底的游戏已经跑起来时照样能移它上面的实例。

use std::collections::{HashMap, HashSet};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use petalfall_core::folders::{same_path, validate_game_dir};
use petalfall_core::instance_install::{
    LoaderRefusal, RepairRefusal, SpecSource, UnknownLoader, UnrepairableKind,
};
use petalfall_core::{
    is_safe_instance_id, BackupKind, BrokenReason, CoreError, CoverBackground, CoverImageSlot,
    DeletionPreview, Disposer, EnvVar, EventSink, FailureReason, FileFault, ForgeFit, GameSessions,
    IncompleteKind, IncompleteMarker, IncompleteOutcome, InstallSpec, InstanceContent,
    InstanceError, InstanceInstallOutcome, InstanceRequest, InstanceSummary, InstanceVersion,
    IsolationOverride, JavaSelection, LaunchHooks, LevelInfo, LevelSummary, LoaderChoice,
    LoaderKind, ManifestOverview, MarkerError, MarkerSettlement, MoveFollowUp, MoveFollowUpReason,
    MoveOutcome, MovePreview, MoveRecovery, MoveRequest, PackEntry, Petalfall, Platform,
    PlaySummary, Readable, RecoverableWorlds, RecycleBin, RepairOutcome, Resolution, TemplateInfo,
    TemplateOutcome, TemplateSkip, TextureService, VersionSettings, WorldBackup, WorldBackupList,
    WorldEntry, WorldScope,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::commands::launch::RunningGame;
use crate::commands::tasks::ensure_game_dir;
use crate::commands::CommandError;
use crate::events::CoreEventForwarder;
use crate::facade::Facade;
use crate::tasks::{TaskHandle, TaskRegistry};

// 本领域的 instance_busy、instance_has_dependents、open_failed 与通用码一起登记在 error::code。
use crate::commands::error::{code, move_blocker_json};

// ---------------------------------------------------------------- 实例互斥

/// 实例上正在进行的事。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InstanceActivity {
    Installing,
    Repairing,
    Renaming,
    Deleting,
    // 由启动命令持有：launch_game 先占为 Launching，进程起来后转 Running，退出时释放。
    Launching,
    Running,
    /// 装、删、启停、更新、回滚 Mod，往实例里装资源包、光影、数据包，查更新时回写卷宗，写实例设置，
    /// 删除存档备份，或为打开文件夹建出工作目录下的子目录。
    Modifying,
    /// 别的实例正以它为基底（在那个实例的 `inheritsFrom` 链上）：那个实例启动到游戏退出、补全、导入整合包
    /// 期间都要读写这里的客户端 jar 与 natives，移到其他游戏目录期间要读这里的版本 JSON 与客户端 jar，补到
    /// 目标里（只读，见 [`Hold::reads_only`]）。导入还以同样的名义占住要写的加载器版本：不在继承链上，但实例 JSON
    /// 抄自它。只经 [`ScopedLocks::acquire_with_bases`] 与 [`ScopedLocks::acquire_with_chain`] 占，占用里记着是哪个
    /// 实例在用。
    Inherited,
    /// 处理存档：备份、恢复、导出、导入、复制、改名存档或把存档移到回收站，以及改实例的隔离设置（工作目录换位置时
    /// 要把存档复制过去），都经 [`occupy_saves`] 占。游戏退出后的自动备份由启动命令把「运行」转成它，备份完才释放，
    /// 基底在转的时候就放开（[`ChainGuard::into_backup`]）。
    BackingUp,
    /// 移到其他游戏目录：整个实例目录连同它的存档备份挪走。继承链上的基底以 inherited 一并占住，只读：要读它们的
    /// 版本 JSON 与客户端 jar 补到目标里。
    Moving,
    /// 复制：整份读实例目录。只与另一份复制、被当作基底并行（基底占用只在启动、补全、导入时写 natives 与客户端 jar；
    /// natives 不随复制，客户端 jar 写到一半时副本启动会照常核对并补下）。
    Cloning,
    /// 升级游戏版本或回滚升级：重写版本 JSON、客户端 jar 与 Mod，与一切互斥。
    Upgrading,
}

impl InstanceActivity {
    fn label(self) -> &'static str {
        match self {
            InstanceActivity::Installing => "安装",
            InstanceActivity::Repairing => "补全文件",
            InstanceActivity::Renaming => "重命名",
            InstanceActivity::Deleting => "删除",
            InstanceActivity::Launching => "启动",
            InstanceActivity::Running => "运行",
            InstanceActivity::Modifying => "改动 Mod、资源或设置",
            InstanceActivity::Inherited => "被其他实例使用",
            InstanceActivity::BackingUp => "处理存档",
            InstanceActivity::Moving => "移动到其他游戏目录",
            InstanceActivity::Cloning => "复制",
            InstanceActivity::Upgrading => "升级游戏版本",
        }
    }

    /// 两件事能否同时在一个实例上进行。
    ///
    /// Mod、资源与设置的改动只往实例目录里加删、改写文件，彼此不冲突；游戏运行中仍允许改动，
    /// 被游戏占着的文件由门面在动手前探测并拒绝。改名、删除、移动、新建、补全会挪走或重写整个目录，
    /// 与任何事都互斥，否则改动会按旧路径把目录重新建出来。被别的实例当作基底时，基底照样能改动、备份，
    /// 几个实例也可以同时以它为基底；挪走或重写它的目录则会让那些实例丢掉客户端 jar 与 natives。基底自己的
    /// 启动与运行也与基底占用互斥：游戏映射着 natives，补全或导入要重写它们时会写到一半报 IO 错误，提前报
    /// `instance_busy` 比让任务半路失败好。基底与以它为基底的实例同开由这张表本身挡住（Inherited 与
    /// Launching、Running 不兼容），与会话表同时放几局无关。移动只读基底的版本 JSON 与客户端 jar，基底的游戏
    /// 已经跑起来时与它并行，这张表之外另行放行（[`Hold::admits`]）。
    ///
    /// 备份与恢复只碰 saves 下的一个存档与游戏目录里的备份区，和 Mod 改动、基底占用都不相交；游戏开着时
    /// 存档随时在写，打包出来的是半截，恢复则会被游戏下次保存覆盖，所以与启动、运行互斥。它的兼容集合比
    /// 「运行」宽，游戏退出后可以原地从「运行」转成它。数据包写进存档目录，是改动里的例外，由
    /// [`InstanceLocks::write_saves`] 另记一笔，两边互相看。
    ///
    /// 复制只读实例目录，几份复制可以同时读同一个实例；被当作基底时别的实例只写 natives 与客户端 jar，natives 不随
    /// 复制，客户端 jar 复制到半截时副本启动会照常核对并补下，所以也并行。其余的事会在复制途中改动要复制的文件，
    /// 与它互斥。升级游戏版本与回滚升级重写版本 JSON、客户端 jar 与 Mod，与一切互斥。
    fn compatible_with(self, other: Self) -> bool {
        use InstanceActivity::{BackingUp, Cloning, Inherited, Launching, Modifying, Running};
        matches!(
            (self, other),
            (
                Modifying,
                Modifying | Launching | Running | BackingUp | Inherited
            ) | (Launching | Running | BackingUp, Modifying)
                | (Inherited, Modifying | BackingUp | Inherited)
                | (BackingUp, Inherited)
                | (Cloning, Cloning | Inherited)
                | (Inherited, Cloning)
        )
    }

    /// 同一实例上有几件事并行时，对外报哪一件：实例自己的事最要紧，界面关心的是启动、运行与备份；
    /// 它的 Mod 改动其次；被别的实例当作基底排在最后。
    fn report_rank(self) -> u8 {
        match self {
            InstanceActivity::Modifying => 1,
            InstanceActivity::Inherited => 2,
            InstanceActivity::Installing
            | InstanceActivity::Repairing
            | InstanceActivity::Renaming
            | InstanceActivity::Deleting
            | InstanceActivity::Launching
            | InstanceActivity::Running
            | InstanceActivity::BackingUp
            | InstanceActivity::Moving
            | InstanceActivity::Cloning
            | InstanceActivity::Upgrading => 0,
        }
    }
}

/// 一份占用落在哪个游戏目录。实例的位置由名字决定（`<游戏目录>/versions/<id>`），同名实例在其他游戏目录里是另一个
/// 实例：接回的游戏、切换游戏目录之前开工的任务占着原目录里的那个，不该挡住当前目录里的同名实例。
#[derive(Debug, Clone)]
enum Scope {
    /// 这个游戏目录里的实例。目录经 [`same_path`] 比较：Windows 上不分大小写，`\` 与 `/` 混用、末尾的分隔符都算同一个。
    Dir(PathBuf),
    /// 调用方没说是哪个游戏目录（经 [`InstanceLocks`] 自己的方法占、查）：保守地与每个游戏目录里的同名实例都相交，
    /// 与按 id 一个键时一样。
    Any,
}

impl Scope {
    fn overlaps(&self, other: &Scope) -> bool {
        match (self, other) {
            (Scope::Dir(a), Scope::Dir(b)) => same_path(a, b),
            (Scope::Any, _) | (_, Scope::Any) => true,
        }
    }
}

/// 一份占用。`id` 是占用时的原样 id：按活动找实例时要拿它去解析工作目录、写进 `instance_busy` 的 detail，不能用
/// 小写键代替。`used_by` 只在 [`InstanceActivity::Inherited`] 时有：正以这个实例为基底的那个实例。
struct Hold {
    token: u64,
    id: String,
    scope: Scope,
    activity: InstanceActivity,
    used_by: Option<String>,
    /// 用它当基底的那个实例只读这里的文件（移到其他游戏目录）；只在 [`InstanceActivity::Inherited`] 时可能为真。
    reads_only: bool,
}

impl Hold {
    /// 这份占用容不容得下再来一份做 `activity` 的（`reads_only` 同 [`Hold::reads_only`]）。
    ///
    /// 先看两件事本身（[`InstanceActivity::compatible_with`]）。移动只读基底的版本 JSON 与客户端 jar，基底自己的游戏
    /// 已经跑起来时不再写这两样，这一对另外放行；基底在启动时仍互斥：启动会补下缺了或对不上的客户端 jar。「运行」
    /// 只由「启动」原地转来，转的时候不会多出冲突。
    fn admits(&self, activity: InstanceActivity, reads_only: bool) -> bool {
        use InstanceActivity::Running;
        activity.compatible_with(self.activity)
            || (reads_only && self.activity == Running)
            || (self.reads_only && activity == Running)
    }
}

/// 一份「存档正被读走或写入」的记录：号、原样 id 与落在哪个游戏目录。
struct SavesMark {
    token: u64,
    id: String,
    scope: Scope,
}

/// 一次「清理游戏目录里不再使用的文件」占着的游戏目录：号与落在哪个游戏目录。
struct Sweep {
    token: u64,
    scope: Scope,
}

/// 清理不再使用的库文件与资源文件期间，同一游戏目录里还能做的事：只碰实例目录与存档的改动与备份，不写共用的库
/// 文件与资源文件，也不改 `versions/` 下有哪些版本、版本 JSON 写着什么。其余的事要么下载、解压、读这些文件
/// （安装、补全、启动、运行、升级、移动），要么挪动或重写版本目录（改名、删除、复制），清理途中会让「哪些文件有
/// 版本在用」变得不准。
fn sweep_admits(activity: InstanceActivity) -> bool {
    matches!(
        activity,
        InstanceActivity::Modifying | InstanceActivity::BackingUp
    )
}

/// 全部占用，按不分大小写的 id 归在一起，每份各记着落在哪个游戏目录。`next` 给每次占用发一个号，守卫凭号释放
/// 自己那一份。
#[derive(Default)]
struct LockTable {
    next: u64,
    held: HashMap<String, Vec<Hold>>,
    /// 正在清理不再使用的文件的游戏目录（[`ScopedLocks::sweep`]）。
    sweeps: Vec<Sweep>,
    /// 存档正被整份读走的实例（导出整合包勾了存档）。与占用分开记：导出对外仍是「改动中」，与备份兼容，只有要替换
    /// 存档的恢复需要看它。
    saves_readers: HashMap<String, Vec<SavesMark>>,
    /// 正往存档目录里写东西的实例（装数据包），记法同上。对外同样是「改动中」，备份、恢复与带存档的导出看它。
    saves_writers: HashMap<String, Vec<SavesMark>>,
}

/// 存档正被做什么。
#[derive(Clone, Copy)]
enum SavesUse {
    Read,
    Write,
}

impl LockTable {
    fn saves_marks(&mut self, kind: SavesUse) -> &mut HashMap<String, Vec<SavesMark>> {
        match kind {
            SavesUse::Read => &mut self.saves_readers,
            SavesUse::Write => &mut self.saves_writers,
        }
    }
}

/// 实例级互斥表（managed state）。只有落在同一个游戏目录里（见 [`Scope`]）、id 不分大小写相同的占用才相交：
/// Windows 上 `ABC` 与 `abc` 是同一个目录。
///
/// 按游戏目录占用、查询经 [`InstanceLocks::in_dir`]。这里直接给的同名方法不带目录，与每个游戏目录里的同名实例都
/// 相交，留给还没交出游戏目录的调用方。
#[derive(Default, Clone)]
pub struct InstanceLocks {
    table: Arc<Mutex<LockTable>>,
}

fn lock_table(table: &Mutex<LockTable>) -> std::sync::MutexGuard<'_, LockTable> {
    // 临界区里只有 HashMap 与 Vec 的增删查，真中毒说明程序已处于未知状态，直接崩。
    table.lock().expect("实例互斥表的锁已中毒")
}

impl InstanceLocks {
    /// 游戏目录 `game_dir` 里的实例：经它占的只挡同一目录里的同名实例，经它查的只看同一目录里的占用（以及没说
    /// 目录的那些）。
    pub fn in_dir(&self, game_dir: &Path) -> ScopedLocks<'_> {
        ScopedLocks {
            locks: self,
            scope: Scope::Dir(game_dir.to_path_buf()),
        }
    }

    fn unscoped(&self) -> ScopedLocks<'_> {
        ScopedLocks {
            locks: self,
            scope: Scope::Any,
        }
    }

    /// 同 [`ScopedLocks::acquire`]，不说是哪个游戏目录。
    pub fn acquire(
        &self,
        id: &str,
        activity: InstanceActivity,
    ) -> Result<InstanceGuard, CommandError> {
        self.unscoped().acquire(id, activity)
    }

    /// 同 [`ScopedLocks::acquire_with_bases`]，不说是哪个游戏目录。
    pub fn acquire_with_bases(
        &self,
        id: &str,
        activity: InstanceActivity,
        bases: &[String],
    ) -> Result<ChainGuard, CommandError> {
        self.unscoped().acquire_with_bases(id, activity, bases)
    }

    /// 同 [`ScopedLocks::acquire_with_chain`]，不说是哪个游戏目录；读链的调用方都已交出游戏目录，只有用例还用它。
    #[cfg(test)]
    pub async fn acquire_with_chain(
        &self,
        id: &str,
        activity: InstanceActivity,
        chain: impl std::future::Future<Output = Result<Vec<String>, CommandError>>,
    ) -> Result<ChainGuard, CommandError> {
        self.unscoped()
            .acquire_with_chain(id, activity, chain)
            .await
    }

    /// 同 [`ScopedLocks::read_saves`]，不说是哪个游戏目录。
    pub fn read_saves(&self, id: &str) -> SavesGuard {
        self.unscoped().read_saves(id)
    }

    /// 同 [`ScopedLocks::write_saves`]，不说是哪个游戏目录。
    pub fn write_saves(&self, id: &str) -> SavesGuard {
        self.unscoped().write_saves(id)
    }

    /// 实例此刻在做的事，同 [`ScopedLocks::occupancy`] 的前一半，不分游戏目录；只有用例单看它。
    #[cfg(test)]
    pub fn activity(&self, id: &str) -> Option<InstanceActivity> {
        self.occupancy(id).0
    }

    /// 同 [`ScopedLocks::occupancy`]，不分游戏目录。
    #[cfg(test)]
    pub fn occupancy(&self, id: &str) -> (Option<InstanceActivity>, Option<String>) {
        self.unscoped().occupancy(id)
    }

    /// 同 [`ScopedLocks::reading_saves`]，不分游戏目录。
    #[cfg(test)]
    pub fn reading_saves(&self) -> Vec<String> {
        self.unscoped().reading_saves()
    }

    /// 同 [`ScopedLocks::writing_saves`]，不分游戏目录。
    #[cfg(test)]
    pub fn writing_saves(&self) -> Vec<String> {
        self.unscoped().writing_saves()
    }

    /// 同 [`ScopedLocks::holding`]，不分游戏目录。
    #[cfg(test)]
    pub fn holding(&self, activity: InstanceActivity) -> Vec<String> {
        self.unscoped().holding(activity)
    }
}

/// [`InstanceLocks`] 落在一个游戏目录上（[`InstanceLocks::in_dir`]），或不分目录。
pub struct ScopedLocks<'a> {
    locks: &'a InstanceLocks,
    scope: Scope,
}

impl ScopedLocks<'_> {
    /// 占住实例 `id` 做 `activity`；已有与它不兼容的事在做时报 `instance_busy`。返回的守卫被丢弃即释放。
    ///
    /// 守卫自带表的引用、不借用 `self`，可以存进别的状态里跨命令持有（运行中的游戏会话）。
    pub fn acquire(
        &self,
        id: &str,
        activity: InstanceActivity,
    ) -> Result<InstanceGuard, CommandError> {
        assert_ne!(
            activity,
            InstanceActivity::Inherited,
            "基底占用要记下使用者，只经 acquire_with_bases 或 acquire_with_chain 占"
        );
        self.hold(id, activity, None, false)
    }

    /// 占住实例 `id` 做 `activity`，同时以它的名义占住继承链上的基底版本 `bases`
    /// （[`petalfall_core::Petalfall::inheritance_chain`] 的结果，或导入要写的自然版本目录）。基底与实例在同一个
    /// 游戏目录里。
    ///
    /// 先占实例自己，再依次占基底；任一处冲突都报 `instance_busy`（基底被占时 detail 里的 id 是那个基底），
    /// 已占到的随返回的错误一起放开。基底里与 `id` 同名（链成环）或彼此重复（不分大小写）的只占一次。
    pub fn acquire_with_bases(
        &self,
        id: &str,
        activity: InstanceActivity,
        bases: &[String],
    ) -> Result<ChainGuard, CommandError> {
        let own = self.acquire(id, activity)?;
        self.hold_bases(own, id, activity, bases)
    }

    /// 同 [`ScopedLocks::acquire_with_bases`]，基底要读盘才知道（`chain` 读实例的继承链）：占住实例自己之后
    /// 才去读。实例正被安装、补全、改名、删除或移走时它的版本 JSON 可能正被替换或挪走，先读的话报出来的会是读文件
    /// 的错误而不是 `instance_busy`；占住之后链也不会再被别的命令改掉。读链失败时实例自己的占用随错误放开。
    pub async fn acquire_with_chain(
        &self,
        id: &str,
        activity: InstanceActivity,
        chain: impl std::future::Future<Output = Result<Vec<String>, CommandError>>,
    ) -> Result<ChainGuard, CommandError> {
        let own = self.acquire(id, activity)?;
        let bases = chain.await?;
        self.hold_bases(own, id, activity, &bases)
    }

    fn hold_bases(
        &self,
        own: InstanceGuard,
        id: &str,
        activity: InstanceActivity,
        bases: &[String],
    ) -> Result<ChainGuard, CommandError> {
        let mut keys = HashSet::from([lock_key(id)]);
        let mut held = Vec::with_capacity(bases.len());
        // 移动只把基底的版本 JSON 与客户端 jar 复制到目标，不写它们；启动、补全、导入都要写。
        let reads_only = activity == InstanceActivity::Moving;
        for base in bases {
            if keys.insert(lock_key(base)) {
                held.push(self.hold(base, InstanceActivity::Inherited, Some(id), reads_only)?);
            }
        }
        if !held.is_empty() {
            tracing::debug!(id, ?activity, ?bases, "占用实例连同它的基底版本");
        }
        Ok(ChainGuard { own, _bases: held })
    }

    fn hold(
        &self,
        id: &str,
        activity: InstanceActivity,
        used_by: Option<&str>,
        reads_only: bool,
    ) -> Result<InstanceGuard, CommandError> {
        let key = lock_key(id);
        let mut table = lock_table(&self.locks.table);
        if !sweep_admits(activity)
            && table
                .sweeps
                .iter()
                .any(|sweep| sweep.scope.overlaps(&self.scope))
        {
            return Err(cleaning());
        }
        if let Some(conflict) = table
            .held
            .get(&key)
            .and_then(|holds| self.conflict(holds, activity, reads_only))
        {
            return Err(busy_by(id, conflict));
        }
        let token = table.next;
        table.next += 1;
        table.held.entry(key.clone()).or_default().push(Hold {
            token,
            id: id.to_owned(),
            scope: self.scope.clone(),
            activity,
            used_by: used_by.map(str::to_owned),
            reads_only,
        });
        tracing::debug!(id, ?activity, used_by, reads_only, scope = ?self.scope, "占用实例");
        Ok(InstanceGuard {
            table: self.locks.table.clone(),
            key,
            token,
        })
    }

    /// `holds`（同一个键下的全部占用）里落在这个目录、容不下再来一份 `activity` 的那一份。有几处时报列表里也报的
    /// 那一件（实例自己的事、modifying、inherited 依次），不随哪份占用先到而变，否则基底自己在运行时，被拒的删除会
    /// 说成「正在被别的实例使用」，与界面上的状态对不上。
    fn conflict<'h>(
        &self,
        holds: &'h [Hold],
        activity: InstanceActivity,
        reads_only: bool,
    ) -> Option<&'h Hold> {
        holds
            .iter()
            .filter(|h| h.scope.overlaps(&self.scope) && !h.admits(activity, reads_only))
            .min_by_key(|h| h.activity.report_rank())
    }

    /// `bases` 里第一个此刻容不下要写的基底占用的基底，连同挡路的那件事：补全与重新安装加载器沿继承链依次占基底时，
    /// 就停在它上面报 `instance_busy`，报的也是这一份。实例列表用它让界面提前禁用入口。移动只读基底，报的是 running
    /// 时不挡移动：基底的游戏在跑，它往上的基底都被这一局占着，只容得下改动、备份与别的基底占用，也都不挡。
    pub fn blocking_base(&self, bases: &[String]) -> Option<BaseBusyDto> {
        let table = lock_table(&self.locks.table);
        bases.iter().find_map(|base| {
            let conflict = self.conflict(
                table.held.get(&lock_key(base))?,
                InstanceActivity::Inherited,
                false,
            )?;
            Some(BaseBusyDto {
                id: base.clone(),
                activity: conflict.activity,
            })
        })
    }

    /// 实例此刻在做的事（有几件并行时报最值得界面知道的那一件）与正以它为基底的实例（有几个时报最早占到的
    /// 那个，与 instance_busy 报的是同一个；没被当作基底时为 `None`），在同一次查表里取出。实例列表与删除预览
    /// 用它：分两次查的话，两次之间别的命令占上或放开基底，就会报出「inherited 却没有 used_by」这类对不上的一对。
    pub fn occupancy(&self, id: &str) -> (Option<InstanceActivity>, Option<String>) {
        let table = lock_table(&self.locks.table);
        let Some(holds) = table.held.get(&lock_key(id)) else {
            return (None, None);
        };
        let here = || holds.iter().filter(|h| h.scope.overlaps(&self.scope));
        let activity = here()
            .map(|h| h.activity)
            .min_by_key(|activity| activity.report_rank());
        (activity, here().find_map(|h| h.used_by.clone()))
    }

    /// 记下实例 `id` 的存档正被整份读走（导出整合包勾了存档）；返回的守卫被丢弃即撤销。恢复存档开始前经
    /// `ensure_saves_not_read` 看这份记录。
    ///
    /// 导出先记下、再查有没有备份或恢复在做；恢复先占 BackingUp、再看这份记录。两边都是先写自己的、再读对方的，
    /// 同一时刻发起时至少有一方会看到另一方，不会两边都放行。
    pub fn read_saves(&self, id: &str) -> SavesGuard {
        self.mark_saves(id, SavesUse::Read)
    }

    /// 记下实例 `id` 正往存档目录里写东西（装数据包）；返回的守卫被丢弃即撤销。备份、恢复与带存档的导出开始前
    /// 看这份记录，写法同 [`read_saves`](Self::read_saves)：先写自己的、再读对方的。
    pub fn write_saves(&self, id: &str) -> SavesGuard {
        self.mark_saves(id, SavesUse::Write)
    }

    fn mark_saves(&self, id: &str, kind: SavesUse) -> SavesGuard {
        let key = lock_key(id);
        let mut table = lock_table(&self.locks.table);
        let token = table.next;
        table.next += 1;
        table
            .saves_marks(kind)
            .entry(key.clone())
            .or_default()
            .push(SavesMark {
                token,
                id: id.to_owned(),
                scope: self.scope.clone(),
            });
        SavesGuard {
            table: self.locks.table.clone(),
            key,
            token,
            kind,
        }
    }

    /// 此刻存档正被整份读走的实例（原样的 id，每个实例一次）。
    pub fn reading_saves(&self) -> Vec<String> {
        self.marked_saves(SavesUse::Read)
    }

    /// 此刻正往存档目录里写东西的实例（原样的 id，每个实例一次）。
    pub fn writing_saves(&self) -> Vec<String> {
        self.marked_saves(SavesUse::Write)
    }

    fn marked_saves(&self, kind: SavesUse) -> Vec<String> {
        lock_table(&self.locks.table)
            .saves_marks(kind)
            .values()
            .filter_map(|marks| {
                marks
                    .iter()
                    .find(|mark| mark.scope.overlaps(&self.scope))
                    .map(|mark| mark.id.clone())
            })
            .collect()
    }

    /// 占住整个游戏目录去清理不再使用的库文件与资源文件；返回的守卫被丢弃即放开。这个目录里有容不下清理的事在做
    /// （见 [`sweep_admits`]）时报 `instance_busy`，挑哪一份同 [`ScopedLocks::conflict`]；已有一次清理在做时报
    /// `game_dir_cleaning`。占住期间同一目录里新来的这类占用都报 `game_dir_cleaning`。
    pub fn sweep(&self) -> Result<SweepGuard, CommandError> {
        let mut table = lock_table(&self.locks.table);
        if let Some(conflict) = table
            .held
            .values()
            .flatten()
            .filter(|h| h.scope.overlaps(&self.scope) && !sweep_admits(h.activity))
            .min_by_key(|h| h.activity.report_rank())
        {
            return Err(busy_by(&conflict.id, conflict));
        }
        if table
            .sweeps
            .iter()
            .any(|sweep| sweep.scope.overlaps(&self.scope))
        {
            return Err(cleaning());
        }
        let token = table.next;
        table.next += 1;
        table.sweeps.push(Sweep {
            token,
            scope: self.scope.clone(),
        });
        tracing::debug!(scope = ?self.scope, "占用游戏目录，清理不再使用的文件");
        Ok(SweepGuard {
            table: self.locks.table.clone(),
            token,
        })
    }

    /// 此刻占着 `activity` 的实例（原样的 id，每个实例一次）。
    pub fn holding(&self, activity: InstanceActivity) -> Vec<String> {
        lock_table(&self.locks.table)
            .held
            .values()
            .filter_map(|holds| {
                holds
                    .iter()
                    .find(|h| h.activity == activity && h.scope.overlaps(&self.scope))
                    .map(|h| h.id.clone())
            })
            .collect()
    }
}

/// 一次实例占用；丢弃即释放。
pub struct InstanceGuard {
    table: Arc<Mutex<LockTable>>,
    key: String,
    token: u64,
}

impl InstanceGuard {
    /// 改记正在做的事（启动成功后由「启动」转为「运行」，游戏退出后由「运行」转为「备份」）。只用于
    /// 转向兼容集合不比原来窄的事，这时不会新出冲突，所以不重新检查。
    pub fn set_activity(&self, activity: InstanceActivity) {
        let mut table = lock_table(&self.table);
        let hold = table
            .held
            .get_mut(&self.key)
            .and_then(|holds| holds.iter_mut().find(|h| h.token == self.token))
            .expect("守卫存活期间它的占用一定还在表里");
        hold.activity = activity;
    }
}

/// 一份「存档正被读走或写入」的记录；丢弃即撤销。
pub struct SavesGuard {
    table: Arc<Mutex<LockTable>>,
    key: String,
    token: u64,
    kind: SavesUse,
}

impl Drop for SavesGuard {
    fn drop(&mut self) {
        let mut table = lock_table(&self.table);
        let all = table.saves_marks(self.kind);
        if let Some(marks) = all.get_mut(&self.key) {
            marks.retain(|mark| mark.token != self.token);
            if marks.is_empty() {
                all.remove(&self.key);
            }
        }
    }
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        let mut table = lock_table(&self.table);
        if let Some(holds) = table.held.get_mut(&self.key) {
            holds.retain(|h| h.token != self.token);
            if holds.is_empty() {
                table.held.remove(&self.key);
            }
        }
    }
}

/// 一次清理对游戏目录的占用；丢弃即放开。
pub struct SweepGuard {
    table: Arc<Mutex<LockTable>>,
    token: u64,
}

impl Drop for SweepGuard {
    fn drop(&mut self) {
        lock_table(&self.table)
            .sweeps
            .retain(|sweep| sweep.token != self.token);
    }
}

/// 一个实例连同它继承链上基底版本的占用：任务期间一起持有，丢弃即一起释放。
pub struct ChainGuard {
    own: InstanceGuard,
    _bases: Vec<InstanceGuard>,
}

impl ChainGuard {
    /// 改记实例自己正在做的事，基底的占用不变；约束同 [`InstanceGuard::set_activity`]。
    pub fn set_activity(&self, activity: InstanceActivity) {
        self.own.set_activity(activity);
    }

    /// 游戏退出、转去自动备份：实例自己原地转成「备份」，基底当即放开。自动备份只读实例自己的版本 JSON、设置与
    /// 存档，不碰基底的目录；基底留到备份做完的话，这段时间里基底启动不了。
    pub fn into_backup(self) -> InstanceGuard {
        self.own.set_activity(InstanceActivity::BackingUp);
        self.own
    }
}

/// 占用表里归在一起的键：不分大小写的 id。游戏目录不进键，记在每份占用里，比较时经 [`Scope::overlaps`]。
pub(crate) fn lock_key(id: &str) -> String {
    id.to_lowercase()
}

/// 被一份占用挡住：被别的实例当作基底时说清是谁在用，detail 带上 `used_by`；其余同 [`busy`]。
fn busy_by(id: &str, conflict: &Hold) -> CommandError {
    match &conflict.used_by {
        Some(user) => CommandError::new(
            code::INSTANCE_BUSY,
            format!("实例 {id} 正在被实例 {user} 使用，请稍后重试"),
        )
        .with_detail(json!({ "id": id, "activity": conflict.activity, "used_by": user })),
        None => busy(id, conflict.activity),
    }
}

/// 游戏目录正被清理不再使用的文件占着。
fn cleaning() -> CommandError {
    CommandError::new(
        code::GAME_DIR_CLEANING,
        "正在清理游戏目录中不再使用的文件，请稍后重试",
    )
}

pub(crate) fn busy(id: &str, activity: InstanceActivity) -> CommandError {
    CommandError::new(
        code::INSTANCE_BUSY,
        format!("实例 {id} 正在{}，请稍后重试", activity.label()),
    )
    .with_detail(json!({ "id": id, "activity": activity }))
}

// ---------------------------------------------------------------- 错误映射

/// 实例领域的门面错误：依赖冲突单独成码，其余照通用映射（参数类问题在那里统一报 `invalid_argument`），
/// 并补上实例 id 等定位信息。
pub(crate) fn instance_error(err: CoreError) -> CommandError {
    let message = err.to_string();
    let (code, detail) = match &err {
        CoreError::Instance(InstanceError::HasDependents { id, dependents }) => (
            code::INSTANCE_HAS_DEPENDENTS,
            json!({ "id": id, "dependents": dependents }),
        ),
        CoreError::Instance(InstanceError::Broken { id, reason }) => {
            let extra = json!({ "id": id, "reason": reason });
            let mut mapped = CommandError::from(err);
            merge_detail(&mut mapped, extra);
            return mapped;
        }
        CoreError::Instance(InstanceError::Recycle { path, reason }) => {
            let extra = json!({ "path": path.display().to_string(), "reason": reason });
            let mut mapped = CommandError::from(err);
            merge_detail(&mut mapped, extra);
            return mapped;
        }
        _ => return err.into(),
    };
    tracing::warn!(code, %message, "命令失败");
    CommandError::new(code, message).with_detail(detail)
}

fn merge_detail(err: &mut CommandError, extra: Value) {
    let Value::Object(extra) = extra else {
        unreachable!("detail 一律是对象");
    };
    match &mut err.detail {
        Some(Value::Object(existing)) => existing.extend(extra),
        _ => err.detail = Some(Value::Object(extra)),
    }
}

pub(crate) fn invalid_field(field: &str, reason: &str, message: impl Into<String>) -> CommandError {
    CommandError::invalid_argument(message).with_detail(json!({ "field": field, "reason": reason }))
}

// ---------------------------------------------------------------- DTO

/// 实例里探测到的加载器。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LoaderDto {
    /// fabric / quilt / forge / neoforge / optifine / liteloader。
    pub kind: &'static str,
    pub version: Option<String>,
}

/// 未完成标记里记下的安装内容。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InstallSpecDto {
    pub mc_version: String,
    pub loader: Option<String>,
    pub loader_version: Option<String>,
    /// 一起安装的 OptiFine 版本号（如 `HD_U_I6`），没装时为 null；补全照标记重装时界面拿它写任务详情。
    pub optifine: Option<String>,
}

/// 安装内容转给前端的形状；`use_template` 只在后端重装时用，不给前端。
pub(crate) fn install_spec_dto(spec: &InstallSpec) -> InstallSpecDto {
    InstallSpecDto {
        mc_version: spec.mc_version.clone(),
        loader: spec.loader.clone(),
        loader_version: spec.loader_version.clone(),
        optifine: spec.optifine.clone(),
    }
}

/// 版本 JSON 为什么用不了：种类加参数，句子由界面按语言写。`message` 是后端的中文原文，`cause` 是其中不含中文的
/// 那一层（解析器或系统给的原因），中文以外的语言拿它拼句子。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BrokenReasonDto {
    /// 目录里没有与实例同名的版本 JSON。
    MissingJson,
    /// 不是合法的 UTF-8 或 JSON。
    Parse { message: String, cause: String },
    /// 读盘出错。
    Unreadable {
        message: String,
        path: String,
        cause: String,
    },
}

impl From<&BrokenReason> for BrokenReasonDto {
    fn from(reason: &BrokenReason) -> Self {
        match reason {
            BrokenReason::MissingJson => Self::MissingJson,
            BrokenReason::Parse { message, cause } => Self::Parse {
                message: message.clone(),
                cause: cause.clone(),
            },
            BrokenReason::Unreadable(fault) => Self::Unreadable {
                message: fault.message.clone(),
                path: fault.path.display().to_string(),
                cause: fault.cause.clone(),
            },
        }
    }
}

/// 补全为什么修不好一个 broken 实例。界面按种类分支，句子由它与 `broken_reason` 拼出；对它发起补全时报的
/// `detail.reason` 带着同一个判定（[`RepairRefusalDto::Unrepairable`]）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UnrepairableDto {
    /// 版本 JSON 读盘出错，文件可能完好：放开占用或修好权限后重新扫描就读得出来；没有未完成标记的就此恢复，带着
    /// install 或 repair 标记的扫完还要再修复一次。
    Unreadable,
    /// 版本 JSON 缺失或损坏，又没有安装记录可照着重装。
    NoRecord {
        /// 把实例改成这个名字就能认出目录里的那份版本 JSON：只在目录里恰有一份名字对不上的版本 JSON、实例又改得成
        /// 那个名字时非空。
        rename_to: Option<String>,
    },
    /// 版本 JSON 缺失或损坏，记着当初安装内容的文件里，加载器又认不出来。
    UnknownLoader {
        /// marker（未完成标记）/ record（安装记录）。
        source: &'static str,
        /// 文件里写的加载器，原样。
        loader: String,
    },
    /// 整合包没有导入完。
    Modpack,
}

impl From<UnrepairableKind> for UnrepairableDto {
    fn from(kind: UnrepairableKind) -> Self {
        match kind {
            UnrepairableKind::Unreadable => Self::Unreadable,
            UnrepairableKind::NoRecord { rename_to } => Self::NoRecord { rename_to },
            UnrepairableKind::UnknownLoader(UnknownLoader { source, loader }) => {
                Self::UnknownLoader {
                    source: match source {
                        SpecSource::Marker => "marker",
                        SpecSource::Record => "record",
                    },
                    loader,
                }
            }
            UnrepairableKind::Modpack => Self::Modpack,
        }
    }
}

/// 补全或重新安装加载器为什么被拒（instance_failed 的 `detail.reason`）：种类加参数，句子由界面按语言写，中文原文在
/// 错误的 `message` 里。`loader` 都是加载器显示名。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RepairRefusalDto {
    /// 与实例列表的 `unrepairable`、`broken_reason` 同形状，句子也由两者拼出。
    Unrepairable {
        unrepairable: UnrepairableDto,
        /// 判定只看未完成标记、用不上版本 JSON 时为 null。
        broken_reason: Option<BrokenReasonDto>,
    },
    /// 装着外部安装器写进来的加载器，重新安装会把它丢掉。
    ExternalLoader { loader: &'static str },
    /// 一个加载器都没装。
    NoLoader,
    /// 读不出加载器的版本号。
    LoaderVersion { loader: &'static str },
    /// 读不出游戏版本号。
    GameVersion,
}

impl From<&RepairRefusal> for RepairRefusalDto {
    fn from(refusal: &RepairRefusal) -> Self {
        match refusal {
            RepairRefusal::Unrepairable { verdict, broken } => Self::Unrepairable {
                unrepairable: verdict.kind.clone().into(),
                broken_reason: broken.as_ref().map(BrokenReasonDto::from),
            },
            RepairRefusal::Loader(LoaderRefusal::External(kind)) => Self::ExternalLoader {
                loader: kind.as_str(),
            },
            RepairRefusal::Loader(LoaderRefusal::NotInstalled) => Self::NoLoader,
            RepairRefusal::Loader(LoaderRefusal::NoVersion(choice)) => Self::LoaderVersion {
                loader: choice.display_name(),
            },
            RepairRefusal::GameVersion => Self::GameVersion,
        }
    }
}

/// 未完成标记里记下的错误。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MarkerErrorDto {
    pub code: String,
    pub message: String,
    /// 只在 code 为 marker_unreadable 时有：`{ path, cause }`，标记文件与底层给的原因。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
}

/// 实例的未完成状态。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct IncompleteDto {
    /// install（新建没装完）/ repair（补全没做完）/ modpack（整合包没导入完）/ unknown（标记文件读不出来）。
    pub kind: &'static str,
    /// pending（进行中，或启动器在进行中被关掉）/ failed / cancelled / unknown。
    pub outcome: &'static str,
    /// 开始时刻（Unix 毫秒）。
    pub started_at: Option<u64>,
    pub spec: Option<InstallSpecDto>,
    /// 失败原因；标记读不出来时 code 为 marker_unreadable。
    pub error: Option<MarkerErrorDto>,
}

/// 实例所来自的整合包。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InstanceModpackDto {
    /// modrinth / curseforge；从本地文件导入时为 null。
    pub platform: Option<Platform>,
    pub project_id: Option<String>,
    pub version_id: Option<String>,
    /// 整合包自己的名字与版本（实例名可以被改成别的）。
    pub name: String,
    pub version: Option<String>,
}

/// 新建某个游戏版本前要知道的 Java 与下载体积。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VersionRequirementsDto {
    pub java_major: u32,
    /// 全新下载的字节数（客户端、本机适用的库、资源索引与资源文件、日志配置），不含 Java 与加载器、
    /// 不扣除本地已有的文件；版本 JSON 有一项没标大小时为 null。
    pub download_bytes: Option<u64>,
}

/// 列表里的一个实例。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InstanceDto {
    pub id: String,
    /// ready：版本 JSON 可用；broken：缺失或损坏，见 broken_reason。只说版本 JSON，安装写到一半时也是 ready：
    /// 判断能不能用要同时看 incomplete 为空。
    pub status: &'static str,
    pub broken_reason: Option<BrokenReasonDto>,
    /// 补全修不好的判定，只有 broken 且补全会被拒绝时非空，修得好的 broken 实例与 ready 实例为 null。版本 JSON
    /// 读不出来时一律非空：未完成标记是 modpack 的是 modpack，其余不论标记是不是 install、有没有安装记录都是
    /// unreadable。补全时再读一次，系统给的原因可能与列表那一次不同，两边只在这一段可能差开。
    pub unrepairable: Option<UnrepairableDto>,
    /// 原版版本号；识别不出或 broken 时为 null。
    pub mc_version: Option<String>,
    pub loaders: Vec<LoaderDto>,
    /// 版本 JSON 的 type（release / snapshot / old_beta / old_alpha）。
    pub release_type: Option<String>,
    pub is_release: bool,
    /// 需要的 Java 主版本；继承链断了或 broken 时为 null。
    pub java_major: Option<u32>,
    /// 支持哪些直达方式；继承链断了或 broken 时为 null。
    pub quick_play: Option<QuickPlaySupportDto>,
    /// 工作目录 mods/ 下的 Mod 文件数；broken、设置或工作目录读不出时为 null。
    pub mod_count: Option<u32>,
    /// 工作目录 saves/ 下的存档数（每个文件夹算一个）；何时为 null 同 mod_count。
    pub world_count: Option<u32>,
    /// 工作目录 resourcepacks/ 下的资源包数（文件夹与 .zip 文件各算一个，与实例内容里的资源包列表一一对应）；
    /// 何时为 null 同 mod_count。
    pub resource_pack_count: Option<u32>,
    /// 隔离的生效值；何时为 null 同 mod_count。
    pub isolated: Option<bool>,
    /// 名字是否落在启动时交给 Java 的路径上。是的话改名、复制不收 Java 读不了的字符，不是的话收，界面给提示。
    pub name_on_java_path: bool,
    pub description: Option<String>,
    pub cover: Option<String>,
    /// 封面方块用的玩家图片在材质协议 `/cover/` 下的取图键；没设、设置读不出或文件不见了为 null。
    pub cover_image: Option<String>,
    /// 封面方块图片的主色调（HSL 色相 0-359）；cover_image 为 null、图片太灰或是没记色调的旧版本导入的为 null，
    /// 此时卡面按 cover 的色调画。
    pub cover_image_hue: Option<u16>,
    /// 卡面背景：follow / art / texture / image；设置读不出时为 follow。
    pub background: CoverBackground,
    /// 卡面背景图片的取图键；何时为 null 同 cover_image。
    pub background_image: Option<String>,
    /// 实例设置里的最大内存 MB；null 为跟随全局（或设置读不出）。
    pub memory_mb: Option<u32>,
    /// 实例设置里的版本隔离（不是生效值，生效值见 isolated）；设置读不出时为 null。
    pub isolation: Option<IsolationOverride>,
    /// 实例设置文件读不出来的原因；此时 description、cover、memory_mb、isolation 为 null。
    pub settings_error: Option<FailureReason>,
    /// 从整合包导入的实例记下的整合包；不是整合包实例或记录读不出时为 null。
    pub modpack: Option<InstanceModpackDto>,
    /// 整合包记录读不出来的原因。
    pub modpack_error: Option<FailureReason>,
    /// 是否订阅了自托管签名整合包（实例 `.petalfall/pack-sync-signed.json` 存在）。
    pub signed_pack: bool,
    /// 最近一次崩溃的 Unix 毫秒；没崩溃过或记录读不出时为 null。
    pub last_crash_at: Option<u64>,
    /// 崩溃记录读不出来的原因。
    pub last_crash_error: Option<FailureReason>,
    pub incomplete: Option<IncompleteDto>,
    /// 实例目录的创建时刻（Unix 毫秒）；文件系统不记录或目录读不出时为 null。
    pub created_at: Option<u64>,
    /// 实例目录或工作目录读不出来的原因；此时 created_at 或 mod_count、world_count、resource_pack_count、
    /// isolated 为 null。
    pub dir_error: Option<FailureReason>,
    /// 实例此刻在做的事；空闲为 null。
    pub activity: Option<InstanceActivity>,
    /// 正以它为基底的实例（有几个时为最早占到的那个）；没有被别的实例当作基底时为 null。
    /// 非空时删除、改名、补全它会报 instance_busy。
    pub used_by: Option<String>,
    /// 继承链上此刻容不下基底占用的基底；非空时补全、重新安装加载器它会报 instance_busy。版本 JSON 用不了
    /// 的实例读不出链，补全也不占基底，为 null。
    pub base_busy: Option<BaseBusyDto>,
    /// 累计游玩分钟（向下取整）；没玩过为 0，游玩记录读不出时为 null。
    pub playtime_min: Option<u64>,
    /// 上次游玩结束的 Unix 毫秒；没玩过或游玩记录读不出时为 null。
    pub last_played_at: Option<u64>,
    /// 游玩记录读不出来的原因。
    pub play_error: Option<FailureReason>,
}

/// 挡着基底占用的基底：哪个版本、在做什么。形状与这时 `instance_busy` 的 detail 相同。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BaseBusyDto {
    pub id: String,
    pub activity: InstanceActivity,
}

/// 实例的版本支持哪些直达方式：进入存档（Quick Play，1.20 起）与加入服务器。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct QuickPlaySupportDto {
    pub singleplayer: bool,
    pub multiplayer: bool,
}

/// 实例设置。读写同一形状；写入时不认识的字段直接报错。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstanceSettingsDto {
    pub description: Option<String>,
    /// 封面方块 id（小写字母、数字、下划线）；null 时界面按默认规则推导。
    pub cover: Option<String>,
    /// 封面方块用的玩家图片文件名（block-<16 位十六进制>.png）；由导入命令写下。
    pub cover_image: Option<String>,
    /// 卡面背景：follow / art / texture / image。
    pub background: CoverBackground,
    /// 卡面背景图片文件名（background-<16 位十六进制>.png 或 .jpg）；由导入命令写下。
    pub background_image: Option<String>,
    /// follow_global / enabled / disabled。
    pub isolation: IsolationOverride,
    /// 最大内存 MB；null 跟随全局。
    pub memory_mb: Option<u32>,
    /// "auto" 或 java 可执行文件的绝对路径。
    pub java: JavaSelection,
    pub jvm_args: String,
    pub resolution: Resolution,
    pub fullscreen: bool,
}

impl From<VersionSettings> for InstanceSettingsDto {
    fn from(s: VersionSettings) -> Self {
        Self {
            description: s.description,
            cover: s.cover,
            cover_image: s.cover_image,
            background: s.background,
            background_image: s.background_image,
            isolation: s.isolation,
            memory_mb: s.memory_mb,
            java: s.java,
            jvm_args: s.jvm_args,
            resolution: s.resolution,
            fullscreen: s.fullscreen,
        }
    }
}

impl From<InstanceSettingsDto> for VersionSettings {
    fn from(s: InstanceSettingsDto) -> Self {
        Self {
            description: s.description,
            cover: s.cover,
            cover_image: s.cover_image,
            // 色调不在前端能写的形状里：写设置时按盘上记的随方块图片沿用或清掉，见 Petalfall::set_instance_settings
            cover_image_hue: None,
            background: s.background,
            background_image: s.background_image,
            isolation: s.isolation,
            memory_mb: s.memory_mb,
            java: s.java,
            jvm_args: s.jvm_args,
            resolution: s.resolution,
            fullscreen: s.fullscreen,
        }
    }
}

/// 实例的启动前后命令与环境变量。读写同一形状；写入时不认识的字段直接报错。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchHooksDto {
    /// 启动前执行的命令；null 为不执行。
    pub pre_launch: Option<String>,
    /// 等启动前命令执行完再启动；它以非 0 退出时中止这次启动。
    pub wait_pre_launch: bool,
    /// 游戏退出后执行的命令；null 为不执行。
    pub post_exit: Option<String>,
    /// 传给游戏进程的环境变量，按填写的顺序。
    pub env: Vec<EnvVarDto>,
}

/// 一个环境变量。
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvVarDto {
    pub name: String,
    pub value: String,
}

/// 值常是令牌，调试输出只写名字。
impl std::fmt::Debug for EnvVarDto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EnvVarDto")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl From<LaunchHooks> for LaunchHooksDto {
    fn from(hooks: LaunchHooks) -> Self {
        Self {
            pre_launch: hooks.pre_launch,
            wait_pre_launch: hooks.wait_pre_launch,
            post_exit: hooks.post_exit,
            env: hooks
                .env
                .into_iter()
                .map(|var| EnvVarDto {
                    name: var.name,
                    value: var.value,
                })
                .collect(),
        }
    }
}

impl From<LaunchHooksDto> for LaunchHooks {
    fn from(dto: LaunchHooksDto) -> Self {
        Self {
            pre_launch: dto.pre_launch,
            wait_pre_launch: dto.wait_pre_launch,
            post_exit: dto.post_exit,
            env: dto
                .env
                .into_iter()
                .map(|var| EnvVar {
                    name: var.name,
                    value: var.value,
                })
                .collect(),
        }
    }
}

/// 一个存档。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WorldDto {
    /// 存档文件夹名。
    pub dir_name: String,
    /// ok：level.dat 读出来了；missing：没有 level.dat；unreadable：读不出来，原因见 level_error。
    pub level_status: &'static str,
    pub level_error: Option<String>,
    /// 存档名（level.dat 的 LevelName）；读不出来时为 null，界面用文件夹名。
    pub name: Option<String>,
    /// survival / creative / adventure / spectator / hardcore。
    pub mode: Option<&'static str>,
    /// 最后游玩时刻（Unix 毫秒，来自 level.dat）。
    pub last_played: Option<i64>,
    /// 最后写下这个存档的游戏版本（level.dat 的 Version.Name，例如 1.21.4）；1.9 之前的存档与读不出来时为 null。
    pub game_version: Option<String>,
    pub size_bytes: u64,
    /// 文件夹修改时刻（Unix 毫秒）。
    pub modified_at: Option<u64>,
}

/// 一个资源包或光影包文件（或文件夹）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PackDto {
    pub file_name: String,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub modified_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ResourcePackDto {
    #[serde(flatten)]
    pub pack: PackDto,
    /// 在游戏里启用时的加载顺序（从 1 起）；未启用为 null。
    pub load_order: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ShaderPackDto {
    #[serde(flatten)]
    pub pack: PackDto,
    /// 是否为当前选用的光影。
    pub active: bool,
}

/// 实例的资源包、光影包与存档。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InstanceContentDto {
    pub resource_packs: Vec<ResourcePackDto>,
    pub shader_packs: Vec<ShaderPackDto>,
    pub worlds: Vec<WorldDto>,
}

/// 删除前的预览。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DeletionPreviewDto {
    pub id: String,
    /// 会随实例一起删掉的存档（实例目录里的；共用目录的存档不受影响）。
    pub worlds: Vec<WorldDto>,
    pub size_bytes: u64,
    pub file_count: u64,
    /// 依赖它的实例；非空时删除会报 instance_has_dependents。
    pub dependents: Vec<String>,
    /// 实例此刻在做的事；非空时删除会报 instance_busy。
    pub activity: Option<InstanceActivity>,
    /// 正以它为基底的实例；含义同实例列表的 used_by。
    pub used_by: Option<String>,
    /// 这个实例的存档备份所在目录。备份放在游戏目录下，不随实例删除。
    pub backups_dir: String,
    /// 这个实例名下的备份份数（各存档合计）。
    pub backup_count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DeleteOutcomeDto {
    /// 目录原先是否存在；重复删除时为 false。
    pub existed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RenameOutcomeDto {
    /// 新的实例 id。
    pub id: String,
}

/// 移到其他游戏目录前的预检。字段含义同 [`MovePreview`]。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MovePreviewDto {
    pub id: String,
    /// 实例现在所在的游戏目录（当前目录）。
    pub source: String,
    pub target: String,
    /// 目标在游戏目录列表里的显示名；还没记录的文件夹按同一规则推出，移动成功后就以这个名字记进列表。
    pub target_name: String,
    /// 目标是否已是当前目录或已记录的额外目录。
    pub target_registered: bool,
    pub same_volume: bool,
    pub instance_bytes: u64,
    pub instance_files: u64,
    pub backup_bytes: u64,
    pub backup_count: u32,
    pub dependency_files: u64,
    pub dependency_bytes: u64,
    pub bases_to_copy: Vec<String>,
    pub reused_bases: Vec<String>,
    pub missing_in_source: u64,
    /// 要写进目标盘的字节，不含余量；含余量的要求见 insufficient_space 拦截项的 needed。
    pub required_bytes: u64,
    /// 目标盘剩余的字节。
    pub available_bytes: u64,
    pub isolated: bool,
    /// 形状同 instance_move_blocked 的 detail.blocker（`move_blocker_json`）；为空才能移。
    pub blockers: Vec<Value>,
}

/// 移动完成后没跟过去、要提示玩家的一项。原因是种类加参数，前端按当前语言写成句子。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MoveFollowUpDto {
    /// 游玩记录没挪过去，已记下待补。
    PlayRecords { reason: MoveFollowUpReason },
    /// 存档备份没挪过去，留在原游戏目录。
    WorldBackups { reason: MoveFollowUpReason },
    /// 目标游戏目录的依赖版本记录里没能去掉它，那边的实例库可能不列它，下次启动再去。
    BaseRecord { reason: MoveFollowUpReason },
    /// 原游戏目录里的旧文件没删干净，下次启动再清。
    Cleanup {
        path: String,
        reason: MoveFollowUpReason,
    },
    /// 实例已经移好，配置没存上：原目录的侧栏固定与当前选中还在，目标也还没记进游戏目录列表，下次启动补上。
    Config { reason: MoveFollowUpReason },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MoveOutcomeDto {
    pub id: String,
    pub source: String,
    pub target: String,
    /// 目标在游戏目录列表里的显示名。
    pub target_name: String,
    /// 目标是这次新记进游戏目录列表的；配置没存上时为 false（见 config 跟进项）。
    pub registered: bool,
    /// 为空即全部跟过去了。
    pub follow_ups: Vec<MoveFollowUpDto>,
}

/// 装上的加载器。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InstalledLoaderDto {
    /// fabric / quilt / forge / neoforge。
    pub kind: &'static str,
    pub version: String,
}

/// 默认设置里的一个文件。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TemplateFileDto {
    pub name: &'static str,
    pub size: u64,
}

/// 默认设置的现状。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TemplateInfoDto {
    pub present: bool,
    /// 按白名单顺序。
    pub files: Vec<TemplateFileDto>,
    /// 从哪个实例保存来的；文件是手放进数据目录的为 null。
    pub source_instance: Option<String>,
    /// 保存的时刻（Unix 毫秒）。
    pub saved_at: Option<u64>,
    /// 配置里是否开着「新建实例时沿用默认设置」。
    pub enabled: bool,
}

impl From<TemplateInfo> for TemplateInfoDto {
    fn from(info: TemplateInfo) -> Self {
        Self {
            present: info.present(),
            files: info
                .files
                .into_iter()
                .map(|file| TemplateFileDto {
                    name: file.name,
                    size: file.size,
                })
                .collect(),
            source_instance: info.source_instance,
            saved_at: info.saved_at,
            enabled: info.enabled,
        }
    }
}

/// 套默认设置的结果。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum TemplateOutcomeDto {
    Applied {
        copied: Vec<&'static str>,
        kept: Vec<&'static str>,
        left_to_mods: Vec<&'static str>,
    },
    Skipped {
        reason: TemplateSkip,
    },
}

impl From<TemplateOutcome> for TemplateOutcomeDto {
    fn from(outcome: TemplateOutcome) -> Self {
        match outcome {
            TemplateOutcome::Applied {
                copied,
                kept,
                left_to_mods,
            } => Self::Applied {
                copied,
                kept,
                left_to_mods,
            },
            TemplateOutcome::Skipped(reason) => Self::Skipped { reason },
        }
    }
}

/// 新建实例的结果。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InstallResultDto {
    pub id: String,
    pub mc_version: String,
    pub loader: Option<InstalledLoaderDto>,
    pub libraries: usize,
    pub assets: usize,
    pub natives: u32,
    /// 套默认设置的结果；没请求套用时为 null。
    pub template: Option<TemplateOutcomeDto>,
    /// 没下完、先放过的资源文件数，启动前会再补；一个都没缺时不带这个键。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_assets: Option<NonZeroUsize>,
}

/// 补全的结果。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RepairResultDto {
    /// 是否按记下的安装内容重装（新建没装完的实例）。
    pub reinstalled: bool,
    pub libraries: usize,
    pub assets: usize,
    pub natives: u32,
    /// 没下完、先放过的资源文件数，启动前会再补；一个都没缺时不带这个键。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_assets: Option<NonZeroUsize>,
}

/// 一个可选的加载器版本。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LoaderVersionDto {
    pub version: String,
    pub stable: bool,
}

/// 一个可选的 OptiFine 正式版。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OptiFineBuildDto {
    /// 版本号，如 `HD_U_I6`；新建时原样交回。
    pub edition: String,
    /// 查询时给了 Forge 版本才有：这一版能不能与它一起安装。
    pub forge_fit: Option<ForgeFitDto>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ForgeFitDto {
    Fits,
    /// 要求的 Forge 比所选的新。
    NeedsNewer,
    /// 这一版不支持 Forge。
    Unsupported,
}

/// 版本清单里的单个版本。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ManifestVersionDto {
    pub id: String,
    /// release / snapshot / old_beta / old_alpha。
    pub release_type: String,
    pub release_time: String,
    /// 可以装在这个版本上的加载器（fabric / quilt / forge / neoforge 的子集，固定顺序）。
    pub loaders: Vec<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LatestDto {
    pub release: String,
    pub snapshot: String,
}

/// 拉不到支持列表的加载器：加载器加上与命令错误同形状的错误码、正文与细节，界面按码给出当前语言的说法。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LoaderErrorDto {
    pub loader: &'static str,
    #[serde(flatten)]
    pub error: CommandError,
}

/// 版本清单与各版本支持的加载器。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ManifestDto {
    pub latest: LatestDto,
    pub versions: Vec<ManifestVersionDto>,
    /// 拉不到、也没有缓存的加载器；它们不会出现在任何版本的 loaders 里。
    pub loader_errors: Vec<LoaderErrorDto>,
    /// 有数据来自离线缓存时，最旧那份缓存的时刻（Unix 毫秒）；全部新鲜时为 null。
    pub stale_since: Option<u64>,
    /// 退回缓存的原因，与命令错误同形状。
    pub fetch_error: Option<CommandError>,
}

pub(crate) fn loader_kind_key(kind: LoaderKind) -> &'static str {
    match kind {
        LoaderKind::Fabric => "fabric",
        LoaderKind::Quilt => "quilt",
        LoaderKind::Forge => "forge",
        LoaderKind::NeoForge => "neoforge",
        LoaderKind::OptiFine => "optifine",
        LoaderKind::LiteLoader => "liteloader",
    }
}

pub(crate) fn incomplete_dto(marker: &Readable<IncompleteMarker, FileFault>) -> IncompleteDto {
    match marker {
        Readable::Read(marker) => {
            let (kind, spec) = match &marker.kind {
                IncompleteKind::Install { spec } => ("install", Some(install_spec_dto(spec))),
                IncompleteKind::Repair => ("repair", None),
                IncompleteKind::Modpack { .. } => ("modpack", None),
            };
            IncompleteDto {
                kind,
                outcome: match marker.outcome {
                    IncompleteOutcome::Pending => "pending",
                    IncompleteOutcome::Failed => "failed",
                    IncompleteOutcome::Cancelled => "cancelled",
                },
                started_at: Some(marker.started_at),
                spec,
                error: marker.error.as_ref().map(|e| MarkerErrorDto {
                    code: e.code.clone(),
                    message: e.message.clone(),
                    detail: None,
                }),
            }
        }
        Readable::Unreadable(fault) => IncompleteDto {
            kind: "unknown",
            outcome: "unknown",
            started_at: None,
            spec: None,
            error: Some(MarkerErrorDto {
                code: "marker_unreadable".to_owned(),
                message: fault.message.clone(),
                detail: Some(json!({
                    "path": fault.path.display().to_string(),
                    "cause": fault.cause,
                })),
            }),
        },
    }
}

fn instance_dto(
    summary: InstanceSummary,
    activity: Option<InstanceActivity>,
    play: Readable<Option<&PlaySummary>>,
) -> InstanceDto {
    let (description, cover, background, memory_mb, isolation, settings_error) =
        match summary.settings {
            Readable::Read(settings) => (
                settings.description,
                settings.cover,
                settings.background,
                settings.memory_mb,
                Some(settings.isolation),
                None,
            ),
            Readable::Unreadable(error) => {
                (None, None, CoverBackground::Follow, None, None, Some(error))
            }
        };
    let (modpack, modpack_error) = match summary.modpack {
        Readable::Read(modpack) => (
            modpack.map(|m| InstanceModpackDto {
                platform: m.platform,
                project_id: m.project_id,
                version_id: m.version_id,
                name: m.name,
                version: m.version,
            }),
            None,
        ),
        Readable::Unreadable(error) => (None, Some(error)),
    };
    let (last_crash_at, last_crash_error) = match summary.last_crash_at {
        Readable::Read(at) => (at, None),
        Readable::Unreadable(error) => (None, Some(error)),
    };
    let (playtime_min, last_played_at, play_error) = match play {
        Readable::Read(play) => (
            Some(play.map_or(0, |p| p.playtime_min)),
            play.map(|p| p.last_played_at),
            None,
        ),
        Readable::Unreadable(error) => (None, None, Some(error)),
    };
    let mut dto = InstanceDto {
        id: summary.id,
        status: "ready",
        broken_reason: None,
        unrepairable: summary
            .unrepairable
            .map(|refused| UnrepairableDto::from(refused.kind)),
        mc_version: None,
        loaders: Vec::new(),
        release_type: None,
        is_release: false,
        java_major: None,
        quick_play: None,
        mod_count: None,
        world_count: None,
        resource_pack_count: None,
        isolated: None,
        name_on_java_path: summary.version.name_is_on_java_path(),
        description,
        cover,
        // 取图键要登记进材质服务，由 list_instances_with 补上；色调跟着取图键走，一起补
        cover_image: None,
        cover_image_hue: None,
        background,
        background_image: None,
        memory_mb,
        isolation,
        settings_error,
        modpack,
        modpack_error,
        signed_pack: summary.signed_pack,
        last_crash_at,
        last_crash_error,
        incomplete: summary.incomplete.as_ref().map(incomplete_dto),
        created_at: summary.created_at,
        dir_error: summary.dir_error,
        activity,
        used_by: None,
        base_busy: None,
        playtime_min,
        last_played_at,
        play_error,
    };
    match summary.version {
        InstanceVersion::Ready(ready) => {
            dto.mc_version = ready.mc_version;
            dto.loaders = ready
                .loaders
                .into_iter()
                .map(|l| LoaderDto {
                    kind: loader_kind_key(l.kind),
                    version: l.version,
                })
                .collect();
            dto.release_type = ready.release_type;
            dto.is_release = ready.is_release;
            dto.java_major = ready.java_major;
            dto.quick_play = ready.quick_play.map(|support| QuickPlaySupportDto {
                singleplayer: support.singleplayer,
                multiplayer: support.multiplayer,
            });
            dto.mod_count = ready.mod_count;
            dto.world_count = ready.world_count;
            dto.resource_pack_count = ready.resource_pack_count;
            dto.isolated = ready.isolated;
        }
        InstanceVersion::Broken(reason) => {
            dto.status = "broken";
            dto.broken_reason = Some(BrokenReasonDto::from(&reason));
        }
    }
    dto
}

pub(crate) fn world_dto(world: WorldEntry) -> WorldDto {
    let (level_status, level_error, level) = match world.level {
        LevelInfo::Read(level) => ("ok", None, level),
        LevelInfo::Missing => ("missing", None, LevelSummary::default()),
        LevelInfo::Unreadable(error) => ("unreadable", Some(error), LevelSummary::default()),
    };
    WorldDto {
        dir_name: world.dir_name,
        level_status,
        level_error,
        name: level.name,
        mode: level.mode.map(|m| m.as_str()),
        last_played: level.last_played,
        game_version: level.game_version,
        size_bytes: world.size_bytes,
        modified_at: world.modified_at,
    }
}

pub(crate) fn pack_dto(pack: PackEntry) -> PackDto {
    PackDto {
        file_name: pack.file_name,
        is_dir: pack.is_dir,
        size_bytes: pack.size_bytes,
        modified_at: pack.modified_at,
    }
}

fn content_dto(content: InstanceContent) -> InstanceContentDto {
    InstanceContentDto {
        resource_packs: content
            .resource_packs
            .into_iter()
            .map(|p| ResourcePackDto {
                pack: pack_dto(p.pack),
                load_order: p.load_order,
            })
            .collect(),
        shader_packs: content
            .shader_packs
            .into_iter()
            .map(|p| ShaderPackDto {
                pack: pack_dto(p.pack),
                active: p.active,
            })
            .collect(),
        worlds: content.worlds.into_iter().map(world_dto).collect(),
    }
}

/// 删除预览带上实例此刻在 `game_dir` 里的占用：它在做的事与正以它为基底的实例，删除确认据此提前说明为什么删不了。
fn preview_dto(
    preview: DeletionPreview,
    locks: &InstanceLocks,
    game_dir: &Path,
) -> DeletionPreviewDto {
    let (activity, used_by) = locks.in_dir(game_dir).occupancy(&preview.id);
    DeletionPreviewDto {
        activity,
        used_by,
        id: preview.id,
        worlds: preview.worlds.into_iter().map(world_dto).collect(),
        size_bytes: preview.size_bytes,
        file_count: preview.file_count,
        dependents: preview.dependents,
        backups_dir: preview.backups_dir.display().to_string(),
        backup_count: preview.backup_count,
    }
}

fn move_preview_dto(
    preview: MovePreview,
    target_name: String,
    target_registered: bool,
) -> MovePreviewDto {
    MovePreviewDto {
        id: preview.id,
        source: preview.source_game_dir.display().to_string(),
        target: preview.target_game_dir.display().to_string(),
        target_name,
        target_registered,
        same_volume: preview.same_volume,
        instance_bytes: preview.instance_bytes,
        instance_files: preview.instance_files,
        backup_bytes: preview.backup_bytes,
        backup_count: preview.backup_count,
        dependency_files: preview.dependency_files,
        dependency_bytes: preview.dependency_bytes,
        bases_to_copy: preview.bases_to_copy,
        reused_bases: preview.reused_bases,
        missing_in_source: preview.missing_in_source,
        required_bytes: preview.required_bytes,
        available_bytes: preview.available_bytes,
        isolated: preview.isolated,
        blockers: preview.blockers.iter().map(move_blocker_json).collect(),
    }
}

fn move_follow_up_dto(follow_up: MoveFollowUp) -> MoveFollowUpDto {
    match follow_up {
        MoveFollowUp::PlayRecords(reason) => MoveFollowUpDto::PlayRecords { reason },
        MoveFollowUp::WorldBackups(reason) => MoveFollowUpDto::WorldBackups { reason },
        MoveFollowUp::BaseRecord(reason) => MoveFollowUpDto::BaseRecord { reason },
        MoveFollowUp::Cleanup { path, reason } => MoveFollowUpDto::Cleanup {
            path: path.display().to_string(),
            reason,
        },
    }
}

fn install_result_dto(outcome: InstanceInstallOutcome) -> InstallResultDto {
    InstallResultDto {
        id: outcome.id,
        mc_version: outcome.mc_version,
        loader: outcome.loader.map(|l| InstalledLoaderDto {
            kind: l.choice.key(),
            version: l.version,
        }),
        libraries: outcome.libraries,
        assets: outcome.assets,
        natives: outcome.natives,
        template: outcome.template.map(TemplateOutcomeDto::from),
        missing_assets: NonZeroUsize::new(outcome.missing_assets),
    }
}

fn repair_result_dto(outcome: RepairOutcome) -> RepairResultDto {
    RepairResultDto {
        reinstalled: outcome.reinstalled,
        libraries: outcome.libraries,
        assets: outcome.assets,
        natives: outcome.natives,
        missing_assets: NonZeroUsize::new(outcome.missing_assets),
    }
}

fn manifest_dto(overview: ManifestOverview) -> ManifestDto {
    let ManifestOverview {
        manifest,
        loaders,
        loader_errors,
        stale_since,
        fetch_error,
    } = overview;
    ManifestDto {
        latest: LatestDto {
            release: manifest.latest.release,
            snapshot: manifest.latest.snapshot,
        },
        versions: manifest
            .versions
            .into_iter()
            .map(|v| ManifestVersionDto {
                loaders: loaders
                    .get(&v.id)
                    .map(|choices| choices.iter().map(|c| c.key()).collect())
                    .unwrap_or_default(),
                id: v.id,
                release_type: v.release_type,
                release_time: v.release_time,
            })
            .collect(),
        loader_errors: loader_errors
            .into_iter()
            .map(|(choice, error)| LoaderErrorDto {
                loader: choice.key(),
                error: CommandError::describe(&error),
            })
            .collect(),
        stale_since,
        fetch_error: fetch_error.as_ref().map(CommandError::describe),
    }
}

pub(crate) fn parse_loader_choice(name: &str) -> Result<LoaderChoice, CommandError> {
    LoaderChoice::from_key(name).ok_or_else(|| {
        invalid_field(
            "loader",
            "unknown",
            format!("未知加载器 {name}（支持 fabric/quilt/forge/neoforge）"),
        )
    })
}

// ---------------------------------------------------------------- 列表、设置、内容

/// 实例名里除 ASCII 外 Java 读得了的字符，按码点排，界面在输入时据此提示；什么字符都读得了时为 null。只随系统代码页
/// 变，改系统代码页要重启系统，界面启动时读一次。新建、导入、复制与改名落盘前照同一条规则再查一遍。
#[tauri::command]
pub async fn get_name_charset() -> Result<Option<String>, CommandError> {
    Ok(petalfall_core::command_line_charset())
}

/// 列出全部实例：版本、加载器、设置、未完成标记、Mod 文件数、创建时间与正在做的事一次给齐。
#[tauri::command]
pub async fn list_instances(
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
    textures: State<'_, TextureService>,
) -> Result<Vec<InstanceDto>, CommandError> {
    list_instances_with(&facade, &locks, &textures).await
}

pub(crate) async fn list_instances_with(
    facade: &Facade,
    locks: &InstanceLocks,
    textures: &TextureService,
) -> Result<Vec<InstanceDto>, CommandError> {
    let petalfall = facade.snapshot().await;
    let list = petalfall.list_instances().await.map_err(instance_error)?;
    // 游玩记录只是实例的附属信息：读不懂时每个实例带上原因，列表照常给出，界面写「读不到」而不是 0。
    let plays = match petalfall.play_summaries().await {
        Ok(plays) => Readable::Read(plays),
        Err(err) => {
            let reason = FailureReason::from(&err);
            tracing::warn!(error = %reason, "游玩记录读不出来");
            Readable::Unreadable(reason)
        }
    };
    // 列的是快照这个游戏目录里的实例：别的目录里同名实例的占用不算它的。
    let locks = locks.in_dir(petalfall.game_dir());
    Ok(list
        .into_iter()
        .map(|summary| {
            let (activity, used_by) = locks.occupancy(&summary.id);
            let base_busy = match &summary.version {
                InstanceVersion::Ready(ready) => locks.blocking_base(&ready.bases),
                InstanceVersion::Broken(_) => None,
            };
            let play = match &plays {
                Readable::Read(plays) => Readable::Read(plays.get(&summary.id)),
                Readable::Unreadable(reason) => Readable::Unreadable(reason.clone()),
            };
            let (cover_image, cover_image_hue, background_image) = match &summary.settings {
                Readable::Read(settings) => {
                    let cover_image =
                        cover_image_key(textures, &summary, settings.cover_image.as_deref());
                    // 图片文件不见了时卡面画回 cover，色调也回到 cover 的
                    let hue = cover_image.as_ref().and(settings.cover_image_hue);
                    (
                        cover_image,
                        hue,
                        cover_image_key(textures, &summary, settings.background_image.as_deref()),
                    )
                }
                Readable::Unreadable(_) => (None, None, None),
            };
            InstanceDto {
                used_by,
                base_busy,
                cover_image,
                cover_image_hue,
                background_image,
                ..instance_dto(summary, activity, play)
            }
        })
        .collect())
}

/// 测试里列实例用的材质服务：列实例只往里登记路径、不写缓存目录，给一个不存在的目录即可。
#[cfg(test)]
pub(crate) fn test_textures() -> TextureService {
    TextureService::new(
        PathBuf::from("unused-cache"),
        petalfall_base::http::build_client().expect("测试用 HTTP 客户端构建失败"),
    )
}

/// 设置里引用的卡面图片：文件在就登记给材质协议、返回取图键；不在时记 warn 并给 null，卡面回落。
fn cover_image_key(
    textures: &TextureService,
    summary: &InstanceSummary,
    file: Option<&str>,
) -> Option<String> {
    let path = petalfall_core::cover_image_dir(&summary.dir).join(file?);
    if path.is_file() {
        Some(textures.register_cover(&path))
    } else {
        tracing::warn!(id = %summary.id, path = %path.display(), "设置里引用的卡面图片不见了，卡面回落");
        None
    }
}

/// 读取实例设置；没有自定义过时为默认值。
#[tauri::command]
pub async fn get_instance_settings(
    id: String,
    facade: State<'_, Facade>,
) -> Result<InstanceSettingsDto, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall
        .instance_settings(&id)
        .await
        .map_err(instance_error)?
        .into())
}

/// 整份写入实例设置并返回写下的内容。字段缺失、多出或取值不合法报 `invalid_argument`
/// （detail.field 指出是哪一项），文件不变。改名、删除、新建、补全进行中报 `instance_busy`：
/// 设置文件在实例目录里，并发写会按旧路径把目录重新建出来。游戏运行中可以写，下次启动生效。
#[tauri::command]
pub async fn set_instance_settings(
    id: String,
    settings: Value,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<InstanceSettingsDto, CommandError> {
    set_instance_settings_with(&facade, &locks, &id, settings).await
}

pub(crate) async fn set_instance_settings_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    settings: Value,
) -> Result<InstanceSettingsDto, CommandError> {
    // 参数按 Value 收下再自己解析：交给 Tauri 反序列化的话，失败时前端拿到的是一句纯字符串，
    // 没有 code 可分支。
    let dto: InstanceSettingsDto = serde_json::from_value(settings).map_err(|err| {
        invalid_field("settings", "malformed", format!("实例设置格式无效：{err}"))
    })?;
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    let settings = VersionSettings::from(dto);
    petalfall
        .set_instance_settings(id, &settings)
        .await
        .map_err(instance_error)?;
    Ok(settings.into())
}

/// 读取实例的启动前后命令与环境变量；没设过时为默认值（两条命令为 null、等启动前命令执行完、没有变量）。
#[tauri::command]
pub async fn get_launch_hooks(
    id: String,
    facade: State<'_, Facade>,
) -> Result<LaunchHooksDto, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall
        .launch_hooks(&id)
        .await
        .map_err(instance_error)?
        .into())
}

/// 整份写入实例的启动前后命令与环境变量并返回写下的内容。字段缺失或多出报 `invalid_argument`（detail.field
/// 为 hooks）；取值不合法报 `invalid_argument`，detail.field 为 pre_launch、post_exit 或 env，detail.reason 是原文；
/// 文件不变。占用与写实例设置相同。游戏运行中可以写，退出后命令按游戏退出那一刻的文件执行。
#[tauri::command]
pub async fn set_launch_hooks(
    id: String,
    hooks: Value,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<LaunchHooksDto, CommandError> {
    let dto: LaunchHooksDto = serde_json::from_value(hooks).map_err(|err| {
        invalid_field("hooks", "malformed", format!("启动前后命令格式无效：{err}"))
    })?;
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(&id, InstanceActivity::Modifying)?;
    let hooks = LaunchHooks::from(dto);
    petalfall
        .set_launch_hooks(&id, &hooks)
        .await
        .map_err(instance_error)?;
    Ok(hooks.into())
}

/// 把本机一张图片导入成卡面背景（slot 为 background，同时把 background 设为 image）或封面方块（block），
/// 返回写下的设置；被换下的旧图随之删掉。slot 不认识、path 不是绝对路径，或图片读不了、超过 20 MB、
/// 不是 PNG/JPEG/WebP、解不开（含边长超过 8192）时报 `invalid_argument`，detail.field 指出是哪一项，
/// detail.reason 为原因码；设置不变。与写设置同一把占用：改名、删除、新建、补全进行中报 `instance_busy`。
#[tauri::command]
pub async fn import_cover_image(
    id: String,
    slot: String,
    path: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<InstanceSettingsDto, CommandError> {
    import_cover_image_with(&facade, &locks, &id, &slot, &path).await
}

pub(crate) async fn import_cover_image_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    slot: &str,
    path: &str,
) -> Result<InstanceSettingsDto, CommandError> {
    let slot: CoverImageSlot = serde_json::from_value(json!(slot))
        .map_err(|_| invalid_field("slot", "unknown", format!("无法识别的卡面图片位置：{slot}")))?;
    let source = Path::new(path);
    // 路径来自系统选择文件对话框；相对路径会按启动器进程的当前目录解析，读到的不是玩家选的那张。
    if !source.is_absolute() {
        return Err(invalid_field(
            "path",
            "not_absolute",
            format!("图片路径须是绝对路径：{path}"),
        ));
    }
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    Ok(petalfall
        .import_cover_image(id, slot, source)
        .await
        .map_err(instance_error)?
        .into())
}

/// 实例的资源包、光影包与存档（从实例运行时的工作目录读）。
#[tauri::command]
pub async fn list_instance_content(
    id: String,
    facade: State<'_, Facade>,
) -> Result<InstanceContentDto, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(content_dto(
        petalfall
            .instance_content(&id)
            .await
            .map_err(instance_error)?,
    ))
}

// ---------------------------------------------------------------- 侧栏固定

/// 侧栏固定的实例（按顺序），已不存在或不在实例库里的不返回。确认已不在游戏目录里的固定项顺带从配置里去掉并落盘，
/// 否则之后新建或导入的同名实例一出现就是固定的；游戏目录这一刻读不到时照常报错，配置不动（规则见
/// `Petalfall::read_sidebar_pins`）。
#[tauri::command]
pub async fn get_sidebar_pins(facade: State<'_, Facade>) -> Result<Vec<String>, CommandError> {
    get_sidebar_pins_with(&facade).await
}

pub(crate) async fn get_sidebar_pins_with(facade: &Facade) -> Result<Vec<String>, CommandError> {
    let pins = facade
        .snapshot()
        .await
        .read_sidebar_pins()
        .await
        .map_err(instance_error)?;
    if !pins.gone.is_empty() {
        let pruned = facade
            .update_if_changed(|petalfall| petalfall.prune_sidebar_pins(&pins))
            .await?;
        if pruned {
            tracing::info!(gone = ?pins.gone, "侧栏固定里已不在游戏目录里的实例从配置里去掉了");
        } else {
            tracing::debug!(gone = ?pins.gone, "读完之后固定列表或游戏目录变了，这次不去掉");
        }
    }
    Ok(pins.shown)
}

/// 整份设置侧栏固定列表并落盘，返回写下的列表。超过 5 个、重复或含不存在的实例报 `invalid_argument`，
/// detail.reason 为 too_many / duplicate / not_found，detail.id 为出问题的实例。校验完、写入前切换了游戏目录报
/// `game_dir_changed`，什么都不写。
#[tauri::command]
pub async fn set_sidebar_pins(
    pins: Vec<String>,
    facade: State<'_, Facade>,
) -> Result<Vec<String>, CommandError> {
    set_sidebar_pins_with(&facade, pins).await
}

pub(crate) async fn set_sidebar_pins_with(
    facade: &Facade,
    pins: Vec<String>,
) -> Result<Vec<String>, CommandError> {
    let snapshot = facade.snapshot().await;
    write_sidebar_pins(facade, &snapshot, pins).await
}

/// 在快照 `snapshot` 上校验 `pins`，再写进门面。校验扫的是快照那一刻的游戏目录，这期间切换了目录的话，这份列表说的是
/// 原目录里的实例，照样写进来就成了新目录的固定，新目录原来的固定被冲掉，所以写入时核对（[`ensure_checked_game_dir`]）。
async fn write_sidebar_pins(
    facade: &Facade,
    snapshot: &Petalfall,
    pins: Vec<String>,
) -> Result<Vec<String>, CommandError> {
    snapshot
        .validate_sidebar_pins(&pins)
        .await
        .map_err(instance_error)?;
    let checked_in = snapshot.game_dir();
    facade
        .update(|petalfall| {
            ensure_checked_game_dir(petalfall, checked_in)?;
            petalfall.set_sidebar_pins(pins.clone());
            Ok::<_, CommandError>(())
        })
        .await?;
    Ok(pins)
}

/// 在快照上校验过的配置写入，换进门面之前的核对：校验时的游戏目录 `checked_in` 此刻已不是当前目录就报
/// `game_dir_changed`（detail 同任务命令的核对），什么都不写。切换目录之后前端会重读，照当前目录再操作一次就能成。
fn ensure_checked_game_dir(petalfall: &Petalfall, checked_in: &Path) -> Result<(), CommandError> {
    let current = petalfall.game_dir();
    if same_path(checked_in, current) {
        return Ok(());
    }
    Err(CommandError::new(
        code::GAME_DIR_CHANGED,
        format!(
            "游戏目录已切换（原为 {}，当前为 {}）。本次更改未保存，请在当前目录中重新操作",
            checked_in.display(),
            current.display()
        ),
    )
    .with_detail(json!({
        "expected": checked_in.display().to_string(),
        "current": current.display().to_string(),
    })))
}

/// 新建或导入把实例 `name` 建在了游戏目录 `game_dir` 里：去掉配置在那个目录名下与它同名的旧固定（见
/// `Petalfall::forget_namesake_pins`），否则在落樱之外删掉的同名旧实例的固定落到新实例上，它一出现就是固定的。
///
/// 只在实例目录确实由这次建出来之后调用：建目录成功说明游戏目录读得到、名字下原本什么都没有。游戏目录这一刻读不到时建目录
/// 先失败，固定不动。在任务结束时清而不是一建好就清：安装途中前端可能把手里还留着的那一项随整组固定写回来。
///
/// 落盘失败只记日志：实例本身已经建好，返回给前端的是新建或导入本身的结局，固定没去掉的后果只是新实例显示为已固定。
pub(crate) async fn drop_namesake_pins(
    facade: &Facade,
    game_dir: &Path,
    name: &str,
    task_id: &str,
) {
    match facade
        .update_if_changed(|petalfall| petalfall.forget_namesake_pins(name, game_dir))
        .await
    {
        Ok(true) => tracing::info!(task_id, name, "配置里与新实例同名的旧固定去掉了"),
        Ok(false) => {}
        Err(err) => tracing::error!(
            task_id,
            name,
            error = %petalfall_base::error_with_causes(&err),
            "新实例已建好，配置里与它同名的旧固定没能去掉"
        ),
    }
}

// ---------------------------------------------------------------- 新建与补全

/// 新建实例：把原版 `id`（可选叠加加载器）安装为名为 `target_name` 的实例。长任务：进度经 core-event
/// 推送并带 `task_id`，可经 `cancel_task(taskId)` 取消，取消后实例目录整个删掉。
///
/// 名称不合法（含不分大小写重名）、加载器未知、Forge / NeoForge 没给版本号时报 `invalid_argument`
/// 或 `loader_version_not_found`，此时不登记任务。失败时实例目录保留并记下失败原因（列表里显示为
/// 未完成，可经 `repair_instance` 重试）。
///
/// `use_template`（前端传 `useTemplate`）为 true 时，装好后把默认设置补进实例，结果在出参的 `template`
/// 里。缺省按 false：旧任务表里重放的新建任务没有这个键，前端新入队的任务一律显式传。
///
/// `game_dir`（前端传 `gameDir`）是入队那一刻的游戏目录，当前目录已经不是它（切换目录后重试）就报
/// `game_dir_changed`，什么都不动。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn install_version(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    id: String,
    loader: Option<String>,
    loader_version: Option<String>,
    target_name: String,
    use_template: Option<bool>,
    optifine: Option<String>,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
) -> Result<InstallResultDto, CommandError> {
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = install_version_with(
        &facade,
        &tasks,
        &locks,
        &task_id,
        &game_dir,
        InstallArgs {
            mc_version: id,
            loader,
            loader_version,
            target_name,
            use_template: use_template.unwrap_or(false),
            optifine,
        },
        events.sink(),
    )
    .await;
    events.finish().await;
    crate::textures::refresh_on_success(&app, &outcome).await;
    outcome
}

/// `install_version` 的参数。
pub(crate) struct InstallArgs {
    pub mc_version: String,
    pub loader: Option<String>,
    pub loader_version: Option<String>,
    pub target_name: String,
    pub use_template: bool,
    /// 一起安装的 OptiFine 版本号；没有加载器时单独安装，加载器是 Forge 时放进 mods。
    pub optifine: Option<String>,
}

pub(crate) async fn install_version_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    args: InstallArgs,
    events: &EventSink,
) -> Result<InstallResultDto, CommandError> {
    let request = InstanceRequest {
        mc_version: args.mc_version,
        loader: args
            .loader
            .as_deref()
            .map(parse_loader_choice)
            .transpose()?,
        loader_version: args.loader_version,
        use_template: args.use_template,
        optifine: args.optifine,
    };
    request.validate()?;
    let name = args.target_name;
    let petalfall = facade.snapshot().await;
    // 先于查重与占名：换了目录时该报的是目录换了，而不是新目录里恰好重名或被占着。
    ensure_game_dir(&petalfall, game_dir)?;
    petalfall
        .check_new_instance_name(&name)
        .await
        .map_err(instance_error)?;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(&name, InstanceActivity::Installing)?;
    let task = tasks.register(task_id)?;
    let petalfall = petalfall
        .with_cancel(task.token().clone())
        .with_pause(task.pause().clone());
    let marker = petalfall
        .create_instance_dir(&name, &request)
        .await
        .map_err(instance_error)?;
    let outcome = task
        .run(async {
            petalfall
                .install_instance(&name, &request, Some(events))
                .await
                .map_err(instance_error)
        })
        .await;
    // 不论成败：装失败、取消后没删掉的目录照样列在实例库里；删掉了的下面连选中一起清。按快照的目录清，理由同删除实例。
    drop_namesake_pins(facade, petalfall.game_dir(), &name, task_id).await;
    match outcome {
        Ok(outcome) => {
            petalfall
                .settle_instance_marker(&name, marker, MarkerSettlement::Succeeded)
                .await
                .map_err(instance_error)?;
            Ok(install_result_dto(outcome))
        }
        Err(err) if err.is_cancelled() => {
            match petalfall.abandon_instance(&name).await {
                // 目录删掉了，前端入队时选中的它、用户固定的它都得去掉，否则下次启动选中一个不存在的实例。
                // 按快照的目录清，理由同删除实例。清不掉只记日志：返回给前端的仍是取消本身。
                Ok(()) => {
                    if let Err(forget_err) = facade
                        .update_if_changed(|p| p.forget_moved_instance(&name, petalfall.game_dir()))
                        .await
                    {
                        tracing::error!(
                            task_id,
                            name,
                            error = %petalfall_base::error_with_causes(&forget_err),
                            "取消的新建实例已删掉，配置里对它的引用没能清掉"
                        );
                    }
                }
                Err(abandon_err) => {
                    tracing::warn!(name, error = %abandon_err, "取消后删除实例目录失败，改为记下已取消");
                    settle_quietly(&petalfall, &name, marker, MarkerSettlement::Cancelled).await;
                }
            }
            Err(err)
        }
        Err(err) => {
            settle_quietly(&petalfall, &name, marker, failed(&err)).await;
            Err(err)
        }
    }
}

/// 补全实例：新建没装完的照当初的内容重装，其余按现有版本 JSON 补齐缺失文件。长任务，可取消；
/// 结局写进未完成标记（成功即清除）。
///
/// `reinstall_loader`（前端传 `reinstallLoader`）为 true 时把版本 JSON 里读出的加载器原样重装一遍，版本号、
/// Mod、配置与存档不变；读不出能原样装回的内容时报 `instance_failed`。占用与补全相同。缺省按 false：
/// 旧任务表里重放的补全任务没有这个键。
///
/// `game_dir`（前端传 `gameDir`）是入队那一刻的游戏目录，当前目录已经不是它（切换目录后重试）就报
/// `game_dir_changed`，什么都不动。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn repair_instance(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    id: String,
    reinstall_loader: Option<bool>,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
) -> Result<RepairResultDto, CommandError> {
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = if reinstall_loader.unwrap_or(false) {
        reinstall_loader_with(
            &facade,
            &tasks,
            &locks,
            &task_id,
            &game_dir,
            &id,
            events.sink(),
        )
        .await
    } else {
        repair_instance_with(
            &facade,
            &tasks,
            &locks,
            &task_id,
            &game_dir,
            &id,
            events.sink(),
        )
        .await
    };
    events.finish().await;
    crate::textures::refresh_on_success(&app, &outcome).await;
    outcome
}

pub(crate) async fn repair_instance_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    id: &str,
    events: &EventSink,
) -> Result<RepairResultDto, CommandError> {
    run_repair(facade, tasks, locks, task_id, game_dir, id, false, events).await
}

pub(crate) async fn reinstall_loader_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    id: &str,
    events: &EventSink,
) -> Result<RepairResultDto, CommandError> {
    run_repair(facade, tasks, locks, task_id, game_dir, id, true, events).await
}

#[allow(clippy::too_many_arguments)]
async fn run_repair(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    id: &str,
    reinstall_loader: bool,
    events: &EventSink,
) -> Result<RepairResultDto, CommandError> {
    let petalfall = facade.snapshot().await;
    // 先于占锁：换了目录时该报的是目录换了，而不是新目录里同名实例或它的基底在忙。
    ensure_game_dir(&petalfall, game_dir)?;
    // 传统布局的加载器实例把客户端 jar 与 natives 补进继承链根的目录：补全期间基底不能被删、改名、补全、移走或启动
    // （游戏映射着 natives，补到一半会报 IO 错误）。依赖检查只在删除、改名、移动动手那一刻扫一次，挡不住补全中途的这些操作。
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire_with_chain(id, InstanceActivity::Repairing, async {
            petalfall.repair_chain(id).await.map_err(instance_error)
        })
        .await?;
    let task = tasks.register(task_id)?;
    let petalfall = petalfall
        .with_cancel(task.token().clone())
        .with_pause(task.pause().clone());
    let begun = if reinstall_loader {
        petalfall.begin_loader_reinstall(id).await
    } else {
        petalfall.begin_repair(id).await
    };
    let (plan, marker) = begun.map_err(instance_error)?;
    let outcome = task
        .run(async {
            petalfall
                .repair_instance(id, &plan, Some(events))
                .await
                .map_err(instance_error)
        })
        .await;
    match outcome {
        Ok(outcome) => {
            petalfall
                .settle_instance_marker(id, marker, MarkerSettlement::Succeeded)
                .await
                .map_err(instance_error)?;
            Ok(repair_result_dto(outcome))
        }
        Err(err) => {
            let settlement = if err.is_cancelled() {
                MarkerSettlement::Cancelled
            } else {
                failed(&err)
            };
            settle_quietly(&petalfall, id, marker, settlement).await;
            Err(err)
        }
    }
}

pub(crate) fn failed(err: &CommandError) -> MarkerSettlement {
    MarkerSettlement::Failed(MarkerError {
        code: err.code.to_owned(),
        message: err.message.clone(),
    })
}

/// 失败与取消后记结局：这时要返回给前端的是任务本身的错误，记结局再失败只能留日志。
pub(crate) async fn settle_quietly(
    petalfall: &Petalfall,
    id: &str,
    marker: IncompleteMarker,
    settlement: MarkerSettlement,
) {
    if let Err(err) = petalfall
        .settle_instance_marker(id, marker, settlement)
        .await
    {
        tracing::error!(id, error = %err, "记录实例未完成标记失败");
    }
}

// ---------------------------------------------------------------- 新实例的默认设置

/// 默认设置（模板）的现状：有哪些文件、从哪个实例保存来的、配置里开没开。
#[tauri::command]
pub async fn template_info(facade: State<'_, Facade>) -> Result<TemplateInfoDto, CommandError> {
    template_info_with(&facade).await
}

pub(crate) async fn template_info_with(facade: &Facade) -> Result<TemplateInfoDto, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall
        .template_info()
        .await
        .map_err(instance_error)?
        .into())
}

/// 把实例工作目录里的 options.txt、服务器列表等设置文件存成默认设置，整份替换旧的，返回新的状态。
///
/// 只读实例，但改名、删除、新建、补全期间实例目录会被挪走，所以以「改动」占住实例；游戏运行中可以
/// 保存，读的是此刻磁盘上的文件。实例里一个设置文件都没有时报 `template_source_empty`。
#[tauri::command]
pub async fn save_instance_as_template(
    id: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<TemplateInfoDto, CommandError> {
    save_instance_as_template_with(&facade, &locks, &id).await
}

pub(crate) async fn save_instance_as_template_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
) -> Result<TemplateInfoDto, CommandError> {
    // 先于占锁校验：不安全的 id 不该在互斥表里留下一行，报错形状与门面的 InvalidId 相同。
    if !is_safe_instance_id(id) {
        return Err(CoreError::from(InstanceError::InvalidId { id: id.to_owned() }).into());
    }
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    Ok(petalfall
        .save_template_from_instance(id)
        .await
        .map_err(instance_error)?
        .into())
}

/// 清除默认设置；本来就没有也算成功。返回清除后的状态。
#[tauri::command]
pub async fn clear_template(facade: State<'_, Facade>) -> Result<TemplateInfoDto, CommandError> {
    clear_template_with(&facade).await
}

pub(crate) async fn clear_template_with(facade: &Facade) -> Result<TemplateInfoDto, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall
        .clear_template()
        .await
        .map_err(instance_error)?
        .into())
}

// ---------------------------------------------------------------- 删除与改名

/// 删除前的预览：会一起删掉的存档、占用空间、依赖它的实例、它此刻在做的事，以及留下来的存档备份在哪、
/// 有几份。
#[tauri::command]
pub async fn preview_instance_deletion(
    id: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<DeletionPreviewDto, CommandError> {
    let petalfall = facade.snapshot().await;
    let preview = petalfall
        .deletion_preview(&id)
        .await
        .map_err(instance_error)?;
    Ok(preview_dto(preview, &locks, petalfall.game_dir()))
}

/// 把实例移入回收站，并从侧栏固定、当前选中与游玩记录里去掉它。实例在忙报 `instance_busy`，被依赖报
/// `instance_has_dependents`；目录已不在时只清引用与记录、返回 `existed: false`。目录与引用都已清掉、
/// 只有游玩记录没清成时报 `play_records_failed`。
#[tauri::command]
pub async fn delete_instance(
    app: AppHandle,
    id: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<DeleteOutcomeDto, CommandError> {
    let outcome = delete_instance_with(&facade, &locks, &id, RecycleBin).await;
    crate::textures::refresh_on_success(&app, &outcome).await;
    outcome
}

pub(crate) async fn delete_instance_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    disposer: impl Disposer + 'static,
) -> Result<DeleteOutcomeDto, CommandError> {
    let snapshot = facade.snapshot().await;
    let _guard = locks
        .in_dir(snapshot.game_dir())
        .acquire(id, InstanceActivity::Deleting)?;
    let existed = snapshot
        .delete_instance_files(id, disposer)
        .await
        .map_err(instance_error)?;
    // 目录已不在（重复删除、在启动器外删掉）时也清：残留的记录会被之后新建的同名实例继承。
    let records = snapshot.forget_play_records(id).await;
    // 按快照的目录清：删除途中切换了当前目录的话，当前配置里同名的固定与选中是新目录里另一个实例的。
    let refs = facade
        .update_if_changed(|petalfall| petalfall.forget_moved_instance(id, snapshot.game_dir()))
        .await;
    follow_up(refs, records, |err| {
        play_records_failed(err, "实例已删除", json!({ "id": id }))
    })?;
    Ok(DeleteOutcomeDto { existed })
}

/// 目录操作完成后的两步收尾：配置里的侧栏固定与当前选中、游玩记录。两步互不拦着，一步失败另一步照做：
/// 记录没跟上就不改引用的话，侧栏固定与当前选中会一直指着已经不在的实例，重试也只会报实例不存在。
/// 两步都失败时报引用的错误（界面上看得见的是它），记录的错误留在日志里，门面已记下待补。
/// 改名还有第三路（存档备份），见 [`follow_up_backups`]。
fn follow_up(
    refs: Result<bool, CoreError>,
    records: petalfall_core::Result<()>,
    records_failed: impl FnOnce(CoreError) -> CommandError,
) -> Result<(), CommandError> {
    match (refs, records) {
        (Ok(_), Ok(())) => Ok(()),
        (Ok(_), Err(err)) => Err(records_failed(err)),
        (Err(refs), Ok(())) => Err(refs.into()),
        (Err(refs), Err(records)) => {
            tracing::error!(error = %records, "游玩记录也没能跟着改，已记下待补");
            Err(refs.into())
        }
    }
}

/// 改名、删除本身已经做完、只差游玩记录：单独成码，前端照成功处理（刷新列表、迁移界面状态）再提示。
fn play_records_failed(err: CoreError, done: &str, extra: Value) -> CommandError {
    let mut mapped = CommandError::from(err);
    mapped.code = code::PLAY_RECORDS_FAILED;
    mapped.message = format!("{done}，但游玩记录未能同步更新：{}", mapped.message);
    merge_detail(&mut mapped, extra);
    mapped
}

/// 改名收尾的第三路：存档备份目录跟着挪。与前两路互不拦着；只差它没挪成时报 `world_backups_not_moved`，
/// 前两路也有失败时报前两路的错误（侧栏、列表与统计是界面上马上看得见的），备份的错误只进日志。
fn follow_up_backups(
    earlier: Result<(), CommandError>,
    backups: petalfall_core::Result<()>,
    not_moved: impl FnOnce(CoreError) -> CommandError,
) -> Result<(), CommandError> {
    match (earlier, backups) {
        (Ok(()), Ok(())) => Ok(()),
        (Ok(()), Err(err)) => Err(not_moved(err)),
        (Err(earlier), Ok(())) => Err(earlier),
        (Err(earlier), Err(backups)) => {
            tracing::error!(error = %backups, "存档备份也没能跟着改名");
            Err(earlier)
        }
    }
}

/// 改名已经做完、只差存档备份：单独成码，前端照成功处理（`renamed_to` 读 detail）再提示备份还留在旧名下。
/// detail.path 是留在旧名下的备份目录，覆盖下层错误自带的 path：用户要去的是那里。
fn world_backups_not_moved(
    err: CoreError,
    id: &str,
    new_name: &str,
    left_behind: &Path,
) -> CommandError {
    let mut mapped = CommandError::from(err);
    mapped.code = code::WORLD_BACKUPS_NOT_MOVED;
    mapped.message = format!(
        "实例已重命名为「{new_name}」，但存档备份未能随之移动：{}",
        mapped.message
    );
    merge_detail(
        &mut mapped,
        json!({
            "id": id,
            "renamed_to": new_name,
            "path": left_behind.display().to_string(),
        }),
    );
    mapped
}

/// 实例改名：目录、版本 JSON（文件名与 id）、jar、natives、游玩记录、存档备份、侧栏固定与当前选中一起改。
/// 新名字按命名规则校验（报 `invalid_argument`，detail.rule 为规则码）；实例在忙报 `instance_busy`。
/// 目录与引用都已改好、只有游玩记录没跟上时报 `play_records_failed`，只有存档备份没跟上时报
/// `world_backups_not_moved`，两者的 detail.renamed_to 都是新名字。
#[tauri::command]
pub async fn rename_instance(
    app: AppHandle,
    id: String,
    new_name: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<RenameOutcomeDto, CommandError> {
    let outcome = rename_instance_with(&facade, &locks, &id, &new_name).await;
    crate::textures::refresh_on_success(&app, &outcome).await;
    outcome
}

pub(crate) async fn rename_instance_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    new_name: &str,
) -> Result<RenameOutcomeDto, CommandError> {
    let snapshot = facade.snapshot().await;
    let locks = locks.in_dir(snapshot.game_dir());
    let _old = locks.acquire(id, InstanceActivity::Renaming)?;
    // 新名字也要占住：改名进行中，别的命令不能抢先用这个名字新建实例。只改大小写时是同一个键。
    let _new = if lock_key(id) == lock_key(new_name) {
        None
    } else {
        Some(locks.acquire(new_name, InstanceActivity::Renaming)?)
    };
    // 备份没挪成时要告诉用户它留在哪：改名之前按旧名算好，此时还没有动任何东西。
    let old_backups = snapshot.instance_backups_dir(id).map_err(instance_error)?;
    snapshot
        .rename_instance_files(id, new_name)
        .await
        .map_err(instance_error)?;
    // 游玩记录以实例 id 为键，不跟着挪的话改名后的实例在列表与统计里就成了从没玩过。
    let records = snapshot.rename_play_records(id, new_name).await;
    // 备份按实例 id 分目录放，不跟着挪的话改名后的实例就看不到改名前的备份。
    let backups = snapshot.rename_world_backups(id, new_name).await;
    // 按快照的目录改，理由同删除。
    let refs = facade
        .update_if_changed(|petalfall| {
            petalfall.rename_moved_instance_refs(id, new_name, snapshot.game_dir())
        })
        .await;
    let earlier = follow_up(refs, records, |err| {
        play_records_failed(
            err,
            &format!("实例已重命名为「{new_name}」"),
            json!({ "id": id, "renamed_to": new_name }),
        )
    });
    follow_up_backups(earlier, backups, |err| {
        world_backups_not_moved(err, id, new_name, &old_backups)
    })?;
    Ok(RenameOutcomeDto {
        id: new_name.to_owned(),
    })
}

// ---------------------------------------------------------------- 移到其他游戏目录

/// 把实例从当前游戏目录移到 `target` 前的预检，不写盘、不占实例：要搬多少、目标盘够不够、有没有拦着的问题。
/// `target` 可以是还没记录、甚至还不存在的文件夹；不是绝对路径或含 `!` 时报 `invalid_game_directory`。
#[tauri::command]
pub async fn preview_instance_move(
    id: String,
    target: String,
    facade: State<'_, Facade>,
) -> Result<MovePreviewDto, CommandError> {
    preview_instance_move_with(&facade, &id, &target).await
}

pub(crate) async fn preview_instance_move_with(
    facade: &Facade,
    id: &str,
    target: &str,
) -> Result<MovePreviewDto, CommandError> {
    let target = validate_game_dir(target)?;
    let snapshot = facade.snapshot().await;
    let preview = snapshot
        .preview_instance_move(id, &target)
        .await
        .map_err(instance_error)?;
    Ok(move_preview_dto(
        preview,
        snapshot.game_directory_name(&target),
        snapshot.is_known_game_directory(&target),
    ))
}

/// 把实例从 `source` 移到 `target`：实例目录、存档备份与游玩记录跟过去，目标缺的库、资源与基底版本从原目录
/// 补过去；原目录里的侧栏固定与当前选中去掉，目标还没记录时记进游戏目录列表。长任务：进度经 core-event 推送并带
/// `task_id`，提交开始之前可经 `cancel_task(taskId)` 取消，之后不再理会取消、照常成功返回。
///
/// `source` 是发起时实例所在的游戏目录（入队那一刻的当前目录）。同名实例在别的游戏目录里是另一个实例：执行时
/// 当前目录已经不是它（切换目录后重试）就报 `instance_move_blocked`，detail.blocker 为 `source_changed`，什么都不动。
///
/// 实例在忙报 `instance_busy`；执行前重新预检有拦着的问题报 `instance_move_blocked`（detail.blocker 同预检
/// 的一项）；跨盘复制读回比对不上报 `instance_move_verify_failed`，已回滚、原件没动。文件已经移好、只是配置没能
/// 落盘时照常成功返回，follow_ups 带一项 config：这时原目录的固定与选中还在、目标也没记进列表（registered 为
/// false），下次启动收尾时补上。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn move_instance(
    app: AppHandle,
    task_id: String,
    id: String,
    source: String,
    target: String,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
) -> Result<MoveOutcomeDto, CommandError> {
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = move_instance_with(
        &facade,
        &tasks,
        &locks,
        &task_id,
        MoveArgs {
            id: &id,
            source: &source,
            target: &target,
        },
        events.sink(),
    )
    .await;
    events.finish().await;
    crate::textures::refresh_on_success(&app, &outcome).await;
    outcome
}

/// `move_instance` 的参数，两个目录还没校验。
pub(crate) struct MoveArgs<'a> {
    pub id: &'a str,
    pub source: &'a str,
    pub target: &'a str,
}

pub(crate) async fn move_instance_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    args: MoveArgs<'_>,
    events: &EventSink,
) -> Result<MoveOutcomeDto, CommandError> {
    let source = validate_game_dir(args.source)?;
    let target = validate_game_dir(args.target)?;
    let id = args.id;
    let snapshot = facade.snapshot().await;
    // 基底的版本 JSON 与客户端 jar 要补到目标里：移动期间基底不能被删、改名、补全、移走或启动（启动会补写客户端 jar）。
    // 只读这两样，基底的游戏已经在跑时照样能移（见 `Hold::admits`）。
    let _guard = locks
        .in_dir(snapshot.game_dir())
        .acquire_with_chain(id, InstanceActivity::Moving, async {
            snapshot.inheritance_chain(id).await.map_err(instance_error)
        })
        .await?;
    // 目标目录里的同名实例也占住：提交之后到收尾做完之前，实例已经在目标里，切到目标目录的玩家不能改名、删除它，
    // 也不能抢先用这个名字新建实例。目标就是当前目录时不另占，留给预检报 same_directory。
    let _arrival = if same_path(&target, snapshot.game_dir()) {
        None
    } else {
        Some(
            locks
                .in_dir(&target)
                .acquire(id, InstanceActivity::Moving)?,
        )
    };
    let task = tasks.register(task_id)?;
    let petalfall = snapshot.with_cancel(task.token().clone());
    // 不走 TaskHandle::run：门面在提交开始前自己看令牌，提交一旦开始就要做完；宽限期满丢弃 future 只是不再等它，
    // 后台线程照样把目录挪过去，用户却收到「已取消」，实例也放开了，配置里的引用更没人去改。
    let outcome = petalfall
        .move_instance_files(
            &MoveRequest {
                id: id.to_owned(),
                source_game_dir: source,
                target_game_dir: target,
            },
            Some(events.clone()),
        )
        .await
        .map_err(instance_error)?;
    let (refs, saved) = settle_move_refs(facade, &outcome).await;
    let mut follow_ups: Vec<MoveFollowUpDto> = outcome
        .follow_ups
        .into_iter()
        .map(move_follow_up_dto)
        .collect();
    // 文件已经在目标里、原件已删，报错只会让玩家以为没移成；配置等启动收尾补，这里如实告诉他差了哪一步。
    let registered = match saved {
        Ok(()) => refs.registered,
        Err(err) => {
            let reason = MoveFollowUpReason::from(&err);
            tracing::warn!(id = outcome.id, %reason, "实例已移好，配置没存上，下次启动补");
            follow_ups.push(MoveFollowUpDto::Config { reason });
            false
        }
    };
    Ok(MoveOutcomeDto {
        id: outcome.id,
        source: outcome.source_game_dir.display().to_string(),
        target: outcome.target_game_dir.display().to_string(),
        target_name: refs.target_name,
        registered,
        follow_ups,
    })
}

/// 一次提交了的移动改在配置上的结果。
struct MovedRefs {
    changed: bool,
    /// 目标不在游戏目录列表里、这次要记进去。
    registered: bool,
    target_name: String,
}

/// 移动提交后改配置：`forget_source_refs` 为真才去掉原目录里对实例的引用，为假时原目录里此后又有了同名的新实例，
/// 那些固定与选中是新实例的；目标还不在游戏目录列表里就以推出的名字记进去，否则移过去的实例在哪个列表里都找不到。
/// 在门面的可变副本上现场判断，不用开工时的快照：移动期间玩家可能切换了当前目录，甚至切到了目标。
fn apply_move_refs(petalfall: &mut Petalfall, outcome: &MoveOutcome) -> MovedRefs {
    let forgot = outcome.forget_source_refs
        && petalfall.forget_moved_instance(&outcome.id, &outcome.source_game_dir);
    let target = &outcome.target_game_dir;
    let registered = !petalfall.is_known_game_directory(target);
    let target_name = petalfall.game_directory_name(target);
    if registered {
        petalfall.add_game_directory(target_name.clone(), target);
    }
    MovedRefs {
        changed: forgot || registered,
        registered,
        target_name,
    }
}

/// 把提交了的移动落到配置上，存好了（或本来就不用改）才确认。存不上时不确认：移动日志留着，下次启动收尾再交出
/// Completed，照这里再做一遍。返回改动与存盘的结果；存盘失败时门面没换进改动，`registered` 不作数。
async fn settle_move_refs(
    facade: &Facade,
    outcome: &MoveOutcome,
) -> (MovedRefs, Result<(), CoreError>) {
    let mut applied = None;
    let saved = facade
        .update_if_changed(|petalfall| {
            let refs = apply_move_refs(petalfall, outcome);
            let changed = refs.changed;
            applied = Some(refs);
            changed
        })
        .await;
    let applied = applied.expect("update_if_changed 总会调用改动闭包");
    if saved.is_ok() {
        confirm_move(facade, outcome).await;
    }
    (applied, saved.map(drop))
}

/// 确认失败只记日志：配置已经存好，日志留着的话下次启动收尾再交出一次 Completed，按同样的口径再改一遍不会多改。
async fn confirm_move(facade: &Facade, outcome: &MoveOutcome) {
    let confirmed = facade
        .snapshot()
        .await
        .confirm_instance_move(&outcome.token)
        .await;
    if let Err(err) = confirmed {
        tracing::warn!(
            id = outcome.id,
            token = outcome.token,
            error = %petalfall_base::error_with_causes(&err),
            "移动的配置已存好，日志没删掉，下次启动再确认"
        );
    }
}

/// 启动时在后台收尾上次中断的移动。
pub fn recover_moves_in_background(app: &AppHandle) {
    use tauri::Manager;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        recover_moves(&app.state::<Facade>()).await;
    });
}

/// 结论与失败都只进日志：这时还没有界面能提示，而移动日志留着，下次启动会再收一次；为它拦住启动的话，
/// 启动器就打不开了。
pub(crate) async fn recover_moves(facade: &Facade) {
    let recoveries = match facade.snapshot().await.recover_instance_moves().await {
        Ok(recoveries) => recoveries,
        Err(err) => {
            tracing::error!(error = %err, "收尾中断的实例移动失败，下次启动再试");
            return;
        }
    };
    for recovery in recoveries {
        settle_move_recovery(facade, recovery).await;
    }
}

/// 只有 Completed 改配置并确认，照正常移动的口径：命令当时没能把配置存好并确认（中途退出了，或配置存不上）。
async fn settle_move_recovery(facade: &Facade, recovery: MoveRecovery) {
    match recovery {
        MoveRecovery::RolledBack {
            id,
            source_game_dir,
            target_game_dir,
        } => tracing::info!(
            id,
            source = %source_game_dir.display(),
            target = %target_game_dir.display(),
            "中断的实例移动已回滚，实例留在原游戏目录"
        ),
        MoveRecovery::Completed(outcome) => {
            let (refs, saved) = settle_move_refs(facade, &outcome).await;
            match saved {
                Ok(()) => tracing::info!(
                    id = outcome.id,
                    source = %outcome.source_game_dir.display(),
                    target = %outcome.target_game_dir.display(),
                    forget_source_refs = outcome.forget_source_refs,
                    registered = refs.registered,
                    follow_ups = ?outcome.follow_ups,
                    "中断的实例移动已补完"
                ),
                Err(err) => tracing::error!(
                    id = outcome.id,
                    source = %outcome.source_game_dir.display(),
                    target = %outcome.target_game_dir.display(),
                    error = %petalfall_base::error_with_causes(&err),
                    "中断的实例移动已补完，但配置没能保存，下次启动再补"
                ),
            }
        }
        // 配置在确认的那一次已经存好；再改的话，原目录里此后新建的同名实例会被摘掉固定与选中。
        MoveRecovery::Settled {
            id,
            source_game_dir,
            target_game_dir,
        } => tracing::info!(
            id,
            source = %source_game_dir.display(),
            target = %target_game_dir.display(),
            "中断的实例移动早已迁完，这次清掉了残留"
        ),
        MoveRecovery::Deferred { id, reason } => {
            tracing::warn!(id, reason, "中断的实例移动这次收不了尾，下次启动再试")
        }
    }
}

// ---------------------------------------------------------------- 新建页的元数据

/// 版本清单，每个版本附带可安装的加载器。断网时退回上次的缓存，并给出缓存时刻与原因。
#[tauri::command]
pub async fn list_manifest(facade: State<'_, Facade>) -> Result<ManifestDto, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(manifest_dto(petalfall.manifest_overview().await?))
}

/// 某加载器对某游戏版本的全部可用版本，新的在前。
#[tauri::command]
pub async fn list_loader_versions(
    loader: String,
    mc_version: String,
    facade: State<'_, Facade>,
) -> Result<Vec<LoaderVersionDto>, CommandError> {
    let choice = parse_loader_choice(&loader)?;
    let petalfall = facade.snapshot().await;
    Ok(petalfall
        .list_loader_versions(choice, &mc_version)
        .await?
        .into_iter()
        .map(|v| LoaderVersionDto {
            version: v.version,
            stable: v.stable,
        })
        .collect())
}

/// 某游戏版本能安装的 OptiFine 正式版，新的在前。给了 `forge_version` 时附上每一版能否与这个 Forge 版本一起安装。
/// 断网时退回上次的缓存，没有缓存时报错。
#[tauri::command]
pub async fn list_optifine_builds(
    mc_version: String,
    forge_version: Option<String>,
    facade: State<'_, Facade>,
) -> Result<Vec<OptiFineBuildDto>, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall
        .list_optifine_builds(&mc_version)
        .await?
        .into_iter()
        .map(|build| OptiFineBuildDto {
            forge_fit: forge_version
                .as_deref()
                .map(|forge| match build.forge.fit(forge) {
                    ForgeFit::Fits => ForgeFitDto::Fits,
                    ForgeFit::NeedsNewer => ForgeFitDto::NeedsNewer,
                    ForgeFit::Unsupported => ForgeFitDto::Unsupported,
                }),
            edition: build.edition,
        })
        .collect())
}

/// 新建这个游戏版本的实例需要的 Java 主版本。
#[tauri::command]
pub async fn required_java(
    mc_version: String,
    facade: State<'_, Facade>,
) -> Result<u32, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall.required_java(&mc_version).await?)
}

/// 新建这个游戏版本的实例要的 Java 主版本与全新下载体积。版本清单不带这两项，每个版本取一次
/// 版本 JSON 后在进程内缓存，版本列表按选中行逐个查询即可。
#[tauri::command]
pub async fn version_requirements(
    mc_version: String,
    facade: State<'_, Facade>,
) -> Result<VersionRequirementsDto, CommandError> {
    let petalfall = facade.snapshot().await;
    let requirements = petalfall.version_requirements(&mc_version).await?;
    Ok(VersionRequirementsDto {
        java_major: requirements.java_major,
        download_bytes: requirements.download_bytes,
    })
}

// ---------------------------------------------------------------- 打开文件夹

/// 用系统文件管理器打开一个文件夹。`target`：
/// - `game_dir`：游戏目录（不需要 `id`）；
/// - `data_dir`：启动器数据目录（配置、凭据、任务表所在，不需要 `id`）；
/// - `launcher_logs`：启动器自己的日志目录 `<数据目录>/logs`（不需要 `id`）；
/// - `instance`：实例目录 `versions/<id>`；
/// - `mods` / `saves` / `resourcepacks` / `shaderpacks` / `logs` / `screenshots`：实例工作目录下的子目录，
///   不存在时先建出来；建目录期间占住实例，改名、删除进行中报 `instance_busy`，免得按旧路径建出空目录；
/// - `world`：工作目录下 `saves/<world>`，必须已存在；
/// - `world_datapacks`：这个存档的 `datapacks` 文件夹，存档必须已存在，文件夹不存在时与工作子目录一样占住实例建出来。
///
/// 路径一律在这里按实例 id 解析，前端不传路径。
#[tauri::command]
pub async fn open_folder(
    app: AppHandle,
    target: String,
    id: Option<String>,
    world: Option<String>,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<(), CommandError> {
    let path = folder_path(&facade, &locks, &target, id.as_deref(), world.as_deref()).await?;
    let text = path.to_str().ok_or_else(|| {
        CommandError::new(code::OPEN_FAILED, "文件夹路径含无法表示的字符")
            .with_detail(json!({ "path": path.display().to_string() }))
    })?;
    tracing::info!(path = text, "打开文件夹");
    app.opener().open_path(text, None::<&str>).map_err(|err| {
        tracing::warn!(path = text, error = %err, "打开文件夹失败");
        CommandError::new(code::OPEN_FAILED, format!("打开文件夹失败：{err}"))
            .with_detail(json!({ "path": text }))
    })
}

/// 这次运行里导出存档、导出整合包、导出诊断包写成的文件（managed state）。「打开所在文件夹」只放行这些与存档备份区里的路径。
/// 只在进程内有意义：重启后导出完成的通知已经不在，没有入口再要求定位它们。
#[derive(Default)]
pub struct ExportedFiles(Mutex<HashSet<PathBuf>>);

impl ExportedFiles {
    pub fn record(&self, path: &Path) {
        self.0
            .lock()
            .expect("导出记录的锁已中毒")
            .insert(path.to_path_buf());
    }

    fn contains(&self, path: &Path) -> bool {
        self.0.lock().expect("导出记录的锁已中毒").contains(path)
    }
}

/// 在系统文件管理器里定位并选中一个启动器自己产出的文件或文件夹：当前游戏目录存档备份区里的路径（备份列表给的
/// 目录、改名后没挪过来的旧备份目录），或这次运行里导出存档、导出整合包、导出诊断包写成的文件。别的路径报 `invalid_argument`
/// （detail.reason 为 `relative` 或 `not_launcher_output`），系统打不开报 `open_failed`。
///
/// opener 插件的 reveal_item_in_dir 不受路径范围约束，授予前端的话，页面里注入的脚本就能让资源管理器定位到任意
/// 路径；所以前端不拿那条权限，改由这里按白名单放行。
#[tauri::command]
pub async fn reveal_in_folder(
    app: AppHandle,
    path: String,
    facade: State<'_, Facade>,
    exports: State<'_, ExportedFiles>,
) -> Result<(), CommandError> {
    let backups_root = facade.snapshot().await.world_backups_root();
    let target = reveal_target(&path, &backups_root, &exports)?;
    tracing::info!(path = %target.display(), "在文件管理器里定位");
    app.opener().reveal_item_in_dir(&target).map_err(|err| {
        tracing::warn!(path = %target.display(), error = %err, "在文件管理器里定位失败");
        CommandError::new(code::OPEN_FAILED, format!("打开所在文件夹失败：{err}"))
            .with_detail(json!({ "path": path }))
    })
}

/// 定位目标是否是启动器自己产出的路径。导出写成的文件按记下的原样比；备份区里的按真实路径比，挡住 `..` 与
/// 链接绕出备份区。路径或备份区不在时它不可能在备份区里。
pub(crate) fn reveal_target(
    path: &str,
    backups_root: &Path,
    exports: &ExportedFiles,
) -> Result<PathBuf, CommandError> {
    let target = PathBuf::from(path);
    if !target.is_absolute() {
        return Err(invalid_field(
            "path",
            "relative",
            format!("要定位的路径必须是绝对路径：{path}"),
        ));
    }
    if exports.contains(&target) {
        return Ok(target);
    }
    let not_ours = || {
        invalid_field(
            "path",
            "not_launcher_output",
            format!(
                "只能定位{}生成的文件：{path}",
                petalfall_base::brand::APP_NAME
            ),
        )
    };
    let (Some(real), Some(root)) = (
        existing_real_path(&target)?,
        existing_real_path(backups_root)?,
    ) else {
        return Err(not_ours());
    };
    if real.starts_with(&root) {
        Ok(target)
    } else {
        Err(not_ours())
    }
}

/// 真实路径；路径不在为 None，别的读取错误照实上报。
fn existing_real_path(path: &Path) -> Result<Option<PathBuf>, CommandError> {
    match std::fs::canonicalize(path) {
        Ok(real) => Ok(Some(real)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(CommandError::from(petalfall_core::BaseError::Io {
            path: path.to_path_buf(),
            source,
        })),
    }
}

/// 工作目录下可直接打开的子目录。
const WORKING_SUBDIRS: [&str; 6] = [
    "mods",
    "saves",
    "resourcepacks",
    "shaderpacks",
    "logs",
    "screenshots",
];

pub(crate) async fn folder_path(
    facade: &Facade,
    locks: &InstanceLocks,
    target: &str,
    id: Option<&str>,
    world: Option<&str>,
) -> Result<PathBuf, CommandError> {
    let petalfall = facade.snapshot().await;
    let require_id =
        || id.ok_or_else(|| invalid_field("id", "missing", format!("打开 {target} 需要实例 id")));
    match target {
        "game_dir" => {
            let dir = petalfall.game_dir().to_path_buf();
            ensure_dir(&dir).await?;
            Ok(dir)
        }
        "data_dir" => {
            let dir = petalfall.data_dir().to_path_buf();
            ensure_dir(&dir).await?;
            Ok(dir)
        }
        "launcher_logs" => {
            let dir = petalfall.data_dir().join(crate::logging::LOGS_DIR);
            ensure_dir(&dir).await?;
            Ok(dir)
        }
        "instance" => Ok(petalfall
            .existing_instance_dir(require_id()?)
            .await
            .map_err(instance_error)?),
        "session_logs" => {
            let id = require_id()?;
            // 缺了要建出来：和工作子目录一样先占住实例，不然可能建进正在改名或删除的目录，留下一个空壳
            let _guard = locks
                .in_dir(petalfall.game_dir())
                .acquire(id, InstanceActivity::Modifying)?;
            let dir = petalfall
                .session_logs_dir(id)
                .await
                .map_err(instance_error)?;
            ensure_dir(&dir).await?;
            Ok(dir)
        }
        "world" => world_folder(&petalfall, require_id()?, world).await,
        "world_datapacks" => {
            let id = require_id()?;
            // 缺了要建出来：和工作子目录一样先占住实例
            let _guard = locks
                .in_dir(petalfall.game_dir())
                .acquire(id, InstanceActivity::Modifying)?;
            let dir = world_folder(&petalfall, id, world).await?.join("datapacks");
            ensure_dir(&dir).await?;
            Ok(dir)
        }
        sub if WORKING_SUBDIRS.contains(&sub) => {
            let id = require_id()?;
            let _guard = locks
                .in_dir(petalfall.game_dir())
                .acquire(id, InstanceActivity::Modifying)?;
            let resolved = petalfall
                .resolve_working_dir(id)
                .await
                .map_err(instance_error)?;
            let dir = resolved.working_dir.join(sub);
            ensure_dir(&dir).await?;
            Ok(dir)
        }
        other => Err(invalid_field(
            "target",
            "unknown",
            format!("无法识别的文件夹类型 {other}"),
        )),
    }
}

/// 实例 `id` 里存档文件夹 `world` 的位置；没给、不合法或存档不在时报 `invalid_argument`，detail.field 为 world。
async fn world_folder(
    petalfall: &Petalfall,
    id: &str,
    world: Option<&str>,
) -> Result<PathBuf, CommandError> {
    let world =
        world.ok_or_else(|| invalid_field("world", "missing", "打开存档需要存档文件夹名"))?;
    if !is_safe_instance_id(world) {
        return Err(invalid_field(
            "world",
            "unsafe",
            format!("存档文件夹名不合法：{world:?}"),
        ));
    }
    let resolved = petalfall
        .resolve_working_dir(id)
        .await
        .map_err(instance_error)?;
    let dir = resolved.working_dir.join("saves").join(world);
    if !dir.is_dir() {
        let mut err = invalid_field("world", "world_missing", format!("存档 {world} 不存在"));
        merge_detail(&mut err, json!({ "world": world }));
        return Err(err);
    }
    Ok(dir)
}

async fn ensure_dir(dir: &Path) -> Result<(), CommandError> {
    tokio::fs::create_dir_all(dir).await.map_err(|source| {
        CommandError::from(petalfall_core::BaseError::Io {
            path: dir.to_path_buf(),
            source,
        })
    })
}

// ---------------------------------------------------------------- 存档备份
//
// 备份放在游戏目录下的启动器元数据区，按实例与存档文件夹名分目录；不隔离、共用游戏目录 saves 的存档
// 归在共用的一份下，几个实例看到的是同一批备份。备份、恢复、导出是长任务，占住实例做「备份」：
// 与启动、运行、改名、删除、新建、补全互斥，与 Mod 改动、被别的实例当作基底并行。它们只碰存档与备份区，
// 用不到基底的客户端 jar 与 natives，所以不占基底：基底这期间可以补全，删除与改名有依赖检查挡着。
// 列表不占实例；删除备份只碰备份区，以「改动」占住实例，挡开改名时挪走备份目录。

/// 一份存档备份。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WorldBackupDto {
    /// 备份文件名，恢复与删除凭它指定。
    pub file: String,
    /// auto：游戏退出后自动备份的；manual：手动备份的。
    pub kind: BackupKind,
    /// 备份时刻（Unix 毫秒）。
    pub created_at: u64,
    pub size_bytes: u64,
    /// 备份时 level.dat 里的存档名；读不出来时为 null。
    pub level_name: Option<String>,
}

/// 一个存档的全部备份。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WorldBackupListDto {
    pub world: String,
    /// instance：实例自己的存档；shared：共用游戏目录 saves 的存档，所有共用的实例看到的是同一份。
    pub scope: &'static str,
    /// 这个存档的备份目录。
    pub dir: String,
    /// 新的在前。
    pub backups: Vec<WorldBackupDto>,
    pub total_bytes: u64,
}

/// 备份归在哪份存档名下；从别处找回时前端把列表里的这一项原样传回来。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "scope", rename_all = "snake_case")]
pub enum WorldSourceDto {
    /// 隔离实例自己的存档；这个实例可能已经删除。
    Instance { id: String },
    /// 不隔离的实例共用的存档。
    Shared,
}

/// 一个能从备份找回的存档。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RecoverableWorldDto {
    pub world: String,
    pub source: WorldSourceDto,
    /// 这个实例自己的存档、文件夹已经不在；为 false 时来自别的实例或共用存档。
    pub missing: bool,
    /// 来源实例已经不在当前游戏目录里。
    pub instance_deleted: bool,
    /// 新的在前，至少一份。
    pub backups: Vec<WorldBackupDto>,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RecoverableWorldsDto {
    /// 这个实例里已经不在的在前，两组各按最近一份备份从新到旧。
    pub worlds: Vec<RecoverableWorldDto>,
    /// 清单读不懂、没能列出的存档备份目录。
    pub unreadable: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BackupResultDto {
    pub backup: WorldBackupDto,
    /// 这次顺带清理掉的旧自动备份份数。
    pub pruned: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RestoreResultDto {
    /// 恢复出的存档文件夹名；从别处找回又撞上同名存档时与备份的存档名不同。
    pub world: String,
    /// 原来的存档是否移进了回收站；恢复时存档文件夹已经不在，或是从别处找回时为 false。
    pub previous_in_recycle_bin: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ExportResultDto {
    pub path: String,
    pub size_bytes: u64,
}

fn world_backup_dto(backup: WorldBackup) -> WorldBackupDto {
    WorldBackupDto {
        file: backup.file,
        kind: backup.kind,
        created_at: backup.created_at,
        size_bytes: backup.size_bytes,
        level_name: backup.level_name,
    }
}

fn world_scope_key(scope: &WorldScope) -> &'static str {
    match scope {
        WorldScope::Instance(_) => "instance",
        WorldScope::Shared => "shared",
    }
}

fn world_backup_list_dto(list: WorldBackupList) -> WorldBackupListDto {
    WorldBackupListDto {
        scope: world_scope_key(&list.scope),
        world: list.world,
        dir: list.dir.display().to_string(),
        backups: list.backups.into_iter().map(world_backup_dto).collect(),
        total_bytes: list.total_bytes,
    }
}

fn recoverable_worlds_dto(found: RecoverableWorlds) -> RecoverableWorldsDto {
    RecoverableWorldsDto {
        worlds: found
            .worlds
            .into_iter()
            .map(|world| RecoverableWorldDto {
                world: world.world,
                source: match world.source {
                    WorldScope::Instance(id) => WorldSourceDto::Instance { id },
                    WorldScope::Shared => WorldSourceDto::Shared,
                },
                missing: world.missing,
                instance_deleted: world.instance_deleted,
                backups: world.backups.into_iter().map(world_backup_dto).collect(),
                total_bytes: world.total_bytes,
            })
            .collect(),
        unreadable: found
            .unreadable
            .iter()
            .map(|dir| dir.display().to_string())
            .collect(),
    }
}

/// 存档文件夹名与备份文件名都要拼进路径，和实例 id 用同一套路径安全规则。
fn check_path_segment(field: &str, value: &str, what: &str) -> Result<(), CommandError> {
    if is_safe_instance_id(value) {
        Ok(())
    } else {
        Err(invalid_field(
            field,
            "unsafe",
            format!("{what}不合法：{value:?}"),
        ))
    }
}

/// 长任务要在登记任务之前挡住不安全的实例 id；报法与门面一致（detail.field 为 id、reason 为 unsafe_id）。
pub(crate) fn check_instance_id(id: &str) -> Result<(), CommandError> {
    if is_safe_instance_id(id) {
        Ok(())
    } else {
        Err(instance_error(CoreError::from(InstanceError::InvalidId {
            id: id.to_owned(),
        })))
    }
}

pub(crate) fn check_world(world: &str) -> Result<(), CommandError> {
    check_path_segment("world", world, "存档文件夹名")
}

fn check_backup_file(file: &str) -> Result<(), CommandError> {
    check_path_segment("file", file, "备份文件名")
}

/// 导出位置来自系统保存对话框，这里先挡住词法上就不对的：父目录在不在、是否落在存档里面由门面判断。
pub(crate) fn check_export_dest(dest: &str) -> Result<PathBuf, CommandError> {
    let path = PathBuf::from(dest);
    if !path.is_absolute() {
        return Err(invalid_field(
            "dest",
            "not_absolute",
            format!("导出位置须是绝对路径：{dest}"),
        ));
    }
    let is_zip = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
    if !is_zip {
        return Err(invalid_field(
            "dest",
            "not_zip",
            format!("导出文件须是 .zip：{dest}"),
        ));
    }
    Ok(path)
}

/// 共用存档的跨实例检查。实例锁只管自己这个实例：同一个游戏目录里另一个也不隔离的实例正开着游戏（加载或运行）
/// 时，它可能正打开着这份共用存档，打包会拿到半截、恢复会被它下次保存盖掉。会话表里各局逐一看；别的游戏目录里
/// 的局用的是那个目录的共用存档，按当前目录解析它的实例名得到的是另一个实例，不看。
async fn ensure_shared_world_free(
    petalfall: &Petalfall,
    sessions: &GameSessions,
    id: &str,
) -> Result<(), CommandError> {
    let others: Vec<_> = sessions
        .occupants()
        .into_iter()
        // 占着游戏的就是自己时，实例锁已经拦下了。
        .filter(|other| lock_key(&other.version_id) != lock_key(id))
        .filter(|other| same_path(&other.game_dir, petalfall.game_dir()))
        .collect();
    // 没有别的局时不碰盘：每次备份、恢复都会经过这里。
    if others.is_empty() {
        return Ok(());
    }
    if petalfall.world_scope(id).await.map_err(instance_error)? != WorldScope::Shared {
        return Ok(());
    }
    for other in others {
        if petalfall
            .world_scope(&other.version_id)
            .await
            .map_err(instance_error)?
            == WorldScope::Shared
        {
            let activity = if other.running {
                InstanceActivity::Running
            } else {
                InstanceActivity::Launching
            };
            return Err(busy(&other.version_id, activity));
        }
    }
    Ok(())
}

/// 启动前的共用存档检查，与 [`ensure_shared_world_free`] 方向相反：另一个也不隔离的实例正在备份、恢复或
/// 导出共用存档时，这个实例的游戏一起来就可能打开同一份存档，边写边打包得到的备份是半截的。还不隔离的实例在升级，
/// 就是正把共用存档复制进自己的目录（升级前转成隔离），同样算。
pub(crate) async fn ensure_shared_worlds_settled(
    petalfall: &Petalfall,
    locks: &InstanceLocks,
    id: &str,
) -> Result<(), CommandError> {
    // 只看同一个游戏目录里的：共用存档在游戏目录根下，别的目录里备份的不会是这一份。
    let dir = locks.in_dir(petalfall.game_dir());
    let others: Vec<(String, InstanceActivity)> =
        [InstanceActivity::BackingUp, InstanceActivity::Upgrading]
            .into_iter()
            .flat_map(|activity| {
                dir.holding(activity)
                    .into_iter()
                    .map(move |other| (other, activity))
            })
            .filter(|(other, _)| lock_key(other) != lock_key(id))
            .collect();
    // 没有别的实例在备份时不碰盘：每次启动都会经过这里。
    if others.is_empty() {
        return Ok(());
    }
    if petalfall.world_scope(id).await.map_err(instance_error)? != WorldScope::Shared {
        return Ok(());
    }
    for (other, activity) in others {
        if petalfall
            .world_scope(&other)
            .await
            .map_err(instance_error)?
            == WorldScope::Shared
        {
            return Err(busy(&other, activity));
        }
    }
    Ok(())
}

/// 导出整合包要把存档整份读走：本实例在启动、运行、备份或恢复，或共用这份存档的别的实例开着游戏、在备份或
/// 恢复时，存档随时在变，读到的是半截。调用方已占住自己并记下正在读存档，都是先写自己的、再读对方的。
pub(crate) async fn ensure_saves_settled_for_reading(
    petalfall: &Petalfall,
    locks: &InstanceLocks,
    sessions: &GameSessions,
    id: &str,
) -> Result<(), CommandError> {
    if let (
        Some(
            activity @ (InstanceActivity::Launching
            | InstanceActivity::Running
            | InstanceActivity::BackingUp),
        ),
        _,
    ) = locks.in_dir(petalfall.game_dir()).occupancy(id)
    {
        return Err(busy(id, activity));
    }
    ensure_shared_world_free(petalfall, sessions, id).await?;
    ensure_shared_worlds_settled(petalfall, locks, id).await?;
    ensure_saves_not_written(petalfall, locks, id).await
}

/// 装数据包写的是 `saves/<存档>/datapacks`：本实例或共用这份存档的实例在备份、恢复或把存档打进整合包时，写进去
/// 的文件会让打包读到半截、让恢复的改名就位失败。调用方已占住自己并记下正在写存档。
pub(crate) async fn ensure_saves_free_for_writing(
    petalfall: &Petalfall,
    locks: &InstanceLocks,
    id: &str,
) -> Result<(), CommandError> {
    if locks.in_dir(petalfall.game_dir()).occupancy(id).0 == Some(InstanceActivity::BackingUp) {
        return Err(busy(id, InstanceActivity::BackingUp));
    }
    ensure_shared_worlds_settled(petalfall, locks, id).await?;
    ensure_saves_not_read(petalfall, locks, id).await
}

/// 换掉资源包、光影、数据包的旧文件之前的检查：本实例，或共用同一个工作目录的另一个不隔离实例在启动或运行时报
/// instance_busy。开着的游戏占着启用中的包，又会按内存里的状态重写 options.txt 与光影设置，换了也留不住。
pub(crate) async fn ensure_game_closed(
    petalfall: &Petalfall,
    locks: &InstanceLocks,
    id: &str,
) -> Result<(), CommandError> {
    let scoped = locks.in_dir(petalfall.game_dir());
    let in_game: Vec<(String, InstanceActivity)> =
        [InstanceActivity::Launching, InstanceActivity::Running]
            .into_iter()
            .flat_map(|activity| {
                scoped
                    .holding(activity)
                    .into_iter()
                    .map(move |other| (other, activity))
            })
            .collect();
    // 没有别的局时不碰盘。
    if in_game.is_empty() {
        return Ok(());
    }
    if let Some((_, activity)) = in_game
        .iter()
        .find(|(other, _)| lock_key(other) == lock_key(id))
    {
        return Err(busy(id, *activity));
    }
    if petalfall.world_scope(id).await.map_err(instance_error)? != WorldScope::Shared {
        return Ok(());
    }
    for (other, activity) in in_game {
        if petalfall
            .world_scope(&other)
            .await
            .map_err(instance_error)?
            == WorldScope::Shared
        {
            return Err(busy(&other, activity));
        }
    }
    Ok(())
}

/// 启动前的存档检查：别的不隔离实例在备份或恢复共用存档，或者本实例、共用这份存档的实例正把存档打进整合包时，
/// 游戏一起来就可能写这份存档。调用方已占住自己，导出那边先记下再查，两边至少有一方看得到对方。
pub(crate) async fn ensure_saves_free_for_launch(
    petalfall: &Petalfall,
    locks: &InstanceLocks,
    id: &str,
) -> Result<(), CommandError> {
    ensure_shared_worlds_settled(petalfall, locks, id).await?;
    ensure_saves_not_read(petalfall, locks, id).await
}

/// 恢复要替换存档：本实例，或共用这份存档的另一个不隔离实例，正在把存档打进整合包时报 instance_busy，
/// detail 指向导出的那个实例。导出对外是「改动中」，所以 activity 报 modifying，正文写明是在导出。
async fn ensure_saves_not_read(
    petalfall: &Petalfall,
    locks: &InstanceLocks,
    id: &str,
) -> Result<(), CommandError> {
    let readers = locks.in_dir(petalfall.game_dir()).reading_saves();
    match saves_holder(petalfall, id, readers).await? {
        Some(reader) => Err(saves_busy(
            &reader,
            format!("实例 {reader} 正在导出带存档的整合包，请稍后重试"),
        )),
        None => Ok(()),
    }
}

/// 备份、恢复、导出存档与带存档的导出整合包：本实例或共用这份存档的实例正在往存档里装数据包时报
/// instance_busy，detail 指向装数据包的那个实例。
async fn ensure_saves_not_written(
    petalfall: &Petalfall,
    locks: &InstanceLocks,
    id: &str,
) -> Result<(), CommandError> {
    let writers = locks.in_dir(petalfall.game_dir()).writing_saves();
    match saves_holder(petalfall, id, writers).await? {
        Some(writer) => Err(saves_busy(
            &writer,
            format!("实例 {writer} 正在向存档安装数据包，请稍后重试"),
        )),
        None => Ok(()),
    }
}

/// `marked` 里和实例 `id` 用同一份存档的那个实例：它自己，或者同为不隔离的实例。
async fn saves_holder(
    petalfall: &Petalfall,
    id: &str,
    marked: Vec<String>,
) -> Result<Option<String>, CommandError> {
    // 没有记录时不碰盘：每次恢复、备份都会经过这里。
    if marked.is_empty() {
        return Ok(None);
    }
    if let Some(own) = marked.iter().find(|m| lock_key(m) == lock_key(id)) {
        return Ok(Some(own.clone()));
    }
    if petalfall.world_scope(id).await.map_err(instance_error)? != WorldScope::Shared {
        return Ok(None);
    }
    for other in marked {
        if petalfall
            .world_scope(&other)
            .await
            .map_err(instance_error)?
            == WorldScope::Shared
        {
            return Ok(Some(other));
        }
    }
    Ok(None)
}

/// 导出整合包与装数据包对外都是「改动中」，所以 activity 报 modifying，正文写明在做什么。
fn saves_busy(id: &str, message: String) -> CommandError {
    CommandError::new(code::INSTANCE_BUSY, message)
        .with_detail(json!({ "id": id, "activity": InstanceActivity::Modifying }))
}

/// 备份、恢复、导出这三个长任务要用的共享状态。
pub(crate) struct WorldTaskEnv<'a> {
    pub facade: &'a Facade,
    pub tasks: &'a TaskRegistry,
    pub locks: &'a InstanceLocks,
    pub sessions: &'a GameSessions,
}

/// 三个长任务共同的开头（参数已由调用方校验过）：取快照核对游戏目录还是发起时的 `game_dir`，占住实例，
/// 共用存档再查别的实例的游戏，最后登记任务、给快照挂上取消令牌。被拒绝的调用不占任务 id。
pub(crate) async fn begin_world_task<'a>(
    env: &WorldTaskEnv<'a>,
    task_id: &str,
    game_dir: &str,
    id: &str,
    replaces_saves: bool,
) -> Result<(InstanceGuard, TaskHandle<'a>, Petalfall), CommandError> {
    let snapshot = env.facade.snapshot().await;
    ensure_game_dir(&snapshot, game_dir)?;
    let guard = occupy_saves(&snapshot, env.locks, env.sessions, id, replaces_saves).await?;
    let task = env.tasks.register(task_id)?;
    let petalfall = snapshot.with_cancel(task.token().clone());
    Ok((guard, task, petalfall))
}

/// 以「备份」占住实例去动它的存档：先占自己，共用存档再查别的实例的游戏，最后查有没有实例正往存档里写或从里面读。
/// `replaces_saves` 为 false 时只读或只往里添（备份、导出、导入、复制），可以和读存档的导出整合包并行；替换或改动
/// 已有存档的（恢复、改名、移到回收站）得等它读完。
pub(crate) async fn occupy_saves(
    snapshot: &Petalfall,
    locks: &InstanceLocks,
    sessions: &GameSessions,
    id: &str,
    replaces_saves: bool,
) -> Result<InstanceGuard, CommandError> {
    let guard = locks
        .in_dir(snapshot.game_dir())
        .acquire(id, InstanceActivity::BackingUp)?;
    ensure_shared_world_free(snapshot, sessions, id).await?;
    if replaces_saves {
        ensure_saves_not_read(snapshot, locks, id).await?;
    }
    ensure_saves_not_written(snapshot, locks, id).await?;
    Ok(guard)
}

/// 已经占住的实例要从共用存档里复制（升级前转成隔离）：同 [`occupy_saves`] 只读的那几条，别的不隔离实例开着游戏、
/// 或有实例正往共用存档里写时报 instance_busy。
pub(crate) async fn ensure_shared_saves_readable(
    snapshot: &Petalfall,
    locks: &InstanceLocks,
    sessions: &GameSessions,
    id: &str,
) -> Result<(), CommandError> {
    ensure_shared_world_free(snapshot, sessions, id).await?;
    ensure_saves_not_written(snapshot, locks, id).await
}

/// 手动备份一个存档（工作目录下 `saves/<world>`）。长任务：进度经 core-event 推送并带 `task_id`，可取消，
/// 取消后不留半截文件。自动备份开着时，备份完按保留策略清理旧的自动备份，手动备份不清理。
///
/// 游戏启动中或运行中报 `instance_busy`（detail.activity 为 launching / running）；共用存档在别的不隔离实例
/// 开着游戏时同样报 `instance_busy`，detail.id 为那个实例。存档不在报 `world_not_found`，被游戏打开着报
/// `world_in_use`。
///
/// `game_dir`（前端传 `gameDir`）是入队那一刻的游戏目录，当前目录已经不是它（切换目录后重试）就报
/// `game_dir_changed`，什么都不动。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn backup_world(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    id: String,
    world: String,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
    running: State<'_, RunningGame>,
) -> Result<BackupResultDto, CommandError> {
    let env = WorldTaskEnv {
        facade: &facade,
        tasks: &tasks,
        locks: &locks,
        sessions: running.sessions(),
    };
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = backup_world_with(&env, &task_id, &game_dir, &id, &world, events.sink()).await;
    events.finish().await;
    outcome
}

pub(crate) async fn backup_world_with(
    env: &WorldTaskEnv<'_>,
    task_id: &str,
    game_dir: &str,
    id: &str,
    world: &str,
    events: &EventSink,
) -> Result<BackupResultDto, CommandError> {
    check_instance_id(id)?;
    check_world(world)?;
    let (_guard, task, petalfall) = begin_world_task(env, task_id, game_dir, id, false).await?;
    let outcome = task
        .run(async {
            petalfall
                .backup_world(id, world, BackupKind::Manual, Some(events))
                .await
                .map_err(instance_error)
        })
        .await?;
    Ok(BackupResultDto {
        backup: world_backup_dto(outcome.backup),
        pruned: outcome.pruned,
    })
}

/// 一个存档的全部备份，新的在前。只读，不占实例；存档文件夹已经不在了也照常列出。
#[tauri::command]
pub async fn list_world_backups(
    id: String,
    world: String,
    facade: State<'_, Facade>,
) -> Result<WorldBackupListDto, CommandError> {
    list_world_backups_with(&facade, &id, &world).await
}

pub(crate) async fn list_world_backups_with(
    facade: &Facade,
    id: &str,
    world: &str,
) -> Result<WorldBackupListDto, CommandError> {
    check_world(world)?;
    let petalfall = facade.snapshot().await;
    let list = petalfall
        .list_world_backups(id, world)
        .await
        .map_err(instance_error)?;
    Ok(world_backup_list_dto(list))
}

/// 这个实例能从备份找回的存档：它自己的存档里文件夹已经不在的，加上别的实例（含已删除的）与共用存档留下的备份。
/// 只读，不占实例。
#[tauri::command]
pub async fn list_recoverable_worlds(
    id: String,
    facade: State<'_, Facade>,
) -> Result<RecoverableWorldsDto, CommandError> {
    list_recoverable_worlds_with(&facade, &id).await
}

pub(crate) async fn list_recoverable_worlds_with(
    facade: &Facade,
    id: &str,
) -> Result<RecoverableWorldsDto, CommandError> {
    let petalfall = facade.snapshot().await;
    let found = petalfall
        .recoverable_worlds(id)
        .await
        .map_err(instance_error)?;
    Ok(recoverable_worlds_dto(found))
}

/// 用一份备份替换现在的存档：先解压到临时目录并确认 level.dat 读得出，再把现在的存档移入回收站、换上新的。
/// 长任务，解压期间可取消，取消或失败时现在的存档原样不动；开始换存档之后不再响应取消，换完才返回，结果按
/// 实际报。占用规则与 `backup_world` 相同。备份不在报 `world_backup_not_found`，备份损坏或有越界条目报
/// `world_backup_corrupt`；原存档已进回收站、新的没放到位时报 `world_restore_incomplete`，detail.staged 为恢复
/// 出的副本。
///
/// 带上 `source`（`list_recoverable_worlds` 给出的来源）时改为找回：`world` 与 `file` 指来源名下的那份备份，恢复成
/// 实例 `id` 的新存档，从不替换已有的存档，见 [`recover_world_with`]。
///
/// `game_dir`（前端传 `gameDir`）是入队那一刻的游戏目录，当前目录已经不是它（切换目录后重试）就报
/// `game_dir_changed`，什么都不动。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn restore_world_backup(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    id: String,
    world: String,
    file: String,
    source: Option<WorldSourceDto>,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
    running: State<'_, RunningGame>,
) -> Result<RestoreResultDto, CommandError> {
    let env = WorldTaskEnv {
        facade: &facade,
        tasks: &tasks,
        locks: &locks,
        sessions: running.sessions(),
    };
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let sink = events.sink();
    let outcome = match source {
        None => {
            restore_world_backup_with(
                &env, &task_id, &game_dir, &id, &world, &file, RecycleBin, sink,
            )
            .await
        }
        Some(source) => {
            recover_world_with(&env, &task_id, &game_dir, &id, source, &world, &file, sink).await
        }
    };
    events.finish().await;
    outcome
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn restore_world_backup_with(
    env: &WorldTaskEnv<'_>,
    task_id: &str,
    game_dir: &str,
    id: &str,
    world: &str,
    file: &str,
    disposer: impl Disposer + 'static,
    events: &EventSink,
) -> Result<RestoreResultDto, CommandError> {
    check_instance_id(id)?;
    check_world(world)?;
    check_backup_file(file)?;
    let (_guard, _task, petalfall) = begin_world_task(env, task_id, game_dir, id, true).await?;
    // 不走 TaskHandle::run：解压阶段自己看令牌，取消时很快停下；换存档一旦开始就停不下来了，宽限期满丢弃
    // future 只是不再等它，后台线程照样换完，用户却收到「已取消」，实例也放开了，半途就能启动游戏。
    // 新副本没能就位时也得照实报出它在哪，不能被 run 盖成取消。
    let outcome = petalfall
        .restore_world_backup(id, world, file, disposer, Some(events))
        .await
        .map_err(instance_error)?;
    Ok(RestoreResultDto {
        world: outcome.world,
        previous_in_recycle_bin: outcome.previous_in_recycle_bin,
    })
}

/// 把 `source` 名下存档 `world` 的一份备份恢复成实例 `id` 的新存档；已有同名存档文件夹时另起名字，出参的 `world`
/// 是实际的文件夹名。占用规则、取消与报错同恢复；来源是别的隔离实例时还以「改动」占住它，挡开改名时挪走备份目录，
/// 它的游戏开着、存档在备份都不碍事。
#[allow(clippy::too_many_arguments)]
pub(crate) async fn recover_world_with(
    env: &WorldTaskEnv<'_>,
    task_id: &str,
    game_dir: &str,
    id: &str,
    source: WorldSourceDto,
    world: &str,
    file: &str,
    events: &EventSink,
) -> Result<RestoreResultDto, CommandError> {
    check_instance_id(id)?;
    check_world(world)?;
    check_backup_file(file)?;
    let source = match source {
        WorldSourceDto::Instance { id } => {
            check_instance_id(&id)?;
            WorldScope::Instance(id)
        }
        WorldSourceDto::Shared => WorldScope::Shared,
    };
    let (_guard, _task, petalfall) = begin_world_task(env, task_id, game_dir, id, true).await?;
    let _source_guard = match &source {
        WorldScope::Instance(other) if lock_key(other) != lock_key(id) => Some(
            env.locks
                .in_dir(petalfall.game_dir())
                .acquire(other, InstanceActivity::Modifying)?,
        ),
        _ => None,
    };
    // 不走 TaskHandle::run，理由同恢复：就位一旦开始就停不下来，结果按实际报。
    let outcome = petalfall
        .recover_world(id, &source, world, file, Some(events))
        .await
        .map_err(instance_error)?;
    Ok(RestoreResultDto {
        world: outcome.world,
        previous_in_recycle_bin: outcome.previous_in_recycle_bin,
    })
}

/// 把一份备份移入回收站并从备份列表里去掉。可以从回收站找回，所以不需要确认。只碰备份区，以「改动」占住实例：
/// 游戏运行中、备份进行中照常能删（与同一存档的备份、恢复由门面按存档排队），改名、删除实例、新建、补全进行中
/// 报 `instance_busy`。备份不在报 `world_backup_not_found`。
#[tauri::command]
pub async fn delete_world_backup(
    id: String,
    world: String,
    file: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<(), CommandError> {
    delete_world_backup_with(&facade, &locks, &id, &world, &file, RecycleBin).await
}

pub(crate) async fn delete_world_backup_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    world: &str,
    file: &str,
    disposer: impl Disposer + 'static,
) -> Result<(), CommandError> {
    check_world(world)?;
    check_backup_file(file)?;
    // 备份目录按实例名放，改名时整个挪走，挪的时候不看存档锁：不占住实例的话，这边删到一半，清单会按旧路径
    // 重新写出来，挪过去的清单里却还记着删掉的那份。
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    petalfall
        .delete_world_backup(id, world, file, disposer)
        .await
        .map_err(instance_error)
}

/// 把存档打包导出到 `dest`（系统保存对话框选的位置，已存在则覆盖）：zip 里是一层存档文件夹，解压进 saves
/// 就能直接用。长任务，可取消；占用规则与 `backup_world` 相同。`dest` 不是绝对路径、不是 .zip、父目录不在
/// 或落在这个存档里面时报 `invalid_argument`，detail.field 为 dest。
///
/// `game_dir`（前端传 `gameDir`）是入队那一刻的游戏目录，当前目录已经不是它（切换目录后重试）就报
/// `game_dir_changed`，什么都不动。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn export_world(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    id: String,
    world: String,
    dest: String,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
    running: State<'_, RunningGame>,
    exports: State<'_, ExportedFiles>,
) -> Result<ExportResultDto, CommandError> {
    let env = WorldTaskEnv {
        facade: &facade,
        tasks: &tasks,
        locks: &locks,
        sessions: running.sessions(),
    };
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome =
        export_world_with(&env, &task_id, &game_dir, &id, &world, &dest, events.sink()).await;
    events.finish().await;
    // 完成通知上的「打开所在文件夹」要定位它
    if let Ok(done) = &outcome {
        exports.record(Path::new(&done.path));
    }
    outcome
}

pub(crate) async fn export_world_with(
    env: &WorldTaskEnv<'_>,
    task_id: &str,
    game_dir: &str,
    id: &str,
    world: &str,
    dest: &str,
    events: &EventSink,
) -> Result<ExportResultDto, CommandError> {
    check_instance_id(id)?;
    check_world(world)?;
    let dest = check_export_dest(dest)?;
    let (_guard, task, petalfall) = begin_world_task(env, task_id, game_dir, id, false).await?;
    let outcome = task
        .run(async {
            petalfall
                .export_world(id, world, &dest, Some(events))
                .await
                .map_err(instance_error)
        })
        .await?;
    Ok(ExportResultDto {
        path: outcome.path.display().to_string(),
        size_bytes: outcome.size_bytes,
    })
}

#[cfg(test)]
pub(crate) mod tests;
