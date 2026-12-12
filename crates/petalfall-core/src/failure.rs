//! 交给界面的失败原因：种类加参数，界面按当前语言写成句子（`app/src/copy/backend-reasons.ts`）。`Display` 是简体中文的
//! 同一句，用于报错原文与日志，与 [`petalfall_base::error_with_causes`] 给出的逐字相同。

use std::fmt;
use std::path::{Path, PathBuf};

use petalfall_base::error_with_causes;
use serde::{Serialize, Serializer};

use crate::error::CoreError;
use crate::foreign::{ForeignInvalidReason, ForeignUnsupportedReason};

/// 一次失败的原因。`error` 是系统或解析库的原文，不翻译。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FailureReason {
    /// 读写文件失败。
    #[error("文件 IO 失败: {path}：{error}")]
    Io {
        #[serde(serialize_with = "display_path")]
        path: PathBuf,
        error: String,
    },
    /// 启动器自己的 JSON 文件读不懂。
    #[error("无法解析 {path}：{error}")]
    Json {
        #[serde(serialize_with = "display_path")]
        path: PathBuf,
        error: String,
    },
    /// 实例设置文件读不懂。
    #[error("解析 版本设置 失败: {path}：{error}")]
    InstanceSettings {
        #[serde(serialize_with = "display_path")]
        path: PathBuf,
        error: String,
    },
    /// 游玩记录读不懂。
    #[error("解析 游玩记录 失败: {path}：{error}")]
    PlayRecords {
        #[serde(serialize_with = "display_path")]
        path: PathBuf,
        error: String,
    },
    /// 崩溃报告文件读不懂。
    #[error("解析 崩溃报告 失败: {path}：{error}")]
    CrashReport {
        #[serde(serialize_with = "display_path")]
        path: PathBuf,
        error: String,
    },
    /// 游玩记录或崩溃报告的格式版本不认识，多半是更新的版本写的。
    #[error("解析 {} 失败: {path}：{format}", .format.record.name())]
    RecordFormat {
        #[serde(serialize_with = "display_path")]
        path: PathBuf,
        #[serde(flatten)]
        format: UnknownRecordFormat,
    },
    /// 其他启动器的文件读不懂。
    #[error("无法解析 {path}：{reason}")]
    ForeignInvalid {
        #[serde(serialize_with = "display_path")]
        path: PathBuf,
        reason: ForeignInvalidReason,
    },
    /// 其他启动器的实例导入不了。
    #[error("无法导入 {dir}：{reason}")]
    ForeignUnsupported {
        #[serde(serialize_with = "display_path")]
        dir: PathBuf,
        reason: ForeignUnsupportedReason,
    },
    /// 其余错误：连同原因链的原文。原文多是中文，只有简体中文界面照写，别的语言请用户看启动器日志，所以交出它的
    /// 地方都要把它写进日志。
    #[error("{text}")]
    Other { text: String },
}

/// 自带格式版本的记录文件。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordKind {
    PlayRecords,
    CrashReport,
}

impl RecordKind {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::PlayRecords => "游玩记录",
            Self::CrashReport => "崩溃报告",
        }
    }
}

/// 记录文件的格式版本不在能读的几个里。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct UnknownRecordFormat {
    pub record: RecordKind,
    /// 文件里写的格式版本。
    pub found: u32,
    /// 能读的格式版本。
    pub supported: [u32; 2],
}

impl fmt::Display for UnknownRecordFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [older, current] = self.supported;
        match self.record {
            RecordKind::PlayRecords => write!(
                f,
                "格式版本是 {}，当前只能识别 {older} 与 {current}",
                self.found
            ),
            RecordKind::CrashReport => write!(
                f,
                "格式版本为 {}，当前只支持 [{older}, {current}]",
                self.found
            ),
        }
    }
}

impl std::error::Error for UnknownRecordFormat {}

impl From<&CoreError> for FailureReason {
    fn from(err: &CoreError) -> Self {
        let io = |path: &Path, source: &std::io::Error| Self::Io {
            path: path.to_owned(),
            error: error_with_causes(source),
        };
        match err {
            CoreError::Base(petalfall_base::Error::Io { path, source })
            | CoreError::Instance(
                petalfall_instance::Error::Io { path, source }
                | petalfall_instance::Error::Base(petalfall_base::Error::Io { path, source }),
            ) => io(path, source),
            CoreError::JsonFileInvalid { path, source } => Self::Json {
                path: path.clone(),
                error: error_with_causes(source),
            },
            CoreError::Instance(petalfall_instance::Error::Json {
                context: "版本设置",
                path,
                source,
            }) => Self::InstanceSettings {
                path: path.clone(),
                error: error_with_causes(source),
            },
            CoreError::Instance(petalfall_instance::Error::Json {
                context: "游玩记录",
                path,
                source,
            }) => Self::PlayRecords {
                path: path.clone(),
                error: error_with_causes(source),
            },
            CoreError::Instance(petalfall_instance::Error::Json {
                context: "崩溃报告",
                path,
                source,
            }) => Self::CrashReport {
                path: path.clone(),
                error: error_with_causes(source),
            },
            CoreError::RecordFormatUnknown { path, source } => Self::RecordFormat {
                path: path.clone(),
                format: *source,
            },
            CoreError::ForeignInstanceInvalid { path, reason } => Self::ForeignInvalid {
                path: path.clone(),
                reason: reason.clone(),
            },
            CoreError::ForeignInstanceUnsupported { dir, reason } => Self::ForeignUnsupported {
                dir: dir.clone(),
                reason: reason.clone(),
            },
            other => Self::Other {
                text: error_with_causes(other),
            },
        }
    }
}

