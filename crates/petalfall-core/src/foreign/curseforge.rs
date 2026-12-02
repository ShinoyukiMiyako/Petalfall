//! CurseForge 客户端：`Instances/<文件夹>/minecraftinstance.json`，游戏文件直接在实例文件夹里。

use std::path::{Path, PathBuf};

use crate::error::Result;

use super::{ForeignInstance, ForeignSource};

/// 默认位置：`%USERPROFILE%\curseforge\minecraft\Instances`。只返回存在的。
pub(super) fn default_roots() -> Vec<PathBuf> {
    unimplemented!("分片 S3 实现")
}

/// `root` 是 Instances 文件夹，或含 Instances 子文件夹的上一级。
pub(super) fn scan_root(_root: &Path) -> Result<ForeignSource> {
    unimplemented!("分片 S3 实现")
}

pub(super) fn read_instance(_dir: &Path) -> Result<ForeignInstance> {
    unimplemented!("分片 S3 实现")
}
