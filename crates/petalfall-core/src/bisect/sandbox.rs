//! 排查用的副本：把实例此刻的工作目录复制到 `<游戏目录>/.petalfall/bisect/work`，各轮会话日志放在 `trials/<轮次>/`。
//!
//! 不复制（顶层名不分大小写）：`.petalfall`、`saves`、`logs`、`crash-reports`、`screenshots`、`backups`、`versions`、
//! `libraries`、`assets`、`<id>.jar`、`<id>.json`、`<id>-natives`、`hs_err_pid*.log`；`mods/` 下以 `.disabled` 结尾的
//! 文件；符号链接与目录联接。其余照抄：启动崩溃常与配置、脚本、资源包有关，用白名单会漏。副本用完即删，复制时
//! 不落盘、不读回比对。启停只在 `work/mods` 里改名，原实例一个字节都不碰。

use std::collections::HashSet;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use petalfall_instance::{PETALFALL_META_DIR, VERSIONS_DIR};
use petalfall_modplatform::DISABLED_SUFFIX;

use crate::CancellationToken;
use crate::error::{CoreError, Result};
use crate::modfs::MODS_DIR;
use crate::move_copy::{TreeFile, available_space, remove_tree, scan_tree};

/// 复制进度：`(已复制字节, 总字节)`。
pub(crate) type CopyProgress = Arc<dyn Fn(u64, u64) + Send + Sync>;

/// 排查目录在游戏目录元数据区里的名字。
const BISECT_DIR: &str = "bisect";
const WORK_DIR: &str = "work";
const TRIALS_DIR: &str = "trials";

/// 副本大小之外要留的余量：试跑时游戏还要在副本里写日志、缓存与着色器之类。
const SPACE_MARGIN: u64 = 512 * 1024 * 1024;

/// 工作目录顶层不进副本的名字，不分大小写。存档、截图、备份与玩家那几局的日志、崩溃报告与试跑无关，且可能很大；
/// 版本、库与资源文件启动时从游戏目录读，不从工作目录读；`.petalfall` 是实例元数据，不隔离时还是排查目录自己的上级。
const SKIPPED_TOP_LEVEL: [&str; 9] = [
    PETALFALL_META_DIR,
    "saves",
    "logs",
    "crash-reports",
    "screenshots",
    "backups",
    VERSIONS_DIR,
    "libraries",
    "assets",
];

/// 玩家那一局留在工作目录顶层的 JVM 崩溃日志 `hs_err_pid<pid>.log`。
const HS_ERR_PREFIX: &str = "hs_err_pid";
const HS_ERR_SUFFIX: &str = ".log";

/// 排查用的副本。
pub(crate) struct Sandbox {
    /// `<游戏目录>/.petalfall/bisect`。
    root: PathBuf,
    /// `root/work`。
    work: PathBuf,
}

impl Sandbox {
    /// `<游戏目录>/.petalfall/bisect`。
    pub(crate) fn root_in(game_dir: &Path) -> PathBuf {
        game_dir.join(PETALFALL_META_DIR).join(BISECT_DIR)
    }

    /// 删掉上一次留下的整个排查目录，把实例工作目录复制成 `work/`。复制前查剩余空间，不够报
    /// `CoreError::BisectNoSpace`；取消时报取消。失败或取消时拿不到 `Sandbox`，半成品由调用方经
    /// [`Sandbox::remove_all`] 清掉。
    pub(crate) async fn create(
        game_dir: &Path,
        version_id: &str,
        working_dir: &Path,
        cancel: Option<&CancellationToken>,
        progress: CopyProgress,
    ) -> Result<Sandbox> {
        Self::create_with(
            game_dir,
            version_id,
            working_dir,
            cancel,
            progress,
            available_space,
        )
        .await
    }

    /// [`Sandbox::create`] 的可注入版本：`space` 查游戏目录所在磁盘的剩余字节，测试用它模拟磁盘不够。
    async fn create_with(
        game_dir: &Path,
        version_id: &str,
        working_dir: &Path,
        cancel: Option<&CancellationToken>,
        progress: CopyProgress,
        space: fn(&Path) -> Result<u64>,
    ) -> Result<Sandbox> {
        let root = Self::root_in(game_dir);
        let work = root.join(WORK_DIR);
        let task = {
            let (root, work) = (root.clone(), work.clone());
            let game_dir = game_dir.to_path_buf();
            let version_id = version_id.to_owned();
            let source = working_dir.to_path_buf();
            let cancel = cancel.cloned();
            move || {
                remove_tree(&root)?;
                let plan = CopyPlan::scan(&source, &version_id)?;
                let needed = plan.total_bytes + SPACE_MARGIN;
                let available = space(&game_dir)?;
                if needed > available {
                    return Err(CoreError::BisectNoSpace {
                        path: game_dir,
                        needed,
                        available,
                    });
                }
                plan.copy(&source, &work, cancel.as_ref(), progress.as_ref())
            }
        };
        blocking(task).await?;
        Ok(Sandbox { root, work })
    }

