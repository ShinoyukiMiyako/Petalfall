//! 安装、更新、回退、卸载，以及详情页里的启用、权限与设置。改登记表一律经 [`PluginSystem::update_registry`]。
//!
//! 安装分两步：[`PluginSystem::preview_install`] 取包、校验、解到 `staging/<token>/` 并给出预览；用户看过权限、
//! 点了安装，[`PluginSystem::install_previewed`] 凭 token 落盘。不登记任务：包不超过 8 MiB，几秒内做完。
//!
//! 发布者公钥在第一次安装时固定，之后同一 id 的包必须出自同一把钥（还没固定过的可以固定新钥）。不做换钥交接：
//! 换了钥一律拒装，已装的停在旧版本。从索引装的包，完整性由验过签的索引里的 sha256 担保，发布者取索引条目里的公钥。
//! 旁加载的 `.pfplugin` 旁边有 `<文件名>.minisig` 时验签：用已固定的钥，没固定过就用索引条目里的钥；两处都没有，
//! 本机无从知道发布者，按未签名处理。
//!
//! `packages/<id>/` 下只留当前、上一版与待确认的那一版。自动更新在索引刷新后跑，三条同时成立才装：同一把发布者钥、
//! 权限是已授予集合的子集、该版本在索引里发布满 24 小时。只差权限一条的，包解好放着等用户确认（`pending_update`），
//! 旧版本照常工作。

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use petalfall_base::screen::{Screen, screen};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use tokio::sync::broadcast::error::RecvError;

use crate::manifest::{
    Incompatibility, MANIFEST_FILE, Manifest, PluginId, SettingContrib, check_compatible,
    parse_manifest,
};
use crate::model::{
    IndexVersion, InstallPreview, PermissionView, PluginError, PluginEvent, PluginSummary,
    permission_key,
};
use crate::package::{
    self, IMAGE_MAX_BYTES, PACKAGE_MAX_BYTES, Package, PackageError, SIGNATURE_SUFFIX, Signature,
};
use crate::paths::PluginPaths;
use crate::permission::{HostPattern, PermissionKind};
use crate::registry::{
    GrantRecord, PendingUpdate, Registry, RegistryEntry, disabled, host_text, source,
};
use crate::system::{Change, Gate, PluginSystem};

/// 预览暂存的有效期。过期的在下次预览前与启动时清掉。
pub const STAGING_TTL: Duration = Duration::from_secs(10 * 60);
/// 自动更新前该版本要在索引里发布满这么久，给撤回留出窗口。
pub const AUTO_UPDATE_DELAY: Duration = Duration::from_secs(24 * 60 * 60);

const STAGED_FILE: &str = "staged.json";
const STAGED_PACKAGE_DIR: &str = "package";
const STAGED_ICON: &str = "icon.png";
const TOKEN_HEX_CHARS: usize = 32;
/// `packages/<id>/<版本>.sha256`：那一版包的 sha256。回退时登记表要换回那一版的摘要，吊销按它匹配。
const SHA256_SUFFIX: &str = ".sha256";
/// 包目录被同版本的新包换掉时，旧目录先挪到这个前缀开头的名字下再删；清理时一并删掉残留。
const REPLACED_PREFIX: &str = ".replaced-";

/// 从哪里装。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallSource {
    Index {
        id: String,
        version: String,
    },
    /// 开发者模式下的 `.pfplugin` 文件，绝对路径。
    Package {
        path: PathBuf,
    },
    /// 开发者模式下未打包的文件夹，绝对路径。
    Folder {
        path: PathBuf,
    },
}

/// 一次自动更新对某个插件的结果。只列出索引里有更高版本的插件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoUpdate {
    Installed {
        version: String,
    },
    /// 新版本要新增权限：包已解好，等用户确认。
    Pending {
        version: String,
    },
    /// 有新版本，但条件不全，只在详情里提示。
    Skipped {
        version: String,
        reason: SkipReason,
    },
    Failed {
        version: String,
        reason: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    PublisherChanged,
    TooRecent,
    /// 用户从这一版（或更新的版本）回退过。
    RolledBack,
    AlreadyPending,
    Revoked,
}

/// `staging/<token>/staged.json`：预览时定下、安装时照办的东西。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Staged {
    /// Unix 毫秒。
    created_at: u64,
    source: String,
    id: String,
    version: String,
    #[serde(default)]
    folder: Option<PathBuf>,
    #[serde(default)]
    publisher_key: Option<String>,
    #[serde(default)]
    package_sha256: Option<String>,
    /// 预览里列为新增的权限键。用户点了安装就是同意了这些。
    added: Vec<String>,
}

/// 取到的包与它的发布者公钥（验过的，或来自验过签的索引）。
struct Fetched {
    package: Package,
    publisher_key: Option<String>,
}

impl PluginSystem {
    /// 取包、校验、解到暂存目录，给出安装预览。旁加载（包与文件夹）要开发者模式。
    pub async fn preview_install(
        &self,
        source: InstallSource,
    ) -> Result<InstallPreview, PluginError> {
        self.ensure_running().await?;
        if let Err(err) = clean_staging(self.paths(), SystemTime::now()).await {
            tracing::warn!(error = %err, "清理过期的插件预览暂存失败");
        }
        let (fetched, source_kind, folder) = match source {
            InstallSource::Index { id, version } => (
                self.fetch_from_index(&id, &version).await?,
                source::INDEX,
                None,
            ),
            InstallSource::Package { path } => {
                self.require_developer_mode()?;
                (self.read_sideloaded(&path).await?, source::PACKAGE, None)
            }
            InstallSource::Folder { path } => {
                self.require_developer_mode()?;
                absolute(&path)?;
                let package = read_folder(path.clone()).await?;
                let fetched = Fetched {
                    package,
                    publisher_key: None,
                };
                (fetched, source::FOLDER, Some(path))
            }
        };
        let Fetched {
            package,
            publisher_key,
        } = fetched;
        let manifest = &package.manifest;
        let id = manifest.id.as_str();
        ensure_compatible(manifest, self.gate())?;
        let installed = match self.entry(id).await {
            Ok(entry) => Some(entry),
            Err(PluginError::NotFound { .. }) => None,
            Err(err) => return Err(err),
        };
        if let Some(current) = &installed {
            check_replaceable(current, publisher_key.as_deref(), id)?;
        }
        let candidate = candidate_entry(
            source_kind,
            &manifest.version.to_string(),
            folder.as_ref(),
            publisher_key.as_deref(),
            package.sha256.as_deref(),
        );
        self.refuse_revoked(id, &candidate)?;

        let declared = declared_keys(manifest);
        let granted_now = match &installed {
            Some(entry) => granted_keys(&entry.granted),
            None => BTreeSet::new(),
        };
        let added: Vec<String> = declared
            .iter()
            .filter(|key| !granted_now.contains(*key))
            .cloned()
            .collect();

        let token = new_token();
        let staged = Staged {
            created_at: now_ms(),
            source: source_kind.to_owned(),
            id: id.to_owned(),
            version: manifest.version.to_string(),
            folder,
            publisher_key: publisher_key.clone(),
            package_sha256: package.sha256.clone(),
            added: added.clone(),
        };
        let dir = self.paths().staging().join(&token);
        if let Err(err) = stage(&dir, &package, &staged).await {
            remove_quietly(&dir).await;
            return Err(err);
        }

        Ok(InstallPreview {
            token,
            id: id.to_owned(),
            name: manifest.name.clone(),
            description: manifest.description.clone(),
            version: manifest.version.to_string(),
            authors: manifest.authors.clone(),
            license: manifest.license.clone(),
            repository: manifest.repository.as_ref().map(ToString::to_string),
            source: source_kind.to_owned(),
            signed: publisher_key.is_some(),
            publisher_fingerprint: publisher_key
                .as_deref()
                .map(petalfall_base::sign::fingerprint)
                .transpose()?,
            installed_version: installed.map(|entry| entry.version),
            permissions: permission_views(manifest, &granted_now),
            added_permissions: added,
            reads_and_sends: reads_and_sends(manifest),
            has_code: manifest.main.is_some(),
        })
    }

