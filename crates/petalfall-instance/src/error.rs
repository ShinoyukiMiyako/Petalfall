//! crate 统一错误类型。
//!
//! 本 crate 只暴露一个 [`Error`] 枚举，下游用 `#[from] petalfall_instance::Error` 一处冒泡。
//! 下层 crate 的错误（petalfall-base 的 IO/校验、petalfall-version 的解析）经 `#[from]` 透传，
//! 本层新增的只有「带路径的本地 IO」与「带上下文的配置 JSON 解析」两类；不做默认值掩盖。

use std::path::{Path, PathBuf};

use petalfall_base::error_with_causes;
use petalfall_base::retry::RetryableError;

use crate::naming::NameViolation;

/// 一份文件读不出来的说明，随实例列表带给界面。中文原文在 `message`；界面按语言写句子时用 `path` 与 `cause` 自己拼，
/// 不去拆原文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFault {
    /// 错误连同原因链的中文原文（[`error_with_causes`]）。
    pub message: String,
    /// 读不出来的文件。
    pub path: PathBuf,
    /// 底层给的原因：系统错误，或 JSON 坏在哪里。错误没有更底层的原因时与 `message` 相同。
    pub cause: String,
}

impl FileFault {
    /// `path` 是这次要读的文件，`err` 是读它报的错。
    pub fn new(path: &Path, err: &dyn std::error::Error) -> Self {
        let message = error_with_causes(err);
        Self {
            path: path.to_owned(),
            cause: err
                .source()
                .map_or_else(|| message.clone(), error_with_causes),
            message,
        }
    }
}

