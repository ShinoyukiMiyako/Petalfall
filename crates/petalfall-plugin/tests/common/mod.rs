//! 集成测试共用：假宿主 [`FakeHost`]、取内置运行时模块的 [`runtime_wasm`]、读探针插件的辅助函数，
//! 以及 50 条的登记表 [`registry_with_50_plugins`]。

// 每个测试程序只用到这里的一部分，没用到的在那个程序里算死代码。
#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use petalfall_plugin::host::{
    CallerInfo, FetchResponse, HostCall, HostError, HostFuture, HostServices, InstanceDetail,
    InstanceInfo, LoaderKind, LogLevel, ModInfo, ModPlatform, ModSourceInfo, NotifyLevel,
    StorageScope,
};
use petalfall_plugin::limits;
use petalfall_plugin::manifest::{MANIFEST_FILE, Manifest, SettingContrib};
use petalfall_plugin::registry::GrantRecord;
use petalfall_plugin::{Grants, LoadedPlugin, PluginId, Registry, RegistryEntry, parse_manifest};
use serde_json::{Map, Value, json};

/// 内置 JS 运行时模块的字节：环境变量 `PETALFALL_JS_RUNTIME` 指的文件，没设时取构建脚本的产物。
/// 模块不在就直接失败，不跳过测试：跳过会让没构建模块的机器上整组运行时测试悄悄变成通过。
pub fn runtime_wasm() -> Vec<u8> {
    let path = match std::env::var_os("PETALFALL_JS_RUNTIME") {
        Some(path) => PathBuf::from(path),
        None => {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugin-runtime/out/petalfall-js.wasm")
        }
    };
    match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            panic!(
                "运行时模块不存在：先在仓库根运行 bash plugin-runtime/build.sh（查找的位置：{}）",
                path.display()
            )
        }
        Err(err) => panic!("无法读取运行时模块 {}：{err}", path.display()),
    }
}

/// 探针插件 `<dir>` 的目录：环境变量 `PETALFALL_PLUGIN_PROBES` 指的目录下，没设时取源码树里的 `tests/probes`。
/// 编好的测试程序拷到别的机器上跑时，编译期的源码路径在那边不存在，要靠环境变量指到拷过去的探针。
pub fn probe_dir(dir: &str) -> PathBuf {
    let probes = match std::env::var_os("PETALFALL_PLUGIN_PROBES") {
        Some(probes) => PathBuf::from(probes),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/probes"),
    };
    probes.join(dir)
}

/// `tests/probes/<dir>/` 下的清单，必须能过 `parse_manifest`。
pub fn manifest_for(dir: &str) -> Manifest {
    let path = probe_dir(dir).join(MANIFEST_FILE);
    let bytes = std::fs::read(&path)
        .unwrap_or_else(|err| panic!("无法读取探针清单 {}：{err}", path.display()));
    parse_manifest(&bytes).unwrap_or_else(|err| panic!("探针 {dir} 的清单无效：{err}"))
}

/// 探针插件按「安装时同意了全部声明的权限、设置项都是默认值」装好的样子。
pub fn loaded(dir: &str) -> LoadedPlugin {
    let manifest = manifest_for(dir);
    // 没有 main 的纯声明插件给空脚本：运行时应凭清单拒绝激活，不该去跑它。
    let main_js = match &manifest.main {
        Some(main) => {
            let path = probe_dir(dir).join(main.as_str());
            std::fs::read_to_string(&path)
                .unwrap_or_else(|err| panic!("无法读取探针脚本 {}：{err}", path.display()))
        }
        None => String::new(),
    };
    let grants = Grants::all_declared(&manifest.permissions);
    let settings = default_settings(&manifest);
    LoadedPlugin {
        manifest,
        main_js,
        grants,
        settings,
    }
}

fn default_settings(manifest: &Manifest) -> Map<String, Value> {
    manifest
        .contributes
        .settings
        .iter()
        .map(|setting| match setting {
            SettingContrib::Toggle { key, default, .. } => {
                (key.as_str().to_owned(), Value::Bool(*default))
            }
            SettingContrib::Choice { key, default, .. } => {
                (key.as_str().to_owned(), Value::String(default.clone()))
            }
            SettingContrib::Number { key, default, .. } => {
                (key.as_str().to_owned(), json!(default))
            }
        })
        .collect()
}

