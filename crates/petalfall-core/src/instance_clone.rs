//! 复制实例：在同一游戏目录里把实例目录整份复制成一个新实例。
//!
//! 复制先落进游戏目录元数据目录下的暂存处，在暂存里改好版本 id，再一次改名换位成 `versions/<新名>`；提交之前
//! 原实例从不被写，失败与取消只删暂存。日志、崩溃记录、未完成标记、natives、升级记录与启动前后命令只属于原实例，
//! 不随复制（[`excluded_from_clone`]）；游玩记录与存档备份本来就在实例目录外，也不带。
//!
//! 暂存按 token 分目录（`cloning/<token>`）。进程内记着正在用的 token，每次开工前删掉不在其中的：那是上一次进程
//! 被杀或删暂存失败时留下的。提交前的暂存从来不是任何实例的唯一一份，删掉不丢东西。

use std::collections::BTreeSet;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use petalfall_base::brand::APP_NAME;
use petalfall_base::error_with_causes;
use petalfall_instance::{
    BrokenReason, FileFault, IncompleteKind, IncompleteMarker, IncompleteOutcome,
    LAUNCH_HOOKS_FILE, NameViolation, PETALFALL_META_DIR, SCREENSHOTS_DIR, VersionProbe,
    probe_version,
};
use petalfall_launch::logfile::LOGS_DIR;

use crate::crashdiag::CRASH_REPORT_FILE;
use crate::data_format::GuardMode;
use crate::error::{CoreError, Result};
use crate::event::{EventSink, InstallPhase};
use crate::facade::Petalfall;
use crate::instance_install::{PhaseAnnouncer, STAGED_VANILLA_JSON, now_millis};
use crate::instance_move::{SPACE_MARGIN, StepProgress};
use crate::instances::{
    RENAME_STAGED_SUFFIX, Readable, broken_reason_text, read_marker, rewrite_version_id,
};
use crate::mods::STAGING_DIR;
use crate::move_copy::{
    CopyControl, TreeScan, available_space, copy_tree, remove_tree, rename_no_replace, scan_tree,
    set_created_now,
};
use crate::screenshots::is_shared_screenshots_link;
use crate::upgrade_record::{UPGRADE_RECORD_FILE, UPGRADE_SNAPSHOT_DIR};
use crate::{CancellationToken, InstanceError};

/// 复制暂存的上级目录，在游戏目录的元数据目录下：`<游戏目录>/.petalfall/cloning/<token>/instance`。
pub(crate) const CLONE_STAGING_DIR: &str = "cloning";

/// 暂存里放实例副本的目录名。
const STAGED_INSTANCE: &str = "instance";
/// 未完成标记的文件名（`MarkerStore` 写在实例元数据目录下）。
const MARKER_FILE: &str = "incomplete.json";

/// 进程内正在用的暂存 token。开工清理残留时跳过它们：别的复制正往里写。
static ACTIVE_TOKENS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
/// token 的进程内序号：同一毫秒开工的两次复制也各用各的暂存。
static NEXT_TOKEN: AtomicU64 = AtomicU64::new(0);

/// 实例为什么要先修复才能复制、升级。先后同实例列表：版本 JSON 用不了时说它，否则看未完成标记。界面拿种类与参数按语言
/// 写句子，[`fmt::Display`] 是错误信息里的中文，与实例列表的简体中文逐字相同。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotReadyReason {
    Broken(BrokenReason),
    /// 装箱：这些拦截项随 [`CoreError`] 走，标记带着安装规格与错误，比其余几种大出一截。
    Incomplete(Box<Readable<IncompleteMarker, FileFault>>),
}

impl fmt::Display for NotReadyReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NotReadyReason::Broken(reason) => f.write_str(&broken_reason_text(reason)),
            NotReadyReason::Incomplete(marker) => f.write_str(&incomplete_reason(marker)),
        }
    }
}

/// 拦着复制的问题。预检全列；执行前重新预检，遇到的第一个以
/// [`CoreError::InstanceCloneBlocked`](crate::CoreError::InstanceCloneBlocked) 报。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloneBlocker {
    /// 实例有未完成标记，或版本 JSON 读不出来；`reason` 与实例列表给的原因相同。
    NotReady { reason: NotReadyReason },
    /// 要复制的部分里有符号链接、目录联接或其他照搬不了的条目，路径相对实例目录。启动前建的共用截图联接不算，它不随
    /// 复制。
    Links(Vec<PathBuf>),
    /// 游戏目录所在盘剩余空间不够；`needed` 已含 256 MiB 余量（`instance_move::SPACE_MARGIN`）。
    InsufficientSpace { needed: u64, available: u64 },
}

impl fmt::Display for CloneBlocker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CloneBlocker::NotReady { reason } => write!(f, "实例需要先修复：{reason}"),
            CloneBlocker::Links(paths) => {
                let listed: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
                write!(f, "实例文件夹中有符号链接或目录联接：{}", listed.join("、"))
            }
            // 任务中心直接拿这句当失败原因，字节数写成界面上的大小写法。
            CloneBlocker::InsufficientSpace { needed, available } => write!(
                f,
                "磁盘空间不足：需要 {}，可用 {}",
                size_text(*needed),
                size_text(*available)
            ),
        }
    }
}

/// 复制前的预检，不写盘。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClonePreview {
    pub id: String,
    /// 要复制的字节数与文件数，已去掉不随复制的部分（见 [`excluded_from_clone`]）。
    pub bytes: u64,
    pub files: u64,
    /// 游戏目录所在盘的剩余空间。
    pub available_bytes: u64,
    /// 实例隔离（`resolve_working_dir` 的结论）。为 false 时 mods、saves 等在游戏目录根下，副本与原实例共用。
    pub isolated: bool,
    pub blockers: Vec<CloneBlocker>,
}

/// 一次复制的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloneOutcome {
    pub id: String,
    pub new_id: String,
    pub bytes: u64,
    pub files: u64,
}

