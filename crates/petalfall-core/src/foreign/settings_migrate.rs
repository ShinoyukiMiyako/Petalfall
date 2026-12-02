//! 把当前游戏目录里 PCL、HMCL 为各版本单独保存的设置写进同名实例的设置，只写落樱这边仍是默认值的项。

use std::path::PathBuf;

use serde::Serialize;

use crate::error::Result;
use crate::facade::Petalfall;

use super::{MappedSettings, SettingField};

/// 版本设置来自哪家。serde 名即 IPC 里的取值。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingsSource {
    Pcl,
    Hmcl,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LauncherSettingsEntry {
    pub id: String,
    pub source: SettingsSource,
    /// 将写入的项（已去掉落樱这边已自定义的项）；`is_empty()` 为无需写入。ignored 是来源里读到但不迁移的。
    pub changes: MappedSettings,
    /// 落樱这边已自定义、保持不变的项。
    pub kept: Vec<SettingField>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LauncherSettingsBroken {
    pub id: String,
    pub path: PathBuf,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LauncherSettingsPreview {
    pub game_dir: PathBuf,
    /// 有 PCL 或 HMCL 设置文件的实例，按 id 不分大小写排序。
    pub entries: Vec<LauncherSettingsEntry>,
    pub broken: Vec<LauncherSettingsBroken>,
}

impl Petalfall {
    /// 当前游戏目录里各实例的 PCL、HMCL 版本设置。先以「使用」方式核对游戏目录。只读。
    pub async fn preview_launcher_settings(&self) -> Result<LauncherSettingsPreview> {
        unimplemented!("分片 S7 实现")
    }

    /// 按此刻的盘面重算一个实例并写入（只写仍是默认值的项）；返回有没有改动。没有来源设置为 Ok(false)。
    pub async fn apply_launcher_settings(&self, _id: &str) -> Result<bool> {
        unimplemented!("分片 S7 实现")
    }
}
