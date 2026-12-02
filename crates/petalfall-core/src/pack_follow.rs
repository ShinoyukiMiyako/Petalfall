//! 「自动」跟随级别的预览计算、确认开启与 24 小时延迟开关。

use petalfall_modplatform::Platform;
use serde::Serialize;

use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::pack_sync::model::{ConfirmReason, PackLine};

/// 开启「自动」跟随前展示给玩家的工程与版本线事实预览。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AutoFollowPreview {
    pub platform: Platform,
    pub project_id: String,
    pub title: String,
    pub author: Option<String>,
    pub members: Vec<String>,
    pub organization: Option<String>,
    pub created_at: Option<String>,
    pub downloads: u64,
    pub page_url: String,
    /// Modrinth 工程是否不公开列出；CurseForge 无法给出时为 `None`。
    pub unlisted: Option<bool>,
    pub current_version_label: String,
    pub target_version_label: String,
    pub line: PackLine,
    pub platform_files: usize,
    pub bundled_files: usize,
    #[serde(serialize_with = "crate::pack_gate::serialize_reasons_with_key")]
    pub ask_first: Vec<ConfirmReason>,
    /// 以上其余字段规范化 JSON 的 SHA-256（小写十六进制），确认开启时回传核对。
    pub digest: String,
}

impl Petalfall {
    /// 为指定整合包实例生成「自动」跟随开启前的确认预览。
    pub async fn auto_follow_preview(&self, _instance_id: &str) -> Result<AutoFollowPreview> {
        Err(CoreError::PlatformUnsupported)
    }

    /// 核对预览摘要并开启「自动」跟随：写入确认时刻、归属快照与 24 小时延迟选项，并清除暂停标记。
    pub async fn enable_auto_follow(
        &self,
        _instance_id: &str,
        _digest: &str,
        _delay_24h: bool,
        _now_ms: u64,
    ) -> Result<()> {
        Err(CoreError::PlatformUnsupported)
    }

    /// 更新指定实例的「新版本发布满 24 小时再自动应用」选项。
    pub async fn set_auto_follow_delay(&self, _instance_id: &str, _delay_24h: bool) -> Result<()> {
        Err(CoreError::PlatformUnsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use petalfall_modpack::PackLoaderKind;

    #[test]
    fn auto_follow_preview_serializes_ask_first_with_flat_key() {
        let preview = AutoFollowPreview {
            platform: Platform::Modrinth,
            project_id: "AANobbMI".into(),
            title: "Petal Pack".into(),
            author: Some("Author".into()),
            members: vec!["Author".into()],
            organization: None,
            created_at: Some("2026-01-01T00:00:00Z".into()),
            downloads: 1200,
            page_url: "https://modrinth.com/modpack/petal-pack".into(),
            unlisted: Some(false),
            current_version_label: "1.0.0".into(),
            target_version_label: "1.1.0".into(),
            line: PackLine {
                minecraft: "1.21.1".into(),
                loader: Some(PackLoaderKind::Fabric),
            },
            platform_files: 12,
            bundled_files: 3,
            ask_first: vec![ConfirmReason::NewDependency {
                platform: Platform::Modrinth,
                project_id: "NewMod01".into(),
                title: "New Mod".into(),
                created_at: None,
                downloads: 42,
            }],
            digest: "0123456789abcdef".into(),
        };
        let json = serde_json::to_value(&preview).unwrap();
        assert_eq!(json["platform_files"], 12);
        assert_eq!(json["bundled_files"], 3);
        assert_eq!(
            json["ask_first"],
            serde_json::json!([{
                "key": "new_dependency:modrinth:NewMod01",
                "kind": "new_dependency",
                "platform": "modrinth",
                "project_id": "NewMod01",
                "title": "New Mod",
                "created_at": null,
                "downloads": 42,
            }])
        );
    }
}
