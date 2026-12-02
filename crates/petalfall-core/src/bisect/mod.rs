//! 崩溃排查：在实例的副本上分批停用 Mod、反复试跑，找出引起启动崩溃的最小一组 Mod。
//!
//! 全程不碰原实例：副本是游戏目录元数据区里的 `.petalfall/bisect/work`，试跑用离线身份（不带任何账户令牌），
//! 会话日志写在 `.petalfall/bisect/trials/<轮次>/`，不进原实例的日志轮换，不记游玩时长，不覆盖原实例的崩溃报告。
//! 结论交给调用方，玩家确认后才经 `set_mods_enabled` 停用原实例里的文件。占用槽与实例锁由调用方负责。

// 副本、判定、计划与试跑这几块 crate 内接口只由 `Petalfall::crash_bisect` 的编排调用；编排接上之前它们没有
// 调用方，未使用告警会挡住编译。编排接上后删掉这一行。
#![allow(dead_code)]

use std::time::Duration;

use petalfall_launch::CrashCategory;
use serde::Serialize;
use tokio::sync::mpsc;

use crate::launch::JavaChoice;

pub(crate) mod judge;
pub(crate) mod plan;
mod run;
pub(crate) mod sandbox;

/// 试跑的离线角色名。不取玩家的账户：副本里不能出现任何账户令牌，离线身份只带名字。
pub(crate) const TRIAL_PLAYER_NAME: &str = petalfall_base::brand::APP_NAME_EN;

/// 二分阶段最多试跑几轮，不含基准、全部停用与复跑确认。
pub(crate) const MAX_SEARCH_TRIALS: u32 = 24;

/// 试跑的种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TrialKind {
    /// 全部候选启用：确认副本里能复现，并量出崩溃时刻作为之后各轮的标尺。
    Baseline,
    /// 全部候选停用：仍然崩溃说明与 Mod 无关。
    NoMods,
    /// 二分中的一轮。
    Search,
    /// 停用建议的那组之后复跑，确认修复有效。
    Verify,
}

/// 一轮试跑的判定。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TrialVerdict {
    /// 崩溃复现，且与基准是同一类问题。
    Reproduced,
    /// 撑过了判定时限，由启动器结束。
    Passed,
    /// 崩了，但线索与基准对不上（多出依赖类线索，或一个都不重合）：多半是停用造成的连带，不算复现。
    OtherFailure,
}

/// 一轮试跑的记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrialRecord {
    /// 从 1 起，命中缓存不出试跑的不占号。
    pub index: u32,
    pub kind: TrialKind,
    /// 这一轮启用的候选（已按依赖补全），按文件名排序。
    pub enabled: Vec<String>,
    pub verdict: TrialVerdict,
    /// 进程起来到退出或被结束的毫秒。
    pub duration_ms: u64,
    /// 崩溃时诊断出的线索类别，按出现顺序去重；没崩为空。
    pub categories: Vec<CrashCategory>,
    /// 这一轮的会话日志；没建成为 `None`。
    pub session_log: Option<String>,
}

/// 排查的结论。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BisectConclusion {
    /// 全部候选启用时副本里没有崩溃。
    NotReproduced,
    /// 全部候选停用仍然崩溃。
    NotModRelated,
    /// `culprits` 是仍能复现的最小一组；`disable` 是建议停用的全部文件（`culprits` 加上依赖它们的候选），
    /// 都按文件名排序；`verified` 为停用 `disable` 之后复跑是否通过。
    Found {
        culprits: Vec<String>,
        disable: Vec<String>,
        verified: bool,
    },
    /// 二分轮数用完仍没收敛：嫌疑缩小到 `suspects`，按候选顺序。
    Narrowed { suspects: Vec<String> },
    /// 试跑中游戏被正常关闭（多半是玩家关了窗口），排查停在这里。
    WindowClosed,
}

/// 一次排查的报告。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BisectReport {
    pub version_id: String,
    /// 开始时启用的 jar（候选），按文件名排序。
    pub candidates: Vec<String>,
    pub conclusion: BisectConclusion,
    pub trials: Vec<TrialRecord>,
    /// 各轮会话日志所在的目录（`.petalfall/bisect/trials`），下次排查开始或落樱下次打开时删除。
    pub logs_dir: String,
}

/// 排查进度。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BisectEvent {
    /// 复制实例到副本。
    Copying { copied_bytes: u64, total_bytes: u64 },
    /// 一轮试跑开始（进入启动编排）。`enabled` 为这一轮启用几个，`suspects` 为此刻的嫌疑范围大小。
    TrialStarted {
        index: u32,
        kind: TrialKind,
        enabled: u32,
        suspects: u32,
    },
    /// 这一轮的游戏进程起来了。
    TrialRunning { index: u32 },
    /// 一轮试跑有了判定。
    TrialFinished { record: TrialRecord },
    /// 删除副本。
    Cleaning,
}

pub type BisectEventSink = mpsc::UnboundedSender<BisectEvent>;

/// 不能排查的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BisectUnsupportedReason {
    /// 原版实例没有 Mod 可排查。
    NoLoader,
    /// mods 目录里没有启用的 jar。
    NoEnabledMods,
}

impl BisectUnsupportedReason {
    pub fn describe(self) -> &'static str {
        match self {
            BisectUnsupportedReason::NoLoader => "未安装加载器",
            BisectUnsupportedReason::NoEnabledMods => "没有已启用的 Mod",
        }
    }
}

/// 判定用的时限。生产用 `Default`；测试注入毫秒级的值。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BisectTiming {
    /// 基准轮最多等多久不崩就判没复现。
    pub baseline_cap: Duration,
    /// 基准在就绪标记之前就崩时，之后各轮见到就绪标记后再活这么久即算通过。
    pub ready_grace: Duration,
    /// 按时间判通过时，在基准崩溃时刻之外至少再等这么久。
    pub min_margin: Duration,
    /// 没有新输出时多久复查一次时限。
    pub tick: Duration,
}

impl Default for BisectTiming {
    fn default() -> Self {
        Self {
            baseline_cap: Duration::from_secs(600),
            ready_grace: Duration::from_secs(15),
            min_margin: Duration::from_secs(60),
            tick: Duration::from_secs(1),
        }
    }
}

/// 排查的可调项：生产用 `Default`，测试换时限、轮数上限，并绕开本机 Java 探测。
#[derive(Debug, Clone)]
pub(crate) struct BisectOptions {
    pub timing: BisectTiming,
    pub max_search_trials: u32,
    pub java: Option<JavaChoice>,
}

impl Default for BisectOptions {
    fn default() -> Self {
        Self {
            timing: BisectTiming::default(),
            max_search_trials: MAX_SEARCH_TRIALS,
            java: None,
        }
    }
}
