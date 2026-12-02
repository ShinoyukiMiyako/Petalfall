//! 玩家选的本机皮肤图：先查大小与文件头，再在边长限额内解码，从像素重新编码成只含像素的 RGBA8 PNG，作上传草稿。

use std::path::{Path, PathBuf};

use petalfall_auth::SkinModel;

/// 皮肤文件的大小上限，与下载远程皮肤的上限一致。
pub const MAX_SKIN_FILE_BYTES: u64 = 1024 * 1024;

/// 皮肤格式：64x64（1.8 起的新格式）或 64x32（旧格式，只有宽臂）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SkinFormat {
    Modern,
    Legacy,
}

/// 做好的草稿：要发出去的字节与给界面的提示。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkinDraft {
    /// 从像素重新编码的 RGBA8 PNG，只含 IHDR、IDAT、IEND。
    pub png: Vec<u8>,
    pub format: SkinFormat,
    /// 体型建议：64x32 恒为宽臂。
    pub suggested_model: SkinModel,
    /// 头像要不要叠帽子层，规则同远程皮肤。
    pub hat: bool,
}

/// 做草稿失败的原因。[`SkinFileError::code`] 是给前端分支用的稳定码。
#[derive(Debug, thiserror::Error)]
pub enum SkinFileError {
    /// 文件打不开或读不完（不存在、没有权限、被占用）。
    #[error("无法读取图片：{}", path.display())]
    Unreadable {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// 文件超过 [`MAX_SKIN_FILE_BYTES`]。`size` 是看到的大小（至少比上限多一个字节）。
    #[error("图片超过 1 MB 的上限（{size} 字节）：{}", path.display())]
    TooLarge { path: PathBuf, size: u64 },
    /// 文件头不是 PNG（扩展名不算数）。
    #[error("皮肤只支持 PNG 图片：{}", path.display())]
    UnsupportedFormat { path: PathBuf },
    /// 头部声明的尺寸不是 64x64 或 64x32，没有解码。
    #[error("皮肤尺寸为 {width}x{height}，只支持 64x64 或 64x32：{}", path.display())]
    BadSize {
        path: PathBuf,
        width: u32,
        height: u32,
    },
    /// 文件头对得上但解不开：内容损坏，或超出解码限额。
    #[error("无法解码图片，可能已损坏：{}", path.display())]
    Decode {
        path: PathBuf,
        #[source]
        source: image::ImageError,
    },
    /// 重新编码失败。
    #[error("皮肤图片重新编码失败")]
    Encode(#[source] image::ImageError),
}

impl SkinFileError {
    /// unreadable、too_large、unsupported_format、bad_size、decode_failed、encode_failed。
    pub fn code(&self) -> &'static str {
        match self {
            SkinFileError::Unreadable { .. } => "unreadable",
            SkinFileError::TooLarge { .. } => "too_large",
            SkinFileError::UnsupportedFormat { .. } => "unsupported_format",
            SkinFileError::BadSize { .. } => "bad_size",
            SkinFileError::Decode { .. } => "decode_failed",
            SkinFileError::Encode(_) => "encode_failed",
        }
    }
}

/// 读入、校验、重新编码。同步且吃 CPU，异步调用方放进 spawn_blocking。
pub fn prepare_skin_file(path: &Path) -> Result<SkinDraft, SkinFileError> {
    Err(SkinFileError::Unreadable {
        path: path.to_owned(),
        source: std::io::Error::other("skin-upload 占位：皮肤图片准备尚未实现"),
    })
}
