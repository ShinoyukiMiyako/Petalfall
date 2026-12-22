//! 启动与结束游戏、游戏退出监控、游玩统计。
//!
//! 加载中与运行中的各局登记在会话表（[`GameSessions`]）里，加载中也算一局。局数不设上限，表只挡两件事：同一时刻
//! 只放一局加载，两局不能用同一个工作目录（同一游戏目录里两个不隔离的实例）；不收时 `launch_game` 返回 [`BUSY`]，
//! `detail.reason` 说明为什么。同一实例不能同开、基底与以它为基底的实例互斥由实例锁（[`InstanceLocks`]）挡住，
//! 报 `instance_busy`。前端按同样的规则提前禁用启动入口，这里是第二道防线。每局登记它的 natives 目录与最大堆，
//! 启动时把此刻在跑的别的局交给 core：共用 natives 时只判不写、内存合计超出时提醒。
//!
//! 启动的 `task_id` 既是取消句柄，也是这一局的会话 id：加载阶段可经 `cancel_task` 取消，跑起来后凭它经
//! [`stop_game`] 结束，日志、退出与备份事件都带着它；开机接回的那一局由后端按进程凭据起会话 id。启动不进前端
//! 下载队列。阶段经 [`LAUNCH_PHASE_EVENT`] 推送，启动器日志与游戏输出一并经 [`GAME_LOG_EVENT`] 成批推送；
//! 进程起来后命令即返回，监控任务等它退出，收尾记账写完后先从会话表放开这一局、再推 [`GAME_EXIT_EVENT`]——
//! 前端收到退出事件就可能立刻启动下一个实例。开着自动备份时，实例占用在退出事件之前转成「备份」、基底随之
//! 放开，把这次玩过的存档各备份一份后才放开实例，结果经 [`WORLD_BACKUP_EVENT`] 推送。
//!
//! 游戏进程起来后写下这一局的接回记录（[`petalfall_core::reattach`]），收尾记账做完后只删它自己那一份：落樱在
//! 游戏运行中关闭、再打开时，启动期间在后台逐份接回（[`reattach_in_background`]），之后与这次启动的游戏一样被
//! 监控；接回做完之前 `launch_game` 先等着。前端开机时用 [`running_game`] 问此刻在跑的各局，渲染进程重载后也
//! 凭它找回运行态。落樱退出时先在各局的会话日志里留一行说明并落盘（[`mark_on_exit`]）。

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use petalfall_base::error_with_causes;
use petalfall_core::data_format::GuardMode;
use petalfall_core::{
    game_line_level, AccountType, AssetEffect, AutoBackupOutcome, DownloadProgress, Finished,
    GameExit, GameRun, GameSessions, LaunchAccount, LaunchEvent, LaunchFailed, LaunchPhase,
    LaunchRequest, LaunchStage, LauncherLevel, LogBatchSink, LogLine, LogSource, OtherSessions,
    Petalfall, PlayRange, PlayStats, QuickPlay, RecordFile, RecordSlot, ReserveRefused,
    ResolvedIsolation, RunningRecord, RunningSnapshot, ScannedRecord, SessionBusy,
    SessionReservation, SessionTicket,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tauri::{AppHandle, Manager, State};
use tokio::sync::mpsc;

use crate::commands::accounts::find_account;
use crate::commands::error::code::BUSY;
use crate::commands::instances::{
    ensure_saves_free_for_launch, ChainGuard, InstanceActivity, InstanceLocks,
};
use crate::commands::CommandError;
use crate::events::{self, GAME_LOG_EVENT};
use crate::facade::Facade;
use crate::tasks::{TaskHandle, TaskRegistry};

/// 启动阶段推进与阶段 4 的下载进度。
pub const LAUNCH_PHASE_EVENT: &str = "petalfall://launch-phase";

/// 游戏进程退出（收尾记账已写完）。
pub const GAME_EXIT_EVENT: &str = "petalfall://game-exit";

/// 游戏退出后的自动备份做完了。开着自动备份时每局都推，这次没进过存档也推（两个列表都空）：实例在备份期间
/// 记着 backing_up，前端要靠这条事件知道它已放开、重读实例列表。
pub const WORLD_BACKUP_EVENT: &str = "petalfall://world-backup";

/// 同时加载与运行的局数上限，`None` 为不设上限；退回同一时间只跑一局时改成 `Some(1)`，落盘与 IPC 都不用跟着改。
/// 开机接回不受它约束。
const SESSION_LIMIT: Option<usize> = None;

/// launch_game 等开机接回做完最多等这么久；到点报 BUSY，detail.reason 为 reattaching，不登记任务。
const REATTACH_WAIT: Duration = Duration::from_secs(5);

/// 加载中与运行中的各局，连同开机接回的进度与读不出的接回记录。与门面分列两个 managed state：会话生命周期
/// 独立于门面，启动后门面锁应立即可用。
pub struct RunningGame {
    sessions: GameSessions,
    /// 开机时的接回尝试做完了没有。前端开机就来问、玩家抢先点启动，都要等它做完。
    startup_done: tokio::sync::watch::Sender<bool>,
    /// 开机时读不出的接回记录，整份只交给第一个来问的。
    broken_records: Mutex<Vec<BrokenRecordDto>>,
}

impl Default for RunningGame {
    fn default() -> Self {
        Self {
            sessions: GameSessions::new(SESSION_LIMIT),
            startup_done: tokio::sync::watch::channel(false).0,
            broken_records: Mutex::new(Vec::new()),
        }
    }
}

impl RunningGame {
    /// 会话表本身：存档备份要看此刻有哪些实例在跑游戏。
    pub(crate) fn sessions(&self) -> &GameSessions {
        &self.sessions
    }

    fn mark_startup_done(&self) {
        self.startup_done.send_replace(true);
    }

    fn broken_records(&self) -> MutexGuard<'_, Vec<BrokenRecordDto>> {
        // 临界区里只有追加与整份取走，不会 panic；真中毒说明程序已处于未知状态，直接崩。
        self.broken_records
            .lock()
            .expect("读不出的接回记录的锁已中毒")
    }

    /// 等开机接回做完。接回的各局要先进会话表、先占住实例：抢先进表的启动比不到它们的工作目录、看不到它们在用的
    /// natives 目录，或占住它们的实例让接回落空。接回卡住（进程或磁盘迟迟不应）时只等 [`REATTACH_WAIT`]，到点报
    /// BUSY 让前端稍后重试。
    async fn wait_for_reattach(&self) -> Result<(), CommandError> {
        let mut done = self.startup_done.subscribe();
        let waited = tokio::time::timeout(REATTACH_WAIT, done.wait_for(|done| *done))
            .await
            .map(|signal| signal.map(|_| ()));
        match waited {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) => Err(startup_signal_gone()),
            Err(_) => {
                tracing::warn!(
                    wait_ms = REATTACH_WAIT.as_millis() as u64,
                    "开机接回迟迟没做完，这次启动报忙"
                );
                Err(
                    CommandError::new(BUSY, "正在重新连接落樱关闭前运行的游戏，请稍后重试")
                        .with_detail(
                            json!({ "reason": "reattaching", "version_id": null, "phase": null }),
                        ),
                )
            }
        }
    }
}

