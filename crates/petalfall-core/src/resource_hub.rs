//! 全局资源库。工作目录只扫描一次，实例归属与磁盘副本分开记账。
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use petalfall_base::error_with_causes;
use petalfall_instance::{
    DiscoveredVersion, Disposer, SCREENSHOTS_DIR, discover_versions, is_screenshot_file_name,
    list_screenshots,
};
use serde::{Deserialize, Serialize};

use crate::data_format::{GameDirCheck, GuardMode};
use crate::error::{CoreError, Result};
use crate::failure::FailureReason;
use crate::{BaseError, Petalfall, TextureService};

mod catalog;
mod edits;
pub(crate) mod storage;
pub use catalog::{GlobalPackCatalog, GlobalPackItem, GlobalPackMount};
pub use edits::{DeduplicatePacksResult, GlobalPackTarget, PackPlan};
pub(crate) use storage::PackDigests;
#[cfg(test)]
mod tests;

/// 全局时间轴的一张截图，根目录可能没有关联实例。
#[derive(Debug, Serialize)]
pub struct GlobalScreenshot {
    pub key: String,
    pub file_name: String,
    pub instance_ids: Vec<String>,
    pub shared: bool,
    pub size_bytes: u64,
    pub modified_ms: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// 没有列进资源库的一个实例。一个实例读不出不该让整张列表失败，随列表一并交给界面。
#[derive(Debug, Serialize)]
pub struct UnreadableInstance {
    pub instance_id: String,
    pub reason: FailureReason,
}

/// 全局时间轴，新的在前。
#[derive(Debug, Serialize)]
pub struct GlobalScreenshotList {
    pub items: Vec<GlobalScreenshot>,
    pub unreadable: Vec<UnreadableInstance>,
}

/// 各工作目录归哪些实例使用；读不出工作目录的实例连同原因单列，改动点名到它时照原因报错。
#[derive(Default)]
struct ResourceDirs {
    dirs: BTreeMap<PathBuf, Vec<String>>,
    unreadable: BTreeMap<String, CoreError>,
}

fn unreadable_list(failed: &BTreeMap<String, CoreError>) -> Vec<UnreadableInstance> {
    failed
        .iter()
        .map(|(id, err)| UnreadableInstance {
            instance_id: id.clone(),
            reason: err.into(),
        })
        .collect()
}

/// 不接受前端传入的绝对落点。省略实例表示游戏根目录。
#[derive(Debug, Deserialize)]
pub struct GlobalScreenshotTarget {
    #[serde(alias = "instanceId")]
    pub instance_id: Option<String>,
    #[serde(alias = "fileName")]
    pub file_name: String,
}

fn invalid(message: impl Into<String>) -> CoreError {
    CoreError::InvalidResourceTarget(message.into())
}

fn io_error(path: &Path, source: std::io::Error) -> CoreError {
    BaseError::Io {
        path: path.to_owned(),
        source,
    }
    .into()
}

async fn canonical(path: &Path) -> Result<PathBuf> {
    match tokio::fs::canonicalize(path).await {
        Ok(real) => Ok(real),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(path.to_owned()),
        Err(e) => Err(io_error(path, e)),
    }
}

impl Petalfall {
    /// 这个工作目录的包文件夹就是共享池：玩家把它联接到了池里，移走其中的文件就是移走池里的主文件。
    pub(crate) async fn pack_folder_is_pool(
        &self,
        working_dir: &Path,
        kind: petalfall_instance::PackKind,
    ) -> Result<bool> {
        let folder = crate::pack_folder(kind);
        let own = canonical(&working_dir.join(folder)).await?;
        Ok(own == canonical(&catalog::pool_root(self.game_dir()).join(folder)).await?)
    }

    async fn inspect_resources(&self) -> Result<()> {
        match self.guard_game_dir(GuardMode::Inspect).await? {
            GameDirCheck::Ready | GameDirCheck::Absent => Ok(()),
            GameDirCheck::TooNew {
                path,
                found,
                supported,
                written_by,
            } => Err(CoreError::GameDirDataTooNew {
                path,
                found,
                supported,
                written_by,
            }),
            GameDirCheck::Unreadable { path, reason } => {
                Err(CoreError::DataFormatUnreadable { path, reason })
            }
        }
    }

    async fn resource_dirs(&self) -> Result<ResourceDirs> {
        self.inspect_resources().await?;
        let mut found = ResourceDirs::default();
        for version in discover_versions(self.game_dir()).await?.versions {
            match self.version_working_dir(&version).await {
                Ok(work) => found.dirs.entry(work).or_default().push(version.id),
                Err(err) => {
                    tracing::warn!(id = version.id, error = %error_with_causes(&err), "实例的工作目录读不出来，资源库不列出它");
                    found.unreadable.insert(version.id, err);
                }
            }
        }
        Ok(found)
    }

