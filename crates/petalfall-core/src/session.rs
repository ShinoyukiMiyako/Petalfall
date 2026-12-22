//! 运行中的游戏：等它退出，收尾会话日志，判定崩溃并落盘诊断，记游玩时长；以及登记加载中与运行中各局的
//! 会话表 [`GameSessions`]，同时开几局、同一时刻加载几局都由它把关。
//!
//! 一局游戏可能是这个落樱进程自己拉起的子进程，也可能是落樱关闭前启动、重新打开后接回的进程（见
//! [`crate::reattach`]）。两种会话的结束产物同形，收尾走同一条路。
//!
//! 收尾时的记账（游玩时长、崩溃报告）任何一项失败都不能吞掉「游戏已退出」这个事实：退出结果照常
//! 交出，记账失败作为 [`Finished::problems`] 一并交给上层如实上报。等待游戏进程本身失败也一样：这一局
//! 照样记时长、照崩溃判定存这一局的报告，否则界面拿去展示的是上一局的崩溃。

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use petalfall_base::error_with_causes;
use petalfall_instance::LaunchHooksStore;
use petalfall_launch::logfile::SessionOutcome;
use petalfall_launch::{
    AttachedSession, ExitReport, GameSession, HookEvent, HookVars, KillSwitch, LauncherLevel,
    LogMarker, LogSource, ProcessIdentity, SessionClock, SessionEnd, SessionLog, detect_crash,
    spawn_hook,
};
use serde::{Deserialize, Serialize};

use crate::asset_effect::AssetEffect;
use crate::crashdiag::{
    CrashReport, CrashSource, ScanInput, find_crash_report, find_hs_err, read_head_for_diagnosis,
    read_tail_for_diagnosis, save_crash_report,
};
use crate::error::{CoreError, Result};
use crate::launch::{LaunchWarning, OtherSession, OtherSessions};
use crate::reattach::{RecordAccount, RecordSlot};

/// 这次启动实际用的 Java，崩溃诊断里「这次用的是 Java N」「32 位 Java」靠它。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JavaUsed {
    pub major: u32,
    pub path: String,
    pub is_64bit: bool,
}

/// 启动编排交给运行中会话的上下文。
pub(crate) struct RunInfo {
    pub version_id: String,
    pub version_dir: PathBuf,
    pub working_dir: PathBuf,
    pub data_dir: PathBuf,
    /// 启动时的游戏目录：游玩记录按它分开记，游戏运行期间切换了游戏目录也记回启动时的那个。
    pub game_dir: PathBuf,
    pub clock: SessionClock,
    /// 进程起来的 Unix 毫秒，游玩时长从这里算起。
    pub running_since: u64,
    pub java: JavaUsed,
    pub max_memory_mb: u32,
    pub warnings: Vec<LaunchWarning>,
    /// 先放过的资源文件让这一局变成什么样。只在启动那一刻告诉玩家，不进记录，接回的一局为空。
    pub asset_effects: Vec<AssetEffect>,
    /// 开着共用截图文件夹，但这一局没用上，截图仍在实例自己的文件夹里。同样只在启动那一刻告诉玩家。
    pub screenshots_not_shared: bool,
    pub pid: Option<u32>,
    /// 这一局以离线方式进单人，没有经过账户验证。
    pub offline: bool,
    /// 这一局的会话日志；没开成时为 `None`。接回时要按它找回、接着写。
    pub session_log: Option<PathBuf>,
    /// 这一局用的账户。
    pub account: crate::reattach::RecordAccount,
}

/// 一局运行中的游戏。
pub struct GameRun {
    info: RunInfo,
    session: Session,
}

/// 运行中的会话：自己拉起的子进程，或接回的进程。
enum Session {
    Spawned(GameSession),
    Attached(AttachedSession),
}

/// 游戏退出的结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GameExit {
    pub version_id: String,
    pub exit_code: Option<i32>,
    /// 退出码非 0、拿不到退出码或日志有崩溃标记，且不是玩家主动结束。
    pub crashed: bool,
    /// 玩家结束了游戏。
    pub killed: bool,
    /// 进程运行了多久。
    pub duration_ms: u64,
}

/// 收尾产物：退出结果，以及收尾中遇到的问题（等待进程或后台任务的失败排第一，其后是记账失败）。
pub struct Finished {
    pub exit: GameExit,
    pub problems: Vec<CoreError>,
}

impl GameRun {
    pub(crate) fn new(info: RunInfo, session: GameSession) -> Self {
        Self {
            info,
            session: Session::Spawned(session),
        }
    }

    pub(crate) fn attached(info: RunInfo, session: AttachedSession) -> Self {
        Self {
            info,
            session: Session::Attached(session),
        }
    }

    pub(crate) fn info(&self) -> &RunInfo {
        &self.info
    }

    /// 这一局是落樱关闭前启动、这次接回的。
    pub fn reattached(&self) -> bool {
        matches!(self.session, Session::Attached(_))
    }

    /// 这次启动开始（会话日志开始）的 Unix 毫秒。
    pub fn started_at(&self) -> u64 {
        self.info.clock.started_at()
    }

    /// 此刻的 Unix 毫秒，按这一局的会话时钟：与会话日志里记下的时刻同源。
    pub fn now(&self) -> u64 {
        self.info.clock.now()
    }

    /// 认这个进程的凭据。
    pub fn identity(&self) -> Result<ProcessIdentity> {
        match &self.session {
            Session::Spawned(session) => Ok(session.identity()?),
            Session::Attached(session) => Ok(session.identity().clone()),
        }
    }

    /// 在会话日志里留说明并落盘的句柄。
    pub fn log_marker(&self) -> LogMarker {
        match &self.session {
            Session::Spawned(session) => session.log_marker(),
            Session::Attached(session) => session.log_marker(),
        }
    }

    pub fn version_id(&self) -> &str {
        &self.info.version_id
    }

    /// 启动这一局时的游戏目录（接回的一局是记录里的那个），不随之后切换当前目录而变。
    pub fn game_dir(&self) -> &Path {
        &self.info.game_dir
    }

    pub fn pid(&self) -> Option<u32> {
        self.info.pid
    }

    /// 这一局是否以离线方式进单人（未经账户验证，只保证单人游戏）。
    pub fn offline(&self) -> bool {
        self.info.offline
    }

    /// 启动时先放过的资源文件让这一局变成什么样，没有波及整局的为空。
    pub fn asset_effects(&self) -> &[AssetEffect] {
        &self.info.asset_effects
    }

    /// 开着共用截图文件夹，但这一局的截图仍保存在实例自己的文件夹里。
    pub fn screenshots_not_shared(&self) -> bool {
        self.info.screenshots_not_shared
    }

    pub fn running_since(&self) -> u64 {
        self.info.running_since
    }

    /// 这一局生效的最大堆，MB。
    pub fn max_memory_mb(&self) -> u32 {
        self.info.max_memory_mb
    }

    /// 这一局的工作目录。
    pub fn working_dir(&self) -> &Path {
        &self.info.working_dir
    }

    /// 结束游戏的句柄。
    pub fn kill_switch(&self) -> KillSwitch {
        match &self.session {
            Session::Spawned(session) => session.kill_switch(),
            Session::Attached(session) => session.kill_switch(),
        }
    }

    /// 这一局跑起来之后的样子，交给会话表保管。
    pub fn snapshot(&self) -> RunningSnapshot {
        RunningSnapshot {
            version_id: self.info.version_id.clone(),
            pid: self.info.pid,
            started_at: self.started_at(),
            running_since: self.info.running_since,
            offline: self.info.offline,
            reattached: self.reattached(),
            account: self.info.account.clone(),
            marker: self.log_marker(),
            game_log_file: self.game_log_file(),
            working_dir: self.info.working_dir.clone(),
            max_memory_mb: self.info.max_memory_mb,
        }
    }

    /// 等游戏退出并收尾。等待进程本身失败或后台任务异常结束时同样收尾：退出码无从得知时按拿不到
    /// 退出码判定崩溃，玩家点过结束的仍算结束，那次失败排在 [`Finished::problems`] 的第一项。
    pub async fn finish(self) -> Finished {
        let (info, end) = self.wait().await;
        settle(info, end).await
    }

    /// 等进程退出，交回会话的结束产物，收尾由调用方按这一局的用途决定。
    async fn wait(self) -> (RunInfo, SessionEnd) {
        let GameRun { info, session } = self;
        let end = match session {
            Session::Spawned(session) => session.wait().await,
            Session::Attached(session) => session.wait().await,
        };
        (info, end)
    }
}

