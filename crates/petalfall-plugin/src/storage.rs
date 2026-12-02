//! 插件的键值存储：全局的 `<数据目录>/plugins/data/<id>/storage.json` 与每实例的
//! `<实例>/.petalfall/plugins/<id>.json`，格式都是 [`KvFile`]。
//!
//! 配额按 `values` 紧凑序列化后的字节数算（全局 [`limits::STORAGE_GLOBAL_BYTES`]、每实例
//! [`limits::STORAGE_INSTANCE_BYTES`]），超了的写入整次拒绝、文件不动；删除总是允许。落盘同样用紧凑 JSON，
//! 与配额口径一致，避免深层嵌套值因缩进把落盘体积放大数十倍。读不懂的文件（不是合法 JSON、`kv_version` 不认识）不覆盖、不当空表，
//! 读写都报 `unavailable`：插件的数据由插件自己负责，宿主不替它丢。

use std::path::Path;

use serde_json::{Map, Value, json};
use tokio::io::AsyncWriteExt as _;
use tokio::sync::Mutex;

use crate::host::HostError;
use crate::limits;
use crate::model::{KV_VERSION, KvFile};

/// 一个插件在一个范围里的存储文件、配额与必须已存在的锚点目录（实例存储指向实例根目录，绝不重建已删实例）。
pub(crate) struct KvTarget<'a> {
    pub path: &'a Path,
    pub quota: u64,
    pub anchor_dir: Option<&'a Path>,
}

/// 所有存储文件的读改写串在一把锁上：同一次调用里 JS 可以并发发出几次 `storage.set`，
/// 顶层调用落定后没等到的写入也还在后台跑；存储操作又小又少，一把锁足够。
#[derive(Default)]
pub(crate) struct KvStore {
    lock: Mutex<()>,
}

fn unavailable(reason: &str) -> HostError {
    HostError::Unavailable {
        reason: reason.to_owned(),
    }
}

async fn read(path: &Path) -> Result<KvFile, HostError> {
    let bytes = match tokio::fs::read(path).await {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(KvFile::empty()),
        Err(err) => {
            tracing::error!(path = %path.display(), error = %err, "读取插件存储失败");
            return Err(unavailable("存储暂时无法读取"));
        }
    };
    let file: KvFile = serde_json::from_slice(&bytes).map_err(|err| {
        tracing::error!(path = %path.display(), error = %err, "插件存储文件无法解析，保留原样");
        unavailable("存储文件已损坏")
    })?;
    if file.kv_version != KV_VERSION {
        tracing::error!(path = %path.display(), found = file.kv_version, "插件存储文件的格式版本不认识，保留原样");
        return Err(unavailable("存储文件的格式版本无法识别"));
    }
    Ok(file)
}

async fn ensure_anchor_exists(anchor: &Path) -> Result<(), HostError> {
    match tokio::fs::metadata(anchor).await {
        Ok(meta) if meta.is_dir() => Ok(()),
        Ok(_) => Err(HostError::NotFound),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Err(HostError::NotFound),
        Err(err) => {
            tracing::error!(path = %anchor.display(), error = %err, "检查实例目录失败");
            Err(unavailable("实例存储暂时无法访问"))
        }
    }
}

/// 在已确认存在的锚点目录（如实例根目录）之下逐级用 `create_dir` 建子目录并原子落盘：
/// 不调用 `create_dir_all`，锚点一旦消失即返回 `NotFound`，绝不把已删实例目录重建出来。
async fn write_anchored(path: &Path, anchor: &Path, bytes: &[u8]) -> Result<(), HostError> {
    ensure_anchor_exists(anchor).await?;
    let parent = path.parent().ok_or_else(|| unavailable("存储路径无效"))?;
    let rel_parent = parent.strip_prefix(anchor).map_err(|_| {
        tracing::error!(
            path = %path.display(),
            anchor = %anchor.display(),
            "实例存储路径不在实例目录下"
        );
        unavailable("实例存储暂时无法写入")
    })?;
    let mut cur = anchor.to_path_buf();
    for comp in rel_parent.components() {
        cur.push(comp);
        match tokio::fs::create_dir(&cur).await {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Err(HostError::NotFound);
            }
            Err(err) => {
                tracing::error!(path = %cur.display(), error = %err, "创建插件实例存储子目录失败");
                return Err(unavailable("存储暂时无法写入"));
            }
        }
    }
    let stem = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("storage");
    static NEXT_TMP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let seq = NEXT_TMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = parent.join(format!(".{stem}.{}.{seq:016x}.tmp", std::process::id()));
    let write_res: std::io::Result<()> = async {
        let mut file = tokio::fs::File::create(&tmp).await?;
        file.write_all(bytes).await?;
        file.flush().await?;
        file.sync_all().await?;
        Ok(())
    }
    .await;
    if let Err(err) = write_res {
        let _ = tokio::fs::remove_file(&tmp).await;
        if err.kind() == std::io::ErrorKind::NotFound {
            return Err(HostError::NotFound);
        }
        tracing::error!(path = %tmp.display(), error = %err, "写入插件存储临时文件失败");
        return Err(unavailable("存储暂时无法写入"));
    }
    if let Err(err) = tokio::fs::rename(&tmp, path).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        if err.kind() == std::io::ErrorKind::NotFound {
            return Err(HostError::NotFound);
        }
        tracing::error!(path = %path.display(), error = %err, "替换插件存储文件失败");
        return Err(unavailable("存储暂时无法写入"));
    }
    Ok(())
}