/// 预检与执行里随环境而定的几项。生产全取实际值；测试改写剩余空间、往复制里注入写后钩子。
#[derive(Clone, Default)]
struct CloneEnv {
    #[cfg(test)]
    available_space: Option<u64>,
    #[cfg(test)]
    fault: Option<SharedFault>,
}

/// 测试注入的写后钩子（见 [`CopyControl::with_fault`]）。要带进阻塞线程，所以是 `Arc` 且 `Send`。
#[cfg(test)]
type SharedFault = std::sync::Arc<dyn Fn(&Path) -> std::io::Result<()> + Send + Sync>;

impl CloneEnv {
    fn available_space(&self, detected: u64) -> u64 {
        #[cfg(test)]
        if let Some(space) = self.available_space {
            return space;
        }
        detected
    }

    fn control<'a>(
        &'a self,
        cancel: Option<&'a CancellationToken>,
        progress: &'a (dyn Fn(u64, u64) + Sync),
    ) -> CopyControl<'a> {
        #[cfg(test)]
        if let Some(fault) = &self.fault {
            return CopyControl::new(cancel, progress).with_fault(fault.as_ref());
        }
        CopyControl::new(cancel, progress)
    }
}

/// 预检的结论：预览交给界面，盘点交给执行接着用。
struct Inspection {
    preview: ClonePreview,
    instance_dir: PathBuf,
    /// 去掉不随复制的部分之后的盘点，执行照它复制。
    scan: TreeScan,
}

impl Petalfall {
    /// 预检。先以「使用」方式核对数据格式记号；实例不在报 `VersionNotInstalled`。
    pub async fn preview_instance_clone(&self, id: &str) -> Result<ClonePreview> {
        self.guard_game_dir(GuardMode::Use).await?;
        Ok(self.inspect_clone(id, &CloneEnv::default()).await?.preview)
    }

    /// 执行。`new_name` 先过 [`Petalfall::check_clone_name`]；重新预检有拦截项报
    /// [`CoreError::InstanceCloneBlocked`](crate::CoreError::InstanceCloneBlocked)（第一个）。取消看门面快照上的
    /// 令牌，换位提交开始后不再理会。提交前失败或取消时删掉暂存再报错，原实例不动。
    pub async fn clone_instance_files(
        &self,
        id: &str,
        new_name: &str,
        events: Option<&EventSink>,
    ) -> Result<CloneOutcome> {
        self.clone_instance_files_with(id, new_name, events, &CloneEnv::default())
            .await
    }

    async fn inspect_clone(&self, id: &str, env: &CloneEnv) -> Result<Inspection> {
        let instance_dir = self.existing_instance_dir(id).await?;
        let (not_ready, isolated) = self.clone_readiness(id, &instance_dir).await?;
        let (scan, detected) = blocking({
            let (instance_dir, game_dir, id) = (
                instance_dir.clone(),
                self.game_dir().to_path_buf(),
                id.to_owned(),
            );
            move || {
                Ok((
                    cloned_part(&game_dir, &instance_dir, &id)?,
                    available_space(&game_dir)?,
                ))
            }
        })
        .await?;
        let available_bytes = env.available_space(detected);

        let mut blockers = Vec::new();
        if let Some(reason) = not_ready {
            blockers.push(CloneBlocker::NotReady { reason });
        }
        if !scan.links.is_empty() {
            // 空的相对路径是实例目录本身就是链接；报成实例 id，不报空串。
            let links = scan
                .links
                .iter()
                .map(|rel| {
                    if rel.as_os_str().is_empty() {
                        PathBuf::from(id)
                    } else {
                        rel.clone()
                    }
                })
                .collect();
            blockers.push(CloneBlocker::Links(links));
        }
        let needed = scan.total_bytes.saturating_add(SPACE_MARGIN);
        if available_bytes < needed {
            blockers.push(CloneBlocker::InsufficientSpace {
                needed,
                available: available_bytes,
            });
        }
        Ok(Inspection {
            preview: ClonePreview {
                id: id.to_owned(),
                bytes: scan.total_bytes,
                files: scan.files.len() as u64,
                available_bytes,
                isolated,
                blockers,
            },
            instance_dir,
            scan,
        })
    }

    /// 实例能不能拿来复制（不能时给出实例列表上的那个原因），以及它是否隔离。
    ///
    /// 原因的先后同实例列表：版本 JSON 用不了时说它，否则看未完成标记。版本 JSON 用不了时加载器与版本类型都无从
    /// 知道，隔离只按实例设置里的覆盖与目录里有没有 mods、saves 判断；这时一定带着 NotReady，复制不会开工。
    async fn clone_readiness(
        &self,
        id: &str,
        dir: &Path,
    ) -> Result<(Option<NotReadyReason>, bool)> {
        let (broken, has_mod_loader, is_release) = match probe_version(self.game_dir(), id).await {
            Ok(VersionProbe::Found(version)) => {
                (None, version.has_mod_loader(), version.is_release())
            }
            Ok(VersionProbe::Broken(broken)) => (Some(broken.reason), false, true),
            // 与实例列表的全量扫描同一口径：读盘出错只算这个实例损坏。
            Err(err) => {
                let json = dir.join(format!("{id}.json"));
                let fault = FileFault::new(&json, &err);
                (Some(BrokenReason::Unreadable(fault)), false, true)
            }
        };
        let settings = self.version_settings(id).await?;
        let isolated = self
            .resolve_working_dir_from(id, settings.isolation, has_mod_loader, is_release)
            .await?
            .isolated;
        let reason = match broken {
            Some(reason) => Some(NotReadyReason::Broken(reason)),
            None => read_marker(dir)
                .await
                .map(|marker| NotReadyReason::Incomplete(Box::new(marker))),
        };
        Ok((reason, isolated))
    }

