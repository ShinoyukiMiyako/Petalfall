//! 第 1 级宿主函数的宿主一侧：运行时把过了参数校验、权限判定与限频的调用交到 [`PluginApi`]，
//! 这里接到存储、启动器（[`crate::launcher::LauncherServices`]）与联网出口（[`crate::system::PluginNet`]）上，
//! 另管插件日志 `logs/<id>.log`。
//!
//! 交还给插件的错误不带路径与启动器内部的原因（那些只进会话日志）：插件看得到的文字可能被它发到网上。
//!
//! `open_url`（插件代码主动打开网址）这一期不提供：它要宿主在插件调用的中途弹确认框等用户回答，
//! 前端没有这条路。插件给的链接一律经界面里带 `openUrl` 的按钮或说明块，由前端确认后再经外壳核对打开。

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

use petalfall_base::screen::{Screen, screen};
use serde::Serialize;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::host::{
    CallerInfo, HostCall, HostError, HostFuture, HostServices, LogLevel, StorageScope,
};
use crate::manifest::PluginId;
use crate::model::{PluginError, PluginEvent};
use crate::paths::PluginPaths;
use crate::permission::{Grants, HostPattern};
use crate::storage::{GLOBAL_QUOTA, INSTANCE_QUOTA, KvStore, KvTarget};
use crate::system::{NetCaller, PluginSystem};

/// 插件日志的封顶：当前文件写到这么大就改名为 `<id>.log.1`（替换上一份）再写新的。
pub const LOG_MAX_BYTES: u64 = 1 << 20;
/// `plugin_log` 最多给出的尾部字节数。
pub const LOG_TAIL_BYTES: usize = 256 << 10;

/// 插件日志的轮换与追加在一把进程级的锁里做：几个插件、几条线程（沙箱的 console 输出在阻塞线程池里）
/// 同时写时，改名与追加不能交错。
static LOG_LOCK: Mutex<()> = Mutex::new(());

fn rotated(path: &Path) -> PathBuf {
    let mut name = path.file_name().expect("日志路径带文件名").to_owned();
    name.push(".1");
    path.with_file_name(name)
}

fn level_text(level: LogLevel) -> &'static str {
    match level {
        LogLevel::Debug => "DEBUG",
        LogLevel::Info => "INFO",
        LogLevel::Warn => "WARN",
        LogLevel::Error => "ERROR",
    }
}

/// 往插件日志追加一行（带本地时间与级别）。同步写盘：每行很短，沙箱的 console 输出本来就在阻塞线程池里。
/// 联网出口等别的模块要往插件日志里记事也走这一个函数。
pub fn append_plugin_log(
    paths: &PluginPaths,
    id: &PluginId,
    level: LogLevel,
    line: &str,
) -> std::io::Result<()> {
    let path = paths.log(id);
    let entry = format!(
        "{} {:<5} {line}\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f"),
        level_text(level)
    );
    let _guard = LOG_LOCK.lock().expect("插件日志的锁不会在持锁时崩溃");
    std::fs::create_dir_all(path.parent().expect("日志路径带父目录"))?;
    let size = match std::fs::metadata(&path) {
        Ok(meta) => meta.len(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => 0,
        Err(err) => return Err(err),
    };
    if size > 0 && size + entry.len() as u64 > LOG_MAX_BYTES {
        std::fs::rename(&path, rotated(&path))?;
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?
        .write_all(entry.as_bytes())
}

/// 插件日志的尾部：上一份与当前这份接起来的最后 [`LOG_TAIL_BYTES`] 字节。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PluginLog {
    pub text: String,
    /// 前面还有更早的内容没给。
    pub truncated: bool,
}

async fn read_if_exists(path: &Path) -> Result<Vec<u8>, PluginError> {
    match tokio::fs::read(path).await {
        Ok(bytes) => Ok(bytes),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(source) => Err(PluginError::Io {
            path: path.to_owned(),
            source,
        }),
    }
}

pub async fn read_plugin_log(paths: &PluginPaths, id: &PluginId) -> Result<PluginLog, PluginError> {
    let path = paths.log(id);
    let mut bytes = read_if_exists(&rotated(&path)).await?;
    bytes.extend(read_if_exists(&path).await?);
    let truncated = bytes.len() > LOG_TAIL_BYTES;
    let mut start = bytes.len().saturating_sub(LOG_TAIL_BYTES);
    // 截在多字节字符中间时往后挪到下一个字符的开头。
    while start < bytes.len() && (bytes[start] & 0b1100_0000) == 0b1000_0000 {
        start += 1;
    }
    Ok(PluginLog {
        text: String::from_utf8_lossy(&bytes[start..]).into_owned(),
        truncated,
    })
}

/// 激活时登记的插件信息：通知标题用的名称与交给联网出口复核的 network 授权。
#[derive(Debug, Clone)]
struct Profile {
    name: String,
    network: Vec<HostPattern>,
}

