//! 实例的「未完成」标记。
//!
//! 新建实例、修复实例与整合包导入都是长任务，中途可能失败、被取消，或者启动器被直接关掉。开始时在
//! `versions/<id>/.petalfall/incomplete.json` 写一份标记，成功后删除；没删掉就说明文件不完整。
//! 标记里记下是哪一类操作、结局如何，界面据此给出「安装没有完成：原因」「补全被取消」这类说明，
//! 修复时也据此决定是重新安装、只补文件，还是根本补不回来。三类操作共用这一种格式：同一个路径上
//! 只要有两套写法，读的一方就会把另一方的标记当成损坏。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::PETALFALL_META_DIR;
use crate::error::{Error, Result};

pub(crate) const MARKER_FILE: &str = "incomplete.json";
pub(crate) const INSTALL_RECORD_FILE: &str = "install-record.json";

/// 新建实例时要装的东西，修复一个没装完的实例时照此重新安装。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallSpec {
    /// 原版版本号。
    pub mc_version: String,
    /// 加载器（`fabric` / `quilt` / `forge` / `neoforge`），原版为 `None`。
    pub loader: Option<String>,
    /// 加载器版本；`None` 时安装器自选推荐版（仅 Fabric / Quilt 支持）。
    pub loader_version: Option<String>,
    /// 装好后是否沿用默认设置。记在标记里，失败后重试重装时照样再套一次；旧标记没有这一项，读出 false。
    #[serde(default)]
    pub use_template: bool,
    /// 一起安装的 OptiFine 版本号（如 `HD_U_I6`）：没有加载器时单独安装，加载器是 Forge 或 NeoForge 时放进 mods。旧文件
    /// 没有这一项，读出 `None`；没装 OptiFine 时不写出，文件与之前的版本一样。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optifine: Option<String>,
}

/// 未完成的是哪一类操作。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IncompleteKind {
    /// 新建实例的安装。
    Install { spec: InstallSpec },
    /// 对已有实例补全文件。
    Repair,
    /// 整合包导入为新实例。`task_id` 是导入任务的 id，写标记与半成品删不掉时落结局都记下它，标明这份标记出自
    /// 哪次导入。清理半成品不按它找：按实例名与这次导入建出目录的记号删（core 的 `discard_modpack_import`），
    /// 标记可能还没写下或读不出来。
    Modpack { task_id: String },
}

/// 操作的结局。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IncompleteOutcome {
    /// 开始后还没有记下结局：正在进行，或者启动器在进行中被关掉了。
    Pending,
    /// 失败。
    Failed,
    /// 被取消。
    Cancelled,
}

/// 失败时记下的错误（码与原文，与命令返回给前端的一致）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkerError {
    pub code: String,
    pub message: String,
}

/// 标记文件的内容。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncompleteMarker {
    #[serde(flatten)]
    pub kind: IncompleteKind,
    pub outcome: IncompleteOutcome,
    /// 操作开始的时刻（Unix 毫秒）。
    pub started_at: u64,
    pub error: Option<MarkerError>,
}

impl IncompleteMarker {
    /// 一次刚开始的操作。
    pub fn pending(kind: IncompleteKind, started_at: u64) -> Self {
        Self {
            kind,
            outcome: IncompleteOutcome::Pending,
            started_at,
            error: None,
        }
    }
}

/// 标记文件的读写句柄。
#[derive(Debug, Clone)]
pub struct MarkerStore {
    path: PathBuf,
}

impl MarkerStore {
    /// `version_dir/.petalfall/incomplete.json`。
    pub fn for_version_dir(version_dir: &Path) -> Self {
        Self {
            path: version_dir.join(PETALFALL_META_DIR).join(MARKER_FILE),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 读取标记；没有标记返回 `None`，标记损坏冒泡（损坏的标记同样说明实例不完整，不能当作没有）。
    pub async fn load(&self) -> Result<Option<IncompleteMarker>> {
        match tokio::fs::read(&self.path).await {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|source| Error::Json {
                    context: "未完成标记",
                    path: self.path.clone(),
                    source,
                }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(source) => Err(Error::Io {
                path: self.path.clone(),
                source,
            }),
        }
    }

    /// 原子写入标记。
    pub async fn save(&self, marker: &IncompleteMarker) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(marker).map_err(|source| Error::Json {
            context: "未完成标记",
            path: self.path.clone(),
            source,
        })?;
        petalfall_base::fs::atomic_write(&self.path, &bytes).await?;
        Ok(())
    }

    /// 删除标记；本来就没有也算成功。
    pub async fn clear(&self) -> Result<()> {
        match tokio::fs::remove_file(&self.path).await {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(Error::Io {
                path: self.path.clone(),
                source,
            }),
        }
    }
}

/// 实例装好时留下的记录：装的是什么。
///
/// 未完成标记在安装成功后就删了，之后版本 JSON 被手工删掉或写坏，修复时只有这份记录说得出该重装什么。
#[derive(Debug, Clone)]
pub struct InstallRecordStore {
    path: PathBuf,
}

impl InstallRecordStore {
    /// `version_dir/.petalfall/install-record.json`。
    pub fn for_version_dir(version_dir: &Path) -> Self {
        Self {
            path: version_dir
                .join(PETALFALL_META_DIR)
                .join(INSTALL_RECORD_FILE),
        }
    }

    /// 安装记录文件的路径（升级前要把它存进快照）。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 读取记录；这份记录出现之前装的实例没有，返回 `None`。
    pub async fn load(&self) -> Result<Option<InstallSpec>> {
        match tokio::fs::read(&self.path).await {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|source| Error::Json {
                    context: "安装记录",
                    path: self.path.clone(),
                    source,
                }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(source) => Err(Error::Io {
                path: self.path.clone(),
                source,
            }),
        }
    }

