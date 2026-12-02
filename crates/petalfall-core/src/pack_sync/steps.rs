//! 应用日志里一步的落地与撤回。全程只用同卷改名：旧文件改名进备份，新文件从暂存区或备份区改名进来；
//! 不对已有文件打开写入。每一步都可以重入：已经做过的那一半跳过。

use std::path::{Path, PathBuf};

use petalfall_modpack::SafeRelativePath;

use super::error::SyncError;
use super::hash::FileMark;
use super::store::{JournalStep, SYNC_JOURNAL_FILE, meta_dir};
use crate::error::{CoreError, Result};
use crate::link_guard::first_link_level;

/// 目标是实例自己的版本 JSON 时的占位写法。冒号过不了路径校验，与任何整合包落点都撞不上。
pub const INSTANCE_JSON_TARGET: &str = ":instance-json";

pub struct StepContext<'a> {
    /// 实例目录 versions/<实例名>。
    pub version_dir: &'a Path,
    /// 当前的实例名，用来解析 INSTANCE_JSON_TARGET。
    pub instance_name: &'a str,
}

impl StepContext<'_> {
    /// INSTANCE_JSON_TARGET → <version_dir>/<实例名>.json；其余按正斜杠拼到实例目录下。
    pub fn target_path(&self, step: &JournalStep) -> PathBuf {
        if step.target == INSTANCE_JSON_TARGET {
            self.version_dir
                .join(format!("{}.json", self.instance_name))
        } else {
            join_segments(self.version_dir.to_path_buf(), &step.target)
        }
    }

    /// .petalfall/<relative>（stash、staged 都相对它）。
    pub fn meta_path(&self, relative: &str) -> PathBuf {
        join_segments(meta_dir(self.version_dir), relative)
    }
}

/// 一步此刻做到了哪里。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepState {
    NotStarted,
    Done,
    /// 换文件的一步只做了前一半：旧文件已改名进备份，新文件还在暂存处、目标处空着（两次改名之间断掉）。
    /// 完成时走 [`forward`]，撤回时走 [`backward`]，两边都从这里接着做；当成 `NotStarted` 撤回会把旧文件留在
    /// 随后要删的备份里，当成 `Done` 完成会让新文件缺席。
    Halfway,
    Diverged,
}

pub async fn step_state(cx: &StepContext<'_>, step: &JournalStep) -> Result<StepState> {
    let target_kind = inspect_target(&cx.target_path(step)).await?;
    let stash_present = match &step.stash {
        Some(stash) => exists(&cx.meta_path(stash)).await?,
        None => false,
    };
    let staged_present = match &step.staged {
        Some(staged) => exists(&cx.meta_path(staged)).await?,
        None => false,
    };
    // 整合包把文件换成同名目录时，删除旧文件一步之后、后续新增一步会在原落点建出目录；
    // 旧文件已进备份时删除一步算已完成，其余目录或链接按偏离处理，不让续做卡死。
    if matches!(target_kind, Target::Dir) {
        return Ok(
            if step.after.is_none() && (step.before.is_none() || stash_present) {
                StepState::Done
            } else {
                StepState::Diverged
            },
        );
    }
    if matches!(target_kind, Target::Link) {
        return Ok(StepState::Diverged);
    }
    let target = match target_kind {
        Target::File(mark) => Some(mark),
        Target::Missing => None,
        Target::Dir | Target::Link => unreachable!(),
    };
    // 换文件的一步可能前后字节相同（玩家已手动改到与新版一致）：只看目标等于 after 会把还没执行的步骤
    // 误判成已完成，续做会漏写备份 blob、撤回会移走原文件。必须确认暂存文件已迁走且旧文件已进备份。
    if step.after.is_some()
        && target == step.after
        && !staged_present
        && (step.before.is_none() || stash_present)
    {
        return Ok(StepState::Done);
    }
    if step.after.is_none() && target.is_none() && (step.before.is_none() || stash_present) {
        return Ok(StepState::Done);
    }
    if step.before.is_some() && target == step.before {
        return Ok(StepState::NotStarted);
    }
    if target.is_none() && staged_present {
        if step.before.is_none() {
            return Ok(StepState::NotStarted);
        }
        if stash_present {
            return Ok(StepState::Halfway);
        }
    }
    Ok(StepState::Diverged)
}

