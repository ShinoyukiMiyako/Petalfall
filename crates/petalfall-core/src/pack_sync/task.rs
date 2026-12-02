//! 更新任务：计划命令、开工前取目标、更新本身（复核计划、暂存、换加载器、应用、收尾）。

use super::model::{PlanChoices, PlannedUpdate, SyncOutcome, UpdateRequest, UpdateTarget};
use crate::error::Result;
use crate::event::EventSink;
use crate::facade::Petalfall;

impl Petalfall {
    pub async fn plan_modpack_update(
        &self,
        id: &str,
        version_id: &str,
        choices: &PlanChoices,
        events: Option<&EventSink>,
    ) -> Result<PlannedUpdate> {
        let _ = (id, version_id, choices, events);
        unimplemented!()
    }

    pub async fn begin_modpack_update(&self, id: &str, version_id: &str) -> Result<UpdateTarget> {
        let _ = (id, version_id);
        unimplemented!()
    }

    pub async fn update_modpack(
        &self,
        id: &str,
        target: UpdateTarget,
        request: &UpdateRequest,
        task_id: &str,
        events: Option<&EventSink>,
    ) -> Result<SyncOutcome> {
        let _ = (id, target, request, task_id, events);
        unimplemented!()
    }
}
