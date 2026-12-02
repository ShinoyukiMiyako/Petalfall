//! 整合包卡要的状态、版本表、更新记录、清备份与跟随级别，以及回到上一版、处理中断的两个任务。

use super::model::{BackupClear, BackupUsage, FinishMode, SyncOutcome, SyncStatus, VersionChoice};
use super::store::{FollowLevel, HistoryEntry};
use crate::error::Result;
use crate::event::EventSink;
use crate::facade::Petalfall;

impl Petalfall {
    pub async fn modpack_sync_status(&self, id: &str) -> Result<SyncStatus> {
        let _ = id;
        unimplemented!()
    }

    pub async fn list_modpack_versions(&self, id: &str) -> Result<Vec<VersionChoice>> {
        let _ = id;
        unimplemented!()
    }

    pub async fn modpack_update_history(&self, id: &str) -> Result<Vec<HistoryEntry>> {
        let _ = id;
        unimplemented!()
    }

    pub async fn clear_modpack_backups(&self, id: &str, which: BackupClear) -> Result<BackupUsage> {
        let _ = (id, which);
        unimplemented!()
    }

    pub async fn set_modpack_follow_level(&self, id: &str, level: FollowLevel) -> Result<()> {
        let _ = (id, level);
        unimplemented!()
    }

    /// 回到上一版要占住的基底：还原后的实例版本 JSON 继承的原版与加载器。
    pub async fn rollback_bases(&self, id: &str, backup_id: &str) -> Result<Vec<String>> {
        let _ = (id, backup_id);
        unimplemented!()
    }

    /// 完成或撤回没做完的更新要占住的基底：日志前后两份 modpack.json 各自的自然版本目录。
    pub async fn pending_bases(&self, id: &str) -> Result<Vec<String>> {
        let _ = id;
        unimplemented!()
    }

    pub async fn rollback_modpack(
        &self,
        id: &str,
        backup_id: &str,
        allow_unlisted: bool,
        task_id: &str,
        events: Option<&EventSink>,
    ) -> Result<SyncOutcome> {
        let _ = (id, backup_id, allow_unlisted, task_id, events);
        unimplemented!()
    }

    pub async fn finish_modpack_update(
        &self,
        id: &str,
        mode: FinishMode,
        events: Option<&EventSink>,
    ) -> Result<SyncOutcome> {
        let _ = (id, mode, events);
        unimplemented!()
    }

    /// 实例带着应用日志时报 SyncError::ApplyPending；启动、计划、更新、回滚与清备份前调。
    pub async fn ensure_no_pending_apply(&self, id: &str) -> Result<()> {
        let _ = id;
        unimplemented!()
    }
}
