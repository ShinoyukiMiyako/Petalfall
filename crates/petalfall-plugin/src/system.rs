//! 插件系统的总入口：可用性判定、登记表、概览，以及各部分之间的接线。
//!
//! 跨模块的依赖全部经这里的两个 trait（[`PluginNet`]、[`PluginIndex`]）与一条变更广播（[`Change`]）解开：
//! 运行时、联网出口、安装与索引各管各的文件，互相只认这几样。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant};

use petalfall_base::screen::{Screen, screen};
use petalfall_release::order::Channel;
use serde_json::{Map, Value};
use tokio::sync::{Mutex, OwnedMutexGuard, broadcast};
use tokio_util::sync::CancellationToken;

use crate::capability::{API_LEVEL, ApiSurface};
use crate::host::{FetchRequest, FetchResponse, HostError};
use crate::launcher::{BoxFuture, LauncherServices};
use crate::manifest::{
    MANIFEST_FILE, Manifest, ManifestError, PluginId, SettingContrib, check_compatible,
    parse_manifest,
};
use crate::model::{
    CommandView, ContributionsView, IndexSnapshot, IndexVersion, Overview, PanelView,
    PendingUpdateView, PermissionView, PluginError, PluginEvent, PluginStatus, PluginSummary,
    SHAPES_VERSION, ShapesFile, permission_key, shape_key,
};
use crate::paths::PluginPaths;
use crate::permission::{HostPattern, PermissionDecl, PermissionKind};
use crate::registry::{self, GrantRecord, Registry, RegistryEntry, disabled, host_text, source};
use crate::revocations::PluginRevocation;

/// 变更广播的缓冲：订阅方落后这么多条才会丢，丢了也只是多丢一次实例、多跑一次自动更新判定。
const CHANGE_CAPACITY: usize = 64;

/// 本构建认不认插件。官方构建只有预览版（预发布段为 dev.N）有；本机与 fork 构建都有。实验接口同一判定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gate {
    pub available: bool,
    pub experimental: bool,
    pub api_level: u32,
}

impl Gate {
    /// 兼容检查与运行时用的接口面。
    pub fn surface(&self) -> ApiSurface {
        if self.experimental {
            ApiSurface::WithExperimental
        } else {
            ApiSurface::Stable
        }
    }
}

pub fn gate(app_version: &semver::Version, official_build: bool) -> Gate {
    let available = !official_build || Channel::of(app_version.pre.as_str()) == Some(Channel::Dev);
    Gate {
        available,
        experimental: available,
        api_level: API_LEVEL,
    }
}

pub struct PluginSystemConfig {
    pub data_dir: PathBuf,
    pub app_version: semver::Version,
    pub official_build: bool,
    pub host: Arc<dyn LauncherServices>,
}

/// 插件联网的出口，在外壳 setup 里经 [`PluginSystem::install_net`] 装上；测试装假的。
///
/// 请求已过运行时的参数校验与权限初判（[`crate::host::HostCall::from_wire`]、[`crate::permission::Grants::check`]），
/// 出口仍要自己按 `caller.hosts` 再判一遍主机，并负责解析后的地址、跳转、限频、大小与时限。
/// 错误直接交还给插件，所以用插件看得到的 [`HostError`]：主机或地址被拒报 `PermissionDenied`，超频报 `RateLimited`。
pub trait PluginNet: Send + Sync + 'static {
    fn fetch<'a>(
        &'a self,
        caller: &'a NetCaller,
        request: FetchRequest,
    ) -> BoxFuture<'a, Result<FetchResponse, HostError>>;
}

pub struct NetCaller {
    pub plugin_id: PluginId,
    /// 已授予的 network 主机模式。
    pub hosts: Vec<HostPattern>,
    /// 这次调用被丢弃时取消，fetch 要在 1000 毫秒内返回。
    pub cancel: CancellationToken,
}

/// 插件索引，经 [`PluginSystem::install_index`] 装上。
pub trait PluginIndex: Send + Sync + 'static {
    /// 取索引并验签；缓存未超过 `max_age` 就直接用缓存（传 0 即强制去取）。取不到时返回缓存并标 stale，没有缓存才报错。
    fn refresh(&self, max_age: Duration) -> BoxFuture<'_, Result<IndexSnapshot, PluginError>>;
    /// 最近一次验过的索引（含从磁盘缓存重验得来的）；从没取到过为 None。
    fn cached(&self) -> Option<IndexSnapshot>;
    /// 下载索引列出的某个版本的包：只从编进程序的主机白名单取、只收 https、按 sha256 与大小核对。
    fn download<'a>(
        &'a self,
        version: &'a IndexVersion,
    ) -> BoxFuture<'a, Result<Vec<u8>, PluginError>>;
}

/// 登记表变化的广播。运行时据此丢掉相关插件的实例；自动更新在 IndexRefreshed 后跑。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Plugin(String),
    All,
    IndexRefreshed,
}

/// 已装插件当前版本（或文件夹）的清单与文件位置。
#[derive(Debug, Clone, PartialEq)]
pub struct InstalledPlugin {
    pub manifest: Manifest,
    /// 解开的包目录，或文件夹来源的文件夹。
    pub root: PathBuf,
    pub main_js: Option<PathBuf>,
    /// 包来源是安装时重编码的规范 PNG（不保证存在）；文件夹来源是文件夹里的原图，交给前端前要重编码。
    pub icon: Option<PathBuf>,
}

#[derive(Clone)]
pub struct PluginSystem {
    inner: Arc<Inner>,
}

