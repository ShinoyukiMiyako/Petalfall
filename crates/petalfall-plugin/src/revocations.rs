//! 维护者吊销列表里与插件有关的条目：四个种类怎样从列表里读出来，怎样与已装插件匹配，命中后写什么停用原因。
//!
//! 列表本身（取、验签、防回放、缓存）在 core 的吊销列表模块，它把认出的插件条目交给这里：撤回条目经
//! [`PluginSystem::apply_plugin_revocations`] 落到登记表，远程开关经 [`runtime_switched_off`] 算出本版本该不该
//! 停掉整个运行时。
//!
//! 种类与字段一经发出只能加（见 docs/architecture.md「发出后不能改的格式」）：
//! - `{"kind":"plugin_version","action":"malicious"|"defect","id":"…","versions":["1.3.0"]}`，`versions` 为空表示全部版本；
//! - `{"kind":"plugin_publisher","action":…,"publisher_key_sha256":"<64 位十六进制>"}`，按发布者公钥 32 字节的 SHA-256 匹配；
//! - `{"kind":"plugin_package","action":…,"sha256":"<64 位十六进制>"}`，按包的 sha256 匹配；
//! - `{"kind":"plugin_switch","action":"off","launcher_versions":{"from":"…","to":"…"}}`，落樱版本落在区间里（两端都含，
//!   按 semver 先后比）时整个插件运行时停用。
//!
//! 认识的种类里不认识的动作按最严处理：撤回按恶意，开关按停用。开关的边界缺了或读不懂，那一侧按不设限（同样是最严）。

use std::cmp::Ordering;
use std::collections::BTreeMap;

use petalfall_release::order::compare_versions;
use serde_json::{Map, Value};

use crate::manifest::PluginId;
use crate::model::{PluginError, PluginEvent, RUNTIME_OFF};
use crate::registry::{Registry, RegistryEntry, disabled, source};
use crate::system::{Change, PluginSystem};

/// 吊销列表里属于插件的种类。
pub mod kind {
    pub const VERSION: &str = "plugin_version";
    pub const PUBLISHER: &str = "plugin_publisher";
    pub const PACKAGE: &str = "plugin_package";
    pub const SWITCH: &str = "plugin_switch";
}

/// 撤回的轻重。先后有意义：同一个插件命中几条时取最重的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// 有缺陷：停用，用户可以自担风险重新启用。
    Defect,
    /// 恶意：停用，不可重新启用。
    Malicious,
}