    /// 凭预览给的 token 落盘。新装授予预览里列出的全部权限；更新保留已授予的、加上预览里列为新增的，
    /// 都只留新版本清单声明过的。暂存不论成败都删掉，失败了要重新预览。
    pub async fn install_previewed(&self, token: &str) -> Result<PluginSummary, PluginError> {
        self.ensure_running().await?;
        if !is_token(token) {
            return Err(PluginError::InvalidArgument("安装凭据无效".to_owned()));
        }
        let _token_guard = self.lock_install_key(&format!("token:{token}")).await;
        let dir = self.paths().staging().join(token);
        let staged_path = dir.join(STAGED_FILE);
        let bytes = match tokio::fs::read(&staged_path).await {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Err(expired()),
            Err(source) => {
                return Err(PluginError::Io {
                    path: staged_path,
                    source,
                });
            }
        };
        let result = match serde_json::from_slice::<Staged>(&bytes) {
            Ok(staged) if now_ms().saturating_sub(staged.created_at) > millis(STAGING_TTL) => {
                Err(expired())
            }
            Ok(staged) => {
                let _plugin_guard = self
                    .lock_install_key(&format!("plugin:{}", staged.id))
                    .await;
                self.commit_staged(&dir, &staged).await
            }
            Err(err) => Err(PluginError::PackageInvalid {
                reason: format!("预览暂存记录无法解析：{err}"),
            }),
        };
        remove_quietly(&dir).await;
        result
    }