struct Inner {
    paths: PluginPaths,
    gate: Gate,
    host: Arc<dyn LauncherServices>,
    registry: Mutex<Registry>,
    recovered: bool,
    runtime_off: AtomicBool,
    /// 最近一次落到登记表的吊销列表里标为恶意的条目。安装、更新与回退在改登记表的同一步里按它核对，
    /// 不等下一次检查。
    malicious: std::sync::Mutex<Vec<PluginRevocation>>,
    net: OnceLock<Arc<dyn PluginNet>>,
    index: OnceLock<Arc<dyn PluginIndex>>,
    changes: broadcast::Sender<Change>,
    /// 按安装凭据或插件 id 串行化落盘与目录替换，防止并发重命名撞车。
    install_locks: std::sync::Mutex<BTreeMap<String, Weak<Mutex<()>>>>,
}

impl PluginSystem {
    /// 只读登记表，不初始化引擎、不联网。setup 里经 block_on 调用。
    /// 不可用的构建连登记表也不读：测试版、正式版打开同一份数据目录时，登记表一个字节都不动（含改名留存）。
    pub async fn open(config: PluginSystemConfig) -> Result<Self, PluginError> {
        let gate = gate(&config.app_version, config.official_build);
        let (registry, recovered) = if gate.available {
            let started = Instant::now();
            let loaded = registry::load_or_recover(&config.data_dir)?;
            tracing::info!(
                elapsed_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX),
                plugins = loaded.registry.plugins.len(),
                system_enabled = loaded.registry.system_enabled,
                recovered = loaded.recovered,
                "已读插件登记表"
            );
            (loaded.registry, loaded.recovered)
        } else {
            tracing::info!(version = %config.app_version, "此构建不含插件系统，不读插件登记表");
            (Registry::empty(), false)
        };
        let (changes, _) = broadcast::channel(CHANGE_CAPACITY);
        Ok(Self {
            inner: Arc::new(Inner {
                paths: PluginPaths::new(&config.data_dir),
                gate,
                host: config.host,
                registry: Mutex::new(registry),
                recovered,
                runtime_off: AtomicBool::new(false),
                malicious: std::sync::Mutex::new(Vec::new()),
                net: OnceLock::new(),
                index: OnceLock::new(),
                changes,
                install_locks: std::sync::Mutex::new(BTreeMap::new()),
            }),
        })
    }

    pub fn gate(&self) -> Gate {
        self.inner.gate
    }

    pub fn paths(&self) -> &PluginPaths {
        &self.inner.paths
    }

    pub fn host(&self) -> &Arc<dyn LauncherServices> {
        &self.inner.host
    }

    /// 可用、系统已开、远程开关没关：否则报 Unavailable / SystemDisabled / RuntimeSwitchedOff。除概览与 set_system 外的入口都先调它。
    pub async fn ensure_running(&self) -> Result<(), PluginError> {
        if !self.inner.gate.available {
            return Err(PluginError::Unavailable);
        }
        if !self.inner.registry.lock().await.system_enabled {
            return Err(PluginError::SystemDisabled);
        }
        if self.runtime_off() {
            return Err(PluginError::RuntimeSwitchedOff);
        }
        Ok(())
    }

    pub async fn overview(&self) -> Result<Overview, PluginError> {
        let gate = self.inner.gate;
        let runtime_off = self.runtime_off();
        if !gate.available {
            return Ok(Overview {
                available: false,
                system_enabled: false,
                developer_mode: false,
                api_level: gate.api_level,
                experimental: gate.experimental,
                registry_recovered: false,
                runtime_off,
                index_updated_at: None,
                plugins: Vec::new(),
            });
        }
        let registry = self.inner.registry.lock().await.clone();
        let context = SummaryContext {
            developer_mode: registry.developer_mode,
            runtime_off,
            index: self.inner.index.get().and_then(|index| index.cached()),
            shapes: self.shape_rows().await?,
        };
        let mut plugins = Vec::with_capacity(registry.plugins.len());
        for (id, entry) in &registry.plugins {
            if !is_known_source(&entry.source) {
                tracing::warn!(id, source = %entry.source, "插件来源无法识别，按停用处理、不列出");
                continue;
            }
            let summary = match self.installed_from(id, entry).await {
                Ok(installed) => self.summary(id, entry, &installed, &context).await,
                Err(err) => {
                    tracing::warn!(
                        id,
                        error = %petalfall_base::error_with_causes(&err),
                        "读取插件清单失败，按不可读条目降级显示"
                    );
                    self.unreadable_summary(id, entry, &context, &err)
                }
            };
            plugins.push(summary);
        }
        Ok(Overview {
            available: true,
            system_enabled: registry.system_enabled,
            developer_mode: registry.developer_mode,
            api_level: gate.api_level,
            experimental: gate.experimental,
            registry_recovered: self.inner.recovered,
            runtime_off,
            index_updated_at: context.index.map(|snapshot| snapshot.fetched_at),
            plugins,
        })
    }

    /// `enabled`、`developer_mode` 只改给了的那项。关掉开发者模式时，文件夹来源的插件写上停用原因。
    pub async fn set_system(
        &self,
        enabled: Option<bool>,
        developer_mode: Option<bool>,
    ) -> Result<Overview, PluginError> {
        self.update_registry(Change::All, |registry| {
            if let Some(enabled) = enabled {
                registry.system_enabled = enabled;
            }
            if let Some(developer_mode) = developer_mode {
                registry.developer_mode = developer_mode;
                if !developer_mode {
                    for entry in registry.plugins.values_mut() {
                        if entry.source == source::FOLDER && entry.disabled_reason.is_none() {
                            entry.disabled_reason = Some(disabled::DEVELOPER_MODE_OFF.to_owned());
                        }
                    }
                }
            }
            Ok(())
        })
        .await?;
        self.overview().await
    }

    pub async fn entry(&self, id: &str) -> Result<RegistryEntry, PluginError> {
        self.inner
            .registry
            .lock()
            .await
            .plugins
            .get(id)
            .cloned()
            .ok_or_else(|| PluginError::NotFound { id: id.to_owned() })
    }

    /// 内存里当前生效的登记表副本，用于在落盘前做前置校验。
    pub(crate) async fn registry_snapshot(&self) -> Registry {
        self.inner.registry.lock().await.clone()
    }

    /// 在锁内改登记表、原子落盘，成功后广播 Change 并推 RegistryChanged。各模块改登记表只走这一条。
    /// 改动先落在副本上，落盘成功才换进内存：失败时内存与文件都是原样。不可用的构建一律拒绝，登记表不被改写。
    pub async fn update_registry<R>(
        &self,
        change: Change,
        f: impl FnOnce(&mut Registry) -> Result<R, PluginError>,
    ) -> Result<R, PluginError> {
        if !self.inner.gate.available {
            return Err(PluginError::Unavailable);
        }
        let mut current = self.inner.registry.lock().await;
        let mut next = current.clone();
        let value = f(&mut next)?;
        next.save(self.inner.paths.data_dir()).await?;
        *current = next;
        drop(current);
        self.broadcast(change);
        self.inner.host.emit(PluginEvent::RegistryChanged);
        Ok(value)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Change> {
        self.inner.changes.subscribe()
    }

    pub fn notify_index_refreshed(&self) {
        self.broadcast(Change::IndexRefreshed);
    }

    fn broadcast(&self, change: Change) {
        // 只在没有订阅方时失败；没人订阅就没人需要知道。
        let _ = self.inner.changes.send(change);
    }

    /// 读已装插件当前版本（或文件夹）的清单，返回清单与 main.js、图标的路径。
    pub async fn installed(&self, id: &str) -> Result<InstalledPlugin, PluginError> {
        let entry = self.entry(id).await?;
        self.installed_from(id, &entry).await
    }

    async fn installed_from(
        &self,
        id: &str,
        entry: &RegistryEntry,
    ) -> Result<InstalledPlugin, PluginError> {
        let plugin_id = registry_id(id)?;
        let root = match entry.source.as_str() {
            source::FOLDER => entry
                .folder
                .clone()
                .ok_or_else(|| PluginError::PackageInvalid {
                    reason: format!("插件 {id} 是文件夹来源，登记表里却没有文件夹路径"),
                })?,
            source::INDEX | source::PACKAGE => self
                .inner
                .paths
                .package_dir(&plugin_id, &registry_version(id, &entry.version)?),
            _ => {
                return Err(PluginError::Disabled {
                    id: id.to_owned(),
                    reason: None,
                });
            }
        };
        let manifest = read_manifest(&root).await?;
        if manifest.id != plugin_id {
            return Err(PluginError::PackageInvalid {
                reason: format!(
                    "{} 里的清单 id 是 {}，与登记的 {id} 不一致",
                    root.display(),
                    manifest.id.as_str()
                ),
            });
        }
        let folder = entry.source == source::FOLDER;
        if !folder && manifest.version.to_string() != entry.version {
            return Err(PluginError::PackageInvalid {
                reason: format!(
                    "{} 里的清单版本是 {}，与登记的 {} 不一致",
                    root.display(),
                    manifest.version,
                    entry.version
                ),
            });
        }
        let main_js = manifest.main.as_ref().map(|main| root.join(main.as_str()));
        let icon = manifest.icon.as_ref().map(|icon| {
            if folder {
                root.join(icon.as_str())
            } else {
                self.inner.paths.icon(&plugin_id, &manifest.version)
            }
        });
        Ok(InstalledPlugin {
            manifest,
            root,
            main_js,
            icon,
        })
    }

    pub fn set_runtime_off(&self, off: bool) {
        self.inner.runtime_off.store(off, Ordering::SeqCst);
    }

    pub fn runtime_off(&self) -> bool {
        self.inner.runtime_off.load(Ordering::SeqCst)
    }

    pub(crate) fn set_known_malicious(&self, entries: Vec<PluginRevocation>) {
        *self
            .inner
            .malicious
            .lock()
            .expect("恶意条目表的锁不会在持锁时崩溃") = entries;
    }

    pub(crate) fn known_malicious(&self) -> Vec<PluginRevocation> {
        self.inner
            .malicious
            .lock()
            .expect("恶意条目表的锁不会在持锁时崩溃")
            .clone()
    }

    /// 获取同键（token 或插件 id）的串行互斥锁，释放后由后续调用自动回收弱引用。
    pub(crate) async fn lock_install_key(&self, key: &str) -> OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self
                .inner
                .install_locks
                .lock()
                .expect("安装互斥表的锁不会在持锁时崩溃");
            locks.retain(|_, weak| weak.strong_count() > 0);
            if let Some(existing) = locks.get(key).and_then(Weak::upgrade) {
                existing
            } else {
                let fresh = Arc::new(Mutex::new(()));
                locks.insert(key.to_owned(), Arc::downgrade(&fresh));
                fresh
            }
        };
        lock.lock_owned().await
    }

    /// 重复装是 setup 接线写重了，直接 panic。
    pub fn install_net(&self, net: Arc<dyn PluginNet>) {
        if self.inner.net.set(net).is_err() {
            panic!("插件联网出口装了两次");
        }
    }

    /// 没装上是 setup 漏了接线，直接 panic。
    pub fn net(&self) -> Arc<dyn PluginNet> {
        Arc::clone(
            self.inner
                .net
                .get()
                .expect("插件联网出口没有在 setup 里装上"),
        )
    }

    /// 重复装是 setup 接线写重了，直接 panic。
    pub fn install_index(&self, index: Arc<dyn PluginIndex>) {
        if self.inner.index.set(index).is_err() {
            panic!("插件索引装了两次");
        }
    }

    /// 没装上是 setup 漏了接线，直接 panic。
    pub fn index(&self) -> Arc<dyn PluginIndex> {
        Arc::clone(self.inner.index.get().expect("插件索引没有在 setup 里装上"))
    }

    /// 面板形状缓存。派生数据：不存在或读不懂时当作没有，下次渲染会重写。
    async fn shape_rows(&self) -> Result<BTreeMap<String, u32>, PluginError> {
        let path = self.inner.paths.shapes();
        let bytes = match tokio::fs::read(&path).await {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
            Err(source) => return Err(PluginError::Io { path, source }),
        };
        match serde_json::from_slice::<ShapesFile>(&bytes) {
            Ok(file) if file.shapes_version == SHAPES_VERSION => Ok(file.rows),
            Ok(file) => {
                tracing::warn!(path = %path.display(), found = file.shapes_version, "面板形状缓存的格式版本不认识，当作没有");
                Ok(Default::default())
            }
            Err(err) => {
                tracing::warn!(path = %path.display(), error = %err, "面板形状缓存读不懂，当作没有");
                Ok(Default::default())
            }
        }
    }

    async fn summary(
        &self,
        id: &str,
        entry: &RegistryEntry,
        installed: &InstalledPlugin,
        context: &SummaryContext,
    ) -> PluginSummary {
        let manifest = &installed.manifest;
        let has_icon = match &installed.icon {
            Some(path) => match tokio::fs::try_exists(path).await {
                Ok(exists) => exists,
                Err(err) => {
                    tracing::warn!(
                        id,
                        path = %path.display(),
                        error = %err,
                        "检查插件图标是否存在失败，按无图标处理"
                    );
                    false
                }
            },
            None => false,
        };
        let pending_update = match &entry.pending_update {
            Some(pending) => self.pending_update_view(id, pending).await,
            None => None,
        };
        let update_available = if entry.source == source::FOLDER {
            None
        } else {
            context
                .index
                .as_ref()
                .and_then(|snapshot| snapshot.entries.iter().find(|item| item.id == id))
                .and_then(|item| item.latest_reachable(self.inner.gate.api_level))
                .filter(|latest| latest.version > manifest.version)
                .map(|latest| latest.version.to_string())
        };
        let publisher_fingerprint = fingerprint_or_warn(id, entry.publisher_key.as_deref());
        PluginSummary {
            id: id.to_owned(),
            name: manifest.name.clone(),
            description: manifest.description.clone(),
            manifest_error: None,
            version: entry.version.clone(),
            previous_version: entry.previous_version.clone(),
            source: entry.source.clone(),
            publisher_fingerprint,
            license: manifest.license.clone(),
            repository: manifest.repository.as_ref().map(ToString::to_string),
            enabled: entry.enabled,
            status: status_of(
                entry,
                manifest,
                self.inner.gate,
                context.developer_mode,
                context.runtime_off,
            ),
            has_icon,
            has_code: manifest.main.is_some(),
            permissions: permission_views(&manifest.permissions, &entry.granted),
            pending_update,
            update_available,
            contributions: contributions(id, manifest, &context.shapes),
            settings_values: settings_values(&manifest.contributes.settings, &entry.settings),
        }
    }

    async fn pending_update_view(
        &self,
        id: &str,
        pending: &crate::registry::PendingUpdate,
    ) -> Option<PendingUpdateView> {
        let result: Result<Manifest, PluginError> = async {
            let plugin_id = registry_id(id)?;
            let version = registry_version(id, &pending.version)?;
            read_manifest(&self.inner.paths.package_dir(&plugin_id, &version)).await
        }
        .await;
        match result {
            Ok(pending_manifest) => Some(PendingUpdateView {
                version: pending.version.clone(),
                added_permissions: added_views(&pending_manifest.permissions, &pending.added),
            }),
            Err(err) => {
                tracing::warn!(
                    id,
                    version = %pending.version,
                    error = %petalfall_base::error_with_causes(&err),
                    "待确认更新的清单无法读取，概览中忽略该待确认更新"
                );
                None
            }
        }
    }

    fn unreadable_summary(
        &self,
        id: &str,
        entry: &RegistryEntry,
        context: &SummaryContext,
        err: &PluginError,
    ) -> PluginSummary {
        let update_available = if entry.source == source::FOLDER {
            None
        } else {
            semver::Version::parse(&entry.version)
                .ok()
                .and_then(|current| {
                    context
                        .index
                        .as_ref()
                        .and_then(|snapshot| snapshot.entries.iter().find(|item| item.id == id))
                        .and_then(|item| item.latest_reachable(self.inner.gate.api_level))
                        .filter(|latest| latest.version > current)
                        .map(|latest| latest.version.to_string())
                })
        };
        PluginSummary {
            id: id.to_owned(),
            name: id.to_owned(),
            description: String::new(),
            manifest_error: Some(err.to_string()),
            version: entry.version.clone(),
            previous_version: entry.previous_version.clone(),
            source: entry.source.clone(),
            publisher_fingerprint: fingerprint_or_warn(id, entry.publisher_key.as_deref()),
            license: String::new(),
            repository: None,
            enabled: entry.enabled,
            status: unreadable_status_of(entry, err, context.developer_mode, context.runtime_off),
            has_icon: false,
            has_code: false,
            permissions: Vec::new(),
            pending_update: None,
            update_available,
            contributions: ContributionsView::default(),
            settings_values: Map::new(),
        }
    }
}