impl Severity {
    fn disabled_reason(self) -> &'static str {
        match self {
            Severity::Defect => disabled::REVOKED_DEFECT,
            Severity::Malicious => disabled::REVOKED_MALICIOUS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RevocationTarget {
    /// 插件 id 加版本；`versions` 为空表示这个 id 的全部版本。
    Version {
        id: String,
        versions: Vec<semver::Version>,
    },
    /// 发布者公钥的 `petalfall_base::sign::key_sha256`，十六进制小写。
    Publisher { key_sha256: String },
    /// 插件包的 sha256，十六进制小写。
    Package { sha256: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginRevocation {
    pub severity: Severity,
    pub target: RevocationTarget,
}

/// 远程开关：落樱版本落在 `[from, to]` 里时整个插件运行时停用。`None` 表示那一侧不设限。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginSwitch {
    pub from: Option<semver::Version>,
    pub to: Option<semver::Version>,
}

impl PluginSwitch {
    pub fn covers(&self, launcher: &semver::Version) -> bool {
        self.from
            .as_ref()
            .is_none_or(|from| compare_versions(from, launcher) != Ordering::Greater)
            && self
                .to
                .as_ref()
                .is_none_or(|to| compare_versions(launcher, to) != Ordering::Greater)
    }
}

/// 列表里任一开关覆盖本版本，插件运行时就整体停用。
pub fn runtime_switched_off(switches: &[PluginSwitch], launcher: &semver::Version) -> bool {
    switches.iter().any(|switch| switch.covers(launcher))
}

/// 从列表里认出的一条插件条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginListEntry {
    Revocation(PluginRevocation),
    Switch(PluginSwitch),
}

/// 读一条条目。`kind` 不是插件的种类时为 None，交回列表模块按别的种类处理；是插件的种类而字段缺了、写法不对时
/// 报错（说明原因），列表模块整条跳过并记日志。
pub fn parse_entry(entry: &Map<String, Value>) -> Option<Result<PluginListEntry, String>> {
    let kind = entry.get("kind").and_then(Value::as_str)?;
    let parsed = match kind {
        kind::VERSION => version_target(entry).map(|target| revocation(entry, target)),
        kind::PUBLISHER => hex_field(entry, "publisher_key_sha256")
            .map(|key_sha256| revocation(entry, RevocationTarget::Publisher { key_sha256 })),
        kind::PACKAGE => hex_field(entry, "sha256")
            .map(|sha256| revocation(entry, RevocationTarget::Package { sha256 })),
        kind::SWITCH => Ok(PluginListEntry::Switch(switch(entry))),
        _ => return None,
    };
    Some(parsed)
}

/// 动作只有「缺陷」从轻；写明恶意的、没写的、这一版不认识的都按恶意。
fn revocation(entry: &Map<String, Value>, target: RevocationTarget) -> PluginListEntry {
    let severity = match entry.get("action").and_then(Value::as_str) {
        Some("defect") => Severity::Defect,
        _ => Severity::Malicious,
    };
    PluginListEntry::Revocation(PluginRevocation { severity, target })
}

fn version_target(entry: &Map<String, Value>) -> Result<RevocationTarget, String> {
    let id = entry
        .get("id")
        .and_then(Value::as_str)
        .ok_or("缺少字符串字段 id")?;
    PluginId::parse(id).map_err(|err| format!("插件 id {id} 不合规：{err}"))?;
    let versions = entry
        .get("versions")
        .and_then(Value::as_array)
        .ok_or("缺少数组字段 versions")?
        .iter()
        .map(|version| {
            let text = version.as_str().ok_or("versions 里有不是字符串的项")?;
            semver::Version::parse(text).map_err(|err| format!("版本号 {text} 无法解析：{err}"))
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(RevocationTarget::Version {
        id: id.to_owned(),
        versions,
    })
}

/// 64 位十六进制，读入转小写。
fn hex_field(entry: &Map<String, Value>, field: &'static str) -> Result<String, String> {
    let text = entry
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("缺少字符串字段 {field}"))?;
    if text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(text.to_ascii_lowercase())
    } else {
        Err(format!("{field} 不是 64 位十六进制"))
    }
}

fn switch(entry: &Map<String, Value>) -> PluginSwitch {
    let range = entry.get("launcher_versions").and_then(Value::as_object);
    let bound = |side: &str| {
        let text = range?.get(side)?.as_str()?;
        match semver::Version::parse(text) {
            Ok(version) => Some(version),
            Err(err) => {
                tracing::warn!(side, text, error = %err, "远程开关的版本边界读不懂，这一侧按不设限");
                None
            }
        }
    };
    PluginSwitch {
        from: bound("from"),
        to: bound("to"),
    }
}

/// 这次要处置的撤回条目。标为恶意的每次都处置：已经停用的写回同样的原因，什么都不变。标为缺陷的只在取到编号
/// 更高的列表时处置一次：用户自担风险重新启用之后，同一份列表不会再把它停掉。
pub fn revocations_to_apply(
    entries: &[PluginRevocation],
    newer_list: bool,
) -> Vec<PluginRevocation> {
    entries
        .iter()
        .filter(|entry| newer_list || entry.severity == Severity::Malicious)
        .cloned()
        .collect()
}

/// 一个插件命中的最重的一条。文件夹来源没有包与发布者，只按 id 与版本匹配。
fn strongest_match(
    id: &str,
    entry: &RegistryEntry,
    revocations: &[PluginRevocation],
) -> Option<Severity> {
    let folder = entry.source == source::FOLDER;
    revocations
        .iter()
        .filter(|revocation| match &revocation.target {
            RevocationTarget::Version {
                id: revoked,
                versions,
            } => {
                revoked == id
                    && (versions.is_empty() || version_listed(id, &entry.version, versions))
            }
            RevocationTarget::Publisher { key_sha256 } => {
                !folder && publisher_sha256(id, entry).as_deref() == Some(key_sha256.as_str())
            }
            RevocationTarget::Package { sha256 } => {
                !folder
                    && entry
                        .package_sha256
                        .as_deref()
                        .is_some_and(|installed| installed.eq_ignore_ascii_case(sha256))
            }
        })
        .map(|revocation| revocation.severity)
        .max()
}

/// 只差构建元数据的两个版本算同一版，与发布通道的先后一致。
fn version_listed(id: &str, installed: &str, versions: &[semver::Version]) -> bool {
    match semver::Version::parse(installed) {
        Ok(installed) => versions
            .iter()
            .any(|revoked| compare_versions(revoked, &installed) == Ordering::Equal),
        Err(err) => {
            tracing::warn!(id, version = installed, error = %err, "登记的插件版本号无法解析，按版本撤回时匹配不到它");
            false
        }
    }
}

fn publisher_sha256(id: &str, entry: &RegistryEntry) -> Option<String> {
    let key = entry.publisher_key.as_deref()?;
    match petalfall_base::sign::key_sha256(key) {
        Ok(digest) => Some(digest),
        Err(err) => {
            tracing::warn!(id, error = %err, "登记的发布者公钥无法解析，按发布者撤回时匹配不到它");
            None
        }
    }
}

/// 要写的停用原因：恶意盖过一切别的原因；缺陷不盖恶意，也不重写已有的缺陷。
fn planned(registry: &Registry, revocations: &[PluginRevocation]) -> BTreeMap<String, Severity> {
    registry
        .plugins
        .iter()
        .filter_map(|(id, entry)| {
            let severity = strongest_match(id, entry, revocations)?;
            let current = entry.disabled_reason.as_deref();
            let changes = match severity {
                Severity::Malicious => current != Some(disabled::REVOKED_MALICIOUS),
                Severity::Defect => !matches!(
                    current,
                    Some(disabled::REVOKED_MALICIOUS | disabled::REVOKED_DEFECT)
                ),
            };
            changes.then(|| (id.clone(), severity))
        })
        .collect()
}

impl PluginSystem {
    /// 把吊销列表里的插件条目落到登记表：按 id 与版本、发布者公钥的 SHA-256、包的 sha256 匹配（旁加载的包同样匹配，
    /// 文件夹来源只按 id 与版本）；恶意写 `revoked_malicious`，缺陷写 `revoked_defect`，并推 `Disabled`。
    /// `runtime_off` 是本版本有没有被远程开关覆盖：变化时改远程开关的状态并广播 `Change::All`，运行时据此丢掉全部实例，
    /// 前端重读概览；关上时给原本能运行的插件各推一条 `Disabled`（原因 `runtime_off`）。
    ///
    /// 什么都不用改时不写盘、不广播：广播会让运行时丢掉在跑的实例，而这个函数每次后台检查都会调。
    /// 不可用的构建什么都不做，登记表不被改写。
    pub async fn apply_plugin_revocations(
        &self,
        entries: &[PluginRevocation],
        runtime_off: bool,
    ) -> Result<(), PluginError> {
        if !self.gate().available {
            return Ok(());
        }
        self.set_known_malicious(
            entries
                .iter()
                .filter(|entry| entry.severity == Severity::Malicious)
                .cloned()
                .collect(),
        );
        let switched = self.runtime_off() != runtime_off;
        if switched {
            self.set_runtime_off(runtime_off);
            tracing::warn!(runtime_off, "维护者的远程开关改变了插件运行时的状态");
        }
        // 先按盘上的登记表算一遍要改什么。登记表落盘成功才换进内存，盘上的就是当前的；漏算的（这一刻刚装上的插件）
        // 下次检查再补，锁内还会按内存里的表重算一遍。
        let on_disk = Registry::load(self.paths().data_dir())?;
        let expected = planned(&on_disk, entries);
        if expected.is_empty() && !switched {
            return Ok(());
        }
        let mut names = BTreeMap::new();
        for id in expected.keys() {
            names.insert(id.clone(), self.plugin_name(id).await);
        }
        let change = match (switched, expected.keys().next()) {
            (false, Some(only)) if expected.len() == 1 => Change::Plugin(only.clone()),
            _ => Change::All,
        };
        let applied = self
            .update_registry(change, |registry| {
                let applied = planned(registry, entries);
                for (id, severity) in &applied {
                    if let Some(entry) = registry.plugins.get_mut(id) {
                        entry.disabled_reason = Some(severity.disabled_reason().to_owned());
                    }
                }
                Ok(applied)
            })
            .await?;
        let revoked_now: Vec<String> = applied.keys().cloned().collect();
        for (id, severity) in applied {
            tracing::warn!(
                id,
                reason = severity.disabled_reason(),
                "插件已被维护者撤回并停用"
            );
            let plugin_name = match names.remove(&id) {
                Some(name) => name,
                None => self.plugin_name(&id).await,
            };
            self.host().emit(PluginEvent::Disabled {
                plugin_id: id,
                plugin_name,
                reason: severity.disabled_reason().to_owned(),
            });
        }
        // 远程开关刚关上：原本能运行的插件逐个告知。本来就停着的、这次已按撤回告知过的不再说。
        if switched && runtime_off {
            for (id, entry) in &on_disk.plugins {
                if entry.enabled && entry.disabled_reason.is_none() && !revoked_now.contains(id) {
                    self.host().emit(PluginEvent::Disabled {
                        plugin_id: id.clone(),
                        plugin_name: self.plugin_name(id).await,
                        reason: RUNTIME_OFF.to_owned(),
                    });
                }
            }
        }
        Ok(())
    }

    /// 安装、更新与回退在改登记表的同一步里调，`entry` 是即将落下的登记项：命中最近一次吊销列表里标为恶意的条目时
    /// 拒绝，这一步什么都不落。否则卸载后重装、旁加载已被撤回的包、自动更新到被撤回的版本，都要等下一次检查才停得下来，
    /// 这期间插件照常激活。标为缺陷的不拦：它只在取到编号更高的列表时处置一次，用户可以自担风险用它。
    pub(crate) fn refuse_revoked(
        &self,
        id: &str,
        entry: &RegistryEntry,
    ) -> Result<(), PluginError> {
        if strongest_match(id, entry, &self.known_malicious()) == Some(Severity::Malicious) {
            tracing::warn!(id, version = %entry.version, "要落下的插件版本已被维护者标为恶意，拒绝");
            Err(PluginError::Revoked {
                id: id.to_owned(),
                malicious: true,
            })
        } else {
            Ok(())
        }
    }

    /// 停用通知里显示的名称。清单读不出来（包被删坏了）时退回 id：撤回照样要落地、要告诉用户，名称只是显示用的。
    async fn plugin_name(&self, id: &str) -> String {
        match self.installed(id).await {
            Ok(installed) => installed.manifest.name,
            Err(err) => {
                tracing::warn!(id, error = %petalfall_base::error_with_causes(&err), "读不出被撤回插件的清单，通知里用 id 代替名称");
                id.to_owned()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex as StdMutex};

    use petalfall_base::proxy::ProxySetting;
    use serde_json::json;

    use super::*;
    use crate::host::{InstanceDetail, InstanceInfo};
    use crate::launcher::{BoxFuture, LauncherError, LauncherServices};
    use crate::manifest::MANIFEST_FILE;
    use crate::paths::PluginPaths;
    use crate::system::PluginSystemConfig;

    // 与 petalfall-base sign.rs 测试同一对钥。
    const KEY_A: &str = "RWQBAgMEBQYHCAOhB7/zzhC+HXDdGOdLwJln5NYwm6UNXx3chmQSVTG4";
    const KEY_A_SHA256: &str = "56475aa75463474c0285df5dbf2bcab73da651358839e9b77481b2eab107708c";
    const KEY_B: &str = "RWQREhMUFRYXGCmsuuFBvMrwsi4alNNNC8c2HlJtC/4SyJeUvJMilm3X";
    const PACKAGE_SHA256: &str = "efefefefefefefefefefefefefefefefefefefefefefefefefefefefefefefef";

    #[derive(Default)]
    struct FakeLauncher {
        events: StdMutex<Vec<PluginEvent>>,
    }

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
        fn emit(&self, event: PluginEvent) {
            self.events.lock().unwrap().push(event);
        }
        fn proxy_setting(&self) -> ProxySetting {
            ProxySetting::Direct
        }
    }

    fn version(text: &str) -> semver::Version {
        semver::Version::parse(text).unwrap()
    }

    fn entry(source_kind: &str, version: &str) -> RegistryEntry {
        RegistryEntry {
            version: version.into(),
            enabled: true,
            source: source_kind.into(),
            publisher_key: None,
            granted: vec![],
            disabled_reason: None,
            previous_version: None,
            folder: None,
            package_sha256: None,
            crashes: vec![],
            settings: Map::new(),
            pending_update: None,
            installed_at: None,
            extra: Map::new(),
        }
    }

    fn manifest(id: &str, name: &str, version: &str) -> String {
        json!({
            "manifest_version": 1, "id": id, "name": name, "description": "测试用。",
            "version": version, "api": 1, "license": "MIT",
        })
        .to_string()
    }

    async fn open(data_dir: &Path, registry: Registry) -> (PluginSystem, Arc<FakeLauncher>) {
        registry.save(data_dir).await.unwrap();
        let launcher = Arc::new(FakeLauncher::default());
        let system = PluginSystem::open(PluginSystemConfig {
            data_dir: data_dir.to_owned(),
            app_version: version("1.1.0-dev.3"),
            official_build: true,
            host: launcher.clone(),
        })
        .await
        .unwrap();
        (system, launcher)
    }

    fn parsed(value: Value) -> Option<Result<PluginListEntry, String>> {
        parse_entry(value.as_object().unwrap())
    }

    fn revoke(severity: Severity, target: RevocationTarget) -> PluginRevocation {
        PluginRevocation { severity, target }
    }

    fn by_version(id: &str, versions: &[&str]) -> RevocationTarget {
        RevocationTarget::Version {
            id: id.into(),
            versions: versions.iter().map(|text| version(text)).collect(),
        }
    }

    fn saved_reason(data_dir: &Path, id: &str) -> Option<String> {
        Registry::load(data_dir).unwrap().plugins[id]
            .disabled_reason
            .clone()
    }

    #[test]
    fn each_plugin_kind_parses_and_unknown_actions_count_as_malicious() {
        assert_eq!(
            parsed(
                json!({"kind": "plugin_version", "action": "defect", "id": "org.example.a", "versions": ["1.3.0"]})
            ),
            Some(Ok(PluginListEntry::Revocation(revoke(
                Severity::Defect,
                by_version("org.example.a", &["1.3.0"])
            ))))
        );
        assert_eq!(
            parsed(
                json!({"kind": "plugin_publisher", "action": "quarantine", "publisher_key_sha256": KEY_A_SHA256.to_uppercase()})
            ),
            Some(Ok(PluginListEntry::Revocation(revoke(
                Severity::Malicious,
                RevocationTarget::Publisher {
                    key_sha256: KEY_A_SHA256.into()
                }
            ))))
        );
        assert_eq!(
            parsed(json!({"kind": "plugin_package", "sha256": PACKAGE_SHA256})),
            Some(Ok(PluginListEntry::Revocation(revoke(
                Severity::Malicious,
                RevocationTarget::Package {
                    sha256: PACKAGE_SHA256.into()
                }
            ))))
        );
        assert_eq!(
            parsed(
                json!({"kind": "plugin_switch", "action": "pause", "launcher_versions": {"from": "1.1.0-dev.1", "to": "不是版本"}})
            ),
            Some(Ok(PluginListEntry::Switch(PluginSwitch {
                from: Some(version("1.1.0-dev.1")),
                to: None,
            })))
        );
        assert_eq!(parsed(json!({"kind": "project", "action": "block"})), None);
    }

    #[test]
    fn malformed_plugin_entries_are_errors() {
        for value in [
            json!({"kind": "plugin_version", "action": "malicious", "id": "org.example.a"}),
            json!({"kind": "plugin_version", "id": "../escape", "versions": []}),
            json!({"kind": "plugin_version", "id": "org.example.a", "versions": ["1.x"]}),
            json!({"kind": "plugin_publisher", "publisher_key_sha256": "abcd"}),
            json!({"kind": "plugin_package", "sha256": "z".repeat(64)}),
        ] {
            assert!(matches!(parsed(value.clone()), Some(Err(_))), "{value}");
        }
    }

    #[test]
    fn switch_range_includes_both_ends_only() {
        let switch = PluginSwitch {
            from: Some(version("1.1.0-dev.2")),
            to: Some(version("1.1.0-dev.5")),
        };
        assert!(!switch.covers(&version("1.1.0-dev.1")));
        assert!(switch.covers(&version("1.1.0-dev.2")));
        assert!(switch.covers(&version("1.1.0-dev.5+build.7")));
        assert!(!switch.covers(&version("1.1.0-dev.6")));
        assert!(!switch.covers(&version("1.1.0")));
        let open_below = PluginSwitch {
            from: None,
            to: Some(version("1.0.0")),
        };
        assert!(runtime_switched_off(
            &[switch.clone(), open_below.clone()],
            &version("0.9.0")
        ));
        assert!(!runtime_switched_off(
            &[switch, open_below],
            &version("1.0.1")
        ));
    }

    #[test]
    fn defects_wait_for_a_newer_list() {
        let malicious = revoke(Severity::Malicious, by_version("org.example.a", &[]));
        let defect = revoke(Severity::Defect, by_version("org.example.b", &[]));
        let both = [malicious.clone(), defect.clone()];
        assert_eq!(revocations_to_apply(&both, true), both);
        assert_eq!(revocations_to_apply(&both, false), [malicious]);
    }

    #[tokio::test]
    async fn malicious_version_is_disabled_and_announced() {
        let data = tempfile::tempdir().unwrap();
        let paths = PluginPaths::new(data.path());
        let id = PluginId::parse("org.example.notice-board").unwrap();
        let package = paths.package_dir(&id, &version("1.4.0"));
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(
            package.join(MANIFEST_FILE),
            manifest(id.as_str(), "服务器公告板", "1.4.0"),
        )
        .unwrap();
        let mut registry = Registry::empty();
        registry
            .plugins
            .insert(id.as_str().into(), entry(source::INDEX, "1.4.0"));
        registry
            .plugins
            .insert("org.example.other".into(), entry(source::INDEX, "1.4.0"));
        let (system, launcher) = open(data.path(), registry).await;
        let mut changes = system.subscribe();

        system
            .apply_plugin_revocations(
                &[revoke(
                    Severity::Malicious,
                    by_version(id.as_str(), &["1.3.0", "1.4.0"]),
                )],
                false,
            )
            .await
            .unwrap();

        assert_eq!(
            saved_reason(data.path(), id.as_str()).as_deref(),
            Some(disabled::REVOKED_MALICIOUS)
        );
        assert_eq!(saved_reason(data.path(), "org.example.other"), None);
        assert_eq!(
            changes.try_recv().unwrap(),
            Change::Plugin(id.as_str().into())
        );
        assert_eq!(
            *launcher.events.lock().unwrap(),
            [
                PluginEvent::RegistryChanged,
                PluginEvent::Disabled {
                    plugin_id: id.as_str().into(),
                    plugin_name: "服务器公告板".into(),
                    reason: disabled::REVOKED_MALICIOUS.into(),
                },
            ]
        );
        assert!(!system.runtime_off());
    }

    #[tokio::test]
    async fn publisher_and_package_match_sideloads_but_folders_only_by_version() {
        let data = tempfile::tempdir().unwrap();
        let mut registry = Registry::empty();
        registry.plugins.insert(
            "org.example.signed".into(),
            RegistryEntry {
                publisher_key: Some(KEY_A.into()),
                ..entry(source::PACKAGE, "2.0.0")
            },
        );
        registry.plugins.insert(
            "org.example.other-key".into(),
            RegistryEntry {
                publisher_key: Some(KEY_B.into()),
                ..entry(source::INDEX, "2.0.0")
            },
        );
        registry.plugins.insert(
            "org.example.unsigned".into(),
            RegistryEntry {
                package_sha256: Some(PACKAGE_SHA256.to_uppercase()),
                ..entry(source::PACKAGE, "0.1.0")
            },
        );
        registry.plugins.insert(
            "org.example.folder".into(),
            RegistryEntry {
                publisher_key: Some(KEY_A.into()),
                package_sha256: Some(PACKAGE_SHA256.into()),
                ..entry(source::FOLDER, "0.0.1")
            },
        );
        let (system, launcher) = open(data.path(), registry).await;

        system
            .apply_plugin_revocations(
                &[
                    revoke(
                        Severity::Defect,
                        RevocationTarget::Publisher {
                            key_sha256: KEY_A_SHA256.into(),
                        },
                    ),
                    revoke(
                        Severity::Malicious,
                        RevocationTarget::Package {
                            sha256: PACKAGE_SHA256.into(),
                        },
                    ),
                ],
                false,
            )
            .await
            .unwrap();

        assert_eq!(
            saved_reason(data.path(), "org.example.signed").as_deref(),
            Some(disabled::REVOKED_DEFECT)
        );
        assert_eq!(saved_reason(data.path(), "org.example.other-key"), None);
        assert_eq!(
            saved_reason(data.path(), "org.example.unsigned").as_deref(),
            Some(disabled::REVOKED_MALICIOUS)
        );
        assert_eq!(saved_reason(data.path(), "org.example.folder"), None);
        // 清单读不出来时通知里用 id 代替名称。
        let disabled_ids: Vec<(String, String)> = launcher
            .events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                PluginEvent::Disabled {
                    plugin_id,
                    plugin_name,
                    ..
                } => Some((plugin_id.clone(), plugin_name.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            disabled_ids,
            [
                (
                    "org.example.signed".to_owned(),
                    "org.example.signed".to_owned()
                ),
                (
                    "org.example.unsigned".to_owned(),
                    "org.example.unsigned".to_owned()
                ),
            ]
        );

        system
            .apply_plugin_revocations(
                &[revoke(
                    Severity::Malicious,
                    by_version("org.example.folder", &[]),
                )],
                false,
            )
            .await
            .unwrap();
        assert_eq!(
            saved_reason(data.path(), "org.example.folder").as_deref(),
            Some(disabled::REVOKED_MALICIOUS)
        );
    }

    #[tokio::test]
    async fn defect_never_downgrades_and_nothing_to_change_writes_nothing() {
        let data = tempfile::tempdir().unwrap();
        let mut registry = Registry::empty();
        registry.plugins.insert(
            "org.example.a".into(),
            RegistryEntry {
                disabled_reason: Some(disabled::REVOKED_MALICIOUS.into()),
                ..entry(source::INDEX, "1.0.0")
            },
        );
        registry.plugins.insert(
            "org.example.b".into(),
            RegistryEntry {
                disabled_reason: Some(disabled::CRASHED.into()),
                ..entry(source::INDEX, "1.0.0")
            },
        );
        let (system, launcher) = open(data.path(), registry).await;
        let mut changes = system.subscribe();
        let defect_a = revoke(Severity::Defect, by_version("org.example.a", &[]));

        system
            .apply_plugin_revocations(std::slice::from_ref(&defect_a), false)
            .await
            .unwrap();
        system
            .apply_plugin_revocations(
                &[revoke(
                    Severity::Malicious,
                    by_version("org.example.a", &[]),
                )],
                false,
            )
            .await
            .unwrap();
        assert!(changes.try_recv().is_err(), "没有要改的就不广播");
        assert!(launcher.events.lock().unwrap().is_empty());

        system
            .apply_plugin_revocations(
                &[
                    defect_a,
                    revoke(Severity::Defect, by_version("org.example.b", &[])),
                ],
                false,
            )
            .await
            .unwrap();
        assert_eq!(
            saved_reason(data.path(), "org.example.a").as_deref(),
            Some(disabled::REVOKED_MALICIOUS)
        );
        assert_eq!(
            saved_reason(data.path(), "org.example.b").as_deref(),
            Some(disabled::REVOKED_DEFECT)
        );
    }

    #[tokio::test]
    async fn runtime_switch_changes_broadcast_once() {
        let data = tempfile::tempdir().unwrap();
        let mut registry = Registry::empty();
        registry.system_enabled = true;
        registry
            .plugins
            .insert("org.example.running".into(), entry(source::INDEX, "1.0.0"));
        registry.plugins.insert(
            "org.example.user-off".into(),
            RegistryEntry {
                enabled: false,
                ..entry(source::INDEX, "1.0.0")
            },
        );
        registry.plugins.insert(
            "org.example.crashed".into(),
            RegistryEntry {
                disabled_reason: Some(disabled::CRASHED.into()),
                ..entry(source::INDEX, "1.0.0")
            },
        );
        let (system, launcher) = open(data.path(), registry).await;
        let mut changes = system.subscribe();

        system.apply_plugin_revocations(&[], true).await.unwrap();
        assert!(system.runtime_off());
        assert!(matches!(
            system.ensure_running().await,
            Err(PluginError::RuntimeSwitchedOff)
        ));
        assert_eq!(changes.try_recv().unwrap(), Change::All);
        // 只有原本能运行的那个被告知；清单读不出来时用 id 代替名称。
        assert_eq!(
            *launcher.events.lock().unwrap(),
            [
                PluginEvent::RegistryChanged,
                PluginEvent::Disabled {
                    plugin_id: "org.example.running".into(),
                    plugin_name: "org.example.running".into(),
                    reason: RUNTIME_OFF.into(),
                },
            ]
        );
        launcher.events.lock().unwrap().clear();

        system.apply_plugin_revocations(&[], true).await.unwrap();
        assert!(changes.try_recv().is_err(), "开关没变就不再广播");
        assert!(launcher.events.lock().unwrap().is_empty());

        system.apply_plugin_revocations(&[], false).await.unwrap();
        assert!(!system.runtime_off());
        system.ensure_running().await.unwrap();
        assert_eq!(changes.try_recv().unwrap(), Change::All);
        assert_eq!(
            *launcher.events.lock().unwrap(),
            [PluginEvent::RegistryChanged]
        );
    }

    #[tokio::test]
    async fn unavailable_build_ignores_revocations() {
        let data = tempfile::tempdir().unwrap();
        let mut registry = Registry::empty();
        registry
            .plugins
            .insert("org.example.a".into(), entry(source::INDEX, "1.0.0"));
        registry.save(data.path()).await.unwrap();
        let before = std::fs::read(data.path().join("plugins/plugins.json")).unwrap();
        let launcher = Arc::new(FakeLauncher::default());
        let beta = PluginSystem::open(PluginSystemConfig {
            data_dir: data.path().to_owned(),
            app_version: version("1.1.0-beta.1"),
            official_build: true,
            host: launcher.clone(),
        })
        .await
        .unwrap();

        beta.apply_plugin_revocations(
            &[revoke(
                Severity::Malicious,
                by_version("org.example.a", &[]),
            )],
            true,
        )
        .await
        .unwrap();

        assert_eq!(
            std::fs::read(data.path().join("plugins/plugins.json")).unwrap(),
            before
        );
        assert!(!beta.runtime_off());
        assert!(launcher.events.lock().unwrap().is_empty());
    }
}