/// 按会话的结束产物收尾：执行实例的退出后命令，写日志结局、记游玩时长、存崩溃报告。与真实子进程分开，等待
/// 失败的路径也能确定地测到。
async fn settle(info: RunInfo, mut end: SessionEnd) -> Finished {
    // 退出时刻取在退出后命令之前：命令执行的那段时间不算游玩时长。
    let exited_at = info.clock.now();
    // 退出后命令的输出接着写进同一份会话日志，诊断只读到游戏输出的终点，命令输出再多也挤不掉游戏的崩溃行。
    let game_end = end.log.as_ref().map(SessionLog::byte_len);
    run_post_exit(&info, &mut end).await;
    let Closed {
        exit,
        report,
        exited_at,
        log_path,
        mut problems,
    } = close_session(&info, end, exited_at).await;

    if let Err(err) = crate::playtime::record_play(
        &info.data_dir,
        &info.game_dir,
        &info.version_id,
        info.running_since,
        exited_at,
    )
    .await
    {
        problems.push(err);
    }

    if exit.crashed {
        let crash = diagnose_crash(
            &info,
            &report,
            exited_at,
            log_path.as_deref(),
            game_end,
            &mut problems,
        )
        .await;
        if let Err(err) = save_crash_report(&info.version_dir, &crash).await {
            problems.push(err);
        }
    }

    Finished { exit, problems }
}

/// 崩溃排查一轮试跑的收尾：写日志结局；崩溃时诊断，报告交回调用方。不记游玩时长、不存崩溃报告：试跑不是
/// 玩家玩的一局，存下的报告会盖掉玩家那一局的崩溃。
async fn settle_trial(info: RunInfo, end: SessionEnd) -> TrialFinished {
    let Closed {
        exit,
        report,
        exited_at,
        log_path,
        mut problems,
    } = close_session(&info, end, info.clock.now()).await;
    let crash = if exit.crashed {
        Some(
            diagnose_crash(
                &info,
                &report,
                exited_at,
                log_path.as_deref(),
                None,
                &mut problems,
            )
            .await,
        )
    } else {
        None
    };
    TrialFinished {
        exit,
        crash,
        // 结局没能写进去时文件仍在原处，各轮的记录照样指向它。
        session_log: log_path.or(info.session_log),
        problems,
    }
}

/// 收尾的共同一步交出的东西。
struct Closed {
    exit: GameExit,
    report: ExitReport,
    exited_at: u64,
    /// 已写下结局的会话日志；没开成或结局没写进去时为 `None`。
    log_path: Option<PathBuf>,
    /// 等待进程或后台任务的失败排第一，其后是关闭日志的失败。
    problems: Vec<CoreError>,
}

/// 执行实例的退出后命令。接回的一局同样执行：命令在落樱这一侧、等到游戏退出才执行，与游戏是谁拉起的无关；
/// 接不回的游戏退出时没有人在等，也就不执行。
///
/// 输出逐行写进这一局的会话日志，收尾不正常、日志已经关上时只进启动器日志；命令原文不进日志，理由同启动前命令。
/// 执行期间界面还显示游戏在运行，玩家点「结束游戏」结束的是这条命令；命令开始之前就排着的结束请求是冲游戏来的，
/// 按游戏已经退出作答，不结束命令。读不出命令文件、命令执行不了都只记日志：游戏已经退出，收尾照常往下走。
async fn run_post_exit(info: &RunInfo, end: &mut SessionEnd) {
    let log = &mut end.log;
    let clock = info.clock;
    let hooks = match LaunchHooksStore::for_version_dir(&info.version_dir)
        .load()
        .await
    {
        Ok(hooks) => hooks,
        Err(err) => {
            let text = format!("读取退出后命令失败，未执行：{}", error_with_causes(&err));
            post_exit_note(log, clock, LauncherLevel::Error, &text).await;
            return;
        }
    };
    let Some(command) = hooks.post_exit else {
        return;
    };
    let vars = HookVars {
        instance_id: info.version_id.clone(),
        instance_dir: info.version_dir.clone(),
        game_dir: info.working_dir.clone(),
        java: PathBuf::from(&info.java.path),
    };
    end.kill_requests.dismiss_queued();
    let mut hook = match spawn_hook(&command, &vars) {
        Ok(hook) => hook,
        Err(err) => {
            let text = format!("退出后命令未能执行：{}", error_with_causes(&err));
            post_exit_note(log, clock, LauncherLevel::Error, &text).await;
            return;
        }
    };
    post_exit_note(log, clock, LauncherLevel::Info, "执行退出后命令").await;
    let mut stopped = false;
    loop {
        let event = tokio::select! {
            event = hook.next() => event,
            kill = end.kill_requests.next() => {
                let result = hook.stop();
                stopped |= result.is_ok();
                kill.answer(result);
                continue;
            }
        };
        let (level, text) = match event {
            Ok(HookEvent::Line(line)) => {
                let text = format!("[退出后命令] {}", line.text);
                post_exit_note(log, clock, LauncherLevel::Info, &text).await;
                continue;
            }
            Ok(HookEvent::Exited { status, output_cut }) => {
                if output_cut {
                    let text = format!(
                        "退出后命令已退出，但它启动的程序在 {} 秒内仍占用输出，之后的输出不再记录",
                        petalfall_launch::hooks::HOOK_OUTPUT_DRAIN.as_secs()
                    );
                    post_exit_note(log, clock, LauncherLevel::Warn, &text).await;
                }
                match status.code() {
                    _ if stopped => (LauncherLevel::Info, "退出后命令已结束".to_owned()),
                    Some(0) => (LauncherLevel::Info, "退出后命令执行完毕".to_owned()),
                    Some(code) => (
                        LauncherLevel::Warn,
                        format!("退出后命令以退出码 {code} 结束"),
                    ),
                    None => (LauncherLevel::Warn, "退出后命令没有正常结束".to_owned()),
                }
            }
            Err(err) => (
                LauncherLevel::Error,
                format!("等待退出后命令结束失败：{}", error_with_causes(&err)),
            ),
        };
        post_exit_note(log, clock, level, &text).await;
        return;
    }
}

/// 退出后命令的一行记录：写进会话日志；日志已关或写不进时记启动器日志。
async fn post_exit_note(
    log: &mut Option<SessionLog>,
    clock: SessionClock,
    level: LauncherLevel,
    text: &str,
) {
    if let Some(writer) = log.as_mut() {
        match writer
            .write(clock.now(), LogSource::Launcher, Some(level), text)
            .await
        {
            Ok(()) => return,
            Err(err) => {
                tracing::warn!(error = %err, "会话日志写入失败，本次会话停止写日志");
                *log = None;
            }
        }
    }
    match level {
        LauncherLevel::Error => tracing::error!("{text}"),
        LauncherLevel::Warn => tracing::warn!("{text}"),
        LauncherLevel::Info => tracing::info!("{text}"),
    }
}

/// 判定退出结果，给会话日志写下结局并关闭。`exited_at` 是游戏进程退出的时刻。
async fn close_session(info: &RunInfo, end: SessionEnd, exited_at: u64) -> Closed {
    let report = end.report;
    let killed = report.terminated_by_launcher;
    let crashed = detect_crash(&report);
    let outcome = if killed {
        SessionOutcome::Killed
    } else if crashed {
        SessionOutcome::Crashed
    } else {
        SessionOutcome::Exited
    };
    let exit = GameExit {
        version_id: info.version_id.clone(),
        exit_code: report.code,
        crashed,
        killed,
        duration_ms: exited_at.saturating_sub(info.running_since),
    };

    let mut problems = Vec::new();
    let log_path = match end.failure {
        // 收尾不正常时 petalfall-launch 已在日志里写下原因与结局并关闭，这里只接着用它的路径。
        Some(failure) => {
            problems.push(CoreError::from(failure.error));
            failure.log_path
        }
        None => match end.log {
            Some(log) => match close_log(log, exited_at, &exit, outcome).await {
                Ok(path) => Some(path),
                Err(err) => {
                    problems.push(err);
                    None
                }
            },
            None => None,
        },
    };
    Closed {
        exit,
        report,
        exited_at,
        log_path,
        problems,
    }
}