/// 运行时的 [`HostServices`]：所有插件共用一个，按调用方的插件 id 取各自的信息。
pub struct PluginApi {
    system: PluginSystem,
    profiles: RwLock<HashMap<PluginId, Profile>>,
    store: KvStore,
}

fn unavailable(reason: &str) -> HostError {
    HostError::Unavailable {
        reason: reason.to_owned(),
    }
}

fn to_json<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("交给插件的数据总能序列化")
}

/// 记进插件日志的网址只留协议、主机与路径：查询串里可能有插件自己的令牌。
fn loggable(url: &url::Url) -> String {
    format!(
        "{}://{}{}",
        url.scheme(),
        url.host_str().unwrap_or_default(),
        url.path()
    )
}

impl PluginApi {
    pub(crate) fn new(system: PluginSystem) -> Self {
        Self {
            system,
            profiles: RwLock::new(HashMap::new()),
            store: KvStore::default(),
        }
    }

    /// 激活前登记（或在重新激活时换掉）插件的名称与授权。
    pub(crate) fn register(&self, id: &PluginId, name: &str, grants: &Grants) {
        self.profiles
            .write()
            .expect("插件信息表的锁不会在持锁时崩溃")
            .insert(
                id.clone(),
                Profile {
                    name: name.to_owned(),
                    network: grants.network.clone(),
                },
            );
    }

    fn profile(&self, id: &PluginId) -> Result<Profile, HostError> {
        self.profiles
            .read()
            .expect("插件信息表的锁不会在持锁时崩溃")
            .get(id)
            .cloned()
            .ok_or_else(|| {
                tracing::error!(plugin = id.as_str(), "插件发出宿主调用时没有登记信息");
                unavailable("宿主暂时无法完成调用")
            })
    }

    /// 写插件日志；写不进去只能记进会话日志，插件那边无从处理。
    pub(crate) fn log_line(&self, id: &PluginId, level: LogLevel, line: &str) {
        if let Err(err) = append_plugin_log(self.system.paths(), id, level, line) {
            tracing::warn!(plugin = id.as_str(), error = %err, "写插件日志失败");
        }
    }

    async fn store_target(
        &self,
        caller: &CallerInfo,
        scope: &StorageScope,
    ) -> Result<(PathBuf, u64), HostError> {
        match scope {
            StorageScope::Global => Ok((self.system.paths().storage(&caller.plugin), GLOBAL_QUOTA)),
            StorageScope::Instance(instance) => {
                match self.system.host().instance_store_dir(instance).await {
                    Ok(Some(dir)) => Ok((
                        PluginPaths::instance_store_file(&dir, &caller.plugin),
                        INSTANCE_QUOTA,
                    )),
                    Ok(None) => Err(HostError::NotFound),
                    Err(err) => {
                        tracing::error!(plugin = caller.plugin.as_str(), instance, error = %err, "取插件的实例存储位置失败");
                        Err(unavailable("实例存储暂时无法访问"))
                    }
                }
            }
        }
    }

    async fn notify(
        &self,
        caller: &CallerInfo,
        tone: crate::host::NotifyLevel,
        text: String,
    ) -> Result<Value, HostError> {
        let profile = self.profile(&caller.plugin)?;
        let screened = screen(&text);
        // 疑似设备码钓鱼的原文不交给前端，前端按 screened 换成警告。
        let text = if screened == Some(Screen::DeviceCode) {
            String::new()
        } else {
            text
        };
        self.system.host().emit(PluginEvent::Notify {
            plugin_id: caller.plugin.as_str().to_owned(),
            plugin_name: profile.name,
            tone,
            text,
            screened,
        });
        Ok(Value::Null)
    }

    async fn fetch(
        &self,
        caller: &CallerInfo,
        request: crate::host::FetchRequest,
    ) -> Result<Value, HostError> {
        let profile = self.profile(&caller.plugin)?;
        let cancel = CancellationToken::new();
        // 这次宿主调用随插件调用被丢弃（取消、超时、实例作废）时，联网出口经它得知、尽快收手。
        let _cancel_on_drop = cancel.clone().drop_guard();
        let net_caller = NetCaller {
            plugin_id: caller.plugin.clone(),
            hosts: profile.network,
            cancel,
        };
        let target = loggable(&request.url);
        let net = self.system.net();
        match net.fetch(&net_caller, request).await {
            Ok(response) => Ok(to_json(&response)),
            Err(err) => {
                self.log_line(
                    &caller.plugin,
                    LogLevel::Warn,
                    &format!("联网 {target} 失败：{err}"),
                );
                Err(err)
            }
        }
    }

