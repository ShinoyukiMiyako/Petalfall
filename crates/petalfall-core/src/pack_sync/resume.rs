//! 续做：应用中途断掉留下的日志，逐步核对后做完或移回。

use std::path::Path;

use super::model::{FinishMode, PendingApply, SyncOutcome};
use crate::error::Result;

/// from、to 取日志的 from_version、to_version。
pub async fn pending_apply(version_dir: &Path) -> Result<Option<PendingApply>> {
    let _ = version_dir;
    unimplemented!()
}

pub async fn finish_journal(
    version_dir: &Path,
    instance_name: &str,
    mode: FinishMode,
    now: u64,
) -> Result<SyncOutcome> {
    let _ = (version_dir, instance_name, mode, now);
    unimplemented!()
}