    /// 卸载：删登记、包、图标、全局键值与日志。文件夹来源的文件夹不动；实例里的私有键值随实例保留。
    pub async fn uninstall(&self, id: &str) -> Result<(), PluginError> {
        self.ensure_running().await?;
        let plugin_id = plugin_id(id)?;
        let _plugin_guard = self.lock_install_key(&format!("plugin:{id}")).await;
        let removed = self
            .update_registry(Change::Plugin(id.to_owned()), |registry| {
                registry
                    .plugins
                    .remove(id)
                    .ok_or_else(|| PluginError::NotFound { id: id.to_owned() })
            })
            .await?;
        tracing::info!(id, version = %removed.version, source = %removed.source, "已卸载插件");
        let paths = self.paths();
        let log = paths.log(&plugin_id);
        let mut first_error = None;
        for path in [
            package_root(paths, &plugin_id),
            icon_root(paths, &plugin_id),
            data_root(paths, &plugin_id),
            rotated_log(&log),
            log,
        ] {
            if let Err(err) = remove_path(&path).await
                && first_error.is_none()
            {
                first_error = Some(err);
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    /// 回到上一版；当前版本成为「上一版」，可以再回去。已授予的权限只留上一版清单声明过的。
    pub async fn rollback(&self, id: &str) -> Result<PluginSummary, PluginError> {
        self.ensure_running().await?;
        let plugin_id = plugin_id(id)?;
        let _plugin_guard = self.lock_install_key(&format!("plugin:{id}")).await;
        let entry = self.entry(id).await?;
        let previous = entry
            .previous_version
            .clone()
            .ok_or_else(|| PluginError::InvalidArgument(format!("插件 {id} 没有可回退的版本")))?;
        let previous_version = registry_version(id, &previous)?;
        let manifest =
            read_manifest(&self.paths().package_dir(&plugin_id, &previous_version)).await?;
        ensure_compatible(&manifest, self.gate())?;
        let sha256 = read_sha256(self.paths(), &plugin_id, &previous_version).await?;
        let keep = self
            .update_registry(Change::Plugin(id.to_owned()), |registry| {
                let current = changed_since(registry, id, |current| {
                    current.version == entry.version
                        && current.previous_version.as_deref() == Some(previous.as_str())
                })?;
                refuse_malicious(current, id)?;
                current.granted = records_for(&manifest, &granted_keys(&current.granted));
                let newer = std::mem::replace(&mut current.version, previous.clone());
                current.previous_version = Some(newer);
                current.package_sha256 = sha256;
                current.pending_update = None;
                reset_failures(current);
                self.refuse_revoked(id, current)?;
                Ok(kept_versions(current))
            })
            .await?;
        self.panels_changed(id, &manifest);
        prune_versions(self.paths(), &plugin_id, &keep).await;
        self.summary_of(id).await
    }

    /// 同意待确认更新里新增的权限并切换到那一版。
    pub async fn accept_update(&self, id: &str) -> Result<PluginSummary, PluginError> {
        self.ensure_running().await?;
        let plugin_id = plugin_id(id)?;
        let _plugin_guard = self.lock_install_key(&format!("plugin:{id}")).await;
        let entry = self.entry(id).await?;
        let pending = entry
            .pending_update
            .clone()
            .ok_or_else(|| PluginError::InvalidArgument(format!("插件 {id} 没有待确认的更新")))?;
        let version = registry_version(id, &pending.version)?;
        let manifest = read_manifest(&self.paths().package_dir(&plugin_id, &version)).await?;
        ensure_compatible(&manifest, self.gate())?;
        let keep = self
            .update_registry(Change::Plugin(id.to_owned()), |registry| {
                let current = changed_since(registry, id, |current| {
                    current.version == entry.version
                        && current.pending_update.as_ref() == Some(&pending)
                })?;
                refuse_malicious(current, id)?;
                let mut keys = granted_keys(&current.granted);
                keys.extend(granted_keys(&pending.added));
                current.granted = records_for(&manifest, &keys);
                let older = std::mem::replace(&mut current.version, pending.version.clone());
                current.previous_version = Some(older);
                current.package_sha256 = Some(pending.package_sha256.clone());
                current.pending_update = None;
                reset_failures(current);
                self.refuse_revoked(id, current)?;
                Ok(kept_versions(current))
            })
            .await?;
        self.panels_changed(id, &manifest);
        prune_versions(self.paths(), &plugin_id, &keep).await;
        self.summary_of(id).await
    }

    /// 用户的启用开关。重新启用时：恶意撤回的拒绝；需要更新落樱的先确认这一版装得了；文件夹来源要开发者模式；
    /// 崩溃停用与缺陷撤回的清掉原因与崩溃记录（后者由用户自担风险，前端先确认）。
    pub async fn set_enabled(&self, id: &str, enabled: bool) -> Result<PluginSummary, PluginError> {
        self.ensure_running().await?;
        if enabled
            && self.entry(id).await?.disabled_reason.as_deref()
                == Some(disabled::NEEDS_NEWER_LAUNCHER)
        {
            ensure_compatible(&self.installed(id).await?.manifest, self.gate())?;
        }
        self.update_registry(Change::Plugin(id.to_owned()), |registry| {
            let developer_mode = registry.developer_mode;
            let current = registry
                .plugins
                .get_mut(id)
                .ok_or_else(|| PluginError::NotFound { id: id.to_owned() })?;
            if !enabled {
                current.enabled = false;
                return Ok(());
            }
            match current.disabled_reason.as_deref() {
                None
                | Some(
                    disabled::CRASHED
                    | disabled::REVOKED_DEFECT
                    | disabled::NEEDS_NEWER_LAUNCHER
                    | disabled::DEVELOPER_MODE_OFF,
                ) => {}
                Some(disabled::REVOKED_MALICIOUS) => {
                    return Err(PluginError::Revoked {
                        id: id.to_owned(),
                        malicious: true,
                    });
                }
                // 更新的版本写下的原因：这一版不知道它何时可以解除。
                Some(other) => {
                    return Err(PluginError::Disabled {
                        id: id.to_owned(),
                        reason: Some(other.to_owned()),
                    });
                }
            }
            if current.source == source::FOLDER && !developer_mode {
                return Err(PluginError::DeveloperModeRequired);
            }
            current.disabled_reason = None;
            current.crashes.clear();
            current.enabled = true;
            Ok(())
        })
        .await?;
        self.summary_of(id).await
    }

    /// 收回或重新授予一项权限。只能授予当前版本清单声明过的；收回没授予的什么也不做。
    pub async fn set_permission(
        &self,
        id: &str,
        permission: &str,
        granted: bool,
    ) -> Result<PluginSummary, PluginError> {
        self.ensure_running().await?;
        let (kind, host) = parse_permission_key(permission)?;
        if granted
            && !declared_keys(&self.installed(id).await?.manifest)
                .iter()
                .any(|key| key == permission)
        {
            return Err(PluginError::InvalidArgument(format!(
                "插件 {id} 没有声明权限 {permission}"
            )));
        }
        self.update_registry(Change::Plugin(id.to_owned()), |registry| {
            let current = registry
                .plugins
                .get_mut(id)
                .ok_or_else(|| PluginError::NotFound { id: id.to_owned() })?;
            if granted {
                refuse_malicious(current, id)?;
                grant(&mut current.granted, kind, host);
            } else {
                revoke(&mut current.granted, kind, host);
            }
            Ok(())
        })
        .await?;
        self.summary_of(id).await
    }

    /// 改一个设置项的取值，按清单的类型与范围校验。
    pub async fn set_setting(
        &self,
        id: &str,
        key: &str,
        value: Value,
    ) -> Result<PluginSummary, PluginError> {
        self.ensure_running().await?;
        let manifest = self.installed(id).await?.manifest;
        let setting = manifest
            .contributes
            .settings
            .iter()
            .find(|setting| setting_key(setting) == key)
            .ok_or_else(|| PluginError::InvalidArgument(format!("插件 {id} 没有设置项 {key}")))?;
        if !setting_accepts(setting, &value) {
            return Err(PluginError::InvalidArgument(format!(
                "设置项 {key} 不接受取值 {value}"
            )));
        }
        self.update_registry(Change::Plugin(id.to_owned()), |registry| {
            let current = registry
                .plugins
                .get_mut(id)
                .ok_or_else(|| PluginError::NotFound { id: id.to_owned() })?;
            current.settings.insert(key.to_owned(), value);
            Ok(())
        })
        .await?;
        self.summary_of(id).await
    }

    /// 插件图标的 PNG 字节。包来源取安装时重编码好的；文件夹来源现读现重编码，原图不交前端。
    pub async fn icon_png(&self, id: &str) -> Result<Vec<u8>, PluginError> {
        self.ensure_running().await?;
        let entry = self.entry(id).await?;
        let path = self
            .installed(id)
            .await?
            .icon
            .ok_or_else(|| PluginError::InvalidArgument(format!("插件 {id} 没有图标")))?;
        let io = |source| PluginError::Io {
            path: path.clone(),
            source,
        };
        if entry.source != source::FOLDER {
            return tokio::fs::read(&path).await.map_err(io);
        }
        if tokio::fs::metadata(&path).await.map_err(io)?.len() > IMAGE_MAX_BYTES as u64 {
            return Err(PackageError::ImageTooLarge {
                path: path.display().to_string(),
            }
            .into());
        }
        let bytes = tokio::fs::read(&path).await.map_err(io)?;
        let name = path.display().to_string();
        Ok(blocking(move || package::reencode_png(&name, &bytes)).await?)
    }

    /// 索引刷新后跑一遍自动更新。系统关着、远程停用或还没取到索引时什么都不做。
    pub async fn auto_update(&self, now_ms: u64) -> Result<Vec<(String, AutoUpdate)>, PluginError> {
        match self.ensure_running().await {
            Ok(()) => {}
            Err(
                PluginError::Unavailable
                | PluginError::SystemDisabled
                | PluginError::RuntimeSwitchedOff,
            ) => return Ok(Vec::new()),
            Err(err) => return Err(err),
        }
        let Some(snapshot) = self.index().cached() else {
            return Ok(Vec::new());
        };
        let registry = self.saved_registry()?;
        let api_level = self.gate().api_level;
        let mut outcomes = Vec::new();
        for (id, entry) in &registry.plugins {
            if entry.source != source::INDEX {
                continue;
            }
            let Some(item) = snapshot.entries.iter().find(|item| &item.id == id) else {
                continue;
            };
            let Some(candidate) = item.latest_reachable(api_level) else {
                continue;
            };
            let current = match semver::Version::parse(&entry.version) {
                Ok(version) => version,
                Err(err) => {
                    tracing::warn!(id, version = %entry.version, error = %err, "登记的插件版本号无法解析，跳过自动更新");
                    continue;
                }
            };
            if candidate.version <= current {
                continue;
            }
            let version = candidate.version.to_string();
            let outcome = match self
                .auto_update_one(id, entry, &item.publisher_key, candidate, &current, now_ms)
                .await
            {
                Ok(outcome) => outcome,
                Err(err) => {
                    tracing::warn!(id, version, error = %err, "插件自动更新失败");
                    AutoUpdate::Failed {
                        version,
                        reason: err.to_string(),
                    }
                }
            };
            outcomes.push((id.clone(), outcome));
        }
        Ok(outcomes)
    }

    async fn auto_update_one(
        &self,
        id: &str,
        entry: &RegistryEntry,
        publisher_key: &str,
        candidate: &IndexVersion,
        current: &semver::Version,
        now_ms: u64,
    ) -> Result<AutoUpdate, PluginError> {
        let version = candidate.version.to_string();
        let skipped = |reason| {
            Ok(AutoUpdate::Skipped {
                version: version.clone(),
                reason,
            })
        };
        if entry.disabled_reason.as_deref() == Some(disabled::REVOKED_MALICIOUS) {
            return skipped(SkipReason::Revoked);
        }
        if let Some(previous) = &entry.previous_version {
            match semver::Version::parse(previous) {
                Ok(previous) if previous > *current && candidate.version <= previous => {
                    return skipped(SkipReason::RolledBack);
                }
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(id, previous, error = %err, "登记的上一版版本号无法解析，当作没有回退过");
                }
            }
        }
        if entry
            .pending_update
            .as_ref()
            .is_some_and(|pending| pending.version == version)
        {
            return skipped(SkipReason::AlreadyPending);
        }
        if entry.publisher_key.as_deref() != Some(publisher_key) {
            return skipped(SkipReason::PublisherChanged);
        }
        if now_ms
            < candidate
                .published_at
                .saturating_add(millis(AUTO_UPDATE_DELAY))
        {
            return skipped(SkipReason::TooRecent);
        }

        let plugin_id = plugin_id(id)?;
        let bytes = self.index().download(candidate).await?;
        let package = read_package(bytes).await?;
        if package.manifest.id != plugin_id || package.manifest.version != candidate.version {
            return Err(listed_mismatch(id, &version, &package.manifest));
        }
        ensure_compatible(&package.manifest, self.gate())?;

        let _plugin_guard = self.lock_install_key(&format!("plugin:{id}")).await;
        // 落盘前先核对登记表与恶意吊销，避免在更新条件已变或目标版本被撤回时覆盖现有目录。
        let pending_candidate = candidate_entry(
            source::INDEX,
            &version,
            None,
            Some(publisher_key),
            package.sha256.as_deref(),
        );
        self.refuse_revoked(id, &pending_candidate)?;
        let snapshot = self.registry_snapshot().await;
        let current_snapshot = snapshot
            .plugins
            .get(id)
            .ok_or_else(|| PluginError::NotFound { id: id.to_owned() })?;
        if current_snapshot.version != entry.version
            || current_snapshot.publisher_key != entry.publisher_key
            || current_snapshot.source != source::INDEX
            || current_snapshot.previous_version.as_deref() == Some(version.as_str())
            || current_snapshot
                .pending_update
                .as_ref()
                .is_some_and(|pending| pending.version == version)
        {
            return Err(PluginError::Changed { id: id.to_owned() });
        }
        refuse_malicious(current_snapshot, id)?;

        let dir = self.paths().staging().join(new_token());
        let placed = async {
            write_package(&dir, &package).await?;
            place_package(self.paths(), &plugin_id, &candidate.version, &dir).await
        }
        .await;
        remove_quietly(&dir).await;
        let placed = placed?;

        let result = self
            .update_registry(Change::Plugin(id.to_owned()), |registry| {
                let current = changed_since(registry, id, |current| {
                    current.version == entry.version
                        && current.publisher_key == entry.publisher_key
                        && current.source == source::INDEX
                        && current.previous_version.as_deref() != Some(version.as_str())
                        && current
                            .pending_update
                            .as_ref()
                            .is_none_or(|pending| pending.version != version)
                })?;
                refuse_malicious(current, id)?;
                self.refuse_revoked(id, &pending_candidate)?;
                let current_granted = granted_keys(&current.granted);
                let added_now: BTreeSet<String> = declared_keys(&package.manifest)
                    .into_iter()
                    .filter(|key| !current_granted.contains(key))
                    .collect();
                if added_now.is_empty() {
                    current.granted = records_for(&package.manifest, &current_granted);
                    let older = std::mem::replace(&mut current.version, version.clone());
                    current.previous_version = Some(older);
                    current.package_sha256 = package.sha256.clone();
                    current.pending_update = None;
                    reset_failures(current);
                    self.refuse_revoked(id, current)?;
                    Ok((
                        AutoUpdate::Installed {
                            version: version.clone(),
                        },
                        kept_versions(current),
                    ))
                } else {
                    current.pending_update = Some(PendingUpdate {
                        version: version.clone(),
                        package_sha256: package.sha256.clone().expect("从 zip 读出的包总带 sha256"),
                        added: records_for(&package.manifest, &added_now),
                        extra: Map::new(),
                    });
                    Ok((
                        AutoUpdate::Pending {
                            version: version.clone(),
                        },
                        kept_versions(current),
                    ))
                }
            })
            .await;
        match result {
            Ok((outcome, keep)) => {
                placed.commit().await;
                if matches!(outcome, AutoUpdate::Installed { .. }) {
                    self.panels_changed(id, &package.manifest);
                }
                prune_versions(self.paths(), &plugin_id, &keep).await;
                Ok(outcome)
            }
            Err(err) => {
                placed.rollback().await;
                Err(err)
            }
        }
    }

    fn build_committed_entry(
        &self,
        registry: &Registry,
        staged: &Staged,
        manifest: &Manifest,
        now: u64,
    ) -> Result<(RegistryEntry, Vec<String>), PluginError> {
        if staged.source != source::INDEX && !registry.developer_mode {
            return Err(PluginError::DeveloperModeRequired);
        }
        let current = registry.plugins.get(&staged.id);
        if let Some(current) = current {
            check_replaceable(current, staged.publisher_key.as_deref(), &staged.id)?;
        }
        let declared: BTreeSet<String> = declared_keys(manifest).into_iter().collect();
        let mut keys: BTreeSet<String> = staged
            .added
            .iter()
            .filter(|key| declared.contains(*key))
            .cloned()
            .collect();
        if let Some(current) = current {
            keys.extend(granted_keys(&current.granted));
        }
        let entry = installed_entry(staged, manifest, &keys, current, now);
        self.refuse_revoked(&staged.id, &entry)?;
        let keep = kept_versions(&entry);
        Ok((entry, keep))
    }

    async fn commit_staged(
        &self,
        dir: &Path,
        staged: &Staged,
    ) -> Result<PluginSummary, PluginError> {
        let plugin_id = plugin_id(&staged.id)?;
        let version = registry_version(&staged.id, &staged.version)?;
        let from_folder = staged.source == source::FOLDER;
        let manifest = if from_folder {
            let folder = staged
                .folder
                .clone()
                .ok_or_else(|| PluginError::PackageInvalid {
                    reason: "预览暂存记录缺少文件夹路径".to_owned(),
                })?;
            // 文件夹不复制：按它现在的样子再查一遍，授权只给预览里看过、现在仍声明着的。
            let manifest = read_folder(folder).await?.manifest;
            if manifest.id != plugin_id {
                return Err(PluginError::PackageInvalid {
                    reason: format!(
                        "文件夹里的插件 id 已变为 {}，请重新选择",
                        manifest.id.as_str()
                    ),
                });
            }
            ensure_compatible(&manifest, self.gate())?;
            manifest
        } else {
            read_manifest(&dir.join(STAGED_PACKAGE_DIR)).await?
        };
        let now = now_ms();
        // 先校验开发者模式、可替换性与恶意吊销，再落盘，避免校验失败前破坏当前、上一版或待确认更新目录。
        let snapshot = self.registry_snapshot().await;
        self.build_committed_entry(&snapshot, staged, &manifest, now)?;

        let placed = if from_folder {
            None
        } else {
            Some(place_package(self.paths(), &plugin_id, &version, dir).await?)
        };

        let result = self
            .update_registry(Change::Plugin(staged.id.clone()), |registry| {
                let (entry, keep) = self.build_committed_entry(registry, staged, &manifest, now)?;
                registry.plugins.insert(staged.id.clone(), entry);
                Ok(keep)
            })
            .await;
        match result {
            Ok(keep) => {
                if let Some(placed) = placed {
                    placed.commit().await;
                }
                self.panels_changed(&staged.id, &manifest);
                prune_versions(self.paths(), &plugin_id, &keep).await;
                self.summary_of(&staged.id).await
            }
            Err(err) => {
                if let Some(placed) = placed {
                    placed.rollback().await;
                }
                Err(err)
            }
        }
    }

    /// 换了版本之后，界面上挂着的面板还是旧代码渲染的：按新版本清单逐个面板推一条不带实例的 PanelChanged，
    /// 前端据此让这张面板在所有实例上重新渲染（首次安装时还没有挂着的面板，推了不起作用）。
    /// 不能靠 RegistryChanged 统一失效，渲染崩溃同样会改登记表。
    fn panels_changed(&self, id: &str, manifest: &Manifest) {
        for panel in &manifest.contributes.instance_panels {
            self.host().emit(PluginEvent::PanelChanged {
                plugin_id: id.to_owned(),
                panel_id: panel.id.as_str().to_owned(),
                instance_id: None,
            });
        }
    }

    async fn fetch_from_index(&self, id: &str, version: &str) -> Result<Fetched, PluginError> {
        let wanted = semver::Version::parse(version).map_err(|err| {
            PluginError::InvalidArgument(format!("版本号 {version} 无法解析：{err}"))
        })?;
        let index = self.index();
        let snapshot = index
            .cached()
            .ok_or_else(|| PluginError::IndexUnavailable {
                reason: "还没有取到插件索引".to_owned(),
            })?;
        let entry = snapshot
            .entries
            .iter()
            .find(|entry| entry.id == id)
            .ok_or_else(|| PluginError::InvalidArgument(format!("插件索引里没有 {id}")))?;
        let listed = entry
            .versions
            .iter()
            .find(|listed| listed.version == wanted)
            .ok_or_else(|| {
                PluginError::InvalidArgument(format!("插件索引里没有 {id} 的 {version} 版"))
            })?;
        let api_level = self.gate().api_level;
        if listed.api > api_level {
            return Err(PluginError::NeedsNewerLauncher {
                reason: api_reason(listed.api, api_level),
            });
        }
        let bytes = index.download(listed).await?;
        let package = read_package(bytes).await?;
        if package.manifest.id.as_str() != id || package.manifest.version != wanted {
            return Err(listed_mismatch(id, version, &package.manifest));
        }
        Ok(Fetched {
            package,
            publisher_key: Some(entry.publisher_key.clone()),
        })
    }

    async fn read_sideloaded(&self, path: &Path) -> Result<Fetched, PluginError> {
        absolute(path)?;
        let io = |source| PluginError::Io {
            path: path.to_owned(),
            source,
        };
        if tokio::fs::metadata(path).await.map_err(io)?.len() > PACKAGE_MAX_BYTES {
            return Err(PackageError::TooLarge.into());
        }
        let bytes = tokio::fs::read(path).await.map_err(io)?;
        let (package, bytes) = blocking(move || (package::read_package(&bytes), bytes)).await;
        let package = package?;
        let signature_path = signature_path(path);
        let minisig = match tokio::fs::read_to_string(&signature_path).await {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Fetched {
                    package,
                    publisher_key: None,
                });
            }
            Err(source) => {
                return Err(PluginError::Io {
                    path: signature_path,
                    source,
                });
            }
        };
        let id = package.manifest.id.as_str().to_owned();
        let pinned = match self.entry(&id).await {
            Ok(entry) => entry.publisher_key,
            Err(PluginError::NotFound { .. }) => None,
            Err(err) => return Err(err),
        };
        let verify = |public_key: &str| {
            package::verify_signature(
                &bytes,
                &package.manifest,
                Signature {
                    public_key,
                    minisig: &minisig,
                },
            )
        };
        let publisher_key = if let Some(pinned) = pinned {
            // 仅当签名与已固定公钥不匹配时归为发布者变更；签名文件损坏、可信注释字段问题或公钥格式错误应原样返回签名错误。
            verify(&pinned).map_err(|err| map_pinned_verify_error(&id, err))?;
            Some(pinned)
        } else if let Some(listed) = self.index().cached().and_then(|snapshot| {
            snapshot
                .entries
                .into_iter()
                .find(|entry| entry.id == id)
                .map(|entry| entry.publisher_key)
        }) {
            verify(&listed)?;
            Some(listed)
        } else {
            tracing::info!(
                id,
                "旁加载的包带签名，但本机不知道它的发布者公钥，按未签名处理"
            );
            None
        };
        Ok(Fetched {
            package,
            publisher_key,
        })
    }