/// petalfall-instance 对外统一错误。
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// 下层公共设施错误（原子写、哈希校验、目录定位等）。
    #[error(transparent)]
    Base(#[from] petalfall_base::Error),

    /// 版本 JSON 域模型解析错误（继承合并 / 反序列化）。
    #[error(transparent)]
    Version(#[from] petalfall_version::Error),

    /// 本地文件系统操作失败，附带出错路径便于定位。
    #[error("文件 IO 失败: {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// 本 crate 自管的文件（版本设置、未完成标记）或游戏自己的配置序列化、解析失败。
    #[error("解析 {context} 失败: {path}")]
    Json {
        context: &'static str,
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },

    /// 实例 id 不能安全地拼进 `versions/` 下的路径（含分隔符、`..`、以点开头等）。
    #[error("实例 id 不合法：{id:?}")]
    InvalidId { id: String },

    /// 实例名称不满足命名规则。
    #[error("实例名称「{name}」不可用：{}", .violation.message())]
    InvalidName {
        name: String,
        violation: NameViolation,
    },

    /// 实例设置里有不合法的字段。
    #[error("实例设置的 {field} 不合法：{reason}")]
    InvalidSettings { field: &'static str, reason: String },

    /// 侧栏固定列表不合法。
    #[error("侧栏固定列表不合法：{reason}")]
    InvalidPins {
        reason: PinsViolation,
        /// 触发问题的实例 id（重复或不存在时）。
        id: Option<String>,
    },

    /// 有别的实例经 inheritsFrom 依赖这个实例，改名或删除会让它们坏掉。
    #[error("实例 {id} 被 {} 依赖，无法重命名或删除", .dependents.join("、"))]
    HasDependents { id: String, dependents: Vec<String> },

    /// 移入回收站失败。
    #[error("移至回收站失败：{path}（{reason}）")]
    Recycle { path: PathBuf, reason: String },

    /// 实例目录在，但版本 JSON 缺失或损坏，读不出它是什么版本、该用哪个目录运行。
    #[error("实例 {id} 的版本 JSON 不可用：{reason}")]
    Broken { id: String, reason: String },

    /// 存档备份的 zip 读不了（不是 zip、条目坏了、解压后大小对不上等）。只用于读备份，打包时写 zip 失败报 [`Error::Io`]。
    #[error("存档备份 {path} 读写失败：{reason}")]
    BackupArchive { path: PathBuf, reason: String },

    /// 备份里有不能安全解出的条目；`reason` 是稳定的规则码，见 [`crate::world_backup::stage_restore`]。
    #[error("备份 {path} 中的条目「{entry}」无法解压：{}", crate::world_backup::unsafe_entry_text(.reason))]
    BackupEntryUnsafe {
        path: PathBuf,
        entry: String,
        reason: &'static str,
    },

    /// 备份解出来了，但里面没有 level.dat 或读不懂，不像一个能玩的存档。
    #[error("无法读取备份 {path} 中的 level.dat：{reason}")]
    BackupLevelUnreadable { path: PathBuf, reason: String },

    /// 某个存档的备份清单（index.json）读不懂。
    #[error("无法解析存档备份清单 {path}：{reason}")]
    BackupIndexInvalid { path: PathBuf, reason: String },

    /// 存档正被游戏打开（游戏对 session.lock 持有排他锁）。
    #[error("存档 {path} 正被游戏打开，请结束游戏后重试")]
    WorldInUse { path: PathBuf },

    /// 要读写数据包的启用状态时，存档的 level.dat 读不懂，或里面没有这份记录。
    #[error("无法读取存档文件 {path}：{reason}")]
    LevelDat { path: PathBuf, reason: String },

    /// 原来的存档已移入回收站，恢复出的副本却没能改名就位；副本留在 `staged`，那是用户唯一的新副本。
    #[error("原存档已移至回收站，但恢复出的存档未能移动到 {world_dir}，仍在 {staged}")]
    RestoreNotPlaced { world_dir: PathBuf, staged: PathBuf },

    /// 要导入、复制或改名的存档用不了；`path` 是压缩包、所选的文件夹或存档文件夹。
    #[error("{}", .problem.message(.path))]
    WorldUnusable {
        path: PathBuf,
        problem: WorldProblem,
    },

    /// 要备份或导出的存档里有打不进包的项：符号链接、目录联接，或名字不是合法的 Unicode。`path` 是存档文件夹，
    /// `entry` 是那一项相对它的路径（以 `/` 连接，认不出的字换成替换字符），`rule` 取 `symlink` 或 `not_unicode`。
    /// 存档文件夹自己的名字不是合法的 Unicode 时，`path` 是它所在的文件夹，`entry` 是存档文件夹名。
    #[error("{} 中的条目「{entry}」{}，无法打包", .path.display(), crate::world_backup::unsafe_entry_text(.rule))]
    WorldEntryUnpackable {
        path: PathBuf,
        entry: String,
        rule: &'static str,
    },

    /// 存档操作的参数不成立（存档文件夹名不安全、导出位置不对、存档名不合规则）；`field` 指出是哪个参数。
    #[error("{reason}")]
    InvalidBackupArgument {
        field: &'static str,
        reason: BackupArgumentProblem,
    },

    /// 打包或解压被取消令牌中止。
    #[error("操作已取消")]
    Cancelled,
}

/// 侧栏固定列表的问题。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinsViolation {
    /// 超过上限。
    TooMany,
    /// 同一个实例出现了不止一次。
    Duplicate,
    /// 列表里有不存在的实例。
    NotFound,
}

impl PinsViolation {
    pub fn code(self) -> &'static str {
        match self {
            PinsViolation::TooMany => "too_many",
            PinsViolation::Duplicate => "duplicate",
            PinsViolation::NotFound => "not_found",
        }
    }
}

impl std::fmt::Display for PinsViolation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            PinsViolation::TooMany => "侧栏最多固定 5 个实例",
            PinsViolation::Duplicate => "同一个实例重复固定",
            PinsViolation::NotFound => "要固定的实例不存在",
        })
    }
}

/// 存档用不了的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorldProblem {
    /// 压缩包读不了：不是 zip、条目坏了、压缩方式不支持。
    Archive(String),
    /// 里面没有 level.dat，不是存档。
    NoWorld,
    /// level.dat 读不懂。`world` 是存档文件夹名。
    Level { world: String, cause: String },
    /// 有不能照搬的条目；`rule` 是稳定的规则码，见 [`crate::world_backup::stage_restore`]。
    Entry { entry: String, rule: &'static str },
    /// 看过清单之后来源变了，选中的存档（来源里的路径）已经不在。
    Gone(String),
}

