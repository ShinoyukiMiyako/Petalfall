//! 换材质写请求的共用部分：回音的形状、上传能力、整体时限与 multipart 文件段。
//! 正版与外置各自拼地址、判状态码，这里只放两边一样的东西。

use std::time::Duration;

use crate::microsoft::MinecraftProfile;

/// 写请求的整体时限。共享的 HTTP 客户端只限连接与两次读取的间隔，服务器一点点回字节时请求可以一直不结束，
/// 而写请求占着这个账户的续期闸，排在后面的启动要等它。
pub const SKIN_WRITE_TIMEOUT: Duration = Duration::from_secs(30);

/// multipart 文件段固定的文件名。规范允许服务器拿文件名当备注（有的皮肤站用作衣柜里的材质名），
/// 本地文件名常带真名，不发。
pub const SKIN_FILE_NAME: &str = "skin.png";

/// 上传披风时文件段固定的文件名，理由同 [`SKIN_FILE_NAME`]。
pub const CAPE_FILE_NAME: &str = "cape.png";

/// 写请求的回音。限流、服务故障、被拒、网络失败走 `Err`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteReply {
    /// 2xx，回包是整份档案：此刻启用的皮肤与披风（恢复默认、隐藏披风后对应一项为 None）以及拥有的披风。
    /// 只有正版会给。
    Profile(MinecraftProfile),
    /// 2xx，回包不是档案（外置规范的 204；正版回包为空或解析不了）：调用方读回档案确认。
    Accepted,
    /// 401：令牌被拒。调用方按自己的规则换令牌，至多再发一次。
    Unauthorized,
}

/// 会话档案 `uploadableTextures` 说的能从启动器传哪几种材质；属性不存在就是都不能传（规范如此）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UploadableTextures {
    pub skin: bool,
    pub cape: bool,
}

impl UploadableTextures {
    /// 解析属性值：逗号分隔的 `skin`、`cape`，每项去掉首尾空白后按原样比较，认不出的项忽略。
    pub fn parse(value: &str) -> Self {
        let mut uploadable = Self::default();
        for item in value.split(',').map(str::trim) {
            match item {
                "skin" => uploadable.skin = true,
                "cape" => uploadable.cape = true,
                _ => {}
            }
        }
        uploadable
    }
}

/// 文件段：PNG 字节、文件名 `file_name`（[`SKIN_FILE_NAME`] 或 [`CAPE_FILE_NAME`]）、Content-Type `image/png`。
pub(crate) fn png_part(png: Vec<u8>, file_name: &'static str) -> reqwest::multipart::Part {
    reqwest::multipart::Part::bytes(png)
        .file_name(file_name)
        .mime_str("image/png")
        // 字面量是合法的 MIME 类型，只有改坏这一行才会失败。
        .expect("image/png 是合法的 MIME 类型")
}

/// 429 回包的 `Retry-After`：只认非负整数秒；HTTP 日期写法与缺省为 None（调用方按默认冷却算）。
pub(crate) fn retry_after_secs(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    let value = headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim();
    // 规范的秒数写法只有数字；str::parse 还会收下前导的 `+`，先挡掉。
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::{HeaderMap, HeaderValue, RETRY_AFTER};

    #[test]
    fn uploadable_textures_parse_each_listed_item() {
        let parse = UploadableTextures::parse;
        assert_eq!(
            parse("skin"),
            UploadableTextures {
                skin: true,
                cape: false
            }
        );
        assert_eq!(
            parse("cape"),
            UploadableTextures {
                skin: false,
                cape: true
            }
        );
        assert_eq!(
            parse("skin,cape"),
            UploadableTextures {
                skin: true,
                cape: true
            }
        );
        assert_eq!(
            parse(" skin , cape "),
            UploadableTextures {
                skin: true,
                cape: true
            }
        );
    }

    #[test]
    fn uploadable_textures_ignore_empty_and_unknown_items() {
        assert_eq!(UploadableTextures::parse(""), UploadableTextures::default());
        assert_eq!(
            UploadableTextures::parse("elytra,SKIN,skins"),
            UploadableTextures::default()
        );
        assert_eq!(
            UploadableTextures::parse("elytra,skin,"),
            UploadableTextures {
                skin: true,
                cape: false
            }
        );
    }

    fn retry_after(value: Option<&'static str>) -> Option<u64> {
        let mut headers = HeaderMap::new();
        if let Some(value) = value {
            headers.insert(RETRY_AFTER, HeaderValue::from_static(value));
        }
        retry_after_secs(&headers)
    }

    #[test]
    fn retry_after_reads_whole_seconds_only() {
        assert_eq!(retry_after(Some("90")), Some(90));
        assert_eq!(retry_after(Some("0")), Some(0));
        assert_eq!(retry_after(None), None);
        assert_eq!(retry_after(Some("Wed, 21 Oct 2026 07:28:00 GMT")), None);
        assert_eq!(retry_after(Some("-5")), None);
        assert_eq!(retry_after(Some("+5")), None);
        assert_eq!(retry_after(Some("1.5")), None);
        assert_eq!(retry_after(Some("soon")), None);
        assert_eq!(retry_after(Some("")), None);
    }
}
