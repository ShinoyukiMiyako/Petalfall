//! 启动失败里文件没备齐（`files_failed`、`files_offline` 的 `reason`）、进程起不来（`spawn_failed` 的 `message`）的原因：
//! 中文原文加上种类与参数。日志、命令行与简体中文界面用原文，别的语言按种类写句子（`app/src/copy/backend-errors.ts`）。

use petalfall_base::Error as BaseError;
use petalfall_download::Error as DownloadError;
use petalfall_install::Error as InstallError;
use petalfall_java::Error as JavaError;
use petalfall_launch::LaunchError;
use serde::Serialize;
use serde_json::{Value, json};

use crate::authlib::LatestLookupError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct LaunchCause {
    /// 中文原文。
    pub message: String,
    #[serde(flatten)]
    pub kind: LaunchCauseKind,
}

/// 原因的种类。`error` 是系统给的原文，不翻译。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum LaunchCauseKind {
    /// 客户端 jar 不在，版本 JSON 又没写下载地址。
    ClientJarMissing,
    /// 请求没有得到完整的响应：连不上、超时或中途断开。
    Request { url: String },
    /// 服务器回了非 2xx 状态码。
    Status { url: String, status: u16 },
    /// 响应体比应有的短。
    Incomplete {
        url: String,
        expected: u64,
        actual: u64,
    },
    /// 下完的文件大小与声明的不一致。
    SizeMismatch {
        url: String,
        expected: u64,
        actual: u64,
    },
    /// 文件的哈希与声明的不一致。
    Checksum {
        algorithm: &'static str,
        expected: String,
        actual: String,
    },
    /// 读写文件失败。
    Io { path: String },
    /// 压缩包读不出来。
    Archive { path: String },
    /// 文件会落到游戏目录之外，没有写。
    UnsafePath { path: String },
    /// Java 运行时的清单读不懂，或里面没有要的那一版。
    JavaList { major: u32 },
    /// 刚下载的 Java 跑不起来。
    JavaUnusable { major: u32 },
    /// authlib-injector 的构建信息读不懂。
    AuthlibInfo { url: String },
    /// 刚下载的 authlib-injector 校验不通过。
    AuthlibChecksum,
    /// 系统没能拉起进程。
    Spawn { program: String, error: String },
    /// 其余原因，只有原文。
    Other,
}

impl LaunchCause {
    pub(crate) fn new(message: impl Into<String>, kind: LaunchCauseKind) -> Self {
        Self {
            message: message.into(),
            kind,
        }
    }

    pub(crate) fn download(err: &DownloadError) -> Self {
        Self::new(err.to_string(), download_kind(err))
    }

    pub(crate) fn install(err: &InstallError) -> Self {
        let kind = match err {
            InstallError::Base(err) => base_kind(err),
            InstallError::Download(err) => download_kind(err),
            InstallError::Io { path, .. } => LaunchCauseKind::Io {
                path: path.display().to_string(),
            },
            InstallError::Zip { path, .. } => LaunchCauseKind::Archive {
                path: path.display().to_string(),
            },
            InstallError::UnsafePath { path, .. } => {
                LaunchCauseKind::UnsafePath { path: path.clone() }
            }
            _ => LaunchCauseKind::Other,
        };
        Self::new(err.to_string(), kind)
    }

    /// 取 Java `major` 的运行时清单或收尾时的失败。
    pub(crate) fn java(major: u32, err: &JavaError) -> Self {
        Self::new(err.to_string(), java_kind(major, err))
    }

    pub(crate) fn authlib_lookup(err: &LatestLookupError) -> Self {
        let kind = match err {
            LatestLookupError::Download(err) => download_kind(err),
            LatestLookupError::Parse { url, .. } | LatestLookupError::TooLarge { url, .. } => {
                LaunchCauseKind::AuthlibInfo { url: url.clone() }
            }
        };
        Self::new(err.to_string(), kind)
    }

    pub(crate) fn spawn(err: &LaunchError) -> Self {
        match err {
            LaunchError::Spawn { program, source } => {
                let program = program.display().to_string();
                Self::new(
                    format!("无法启动 {program}：{source}"),
                    LaunchCauseKind::Spawn {
                        program,
                        error: source.to_string(),
                    },
                )
            }
            other => Self::new(other.to_string(), LaunchCauseKind::Other),
        }
    }
}

impl From<LaunchCause> for Value {
    fn from(cause: LaunchCause) -> Self {
        json!(cause)
    }
}

fn base_kind(err: &BaseError) -> LaunchCauseKind {
    match err {
        BaseError::Io { path, .. } => LaunchCauseKind::Io {
            path: path.display().to_string(),
        },
        BaseError::HashMismatch {
            algorithm,
            expected,
            actual,
        } => LaunchCauseKind::Checksum {
            algorithm,
            expected: expected.clone(),
            actual: actual.clone(),
        },
        _ => LaunchCauseKind::Other,
    }
}

