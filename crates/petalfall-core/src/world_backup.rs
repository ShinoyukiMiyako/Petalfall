//! 存档备份的门面：备份、列出、恢复、删除、导出，找回已不在的存档或别处留下的备份，退出游戏后的自动备份，
//! 以及实例改名时把备份带过去。
//!
//! 文件操作在 [`petalfall_instance::world_backup`]，这里负责按实例解析存档的作用域与路径、进程内互斥、
//! 进度事件与取消。快照之间共享两类锁，写法与下载引擎按目标路径加锁相同：按存档的备份目录加的锁在
//! 整个备份、恢复、导出、删除期间持有；备份根锁在清单读改写、清理与改名搬运期间持有，同时要两把时
//! 先存档锁后根锁；从别处找回要两把存档锁，按固定次序拿（[`acquire_worlds`]）。不隔离的实例共用同一份存档，
//! 两个实例同时操作它时就靠这两把锁排队。等锁期间响应取消。导出已有的备份只在核对清单、打开文件时占这两把锁，
//! 复制期间都不占。

use std::collections::{BTreeMap, HashSet};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use petalfall_base::PathLocks;
use petalfall_download::CancellationToken;
use petalfall_instance::{
    BackupArgumentProblem, BackupEntry, BackupKind, BackupLayout, Disposer, PackProgress,
    PackedWorld, RESTORE_SUFFIX, ResolvedIsolation, RetentionPolicy, WorldScope, commit_restore,
    is_backup_file_name, is_safe_instance_id, merge_scope_dir, pack_world, place_restored,
    plan_prune, read_backup_index, remove_partial_backups, scan_backup_indices,
    scope_backup_indices, stage_restore, stored_worlds, world_in_use, write_backup_index,
};
use tokio::sync::OwnedMutexGuard;

use crate::InstanceError;
use crate::config::WorldBackupSettings;
use crate::data_format::GuardMode;
use crate::error::{CoreError, Result};
use crate::event::{CoreEvent, DownloadProgress, EventSink, InstallPhase, emit};
use crate::facade::Petalfall;
use crate::instance_install::PhaseAnnouncer;

/// 字节进度事件的最小间隔，与下载进度的节流一致。
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
/// 复制压缩包的块大小，也是检查取消的粒度：每秒只写得进 1 MB 的网络盘上，取消也能在 1 秒内生效。
const EXPORT_CHUNK: usize = 256 * 1024;
const GIB: u64 = 1024 * 1024 * 1024;

/// 一份备份。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldBackup {
    pub file: String,
    pub kind: BackupKind,
    /// Unix 毫秒。
    pub created_at: u64,
    pub size_bytes: u64,
    /// 备份时 level.dat 里的存档名。
    pub level_name: Option<String>,
}

impl From<BackupEntry> for WorldBackup {
    fn from(entry: BackupEntry) -> Self {
        Self {
            file: entry.file,
            kind: entry.kind,
            created_at: entry.created_at,
            size_bytes: entry.size_bytes,
            level_name: entry.level_name,
        }
    }
}

/// 一个存档的全部备份。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldBackupList {
    pub world: String,
    pub scope: WorldScope,
    /// 这个存档的备份目录。
    pub dir: PathBuf,
    /// 按 `created_at` 倒序。
    pub backups: Vec<WorldBackup>,
    pub total_bytes: u64,
}

/// 一个能从备份找回的存档：本实例里已经不在的，或者别处留下的。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoverableWorld {
    pub world: String,
    /// 备份归在哪份存档名下，找回时原样传给 [`Petalfall::recover_world`]。
    pub source: WorldScope,
    /// 来自这个实例此刻用的那份存档，存档文件夹已经不在；为 `false` 时来自别的实例或共用存档。
    pub missing: bool,
    /// 来源是隔离实例、而这个实例已经不在当前游戏目录里。
    pub instance_deleted: bool,
    /// 按 `created_at` 倒序，至少一份。
    pub backups: Vec<WorldBackup>,
    pub total_bytes: u64,
}

/// 一个实例能找回的全部存档。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecoverableWorlds {
    /// 本实例里已经不在的在前，两组各按最近一份备份的时刻从新到旧。
    pub worlds: Vec<RecoverableWorld>,
    /// 清单读不懂、没能列出的存档备份目录。
    pub unreadable: Vec<PathBuf>,
}

/// 当前游戏目录下各来源的备份，同名存档按来源分开。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllWorldBackups {
    pub backups_dir: PathBuf,
    pub worlds: Vec<SourceWorldBackups>,
    pub unreadable: Vec<PathBuf>,
}

/// 一个来源名下的一个存档，备份按创建时间倒序排列。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceWorldBackups {
    pub world: String,
    pub source: WorldScope,
    /// 共用存档不依赖实例，始终为真。
    pub source_exists: bool,
    pub backups: Vec<WorldBackup>,
    pub total_bytes: u64,
}

/// 一次备份的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupOutcome {
    pub backup: WorldBackup,
    /// 这次顺带清理掉的旧备份份数。
    pub pruned: u32,
}

/// 一次恢复的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreOutcome {
    /// 恢复出的存档文件夹名；从别处找回又撞上同名存档时与备份的存档名不同。
    pub world: String,
    /// 原来的存档是否被移进了回收站（恢复前这个存档文件夹不在，或是从别处找回时为 `false`）。
    pub previous_in_recycle_bin: bool,
}

/// 一次导出的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportOutcome {
    pub path: PathBuf,
    pub size_bytes: u64,
}

/// 退出游戏后自动备份的结果。某个存档失败不影响其余存档。
#[derive(Debug, Default)]
pub struct AutoBackupOutcome {
    pub backed_up: Vec<String>,
    pub failed: Vec<(String, CoreError)>,
}

/// 存档在磁盘上的几处位置。
pub(crate) struct WorldPaths {
    pub(crate) scope: WorldScope,
    pub(crate) saves_dir: PathBuf,
    pub(crate) world_dir: PathBuf,
    pub(crate) backup_dir: PathBuf,
}

impl Petalfall {
    /// 存档的归属：实例隔离时是它自己的，否则是不隔离的实例共用的 `.minecraft/saves`。
    pub async fn world_scope(&self, id: &str) -> Result<WorldScope> {
        Ok(scope_of(id, &self.resolve_working_dir(id).await?))
    }

