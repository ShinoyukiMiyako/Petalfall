//! 实例截图：截图目录、列出截图与移至回收站。取图键、尺寸与缩略图在 [`crate::art`] 的材质服务里。
//!
//! 截图在实例运行时的工作目录下：隔离的实例在自己的版本目录里，不隔离的几个实例共用游戏目录里的那一份。

use std::path::PathBuf;

use petalfall_instance::{Disposer, SCREENSHOTS_DIR, ScreenshotFile, list_screenshots};

use crate::error::Result;
use crate::facade::Petalfall;
use crate::modfs::try_exists;

/// 一个实例的截图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceScreenshots {
    /// 截图目录；还没截过图时可能不存在。
    pub dir: PathBuf,
    /// 新的在前。
    pub files: Vec<ScreenshotFile>,
}

impl Petalfall {
    /// 实例的截图目录，不论是否已经存在。实例不存在报未安装。
    pub async fn screenshots_dir(&self, id: &str) -> Result<PathBuf> {
        let resolved = self.resolve_working_dir(id).await?;
        Ok(resolved.working_dir.join(SCREENSHOTS_DIR))
    }

    /// 实例截图目录里的截图，新的在前；目录不存在时为空。
    pub async fn instance_screenshots(&self, id: &str) -> Result<InstanceScreenshots> {
        let resolved = self.resolve_working_dir(id).await?;
        let files = list_screenshots(&resolved.working_dir).await?;
        Ok(InstanceScreenshots {
            dir: resolved.working_dir.join(SCREENSHOTS_DIR),
            files,
        })
    }

    /// 把截图目录里的这些文件逐个交给 `disposer`（生产是系统回收站），返回实际移走的个数。已经不在的跳过：
    /// 列表是早先读的，玩家可能已在资源管理器里删过。名字由调用方先用 `is_screenshot_file_name` 核对过。
    /// 中途失败时已移走的不回滚，照实报错。
    pub async fn trash_screenshots(
        &self,
        id: &str,
        file_names: &[String],
        disposer: impl Disposer + 'static,
    ) -> Result<usize> {
        let dir = self.screenshots_dir(id).await?;
        let mut present = Vec::with_capacity(file_names.len());
        for name in file_names {
            let path = dir.join(name);
            if try_exists(&path).await? {
                present.push(path);
            }
        }
        let count = present.len();
        tracing::info!(id, dir = %dir.display(), count, "截图移至回收站");
        tokio::task::spawn_blocking(move || {
            present.iter().try_for_each(|path| disposer.dispose(path))
        })
        .await??;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    use petalfall_instance::IsolationOverride;

    use super::*;
    use crate::InstanceError;
    use crate::instances::tests::{petalfall_at, vanilla_json, write_version};

    /// 记下交来的文件并真的删掉，不往开发者的回收站里放东西。
    #[derive(Clone, Default)]
    struct Recorder(Arc<Mutex<Vec<PathBuf>>>);

    impl Disposer for Recorder {
        fn dispose(&self, path: &Path) -> petalfall_instance::Result<()> {
            self.0.lock().unwrap().push(path.to_path_buf());
            std::fs::remove_file(path).map_err(|source| InstanceError::Io {
                path: path.to_path_buf(),
                source,
            })
        }
    }

    /// 截图跟着工作目录走：隔离的实例在版本目录里，不隔离的在游戏目录里；移至回收站只交出还在的那几张。
    #[tokio::test]
    async fn screenshots_follow_the_working_dir_and_trash_skips_missing_files() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let game = petalfall.game_dir().to_path_buf();
        let isolated = write_version(&game, "隔离", &vanilla_json("隔离"));
        write_version(&game, "共用", &vanilla_json("共用"));
        let mut settings = petalfall.instance_settings("隔离").await.unwrap();
        settings.isolation = IsolationOverride::Enabled;
        petalfall
            .set_instance_settings("隔离", &settings)
            .await
            .unwrap();

        let own = isolated.join(SCREENSHOTS_DIR);
        std::fs::create_dir_all(&own).unwrap();
        for name in ["a.png", "b.png", "c.png"] {
            std::fs::write(own.join(name), name).unwrap();
        }
        let shots = petalfall.instance_screenshots("隔离").await.unwrap();
        assert_eq!(shots.dir, own);
        let mut names: Vec<_> = shots.files.iter().map(|f| f.file_name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["a.png", "b.png", "c.png"]);

        let shared = petalfall.instance_screenshots("共用").await.unwrap();
        assert_eq!(shared.dir, game.join(SCREENSHOTS_DIR));
        assert!(shared.files.is_empty(), "游戏目录里还没有截图");

        let recorder = Recorder::default();
        let names = ["a.png", "gone.png", "c.png"].map(String::from);
        let moved = petalfall
            .trash_screenshots("隔离", &names, recorder.clone())
            .await
            .unwrap();
        assert_eq!(moved, 2);
        assert_eq!(
            *recorder.0.lock().unwrap(),
            [own.join("a.png"), own.join("c.png")]
        );
        let left = petalfall.instance_screenshots("隔离").await.unwrap().files;
        assert_eq!(
            left.iter()
                .map(|f| f.file_name.as_str())
                .collect::<Vec<_>>(),
            ["b.png"]
        );
    }
}