/// 诊断这一局的崩溃：会话日志尾部、工作目录里这一局写下的崩溃报告与 JVM 错误日志一并扫。哪一份读不了只跳过
/// 那一份，原因记进 `problems`。`game_end` 是会话日志里游戏输出的终点（之后是退出后命令的输出），见
/// [`read_tail_for_diagnosis`]。
async fn diagnose_crash(
    info: &RunInfo,
    report: &ExitReport,
    exited_at: u64,
    log_path: Option<&Path>,
    game_end: Option<u64>,
    problems: &mut Vec<CoreError>,
) -> CrashReport {
    // 日志文件在就读文件尾部：崩溃报告本体常有几百行，退出时缓存的 500 行未必装得下。
    // 日志没能建立时退回到缓存的最近几行，那仍是这一局的现场。
    let tail = match log_path {
        Some(path) => match read_tail_for_diagnosis(path, game_end).await {
            Ok(tail) => Some(tail),
            Err(err) => {
                problems.push(err);
                None
            }
        },
        None => None,
    };
    // 行号按整份日志计，日志页与诊断页对得上；没有日志文件时只能按缓存里的顺序编号。
    let numbered: Vec<(&str, u64)> = match &tail {
        Some(tail) => tail
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.source == LogSource::Game)
            .map(|(index, e)| (e.text.as_str(), tail.first_line + index as u64))
            .collect(),
        None => report
            .recent_lines
            .iter()
            .enumerate()
            .map(|(index, line)| (line.as_str(), index as u64 + 1))
            .collect(),
    };
    // 游戏自己写下的崩溃报告与 JVM 错误日志：找不到是常态，找不了或读不了的只跳过那一份并如实上报。
    let started_at = info.clock.started_at();
    let found = [
        (
            CrashSource::CrashReport,
            find_crash_report(&info.working_dir, started_at).await,
        ),
        (
            CrashSource::HsErr,
            find_hs_err(&info.working_dir, info.pid, started_at).await,
        ),
    ];
    let mut extra: Vec<(CrashSource, String, String)> = Vec::new();
    for (source, path) in found {
        let path = match path {
            Ok(Some(path)) => path,
            Ok(None) => continue,
            Err(err) => {
                problems.push(err);
                continue;
            }
        };
        match read_head_for_diagnosis(&path).await {
            Ok(text) => extra.push((source, path.display().to_string(), text)),
            Err(err) => problems.push(err),
        }
    }
    let mut inputs = vec![ScanInput {
        source: CrashSource::SessionLog,
        path: log_path.map(|path| path.display().to_string()),
        lines: numbered,
    }];
    inputs.extend(
        extra
            .iter()
            .map(|(source, path, text)| ScanInput::numbered(*source, Some(path.clone()), text)),
    );
    let mut crash = CrashReport::from_sources(&inputs, report.code);
    if let Err(err) = crash.join_suspects(&info.working_dir).await {
        problems.push(err);
    }
    crash.at = Some(exited_at);
    crash.session_started_at = log_path.map(|_| info.clock.started_at());
    crash.java = Some(info.java.clone());
    crash.max_memory_mb = Some(info.max_memory_mb);
    crash.warnings = info.warnings.clone();
    crash
}

/// 崩溃排查的一轮试跑：与 [`GameRun`] 同一套进程与会话日志，收尾不记游玩时长、不存崩溃报告。
pub(crate) struct TrialRun {
    run: GameRun,
}

impl TrialRun {
    pub(crate) fn new(run: GameRun) -> Self {
        Self { run }
    }

    pub(crate) fn kill_switch(&self) -> KillSwitch {
        self.run.kill_switch()
    }

    /// 这一局的会话时钟，与游戏输出行的时刻同源。
    pub(crate) fn clock(&self) -> SessionClock {
        self.run.info.clock
    }

    pub(crate) fn running_since(&self) -> u64 {
        self.run.running_since()
    }

    /// 等进程退出并收尾：写会话日志的结局；判定为崩溃时按与玩家那一局同一套来源（会话日志、crash-reports、
    /// hs_err）诊断，报告只交回调用方。
    pub(crate) async fn finish(self) -> TrialFinished {
        let (info, end) = self.run.wait().await;
        settle_trial(info, end).await
    }
}

/// 试跑的收尾产物。
pub(crate) struct TrialFinished {
    pub exit: GameExit,
    /// `exit.crashed` 时的诊断；没崩为 `None`。
    pub crash: Option<CrashReport>,
    pub session_log: Option<PathBuf>,
    /// 收尾中遇到的问题，只记日志，不影响判定。
    pub problems: Vec<CoreError>,
}

/// 准入被拒的原因，序列化成 BUSY 的 `detail.reason`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BusyReason {
    /// 另一局正在加载：同一时刻只放一局加载。两局同时走加载阶段会争同一批文件下载。
    Loading,
    /// 另一局在用同一个工作目录（同一游戏目录里两个不隔离的实例）：两局会写同一份存档、配置与日志。
    WorkingDir,
    /// 加载与运行中的局数到了上限。
    Limit,
}

/// 会话表此刻不收这次启动。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", busy_text(self))]
pub struct SessionBusy {
    pub reason: BusyReason,
    /// 挡住它的那一局：Limit 时是表里最后一条，Loading 时是正在加载的那一条，WorkingDir 时是占着同一工作目录的
    /// 那一条。
    pub version_id: String,
    /// 挡住它的那一局已经跑起来（否则还在加载）。
    pub running: bool,
}

fn busy_text(busy: &SessionBusy) -> String {
    let state = if busy.running {
        "正在运行"
    } else {
        "正在启动"
    };
    match busy.reason {
        // 上限只会是 1，沿用单局时的说法，界面与日志里看到的报错不变。
        BusyReason::Limit => format!("{} {state}，同一时间只能运行一个游戏", busy.version_id),
        BusyReason::Loading => format!("{} 正在启动，完成后才能启动其他实例", busy.version_id),
        BusyReason::WorkingDir => format!(
            "{} {state}，与此实例共用工作目录。请为其中一个实例开启隔离后再同时运行",
            busy.version_id
        ),
    }
}

/// 同一个会话 id 不能登记两局。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("会话 {0} 已存在")]
pub struct DuplicateSession(pub String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReserveRefused {
    #[error(transparent)]
    Busy(#[from] SessionBusy),
    #[error(transparent)]
    Duplicate(#[from] DuplicateSession),
}

/// 表里的一局，共用存档检查遍历用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Occupant {
    pub key: String,
    pub version_id: String,
    /// 这一局启动时（接回的是记录里）的游戏目录。
    pub game_dir: PathBuf,
    /// 已跑起来；`false` 为还在加载。
    pub running: bool,
}

/// 已跑起来的一局的样子：查询运行中的游戏、落樱退出时留说明都用它。只存 core 的类型，DTO 由上层转。
#[derive(Clone)]
pub struct RunningSnapshot {
    pub version_id: String,
    pub pid: Option<u32>,
    pub started_at: u64,
    pub running_since: u64,
    pub offline: bool,
    pub reattached: bool,
    pub account: RecordAccount,
    pub marker: LogMarker,
    pub game_log_file: PathBuf,
    /// 这一局的工作目录：接回的一局按它进会话表的工作目录互斥。
    pub working_dir: PathBuf,
    /// 这一局生效的最大堆，MB：之后的启动按在跑各局之和给内存合计提醒。
    pub max_memory_mb: u32,
}

/// 运行中与加载中的各局。从开始启动起就登记：加载阶段同样要占住名额，否则两次启动会同时走加载。
/// 锁里只做比较、字段赋值与克隆。
pub struct GameSessions {
    table: Mutex<Table>,
    limit: Option<usize>,
}

struct Table {
    /// 按登记先后。
    entries: Vec<Entry>,
    next_ticket: u64,
    /// 旧位置上留着一份没接回的记录：再往那里写会盖掉它，本进程内的新局一律写新目录。
    legacy_pinned: bool,
}

struct Entry {
    ticket: u64,
    key: String,
    version_id: String,
    game_dir: PathBuf,
    /// 这一局的工作目录：加载中由 [`SessionReservation::bind_working_dir`] 登记，接回的取自记录。还没登记时为
    /// `None`，不参与工作目录互斥。
    working_dir: Option<PathBuf>,
    /// 这一局在用的 natives 目录（继承链根的）；没登记或接回时读不出继承链为 `None`。
    natives_dir: Option<PathBuf>,
    /// 这一局的接回记录写在哪；加载中还没定时为 `None`。
    record: Option<RecordSlot>,
    /// 进程起来后才有；`None` 表示还在加载。
    run: Option<Running>,
}

struct Running {
    kill: KillSwitch,
    snapshot: RunningSnapshot,
}

impl Table {
    fn has_key(&self, key: &str) -> bool {
        self.entries.iter().any(|entry| entry.key == key)
    }

    fn issue_ticket(&mut self) -> u64 {
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        ticket
    }

    fn entry_mut(&mut self, ticket: u64) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|entry| entry.ticket == ticket)
    }
}

/// 一局的凭据，游戏退出后凭它从表里拿掉；过期的凭据什么都不动。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionTicket(u64);

/// 加载阶段的一条预留；没 occupy 就被丢弃（失败、取消、panic）即从表里拿掉。
pub struct SessionReservation<'a> {
    sessions: &'a GameSessions,
    ticket: u64,
    /// 转为运行中之后由凭据负责拿掉，丢弃时不再动表。
    armed: bool,
}

impl GameSessions {
    /// `limit` 为同时加载与运行的局数上限，`None` 不设上限；开机接回（adopt）不受它约束。
    pub fn new(limit: Option<usize>) -> Self {
        // 上限为 0 时一局也开不了，报忙时也找不出挡住它的那一局：只会是装配写错了。
        assert_ne!(limit, Some(0), "会话表的局数上限不能为 0");
        Self {
            table: Mutex::new(Table {
                entries: Vec::new(),
                next_ticket: 0,
                legacy_pinned: false,
            }),
            limit,
        }
    }

