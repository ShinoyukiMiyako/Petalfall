//! 插件系统向启动器要的几样东西：实例概况与插件私有键值目录经门面快照取（不长时间持门面锁），
//! 事件经 [`PLUGIN_EVENT`] 推给前端，代理设置取门面当前的那份。

use std::path::PathBuf;

use petalfall_base::proxy::ProxySetting;
use petalfall_core::plugin::{
    BoxFuture, InstanceDetail, InstanceInfo, LauncherError, LauncherServices, PluginEvent,
};
use petalfall_core::CoreError;
use tauri::{AppHandle, Manager};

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
}
