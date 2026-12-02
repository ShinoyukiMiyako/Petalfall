//! 第 1 级宿主函数的宿主一侧：运行时把过了参数校验、权限判定与限频的调用交到 [`PluginApi`]，
//! 这里接到存储、启动器（[`crate::launcher::LauncherServices`]）与联网出口（[`crate::system::PluginNet`]）上，
//! 另管插件日志 `logs/<id>.log`。
//!
//! 交还给插件的错误不带路径与启动器内部的原因（那些只进会话日志）：插件看得到的文字可能被它发到网上。
//!
//! `open_url`（插件代码主动打开网址）这一期不提供：它要宿主在插件调用的中途弹确认框等用户回答，
//! 前端没有这条路。插件给的链接一律经界面里带 `openUrl` 的按钮或说明块，由前端确认后再经外壳核对打开。

use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

use petalfall_base::screen::{Screen, screen};
use serde::Serialize;
use serde_json::Value;
use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};
use tokio_util::sync::CancellationToken;

use crate::host::{
    CallerInfo, HostCall, HostError, HostFuture, HostServices, LogLevel, StorageScope,
};
use crate::launcher::InstanceStoreLease;
use crate::manifest::PluginId;
use crate::model::{PluginError, PluginEvent};
use crate::paths::PluginPaths;
use crate::permission::{Grants, HostPattern};
use crate::storage::{GLOBAL_QUOTA, INSTANCE_QUOTA, KvStore, KvTarget};
use crate::system::{NetCaller, PluginSystem};

/// 插件日志的总封顶（`.log` 与 `.log.1` 合计不超过此值）。
pub const LOG_MAX_BYTES: u64 = 1 << 20;
/// 单份日志文件的轮换上限：两份合计不超过 [`LOG_MAX_BYTES`]。
const LOG_FILE_MAX_BYTES: u64 = LOG_MAX_BYTES / 2;
/// 单条插件日志正文的最大字节数，超出按 UTF-8 字符边界截断。
pub const LOG_LINE_MAX_BYTES: usize = 4 << 10;
/// `plugin_log` 最多给出的尾部字节数。
pub const LOG_TAIL_BYTES: usize = 256 << 10;
const TRUNCATED_SUFFIX: &str = "…（已截断）";

/// 将文本按字节上限截断在 UTF-8 字符边界上，超出或 `force_suffix` 为真时附上截断标记，结果字节数不超过 `max_bytes`。
pub(crate) fn truncate_utf8_marked(
    text: &str,
    max_bytes: usize,
    force_suffix: bool,
) -> Cow<'_, str> {
    if text.len() <= max_bytes && !force_suffix {
        return Cow::Borrowed(text);
    }
    if max_bytes <= TRUNCATED_SUFFIX.len() {
        let end = text.floor_char_boundary(max_bytes);
        return Cow::Owned(text[..end].to_owned());
    }
    let keep = text.floor_char_boundary(max_bytes - TRUNCATED_SUFFIX.len());
    let mut out = String::with_capacity(keep + TRUNCATED_SUFFIX.len());
    out.push_str(&text[..keep]);
    out.push_str(TRUNCATED_SUFFIX);
    Cow::Owned(out)
}

