//! 依赖版本目录的列表与清理。实例库不列出的依赖版本（判据见 `crate::instances::hide_base_versions`）在设置页
//! 「游戏」分区列出占用与使用者；启动器自己落下、没有实例在用的可以移至回收站。

use std::collections::HashSet;

use petalfall_base::error_with_causes;
use petalfall_instance::{Disposer, VersionScan, dir_footprint, discover_versions};
use petalfall_version::{LoaderInfo, identify_mc_version};

use crate::data_format::{GameDirCheck, GuardMode};
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::instances::{
    blocking_dependents, dependents_in, ensure_no_dependents, forget_base_versions_in,
    forget_departed_base_version, has_instance_traces, hidden_base_version_ids, read_base_versions,
};

/// 实例库不列出的一个依赖版本目录。
#[derive(Debug, Clone, PartialEq)]
pub struct HiddenVersion {
    /// 版本 id（`versions/` 下的目录名）。
    pub id: String,
    /// 原版版本号；版本 JSON 用不了或识别不出时为 `None`。
    pub mc_version: Option<String>,
    /// 版本 JSON 上探测到的加载器；原版或版本 JSON 用不了时为空。
    pub loaders: Vec<LoaderInfo>,
    /// 版本 JSON 缺失或用不了（导入中断留下的半截目录多是这样）。
    pub broken: bool,
    /// 版本目录占用的字节数，口径同 `dir_footprint`；不含共用的库文件与资源文件。
    pub size_bytes: u64,
    /// 记在依赖版本记录里（整合包导入或移动实例时由启动器落下）。不在记录里的是别的启动器装的加载器版本，只列不删。
    pub recorded: bool,
    /// 沿继承链依赖它、实例库里列出的版本，按 id 不分大小写升序。
    pub used_by: Vec<String>,
    /// 可以清理：在记录里，且没有要玩家先处理的继承者（`blocking_dependents` 为空）。
    pub removable: bool,
}

impl Petalfall {
    /// 列出实例库不列出的依赖版本目录，与 [`Petalfall::list_instances`] 隐藏的是同一批，按 id 不分大小写升序。
    /// 先以「使用」方式核对游戏目录的数据格式记号，规则同 `list_instances`；游戏目录不存在时交回空列表。
    /// 某个目录的大小算不出来时照实报错。
    pub async fn list_hidden_versions(&self) -> Result<Vec<HiddenVersion>> {
        if self.guard_game_dir(GuardMode::Use).await? == GameDirCheck::Absent {
            return Ok(Vec::new());
        }
        let game_dir = self.game_dir();
        let scan = discover_versions(game_dir).await?;
        let hidden = hidden_base_version_ids(game_dir, &scan).await;
        // 记录读不出来时隐藏判定里本就没有记录这一条（记录里的照常列在实例库），这里同样按空算。
        let recorded = match read_base_versions(game_dir).await {
            Ok(recorded) => recorded,
            Err(err) => {
                let error = error_with_causes(&err);
                tracing::warn!(%error, "依赖版本记录读不出来，依赖版本卡只列记录之外的");
                Vec::new()
            }
        };
        let mut ids: Vec<&String> = hidden.iter().collect();
        ids.sort_by_cached_key(|id| id.to_lowercase());
        let mut listed = Vec::with_capacity(ids.len());
        for id in ids {
            let found = scan.versions.iter().find(|version| &version.id == id);
            let (size_bytes, _) = dir_footprint(&self.layout().version_dir(id)).await?;
            let is_recorded = recorded.iter().any(|name| name == id);
            let blocking = blocking_dependents(game_dir, &scan, id).await;
            listed.push(HiddenVersion {
                id: id.clone(),
                mc_version: found.and_then(|version| identify_mc_version(&version.json).value),
                loaders: found.map_or_else(Vec::new, |version| version.loaders.clone()),
                broken: found.is_none(),
                size_bytes,
                recorded: is_recorded,
                used_by: visible_users(&scan, &hidden, id),
                removable: is_recorded && blocking.is_empty(),
            });
        }
        Ok(listed)
    }

    /// 把依赖版本目录 `versions/<id>` 交给 `disposer`（生产是系统回收站），再从依赖版本记录里去掉这个名字。
    /// 返回目录原先是否存在：不存在时只去掉记录里的名字。
    ///
    /// 动手前重判：id 拼不进路径报 `InvalidId`；不是目录、不在记录里或目录上有实例痕迹报
    /// [`CoreError::NotHiddenVersion`]；有要玩家先处理的继承者报 `HasDependents`；记录读不出来照实报错。
    /// 先以「使用」方式核对游戏目录的数据格式记号，规则同 [`Petalfall::delete_instance_files`]。
    pub async fn delete_hidden_version_files(
        &self,
        id: &str,
        disposer: impl Disposer + 'static,
    ) -> Result<bool> {
        self.guard_game_dir(GuardMode::Use).await?;
        let dir = self.instance_dir(id)?;
        let game_dir = self.game_dir();
        match tokio::fs::metadata(&dir).await {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err(CoreError::NotHiddenVersion { id: id.to_owned() }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                forget_base_versions_in(game_dir, &[id.to_owned()]).await?;
                return Ok(false);
            }
            Err(source) => return Err(petalfall_base::Error::Io { path: dir, source }.into()),
        }
        let recorded = read_base_versions(game_dir).await?;
        if !recorded.iter().any(|name| name == id) || has_instance_traces(&dir).await? {
            return Err(CoreError::NotHiddenVersion { id: id.to_owned() });
        }
        let scan = discover_versions(game_dir).await?;
        ensure_no_dependents(game_dir, &scan, id).await?;
        tracing::info!(id, dir = %dir.display(), "清理依赖版本：移至回收站");
        tokio::task::spawn_blocking(move || disposer.dispose(&dir)).await??;
        forget_departed_base_version(game_dir, id).await;
        Ok(true)
    }
}

/// 沿 `inheritsFrom` 依赖 `id` 的整棵子树里、不在 `hidden` 里的版本：实例库里看得见、靠它运行的实例。
/// 不分大小写判环，口径同 `dependents_in`。
fn visible_users(scan: &VersionScan, hidden: &HashSet<String>, id: &str) -> Vec<String> {
    let mut seen = HashSet::from([id.to_lowercase()]);
    let mut pending = vec![id.to_owned()];
    let mut users = Vec::new();
    while let Some(current) = pending.pop() {
        for dependent in dependents_in(scan, &current) {
            if !seen.insert(dependent.to_lowercase()) {
                continue;
            }
            if !hidden.contains(&dependent) {
                users.push(dependent.clone());
            }
            pending.push(dependent);
        }
    }
    users.sort_by_cached_key(|user| user.to_lowercase());
    users
}
