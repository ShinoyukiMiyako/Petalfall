//! 排查用的副本：把实例此刻的工作目录复制到 `<游戏目录>/.petalfall/bisect/work`，各轮会话日志放在 `trials/<轮次>/`。
//!
//! 不复制（顶层名不分大小写）：`.petalfall`、`saves`、`logs`、`crash-reports`、`screenshots`、`backups`、`versions`、
//! `libraries`、`assets`、`<id>.jar`、`<id>.json`、`<id>-natives`、`hs_err_pid*.log`；`mods/` 下以 `.disabled` 结尾的
//! 文件；符号链接与目录联接。其余照抄：启动崩溃常与配置、脚本、资源包有关，用白名单会漏。副本用完即删，复制时
//! 不落盘、不读回比对。启停只在 `work/mods` 里改名，原实例一个字节都不碰。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::CancellationToken;
use crate::error::Result;

/// 复制进度：`(已复制字节, 总字节)`。
pub(crate) type CopyProgress = Arc<dyn Fn(u64, u64) + Send + Sync>;

/// 排查用的副本。
pub(crate) struct Sandbox {}

impl Sandbox {
    /// `<游戏目录>/.petalfall/bisect`。
    pub(crate) fn root_in(game_dir: &Path) -> PathBuf {
        let _ = game_dir;
        unimplemented!("bisect::sandbox")
    }

    /// 删掉上一次留下的整个排查目录，把实例工作目录复制成 `work/`。复制前查剩余空间，不够报
    /// `CoreError::BisectNoSpace`；取消时报取消，半成品留给调用方 `discard_work`。
    pub(crate) async fn create(
        game_dir: &Path,
        version_id: &str,
        working_dir: &Path,
        cancel: Option<&CancellationToken>,
        progress: CopyProgress,
    ) -> Result<Sandbox> {
        let _ = (game_dir, version_id, working_dir, cancel, progress);
        unimplemented!("bisect::sandbox")
    }

    pub(crate) fn work_dir(&self) -> &Path {
        unimplemented!("bisect::sandbox")
    }

    /// 第 `index` 轮的会话日志目录 `trials/<index>`。
    pub(crate) fn trial_logs_dir(&self, index: u32) -> PathBuf {
        let _ = index;
        unimplemented!("bisect::sandbox")
    }

    /// `trials/`。
    pub(crate) fn logs_root(&self) -> PathBuf {
        unimplemented!("bisect::sandbox")
    }

    /// 只启用 `enabled` 里的候选，其余候选改成 `.disabled`；只动 `candidates` 里的文件。
    pub(crate) async fn apply_enabled(
        &self,
        candidates: &[String],
        enabled: &[String],
    ) -> Result<()> {
        let _ = (candidates, enabled);
        unimplemented!("bisect::sandbox")
    }

    /// 删掉 `work/`，留下各轮日志；不存在不是错误。
    pub(crate) async fn discard_work(&self) -> Result<()> {
        unimplemented!("bisect::sandbox")
    }

    /// 删掉 `game_dir` 下整个排查目录；不存在不是错误。
    pub(crate) async fn remove_all(game_dir: &Path) -> Result<()> {
        let _ = game_dir;
        unimplemented!("bisect::sandbox")
    }
}
