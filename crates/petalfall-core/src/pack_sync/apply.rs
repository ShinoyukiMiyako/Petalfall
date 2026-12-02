//! 应用：按计划排出应用日志的步骤与备份记录，先写记录与日志，再逐步落地，最后补齐账本与记录。

use std::path::Path;

use super::model::{DesiredState, LoaderPrep, Plan, StagedSet, StagingDir, SyncOutcome};
use super::store::{ApplyJournal, BackupRecord, HistoryEntry, JournalKind, SyncState};
use crate::error::Result;
use crate::modpack::InstanceModpack;

pub struct JournalInputs<'a> {
    pub update_id: &'a str,
    pub task_id: &'a str,
    pub kind: JournalKind,
    pub plan: &'a Plan,
    pub staged: &'a StagedSet,
    pub staging: &'a StagingDir,
    pub loader: Option<&'a LoaderPrep>,
    pub ledger_before: Option<&'a SyncState>,
    pub modpack_before: &'a InstanceModpack,
    pub desired: &'a DesiredState,
    pub history: HistoryEntry,
    pub now: u64,
}

pub fn modpack_after(before: &InstanceModpack, desired: &DesiredState) -> InstanceModpack {
    let _ = (before, desired);
    unimplemented!()
}

pub async fn build_journal(
    version_dir: &Path,
    instance_name: &str,
    inputs: JournalInputs<'_>,
) -> Result<(ApplyJournal, Vec<BackupRecord>)> {
    let _ = (version_dir, instance_name, inputs);
    unimplemented!()
}

pub async fn run_journal(
    version_dir: &Path,
    instance_name: &str,
    journal: ApplyJournal,
    backups: Vec<BackupRecord>,
) -> Result<SyncOutcome> {
    let _ = (version_dir, instance_name, journal, backups);
    unimplemented!()
}