    async fn clone_instance_files_with(
        &self,
        id: &str,
        new_name: &str,
        events: Option<&EventSink>,
        env: &CloneEnv,
    ) -> Result<CloneOutcome> {
        self.guard_game_dir(GuardMode::Use).await?;
        self.check_clone_name(id, new_name).await?;
        let target = self.instance_dir(new_name)?;
        let inspection = self.inspect_clone(id, env).await?;
        if let Some(blocker) = inspection.preview.blockers.first() {
            return Err(CoreError::InstanceCloneBlocked {
                id: id.to_owned(),
                blocker: blocker.clone(),
            });
        }
        let outcome = CloneOutcome {
            id: id.to_owned(),
            new_id: new_name.to_owned(),
            bytes: inspection.preview.bytes,
            files: inspection.preview.files,
        };
        let announcer = PhaseAnnouncer::new(
            events,
            vec![InstallPhase::CloneCopy, InstallPhase::CloneCommit],
        );
        announcer.enter(InstallPhase::CloneCopy);
        let lease = {
            let game_dir = self.game_dir().to_path_buf();
            blocking(move || Ok(StagingLease::take(&game_dir))).await?
        };
        tracing::info!(
            id,
            new_id = new_name,
            token = %lease.token,
            bytes = outcome.bytes,
            files = outcome.files,
            "开始复制实例"
        );
        let committed = self
            .stage_and_commit(
                inspection, &lease, &target, new_name, events, &announcer, env,
            )
            .await;
        // 提交了的暂存只剩一个空的 token 目录，没提交的连同副本一起删。
        lease.discard().await;
        committed?;
        tracing::info!(id, new_id = new_name, "实例已复制");
        // 名字下还留着的记录属于在启动器之外被删掉的同名旧实例，不清掉的话副本一出来就带着它的时长。清不掉不改结论，
        // 改动已记下待补，同新建实例。
        if let Err(err) = self.forget_play_records(new_name).await {
            let error = error_with_causes(&err);
            tracing::warn!(new_id = new_name, %error, "清掉同名旧实例的游玩记录失败，已记下待补");
        }
        Ok(outcome)
    }

    /// 复制进暂存、在暂存里改成新名字，再换位提交。只有提交那一下改名会碰 `versions/`。
    #[allow(clippy::too_many_arguments)]
    async fn stage_and_commit(
        &self,
        inspection: Inspection,
        lease: &StagingLease,
        target: &Path,
        new_id: &str,
        events: Option<&EventSink>,
        announcer: &PhaseAnnouncer,
        env: &CloneEnv,
    ) -> Result<()> {
        let staged = lease.dir.join(STAGED_INSTANCE);
        let Inspection {
            preview,
            instance_dir,
            scan,
        } = inspection;
        blocking({
            let staged = staged.clone();
            let cancel = self.cancel_token().cloned();
            let sink = events.cloned();
            let env = env.clone();
            let new_id = new_id.to_owned();
            move || {
                let progress =
                    StepProgress::start(sink.as_ref(), scan.files.len() as u64, scan.total_bytes);
                let report = |bytes, files| progress.advance(bytes, files);
                let control = env.control(cancel.as_ref(), &report);
                // 同盘复制不读回比对：读回只会让复制多花一倍时间，原实例又一直在原位。
                copy_tree(&instance_dir, &staged, &scan, &control)?;
                progress.finish();
                retarget(&staged, &preview.id, &new_id)
            }
        })
        .await?;
        announcer.enter(InstallPhase::CloneCommit);
        announcer.check()?;
        // 最后一次看取消：换位之后副本就是一个完整的实例，不再退回。
        if self.is_cancelled() {
            return Err(InstanceError::Cancelled.into());
        }
        let (target, new_id) = (target.to_path_buf(), new_id.to_owned());
        blocking(move || commit(&staged, &target, &new_id)).await
    }
}

/// `relative` 是相对实例目录、以 `/` 分隔的路径（目录不带结尾的 `/`），这一项（连同其下的一切）是否不随复制。
pub(crate) fn excluded_from_clone(id: &str, relative: &str) -> bool {
    // 改名中途留下的旧版本 JSON 暂存，在哪一层都不带。
    if relative
        .split('/')
        .any(|part| part.ends_with(RENAME_STAGED_SUFFIX))
    {
        return true;
    }
    let (first, rest) = relative.split_once('/').unwrap_or((relative, ""));
    // natives 每次启动时重建。
    if first.strip_suffix("-natives") == Some(id) {
        return true;
    }
    let second = rest.split_once('/').map_or(rest, |(second, _)| second);
    first == PETALFALL_META_DIR
        && [
            LOGS_DIR,
            CRASH_REPORT_FILE,
            MARKER_FILE,
            STAGING_DIR,
            STAGED_VANILLA_JSON,
            UPGRADE_RECORD_FILE,
            UPGRADE_SNAPSHOT_DIR,
            // 命令会在玩家电脑上执行，只认玩家给这个实例亲手填的：复制出的实例可能拿去分享或改作他用。
            LAUNCH_HOOKS_FILE,
            // 应用游戏设置前留的备份是原实例的：副本没被应用过，恢复它就是把原实例的旧设置写进副本。
            crate::game_settings::BACKUP_DIR,
        ]
        .contains(&second)
}

/// 盘点实例目录，去掉不随复制的部分：被排除的条目连同其下的文件、目录与链接一并去掉；启动前建的共用截图联接也
/// 去掉，副本下次启动时按开关另建。阻塞函数。
fn cloned_part(game_dir: &Path, instance_dir: &Path, id: &str) -> Result<TreeScan> {
    let scan = scan_tree(instance_dir)?;
    let shared_screenshots = is_shared_screenshots_link(game_dir, instance_dir)?;
    let kept = |rel: &Path| !excluded_from_clone(id, &slash_relative(rel));
    let files: Vec<_> = scan
        .files
        .into_iter()
        .filter(|file| kept(&file.rel))
        .collect();
    Ok(TreeScan {
        total_bytes: files.iter().map(|file| file.size).sum(),
        files,
        dirs: scan.dirs.into_iter().filter(|dir| kept(dir)).collect(),
        links: scan
            .links
            .into_iter()
            .filter(|link| {
                kept(link) && !(shared_screenshots && link.as_path() == Path::new(SCREENSHOTS_DIR))
            })
            .collect(),
    })
}