impl WorldProblem {
    /// 给前端分支用的稳定码。
    pub fn code(&self) -> &'static str {
        match self {
            WorldProblem::Archive(_) => "archive",
            WorldProblem::NoWorld => "no_world",
            WorldProblem::Level { .. } => "level",
            WorldProblem::Entry { .. } => "entry",
            WorldProblem::Gone(_) => "gone",
        }
    }

    fn message(&self, path: &Path) -> String {
        let path = path.display();
        match self {
            WorldProblem::Archive(cause) => format!("无法读取压缩包 {path}：{cause}"),
            WorldProblem::NoWorld => format!("{path} 中未找到存档（没有 level.dat）"),
            WorldProblem::Level { world, cause } => {
                format!("无法读取存档「{world}」的 level.dat：{cause}")
            }
            WorldProblem::Entry { entry, rule } => format!(
                "{path} 中的条目「{entry}」{}，无法复制",
                crate::world_backup::unsafe_entry_text(rule)
            ),
            WorldProblem::Gone(world) => format!("{path} 中已没有存档「{world}」，请重新选择"),
        }
    }
}

/// 存档操作的参数不成立的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackupArgumentProblem {
    /// 存档文件夹名不是合法的 Unicode。
    WorldNotUnicode,
    /// 存档文件夹名不能安全地拼进路径。
    UnsafeWorldName(String),
    /// 不是备份文件的命名。
    UnsafeFileName(String),
    /// 导出位置不是完整路径。
    DestNotAbsolute,
    /// 导出位置里有 `.` 或 `..`。
    DestDotSegment,
    /// 导出的文件不以 .zip 结尾。
    DestNotZip,
    /// 导出位置的上一级文件夹不存在。
    DestParentMissing,
    /// 导出位置落在这个存档自己的文件夹里。
    DestInsideWorld,
    /// 存档名为空。
    LevelNameEmpty,
    /// 存档名超过 [`crate::level::MAX_LEVEL_NAME_UNITS`]。
    LevelNameTooLong,
    /// 存档名里有换行之类的控制字符。
    LevelNameControlChar,
}

impl BackupArgumentProblem {
    /// 给前端分支用的稳定码。
    pub fn code(&self) -> &'static str {
        match self {
            BackupArgumentProblem::WorldNotUnicode => "world_not_unicode",
            BackupArgumentProblem::UnsafeWorldName(_)
            | BackupArgumentProblem::UnsafeFileName(_) => "unsafe",
            BackupArgumentProblem::DestNotAbsolute => "not_absolute",
            BackupArgumentProblem::DestDotSegment => "dot_segment",
            BackupArgumentProblem::DestNotZip => "not_zip",
            BackupArgumentProblem::DestParentMissing => "dest_parent_missing",
            BackupArgumentProblem::DestInsideWorld => "dest_inside_world",
            BackupArgumentProblem::LevelNameEmpty => "empty",
            BackupArgumentProblem::LevelNameTooLong => "too_long",
            BackupArgumentProblem::LevelNameControlChar => "control_char",
        }
    }
}

impl std::fmt::Display for BackupArgumentProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BackupArgumentProblem::WorldNotUnicode => {
                f.write_str("存档文件夹名不是合法的 Unicode，无法备份")
            }
            BackupArgumentProblem::UnsafeWorldName(name) => {
                write!(f, "存档文件夹名不合法：{name:?}")
            }
            BackupArgumentProblem::UnsafeFileName(name) => {
                write!(f, "备份文件名不合法：{name:?}")
            }
            BackupArgumentProblem::DestNotAbsolute => f.write_str("导出位置必须是完整路径"),
            BackupArgumentProblem::DestDotSegment => f.write_str("导出位置中不能包含 . 或 .."),
            BackupArgumentProblem::DestNotZip => f.write_str("导出的文件必须以 .zip 结尾"),
            BackupArgumentProblem::DestParentMissing => f.write_str("导出位置所在的文件夹不存在"),
            BackupArgumentProblem::DestInsideWorld => f.write_str("不能导出到此存档自身的文件夹中"),
            BackupArgumentProblem::LevelNameEmpty => f.write_str("请输入存档名称"),
            BackupArgumentProblem::LevelNameTooLong => write!(
                f,
                "存档名称最多 {} 个字符",
                crate::level::MAX_LEVEL_NAME_UNITS
            ),
            BackupArgumentProblem::LevelNameControlChar => {
                f.write_str("存档名称中不能包含换行等控制字符")
            }
        }
    }
}