/// 将文本按字节上限截断在 UTF-8 字符边界上，超出时附上截断标记，结果字节数不超过 `max_bytes`。
pub(crate) fn truncate_utf8(text: &str, max_bytes: usize) -> Cow<'_, str> {
    truncate_utf8_marked(text, max_bytes, false)
}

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
    let line = truncate_utf8(line, LOG_LINE_MAX_BYTES);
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
    if size > 0 && size + entry.len() as u64 > LOG_FILE_MAX_BYTES {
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

async fn read_tail_if_exists(
    path: &Path,
    max_bytes: usize,
) -> Result<(Vec<u8>, bool), PluginError> {
    let io = |source| PluginError::Io {
        path: path.to_owned(),
        source,
    };
    let mut file = match tokio::fs::File::open(path).await {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok((Vec::new(), false)),
        Err(err) => return Err(io(err)),
    };
    let len = file.metadata().await.map_err(io)?.len();
    let max_u64 = max_bytes as u64;
    let truncated = len > max_u64;
    if truncated {
        file.seek(SeekFrom::Start(len - max_u64))
            .await
            .map_err(io)?;
    }
    let to_read = usize::try_from(len.min(max_u64)).expect("尾部字节数放得进 usize");
    let mut buf = Vec::with_capacity(to_read);
    file.read_to_end(&mut buf).await.map_err(io)?;
    Ok((buf, truncated))
}

async fn file_non_empty(path: &Path) -> Result<bool, PluginError> {
    match tokio::fs::metadata(path).await {
        Ok(meta) => Ok(meta.len() > 0),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(PluginError::Io {
            path: path.to_owned(),
            source,
        }),
    }
}

pub async fn read_plugin_log(paths: &PluginPaths, id: &PluginId) -> Result<PluginLog, PluginError> {
    let path = paths.log(id);
    let old_path = rotated(&path);
    let (current, cur_truncated) = read_tail_if_exists(&path, LOG_TAIL_BYTES).await?;
    let (bytes, truncated) = if cur_truncated || current.len() >= LOG_TAIL_BYTES {
        let truncated = cur_truncated || file_non_empty(&old_path).await?;
        (current, truncated)
    } else {
        let need = LOG_TAIL_BYTES - current.len();
        let (mut older, older_truncated) = read_tail_if_exists(&old_path, need).await?;
        older.extend_from_slice(&current);
        (older, older_truncated)
    };
    let mut start = 0;
    // 截在多字节字符中间时往后挪到下一个字符的开头。
    while start < bytes.len() && (bytes[start] & 0b1100_0000) == 0b1000_0000 {
        start += 1;
    }
    Ok(PluginLog {
        text: String::from_utf8_lossy(&bytes[start..]).into_owned(),
        truncated,
    })
}

/// 激活时登记的插件信息：通知标题用的名称。
#[derive(Debug, Clone)]
struct Profile {
    name: String,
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

    /// 激活前登记（或在重新激活时换掉）插件的名称。
    pub(crate) fn register(&self, id: &PluginId, name: &str) {
        self.profiles
            .write()
            .expect("插件信息表的锁不会在持锁时崩溃")
            .insert(
                id.clone(),
                Profile {
                    name: name.to_owned(),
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
    ) -> Result<(PathBuf, u64, Option<InstanceStoreLease>), HostError> {
        match scope {
            StorageScope::Global => Ok((
                self.system.paths().storage(&caller.plugin),
                GLOBAL_QUOTA,
                None,
            )),
            StorageScope::Instance(instance) => {
                match self.system.host().lock_instance_store(instance).await {
                    Ok(Some(lease)) => Ok((
                        PluginPaths::instance_store_file(lease.dir(), &caller.plugin),
                        INSTANCE_QUOTA,
                        Some(lease),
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

    async fn ensure_plugin_active(
        &self,
        id: &PluginId,
    ) -> Result<crate::registry::RegistryEntry, HostError> {
        if self.system.ensure_running().await.is_err() {
            return Err(unavailable("插件系统已停用"));
        }
        let Ok(entry) = self.system.entry(id.as_str()).await else {
            return Err(unavailable("插件已卸载"));
        };
        let known_source = matches!(
            entry.source.as_str(),
            crate::registry::source::INDEX
                | crate::registry::source::PACKAGE
                | crate::registry::source::FOLDER
        );
        if !entry.enabled || entry.disabled_reason.is_some() || !known_source {
            return Err(unavailable("插件已停用"));
        }
        Ok(entry)
    }

    /// 执行宿主调用前按此刻的运行态、登记项与实时授权复核，防止后台或排队调用沿用过时的权限或状态。
    async fn ensure_live_access(
        &self,
        caller: &CallerInfo,
        call: &HostCall,
    ) -> Result<Grants, HostError> {
        let entry = self.ensure_plugin_active(&caller.plugin).await?;
        let grants = crate::registry::grants_from_records(&entry.granted);
        grants.check(caller, call)?;
        Ok(grants)
    }

    async fn fetch(
        &self,
        caller: &CallerInfo,
        request: crate::host::FetchRequest,
        network_hosts: Vec<HostPattern>,
    ) -> Result<Value, HostError> {
        let _profile = self.profile(&caller.plugin)?;
        let cancel = CancellationToken::new();
        // 这次宿主调用随插件调用被丢弃（取消、超时、实例作废）时，联网出口经它得知、尽快收手。
        let _cancel_on_drop = cancel.clone().drop_guard();
        let net_caller = NetCaller {
            plugin_id: caller.plugin.clone(),
            hosts: network_hosts,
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
        let grants = self.ensure_live_access(caller, &call).await?;
        let host = self.system.host();
        match call {
            HostCall::Notify { level, text } => self.notify(caller, level, text).await,
            HostCall::Fetch(request) => self.fetch(caller, request, grants.network).await,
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
                let (path, quota, lease) = self.store_target(caller, &scope).await?;
                let anchor_dir = lease.as_ref().and_then(InstanceStoreLease::instance_root);
                self.store
                    .get(
                        KvTarget {
                            path: &path,
                            quota,
                            anchor_dir,
                        },
                        &key,
                    )
                    .await
            }
            HostCall::StorageSet { scope, key, value } => {
                let (path, quota, lease) = self.store_target(caller, &scope).await?;
                let anchor_dir = lease.as_ref().and_then(InstanceStoreLease::instance_root);
                self.store
                    .set_if(
                        KvTarget {
                            path: &path,
                            quota,
                            anchor_dir,
                        },
                        key,
                        value,
                        || async { self.ensure_plugin_active(&caller.plugin).await.map(drop) },
                    )
                    .await
                    .map(|()| Value::Null)
            }
            HostCall::StorageDelete { scope, key } => {
                let (path, quota, lease) = self.store_target(caller, &scope).await?;
                let anchor_dir = lease.as_ref().and_then(InstanceStoreLease::instance_root);
                self.store
                    .delete_if(
                        KvTarget {
                            path: &path,
                            quota,
                            anchor_dir,
                        },
                        &key,
                        || async { self.ensure_plugin_active(&caller.plugin).await.map(drop) },
                    )
                    .await
                    .map(|()| Value::Null)
            }
            HostCall::StorageKeys { scope } => {
                let (path, quota, lease) = self.store_target(caller, &scope).await?;
                let anchor_dir = lease.as_ref().and_then(InstanceStoreLease::instance_root);
                self.store
                    .keys(KvTarget {
                        path: &path,
                        quota,
                        anchor_dir,
                    })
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

    #[tokio::test]
    async fn oversized_log_lines_are_truncated_and_total_stays_within_one_mebibyte() {
        let dir = tempfile::tempdir().unwrap();
        let paths = PluginPaths::new(dir.path());
        let id = id();
        let huge = "字".repeat(64 * 1024);

        for _ in 0..300 {
            append_plugin_log(&paths, &id, LogLevel::Info, &huge).unwrap();
        }

        let path = paths.log(&id);
        let cur_len = std::fs::metadata(&path).unwrap().len();
        let old_len = std::fs::metadata(rotated(&path)).unwrap().len();
        assert!(
            cur_len <= LOG_FILE_MAX_BYTES && old_len <= LOG_FILE_MAX_BYTES,
            "单份日志超限：cur={cur_len}, old={old_len}"
        );
        assert!(
            cur_len + old_len <= LOG_MAX_BYTES,
            "两份日志合计超 1 MiB：cur={cur_len}, old={old_len}"
        );
        let log = read_plugin_log(&paths, &id).await.unwrap();
        assert!(log.truncated);
        assert!(log.text.len() <= LOG_TAIL_BYTES);
        assert!(log.text.contains("…（已截断）"));
        for line in log.text.lines() {
            assert!(
                line.len() <= LOG_LINE_MAX_BYTES + 64,
                "单行日志未截断：{} 字节",
                line.len()
            );
        }
    }
}