    /// 备份一个存档。存档文件夹不在报 [`CoreError::WorldNotFound`]，正被游戏打开报
    /// `Instance(WorldInUse)`。写进清单之后，自动备份开着时按保留策略清理旧备份，清理不掉（包括别的存档的清单
    /// 读不懂）只发一条告警，下次再试：这份备份已经成了，不能因为清理报失败。
    ///
    /// 动手之前先以「使用」方式核对当前游戏目录的数据格式记号：目录被更新的落樱用过、记号读不懂时报错，什么都不写。
    /// 任务重试、列实例被拒后还留着的旧列表都能不经列实例直接调到这里，所以不靠调用方先核对。退出游戏后的自动备份
    /// 也经这里，被拒时每个存档各记一条失败。
    pub async fn backup_world(
        &self,
        id: &str,
        world: &str,
        kind: BackupKind,
        events: Option<&EventSink>,
    ) -> Result<BackupOutcome> {
        self.guard_game_dir(GuardMode::Use).await?;
        let paths = self.world_paths(id, world).await?;
        ensure_world_exists(id, world, &paths.world_dir).await?;
        let _world = acquire(&WORLD_LOCKS, &paths.backup_dir, self.cancel_token()).await?;
        ensure_not_in_use(&paths.world_dir).await?;

        let root = self.backup_layout().root().to_path_buf();
        // 打包前先确认自己的清单读得懂：打完包才发现记不进清单，备份就成了没人认领的文件。
        read_backup_index(&paths.backup_dir).await?;
        let dir = paths.backup_dir.clone();
        blocking(move || remove_partial_backups(&dir)).await?;

        let index = read_backup_index(&paths.backup_dir).await?;
        let mut created_at = now_millis()?;
        let mut file = kind.file_name(created_at);
        while index.find(&file).is_some() || path_exists(&paths.backup_dir.join(&file)).await? {
            created_at += 1;
            file = kind.file_name(created_at);
        }
        let level_name = read_level_name(&paths.world_dir).await;
        emit(events, CoreEvent::stage(format!("正在打包「{world}」")));
        let zip = paths.backup_dir.join(&file);
        let packed = self.pack(&paths.world_dir, &zip, events).await?;
        let entry = BackupEntry {
            file,
            kind,
            created_at,
            size_bytes: packed.size_bytes,
            level_name,
        };

        let _root = acquire(&ROOT_LOCKS, &root, None).await?;
        let mut index = read_backup_index(&paths.backup_dir).await?;
        index.entries.push(entry.clone());
        if let Err(err) = write_backup_index(&paths.backup_dir, &index).await {
            // 记不进清单的 zip 列不出来也清理不到，删掉它，照实报错。
            if let Err(cleanup) = tokio::fs::remove_file(&zip).await {
                tracing::warn!(path = %zip.display(), error = %cleanup, "清单没写成，删除刚打好的备份也失败");
            }
            return Err(err.into());
        }
        // 保留策略只管自动备份：自动备份关着时设置页把两项保留设置一起禁用、写明不会清理，
        // 手动备份不能借机删掉玩家以前的自动备份。
        let pruned = if self.config().world_backup.auto {
            match self
                .prune(&root, Some((&paths.backup_dir, &entry.file)), events)
                .await
            {
                Ok(pruned) => pruned,
                Err(err) => {
                    tracing::error!(error = %err, "按保留策略清理旧的存档备份失败");
                    emit(
                        events,
                        CoreEvent::warning(format!(
                            "本次未能清理旧的自动备份，将在下次备份时重试：{err}"
                        )),
                    );
                    0
                }
            }
        } else {
            0
        };
        Ok(BackupOutcome {
            backup: entry.into(),
            pruned,
        })
    }

    /// 列出一个存档的备份，按时间倒序。存档文件夹已经不在了也照常列出。
    pub async fn list_world_backups(&self, id: &str, world: &str) -> Result<WorldBackupList> {
        let paths = self.world_paths(id, world).await?;
        let index = read_backup_index(&paths.backup_dir).await?;
        let (backups, total_bytes) = newest_first(index.entries);
        Ok(WorldBackupList {
            world: world.to_owned(),
            scope: paths.scope,
            dir: paths.backup_dir,
            backups,
            total_bytes,
        })
    }

    /// 设置页不依赖当前实例，空游戏目录也交回备份根路径。
    pub async fn list_all_world_backups(&self) -> Result<AllWorldBackups> {
        let mut found = AllWorldBackups {
            backups_dir: self.world_backups_root(),
            worlds: Vec::new(),
            unreadable: Vec::new(),
        };
        if self.guard_game_dir(GuardMode::Use).await? == crate::data_format::GameDirCheck::Absent {
            return Ok(found);
        }
        if !check_backup_path(&found.backups_dir, &found.backups_dir, false).await? {
            return Ok(found);
        }
        let mut scan = petalfall_instance::discover_versions(self.game_dir()).await?;
        crate::instances::hide_base_versions(self.game_dir(), &mut scan).await;
        let ids: HashSet<_> = scan
            .versions
            .iter()
            .map(|v| v.id.to_lowercase())
            .chain(scan.broken.iter().map(|v| v.id.to_lowercase()))
            .collect();
        for stored in stored_worlds(&found.backups_dir).await? {
            let index = match stored.index {
                Ok(index) => index,
                Err(err) => {
                    tracing::error!(dir = %stored.dir.display(), error = %err, "存档备份清单读不懂，没有列出这个存档");
                    found.unreadable.push(stored.dir);
                    continue;
                }
            };
            if index.entries.is_empty() {
                continue;
            }
            let source_exists = match &stored.scope {
                WorldScope::Instance(id) => ids.contains(&id.to_lowercase()),
                WorldScope::Shared => true,
            };
            let (backups, total_bytes) = newest_first(index.entries);
            found.worlds.push(SourceWorldBackups {
                world: stored.world,
                source: stored.scope,
                source_exists,
                backups,
                total_bytes,
            });
        }
        found
            .worlds
            .sort_by_key(|w| std::cmp::Reverse(w.backups[0].created_at));
        Ok(found)
    }

    /// 只在玩家要求打开文件夹时建目录，浏览列表不建空目录。
    pub async fn ensure_world_backups_dir(&self) -> Result<PathBuf> {
        if self.guard_game_dir(GuardMode::Use).await? == crate::data_format::GameDirCheck::Absent {
            crate::folders::ensure_game_dir(self.game_dir()).await?;
            self.guard_game_dir(GuardMode::Use).await?;
        }
        let root = self.world_backups_root();
        check_backup_path(&root, &root, false).await?;
        tokio::fs::create_dir_all(&root)
            .await
            .map_err(|source| petalfall_base::Error::Io {
                path: root.clone(),
                source,
            })?;
        Ok(root)
    }

