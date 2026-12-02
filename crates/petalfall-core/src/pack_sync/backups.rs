//! 两类备份（整合包旧文件、玩家文件）的占用、轮换与清理，以及回到上一版要走的日志。

use std::path::Path;

use petalfall_modplatform::ModrinthClient;

use super::model::{BackupClear, BackupUsage, Binding, RollbackTarget};
use super::store::{ApplyJournal, BackupRecord, SyncState};
use crate::error::Result;
use crate::modpack::InstanceModpack;

pub async fn backup_usage(version_dir: &Path) -> Result<BackupUsage> {
    let _ = version_dir;
    unimplemented!()
}

pub async fn rotate_backups(version_dir: &Path, now: u64) -> Result<Vec<String>> {
    let _ = (version_dir, now);
    unimplemented!()
}

pub async fn ensure_space(version_dir: &Path, needed: u64) -> Result<Vec<String>> {
    let _ = (version_dir, needed);
    unimplemented!()
}

pub async fn clear_backups(version_dir: &Path, which: BackupClear) -> Result<BackupUsage> {
    let _ = (version_dir, which);
    unimplemented!()
}

pub async fn rollback_target(
    version_dir: &Path,
    current_version: &str,
) -> Result<Option<RollbackTarget>> {
    let _ = (version_dir, current_version);
    unimplemented!()
}

pub async fn target_visible(
    client: &ModrinthClient,
    binding: &Binding,
    version_id: &str,
) -> Result<bool> {
    let _ = (client, binding, version_id);
    unimplemented!()
}

#[allow(clippy::too_many_arguments)]
pub async fn rollback_journal(
    version_dir: &Path,
    instance_name: &str,
    target: &RollbackTarget,
    current_ledger: &SyncState,
    current_modpack: &InstanceModpack,
    update_id: &str,
    task_id: &str,
    now: u64,
) -> Result<(ApplyJournal, Vec<BackupRecord>)> {
    let _ = (
        version_dir,
        instance_name,
        target,
        current_ledger,
        current_modpack,
        update_id,
        task_id,
        now,
    );
    unimplemented!()
}