/// crate 级 `Result` 别名。
pub type Result<T> = std::result::Result<T, Error>;

impl RetryableError for Error {
    fn is_retryable(&self) -> bool {
        match self {
            // 下层自行判定（下载损坏重下、瞬时 IO 抖动等）。
            Error::Base(e) => e.is_retryable(),
            // 本地 IO 抖动可再试；NotFound / 权限类是终态。
            Error::Io { source, .. } => is_transient_io(source.kind()),
            // 解析类与参数类错误重试也是同样结果。
            Error::Version(_)
            | Error::Json { .. }
            | Error::InvalidId { .. }
            | Error::InvalidName { .. }
            | Error::InvalidSettings { .. }
            | Error::InvalidPins { .. }
            | Error::HasDependents { .. }
            | Error::Recycle { .. }
            | Error::Broken { .. }
            | Error::BackupArchive { .. }
            | Error::BackupEntryUnsafe { .. }
            | Error::BackupLevelUnreadable { .. }
            | Error::BackupIndexInvalid { .. }
            | Error::WorldInUse { .. }
            | Error::LevelDat { .. }
            | Error::RestoreNotPlaced { .. }
            | Error::WorldUnusable { .. }
            | Error::WorldEntryUnpackable { .. }
            | Error::InvalidBackupArgument { .. }
            | Error::Cancelled => false,
        }
    }
}

/// 判断 IO 错误是否属于「换个时机可能就好了」的瞬时故障。与 petalfall-base 的判据保持一致。
fn is_transient_io(kind: std::io::ErrorKind) -> bool {
    use std::io::ErrorKind;
    matches!(
        kind,
        ErrorKind::TimedOut
            | ErrorKind::Interrupted
            | ErrorKind::WouldBlock
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::BrokenPipe
            | ErrorKind::UnexpectedEof
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    #[test]
    fn base_error_delegates_retryability() {
        // petalfall-base 的 HashMismatch 判定为可重试，透传后仍应可重试。
        let err: Error = petalfall_base::Error::HashMismatch {
            algorithm: "SHA-1",
            expected: "aa".into(),
            actual: "bb".into(),
        }
        .into();
        assert!(err.is_retryable());
    }

    #[test]
    fn transient_io_retryable_but_notfound_not() {
        let transient = Error::Io {
            path: PathBuf::from("versions"),
            source: io::Error::from(io::ErrorKind::TimedOut),
        };
        let permanent = Error::Io {
            path: PathBuf::from("versions"),
            source: io::Error::from(io::ErrorKind::NotFound),
        };
        assert!(transient.is_retryable());
        assert!(!permanent.is_retryable());
    }

    #[test]
    fn json_and_version_errors_are_terminal() {
        let json_err = Error::Json {
            context: "版本设置",
            path: PathBuf::from(crate::PETALFALL_META_DIR).join("settings.json"),
            source: serde_json::from_str::<serde_json::Value>("{bad").unwrap_err(),
        };
        assert!(!json_err.is_retryable());

        let version_err: Error = petalfall_version::Error::SelfInherit { id: "1.21".into() }.into();
        assert!(!version_err.is_retryable());
    }

    #[test]
    fn display_carries_path_context() {
        let err = Error::Io {
            path: PathBuf::from("D:\\mc\\versions"),
            source: io::Error::from(io::ErrorKind::PermissionDenied),
        };
        assert_eq!(err.to_string(), "文件 IO 失败: D:\\mc\\versions");
    }
}