pub fn grant(kind: &str, hosts: &[&str]) -> GrantRecord {
    GrantRecord {
        kind: kind.to_owned(),
        hosts: hosts.iter().map(|host| (*host).to_owned()).collect(),
        extra: Map::new(),
    }
}

/// 50 个插件、每个 4 项授权、可选字段都填上的登记表，接近装满插件的用户的表的大小。
/// 登记表的读写测试与量冷启动读表耗时的门槛测试共用这一张。
pub fn registry_with_50_plugins() -> Registry {
    let mut registry = Registry::empty();
    for index in 0..50u32 {
        let disabled = index % 5 == 0;
        let entry = RegistryEntry {
            version: format!("1.{index}.0"),
            enabled: !disabled,
            source: "index".to_owned(),
            // 与 minisign 公钥的 base64 等长。
            publisher_key: Some(format!("RWS{index:053}")),
            granted: vec![
                grant("network", &["api.example.org", "*.cdn.example.org"]),
                grant("instances.read", &[]),
                grant("notify", &[]),
                grant("open_url", &["example.org", "*.docs.example.org"]),
            ],
            disabled_reason: disabled.then(|| "user".to_owned()),
            previous_version: (index > 0).then(|| format!("1.{}.0", index - 1)),
            folder: None,
            package_sha256: Some(format!("{index:064x}")),
            crashes: Vec::new(),
            settings: Map::from_iter([("show_closed".to_owned(), serde_json::json!(true))]),
            pending_update: None,
            installed_at: Some(1_733_000_000_000 + u64::from(index)),
            extra: Map::new(),
        };
        registry
            .plugins
            .insert(format!("org.example.plugin-{index:02}"), entry);
    }
    registry
}

