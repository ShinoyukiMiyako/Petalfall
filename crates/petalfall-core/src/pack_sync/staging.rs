//! 暂存：把包与要放入的文件下进或解进实例 .petalfall/ 下的暂存区并校验，落地时只需同卷改名。

use std::path::{Path, PathBuf};

use super::model::{DesiredState, PackFile, Plan, StagedSet, StagingDir};
use crate::error::Result;
use crate::event::EventSink;
use crate::facade::Petalfall;

impl Petalfall {
    /// 下到 StagingDir::pack_path，核 sha1、大小、sha512；暂存区里已有且对得上就直接用。
    pub async fn stage_pack(
        &self,
        staging: &StagingDir,
        pack: &PackFile,
        events: Option<&EventSink>,
    ) -> Result<PathBuf> {
        let _ = (staging, pack, events);
        unimplemented!()
    }

    /// Add、Replace 的文件下进或解进暂存区并校验；改写集合里的文件按 rewrite_pack_bytes 改写后再算 mark 与 written。
    pub async fn stage_files(
        &self,
        staging: &StagingDir,
        pack_path: &Path,
        plan: &Plan,
        desired: &DesiredState,
        events: Option<&EventSink>,
    ) -> Result<StagedSet> {
        let _ = (staging, pack_path, plan, desired, events);
        unimplemented!()
    }
}

pub async fn discard_staging(staging: &StagingDir) -> Result<()> {
    let _ = staging;
    unimplemented!()
}

/// 清掉 sync-staging 下超过 7 天没动过的目录。
pub async fn sweep_stale_staging(version_dir: &Path, now: std::time::SystemTime) {
    let _ = (version_dir, now);
    unimplemented!()
}