    /// 实例 `id` 能从备份找回的全部存档：它自己的存档里文件夹已经不在的，加上别的实例（含已经删除的）与共用存档
    /// 名下的。还在的存档不列，它们的备份经 [`Petalfall::list_world_backups`] 看。清单读不懂的存档记进
    /// `unreadable` 并记日志，不拦住其余的。
    pub async fn recoverable_worlds(&self, id: &str) -> Result<RecoverableWorlds> {
        let resolved = self.resolve_working_dir(id).await?;
        let own = scope_of(id, &resolved);
        let saves_dir = resolved.working_dir.join("saves");
        let mut found = RecoverableWorlds::default();
        for stored in stored_worlds(self.backup_layout().root()).await? {
            let index = match stored.index {
                Ok(index) => index,
                Err(err) => {
                    tracing::error!(dir = %stored.dir.display(), error = %err, "存档备份清单读不懂，没有列出这个存档");
                    found.unreadable.push(stored.dir);
                    continue;
                }
            };
            let missing = same_scope(&stored.scope, &own);
            if index.entries.is_empty()
                || (missing && path_exists(&saves_dir.join(&stored.world)).await?)
            {
                continue;
            }
            let instance_deleted = match &stored.scope {
                WorldScope::Instance(source) => {
                    !path_exists(&self.layout().version_dir(source)).await?
                }
                WorldScope::Shared => false,
            };
            let (backups, total_bytes) = newest_first(index.entries);
            found.worlds.push(RecoverableWorld {
                world: stored.world,
                source: stored.scope,
                missing,
                instance_deleted,
                backups,
                total_bytes,
            });
        }
        found.worlds.sort_by(|a, b| {
            b.missing
                .cmp(&a.missing)
                .then_with(|| b.backups[0].created_at.cmp(&a.backups[0].created_at))
        });
        Ok(found)
    }

    /// 用一份备份替换现在的存档：先解到同级临时目录并确认 level.dat 可读，再把现在的存档交给 `disposer`
    /// （生产是回收站），最后把临时目录改名就位。`file` 必须是清单里登记过的名字，不在清单里或盘上已经
    /// 没有时报 [`CoreError::WorldBackupNotFound`]。任何一步失败，现在的存档都原样不动。
    ///
    /// 步骤表固定为校验（[`InstallPhase::RestoreVerify`]）、解压（[`InstallPhase::RestoreExtract`]）、就位
    /// （[`InstallPhase::RestoreCommit`]）三步；找不到备份、存档正被游戏打开这类动手前就拒绝的情况一步都不报。
    /// 校验只查得出条目名与目录结构的问题；数据损坏、没有 level.dat 或读不懂要解出来才知道，这样的备份报到
    /// 解压这一步才失败。现在的存档不在时没有东西要移走，但解好的目录仍要改名就位，就位这一步照报；解完发现
    /// 已取消就不报它。
    ///
    /// 动手之前先核对当前游戏目录的数据格式记号，同 [`Petalfall::backup_world`]。
    pub async fn restore_world_backup(
        &self,
        id: &str,
        world: &str,
        file: &str,
        disposer: impl Disposer + 'static,
        events: Option<&EventSink>,
    ) -> Result<RestoreOutcome> {
        self.guard_game_dir(GuardMode::Use).await?;
        let paths = self.world_paths(id, world).await?;
        check_backup_file(file)?;
        let _world = acquire(&WORLD_LOCKS, &paths.backup_dir, self.cancel_token()).await?;
        let index = read_backup_index(&paths.backup_dir).await?;
        let zip = paths.backup_dir.join(file);
        if index.find(file).is_none() || !path_exists(&zip).await? {
            return Err(backup_not_found(id, world, file));
        }
        ensure_not_in_use(&paths.world_dir).await?;

        let staged = self
            .stage_backup(zip, &paths.saves_dir, world, events)
            .await?;
        if path_exists(&paths.world_dir).await? {
            emit(events, CoreEvent::stage("正在将当前存档移至回收站"));
        }
        let world_dir = paths.world_dir.clone();
        tracing::info!(id, world, file, "恢复存档备份");
        let previous = blocking(move || commit_restore(&staged, &world_dir, &disposer)).await?;
        Ok(RestoreOutcome {
            world: world.to_owned(),
            previous_in_recycle_bin: previous,
        })
    }

    /// 把 `source` 名下存档 `world` 的一份备份恢复成实例 `id` 的新存档，从不替换已有的存档：实例里已有同名存档
    /// 文件夹时另起名字（[`place_restored`]），实际的名字在结果里。同名不代表是同一个存档，各实例的第一个世界
    /// 常常都叫 New World。
    ///
    /// 步骤表、取消与失败的处理同 [`Petalfall::restore_world_backup`]；`file` 不在 `source` 名下的清单里或盘上
    /// 已经没有时报 [`CoreError::WorldBackupNotFound`]。动手之前同样先核对当前游戏目录的数据格式记号。
    pub async fn recover_world(
        &self,
        id: &str,
        source: &WorldScope,
        world: &str,
        file: &str,
        events: Option<&EventSink>,
    ) -> Result<RestoreOutcome> {
        self.guard_game_dir(GuardMode::Use).await?;
        let paths = self.world_paths(id, world).await?;
        check_backup_file(file)?;
        if let WorldScope::Instance(source) = source {
            check_instance_id(source)?;
        }
        let source_dir = self.backup_layout().world_dir(source, world);
        // 解压用的临时目录按存档名放在这个实例的 saves 下，与恢复同一存档的共用一把锁。
        let _worlds = acquire_worlds([&source_dir, &paths.backup_dir], self.cancel_token()).await?;
        let index = read_backup_index(&source_dir).await?;
        let zip = source_dir.join(file);
        if index.find(file).is_none() || !path_exists(&zip).await? {
            let owner = match source {
                WorldScope::Instance(source) => source,
                WorldScope::Shared => id,
            };
            return Err(backup_not_found(owner, world, file));
        }
        let staged = self
            .stage_backup(zip, &paths.saves_dir, world, events)
            .await?;
        tracing::info!(id, ?source, world, file, "从备份找回存档");
        let (saves, name) = (paths.saves_dir, world.to_owned());
        let placed = blocking(move || place_restored(&staged, &saves, &name)).await?;
        Ok(RestoreOutcome {
            world: placed,
            previous_in_recycle_bin: false,
        })
    }