/// 开机接回的完成信号随 [`RunningGame`] 一起活着，等它时信号不在只会是装配出了错。
fn startup_signal_gone() -> CommandError {
    CommandError::new(
        crate::commands::error::code::INTERNAL,
        "启动时重新连接游戏的完成信号已不存在",
    )
}

/// 此刻在跑的那一局的账户。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunningGameAccountDto {
    pub uuid: String,
    pub name: String,
    pub account_type: AccountType,
}

/// 此刻已经跑起来的一局。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunningGameInfoDto {
    /// 这一局的会话 id：这次启动的是启动时的 task_id，接回的是 `reattach-<pid>-<created>`。
    pub session_id: String,
    pub version_id: String,
    pub pid: Option<u32>,
    /// 这次启动开始（会话日志开始）的 Unix 毫秒。
    pub started_at: u64,
    /// 游戏进程起来的 Unix 毫秒，游玩时长从这里算。
    pub running_since: u64,
    pub offline: bool,
    /// 落樱关闭前启动、这次打开后接回的；`false` 是这个落樱进程自己启动的。
    pub reattached: bool,
    pub account: RunningGameAccountDto,
}

/// 开机时读不出的接回记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BrokenRecordDto {
    pub path: String,
    /// 改名留存到的路径；改名也失败（或文件本身就读不了）时为 `null`。
    pub moved_to: Option<String>,
    /// 读不出的原因原文。
    pub message: String,
}

impl RunningGameInfoDto {
    fn of(session_id: String, game: RunningSnapshot) -> Self {
        let RunningSnapshot {
            version_id,
            pid,
            started_at,
            running_since,
            offline,
            reattached,
            account,
            ..
        } = game;
        Self {
            session_id,
            version_id,
            pid,
            started_at,
            running_since,
            offline,
            reattached,
            account: RunningGameAccountDto {
                uuid: account.uuid,
                name: account.name,
                account_type: account.account_type,
            },
        }
    }
}

/// [`running_game`] 的结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunningGameDto {
    /// 此刻已经跑起来的各局，按开局先后；还在加载的不算。
    pub games: Vec<RunningGameInfoDto>,
    /// 开机时读不出的接回记录，只交给整个后端进程里的第一次调用。
    pub broken_records: Vec<BrokenRecordDto>,
}

/// 启动成功：进程已经起来。
#[derive(Debug, Serialize)]
pub struct LaunchedDto {
    pub pid: Option<u32>,
    /// 这一局以离线方式进单人（未经账户验证）。
    pub offline: bool,
    /// 启动前没能补全、先放过的资源文件让这一局变成什么样；没有波及整局时不带这个键。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub asset_effects: Vec<AssetEffect>,
    /// 开着共用截图文件夹但没用上，截图仍保存在实例自己的文件夹里；用上了或没开时不带这个键。
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub screenshots_not_shared: bool,
}

/// 阶段 4 的下载进度。字段与 core-event 的下载进度一致，只少传输量：启动过程不报它。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DownloadDto {
    pub total: u64,
    pub finished: u64,
    /// 有效字节：已就绪的字节，不含重传；声明大小与实际不符时仍可能越过 `total_bytes`，画进度时要封顶。
    pub bytes: u64,
    /// 声明大小之和；有文件大小未知时为 `null`。
    pub total_bytes: Option<u64>,
    /// 瞬时速度，字节/秒。
    pub speed: u64,
}

impl From<DownloadProgress> for DownloadDto {
    fn from(p: DownloadProgress) -> Self {
        Self {
            total: p.total,
            finished: p.finished,
            bytes: p.bytes,
            total_bytes: p.total_bytes,
            speed: p.speed,
        }
    }
}

/// [`LAUNCH_PHASE_EVENT`] 的负载。`stage_index` 对应九阶段表，同一次启动内单调不减。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LaunchPhaseDto {
    pub task_id: String,
    pub phase: LaunchPhase,
    pub stage_index: u8,
    /// 只有阶段 4 的进度快照带这一项。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download: Option<DownloadDto>,
}

/// 一行日志。游戏行的级别按文本推断，与日志页读回会话日志时的规则一致。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LogLineDto {
    /// Unix 毫秒。
    pub at: u64,
    pub source: LogSource,
    pub level: LauncherLevel,
    pub text: String,
}

/// [`GAME_LOG_EVENT`] 的负载：一局的一批按发生顺序排列的日志行。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GameLogDto {
    /// 这些行属于哪一局。
    pub session_id: String,
    pub version_id: String,
    pub lines: Vec<LogLineDto>,
}

/// [`GAME_EXIT_EVENT`] 的负载。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GameExitDto {
    /// 退出的是哪一局。
    pub session_id: String,
    pub version_id: String,
    pub exit_code: Option<i32>,
    /// 退出码非 0、拿不到退出码或日志有崩溃标记，且不是玩家结束的。
    pub crashed: bool,
    /// 玩家结束了游戏。
    pub killed: bool,
    pub duration_ms: u64,
}

impl GameExitDto {
    fn new(session_id: String, exit: GameExit) -> Self {
        let GameExit {
            version_id,
            exit_code,
            crashed,
            killed,
            duration_ms,
        } = exit;
        Self {
            session_id,
            version_id,
            exit_code,
            crashed,
            killed,
            duration_ms,
        }
    }
}

/// 一个没备份成的存档。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WorldBackupFailureDto {
    /// 存档文件夹名；整场自动备份都没能开始（例如实例的工作目录解析失败）时为 `*`。
    pub world: String,
    pub error: CommandError,
}

/// [`WORLD_BACKUP_EVENT`] 的负载。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WorldBackupEventDto {
    /// 备份的是哪一局玩过的存档。
    pub session_id: String,
    pub instance_id: String,
    /// 备份成的存档文件夹名。
    pub backed_up: Vec<String>,
    pub failed: Vec<WorldBackupFailureDto>,
}

/// 整场自动备份没能开始时，`failed` 里那一项的存档名。
const ALL_WORLDS: &str = "*";

/// 自动备份的结果译成事件负载。失败都记 error：自动备份是后台进行的，前端只拿到一条通知，排查要靠日志。
fn world_backup_event(
    session_id: &str,
    instance_id: &str,
    outcome: petalfall_core::Result<AutoBackupOutcome>,
) -> WorldBackupEventDto {
    let (backed_up, failed) = match outcome {
        Ok(AutoBackupOutcome { backed_up, failed }) => {
            let failed = failed
                .into_iter()
                .map(|(world, err)| {
                    tracing::error!(instance = instance_id, world, error = %err, "自动备份存档失败");
                    WorldBackupFailureDto {
                        world,
                        error: CommandError::describe(&err),
                    }
                })
                .collect();
            (backed_up, failed)
        }
        Err(err) => {
            tracing::error!(instance = instance_id, error = %err, "游戏退出后的自动备份没能开始");
            let failure = WorldBackupFailureDto {
                world: ALL_WORLDS.to_owned(),
                error: CommandError::describe(&err),
            };
            (Vec::new(), vec![failure])
        }
    };
    WorldBackupEventDto {
        session_id: session_id.to_owned(),
        instance_id: instance_id.to_owned(),
        backed_up,
        failed,
    }
}

