//! 依赖版本：实例库不列出的依赖版本目录（整合包导入与移动实例落下的原版与加载器版本，以及只给别的版本当基底的
//! 加载器版本）的列表与清理。
//!
//! 列表的每一项带上占用表里此刻在它上面进行的事；清理占 `deleting`，与导入、启动、补全、移动对基底的 inherited
//! 占用互斥，成功后重选原版材质源（被清理的可能正是材质源取用的客户端 jar）。

use petalfall_core::{
    is_safe_instance_id, CoreError, Disposer, HiddenVersion, InstanceError, RecycleBin,
};
use serde::Serialize;
use tauri::{AppHandle, State};

use crate::commands::instances::{
    instance_error, loader_kind_key, InstanceActivity, InstanceLocks, LoaderDto,
};
use crate::commands::CommandError;
use crate::facade::Facade;

/// 实例库不列出的一个依赖版本目录。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HiddenVersionDto {
    pub id: String,
    pub mc_version: Option<String>,
    /// kind 经 `loader_kind_key` 转成前端认的键。
    pub loaders: Vec<LoaderDto>,
    pub broken: bool,
    pub size_bytes: u64,
    pub recorded: bool,
    pub used_by: Vec<String>,
    pub removable: bool,
    /// 此刻在它上面进行的事，取自占用表，含义同实例列表的 activity。
    pub activity: Option<InstanceActivity>,
}

/// 清理一个依赖版本的结果。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DeleteHiddenVersionOutcomeDto {
    /// 目录原先是否存在；不存在时只去掉了记录里的名字。
    pub existed: bool,
}