/// 概览里各插件共用的一份读数：开关与远程开关取同一刻的值，索引与形状缓存只读一次。
struct SummaryContext {
    developer_mode: bool,
    runtime_off: bool,
    index: Option<IndexSnapshot>,
    shapes: BTreeMap<String, u32>,
}

fn is_known_source(value: &str) -> bool {
    matches!(value, source::INDEX | source::PACKAGE | source::FOLDER)
}

/// 登记表的键当插件 id 用之前先过校验：它会成为目录名。
fn registry_id(id: &str) -> Result<PluginId, PluginError> {
    PluginId::parse(id).map_err(|_| PluginError::InvalidArgument(format!("插件 id {id} 不合规")))
}

fn registry_version(id: &str, version: &str) -> Result<semver::Version, PluginError> {
    semver::Version::parse(version).map_err(|err| PluginError::PackageInvalid {
        reason: format!("插件 {id} 登记的版本号 {version} 无法解析：{err}"),
    })
}

async fn read_manifest(root: &std::path::Path) -> Result<Manifest, PluginError> {
    let path = root.join(MANIFEST_FILE);
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|source| PluginError::Io { path, source })?;
    parse_manifest(&bytes).map_err(manifest_error)
}

fn manifest_error(err: ManifestError) -> PluginError {
    if err.needs_newer_launcher() {
        PluginError::NeedsNewerLauncher {
            reason: err.to_string(),
        }
    } else {
        PluginError::PackageInvalid {
            reason: err.to_string(),
        }
    }
}