/// 路径写成给人看的文字，与其余 DTO 相同：含不成对代理项的路径也序列化得出来。
pub(crate) fn display_path<S: Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_str(&path.display())
}

#[cfg(test)]
mod tests {
    use std::io;

    use serde_json::json;

    use super::*;
    use crate::foreign::{JsonFault, JsonProblem};

    /// 每一种都与原来的原因链原文逐字相同，序列化出种类与参数。
    #[test]
    fn reasons_read_like_the_error_chain_and_carry_parameters() {
        let denied = || io::Error::from_raw_os_error(5);
        let bad_json = || serde_json::from_str::<serde_json::Value>("{").unwrap_err();
        let path = PathBuf::from(r"D:\mc\a.json");
        for (err, wire) in [
            (
                CoreError::Base(petalfall_base::Error::Io {
                    path: path.clone(),
                    source: denied(),
                }),
                json!({ "kind": "io", "path": r"D:\mc\a.json", "error": denied().to_string() }),
            ),
            (
                CoreError::Instance(petalfall_instance::Error::Io {
                    path: path.clone(),
                    source: denied(),
                }),
                json!({ "kind": "io", "path": r"D:\mc\a.json", "error": denied().to_string() }),
            ),
            (
                CoreError::JsonFileInvalid {
                    path: path.clone(),
                    source: bad_json(),
                },
                json!({ "kind": "json", "path": r"D:\mc\a.json", "error": bad_json().to_string() }),
            ),
            (
                CoreError::Instance(petalfall_instance::Error::Json {
                    context: "版本设置",
                    path: path.clone(),
                    source: bad_json(),
                }),
                json!({
                    "kind": "instance_settings",
                    "path": r"D:\mc\a.json",
                    "error": bad_json().to_string(),
                }),
            ),
            (
                CoreError::Instance(petalfall_instance::Error::Json {
                    context: "游玩记录",
                    path: path.clone(),
                    source: bad_json(),
                }),
                json!({
                    "kind": "play_records",
                    "path": r"D:\mc\a.json",
                    "error": bad_json().to_string(),
                }),
            ),
            (
                CoreError::Instance(petalfall_instance::Error::Json {
                    context: "崩溃报告",
                    path: path.clone(),
                    source: bad_json(),
                }),
                json!({
                    "kind": "crash_report",
                    "path": r"D:\mc\a.json",
                    "error": bad_json().to_string(),
                }),
            ),
            (
                CoreError::RecordFormatUnknown {
                    path: path.clone(),
                    source: UnknownRecordFormat {
                        record: RecordKind::PlayRecords,
                        found: 9,
                        supported: [1, 2],
                    },
                },
                json!({
                    "kind": "record_format",
                    "path": r"D:\mc\a.json",
                    "record": "play_records",
                    "found": 9,
                    "supported": [1, 2],
                }),
            ),
            (
                CoreError::ForeignInstanceInvalid {
                    path: path.clone(),
                    reason: ForeignInvalidReason::Json(JsonProblem {
                        fault: JsonFault::Value,
                        line: 3,
                        column: 8,
                    }),
                },
                json!({
                    "kind": "foreign_invalid",
                    "path": r"D:\mc\a.json",
                    "reason": { "kind": "json", "fault": "value", "line": 3, "column": 8 },
                }),
            ),
            (
                CoreError::ForeignInstanceUnsupported {
                    dir: PathBuf::from(r"D:\Prism\a"),
                    reason: ForeignUnsupportedReason::SeveralLoaders {
                        names: vec!["Fabric Loader".into(), "Forge".into()],
                    },
                },
                json!({
                    "kind": "foreign_unsupported",
                    "dir": r"D:\Prism\a",
                    "reason": { "kind": "several_loaders", "names": ["Fabric Loader", "Forge"] },
                }),
            ),
            (
                CoreError::MemoryUnavailable,
                json!({ "kind": "other", "text": CoreError::MemoryUnavailable.to_string() }),
            ),
        ] {
            let reason = FailureReason::from(&err);
            assert_eq!(reason.to_string(), error_with_causes(&err));
            assert_eq!(serde_json::to_value(&reason).unwrap(), wire);
        }
    }
}
