//! 依赖版本目录的列表与清理。实例库不列出的依赖版本（判据见 `crate::instances::hide_base_versions`）在设置页
//! 「游戏」分区列出占用与使用者；启动器自己落下、没有实例在用的可以移至回收站。

use std::collections::HashSet;
use std::path::Path;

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
    /// 可以清理：在记录里，且没有要玩家先处理的继承者（`blocking_dependents` 为空），见 `is_removable`。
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
            listed.push(HiddenVersion {
                id: id.clone(),
                mc_version: found.and_then(|version| identify_mc_version(&version.json).value),
                loaders: found.map_or_else(Vec::new, |version| version.loaders.clone()),
                broken: found.is_none(),
                size_bytes,
                recorded: recorded.iter().any(|name| name == id),
                used_by: visible_users(&scan, &hidden, id),
                removable: is_removable(game_dir, &scan, &recorded, id).await,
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

/// 依赖版本卡能不能清理隐藏的版本 `id`：在依赖版本记录里（`recorded`，读不出来时传空），且没有要玩家先处理的
/// 继承者（`blocking_dependents` 为空）。磁盘占用卡按同一判定指出推不出用到哪些文件的依赖版本去哪里处理。
pub(crate) async fn is_removable(
    game_dir: &Path,
    scan: &VersionScan,
    recorded: &[String],
    id: &str,
) -> bool {
    recorded.iter().any(|name| name == id)
        && blocking_dependents(game_dir, scan, id).await.is_empty()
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

#[cfg(test)]
mod tests {
    use std::path::Path;

    use petalfall_instance::PETALFALL_META_DIR;
    use petalfall_version::LoaderKind;

    use super::*;
    use crate::InstanceError;
    use crate::instances::tests::{
        RecordingDisposer, petalfall_at, vanilla_json, write_base_record, write_version,
    };

    const NEOFORGE: &str = "neoforge-21.1.265";

    /// NeoForge 安装器写的版本 JSON：版本号在启动参数里。整合包实例的版本 JSON 是它的副本，只改了 `id`。
    fn neoforge_json(id: &str, parent: &str) -> String {
        format!(
            r#"{{"id":"{id}","inheritsFrom":"{parent}","type":"release",
                "mainClass":"cpw.mods.bootstraplauncher.BootstrapLauncher",
                "arguments":{{"game":["--fml.neoForgeVersion","21.1.265"],"jvm":[]}},
                "libraries":[{{"name":"net.neoforged:bus:8.0.5"}}]}}"#
        )
    }

    /// 只写 `inheritsFrom` 的版本 JSON：玩家叠在别的版本上建的实例。
    fn stacked_json(id: &str, parent: &str) -> String {
        format!(r#"{{"id":"{id}","inheritsFrom":"{parent}","type":"release"}}"#)
    }

    fn neoforge_loader() -> Vec<LoaderInfo> {
        vec![LoaderInfo {
            kind: LoaderKind::NeoForge,
            version: Some("21.1.265".to_owned()),
        }]
    }

    const VANILLA_JAR: usize = 64;
    const HALF_JAR: usize = 10;

    /// 导入 NeoForge 整合包之后的游戏目录：原版（带客户端 jar）与加载器版本是导入落下的，整合包实例继承原版、不
    /// 继承加载器目录。记录里另有一个只剩 jar、没有版本 JSON 的半截目录，和一个被当实例玩过（有存档）的目录。
    fn imported_pack(game: &Path) {
        let vanilla = write_version(game, "1.21.1", &vanilla_json("1.21.1"));
        std::fs::write(vanilla.join("1.21.1.jar"), [0u8; VANILLA_JAR]).unwrap();
        write_version(game, NEOFORGE, &neoforge_json(NEOFORGE, "1.21.1"));
        write_version(game, "周末整合包", &neoforge_json("周末整合包", "1.21.1"));
        let half = game.join("versions").join("1.20.1");
        std::fs::create_dir_all(&half).unwrap();
        std::fs::write(half.join("1.20.1.jar"), [0u8; HALF_JAR]).unwrap();
        let played = write_version(game, "玩过的", &vanilla_json("玩过的"));
        std::fs::create_dir_all(played.join("saves").join("生存")).unwrap();
        write_base_record(game, &["1.21.1", NEOFORGE, "1.20.1", "玩过的"]);
    }

    async fn hidden_ids(petalfall: &Petalfall) -> Vec<String> {
        let list = petalfall.list_hidden_versions().await.unwrap();
        list.into_iter().map(|hidden| hidden.id).collect()
    }

    /// 导入整合包后：原版被整合包实例继承，列出使用者、不可清理；加载器目录没人继承，可清理；缺版本 JSON 的半截
    /// 目录标成不完整，可清理；目录上有存档的照常在实例库里，不列。
    #[tokio::test]
    async fn imported_pack_lists_its_vanilla_as_used_and_its_loader_as_removable() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let game = petalfall.game_dir().to_path_buf();
        imported_pack(&game);

        let listed = petalfall.list_hidden_versions().await.unwrap();

        assert_eq!(
            listed,
            [
                HiddenVersion {
                    id: "1.20.1".to_owned(),
                    mc_version: None,
                    loaders: Vec::new(),
                    broken: true,
                    size_bytes: HALF_JAR as u64,
                    recorded: true,
                    used_by: Vec::new(),
                    removable: true,
                },
                HiddenVersion {
                    id: "1.21.1".to_owned(),
                    mc_version: Some("1.21.1".to_owned()),
                    loaders: Vec::new(),
                    broken: false,
                    size_bytes: (vanilla_json("1.21.1").len() + VANILLA_JAR) as u64,
                    recorded: true,
                    used_by: vec!["周末整合包".to_owned()],
                    removable: false,
                },
                HiddenVersion {
                    id: NEOFORGE.to_owned(),
                    mc_version: Some("1.21.1".to_owned()),
                    loaders: neoforge_loader(),
                    broken: false,
                    size_bytes: neoforge_json(NEOFORGE, "1.21.1").len() as u64,
                    recorded: true,
                    used_by: Vec::new(),
                    removable: true,
                },
            ]
        );
        let library: Vec<String> = petalfall
            .list_instances()
            .await
            .unwrap()
            .into_iter()
            .map(|instance| instance.id)
            .collect();
        assert_eq!(library, ["周末整合包", "玩过的"]);
    }

    /// 别的启动器装的加载器版本（不在记录里、被玩家的实例继承着）实例库不列，这里列出、标成不在记录里，不可清理，
    /// 清理调用也拒绝，目录不动。它继承的原版是玩家的，在实例库里，不列。
    #[tokio::test]
    async fn loader_versions_outside_the_record_are_listed_but_not_cleaned() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let game = petalfall.game_dir().to_path_buf();
        write_version(&game, "1.21.1", &vanilla_json("1.21.1"));
        let natural = write_version(&game, NEOFORGE, &neoforge_json(NEOFORGE, "1.21.1"));
        write_version(&game, "光影叠加", &stacked_json("光影叠加", NEOFORGE));

        let listed = petalfall.list_hidden_versions().await.unwrap();

        assert_eq!(
            listed,
            [HiddenVersion {
                id: NEOFORGE.to_owned(),
                mc_version: Some("1.21.1".to_owned()),
                loaders: neoforge_loader(),
                broken: false,
                size_bytes: neoforge_json(NEOFORGE, "1.21.1").len() as u64,
                recorded: false,
                used_by: vec!["光影叠加".to_owned()],
                removable: false,
            }]
        );
        let err = petalfall
            .delete_hidden_version_files(NEOFORGE, RecordingDisposer::default())
            .await
            .unwrap_err();
        assert!(
            matches!(&err, CoreError::NotHiddenVersion { id } if id == NEOFORGE),
            "{err:?}"
        );
        assert!(natural.join(format!("{NEOFORGE}.json")).is_file());
    }

    /// 可见实例经一层隐藏的加载器版本继承原版时，原版的使用者里也有它。`inheritsFrom` 的大小写与目录名不同照样
    /// 算；使用者按 id 不分大小写排。
    #[tokio::test]
    async fn listed_instances_reached_through_a_hidden_layer_count_as_users() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let game = petalfall.game_dir().to_path_buf();
        write_version(&game, "1.21.1", &vanilla_json("1.21.1"));
        write_version(&game, NEOFORGE, &neoforge_json(NEOFORGE, "1.21.1"));
        write_version(&game, "Zeta", &stacked_json("Zeta", NEOFORGE));
        write_version(&game, "alpha", &stacked_json("alpha", "NeoForge-21.1.265"));
        write_base_record(&game, &["1.21.1", NEOFORGE]);

        let listed = petalfall.list_hidden_versions().await.unwrap();

        let users: Vec<(&str, &[String], bool)> = listed
            .iter()
            .map(|hidden| {
                (
                    hidden.id.as_str(),
                    hidden.used_by.as_slice(),
                    hidden.removable,
                )
            })
            .collect();
        let both = ["alpha".to_owned(), "Zeta".to_owned()];
        assert_eq!(
            users,
            [("1.21.1", &both[..], false), (NEOFORGE, &both[..], false)]
        );
    }

    /// 游戏目录还不存在时没有可列的，也不因为列一下就把目录建出来。
    #[tokio::test]
    async fn absent_game_dir_lists_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());

        assert!(petalfall.list_hidden_versions().await.unwrap().is_empty());
        assert!(!petalfall.game_dir().exists());
    }

    /// 可清理的交给回收站、从记录里去掉，再列时不在；缺版本 JSON 的半截目录同样清得掉。整合包实例删掉之后，原版
    /// 没人用了，也清得掉。
    #[tokio::test]
    async fn removable_versions_go_to_the_disposer_and_leave_the_record() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let game = petalfall.game_dir().to_path_buf();
        imported_pack(&game);
        let versions = game.join("versions");

        for id in [NEOFORGE, "1.20.1"] {
            let existed = petalfall
                .delete_hidden_version_files(id, RecordingDisposer::default())
                .await
                .unwrap();
            assert!(existed, "{id}");
            assert!(!versions.join(id).exists(), "{id}");
        }
        assert_eq!(
            read_base_versions(&game).await.unwrap(),
            ["1.21.1", "玩过的"]
        );
        assert_eq!(hidden_ids(&petalfall).await, ["1.21.1"]);

        std::fs::remove_dir_all(versions.join("周末整合包")).unwrap();
        let listed = petalfall.list_hidden_versions().await.unwrap();
        assert!(
            listed[0].used_by.is_empty() && listed[0].removable,
            "{listed:?}"
        );
        let existed = petalfall
            .delete_hidden_version_files("1.21.1", RecordingDisposer::default())
            .await
            .unwrap();
        assert!(existed);
        assert!(!versions.join("1.21.1").exists());
        assert_eq!(read_base_versions(&game).await.unwrap(), ["玩过的"]);
        assert!(hidden_ids(&petalfall).await.is_empty());
    }

    /// 原版还托着实例库里的整合包实例：报有继承者、点出是谁，目录与记录都不动。
    #[tokio::test]
    async fn a_version_a_listed_instance_runs_on_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let game = petalfall.game_dir().to_path_buf();
        imported_pack(&game);

        let err = petalfall
            .delete_hidden_version_files("1.21.1", RecordingDisposer::default())
            .await
            .unwrap_err();

        assert!(
            matches!(
                &err,
                CoreError::Instance(InstanceError::HasDependents { id, dependents })
                    if id == "1.21.1" && dependents == &["周末整合包".to_owned()]
            ),
            "{err:?}"
        );
        assert!(game.join("versions/1.21.1/1.21.1.json").is_file());
        assert_eq!(
            read_base_versions(&game).await.unwrap(),
            ["1.21.1", NEOFORGE, "1.20.1", "玩过的"]
        );
    }

    /// 不在记录里的（玩家自己的实例）与记录里却有存档的，都不是可清理的依赖版本，目录与记录都不动。
    #[tokio::test]
    async fn versions_outside_the_record_or_with_instance_traces_are_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let game = petalfall.game_dir().to_path_buf();
        imported_pack(&game);

        for id in ["周末整合包", "玩过的"] {
            let err = petalfall
                .delete_hidden_version_files(id, RecordingDisposer::default())
                .await
                .unwrap_err();
            assert!(
                matches!(&err, CoreError::NotHiddenVersion { id: refused } if refused == id),
                "{id}: {err:?}"
            );
            assert!(
                game.join("versions")
                    .join(id)
                    .join(format!("{id}.json"))
                    .is_file(),
                "{id}"
            );
        }
        assert_eq!(
            read_base_versions(&game).await.unwrap(),
            ["1.21.1", NEOFORGE, "1.20.1", "玩过的"]
        );
    }

    /// 目录已经不在（在启动器之外删掉了）：交回 false，只从记录里去掉这个名字。
    #[tokio::test]
    async fn missing_directory_only_drops_the_name_from_the_record() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let game = petalfall.game_dir().to_path_buf();
        write_version(&game, "1.21.1", &vanilla_json("1.21.1"));
        write_base_record(&game, &["1.21.1", "早没了"]);

        let existed = petalfall
            .delete_hidden_version_files("早没了", RecordingDisposer::default())
            .await
            .unwrap();

        assert!(!existed);
        assert_eq!(read_base_versions(&game).await.unwrap(), ["1.21.1"]);
        assert!(game.join("versions/1.21.1/1.21.1.json").is_file());
    }

    /// 记录读不懂时确认不了目录是启动器落下的：照实报错，目录与记录文件都不动。
    #[tokio::test]
    async fn unreadable_record_refuses_and_leaves_everything() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let game = petalfall.game_dir().to_path_buf();
        write_version(&game, "1.21.1", &vanilla_json("1.21.1"));
        let loader = write_version(&game, NEOFORGE, &neoforge_json(NEOFORGE, "1.21.1"));
        let record = game.join(PETALFALL_META_DIR).join("base-versions.json");
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        std::fs::write(&record, "{oops").unwrap();

        let err = petalfall
            .delete_hidden_version_files(NEOFORGE, RecordingDisposer::default())
            .await
            .unwrap_err();

        assert!(
            matches!(&err, CoreError::JsonFileInvalid { path, .. } if path == &record),
            "{err:?}"
        );
        assert!(loader.join(format!("{NEOFORGE}.json")).is_file());
        assert_eq!(std::fs::read_to_string(&record).unwrap(), "{oops");
    }

    /// id 拼不进 `versions/` 下的路径：报 id 不合法，什么都不碰，`versions/` 外同名的目录也还在。
    #[tokio::test]
    async fn id_that_escapes_the_versions_dir_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let game = petalfall.game_dir().to_path_buf();
        let outside = game.join("外面");
        std::fs::create_dir_all(&outside).unwrap();
        write_base_record(&game, &["../外面"]);

        let err = petalfall
            .delete_hidden_version_files("../外面", RecordingDisposer::default())
            .await
            .unwrap_err();

        assert!(
            matches!(
                &err,
                CoreError::Instance(InstanceError::InvalidId { id }) if id == "../外面"
            ),
            "{err:?}"
        );
        assert!(outside.is_dir());
        assert_eq!(read_base_versions(&game).await.unwrap(), ["../外面"]);
    }
}