/// `launch_game` 的直达参数：启动后直接进入存档或加入服务器。前端键名 `quickPlay`，普通启动传 null。
///
/// 内部标签枚举叠 deny_unknown_fields 是有效的：serde_derive 1.0.228 先把 `kind` 从内容里取走，
/// 再按容器属性反序列化结构体变体，多出的字段照样报错。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum QuickPlayArg {
    /// `world_dir_name` 是 saves 下的世界文件夹名。
    Singleplayer { world_dir_name: String },
    /// `address` 是玩家写的地址原文。
    Multiplayer { address: String },
}

impl From<QuickPlayArg> for QuickPlay {
    fn from(arg: QuickPlayArg) -> Self {
        match arg {
            QuickPlayArg::Singleplayer { world_dir_name } => {
                QuickPlay::Singleplayer { world_dir_name }
            }
            QuickPlayArg::Multiplayer { address } => QuickPlay::Multiplayer { address },
        }
    }
}

/// `play_stats` 的区间参数：两端都含的本地日期 `YYYY-MM-DD`。
#[derive(Debug, Deserialize)]
pub struct PlayRangeArg {
    pub from: String,
    pub to: String,
}

/// 把启动事件译成推给前端的负载。阶段事件之外的进度归到当前所在阶段。启动器日志行的会话 id 就是 `task_id`。
struct PhaseTranslator {
    task_id: String,
    version_id: String,
    stage: LaunchStage,
}

#[derive(Debug, PartialEq, Eq)]
enum Outgoing {
    Phase(LaunchPhaseDto),
    Log(GameLogDto),
}

impl PhaseTranslator {
    fn new(task_id: String, version_id: String) -> Self {
        Self {
            task_id,
            version_id,
            stage: LaunchStage::VerifyAccount,
        }
    }

    fn translate(&mut self, event: LaunchEvent) -> Outgoing {
        match event {
            LaunchEvent::Stage(stage) => {
                self.stage = stage;
                Outgoing::Phase(self.phase(None))
            }
            LaunchEvent::Download(progress) => Outgoing::Phase(self.phase(Some(progress.into()))),
            LaunchEvent::Log { at, level, text } => Outgoing::Log(launcher_line(
                &self.task_id,
                &self.version_id,
                at,
                level,
                text,
            )),
        }
    }

    fn phase(&self, download: Option<DownloadDto>) -> LaunchPhaseDto {
        LaunchPhaseDto {
            task_id: self.task_id.clone(),
            phase: self.stage.phase(),
            stage_index: self.stage.index(),
            download,
        }
    }
}

/// 一批游戏输出转成日志行。级别只看文本不看来自哪条流：会话日志不记流，读回时也只能看文本。
fn game_log(session_id: &str, version_id: &str, batch: Vec<LogLine>) -> GameLogDto {
    GameLogDto {
        session_id: session_id.to_owned(),
        version_id: version_id.to_owned(),
        lines: batch
            .into_iter()
            .map(|line| LogLineDto {
                at: line.at,
                source: LogSource::Game,
                level: game_line_level(&line.text),
                text: line.text,
            })
            .collect(),
    }
}

pub(crate) fn busy(err: SessionBusy) -> CommandError {
    let phase = if err.running { "running" } else { "loading" };
    CommandError::new(BUSY, err.to_string())
        .with_detail(json!({ "reason": err.reason, "version_id": err.version_id, "phase": phase }))
}

/// 会话表不收这次启动。会话 id 就是前端给的 task_id，重复只会是前端复用了还在进行的那一次的 id。
pub(crate) fn refused(err: ReserveRefused) -> CommandError {
    match err {
        ReserveRefused::Busy(err) => busy(err),
        ReserveRefused::Duplicate(err) => CommandError::invalid_argument(err.to_string())
            .with_detail(json!({ "field": "taskId" })),
    }
}

/// 启动失败转成命令错误：可处理的失败用失败码，插值参数平铺进 `detail`，原因链放 `detail.causes`。
pub(crate) fn launch_error(err: LaunchFailed) -> CommandError {
    let failure = match err {
        LaunchFailed::Core(err) => return err.into(),
        LaunchFailed::Failure(failure) => failure,
    };
    let mut detail: Map<String, Value> = failure
        .params
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let mut causes = Vec::new();
    let mut current = std::error::Error::source(&*failure);
    while let Some(cause) = current {
        causes.push(cause.to_string());
        current = cause.source();
    }
    if !causes.is_empty() {
        detail.insert("causes".to_owned(), json!(causes));
    }
    let code = failure.code.as_str();
    tracing::warn!(code, message = %failure.message, ?causes, "启动失败");
    CommandError::new(code, failure.message.clone()).with_detail(Value::Object(detail))
}

/// 等游戏退出并译成退出事件。等待进程本身失败时门面照样给出这一局的结局（退出码无从得知按崩溃判定，
/// 玩家点过结束的算结束），那次失败与记账失败一起只记进启动器日志：前端总要有一个结局才能离开运行态。
async fn settle(session_id: &str, finish: impl Future<Output = Finished>) -> GameExitDto {
    let Finished { exit, problems } = finish.await;
    for problem in &problems {
        tracing::error!(session = session_id, version = %exit.version_id, error = %problem, "游戏收尾出现问题");
    }
    GameExitDto::new(session_id.to_owned(), exit)
}

/// 被监控的一局游戏：哪一局、哪个实例、会话从何时算起（自动备份只挑这之后写过 level.dat 的存档）、启动时的
/// 游戏目录、它连同基底的占用、它自己那一份接回记录。
struct Watched {
    session_id: String,
    version_id: String,
    session_started: SystemTime,
    /// 自动备份认它：游戏运行期间可以切换当前目录，切走之后按实例名解析到的是新目录里另一个同名实例。
    game_dir: PathBuf,
    instance: ChainGuard,
    /// 收尾时只删这一份：别的局的记录各归各的。没写成时为 `None`，什么都不删。
    record: Option<RecordFile>,
}

