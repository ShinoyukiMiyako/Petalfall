//! 加载器与版本线：判断目标换没换线、换没换加载器版本，并装好目标的原版与加载器、生成实例版本 JSON。

use super::model::{DesiredState, LineChange, LoaderPrep, StagingDir};
use super::store::PackRecord;
use crate::error::Result;
use crate::event::{EventSink, InstallPhase};
use crate::facade::Petalfall;

pub fn line_change(current: &PackRecord, desired: &DesiredState) -> LineChange {
    let _ = (current, desired);
    unimplemented!()
}

pub fn natural_versions_for(desired: &DesiredState) -> Vec<String> {
    let _ = desired;
    unimplemented!()
}

impl Petalfall {
    /// 装目标的原版与加载器（与导入同一条路径、同一套依赖版本记录），按导入的规则生成实例版本 JSON 写进暂存区。
    pub async fn prepare_pack_loader(
        &self,
        instance: &str,
        desired: &DesiredState,
        staging: &StagingDir,
        events: Option<&EventSink>,
        phases: Option<&(dyn Fn(InstallPhase) + Send + Sync)>,
    ) -> Result<LoaderPrep> {
        let _ = (instance, desired, staging, events, phases);
        unimplemented!()
    }
}
