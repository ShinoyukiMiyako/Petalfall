//! 复制实例：在同一游戏目录里把实例目录整份复制成一个新实例。
//!
//! 复制先落进游戏目录元数据目录下的暂存处，在暂存里改好版本 id，再一次改名换位成 `versions/<新名>`；提交之前
//! 原实例从不被写，失败与取消只删暂存。日志、崩溃记录、未完成标记、natives 与升级记录只属于原实例，不随复制
//! （[`excluded_from_clone`]）；游玩记录与存档备份本来就在实例目录外，也不带。
#![allow(unused_variables, reason = "地基占位：克隆核心")]

use std::fmt;
use std::path::PathBuf;

use crate::error::Result;
use crate::event::EventSink;
use crate::facade::Petalfall;

/// 复制暂存的上级目录，在游戏目录的元数据目录下：`<游戏目录>/.petalfall/cloning/<token>/instance`。
#[allow(dead_code, reason = "地基占位：克隆核心")]
pub(crate) const CLONE_STAGING_DIR: &str = "cloning";

/// 拦着复制的问题。预检全列；执行前重新预检，遇到的第一个以
/// [`CoreError::InstanceCloneBlocked`](crate::CoreError::InstanceCloneBlocked) 报。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloneBlocker {
    /// 实例有未完成标记，或版本 JSON 读不出来；`reason` 与实例列表给的原因同一句。
    NotReady { reason: String },
    /// 要复制的部分里有符号链接、目录联接或其他照搬不了的条目，路径相对实例目录。
    Links(Vec<PathBuf>),
    /// 游戏目录所在盘剩余空间不够；`needed` 已含 256 MiB 余量（`instance_move::SPACE_MARGIN`）。
    InsufficientSpace { needed: u64, available: u64 },
}

impl fmt::Display for CloneBlocker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CloneBlocker::NotReady { reason } => write!(f, "实例需要先修复：{reason}"),
            CloneBlocker::Links(paths) => {
                let listed: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
                write!(f, "实例文件夹中有符号链接或目录联接：{}", listed.join("、"))
            }
            CloneBlocker::InsufficientSpace { needed, available } => {
                write!(f, "磁盘空间不足：需 {needed} 字节，剩 {available} 字节")
            }
        }
    }
}

/// 复制前的预检，不写盘。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClonePreview {
    pub id: String,
    /// 要复制的字节数与文件数，已去掉不随复制的部分（见 [`excluded_from_clone`]）。
    pub bytes: u64,
    pub files: u64,
    /// 游戏目录所在盘的剩余空间。
    pub available_bytes: u64,
    /// 实例隔离（`resolve_working_dir` 的结论）。为 false 时 mods、saves 等在游戏目录根下，副本与原实例共用。
    pub isolated: bool,
    pub blockers: Vec<CloneBlocker>,
}

/// 一次复制的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloneOutcome {
    pub id: String,
    pub new_id: String,
    pub bytes: u64,
    pub files: u64,
}

impl Petalfall {
    /// 预检。先以「使用」方式核对数据格式记号；实例不在报 `VersionNotInstalled`。
    pub async fn preview_instance_clone(&self, id: &str) -> Result<ClonePreview> {
        unimplemented!("地基占位：克隆核心")
    }

    /// 执行。`new_name` 先过 [`Petalfall::check_new_instance_name`]；重新预检有拦截项报
    /// [`CoreError::InstanceCloneBlocked`](crate::CoreError::InstanceCloneBlocked)（第一个）。取消看门面快照上的
    /// 令牌，换位提交开始后不再理会。提交前失败或取消时删掉暂存再报错，原实例不动。
    pub async fn clone_instance_files(
        &self,
        id: &str,
        new_name: &str,
        events: Option<&EventSink>,
    ) -> Result<CloneOutcome> {
        unimplemented!("地基占位：克隆核心")
    }
}

/// `relative` 是相对实例目录、以 `/` 分隔的路径（目录不带结尾的 `/`），这一项（连同其下的一切）是否不随复制。
#[allow(dead_code, reason = "地基占位：克隆核心")]
pub(crate) fn excluded_from_clone(id: &str, relative: &str) -> bool {
    unimplemented!("地基占位：克隆核心")
}
