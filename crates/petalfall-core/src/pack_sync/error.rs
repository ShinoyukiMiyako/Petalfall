//! 就地更新的失败。经 CoreError::PackSync 冒到命令边界，各自成码（见 app/src-tauri/src/commands/error.rs）。
//!
//! 原文直接显示给玩家，不嵌整合包给出的文字（包里的路径、版本号）：要点名时放进字段，由命令层写进 detail。

use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error("实例 {id} 不是从平台整合包导入的，无法就地更新")]
    NotPlatformPack { id: String },
    #[error("暂不支持就地更新 {platform} 上的整合包")]
    PlatformUnsupported { platform: &'static str },
    #[error("实例 {id} 未开启版本隔离，就地更新会改到别的实例共用的文件，已停止")]
    IsolationOff { id: String },
    #[error("{path} 是目录联接或符号链接，就地更新已停止，没有改动任何文件")]
    AliasInPath { path: PathBuf },
    #[error("整合包要写入受保护的位置（存档、截图、日志或实例自己的版本文件），已拒绝")]
    ProtectedPath { path: String },
    #[error(
        "实例 {id} 上次的整合包更新没有完成，请在实例页的整合包卡上继续完成，或回到中断前的版本"
    )]
    ApplyPending { id: String, to_version: String },
    #[error("要更新的内容与确认时不同，请重新查看后再确认")]
    PlanChanged {
        digest: String,
        unconfirmed: Vec<String>,
    },
    #[error("未能核对{what}，这次不更新")]
    Unverified { what: String },
    #[error("版本 {version_id} 不属于工程 {project_id}")]
    VersionNotInProject {
        version_id: String,
        project_id: String,
    },
    #[error("平台上取不到版本 {version_id}")]
    VersionUnavailable { version_id: String },
    #[error("下载的整合包与平台给出的校验值不符（应为 {expected}，实为 {actual}）")]
    PackHashMismatch { expected: String, actual: String },
    #[error("平台上已取不到当初导入的版本 {version_id}，无法就地更新；可以重新导入为新实例")]
    BackfillUnavailable { version_id: String },
    #[error("无法取得所选配置在整合包当前版本中的内容，请重新打开更新记录后再选择，或先更新整合包")]
    AdoptUnavailable,
    #[error("没有可以回到的上一版")]
    NoRollbackTarget,
    #[error("上一版已不在平台的版本列表中，回到这一版之前需要确认")]
    RollbackTargetUnlisted { version_id: String },
    #[error("磁盘空间不足：需要 {needed} 字节，可用 {available} 字节")]
    DiskSpace { needed: u64, available: u64 },
    #[error("实例 {id} 没有未完成的更新")]
    NothingPending { id: String },
    #[error("跟随级别不能设为 {level}")]
    LevelUnsupported { level: String },
}
