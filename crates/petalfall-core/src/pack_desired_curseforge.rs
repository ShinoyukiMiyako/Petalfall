//! CurseForge 平台整合包的清单归一与期望状态构建。

// 骨架阶段尚未接入调用点，待来源适配实现接入后移除此抑制。
#![allow(dead_code)]

use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::pack_sync::model::DesiredState;

/// 构造 CurseForge 整合包期望状态的用途：更新目标对归档/不可用文件零容忍，补账允许已归档引用入账。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DesiredPurpose {
    Target,
    Backfill,
}

impl Petalfall {
    /// 读取 CurseForge 整合包指定文件版本的目录、清单与批量依赖元数据，归一化为期望状态。
    pub(crate) async fn curseforge_pack_desired(
        &self,
        _project_id: u32,
        _file_id: u32,
        _purpose: DesiredPurpose,
    ) -> Result<DesiredState> {
        Err(CoreError::PlatformUnsupported)
    }
}