    fn require_developer_mode(&self) -> Result<(), PluginError> {
        if self.saved_registry()?.developer_mode {
            Ok(())
        } else {
            Err(PluginError::DeveloperModeRequired)
        }
    }

    /// 登记表最近一次生效的内容。update_registry 先落盘再换进内存，所以盘上的就是内存里的那一份。
    fn saved_registry(&self) -> Result<Registry, PluginError> {
        Ok(Registry::load(self.paths().data_dir())?)
    }

    async fn summary_of(&self, id: &str) -> Result<PluginSummary, PluginError> {
        self.overview()
            .await?
            .plugins
            .into_iter()
            .find(|plugin| plugin.id == id)
            .ok_or_else(|| PluginError::NotFound { id: id.to_owned() })
    }
}

/// 后台任务：启动时清掉过期的预览暂存，之后每次索引刷新跑一遍自动更新。外壳在 setup 里 spawn。
pub async fn run_auto_updates(system: PluginSystem) {
    if !system.gate().available {
        return;
    }
    // 先订阅再做别的：不漏掉启动后第一次索引刷新。
    let mut changes = system.subscribe();
    if let Err(err) = clean_staging(system.paths(), SystemTime::now()).await {
        tracing::warn!(error = %err, "清理过期的插件预览暂存失败");
    }
    loop {
        match changes.recv().await {
            // 落后丢了消息时不知道丢的是不是索引刷新，按刷新过处理。
            Ok(Change::IndexRefreshed) | Err(RecvError::Lagged(_)) => {}
            Ok(_) => continue,
            Err(RecvError::Closed) => return,
        }
        match system.auto_update(now_ms()).await {
            Ok(outcomes) => {
                for (id, outcome) in outcomes {
                    tracing::info!(id, ?outcome, "插件自动更新");
                }
            }
            Err(err) => tracing::warn!(error = %err, "插件自动更新失败"),
        }
    }
}

