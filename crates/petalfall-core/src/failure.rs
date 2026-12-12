//! 交给界面的失败原因：种类加参数，界面按当前语言写成句子（`app/src/copy/backend-reasons.ts`）。`Display` 是简体中文的
//! 同一句，用于报错原文与日志，与 [`petalfall_base::error_with_causes`] 给出的逐字相同。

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
    /// 其余错误：连同原因链的原文。
    #[error("{text}")]
    Other { text: String },
}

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
