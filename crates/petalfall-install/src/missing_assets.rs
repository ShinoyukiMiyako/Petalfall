//! 少量资源文件没下完时先放过。
//!
//! 一个版本有三四千个资源文件，多是声音与语言，缺几个游戏照样能玩。国内常有几个到几十个怎么都下不动，为它们把
//! 整次安装判失败、把启动拦下都不值得：安装时先放过，启动前的补全再下；那时仍下不动，带一条提醒照常启动。安装与
//! 启动共用这里的判据。启动前的补全还用它决定线路没有进展时要不要接着等（[`may_leave`]）。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use petalfall_base::error_with_causes;
use petalfall_download::{BatchReport, DownloadTask};

use crate::error::{Result, io_err};
use crate::layout::GameLayout;

/// 没下完的不超过资源文件总数的几分之一才放过。
const TOLERATED_SHARE: usize = 10;

/// 放过时日志里写出原因的文件数。
const LOGGED_FILES: usize = 5;

/// 没下完的 `missing` 个资源文件少到可以先放过；`asset_total` 是这个版本的资源文件总数。
fn few_enough(missing: usize, asset_total: usize) -> bool {
    missing * TOLERATED_SHARE <= asset_total
}

/// 还没下完的这些文件能不能先放过：全是资源文件，个数不超过 `asset_total` 的一成。下载途中用；下载结束之后要连失败的
/// 原因一起看，用 [`MissingAssets::tolerate`]。
pub fn may_leave(unfinished: &[&DownloadTask], layout: &GameLayout, asset_total: usize) -> bool {
    let objects_dir = layout.asset_objects_dir();
    few_enough(unfinished.len(), asset_total)
        && unfinished
            .iter()
            .all(|task| task.dest.starts_with(&objects_dir))
}

/// 没下完、先放过的资源文件，按落点记。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MissingAssets {
    objects: HashSet<PathBuf>,
}

impl MissingAssets {
    /// 判 `report` 里的失败能不能放过：全是资源文件，都是没能从下载源拿到（取消、本地写盘失败不算），个数又不
    /// 超过 `asset_total` 的一成。能放过时记一条 WARN，交回这些文件；有一条不符就是 `None`，由调用方照常判失败。
    /// 一个都没失败时交回空的。
    ///
    /// `asset_total` 是这个版本的资源文件总数，不是这一批的个数：启动前的补全只下缺的那几个，按批算的话，安装时
    /// 放过的文件再失败一次就成了全部失败，反而拦住启动。
    pub fn tolerate(report: &BatchReport, layout: &GameLayout, asset_total: usize) -> Option<Self> {
        if report.is_success() {
            return Some(Self::default());
        }
        let objects_dir = layout.asset_objects_dir();
        let tolerable = few_enough(report.failures.len(), asset_total)
            && report.failures.iter().all(|failure| {
                failure.task.dest.starts_with(&objects_dir) && failure.error.is_source_fault()
            });
        if !tolerable {
            return None;
        }
        let logged: Vec<String> = report
            .failures
            .iter()
            .take(LOGGED_FILES)
            .map(|failure| {
                format!(
                    "{}：{}",
                    failure.task.dest.display(),
                    error_with_causes(&failure.error)
                )
            })
            .collect();
        tracing::warn!(
            missing = report.failures.len(),
            asset_total,
            files = ?logged,
            "有资源文件未下载完，先放过，启动游戏前再补全"
        );
        Some(Self {
            objects: report
                .failures
                .iter()
                .map(|failure| failure.task.dest.clone())
                .collect(),
        })
    }

