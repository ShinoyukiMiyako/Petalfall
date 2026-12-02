//! 对计划里要放入的文件核对内容门槛：从远端按范围读，或从下到暂存区的整包读。

use std::collections::HashMap;
use std::path::Path;

use super::model::{DesiredState, PathKey, StagingDir};
use super::policy::GateRule;
use crate::error::Result;
use crate::event::EventSink;
use crate::facade::Petalfall;
use crate::modpack_summary::RemotePackReader;

#[derive(Clone, Copy)]
pub enum ProbeSource<'a> {
    Remote(&'a RemotePackReader),
    Local(&'a Path),
}

/// 要核对的条目超过 32 个，或其中有 resourcepacks/、shaderpacks/ 下的覆盖文件：先把包下到暂存区再核对。
pub fn needs_local(desired: &DesiredState, keys: &[PathKey]) -> bool {
    let _ = (desired, keys);
    unimplemented!()
}

impl Petalfall {
    /// 对 keys 里的文件判规则 2、3，返回命中的。任一读取没有完整成功报 SyncError::Unverified。
    pub async fn probe_pack_content(
        &self,
        desired: &DesiredState,
        keys: &[PathKey],
        source: ProbeSource<'_>,
        staging: &StagingDir,
        events: Option<&EventSink>,
    ) -> Result<HashMap<PathKey, GateRule>> {
        let _ = (desired, keys, source, staging, events);
        unimplemented!()
    }
}
