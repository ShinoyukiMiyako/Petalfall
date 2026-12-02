//! 升级记录：最近一次升级游戏版本从哪里升到哪里、走到了哪一步、动了哪些 Mod，以及升级前版本 JSON、客户端 jar
//! 与安装记录的快照。落在实例元数据目录下的 `upgrade.json` 与 `upgrade/`，升级失败时照它退回，玩家要「回滚升级」
//! 时也照它退回。只留最近一次：下一次升级开工时删掉旧的。
#![allow(unused_variables, reason = "地基占位：升级记录与回滚")]

use std::path::Path;

use petalfall_instance::InstallSpec;
use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::facade::Petalfall;

/// 实例元数据目录下的升级记录文件与快照目录。
#[allow(dead_code, reason = "地基占位：升级记录与回滚")]
pub(crate) const UPGRADE_RECORD_FILE: &str = "upgrade.json";
#[allow(dead_code, reason = "地基占位：升级记录与回滚")]
pub(crate) const UPGRADE_SNAPSHOT_DIR: &str = "upgrade";
/// 记录格式；读到别的值按读不懂处理。
#[allow(dead_code, reason = "地基占位：升级记录与回滚")]
pub(crate) const UPGRADE_RECORD_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpgradeStage {
    /// 正在安装目标版本（或在这一步中断）：Mod 还没动。
    Installing,
    /// 目标版本已装好，正在更新、停用 Mod（或在这一步中断）。
    Migrating,
    Done,
}

/// 快照里存的一样东西。快照文件名固定，不带实例 id：实例改名后记录照样对得上。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotItem {
    /// `<id>.json`，快照里叫 `version.json`。
    VersionJson,
    /// `<id>.jar`，快照里叫 `client.jar`。
    ClientJar,
    /// `.petalfall/install-record.json`，快照里叫 `install-record.json`。
    InstallRecord,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedBackup {
    /// 存档文件夹名。
    pub world: String,
    /// 备份文件名（`world_backup` 写下的那个）。
    pub file: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpgradeRecord {
    pub version: u32,
    /// 开工时刻，unix 毫秒（`instance_install::now_millis`）。
    pub started_at: u64,
    pub from: InstallSpec,
    pub to: InstallSpec,
    pub stage: UpgradeStage,
    /// 开工前历史里的事件条数：之后追加的才是这次升级的。
    pub history_mark: usize,
    /// 这次升级写进历史的事件 id（更新，以及随更新装进来的依赖）。
    pub events: Vec<String>,
    /// 更新成了的 Mod，新文件名。
    pub migrated: Vec<String>,
    /// 这次停用的 Mod，停用后的磁盘文件名。
    pub disabled: Vec<String>,
    /// 开工前存在、已存进快照的几样。
    pub snapshot: Vec<SnapshotItem>,
    /// 开工前不存在的几样：回滚时删掉。
    pub absent: Vec<SnapshotItem>,
    pub world_backups: Vec<RecordedBackup>,
}

/// 一次「回滚升级」的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevertOutcome {
    pub id: String,
    /// 回滚了的更新事件条数。
    pub rolled_back: usize,
    /// 删掉的、随更新装进来的依赖文件。
    pub removed: Vec<String>,
    /// 重新启用的 Mod（启用后的文件名）。
    pub enabled: Vec<String>,
}

impl Petalfall {
    /// 实例最近一次升级的记录；没有为 None。读不懂报
    /// [`CoreError::UpgradeNotRevertible`](crate::CoreError::UpgradeNotRevertible)。
    pub async fn upgrade_record(&self, id: &str) -> Result<Option<UpgradeRecord>> {
        unimplemented!("地基占位：升级记录与回滚")
    }

    /// 整次回滚最近一次升级：退回游戏版本、加载器与这次动过的 Mod，存档不动。前提不满足报
    /// [`CoreError::UpgradeNotRevertible`](crate::CoreError::UpgradeNotRevertible)。
    pub async fn revert_instance_upgrade(&self, id: &str) -> Result<RevertOutcome> {
        unimplemented!("地基占位：升级记录与回滚")
    }

    /// 按记录把实例退回升级前，幂等：任一步中断后再调一次能接着做完。成功后删记录与快照。
    #[allow(dead_code, reason = "地基占位：升级记录与回滚")]
    pub(crate) async fn revert_with_record(
        &self,
        id: &str,
        record: &UpgradeRecord,
    ) -> Result<RevertOutcome> {
        unimplemented!("地基占位：升级记录与回滚")
    }
}

/// 开工：删掉上一次的记录与快照，把三样存进快照，写记录（stage = Installing）。
#[allow(dead_code, reason = "地基占位：升级记录与回滚")]
pub(crate) async fn begin_upgrade_record(
    instance_dir: &Path,
    id: &str,
    from: &InstallSpec,
    to: &InstallSpec,
    history_mark: usize,
    world_backups: Vec<RecordedBackup>,
) -> Result<UpgradeRecord> {
    unimplemented!("地基占位：升级记录与回滚")
}

/// 原子写记录（先写临时文件再改名，与卷宗的写法一致）。
#[allow(dead_code, reason = "地基占位：升级记录与回滚")]
pub(crate) async fn save_upgrade_record(instance_dir: &Path, record: &UpgradeRecord) -> Result<()> {
    unimplemented!("地基占位：升级记录与回滚")
}

/// 把快照里的几样放回原位、删掉 `absent` 里的几样、删掉暂存的 `.petalfall/vanilla.json`。
#[allow(dead_code, reason = "地基占位：升级记录与回滚")]
pub(crate) async fn restore_upgrade_snapshot(
    instance_dir: &Path,
    id: &str,
    record: &UpgradeRecord,
) -> Result<()> {
    unimplemented!("地基占位：升级记录与回滚")
}