    /// 原子写入记录。
    pub async fn save(&self, spec: &InstallSpec) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(spec).map_err(|source| Error::Json {
            context: "安装记录",
            path: self.path.clone(),
            source,
        })?;
        petalfall_base::fs::atomic_write(&self.path, &bytes).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn install_record_round_trips_and_is_absent_on_older_instances() {
        let tmp = tempfile::tempdir().unwrap();
        let store = InstallRecordStore::for_version_dir(tmp.path());
        assert_eq!(store.load().await.unwrap(), None);
        let spec = InstallSpec {
            mc_version: "1.20.1".into(),
            loader: Some("fabric".into()),
            loader_version: Some("0.20.1".into()),
            use_template: false,
            optifine: None,
        };
        store.save(&spec).await.unwrap();
        assert_eq!(store.load().await.unwrap(), Some(spec));
    }

    fn install_marker() -> IncompleteMarker {
        IncompleteMarker::pending(
            IncompleteKind::Install {
                spec: InstallSpec {
                    mc_version: "1.21.1".into(),
                    loader: Some("fabric".into()),
                    loader_version: Some("0.16.10".into()),
                    use_template: true,
                    optifine: None,
                },
            },
            1_700_000_000_000,
        )
    }

    #[tokio::test]
    async fn save_load_clear_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let store = MarkerStore::for_version_dir(tmp.path());
        assert_eq!(store.load().await.unwrap(), None);

        let mut marker = install_marker();
        store.save(&marker).await.unwrap();
        assert_eq!(store.load().await.unwrap(), Some(marker.clone()));

        marker.outcome = IncompleteOutcome::Failed;
        marker.error = Some(MarkerError {
            code: "download_failed".into(),
            message: "补全本体与库 阶段有 1/3 个文件下载失败".into(),
        });
        store.save(&marker).await.unwrap();
        assert_eq!(store.load().await.unwrap(), Some(marker));

        store.clear().await.unwrap();
        assert_eq!(store.load().await.unwrap(), None);
        // 再清一次也不报错。
        store.clear().await.unwrap();
    }

    #[test]
    fn serialized_shape_is_flat_with_kind_tag() {
        let value = serde_json::to_value(install_marker()).unwrap();
        assert_eq!(value["kind"], "install");
        assert_eq!(value["spec"]["mc_version"], "1.21.1");
        assert_eq!(value["outcome"], "pending");
        assert_eq!(value["error"], serde_json::Value::Null);

        let repair = IncompleteMarker::pending(IncompleteKind::Repair, 1);
        let value = serde_json::to_value(repair).unwrap();
        assert_eq!(value["kind"], "repair");
        assert!(value.get("spec").is_none());

        let modpack = IncompleteMarker::pending(
            IncompleteKind::Modpack {
                task_id: "mp#7".into(),
            },
            2,
        );
        let value = serde_json::to_value(modpack).unwrap();
        assert_eq!(value["kind"], "modpack");
        assert_eq!(value["task_id"], "mp#7");
        assert_eq!(value["outcome"], "pending");
        assert_eq!(value["started_at"], 2);
    }

    /// 三类标记落在同一个文件上，任何一类写下的都必须能被同一个读取方读回原样。
    #[tokio::test]
    async fn every_kind_round_trips_through_the_same_store() {
        let tmp = tempfile::tempdir().unwrap();
        let store = MarkerStore::for_version_dir(tmp.path());
        for kind in [
            install_marker().kind,
            IncompleteKind::Repair,
            IncompleteKind::Modpack {
                task_id: "mp#1".into(),
            },
        ] {
            let marker = IncompleteMarker::pending(kind, 1_700_000_000_001);
            store.save(&marker).await.unwrap();
            assert_eq!(store.load().await.unwrap(), Some(marker));
        }
    }

    /// 加上 use_template 之前写下的标记照样读得出，按不套模板处理；写过 true 的原样读回。
    #[tokio::test]
    async fn use_template_defaults_off_for_old_markers_and_roundtrips() {
        let tmp = tempfile::tempdir().unwrap();
        let store = MarkerStore::for_version_dir(tmp.path());
        tokio::fs::create_dir_all(store.path().parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(
            store.path(),
            br#"{"kind":"install","spec":{"mc_version":"1.20.1","loader":"forge","loader_version":"47.4.20"},
                "outcome":"failed","started_at":5,"error":{"code":"install_failed","message":"x"}}"#,
        )
        .await
        .unwrap();
        let old = store.load().await.unwrap().unwrap();
        let IncompleteKind::Install { spec } = &old.kind else {
            panic!("应读成新建实例的标记：{old:?}");
        };
        assert!(!spec.use_template);
        assert_eq!(spec.loader_version.as_deref(), Some("47.4.20"));
        assert_eq!(old.outcome, IncompleteOutcome::Failed);

        let marker = install_marker();
        store.save(&marker).await.unwrap();
        let raw: serde_json::Value =
            serde_json::from_slice(&tokio::fs::read(store.path()).await.unwrap()).unwrap();
        assert_eq!(raw["spec"]["use_template"], true);
        assert_eq!(store.load().await.unwrap(), Some(marker));
    }

    #[tokio::test]
    async fn corrupt_marker_is_an_error_not_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let store = MarkerStore::for_version_dir(tmp.path());
        tokio::fs::create_dir_all(store.path().parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(store.path(), b"{").await.unwrap();
        assert!(matches!(
            store.load().await.unwrap_err(),
            Error::Json {
                context: "未完成标记",
                ..
            }
        ));
    }
}