#[derive(Debug, Clone, PartialEq)]
pub struct Notification {
    pub plugin: PluginId,
    pub level: NotifyLevel,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LogLine {
    pub plugin: PluginId,
    pub level: LogLevel,
    pub line: String,
}

/// 存储按（插件，实例）分桶；实例为 None 是全局存储。
type StorageBucket = (PluginId, Option<String>);

struct FakeState {
    storage: BTreeMap<StorageBucket, BTreeMap<String, Value>>,
    notifications: Vec<Notification>,
    opened_urls: Vec<String>,
    fetched_urls: Vec<String>,
    logs: Vec<LogLine>,
    calls: BTreeMap<&'static str, usize>,
    open_url_result: bool,
    fetch_responses: HashMap<String, FetchResponse>,
    fetch_delay: Duration,
}

/// 内存里的假宿主。存储照 `STORAGE_*` 配额执行；`open_url` 默认回 true；联网只认登记过的网址，
/// 可以配一个人为延迟让调用走异步等待的路径；实例列表固定，其中 `survival` 带 3 个 Mod。
pub struct FakeHost {
    state: Mutex<FakeState>,
    instances: Vec<InstanceDetail>,
}

impl Default for FakeHost {
    fn default() -> Self {
        Self::new()
    }
}

fn normalized_url(url: &str) -> String {
    url::Url::parse(url)
        .unwrap_or_else(|err| panic!("测试网址 {url} 无法解析：{err}"))
        .to_string()
}

fn entry_bytes(key: &str, value: &Value) -> u64 {
    (key.len() + value.to_string().len()) as u64
}

fn bucket_bytes(bucket: &BTreeMap<String, Value>) -> u64 {
    bucket
        .iter()
        .map(|(key, value)| entry_bytes(key, value))
        .sum()
}

fn fixed_instances() -> Vec<InstanceDetail> {
    vec![
        InstanceDetail {
            info: InstanceInfo {
                id: "survival".into(),
                name: "生存".into(),
                game_version: Some("1.21.1".into()),
                loader: LoaderKind::Fabric,
                loader_version: Some("0.16.10".into()),
            },
            mods: vec![
                ModInfo {
                    file_name: "sodium-fabric-0.6.0+mc1.21.1.jar".into(),
                    enabled: true,
                    name: Some("Sodium".into()),
                    version: Some("0.6.0".into()),
                    source: Some(ModSourceInfo {
                        platform: ModPlatform::Modrinth,
                        project_id: "AANobbMI".into(),
                    }),
                },
                ModInfo {
                    file_name: "jei-1.21.1-fabric-19.21.0.247.jar".into(),
                    enabled: true,
                    name: Some("Just Enough Items".into()),
                    version: Some("19.21.0.247".into()),
                    source: Some(ModSourceInfo {
                        platform: ModPlatform::Curseforge,
                        project_id: "238222".into(),
                    }),
                },
                ModInfo {
                    file_name: "local-tweaks.jar.disabled".into(),
                    enabled: false,
                    name: None,
                    version: None,
                    source: None,
                },
            ],
        },
        InstanceDetail {
            info: InstanceInfo {
                id: "vanilla".into(),
                name: "原版".into(),
                game_version: Some("1.20.1".into()),
                loader: LoaderKind::Vanilla,
                loader_version: None,
            },
            mods: vec![],
        },
    ]
}

impl FakeHost {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(FakeState {
                storage: BTreeMap::new(),
                notifications: Vec::new(),
                opened_urls: Vec::new(),
                fetched_urls: Vec::new(),
                logs: Vec::new(),
                calls: BTreeMap::new(),
                open_url_result: true,
                fetch_responses: HashMap::new(),
                fetch_delay: Duration::ZERO,
            }),
            instances: fixed_instances(),
        }
    }

    fn state(&self) -> MutexGuard<'_, FakeState> {
        self.state
            .lock()
            .expect("假宿主的状态锁已被持锁时崩溃的线程毒化")
    }

    /// 之后对 `url` 的 net.fetch 返回这个状态码与响应体。
    pub fn respond(&self, url: &str, status: u16, body: impl Into<String>) {
        let url = normalized_url(url);
        let response = FetchResponse {
            status,
            url: url.clone(),
            headers: BTreeMap::new(),
            body: body.into(),
        };
        self.state().fetch_responses.insert(url, response);
    }

    /// 每次 net.fetch 先等这么久（tokio 的时钟，测试里暂停时钟也成立）。
    pub fn set_fetch_delay(&self, delay: Duration) {
        self.state().fetch_delay = delay;
    }

    /// open_url 的回答：true 是已交给浏览器，false 是用户在确认框里取消。
    pub fn set_open_url_result(&self, result: bool) {
        self.state().open_url_result = result;
    }

    pub fn instances(&self) -> &[InstanceDetail] {
        &self.instances
    }

    pub fn notifications(&self) -> Vec<Notification> {
        self.state().notifications.clone()
    }

    pub fn opened_urls(&self) -> Vec<String> {
        self.state().opened_urls.clone()
    }

    pub fn fetched_urls(&self) -> Vec<String> {
        self.state().fetched_urls.clone()
    }

    pub fn logs(&self) -> Vec<LogLine> {
        self.state().logs.clone()
    }

    /// 宿主收到的某个线上方法（`HostCall::method()`）的调用次数。
    pub fn call_count(&self, method: &str) -> usize {
        self.state().calls.get(method).copied().unwrap_or(0)
    }

    pub fn total_calls(&self) -> usize {
        self.state().calls.values().sum()
    }

    pub fn storage_value(
        &self,
        plugin: &PluginId,
        instance: Option<&str>,
        key: &str,
    ) -> Option<Value> {
        let bucket = (plugin.clone(), instance.map(str::to_owned));
        self.state()
            .storage
            .get(&bucket)
            .and_then(|entries| entries.get(key))
            .cloned()
    }

    fn bucket(plugin: &PluginId, scope: StorageScope) -> (StorageBucket, u64) {
        match scope {
            StorageScope::Global => ((plugin.clone(), None), limits::STORAGE_GLOBAL_BYTES),
            StorageScope::Instance(id) => {
                ((plugin.clone(), Some(id)), limits::STORAGE_INSTANCE_BYTES)
            }
        }
    }

    fn storage_set(
        &self,
        plugin: &PluginId,
        scope: StorageScope,
        key: String,
        value: Value,
    ) -> Result<Value, HostError> {
        let (bucket, quota) = Self::bucket(plugin, scope);
        let mut state = self.state();
        let entries = state.storage.entry(bucket).or_default();
        let replaced = entries.get(&key).map_or(0, |old| entry_bytes(&key, old));
        let after = bucket_bytes(entries) - replaced + entry_bytes(&key, &value);
        if after > quota {
            return Err(HostError::QuotaExceeded);
        }
        entries.insert(key, value);
        Ok(Value::Null)
    }

    async fn fetch(&self, url: String) -> Result<Value, HostError> {
        let (delay, response) = {
            let mut state = self.state();
            state.fetched_urls.push(url.clone());
            (state.fetch_delay, state.fetch_responses.get(&url).cloned())
        };
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        match response {
            Some(response) => Ok(serde_json::to_value(response).expect("FetchResponse 总能序列化")),
            None => Err(HostError::Network {
                kind: "connect".into(),
            }),
        }
    }
}

