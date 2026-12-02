//! 补账：导入时还没有账本的老实例，第一次计划时对着当初导入的那一版逐个比盘，算出账本。

use super::model::{BackfillReport, DesiredState, DiskSnapshot, PlanChoices};
use super::store::SyncState;

pub fn backfill(
    desired_old: &DesiredState,
    disk: &DiskSnapshot,
    choices: &PlanChoices,
    now: u64,
) -> (SyncState, BackfillReport) {
    let _ = (desired_old, disk, choices, now);
    unimplemented!()
}