/// 撤回要把旧文件放回目标位置，但目标此刻被非空目录（或含链接的目录）占着，不能覆写。
pub(crate) async fn target_blocked_by_dir(
    cx: &StepContext<'_>,
    step: &JournalStep,
) -> Result<bool> {
    if step.before.is_none() {
        return Ok(false);
    }
    let target = cx.target_path(step);
    match tokio::fs::symlink_metadata(&target).await {
        Ok(meta) if !meta.file_type().is_symlink() && meta.is_dir() => {
            Ok(collect_empty_dirs(&target).await?.is_none())
        }
        Ok(_) => Ok(false),
        Err(err) if is_missing(&err) => Ok(false),
        Err(source) => Err(petalfall_base::Error::Io {
            path: target,
            source,
        }
        .into()),
    }
}

/// 目标有旧文件、备份处还空着时把旧文件改名进备份；目标空着时把新文件改名进来。
pub async fn forward(cx: &StepContext<'_>, step: &JournalStep) -> Result<()> {
    guard_parents(cx, step).await?;
    let target = cx.target_path(step);
    if step.before.is_some() {
        let stash = cx.meta_path(required(&step.stash, "stash", cx)?);
        if exists(&target).await? && !exists(&stash).await? {
            create_parent(&stash).await?;
            rename(&target, &stash).await?;
        }
    }
    if step.after.is_some() {
        let staged = cx.meta_path(required(&step.staged, "staged", cx)?);
        if !exists(&target).await? {
            create_parent(&target).await?;
            rename(&staged, &target).await?;
        }
    }
    Ok(())
}

/// 目标此刻是新文件时改名回暂存处；旧文件还在备份里、目标空着（或只剩后续步骤留下的空目录）时改名回目标。
pub async fn backward(cx: &StepContext<'_>, step: &JournalStep) -> Result<()> {
    guard_parents(cx, step).await?;
    let target = cx.target_path(step);
    if step.after.is_some() {
        let staged = cx.meta_path(required(&step.staged, "staged", cx)?);
        let can_restore_before = match &step.before {
            None => true,
            Some(_) => exists(&cx.meta_path(required(&step.stash, "stash", cx)?)).await?,
        };
        // 前后字节相同时，已经撤回的步骤目标仍等于 after；只有暂存尚未移回且能还原旧文件时才迁出。
        if !exists(&staged).await?
            && can_restore_before
            && matches!(inspect_target(&target).await?, Target::File(mark) if step.after.as_ref() == Some(&mark))
        {
            create_parent(&staged).await?;
            rename(&target, &staged).await?;
        }
    }
    if step.before.is_some() {
        let stash = cx.meta_path(required(&step.stash, "stash", cx)?);
        if exists(&stash).await? {
            if matches!(
                tokio::fs::symlink_metadata(&target).await,
                Ok(meta) if !meta.file_type().is_symlink() && meta.is_dir()
            ) {
                remove_empty_dir_tree(&target).await?;
            }
            if !exists(&target).await? {
                create_parent(&target).await?;
                rename(&stash, &target).await?;
            }
        }
    }
    Ok(())
}

/// 目标在实例目录之下的各级父目录里有联接或符号链接时停下：改名会穿过它写到实例以外的地方。
async fn guard_parents(cx: &StepContext<'_>, step: &JournalStep) -> Result<()> {
    if step.target == INSTANCE_JSON_TARGET {
        // 版本 JSON 直接在实例目录里，没有实例目录之下的父目录。
        return Ok(());
    }
    let target = SafeRelativePath::new(step.target.as_str()).map_err(|err| {
        malformed(
            cx,
            &format!("落点 {} 不是安全的相对路径：{err}", step.target),
        )
    })?;
    let Some((parent, _)) = target.as_str().rsplit_once('/') else {
        return Ok(());
    };
    let parent = SafeRelativePath::new(parent)
        .map_err(|err| malformed(cx, &format!("落点 {} 的上级目录不合法：{err}", step.target)))?;
    match first_link_level(cx.version_dir, &parent).await? {
        Some(level) => Err(SyncError::AliasInPath {
            path: join_segments(cx.version_dir.to_path_buf(), &level),
        }
        .into()),
        None => Ok(()),
    }
}

