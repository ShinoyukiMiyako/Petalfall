//! 计划的确认理由、摘要哈希与给玩家看的摘要，以及做完后进更新记录的那一条。

use super::model::{ConfirmReason, DiskSnapshot, Plan, PlanChoices, PlanSummary};
use super::store::{HistoryEntry, HistoryKind, ModifiedVersion};

pub const LARGE_DOWNLOAD_BYTES: u64 = 1 << 30;

pub fn reasons(plan: &Plan, modified_versions: &[ModifiedVersion]) -> Vec<ConfirmReason> {
    let _ = (plan, modified_versions);
    unimplemented!()
}

pub fn digest(plan: &Plan, choices: &PlanChoices) -> String {
    let _ = (plan, choices);
    unimplemented!()
}

/// reasons 里不在 confirmed 中的 key。
pub fn unconfirmed(reasons: &[ConfirmReason], confirmed: &[String]) -> Vec<String> {
    let _ = (reasons, confirmed);
    unimplemented!()
}

pub fn summarize(plan: &Plan, disk: &DiskSnapshot, recently_delisted: bool) -> PlanSummary {
    let _ = (plan, disk, recently_delisted);
    unimplemented!()
}

pub fn history_entry(
    id: &str,
    at: u64,
    kind: HistoryKind,
    plan: &Plan,
    summary: &PlanSummary,
) -> HistoryEntry {
    let _ = (id, at, kind, plan, summary);
    unimplemented!()
}