/// 监控一局游戏：收尾后先从会话表放开这一局，再推退出事件。
///
/// 关着自动备份时实例与基底的占用同这一局一起放开。开着时实例自己的占用先原地转成「备份」、基底放开，再从会话表
/// 放开：中间不留空档，备份期间实例不会被改名、删除或再次启动，基底却能启动；退出事件照常先推（前端据此离开
/// 运行态），备份做完才放开实例、推备份事件。
async fn watch(
    facade: &Facade,
    watched: Watched,
    finish: impl Future<Output = Finished>,
    release_session: impl FnOnce(),
    emit_exit: impl FnOnce(GameExitDto),
    emit_backup: impl FnOnce(WorldBackupEventDto),
) {
    let Watched {
        session_id,
        version_id,
        session_started,
        game_dir,
        instance,
        record,
    } = watched;
    let exit = settle(&session_id, finish).await;
    // 收尾记账做完才删：删在前面的话，这期间落樱退出，下次打开就既认不出这一局、也补不上它的记账。
    // 删不掉的记录指向一个已经退出的进程，下次打开时按「进程已退出」丢弃。
    if let Some(record) = &record {
        if let Err(err) = facade.snapshot().await.remove_running_record(record).await {
            tracing::error!(session = %session_id, version = %version_id, error = %err, "删除接回记录失败");
        }
    }
    let auto = facade.read().await.config().world_backup.auto;
    if !auto {
        drop(instance);
        release_session();
        emit_exit(exit);
        return;
    }
    let instance = instance.into_backup();
    release_session();
    emit_exit(exit);
    // 不挂取消令牌：自动备份不是前端发起的任务，没有能取消它的入口。设置照此刻的，目录照这一局的：
    // 存档与备份都按游戏目录放，指回这一局的目录就是备份它玩过的那个实例。
    let mut petalfall = facade.snapshot().await;
    if !petalfall_core::folders::same_path(petalfall.game_dir(), &game_dir) {
        petalfall.set_game_dir(game_dir);
    }
    let outcome = petalfall
        .auto_backup_after_session(&version_id, session_started)
        .await;
    drop(instance);
    emit_backup(world_backup_event(&session_id, &version_id, outcome));
}

/// 实例与它基底的占用随进程寿命：游戏退出、收尾记账做完后放开基底，开着自动备份时实例留到备份做完。删除、
/// 改名、补全它们在这期间被拒绝。凭据留在放开会话的闭包里：凭据只有会话表发得出。
fn spawn_watch(app: AppHandle, ticket: SessionTicket, watched: Watched, run: GameRun) {
    tauri::async_runtime::spawn(async move {
        let facade = app.state::<Facade>();
        watch(
            &facade,
            watched,
            run.finish(),
            || app.state::<RunningGame>().sessions.release(ticket),
            |exit| events::emit(&app, GAME_EXIT_EVENT, exit),
            |backup| events::emit(&app, WORLD_BACKUP_EVENT, backup),
        )
        .await;
    });
}

/// 继承链（[`Petalfall::inheritance_chain`] 的结果）的根，客户端 jar 与 natives 都在它的目录里；链空时就是实例自己。
fn chain_root(id: &str, chain: &[String]) -> String {
    chain.last().map_or_else(|| id.to_owned(), Clone::clone)
}

/// [`reserve_launch`] 占下的，丢弃即放开。
struct Reserved<'a> {
    reservation: SessionReservation<'a>,
    instance: ChainGuard,
    /// 占实例时读到的继承链根：这一局的 natives 目录按它定。
    chain_root: String,
}

/// 启动前的两道占用：会话表收下这一局（不收时 [`BUSY`]，会话 id 重复时 `invalid_argument`），目标实例此刻
/// 没有在安装、补全、改名、删除、启动或运行，它继承链上的基底版本也没有在做这几件事（`instance_busy`）。加载器
/// 实例的客户端 jar 与 natives 在基底的目录里，基底跟着实例一直占到游戏退出。后一道失败时前一道的预留随返回值
/// 一起丢弃，不会把这一局留在表里。占实例时读到的继承链留下链根一并交回：natives 目录跟着链根走，再读一次的话
/// 两次之间链可能已被改掉。
///
/// 两道占用都只看内存；占住实例自己之后、读它的继承链之前，先以「使用」方式核对游戏目录的数据格式记号
/// （[`Petalfall::guard_game_dir`]），这是启动碰游戏目录的第一下。核对有时限，游戏目录在断开的网络共享上时
/// 在时限内报暂时连不上；之后的读取（这里的继承链版本 JSON，`launch_game` 接着解析工作目录、查共用存档时的实例
/// 设置）都没有时限，排在它前面就会一直挂着，记号比这一版新或读不懂时也不该先去读这个目录。core 的启动在写
/// 游戏目录之前还会再核对一次。
///
/// 核对之后、读继承链之前看实例有没有没做完的整合包更新：应用日志还在时文件停在两版之间，报
/// `modpack_sync_pending`，等玩家在整合包卡上做完或移回。占住实例之后才看，日志不会在看过之后被别的任务写下。
async fn reserve_launch<'a>(
    running: &'a RunningGame,
    locks: &InstanceLocks,
    petalfall: &Petalfall,
    task_id: &str,
    version_id: &str,
) -> Result<Reserved<'a>, CommandError> {
    let reservation = running
        .sessions
        .reserve_loading(task_id, version_id, petalfall.game_dir())
        .map_err(refused)?;
    let mut chain = Vec::new();
    let instance = locks
        .in_dir(petalfall.game_dir())
        .acquire_with_chain(version_id, InstanceActivity::Launching, async {
            petalfall.guard_game_dir(GuardMode::Use).await?;
            petalfall.ensure_no_pending_apply(version_id).await?;
            chain = petalfall.inheritance_chain(version_id).await?;
            Ok(chain.clone())
        })
        .await?;
    Ok(Reserved {
        reservation,
        instance,
        chain_root: chain_root(version_id, &chain),
    })
}

/// 拉起进程之前占下的一切，失败时随丢弃一起放开。
struct Admitted<'a> {
    reservation: SessionReservation<'a>,
    instance: ChainGuard,
    task: TaskHandle<'a>,
    /// 挂着这次启动的取消令牌。
    petalfall: Petalfall,
    /// 占住实例之后解析的工作目录与隔离结果，原样交给 core：会话表按这一份判工作目录互斥，加载期间实例设置还能改，
    /// core 再解析一次可能对不上。
    resolved: ResolvedIsolation,
    /// 此刻在跑的别的局，交给 core 判 natives 是否被占、内存合计是否超出。
    others: OtherSessions,
}