/// 删掉 `staging/` 下修改时间早于 [`STAGING_TTL`] 的暂存。
pub async fn clean_staging(paths: &PluginPaths, now: SystemTime) -> Result<(), PluginError> {
    let root = paths.staging();
    let io = |path: &Path| {
        let path = path.to_owned();
        move |source| PluginError::Io { path, source }
    };
    let mut entries = match tokio::fs::read_dir(&root).await {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => return Err(PluginError::Io { path: root, source }),
    };
    while let Some(entry) = entries.next_entry().await.map_err(io(&root))? {
        let path = entry.path();
        let modified = entry
            .metadata()
            .await
            .and_then(|meta| meta.modified())
            .map_err(io(&path))?;
        // 修改时间在将来（改过系统时钟）的当作刚建的。
        if now.duration_since(modified).unwrap_or_default() > STAGING_TTL {
            remove_path(&path).await?;
        }
    }
    Ok(())
}

fn now_ms() -> u64 {
    let since_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("系统时钟早于 1970 年");
    millis(since_epoch)
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).expect("毫秒数放得进 u64")
}

fn new_token() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("系统时钟早于 1970 年")
        .as_nanos();
    let mut hasher = Sha256::new();
    hasher.update(nanos.to_le_bytes());
    hasher.update(COUNTER.fetch_add(1, Ordering::Relaxed).to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    package::hex(&hasher.finalize()[..TOKEN_HEX_CHARS / 2])
}