    pub(crate) fn work_dir(&self) -> &Path {
        &self.work
    }

    /// 第 `index` 轮的会话日志目录 `trials/<index>`。
    pub(crate) fn trial_logs_dir(&self, index: u32) -> PathBuf {
        self.logs_root().join(index.to_string())
    }

    /// `trials/`。
    pub(crate) fn logs_root(&self) -> PathBuf {
        self.root.join(TRIALS_DIR)
    }

    /// 只启用 `enabled` 里的候选，其余候选改成 `.disabled`；只动 `candidates` 里的文件。
    pub(crate) async fn apply_enabled(
        &self,
        candidates: &[String],
        enabled: &[String],
    ) -> Result<()> {
        let mods = self.work.join(MODS_DIR);
        let enabled: HashSet<&str> = enabled.iter().map(String::as_str).collect();
        let wanted: Vec<(String, bool)> = candidates
            .iter()
            .map(|name| (name.clone(), enabled.contains(name.as_str())))
            .collect();
        blocking(move || {
            for (name, on) in &wanted {
                set_enabled(&mods, name, *on)?;
            }
            Ok(())
        })
        .await
    }

    /// 删掉 `work/`，留下各轮日志；不存在不是错误。
    pub(crate) async fn discard_work(&self) -> Result<()> {
        let work = self.work.clone();
        blocking(move || remove_tree(&work)).await
    }

    /// 删掉 `game_dir` 下整个排查目录；不存在不是错误。
    pub(crate) async fn remove_all(game_dir: &Path) -> Result<()> {
        let root = Self::root_in(game_dir);
        blocking(move || remove_tree(&root)).await
    }
}

/// 要进副本的目录（父在前）与文件，路径相对实例工作目录。
#[derive(Debug, Default)]
struct CopyPlan {
    dirs: Vec<PathBuf>,
    files: Vec<TreeFile>,
    total_bytes: u64,
}

impl CopyPlan {
    /// 盘点工作目录里要进副本的部分。顶层先按名单筛掉再下钻：不隔离时工作目录就是游戏目录，存档、资源与库动辄
    /// 上万个文件，不必逐个盘点。同一目录下按文件名排序。阻塞函数。
    fn scan(working_dir: &Path, version_id: &str) -> Result<Self> {
        let mut entries = Vec::new();
        for entry in fs::read_dir(working_dir).map_err(|source| io_error(working_dir, source))? {
            entries.push(entry.map_err(|source| io_error(working_dir, source))?);
        }
        entries.sort_by_key(fs::DirEntry::file_name);
        let mut plan = Self::default();
        for entry in entries {
            let top = PathBuf::from(entry.file_name());
            if skipped(&top, version_id) {
                continue;
            }
            let path = entry.path();
            // 目录枚举带回的类型不跟随链接：符号链接与目录联接既不是文件也不是目录，与设备、管道一起略过。
            let meta = entry.metadata().map_err(|source| io_error(&path, source))?;
            if meta.is_file() {
                plan.add_file(top, meta.len());
            } else if meta.is_dir() {
                // 树里的链接同样不复制：跟进去可能走出实例目录。
                let tree = scan_tree(&path)?;
                plan.dirs.push(top.clone());
                for dir in tree.dirs {
                    let rel = top.join(dir);
                    if !skipped(&rel, version_id) {
                        plan.dirs.push(rel);
                    }
                }
                for file in tree.files {
                    let rel = top.join(file.rel);
                    if !skipped(&rel, version_id) {
                        plan.add_file(rel, file.size);
                    }
                }
            }
        }
        Ok(plan)
    }

    fn add_file(&mut self, rel: PathBuf, size: u64) {
        self.total_bytes += size;
        self.files.push(TreeFile { rel, size });
    }