impl HostServices for FakeHost {
    fn call<'a>(&'a self, caller: &'a CallerInfo, call: HostCall) -> HostFuture<'a, Value> {
        Box::pin(async move {
            *self.state().calls.entry(call.method()).or_insert(0) += 1;
            let plugin = &caller.plugin;
            match call {
                HostCall::Notify { level, text } => {
                    self.state().notifications.push(Notification {
                        plugin: plugin.clone(),
                        level,
                        text,
                    });
                    Ok(Value::Null)
                }
                HostCall::OpenUrl { url } => {
                    let mut state = self.state();
                    state.opened_urls.push(url.to_string());
                    Ok(Value::Bool(state.open_url_result))
                }
                HostCall::Fetch(request) => self.fetch(request.url.to_string()).await,
                HostCall::StorageGet { scope, key } => {
                    let (bucket, _) = Self::bucket(plugin, scope);
                    let value = self
                        .state()
                        .storage
                        .get(&bucket)
                        .and_then(|entries| entries.get(&key))
                        .cloned();
                    Ok(match value {
                        Some(value) => json!({"found": true, "value": value}),
                        None => json!({"found": false, "value": null}),
                    })
                }
                HostCall::StorageSet { scope, key, value } => {
                    self.storage_set(plugin, scope, key, value)
                }
                HostCall::StorageDelete { scope, key } => {
                    let (bucket, _) = Self::bucket(plugin, scope);
                    if let Some(entries) = self.state().storage.get_mut(&bucket) {
                        entries.remove(&key);
                    }
                    Ok(Value::Null)
                }
                HostCall::StorageKeys { scope } => {
                    let (bucket, _) = Self::bucket(plugin, scope);
                    let keys: Vec<String> = match self.state().storage.get(&bucket) {
                        Some(entries) => entries.keys().cloned().collect(),
                        None => Vec::new(),
                    };
                    Ok(json!(keys))
                }
                HostCall::InstancesList => {
                    let infos: Vec<&InstanceInfo> =
                        self.instances.iter().map(|detail| &detail.info).collect();
                    Ok(serde_json::to_value(infos).expect("实例概况总能序列化"))
                }
                HostCall::InstanceGet { id } => {
                    match self.instances.iter().find(|detail| detail.info.id == id) {
                        Some(detail) => {
                            Ok(serde_json::to_value(detail).expect("实例详情总能序列化"))
                        }
                        None => Ok(Value::Null),
                    }
                }
                // 设置由运行时直接回答；走到这里说明运行时把不该交出的调用交给了宿主。
                HostCall::SettingsGet { .. } | HostCall::SettingsAll => {
                    Err(HostError::Unavailable {
                        reason: "设置项应由运行时直接回答".into(),
                    })
                }
            }
        })
    }

    fn log(&self, plugin: &PluginId, level: LogLevel, line: &str) {
        self.state().logs.push(LogLine {
            plugin: plugin.clone(),
            level,
            line: line.to_owned(),
        });
    }
}