/// 相对路径写成以 `/` 分隔的串（[`excluded_from_clone`] 的口径）。
fn slash_relative(rel: &Path) -> String {
    rel.iter()
        .map(|part| part.to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// 未完成标记对应的那句中文原因，与简体中文界面按标记写的那句（`app/src/copy/instance-state.zh-CN.ts`）逐字相同。
fn incomplete_reason(marker: &Readable<IncompleteMarker, FileFault>) -> String {
    let marker = match marker {
        Readable::Read(marker) => marker,
        Readable::Unreadable(fault) => return format!("无法读取未完成标记：{}", fault.message),
    };
    let (what, install) = match marker.kind {
        // 导入半途而废时缺的是整合包里的 Mod 与配置，补全补不回来。
        IncompleteKind::Modpack { .. } => {
            return "整合包导入未完成，请删除此实例后重新导入".to_owned();
        }
        IncompleteKind::Install { .. } => ("安装", true),
        IncompleteKind::Repair => ("补全", false),
    };
    match (marker.outcome, &marker.error) {
        (IncompleteOutcome::Pending, _) => format!("{what}未完成：{APP_NAME}关闭时中断"),
        (IncompleteOutcome::Cancelled, _) if install => "安装已取消，文件不完整".to_owned(),
        (IncompleteOutcome::Cancelled, _) => "补全已取消，文件仍不完整".to_owned(),
        (IncompleteOutcome::Failed, None) => format!("{what}未完成"),
        (IncompleteOutcome::Failed, Some(error)) => format!("{what}未完成：{}", error.message),
    }
}

/// 在暂存里把实例改成新名字：版本 JSON 改好 id 后以新名字写出、删掉旧的，客户端 jar 跟着改名（没有就跳过），
/// 目录的创建时间改成现在（实例库按它排序，副本按复制的时刻排）。阻塞函数。
fn retarget(staged: &Path, id: &str, new_id: &str) -> Result<()> {
    let old_json = staged.join(format!("{id}.json"));
    let bytes = fs::read(&old_json).map_err(|source| io_error(&old_json, source))?;
    let rewritten = rewrite_version_id(&bytes, new_id, &old_json)?;
    let new_json = staged.join(format!("{new_id}.json"));
    write_synced(&new_json, &rewritten)?;
    fs::remove_file(&old_json).map_err(|source| io_error(&old_json, source))?;
    let old_jar = staged.join(format!("{id}.jar"));
    let has_jar = match fs::symlink_metadata(&old_jar) {
        Ok(_) => true,
        Err(err) if err.kind() == ErrorKind::NotFound => false,
        Err(source) => return Err(io_error(&old_jar, source)),
    };
    if has_jar {
        rename_no_replace(&old_jar, &staged.join(format!("{new_id}.jar")))?;
    }
    set_created_now(staged)
}

/// 新建文件写入并落盘：提交之后副本就是实例，版本 JSON 不能还只在系统缓存里。
fn write_synced(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|source| io_error(path, source))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|source| io_error(path, source))
}

/// 换位提交：暂存里的实例改名成 `versions/<新名>`。目标已经有了（在启动器之外刚建出同名目录）报重名，同新建实例
/// 撞上已有目录。阻塞函数。
fn commit(staged: &Path, target: &Path, new_id: &str) -> Result<()> {
    match rename_no_replace(staged, target) {
        Err(CoreError::Base(petalfall_base::Error::Io { source, .. }))
            if source.kind() == ErrorKind::AlreadyExists =>
        {
            Err(InstanceError::InvalidName {
                name: new_id.to_owned(),
                violation: NameViolation::Duplicate,
            }
            .into())
        }
        committed => committed,
    }
}

/// 一次复制占用的暂存 `cloning/<token>`。token 在建出目录之前记进进程内的在用集合，别的复制开工清理时不会删它；
/// 放下时从集合里去掉。
struct StagingLease {
    token: String,
    dir: PathBuf,
}

impl StagingLease {
    /// 取一个新 token 记为在用，再删掉 `cloning/` 下不在用的条目。列不出、删不掉只记日志：残留只占空间，不影响这次
    /// 复制，下一次开工再删。阻塞函数。
    fn take(game_dir: &Path) -> Self {
        let parent = game_dir.join(PETALFALL_META_DIR).join(CLONE_STAGING_DIR);
        let token = format!(
            "{}-{}",
            now_millis(),
            NEXT_TOKEN.fetch_add(1, Ordering::Relaxed)
        );
        let lease = Self {
            dir: parent.join(&token),
            token,
        };
        // 记下自己与列出残留在同一把锁里：列的时候别的复制要么已经记下，要么还没建目录。残留的 token 不会再被
        // 谁用上，删的时候不用再占着锁。
        let leftovers = {
            let mut active = active_tokens();
            active.insert(lease.token.clone());
            leftovers(&parent, &active)
        };
        for leftover in leftovers {
            match remove_tree(&leftover) {
                Ok(()) => tracing::info!(path = %leftover.display(), "删除了上次复制留下的暂存"),
                Err(err) => {
                    let error = error_with_causes(&err);
                    tracing::warn!(path = %leftover.display(), %error, "上次复制留下的暂存删不掉，下次复制时再删");
                }
            }
        }
        lease
    }

    /// 删掉这次的暂存。删不掉只记日志：下一次复制开工时会删。
    async fn discard(self) {
        let dir = self.dir.clone();
        let removed = blocking(move || remove_tree(&dir)).await;
        if let Err(err) = removed {
            let error = error_with_causes(&err);
            tracing::warn!(path = %self.dir.display(), %error, "复制的暂存删不掉，下次复制时再删");
        }
    }
}

impl Drop for StagingLease {
    fn drop(&mut self) {
        active_tokens().remove(&self.token);
    }
}

fn active_tokens() -> MutexGuard<'static, BTreeSet<String>> {
    // 集合里只有 token，持锁时 panic 也不会留下改了一半的状态。
    ACTIVE_TOKENS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `parent` 下不在 `active` 里的条目。`parent` 不在为没有；列不出记日志、当作没有。
