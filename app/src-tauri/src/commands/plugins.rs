//! 插件系统：概览与总开关，以及各命令共用的 DTO。
//!
//! 插件只在预览版与本机构建里有（`petalfall_core::plugin::gate`）；不可用的构建里概览照常返回
//! `available: false`、列表为空，其余命令一律报 `plugin_unavailable`。渲染、联网出口、安装与索引的命令
//! 各在 `commands/plugins/` 下的子模块里，子模块声明加在本文件。
//!
//! 出参字段一律 snake_case，与 `app/src/ipc/plugins.ts` 的类型逐字段对应。

pub mod index;
pub mod install;
pub mod open_url;
pub mod runtime;

use petalfall_core::plugin::manifest::{Author, SettingContrib};
use petalfall_core::plugin::model::{
    CommandView, IndexEntryView, IndexLatest, IndexView, InstallPreview, Overview, PanelView,
    PendingUpdateView, PermissionView, PluginSummary,
};
use petalfall_core::plugin::{PluginError, PluginStatus, PluginSystem};
use petalfall_core::plugin_revocation::RevocationSource;
use serde::Serialize;
use serde_json::{Map, Value};
use tauri::{AppHandle, Manager, State};

use crate::commands::CommandError;
use crate::facade::Facade;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PluginPermissionDto {
    /// 权限键：network:<主机>、open_url:<主机>、instances.read、notify。
    pub key: String,
    pub kind: &'static str,
    pub host: Option<String>,
    pub reason: String,
    pub granted: bool,
    pub wide: bool,
}

impl From<PermissionView> for PluginPermissionDto {
    fn from(view: PermissionView) -> Self {
        Self {
            key: view.key,
            kind: view.kind.as_str(),
            host: view.host,
            reason: view.reason,
            granted: view.granted,
            wide: view.wide,
        }
    }
}

