//! 读写整合包与解出覆盖文件的统一错误。
//!
//! 变体按用户能做什么来分：扩展名不对（换个文件）、包里没有清单（不是整合包）、清单读不懂
//! （带原文，便于反馈）、文件损坏（重新下载）、压缩方式不支持（换原始文件）、路径不安全（包有问题，拒装）、
//! 路径撞上实例自己的版本文件（换个实例名）、导出的包回读不对（重试导出）。

use std::path::PathBuf;

use crate::path::PathValidationError;

/// petalfall-modpack 对外错误。
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// 扩展名既不是 `.mrpack` 也不是 `.zip`。
    #[error("只支持 .mrpack 与 CurseForge 导出的 .zip：{path}")]
    UnsupportedExtension { path: PathBuf },

    /// 压缩包根目录既没有 `modrinth.index.json` 也没有 `manifest.json`。
    #[error("压缩包里没有 modrinth.index.json 或 manifest.json：{path}")]
    ManifestMissing { path: PathBuf },

    /// 清单存在但读不懂：JSON 语法错、字段缺失或取值超出格式约定。`reason` 为原文。
    #[error("无法解析 {document}：{reason}")]
    ManifestInvalid {
        document: &'static str,
        reason: String,
    },

    /// 文件不是完整的 zip，或包内条目解压失败。
    #[error("整合包文件不完整或已损坏：{path}")]
    Corrupt {
        path: PathBuf,
        #[source]
        source: zip::result::ZipError,
    },

    /// 要解的条目用了没有内置解压实现的压缩方式（如 Zstandard 的 93，或不认识的方法编号）。包本身
    /// 没坏，重新下载同一个文件没用，要换作者发布的原始文件。`entry` 为解码后的条目名。
    #[error("整合包使用了不支持的压缩方式（方法编号 {method}）：{entry}")]
    UnsupportedCompression {
        path: PathBuf,
        entry: String,
        method: u16,
    },

    /// 调用方要跳过的文件不是这个整合包里的可选文件。
    #[error("无法跳过 {path}：该文件不是此整合包中的可选文件")]
    NotOptional { path: String },

    /// 包里的某条路径不能安全落到实例目录里。
    #[error("整合包中的路径不安全：{path}")]
    UnsafePath {
        path: String,
        #[source]
        source: PathValidationError,
    },

    /// 包里的某条路径落在实例自己的版本文件上：实例目录里与实例同名的版本 JSON、主 jar 或 natives 目录。
    /// 落在版本 JSON 上的，照装会把启动器写好的那份换成包里的；主 jar 与 natives 目录导入时不写，位置留给
    /// 日后的补全与改装。实例名是导入时才定的，换一个就不撞，所以单列一个变体、不并进 [`Error::UnsafePath`]，
    /// 把出路写在说明里（命令层给的错误码仍与路径不安全是同一个）。`path` 是清单里的路径或压缩包里的条目名。
    #[error(
        "整合包中的 {path} 与实例「{instance}」自身的版本文件（版本 JSON、主 jar 或 natives 目录）冲突。请更换实例名后重新导入"
    )]
    InstanceFileCollision { path: String, instance: String },

    /// 压缩包里有符号链接条目。照原样解出来会是一个指向任意位置的链接，按普通文件解又会得到
    /// 作者没打算放的内容，两种都不对，整包拒收。
    #[error("整合包里有符号链接条目：{path}")]
    SymlinkEntry { path: String },

    /// 同一份清单里有两条会落到同一个文件（Windows 下不区分大小写）的路径。
    #[error("整合包清单里有重复路径：{path}")]
    DuplicatePath { path: String },

    /// 读包或写覆盖文件时的文件 IO 失败。
    #[error("文件读写失败：{path}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// 调用方要求中止（任务被取消）。
    #[error("已取消")]
    Cancelled,

    /// 刚写好的整合包读回来与要写的内容对不上，或读不出来。产物已删除：交出去的包导入时才出问题，
    /// 比当场报错难查得多。
    #[error("导出的整合包未通过回读校验：{reason}")]
    ExportCheckFailed { path: PathBuf, reason: String },
}

impl Error {
    pub(crate) fn invalid(document: &'static str, reason: impl Into<String>) -> Self {
        Error::ManifestInvalid {
            document,
            reason: reason.into(),
        }
    }
}

/// crate 级结果别名。
pub type Result<T> = std::result::Result<T, Error>;
