//! 崩溃排查：开始一次排查、查询进行中的排查；进度与结局经 [`CRASH_BISECT_EVENT`] 推送。
//!
//! 整台机器同一时间只有一次排查（[`CrashBisectSlot`]）。排查在会话表里占一条加载中的预留直到结束、从不转成运行态，
//! 所以排查期间启动游戏收到的是现有的 `busy`，运行中的游戏、接回记录与退出时的标记都看不到试跑。原实例以
//! `modifying` 连同继承链占住：试跑要读它的版本 JSON、客户端 jar 与 natives，改名、删除、移动、补全都要挡住，
//! Mod 改动与存档备份不受影响（副本是独立的）。

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use petalfall_base::error_with_causes;
use petalfall_core::data_format::GuardMode;
use petalfall_core::{
    BisectConclusion, BisectEvent, BisectReport, CancellationToken, CrashCategory, LaunchFailed,
    TrialKind, TrialRecord, TrialVerdict,
};
use serde::Serialize;
use serde_json::json;
use tauri::{AppHandle, Manager, State};
use tokio::sync::{mpsc, OwnedMutexGuard};

use crate::commands::error::code;
use crate::commands::instances::{InstanceActivity, InstanceLocks};
use crate::commands::launch::{launch_error, refused, RunningGame};
use crate::commands::CommandError;
use crate::events;
use crate::facade::Facade;
use crate::tasks::TaskRegistry;

/// 排查的进度与结局，负载 [`CrashBisectEventDto`]。
pub const CRASH_BISECT_EVENT: &str = "petalfall://crash-bisect";

/// 落樱退出时等排查停下（结束试跑中的游戏）的上限。
pub const EXIT_STOP_DEADLINE: Duration = Duration::from_secs(3);

/// 复制进度中途快照的最小推送间隔。副本逐文件复制、逐文件报进度，大整合包有上万个文件，每条都推会把前端压垮。
const COPY_EMIT_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BisectTrialDto {
    pub index: u32,
    pub kind: TrialKind,
    pub enabled_count: u32,
    pub verdict: TrialVerdict,
    pub duration_ms: u64,
    pub categories: Vec<CrashCategory>,
    pub session_log: Option<String>,
}