    /// 在 `work` 下建目录、逐个复制文件：每个文件之前看一次取消，之后报一次进度。盘点之后从原实例里消失的文件
    /// （排查只占 `modifying`，复制期间玩家照样能启停、删除、更新 Mod）跳过，副本照原实例此刻的样子。阻塞函数。
    fn copy(
        &self,
        source: &Path,
        work: &Path,
        cancel: Option<&CancellationToken>,
        progress: &(dyn Fn(u64, u64) + Send + Sync),
    ) -> Result<()> {
        check_cancel(cancel)?;
        fs::create_dir_all(work).map_err(|source| io_error(work, source))?;
        for rel in &self.dirs {
            let dir = work.join(rel);
            fs::create_dir(&dir).map_err(|source| io_error(&dir, source))?;
        }
        progress(0, self.total_bytes);
        let mut copied = 0;
        for file in &self.files {
            check_cancel(cancel)?;
            let src = source.join(&file.rel);
            if let Err(err) = fs::copy(&src, work.join(&file.rel)) {
                if !vanished(&src, &err)? {
                    return Err(io_error(&src, err));
                }
                tracing::debug!(path = %src.display(), "盘点之后原实例里的文件已不在，不进副本");
            }
            // 按盘点时的大小累计：文件在盘点之后变了或不在了，进度也照样走到总数。
            copied += file.size;
            progress(copied, self.total_bytes);
        }
        Ok(())
    }
}

/// 相对工作目录的路径是否不进副本（名单见模块说明）。名字不分大小写：Windows 上 `Saves` 与 `saves` 是同一个
/// 目录，`a.jar.DISABLED` 留在副本里会挡住把 `a.jar` 改名停用。
fn skipped(rel: &Path, version_id: &str) -> bool {
    let mut names = rel.iter().map(|name| name.to_string_lossy().to_lowercase());
    let Some(top) = names.next() else {
        return false;
    };
    let id = version_id.to_lowercase();
    let version_file = [
        format!("{id}.jar"),
        format!("{id}.json"),
        format!("{id}-natives"),
    ]
    .contains(&top);
    let hs_err = top.starts_with(HS_ERR_PREFIX) && top.ends_with(HS_ERR_SUFFIX);
    if version_file
        || hs_err
        || SKIPPED_TOP_LEVEL
            .iter()
            .any(|name| top.eq_ignore_ascii_case(name))
    {
        return true;
    }
    // 停用的 Mod 不进副本：副本里启用的 jar 就是全部候选，改名停用时也不会撞上同名的停用文件。
    top == MODS_DIR
        && names
            .next()
            .is_some_and(|child| child.ends_with(DISABLED_SUFFIX))
}

/// 复制 `src` 失败是不是因为它已不在原实例里。找不到文件也可能是副本那头的目录不在，所以回头再看一眼源。
fn vanished(src: &Path, err: &io::Error) -> Result<bool> {
    if err.kind() != ErrorKind::NotFound {
        return Ok(false);
    }
    match fs::symlink_metadata(src) {
        Ok(_) => Ok(false),
        Err(source) if source.kind() == ErrorKind::NotFound => Ok(true),
        Err(source) => Err(io_error(src, source)),
    }
}

/// 把 `mods` 里的候选 `name` 改到启用或停用的文件名；已是目标状态不动。阻塞函数。
fn set_enabled(mods: &Path, name: &str, enabled: bool) -> Result<()> {
    let on = mods.join(name);
    let off = mods.join(format!("{name}{DISABLED_SUFFIX}"));
    let (from, to) = if enabled { (off, on) } else { (on, off) };
    match fs::symlink_metadata(&to) {
        Ok(_) => return Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => return Err(io_error(&to, err)),
    }
    fs::rename(&from, &to).map_err(|source| io_error(&from, source))
}

fn check_cancel(cancel: Option<&CancellationToken>) -> Result<()> {
    if cancel.is_some_and(CancellationToken::is_cancelled) {
        return Err(petalfall_instance::Error::Cancelled.into());
    }
    Ok(())
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work).await?
}