async fn write(target: &KvTarget<'_>, file: &KvFile) -> Result<(), HostError> {
    let bytes = serde_json::to_vec(file).expect("键值文件总能序列化");
    if let Some(anchor) = target.anchor_dir {
        return write_anchored(target.path, anchor, &bytes).await;
    }
    petalfall_base::fs::atomic_write(target.path, &bytes)
        .await
        .map_err(|err| {
            tracing::error!(path = %target.path.display(), error = %petalfall_base::error_with_causes(&err), "写入插件存储失败");
            unavailable("存储暂时无法写入")
        })
}

/// `values` 紧凑序列化后的字节数。
fn used_bytes(values: &Map<String, Value>) -> u64 {
    serde_json::to_vec(values).expect("JSON 值总能序列化").len() as u64
}

impl KvStore {
    /// `{found, value}`：键不在时 `found` 为假、`value` 为 null。
    pub async fn get(&self, target: KvTarget<'_>, key: &str) -> Result<Value, HostError> {
        let _guard = self.lock.lock().await;
        if let Some(anchor) = target.anchor_dir {
            ensure_anchor_exists(anchor).await?;
        }
        let file = read(target.path).await?;
        Ok(match file.values.get(key) {
            Some(value) => json!({"found": true, "value": value}),
            None => json!({"found": false, "value": null}),
        })
    }

    #[cfg(test)]
    pub async fn set(
        &self,
        target: KvTarget<'_>,
        key: String,
        value: Value,
    ) -> Result<(), HostError> {
        self.set_if(target, key, value, || async { Ok(()) }).await
    }

    /// 持存储锁后在落盘前执行 `can_write` 复核（如确认插件未卸载或实例仍存在），拒绝时绝不写盘。
    pub async fn set_if<F, Fut>(
        &self,
        target: KvTarget<'_>,
        key: String,
        value: Value,
        can_write: F,
    ) -> Result<(), HostError>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<(), HostError>>,
    {
        let _guard = self.lock.lock().await;
        can_write().await?;
        if let Some(anchor) = target.anchor_dir {
            ensure_anchor_exists(anchor).await?;
        }
        let mut file = read(target.path).await?;
        file.values.insert(key, value);
        let used = used_bytes(&file.values);
        if used > target.quota {
            tracing::info!(path = %target.path.display(), used, quota = target.quota, "插件存储超出配额，拒绝写入");
            return Err(HostError::QuotaExceeded);
        }
        write(&target, &file).await
    }

    /// 键不在时什么都不写。
    #[cfg(test)]
    pub async fn delete(&self, target: KvTarget<'_>, key: &str) -> Result<(), HostError> {
        self.delete_if(target, key, || async { Ok(()) }).await
    }

    pub async fn delete_if<F, Fut>(
        &self,
        target: KvTarget<'_>,
        key: &str,
        can_write: F,
    ) -> Result<(), HostError>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<(), HostError>>,
    {
        let _guard = self.lock.lock().await;
        can_write().await?;
        if let Some(anchor) = target.anchor_dir {
            ensure_anchor_exists(anchor).await?;
        }
        let mut file = read(target.path).await?;
        if file.values.remove(key).is_none() {
            return Ok(());
        }
        write(&target, &file).await
    }

    pub async fn keys(&self, target: KvTarget<'_>) -> Result<Vec<String>, HostError> {
        let _guard = self.lock.lock().await;
        if let Some(anchor) = target.anchor_dir {
            ensure_anchor_exists(anchor).await?;
        }
        Ok(read(target.path).await?.values.keys().cloned().collect())
    }
}

pub(crate) const GLOBAL_QUOTA: u64 = limits::STORAGE_GLOBAL_BYTES;
pub(crate) const INSTANCE_QUOTA: u64 = limits::STORAGE_INSTANCE_BYTES;

#[cfg(test)]
mod tests {
    use super::*;

