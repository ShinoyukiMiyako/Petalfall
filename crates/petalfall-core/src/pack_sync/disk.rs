//! 盘上快照：账本与期望状态里的每个落点此刻在盘上是什么样，大小与修改时间都没变时直接信账本。

use std::path::Path;

use super::hash::ChecksumAlgo;
use super::model::{DesiredState, DiskSnapshot, PathKey};
use super::store::SyncState;
use crate::error::Result;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskRequest {
    pub key: PathKey,
    pub path: String,
    pub algo: ChecksumAlgo,
    pub want_sha1: bool,
}

pub fn requests_for(desired: &DesiredState, ledger: Option<&SyncState>) -> Vec<DiskRequest> {
    let _ = (desired, ledger);
    unimplemented!()
}

pub async fn snapshot(
    version_dir: &Path,
    requests: &[DiskRequest],
    ledger: Option<&SyncState>,
) -> Result<DiskSnapshot> {
    let _ = (version_dir, requests, ledger);
    unimplemented!()
}
