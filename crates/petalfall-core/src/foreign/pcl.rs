//! PCL 为单个版本保存的设置：`versions/<id>/PCL/Setup.ini`。

use std::path::Path;
use std::time::SystemTime;

use crate::error::Result;

use super::ForeignLaunchSettings;

/// 读 `version_dir/PCL/Setup.ini`；没有这个文件为 Ok(None)。返回设置与文件修改时间。
pub(super) fn read_version_settings(
    _version_dir: &Path,
) -> Result<Option<(ForeignLaunchSettings, SystemTime)>> {
    unimplemented!("分片 S4 实现")
}
