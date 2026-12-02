//! 下架信号：当前版本不在平台列表里时，分清作者收起、版本没了还是整个工程没了，并记进 subscription.json。

use std::path::Path;

use petalfall_modplatform::ModrinthClient;

use super::model::{Binding, CurrentVisibility};
use super::store::DelistSignal;
use crate::error::Result;

pub async fn classify_current(
    client: &ModrinthClient,
    binding: &Binding,
    current_version: &str,
    listed: &[String],
) -> Result<CurrentVisibility> {
    let _ = (client, binding, current_version, listed);
    unimplemented!()
}

/// 写进 subscription.json：VersionGone、ProjectGone 记下架信号并写暂停（reason delisted）；Listed 清掉指向当前版本的信号，
/// 暂停留着等玩家恢复。返回此刻的信号。
pub async fn record_visibility(
    version_dir: &Path,
    current_version: &str,
    visibility: CurrentVisibility,
    now: u64,
) -> Result<Option<DelistSignal>> {
    let _ = (version_dir, current_version, visibility, now);
    unimplemented!()
}