fn permissions(views: Vec<PermissionView>) -> Vec<PluginPermissionDto> {
    views.into_iter().map(Into::into).collect()
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PluginCommandDto {
    pub id: String,
    pub title: String,
    pub keywords: Vec<String>,
    /// 纯声明的打开网址命令；带代码的为 null。
    pub open_url: Option<String>,
}

impl From<CommandView> for PluginCommandDto {
    fn from(view: CommandView) -> Self {
        Self {
            id: view.id,
            title: view.title,
            keywords: view.keywords,
            open_url: view.open_url,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PluginPanelDto {
    pub id: String,
    pub title: String,
    pub estimated_rows: u8,
    /// 上次渲染记下的行数；没渲染过为 null。
    pub shape_rows: Option<u32>,
}

impl From<PanelView> for PluginPanelDto {
    fn from(view: PanelView) -> Self {
        Self {
            id: view.id,
            title: view.title,
            estimated_rows: view.estimated_rows,
            shape_rows: view.shape_rows,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PluginChoiceOptionDto {
    pub value: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PluginSettingDto {
    Toggle {
        key: String,
        title: String,
        default: bool,
    },
    Choice {
        key: String,
        title: String,
        options: Vec<PluginChoiceOptionDto>,
        default: String,
    },
    Number {
        key: String,
        title: String,
        min: f64,
        max: f64,
        step: f64,
        default: f64,
    },
}

impl From<SettingContrib> for PluginSettingDto {
    fn from(setting: SettingContrib) -> Self {
        match setting {
            SettingContrib::Toggle {
                key,
                title,
                default,
            } => Self::Toggle {
                key: key.as_str().to_owned(),
                title,
                default,
            },
            SettingContrib::Choice {
                key,
                title,
                options,
                default,
            } => Self::Choice {
                key: key.as_str().to_owned(),
                title,
                options: options
                    .into_iter()
                    .map(|option| PluginChoiceOptionDto {
                        value: option.value,
                        label: option.title,
                    })
                    .collect(),
                default,
            },
            SettingContrib::Number {
                key,
                title,
                min,
                max,
                step,
                default,
            } => Self::Number {
                key: key.as_str().to_owned(),
                title,
                min,
                max,
                step,
                default,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PluginPendingUpdateDto {
    pub version: String,
    pub added_permissions: Vec<PluginPermissionDto>,
}

impl From<PendingUpdateView> for PluginPendingUpdateDto {
    fn from(view: PendingUpdateView) -> Self {
        Self {
            version: view.version,
            added_permissions: permissions(view.added_permissions),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PluginSummaryDto {
    pub id: String,
    pub name: String,
    pub description: String,
    /// 读不出清单的原因；读得出时没有这个键。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest_error: Option<String>,
    pub version: String,
    pub previous_version: Option<String>,
    /// index、package、folder。
    pub source: String,
    pub publisher_fingerprint: Option<String>,
    pub license: String,
    pub repository: Option<String>,
    pub enabled: bool,
    pub status: PluginStatus,
    pub has_icon: bool,
    pub has_code: bool,
    pub permissions: Vec<PluginPermissionDto>,
    pub pending_update: Option<PluginPendingUpdateDto>,
    pub update_available: Option<String>,
    pub commands: Vec<PluginCommandDto>,
    pub panels: Vec<PluginPanelDto>,
    pub settings: Vec<PluginSettingDto>,
    pub settings_values: Map<String, Value>,
}

impl From<PluginSummary> for PluginSummaryDto {
    fn from(summary: PluginSummary) -> Self {
        let contributions = summary.contributions;
        Self {
            id: summary.id,
            name: summary.name,
            description: summary.description,
            manifest_error: summary.manifest_error,
            version: summary.version,
            previous_version: summary.previous_version,
            source: summary.source,
            publisher_fingerprint: summary.publisher_fingerprint,
            license: summary.license,
            repository: summary.repository,
            enabled: summary.enabled,
            status: summary.status,
            has_icon: summary.has_icon,
            has_code: summary.has_code,
            permissions: permissions(summary.permissions),
            pending_update: summary.pending_update.map(Into::into),
            update_available: summary.update_available,
            commands: contributions.commands.into_iter().map(Into::into).collect(),
            panels: contributions.panels.into_iter().map(Into::into).collect(),
            settings: contributions.settings.into_iter().map(Into::into).collect(),
            settings_values: summary.settings_values,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PluginOverviewDto {
    pub available: bool,
    pub system_enabled: bool,
    pub developer_mode: bool,
    pub api_level: u32,
    pub experimental: bool,
    pub registry_recovered: bool,
    pub runtime_off: bool,
    pub index_updated_at: Option<u64>,
    pub plugins: Vec<PluginSummaryDto>,
}

impl From<Overview> for PluginOverviewDto {
    fn from(overview: Overview) -> Self {
        Self {
            available: overview.available,
            system_enabled: overview.system_enabled,
            developer_mode: overview.developer_mode,
            api_level: overview.api_level,
            experimental: overview.experimental,
            registry_recovered: overview.registry_recovered,
            runtime_off: overview.runtime_off,
            index_updated_at: overview.index_updated_at,
            plugins: overview.plugins.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PluginAuthorDto {
    pub name: String,
    pub url: Option<String>,
}

impl From<Author> for PluginAuthorDto {
    fn from(author: Author) -> Self {
        Self {
            name: author.name,
            url: author.url.map(String::from),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PluginInstallPreviewDto {
    pub token: String,
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub authors: Vec<PluginAuthorDto>,
    pub license: String,
    pub repository: Option<String>,
    pub source: String,
    pub signed: bool,
    pub publisher_fingerprint: Option<String>,
    pub installed_version: Option<String>,
    pub permissions: Vec<PluginPermissionDto>,
    pub added_permissions: Vec<String>,
    pub reads_and_sends: bool,
    pub has_code: bool,
}

impl From<InstallPreview> for PluginInstallPreviewDto {
    fn from(preview: InstallPreview) -> Self {
        Self {
            token: preview.token,
            id: preview.id,
            name: preview.name,
            description: preview.description,
            version: preview.version,
            authors: preview.authors.into_iter().map(Into::into).collect(),
            license: preview.license,
            repository: preview.repository,
            source: preview.source,
            signed: preview.signed,
            publisher_fingerprint: preview.publisher_fingerprint,
            installed_version: preview.installed_version,
            permissions: permissions(preview.permissions),
            added_permissions: preview.added_permissions,
            reads_and_sends: preview.reads_and_sends,
            has_code: preview.has_code,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PluginIndexLatestDto {
    pub version: String,
    pub api: u32,
    pub published_at: u64,
    pub size: u64,
}

impl From<IndexLatest> for PluginIndexLatestDto {
    fn from(latest: IndexLatest) -> Self {
        Self {
            version: latest.version,
            api: latest.api,
            published_at: latest.published_at,
            size: latest.size,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PluginIndexEntryDto {
    pub id: String,
    pub name: String,
    pub description: String,
    pub license: String,
    pub repository: Option<String>,
    pub publisher_fingerprint: String,
    pub latest: Option<PluginIndexLatestDto>,
    pub needs_newer_launcher: bool,
    pub installed_version: Option<String>,
}

impl From<IndexEntryView> for PluginIndexEntryDto {
    fn from(entry: IndexEntryView) -> Self {
        Self {
            id: entry.id,
            name: entry.name,
            description: entry.description,
            license: entry.license,
            repository: entry.repository,
            publisher_fingerprint: entry.publisher_fingerprint,
            latest: entry.latest.map(Into::into),
            needs_newer_launcher: entry.needs_newer_launcher,
            installed_version: entry.installed_version,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PluginIndexDto {
    pub updated_at: Option<u64>,
    pub stale: bool,
    pub entries: Vec<PluginIndexEntryDto>,
}

impl From<IndexView> for PluginIndexDto {
    fn from(view: IndexView) -> Self {
        Self {
            updated_at: view.updated_at,
            stale: view.stale,
            entries: view.entries.into_iter().map(Into::into).collect(),
        }
    }
}

/// 界面描述：`root` 是校验过、按需标了 `screened` 的节点树。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PluginViewDto {
    pub view_version: u32,
    pub root: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PluginViewIssueDto {
    /// 出问题的节点路径，如 root.children[2].text。
    pub path: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PluginLogDto {
    pub text: String,
    /// 只给了最后 256 KiB。
    pub truncated: bool,
}

#[tauri::command]
pub async fn plugin_overview(
    plugins: State<'_, PluginSystem>,
) -> Result<PluginOverviewDto, CommandError> {
    Ok(plugins.overview().await?.into())
}

/// enabled、developer_mode 只改给了的那项；不可用的构建报 plugin_unavailable。
/// 打开插件系统时同步按本机缓存的吊销列表恢复远程开关与恶意撤回，不等后台冷启动延迟。
#[tauri::command]
pub async fn set_plugin_system(
    app: AppHandle,
    plugins: State<'_, PluginSystem>,
    enabled: Option<bool>,
    developer_mode: Option<bool>,
) -> Result<PluginOverviewDto, CommandError> {
    let revocations = if enabled == Some(true) && plugins.gate().available {
        Some(app.state::<Facade>().snapshot().await.revocation_source())
    } else {
        None
    };
    Ok(set_system_with_cached_revocations(
        plugins.inner(),
        &app.package_info().version,
        revocations.as_ref(),
        enabled,
        developer_mode,
    )
    .await?
    .into())
}

async fn set_system_with_cached_revocations(
    plugins: &PluginSystem,
    app_version: &semver::Version,
    revocations: Option<&RevocationSource>,
    enabled: Option<bool>,
    developer_mode: Option<bool>,
) -> Result<Overview, PluginError> {
    if enabled == Some(true) && plugins.gate().available {
        if let Some(source) = revocations {
            index::apply_cached_from_source(plugins, app_version, source).await;
        }
    }
    plugins.set_system(enabled, developer_mode).await
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use petalfall_base::proxy::ProxySetting;
    use petalfall_core::plugin::host::{InstanceDetail, InstanceInfo};
    use petalfall_core::plugin::install::InstallSource;
    use petalfall_core::plugin::launcher::{BoxFuture, LauncherError, LauncherServices};
    use petalfall_core::plugin::manifest::{LocalId, PluginId, MANIFEST_FILE};
    use petalfall_core::plugin::model::{ContributionsView, PluginEvent};
    use petalfall_core::plugin::paths::PluginPaths;
    use petalfall_core::plugin::permission::PermissionKind;
    use petalfall_core::plugin::registry::{disabled, source, Registry, RegistryEntry};
    use petalfall_core::plugin::system::PluginSystemConfig;
    use serde_json::json;

    use super::*;

    const KEY_A: &str = "RWQBAgMEBQYHCAOhB7/zzhC+HXDdGOdLwJln5NYwm6UNXx3chmQSVTG4";
    const REV_A3: &str = r#"{"format":"petalfall-revocations","serial":3,"issued_at":"2026-12-20T08:00:00Z","entries":[{"kind":"plugin_version","action":"malicious","id":"org.example.notice-board","versions":["1.4.0"]},{"kind":"plugin_package","action":"defect","sha256":"EFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEF"},{"kind":"plugin_switch","action":"off","launcher_versions":{"from":"1.1.0-dev.1","to":"1.1.0-dev.5"}},{"kind":"project","action":"block","platform":"modrinth","project_id":"AANobbMI"}]}"#;
    const REV_A3_SIG: &str = "untrusted comment: signature from minisign secret key\nRUQBAgMEBQYHCKSBBvoW7kQ4+dZWqecVzqePaLS78ghiJCrw78FH7PF/IEd93qZTCOMx1WlX5WHcOeAjxw0cA/+4tjlLmFzUVwQ=\ntrusted comment: timestamp:1766217600\tserial:3\nntmGIBKV2+LlDWloCz2bcCzTgzblL9Xlel6OVJ8x5lWrcMInpDeGs1LqWJmzko7KP+9c1prsnOwEkn8NYB8xAA==\n";

    struct FakeLauncher;

    impl LauncherServices for FakeLauncher {
        fn list_instances(&self) -> BoxFuture<'_, Result<Vec<InstanceInfo>, LauncherError>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn instance_detail<'a>(
            &'a self,
            _id: &'a str,
        ) -> BoxFuture<'a, Result<Option<InstanceDetail>, LauncherError>> {
            Box::pin(async { Ok(None) })
        }
        fn instance_store_dir<'a>(
            &'a self,
            _id: &'a str,
        ) -> BoxFuture<'a, Result<Option<PathBuf>, LauncherError>> {
            Box::pin(async { Ok(None) })
        }
        fn emit(&self, _event: PluginEvent) {}
        fn proxy_setting(&self) -> ProxySetting {
            ProxySetting::Direct
        }
    }

    fn write_cached_revocations(dir: &Path) -> RevocationSource {
        let rev_dir = dir.join("revocations");
        std::fs::create_dir_all(&rev_dir).unwrap();
        std::fs::write(rev_dir.join("list.json"), REV_A3).unwrap();
        std::fs::write(rev_dir.join("list.json.minisig"), REV_A3_SIG).unwrap();
        RevocationSource {
            urls: Vec::new(),
            public_keys: vec![KEY_A.to_owned()],
            dir: rev_dir,
        }
    }

    fn summary() -> PluginSummary {
        PluginSummary {
            id: "org.example.notice-board".into(),
            name: "服务器公告板".into(),
            description: "显示服务器公告。".into(),
            manifest_error: None,
            version: "1.4.0".into(),
            previous_version: Some("1.3.2".into()),
            source: "index".into(),
            publisher_fingerprint: Some("5647 5aa7 5463 474c 0285 df5d bf2b cab7".into()),
            license: "MIT".into(),
            repository: None,
            enabled: true,
            status: PluginStatus::RevokedDefect,
            has_icon: true,
            has_code: true,
            permissions: vec![PermissionView {
                key: "network:*.example.org".into(),
                kind: PermissionKind::Network,
                host: Some("*.example.org".into()),
                reason: "读取公告".into(),
                granted: true,
                wide: true,
            }],
            pending_update: Some(PendingUpdateView {
                version: "1.5.0".into(),
                added_permissions: vec![PermissionView {
                    key: "instances.read".into(),
                    kind: PermissionKind::InstancesRead,
                    host: None,
                    reason: "列出实例".into(),
                    granted: false,
                    wide: false,
                }],
            }),
            update_available: Some("1.5.0".into()),
            contributions: ContributionsView {
                commands: vec![CommandView {
                    id: "refresh".into(),
                    title: "刷新".into(),
                    keywords: vec!["公告".into()],
                    open_url: None,
                }],
                panels: vec![PanelView {
                    id: "board".into(),
                    title: "公告".into(),
                    estimated_rows: 3,
                    shape_rows: None,
                }],
                settings: vec![SettingContrib::Choice {
                    key: LocalId::parse("board").unwrap(),
                    title: "公告板".into(),
                    options: vec![
                        petalfall_core::plugin::manifest::ChoiceOption {
                            value: "main".into(),
                            title: "主服".into(),
                        },
                        petalfall_core::plugin::manifest::ChoiceOption {
                            value: "test".into(),
                            title: "测试服".into(),
                        },
                    ],
                    default: "main".into(),
                }],
            },
            settings_values: Map::from_iter([("board".to_owned(), json!("test"))]),
        }
    }

    #[test]
    fn plugin_errors_map_to_codes_and_detail() {
        use crate::commands::error::code;
        use petalfall_core::plugin::{CallFailure, PluginError};

        let cases = [
            (PluginError::Unavailable, code::PLUGIN_UNAVAILABLE, None),
            (
                PluginError::SystemDisabled,
                code::PLUGIN_SYSTEM_DISABLED,
                None,
            ),
            (
                PluginError::Disabled {
                    id: "org.example.a".into(),
                    reason: None,
                },
                code::PLUGIN_DISABLED,
                Some(json!({"id": "org.example.a", "reason": null})),
            ),
            (
                PluginError::PermissionDenied {
                    id: "org.example.a".into(),
                    permission: "network:api.example.org".into(),
                },
                code::PLUGIN_PERMISSION_DENIED,
                Some(json!({"id": "org.example.a", "permission": "network:api.example.org"})),
            ),
            (
                PluginError::Revoked {
                    id: "org.example.a".into(),
                    malicious: true,
                },
                code::PLUGIN_REVOKED,
                Some(json!({"id": "org.example.a", "malicious": true})),
            ),
            (
                PluginError::CallFailed {
                    id: "org.example.a".into(),
                    failure: CallFailure::Timeout,
                    message: "超时".into(),
                },
                code::PLUGIN_CALL_FAILED,
                Some(json!({"id": "org.example.a", "failure": "timeout"})),
            ),
            (
                PluginError::InvalidArgument("缺少 id".into()),
                code::INVALID_ARGUMENT,
                None,
            ),
        ];
        for (err, expected_code, expected_detail) in cases {
            let message = err.to_string();
            let mapped = CommandError::from(err);
            assert_eq!(mapped.code, expected_code, "{message}");
            assert_eq!(mapped.message, message);
            assert_eq!(mapped.detail, expected_detail, "{message}");
        }

        let io = CommandError::from(PluginError::Io {
            path: "D:/Data/plugins/plugins.json".into(),
            source: std::io::Error::new(std::io::ErrorKind::PermissionDenied, "拒绝访问"),
        });
        assert_eq!(io.code, code::IO);
        let signature = CommandError::from(PluginError::SignatureInvalid(
            petalfall_base::sign::SignError::Mismatch,
        ));
        assert_eq!(signature.code, code::PLUGIN_SIGNATURE_INVALID);
        assert_eq!(
            signature
                .detail
                .as_ref()
                .and_then(|detail| detail.get("reason")),
            Some(&json!("签名与内容不匹配"))
        );
    }

    #[test]
    fn overview_serializes_with_the_front_end_field_names() {
        let dto = PluginOverviewDto::from(Overview {
            available: true,
            system_enabled: true,
            developer_mode: false,
            api_level: 1,
            experimental: true,
            registry_recovered: false,
            runtime_off: false,
            index_updated_at: Some(1_733_000_000_000),
            plugins: vec![summary()],
        });
        assert_eq!(
            serde_json::to_value(dto).unwrap(),
            json!({
                "available": true, "system_enabled": true, "developer_mode": false, "api_level": 1,
                "experimental": true, "registry_recovered": false, "runtime_off": false,
                "index_updated_at": 1_733_000_000_000u64,
                "plugins": [{
                    "id": "org.example.notice-board", "name": "服务器公告板", "description": "显示服务器公告。",
                    "version": "1.4.0", "previous_version": "1.3.2", "source": "index",
                    "publisher_fingerprint": "5647 5aa7 5463 474c 0285 df5d bf2b cab7",
                    "license": "MIT", "repository": null, "enabled": true, "status": "revoked_defect",
                    "has_icon": true, "has_code": true,
                    "permissions": [{"key": "network:*.example.org", "kind": "network", "host": "*.example.org",
                                     "reason": "读取公告", "granted": true, "wide": true}],
                    "pending_update": {"version": "1.5.0", "added_permissions": [
                        {"key": "instances.read", "kind": "instances.read", "host": null,
                         "reason": "列出实例", "granted": false, "wide": false}]},
                    "update_available": "1.5.0",
                    "commands": [{"id": "refresh", "title": "刷新", "keywords": ["公告"], "open_url": null}],
                    "panels": [{"id": "board", "title": "公告", "estimated_rows": 3, "shape_rows": null}],
                    "settings": [{"type": "choice", "key": "board", "title": "公告板",
                                  "options": [{"value": "main", "label": "主服"}, {"value": "test", "label": "测试服"}],
                                  "default": "main"}],
                    "settings_values": {"board": "test"},
                }],
            })
        );
    }

    #[tokio::test]
    async fn enabling_system_synchronously_applies_cached_runtime_switch_and_malicious_disable() {
        let data = tempfile::tempdir().unwrap();
        let app_version = semver::Version::parse("1.1.0-dev.3").unwrap();
        let id = PluginId::parse("org.example.notice-board").unwrap();
        let pkg_dir = PluginPaths::new(data.path())
            .package_dir(&id, &semver::Version::parse("1.4.0").unwrap());
        std::fs::create_dir_all(&pkg_dir).unwrap();
        std::fs::write(
            pkg_dir.join(MANIFEST_FILE),
            json!({
                "manifest_version": 1,
                "id": id.as_str(),
                "name": "服务器公告板",
                "description": "测试用。",
                "version": "1.4.0",
                "api": 1,
                "license": "MIT",
            })
            .to_string(),
        )
        .unwrap();

        let mut registry = Registry::empty();
        registry.system_enabled = false;
        registry.plugins.insert(
            id.as_str().into(),
            RegistryEntry {
                version: "1.4.0".into(),
                enabled: true,
                source: source::INDEX.into(),
                publisher_key: None,
                granted: Vec::new(),
                disabled_reason: None,
                previous_version: None,
                folder: None,
                package_sha256: None,
                crashes: Vec::new(),
                settings: Map::new(),
                pending_update: None,
                installed_at: None,
                extra: Map::new(),
            },
        );
        registry.save(data.path()).await.unwrap();
        let revocations = write_cached_revocations(data.path());

        let system = PluginSystem::open(PluginSystemConfig {
            data_dir: data.path().to_owned(),
            app_version: app_version.clone(),
            official_build: true,
            host: Arc::new(FakeLauncher),
        })
        .await
        .unwrap();
        assert!(!system.runtime_off());

        let overview = set_system_with_cached_revocations(
            &system,
            &app_version,
            Some(&revocations),
            Some(true),
            None,
        )
        .await
        .unwrap();
        assert!(overview.system_enabled);
        assert!(overview.runtime_off);
        assert!(system.runtime_off());
        assert!(matches!(
            system.ensure_running().await,
            Err(PluginError::RuntimeSwitchedOff)
        ));
        assert_eq!(overview.plugins.len(), 1);
        assert_eq!(overview.plugins[0].status, PluginStatus::RevokedMalicious);
        assert_eq!(
            system
                .entry(id.as_str())
                .await
                .unwrap()
                .disabled_reason
                .as_deref(),
            Some(disabled::REVOKED_MALICIOUS)
        );
    }

    #[tokio::test]
    async fn enabling_system_synchronously_refuses_cached_malicious_package_on_install() {
        let data = tempfile::tempdir().unwrap();
        // 1.1.0-dev.6 在 plugin_switch 区间（1.1.0-dev.1..=1.1.0-dev.5）之外，运行时保持开启，
        // 从而单独验证缓存的 known_malicious 立即拦下被撤回版本的安装。
        let app_version = semver::Version::parse("1.1.0-dev.6").unwrap();
        let mut registry = Registry::empty();
        registry.system_enabled = false;
        registry.developer_mode = true;
        registry.save(data.path()).await.unwrap();
        let revocations = write_cached_revocations(data.path());

        let folder = data.path().join("revoked-folder");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join(MANIFEST_FILE),
            json!({
                "manifest_version": 1,
                "id": "org.example.notice-board",
                "name": "服务器公告板",
                "description": "测试用。",
                "version": "1.4.0",
                "api": 1,
                "license": "MIT",
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(folder.join("LICENSE"), "MIT").unwrap();

        let system = PluginSystem::open(PluginSystemConfig {
            data_dir: data.path().to_owned(),
            app_version: app_version.clone(),
            official_build: true,
            host: Arc::new(FakeLauncher),
        })
        .await
        .unwrap();

        let overview = set_system_with_cached_revocations(
            &system,
            &app_version,
            Some(&revocations),
            Some(true),
            None,
        )
        .await
        .unwrap();
        assert!(overview.system_enabled);
        assert!(!overview.runtime_off);

        let err = system
            .preview_install(InstallSource::Folder { path: folder })
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                PluginError::Revoked {
                    ref id,
                    malicious: true
                } if id == "org.example.notice-board"
            ),
            "缓存中的恶意撤回条目应在开启系统后立即在预览阶段拦下安装，实际得到：{err:?}"
        );
    }

    #[tokio::test]
    async fn unavailable_build_does_not_apply_cached_revocations_when_enabling() {
        let data = tempfile::tempdir().unwrap();
        let app_version = semver::Version::parse("1.1.0-beta.1").unwrap();
        let revocations = write_cached_revocations(data.path());

        let system = PluginSystem::open(PluginSystemConfig {
            data_dir: data.path().to_owned(),
            app_version: app_version.clone(),
            official_build: true,
            host: Arc::new(FakeLauncher),
        })
        .await
        .unwrap();

        let err = set_system_with_cached_revocations(
            &system,
            &app_version,
            Some(&revocations),
            Some(true),
            None,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, PluginError::Unavailable));
        assert!(!system.runtime_off());
        assert!(!data.path().join("plugins").join("plugins.json").exists());
    }
}