fn fingerprint_or_warn(id: &str, key: Option<&str>) -> Option<String> {
    let key = key?;
    match petalfall_base::sign::fingerprint(key) {
        Ok(fingerprint) => Some(fingerprint),
        Err(err) => {
            tracing::warn!(id, error = %err, "登记的发布者公钥无法解析，概览中略过指纹");
            None
        }
    }
}

fn status_from_disabled_reason(reason: &str) -> PluginStatus {
    match reason {
        disabled::CRASHED => PluginStatus::Crashed,
        disabled::REVOKED_MALICIOUS => PluginStatus::RevokedMalicious,
        disabled::REVOKED_DEFECT => PluginStatus::RevokedDefect,
        disabled::NEEDS_NEWER_LAUNCHER => PluginStatus::NeedsNewerLauncher,
        disabled::DEVELOPER_MODE_OFF => PluginStatus::DeveloperModeOff,
        // 更新的版本写下的原因：这一版不知道它何时解除，按停用处理。
        _ => PluginStatus::Disabled,
    }
}

/// 状态的先后：宿主写下的停用原因最具体，先看它；再看远程开关、开发者模式、用户自己的开关，最后看兼容。
fn status_of(
    entry: &RegistryEntry,
    manifest: &Manifest,
    gate: Gate,
    developer_mode: bool,
    runtime_off: bool,
) -> PluginStatus {
    if let Some(reason) = &entry.disabled_reason {
        return status_from_disabled_reason(reason);
    }
    if runtime_off {
        return PluginStatus::RuntimeOff;
    }
    if entry.source == source::FOLDER && !developer_mode {
        return PluginStatus::DeveloperModeOff;
    }
    if !entry.enabled {
        return PluginStatus::Disabled;
    }
    if check_compatible(manifest, gate.surface()).is_ok() {
        PluginStatus::Ok
    } else {
        PluginStatus::NeedsNewerLauncher
    }
}