/// 拉起进程之前的准入，依次：等开机接回做完，取门面快照，进会话表，占实例与它的基底，解析工作目录并登记进会话表
/// （与别的局撞上时报 [`BUSY`]，`detail.reason` 为 `working_dir`），登记 natives 目录，查共用存档，登记任务，取
/// 此刻在跑的别的局。快照排在等待之后：等的这几秒里当前游戏目录可能已经换了。解析工作目录要读实例的版本 JSON
/// 与设置，排在数据格式关（[`reserve_launch`]）之后；版本 JSON 不在报 `version_not_installed`，写坏报
/// `version_broken`，与 core 启动读不出版本时同码。任何一步被拒，前面占下的随返回值一起放开（会话表里的这一局、
/// 实例与基底的占用），任务也不登记。
async fn admit_launch<'a>(
    running: &'a RunningGame,
    facade: &Facade,
    locks: &InstanceLocks,
    tasks: &'a TaskRegistry,
    task_id: &str,
    version_id: &str,
) -> Result<Admitted<'a>, CommandError> {
    running.wait_for_reattach().await?;
    let petalfall = facade.snapshot().await;
    let Reserved {
        reservation,
        instance,
        chain_root,
    } = reserve_launch(running, locks, &petalfall, task_id, version_id).await?;
    // 继承链读到断处就停、不报错，版本 JSON 不在或写坏时这里是第一处失败：码要与 core 启动读不出版本时一样，前端才会
    // 重扫实例列表、给出修复入口。
    let resolved = petalfall
        .resolve_launch_working_dir(version_id)
        .await
        .map_err(launch_error)?;
    reservation
        .bind_working_dir(resolved.working_dir.clone())
        .map_err(busy)?;
    reservation.set_natives_dir(petalfall.natives_dir_for(&chain_root));
    // 共用存档的实例：先占住自己再查别人，查完之后再有别的实例想备份共用存档，会被会话表那一侧的检查挡住。
    ensure_saves_free_for_launch(&petalfall, locks, version_id).await?;
    let task = tasks.register(task_id)?;
    let petalfall = petalfall.with_cancel(task.token().clone());
    let others = running.sessions.others(task_id);
    Ok(Admitted {
        reservation,
        instance,
        task,
        petalfall,
        resolved,
        others,
    })
}

/// 用哪个账户启动。
enum AccountArg {
    Stored(String),
    Offline(String),
}

/// 启动一个已安装版本。账户给 `account_uuid`（账户库里的账户）或 `offline_name`（临时离线账户）二者之一。
/// 内存、Java、JVM 参数与分辨率由后端按实例设置与全局设置解析。`quick_play` 给出时启动后直接进入存档或
/// 加入服务器：版本不支持报 quick_play_unsupported（detail.version_id、mode），存档不在报 world_not_found，
/// 世界文件夹名过不了系统代码页报 world_name_unencodable（detail.version_id、world、char），
/// 地址写法不对报 invalid_argument（detail.address），都在校验游戏文件阶段报出。
///
/// `offline_fallback` 为真时以离线方式进单人：不刷新登录，用账户上次登录时的档案名进游戏。能否放行由
/// 后端凭这个账户上一次启动的失败判定，不能放行时报 `invalid_argument`（`detail.field` 为
/// `offlineFallback`，`detail.reason` 为拒绝原因）。取消、占用与互斥的语义与普通启动相同。
///
/// `skip_pre_launch` 为真时这一次不执行实例的启动前命令：它失败（`pre_launch_failed`）后玩家选「这次跳过」时用。
///
/// 开机接回上次关闭前在跑的游戏还没做完时先等它，最多等 [`REATTACH_WAIT`]，等不到报 BUSY（`detail.reason`
/// 为 `reattaching`）。会话表不收时报 BUSY（`detail.reason` 为 `loading`、`working_dir`，或设了局数上限时的
/// `limit`，`version_id` 与 `phase` 是挡住它的那一局）；工作目录被拒时实例与会话表的占用一起放开。`task_id` 与
/// 表里某一局的会话 id 重复时报 `invalid_argument`（`detail.field` 为 `taskId`）。
/// 实例带着没做完的整合包更新时报 `modpack_sync_pending`（detail.id、to_version）。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn launch_game(
    app: AppHandle,
    task_id: String,
    version_id: String,
    account_uuid: Option<String>,
    offline_name: Option<String>,
    offline_fallback: bool,
    skip_pre_launch: bool,
    quick_play: Option<QuickPlayArg>,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    running: State<'_, RunningGame>,
    locks: State<'_, InstanceLocks>,
) -> Result<LaunchedDto, CommandError> {
    let account = match (account_uuid, offline_name) {
        (Some(uuid), None) => AccountArg::Stored(uuid),
        (None, Some(name)) => AccountArg::Offline(name),
        _ => {
            return Err(CommandError::invalid_argument(
                "启动需提供 account_uuid 与 offline_name 二者之一",
            ))
        }
    };
    // 实例与它基底的占用从这里一直持有到游戏退出。
    let Admitted {
        reservation,
        instance,
        task,
        petalfall,
        resolved,
        others,
    } = admit_launch(&running, &facade, &locks, &tasks, &task_id, &version_id).await?;

    let (events_tx, mut events_rx) = mpsc::unbounded_channel::<LaunchEvent>();
    let phase_app = app.clone();
    let mut translator = PhaseTranslator::new(task_id.clone(), version_id.clone());
    let phases = tauri::async_runtime::spawn(async move {
        while let Some(event) = events_rx.recv().await {
            match translator.translate(event) {
                Outgoing::Phase(payload) => events::emit(&phase_app, LAUNCH_PHASE_EVENT, payload),
                Outgoing::Log(payload) => events::emit(&phase_app, GAME_LOG_EVENT, payload),
            }
        }
    });
    // 游戏输出的转发寿命随进程：管道关闭后汇流任务放掉发送端，循环自然结束，所以这里不 await。
    let (log_tx, log_rx) = mpsc::unbounded_channel::<Vec<LogLine>>();
    forward_game_log(&app, task_id.clone(), version_id.clone(), log_rx);

    // 在拉起进程之前取：这之后被写过 level.dat 的存档，就是这一局进过的存档。
    let session_started = SystemTime::now();
    let launched = task
        .run(async {
            let account = match account {
                AccountArg::Stored(uuid) => {
                    LaunchAccount::Stored(Box::new(find_account(&petalfall, &uuid).await?))
                }
                AccountArg::Offline(name) => LaunchAccount::Offline { name },
            };
            let request = LaunchRequest {
                version_id: version_id.clone(),
                account,
                launcher_version: app.package_info().version.to_string(),
                game_log: Some(log_tx),
                quick_play: quick_play.map(QuickPlay::from),
                resolved_isolation: Some(resolved),
                others,
                skip_pre_launch,
            };
            let launched = if offline_fallback {
                petalfall.launch_offline_fallback(request, &events_tx).await
            } else {
                petalfall.launch(request, &events_tx).await
            };
            launched.map_err(launch_error)
        })
        .await;
    drop(events_tx);
    if let Err(err) = phases.await {
        tracing::error!(error = %err, "启动阶段转发任务异常结束");
    }
    let run = launched?;
    let record = match save_record(&petalfall, &reservation, &run, session_started).await {
        Ok(record) => Some(record),
        Err(err) => {
            // 写不成不挡这一局：游戏照常运行、照常监控，只是落樱在这期间关掉的话，再打开时认不出它。
            let text = format!(
                "本次游戏的重新连接记录未能写入（{}）。如在游戏运行中关闭落樱，再次打开后将无法识别本次游戏",
                error_with_causes(&err)
            );
            tracing::warn!(session = %task_id, version = %version_id, "{text}");
            if let Err(mark_err) = run
                .log_marker()
                .mark(LauncherLevel::Warn, text.clone())
                .await
            {
                tracing::warn!(error = %mark_err, "会话日志里记不下接回记录没写成");
            }
            events::emit(
                &app,
                GAME_LOG_EVENT,
                launcher_line(&task_id, &version_id, run.now(), LauncherLevel::Warn, text),
            );
            None
        }
    };

    let launched = LaunchedDto {
        pid: run.pid(),
        offline: run.offline(),
        asset_effects: run.asset_effects().to_vec(),
        screenshots_not_shared: run.screenshots_not_shared(),
    };
    let ticket = reservation.occupy(run.kill_switch(), run.snapshot());
    instance.set_activity(InstanceActivity::Running);
    let watched = Watched {
        session_id: task_id,
        version_id,
        session_started,
        game_dir: run.game_dir().to_path_buf(),
        instance,
        record,
    };
    spawn_watch(app, ticket, watched, run);
    Ok(launched)
}

