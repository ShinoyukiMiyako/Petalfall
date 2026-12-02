//! 升级游戏版本：在已有实例上按新的游戏版本与加载器重装版本 JSON、客户端 jar 与安装记录，再按迁移预检的选择
//! 更新、停用 Mod。
//!
//! 动手之前把这三样存进升级记录的快照（[`crate::upgrade_record`]），安装失败或取消时照快照原样放回、Mod 不动；
//! 迁移写进 Mod 历史，事件 id 记进升级记录，整次回滚照记录退回。就地升级前逐个备份存档：存档一旦被新版本的
//! 游戏打开就升级了格式，回滚不动存档，备份是唯一的退路。
#![allow(unused_variables, reason = "地基占位：升级执行")]

use std::fmt;
use std::path::Path;

use petalfall_instance::InstallSpec;

use crate::error::Result;
use crate::event::EventSink;
use crate::facade::Petalfall;
use crate::instance_clone::ClonePreview;
use crate::mod_migration::{ModMigrationItem, UpgradeTarget};
use crate::upgrade_record::RecordedBackup;

/// 拦着升级的问题（不联网判定）。预检全列；执行前重新判定，遇到的第一个以
/// [`CoreError::InstanceUpgradeBlocked`](crate::CoreError::InstanceUpgradeBlocked) 报。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpgradeBlocker {
    /// 实例有未完成标记，或版本 JSON 读不出来，先补全。
    NotReady { reason: String },
    /// 实例不隔离：mods、saves 在游戏目录根下，与其他实例共用。
    NotIsolated,
    /// 有别的实例以它为基底（`instances::blocking_dependents`）。
    HasDependents(Vec<String>),
    /// 装着 OptiFine 或 LiteLoader，升级装不回它们。`name` 是加载器显示名。
    ExternalLoader { name: String },
    /// 读不出当前的游戏版本或加载器版本号。
    CurrentUnknown { reason: String },
    /// 目标与当前的游戏版本、加载器、加载器版本完全相同（目标没给加载器版本时不判）。
    SameAsCurrent,
}

impl fmt::Display for UpgradeBlocker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UpgradeBlocker::NotReady { reason } => write!(f, "实例需要先修复：{reason}"),
            UpgradeBlocker::NotIsolated => {
                f.write_str("实例未启用版本隔离，Mod 与存档和其他实例共用")
            }
            UpgradeBlocker::HasDependents(ids) => {
                write!(f, "被其他实例依赖：{}", ids.join("、"))
            }
            UpgradeBlocker::ExternalLoader { name } => write!(
                f,
                "已安装 {name}，升级只支持 Fabric、Quilt、Forge 与 NeoForge"
            ),
            UpgradeBlocker::CurrentUnknown { reason } => {
                write!(f, "无法读取当前的游戏版本或加载器：{reason}")
            }
            UpgradeBlocker::SameAsCurrent => f.write_str("目标与当前版本相同"),
        }
    }
}

/// 升级前的预检（含逐个 Mod 的结论），联网。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpgradePreview {
    pub id: String,
    /// 当前装的是什么；读不出来为 None（此时 blockers 里有 CurrentUnknown 或 ExternalLoader）。
    pub current: Option<InstallSpec>,
    pub target: UpgradeTarget,
    pub isolated: bool,
    /// saves 下读得出来的存档文件夹名，就地升级前逐个备份。
    pub worlds: Vec<String>,
    /// saves 的总字节数（估备份要的空间与时间）。
    pub saves_bytes: u64,
    pub mods: Vec<ModMigrationItem>,
    pub blockers: Vec<UpgradeBlocker>,
    /// 先复制再升级时，复制那一步的预检。
    pub clone: ClonePreview,
}

/// 玩家对一个 Mod 的选择：更新到 `mod_version_id`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationChoice {
    pub file_name: String,
    pub mod_version_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpgradeRequest {
    pub id: String,
    pub target: UpgradeTarget,
    /// 要更新的 Mod，文件名互不相同。
    pub migrations: Vec<MigrationChoice>,
    /// 要停用的 Mod（磁盘文件名），与 migrations 不相交。
    pub disable: Vec<String>,
    /// 动手前逐个备份存档。就地升级为 true；在副本上升级为 false（原实例的存档就是备份）。
    pub backup_worlds: bool,
}

/// 一个没能更新的 Mod：已停用，原因写给人看。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModFailure {
    pub file_name: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpgradeOutcome {
    pub id: String,
    pub from: InstallSpec,
    pub to: InstallSpec,
    pub backed_up: Vec<RecordedBackup>,
    /// 更新成了的 Mod（新文件名）。
    pub migrated: Vec<String>,
    /// 停用了的 Mod（停用后的磁盘文件名），含玩家选的与更新失败后停用的。
    pub disabled: Vec<String>,
    /// 更新失败的 Mod（已停用，也在 disabled 里）。
    pub failed: Vec<ModFailure>,
}

impl Petalfall {
    pub async fn preview_instance_upgrade(
        &self,
        id: &str,
        target: &UpgradeTarget,
    ) -> Result<UpgradePreview> {
        unimplemented!("地基占位：升级执行")
    }

    /// 执行：备份存档（按请求）、存快照写升级记录、安装目标版本、更新与停用 Mod。失败或取消时按升级记录退回，
    /// 再报原来的错（取消报 Cancelled）。
    pub async fn upgrade_instance_files(
        &self,
        request: &UpgradeRequest,
        events: Option<&EventSink>,
    ) -> Result<UpgradeOutcome> {
        unimplemented!("地基占位：升级执行")
    }
}

/// 实例当前装的是什么（不写盘）。原版只有游戏版本；`use_template` 恒为 false。
#[allow(dead_code, reason = "地基占位：升级执行")]
pub(crate) async fn current_install_spec(
    game_dir: &Path,
    id: &str,
) -> std::result::Result<InstallSpec, UpgradeBlocker> {
    unimplemented!("地基占位：升级执行")
}
