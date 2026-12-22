//! 实例、基底版本、存档与游戏目录的占用和互斥。

use super::*;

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
    pub(super) fn compatible_with(self, other: Self) -> bool {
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
pub(super) enum Scope {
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
pub(super) struct Hold {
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
pub(super) struct SavesMark {
    token: u64,
    id: String,
    scope: Scope,
}

/// 一次「清理游戏目录里不再使用的文件」占着的游戏目录：号与落在哪个游戏目录。
pub(super) struct Sweep {
    token: u64,
    scope: Scope,
}

/// 清理不再使用的库文件与资源文件期间，同一游戏目录里还能做的事：只碰实例目录与存档的改动与备份，不写共用的库
/// 文件与资源文件，也不改 `versions/` 下有哪些版本、版本 JSON 写着什么。其余的事要么下载、解压、读这些文件
/// （安装、补全、启动、运行、升级、移动），要么挪动或重写版本目录（改名、删除、复制），清理途中会让「哪些文件有
/// 版本在用」变得不准。
pub(super) fn sweep_admits(activity: InstanceActivity) -> bool {
    matches!(
        activity,
        InstanceActivity::Modifying | InstanceActivity::BackingUp
    )
}

/// 全部占用，按不分大小写的 id 归在一起，每份各记着落在哪个游戏目录。`next` 给每次占用发一个号，守卫凭号释放
/// 自己那一份。
#[derive(Default)]
pub(super) struct LockTable {
    next: u64,
    pub(super) held: HashMap<String, Vec<Hold>>,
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
pub(super) enum SavesUse {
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
    pub(super) table: Arc<Mutex<LockTable>>,
}

pub(super) fn lock_table(table: &Mutex<LockTable>) -> std::sync::MutexGuard<'_, LockTable> {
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

    /// 记下实例 `id` 正往存档目录里写东西（装数据包、装地图）；返回的守卫被丢弃即撤销。备份、恢复与带存档的导出开始前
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
pub(super) fn busy_by(id: &str, conflict: &Hold) -> CommandError {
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
pub(super) fn cleaning() -> CommandError {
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