    pub fn len(&self) -> usize {
        self.objects.len()
    }

    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }

    /// 删掉这些对象在盘上的旧文件。安装时按 sha1 校验，会在这里的旧文件都是坏的；启动前的检查只比大小，内容坏了、
    /// 大小没变的留着会被当成已就绪，再也不会补。
    pub(crate) async fn remove_stale(&self) -> Result<()> {
        for object in &self.objects {
            match tokio::fs::remove_file(object).await {
                Ok(()) => {
                    tracing::warn!(file = %object.display(), "资源文件已损坏且未能重新下载，删除旧文件，启动游戏前再补全");
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(source) => return Err(io_err(object, source)),
            }
        }
        Ok(())
    }

    /// `object` 是资源对象在 `assets/objects` 里的落点。
    pub fn contains(&self, object: &Path) -> bool {
        self.objects.contains(object)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use petalfall_download::{Error, TaskFailure};

    fn layout() -> GameLayout {
        GameLayout::new("/mc")
    }

    fn object(n: usize) -> PathBuf {
        layout().asset_object_path(&format!("{n:040x}"))
    }

    fn not_found() -> Error {
        Error::AllSourcesExhausted {
            url: "https://resources.download.minecraft.net/00/0".to_owned(),
            last: Box::new(Error::Status {
                url: "https://bmclapi2.bangbang93.com/assets/00/0".to_owned(),
                status: 404,
            }),
        }
    }

    fn failed(dest: PathBuf, error: Error) -> TaskFailure {
        TaskFailure {
            task: DownloadTask::new("https://resources.download.minecraft.net/00/0", dest),
            error,
        }
    }

    fn report(failures: Vec<TaskFailure>) -> BatchReport {
        BatchReport {
            total: failures.len(),
            succeeded: 0,
            failures,
        }
    }

    /// 恰好一成放过，多一个就不放过；比的是资源文件总数，与这一批有几个无关。
    #[test]
    fn up_to_a_tenth_of_the_assets_may_be_missing() {
        let missing = |count: usize| {
            let failures = (0..count).map(|n| failed(object(n), not_found())).collect();
            MissingAssets::tolerate(&report(failures), &layout(), 30)
        };

        let tolerated = missing(3).expect("三十个里缺三个应放过");
        assert_eq!(tolerated.len(), 3);
        assert!(tolerated.contains(&object(2)));
        assert!(!tolerated.contains(&object(3)));
        assert_eq!(missing(4), None);
        assert_eq!(missing(0), Some(MissingAssets::default()));
    }

    /// 下载途中的判据与结束之后的同一条线：全是资源文件、不超过一成；因此不再等的文件事后也一定放得过。
    #[test]
    fn unfinished_files_may_be_left_on_the_same_terms() {
        let task = |dest: PathBuf| {
            DownloadTask::new("https://resources.download.minecraft.net/00/0", dest)
        };
        let assets: Vec<DownloadTask> = (0..4).map(|n| task(object(n))).collect();
        let jar = task(layout().library_path("com/example/lib/1.0/lib-1.0.jar"));
        let three: Vec<&DownloadTask> = assets.iter().take(3).collect();

        assert!(may_leave(&three, &layout(), 30));
        assert!(!may_leave(
            &assets.iter().collect::<Vec<_>>(),
            &layout(),
            30
        ));
        assert!(!may_leave(&[&assets[0], &jar], &layout(), 1000));

        let stalled = |n: usize| {
            failed(
                object(n),
                Error::Stalled {
                    url: "https://resources.download.minecraft.net/00/0".to_owned(),
                    idle_secs: 20,
                },
            )
        };
        let tolerated =
            MissingAssets::tolerate(&report((0..3).map(stalled).collect()), &layout(), 30);
        assert_eq!(tolerated.map(|missing| missing.len()), Some(3));
    }

    /// 同一批里有别的文件失败，或资源文件是因为本地写不进去、被取消而没下完的，都不放过。
    #[test]
    fn other_files_and_local_faults_are_never_tolerated() {
        let tolerate = |extra: TaskFailure| {
            let failures = vec![failed(object(0), not_found()), extra];
            MissingAssets::tolerate(&report(failures), &layout(), 1000)
        };

        let jar = layout().library_path("com/example/lib/1.0/lib-1.0.jar");
        assert_eq!(tolerate(failed(jar, not_found())), None);
        let index = layout().asset_index_json("17").unwrap();
        assert_eq!(tolerate(failed(index, not_found())), None);
        let disk_full = Error::AllSourcesExhausted {
            url: "https://resources.download.minecraft.net/00/1".to_owned(),
            last: Box::new(Error::Base(petalfall_base::Error::Io {
                path: object(1),
                source: std::io::ErrorKind::StorageFull.into(),
            })),
        };
        assert_eq!(tolerate(failed(object(1), disk_full)), None);
        assert_eq!(tolerate(failed(object(1), Error::Cancelled)), None);
    }
}
