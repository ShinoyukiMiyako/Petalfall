//! 升级游戏版本前逐个 Mod 的迁移预检：每个已装的 Mod 在目标游戏版本与加载器上该保持、更新到哪个版本，还是
//! 没有可用的版本、无法识别或查询失败。只联网读平台的版本列表，不写盘。
#![allow(unused_variables, reason = "地基占位：迁移预检")]

use petalfall_modplatform::ModVersionInfo;
use serde::Serialize;

use crate::error::Result;
use crate::facade::Petalfall;
use crate::install::LoaderChoice;
use crate::instance_install::InstanceRequest;
use crate::mods::ModSource;

/// 升级的目标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpgradeTarget {
    pub mc_version: String,
    pub loader: Option<LoaderChoice>,
    /// Fabric / Quilt 缺省取推荐版；Forge / NeoForge 必须给出（同 [`InstanceRequest::validate`]）。
    pub loader_version: Option<String>,
}

impl UpgradeTarget {
    /// 交给安装的请求，`use_template` 为 false（实例里已有玩家自己的设置）。
    pub fn request(&self) -> InstanceRequest {
        unimplemented!("地基占位：迁移预检")
    }
}

/// 一个 Mod 迁到目标上的结论。
// 一次预检每个 Mod 一条，随即序列化给前端，不值得为体积差把版本装箱。
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ModMigration {
    /// 已装的版本在目标上照样能用（它就在按目标筛出的版本列表里），不动。
    Keep,
    /// 更新到 `to`。`unverified`：`compat::classify(to, 目标版本, 目标加载器)` 不是 `Match`。
    Migrate {
        to: ModVersionInfo,
        unverified: bool,
    },
    /// 平台上没有能在目标上用的版本；工程已下架（`deps::project_gone`）、目标是原版也算。
    Unadapted,
    /// 卷宗里没有来源（手动放进来、未识别），查不了。
    Unidentified,
    /// 查询失败：网络、CurseForge 未配置 key、版本列表被截断而没挑出结果等。`reason` 是一句原因。
    LookupFailed { reason: String },
}

/// 预检里的一行。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModMigrationItem {
    /// 磁盘文件名（停用的带 `.disabled`），与 `list_mods` 同一口径。
    pub file_name: String,
    pub enabled: bool,
    /// 卷宗里的工程标题；没有时取 jar 元数据里的名字；都没有为 None。
    pub title: Option<String>,
    pub source: Option<ModSource>,
    pub migration: ModMigration,
}

impl Petalfall {
    /// 逐个 Mod 查目标上的版本，联网、不写盘。按 `file_name` 排序返回。并发上限沿用 `NETWORK_CONCURRENCY`。
    /// 单个 Mod 查不到不让整次失败（记成 `LookupFailed`）；读不了 mods 目录或卷宗才报错。
    pub async fn plan_mod_migration(
        &self,
        id: &str,
        target: &UpgradeTarget,
    ) -> Result<Vec<ModMigrationItem>> {
        unimplemented!("地基占位：迁移预检")
    }
}