    async fn version_working_dir(&self, version: &DiscoveredVersion) -> Result<PathBuf> {
        let settings = self.version_settings(&version.id).await?;
        let work = self
            .resolve_working_dir_from(
                &version.id,
                settings.isolation,
                version.has_mod_loader(),
                version.is_release(),
            )
            .await?;
        Ok(work.working_dir)
    }

    /// 不经外壳读取时间轴时使用独立的材质服务。
    pub async fn list_all_screenshots(&self) -> Result<GlobalScreenshotList> {
        self.list_all_screenshots_with(&self.texture_service())
            .await
    }

    /// 桌面端须与材质协议共用登记表，才能直接按键取图。
    pub async fn list_all_screenshots_with(
        &self,
        textures: &TextureService,
    ) -> Result<GlobalScreenshotList> {
        let ResourceDirs {
            dirs: mut works,
            unreadable,
        } = self.resource_dirs().await?;
        works.entry(self.game_dir().to_owned()).or_default();
        let common = canonical(&self.game_dir().join(SCREENSHOTS_DIR)).await?;
        let mut groups = BTreeMap::<PathBuf, (PathBuf, Vec<String>)>::new();
        for (work, ids) in works {
            // 截图目录或整个 versions 可以联接到别的盘，落在游戏目录之外也照常列出
            let dir = canonical(&work.join(SCREENSHOTS_DIR)).await?;
            groups
                .entry(dir)
                .or_insert_with(|| (work, Vec::new()))
                .1
                .extend(ids);
        }
        let mut result = Vec::new();
        for (dir, (work, mut ids)) in groups {
            ids.sort();
            let files = list_screenshots(&work).await?;
            let shared = dir == common || ids.len() > 1;
            for shot in textures.register_shots(&dir, files).await? {
                result.push(GlobalScreenshot {
                    key: shot.key,
                    file_name: shot.file.file_name,
                    instance_ids: ids.clone(),
                    shared,
                    size_bytes: shot.file.size_bytes,
                    modified_ms: shot.file.modified_at,
                    width: shot.dimensions.map(|d| d.0),
                    height: shot.dimensions.map(|d| d.1),
                });
            }
        }
        result.sort_by(|a, b| {
            b.modified_ms
                .cmp(&a.modified_ms)
                .then_with(|| a.file_name.cmp(&b.file_name))
        });
        Ok(GlobalScreenshotList {
            items: result,
            unreadable: unreadable_list(&unreadable),
        })
    }

    /// 定位一张仍在的普通图片，拒绝文件链接。目录由后端按实例拼出、文件名只能是单段图片名，
    /// 所以目录本身联接到游戏目录之外时照常放行，与列表一致。
    pub async fn global_screenshot_path(
        &self,
        instance_id: Option<&str>,
        file_name: &str,
    ) -> Result<Option<PathBuf>> {
        self.inspect_resources().await?;
        self.locate_shot(instance_id, file_name).await
    }

    async fn locate_shot(&self, id: Option<&str>, name: &str) -> Result<Option<PathBuf>> {
        if !is_screenshot_file_name(name) || petalfall_version::check_path_segment(name).is_err() {
            return Err(invalid("截图文件名不合法"));
        }
        let dir = match id {
            Some(id) => self.screenshots_dir(id).await?,
            None => self.game_dir().join(SCREENSHOTS_DIR),
        };
        let path = dir.join(name);
        match tokio::fs::symlink_metadata(&path).await {
            Ok(meta) if meta.is_file() => Ok(Some(path)),
            Ok(_) => Err(invalid("截图必须是普通文件")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(io_error(&path, e)),
        }
    }

    /// 整批验证后再移动，几个实例指向同一张时只移一次。
    pub async fn trash_global_screenshots(
        &self,
        items: &[GlobalScreenshotTarget],
        disposer: impl Disposer + 'static,
    ) -> Result<usize> {
        self.guard_game_dir(GuardMode::Use).await?;
        let mut paths = BTreeMap::new();
        for item in items {
            if let Some(path) = self
                .locate_shot(item.instance_id.as_deref(), &item.file_name)
                .await?
            {
                paths.insert(canonical(&path).await?, path);
            }
        }
        let count = paths.len();
        tokio::task::spawn_blocking(move || paths.values().try_for_each(|p| disposer.dispose(p)))
            .await??;
        Ok(count)
    }
}
