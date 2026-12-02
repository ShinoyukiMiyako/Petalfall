//! CurseForge 整合包更新任务下载阶段的远端取件、兜底地址探测与受限文件认领规划。

// 骨架阶段尚未接入调用点，待来源适配实现接入后移除此抑制。
#![allow(dead_code)]

use std::collections::HashSet;
use std::path::PathBuf;

use petalfall_download::DownloadTask;
use petalfall_modplatform::CurseForgeClient;

use crate::blocked::ClaimedCopy;
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;

/// 更新任务暂存阶段单个 CurseForge 远程文件的取件描述。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CfFetchItem {
    pub(crate) project_id: u32,
    pub(crate) file_id: u32,
    pub(crate) file_name: String,
    pub(crate) sub: &'static str,
    pub(crate) dest: PathBuf,
    pub(crate) sha1: Option<String>,
    pub(crate) size: Option<u64>,
    pub(crate) download_url: Option<String>,
}

/// 规划结果：可直接下载的任务与已校验通过的认领副本。
#[derive(Debug)]
pub(crate) struct CfFetchPlan {
    pub(crate) downloads: Vec<DownloadTask>,
    pub(crate) claimed: Vec<ClaimedCopy>,
}

impl Petalfall {
    /// 为更新任务规划 CurseForge 远程文件下载与认领副本；`covered` 为被覆盖文件压住的落点（小写）。
    pub(crate) async fn curseforge_fetch_plan(
        &self,
        _client: &CurseForgeClient,
        _items: &[CfFetchItem],
        _covered: &HashSet<String>,
    ) -> Result<CfFetchPlan> {
        Err(CoreError::PlatformUnsupported)
    }
}
