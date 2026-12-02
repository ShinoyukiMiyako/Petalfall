//! 启动器提供给插件系统的几样东西。由外壳实现（app/src-tauri/src/plugin_host.rs），测试用假实现。
//!
//! 与 [`crate::host::HostServices`] 方向相反：那边是运行时把插件发出的调用交出去，这边是插件系统向启动器取数据、
//! 推事件。新增方法之前先对照「永远不给」的名单（[`crate::permission::NEVER_GRANTED`]）：不给令牌、路径、账户、
//! 日志原文与任何写实例文件的能力。实例私有键值目录是例外，它只交给插件系统自己读写，不交给插件。

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;

use petalfall_base::proxy::ProxySetting;

use crate::host::{InstanceDetail, InstanceInfo};
use crate::model::PluginEvent;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait LauncherServices: Send + Sync + 'static {
    /// 当前游戏目录下的实例概况。不带路径、账户与设置。
    fn list_instances(&self) -> BoxFuture<'_, Result<Vec<InstanceInfo>, LauncherError>>;
    /// 单个实例的概况加 Mod 列表；实例不存在为 None。
    fn instance_detail<'a>(
        &'a self,
        id: &'a str,
    ) -> BoxFuture<'a, Result<Option<InstanceDetail>, LauncherError>>;
    /// 插件在这个实例上的私有键值目录 `<实例>/.petalfall/plugins`；id 不合法或实例不存在为 None。不保证目录已存在。
    fn instance_store_dir<'a>(
        &'a self,
        id: &'a str,
    ) -> BoxFuture<'a, Result<Option<PathBuf>, LauncherError>>;
    /// 推给前端（`petalfall://plugin`）。限流与过滤由插件系统做完再交来。
    fn emit(&self, event: PluginEvent);
    /// 当前的联网代理设置，每次联网前取一次。
    fn proxy_setting(&self) -> ProxySetting;
}

/// 启动器一侧的失败，带完整的原因链文字。
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct LauncherError(pub String);
