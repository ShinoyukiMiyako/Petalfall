//! 启动器提供给插件系统的几样东西。由外壳实现（app/src-tauri/src/plugin_host.rs），测试用假实现。
//!
//! 与 [`crate::host::HostServices`] 方向相反：那边是运行时把插件发出的调用交出去，这边是插件系统向启动器取数据、
//! 推事件。新增方法之前先对照「永远不给」的名单（[`crate::permission::NEVER_GRANTED`]）：不给令牌、路径、账户、
//! 日志原文与任何写实例文件的能力。实例私有键值目录是例外，它只交给插件系统自己读写，不交给插件。

use std::any::Any;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;

use petalfall_base::proxy::ProxySetting;

use crate::host::{InstanceDetail, InstanceInfo};
use crate::model::PluginEvent;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 从 `<实例>/.petalfall/plugins` 推回 `<实例>` 目录，供无宿主锁路径同样核对实例根目录仍存在。
fn infer_instance_root(dir: &Path) -> Option<PathBuf> {
    let plugins = dir.file_name()?.to_str()?;
    let meta = dir.parent()?;
    let meta_name = meta.file_name()?.to_str()?;
    if plugins == "plugins" && meta_name == ".petalfall" {
        meta.parent().map(Path::to_path_buf)
    } else {
        None
    }
}

/// 持有实例级互斥锁的私有键值目录租约：存活期间阻止该实例并发删除、改名或移动，丢弃时自动放锁。
pub struct InstanceStoreLease {
    dir: PathBuf,
    instance_root: Option<PathBuf>,
    _guard: Option<Box<dyn Any + Send + Sync>>,
}

impl InstanceStoreLease {
    /// 不带宿主互斥锁的租约，供默认实现与轻量测试假实现使用。
    pub fn unlocked(dir: PathBuf) -> Self {
        let instance_root = infer_instance_root(&dir);
        Self {
            dir,
            instance_root,
            _guard: None,
        }
    }

    /// 带实例根目录与实例级互斥守卫的租约；租约丢弃时释放守卫。
    pub fn with_guard<G: Send + Sync + 'static>(
        instance_root: PathBuf,
        dir: PathBuf,
        guard: G,
    ) -> Self {
        Self {
            dir,
            instance_root: Some(instance_root),
            _guard: Some(Box::new(guard)),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn instance_root(&self) -> Option<&Path> {
        self.instance_root.as_deref()
    }
}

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
    /// 占住实例互斥锁并返回该实例的私有键值目录租约；id 不合法或实例不存在为 None。
    /// 租约存活期间阻止并发删除、改名与移动；默认实现退回 [`Self::instance_store_dir`]。
    fn lock_instance_store<'a>(
        &'a self,
        id: &'a str,
    ) -> BoxFuture<'a, Result<Option<InstanceStoreLease>, LauncherError>> {
        Box::pin(async move {
            Ok(self
                .instance_store_dir(id)
                .await?
                .map(InstanceStoreLease::unlocked))
        })
    }
    /// 推给前端（`petalfall://plugin`）。限流与过滤由插件系统做完再交来。
    fn emit(&self, event: PluginEvent);
    /// 当前的联网代理设置，每次联网前取一次。
    fn proxy_setting(&self) -> ProxySetting;
}

/// 启动器一侧的失败，带完整的原因链文字。
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct LauncherError(pub String);
