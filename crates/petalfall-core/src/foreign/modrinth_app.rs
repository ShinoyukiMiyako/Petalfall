//! Modrinth App：设置目录里的实例库 `app.db`（只读打开）与 `profiles/<path>` 下的实例文件夹。

use std::path::{Path, PathBuf};

use crate::error::Result;

use super::{ForeignInstance, ForeignSource};

/// 默认位置：`%THESEUS_CONFIG_DIR%`（有设时）与 `%APPDATA%\ModrinthApp`。只返回含 app.db 的。
pub(super) fn default_roots() -> Vec<PathBuf> {
    unimplemented!("分片 S2 实现")
}

pub(super) fn scan_root(_data_dir: &Path) -> Result<ForeignSource> {
    unimplemented!("分片 S2 实现")
}

pub(super) fn read_instance(_data_dir: &Path, _profile: &str) -> Result<ForeignInstance> {
    unimplemented!("分片 S2 实现")
}