fn io_error(path: &Path, source: io::Error) -> CoreError {
    petalfall_base::Error::Io {
        path: path.to_path_buf(),
        source,
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    const ID: &str = "fabric-1.20.1";

    /// 隔离实例副本里应有的文件。
    const ISOLATED_COPIED: [&str; 9] = [
        "config/x.toml",
        "defaultconfigs/y.toml",
        "kubejs/startup_scripts/s.js",
        "mods/1.20.1/e.jar",
        "mods/1.20.1/f.jar.disabled",
        "mods/a.jar",
        "mods/b.jar",
        "options.txt",
        "resourcepacks/r.zip",
    ];

    fn write(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn slash(rel: &Path) -> String {
        rel.iter()
            .map(|name| name.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/")
    }

    /// 目录下全部文件（`/` 连接的相对路径到内容）与链接（不跟随，记成「路径 (link)」）；`skip` 之下的不算。
    fn snapshot(root: &Path, skip: Option<&Path>) -> BTreeMap<String, Vec<u8>> {
        let tree = scan_tree(root).unwrap();
        let mut out = BTreeMap::new();
        for file in tree.files {
            if skip.is_some_and(|skip| file.rel.starts_with(skip)) {
                continue;
            }
            out.insert(slash(&file.rel), fs::read(root.join(&file.rel)).unwrap());
        }
        for link in tree.links {
            out.insert(format!("{} (link)", slash(&link)), Vec::new());
        }
        out
    }

    fn files_in(root: &Path) -> Vec<String> {
        snapshot(root, None).into_keys().collect()
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn no_progress() -> CopyProgress {
        Arc::new(|_, _| {})
    }

    /// 游戏目录里排查目录的相对位置，比对原实例时略过。
    fn bisect_rel() -> PathBuf {
        Path::new(PETALFALL_META_DIR).join(BISECT_DIR)
    }

    /// 隔离实例，工作目录是 `versions/<id>`；顶层名故意混用大小写。返回（游戏目录, 工作目录）。
    fn isolated(tmp: &Path) -> (PathBuf, PathBuf) {
        let game = tmp.join(".minecraft");
        let working = game.join("versions").join(ID);
        for (rel, body) in [
            ("fabric-1.20.1.json", "{}"),
            ("FABRIC-1.20.1.jar", "client"),
            ("fabric-1.20.1-natives/lwjgl.dll", "dll"),
            (".petalfall/settings.json", "{}"),
            ("saves/World/level.dat", "level"),
            ("Logs/latest.log", "log"),
            ("crash-reports/crash-2026.txt", "crash"),
            ("SCREENSHOTS/a.png", "png"),
            ("backups/b.zip", "zip"),
            ("versions/nested/nested.json", "{}"),
            ("libraries/l.jar", "lib"),
            ("assets/indexes/5.json", "{}"),
            ("hs_err_pid42.log", "hs"),
            ("HS_ERR_PID7.LOG", "hs"),
            ("mods/a.jar", "a"),
            ("mods/b.jar", "bb"),
            ("mods/c.jar.disabled", "c"),
            ("mods/D.jar.DISABLED", "d"),
            ("mods/1.20.1/e.jar", "e"),
            ("mods/1.20.1/f.jar.disabled", "f"),
            ("config/x.toml", "x = 1"),
            ("defaultconfigs/y.toml", "y = 2"),
            ("kubejs/startup_scripts/s.js", "s"),
            ("resourcepacks/r.zip", "r"),
            ("options.txt", "lang:zh_cn"),
        ] {
            write(&working.join(rel), body.as_bytes());
        }
        write(&game.join("libraries/net/x.jar"), b"lib");
        (game, working)
    }

    #[tokio::test]
    async fn isolated_copy_skips_listed_names_and_leaves_the_instance_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        let (game, working) = isolated(tmp.path());
        let before = snapshot(&game, Some(&bisect_rel()));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let progress: CopyProgress = {
            let seen = Arc::clone(&seen);
            Arc::new(move |copied, total| seen.lock().unwrap().push((copied, total)))
        };

        let sandbox = Sandbox::create(&game, ID, &working, None, progress)
            .await
            .unwrap();

        let work = game.join(".petalfall").join("bisect").join("work");
        assert_eq!(sandbox.work_dir(), work);
        assert_eq!(files_in(&work), ISOLATED_COPIED);
        let original = snapshot(&working, None);
        for (rel, bytes) in snapshot(&work, None) {
            assert_eq!(original[&rel], bytes, "{rel}");
        }
        let total: u64 = ISOLATED_COPIED
            .iter()
            .map(|rel| fs::metadata(work.join(rel)).unwrap().len())
            .sum();
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.first(), Some(&(0, total)));
        assert_eq!(seen.last(), Some(&(total, total)));
        assert_eq!(seen.len(), ISOLATED_COPIED.len() + 1);

        let candidates = ["a.jar".to_owned(), "b.jar".to_owned()];
        sandbox
            .apply_enabled(&candidates, &["b.jar".to_owned()])
            .await
            .unwrap();
        sandbox.discard_work().await.unwrap();
        assert_eq!(snapshot(&game, Some(&bisect_rel())), before);
    }

    #[tokio::test]
    async fn shared_layout_copies_game_dir_without_versions_libraries_assets_or_metadata() {
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join(".minecraft");
        for (rel, body) in [
            (".petalfall/bisect/trials/1/old.log", "old"),
            (".petalfall/bisect/work/mods/old.jar", "old"),
            (".petalfall/backups/w.zip", "zip"),
            ("versions/1.20.1/1.20.1.json", "{}"),
            ("versions/1.20.1/1.20.1.jar", "client"),
            ("libraries/org/l.jar", "lib"),
            ("assets/objects/ab/abcdef", "obj"),
            ("saves/w/level.dat", "level"),
            ("mods/a.jar", "a"),
            ("mods/z.jar.disabled", "z"),
            ("config/c.toml", "c"),
            ("options.txt", "o"),
            ("launcher_profiles.json", "{}"),
        ] {
            write(&game.join(rel), body.as_bytes());
        }
        let before = snapshot(&game, Some(&bisect_rel()));

        let sandbox = Sandbox::create(&game, "1.20.1", &game, None, no_progress())
            .await
            .unwrap();

        assert_eq!(
            files_in(sandbox.work_dir()),
            [
                "config/c.toml",
                "launcher_profiles.json",
                "mods/a.jar",
                "options.txt"
            ]
        );
        // 上一次留下的日志与副本在开始时整个删掉。
        assert!(!sandbox.logs_root().exists());
        assert_eq!(snapshot(&game, Some(&bisect_rel())), before);
    }

    #[cfg(windows)]
    fn link_dir(link: &Path, target: &Path) {
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }

    #[cfg(unix)]
    fn link_dir(link: &Path, target: &Path) {
        std::os::unix::fs::symlink(target, link).unwrap();
    }

    #[tokio::test]
    async fn links_are_not_copied() {
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join(".minecraft");
        let working = game.join("versions").join(ID);
        let outside = tmp.path().join("outside");
        write(&outside.join("secret.txt"), b"secret");
        write(&working.join("config/real.toml"), b"real");
        link_dir(&working.join("config").join("linked"), &outside);
        link_dir(&working.join("shaderpacks"), &outside);

        let sandbox = Sandbox::create(&game, ID, &working, None, no_progress())
            .await
            .unwrap();

        let work = sandbox.work_dir();
        assert_eq!(files_in(work), ["config/real.toml"]);
        assert!(fs::symlink_metadata(work.join("config").join("linked")).is_err());
        assert!(fs::symlink_metadata(work.join("shaderpacks")).is_err());
    }

    #[tokio::test]
    async fn not_enough_space_is_refused_before_copying() {
        let tmp = tempfile::tempdir().unwrap();
        let (game, working) = isolated(tmp.path());
        let total: u64 = ISOLATED_COPIED
            .iter()
            .map(|rel| fs::metadata(working.join(rel)).unwrap().len())
            .sum();

        let err = Sandbox::create_with(&game, ID, &working, None, no_progress(), |_| Ok(1024))
            .await
            .err()
            .unwrap();

        match err {
            CoreError::BisectNoSpace {
                path,
                needed,
                available,
            } => {
                assert_eq!(path, game);
                assert_eq!(needed, total + SPACE_MARGIN);
                assert_eq!(available, 1024);
            }
            other => panic!("应为空间不足：{other:?}"),
        }
        assert!(!Sandbox::root_in(&game).join(WORK_DIR).exists());
    }

    #[tokio::test]
    async fn cancelling_during_copy_stops_after_the_current_file() {
        let tmp = tempfile::tempdir().unwrap();
        let (game, working) = isolated(tmp.path());
        let cancel = CancellationToken::new();
        let progress: CopyProgress = {
            let cancel = cancel.clone();
            Arc::new(move |copied, _| {
                if copied > 0 {
                    cancel.cancel();
                }
            })
        };

        let err = Sandbox::create(&game, ID, &working, Some(&cancel), progress)
            .await
            .err()
            .unwrap();

        assert!(err.is_cancelled(), "{err:?}");
        let work = Sandbox::root_in(&game).join(WORK_DIR);
        assert_eq!(files_in(&work).len(), 1);
    }

    #[tokio::test]
    async fn files_gone_from_the_instance_after_the_scan_are_left_out_of_the_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let (game, working) = isolated(tmp.path());
        let total: u64 = ISOLATED_COPIED
            .iter()
            .map(|rel| fs::metadata(working.join(rel)).unwrap().len())
            .sum();
        let last = Arc::new(Mutex::new(None));
        // 盘点完、文件还没开始复制时，玩家在 Mod 页停用了 b.jar（改名），又删掉了一份配置。
        let progress: CopyProgress = {
            let working = working.clone();
            let last = Arc::clone(&last);
            Arc::new(move |copied, total| {
                if copied == 0 {
                    let mods = working.join("mods");
                    fs::rename(mods.join("b.jar"), mods.join("b.jar.disabled")).unwrap();
                    fs::remove_file(working.join("config").join("x.toml")).unwrap();
                }
                *last.lock().unwrap() = Some((copied, total));
            })
        };

        let sandbox = Sandbox::create(&game, ID, &working, None, progress)
            .await
            .unwrap();

        assert_eq!(
            files_in(sandbox.work_dir()),
            [
                "defaultconfigs/y.toml",
                "kubejs/startup_scripts/s.js",
                "mods/1.20.1/e.jar",
                "mods/1.20.1/f.jar.disabled",
                "mods/a.jar",
                "options.txt",
                "resourcepacks/r.zip",
            ]
        );
        assert_eq!(*last.lock().unwrap(), Some((total, total)));
    }

    #[tokio::test]
    async fn apply_enabled_is_idempotent_and_only_renames_candidates() {
        let tmp = tempfile::tempdir().unwrap();
        let (game, working) = isolated(tmp.path());
        let sandbox = Sandbox::create(&game, ID, &working, None, no_progress())
            .await
            .unwrap();
        let mods = sandbox.work_dir().join("mods");
        write(&mods.join("lib.jar"), b"lib");
        write(&mods.join("notes.txt"), b"notes");
        let candidates = ["a.jar".to_owned(), "b.jar".to_owned()];

        for _ in 0..2 {
            sandbox
                .apply_enabled(&candidates, &["b.jar".to_owned()])
                .await
                .unwrap();
            assert_eq!(
                names_in(&mods),
                ["1.20.1", "a.jar.disabled", "b.jar", "lib.jar", "notes.txt"]
            );
        }
        assert_eq!(fs::read(mods.join("a.jar.disabled")).unwrap(), b"a");

        let all = ["a.jar".to_owned(), "b.jar".to_owned(), "lib.jar".to_owned()];
        sandbox.apply_enabled(&candidates, &all).await.unwrap();
        assert_eq!(
            names_in(&mods),
            ["1.20.1", "a.jar", "b.jar", "lib.jar", "notes.txt"]
        );

        sandbox.apply_enabled(&candidates, &[]).await.unwrap();
        assert_eq!(
            names_in(&mods),
            [
                "1.20.1",
                "a.jar.disabled",
                "b.jar.disabled",
                "lib.jar",
                "notes.txt"
            ]
        );
        assert_eq!(names_in(&mods.join("1.20.1")), ["e.jar", "f.jar.disabled"]);
        assert_eq!(fs::read(working.join("mods/a.jar")).unwrap(), b"a");
    }

    #[tokio::test]
    async fn discard_work_keeps_trial_logs_and_remove_all_clears_everything() {
        let tmp = tempfile::tempdir().unwrap();
        let (game, working) = isolated(tmp.path());
        let root = game.join(".petalfall").join("bisect");
        assert_eq!(Sandbox::root_in(&game), root);
        let sandbox = Sandbox::create(&game, ID, &working, None, no_progress())
            .await
            .unwrap();
        assert_eq!(sandbox.logs_root(), root.join("trials"));
        assert_eq!(sandbox.trial_logs_dir(3), root.join("trials").join("3"));
        let log = sandbox.trial_logs_dir(1).join("session.log");
        write(&log, b"trial");

        sandbox.discard_work().await.unwrap();
        assert!(!root.join("work").exists());
        assert_eq!(fs::read(&log).unwrap(), b"trial");
        sandbox.discard_work().await.unwrap();

        Sandbox::remove_all(&game).await.unwrap();
        assert!(!root.exists());
        Sandbox::remove_all(&game).await.unwrap();
        assert!(working.join("mods").join("a.jar").exists());
    }
}