    fn target(path: &Path, quota: u64) -> KvTarget<'_> {
        KvTarget {
            path,
            quota,
            anchor_dir: None,
        }
    }

    #[tokio::test]
    async fn values_round_trip_and_unknown_keys_survive() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data/org.example.a/storage.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            br#"{"kv_version": 1, "values": {"old": 1}, "written_by": "1.2.0"}"#,
        )
        .unwrap();
        let store = KvStore::default();

        store
            .set(target(&path, GLOBAL_QUOTA), "seen".into(), json!({"n": 2}))
            .await
            .unwrap();
        store
            .delete(target(&path, GLOBAL_QUOTA), "old")
            .await
            .unwrap();

        assert_eq!(
            store
                .get(target(&path, GLOBAL_QUOTA), "seen")
                .await
                .unwrap(),
            json!({"found": true, "value": {"n": 2}})
        );
        assert_eq!(
            store.get(target(&path, GLOBAL_QUOTA), "old").await.unwrap(),
            json!({"found": false, "value": null})
        );
        assert_eq!(
            store.keys(target(&path, GLOBAL_QUOTA)).await.unwrap(),
            ["seen"]
        );
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["written_by"], "1.2.0");
    }

    #[tokio::test]
    async fn writes_over_the_quota_are_refused_and_leave_the_file_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("storage.json");
        let store = KvStore::default();
        // {"a":"<n 个 x>"} 是 n + 8 字节。
        let fits = "x".repeat(92);
        store
            .set(target(&path, 100), "a".into(), json!(fits))
            .await
            .unwrap();
        let before = std::fs::read(&path).unwrap();

        let result = store.set(target(&path, 100), "b".into(), json!("")).await;

        assert_eq!(result, Err(HostError::QuotaExceeded));
        assert_eq!(std::fs::read(&path).unwrap(), before);
        // 删掉一些之后又放得下。
        store.delete(target(&path, 100), "a").await.unwrap();
        store
            .set(target(&path, 100), "b".into(), json!(""))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn broken_files_are_reported_and_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let broken = dir.path().join("broken.json");
        std::fs::write(&broken, b"{").unwrap();
        let future = dir.path().join("future.json");
        std::fs::write(&future, br#"{"kv_version": 2, "values": {}}"#).unwrap();
        let store = KvStore::default();

        for path in [&broken, &future] {
            let before = std::fs::read(path).unwrap();
            assert!(matches!(
                store
                    .set(target(path, GLOBAL_QUOTA), "k".into(), json!(1))
                    .await,
                Err(HostError::Unavailable { .. })
            ));
            assert!(matches!(
                store.keys(target(path, GLOBAL_QUOTA)).await,
                Err(HostError::Unavailable { .. })
            ));
            assert_eq!(std::fs::read(path).unwrap(), before);
        }
    }

    #[tokio::test]
    async fn deeply_nested_value_does_not_amplify_disk_size() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested.json");
        let store = KvStore::default();

        // 100 层嵌套数组、最内层 1000 个 0：紧凑 JSON 约 2.2 KiB，若按缩进落盘会被放大到 200 KiB 以上。
        let mut nested = Value::Array(vec![json!(0); 1000]);
        for _ in 0..100 {
            nested = Value::Array(vec![nested]);
        }
        let quota = 8 * 1024;
        store
            .set(target(&path, quota), "a".into(), nested.clone())
            .await
            .unwrap();

        let disk_len = std::fs::metadata(&path).unwrap().len();
        assert!(
            disk_len <= quota + 128,
            "深层嵌套值落盘不应远超紧凑配额：{disk_len} 字节"
        );
        assert_eq!(
            store.get(target(&path, quota), "a").await.unwrap(),
            json!({"found": true, "value": nested})
        );
    }

    #[tokio::test]
    async fn anchored_write_never_recreates_deleted_instance_directory() {
        let dir = tempfile::tempdir().unwrap();
        let instance_dir = dir.path().join("versions").join("A");
        std::fs::create_dir_all(&instance_dir).unwrap();
        let path = instance_dir.join(".petalfall/plugins/org.example.p.json");
        let store = KvStore::default();

        // 实例存在时可以正常建子目录并落盘。
        let anchored = KvTarget {
            path: &path,
            quota: INSTANCE_QUOTA,
            anchor_dir: Some(&instance_dir),
        };
        store
            .set(anchored, "k".into(), json!(1))
            .await
            .expect("实例存在时应能写入");
        assert!(path.is_file());

        // 实例被删除后，再写或读必须报 NotFound 且绝不能把实例目录重建出来。
        std::fs::remove_dir_all(&instance_dir).unwrap();
        assert!(!instance_dir.exists());

        let anchored_after = KvTarget {
            path: &path,
            quota: INSTANCE_QUOTA,
            anchor_dir: Some(&instance_dir),
        };
        assert_eq!(
            store.set(anchored_after, "k".into(), json!(2)).await,
            Err(HostError::NotFound)
        );
        assert!(
            !instance_dir.exists(),
            "写实例键值绝不能把已删除的实例目录重新建出来"
        );
        assert_eq!(
            store
                .get(
                    KvTarget {
                        path: &path,
                        quota: INSTANCE_QUOTA,
                        anchor_dir: Some(&instance_dir),
                    },
                    "k"
                )
                .await,
            Err(HostError::NotFound)
        );
    }
}
