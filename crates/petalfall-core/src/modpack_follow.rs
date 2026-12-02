//! 整合包实例在平台上有没有新版本（「提示」级别的检查）。只读：不写实例里的任何文件，不占实例。

use std::path::PathBuf;

use petalfall_modplatform::{ModLoader, ReleaseChannel};
use serde::Serialize;

use crate::error::Result;
use crate::facade::Petalfall;

/// 平台上的一个整合包版本，整合包卡用到的几项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModpackVersionBrief {
    /// Modrinth 版本 id。
    pub version_id: String,
    /// 作者写的版本号。
    pub version_number: String,
    /// 作者写的版本名。
    pub name: String,
    pub release_channel: ReleaseChannel,
    /// 平台给的发布时刻，ISO 8601。
    pub date_published: String,
    /// 平台列表里贴的游戏版本标签。
    pub game_versions: Vec<String>,
    /// 平台列表里贴的加载器标签，认不出的已丢弃。
    pub loaders: Vec<ModLoader>,
}

/// 一次检查的结果。
// 每次检查只造一个、随即序列化给前端，不成批存放，变体大小不一不值得为它装箱。
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ModpackUpdateCheck {
    /// 不检查：不是整合包实例，从本地文件导入，整合包记录缺平台、工程或版本 id，或来源平台这一版不检查（CurseForge）。
    /// 这种结果不发任何请求。
    NotChecked,
    /// 当前版本在平台上查不到：版本列表里没有，按版本 id 直查也取不到。
    CurrentMissing { checked_at_ms: u64 },
    /// 查过了。`newer`：同一条版本线上、平台状态为 listed、发布类型被当前版本放行、发布时刻晚于当前版本的最新一个。
    /// `other_line`：别的版本线上同样条件的最新一个。
    Checked {
        checked_at_ms: u64,
        newer: Option<ModpackVersionBrief>,
        other_line: Option<ModpackVersionBrief>,
    },
}

impl Petalfall {
    /// 整合包实例 `version_id`（实例名）在平台上有没有新版本。
    pub async fn check_modpack_update(&self, version_id: &str) -> Result<ModpackUpdateCheck> {
        Err(petalfall_base::Error::Io {
            path: PathBuf::from(version_id),
            source: std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "整合包的新版本检查尚未实现",
            ),
        }
        .into())
    }
}
