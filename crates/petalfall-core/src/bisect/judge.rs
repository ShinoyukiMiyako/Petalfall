//! 一轮试跑的判定：游戏输出、存活时长与收尾诊断出的线索，判成复现、通过、别的失败，或窗口被关闭。
//!
//! 基准轮没有标尺：崩了即复现，活过 `baseline_cap` 判通过，正常退出判窗口被关闭。之后各轮活着时，活过
//! `max(2 × 基准崩溃时刻, 基准崩溃时刻 + min_margin)` 即通过；基准在就绪标记之前就崩时，见到就绪标记后再活
//! `ready_grace` 也算通过。崩了时线索里多出基准没有的依赖类线索、或基准有线索而这一轮一个都不重合，判别的失败，
//! 其余判复现。就绪标记只用来提前判通过，从不用来判复现。

use petalfall_launch::CrashCategory;

use super::{BisectTiming, TrialKind, TrialVerdict};
use crate::crashdiag::CrashReport;
use crate::session::GameExit;

/// 基准轮复现之后，之后各轮的标尺。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Calibration {
    pub crash_after_ms: u64,
    pub crashed_before_ready: bool,
    pub categories: Vec<CrashCategory>,
}

/// 一轮的结局：一个判定，或窗口被关闭（排查就此停下，不交给计划）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrialOutcome {
    Verdict(TrialVerdict),
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct JudgedTrial {
    pub outcome: TrialOutcome,
    pub duration_ms: u64,
    /// 退出之前见到过就绪标记。
    pub saw_ready: bool,
    pub categories: Vec<CrashCategory>,
}

impl JudgedTrial {
    /// 基准轮复现时作标尺；不是复现时调用是调用方的缺陷，直接 panic。
    pub(crate) fn calibration(&self) -> Calibration {
        unimplemented!("bisect::judge")
    }
}

/// 判定一轮试跑。时刻都按这一局的会话时钟（Unix 毫秒）。
pub(crate) struct TrialJudge {}

impl TrialJudge {
    /// `calibration` 为 `None` 只能是基准轮。
    pub(crate) fn new(
        kind: TrialKind,
        calibration: Option<&Calibration>,
        running_since: u64,
        timing: BisectTiming,
    ) -> Self {
        let _ = (kind, calibration, running_since, timing);
        unimplemented!("bisect::judge")
    }

    /// 一行游戏输出。
    pub(crate) fn on_line(&mut self, at: u64, text: &str) {
        let _ = (at, text);
        unimplemented!("bisect::judge")
    }

    /// 进程还活着时问：到点了就该结束它、判为通过。
    pub(crate) fn should_pass(&mut self, now: u64) -> bool {
        let _ = now;
        unimplemented!("bisect::judge")
    }

    /// 进程退出之后的判定。`crash` 是收尾诊断出的报告，没崩时为 `None`。
    pub(crate) fn finish(self, exit: &GameExit, crash: Option<&CrashReport>) -> JudgedTrial {
        let _ = (exit, crash);
        unimplemented!("bisect::judge")
    }
}
