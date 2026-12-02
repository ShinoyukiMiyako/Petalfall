//! 一轮试跑的判定：游戏输出、存活时长与收尾诊断出的线索，判成复现、通过、别的失败，或窗口被关闭。
//!
//! 基准轮没有标尺：崩了即复现，活过 `baseline_cap` 判通过，正常退出判窗口被关闭。之后各轮活着时，活过
//! `max(2 × 基准崩溃时刻, 基准崩溃时刻 + min_margin)` 即通过；基准在就绪标记之前就崩时，见到就绪标记后再活
//! `ready_grace` 也算通过。崩了时线索里多出基准没有的依赖类线索、或基准有线索而这一轮一个都不重合，判别的失败，
//! 其余判复现。就绪标记只用来提前判通过，从不用来判复现。

use std::time::Duration;

use petalfall_launch::CrashCategory;

use super::{BisectTiming, TrialKind, TrialVerdict};
use crate::crashdiag::CrashReport;
use crate::session::GameExit;

/// 就绪标记：游戏输出里出现其一（不分大小写的子串），说明加载已走到这一步。只用来提前判通过：写错或某些版本
/// 没有这一行，试跑只是等到按时间判通过，不会判错。写成小写 ASCII。
const READY_MARKERS: &[&str] = &["sound engine started"];

/// 停用 Mod 最容易连带出的几类线索：基准没有而这一轮才有，多半是停用了别的 Mod 要的库，不是原来那次崩溃。
const DEPENDENCY_CATEGORIES: [CrashCategory; 3] = [
    CrashCategory::MissingDependency,
    CrashCategory::DependencyVersionMismatch,
    CrashCategory::MissingLanguageProvider,
];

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
        assert_eq!(
            self.outcome,
            TrialOutcome::Verdict(TrialVerdict::Reproduced),
            "只有复现的一轮能作标尺"
        );
        Calibration {
            crash_after_ms: self.duration_ms,
            crashed_before_ready: !self.saw_ready,
            categories: self.categories.clone(),
        }
    }
}

/// 判定一轮试跑。时刻都按这一局的会话时钟（Unix 毫秒）。
pub(crate) struct TrialJudge {
    running_since: u64,
    /// 进程活过这么多毫秒即判通过。
    pass_after_ms: u64,
    /// 见到就绪标记后再活这么多毫秒即判通过；基准轮、基准在就绪之后才崩时为 `None`。
    ready_grace_ms: Option<u64>,
    /// 基准的线索类别；基准轮自己为 `None`。
    baseline_categories: Option<Vec<CrashCategory>>,
    /// 第一次见到就绪标记的时刻。
    ready_at: Option<u64>,
}

impl TrialJudge {
    /// `calibration` 为 `None` 只能是基准轮。
    pub(crate) fn new(
        kind: TrialKind,
        calibration: Option<&Calibration>,
        running_since: u64,
        timing: BisectTiming,
    ) -> Self {
        // 基准轮按自己的规则判，带进来的标尺不用：标尺正是由它量出来的。
        let (pass_after_ms, ready_grace_ms, baseline_categories) = if kind == TrialKind::Baseline {
            (millis(timing.baseline_cap), None, None)
        } else {
            let Some(calibration) = calibration else {
                panic!("{kind:?} 轮缺少基准标尺，只有基准轮可以不带");
            };
            let crash_after = calibration.crash_after_ms;
            let by_time = crash_after
                .saturating_mul(2)
                .max(crash_after.saturating_add(millis(timing.min_margin)));
            let ready_grace = calibration
                .crashed_before_ready
                .then(|| millis(timing.ready_grace));
            (by_time, ready_grace, Some(calibration.categories.clone()))
        };
        Self {
            running_since,
            pass_after_ms,
            ready_grace_ms,
            baseline_categories,
            ready_at: None,
        }
    }

    /// 一行游戏输出。
    pub(crate) fn on_line(&mut self, at: u64, text: &str) {
        if self.ready_at.is_none()
            && READY_MARKERS
                .iter()
                .any(|marker| contains_ignore_ascii_case(text, marker))
        {
            self.ready_at = Some(at);
        }
    }

    /// 进程还活着时问：到点了就该结束它、判为通过。
    pub(crate) fn should_pass(&mut self, now: u64) -> bool {
        if now.saturating_sub(self.running_since) >= self.pass_after_ms {
            return true;
        }
        // 基准在就绪之前就崩，说明崩溃点在加载序列里早于就绪标记；这一轮走过了标记，就是走过了崩溃点。
        match (self.ready_grace_ms, self.ready_at) {
            (Some(grace), Some(ready_at)) => now.saturating_sub(ready_at) >= grace,
            _ => false,
        }
    }

