//! 插件系统向启动器要的几样东西：实例概况与插件私有键值目录经门面快照取（不长时间持门面锁），
//! 事件经 [`PLUGIN_EVENT`] 推给前端，代理设置取门面当前的那份。

use std::path::PathBuf;

use petalfall_base::proxy::ProxySetting;
use petalfall_core::plugin::launcher::InstanceStoreLease;
use petalfall_core::plugin::{
    BoxFuture, InstanceDetail, InstanceInfo, LauncherError, LauncherServices, PluginEvent,
};
use petalfall_core::{CoreError, InstanceError};
use tauri::{AppHandle, Manager};

use crate::commands::instances::{InstanceActivity, InstanceLocks};
use crate::events;
use crate::facade::Facade;

/// 插件系统推给前端的事件，负载是 [`PluginEvent`]。
pub const PLUGIN_EVENT: &str = "petalfall://plugin";

pub struct ShellPluginHost {
    app: AppHandle,
}

impl ShellPluginHost {
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

fn launcher_error(err: CoreError) -> LauncherError {
    LauncherError(petalfall_base::error_with_causes(&err))
}

/// 占住实例级互斥锁（`Modifying`，与删除、改名、移动互斥）后再核对实例目录存在并返回租约，
/// 租约由插件存储层持有直到读写落盘完成。
async fn lock_instance_store_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
) -> Result<Option<InstanceStoreLease>, LauncherError> {
    let petalfall = facade.snapshot().await;
    if let Err(err) = petalfall.instance_dir(id) {
        return match err {
            CoreError::Instance(InstanceError::InvalidId { .. }) => Ok(None),
            other => Err(launcher_error(other)),
        };
    }
    let guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)
        .map_err(|err| LauncherError(err.message))?;
    match petalfall
        .plugin_instance_store_paths(id)
        .await
        .map_err(launcher_error)?
    {
        Some((root, store)) => Ok(Some(InstanceStoreLease::with_guard(root, store, guard))),
        None => Ok(None),
    }
}

impl LauncherServices for ShellPluginHost {
    fn list_instances(&self) -> BoxFuture<'_, Result<Vec<InstanceInfo>, LauncherError>> {
        Box::pin(async move {
            let petalfall = self.app.state::<Facade>().snapshot().await;
            petalfall.plugin_instances().await.map_err(launcher_error)
        })
    }

    fn instance_detail<'a>(
        &'a self,
        id: &'a str,
    ) -> BoxFuture<'a, Result<Option<InstanceDetail>, LauncherError>> {
        Box::pin(async move {
            let petalfall = self.app.state::<Facade>().snapshot().await;
            petalfall
                .plugin_instance_detail(id)
                .await
                .map_err(launcher_error)
        })
    }

    fn instance_store_dir<'a>(
        &'a self,
        id: &'a str,
    ) -> BoxFuture<'a, Result<Option<PathBuf>, LauncherError>> {
        Box::pin(async move {
            let petalfall = self.app.state::<Facade>().snapshot().await;
            petalfall
                .plugin_instance_store_dir(id)
                .await
                .map_err(launcher_error)
        })
    }

    fn lock_instance_store<'a>(
        &'a self,
        id: &'a str,
    ) -> BoxFuture<'a, Result<Option<InstanceStoreLease>, LauncherError>> {
        Box::pin(async move {
            let facade = self.app.state::<Facade>();
            let locks = self.app.state::<InstanceLocks>();
            lock_instance_store_with(&facade, &locks, id).await
        })
    }

    fn emit(&self, event: PluginEvent) {
        events::emit(&self.app, PLUGIN_EVENT, event);
    }

    fn proxy_setting(&self) -> ProxySetting {
        self.app.state::<Facade>().proxy_setting()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 前端按同一个事件名订阅；两边各写一份，改了一边这里就失败。运行时读文件而不是 include_str!：
    /// 前端文件不在时这里报清楚缺什么，而不是让整个测试目标编译不过。
    #[test]
    fn front_end_subscribes_to_the_same_plugin_event() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../src/ipc/plugins.ts");
        let ts = std::fs::read_to_string(path)
            .unwrap_or_else(|err| panic!("读不了前端的插件命令封装 {path}：{err}"));
        assert!(
            ts.contains(&format!("export const PLUGIN_EVENT = \"{PLUGIN_EVENT}\";")),
            "app/src/ipc/plugins.ts 里的事件名与后端不一致"
        );
    }

    #[tokio::test]
    async fn instance_store_lease_uses_instance_locks_against_delete_rename_and_move() {
        let dir = tempfile::tempdir().unwrap();
        let petalfall = petalfall_core::Petalfall::open(
            petalfall_core::PetalfallConfig::default(),
            dir.path().to_path_buf(),
            dir.path().join("config.json"),
        )
        .unwrap();
        let game_dir = petalfall.game_dir().to_path_buf();
        let instance_dir = game_dir.join("versions").join("A");
        std::fs::create_dir_all(&instance_dir).unwrap();
        let facade = Facade::new(petalfall);
        let locks = InstanceLocks::default();

        // 1. 实例正在删除、改名或移动时，插件拿不到实例存储租约。
        for activity in [
            InstanceActivity::Deleting,
            InstanceActivity::Renaming,
            InstanceActivity::Moving,
        ] {
            let _busy = locks.in_dir(&game_dir).acquire("A", activity).unwrap();
            let err = lock_instance_store_with(&facade, &locks, "A")
                .await
                .err()
                .expect("互斥活动进行中应拒绝租约");
            assert!(!err.0.is_empty());
        }

        // 2. 插件持有实例存储租约期间，并发删除、改名、移动均被 InstanceLocks 挡住。
        let lease = lock_instance_store_with(&facade, &locks, "A")
            .await
            .unwrap()
            .expect("空闲时应拿到实例存储租约");
        assert_eq!(lease.instance_root(), Some(instance_dir.as_path()));
        for activity in [
            InstanceActivity::Deleting,
            InstanceActivity::Renaming,
            InstanceActivity::Moving,
        ] {
            assert!(
                locks.in_dir(&game_dir).acquire("A", activity).is_err(),
                "持有插件实例存储租约期间不应允许并发 {activity:?}"
            );
        }

        // 3. 放掉租约后删除可正常占锁；删除目录后再取租约返回 None。
        drop(lease);
        let deleting = locks
            .in_dir(&game_dir)
            .acquire("A", InstanceActivity::Deleting)
            .unwrap();
        std::fs::remove_dir_all(&instance_dir).unwrap();
        drop(deleting);
        assert!(
            lock_instance_store_with(&facade, &locks, "A")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            lock_instance_store_with(&facade, &locks, "../escape")
                .await
                .unwrap()
                .is_none()
        );
    }
}
