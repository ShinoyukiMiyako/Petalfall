//! Prism Launcher 与 MultiMC：实例文件夹的 `instance.cfg` 与 `mmc-pack.json`，启动器数据目录的全局设置文件。

use std::path::{Path, PathBuf};

use crate::error::Result;

use super::{ForeignInstance, ForeignLauncher, ForeignSource};

/// 默认位置：`%APPDATA%\PrismLauncher`（Prism），以及 MultiMC 的几处便携位置。只返回含 cfg 的。
pub(super) fn default_roots() -> Vec<(ForeignLauncher, PathBuf)> {
    unimplemented!("分片 S1 实现")
}

/// `root` 是启动器数据目录（含 cfg，按其 InstanceDir 找实例目录），或直接是放实例的文件夹。
pub(super) fn scan_root(_launcher: ForeignLauncher, _root: &Path) -> Result<ForeignSource> {
    unimplemented!("分片 S1 实现")
}

/// 读一个实例文件夹。`launcher` 为 None 时按上两级目录里的 cfg 认（含 multimc.cfg 为 MultiMc，否则 Prism）。
pub(super) fn read_instance(
    _launcher: Option<ForeignLauncher>,
    _dir: &Path,
) -> Result<ForeignInstance> {
    unimplemented!("分片 S1 实现")
}