    /// 恢复的前两步：校验 `zip`，解到 `saves_dir` 下的临时目录，返回它。返回时已报到就位这一步，调用方接着换上；
    /// 取消、报乱了步骤与解压失败时丢掉解好的副本。
    async fn stage_backup(
        &self,
        zip: PathBuf,
        saves_dir: &Path,
        world: &str,
        events: Option<&EventSink>,
    ) -> Result<PathBuf> {
        let announcer = Arc::new(PhaseAnnouncer::new(
            events,
            vec![
                InstallPhase::RestoreVerify,
                InstallPhase::RestoreExtract,
                InstallPhase::RestoreCommit,
            ],
        ));
        announcer.enter(InstallPhase::RestoreVerify);
        emit(events, CoreEvent::stage("正在校验备份"));
        let cancel = self.cancel_token().cloned();
        let mut reporter = Reporter::new(events)
            .with_first_phase(Arc::clone(&announcer), InstallPhase::RestoreExtract)
            .with_first_stage("正在解压备份");
        let (saves, name) = (saves_dir.to_path_buf(), world.to_owned());
        let staged = blocking(move || {
            let is_cancelled = || cancel.as_ref().is_some_and(CancellationToken::is_cancelled);
            let staged = stage_restore(&zip, &saves, &name, &is_cancelled, &mut |p| {
                reporter.update(p)
            })?;
            reporter.finish();
            Ok(staged)
        })
        .await?;
        if self.is_cancelled() {
            // 解完了但还没动现在的存档：照样按取消处理，丢掉解好的副本。
            if let Err(err) = tokio::fs::remove_dir_all(&staged).await {
                tracing::warn!(path = %staged.display(), error = %err, "清理恢复用的临时目录失败");
            }
            return Err(InstanceError::Cancelled.into());
        }

        announcer.enter(InstallPhase::RestoreCommit);
        // 报乱了步骤就在动现在的存档之前失败，与取消一样丢掉解好的副本。
        if let Err(err) = announcer.check() {
            if let Err(cleanup) = tokio::fs::remove_dir_all(&staged).await {
                tracing::warn!(path = %staged.display(), error = %cleanup, "清理恢复用的临时目录失败");
            }
            return Err(err);
        }
        Ok(staged)
    }

    /// 删除一份备份：zip 交给 `disposer`（生产是回收站，可以找回），再从清单里摘掉。清单里有、盘上已经
    /// 没有的只摘清单。不在清单里报 [`CoreError::WorldBackupNotFound`]。
    ///
    /// 删除不占实例，能和实例改名同时发生，而改名只持备份根锁。根锁要盖住从查清单到写回的全程：放在写回前才拿
    /// 的话，改名可以从中间插进来，写回时旧路径上的清单读出来是空的，又把搬走的目录在旧名下建了回去，新名下的
    /// 清单还留着已经删掉的那份。排在改名之后的删除查不到这份备份，按不在报错，不写任何东西。
    ///
    /// 动手之前先核对当前游戏目录的数据格式记号，同 [`Petalfall::backup_world`]。
    pub async fn delete_world_backup(
        &self,
        id: &str,
        world: &str,
        file: &str,
        disposer: impl Disposer + 'static,
    ) -> Result<()> {
        self.guard_game_dir(GuardMode::Use).await?;
        let paths = self.world_paths(id, world).await?;
        self.delete_indexed_backup(id, &paths.backup_dir, world, file, disposer)
            .await
    }

    /// 按备份原有归属删除，不重新解析实例当前的隔离设置。
    pub async fn delete_source_world_backup(
        &self,
        source: &WorldScope,
        world: &str,
        file: &str,
        disposer: impl Disposer + 'static,
    ) -> Result<()> {
        let id = backup_owner(source, world)?;
        self.guard_game_dir(GuardMode::Use).await?;
        let dir = self.backup_layout().world_dir(source, world);
        self.delete_indexed_backup(id, &dir, world, file, disposer)
            .await
    }

    async fn delete_indexed_backup(
        &self,
        id: &str,
        dir: &Path,
        world: &str,
        file: &str,
        disposer: impl Disposer + 'static,
    ) -> Result<()> {
        check_backup_file(file)?;
        let _world = acquire(&WORLD_LOCKS, dir, self.cancel_token()).await?;
        let root = self.world_backups_root();
        let _root = acquire(&ROOT_LOCKS, &root, self.cancel_token()).await?;
        check_backup_path(
            &root,
            &dir.join(petalfall_instance::BACKUP_INDEX_FILE),
            true,
        )
        .await?;
        let mut index = read_backup_index(dir).await?;
        if index.find(file).is_none() {
            return Err(backup_not_found(id, world, file));
        }
        let zip = dir.join(file);
        if check_backup_path(&root, &zip, true).await? {
            tracing::info!(id, world, file, "删除存档备份：移入回收站");
            blocking(move || disposer.dispose(&zip)).await?;
        }
        index.entries.retain(|entry| entry.file != file);
        write_backup_index(dir, &index).await?;
        Ok(())
    }

    /// 原样复制一份已登记的压缩包，导出位置不得覆盖备份区内的任何文件。逐块查取消、报字节进度，取消或失败时
    /// 删掉写到一半的临时文件，导出位置原有的文件不变。
    pub async fn export_world_backup_archive(
        &self,
        source: &WorldScope,
        world: &str,
        file: &str,
        destination: &Path,
        events: Option<&EventSink>,
    ) -> Result<ExportOutcome> {
        let id = backup_owner(source, world)?;
        check_backup_file(file)?;
        self.guard_game_dir(GuardMode::Use).await?;
        let root = self.world_backups_root();
        check_export_dest(destination, &root).await?;
        let zip = self.backup_layout().world_dir(source, world).join(file);
        let input = self.open_backup_archive(id, source, world, file).await?;
        emit(
            events,
            CoreEvent::stage(format!("正在复制「{world}」的备份")),
        );
        let dest = destination.to_owned();
        let cancel = self.cancel_token().cloned();
        let mut reporter = Reporter::new(events);
        tokio::task::spawn_blocking(move || {
            let is_cancelled = || cancel.as_ref().is_some_and(CancellationToken::is_cancelled);
            let done = copy_archive(input, &zip, &dest, &root, &is_cancelled, &mut |p| {
                reporter.update(p)
            })?;
            reporter.finish();
            Ok(done)
        })
        .await?
    }