/// 写下这一局的接回记录，交回写进了哪份文件。写在哪由会话表在表锁内定：旧位置同一时刻只归一局。
async fn save_record(
    petalfall: &Petalfall,
    reservation: &SessionReservation<'_>,
    run: &GameRun,
    session_started: SystemTime,
) -> petalfall_core::Result<RecordFile> {
    let backup_since = session_started
        .duration_since(UNIX_EPOCH)
        .map_err(petalfall_core::CoreError::SystemClock)?;
    let backup_since = u64::try_from(backup_since.as_millis()).expect("毫秒数在 u64 范围内");
    let record = run.running_record(backup_since)?;
    petalfall
        .save_running_record(reservation.claim_record_slot(), &record)
        .await
}

/// 一行启动器日志，推给前端。
fn launcher_line(
    session_id: &str,
    version_id: &str,
    at: u64,
    level: LauncherLevel,
    text: String,
) -> GameLogDto {
    GameLogDto {
        session_id: session_id.to_owned(),
        version_id: version_id.to_owned(),
        lines: vec![LogLineDto {
            at,
            source: LogSource::Launcher,
            level,
            text,
        }],
    }
}

/// 此刻已经跑起来的各局（这次启动的与开机接回的都算，还在加载的不算），连同开机时读不出的接回记录
/// （只交给第一次调用）。先等开机时的接回尝试做完，否则开机就来问的前端会错过接回的那几局。
#[tauri::command]
pub async fn running_game(running: State<'_, RunningGame>) -> Result<RunningGameDto, CommandError> {
    running_game_now(&running).await
}

async fn running_game_now(running: &RunningGame) -> Result<RunningGameDto, CommandError> {
    let mut done = running.startup_done.subscribe();
    done.wait_for(|done| *done)
        .await
        .map_err(|_| startup_signal_gone())?;
    let games = running
        .sessions
        .running()
        .into_iter()
        .map(|(session_id, game)| RunningGameInfoDto::of(session_id, game))
        .collect();
    let broken_records = std::mem::take(&mut *running.broken_records());
    Ok(RunningGameDto {
        games,
        broken_records,
    })
}

/// 开机时在后台逐份接回落樱关闭前启动、此刻仍在运行的游戏，全部试完才放行 `launch_game` 与
/// [`running_game`]。在 setup 里调：前端加载要几百毫秒，这期间接回的各局已经进了会话表。
pub fn reattach_in_background(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let petalfall = app.state::<Facade>().snapshot().await;
        let running = app.state::<RunningGame>();
        reattach_records(
            &petalfall,
            &running,
            &app.state::<InstanceLocks>(),
            |session_id, version_id| {
                let (log_tx, log_rx) = mpsc::unbounded_channel::<Vec<LogLine>>();
                forward_game_log(&app, session_id.to_owned(), version_id.to_owned(), log_rx);
                Some(log_tx)
            },
            |ticket, watched, run| spawn_watch(app.clone(), ticket, watched, run),
        )
        .await;
        running.mark_startup_done();
    });
}

/// 接回的那一局的会话 id。进程凭据在系统里唯一，渲染进程重载后再问也是同一个 id。
fn reattach_session_id(record: &RunningRecord) -> String {
    format!("reattach-{}-{}", record.process.pid, record.process.created)
}

/// 开机时读到的接回记录逐份处理，一份出错只记日志、不挡别的。接回的各局进会话表（不看上限）后交给 `watch`；
/// `forward` 给接回的那一局一条推游戏输出的通道。读不出、读不了的记录收进 [`RunningGame`]，留给
/// [`running_game`] 交给前端。旧位置上的记录没接回却还留在原处时钉住旧位置：之后的新局都写新目录，不盖掉它。
async fn reattach_records(
    petalfall: &Petalfall,
    running: &RunningGame,
    locks: &InstanceLocks,
    mut forward: impl FnMut(&str, &str) -> Option<LogBatchSink>,
    mut watch: impl FnMut(SessionTicket, Watched, GameRun),
) {
    for scanned in petalfall.load_running_records().await {
        let (file, record) = match scanned {
            ScannedRecord::Loaded { file, record } => (file, record),
            ScannedRecord::Broken {
                file,
                moved_to,
                error,
            } => {
                tracing::error!(path = %file.path.display(), moved_to = ?moved_to, error = %error_with_causes(&error), "接回记录读不出来，改名留存");
                // 改名没成时它还在原处。
                if moved_to.is_none() {
                    pin_if_legacy(running, file.slot);
                }
                running.broken_records().push(BrokenRecordDto {
                    path: file.path.display().to_string(),
                    moved_to: moved_to.map(|path| path.display().to_string()),
                    message: error_with_causes(&error),
                });
                continue;
            }
            ScannedRecord::Unreadable { file, error } => {
                // 文件在、却读不了（权限、磁盘），或新目录列不出来：原样留着，下次打开再试；告诉前端这一局不会补记。
                tracing::error!(path = %file.path.display(), error = %error_with_causes(&error), "接回记录读取失败，留着下次再试");
                pin_if_legacy(running, file.slot);
                running.broken_records().push(BrokenRecordDto {
                    path: file.path.display().to_string(),
                    moved_to: None,
                    message: error_with_causes(&error),
                });
                continue;
            }
        };
        let slot = file.slot;
        match reattach_one(petalfall, running, locks, file, &record, &mut forward).await {
            Ok(Reattach::Adopted(adopted)) => {
                let Adopted {
                    ticket,
                    watched,
                    run,
                } = *adopted;
                watch(ticket, watched, run);
            }
            Ok(Reattach::Gone) => {}
            Ok(Reattach::Kept) => pin_if_legacy(running, slot),
            Err(err) => {
                tracing::error!(version = %record.instance_id, pid = record.process.pid, error = %err, causes = ?crate::commands::error::source_chain(&err), "接回上次关闭前在跑的游戏失败，记录留着下次再试");
                pin_if_legacy(running, slot);
            }
        }
    }
}

fn pin_if_legacy(running: &RunningGame, slot: RecordSlot) {
    if slot == RecordSlot::Legacy {
        running.sessions.pin_legacy_record();
    }
}