    async fn dispatch(&self, caller: &CallerInfo, call: HostCall) -> Result<Value, HostError> {
        let host = self.system.host();
        match call {
            HostCall::Notify { level, text } => self.notify(caller, level, text).await,
            HostCall::Fetch(request) => self.fetch(caller, request).await,
            HostCall::OpenUrl { url } => {
                self.log_line(
                    &caller.plugin,
                    LogLevel::Warn,
                    &format!(
                        "插件代码不能主动打开网址（{}），请改用界面里带 openUrl 的按钮",
                        loggable(&url)
                    ),
                );
                Err(unavailable(
                    "插件代码不能主动打开网址，请改用界面里带 openUrl 的按钮",
                ))
            }
            HostCall::StorageGet { scope, key } => {
                let (path, quota) = self.store_target(caller, &scope).await?;
                self.store.get(KvTarget { path: &path, quota }, &key).await
            }
            HostCall::StorageSet { scope, key, value } => {
                let (path, quota) = self.store_target(caller, &scope).await?;
                self.store
                    .set(KvTarget { path: &path, quota }, key, value)
                    .await
                    .map(|()| Value::Null)
            }
            HostCall::StorageDelete { scope, key } => {
                let (path, quota) = self.store_target(caller, &scope).await?;
                self.store
                    .delete(KvTarget { path: &path, quota }, &key)
                    .await
                    .map(|()| Value::Null)
            }
            HostCall::StorageKeys { scope } => {
                let (path, quota) = self.store_target(caller, &scope).await?;
                self.store
                    .keys(KvTarget { path: &path, quota })
                    .await
                    .map(|keys| to_json(&keys))
            }
            HostCall::InstancesList => match host.list_instances().await {
                Ok(instances) => Ok(to_json(&instances)),
                Err(err) => {
                    tracing::error!(plugin = caller.plugin.as_str(), error = %err, "给插件列实例失败");
                    Err(unavailable("实例信息暂时无法读取"))
                }
            },
            HostCall::InstanceGet { id } => match host.instance_detail(&id).await {
                Ok(Some(detail)) => Ok(to_json(&detail)),
                Ok(None) => Ok(Value::Null),
                Err(err) => {
                    tracing::error!(plugin = caller.plugin.as_str(), instance = id, error = %err, "给插件读实例详情失败");
                    Err(unavailable("实例信息暂时无法读取"))
                }
            },
            // 运行时用激活时的设置值直接回答，走到这里是运行时把不该交出的调用交了出来。
            HostCall::SettingsGet { .. } | HostCall::SettingsAll => {
                tracing::error!(plugin = caller.plugin.as_str(), "设置项的读取被交给了宿主");
                Err(unavailable("宿主暂时无法完成调用"))
            }
        }
    }
}

impl HostServices for PluginApi {
    fn call<'a>(&'a self, caller: &'a CallerInfo, call: HostCall) -> HostFuture<'a, Value> {
        Box::pin(self.dispatch(caller, call))
    }

    fn log(&self, plugin: &PluginId, level: LogLevel, line: &str) {
        self.log_line(plugin, level, line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id() -> PluginId {
        PluginId::parse("org.example.logger").unwrap()
    }

    #[test]
    fn log_rotates_once_it_would_pass_one_mebibyte() {
        let dir = tempfile::tempdir().unwrap();
        let paths = PluginPaths::new(dir.path());
        let path = paths.log(&id());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, vec![b'a'; LOG_MAX_BYTES as usize - 10]).unwrap();

        append_plugin_log(&paths, &id(), LogLevel::Info, "第一行").unwrap();

        assert_eq!(
            std::fs::metadata(rotated(&path)).unwrap().len(),
            LOG_MAX_BYTES - 10
        );
        let current = std::fs::read_to_string(&path).unwrap();
        assert!(current.ends_with(" INFO  第一行\n"), "{current}");
        assert_eq!(current.lines().count(), 1);
    }

    #[tokio::test]
    async fn log_tail_spans_both_files_and_starts_on_a_character() {
        let dir = tempfile::tempdir().unwrap();
        let paths = PluginPaths::new(dir.path());
        let path = paths.log(&id());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // 「字」是 3 个字节；尾部 256 KiB 的起点落在某个字的中间。
        let older = "字".repeat(LOG_TAIL_BYTES / 3);
        std::fs::write(rotated(&path), &older).unwrap();
        std::fs::write(&path, "新的一行\n").unwrap();

        let log = read_plugin_log(&paths, &id()).await.unwrap();

        assert!(log.truncated);
        assert!(log.text.ends_with("字新的一行\n"));
        assert!(log.text.starts_with('字'));
        assert!(log.text.len() <= LOG_TAIL_BYTES);

        let missing = read_plugin_log(&paths, &PluginId::parse("org.example.none").unwrap())
            .await
            .unwrap();
        assert_eq!(
            missing,
            PluginLog {
                text: String::new(),
                truncated: false
            }
        );
    }
}