/// token 直接当目录名用，只收 [`new_token`] 的写法。
fn is_token(token: &str) -> bool {
    token.len() == TOKEN_HEX_CHARS
        && token
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn expired() -> PluginError {
    PluginError::PreviewExpired
}

fn absolute(path: &Path) -> Result<(), PluginError> {
    if path.is_absolute() {
        Ok(())
    } else {
        Err(PluginError::InvalidArgument(format!(
            "路径 {} 不是绝对路径",
            path.display()
        )))
    }
}

fn plugin_id(id: &str) -> Result<PluginId, PluginError> {
    PluginId::parse(id).map_err(|_| PluginError::InvalidArgument(format!("插件 id {id} 不合规")))
}

fn registry_version(id: &str, version: &str) -> Result<semver::Version, PluginError> {
    semver::Version::parse(version).map_err(|err| PluginError::PackageInvalid {
        reason: format!("插件 {id} 登记的版本号 {version} 无法解析：{err}"),
    })
}

fn api_reason(required: u32, provided: u32) -> String {
    format!("插件要求接口级别 {required}，本机提供 {provided}")
}

fn ensure_compatible(manifest: &Manifest, gate: Gate) -> Result<(), PluginError> {
    check_compatible(manifest, gate.surface()).map_err(|incompatibility| {
        PluginError::NeedsNewerLauncher {
            reason: match incompatibility {
                Incompatibility::ApiTooNew { required, provided } => api_reason(required, provided),
                Incompatibility::ExperimentalUnavailable { names } => {
                    format!("插件用到本构建不提供的实验接口：{}", names.join("、"))
                }
            },
        }
    })
}

fn listed_mismatch(id: &str, version: &str, manifest: &Manifest) -> PluginError {
    PluginError::PackageInvalid {
        reason: format!(
            "索引列出的是 {id} {version}，包里的清单却是 {} {}",
            manifest.id.as_str(),
            manifest.version
        ),
    }
}

fn refuse_malicious(entry: &RegistryEntry, id: &str) -> Result<(), PluginError> {
    if entry.disabled_reason.as_deref() == Some(disabled::REVOKED_MALICIOUS) {
        Err(PluginError::Revoked {
            id: id.to_owned(),
            malicious: true,
        })
    } else {
        Ok(())
    }
}

/// 已装的插件能不能被这个包换掉：恶意撤回的不能；固定过发布者的，新包必须出自同一把钥。
fn check_replaceable(
    current: &RegistryEntry,
    publisher_key: Option<&str>,
    id: &str,
) -> Result<(), PluginError> {
    refuse_malicious(current, id)?;
    match &current.publisher_key {
        Some(pinned) if publisher_key != Some(pinned.as_str()) => {
            Err(PluginError::PublisherChanged { id: id.to_owned() })
        }
        _ => Ok(()),
    }
}

/// 已装插件固定了发布者公钥时，只有签名与公钥不匹配才归为发布者变更；其余签名解析、字段与公钥格式错误原样返回。
fn map_pinned_verify_error(id: &str, err: PackageError) -> PluginError {
    match err {
        PackageError::Signature(petalfall_base::sign::SignError::Mismatch) => {
            PluginError::PublisherChanged { id: id.to_owned() }
        }
        other => other.into(),
    }
}

/// 读登记表时改登记前的最后一道核对：两次读之间插件被别处改过就不动它，让用户重试。
fn changed_since<'a>(
    registry: &'a mut Registry,
    id: &str,
    unchanged: impl FnOnce(&RegistryEntry) -> bool,
) -> Result<&'a mut RegistryEntry, PluginError> {
    let current = registry
        .plugins
        .get_mut(id)
        .ok_or_else(|| PluginError::NotFound { id: id.to_owned() })?;
    if unchanged(current) {
        Ok(current)
    } else {
        Err(PluginError::Changed { id: id.to_owned() })
    }
}

/// 换了版本后清掉跟旧代码有关的停用原因与崩溃记录；恶意撤回在此之前已拒绝，更新的版本写下的原因原样留着。
fn reset_failures(entry: &mut RegistryEntry) {
    if matches!(
        entry.disabled_reason.as_deref(),
        Some(
            disabled::CRASHED
                | disabled::REVOKED_DEFECT
                | disabled::NEEDS_NEWER_LAUNCHER
                | disabled::DEVELOPER_MODE_OFF
        )
    ) {
        entry.disabled_reason = None;
    }
    entry.crashes.clear();
}

/// `packages/<id>/` 下要留的版本：当前、上一版与待确认的那一版。文件夹来源一个都不留。
fn kept_versions(entry: &RegistryEntry) -> Vec<String> {
    if entry.source == source::FOLDER {
        return Vec::new();
    }
    let mut keep = vec![entry.version.clone()];
    keep.extend(entry.previous_version.clone());
    keep.extend(
        entry
            .pending_update
            .as_ref()
            .map(|pending| pending.version.clone()),
    );
    keep
}

/// 构造仅用于吊销匹配检查的候选登记项。
fn candidate_entry(
    source_kind: &str,
    version: &str,
    folder: Option<&PathBuf>,
    publisher_key: Option<&str>,
    package_sha256: Option<&str>,
) -> RegistryEntry {
    RegistryEntry {
        version: version.to_owned(),
        enabled: true,
        source: source_kind.to_owned(),
        publisher_key: publisher_key.map(str::to_owned),
        granted: Vec::new(),
        disabled_reason: None,
        previous_version: None,
        folder: folder.cloned(),
        package_sha256: package_sha256.map(str::to_owned),
        crashes: Vec::new(),
        settings: Map::new(),
        pending_update: None,
        installed_at: None,
        extra: Map::new(),
    }
}

fn installed_entry(
    staged: &Staged,
    manifest: &Manifest,
    granted: &BTreeSet<String>,
    current: Option<&RegistryEntry>,
    now: u64,
) -> RegistryEntry {
    let from_folder = staged.source == source::FOLDER;
    let previous_version = match current {
        Some(current) if from_folder || current.source == source::FOLDER => None,
        Some(current) if current.version == staged.version => current
            .previous_version
            .clone()
            .filter(|prev| prev != &staged.version),
        Some(current) => Some(current.version.clone()),
        None => None,
    };
    let mut entry = RegistryEntry {
        version: staged.version.clone(),
        enabled: current.is_none_or(|current| current.enabled),
        source: staged.source.clone(),
        publisher_key: staged.publisher_key.clone(),
        granted: records_for(manifest, granted),
        disabled_reason: current.and_then(|current| current.disabled_reason.clone()),
        previous_version,
        folder: if from_folder {
            staged.folder.clone()
        } else {
            None
        },
        package_sha256: staged.package_sha256.clone(),
        crashes: Vec::new(),
        settings: current.map_or_else(Map::new, |current| current.settings.clone()),
        pending_update: None,
        installed_at: current
            .and_then(|current| current.installed_at)
            .or(Some(now)),
        extra: current.map_or_else(Map::new, |current| current.extra.clone()),
    };
    reset_failures(&mut entry);
    entry
}

/// 清单声明的权限键，按声明顺序。
fn declared_keys(manifest: &Manifest) -> Vec<String> {
    let mut keys = Vec::new();
    for decl in &manifest.permissions {
        if decl.kind.takes_hosts() {
            keys.extend(
                decl.hosts
                    .iter()
                    .map(|host| permission_key(decl.kind, Some(&host_text(host)))),
            );
        } else {
            keys.push(permission_key(decl.kind, None));
        }
    }
    keys
}

/// 授权记录里的权限键。不认识的种类不算授予。
fn granted_keys(records: &[GrantRecord]) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    for record in records {
        let Some(kind) = PermissionKind::parse(&record.kind) else {
            continue;
        };
        if kind.takes_hosts() {
            keys.extend(
                record
                    .hosts
                    .iter()
                    .map(|host| permission_key(kind, Some(host))),
            );
        } else {
            keys.insert(permission_key(kind, None));
        }
    }
    keys
}

/// 把权限键按清单的声明顺序写成授权记录，只留清单声明过的。
fn records_for(manifest: &Manifest, keys: &BTreeSet<String>) -> Vec<GrantRecord> {
    let mut records = Vec::new();
    for decl in &manifest.permissions {
        if decl.kind.takes_hosts() {
            let hosts: Vec<HostPattern> = decl
                .hosts
                .iter()
                .filter(|host| keys.contains(&permission_key(decl.kind, Some(&host_text(host)))))
                .cloned()
                .collect();
            if !hosts.is_empty() {
                records.push(GrantRecord::new(decl.kind, &hosts));
            }
        } else if keys.contains(&permission_key(decl.kind, None)) {
            records.push(GrantRecord::new(decl.kind, &[]));
        }
    }
    records
}

