//! 崩溃排查：开始一次排查、查询进行中的排查；进度与结局经 [`CRASH_BISECT_EVENT`] 推送。

// 命令与两个钩子还没有接上门面，下面的 DTO 与常量暂时没有使用方，未使用告警会挡住编译。接上后删掉这一行。
#![allow(dead_code)]

use std::time::Duration;

use petalfall_core::{BisectConclusion, CrashCategory, TrialKind, TrialVerdict};
use serde::Serialize;
use tauri::{AppHandle, State};

use crate::commands::instances::InstanceLocks;
use crate::commands::launch::RunningGame;
use crate::commands::CommandError;
use crate::facade::Facade;
use crate::tasks::TaskRegistry;

/// 排查的进度与结局，负载 [`CrashBisectEventDto`]。
pub const CRASH_BISECT_EVENT: &str = "petalfall://crash-bisect";

/// 落樱退出时等排查停下（结束试跑中的游戏）的上限。
pub const EXIT_STOP_DEADLINE: Duration = Duration::from_secs(3);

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CrashBisectReportDto {
    pub version_id: String,
    /// 候选个数。
    pub candidates: u32,
    pub conclusion: BisectConclusion,
    pub trials: Vec<BisectTrialDto>,
    pub logs_dir: String,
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
    pub version_id: String,
    pub phase: BisectPhaseDto,
    /// 复制阶段的进度；没进复制或已过复制为 `null`。
    pub copy: Option<BisectCopyDto>,
    /// 当前这一轮；两轮之间与复制、清理阶段为 `null`。
    pub current: Option<BisectCurrentDto>,
    /// 已判定的各轮。
    pub trials: Vec<BisectTrialDto>,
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
pub struct CrashBisectSlot {}

/// 开始一次崩溃排查，结束时返回报告。顺序：排查独占（`bisect_busy`）、游戏占用（`busy`）、实例锁
/// （`instance_busy`）、登记任务（`task_conflict`）。取消经 `cancel_task(taskId)`，试跑中的游戏结束、副本删掉后报
/// `cancelled`。其余失败见 [`petalfall_core::Petalfall::crash_bisect`]。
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
    let _ = (
        app, task_id, version_id, facade, tasks, running, locks, bisect,
    );
    unimplemented!("crash_bisect::start_crash_bisect")
}

/// 进行中的排查；没有为 `null`。
#[tauri::command]
pub async fn crash_bisect_status(
    bisect: State<'_, CrashBisectSlot>,
) -> Result<Option<CrashBisectSnapshotDto>, CommandError> {
    let _ = bisect;
    unimplemented!("crash_bisect::crash_bisect_status")
}

/// 开机时在后台删掉当前游戏目录里排查留下的目录，失败只记日志。
pub fn sweep_in_background(app: &AppHandle) {
    let _ = app;
    unimplemented!("crash_bisect::sweep_in_background")
}

/// 落樱退出时：有排查就取消它，最多等 [`EXIT_STOP_DEADLINE`]。
pub fn stop_on_exit(app: &AppHandle) {
    let _ = app;
    unimplemented!("crash_bisect::stop_on_exit")
}