    fn table(&self) -> MutexGuard<'_, Table> {
        // 临界区里只有字段赋值与克隆，不会 panic；真中毒说明程序已处于未知状态，直接崩。
        self.table.lock().expect("会话表的锁已中毒")
    }

    /// 依次判：key 重复报 Duplicate；到上限报 Busy{Limit}；有别的局在加载报 Busy{Loading}；否则登记为加载中。
    pub fn reserve_loading(
        &self,
        key: &str,
        version_id: &str,
        game_dir: &Path,
    ) -> std::result::Result<SessionReservation<'_>, ReserveRefused> {
        let mut table = self.table();
        if table.has_key(key) {
            return Err(DuplicateSession(key.to_owned()).into());
        }
        if let Some(limit) = self.limit
            && table.entries.len() >= limit
            && let Some(last) = table.entries.last()
        {
            return Err(SessionBusy {
                reason: BusyReason::Limit,
                version_id: last.version_id.clone(),
                running: last.run.is_some(),
            }
            .into());
        }
        if let Some(loading) = table.entries.iter().find(|entry| entry.run.is_none()) {
            return Err(SessionBusy {
                reason: BusyReason::Loading,
                version_id: loading.version_id.clone(),
                running: false,
            }
            .into());
        }
        let ticket = table.issue_ticket();
        table.entries.push(Entry {
            ticket,
            key: key.to_owned(),
            version_id: version_id.to_owned(),
            game_dir: game_dir.to_path_buf(),
            working_dir: None,
            natives_dir: None,
            record: None,
            run: None,
        });
        Ok(SessionReservation {
            sessions: self,
            ticket,
            armed: true,
        })
    }

    /// 开机接回的一局直接记为运行中，不看上限、加载中的局与工作目录：游戏已经在跑，拒收也停不下它。它的工作目录
    /// （取自快照）与 `natives_dir`（继承链根的，读不出继承链时为 `None`）照样登记，之后的启动按它们判。
    pub fn adopt(
        &self,
        key: &str,
        game_dir: &Path,
        record: RecordSlot,
        kill: KillSwitch,
        snapshot: RunningSnapshot,
        natives_dir: Option<PathBuf>,
    ) -> std::result::Result<SessionTicket, DuplicateSession> {
        let mut table = self.table();
        if table.has_key(key) {
            return Err(DuplicateSession(key.to_owned()));
        }
        let ticket = table.issue_ticket();
        table.entries.push(Entry {
            ticket,
            key: key.to_owned(),
            version_id: snapshot.version_id.clone(),
            game_dir: game_dir.to_path_buf(),
            working_dir: Some(snapshot.working_dir.clone()),
            natives_dir,
            record: Some(record),
            run: Some(Running { kill, snapshot }),
        });
        Ok(SessionTicket(ticket))
    }

    /// 从表里拿掉凭据对应的那一局。凭据过期（那一局已经拿掉）时什么都不做。
    pub fn release(&self, ticket: SessionTicket) {
        self.table()
            .entries
            .retain(|entry| entry.ticket != ticket.0);
    }

    /// 全部局（含加载中），按登记先后。
    ///
    /// 不隔离的实例共用同一份存档，备份或恢复共用存档前要知道是不是别的实例正开着游戏。
    pub fn occupants(&self) -> Vec<Occupant> {
        self.table()
            .entries
            .iter()
            .map(|entry| Occupant {
                key: entry.key.clone(),
                version_id: entry.version_id.clone(),
                game_dir: entry.game_dir.clone(),
                running: entry.run.is_some(),
            })
            .collect()
    }

    /// 已跑起来的各局 `(key, 快照)`，按登记先后。
    pub fn running(&self) -> Vec<(String, RunningSnapshot)> {
        self.table()
            .entries
            .iter()
            .filter_map(|entry| {
                entry
                    .run
                    .as_ref()
                    .map(|run| (entry.key.clone(), run.snapshot.clone()))
            })
            .collect()
    }

    /// 此刻已跑起来的各局（加载中的不算，`except_key` 那一局不算），按登记先后，交给
    /// [`crate::LaunchRequest::others`]。
    pub fn others(&self, except_key: &str) -> OtherSessions {
        let running = self
            .table()
            .entries
            .iter()
            .filter(|entry| entry.key != except_key)
            .filter_map(|entry| {
                entry.run.as_ref().map(|run| OtherSession {
                    version_id: entry.version_id.clone(),
                    max_heap_mb: run.snapshot.max_memory_mb,
                    natives_dir: entry.natives_dir.clone(),
                })
            })
            .collect();
        OtherSessions { running }
    }

    /// 按 key 取运行中那一局的结束句柄；没有这一局或还在加载时为 None。
    pub fn kill_switch(&self, key: &str) -> Option<KillSwitch> {
        self.table()
            .entries
            .iter()
            .find(|entry| entry.key == key)
            .and_then(|entry| entry.run.as_ref())
            .map(|run| run.kill.clone())
    }

    /// 开机时旧位置上留着一份没接回的记录：此后本进程内的新局一律写新目录。
    pub fn pin_legacy_record(&self) {
        self.table().legacy_pinned = true;
    }
}

impl SessionReservation<'_> {
    /// 在表锁内决定这一局的接回记录写哪：没被钉住、表里也没有别的局占着 Legacy 时给 Legacy，否则给 Dir；
    /// 结果记进这一条。判定与登记在同一把锁里，两局不会同时拿到 Legacy。
    pub fn claim_record_slot(&self) -> RecordSlot {
        let mut table = self.sessions.table();
        let legacy_taken = table.legacy_pinned
            || table.entries.iter().any(|entry| {
                entry.ticket != self.ticket && entry.record == Some(RecordSlot::Legacy)
            });
        let slot = if legacy_taken {
            RecordSlot::Dir
        } else {
            RecordSlot::Legacy
        };
        if let Some(entry) = table.entry_mut(self.ticket) {
            entry.record = Some(slot);
        }
        slot
    }

    /// 登记这一局解析出的工作目录：与表里别的局（加载中、在跑、接回的）登记过的逐个按
    /// [`crate::folders::same_path`] 比对，撞上时报 `WorkingDir`（挡路的是按登记先后的第一局），这一条不登记。
    /// 被拒后丢弃预留即放开，同一 key 能再预留。
    pub fn bind_working_dir(&self, dir: PathBuf) -> std::result::Result<(), SessionBusy> {
        let mut table = self.sessions.table();
        if let Some(holder) = table.entries.iter().find(|entry| {
            entry.ticket != self.ticket
                && entry
                    .working_dir
                    .as_deref()
                    .is_some_and(|other| crate::folders::same_path(other, &dir))
        }) {
            return Err(SessionBusy {
                reason: BusyReason::WorkingDir,
                version_id: holder.version_id.clone(),
                running: holder.run.is_some(),
            });
        }
        if let Some(entry) = table.entry_mut(self.ticket) {
            entry.working_dir = Some(dir);
        }
        Ok(())
    }

    /// 登记这一局要用的 natives 目录（继承链根的）：之后的启动按它判 natives 是否被占。
    pub fn set_natives_dir(&self, dir: PathBuf) {
        if let Some(entry) = self.sessions.table().entry_mut(self.ticket) {
            entry.natives_dir = Some(dir);
        }
    }

    /// 进程已经起来：转为运行中，此后凭凭据释放。
    pub fn occupy(mut self, kill: KillSwitch, snapshot: RunningSnapshot) -> SessionTicket {
        if let Some(entry) = self.sessions.table().entry_mut(self.ticket) {
            entry.run = Some(Running { kill, snapshot });
        }
        self.armed = false;
        SessionTicket(self.ticket)
    }
}

impl Drop for SessionReservation<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.sessions.release(SessionTicket(self.ticket));
        }
    }
}

