//! 计划：逐个落点合并期望状态、账本与盘上快照，按策略定下每个文件的动作与要在摘要里提的事。

use std::collections::HashMap;

use petalfall_install::GameLayout;

use super::model::{
    AttributionRequest, Attributions, BackfillReport, DesiredState, DiskSnapshot, PathKey, Plan,
    PlanChoices, VersionRef,
};
use super::policy::GateRule;
use super::store::SyncState;
use crate::error::Result;

pub struct PlanInput<'a> {
    pub instance_name: &'a str,
    pub layout: &'a GameLayout,
    pub desired: &'a DesiredState,
    pub from: Option<&'a VersionRef>,
    pub ledger: &'a SyncState,
    pub disk: &'a DiskSnapshot,
    pub attributions: &'a Attributions,
    /// probe 判出的规则 2、3 命中。
    pub content_gates: &'a HashMap<PathKey, GateRule>,
    pub choices: &'a PlanChoices,
    pub backfill: Option<BackfillReport>,
}

pub fn attribution_requests(
    desired: &DesiredState,
    ledger: &SyncState,
    disk: &DiskSnapshot,
) -> Vec<AttributionRequest> {
    let _ = (desired, ledger, disk);
    unimplemented!()
}

pub fn content_fact_requests(
    desired: &DesiredState,
    ledger: &SyncState,
    disk: &DiskSnapshot,
    attributions: &Attributions,
) -> Vec<PathKey> {
    let _ = (desired, ledger, disk, attributions);
    unimplemented!()
}

pub fn plan(input: PlanInput<'_>) -> Result<Plan> {
    let _ = input;
    unimplemented!()
}