    /// 核对清单并打开一份压缩包，两把锁只占到打开为止：复制到慢盘要几分钟，一直占着会让同一游戏目录里的其他备份
    /// 写不了清单。标准库打开的文件允许别处改名与删除，此后这份备份被删除或清理，手里的句柄照样读得到完整内容。
    async fn open_backup_archive(
        &self,
        id: &str,
        source: &WorldScope,
        world: &str,
        file: &str,
    ) -> Result<std::fs::File> {
        let dir = self.backup_layout().world_dir(source, world);
        let zip = dir.join(file);
        let root = self.world_backups_root();
        let _world = acquire(&WORLD_LOCKS, &dir, self.cancel_token()).await?;
        let _root = acquire(&ROOT_LOCKS, &root, self.cancel_token()).await?;
        check_backup_path(
            &root,
            &dir.join(petalfall_instance::BACKUP_INDEX_FILE),
            true,
        )
        .await?;
        if read_backup_index(&dir).await?.find(file).is_none()
            || !check_backup_path(&root, &zip, true).await?
        {
            return Err(backup_not_found(id, world, file));
        }
        match tokio::fs::File::open(&zip).await {
            Ok(input) => Ok(input.into_std().await),
            Err(source) => Err(petalfall_base::Error::Io { path: zip, source }.into()),
        }
    }

    /// 把存档打成 zip 导出到 `dest`，结构与备份相同，解压进 saves 就能直接用。`dest` 必须是绝对路径、扩展名
    /// 为 .zip、父目录存在，而且不能落在这个存档文件夹里面；已存在就覆盖（保存对话框已经确认过）。
    pub async fn export_world(
        &self,
        id: &str,
        world: &str,
        dest: &Path,
        events: Option<&EventSink>,
    ) -> Result<ExportOutcome> {
        let paths = self.world_paths(id, world).await?;
        check_export_dest(dest, &paths.world_dir).await?;
        ensure_world_exists(id, world, &paths.world_dir).await?;
        let _world = acquire(&WORLD_LOCKS, &paths.backup_dir, self.cancel_token()).await?;
        ensure_not_in_use(&paths.world_dir).await?;
        emit(events, CoreEvent::stage(format!("正在打包「{world}」")));
        let packed = self.pack(&paths.world_dir, dest, events).await?;
        Ok(ExportOutcome {
            path: dest.to_path_buf(),
            size_bytes: packed.size_bytes,
        })
    }

    /// 游戏退出后自动备份这次玩过的存档：只挑 level.dat 的修改时刻晚于 `session_started` 的。游戏载入存档、
    /// 自动保存与退出存档时都会重写 level.dat，进过的存档一定满足。自动备份关着时直接返回空结果，不碰盘。
    pub async fn auto_backup_after_session(
        &self,
        id: &str,
        session_started: SystemTime,
    ) -> Result<AutoBackupOutcome> {
        let mut outcome = AutoBackupOutcome::default();
        if !self.config().world_backup.auto {
            return Ok(outcome);
        }
        let saves = self
            .resolve_working_dir(id)
            .await?
            .working_dir
            .join("saves");
        for world in played_worlds(&saves, session_started).await? {
            let result = match &world {
                PlayedWorld::Named(name) => self
                    .backup_world(id, name, BackupKind::Auto, None)
                    .await
                    .map(drop),
                PlayedWorld::Unnamed(_) => Err(InstanceError::InvalidBackupArgument {
                    field: "world",
                    reason: BackupArgumentProblem::WorldNotUnicode,
                }
                .into()),
            };
            let name = world.into_name();
            match result {
                Ok(()) => outcome.backed_up.push(name),
                Err(err) => outcome.failed.push((name, err)),
            }
        }
        Ok(outcome)
    }

    /// 实例改名后把 `instances/<old>` 下的备份并进 `instances/<new>`；旧目录不存在时什么都不做。
    ///
    /// 动手之前先核对当前游戏目录的数据格式记号，同 [`Petalfall::backup_world`]。
    pub async fn rename_world_backups(&self, old: &str, new: &str) -> Result<()> {
        self.guard_game_dir(GuardMode::Use).await?;
        let from = self.instance_backups_dir(old)?;
        let to = self.instance_backups_dir(new)?;
        let root = self.backup_layout().root().to_path_buf();
        let _root = acquire(&ROOT_LOCKS, &root, None).await?;
        merge_scope_dir(&from, &to).await?;
        Ok(())
    }

    /// 隔离实例名下全部备份的目录 `<游戏目录>/.petalfall/backups/instances/<id>`（不检查是否存在）。
    pub fn instance_backups_dir(&self, id: &str) -> Result<PathBuf> {
        self.instance_dir(id)?;
        Ok(self.backup_layout().instance_dir(id))
    }

    /// 隔离实例名下的备份份数（各存档清单的条目数之和）。
    pub(crate) async fn instance_backup_count(&self, id: &str) -> Result<u32> {
        let dir = self.instance_backups_dir(id)?;
        let indices = scope_backup_indices(&dir).await?;
        Ok(indices
            .iter()
            .map(|(_, index)| index.entries.len() as u32)
            .sum())
    }

    /// 设置存档备份；落盘仍需调用 [`Petalfall::save_config`]。取值范围由调用方校验。
    pub fn set_world_backup(&mut self, settings: WorldBackupSettings) {
        self.config_mut().world_backup = settings;
    }

    /// 当前游戏目录的备份根 `<游戏目录>/.petalfall/backups`（不检查是否存在）。外壳据此判断一个路径是不是
    /// 启动器自己的备份区里的。
    pub fn world_backups_root(&self) -> PathBuf {
        self.backup_layout().root().to_path_buf()
    }

    fn backup_layout(&self) -> BackupLayout {
        BackupLayout::new(self.game_dir())
    }

    pub(crate) async fn world_paths(&self, id: &str, world: &str) -> Result<WorldPaths> {
        check_world_name(world)?;
        let resolved = self.resolve_working_dir(id).await?;
        let scope = scope_of(id, &resolved);
        let saves_dir = resolved.working_dir.join("saves");
        Ok(WorldPaths {
            world_dir: saves_dir.join(world),
            backup_dir: self.backup_layout().world_dir(&scope, world),
            saves_dir,
            scope,
        })
    }

    /// 在阻塞线程池里打包，进度节流成下载事件。
    async fn pack(
        &self,
        world_dir: &Path,
        dest: &Path,
        events: Option<&EventSink>,
    ) -> Result<PackedWorld> {
        let (world_dir, dest) = (world_dir.to_path_buf(), dest.to_path_buf());
        let cancel = self.cancel_token().cloned();
        let mut reporter = Reporter::new(events);
        blocking(move || {
            let is_cancelled = || cancel.as_ref().is_some_and(CancellationToken::is_cancelled);
            let packed = pack_world(&world_dir, &dest, &is_cancelled, &mut |p| {
                reporter.update(p)
            })?;
            reporter.finish();
            Ok(packed)
        })
        .await
    }