    /// 进程退出之后的判定。`crash` 是收尾诊断出的报告，没崩时为 `None`。
    pub(crate) fn finish(self, exit: &GameExit, crash: Option<&CrashReport>) -> JudgedTrial {
        let categories = match (exit.crashed, crash) {
            (true, Some(report)) => categories_of(report),
            (true, None) => panic!("崩溃的一轮缺少收尾诊断"),
            (false, _) => Vec::new(),
        };
        // 结束请求与进程自己崩溃撞在一起时以退出报告为准：启动器结束的不算崩溃，判了通过之后进程抢先自己崩了，
        // 照崩溃判。
        let outcome = if exit.killed {
            TrialOutcome::Verdict(TrialVerdict::Passed)
        } else if exit.crashed {
            TrialOutcome::Verdict(self.crash_verdict(&categories))
        } else {
            TrialOutcome::Closed
        };
        JudgedTrial {
            outcome,
            duration_ms: exit.duration_ms,
            saw_ready: self.ready_at.is_some(),
            categories,
        }
    }

    fn crash_verdict(&self, categories: &[CrashCategory]) -> TrialVerdict {
        let Some(baseline) = &self.baseline_categories else {
            return TrialVerdict::Reproduced;
        };
        let new_dependency = categories.iter().any(|category| {
            DEPENDENCY_CATEGORIES.contains(category) && !baseline.contains(category)
        });
        let disjoint = !baseline.is_empty()
            && !categories
                .iter()
                .any(|category| baseline.contains(category));
        if new_dependency || disjoint {
            TrialVerdict::OtherFailure
        } else {
            TrialVerdict::Reproduced
        }
    }
}

/// 报告里的线索类别，按出现顺序去重。
fn categories_of(report: &CrashReport) -> Vec<CrashCategory> {
    let mut categories = Vec::new();
    for clue in &report.diagnoses {
        if !categories.contains(&clue.category) {
            categories.push(clue.category);
        }
    }
    categories
}