/// 一份读得出的接回记录处理到了哪一步。
enum Reattach {
    /// 接回了，已进会话表。
    Adopted(Box<Adopted>),
    /// 进程已不在或对不上，记录已删。
    Gone,
    /// 没接回，记录留着，下次打开再试。
    Kept,
}

/// 接回的一局，交给监控。
struct Adopted {
    ticket: SessionTicket,
    watched: Watched,
    run: GameRun,
}

/// 接回一份记录：核对进程（对不上删掉这一份）、占实例（占不住跳过、留着）、接上会话日志与输出、进会话表。
/// 出错时记录留着，下次打开再试。
async fn reattach_one(
    petalfall: &Petalfall,
    running: &RunningGame,
    locks: &InstanceLocks,
    file: RecordFile,
    record: &RunningRecord,
    forward: &mut impl FnMut(&str, &str) -> Option<LogBatchSink>,
) -> petalfall_core::Result<Reattach> {
    let session_id = reattach_session_id(record);
    let process = match record.open_process()? {
        Ok(process) => process,
        Err(refusal) => {
            tracing::info!(session = %session_id, version = %record.instance_id, %refusal, "上次关闭前在跑的游戏没有接回");
            petalfall.remove_running_record(&file).await?;
            return Ok(Reattach::Gone);
        }
    };
    let Some((instance, root)) =
        hold_reattached(locks, petalfall, &record.instance_id, &record.game_dir).await
    else {
        // 开机时不该有人占着实例；占不住就不接，记录留着，下次打开再试。
        return Ok(Reattach::Kept);
    };
    let natives_dir = match root {
        Some(root) => Some(petalfall.natives_dir_for(&root)),
        None => {
            tracing::info!(session = %session_id, version = %record.instance_id, "接回的这一局没有读到继承链，不登记 natives 目录：之后的启动看不出它占着哪份 natives");
            None
        }
    };
    let run = petalfall
        .reattach(record, process, forward(&session_id, &record.instance_id))
        .await?;
    // 工作目录与最大堆取自记录（经快照），之后的启动按它们判工作目录互斥、给内存合计提醒。
    let ticket = match running.sessions.adopt(
        &session_id,
        &record.game_dir,
        file.slot,
        run.kill_switch(),
        run.snapshot(),
        natives_dir,
    ) {
        Ok(ticket) => ticket,
        Err(err) => {
            // 同一个进程的记录读的时候已经去重，表里此刻也只有接回的各局；真走到这里说明装配出了问题。
            tracing::error!(session = %session_id, error = %err, "接回的这一局已在会话表里，不再接一次");
            return Ok(Reattach::Kept);
        }
    };
    instance.set_activity(InstanceActivity::Running);
    tracing::info!(session = %session_id, version = %record.instance_id, pid = record.process.pid, "接回了上次关闭前在跑的游戏");
    let watched = Watched {
        session_id,
        version_id: record.instance_id.clone(),
        session_started: UNIX_EPOCH + Duration::from_millis(record.backup_since),
        game_dir: record.game_dir.clone(),
        instance,
        record: Some(file),
    };
    Ok(Reattach::Adopted(Box::new(Adopted {
        ticket,
        watched,
        run,
    })))
}

/// 接回的那一局占住实例与基底，与启动时一样防它在运行期间被改名、删除、补全、移走。基底按当前游戏目录读继承链：
/// 记录里的游戏目录不是当前的、读链报错（读文件本身出错、id 不能拼进路径）或基底此刻占不住时只占实例自己。
/// 实例的版本 JSON 已经不在或某一环读不懂时读链照样成功，只是停在那一环，读到的基底照占（实例自己的版本 JSON
/// 不在时链为空）。读到了链就一并交回链根（基底占不住也交：natives 照样在链根的目录里），没读或读不出时为
/// `None`。连实例自己都占不住时整个为 `None`。
async fn hold_reattached(
    locks: &InstanceLocks,
    petalfall: &Petalfall,
    id: &str,
    game_dir: &Path,
) -> Option<(ChainGuard, Option<String>)> {
    // 按这一局自己的游戏目录占：别的目录里的那一局不挡当前目录的同名实例
    let scoped = locks.in_dir(game_dir);
    let mut chain: Option<Vec<String>> = None;
    if petalfall_core::folders::same_path(game_dir, petalfall.game_dir()) {
        let held = scoped
            .acquire_with_chain(id, InstanceActivity::Launching, async {
                let read = petalfall.inheritance_chain(id).await?;
                chain = Some(read.clone());
                Ok(read)
            })
            .await;
        match held {
            Ok(guard) => {
                let root = chain.as_deref().map(|chain| chain_root(id, chain));
                return Some((guard, root));
            }
            // 占实例自己与占基底冲突都报 instance_busy，原文里点名了被占的是哪一个；其余失败都出在读继承链上。
            Err(err) if err.code == crate::commands::error::code::INSTANCE_BUSY => {
                tracing::warn!(version = id, error = %err.message, "接回的实例或它的基底此刻被占用，改为只占实例自己");
            }
            Err(err) => {
                tracing::warn!(version = id, code = err.code, error = %err.message, "接回的实例读不出继承链，改为只占实例自己");
            }
        }
    }
    let root = chain.as_deref().map(|chain| chain_root(id, chain));
    match scoped
        .acquire_with_chain(id, InstanceActivity::Launching, async { Ok(Vec::new()) })
        .await
    {
        Ok(guard) => Some((guard, root)),
        Err(err) => {
            tracing::error!(version = id, error = %err.message, "接回的实例占不住，不接回");
            None
        }
    }
}

/// 落樱退出时给会话日志留说明最多等这么久。写的只是一行加一次落盘，正常是毫秒级；磁盘卡住时不能让窗口关掉
/// 之后的进程一直挂着。
pub const EXIT_MARK_DEADLINE: Duration = Duration::from_secs(2);

/// 落樱退出时还有游戏在跑：在各局的会话日志里留一行说明并把写缓冲落盘。不落盘的话缓冲里最后几行随进程没了，
/// 日志里也看不出从哪一刻起不再记录。在 `RunEvent::Exit` 里调，结果只进启动器日志。
pub fn mark_on_exit(app: &AppHandle) {
    mark_games_on_exit(
        app.state::<RunningGame>().sessions.running(),
        EXIT_MARK_DEADLINE,
    );
}