impl From<TrialRecord> for BisectTrialDto {
    fn from(record: TrialRecord) -> Self {
        let TrialRecord {
            index,
            kind,
            enabled,
            verdict,
            duration_ms,
            categories,
            session_log,
        } = record;
        Self {
            index,
            kind,
            enabled_count: count(enabled.len()),
            verdict,
            duration_ms,
            categories,
            session_log,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CrashBisectReportDto {
    /// 排查时的游戏目录，与配置里的 `game_dir` 同一写法。不同游戏目录里可以有同名实例，结论只属于这一个目录里的。
    pub game_dir: String,
    pub version_id: String,
    /// 候选个数。
    pub candidates: u32,
    pub conclusion: BisectConclusion,
    pub trials: Vec<BisectTrialDto>,
    pub logs_dir: String,
}

impl CrashBisectReportDto {
    fn new(report: BisectReport, game_dir: &str) -> Self {
        let BisectReport {
            version_id,
            candidates,
            conclusion,
            trials,
            logs_dir,
        } = report;
        Self {
            game_dir: game_dir.to_owned(),
            version_id,
            candidates: count(candidates.len()),
            conclusion,
            trials: trials.into_iter().map(BisectTrialDto::from).collect(),
            logs_dir,
        }
    }
}

/// 候选与启用的个数：mods 目录里的文件数不会越过 u32。
fn count(len: usize) -> u32 {
    u32::try_from(len).expect("Mod 个数在 u32 范围内")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BisectPhaseDto {
    Copying,
    Trial,
    Cleaning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BisectCopyDto {
    pub copied_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BisectCurrentDto {
    pub index: u32,
    pub kind: TrialKind,
    pub enabled_count: u32,
    pub suspects: u32,
    /// 游戏进程已起来；`false` 为还在启动编排里。
    pub running: bool,
}

/// 进行中的排查此刻的样子：每条进度事件都带整份，前端直接替换。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CrashBisectSnapshotDto {
    pub task_id: String,
    /// 同报告的 `game_dir`。
    pub game_dir: String,
    pub version_id: String,
    pub phase: BisectPhaseDto,
    /// 复制阶段的进度；没进复制或已过复制为 `null`。
    pub copy: Option<BisectCopyDto>,
    /// 当前这一轮；两轮之间与复制、清理阶段为 `null`。
    pub current: Option<BisectCurrentDto>,
    /// 已判定的各轮。
    pub trials: Vec<BisectTrialDto>,
}

impl CrashBisectSnapshotDto {
    /// 登记时的样子：复制阶段、还没有进度。
    fn new(task_id: &str, game_dir: &str, version_id: &str) -> Self {
        Self {
            task_id: task_id.to_owned(),
            game_dir: game_dir.to_owned(),
            version_id: version_id.to_owned(),
            phase: BisectPhaseDto::Copying,
            copy: None,
            current: None,
            trials: Vec::new(),
        }
    }

    /// 折进一条进度。
    fn apply(&mut self, event: BisectEvent) {
        match event {
            BisectEvent::Copying {
                copied_bytes,
                total_bytes,
            } => {
                self.phase = BisectPhaseDto::Copying;
                self.copy = Some(BisectCopyDto {
                    copied_bytes,
                    total_bytes,
                });
                self.current = None;
            }
            BisectEvent::TrialStarted {
                index,
                kind,
                enabled,
                suspects,
            } => {
                self.phase = BisectPhaseDto::Trial;
                self.copy = None;
                self.current = Some(BisectCurrentDto {
                    index,
                    kind,
                    enabled_count: enabled,
                    suspects,
                    running: false,
                });
            }
            BisectEvent::TrialRunning { index } => match self.current.as_mut() {
                Some(current) if current.index == index => current.running = true,
                // 编排按序先报开始、再报运行；对不上只会是编排的缺陷，快照留在原样，界面最多少一次「正在运行」。
                other => tracing::error!(
                    index,
                    current = ?other.map(|current| current.index),
                    "排查报来的「游戏已运行」与当前这一轮对不上"
                ),
            },
            BisectEvent::TrialFinished { record } => {
                self.current = None;
                self.trials.push(record.into());
            }
            BisectEvent::Cleaning => {
                self.phase = BisectPhaseDto::Cleaning;
                self.copy = None;
                self.current = None;
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CrashBisectEventDto {
    Running {
        snapshot: CrashBisectSnapshotDto,
    },
    Finished {
        task_id: String,
        report: CrashBisectReportDto,
    },
    Failed {
        task_id: String,
        game_dir: String,
        version_id: String,
        error: CommandError,
    },
    Cancelled {
        task_id: String,
        version_id: String,
    },
}

/// 进行中的排查（同一时间只一处），managed state。
#[derive(Default)]
pub struct CrashBisectSlot {
    active: Mutex<Option<ActiveBisect>>,
    /// 排查目录 `.petalfall/bisect` 的使用权。开机清扫与排查都整棵树地删、建：两边同时动，晚开始的一方会撞上对方
    /// 刚删掉的项而报找不到文件，清扫还可能删掉新副本里刚复制进去的文件。
    dir: Arc<tokio::sync::Mutex<()>>,
}

/// 登记着的那一次排查。
struct ActiveBisect {
    snapshot: CrashBisectSnapshotDto,
    /// 登记任务之后才挂上；在那之前排查还在准入，没有可取消的。
    token: Option<CancellationToken>,
    /// 落樱退出时排查还在准入、令牌没挂上：挂上时立刻取消，免得退出途中又起一局试跑。
    stop_requested: bool,
    /// 当作只触发一次的信号：登记放开（命令已等完排查、结束了游戏、删掉了副本）时触发，退出时凭它等。
    stopped: CancellationToken,
}

/// 落樱退出时等哪一次排查停下。
struct StopWait {
    task_id: String,
    version_id: String,
    stopped: CancellationToken,
}

impl CrashBisectSlot {
    fn state(&self) -> MutexGuard<'_, Option<ActiveBisect>> {
        // 临界区里只有字段赋值与克隆，不会 panic；真中毒说明程序已处于未知状态，直接崩。
        self.active.lock().expect("崩溃排查登记的锁已中毒")
    }

    /// 登记一次排查；已有一处在进行时报 `bisect_busy`。返回的租约被丢弃即放开。
    fn begin(
        &self,
        task_id: &str,
        game_dir: &str,
        version_id: &str,
    ) -> Result<BisectLease<'_>, CommandError> {
        let mut state = self.state();
        if let Some(active) = state.as_ref() {
            return Err(bisect_busy(&active.snapshot));
        }
        *state = Some(ActiveBisect {
            snapshot: CrashBisectSnapshotDto::new(task_id, game_dir, version_id),
            token: None,
            stop_requested: false,
            stopped: CancellationToken::new(),
        });
        Ok(BisectLease { slot: self })
    }

    /// 进行中的排查此刻的快照。
    fn status(&self) -> Option<CrashBisectSnapshotDto> {
        self.state().as_ref().map(|active| active.snapshot.clone())
    }

    /// 取消进行中的排查（令牌还没挂上就记下，挂上时取消），交回等它停下的信号；没有排查为 `None`。
    fn request_stop(&self) -> Option<StopWait> {
        let mut state = self.state();
        let active = state.as_mut()?;
        active.stop_requested = true;
        if let Some(token) = &active.token {
            token.cancel();
        }
        Some(StopWait {
            task_id: active.snapshot.task_id.clone(),
            version_id: active.snapshot.version_id.clone(),
            stopped: active.stopped.clone(),
        })
    }

    /// 开机清扫占住排查目录，删完放开。在 setup 里同步调用，那时命令还进不来，之后开始的排查一定排在清扫后面。
    fn claim_dir_for_sweep(&self) -> OwnedMutexGuard<()> {
        Arc::clone(&self.dir)
            .try_lock_owned()
            .expect("开机清扫之前不会有排查占着排查目录")
    }

    /// 排查拿排查目录的使用权：清扫还没删完时等它；等的时候被取消为 `None`，排查目录没动过。
    async fn claim_dir(
        &self,
        cancel: &CancellationToken,
    ) -> Option<tokio::sync::MutexGuard<'_, ()>> {
        tokio::select! {
            biased;
            () = cancel.cancelled() => None,
            dir = self.dir.lock() => Some(dir),
        }
    }
}

/// 已有一次排查在进行。文案与 detail 与前端假后端的一致。
fn bisect_busy(snapshot: &CrashBisectSnapshotDto) -> CommandError {
    CommandError::new(
        code::BISECT_BUSY,
        format!(
            "实例 {} 正在排查崩溃，同一时间只能进行一次排查",
            snapshot.version_id
        ),
    )
    .with_detail(json!({ "task_id": snapshot.task_id, "version_id": snapshot.version_id }))
}

/// 一次排查的登记；丢弃即放开，命令无论成功、失败还是 panic 都不会留下占着的登记。
struct BisectLease<'a> {
    slot: &'a CrashBisectSlot,
}

impl BisectLease<'_> {
    fn with_active<T>(&self, f: impl FnOnce(&mut ActiveBisect) -> T) -> T {
        let mut state = self.slot.state();
        // 登记只随租约放开，租约在时登记一定在。
        f(state.as_mut().expect("租约还在，排查登记却已不在"))
    }

    /// 挂上任务的取消令牌。退出时已要求停下的，挂上即取消。
    fn attach_token(&self, token: CancellationToken) {
        self.with_active(|active| {
            if active.stop_requested {
                token.cancel();
            }
            active.token = Some(token);
        });
    }

    /// 折进一条进度，交回此刻的整份快照。
    fn apply(&self, event: BisectEvent) -> CrashBisectSnapshotDto {
        self.with_active(|active| {
            active.snapshot.apply(event);
            active.snapshot.clone()
        })
    }
}

impl Drop for BisectLease<'_> {
    fn drop(&mut self) {
        let released = self.slot.state().take();
        if let Some(active) = released {
            active.stopped.cancel();
        }
    }
}

/// 复制进度的中途快照按 [`COPY_EMIT_INTERVAL`] 推；复制完的那一条与其余各种进度总推。登记里的快照每条都折，
/// 状态查询读到的始终是最新一份。
#[derive(Default)]
struct CopyThrottle {
    last: Option<Instant>,
}

impl CopyThrottle {
    fn admit(&mut self, event: &BisectEvent, now: Instant) -> bool {
        let BisectEvent::Copying {
            copied_bytes,
            total_bytes,
        } = event
        else {
            return true;
        };
        if copied_bytes >= total_bytes {
            return true;
        }
        if self
            .last
            .is_some_and(|at| now.duration_since(at) < COPY_EMIT_INTERVAL)
        {
            return false;
        }
        self.last = Some(now);
        true
    }
}

/// 排查的结果转成命令的返回。取消之后出现的失败都是取消造成的，一律按取消上报；取消晚了一步、排查已经做完的
/// 照常交出报告。
fn settle(
    task_id: &str,
    game_dir: &str,
    outcome: Result<BisectReport, LaunchFailed>,
    cancelled: bool,
) -> Result<CrashBisectReportDto, CommandError> {
    match outcome {
        Ok(report) => Ok(CrashBisectReportDto::new(report, game_dir)),
        Err(err) => {
            let err = launch_error(err);
            if cancelled && !err.is_cancelled() {
                tracing::info!(
                    task = task_id,
                    code = err.code,
                    "取消后排查以失败结束，按取消上报"
                );
                return Err(CommandError::cancelled());
            }
            Err(err)
        }
    }
}

/// 命令返回值对应的结局事件。
fn terminal_event(
    task_id: &str,
    game_dir: &str,
    version_id: &str,
    outcome: &Result<CrashBisectReportDto, CommandError>,
) -> CrashBisectEventDto {
    match outcome {
        Ok(report) => CrashBisectEventDto::Finished {
            task_id: task_id.to_owned(),
            report: report.clone(),
        },
        Err(err) if err.is_cancelled() => CrashBisectEventDto::Cancelled {
            task_id: task_id.to_owned(),
            version_id: version_id.to_owned(),
        },
        Err(err) => CrashBisectEventDto::Failed {
            task_id: task_id.to_owned(),
            game_dir: game_dir.to_owned(),
            version_id: version_id.to_owned(),
            error: err.clone(),
        },
    }
}

/// 开始一次崩溃排查，结束时返回报告。顺序：排查独占（`bisect_busy`）、游戏占用（`busy`）、实例锁
/// （`instance_busy`）、登记任务（`task_conflict`）；开机清扫还没删完上次留下的排查目录时，登记任务之后先等它删完。
/// 取消经 `cancel_task(taskId)`，试跑中的游戏结束、副本删掉后报 `cancelled`。其余失败见
/// [`petalfall_core::Petalfall::crash_bisect`]。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn start_crash_bisect(
    app: AppHandle,
    task_id: String,
    version_id: String,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    running: State<'_, RunningGame>,
    locks: State<'_, InstanceLocks>,
    bisect: State<'_, CrashBisectSlot>,
) -> Result<CrashBisectReportDto, CommandError> {
    let petalfall = facade.snapshot().await;
    // 快照、报告与失败都带上这一刻的游戏目录：前端按它把结论记到这个目录里的实例上，切换目录后同名实例看不到。
    let game_dir = petalfall.game_dir().display().to_string();
    let lease = bisect.begin(&task_id, &game_dir, &version_id)?;
    let reservation = running
        .sessions()
        .reserve_loading(&task_id, &version_id, petalfall.game_dir())
        .map_err(refused)?;
    // 与启动同一写法：占住实例之后先核对游戏目录的数据格式记号，它有时限，游戏目录在断开的网络共享上时不会一直挂着。
    let instance = locks
        .in_dir(petalfall.game_dir())
        .acquire_with_chain(&version_id, InstanceActivity::Modifying, async {
            petalfall.guard_game_dir(GuardMode::Use).await?;
            Ok(petalfall.inheritance_chain(&version_id).await?)
        })
        .await?;
    let task = tasks.register(&task_id)?;
    lease.attach_token(task.token().clone());
    let petalfall = petalfall.with_cancel(task.token().clone());
    tracing::info!(task = %task_id, version = %version_id, "开始排查崩溃");

    // 不经 TaskHandle::run：它在取消宽限期满后丢下主体，试跑中的游戏与副本会留在那里。这里一直等到排查自己停下。
    let (events_tx, mut events_rx) = mpsc::unbounded_channel::<BisectEvent>();
    let cancel = task.token().clone();
    let work = async {
        let events = events_tx;
        // 上次没删完的排查目录可能还在由开机清扫删：等它删完再建副本。等的时候被取消为 None。
        let _dir = bisect.claim_dir(&cancel).await?;
        Some(petalfall.crash_bisect(&version_id, &events).await)
    };
    let mut throttle = CopyThrottle::default();
    let mut forward = |event: BisectEvent| {
        let emit = throttle.admit(&event, Instant::now());
        let snapshot = lease.apply(event);
        if emit {
            events::emit(
                &app,
                CRASH_BISECT_EVENT,
                CrashBisectEventDto::Running { snapshot },
            );
        }
    };
    let mut work = std::pin::pin!(work);
    let outcome = loop {
        tokio::select! {
            biased;
            Some(event) = events_rx.recv() => forward(event),
            outcome = &mut work => break outcome,
        }
    };
    // 排查返回之前报出的进度都已在通道里，按序推完再推结局。
    while let Ok(event) = events_rx.try_recv() {
        forward(event);
    }

    let outcome = match outcome {
        Some(outcome) => settle(&task_id, &game_dir, outcome, task.token().is_cancelled()),
        None => Err(CommandError::cancelled()),
    };
    // 先放开一切再推结局：前端收到结局时 crash_bisect_status 已是 null，原实例已能改名、删除与启动。
    drop(task);
    drop(instance);
    drop(reservation);
    drop(lease);
    match &outcome {
        Ok(report) => {
            tracing::info!(task = %task_id, version = %version_id, conclusion = ?report.conclusion, trials = report.trials.len(), "崩溃排查结束")
        }
        Err(err) => {
            tracing::info!(task = %task_id, version = %version_id, code = err.code, "崩溃排查没有结论")
        }
    }
    events::emit(
        &app,
        CRASH_BISECT_EVENT,
        terminal_event(&task_id, &game_dir, &version_id, &outcome),
    );
    outcome
}

/// 进行中的排查；没有为 `null`。
#[tauri::command]
pub async fn crash_bisect_status(
    bisect: State<'_, CrashBisectSlot>,
) -> Result<Option<CrashBisectSnapshotDto>, CommandError> {
    Ok(bisect.status())
}

/// 开机时在后台删掉当前游戏目录里排查留下的目录，失败只记日志。删完之前开始的排查等它删完再建副本。
pub fn sweep_in_background(app: &AppHandle) {
    let dir = app.state::<CrashBisectSlot>().claim_dir_for_sweep();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _dir = dir;
        let petalfall = app.state::<Facade>().snapshot().await;
        if let Err(err) = petalfall.discard_bisect_leftovers().await {
            tracing::warn!(
                game_dir = %petalfall.game_dir().display(),
                error = %error_with_causes(&err),
                "删除上次排查崩溃留下的目录失败"
            );
        }
    });
}