/// 当前游戏目录里实例库不列出的依赖版本，按 id 不分大小写升序。
#[tauri::command]
pub async fn list_hidden_versions(
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<Vec<HiddenVersionDto>, CommandError> {
    list_hidden_versions_with(&facade, &locks).await
}

pub(crate) async fn list_hidden_versions_with(
    facade: &Facade,
    locks: &InstanceLocks,
) -> Result<Vec<HiddenVersionDto>, CommandError> {
    let snapshot = facade.snapshot().await;
    let listed = snapshot
        .list_hidden_versions()
        .await
        .map_err(instance_error)?;
    // 列的是快照这个游戏目录里的版本：别的目录里同名版本的占用不算它的。
    let locks = locks.in_dir(snapshot.game_dir());
    Ok(listed
        .into_iter()
        .map(|version| {
            let (activity, _) = locks.occupancy(&version.id);
            hidden_version_dto(version, activity)
        })
        .collect())
}

fn hidden_version_dto(
    version: HiddenVersion,
    activity: Option<InstanceActivity>,
) -> HiddenVersionDto {
    // 整个解构：门面加了字段时这里编译不过，免得漏传给界面。
    let HiddenVersion {
        id,
        mc_version,
        loaders,
        broken,
        size_bytes,
        recorded,
        used_by,
        removable,
    } = version;
    HiddenVersionDto {
        id,
        mc_version,
        loaders: loaders
            .into_iter()
            .map(|loader| LoaderDto {
                kind: loader_kind_key(loader.kind),
                version: loader.version,
            })
            .collect(),
        broken,
        size_bytes,
        recorded,
        used_by,
        removable,
        activity,
    }
}

/// 把一个依赖版本目录移至回收站并从依赖版本记录里去掉；成功后重选原版材质源。
#[tauri::command]
pub async fn delete_hidden_version(
    app: AppHandle,
    id: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<DeleteHiddenVersionOutcomeDto, CommandError> {
    let outcome = delete_hidden_version_with(&facade, &locks, &id, RecycleBin).await;
    crate::textures::refresh_on_success(&app, &outcome).await;
    outcome
}

/// 占住 `deleting` 再交给门面重判与清理：导入、启动、补全、移动正以它为基底时报 `instance_busy`；有要玩家先处理的
/// 继承者经 [`instance_error`] 报 `instance_has_dependents`，不落到通用的 `instance_failed`。
pub(crate) async fn delete_hidden_version_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    disposer: impl Disposer + 'static,
) -> Result<DeleteHiddenVersionOutcomeDto, CommandError> {
    // 先于占锁校验：不安全的 id 不该在互斥表里留下一行，报错形状与门面的 InvalidId 相同。
    if !is_safe_instance_id(id) {
        return Err(CoreError::from(InstanceError::InvalidId { id: id.to_owned() }).into());
    }
    let snapshot = facade.snapshot().await;
    let _guard = locks
        .in_dir(snapshot.game_dir())
        .acquire(id, InstanceActivity::Deleting)?;
    let existed = snapshot
        .delete_hidden_version_files(id, disposer)
        .await
        .map_err(instance_error)?;
    Ok(DeleteHiddenVersionOutcomeDto { existed })
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    use petalfall_core::{Petalfall, PetalfallConfig};
    use serde_json::json;

    use super::*;
    use crate::commands::error::code;

    const FABRIC_LOADER: &str = "fabric-loader-0.16.10-1.21.1";

    struct Env {
        dir: tempfile::TempDir,
        facade: Facade,
    }

    impl Env {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let config = PetalfallConfig {
                game_directory: Some(dir.path().join(".minecraft")),
                ..PetalfallConfig::default()
            };
            let petalfall = Petalfall::open(
                config,
                dir.path().to_path_buf(),
                dir.path().join("config.json"),
            )
            .unwrap();
            Self {
                facade: Facade::new(petalfall),
                dir,
            }
        }

        fn game_dir(&self) -> PathBuf {
            self.dir.path().join(".minecraft")
        }

        fn version_dir(&self, id: &str) -> PathBuf {
            self.game_dir().join("versions").join(id)
        }

        /// 写 `versions/<id>/<id>.json`，返回 JSON 的字节数（目录里只有它时就是目录大小）。
        fn version(&self, id: &str, json: &str) -> u64 {
            let dir = self.version_dir(id);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("{id}.json")), json).unwrap();
            json.len() as u64
        }

        fn vanilla(&self, id: &str) -> u64 {
            self.version(
                id,
                &format!(r#"{{"id":"{id}","type":"release","mainClass":"M"}}"#),
            )
        }

        /// 继承 `parent` 的版本，原版实例或整合包实例的样子。
        fn child(&self, id: &str, parent: &str) -> u64 {
            self.version(
                id,
                &format!(
                    r#"{{"id":"{id}","inheritsFrom":"{parent}","type":"release","mainClass":"M"}}"#
                ),
            )
        }

        /// Fabric 安装器落下的加载器版本：继承原版、目录名里带加载器版本号。
        fn fabric_loader(&self) -> u64 {
            self.version(
                FABRIC_LOADER,
                &format!(
                    r#"{{"id":"{FABRIC_LOADER}","inheritsFrom":"1.21.1","type":"release",
                        "mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient",
                        "libraries":[{{"name":"net.fabricmc:fabric-loader:0.16.10"}}]}}"#
                ),
            )
        }

        fn record_path(&self) -> PathBuf {
            self.game_dir()
                .join(concat!(".", petalfall_base::app_slug!()))
                .join("base-versions.json")
        }

        fn record(&self, ids: &[&str]) {
            let path = self.record_path();
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, json!({ "versions": ids }).to_string()).unwrap();
        }

        /// 依赖版本记录里的名字，按字母序。
        fn recorded(&self) -> Vec<String> {
            let text = std::fs::read_to_string(self.record_path()).unwrap();
            let record: serde_json::Value = serde_json::from_str(&text).unwrap();
            let mut ids: Vec<String> = serde_json::from_value(record["versions"].clone()).unwrap();
            ids.sort();
            ids
        }
    }

    /// 测试里不往用户回收站塞东西：记下交来的目录，再直接删掉。
    #[derive(Clone, Default)]
    struct Remove(Arc<Mutex<Vec<PathBuf>>>);

    impl Remove {
        fn disposed(&self) -> Vec<PathBuf> {
            self.0.lock().unwrap().clone()
        }
    }

    impl Disposer for Remove {
        fn dispose(&self, dir: &Path) -> Result<(), InstanceError> {
            self.0.lock().unwrap().push(dir.to_path_buf());
            std::fs::remove_dir_all(dir).map_err(|source| InstanceError::Io {
                path: dir.to_path_buf(),
                source,
            })
        }
    }

    fn ids(list: &[HiddenVersionDto]) -> Vec<&str> {
        list.iter().map(|version| version.id.as_str()).collect()
    }

    /// 列表把门面的结果原样转给界面：加载器转成前端认的键，没人占着时 activity 为空。清理交给 disposer、去掉
    /// 记录里的名字，再列时不在；已经不在的再清一次只报目录原先不在。
    #[tokio::test]
    async fn listing_converts_fields_and_cleaning_disposes_and_forgets() {
        let env = Env::new();
        let vanilla = env.vanilla("1.21.1");
        env.child("生存", "1.21.1");
        let loader = env.fabric_loader();
        let half = env.version_dir("1.20.4");
        std::fs::create_dir_all(&half).unwrap();
        std::fs::write(half.join("1.20.4.jar"), b"jar!!").unwrap();
        env.record(&["1.21.1", FABRIC_LOADER, "1.20.4"]);
        let locks = InstanceLocks::default();

        let list = list_hidden_versions_with(&env.facade, &locks)
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(&list).unwrap(),
            json!([
                {
                    "id": "1.20.4", "mc_version": null, "loaders": [], "broken": true,
                    "size_bytes": 5, "recorded": true, "used_by": [], "removable": true,
                    "activity": null,
                },
                {
                    "id": "1.21.1", "mc_version": "1.21.1", "loaders": [], "broken": false,
                    "size_bytes": vanilla, "recorded": true, "used_by": ["生存"], "removable": false,
                    "activity": null,
                },
                {
                    "id": FABRIC_LOADER, "mc_version": "1.21.1",
                    "loaders": [{ "kind": "fabric", "version": "0.16.10" }], "broken": false,
                    "size_bytes": loader, "recorded": true, "used_by": [], "removable": true,
                    "activity": null,
                },
            ])
        );

        let disposer = Remove::default();
        let outcome =
            delete_hidden_version_with(&env.facade, &locks, FABRIC_LOADER, disposer.clone())
                .await
                .unwrap();
        assert_eq!(outcome, DeleteHiddenVersionOutcomeDto { existed: true });
        assert_eq!(disposer.disposed(), vec![env.version_dir(FABRIC_LOADER)]);
        assert!(!env.version_dir(FABRIC_LOADER).exists());
        assert_eq!(
            env.recorded(),
            vec!["1.20.4".to_owned(), "1.21.1".to_owned()]
        );
        assert_eq!(locks.activity(FABRIC_LOADER), None, "清理结束后放开占用");

        let list = list_hidden_versions_with(&env.facade, &locks)
            .await
            .unwrap();
        assert_eq!(ids(&list), vec!["1.20.4", "1.21.1"]);

        let again =
            delete_hidden_version_with(&env.facade, &locks, FABRIC_LOADER, disposer.clone())
                .await
                .unwrap();
        assert_eq!(again, DeleteHiddenVersionOutcomeDto { existed: false });
        assert_eq!(disposer.disposed().len(), 1, "目录不在时不再交给 disposer");
    }

    /// 导入（启动、补全、移动同理）以 inherited 占着的依赖版本：列表里带上这件事；清理报 `instance_busy` 并说清
    /// 是谁在用，目录与记录都不动。占用放开后照常能清。
    #[tokio::test]
    async fn a_base_held_by_an_import_is_reported_busy_and_kept() {
        let env = Env::new();
        env.vanilla("1.21.1");
        env.record(&["1.21.1"]);
        let locks = InstanceLocks::default();
        let import = locks
            .in_dir(&env.game_dir())
            .acquire_with_bases(
                "整合包",
                InstanceActivity::Installing,
                &["1.21.1".to_owned()],
            )
            .unwrap();

        let list = list_hidden_versions_with(&env.facade, &locks)
            .await
            .unwrap();
        assert_eq!(ids(&list), vec!["1.21.1"]);
        assert_eq!(list[0].activity, Some(InstanceActivity::Inherited));
        assert!(list[0].removable, "能不能清由界面另看 activity");

        let disposer = Remove::default();
        let err = delete_hidden_version_with(&env.facade, &locks, "1.21.1", disposer.clone())
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INSTANCE_BUSY);
        assert_eq!(
            err.detail.unwrap(),
            json!({ "id": "1.21.1", "activity": "inherited", "used_by": "整合包" })
        );
        assert!(env.version_dir("1.21.1").is_dir());
        assert_eq!(env.recorded(), vec!["1.21.1".to_owned()]);
        assert!(disposer.disposed().is_empty());

        drop(import);
        let list = list_hidden_versions_with(&env.facade, &locks)
            .await
            .unwrap();
        assert_eq!(list[0].activity, None);
        let outcome = delete_hidden_version_with(&env.facade, &locks, "1.21.1", disposer.clone())
            .await
            .unwrap();
        assert!(outcome.existed);
        assert!(!env.version_dir("1.21.1").exists());
    }

    /// 别的游戏目录里同名版本的占用不算这个目录里的。
    #[tokio::test]
    async fn occupancy_in_another_game_dir_is_not_listed() {
        let env = Env::new();
        env.vanilla("1.21.1");
        env.record(&["1.21.1"]);
        let locks = InstanceLocks::default();
        let _elsewhere = locks
            .in_dir(&env.dir.path().join("另一个"))
            .acquire_with_bases(
                "整合包",
                InstanceActivity::Installing,
                &["1.21.1".to_owned()],
            )
            .unwrap();

        let list = list_hidden_versions_with(&env.facade, &locks)
            .await
            .unwrap();
        assert_eq!(list[0].activity, None);
    }

    /// 实例库里看得见的实例继承着它：报 `instance_has_dependents` 并列出继承者，目录与记录都不动。
    #[tokio::test]
    async fn a_base_with_visible_dependents_is_refused() {
        let env = Env::new();
        env.vanilla("1.21.1");
        env.child("生存", "1.21.1");
        env.record(&["1.21.1"]);
        let locks = InstanceLocks::default();

        let disposer = Remove::default();
        let err = delete_hidden_version_with(&env.facade, &locks, "1.21.1", disposer.clone())
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INSTANCE_HAS_DEPENDENTS);
        assert_eq!(
            err.detail.unwrap(),
            json!({ "id": "1.21.1", "dependents": ["生存"] })
        );
        assert!(env.version_dir("1.21.1").is_dir());
        assert_eq!(env.recorded(), vec!["1.21.1".to_owned()]);
        assert!(disposer.disposed().is_empty());
        assert_eq!(locks.activity("1.21.1"), None);
    }

    /// 不在记录里的加载器版本（别的启动器装的，只给别的版本当基底）只列不删：报 `invalid_argument`，
    /// detail 的 reason 为 `not_hidden_version`，目录不动。
    #[tokio::test]
    async fn an_unrecorded_loader_version_is_listed_but_not_cleaned() {
        let env = Env::new();
        env.vanilla("1.21.1");
        env.fabric_loader();
        env.child("整合", FABRIC_LOADER);
        let locks = InstanceLocks::default();

        let list = list_hidden_versions_with(&env.facade, &locks)
            .await
            .unwrap();
        assert_eq!(ids(&list), vec![FABRIC_LOADER]);
        assert!(!list[0].recorded);
        assert!(!list[0].removable);
        assert_eq!(list[0].used_by, vec!["整合".to_owned()]);

        let disposer = Remove::default();
        let err = delete_hidden_version_with(&env.facade, &locks, FABRIC_LOADER, disposer.clone())
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        assert_eq!(
            err.detail.unwrap(),
            json!({ "field": "id", "reason": "not_hidden_version", "id": FABRIC_LOADER })
        );
        assert!(env.version_dir(FABRIC_LOADER).is_dir());
        assert!(disposer.disposed().is_empty());
    }

    /// 拼不进路径的 id 在占锁之前就拒绝，报错形状同门面的 InvalidId，占用表里没有它。
    #[tokio::test]
    async fn an_unsafe_id_is_refused_before_locking() {
        let env = Env::new();
        let locks = InstanceLocks::default();

        let err = delete_hidden_version_with(&env.facade, &locks, "../x", Remove::default())
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        let detail = err.detail.unwrap();
        assert_eq!(
            (&detail["field"], &detail["reason"], &detail["id"]),
            (&json!("id"), &json!("unsafe_id"), &json!("../x"))
        );
        assert_eq!(locks.activity("../x"), None);
        assert!(locks.holding(InstanceActivity::Deleting).is_empty());
    }
}