fn parse_permission_key(key: &str) -> Result<(PermissionKind, Option<&str>), PluginError> {
    let (kind, host) = match key.split_once(':') {
        Some((kind, host)) => (kind, Some(host)),
        None => (key, None),
    };
    PermissionKind::parse(kind)
        .filter(|kind| kind.takes_hosts() == host.is_some())
        .map(|kind| (kind, host))
        .ok_or_else(|| PluginError::InvalidArgument(format!("无法识别权限 {key}")))
}

/// 在原记录上加，记录里不认识的字段原样留着。
fn grant(records: &mut Vec<GrantRecord>, kind: PermissionKind, host: Option<&str>) {
    match records
        .iter_mut()
        .find(|record| record.kind == kind.as_str())
    {
        Some(record) => {
            if let Some(host) = host
                && !record.hosts.iter().any(|granted| granted == host)
            {
                record.hosts.push(host.to_owned());
            }
        }
        None => records.push(GrantRecord {
            kind: kind.as_str().to_owned(),
            hosts: host.map(str::to_owned).into_iter().collect(),
            extra: Map::new(),
        }),
    }
}

fn revoke(records: &mut Vec<GrantRecord>, kind: PermissionKind, host: Option<&str>) {
    if let Some(host) = host {
        for record in records
            .iter_mut()
            .filter(|record| record.kind == kind.as_str())
        {
            record.hosts.retain(|granted| granted != host);
        }
        records.retain(|record| record.kind != kind.as_str() || !record.hosts.is_empty());
    } else {
        records.retain(|record| record.kind != kind.as_str());
    }
}

/// 预览里的权限列表，标上现在是否已授予。作者写的理由命中设备码过滤时不显示。
fn permission_views(manifest: &Manifest, granted: &BTreeSet<String>) -> Vec<PermissionView> {
    let mut views = Vec::new();
    for decl in &manifest.permissions {
        let reason = if screen(&decl.reason) == Some(Screen::DeviceCode) {
            String::new()
        } else {
            decl.reason.clone()
        };
        let hosts: Vec<Option<&HostPattern>> = if decl.kind.takes_hosts() {
            decl.hosts.iter().map(Some).collect()
        } else {
            vec![None]
        };
        for host in hosts {
            let host_string = host.map(host_text);
            let key = permission_key(decl.kind, host_string.as_deref());
            views.push(PermissionView {
                granted: granted.contains(&key),
                key,
                kind: decl.kind,
                wide: host.is_some_and(HostPattern::is_wildcard),
                host: host_string,
                reason: reason.clone(),
            });
        }
    }
    views
}

/// 读类权限与联网（含打开网址）同时声明：读到的东西可以被发出去。
fn reads_and_sends(manifest: &Manifest) -> bool {
    let declares = |kind| manifest.permissions.iter().any(|decl| decl.kind == kind);
    declares(PermissionKind::InstancesRead)
        && (declares(PermissionKind::Network) || declares(PermissionKind::OpenUrl))
}

fn setting_key(setting: &SettingContrib) -> &str {
    match setting {
        SettingContrib::Toggle { key, .. }
        | SettingContrib::Choice { key, .. }
        | SettingContrib::Number { key, .. } => key.as_str(),
    }
}

fn setting_accepts(setting: &SettingContrib, value: &Value) -> bool {
    match setting {
        SettingContrib::Toggle { .. } => value.is_boolean(),
        SettingContrib::Choice { options, .. } => value
            .as_str()
            .is_some_and(|value| options.iter().any(|option| option.value == value)),
        SettingContrib::Number { min, max, .. } => value
            .as_f64()
            .is_some_and(|value| value.is_finite() && (*min..=*max).contains(&value)),
    }
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    match tokio::task::spawn_blocking(work).await {
        Ok(value) => value,
        Err(err) => std::panic::resume_unwind(err.into_panic()),
    }
}

async fn read_package(bytes: Vec<u8>) -> Result<Package, PluginError> {
    Ok(blocking(move || package::read_package(&bytes)).await?)
}

async fn read_folder(path: PathBuf) -> Result<Package, PluginError> {
    Ok(blocking(move || package::read_folder(&path)).await?)
}

async fn read_manifest(root: &Path) -> Result<Manifest, PluginError> {
    let path = root.join(MANIFEST_FILE);
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|source| PluginError::Io { path, source })?;
    parse_manifest(&bytes).map_err(|err| PackageError::Manifest(err).into())
}

/// `<文件名>.minisig`，与包在同一目录。
fn signature_path(package: &Path) -> PathBuf {
    let mut name = package.as_os_str().to_owned();
    name.push(SIGNATURE_SUFFIX);
    PathBuf::from(name)
}

/// 解好的包写进 `<dir>/package/`，重编码的图标写成 `<dir>/icon.png`。
async fn write_package(dir: &Path, package: &Package) -> Result<(), PluginError> {
    let root = dir.join(STAGED_PACKAGE_DIR);
    for file in &package.files {
        let path = file
            .path
            .split('/')
            .fold(root.clone(), |path, part| path.join(part));
        create_parent(&path).await?;
        tokio::fs::write(&path, &file.bytes)
            .await
            .map_err(|source| PluginError::Io { path, source })?;
    }
    if let Some(icon) = &package.icon_png {
        let path = dir.join(STAGED_ICON);
        tokio::fs::write(&path, icon)
            .await
            .map_err(|source| PluginError::Io { path, source })?;
    }
    if let Some(sha256) = &package.sha256 {
        let path = dir.join(format!("{STAGED_PACKAGE_DIR}{SHA256_SUFFIX}"));
        tokio::fs::write(&path, sha256)
            .await
            .map_err(|source| PluginError::Io { path, source })?;
    }
    Ok(())
}

async fn stage(dir: &Path, package: &Package, staged: &Staged) -> Result<(), PluginError> {
    if staged.source != source::FOLDER {
        write_package(dir, package).await?;
    }
    let path = dir.join(STAGED_FILE);
    create_parent(&path).await?;
    let bytes = serde_json::to_vec_pretty(staged).expect("暂存记录总能序列化成 JSON");
    tokio::fs::write(&path, bytes)
        .await
        .map_err(|source| PluginError::Io { path, source })
}

/// 单个目标路径（包目录、图标或摘要）的原子替换记录：提交时删除旧备份，失败时清掉新落盘并恢复旧备份。
struct PlacedSlot {
    target: PathBuf,
    backup: Option<PathBuf>,
}

impl PlacedSlot {
    async fn commit(self) {
        if let Some(backup) = self.backup {
            remove_quietly(&backup).await;
        }
    }

    async fn rollback(self) {
        remove_quietly(&self.target).await;
        if let Some(backup) = self.backup
            && let Err(err) = rename(&backup, &self.target).await
        {
            tracing::warn!(
                from = %backup.display(),
                to = %self.target.display(),
                error = %err,
                "恢复被替换的插件文件失败"
            );
        }
    }
}

/// 一次包落盘事务：持有包目录、图标与摘要的备份；调用方登记成功后 [`commit`](Self::commit)，失败则 [`rollback`](Self::rollback)。
struct PlacedPackage {
    slots: Vec<PlacedSlot>,
}

impl PlacedPackage {
    async fn commit(self) {
        for slot in self.slots {
            slot.commit().await;
        }
    }

    async fn rollback(self) {
        for slot in self.slots.into_iter().rev() {
            slot.rollback().await;
        }
    }
}