/// 日志里换文件的一步缺了备份或暂存位置：日志本身坏了，照读不懂报。
fn required<'s>(value: &'s Option<String>, field: &str, cx: &StepContext<'_>) -> Result<&'s str> {
    value
        .as_deref()
        .ok_or_else(|| malformed(cx, &format!("有一步缺少 {field}")))
}

fn malformed(cx: &StepContext<'_>, reason: &str) -> CoreError {
    CoreError::JsonFileInvalid {
        path: meta_dir(cx.version_dir).join(SYNC_JOURNAL_FILE),
        source: <serde_json::Error as serde::de::Error>::custom(reason),
    }
}

fn join_segments(base: PathBuf, relative: &str) -> PathBuf {
    relative
        .split('/')
        .fold(base, |path, segment| path.join(segment))
}

enum Target {
    Missing,
    File(FileMark),
    Dir,
    Link,
}

fn is_missing(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
    )
}

async fn inspect_target(path: &Path) -> Result<Target> {
    let meta = match tokio::fs::symlink_metadata(path).await {
        Ok(meta) => meta,
        Err(err) if is_missing(&err) => return Ok(Target::Missing),
        Err(source) => {
            return Err(petalfall_base::Error::Io {
                path: path.to_owned(),
                source,
            }
            .into());
        }
    };
    let kind = meta.file_type();
    if kind.is_symlink() {
        return Ok(Target::Link);
    }
    if kind.is_dir() {
        return Ok(Target::Dir);
    }
    let sha1 = petalfall_base::fs::sha1_hex(path).await?;
    Ok(Target::File(FileMark {
        sha1,
        size: meta.len(),
    }))
}

/// 收集目录下全部空子目录（父在前、子在后）；遇到任何文件或链接返回 None。
async fn collect_empty_dirs(root: &Path) -> Result<Option<Vec<PathBuf>>> {
    let mut stack = vec![root.to_path_buf()];
    let mut dirs = Vec::new();
    while let Some(dir) = stack.pop() {
        let meta = tokio::fs::symlink_metadata(&dir).await.map_err(|source| {
            petalfall_base::Error::Io {
                path: dir.clone(),
                source,
            }
        })?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Ok(None);
        }
        dirs.push(dir.clone());
        let mut reader =
            tokio::fs::read_dir(&dir)
                .await
                .map_err(|source| petalfall_base::Error::Io {
                    path: dir.clone(),
                    source,
                })?;
        while let Some(entry) =
            reader
                .next_entry()
                .await
                .map_err(|source| petalfall_base::Error::Io {
                    path: dir.clone(),
                    source,
                })?
        {
            let file_type =
                entry
                    .file_type()
                    .await
                    .map_err(|source| petalfall_base::Error::Io {
                        path: entry.path(),
                        source,
                    })?;
            if file_type.is_symlink() || !file_type.is_dir() {
                return Ok(None);
            }
            stack.push(entry.path());
        }
    }
    Ok(Some(dirs))
}

/// 自底向上仅用 `remove_dir` 移除空目录树，确保不会删除非空内容或穿越链接。
async fn remove_empty_dir_tree(root: &Path) -> Result<bool> {
    let Some(dirs) = collect_empty_dirs(root).await? else {
        return Ok(false);
    };
    for dir in dirs.into_iter().rev() {
        tokio::fs::remove_dir(&dir)
            .await
            .map_err(|source| petalfall_base::Error::Io { path: dir, source })?;
    }
    Ok(true)
}

/// 不跟随链接地看这个位置上有没有东西。
async fn exists(path: &Path) -> Result<bool> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(_) => Ok(true),
        Err(err) if is_missing(&err) => Ok(false),
        Err(source) => Err(petalfall_base::Error::Io {
            path: path.to_owned(),
            source,
        }
        .into()),
    }
}