    /// 按保留策略清理，返回清理掉的份数。调用方持有备份根锁。删不掉的文件留在清单里，记日志并发告警。
    async fn prune(
        &self,
        root: &Path,
        keep: Option<(&Path, &str)>,
        events: Option<&EventSink>,
    ) -> Result<u32> {
        let indices = scan_backup_indices(root).await?;
        let doomed = plan_prune(&indices, retention(self.config().world_backup), keep);
        let mut by_dir: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
        for (dir, file) in doomed {
            by_dir.entry(dir).or_default().push(file);
        }
        let mut pruned = 0u32;
        let mut stuck = 0usize;
        for (dir, files) in by_dir {
            let mut removed = HashSet::new();
            for file in files {
                let path = dir.join(&file);
                match tokio::fs::remove_file(&path).await {
                    Ok(()) => {
                        removed.insert(file);
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                        removed.insert(file);
                    }
                    Err(err) => {
                        tracing::error!(path = %path.display(), error = %err, "清理旧的存档备份失败");
                        stuck += 1;
                    }
                }
            }
            if removed.is_empty() {
                continue;
            }
            let mut index = indices
                .iter()
                .find(|(d, _)| *d == dir)
                .map(|(_, index)| index.clone())
                .expect("清理清单里的目录来自同一次扫描");
            index.entries.retain(|entry| !removed.contains(&entry.file));
            write_backup_index(&dir, &index).await?;
            pruned += removed.len() as u32;
        }
        if stuck > 0 {
            emit(
                events,
                CoreEvent::warning(format!(
                    "{stuck} 份旧的自动备份未能清理，将在下次备份时重试"
                )),
            );
        }
        Ok(pruned)
    }
}

/// 隔离实例在某个游戏目录下全部备份的目录 `<game_dir>/.petalfall/backups/instances/<id>`（不检查是否存在）。
/// `id` 由调用方先过 [`is_safe_instance_id`]。
pub(crate) fn instance_backups_dir_in(game_dir: &Path, id: &str) -> PathBuf {
    BackupLayout::new(game_dir).instance_dir(id)
}

/// 实例移动：把按 token 收着的备份 `staged`（形状同 `instances/<id>`；跨卷是目标盘暂存里的副本，同卷是原游戏目录
/// 旧目录里的原备份）并进 `to_game_dir` 下 `instances/<id>`，合并规则同改名，占着目标备份根的锁。`staged` 不存在
/// 时什么都不做。
pub(crate) async fn merge_staged_backups(
    staged: &Path,
    to_game_dir: &Path,
    id: &str,
) -> Result<()> {
    check_instance_id(id)?;
    let root = BackupLayout::new(to_game_dir).root().to_path_buf();
    let _root = acquire(&ROOT_LOCKS, &root, None).await?;
    merge_scope_dir(staged, &instance_backups_dir_in(to_game_dir, id)).await?;
    Ok(())
}

fn check_instance_id(id: &str) -> Result<()> {
    if is_safe_instance_id(id) {
        Ok(())
    } else {
        Err(InstanceError::InvalidId { id: id.to_owned() }.into())
    }
}

fn scope_of(id: &str, resolved: &ResolvedIsolation) -> WorldScope {
    if resolved.isolated {
        WorldScope::Instance(id.to_owned())
    } else {
        WorldScope::Shared
    }
}

/// 两份存档归属是不是同一份；实例名不分大小写，Windows 上只差大小写的是同一个目录。
fn same_scope(a: &WorldScope, b: &WorldScope) -> bool {
    match (a, b) {
        (WorldScope::Instance(a), WorldScope::Instance(b)) => a.to_lowercase() == b.to_lowercase(),
        (WorldScope::Shared, WorldScope::Shared) => true,
        _ => false,
    }
}

/// 清单条目按时间倒序，连同总大小。
fn newest_first(entries: Vec<BackupEntry>) -> (Vec<WorldBackup>, u64) {
    let mut backups: Vec<WorldBackup> = entries.into_iter().map(Into::into).collect();
    backups.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| b.file.cmp(&a.file))
    });
    let total_bytes = backups.iter().map(|backup| backup.size_bytes).sum();
    (backups, total_bytes)
}

/// 配置里的保留策略换算成字节。
fn retention(settings: WorldBackupSettings) -> RetentionPolicy {
    RetentionPolicy {
        keep_per_world: settings.keep_per_world,
        max_total_bytes: u64::from(settings.max_total_gb) * GIB,
    }
}

fn backup_not_found(id: &str, world: &str, file: &str) -> CoreError {
    CoreError::WorldBackupNotFound {
        version_id: id.to_owned(),
        world: world.to_owned(),
        file: file.to_owned(),
    }
}

fn check_world_name(world: &str) -> Result<()> {
    if !is_safe_instance_id(world) {
        return Err(InstanceError::InvalidBackupArgument {
            field: "world",
            reason: BackupArgumentProblem::UnsafeWorldName(world.to_owned()),
        }
        .into());
    }
    Ok(())
}

fn backup_owner<'a>(source: &'a WorldScope, world: &str) -> Result<&'a str> {
    check_world_name(world)?;
    match source {
        WorldScope::Instance(id) => {
            check_instance_id(id)?;
            Ok(id)
        }
        WorldScope::Shared => Ok("shared"),
    }
}

/// 从备份根 `root` 的真实路径往下逐级检查到 `path`，拒绝目录联接、符号链接和冒充压缩包的目录。备份根与它所在的
/// 元数据目录允许是目录联接：玩家会这样把备份挪到别的盘。
async fn check_backup_path(root: &Path, path: &Path, file: bool) -> Result<bool> {
    let io = |path: &Path, source| petalfall_base::Error::Io {
        path: path.to_owned(),
        source,
    };
    let mut current = match tokio::fs::canonicalize(root).await {
        Ok(real) => real,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            // 联接还在、指向的盘没接上时同样报不存在，当成没有备份会让玩家以为备份丢了。
            for level in root.ancestors().take(2) {
                if path_exists(level).await?
                    && !tokio::fs::try_exists(level)
                        .await
                        .map_err(|source| io(level, source))?
                {
                    return Err(io(level, err).into());
                }
            }
            return Ok(false);
        }
        Err(source) => return Err(io(root, source).into()),
    };
    // 报错给玩家看游戏目录下的路径，不给带 `\\?\` 前缀的真实路径。
    let mut shown = root.to_owned();
    let mut parts = path
        .strip_prefix(root)
        .expect("备份路径由备份根构造")
        .iter()
        .peekable();
    loop {
        let meta = match tokio::fs::symlink_metadata(&current).await {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(source) => return Err(io(&shown, source).into()),
        };
        let valid = if file && parts.peek().is_none() {
            meta.is_file()
        } else {
            meta.is_dir()
        };
        if !valid {
            let source = std::io::Error::other("备份路径含链接或文件类型不符");
            return Err(io(&shown, source).into());
        }
        let Some(part) = parts.next() else {
            return Ok(true);
        };
        current.push(part);
        shown.push(part);
    }
}