/// 不分 ASCII 大小写的子串判断，不为每行游戏输出另分配一份小写副本。`needle` 不能为空。
fn contains_ignore_ascii_case(text: &str, needle: &str) -> bool {
    text.as_bytes()
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).expect("判定时限在 u64 毫秒以内")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crashdiag::{CrashClue, CrashSource};

    /// 进程起来的时刻。
    const T0: u64 = 1_767_225_600_000;
    const READY_LINE: &str = "[Render thread/INFO]: [STDOUT]: Sound Engine started";

    fn timing() -> BisectTiming {
        BisectTiming {
            baseline_cap: Duration::from_secs(600),
            ready_grace: Duration::from_secs(15),
            min_margin: Duration::from_secs(60),
            tick: Duration::from_secs(1),
        }
    }

    fn calibration(
        crash_after_ms: u64,
        crashed_before_ready: bool,
        categories: &[CrashCategory],
    ) -> Calibration {
        Calibration {
            crash_after_ms,
            crashed_before_ready,
            categories: categories.to_vec(),
        }
    }

    fn judge(kind: TrialKind, calibration: Option<&Calibration>) -> TrialJudge {
        TrialJudge::new(kind, calibration, T0, timing())
    }

    fn crashed(duration_ms: u64) -> GameExit {
        GameExit {
            version_id: "1.20.1-Fabric".into(),
            exit_code: Some(1),
            crashed: true,
            killed: false,
            duration_ms,
        }
    }

    fn killed(duration_ms: u64) -> GameExit {
        GameExit {
            version_id: "1.20.1-Fabric".into(),
            exit_code: Some(1),
            crashed: false,
            killed: true,
            duration_ms,
        }
    }

    fn closed(duration_ms: u64) -> GameExit {
        GameExit {
            version_id: "1.20.1-Fabric".into(),
            exit_code: Some(0),
            crashed: false,
            killed: false,
            duration_ms,
        }
    }

    fn report(categories: &[CrashCategory]) -> CrashReport {
        CrashReport {
            at: Some(T0 + 30_000),
            exit_code: Some(1),
            session_started_at: Some(T0 - 5_000),
            log_path: None,
            diagnoses: categories
                .iter()
                .enumerate()
                .map(|(index, &category)| CrashClue {
                    category,
                    summary: String::new(),
                    advice: String::new(),
                    detail: None,
                    matched: String::new(),
                    line: index as u64 + 1,
                    context: Vec::new(),
                    source: CrashSource::SessionLog,
                })
                .collect(),
            suspects: Vec::new(),
            java: None,
            max_memory_mb: None,
            warnings: Vec::new(),
            exit_code_note: None,
            scanned_files: Vec::new(),
        }
    }

    /// 之后各轮按标尺 `standard` 崩溃，线索为 `categories`，判成什么。
    fn verdict_after_crash(standard: &Calibration, categories: &[CrashCategory]) -> TrialOutcome {
        judge(TrialKind::Search, Some(standard))
            .finish(&crashed(20_000), Some(&report(categories)))
            .outcome
    }

    #[test]
    fn baseline_crash_reproduces_and_calibrates_the_later_trials() {
        let mut baseline = judge(TrialKind::Baseline, None);
        baseline.on_line(T0 + 1_000, "[main/INFO]: Loading Minecraft 1.20.1");
        let judged = baseline.finish(
            &crashed(42_000),
            Some(&report(&[
                CrashCategory::OutOfMemory,
                CrashCategory::MixinFailure,
                CrashCategory::OutOfMemory,
            ])),
        );

        assert_eq!(
            judged,
            JudgedTrial {
                outcome: TrialOutcome::Verdict(TrialVerdict::Reproduced),
                duration_ms: 42_000,
                saw_ready: false,
                categories: vec![CrashCategory::OutOfMemory, CrashCategory::MixinFailure],
            }
        );
        assert_eq!(
            judged.calibration(),
            calibration(
                42_000,
                true,
                &[CrashCategory::OutOfMemory, CrashCategory::MixinFailure]
            )
        );
    }

    #[test]
    fn baseline_crash_after_ready_calibrates_as_crashed_after_ready() {
        let mut baseline = judge(TrialKind::Baseline, None);
        baseline.on_line(T0 + 8_000, READY_LINE);
        let judged = baseline.finish(&crashed(50_000), Some(&report(&[])));

        assert!(judged.saw_ready);
        assert_eq!(judged.calibration(), calibration(50_000, false, &[]));
    }

    #[test]
    #[should_panic(expected = "只有复现的一轮能作标尺")]
    fn calibration_of_a_passed_trial_is_a_caller_bug() {
        judge(TrialKind::Baseline, None)
            .finish(&killed(600_000), None)
            .calibration();
    }

    #[test]
    fn baseline_passes_only_at_the_cap_even_after_ready() {
        let mut baseline = judge(TrialKind::Baseline, None);
        baseline.on_line(T0 + 5_000, READY_LINE);

        assert!(!baseline.should_pass(T0 + 5_000 + 15_000));
        assert!(!baseline.should_pass(T0 + 599_999));
        assert!(baseline.should_pass(T0 + 600_000));
    }

    #[test]
    fn crash_before_ready_in_baseline_passes_once_ready_plus_grace_is_reached() {
        let standard = calibration(20_000, true, &[CrashCategory::MixinFailure]);
        let mut trial = judge(TrialKind::Search, Some(&standard));

        assert!(!trial.should_pass(T0 + 4_999));
        trial.on_line(T0 + 5_000, READY_LINE);
        assert!(!trial.should_pass(T0 + 19_999));
        assert!(trial.should_pass(T0 + 20_000));
    }

    #[test]
    fn ready_counts_from_the_first_marker_line() {
        let standard = calibration(20_000, true, &[CrashCategory::MixinFailure]);
        let mut trial = judge(TrialKind::Search, Some(&standard));

        trial.on_line(T0 + 5_000, READY_LINE);
        trial.on_line(T0 + 9_000, READY_LINE);
        assert!(trial.should_pass(T0 + 20_000));
    }

    #[test]
    fn crash_after_ready_in_baseline_passes_only_by_time() {
        let standard = calibration(30_000, false, &[CrashCategory::MixinFailure]);
        let mut trial = judge(TrialKind::Search, Some(&standard));
        trial.on_line(T0 + 5_000, READY_LINE);

        assert!(!trial.should_pass(T0 + 5_000 + 15_000));
        assert!(!trial.should_pass(T0 + 89_999));
        assert!(trial.should_pass(T0 + 90_000));
    }

    #[test]
    fn time_threshold_is_the_larger_of_double_and_margin() {
        // 基准 30 秒就崩：两倍是 60 秒，加余量是 90 秒，取 90 秒。
        let early = calibration(30_000, false, &[]);
        let mut trial = judge(TrialKind::Search, Some(&early));
        assert!(!trial.should_pass(T0 + 89_999));
        assert!(trial.should_pass(T0 + 90_000));

        // 基准 200 秒才崩：两倍是 400 秒，加余量是 260 秒，取 400 秒。
        let late = calibration(200_000, false, &[]);
        let mut trial = judge(TrialKind::Verify, Some(&late));
        assert!(!trial.should_pass(T0 + 399_999));
        assert!(trial.should_pass(T0 + 400_000));
    }

    #[test]
    fn extra_dependency_clue_is_another_failure() {
        let standard = calibration(20_000, true, &[CrashCategory::MixinFailure]);

        for dependency in DEPENDENCY_CATEGORIES {
            assert_eq!(
                verdict_after_crash(&standard, &[CrashCategory::MixinFailure, dependency]),
                TrialOutcome::Verdict(TrialVerdict::OtherFailure),
                "{dependency:?}"
            );
        }
    }

    #[test]
    fn dependency_clue_already_in_baseline_still_reproduces() {
        let standard = calibration(20_000, true, &[CrashCategory::MissingDependency]);

        assert_eq!(
            verdict_after_crash(&standard, &[CrashCategory::MissingDependency]),
            TrialOutcome::Verdict(TrialVerdict::Reproduced)
        );
    }

    #[test]
    fn crash_sharing_no_clue_with_baseline_is_another_failure() {
        let standard = calibration(
            20_000,
            true,
            &[CrashCategory::MixinFailure, CrashCategory::OutOfMemory],
        );

        assert_eq!(
            verdict_after_crash(&standard, &[CrashCategory::GraphicsDriver]),
            TrialOutcome::Verdict(TrialVerdict::OtherFailure)
        );
        assert_eq!(
            verdict_after_crash(&standard, &[]),
            TrialOutcome::Verdict(TrialVerdict::OtherFailure)
        );
        assert_eq!(
            verdict_after_crash(
                &standard,
                &[CrashCategory::GraphicsDriver, CrashCategory::OutOfMemory]
            ),
            TrialOutcome::Verdict(TrialVerdict::Reproduced)
        );
    }

    #[test]
    fn baseline_without_clues_takes_any_non_dependency_crash_as_reproduced() {
        let standard = calibration(20_000, true, &[]);

        assert_eq!(
            verdict_after_crash(&standard, &[]),
            TrialOutcome::Verdict(TrialVerdict::Reproduced)
        );
        assert_eq!(
            verdict_after_crash(&standard, &[CrashCategory::GraphicsDriver]),
            TrialOutcome::Verdict(TrialVerdict::Reproduced)
        );
        // 依赖类线索不论基准有没有线索，都是停用带出的连带。
        assert_eq!(
            verdict_after_crash(&standard, &[CrashCategory::MissingDependency]),
            TrialOutcome::Verdict(TrialVerdict::OtherFailure)
        );
    }

    #[test]
    fn normal_exit_is_closed_in_every_kind_of_trial() {
        let standard = calibration(20_000, true, &[CrashCategory::MixinFailure]);

        let baseline = judge(TrialKind::Baseline, None).finish(&closed(7_000), None);
        assert_eq!(
            baseline,
            JudgedTrial {
                outcome: TrialOutcome::Closed,
                duration_ms: 7_000,
                saw_ready: false,
                categories: Vec::new(),
            }
        );

        let mut search = judge(TrialKind::Search, Some(&standard));
        search.on_line(T0 + 5_000, READY_LINE);
        let judged = search.finish(&closed(12_000), None);
        assert_eq!(judged.outcome, TrialOutcome::Closed);
        assert!(judged.saw_ready);
    }

    #[test]
    fn killed_by_launcher_is_passed() {
        let standard = calibration(20_000, true, &[CrashCategory::MixinFailure]);
        let mut trial = judge(TrialKind::NoMods, Some(&standard));
        assert!(trial.should_pass(T0 + 80_000));

        let judged = trial.finish(&killed(80_050), None);
        assert_eq!(
            judged,
            JudgedTrial {
                outcome: TrialOutcome::Verdict(TrialVerdict::Passed),
                duration_ms: 80_050,
                saw_ready: false,
                categories: Vec::new(),
            }
        );
    }

    #[test]
    fn crash_on_its_own_after_pass_was_decided_still_reproduces() {
        let standard = calibration(20_000, true, &[CrashCategory::MixinFailure]);
        let mut trial = judge(TrialKind::Search, Some(&standard));
        trial.on_line(T0 + 5_000, READY_LINE);
        assert!(trial.should_pass(T0 + 20_000));

        // 结束请求还没送到，进程已经自己崩了：退出报告不是启动器结束的。
        let judged = trial.finish(
            &crashed(20_010),
            Some(&report(&[CrashCategory::MixinFailure])),
        );
        assert_eq!(
            judged.outcome,
            TrialOutcome::Verdict(TrialVerdict::Reproduced)
        );
        assert_eq!(judged.categories, vec![CrashCategory::MixinFailure]);
        assert!(judged.saw_ready);
    }
}