/// 组合错误取最后那次真实的失败。
fn download_kind(err: &DownloadError) -> LaunchCauseKind {
    match err {
        DownloadError::Base(err) => base_kind(err),
        DownloadError::AllSourcesExhausted { last, .. } => download_kind(last),
        DownloadError::ChunkedFallbackFailed { fallback, .. } => download_kind(fallback),
        DownloadError::Request { url, .. } | DownloadError::Stalled { url, .. } => {
            LaunchCauseKind::Request { url: url.clone() }
        }
        DownloadError::Status { url, status }
        | DownloadError::CredentialRejected { url, status, .. } => LaunchCauseKind::Status {
            url: url.clone(),
            status: *status,
        },
        DownloadError::IncompleteBody {
            url,
            expected,
            actual,
        } => LaunchCauseKind::Incomplete {
            url: url.clone(),
            expected: *expected,
            actual: *actual,
        },
        DownloadError::SizeMismatch {
            url,
            expected,
            actual,
        } => LaunchCauseKind::SizeMismatch {
            url: url.clone(),
            expected: *expected,
            actual: *actual,
        },
        _ => LaunchCauseKind::Other,
    }
}

fn java_kind(major: u32, err: &JavaError) -> LaunchCauseKind {
    match err {
        JavaError::Base(err) => base_kind(err),
        JavaError::AllSourcesFailed { last, .. } => java_kind(major, last),
        JavaError::Http { url, .. } => LaunchCauseKind::Request { url: url.clone() },
        JavaError::ResponseTooLarge { .. }
        | JavaError::Json { .. }
        | JavaError::NoRuntimeForMajor { .. }
        | JavaError::MissingJavaExecutable
        | JavaError::UnsupportedPlatform(_) => LaunchCauseKind::JavaList { major },
        _ => LaunchCauseKind::Other,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn denied() -> std::io::Error {
        std::io::Error::from_raw_os_error(5)
    }

    /// 原文是错误自己的那一句，组合错误的种类取最里面那次真实的失败。
    #[test]
    fn causes_keep_the_original_message_and_classify_the_innermost_failure() {
        let path = || PathBuf::from(r"D:\mc\a.jar");
        let status = || DownloadError::Status {
            url: "https://example.org/a.jar".into(),
            status: 404,
        };
        let exhausted = DownloadError::AllSourcesExhausted {
            url: "https://libraries.minecraft.net/a.jar".into(),
            last: Box::new(DownloadError::ChunkedFallbackFailed {
                url: "https://example.org/a.jar".into(),
                chunked: Box::new(DownloadError::RangeUnsupported {
                    url: "https://example.org/a.jar".into(),
                }),
                fallback: Box::new(status()),
            }),
        };
        let held = InstallError::Base(BaseError::Io {
            path: path(),
            source: denied(),
        });
        let garbled = JavaError::AllSourcesFailed {
            context: "Java 运行时总清单",
            attempts: vec!["https://example.org/all.json：解析 JSON 失败".into()],
            last: Box::new(JavaError::Json {
                context: "all.json".into(),
                source: serde_json::from_str::<Value>("<html>").unwrap_err(),
            }),
        };
        let spawn = LaunchError::Spawn {
            program: PathBuf::from(r"C:\jdk\bin\java.exe"),
            source: denied(),
        };
        for (cause, expected) in [
            (
                LaunchCause::download(&status()),
                json!({
                    "message": "HTTP 状态码 404: https://example.org/a.jar",
                    "kind": "status",
                    "url": "https://example.org/a.jar",
                    "status": 404,
                }),
            ),
            (
                LaunchCause::download(&exhausted),
                json!({
                    "message": exhausted.to_string(),
                    "kind": "status",
                    "url": "https://example.org/a.jar",
                    "status": 404,
                }),
            ),
            (
                LaunchCause::install(&held),
                json!({
                    "message": r"文件 IO 失败: D:\mc\a.jar",
                    "kind": "io",
                    "path": r"D:\mc\a.jar",
                }),
            ),
            (
                LaunchCause::java(21, &garbled),
                json!({ "message": garbled.to_string(), "kind": "java_list", "major": 21 }),
            ),
            (
                LaunchCause::authlib_lookup(&LatestLookupError::TooLarge {
                    url: "https://example.org/latest.json".into(),
                    size: 9,
                    limit: 8,
                }),
                json!({
                    "message": "authlib-injector 构建信息 https://example.org/latest.json 不少于 9 字节，超过 8 字节的上限",
                    "kind": "authlib_info",
                    "url": "https://example.org/latest.json",
                }),
            ),
            (
                LaunchCause::spawn(&spawn),
                json!({
                    "message": format!(r"无法启动 C:\jdk\bin\java.exe：{}", denied()),
                    "kind": "spawn",
                    "program": r"C:\jdk\bin\java.exe",
                    "error": denied().to_string(),
                }),
            ),
            (
                LaunchCause::install(&InstallError::InvalidLibraryCoordinate { name: "a".into() }),
                json!({ "message": "非法的库坐标: a", "kind": "other" }),
            ),
        ] {
            assert_eq!(Value::from(cause), expected);
        }
    }
}