/// 大存档按块复制，完整落盘后才替换玩家选定的旧文件。`zip` 是 `input` 的路径，只用来报错。
///
/// 每块查一次 `is_cancelled`，刷完盘、替换之前再查一次：刷盘可能要几秒，这期间取消的调用方可能已经不再等结果，
/// 不能再动它选定的文件。
fn copy_archive(
    input: std::fs::File,
    zip: &Path,
    dest: &Path,
    root: &Path,
    is_cancelled: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(PackProgress),
) -> Result<ExportOutcome> {
    let io = |path: &Path, source| -> CoreError {
        petalfall_base::Error::Io {
            path: path.to_owned(),
            source,
        }
        .into()
    };
    let real = |path: &Path| std::fs::canonicalize(path).map_err(|err| io(path, err));
    let parent = dest.parent().expect("导出路径已核对父目录");
    if is_within(
        &real(parent)?.join(dest.file_name().expect("已核对 zip 扩展名")),
        &real(root)?,
    ) {
        return Err(InstanceError::InvalidBackupArgument {
            field: "dest",
            reason: BackupArgumentProblem::DestInsideWorld,
        }
        .into());
    }
    let bytes_total = input.metadata().map_err(|err| io(zip, err))?.len();
    let temp = parent.join(format!(".petalfall-{:016x}.part", fastrand::u64(..)));
    let output = std::fs::File::create_new(&temp).map_err(|err| io(&temp, err))?;
    let mut state = PackProgress {
        files_total: 1,
        files_done: 0,
        bytes_total,
        bytes_done: 0,
    };
    let copy = || -> Result<()> {
        // 移进来，出了闭包就关掉：删临时文件时句柄不能还开着。
        let (mut input, mut output) = (input, output);
        let mut buffer = vec![0u8; EXPORT_CHUNK];
        progress(state);
        loop {
            if is_cancelled() {
                return Err(InstanceError::Cancelled.into());
            }
            let n = input.read(&mut buffer).map_err(|err| io(zip, err))?;
            if n == 0 {
                break;
            }
            output
                .write_all(&buffer[..n])
                .map_err(|err| io(dest, err))?;
            state.bytes_done += n as u64;
            progress(state);
        }
        output.sync_all().map_err(|err| io(dest, err))?;
        drop(output);
        if is_cancelled() {
            return Err(InstanceError::Cancelled.into());
        }
        std::fs::rename(&temp, dest).map_err(|err| io(dest, err))?;
        state.files_done = 1;
        progress(state);
        Ok(())
    };
    match copy() {
        Ok(()) => Ok(ExportOutcome {
            path: dest.to_owned(),
            size_bytes: state.bytes_done,
        }),
        Err(err) => {
            if let Err(cleanup) = std::fs::remove_file(&temp) {
                tracing::warn!(path = %temp.display(), error = %cleanup, "清理导出临时文件失败");
            }
            Err(err)
        }
    }
}

fn check_backup_file(file: &str) -> Result<()> {
    if is_backup_file_name(file) {
        Ok(())
    } else {
        Err(InstanceError::InvalidBackupArgument {
            field: "file",
            reason: BackupArgumentProblem::UnsafeFileName(file.to_owned()),
        }
        .into())
    }
}

async fn check_export_dest(dest: &Path, world_dir: &Path) -> Result<()> {
    let invalid = |reason| -> CoreError {
        InstanceError::InvalidBackupArgument {
            field: "dest",
            reason,
        }
        .into()
    };
    if !dest.is_absolute() {
        return Err(invalid(BackupArgumentProblem::DestNotAbsolute));
    }
    if dest
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err(invalid(BackupArgumentProblem::DestDotSegment));
    }
    if !dest
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
    {
        return Err(invalid(BackupArgumentProblem::DestNotZip));
    }
    let parent_ok = match dest.parent() {
        Some(parent) => is_dir(parent).await?,
        None => false,
    };
    if !parent_ok {
        return Err(invalid(BackupArgumentProblem::DestParentMissing));
    }
    if is_within(dest, world_dir) {
        return Err(invalid(BackupArgumentProblem::DestInsideWorld));
    }
    Ok(())
}

/// `path` 是否在 `dir` 里面（按路径段比较，不分大小写：Windows 的路径不分大小写）。
fn is_within(path: &Path, dir: &Path) -> bool {
    let fold = |p: &Path| -> Vec<String> {
        p.components()
            .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
            .collect()
    };
    let (path, dir) = (fold(path), fold(dir));
    path.len() > dir.len() && path.starts_with(&dir)
}

pub(crate) async fn ensure_world_exists(id: &str, world: &str, world_dir: &Path) -> Result<()> {
    if is_dir(world_dir).await? {
        Ok(())
    } else {
        Err(CoreError::WorldNotFound {
            version_id: id.to_owned(),
            world: world.to_owned(),
        })
    }
}

pub(crate) async fn ensure_not_in_use(world_dir: &Path) -> Result<()> {
    let dir = world_dir.to_path_buf();
    if blocking(move || world_in_use(&dir)).await? {
        return Err(InstanceError::WorldInUse {
            path: world_dir.to_path_buf(),
        }
        .into());
    }
    Ok(())
}

/// 备份时 level.dat 里的存档名；没有 level.dat 或读不懂时为 `None`，那份存档照样能备份（打包的是文件夹）。
async fn read_level_name(world_dir: &Path) -> Option<String> {
    let bytes = tokio::fs::read(world_dir.join("level.dat")).await.ok()?;
    parse_level_name(&bytes)
}

fn parse_level_name(bytes: &[u8]) -> Option<String> {
    petalfall_instance::level::parse_level_dat(bytes).ok()?.name
}

/// 这次会话里玩过的存档文件夹，按名排序。
enum PlayedWorld {
    Named(String),
    /// 文件夹名不是合法的 Unicode，只能给出近似的名字。
    Unnamed(String),
}

impl PlayedWorld {
    fn into_name(self) -> String {
        match self {
            PlayedWorld::Named(name) | PlayedWorld::Unnamed(name) => name,
        }
    }
}