/// 清单无法读取时的降级状态：不返回 Ok，尽量保留更具体的宿主停用原因。
fn unreadable_status_of(
    entry: &RegistryEntry,
    err: &PluginError,
    developer_mode: bool,
    runtime_off: bool,
) -> PluginStatus {
    if let Some(reason) = &entry.disabled_reason {
        return status_from_disabled_reason(reason);
    }
    if runtime_off {
        return PluginStatus::RuntimeOff;
    }
    if entry.source == source::FOLDER && !developer_mode {
        return PluginStatus::DeveloperModeOff;
    }
    if matches!(err, PluginError::NeedsNewerLauncher { .. }) {
        return PluginStatus::NeedsNewerLauncher;
    }
    PluginStatus::Disabled
}

/// 作者写的理由命中设备码过滤时不显示。
fn shown_reason(reason: &str) -> String {
    if screen(reason) == Some(Screen::DeviceCode) {
        String::new()
    } else {
        reason.to_owned()
    }
}

fn granted(records: &[GrantRecord], kind: PermissionKind, host: Option<&str>) -> bool {
    records.iter().any(|record| {
        record.kind == kind.as_str()
            && host.is_none_or(|host| record.hosts.iter().any(|granted| granted == host))
    })
}

fn view(decl: &PermissionDecl, host: Option<&HostPattern>, granted_now: bool) -> PermissionView {
    let host_string = host.map(host_text);
    PermissionView {
        key: permission_key(decl.kind, host_string.as_deref()),
        kind: decl.kind,
        wide: host.is_some_and(HostPattern::is_wildcard),
        host: host_string,
        reason: shown_reason(&decl.reason),
        granted: granted_now,
    }
}

/// 清单声明的每一项权限，标上是否已授予。
fn permission_views(decls: &[PermissionDecl], records: &[GrantRecord]) -> Vec<PermissionView> {
    let mut views = Vec::new();
    for decl in decls {
        if decl.kind.takes_hosts() {
            for host in &decl.hosts {
                let text = host_text(host);
                views.push(view(
                    decl,
                    Some(host),
                    granted(records, decl.kind, Some(&text)),
                ));
            }
        } else {
            views.push(view(decl, None, granted(records, decl.kind, None)));
        }
    }
    views
}

/// 待确认更新里新增的权限，理由取新版本的清单。
fn added_views(decls: &[PermissionDecl], added: &[GrantRecord]) -> Vec<PermissionView> {
    permission_views(decls, &[])
        .into_iter()
        .filter(|item| granted(added, item.kind, item.host.as_deref()))
        .collect()
}

fn contributions(
    id: &str,
    manifest: &Manifest,
    shapes: &BTreeMap<String, u32>,
) -> ContributionsView {
    let contributes = &manifest.contributes;
    ContributionsView {
        commands: contributes
            .commands
            .iter()
            .map(|command| CommandView {
                id: command.id.as_str().to_owned(),
                title: command.title.clone(),
                keywords: command.keywords.clone(),
                open_url: command.open_url.as_ref().map(ToString::to_string),
            })
            .collect(),
        panels: contributes
            .instance_panels
            .iter()
            .map(|panel| PanelView {
                id: panel.id.as_str().to_owned(),
                title: panel.title.clone(),
                estimated_rows: panel.estimated_rows,
                shape_rows: shapes.get(&shape_key(id, panel.id.as_str())).copied(),
            })
            .collect(),
        settings: contributes.settings.clone(),
    }
}

