//! 排查的编排：查前提、建副本、扫副本里的 Mod 建计划，逐轮改启停、试跑、判定，最后删副本工作目录、交回报告。
//!
//! 取消与出错时都先结束试跑中的游戏、删掉副本工作目录，再交出取消或原错误；各轮日志留到下次排查开始或落樱下次
//! 打开时删除。

use super::{BisectEventSink, BisectOptions, BisectReport};
use crate::facade::Petalfall;
use crate::launch::LaunchFailed;

impl Petalfall {
    /// 崩溃排查（见 [`crate::bisect`]）。取消经快照上挂的令牌：试跑中的游戏被结束、副本工作目录删掉后以取消返回。
    /// 实例不存在报 `VersionNotInstalled`；没装加载器或没有启用的 Mod 报 `BisectUnsupported`；放不下副本报
    /// `BisectNoSpace`；某一轮起不来时原样交出那次启动失败。占用槽与实例锁由调用方负责。
    pub async fn crash_bisect(
        &self,
        version_id: &str,
        events: &BisectEventSink,
    ) -> Result<BisectReport, LaunchFailed> {
        let _ = (version_id, events);
        unimplemented!("bisect::run")
    }

    /// 删掉当前游戏目录里排查留下的整个 `.petalfall/bisect`；不存在不是错误。只在没有排查进行时调用。
    pub async fn discard_bisect_leftovers(&self) -> crate::error::Result<()> {
        unimplemented!("bisect::run")
    }

    /// [`Petalfall::crash_bisect`] 的可调版本，测试用。
    pub(crate) async fn crash_bisect_with(
        &self,
        version_id: &str,
        events: &BisectEventSink,
        options: BisectOptions,
    ) -> Result<BisectReport, LaunchFailed> {
        let _ = (version_id, events, options);
        unimplemented!("bisect::run")
    }
}