fn leftovers(parent: &Path, active: &BTreeSet<String>) -> Vec<PathBuf> {
    let entries = match fs::read_dir(parent) {
        Ok(entries) => entries,
        Err(err) if err.kind() == ErrorKind::NotFound => return Vec::new(),
        Err(err) => {
            tracing::warn!(path = %parent.display(), error = %err, "列不出复制的暂存目录，这次不清理残留");
            return Vec::new();
        }
    };
    let mut found = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) if !active.contains(entry.file_name().to_string_lossy().as_ref()) => {
                found.push(entry.path());
            }
            Ok(_) => {}
            Err(err) => {
                tracing::warn!(path = %parent.display(), error = %err, "列复制的暂存目录时出错，这次不清理残留");
                return Vec::new();
            }
        }
    }
    found
}

/// 字节数写成界面上的大小：1024 进制，不足 100 保留 1 位小数，100 及以上取整，四舍五入后够进位时进到下一个单位。
fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 3] = ["KB", "MB", "GB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    // 位数与进位都按四舍五入到 1 位小数后的值定：99.96 先成 100.0，写成「100」；1023.96 先成 1024.0，进到下一个单位。
    let tenths = |value: f64| (value * 10.0).round() / 10.0;
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while unit < UNITS.len() - 1 && tenths(value) >= 1024.0 {
        value /= 1024.0;
        unit += 1;
    }
    if tenths(value) >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

fn io_error(path: &Path, source: std::io::Error) -> CoreError {
    petalfall_base::Error::Io {
        path: path.to_path_buf(),
        source,
    }
    .into()
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work).await?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use std::time::Duration;

    use petalfall_instance::{
        InstallRecordStore, InstallSpec, LaunchHooksStore, MarkerError, MarkerStore,
        VersionSettings, VersionSettingsStore,
    };
    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

    use crate::event::CoreEvent;
    use crate::instances::tests::{petalfall_at, vanilla_json, write_version};

    const ID: &str = "生存";
    const NEW: &str = "生存 副本";

    /// 随复制的文件（相对实例目录）与内容；版本 JSON 与实例设置另由夹具写。
    const CARRIED: &[(&str, &[u8])] = &[
        ("生存.jar", b"client-jar"),
        ("mods/sodium.jar", b"sodium"),
        ("mods/lithium.jar.disabled", b"lithium"),
        ("saves/世界/level.dat", b"level"),
        ("options.txt", b"lang:zh_cn"),
        (
            ".petalfall/ledger.json",
            br#"{"entries":[{"file_name":"sodium.jar"}]}"#,
        ),
        (".petalfall/history.json", br#"{"events":[{"id":"1-001"}]}"#),
        (
            ".petalfall/install-record.json",
            br#"{"mc_version":"1.21.1"}"#,
        ),
    ];

    /// 不随复制的文件（相对实例目录）。
    fn left_behind() -> Vec<String> {
        [
            "生存-natives/lwjgl.dll",
            ".petalfall/logs/1798000000.log",
            ".petalfall/last-crash.json",
            ".petalfall/staging/1/a.jar",
            ".petalfall/vanilla.json",
            ".petalfall/upgrade.json",
            ".petalfall/upgrade/client.jar",
        ]
        .into_iter()
        .map(str::to_owned)
        .chain([format!(".petalfall/{ID}.json{RENAME_STAGED_SUFFIX}")])
        .collect()
    }

    struct Fixture {
        tmp: tempfile::TempDir,
        petalfall: Petalfall,
    }

    impl Fixture {
        /// 一个带 Mod、存档、卷宗、历史、安装记录与设置的隔离实例，外加各种不随复制的文件。
        async fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path());
            let dir = write_version(petalfall.game_dir(), ID, &vanilla_json(ID));
            for (rel, bytes) in CARRIED {
                put(&dir, rel, bytes);
            }
            for rel in left_behind() {
                put(&dir, &rel, b"left behind");
            }
            VersionSettingsStore::for_version_dir(&dir)
                .save(&VersionSettings {
                    description: Some("周末一起玩".into()),
                    cover: Some("cherry_planks".into()),
                    ..VersionSettings::default()
                })
                .await
                .unwrap();
            Self { tmp, petalfall }
        }

        fn instance(&self, id: &str) -> PathBuf {
            self.petalfall.game_dir().join("versions").join(id)
        }

        fn staging(&self) -> PathBuf {
            self.petalfall
                .game_dir()
                .join(PETALFALL_META_DIR)
                .join(CLONE_STAGING_DIR)
        }
    }

    fn at(root: &Path, rel: &str) -> PathBuf {
        rel.split('/')
            .fold(root.to_path_buf(), |path, part| path.join(part))
    }

    fn put(root: &Path, rel: &str, bytes: &[u8]) {
        let path = at(root, rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    /// 目录下的全部条目（相对路径，目录以 `/` 结尾）与文件内容。
    fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
        fn visit(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let key = slash_relative(path.strip_prefix(root).unwrap());
                if path.is_dir() {
                    out.insert(format!("{key}/"), Vec::new());
                    visit(root, &path, out);
                } else {
                    out.insert(key, fs::read(&path).unwrap());
                }
            }
        }
        let mut out = BTreeMap::new();
        visit(dir, dir, &mut out);
        out
    }

    fn entries(dir: &Path) -> Vec<String> {
        match fs::read_dir(dir) {
            Ok(read) => read
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect(),
            Err(err) if err.kind() == ErrorKind::NotFound => Vec::new(),
            Err(err) => panic!("{err}"),
        }
    }

    fn with_fault(
        fault: impl Fn(&Path) -> std::io::Result<()> + Send + Sync + 'static,
    ) -> CloneEnv {
        CloneEnv {
            fault: Some(Arc::new(fault)),
            ..CloneEnv::default()
        }
    }

    fn drain(rx: &mut UnboundedReceiver<CoreEvent>) -> Vec<CoreEvent> {
        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        events
    }

    #[cfg(windows)]
    fn link(link: &Path, target: &Path) {
        fs::create_dir_all(target).unwrap();
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[cfg(unix)]
    fn link(link: &Path, target: &Path) {
        fs::create_dir_all(target).unwrap();
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(target, link).unwrap();
    }

    fn is_duplicate(err: &CoreError) -> bool {
        matches!(
            err,
            CoreError::Instance(InstanceError::InvalidName {
                violation: NameViolation::Duplicate,
                ..
            })
        )
    }

    #[test]
    fn exclusion_rules_cover_exactly_what_belongs_to_the_original() {
        let excluded = [
            "生存-natives",
            "生存-natives/lwjgl.dll",
            ".petalfall/logs",
            ".petalfall/logs/1798000000.log",
            ".petalfall/last-crash.json",
            ".petalfall/incomplete.json",
            ".petalfall/staging",
            ".petalfall/staging/1/a.jar",
            ".petalfall/vanilla.json",
            ".petalfall/upgrade.json",
            ".petalfall/upgrade",
            ".petalfall/upgrade/client.jar",
            ".petalfall/launch-hooks.json",
            ".petalfall/settings-backup",
            ".petalfall/settings-backup/options.txt",
        ];
        for rel in excluded {
            assert!(excluded_from_clone(ID, rel), "{rel} 不应随复制");
        }
        for rel in [
            format!(".petalfall/{ID}.json{RENAME_STAGED_SUFFIX}"),
            format!("mods/a.jar{RENAME_STAGED_SUFFIX}"),
            format!("x{RENAME_STAGED_SUFFIX}/inner.txt"),
        ] {
            assert!(excluded_from_clone(ID, &rel), "{rel} 不应随复制");
        }
        let kept = [
            "生存.json",
            "生存.jar",
            "mods",
            "mods/sodium.jar",
            "saves/世界/level.dat",
            "options.txt",
            "logs/latest.log",
            "1.21.1-natives/lwjgl.dll",
            "生存-natives-old/lwjgl.dll",
            ".petalfall",
            ".petalfall/ledger.json",
            ".petalfall/history.json",
            ".petalfall/settings.json",
            ".petalfall/install-record.json",
            ".petalfall/modpack.json",
            ".petalfall/cover/封面.png",
            ".petalfall/upgrade.json.bak",
            "mods/.petalfall/logs/x.log",
        ];
        for rel in kept {
            assert!(!excluded_from_clone(ID, rel), "{rel} 应随复制");
        }

        // 规则里的文件名与真正写这些文件的地方一致。
        let dir = Path::new("versions").join(ID);
        let rel = |path: &Path| slash_relative(path.strip_prefix(&dir).unwrap());
        assert!(excluded_from_clone(
            ID,
            &rel(MarkerStore::for_version_dir(&dir).path())
        ));
        assert!(excluded_from_clone(
            ID,
            &rel(&petalfall_launch::logfile::logs_dir(&dir))
        ));
        assert!(!excluded_from_clone(
            ID,
            &rel(InstallRecordStore::for_version_dir(&dir).path())
        ));
        assert!(excluded_from_clone(
            ID,
            &rel(LaunchHooksStore::for_version_dir(&dir).path())
        ));
    }

    #[tokio::test]
    async fn the_copy_is_a_renamed_instance_with_its_ledger_and_history_and_nothing_else() {
        let fx = Fixture::new().await;
        let source = snapshot(&fx.instance(ID));
        let carried_bytes: usize = CARRIED.iter().map(|(_, bytes)| bytes.len()).sum::<usize>()
            + source[&format!("{ID}.json")].len()
            + source[".petalfall/settings.json"].len();
        let (tx, mut rx) = unbounded_channel();

        let preview = fx.petalfall.preview_instance_clone(ID).await.unwrap();
        let outcome = fx
            .petalfall
            .clone_instance_files(ID, NEW, Some(&tx))
            .await
            .unwrap();

        let files = CARRIED.len() as u64 + 2;
        let bytes = carried_bytes as u64;
        assert_eq!((preview.bytes, preview.files), (bytes, files));
        assert!(preview.isolated);
        assert!(preview.blockers.is_empty(), "{:?}", preview.blockers);
        assert_eq!(
            outcome,
            CloneOutcome {
                id: ID.to_owned(),
                new_id: NEW.to_owned(),
                bytes,
                files,
            }
        );
        // 原实例逐字节不变。
        assert_eq!(snapshot(&fx.instance(ID)), source);

        // 副本里恰好是随复制的部分：jar 与版本 JSON 换成新名字，其余逐字节相同。
        let mut copy = snapshot(&fx.instance(NEW));
        let json = copy
            .remove(&format!("{NEW}.json"))
            .expect("副本应有以新名字命名的版本 JSON");
        let json: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(json["id"], NEW);
        assert_eq!(json["mainClass"], "net.minecraft.client.main.Main");
        let mut expected: BTreeMap<String, Vec<u8>> = CARRIED
            .iter()
            .map(|(rel, bytes)| {
                let rel = if *rel == "生存.jar" {
                    format!("{NEW}.jar")
                } else {
                    (*rel).to_owned()
                };
                (rel, bytes.to_vec())
            })
            .collect();
        expected.insert(
            ".petalfall/settings.json".to_owned(),
            source[".petalfall/settings.json"].clone(),
        );
        for dir in ["mods/", "saves/", "saves/世界/", ".petalfall/"] {
            expected.insert(dir.to_owned(), Vec::new());
        }
        assert_eq!(copy, expected);
        assert!(
            entries(&fx.staging()).is_empty(),
            "{:?}",
            entries(&fx.staging())
        );
        assert_eq!(
            fx.petalfall
                .instance_settings(NEW)
                .await
                .unwrap()
                .description,
            Some("周末一起玩".to_owned())
        );

        // 两步依次报出，复制那一步的进度报到全部文件与字节。
        drop(tx);
        let events = drain(&mut rx);
        let plan = vec![InstallPhase::CloneCopy, InstallPhase::CloneCommit];
        let phases: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                CoreEvent::Phase { plan, index } => Some((plan.clone(), *index)),
                _ => None,
            })
            .collect();
        assert_eq!(phases, vec![(plan.clone(), 0), (plan, 1)]);
        let last = events
            .iter()
            .filter_map(|event| match event {
                CoreEvent::Download(progress) => Some(*progress),
                _ => None,
            })
            .next_back()
            .unwrap();
        assert_eq!(
            (last.total, last.finished, last.bytes, last.total_bytes),
            (files, files, bytes, Some(bytes))
        );
    }

    /// 实例库按目录的创建时间排序：复制带过来的是源的创建时间，换位之前要改成复制的时刻。
    #[cfg(windows)]
    #[tokio::test]
    async fn the_copy_is_created_at_clone_time() {
        let fx = Fixture::new().await;
        tokio::time::sleep(Duration::from_millis(50)).await;

        fx.petalfall
            .clone_instance_files(ID, NEW, None)
            .await
            .unwrap();

        let created = |id: &str| fs::metadata(fx.instance(id)).unwrap().created().unwrap();
        assert!(created(NEW) > created(ID));
    }

    #[tokio::test]
    async fn a_taken_name_is_refused_by_the_naming_rules_before_anything_is_written() {
        let fx = Fixture::new().await;
        write_version(
            fx.petalfall.game_dir(),
            "Survival",
            &vanilla_json("Survival"),
        );

        for taken in [ID, "survival"] {
            let err = fx
                .petalfall
                .clone_instance_files(ID, taken, None)
                .await
                .unwrap_err();
            assert!(is_duplicate(&err), "{taken}: {err:?}");
        }
        assert!(!fx.staging().exists());
    }

    /// 预检之后在启动器之外冒出了同名目录：换位撞上它报重名，它原样留着，暂存删掉。
    #[tokio::test]
    async fn a_directory_appearing_under_the_new_name_before_commit_is_left_alone() {
        let fx = Fixture::new().await;
        let source = snapshot(&fx.instance(ID));
        let squatter = fx.instance(NEW);
        let env = with_fault({
            let squatter = squatter.clone();
            move |_| fs::create_dir_all(&squatter)
        });

        let err = fx
            .petalfall
            .clone_instance_files_with(ID, NEW, None, &env)
            .await
            .unwrap_err();

        assert!(is_duplicate(&err), "{err:?}");
        assert!(squatter.is_dir());
        assert!(entries(&squatter).is_empty());
        assert!(entries(&fx.staging()).is_empty());
        assert_eq!(snapshot(&fx.instance(ID)), source);
    }

    #[tokio::test]
    async fn links_in_the_copied_part_block_but_links_in_excluded_parts_do_not() {
        let fx = Fixture::new().await;
        let elsewhere = fx.tmp.path().join("别处");
        link(&at(&fx.instance(ID), "mods/linked"), &elsewhere);
        link(&at(&fx.instance(ID), ".petalfall/logs/linked"), &elsewhere);

        let preview = fx.petalfall.preview_instance_clone(ID).await.unwrap();
        let err = fx
            .petalfall
            .clone_instance_files(ID, NEW, None)
            .await
            .unwrap_err();

        let blocker = CloneBlocker::Links(vec![Path::new("mods").join("linked")]);
        assert_eq!(preview.blockers, vec![blocker.clone()]);
        assert!(
            matches!(&err, CoreError::InstanceCloneBlocked { id, blocker: got } if id == ID && *got == blocker),
            "{err:?}"
        );
        assert!(!fx.instance(NEW).exists());
        assert!(!fx.staging().exists());
    }

    /// 开着共用截图启动过的实例带着指向本游戏目录的联接：副本里没有它，原实例的联接与共用的截图都不动。
    #[tokio::test]
    async fn the_shared_screenshots_link_does_not_block_and_is_not_copied() {
        let fx = Fixture::new().await;
        let shared = fx.petalfall.game_dir().join(SCREENSHOTS_DIR);
        put(&shared, "shot.png", b"shot");
        let mut expected = entries(&fx.instance(ID));
        link(&fx.instance(ID).join(SCREENSHOTS_DIR), &shared);

        let preview = fx.petalfall.preview_instance_clone(ID).await.unwrap();
        fx.petalfall
            .clone_instance_files(ID, NEW, None)
            .await
            .unwrap();

        assert_eq!(preview.blockers, vec![]);
        for name in &mut expected {
            *name = name.replace(ID, NEW);
        }
        expected.retain(|name| !name.ends_with("-natives"));
        expected.sort();
        let mut copied = entries(&fx.instance(NEW));
        copied.sort();
        assert_eq!(copied, expected);
        assert!(is_shared_screenshots_link(fx.petalfall.game_dir(), &fx.instance(ID)).unwrap());
        assert_eq!(fs::read(shared.join("shot.png")).unwrap(), b"shot");
    }

    /// 玩家自己把截图目录联接到别处：照样拦下。
    #[tokio::test]
    async fn a_screenshots_link_to_elsewhere_blocks() {
        let fx = Fixture::new().await;
        link(
            &fx.instance(ID).join(SCREENSHOTS_DIR),
            &fx.tmp.path().join("别处"),
        );

        let preview = fx.petalfall.preview_instance_clone(ID).await.unwrap();

        assert_eq!(
            preview.blockers,
            vec![CloneBlocker::Links(vec![PathBuf::from(SCREENSHOTS_DIR)])]
        );
    }

    #[tokio::test]
    async fn too_little_space_on_the_game_disk_blocks() {
        let fx = Fixture::new().await;
        let env = CloneEnv {
            available_space: Some(1000),
            ..CloneEnv::default()
        };

        let preview = fx.petalfall.inspect_clone(ID, &env).await.unwrap().preview;
        let err = fx
            .petalfall
            .clone_instance_files_with(ID, NEW, None, &env)
            .await
            .unwrap_err();

        let blocker = CloneBlocker::InsufficientSpace {
            needed: preview.bytes + SPACE_MARGIN,
            available: 1000,
        };
        assert_eq!(preview.available_bytes, 1000);
        assert_eq!(preview.blockers, vec![blocker.clone()]);
        assert!(
            matches!(&err, CoreError::InstanceCloneBlocked { blocker: got, .. } if *got == blocker),
            "{err:?}"
        );
        assert!(!fx.instance(NEW).exists());
    }

    #[tokio::test]
    async fn cancelling_mid_copy_leaves_no_new_instance_and_no_staging() {
        let fx = Fixture::new().await;
        let source = snapshot(&fx.instance(ID));
        let token = CancellationToken::new();
        let trigger = token.clone();
        let env = with_fault(move |_| {
            trigger.cancel();
            Ok(())
        });

        let err = fx
            .petalfall
            .clone()
            .with_cancel(token)
            .clone_instance_files_with(ID, NEW, None, &env)
            .await
            .unwrap_err();

        assert!(err.is_cancelled(), "{err:?}");
        assert!(!fx.instance(NEW).exists());
        assert!(
            entries(&fx.staging()).is_empty(),
            "{:?}",
            entries(&fx.staging())
        );
        assert_eq!(snapshot(&fx.instance(ID)), source);
    }

    #[tokio::test]
    async fn the_next_clone_sweeps_leftover_staging_but_not_one_in_use() {
        let fx = Fixture::new().await;
        put(&fx.staging(), "1700000000000-0/instance/options.txt", b"x");
        let in_use = format!("{}-in-use", now_millis());
        active_tokens().insert(in_use.clone());
        put(
            &fx.staging(),
            &format!("{in_use}/instance/options.txt"),
            b"x",
        );

        let cloned = fx.petalfall.clone_instance_files(ID, NEW, None).await;
        active_tokens().remove(&in_use);

        cloned.unwrap();
        assert_eq!(entries(&fx.staging()), vec![in_use]);
    }

    #[tokio::test]
    async fn unfinished_or_broken_instances_are_not_ready_with_the_listed_reason() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let game = petalfall.game_dir().to_path_buf();
        let pending = write_version(&game, "装到一半", &vanilla_json("装到一半"));
        MarkerStore::for_version_dir(&pending)
            .save(&IncompleteMarker::pending(
                IncompleteKind::Install {
                    spec: InstallSpec {
                        mc_version: "1.21.1".into(),
                        loader: None,
                        loader_version: None,
                        use_template: false,
                        optifine: None,
                    },
                },
                42,
            ))
            .await
            .unwrap();
        write_version(&game, "坏了", "{oops");

        let pending_preview = petalfall.preview_instance_clone("装到一半").await.unwrap();
        let broken_preview = petalfall.preview_instance_clone("坏了").await.unwrap();
        let err = petalfall
            .clone_instance_files("装到一半", "新的", None)
            .await
            .unwrap_err();

        let marker = MarkerStore::for_version_dir(&game.join("versions").join("装到一半"))
            .load()
            .await
            .unwrap()
            .unwrap();
        let not_ready = CloneBlocker::NotReady {
            reason: NotReadyReason::Incomplete(Box::new(Readable::Read(marker))),
        };
        assert_eq!(
            not_ready.to_string(),
            format!("实例需要先修复：安装未完成：{APP_NAME}关闭时中断")
        );
        assert_eq!(pending_preview.blockers, vec![not_ready.clone()]);
        assert!(
            matches!(
                &broken_preview.blockers[..],
                [CloneBlocker::NotReady {
                    reason: NotReadyReason::Broken(BrokenReason::Parse { .. })
                }]
            ),
            "{:?}",
            broken_preview.blockers
        );
        assert!(
            matches!(&err, CoreError::InstanceCloneBlocked { blocker, .. } if *blocker == not_ready),
            "{err:?}"
        );
        assert!(!game.join("versions").join("新的").exists());
    }

    #[test]
    fn incomplete_reasons_match_the_instance_list() {
        let marker = |kind: IncompleteKind, outcome, error: Option<&str>| IncompleteMarker {
            kind,
            outcome,
            started_at: 0,
            error: error.map(|message| MarkerError {
                code: "install_failed".into(),
                message: message.into(),
            }),
        };
        let install = || IncompleteKind::Install {
            spec: InstallSpec {
                mc_version: "1.21.1".into(),
                loader: None,
                loader_version: None,
                use_template: false,
                optifine: None,
            },
        };
        let cases = [
            (
                marker(install(), IncompleteOutcome::Failed, Some("网络中断")),
                "安装未完成：网络中断",
            ),
            (
                marker(IncompleteKind::Repair, IncompleteOutcome::Failed, None),
                "补全未完成",
            ),
            (
                marker(install(), IncompleteOutcome::Cancelled, None),
                "安装已取消，文件不完整",
            ),
            (
                marker(IncompleteKind::Repair, IncompleteOutcome::Cancelled, None),
                "补全已取消，文件仍不完整",
            ),
            (
                marker(
                    IncompleteKind::Modpack {
                        task_id: "t".into(),
                    },
                    IncompleteOutcome::Pending,
                    None,
                ),
                "整合包导入未完成，请删除此实例后重新导入",
            ),
        ];
        for (marker, expected) in cases {
            assert_eq!(incomplete_reason(&Readable::Read(marker)), expected);
        }
        assert_eq!(
            incomplete_reason(&Readable::Unreadable(FileFault {
                message: "文件损坏".into(),
                path: PathBuf::from("incomplete.json"),
                cause: "EOF".into(),
            })),
            "无法读取未完成标记：文件损坏"
        );
    }

    #[test]
    fn blocker_messages_read_like_the_dialog() {
        assert_eq!(
            CloneBlocker::InsufficientSpace {
                needed: 1_610_612_736,
                available: 524_288_000,
            }
            .to_string(),
            "磁盘空间不足：需要 1.5 GB，可用 500 MB"
        );
        assert_eq!(size_text(999), "999 B");
        assert_eq!(size_text(102_297), "99.9 KB");
        assert_eq!(size_text(102_349), "100 KB");
        assert_eq!(size_text(1_048_575), "1.0 MB");
    }
}