async fn played_worlds(saves: &Path, since: SystemTime) -> Result<Vec<PlayedWorld>> {
    let io = |path: &Path, source| -> CoreError {
        petalfall_base::Error::Io {
            path: path.to_path_buf(),
            source,
        }
        .into()
    };
    let mut read = match tokio::fs::read_dir(saves).await {
        Ok(read) => read,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(io(saves, source)),
    };
    let mut worlds = Vec::new();
    while let Some(entry) = read.next_entry().await.map_err(|e| io(saves, e))? {
        if !entry.file_type().await.map_err(|e| io(saves, e))?.is_dir() {
            continue;
        }
        let raw = entry.file_name();
        let lossy = raw.to_string_lossy().into_owned();
        // 恢复中途留下的临时目录不是存档。
        if lossy.ends_with(RESTORE_SUFFIX) {
            continue;
        }
        let level = entry.path().join("level.dat");
        let modified = match tokio::fs::metadata(&level).await {
            Ok(meta) => meta.modified().map_err(|e| io(&level, e))?,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(source) => return Err(io(&level, source)),
        };
        if modified > since {
            worlds.push(match raw.into_string() {
                Ok(name) => PlayedWorld::Named(name),
                Err(_) => PlayedWorld::Unnamed(lossy),
            });
        }
    }
    worlds.sort_by(|a, b| a.name().cmp(b.name()));
    Ok(worlds)
}

impl PlayedWorld {
    fn name(&self) -> &str {
        match self {
            PlayedWorld::Named(name) | PlayedWorld::Unnamed(name) => name,
        }
    }
}

pub(crate) fn now_millis() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(CoreError::SystemClock)?
        .as_millis() as u64)
}

pub(crate) async fn path_exists(path: &Path) -> Result<bool> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(petalfall_base::Error::Io {
            path: path.to_path_buf(),
            source,
        }
        .into()),
    }
}

async fn is_dir(path: &Path) -> Result<bool> {
    match tokio::fs::metadata(path).await {
        Ok(meta) => Ok(meta.is_dir()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(petalfall_base::Error::Io {
            path: path.to_path_buf(),
            source,
        }
        .into()),
    }
}

pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> petalfall_instance::Result<T> + Send + 'static,
) -> Result<T> {
    Ok(tokio::task::spawn_blocking(work).await??)
}

// ---- 进程内互斥 ----

/// 按存档备份目录加的锁。
pub(crate) static WORLD_LOCKS: PathLocks = PathLocks::new();
/// 按备份根加的锁：清单读改写与清理。
static ROOT_LOCKS: PathLocks = PathLocks::new();

/// 占住 `path` 对应的锁。等锁期间响应取消，令牌已触发时不再去拿锁。
pub(crate) async fn acquire(
    table: &PathLocks,
    path: &Path,
    cancel: Option<&CancellationToken>,
) -> Result<OwnedMutexGuard<()>> {
    let slot = table.slot(path);
    match cancel {
        Some(token) if token.is_cancelled() => Err(InstanceError::Cancelled.into()),
        Some(token) => token
            .run_until_cancelled(slot.lock_owned())
            .await
            .ok_or_else(|| InstanceError::Cancelled.into()),
        None => Ok(slot.lock_owned().await),
    }
}

/// 同时占住两个存档备份目录的锁。按锁表的键排序再拿：两次找回互以对方为来源时，先拿各自的来源就会各占一把、
/// 互相等下去。指到同一个目录时只拿一把。
async fn acquire_worlds(
    dirs: [&Path; 2],
    cancel: Option<&CancellationToken>,
) -> Result<Vec<OwnedMutexGuard<()>>> {
    let key = |dir: &&Path| dir.to_string_lossy().to_lowercase();
    let mut dirs = dirs.to_vec();
    dirs.sort_by_key(key);
    dirs.dedup_by_key(|dir| key(dir));
    let mut held = Vec::new();
    for dir in dirs {
        held.push(acquire(&WORLD_LOCKS, dir, cancel).await?);
    }
    Ok(held)
}

// ---- 进度 ----

/// 把打包、解压的进度节流成下载事件：两条之间至少隔 100 ms，最后一条必发；速度按从开始算起的平均值。
pub(crate) struct Reporter {
    sink: Option<EventSink>,
    started: Instant,
    last_sent: Option<Instant>,
    latest: Option<PackProgress>,
    unsent: bool,
    /// 第一次收到进度时先报的步骤，排在 `first_stage` 之前。恢复存档的解压这一步只能这样进入：校验与解压
    /// 都在阻塞线程里的同一次调用中，第一次进度回调就是校验通过、开始解压的那一刻。
    first_phase: Option<(Arc<PhaseAnnouncer>, InstallPhase)>,
    /// 第一次收到进度时先发的阶段：解压在校验通过后才开始报进度。
    first_stage: Option<&'static str>,
}

impl Reporter {
    pub(crate) fn new(sink: Option<&EventSink>) -> Self {
        Self {
            sink: sink.cloned(),
            started: Instant::now(),
            last_sent: None,
            latest: None,
            unsent: false,
            first_phase: None,
            first_stage: None,
        }
    }

    fn with_first_phase(mut self, announcer: Arc<PhaseAnnouncer>, phase: InstallPhase) -> Self {
        self.first_phase = Some((announcer, phase));
        self
    }

    fn with_first_stage(mut self, stage: &'static str) -> Self {
        self.first_stage = Some(stage);
        self
    }

    pub(crate) fn update(&mut self, progress: PackProgress) {
        if let Some((announcer, phase)) = self.first_phase.take() {
            announcer.enter(phase);
        }
        if let Some(stage) = self.first_stage.take() {
            emit(self.sink.as_ref(), CoreEvent::stage(stage));
        }
        self.latest = Some(progress);
        self.unsent = true;
        let now = Instant::now();
        if self
            .last_sent
            .is_none_or(|sent| now.duration_since(sent) >= PROGRESS_INTERVAL)
        {
            self.send(now);
        }
    }

    pub(crate) fn finish(&mut self) {
        if self.unsent {
            self.send(Instant::now());
        }
    }

    fn send(&mut self, now: Instant) {
        let Some(progress) = self.latest else {
            return;
        };
        self.last_sent = Some(now);
        self.unsent = false;
        let elapsed_ms = now.duration_since(self.started).as_millis() as u64;
        let speed = match elapsed_ms {
            0 => 0,
            ms => progress.bytes_done.saturating_mul(1000) / ms,
        };
        emit(
            self.sink.as_ref(),
            CoreEvent::Download(DownloadProgress {
                total: progress.files_total,
                finished: progress.files_done,
                bytes: progress.bytes_done,
                total_bytes: Some(progress.bytes_total),
                transferred: 0,
                speed,
            }),
        );
    }
}

#[cfg(test)]
mod tests;
