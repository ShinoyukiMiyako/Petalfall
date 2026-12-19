//! 界面语言，以及系统显示语言对应哪一种。
//!
//! 启动器没选过语言时照它定界面语言；启动器的数据目录关卡与安装引导程序在窗口出现之前弹的系统对话框也照它挑文案。
//! 规则写成两份的话，同一台电脑上对话框与界面就可能用上不同的语言。语言标签由调用方向系统取，这里只认标签。

use serde::{Deserialize, Serialize};

/// 界面语言。序列化名就是 BCP 47 语言标签，config.json 里也是这个写法。哪些语言已有译文由前端定，没有译文的语言
/// 界面落回简体中文。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum UiLanguage {
    /// 简体中文（默认；系统语言读不到时也用它）。
    #[default]
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "en-US")]
    EnUs,
    /// 繁体中文。
    #[serde(rename = "zh-TW")]
    ZhTw,
}

impl UiLanguage {
    /// 系统显示语言（系统报出的语言标签，BCP 47，也可能是下划线写法）到界面语言：主标签不是 zh 的为英文；
    /// zh 带 Hans 的为简体，带 Hant 或地区为 TW、HK、MO 的为繁体，其余 zh 为简体；读不到（`None` 或空串）为简体。
    /// 大小写不敏感。
    pub fn from_system_tag(tag: Option<&str>) -> Self {
        let tag = tag.unwrap_or_default().to_ascii_lowercase();
        if tag.is_empty() {
            return Self::ZhCn;
        }
        let subtags: Vec<&str> = tag.split(['-', '_']).collect();
        if subtags[0] != "zh" {
            return Self::EnUs;
        }
        let traditional = subtags
            .iter()
            .any(|subtag| matches!(*subtag, "hant" | "tw" | "hk" | "mo"));
        // zh-Hans-HK 是香港用户选的简体：写明了文字就不看地区
        if traditional && !subtags.contains(&"hans") {
            Self::ZhTw
        } else {
            Self::ZhCn
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 序列化名就是 config.json 里的 BCP 47 写法：区分大小写，下划线写法与裸语言码都不认。
    #[test]
    fn ui_language_serializes_as_language_tag() {
        for (value, name) in [
            (UiLanguage::ZhCn, "zh-CN"),
            (UiLanguage::EnUs, "en-US"),
            (UiLanguage::ZhTw, "zh-TW"),
        ] {
            assert_eq!(serde_json::to_value(value).unwrap(), name);
            let parsed: UiLanguage = serde_json::from_value(serde_json::json!(name)).unwrap();
            assert_eq!(parsed, value);
        }
        for bad in ["zh-cn", "zh_CN", "en", "EN-US", ""] {
            assert!(
                serde_json::from_value::<UiLanguage>(serde_json::json!(bad)).is_err(),
                "{bad} 不该被认作界面语言"
            );
        }
    }

    /// 系统显示语言到界面语言：主标签定是不是中文，写明文字的按文字，没写的按地区。
    #[test]
    fn system_tag_maps_to_ui_language() {
        let cases: [(UiLanguage, &[Option<&str>]); 3] = [
            (
                UiLanguage::ZhCn,
                &[
                    Some("zh-CN"),
                    Some("zh-SG"),
                    Some("zh"),
                    Some("zh-Hans-HK"),
                    Some("zh_CN"),
                    None,
                    Some(""),
                ],
            ),
            (
                UiLanguage::ZhTw,
                &[
                    Some("zh-TW"),
                    Some("zh-HK"),
                    Some("zh-MO"),
                    Some("zh-Hant"),
                    Some("zh-Hant-CN"),
                    Some("ZH-tw"),
                    Some("zh_HK"),
                ],
            ),
            (
                UiLanguage::EnUs,
                &[Some("en-US"), Some("ja-JP"), Some("fr")],
            ),
        ];
        for (language, tags) in cases {
            for tag in tags {
                assert_eq!(UiLanguage::from_system_tag(*tag), language, "{tag:?}");
            }
        }
    }
}