/// 落樱退出时：有排查就取消它，最多等 [`EXIT_STOP_DEADLINE`]。
pub fn stop_on_exit(app: &AppHandle) {
    stop_and_wait(&app.state::<CrashBisectSlot>(), EXIT_STOP_DEADLINE);
}

/// 在运行时之外（`RunEvent::Exit` 的主线程上）取消并限时等排查停下。计时器要在运行时里建，在外面建会因为找不到
/// 运行时直接 panic。没等完的副本由下次打开时的清扫删掉。
fn stop_and_wait(slot: &CrashBisectSlot, deadline: Duration) {
    let Some(StopWait {
        task_id,
        version_id,
        stopped,
    }) = slot.request_stop()
    else {
        return;
    };
    tracing::info!(task = %task_id, version = %version_id, "落樱退出时排查仍在进行，已取消");
    let waited = tauri::async_runtime::block_on(async move {
        tokio::time::timeout(deadline, stopped.cancelled_owned()).await
    });
    match waited {
        Ok(()) => tracing::info!(task = %task_id, version = %version_id, "排查已在退出前停下"),
        Err(_) => tracing::warn!(
            task = %task_id,
            version = %version_id,
            deadline_ms = deadline.as_millis() as u64,
            "排查未在时限内停下，试跑中的游戏可能仍在运行，副本留到下次打开落樱时删除"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    const GAME_DIR: &str = r"E:\mc";

    fn record(index: u32, kind: TrialKind, verdict: TrialVerdict) -> TrialRecord {
        TrialRecord {
            index,
            kind,
            enabled: vec!["a.jar".into(), "b.jar".into(), "c.jar".into()],
            verdict,
            duration_ms: 41_250,
            categories: vec![CrashCategory::MixinFailure, CrashCategory::OutOfMemory],
            session_log: Some(r"E:\mc\.petalfall\bisect\trials\1\latest.log".into()),
        }
    }

    fn report() -> BisectReport {
        BisectReport {
            version_id: "1.20.1-fabric".into(),
            candidates: vec![
                "a.jar".into(),
                "b.jar".into(),
                "c.jar".into(),
                "d.jar".into(),
            ],
            conclusion: BisectConclusion::Found {
                culprits: vec!["b.jar".into()],
                disable: vec!["b.jar".into(), "c.jar".into()],
                verified: true,
            },
            trials: vec![
                record(1, TrialKind::Baseline, TrialVerdict::Reproduced),
                TrialRecord {
                    index: 2,
                    kind: TrialKind::NoMods,
                    enabled: Vec::new(),
                    verdict: TrialVerdict::Passed,
                    duration_ms: 101_000,
                    categories: Vec::new(),
                    session_log: None,
                },
            ],
            logs_dir: r"E:\mc\.petalfall\bisect\trials".into(),
        }
    }

    fn keys(value: &Value) -> Vec<&str> {
        let mut keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        keys
    }

    #[test]
    fn report_json_carries_counts_tagged_conclusion_and_snake_case_trials() {
        let json = serde_json::to_value(CrashBisectReportDto::new(report(), GAME_DIR)).unwrap();
        assert_eq!(
            json,
            json!({
                "game_dir": r"E:\mc",
                "version_id": "1.20.1-fabric",
                "candidates": 4,
                "conclusion": { "kind": "found", "culprits": ["b.jar"], "disable": ["b.jar", "c.jar"], "verified": true },
                "trials": [
                    {
                        "index": 1,
                        "kind": "baseline",
                        "enabled_count": 3,
                        "verdict": "reproduced",
                        "duration_ms": 41_250,
                        "categories": ["mixin_failure", "out_of_memory"],
                        "session_log": r"E:\mc\.petalfall\bisect\trials\1\latest.log",
                    },
                    {
                        "index": 2,
                        "kind": "no_mods",
                        "enabled_count": 0,
                        "verdict": "passed",
                        "duration_ms": 101_000,
                        "categories": [],
                        "session_log": null,
                    },
                ],
                "logs_dir": r"E:\mc\.petalfall\bisect\trials",
            })
        );
    }

    #[test]
    fn every_conclusion_and_enum_serializes_to_the_frontend_names() {
        let conclusions = [
            (
                BisectConclusion::NotReproduced,
                json!({ "kind": "not_reproduced" }),
            ),
            (
                BisectConclusion::NotModRelated,
                json!({ "kind": "not_mod_related" }),
            ),
            (
                BisectConclusion::Narrowed {
                    suspects: vec!["x.jar".into(), "y.jar".into()],
                },
                json!({ "kind": "narrowed", "suspects": ["x.jar", "y.jar"] }),
            ),
            (
                BisectConclusion::WindowClosed,
                json!({ "kind": "window_closed" }),
            ),
            (
                BisectConclusion::Found {
                    culprits: vec!["lib.jar".into()],
                    disable: vec!["addon.jar".into(), "lib.jar".into()],
                    verified: false,
                },
                json!({ "kind": "found", "culprits": ["lib.jar"], "disable": ["addon.jar", "lib.jar"], "verified": false }),
            ),
        ];
        for (conclusion, expected) in conclusions {
            assert_eq!(serde_json::to_value(&conclusion).unwrap(), expected);
        }
        let kinds = [
            (TrialKind::Baseline, "baseline"),
            (TrialKind::NoMods, "no_mods"),
            (TrialKind::Search, "search"),
            (TrialKind::Verify, "verify"),
        ];
        for (kind, name) in kinds {
            assert_eq!(serde_json::to_value(kind).unwrap(), json!(name));
        }
        let verdicts = [
            (TrialVerdict::Reproduced, "reproduced"),
            (TrialVerdict::Passed, "passed"),
            (TrialVerdict::OtherFailure, "other_failure"),
        ];
        for (verdict, name) in verdicts {
            assert_eq!(serde_json::to_value(verdict).unwrap(), json!(name));
        }
        let phases = [
            (BisectPhaseDto::Copying, "copying"),
            (BisectPhaseDto::Trial, "trial"),
            (BisectPhaseDto::Cleaning, "cleaning"),
        ];
        for (phase, name) in phases {
            assert_eq!(serde_json::to_value(phase).unwrap(), json!(name));
        }
    }

    #[test]
    fn snapshot_and_events_json_match_the_frontend_shapes() {
        let snapshot = CrashBisectSnapshotDto {
            task_id: "bisect-m1x2-1".into(),
            game_dir: GAME_DIR.into(),
            version_id: "1.20.1-fabric".into(),
            phase: BisectPhaseDto::Trial,
            copy: None,
            current: Some(BisectCurrentDto {
                index: 3,
                kind: TrialKind::Search,
                enabled_count: 12,
                suspects: 24,
                running: true,
            }),
            trials: vec![record(1, TrialKind::Baseline, TrialVerdict::Reproduced).into()],
        };
        let running = serde_json::to_value(CrashBisectEventDto::Running { snapshot }).unwrap();
        assert_eq!(keys(&running), ["snapshot", "state"]);
        assert_eq!(running["state"], json!("running"));
        assert_eq!(
            keys(&running["snapshot"]),
            [
                "copy",
                "current",
                "game_dir",
                "phase",
                "task_id",
                "trials",
                "version_id"
            ]
        );
        assert_eq!(running["snapshot"]["game_dir"], json!(r"E:\mc"));
        assert_eq!(running["snapshot"]["phase"], json!("trial"));
        assert_eq!(running["snapshot"]["copy"], Value::Null);
        assert_eq!(
            running["snapshot"]["current"],
            json!({ "index": 3, "kind": "search", "enabled_count": 12, "suspects": 24, "running": true })
        );
        assert_eq!(running["snapshot"]["trials"][0]["enabled_count"], json!(3));

        let copying = CrashBisectSnapshotDto {
            phase: BisectPhaseDto::Copying,
            copy: Some(BisectCopyDto {
                copied_bytes: 1_024,
                total_bytes: 4_096,
            }),
            current: None,
            trials: Vec::new(),
            ..CrashBisectSnapshotDto::new("bisect-m1x2-1", GAME_DIR, "1.20.1-fabric")
        };
        let copying = serde_json::to_value(copying).unwrap();
        assert_eq!(
            copying["copy"],
            json!({ "copied_bytes": 1_024, "total_bytes": 4_096 })
        );
        assert_eq!(copying["current"], Value::Null);

        let finished = serde_json::to_value(CrashBisectEventDto::Finished {
            task_id: "bisect-m1x2-1".into(),
            report: CrashBisectReportDto::new(report(), GAME_DIR),
        })
        .unwrap();
        assert_eq!(keys(&finished), ["report", "state", "task_id"]);
        assert_eq!(finished["state"], json!("finished"));
        assert_eq!(finished["report"]["game_dir"], json!(r"E:\mc"));
        assert_eq!(finished["report"]["conclusion"]["kind"], json!("found"));

        let failed = serde_json::to_value(CrashBisectEventDto::Failed {
            task_id: "bisect-m1x2-1".into(),
            game_dir: GAME_DIR.into(),
            version_id: "1.20.1-fabric".into(),
            error: CommandError::new(code::BISECT_NO_SPACE, "磁盘空间不足")
                .with_detail(json!({ "path": r"E:\mc", "needed": 2_048, "available": 1_024 })),
        })
        .unwrap();
        assert_eq!(
            failed,
            json!({
                "state": "failed",
                "task_id": "bisect-m1x2-1",
                "game_dir": r"E:\mc",
                "version_id": "1.20.1-fabric",
                "error": {
                    "code": "bisect_no_space",
                    "message": "磁盘空间不足",
                    "detail": { "path": r"E:\mc", "needed": 2_048, "available": 1_024 },
                },
            })
        );
        // 没有 detail 的错误整个键都不写。
        let bare = serde_json::to_value(CrashBisectEventDto::Failed {
            task_id: "t".into(),
            game_dir: GAME_DIR.into(),
            version_id: "v".into(),
            error: CommandError::new(code::INTERNAL, "x"),
        })
        .unwrap();
        assert_eq!(keys(&bare["error"]), ["code", "message"]);

        let cancelled = serde_json::to_value(CrashBisectEventDto::Cancelled {
            task_id: "bisect-m1x2-1".into(),
            version_id: "1.20.1-fabric".into(),
        })
        .unwrap();
        assert_eq!(
            cancelled,
            json!({ "state": "cancelled", "task_id": "bisect-m1x2-1", "version_id": "1.20.1-fabric" })
        );
    }

    #[test]
    fn events_fold_into_the_snapshot_step_by_step() {
        let slot = CrashBisectSlot::default();
        let lease = slot.begin("bisect-1", GAME_DIR, "1.20.1-forge").unwrap();
        assert_eq!(
            slot.status(),
            Some(CrashBisectSnapshotDto::new(
                "bisect-1",
                GAME_DIR,
                "1.20.1-forge"
            ))
        );

        let copying = lease.apply(BisectEvent::Copying {
            copied_bytes: 512,
            total_bytes: 2_048,
        });
        assert_eq!(copying.phase, BisectPhaseDto::Copying);
        assert_eq!(
            copying.copy,
            Some(BisectCopyDto {
                copied_bytes: 512,
                total_bytes: 2_048
            })
        );
        assert_eq!(copying.current, None);

        let started = lease.apply(BisectEvent::TrialStarted {
            index: 1,
            kind: TrialKind::Baseline,
            enabled: 40,
            suspects: 40,
        });
        assert_eq!(started.phase, BisectPhaseDto::Trial);
        assert_eq!(started.copy, None, "进了试跑就不再带复制进度");
        assert_eq!(
            started.current,
            Some(BisectCurrentDto {
                index: 1,
                kind: TrialKind::Baseline,
                enabled_count: 40,
                suspects: 40,
                running: false,
            })
        );

        let running = lease.apply(BisectEvent::TrialRunning { index: 1 });
        assert!(running.current.as_ref().unwrap().running);

        // 对不上当前这一轮的「游戏已运行」不改快照。
        let stray = lease.apply(BisectEvent::TrialRunning { index: 7 });
        assert_eq!(stray, running);

        let judged = lease.apply(BisectEvent::TrialFinished {
            record: record(1, TrialKind::Baseline, TrialVerdict::Reproduced),
        });
        assert_eq!(judged.phase, BisectPhaseDto::Trial);
        assert_eq!(judged.current, None, "两轮之间没有当前这一轮");
        assert_eq!(
            judged.trials,
            vec![BisectTrialDto {
                index: 1,
                kind: TrialKind::Baseline,
                enabled_count: 3,
                verdict: TrialVerdict::Reproduced,
                duration_ms: 41_250,
                categories: vec![CrashCategory::MixinFailure, CrashCategory::OutOfMemory],
                session_log: Some(r"E:\mc\.petalfall\bisect\trials\1\latest.log".into()),
            }]
        );

        lease.apply(BisectEvent::TrialStarted {
            index: 2,
            kind: TrialKind::NoMods,
            enabled: 0,
            suspects: 40,
        });
        let cleaning = lease.apply(BisectEvent::Cleaning);
        assert_eq!(cleaning.phase, BisectPhaseDto::Cleaning);
        assert_eq!(cleaning.current, None, "清理时中断的那一轮不留在快照里");
        assert_eq!(cleaning.copy, None);
        assert_eq!(cleaning.trials.len(), 1, "已判定的各轮留着");
        assert_eq!(slot.status(), Some(cleaning));

        drop(lease);
        assert_eq!(slot.status(), None);
    }

    #[test]
    fn a_second_bisect_is_refused_with_the_running_one_in_detail() {
        let slot = CrashBisectSlot::default();
        let lease = slot.begin("bisect-1", GAME_DIR, "ATM10").unwrap();
        let err = slot
            .begin("bisect-2", GAME_DIR, "Fabulously Optimized")
            .err()
            .unwrap();
        assert_eq!(err.code, "bisect_busy");
        assert_eq!(
            err.message,
            "实例 ATM10 正在排查崩溃，同一时间只能进行一次排查"
        );
        assert_eq!(
            err.detail,
            Some(json!({ "task_id": "bisect-1", "version_id": "ATM10" }))
        );
        assert_eq!(
            slot.status().unwrap().task_id,
            "bisect-1",
            "被拒的那次不碰进行中的登记"
        );

        drop(lease);
        assert_eq!(slot.status(), None);
        let again = slot
            .begin("bisect-2", GAME_DIR, "Fabulously Optimized")
            .unwrap();
        assert_eq!(slot.status().unwrap().version_id, "Fabulously Optimized");
        drop(again);
    }

    #[test]
    fn stop_cancels_the_attached_token_and_signals_once_the_lease_is_released() {
        let slot = CrashBisectSlot::default();
        assert!(slot.request_stop().is_none(), "没有排查时什么都不做");

        let lease = slot.begin("bisect-1", GAME_DIR, "ATM10").unwrap();
        let token = CancellationToken::new();
        lease.attach_token(token.clone());
        let stop = slot.request_stop().unwrap();
        assert_eq!(
            (stop.task_id.as_str(), stop.version_id.as_str()),
            ("bisect-1", "ATM10")
        );
        assert!(token.is_cancelled());
        assert!(!stop.stopped.is_cancelled(), "命令放开登记之前不算停下");
        drop(lease);
        assert!(stop.stopped.is_cancelled());
    }

    #[test]
    fn a_stop_during_admission_cancels_the_token_as_soon_as_it_is_attached() {
        let slot = CrashBisectSlot::default();
        let lease = slot.begin("bisect-1", GAME_DIR, "ATM10").unwrap();
        let stop = slot.request_stop().unwrap();
        let token = CancellationToken::new();
        lease.attach_token(token.clone());
        assert!(token.is_cancelled());
        drop(lease);
        assert!(stop.stopped.is_cancelled());
    }

    #[tokio::test]
    async fn a_bisect_touches_the_bisect_dir_only_after_the_startup_sweep_is_done() {
        let slot = CrashBisectSlot::default();
        let sweep = slot.claim_dir_for_sweep();
        let token = CancellationToken::new();
        let claim = slot.claim_dir(&token);
        tokio::pin!(claim);
        assert!(
            tokio::time::timeout(Duration::from_millis(50), &mut claim)
                .await
                .is_err(),
            "清扫还在删时排查拿不到排查目录"
        );
        drop(sweep);
        assert!(claim.await.is_some(), "清扫删完后排查接着建副本");
    }

    #[tokio::test]
    async fn cancelling_while_waiting_for_the_sweep_gives_up_without_the_bisect_dir() {
        let slot = CrashBisectSlot::default();
        let sweep = slot.claim_dir_for_sweep();
        let token = CancellationToken::new();
        let claim = slot.claim_dir(&token);
        tokio::pin!(claim);
        assert!(tokio::time::timeout(Duration::from_millis(20), &mut claim)
            .await
            .is_err());
        token.cancel();
        assert!(claim.await.is_none());
        // 清扫仍占着排查目录：取消的那次没有动它。
        assert!(slot.dir.try_lock().is_err());
        drop(sweep);
        assert!(slot.dir.try_lock().is_ok());
    }

    #[test]
    fn exit_waits_for_the_bisect_to_release_and_gives_up_at_the_deadline() {
        let slot = std::sync::Arc::new(CrashBisectSlot::default());
        // 没有排查：立即返回。
        stop_and_wait(&slot, Duration::from_secs(5));

        // 收到取消后命令过一会儿才放开登记：在时限内等到它。
        let token = CancellationToken::new();
        let released = {
            let slot = slot.clone();
            let token = token.clone();
            std::thread::spawn(move || {
                let lease = slot.begin("bisect-1", GAME_DIR, "ATM10").unwrap();
                lease.attach_token(token.clone());
                while !token.is_cancelled() {
                    std::thread::sleep(Duration::from_millis(5));
                }
                std::thread::sleep(Duration::from_millis(50));
                drop(lease);
            })
        };
        while slot.status().is_none() {
            std::thread::sleep(Duration::from_millis(5));
        }
        let started = Instant::now();
        stop_and_wait(&slot, Duration::from_secs(5));
        assert!(token.is_cancelled());
        assert_eq!(slot.status(), None, "返回时登记已放开");
        assert!(started.elapsed() < Duration::from_secs(5));
        released.join().unwrap();

        // 一直不放开：到点放弃。
        let stuck = slot.begin("bisect-2", GAME_DIR, "ATM10").unwrap();
        let started = Instant::now();
        stop_and_wait(&slot, Duration::from_millis(100));
        assert!(started.elapsed() >= Duration::from_millis(100));
        assert!(slot.status().is_some());
        drop(stuck);
    }

    #[test]
    fn copy_progress_is_throttled_but_the_last_one_and_other_events_always_go_out() {
        let mut throttle = CopyThrottle::default();
        let t0 = Instant::now();
        let copy = |copied_bytes| BisectEvent::Copying {
            copied_bytes,
            total_bytes: 1_000,
        };
        assert!(throttle.admit(&copy(10), t0), "第一条总推");
        assert!(!throttle.admit(&copy(20), t0 + Duration::from_millis(40)));
        assert!(!throttle.admit(&copy(30), t0 + Duration::from_millis(99)));
        assert!(throttle.admit(&copy(40), t0 + COPY_EMIT_INTERVAL));
        assert!(!throttle.admit(&copy(50), t0 + Duration::from_millis(150)));
        assert!(
            throttle.admit(&copy(1_000), t0 + Duration::from_millis(160)),
            "复制完的那一条总推"
        );
        assert!(throttle.admit(&BisectEvent::Cleaning, t0 + Duration::from_millis(161)));
        assert!(throttle.admit(
            &BisectEvent::TrialRunning { index: 1 },
            t0 + Duration::from_millis(162)
        ));
    }

    #[test]
    fn failures_after_a_cancel_are_reported_as_cancelled() {
        let no_space = || {
            LaunchFailed::Core(petalfall_core::CoreError::BisectNoSpace {
                path: r"E:\mc".into(),
                needed: 2_048,
                available: 1_024,
            })
        };
        let err = settle("t", GAME_DIR, Err(no_space()), false).unwrap_err();
        assert_eq!(err.code, "bisect_no_space");
        let err = settle("t", GAME_DIR, Err(no_space()), true).unwrap_err();
        assert!(err.is_cancelled());
        // 取消晚了一步、排查已经做完：照常交出报告。
        let report = settle("t", GAME_DIR, Ok(report()), true).unwrap();
        assert_eq!(report.candidates, 4);
        assert_eq!(report.game_dir, GAME_DIR);
    }

    #[test]
    fn the_terminal_event_follows_the_command_outcome() {
        let finished = terminal_event(
            "t",
            GAME_DIR,
            "v",
            &Ok(CrashBisectReportDto::new(report(), GAME_DIR)),
        );
        assert!(
            matches!(&finished, CrashBisectEventDto::Finished { task_id, report } if task_id == "t" && report.version_id == "1.20.1-fabric" && report.game_dir == GAME_DIR)
        );
        assert_eq!(
            terminal_event("t", GAME_DIR, "v", &Err(CommandError::cancelled())),
            CrashBisectEventDto::Cancelled {
                task_id: "t".into(),
                version_id: "v".into()
            }
        );
        let busy = CommandError::new(code::INSTANCE_BUSY, "实例 v 正在改动 Mod、资源或设置");
        assert_eq!(
            terminal_event("t", GAME_DIR, "v", &Err(busy.clone())),
            CrashBisectEventDto::Failed {
                task_id: "t".into(),
                game_dir: GAME_DIR.into(),
                version_id: "v".into(),
                error: busy
            }
        );
    }
}
