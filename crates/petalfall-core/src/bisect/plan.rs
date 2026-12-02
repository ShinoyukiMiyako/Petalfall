//! 排查计划：候选 Mod 之间的必需依赖图，以及基准、全部停用、ddmin 二分、复跑确认四段的状态机。
//!
//! 依赖边取 jar 元数据里的必需依赖，按 `mod_id` 对到候选文件，对不上的（平台 id、jar 内嵌的库）忽略；Fabric API
//! 的子模块 id 以 `fabric-` 开头、打在 `fabric-api` 本体里，归到 `mod_id` 为 `fabric-api`（旧名 `fabric`）的候选。
//! 二分按候选顺序切连续段，候选按无向依赖图的连通分量分组排好，一个 Mod 和它的库多半落在同一边。每一轮实际启用
//! 子集的依赖闭包，按启用集合缓存判定，命中缓存的不出试跑。

use petalfall_modplatform::InstalledMod;

use super::{BisectConclusion, TrialKind, TrialVerdict};

/// 候选 Mod 与它们之间的必需依赖。
#[derive(Debug, Clone)]
pub(crate) struct ModGraph {}

impl ModGraph {
    /// 由副本 mods 目录的扫描结果建图：候选是启用的 jar，按连通分量排好顺序。
    pub(crate) fn from_scan(mods: &[InstalledMod]) -> Self {
        let _ = mods;
        unimplemented!("bisect::plan")
    }

    /// 候选文件名，按二分用的顺序。
    pub(crate) fn candidates(&self) -> &[String] {
        unimplemented!("bisect::plan")
    }

    /// 子集加上它们传递依赖到的候选，按文件名排序。
    pub(crate) fn closure(&self, subset: &[String]) -> Vec<String> {
        let _ = subset;
        unimplemented!("bisect::plan")
    }

    /// 传递依赖于 `of` 中任一项的候选（不含 `of` 自己），按文件名排序。
    pub(crate) fn dependents(&self, of: &[String]) -> Vec<String> {
        let _ = of;
        unimplemented!("bisect::plan")
    }
}

/// 计划给出的一轮。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlannedTrial {
    pub kind: TrialKind,
    /// 已按依赖补全，按文件名排序。
    pub enabled: Vec<String>,
    /// 此刻的嫌疑范围大小。
    pub suspects: u32,
}

/// 基准、全部停用、ddmin 二分、复跑确认四段的状态机。
///
/// - 基准：启用全部候选的闭包；复现进全部停用，否则结论为没复现。
/// - 全部停用：复现即与 Mod 无关；否则嫌疑为全部候选、粒度 2，进二分。
/// - 二分（ddmin，`other_failure` 按没复现处理）：依次试各段、再试各补集（粒度大于 2 时），复现即收缩；都没复现时
///   加细粒度，粒度已到嫌疑个数即为最小。二分用满 `max_search_trials` 轮仍没收敛，结论为缩小到当前嫌疑。
/// - 复跑确认：停用嫌疑与依赖它们的候选，启用其余候选的闭包，结论为找到，复跑是否通过记在 `verified`。
pub(crate) struct BisectPlanner {}

impl BisectPlanner {
    pub(crate) fn new(graph: ModGraph, max_search_trials: u32) -> Self {
        let _ = (graph, max_search_trials);
        unimplemented!("bisect::plan")
    }

    /// 下一轮要试的；已有结论时为 `None`。命中缓存的组合在这里直接消化，不交出去。
    pub(crate) fn next(&mut self) -> Option<PlannedTrial> {
        unimplemented!("bisect::plan")
    }

    /// 交回上一次 `next` 给出的那一轮的判定。没有待交回的一轮时调用是调用方的缺陷，直接 panic。
    pub(crate) fn record(&mut self, verdict: TrialVerdict) {
        let _ = verdict;
        unimplemented!("bisect::plan")
    }

    /// `next` 返回 `None` 之后的结论；之前调用直接 panic。
    pub(crate) fn conclusion(&self) -> BisectConclusion {
        unimplemented!("bisect::plan")
    }
}