/// 追加退出行、写结局、关闭日志。
async fn close_log(
    mut log: SessionLog,
    exited_at: u64,
    exit: &GameExit,
    outcome: SessionOutcome,
) -> Result<PathBuf> {
    let code = exit
        .exit_code
        .map_or_else(|| "未知".to_owned(), |code| code.to_string());
    let (level, text) = match outcome {
        SessionOutcome::Killed => (LauncherLevel::Info, format!("游戏已结束（退出码 {code}）")),
        SessionOutcome::Crashed => (
            LauncherLevel::Error,
            format!("游戏异常退出（退出码 {code}）"),
        ),
        _ => (LauncherLevel::Info, format!("游戏已退出（退出码 {code}）")),
    };
    log.write(exited_at, LogSource::Launcher, Some(level), &text)
        .await?;
    Ok(log.finish(exited_at, outcome).await?)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use petalfall_launch::logfile::{LATEST_LOG, logs_dir};
    use petalfall_launch::{LaunchCommand, read_log_tail};
    use std::path::Path;

    fn test_account() -> crate::reattach::RecordAccount {
        crate::reattach::RecordAccount {
            uuid: "0123456789abcdef0123456789abcdef".to_owned(),
            name: "Steve".to_owned(),
            account_type: petalfall_auth::AccountType::Microsoft,
        }
    }

    struct Started {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        version_dir: PathBuf,
        run: GameRun,
    }

    /// 绕开启动编排，直接把一条命令当作游戏跑起来。
    async fn start(program: &str, args: &[&str]) -> Started {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let version_dir = root.join("versions").join("1.21");
        let clock = SessionClock::start().unwrap();
        let log = SessionLog::create(&logs_dir(&version_dir), "1.21", clock.started_at())
            .await
            .unwrap();
        let command = LaunchCommand {
            program: PathBuf::from(program),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            working_dir: root.clone(),
            natives_dir: root.join("natives"),
            env: Vec::new(),
        };
        let session = petalfall_launch::spawn(&command, clock, &mut Some(log), None).unwrap();
        let info = RunInfo {
            version_id: "1.21".to_owned(),
            version_dir: version_dir.clone(),
            working_dir: root.clone(),
            data_dir: root.clone(),
            game_dir: root.clone(),
            clock,
            running_since: clock.now(),
            java: JavaUsed {
                major: 21,
                path: program.to_owned(),
                is_64bit: true,
            },
            max_memory_mb: 4096,
            warnings: Vec::new(),
            asset_effects: Vec::new(),
            screenshots_not_shared: false,
            pid: session.id(),
            offline: false,
            session_log: Some(logs_dir(&version_dir).join(LATEST_LOG)),
            account: test_account(),
        };
        Started {
            _tmp: tmp,
            root,
            version_dir,
            run: GameRun::new(info, session),
        }
    }

    async fn outcome(version_dir: &Path) -> SessionOutcome {
        read_log_tail(&logs_dir(version_dir).join(LATEST_LOG), 1 << 20, 100)
            .await
            .unwrap()
            .ended
            .expect("收尾后应写下结局")
            .outcome
    }

    fn crash_saved(version_dir: &Path) -> bool {
        version_dir
            .join(petalfall_instance::PETALFALL_META_DIR)
            .join(crate::crashdiag::CRASH_REPORT_FILE)
            .exists()
    }

    async fn played_ms(root: &Path) -> Option<u64> {
        let petalfall = crate::facade::Petalfall::for_test(
            crate::config::PetalfallConfig::default(),
            root.to_path_buf(),
            root.to_path_buf(),
        );
        petalfall
            .play_summaries()
            .await
            .unwrap()
            .get("1.21")
            .map(|s| s.last_played_at)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn nonzero_exit_is_a_crash_with_its_code() {
        let started = start("cmd", &["/C", "exit 3"]).await;
        let finished = started.run.finish().await;
        assert!(finished.problems.is_empty(), "{:?}", finished.problems);
        assert_eq!(finished.exit.exit_code, Some(3));
        assert!(finished.exit.crashed);
        assert!(!finished.exit.killed);
        assert_eq!(outcome(&started.version_dir).await, SessionOutcome::Crashed);
        assert!(crash_saved(&started.version_dir));
        assert!(played_ms(&started.root).await.is_some());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn player_kill_is_not_a_crash_but_still_counts_as_played() {
        let started = start("ping", &["-n", "30", "127.0.0.1"]).await;
        let kill = started.run.kill_switch();
        let waiting = tokio::spawn(started.run.finish());
        assert!(kill.kill().await.unwrap(), "进程还在跑，应结束成功");
        let finished = waiting.await.unwrap();
        assert!(finished.problems.is_empty(), "{:?}", finished.problems);
        assert!(finished.exit.killed);
        assert!(!finished.exit.crashed);
        assert_eq!(outcome(&started.version_dir).await, SessionOutcome::Killed);
        assert!(!crash_saved(&started.version_dir));
        assert!(played_ms(&started.root).await.is_some());
        // 进程已经退出后再结束：没有可结束的进程。
        assert!(!kill.kill().await.unwrap());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn clean_exit_is_neither_crash_nor_kill() {
        let started = start("cmd", &["/C", "exit 0"]).await;
        let finished = started.run.finish().await;
        assert_eq!(finished.exit.exit_code, Some(0));
        assert!(!finished.exit.crashed);
        assert!(!finished.exit.killed);
        assert_eq!(outcome(&started.version_dir).await, SessionOutcome::Exited);
        assert!(!crash_saved(&started.version_dir));
    }

    /// 一局跑着的假游戏：半分钟后自己退出，测完由 [`end`] 结束掉。
    async fn running_game() -> Started {
        start("ping", &["-n", "30", "127.0.0.1"]).await
    }

    /// 凭表里的结束句柄结束这一局，等它收尾：句柄确实属于这个进程才会报玩家结束。
    async fn end(sessions: &GameSessions, key: &str, started: Started) {
        let Started { _tmp, run, .. } = started;
        let waiting = tokio::spawn(run.finish());
        let kill = sessions.kill_switch(key).expect("这一局应在表里跑着");
        assert!(kill.kill().await.unwrap(), "{key} 应还在跑");
        assert!(waiting.await.unwrap().exit.killed);
    }

    fn busy(reason: BusyReason, version_id: &str, running: bool) -> ReserveRefused {
        ReserveRefused::Busy(SessionBusy {
            reason,
            version_id: version_id.to_owned(),
            running,
        })
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn limit_one_refuses_a_second_game_while_loading_and_while_running() {
        let dir = Path::new(r"C:\games\.minecraft");
        let sessions = GameSessions::new(Some(1));
        let loading = sessions.reserve_loading("t1", "a", dir).unwrap();
        let refused = sessions.reserve_loading("t2", "b", dir).err().unwrap();
        assert_eq!(refused, busy(BusyReason::Limit, "a", false));
        assert_eq!(refused.to_string(), "a 正在启动，同一时间只能运行一个游戏");
        assert!(
            sessions.kill_switch("t1").is_none(),
            "加载中没有可结束的进程"
        );

        let started = running_game().await;
        let ticket = loading.occupy(started.run.kill_switch(), started.run.snapshot());
        let refused = sessions.reserve_loading("t2", "b", dir).err().unwrap();
        assert_eq!(refused, busy(BusyReason::Limit, "a", true));
        assert_eq!(refused.to_string(), "a 正在运行，同一时间只能运行一个游戏");
        assert_eq!(serde_json::to_value(BusyReason::Limit).unwrap(), "limit");
        assert_eq!(
            serde_json::to_value(BusyReason::Loading).unwrap(),
            "loading"
        );

        end(&sessions, "t1", started).await;
        sessions.release(ticket);
        assert!(sessions.occupants().is_empty());
        assert!(sessions.reserve_loading("t2", "b", dir).is_ok());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn without_a_limit_only_a_loading_game_blocks_another() {
        let dir_a = Path::new(r"C:\games\a");
        let dir_b = Path::new(r"D:\games\b");
        let sessions = GameSessions::new(None);
        let loading = sessions.reserve_loading("t1", "a", dir_a).unwrap();
        let refused = sessions.reserve_loading("t2", "b", dir_b).err().unwrap();
        assert_eq!(refused, busy(BusyReason::Loading, "a", false));
        assert_eq!(refused.to_string(), "a 正在启动，完成后才能启动其他实例");

        let started = running_game().await;
        let _ticket = loading.occupy(started.run.kill_switch(), started.run.snapshot());
        let second = sessions.reserve_loading("t2", "b", dir_b).unwrap();
        assert_eq!(
            sessions.occupants(),
            [
                Occupant {
                    key: "t1".to_owned(),
                    version_id: "a".to_owned(),
                    game_dir: dir_a.to_path_buf(),
                    running: true,
                },
                Occupant {
                    key: "t2".to_owned(),
                    version_id: "b".to_owned(),
                    game_dir: dir_b.to_path_buf(),
                    running: false,
                },
            ]
        );
        assert_eq!(sessions.running().len(), 1);

        drop(second);
        end(&sessions, "t1", started).await;
    }

    #[test]
    fn dropped_reservation_leaves_the_table_and_stale_tickets_do_not_touch_it() {
        let dir = Path::new(r"C:\games\.minecraft");
        let sessions = GameSessions::new(Some(1));
        drop(sessions.reserve_loading("t1", "a", dir).unwrap());
        assert!(sessions.occupants().is_empty());

        let current = sessions.reserve_loading("t2", "b", dir).unwrap();
        // 上一条（凭据 0）早已拿掉，它的凭据不能拿掉现在这一条。
        sessions.release(SessionTicket(0));
        assert_eq!(
            sessions.reserve_loading("t3", "c", dir).err(),
            Some(busy(BusyReason::Limit, "b", false))
        );
        drop(current);
        assert!(sessions.reserve_loading("t3", "c", dir).is_ok());
    }

    #[test]
    fn a_duplicate_key_is_refused_before_the_busy_checks_and_changes_nothing() {
        let dir = Path::new(r"C:\games\.minecraft");
        let sessions = GameSessions::new(None);
        let _loading = sessions.reserve_loading("t1", "a", dir).unwrap();
        assert_eq!(
            sessions
                .reserve_loading("t1", "b", Path::new(r"D:\other"))
                .err(),
            Some(ReserveRefused::Duplicate(DuplicateSession("t1".to_owned())))
        );
        assert_eq!(
            sessions.occupants(),
            [Occupant {
                key: "t1".to_owned(),
                version_id: "a".to_owned(),
                game_dir: dir.to_path_buf(),
                running: false,
            }]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_legacy_record_goes_to_one_game_at_a_time_and_never_once_pinned() {
        let dir = Path::new(r"C:\games\.minecraft");
        let sessions = GameSessions::new(None);
        let first = sessions.reserve_loading("t1", "a", dir).unwrap();
        assert_eq!(first.claim_record_slot(), RecordSlot::Legacy);
        let a = running_game().await;
        let ticket_a = first.occupy(a.run.kill_switch(), a.run.snapshot());

        let second = sessions.reserve_loading("t2", "b", dir).unwrap();
        assert_eq!(second.claim_record_slot(), RecordSlot::Dir);
        let b = running_game().await;
        let _ticket_b = second.occupy(b.run.kill_switch(), b.run.snapshot());

        // 占着旧位置的那一局拿掉后，旧位置又空出来。
        end(&sessions, "t1", a).await;
        sessions.release(ticket_a);
        let third = sessions.reserve_loading("t3", "c", dir).unwrap();
        assert_eq!(third.claim_record_slot(), RecordSlot::Legacy);
        drop(third);

        sessions.pin_legacy_record();
        let fourth = sessions.reserve_loading("t4", "d", dir).unwrap();
        assert_eq!(fourth.claim_record_slot(), RecordSlot::Dir);
        drop(fourth);
        end(&sessions, "t2", b).await;

        let pinned = GameSessions::new(None);
        pinned.pin_legacy_record();
        let only = pinned.reserve_loading("t1", "a", dir).unwrap();
        assert_eq!(only.claim_record_slot(), RecordSlot::Dir);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn adopted_games_ignore_the_limit_and_each_has_its_own_kill_switch() {
        let dir_a = Path::new(r"C:\games\a");
        let dir_b = Path::new(r"D:\games\b");
        let sessions = GameSessions::new(Some(1));
        let a = running_game().await;
        let b = running_game().await;
        let pids = [a.run.pid(), b.run.pid()];
        sessions
            .adopt(
                "reattach-a",
                dir_a,
                RecordSlot::Legacy,
                a.run.kill_switch(),
                a.run.snapshot(),
                None,
            )
            .unwrap();
        sessions
            .adopt(
                "reattach-b",
                dir_b,
                RecordSlot::Dir,
                b.run.kill_switch(),
                b.run.snapshot(),
                None,
            )
            .unwrap();
        assert_eq!(
            sessions.adopt(
                "reattach-a",
                dir_a,
                RecordSlot::Dir,
                a.run.kill_switch(),
                a.run.snapshot(),
                None,
            ),
            Err(DuplicateSession("reattach-a".to_owned()))
        );

        let running = sessions.running();
        assert_eq!(
            running
                .iter()
                .map(|(key, snapshot)| (key.as_str(), snapshot.pid, snapshot.reattached))
                .collect::<Vec<_>>(),
            [
                ("reattach-a", pids[0], false),
                ("reattach-b", pids[1], false),
            ]
        );
        assert_eq!(
            sessions
                .occupants()
                .iter()
                .map(|o| (o.version_id.as_str(), o.game_dir.as_path(), o.running))
                .collect::<Vec<_>>(),
            [("1.21", dir_a, true), ("1.21", dir_b, true)]
        );
        // 接回的两局已经到了上限，新的启动照样被挡住。
        assert_eq!(
            sessions.reserve_loading("t1", "c", dir_a).err(),
            Some(busy(BusyReason::Limit, "1.21", true))
        );
        assert!(sessions.kill_switch("missing").is_none());

        // 结束 b 只结束 b：a 那一局之后还能被结束，说明它一直在跑。
        end(&sessions, "reattach-b", b).await;
        end(&sessions, "reattach-a", a).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn kill_switch_is_none_for_a_game_still_loading() {
        let dir = Path::new(r"C:\games\.minecraft");
        let sessions = GameSessions::new(None);
        let a = running_game().await;
        sessions
            .adopt(
                "reattach-a",
                dir,
                RecordSlot::Legacy,
                a.run.kill_switch(),
                a.run.snapshot(),
                None,
            )
            .unwrap();
        let _loading = sessions.reserve_loading("t1", "b", dir).unwrap();
        assert!(sessions.kill_switch("t1").is_none());
        assert_eq!(sessions.running().len(), 1);
        end(&sessions, "reattach-a", a).await;
    }

    fn working_dir_busy(version_id: &str, running: bool) -> SessionBusy {
        SessionBusy {
            reason: BusyReason::WorkingDir,
            version_id: version_id.to_owned(),
            running,
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_working_dir_already_bound_or_adopted_is_refused_and_leaves_the_table_as_it_was() {
        let game_dir = Path::new(r"C:\games\.minecraft");
        let sessions = GameSessions::new(None);
        let first = sessions.reserve_loading("t-a", "a", game_dir).unwrap();
        first
            .bind_working_dir(PathBuf::from(r"C:\games\.minecraft"))
            .unwrap();
        let a = running_game().await;
        let _ticket_a = first.occupy(a.run.kill_switch(), a.run.snapshot());
        // 接回的一局按快照里的工作目录登记。
        let b = running_game().await;
        let b_dir = b.run.working_dir().to_path_buf();
        sessions
            .adopt(
                "reattach-b",
                game_dir,
                RecordSlot::Dir,
                b.run.kill_switch(),
                b.run.snapshot(),
                None,
            )
            .unwrap();
        let before = sessions.occupants();

        let third = sessions.reserve_loading("t-c", "c", game_dir).unwrap();
        // 大小写与末尾分隔符不同仍是同一个目录。
        let refused = third
            .bind_working_dir(PathBuf::from(r"c:/GAMES/.minecraft/"))
            .unwrap_err();
        assert_eq!(refused, working_dir_busy("a", true));
        assert_eq!(
            refused.to_string(),
            "a 正在运行，与此实例共用工作目录。请为其中一个实例开启隔离后再同时运行"
        );
        assert_eq!(
            serde_json::to_value(BusyReason::WorkingDir).unwrap(),
            "working_dir"
        );
        assert_eq!(
            third.bind_working_dir(b_dir.clone()),
            Err(working_dir_busy("1.21", true))
        );
        drop(third);
        assert_eq!(sessions.occupants(), before);

        // 被拒之后同一个 key 照样能再预留，换一个目录就放行；登记下的目录随后同样挡别人。
        let third = sessions.reserve_loading("t-c", "c", game_dir).unwrap();
        third
            .bind_working_dir(PathBuf::from(r"C:\games\.minecraft\versions\c"))
            .unwrap();
        let c = running_game().await;
        let _ticket_c = third.occupy(c.run.kill_switch(), c.run.snapshot());
        let fourth = sessions.reserve_loading("t-d", "d", game_dir).unwrap();
        assert_eq!(
            fourth.bind_working_dir(PathBuf::from(r"C:\games\.minecraft\versions\C")),
            Err(working_dir_busy("c", true))
        );
        drop(fourth);

        end(&sessions, "t-c", c).await;
        end(&sessions, "reattach-b", b).await;
        end(&sessions, "t-a", a).await;
    }

    #[test]
    fn the_working_dir_message_names_a_game_still_loading() {
        assert_eq!(
            working_dir_busy("a", false).to_string(),
            "a 正在启动，与此实例共用工作目录。请为其中一个实例开启隔离后再同时运行"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn others_lists_the_running_games_in_order_without_the_loading_or_excepted_one() {
        let game_dir = Path::new(r"C:\games\.minecraft");
        let vanilla = PathBuf::from(r"C:\games\.minecraft\versions\1.21\1.21-natives");
        let older = PathBuf::from(r"C:\games\.minecraft\versions\1.20.1\1.20.1-natives");
        let sessions = GameSessions::new(None);
        let a = running_game().await;
        sessions
            .adopt(
                "reattach-a",
                game_dir,
                RecordSlot::Legacy,
                a.run.kill_switch(),
                a.run.snapshot(),
                Some(vanilla.clone()),
            )
            .unwrap();
        let second = sessions.reserve_loading("t-b", "b", game_dir).unwrap();
        second.set_natives_dir(older.clone());
        let b = running_game().await;
        let _ticket_b = second.occupy(b.run.kill_switch(), b.run.snapshot());
        let third = sessions.reserve_loading("t-c", "c", game_dir).unwrap();
        third.set_natives_dir(vanilla.clone());

        let others = sessions.others("t-c");
        assert_eq!(
            others,
            OtherSessions {
                running: vec![
                    OtherSession {
                        version_id: "1.21".to_owned(),
                        max_heap_mb: 4096,
                        natives_dir: Some(vanilla.clone()),
                    },
                    OtherSession {
                        version_id: "b".to_owned(),
                        max_heap_mb: 4096,
                        natives_dir: Some(older.clone()),
                    },
                ],
            }
        );
        assert_eq!(others.heap_mb(), 8192);
        assert_eq!(
            others.natives_holder(Path::new(
                r"c:/games/.MINECRAFT/versions/1.21/1.21-natives/"
            )),
            Some("1.21")
        );
        assert_eq!(others.natives_holder(&older), Some("b"));
        assert_eq!(
            others.natives_holder(Path::new(r"C:\games\.minecraft\versions\26.1\26.1-natives")),
            None
        );
        assert_eq!(
            sessions
                .others("t-b")
                .running
                .iter()
                .map(|other| other.version_id.as_str())
                .collect::<Vec<_>>(),
            ["1.21"]
        );
        assert_eq!(OtherSessions::default().heap_mb(), 0);

        drop(third);
        end(&sessions, "t-b", b).await;
        end(&sessions, "reattach-a", a).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn bookkeeping_failure_is_reported_without_hiding_the_exit() {
        let started = start("cmd", &["/C", "exit 0"]).await;
        // 游玩记录损坏：退出结果照常交出，记账失败作为问题一并交出。
        std::fs::write(
            started.root.join(crate::playtime::PLAYTIME_FILE),
            "{ broken",
        )
        .unwrap();
        let finished = started.run.finish().await;
        assert_eq!(finished.exit.exit_code, Some(0));
        assert_eq!(finished.problems.len(), 1);
    }

    /// 等待失败后的现场：petalfall-launch 已把读到的游戏输出与原因、结局写进会话日志并关闭。
    struct WaitFailed {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        version_dir: PathBuf,
        info: RunInfo,
        end: SessionEnd,
    }

    async fn wait_failed(terminated_by_launcher: bool) -> WaitFailed {
        use petalfall_launch::{ExitReport, LaunchError, SessionFailure};

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let version_dir = root.join("versions").join("1.21");
        let clock = SessionClock::start().unwrap();
        let running_since = clock.now();
        let mut log = SessionLog::create(&logs_dir(&version_dir), "1.21", clock.started_at())
            .await
            .unwrap();
        let oom = "java.lang.OutOfMemoryError: Java heap space";
        log.write(clock.now(), LogSource::Game, None, oom)
            .await
            .unwrap();
        log.write(
            clock.now(),
            LogSource::Launcher,
            Some(LauncherLevel::Error),
            "等待游戏进程结束失败：句柄已失效（退出码 未知）",
        )
        .await
        .unwrap();
        let outcome = if terminated_by_launcher {
            SessionOutcome::Killed
        } else {
            SessionOutcome::Crashed
        };
        let log_path = log.finish(clock.now(), outcome).await.unwrap();
        let info = RunInfo {
            version_id: "1.21".to_owned(),
            version_dir: version_dir.clone(),
            working_dir: root.clone(),
            data_dir: root.clone(),
            game_dir: root.clone(),
            clock,
            running_since,
            java: JavaUsed {
                major: 21,
                path: "java".to_owned(),
                is_64bit: true,
            },
            max_memory_mb: 4096,
            warnings: Vec::new(),
            asset_effects: Vec::new(),
            screenshots_not_shared: false,
            pid: None,
            offline: false,
            session_log: Some(log_path.clone()),
            account: test_account(),
        };
        let end = SessionEnd {
            report: ExitReport {
                code: None,
                success: false,
                recent_lines: vec![oom.to_owned()],
                terminated_by_launcher,
            },
            log: None,
            failure: Some(SessionFailure {
                error: LaunchError::Wait(std::io::Error::other("句柄已失效")),
                log_path: Some(log_path),
            }),
            kill_requests: Default::default(),
        };
        WaitFailed {
            _tmp: tmp,
            root,
            version_dir,
            info,
            end,
        }
    }

    async fn last_crash_of(root: &Path) -> Option<CrashReport> {
        crate::facade::Petalfall::for_test(
            crate::config::PetalfallConfig::default(),
            root.to_path_buf(),
            root.to_path_buf(),
        )
        .last_crash("1.21")
        .await
        .unwrap()
    }

    /// 等待进程本身失败：这一局照样记游玩时长、存下这一局的崩溃报告（从已落盘的会话日志诊断），
    /// 那次失败作为问题交出。否则界面按崩溃去读的是上一局的报告。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn wait_failure_still_records_play_and_saves_this_crash() {
        let failed = wait_failed(false).await;
        let finished = settle(failed.info, failed.end).await;

        assert_eq!(finished.exit.exit_code, None);
        assert!(finished.exit.crashed);
        assert!(!finished.exit.killed);
        assert_eq!(finished.problems.len(), 1, "{:?}", finished.problems);
        assert!(
            matches!(
                &finished.problems[0],
                CoreError::Launch(petalfall_launch::LaunchError::Wait(_))
            ),
            "{:?}",
            finished.problems[0]
        );
        let crash = last_crash_of(&failed.root)
            .await
            .expect("应存下这一局的崩溃");
        assert_eq!(crash.exit_code, None);
        assert_eq!(
            crash
                .diagnoses
                .iter()
                .map(|clue| clue.category)
                .collect::<Vec<_>>(),
            [petalfall_launch::CrashCategory::OutOfMemory]
        );
        assert!(crash.log_path.is_some(), "应能找回这一局的会话日志");
        assert!(played_ms(&failed.root).await.is_some());
        // 结局由 petalfall-launch 写过一次，这里不再追加。
        assert_eq!(outcome(&failed.version_dir).await, SessionOutcome::Crashed);
    }

    /// 玩家点过结束之后等待失败：算玩家结束，不是崩溃，不存崩溃报告，时长照记。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn wait_failure_after_a_kill_is_a_kill_not_a_crash() {
        let failed = wait_failed(true).await;
        let finished = settle(failed.info, failed.end).await;

        assert!(finished.exit.killed);
        assert!(!finished.exit.crashed);
        assert_eq!(finished.problems.len(), 1, "{:?}", finished.problems);
        assert!(!crash_saved(&failed.version_dir));
        assert!(played_ms(&failed.root).await.is_some());
    }

    /// 试跑崩溃：诊断交回调用方，日志写下结局；不存崩溃报告、不记游玩时长。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn trial_crash_is_diagnosed_but_neither_saved_nor_counted_as_played() {
        let started = start(
            "cmd",
            &[
                "/C",
                "echo java.lang.OutOfMemoryError: Java heap space& exit 1",
            ],
        )
        .await;
        let finished = TrialRun::new(started.run).finish().await;

        assert!(finished.problems.is_empty(), "{:?}", finished.problems);
        assert_eq!(finished.exit.exit_code, Some(1));
        assert!(finished.exit.crashed);
        assert!(!finished.exit.killed);
        let crash = finished.crash.expect("崩溃时应交回诊断");
        assert_eq!(
            crash
                .diagnoses
                .iter()
                .map(|clue| clue.category)
                .collect::<Vec<_>>(),
            [petalfall_launch::CrashCategory::OutOfMemory]
        );
        assert_eq!(crash.exit_code, Some(1));
        let log = logs_dir(&started.version_dir).join(LATEST_LOG);
        assert_eq!(finished.session_log.as_deref(), Some(log.as_path()));
        assert_eq!(outcome(&started.version_dir).await, SessionOutcome::Crashed);
        assert!(!crash_saved(&started.version_dir));
        assert!(played_ms(&started.root).await.is_none());
        assert!(!started.root.join(crate::playtime::PLAYTIME_FILE).exists());
    }

    /// 试跑被启动器结束（判了通过）：不算崩溃，没有诊断，同样不记时长。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn trial_ended_by_the_launcher_has_no_crash_and_no_playtime() {
        let started = start("ping", &["-n", "30", "127.0.0.1"]).await;
        let trial = TrialRun::new(started.run);
        let kill = trial.kill_switch();
        let waiting = tokio::spawn(trial.finish());
        assert!(kill.kill().await.unwrap(), "进程还在跑，应结束成功");
        let finished = waiting.await.unwrap();

        assert!(finished.problems.is_empty(), "{:?}", finished.problems);
        assert!(finished.exit.killed);
        assert!(!finished.exit.crashed);
        assert!(finished.crash.is_none());
        assert_eq!(outcome(&started.version_dir).await, SessionOutcome::Killed);
        assert!(!crash_saved(&started.version_dir));
        assert!(played_ms(&started.root).await.is_none());
    }

    /// 落盘的崩溃报告本体（JSON）。
    fn saved_crash(version_dir: &Path) -> serde_json::Value {
        let bytes = std::fs::read(
            version_dir
                .join(petalfall_instance::PETALFALL_META_DIR)
                .join(crate::crashdiag::CRASH_REPORT_FILE),
        )
        .unwrap();
        serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()["report"].clone()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn access_violation_without_log_clues_falls_back_to_a_native_crash() {
        let started = start("cmd", &["/C", "exit -1073741819"]).await;
        let finished = started.run.finish().await;
        assert!(finished.problems.is_empty(), "{:?}", finished.problems);
        assert_eq!(finished.exit.exit_code, Some(-1_073_741_819));
        let report = saved_crash(&started.version_dir);
        let clues = report["diagnoses"].as_array().unwrap();
        assert_eq!(clues.len(), 1, "{clues:?}");
        assert_eq!(clues[0]["category"], "native_crash");
        assert_eq!(clues[0]["source"], "exit_code");
        assert_eq!(clues[0]["detail"], "0xC0000005");
        assert_eq!(clues[0]["line"], 0);
        assert_eq!(clues[0]["matched"], "");
        // 说明按退出码现算，不存；会话日志一项读报告时现找，也不存。
        assert_eq!(report["exit_code_note"], serde_json::Value::Null);
        assert_eq!(report["scanned_files"], serde_json::json!([]));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn crash_report_written_during_the_session_is_scanned() {
        let started = start("cmd", &["/C", "exit 1"]).await;
        let reports = started.root.join("crash-reports");
        std::fs::create_dir_all(&reports).unwrap();
        let path = reports.join("crash-2026-10-31_12.00.00-client.txt");
        std::fs::write(
            &path,
            "---- Minecraft Crash Report ----\nDescription: Unexpected error\n\njava.lang.OutOfMemoryError: Java heap space\n",
        )
        .unwrap();
        let finished = started.run.finish().await;
        assert!(finished.problems.is_empty(), "{:?}", finished.problems);
        let report = saved_crash(&started.version_dir);
        let clues = report["diagnoses"].as_array().unwrap();
        assert_eq!(clues.len(), 1, "{clues:?}");
        assert_eq!(clues[0]["category"], "out_of_memory");
        assert_eq!(clues[0]["source"], "crash_report");
        assert_eq!(clues[0]["line"], 4);
        assert_eq!(
            report["scanned_files"],
            serde_json::json!([{ "kind": "crash_report", "path": path.display().to_string() }])
        );
        assert_eq!(report["exit_code"], 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unreadable_crash_files_become_problems_and_the_report_is_still_saved() {
        use std::os::windows::fs::OpenOptionsExt;

        // crash-reports 是个文件而不是目录：列目录失败。
        let started = start("cmd", &["/C", "exit 3"]).await;
        std::fs::write(started.root.join("crash-reports"), b"not a dir").unwrap();
        let finished = started.run.finish().await;
        assert_eq!(finished.problems.len(), 1, "{:?}", finished.problems);
        assert!(crash_saved(&started.version_dir));

        // hs_err 被别的进程独占打开：找得到、读不了，那一份跳过。
        let started = start("cmd", &["/C", "exit 3"]).await;
        let pid = started.run.pid().expect("进程已经起来");
        let hs_err = started.root.join(format!("hs_err_pid{pid}.log"));
        std::fs::write(&hs_err, "# C  [ig9icd64.dll+0x57a41c]\n").unwrap();
        let _held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&hs_err)
            .unwrap();
        let finished = started.run.finish().await;
        assert_eq!(finished.problems.len(), 1, "{:?}", finished.problems);
        assert!(crash_saved(&started.version_dir));
        let report = saved_crash(&started.version_dir);
        assert_eq!(report["scanned_files"], serde_json::json!([]));
        assert!(
            report["diagnoses"]
                .as_array()
                .unwrap()
                .iter()
                .all(|clue| clue["category"] != "intel_graphics_driver")
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unlistable_crash_reports_do_not_drop_the_hs_err() {
        // 两份文件各自独立：列不出 crash-reports 只跳过崩溃报告，已找到的 JVM 错误日志照样参与扫描。
        let started = start("cmd", &["/C", "exit -1073741819"]).await;
        let pid = started.run.pid().expect("进程已经起来");
        std::fs::write(started.root.join("crash-reports"), b"not a dir").unwrap();
        let hs_err = started.root.join(format!("hs_err_pid{pid}.log"));
        std::fs::write(
            &hs_err,
            "# A fatal error has been detected by the Java Runtime Environment:\n#\n# C  [ig9icd64.dll+0x57a41c]\n",
        )
        .unwrap();
        let finished = started.run.finish().await;
        assert_eq!(finished.problems.len(), 1, "{:?}", finished.problems);
        let report = saved_crash(&started.version_dir);
        // 工作目录在实例目录之外（共享游戏目录），存的是绝对路径。
        let scanned = report["scanned_files"].as_array().unwrap();
        assert_eq!(scanned.len(), 1, "{scanned:?}");
        assert_eq!(scanned[0]["kind"], "hs_err");
        assert_eq!(scanned[0]["path"], hs_err.display().to_string());
        let clues = report["diagnoses"].as_array().unwrap();
        assert_eq!(clues.len(), 1, "{clues:?}");
        assert_eq!(clues[0]["category"], "intel_graphics_driver");
        assert_eq!(clues[0]["source"], "hs_err");
        assert_eq!(clues[0]["line"], 3);
        assert_eq!(clues[0]["detail"], "ig9icd64.dll");
    }

    async fn save_post_exit(version_dir: &Path, command: &str) {
        LaunchHooksStore::for_version_dir(version_dir)
            .save(&petalfall_instance::LaunchHooks {
                post_exit: Some(command.to_owned()),
                ..Default::default()
            })
            .await
            .unwrap();
    }

    async fn launcher_texts(version_dir: &Path) -> Vec<String> {
        read_log_tail(&logs_dir(version_dir).join(LATEST_LOG), 1 << 20, 100)
            .await
            .unwrap()
            .entries
            .into_iter()
            .filter(|entry| entry.source == LogSource::Launcher)
            .map(|entry| entry.text)
            .collect()
    }

    /// 游戏自己退出、退出后命令还没开始时点下的「结束游戏」冲的是游戏：按没有可结束的进程作答，命令照常执行完。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stop_queued_before_the_post_exit_command_starts_leaves_the_command_alone() {
        let started = start("cmd", &["/C", "exit 0"]).await;
        save_post_exit(&started.version_dir, "ping -n 2 127.0.0.1 >nul").await;
        let switch = started.run.kill_switch();
        let (info, end) = started.run.wait().await;
        let kill = switch.kill();
        tokio::pin!(kill);
        // 先推一下：结束请求在收尾开始之前就排进队列，回执要等收尾来答。
        tokio::select! {
            biased;
            _ = &mut kill => panic!("游戏已退出，收尾开始之前没人作答"),
            () = std::future::ready(()) => {}
        }

        let (finished, killed) = tokio::join!(settle(info, end), kill);

        assert!(!killed.unwrap(), "游戏已经退出，没有可结束的进程");
        assert!(!finished.exit.killed);
        let texts = launcher_texts(&started.version_dir).await;
        assert!(texts.iter().any(|t| t == "退出后命令执行完毕"), "{texts:?}");
        assert!(!texts.iter().any(|t| t == "退出后命令已结束"), "{texts:?}");
    }

    /// 退出后命令的输出比诊断读的日志尾部还多：诊断只读到游戏输出为止，游戏自己的崩溃行照样认得出。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn post_exit_output_does_not_push_the_game_crash_out_of_the_diagnosis() {
        let started = start(
            "cmd",
            &[
                "/C",
                "echo java.lang.OutOfMemoryError: Java heap space& exit 1",
            ],
        )
        .await;
        save_post_exit(
            &started.version_dir,
            &format!("for /L %i in (1,1,6000) do @echo {}", "x".repeat(100)),
        )
        .await;

        let finished = started.run.finish().await;

        assert!(finished.problems.is_empty(), "{:?}", finished.problems);
        assert!(finished.exit.crashed);
        let log = logs_dir(&started.version_dir).join(LATEST_LOG);
        assert!(
            std::fs::metadata(&log).unwrap().len()
                > crate::crashdiag::CRASH_LOG_TAIL_BYTES + 64 * 1024,
            "退出后命令的输出要比诊断读的尾部多"
        );
        let crash = last_crash_of(&started.root)
            .await
            .expect("应存下这一局的崩溃");
        assert_eq!(
            crash
                .diagnoses
                .iter()
                .map(|clue| clue.category)
                .collect::<Vec<_>>(),
            [petalfall_launch::CrashCategory::OutOfMemory]
        );
    }
}