/// 把 `from` 换进 `target`（`from` 为 `None` 表示移除旧 `target`）。旧 `target` 存在时先挪到 `backup_path` 并记入 `slots`，
/// 确保后续任意步骤失败都能把旧内容完整挪回、不留半成品。
async fn swap_in(
    slots: &mut Vec<PlacedSlot>,
    target: PathBuf,
    backup_path: PathBuf,
    from: Option<&Path>,
) -> Result<(), PluginError> {
    if from.is_some() {
        create_parent(&target).await?;
    }
    let existed = tokio::fs::try_exists(&target)
        .await
        .map_err(|source| PluginError::Io {
            path: target.clone(),
            source,
        })?;
    if existed {
        rename(&target, &backup_path).await?;
        slots.push(PlacedSlot {
            target: target.clone(),
            backup: Some(backup_path),
        });
    }
    if let Some(from) = from {
        rename(from, &target).await?;
        if !existed {
            slots.push(PlacedSlot {
                target,
                backup: None,
            });
        }
    }
    Ok(())
}

/// 把 `<dir>/package/`、`<dir>/icon.png` 与包摘要挪到 `packages/<id>/<版本>/`、`icons/<id>/<版本>.png`、
/// `packages/<id>/<版本>.sha256`。任意一步失败都会回滚恢复旧文件并清理未登记残留；成功后返回事务句柄，
/// 待登记表提交后再清理旧备份。
async fn place_package(
    paths: &PluginPaths,
    id: &PluginId,
    version: &semver::Version,
    dir: &Path,
) -> Result<PlacedPackage, PluginError> {
    let mut slots = Vec::with_capacity(3);
    let result = async {
        let target_dir = paths.package_dir(id, version);
        let pkg_parent = target_dir
            .parent()
            .expect("包目录总在 packages/<id>/ 下")
            .to_owned();
        let dir_backup = pkg_parent.join(format!("{REPLACED_PREFIX}{}", new_token()));
        let from_dir = dir.join(STAGED_PACKAGE_DIR);
        swap_in(&mut slots, target_dir, dir_backup, Some(&from_dir)).await?;

        let target_icon = paths.icon(id, version);
        let icon_parent = target_icon.parent().expect("图标总在 icons/<id>/ 下");
        let icon_backup = icon_parent.join(format!("{REPLACED_PREFIX}{}.png", new_token()));
        let staged_icon = dir.join(STAGED_ICON);
        let has_staged_icon = tokio::fs::try_exists(&staged_icon)
            .await
            .map_err(|source| PluginError::Io {
                path: staged_icon.clone(),
                source,
            })?;
        swap_in(
            &mut slots,
            target_icon,
            icon_backup,
            has_staged_icon.then_some(staged_icon.as_path()),
        )
        .await?;

        let target_sha256 = sha256_path(paths, id, version);
        let sha_backup =
            pkg_parent.join(format!("{REPLACED_PREFIX}{}{SHA256_SUFFIX}", new_token()));
        let staged_sha256 = dir.join(format!("{STAGED_PACKAGE_DIR}{SHA256_SUFFIX}"));
        swap_in(&mut slots, target_sha256, sha_backup, Some(&staged_sha256)).await?;
        Ok(())
    }
    .await;

    match result {
        Ok(()) => Ok(PlacedPackage { slots }),
        Err(err) => {
            PlacedPackage { slots }.rollback().await;
            Err(err)
        }
    }
}

async fn read_sha256(
    paths: &PluginPaths,
    id: &PluginId,
    version: &semver::Version,
) -> Result<Option<String>, PluginError> {
    let path = sha256_path(paths, id, version);
    match tokio::fs::read_to_string(&path).await {
        Ok(text) => Ok(Some(text.trim().to_owned())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(PluginError::Io { path, source }),
    }
}

/// 删掉 `packages/<id>/` 与 `icons/<id>/` 下不在 `keep` 里的版本，以及换包时的残留。
/// 登记已经生效，删不掉的只记日志：留着的旧版本下次清理时再删。
async fn prune_versions(paths: &PluginPaths, id: &PluginId, keep: &[String]) {
    let kept = |name: &str| keep.iter().any(|version| version == name);
    let packages = package_root(paths, id);
    for name in dir_names(&packages).await {
        let version = name.strip_suffix(SHA256_SUFFIX).unwrap_or(&name);
        if !kept(version) {
            remove_quietly(&packages.join(&name)).await;
        }
    }
    let icons = icon_root(paths, id);
    for name in dir_names(&icons).await {
        let version = name.strip_suffix(".png").unwrap_or(&name);
        if !kept(version) {
            remove_quietly(&icons.join(&name)).await;
        }
    }
}

async fn dir_names(dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    let mut entries = match tokio::fs::read_dir(dir).await {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return names,
        Err(err) => {
            tracing::warn!(dir = %dir.display(), error = %err, "无法列出插件目录");
            return names;
        }
    };
    loop {
        match entries.next_entry().await {
            Ok(Some(entry)) => match entry.file_name().into_string() {
                Ok(name) => names.push(name),
                Err(raw) => {
                    tracing::warn!(dir = %dir.display(), name = ?raw, "插件目录里有无法识别的文件名")
                }
            },
            Ok(None) => return names,
            Err(err) => {
                tracing::warn!(dir = %dir.display(), error = %err, "无法列出插件目录");
                return names;
            }
        }
    }
}

/// 地基的路径表按版本给位置；同一插件各版本共用的那一层取它们的上一级。
fn package_root(paths: &PluginPaths, id: &PluginId) -> PathBuf {
    parent_of(&paths.package_dir(id, &semver::Version::new(0, 0, 0)))
}

fn icon_root(paths: &PluginPaths, id: &PluginId) -> PathBuf {
    parent_of(&paths.icon(id, &semver::Version::new(0, 0, 0)))
}

fn data_root(paths: &PluginPaths, id: &PluginId) -> PathBuf {
    parent_of(&paths.storage(id))
}

fn parent_of(path: &Path) -> PathBuf {
    path.parent()
        .expect("插件的落点都在 plugins/ 之下")
        .to_owned()
}

fn sha256_path(paths: &PluginPaths, id: &PluginId, version: &semver::Version) -> PathBuf {
    package_root(paths, id).join(format!("{version}{SHA256_SUFFIX}"))
}

/// 日志满了轮换出的 `<id>.log.1`。
fn rotated_log(log: &Path) -> PathBuf {
    let mut name: OsString = log.as_os_str().to_owned();
    name.push(".1");
    PathBuf::from(name)
}

async fn create_parent(path: &Path) -> Result<(), PluginError> {
    let parent = path.parent().expect("插件的落点都有上级目录");
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|source| PluginError::Io {
            path: parent.to_owned(),
            source,
        })
}

async fn rename(from: &Path, to: &Path) -> Result<(), PluginError> {
    tokio::fs::rename(from, to)
        .await
        .map_err(|source| PluginError::Io {
            path: from.to_owned(),
            source,
        })
}

/// 删文件或整个目录；本来就不在不算错。
async fn remove_path(path: &Path) -> Result<(), PluginError> {
    let meta = match tokio::fs::symlink_metadata(path).await {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(PluginError::Io {
                path: path.to_owned(),
                source,
            });
        }
    };
    let removed = if meta.is_dir() {
        tokio::fs::remove_dir_all(path).await
    } else {
        tokio::fs::remove_file(path).await
    };
    match removed {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(PluginError::Io {
            path: path.to_owned(),
            source,
        }),
    }
}

/// 收尾的清理：主操作已经成败落定，删不掉只记日志，不改变这次调用的结果。
async fn remove_quietly(path: &Path) {
    if let Err(err) = remove_path(path).await {
        tracing::warn!(path = %path.display(), error = %err, "清理插件文件失败");
    }
}

#[cfg(test)]
mod tests;