async fn create_parent(path: &Path) -> Result<()> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    tokio::fs::create_dir_all(parent).await.map_err(|source| {
        petalfall_base::Error::Io {
            path: parent.to_owned(),
            source,
        }
        .into()
    })
}

async fn rename(from: &Path, to: &Path) -> Result<()> {
    tokio::fs::rename(from, to).await.map_err(|source| {
        petalfall_base::Error::Io {
            path: from.to_owned(),
            source,
        }
        .into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    use crate::pack_sync::hash::{FileMark, mark_bytes};

    fn mark(bytes: &[u8]) -> Option<FileMark> {
        Some(mark_bytes(bytes))
    }

    struct Fixture {
        _temp: tempfile::TempDir,
        version_dir: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let version_dir = temp.path().join("versions").join("Pack");
            std::fs::create_dir_all(&version_dir).unwrap();
            Self {
                _temp: temp,
                version_dir,
            }
        }

        fn cx(&self) -> StepContext<'_> {
            StepContext {
                version_dir: &self.version_dir,
                instance_name: "Pack",
            }
        }

        fn write(&self, path: &Path, bytes: &[u8]) {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }

        fn read(&self, path: &Path) -> Option<Vec<u8>> {
            std::fs::read(path).ok()
        }
    }

    fn step(target: &str, before: Option<&[u8]>, after: Option<&[u8]>) -> JournalStep {
        JournalStep {
            target: target.into(),
            before: before.and_then(mark),
            after: after.and_then(mark),
            stash: before.map(|_| "sync-backups/u1-pack/blobs/0.bak".to_owned()),
            staged: after.map(|_| "sync-staging/v2-abcdef12/files/0011223344556677.bin".to_owned()),
            extra: BTreeMap::new(),
        }
    }

    #[test]
    fn paths_resolve_under_the_instance_and_meta_dirs() {
        let fx = Fixture::new();
        let cx = fx.cx();
        assert_eq!(
            cx.target_path(&step("mods/a.jar", None, Some(b"x"))),
            fx.version_dir.join("mods").join("a.jar")
        );
        assert_eq!(
            cx.target_path(&step(INSTANCE_JSON_TARGET, None, Some(b"x"))),
            fx.version_dir.join("Pack.json")
        );
        assert_eq!(
            cx.meta_path("sync-backups/u1-pack/blobs/0.bak"),
            fx.version_dir
                .join(".petalfall")
                .join("sync-backups")
                .join("u1-pack")
                .join("blobs")
                .join("0.bak")
        );
    }

    #[tokio::test]
    async fn replace_goes_forward_and_back_through_every_state() {
        let fx = Fixture::new();
        let cx = fx.cx();
        let s = step("mods/a.jar", Some(b"old"), Some(b"new"));
        let target = cx.target_path(&s);
        let stash = cx.meta_path(s.stash.as_deref().unwrap());
        let staged = cx.meta_path(s.staged.as_deref().unwrap());
        fx.write(&target, b"old");
        fx.write(&staged, b"new");

        assert_eq!(step_state(&cx, &s).await.unwrap(), StepState::NotStarted);
        forward(&cx, &s).await.unwrap();
        assert_eq!(fx.read(&target).as_deref(), Some(&b"new"[..]));
        assert_eq!(fx.read(&stash).as_deref(), Some(&b"old"[..]));
        assert_eq!(fx.read(&staged), None);
        assert_eq!(step_state(&cx, &s).await.unwrap(), StepState::Done);
        // 重入：已经做完的一步什么都不动。
        forward(&cx, &s).await.unwrap();
        assert_eq!(fx.read(&target).as_deref(), Some(&b"new"[..]));
        assert_eq!(fx.read(&stash).as_deref(), Some(&b"old"[..]));

        backward(&cx, &s).await.unwrap();
        assert_eq!(fx.read(&target).as_deref(), Some(&b"old"[..]));
        assert_eq!(fx.read(&staged).as_deref(), Some(&b"new"[..]));
        assert_eq!(fx.read(&stash), None);
        assert_eq!(step_state(&cx, &s).await.unwrap(), StepState::NotStarted);
        backward(&cx, &s).await.unwrap();
        assert_eq!(fx.read(&target).as_deref(), Some(&b"old"[..]));
    }

    #[tokio::test]
    async fn a_replace_cut_between_its_two_renames_can_finish_either_way() {
        let fx = Fixture::new();
        let cx = fx.cx();
        let s = step("config/a.json", Some(b"old"), Some(b"new"));
        let target = cx.target_path(&s);
        let stash = cx.meta_path(s.stash.as_deref().unwrap());
        let staged = cx.meta_path(s.staged.as_deref().unwrap());
        // 旧文件已进备份，新文件还在暂存处。
        fx.write(&stash, b"old");
        fx.write(&staged, b"new");

        assert_eq!(step_state(&cx, &s).await.unwrap(), StepState::Halfway);
        backward(&cx, &s).await.unwrap();
        assert_eq!(fx.read(&target).as_deref(), Some(&b"old"[..]));
        assert_eq!(fx.read(&stash), None);

        std::fs::remove_file(&target).unwrap();
        fx.write(&stash, b"old");
        assert_eq!(step_state(&cx, &s).await.unwrap(), StepState::Halfway);
        forward(&cx, &s).await.unwrap();
        assert_eq!(fx.read(&target).as_deref(), Some(&b"new"[..]));
        assert_eq!(fx.read(&stash).as_deref(), Some(&b"old"[..]));
    }

    #[tokio::test]
    async fn add_and_remove_steps() {
        let fx = Fixture::new();
        let cx = fx.cx();
        let add = step("kubejs/a.js", None, Some(b"new"));
        let staged = cx.meta_path(add.staged.as_deref().unwrap());
        fx.write(&staged, b"new");
        assert_eq!(step_state(&cx, &add).await.unwrap(), StepState::NotStarted);
        forward(&cx, &add).await.unwrap();
        assert_eq!(fx.read(&cx.target_path(&add)).as_deref(), Some(&b"new"[..]));
        assert_eq!(step_state(&cx, &add).await.unwrap(), StepState::Done);

        let remove = step("mods/old.jar", Some(b"old"), None);
        let target = cx.target_path(&remove);
        fx.write(&target, b"old");
        assert_eq!(
            step_state(&cx, &remove).await.unwrap(),
            StepState::NotStarted
        );
        forward(&cx, &remove).await.unwrap();
        assert_eq!(fx.read(&target), None);
        assert_eq!(step_state(&cx, &remove).await.unwrap(), StepState::Done);
        backward(&cx, &remove).await.unwrap();
        assert_eq!(fx.read(&target).as_deref(), Some(&b"old"[..]));
    }

    #[tokio::test]
    async fn a_file_changed_by_the_player_has_diverged() {
        let fx = Fixture::new();
        let cx = fx.cx();
        let s = step("config/a.json", Some(b"old"), Some(b"new"));
        fx.write(&cx.target_path(&s), b"edited");
        assert_eq!(step_state(&cx, &s).await.unwrap(), StepState::Diverged);
    }

    #[tokio::test]
    async fn the_instance_json_target_uses_the_current_instance_name() {
        let fx = Fixture::new();
        let cx = fx.cx();
        let s = step(INSTANCE_JSON_TARGET, Some(b"{}"), Some(b"{\"id\":1}"));
        fx.write(&fx.version_dir.join("Pack.json"), b"{}");
        fx.write(&cx.meta_path(s.staged.as_deref().unwrap()), b"{\"id\":1}");
        forward(&cx, &s).await.unwrap();
        assert_eq!(
            fx.read(&fx.version_dir.join("Pack.json")).as_deref(),
            Some(&b"{\"id\":1}"[..])
        );
    }

    #[tokio::test]
    async fn a_step_missing_its_stash_is_a_broken_journal() {
        let fx = Fixture::new();
        let cx = fx.cx();
        let mut s = step("mods/a.jar", Some(b"old"), None);
        s.stash = None;
        fx.write(&cx.target_path(&s), b"old");
        assert!(matches!(
            forward(&cx, &s).await,
            Err(CoreError::JsonFileInvalid { path, .. }) if path.ends_with(SYNC_JOURNAL_FILE)
        ));
        assert_eq!(fx.read(&cx.target_path(&s)).as_deref(), Some(&b"old"[..]));
    }

    #[tokio::test]
    async fn replace_with_identical_bytes_stays_not_started_and_is_reentrant() {
        let fx = Fixture::new();
        let cx = fx.cx();
        let s = step("kubejs/server_scripts/fix.js", Some(b"same"), Some(b"same"));
        let target = cx.target_path(&s);
        let stash = cx.meta_path(s.stash.as_deref().unwrap());
        let staged = cx.meta_path(s.staged.as_deref().unwrap());
        fx.write(&target, b"same");
        fx.write(&staged, b"same");

        assert_eq!(step_state(&cx, &s).await.unwrap(), StepState::NotStarted);
        // 还没执行过的步骤走撤回不会把原文件移走。
        backward(&cx, &s).await.unwrap();
        assert_eq!(fx.read(&target).as_deref(), Some(&b"same"[..]));
        assert_eq!(fx.read(&staged).as_deref(), Some(&b"same"[..]));
        assert_eq!(fx.read(&stash), None);

        forward(&cx, &s).await.unwrap();
        assert_eq!(fx.read(&target).as_deref(), Some(&b"same"[..]));
        assert_eq!(fx.read(&stash).as_deref(), Some(&b"same"[..]));
        assert_eq!(fx.read(&staged), None);
        assert_eq!(step_state(&cx, &s).await.unwrap(), StepState::Done);
        forward(&cx, &s).await.unwrap();
        assert_eq!(fx.read(&target).as_deref(), Some(&b"same"[..]));
        assert_eq!(fx.read(&stash).as_deref(), Some(&b"same"[..]));

        backward(&cx, &s).await.unwrap();
        assert_eq!(fx.read(&target).as_deref(), Some(&b"same"[..]));
        assert_eq!(fx.read(&staged).as_deref(), Some(&b"same"[..]));
        assert_eq!(fx.read(&stash), None);
        assert_eq!(step_state(&cx, &s).await.unwrap(), StepState::NotStarted);
        // 再次撤回仍保持原文件不动。
        backward(&cx, &s).await.unwrap();
        assert_eq!(fx.read(&target).as_deref(), Some(&b"same"[..]));
        assert_eq!(fx.read(&staged).as_deref(), Some(&b"same"[..]));
    }

    #[tokio::test]
    async fn a_directory_at_a_removed_target_is_done_only_when_stashed_and_diverged_for_placements()
    {
        let fx = Fixture::new();
        let cx = fx.cx();

        let remove = step("config/foo", Some(b"old"), None);
        let dir = cx.target_path(&remove);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        // 旧文件还没进备份，目标却成了目录：偏离。
        assert_eq!(step_state(&cx, &remove).await.unwrap(), StepState::Diverged);
        // 旧文件已进备份，后续步骤建出了同名目录：删除一步算已完成。
        fx.write(&cx.meta_path(remove.stash.as_deref().unwrap()), b"old");
        assert_eq!(step_state(&cx, &remove).await.unwrap(), StepState::Done);

        // 新增或替换步骤的目标成了目录时判为偏离，不报 IO 错误。
        let add = step("config/foo", None, Some(b"new"));
        assert_eq!(step_state(&cx, &add).await.unwrap(), StepState::Diverged);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_junction_above_the_target_stops_the_step() {
        let fx = Fixture::new();
        let cx = fx.cx();
        let elsewhere = fx._temp.path().join("shared-config");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(fx.version_dir.join("config"))
            .arg(&elsewhere)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        let s = step("config/a.json", None, Some(b"new"));
        fx.write(&cx.meta_path(s.staged.as_deref().unwrap()), b"new");
        let err = forward(&cx, &s).await.unwrap_err();
        assert!(matches!(
            err,
            CoreError::PackSync(SyncError::AliasInPath { ref path }) if *path == fx.version_dir.join("config")
        ));
        assert!(std::fs::read_dir(&elsewhere).unwrap().next().is_none());
    }
}
