//! HMCL 为单个版本保存的设置：新格式 `versions/<id>/.hmcl/config/instance-game-settings.json`，旧格式
//! `versions/<id>/hmclversion.cfg`。

use std::path::Path;
use std::time::SystemTime;

use crate::error::Result;

use super::ForeignLaunchSettings;

/// 有新格式读 `version_dir/.hmcl/config/instance-game-settings.json`，否则读 `version_dir/hmclversion.cfg`；都没有为 Ok(None)。
pub(super) fn read_version_settings(
    _version_dir: &Path,
) -> Result<Option<(ForeignLaunchSettings, SystemTime)>> {
    unimplemented!("分片 S5 实现")
}