/// 每个声明的设置项取存下的值；没存过、类型对不上、单选值不在当前选项内或数值越界时取清单默认值。
fn settings_values(declared: &[SettingContrib], stored: &Map<String, Value>) -> Map<String, Value> {
    declared
        .iter()
        .map(|setting| {
            let (key, value) = match setting {
                SettingContrib::Toggle { key, default, .. } => {
                    let value = stored
                        .get(key.as_str())
                        .filter(|value| value.is_boolean())
                        .cloned()
                        .unwrap_or(Value::Bool(*default));
                    (key.as_str(), value)
                }
                SettingContrib::Choice {
                    key,
                    options,
                    default,
                    ..
                } => {
                    let value = stored
                        .get(key.as_str())
                        .filter(|value| {
                            value
                                .as_str()
                                .is_some_and(|raw| options.iter().any(|opt| opt.value == raw))
                        })
                        .cloned()
                        .unwrap_or_else(|| Value::String(default.clone()));
                    (key.as_str(), value)
                }
                SettingContrib::Number {
                    key,
                    min,
                    max,
                    default,
                    ..
                } => {
                    let value = stored
                        .get(key.as_str())
                        .filter(|value| {
                            value
                                .as_f64()
                                .is_some_and(|num| num.is_finite() && (*min..=*max).contains(&num))
                        })
                        .cloned()
                        .unwrap_or_else(|| Value::from(*default));
                    (key.as_str(), value)
                }
            };
            (key.to_owned(), value)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Mutex as StdMutex;

    use petalfall_base::proxy::ProxySetting;
    use serde_json::json;

    use super::*;
    use crate::host::{InstanceDetail, InstanceInfo};
    use crate::launcher::LauncherError;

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

    async fn open(
        data_dir: &Path,
        app_version: &str,
        official_build: bool,
    ) -> (PluginSystem, Arc<FakeLauncher>) {
        let launcher = Arc::new(FakeLauncher::default());
        let system = PluginSystem::open(PluginSystemConfig {
            data_dir: data_dir.to_owned(),
            app_version: version(app_version),
            official_build,
            host: launcher.clone(),
        })
        .await
        .expect("能打开插件系统");
        (system, launcher)
    }

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    const MANIFEST: &str = r#"{
        "manifest_version": 1,
        "id": "org.example.notice-board",
        "name": "服务器公告板",
        "description": "显示服务器公告。",
        "version": "1.4.0",
        "api": 1,
        "main": "main.js",
        "icon": "icon.png",
        "license": "MIT",
        "repository": "https://example.org/notice-board",
        "contributes": {
            "commands": [{"id": "refresh", "title": "刷新公告", "keywords": ["公告"]}],
            "instance_panels": [{"id": "board", "title": "公告", "estimated_rows": 3}],
            "settings": [
                {"key": "show_closed", "type": "toggle", "title": "显示已结束", "default": false},
                {"key": "limit", "type": "number", "title": "条数", "min": 1, "max": 20, "step": 1, "default": 5}
            ]
        },
        "permissions": [
            {"kind": "network", "hosts": ["api.example.org", "*.cdn.example.org"], "reason": "读取公告"},
            {"kind": "notify", "reason": "提醒新公告"},
            {"kind": "instances.read", "reason": "打开 microsoft.com/link 输入代码"}
        ]
    }"#;

    fn entry(source: &str) -> RegistryEntry {
        RegistryEntry {
            version: "1.4.0".into(),
            enabled: true,
            source: source.into(),
            publisher_key: None,
            granted: vec![
                GrantRecord {
                    kind: "network".into(),
                    hosts: vec!["api.example.org".into()],
                    extra: Map::new(),
                },
                GrantRecord {
                    kind: "notify".into(),
                    hosts: vec![],
                    extra: Map::new(),
                },
            ],
            disabled_reason: None,
            previous_version: None,
            folder: None,
            package_sha256: None,
            crashes: vec![],
            settings: Map::from_iter([("limit".to_owned(), json!("十"))]),
            pending_update: None,
            installed_at: Some(1_733_000_000_000),
            extra: Map::new(),
        }
    }

    #[test]
    fn gate_follows_channel_and_official_build() {
        assert!(gate(&version("1.1.0-dev.3"), true).available);
        assert!(!gate(&version("1.1.0-beta.1"), true).available);
        assert!(!gate(&version("1.1.0"), true).available);
        assert!(gate(&version("1.0.0"), false).available);
        assert_eq!(
            gate(&version("1.1.0-dev.3"), true),
            Gate {
                available: true,
                experimental: true,
                api_level: API_LEVEL
            }
        );
        assert_eq!(gate(&version("1.1.0"), true).surface(), ApiSurface::Stable);
    }

    #[tokio::test]
    async fn ensure_running_refuses_in_order() {
        let data = tempfile::tempdir().unwrap();

        let (beta, _) = open(data.path(), "1.1.0-beta.1", true).await;
        assert!(matches!(
            beta.ensure_running().await,
            Err(PluginError::Unavailable)
        ));

        let (dev, _) = open(data.path(), "1.1.0-dev.3", true).await;
        assert!(matches!(
            dev.ensure_running().await,
            Err(PluginError::SystemDisabled)
        ));
        dev.set_system(Some(true), None).await.unwrap();
        dev.ensure_running().await.unwrap();
        dev.set_runtime_off(true);
        assert!(matches!(
            dev.ensure_running().await,
            Err(PluginError::RuntimeSwitchedOff)
        ));
    }

    #[tokio::test]
    async fn unavailable_build_never_reads_or_writes_the_registry() {
        let data = tempfile::tempdir().unwrap();
        let path = data.path().join("plugins/plugins.json");
        write(&path, b"not json");

        let (beta, launcher) = open(data.path(), "1.1.0-beta.1", true).await;
        let overview = beta.overview().await.unwrap();
        assert!(!overview.available);
        assert!(overview.plugins.is_empty());
        assert!(matches!(
            beta.set_system(Some(true), None).await,
            Err(PluginError::Unavailable)
        ));

        assert_eq!(std::fs::read(&path).unwrap(), b"not json");
        assert_eq!(
            std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
            1,
            "坏表不应被改名留存"
        );
        assert!(launcher.events.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn broken_registry_is_preserved_and_reported() {
        let data = tempfile::tempdir().unwrap();
        write(&data.path().join("plugins/plugins.json"), b"{");

        let (dev, _) = open(data.path(), "1.1.0-dev.3", true).await;

        assert!(dev.overview().await.unwrap().registry_recovered);
    }

    #[tokio::test]
    async fn set_system_persists_broadcasts_and_disables_folder_plugins() {
        let data = tempfile::tempdir().unwrap();
        let folder = data.path().join("dev/notice-board");
        write(&folder.join(MANIFEST_FILE), MANIFEST.as_bytes());
        let mut registry = Registry::empty();
        registry.developer_mode = true;
        registry.plugins.insert(
            "org.example.notice-board".into(),
            RegistryEntry {
                folder: Some(folder),
                ..entry(source::FOLDER)
            },
        );
        registry.save(data.path()).await.unwrap();

        let (dev, launcher) = open(data.path(), "1.0.0", false).await;
        let mut changes = dev.subscribe();
        let overview = dev.set_system(Some(true), Some(false)).await.unwrap();

        assert!(overview.system_enabled);
        assert!(!overview.developer_mode);
        assert_eq!(overview.plugins[0].status, PluginStatus::DeveloperModeOff);
        assert_eq!(changes.try_recv().unwrap(), Change::All);
        assert_eq!(
            *launcher.events.lock().unwrap(),
            vec![PluginEvent::RegistryChanged]
        );
        let saved = Registry::load(data.path()).unwrap();
        assert!(saved.system_enabled);
        assert!(!saved.developer_mode);
        assert_eq!(
            saved.plugins["org.example.notice-board"]
                .disabled_reason
                .as_deref(),
            Some(disabled::DEVELOPER_MODE_OFF)
        );
    }

    #[tokio::test]
    async fn failed_update_leaves_memory_and_disk_unchanged() {
        let data = tempfile::tempdir().unwrap();
        let (dev, launcher) = open(data.path(), "1.0.0", false).await;

        let result: Result<(), PluginError> = dev
            .update_registry(Change::All, |registry| {
                registry.system_enabled = true;
                Err(PluginError::InvalidArgument("测试".into()))
            })
            .await;

        assert!(matches!(result, Err(PluginError::InvalidArgument(_))));
        assert!(!dev.overview().await.unwrap().system_enabled);
        assert!(!data.path().join("plugins/plugins.json").exists());
        assert!(launcher.events.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn overview_summarizes_an_installed_package() {
        let data = tempfile::tempdir().unwrap();
        let paths = PluginPaths::new(data.path());
        let id = PluginId::parse("org.example.notice-board").unwrap();
        write(
            &paths
                .package_dir(&id, &version("1.4.0"))
                .join(MANIFEST_FILE),
            MANIFEST.as_bytes(),
        );
        write(&paths.icon(&id, &version("1.4.0")), b"png");
        write(
            &paths.shapes(),
            br#"{"shapes_version": 1, "rows": {"org.example.notice-board/board": 5}}"#,
        );
        let mut registry = Registry::empty();
        registry.system_enabled = true;
        registry
            .plugins
            .insert("org.example.notice-board".into(), entry(source::INDEX));
        registry.save(data.path()).await.unwrap();

        let (dev, _) = open(data.path(), "1.1.0-dev.3", true).await;
        let overview = dev.overview().await.unwrap();

        assert!(overview.available && overview.system_enabled);
        let plugin = &overview.plugins[0];
        assert_eq!(plugin.name, "服务器公告板");
        assert_eq!(plugin.status, PluginStatus::Ok);
        assert!(plugin.has_icon && plugin.has_code);
        assert_eq!(
            plugin.repository.as_deref(),
            Some("https://example.org/notice-board")
        );
        let permissions: Vec<(&str, bool, bool, &str)> = plugin
            .permissions
            .iter()
            .map(|p| (p.key.as_str(), p.granted, p.wide, p.reason.as_str()))
            .collect();
        assert_eq!(
            permissions,
            [
                ("network:api.example.org", true, false, "读取公告"),
                ("network:*.cdn.example.org", false, true, "读取公告"),
                ("notify", true, false, "提醒新公告"),
                ("instances.read", false, false, ""),
            ]
        );
        assert_eq!(plugin.contributions.panels[0].shape_rows, Some(5));
        assert_eq!(plugin.contributions.commands[0].open_url, None);
        assert_eq!(
            plugin.settings_values,
            Map::from_iter([
                ("show_closed".to_owned(), json!(false)),
                ("limit".to_owned(), json!(5.0)),
            ])
        );
        assert_eq!(plugin.update_available, None);
    }

    #[test]
    fn status_prefers_host_reasons_then_switches_then_user_choice() {
        let manifest = parse_manifest(MANIFEST.as_bytes()).unwrap();
        let open_gate = gate(&version("1.0.0"), false);
        let with = |reason: Option<&str>, enabled: bool, source_kind: &str| RegistryEntry {
            disabled_reason: reason.map(str::to_owned),
            enabled,
            ..entry(source_kind)
        };

        assert_eq!(
            status_of(
                &with(Some(disabled::REVOKED_MALICIOUS), true, source::INDEX),
                &manifest,
                open_gate,
                true,
                true
            ),
            PluginStatus::RevokedMalicious
        );
        assert_eq!(
            status_of(
                &with(Some("quarantined_by_review"), true, source::INDEX),
                &manifest,
                open_gate,
                true,
                false
            ),
            PluginStatus::Disabled
        );
        assert_eq!(
            status_of(
                &with(None, true, source::INDEX),
                &manifest,
                open_gate,
                true,
                true
            ),
            PluginStatus::RuntimeOff
        );
        assert_eq!(
            status_of(
                &with(None, true, source::FOLDER),
                &manifest,
                open_gate,
                false,
                false
            ),
            PluginStatus::DeveloperModeOff
        );
        assert_eq!(
            status_of(
                &with(None, false, source::INDEX),
                &manifest,
                open_gate,
                true,
                false
            ),
            PluginStatus::Disabled
        );
        assert_eq!(
            status_of(
                &with(None, true, source::INDEX),
                &manifest,
                open_gate,
                true,
                false
            ),
            PluginStatus::Ok
        );
    }

    #[test]
    fn settings_values_fall_back_when_choice_option_is_removed() {
        let manifest = parse_manifest(
            r#"{
                "manifest_version": 1,
                "id": "org.example.choice-fallback",
                "name": "示例插件",
                "description": "测试单选选项变更后的回退。",
                "version": "1.1.0",
                "api": 1,
                "license": "MIT",
                "contributes": {
                    "settings": [
                        {
                            "key": "theme",
                            "type": "choice",
                            "title": "主题",
                            "options": [
                                {"value": "a", "title": "甲"},
                                {"value": "c", "title": "丙"}
                            ],
                            "default": "a"
                        },
                        {
                            "key": "limit",
                            "type": "number",
                            "title": "条数",
                            "min": 1,
                            "max": 10,
                            "step": 1,
                            "default": 5
                        }
                    ]
                }
            }"#
            .as_bytes(),
        )
        .unwrap();
        let stored = Map::from_iter([
            ("theme".to_owned(), json!("b")),
            ("limit".to_owned(), json!(99)),
        ]);
        let values = settings_values(&manifest.contributes.settings, &stored);
        assert_eq!(values["theme"], json!("a"));
        assert_eq!(values["limit"], json!(5.0));

        let valid = Map::from_iter([
            ("theme".to_owned(), json!("c")),
            ("limit".to_owned(), json!(8)),
        ]);
        let values = settings_values(&manifest.contributes.settings, &valid);
        assert_eq!(values["theme"], json!("c"));
        assert_eq!(values["limit"], json!(8));
    }

    #[tokio::test]
    async fn overview_degrades_unreadable_manifests_and_pending_updates() {
        let data = tempfile::tempdir().unwrap();
        let paths = PluginPaths::new(data.path());
        let ok_id = PluginId::parse("org.example.notice-board").unwrap();
        write(
            &paths
                .package_dir(&ok_id, &version("1.4.0"))
                .join(MANIFEST_FILE),
            MANIFEST.as_bytes(),
        );
        // 待确认更新目录缺失（或损坏），不应拖垮正常插件和整个概览。
        let broken_pending = crate::registry::PendingUpdate {
            version: "1.5.0".into(),
            package_sha256: "a".repeat(64),
            added: Vec::new(),
            extra: Map::new(),
        };
        let corrupt_folder = data.path().join("dev/corrupt");
        write(&corrupt_folder.join(MANIFEST_FILE), b"{not valid json");
        let missing_folder = data.path().join("dev/deleted");

        let mut registry = Registry::empty();
        registry.system_enabled = true;
        registry.developer_mode = true;
        registry.plugins.insert(
            "org.example.notice-board".into(),
            RegistryEntry {
                pending_update: Some(broken_pending),
                ..entry(source::INDEX)
            },
        );
        registry.plugins.insert(
            "org.example.corrupt".into(),
            RegistryEntry {
                folder: Some(corrupt_folder),
                ..entry(source::FOLDER)
            },
        );
        registry.plugins.insert(
            "org.example.deleted".into(),
            RegistryEntry {
                folder: Some(missing_folder),
                ..entry(source::FOLDER)
            },
        );
        registry.save(data.path()).await.unwrap();

        let (dev, _) = open(data.path(), "1.1.0-dev.3", true).await;
        let overview = dev.overview().await.unwrap();
        assert_eq!(overview.plugins.len(), 3);

        let healthy = overview
            .plugins
            .iter()
            .find(|p| p.id == "org.example.notice-board")
            .unwrap();
        assert_eq!(healthy.status, PluginStatus::Ok);
        assert_eq!(healthy.name, "服务器公告板");
        assert_eq!(healthy.manifest_error, None);
        assert_eq!(healthy.pending_update, None);

        for broken_id in ["org.example.corrupt", "org.example.deleted"] {
            let broken = overview.plugins.iter().find(|p| p.id == broken_id).unwrap();
            assert_eq!(broken.status, PluginStatus::Disabled);
            assert_eq!(broken.name, broken_id);
            assert_eq!(broken.description, "");
            assert!(broken.manifest_error.is_some(), "{broken_id}");
            assert!(!broken.has_icon && !broken.has_code);
            assert!(broken.contributions.commands.is_empty());
            assert!(broken.contributions.panels.is_empty());
            assert!(broken.contributions.settings.is_empty());
        }

        // 存在损坏插件时，仍可卸载坏插件并关停插件系统。
        dev.uninstall("org.example.deleted").await.unwrap();
        let after_off = dev.set_system(Some(false), None).await.unwrap();
        assert!(!after_off.system_enabled);
        assert_eq!(after_off.plugins.len(), 2);
    }
}