/// 各局的说明并行写，整体只等 `deadline`：挨个等的话，几局卡在同一块磁盘上时退出会被拖成几倍时长。
fn mark_games_on_exit(games: Vec<(String, RunningSnapshot)>, deadline: Duration) {
    if games.is_empty() {
        return;
    }
    // 到点时还没写完的那几局，超时只能报出它们。
    let pending = std::cell::RefCell::new(
        games
            .iter()
            .map(|(session_id, game)| (session_id.clone(), game.version_id.clone()))
            .collect::<Vec<_>>(),
    );
    let marked = block_on_within(deadline, async {
        let mut marks = tokio::task::JoinSet::new();
        for (session_id, game) in games {
            let text = format!(
                "落樱已关闭，游戏仍在运行。后续游戏输出不在此日志中，见 {}。游戏结束前重新打开落樱，将重新连接本次游戏",
                game.game_log_file.display()
            );
            marks.spawn(async move {
                let outcome = game.marker.mark(LauncherLevel::Warn, text).await;
                (session_id, game.version_id, outcome)
            });
        }
        while let Some(joined) = marks.join_next().await {
            let (session, version, outcome) = match joined {
                Ok(done) => done,
                Err(err) => {
                    tracing::error!(error = %err, "落樱退出时给会话日志留说明的任务异常结束");
                    continue;
                }
            };
            pending.borrow_mut().retain(|(id, _)| *id != session);
            match outcome {
                Ok(true) => tracing::info!(
                    session,
                    version,
                    "落樱退出时游戏仍在运行，会话日志已留下说明并落盘"
                ),
                Ok(false) => tracing::info!(
                    session,
                    version,
                    "落樱退出时游戏仍在运行，这一局没有会话日志可写"
                ),
                Err(err) => {
                    tracing::warn!(session, version, error = %err, "落樱退出时会话日志写入失败，缓冲里最后的输出随退出丢失")
                }
            }
        }
    });
    if marked.is_err() {
        tracing::warn!(
            pending = ?pending.into_inner(),
            deadline_ms = deadline.as_millis() as u64,
            "落樱退出时会话日志落盘超时，这几局缓冲里最后的输出随退出丢失"
        );
    }
}

/// 在运行时之外（`RunEvent::Exit` 的主线程上）限时等一个异步动作。计时器要在运行时里建：在外面建会因为
/// 找不到运行时直接 panic，退出钩子后面的补写游玩记录、退出时安装更新都跟着做不成。
fn block_on_within<F: Future>(
    deadline: Duration,
    work: F,
) -> Result<F::Output, tokio::time::error::Elapsed> {
    tauri::async_runtime::block_on(async move { tokio::time::timeout(deadline, work).await })
}

/// 把一局的一批批游戏输出推给前端。寿命随汇流任务：会话结束后发送端放掉，循环自然结束。
fn forward_game_log(
    app: &AppHandle,
    session_id: String,
    version_id: String,
    mut rx: mpsc::UnboundedReceiver<Vec<LogLine>>,
) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        while let Some(batch) = rx.recv().await {
            events::emit(
                &app,
                GAME_LOG_EVENT,
                game_log(&session_id, &version_id, batch),
            );
        }
    });
}

/// 结束运行中的一局，等结束动作执行完才返回；退出结果经 [`GAME_EXIT_EVENT`] 推送。表里查不到这个会话 id
/// 或那一局还在加载时为空操作（加载中的启动用 `cancel_task` 取消）。
#[tauri::command]
pub async fn stop_game(
    session_id: String,
    running: State<'_, RunningGame>,
) -> Result<(), CommandError> {
    stop_session(&running, &session_id).await
}

async fn stop_session(running: &RunningGame, session_id: &str) -> Result<(), CommandError> {
    let Some(kill) = running.sessions.kill_switch(session_id) else {
        tracing::info!(session = session_id, "结束游戏：没有这一局，或它还在加载");
        return Ok(());
    };
    let killed = kill.kill().await?;
    tracing::info!(session = session_id, killed, "结束游戏");
    Ok(())
}

/// 当前游戏目录在一段本地日期区间（两端都含）的游玩统计。
#[tauri::command]
pub async fn play_stats(
    range: PlayRangeArg,
    facade: State<'_, Facade>,
) -> Result<PlayStats, CommandError> {
    let parsed = PlayRange::parse(&range.from, &range.to).ok_or_else(|| {
        CommandError::invalid_argument(format!(
            "统计区间 {} 至 {} 无效：日期须为 YYYY-MM-DD，且起点不晚于终点",
            range.from, range.to
        ))
        .with_detail(json!({ "from": range.from, "to": range.to }))
    })?;
    let petalfall = facade.snapshot().await;
    Ok(petalfall.play_stats(parsed).await?)
}

/// 用例里当作游戏的真进程。接回要核对 pid、创建时刻与映像路径，记录只能照真进程写。
#[cfg(all(test, windows))]
pub(crate) mod test_games {
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};

    use petalfall_core::{GameRun, Petalfall, RunningRecord};
    use serde_json::json;

    /// 一个跑着的假游戏，半分钟后自己退出；测完由调用方结束掉。
    pub(crate) fn spawn() -> Child {
        Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .spawn()
            .unwrap()
    }

    /// `child` 的接回记录：实例 `instance_id` 在 `game_dir` 里，会话从 `started_at`（Unix 毫秒）算起。
    pub(crate) fn record(
        child: &Child,
        instance_id: &str,
        game_dir: &Path,
        session_log: Option<&Path>,
        started_at: u64,
    ) -> RunningRecord {
        let (created, exe) = identity(child.id());
        serde_json::from_value(json!({
            "format": petalfall_core::reattach::RECORD_FORMAT,
            "pid": child.id(),
            "created": created,
            "exe": exe,
            "instance_id": instance_id,
            "game_dir": game_dir,
            "version_dir": game_dir.join("versions").join(instance_id),
            "working_dir": game_dir,
            "session_started_at": started_at,
            "running_since": started_at,
            "backup_since": started_at,
            "session_log": session_log,
            "java": { "major": 21, "path": "java", "is_64bit": true },
            "max_memory_mb": 4096,
            "warnings": [],
            "offline": false,
            "account": {
                "uuid": "0123456789abcdef0123456789abcdef",
                "name": "Steve",
                "account_type": "microsoft"
            }
        }))
        .unwrap()
    }

    /// 按记录接回那个进程，得到它的一局（不推输出）。
    pub(crate) async fn reattached(petalfall: &Petalfall, record: &RunningRecord) -> GameRun {
        let process = record
            .open_process()
            .unwrap()
            .expect("记录照真进程写，应对得上");
        petalfall.reattach(record, process, None).await.unwrap()
    }

    /// 创建时刻（FILETIME 拼成的 u64）与系统报告的映像路径，取法与接回时核对的一致。
    fn identity(pid: u32) -> (u64, PathBuf) {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;
        use windows::core::PWSTR;
        use windows::Win32::Foundation::{CloseHandle, FILETIME};
        use windows::Win32::System::Threading::{
            GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
            PROCESS_QUERY_LIMITED_INFORMATION,
        };

        // SAFETY: 句柄打开后只用于两次查询，随即关闭；出参都是可写的局部变量。
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).unwrap();
            let mut created = FILETIME::default();
            let (mut exited, mut kernel, mut user) = (
                FILETIME::default(),
                FILETIME::default(),
                FILETIME::default(),
            );
            GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user).unwrap();
            let mut buf = vec![0u16; 32_768];
            let mut len = u32::try_from(buf.len()).unwrap();
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
            .unwrap();
            CloseHandle(handle).unwrap();
            buf.truncate(len as usize);
            (
                (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime),
                PathBuf::from(OsString::from_wide(&buf)),
            )
        }
    }
}

#[cfg(test)]
mod tests;
