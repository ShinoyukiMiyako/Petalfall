//! CurseForge 平台整合包的最新版本检查与文件列表缓存。

// 骨架阶段尚未接入调用点，待来源适配实现接入后移除此抑制。
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use petalfall_modplatform::CurseForgeFile;

use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::modpack_follow::LatestOutcome;
use crate::pack_sync::model::PackLine;

/// CurseForge 整合包版本列表的进程内缓存有效期。
pub(crate) const PACK_LIST_TTL: Duration = Duration::from_secs(5 * 60);

/// CurseForge 整合包来源适配入口占位。
pub(crate) struct CurseForgePackSource;

/// 单次拉取的整合包文件列表及截断标记。
#[derive(Debug, Clone)]
pub(crate) struct PackListing {
    pub(crate) files: Vec<CurseForgeFile>,
    pub(crate) truncated: bool,
}

/// 按 `(base_url, project_id)` 索引的整合包文件列表缓存类型。
pub(crate) type PackListCache =
    LazyLock<Mutex<HashMap<(String, u32), (Instant, Arc<PackListing>)>>>;

impl Petalfall {
    /// 检查 CurseForge 整合包工程的最新候选版本。`line` 来自实例绑定，`current` 为当前文件 id。
    pub(crate) async fn curseforge_pack_latest(
        &self,
        _project_id: u32,
        _current: u32,
        _line: &PackLine,
        _seen_published_at: Option<&str>,
    ) -> Result<LatestOutcome> {
        Err(CoreError::PlatformUnsupported)
    }
}
