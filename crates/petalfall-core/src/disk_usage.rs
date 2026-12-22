//! 设置页的磁盘占用：当前游戏目录里各实例、依赖版本、库文件、资源文件、存档备份与其他文件，以及落樱自己的 Java 与
//! 缓存各占多少；另算出没有任何版本在用的库文件与资源文件，玩家确认后清理。
//!
//! 「在用」与启动、补全、移动实例算文件是同一份规则（[`crate::version_files`]）：`versions/` 下每个读得出版本 JSON
//! 的版本都算，不论实例库列不列它、是不是别的启动器装的，以目录联接或符号链接放进来的版本文件夹也算；继承的父版本
//! 经继承链合并带上，natives、资源索引与日志配置都在其中，加载器处理器产物所在的库目录整目录算在用。有一个版本的
//! JSON 读不出来、或推不出它用到的文件，就不知道它要什么：这时不清理，指明是哪些版本，继承的版本不在的单独分出来，
//! 并写明各是实例、依赖版本还是联接进来的，玩家据此找到处理它的地方。
//! 没有版本 JSON 的目录（导入中断留下的半截目录）不声明任何文件，不拦；目录名不能安全拼进路径的版本只按它自己的
//! 版本 JSON 算，也不拦。
//!
//! 清理只碰 `libraries/` 与 `assets/` 下启动器写的四处（`objects`、`indexes`、`log_configs`、`virtual`），游戏自己
//! 写在 `assets/` 下的（如 `skins/`）不碰。符号链接与目录联接不顺着走、也不删：链到别处的库目录可能是另一个游戏
//! 目录在用的那一份。反过来，别的游戏目录把自己的 `libraries/`、`assets/` 联接到这里时，那边的版本用到哪些文件从
//! 这里查不出，只能在确认框里写明这些文件同样会被删除。文件直接删除，不移至回收站：这些文件都能重新下载，数量常常
//! 上万，逐个交给回收站要很久，超过回收站容量的系统也会直接删除。

use std::collections::{BTreeSet, HashSet};
use std::fs::{File, FileType, OpenOptions};
use std::path::{Component, Path, PathBuf};

use petalfall_base::error_with_causes;
use petalfall_install::GameLayout;
use petalfall_instance::{
    BACKUPS_DIR, BrokenReason, DiscoveredVersion, PETALFALL_META_DIR, VERSIONS_DIR, VersionScan,
    dir_footprint, discover_linked_versions, discover_versions, is_safe_instance_id,
};
use petalfall_java::managed_runtime_root;
use petalfall_version::RuntimeContext;

use crate::base_versions::is_removable;
use crate::blocked::{CLAIMS_DIR, PACK_CACHE_DIR};
use crate::data_format::{GameDirCheck, GuardMode};
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::folders::same_path;
use crate::instances::{hidden_base_version_ids, read_base_versions};
use crate::java::RUNTIME_UPDATE_DIR;
use crate::resource_hub::storage::{FileId, identity};
use crate::version_files::{SharedFiles, VersionChain, read_chain, shared_files};

/// 清理范围在游戏目录下的几处根，相对路径以 `/` 分隔、小写，与 [`path_key`] 同一写法。
const SWEPT_ROOTS: [&str; 5] = [
    "libraries",
    "assets/objects",
    "assets/indexes",
    "assets/log_configs",
    "assets/virtual",
];

/// 删除失败时逐条记进日志的个数；再多只记总数，免得一个整体没有权限的目录刷出几千行。
const LOGGED_FAILURES: u64 = 10;

/// 当前游戏目录与落樱数据目录的占用，字节数的口径同 `dir_footprint`（不顺着符号链接与目录联接）。实例、依赖版本、
/// 存档备份与其他文件里互为硬链接的几个文件只占一份空间，只计一次。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskUsage {
    /// 实例库列出的实例（含版本 JSON 用不了的）各自的版本文件夹，按占用从大到小，一样大时按 id 不分大小写升序。
    /// 不隔离的实例共用游戏目录里的存档与 Mod，那部分算在 `other_bytes`；与共享池同一份的资源包、光影包也算在那里。
    pub instances: Vec<InstanceUsage>,
    /// 实例库不列出的依赖版本文件夹合计，判据同依赖版本卡。
    pub base_versions_bytes: u64,
    pub libraries_bytes: u64,
    pub assets_bytes: u64,
    /// 游戏目录里其余的文件：不隔离的实例共用的存档、Mod、资源包与配置，游戏日志、截图，共享池与启动器的元数据等。
    pub other_bytes: u64,
    /// 落樱下载的托管 Java，含换新版本时的暂存。
    pub java_bytes: u64,
    /// 游戏目录里的存档备份。
    pub world_backups_bytes: u64,
    /// 数据目录下的缓存，设了缓存目录时加上放在那里的整合包与元数据缓存，以及游戏目录元数据区里的整合包重试位。不含
    /// 清理时留下的：玩家认领的受限文件与手动下载的原版材质。
    pub cache_bytes: u64,
    pub unused: UnusedFiles,
}

/// 一个实例的版本文件夹占用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceUsage {
    pub id: String,
    pub bytes: u64,
}

/// 没有任何版本在用的库文件与资源文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnusedFiles {
    Known {
        files: u64,
        bytes: u64,
    },
    /// 这些版本用到哪些文件推不出来，不知道哪些文件没人用。
    Unresolved(Vec<UnresolvedVersion>),
}

/// 推不出用到哪些文件的版本，按 id 不分大小写升序。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnresolvedVersion {
    pub id: String,
    pub reason: UnresolvedReason,
    pub kind: UnresolvedKind,
}

/// 推不出用到哪些文件的版本是哪一种：玩家要到不同的地方处理它。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnresolvedKind {
    /// 实例库列出的实例（含版本 JSON 用不了的损坏项）。
    Instance,
    /// 实例库不列、依赖版本卡列出并且清理得了的依赖版本，判据同依赖版本卡的 `removable`。
    BaseVersion,
    /// 依赖版本卡列出、却清理不了的依赖版本：不在依赖版本记录里（别的启动器装的加载器版本，正因为有实例继承着
    /// 才藏起来），或有要玩家先处理的继承者。要先在实例库里修复或删除继承它的实例。
    BaseVersionInUse,
    /// 以目录联接或符号链接放进 `versions/` 的版本：实例库与依赖版本卡都不列，只能在文件夹里处理。
    Linked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnresolvedReason {
    /// 它自己的版本 JSON 读不出来或解析不了。
    VersionJson,
    /// 继承链上有版本不在 `versions/` 里。多半是依赖版本的父版本已被删除：依赖版本卡清理得了的在那里清理掉，清理
    /// 不了的要先处理继承它的实例。
    MissingParent,
    /// 版本 JSON 读得出，但继承链合并不了（祖先的 JSON 读不出来、成环、过长），或资源索引、库路径有问题，推不出它
    /// 用到的文件。
    Files,
}

/// 实际删除的缓存文件数与字节数，以及没有清理的目录。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CleanCacheOutcome {
    pub files: u64,
    pub bytes: u64,
    /// 删不掉的文件数（多半正被别的程序占用），已跳过。
    pub failed_files: u64,
    pub skipped: Vec<SkippedCacheDir>,
}

impl CleanCacheOutcome {
    fn skip(&mut self, path: &Path, reason: CacheSkipReason) {
        tracing::warn!(path = %path.display(), ?reason, "缓存目录跳过清理");
        self.skipped.push(SkippedCacheDir {
            path: path.to_owned(),
            reason,
        });
    }
}

/// 清理缓存时跳过的一个目录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedCacheDir {
    pub path: PathBuf,
    pub reason: CacheSkipReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheSkipReason {
    /// 是目录联接或符号链接：指向的地方可能还有别的程序在用。
    Linked,
    /// 与实例、存档、备份、账户等目录互相包含。
    Protected,
}

/// 要清理的一处缓存目录。
struct CacheRoot {
    dir: PathBuf,
    /// 玩家选定的位置（数据目录、自定义的缓存目录或游戏目录）。它与它的上级可以是联接，玩家常这样把整个目录搬到别的
    /// 盘；它以下各级由落樱自己建，是联接就不清理。
    base: PathBuf,
}

/// 一次清理的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CleanupOutcome {
    Cleaned {
        deleted_files: u64,
        deleted_bytes: u64,
        /// 删不掉的文件数（多半正被别的程序占用），已跳过。
        failed_files: u64,
    },
    /// 有版本推不出用到的文件，什么都没删。
    Unresolved(Vec<UnresolvedVersion>),
}

impl Petalfall {
    /// 统计当前游戏目录与数据目录的占用，并算出可以清理的文件。先以「使用」方式核对游戏目录的数据格式记号，规则同
    /// [`Petalfall::list_instances`]；游戏目录不存在时游戏目录各项为 0。要遍历整个游戏目录，调用方在快照上调用。
    pub async fn disk_usage(&self) -> Result<DiskUsage> {
        let present = self.guard_game_dir(GuardMode::Use).await? != GameDirCheck::Absent;
        let (game, (java_bytes, cache_bytes)) =
            tokio::try_join!(self.game_dir_usage(present), self.launcher_usage())?;
        Ok(DiskUsage {
            instances: game.rest.instances,
            base_versions_bytes: game.rest.base_versions,
            libraries_bytes: game.shared.libraries,
            assets_bytes: game.shared.assets,
            other_bytes: game.rest.other,
            java_bytes,
            world_backups_bytes: game.rest.world_backups,
            cache_bytes: cache_bytes + game.rest.cache,
            unused: game.unused,
        })
    }

    /// 删除没有任何版本在用的库文件与资源文件，删空的目录一并删掉。动手前按此刻的盘面重算，不沿用统计时的结果；有
    /// 版本推不出用到的文件时什么都不删，交回这些版本。调用方要先占住这个游戏目录（外壳的实例互斥表），清理期间
    /// 不能有安装、补全、启动或游戏在运行。核对数据格式记号同 [`Petalfall::disk_usage`]。
    pub async fn clean_unused_files(&self) -> Result<CleanupOutcome> {
        if self.guard_game_dir(GuardMode::Use).await? == GameDirCheck::Absent {
            return Ok(CleanupOutcome::Cleaned {
                deleted_files: 0,
                deleted_bytes: 0,
                failed_files: 0,
            });
        }
        let game_dir = self.game_dir().to_path_buf();
        let versions = Versions::discover(&game_dir).await?;
        let in_use = match files_in_use(&self.layout(), self.runtime(), &versions).await {
            Ok(in_use) => in_use,
            Err(unresolved) => return Ok(CleanupOutcome::Unresolved(unresolved)),
        };
        let cleanup = tokio::task::spawn_blocking(move || {
            let walked = walk_shared(&game_dir, Some(&in_use))?;
            Ok::<_, CoreError>(delete_unused(&game_dir, walked.unused))
        })
        .await??;
        if let CleanupOutcome::Cleaned {
            deleted_files,
            deleted_bytes,
            failed_files,
        } = &cleanup
        {
            tracing::info!(
                deleted_files,
                deleted_bytes,
                failed_files,
                "已清理不再使用的库文件与资源文件"
            );
        }
        Ok(cleanup)
    }

    async fn game_dir_usage(&self, present: bool) -> Result<GameDirUsage> {
        if !present {
            return Ok(GameDirUsage {
                shared: SharedWalk::default(),
                rest: RestUsage::default(),
                unused: UnusedFiles::Known { files: 0, bytes: 0 },
            });
        }
        let game_dir = self.game_dir().to_path_buf();
        let versions = Versions::discover(&game_dir).await?;
        let layout = self.layout();
        let (root, hidden) = (game_dir.clone(), versions.hidden.clone());
        let (in_use, rest) = tokio::join!(
            files_in_use(&layout, self.runtime(), &versions),
            tokio::task::spawn_blocking(move || measure_rest(&root, &hidden))
        );
        let rest = rest??;
        let (shared, unused) = tokio::task::spawn_blocking(move || {
            let walked = walk_shared(&game_dir, in_use.as_ref().ok())?;
            let unused = match in_use {
                Ok(_) => UnusedFiles::Known {
                    files: walked.unused.len() as u64,
                    bytes: walked.unused.iter().map(|(_, size)| size).sum(),
                },
                Err(unresolved) => UnusedFiles::Unresolved(unresolved),
            };
            Ok::<_, CoreError>((walked, unused))
        })
        .await??;
        Ok(GameDirUsage {
            shared,
            rest,
            unused,
        })
    }

    /// 清理磁盘占用列出的缓存，保留缓存根目录；跳过的目录与删不掉的文件数随结果交回。调用方先占住整个游戏目录。
    pub async fn clean_launcher_cache(&self) -> Result<CleanCacheOutcome> {
        let mut roots = self.launcher_cache_dirs();
        if self.guard_game_dir(GuardMode::Use).await? != GameDirCheck::Absent {
            roots.push(CacheRoot {
                dir: self
                    .game_dir()
                    .join(PETALFALL_META_DIR)
                    .join(PACK_CACHE_DIR),
                base: self.game_dir().to_owned(),
            });
        }
        let keep = self.kept_cache_dirs();
        let data = self.data_dir().to_owned();
        let mut games = vec![self.game_dir().to_owned()];
        games.extend(
            self.config()
                .extra_game_directories
                .iter()
                .map(|g| g.path.clone()),
        );
        tokio::task::spawn_blocking(move || {
            let mut protected = vec![
                managed_runtime_root(&data),
                data.join(RUNTIME_UPDATE_DIR),
                data.join("logs"),
                data.join("accounts"),
                data.join("templates"),
            ];
            for game in &games {
                protected.extend([
                    game.join(VERSIONS_DIR),
                    game.join(PETALFALL_META_DIR).join(BACKUPS_DIR),
                    game.join("saves"),
                    game.join("logs"),
                ]);
            }
            // 游戏目录和缓存目录都能由玩家指定，不能假设它们互不包含；两边又都可能在联接后面，写法不同的还要按实际
            // 位置比。解析不出实际位置的（目录还没建、盘已拔掉）里面没有东西可删，只按写法比。
            let within = |a: &Path, b: &Path| a.ancestors().any(|p| same_path(p, b));
            let under = |a: &Path, b: &Path| {
                within(a, b)
                    || matches!(
                        (std::fs::canonicalize(a), std::fs::canonicalize(b)),
                        (Ok(a), Ok(b)) if within(&a, &b)
                    )
            };
            let is_protected = |root: &Path| {
                under(&data, root)
                    || games.iter().any(|game| under(game, root))
                    || protected
                        .iter()
                        .any(|dir| under(root, dir) || under(dir, root))
            };
            let mut outcome = CleanCacheOutcome::default();
            for root in &roots {
                clear_cache_dir(root, &keep, is_protected, &mut outcome)?;
            }
            tracing::info!(
                files = outcome.files,
                bytes = outcome.bytes,
                failed_files = outcome.failed_files,
                "已清理落樱缓存"
            );
            Ok(outcome)
        })
        .await?
    }

    fn launcher_cache_dirs(&self) -> Vec<CacheRoot> {
        let default_cache = self.data_dir().join("cache");
        let mut roots = vec![CacheRoot {
            dir: default_cache.clone(),
            base: self.data_dir().to_owned(),
        }];
        if let Some(custom) = &self.config().cache_directory
            && !same_path(custom, &default_cache)
        {
            // 玩家指定的目录还可能存有其他文件，只统计和清理这两处。
            roots.extend(
                [custom.join(PACK_CACHE_DIR), self.meta_cache_dir()].map(|dir| CacheRoot {
                    dir,
                    base: custom.clone(),
                }),
            );
        }
        roots
    }

    /// 缓存目录里要留下的：玩家在网页上手动下载后认领的受限文件，以及手动下载的原版材质。落樱不会自己重新下载它们，
    /// 清掉就得再手动下一次。设了缓存目录后，数据目录下原来认领的那些也留着：改回默认位置时还用得上。
    fn kept_cache_dirs(&self) -> Vec<PathBuf> {
        vec![
            self.data_dir()
                .join("cache")
                .join(PACK_CACHE_DIR)
                .join(CLAIMS_DIR),
            self.blocked_claims_dir(),
            self.downloaded_art_dir(),
        ]
    }

    /// 托管 Java 与缓存的字节数。
    async fn launcher_usage(&self) -> Result<(u64, u64)> {
        let data_dir = self.data_dir();
        let java = footprint(&managed_runtime_root(data_dir)).await?
            + footprint(&data_dir.join(RUNTIME_UPDATE_DIR)).await?;
        let roots = self.launcher_cache_dirs();
        let keep = self.kept_cache_dirs();
        let cache = tokio::task::spawn_blocking(move || {
            let mut bytes = 0;
            for root in roots {
                // 缓存目录本身是联接时也计入它指向的内容：量成 0 的话「清理」不可用，玩家看不到没清理的原因
                let files = walk_tree(&root.dir, |dir, _| !keep.iter().any(|kept| kept == dir))?;
                bytes += files.iter().map(|(_, size)| size).sum::<u64>();
            }
            Ok::<_, CoreError>(bytes)
        })
        .await??;
        Ok((java, cache))
    }
}

/// 清空一个缓存目录，目录本身与 `keep` 里的留着。是联接的、`is_protected` 认出的都不清理，记进 `outcome`；删不掉的
/// 文件计数跳过。目录读不出来照实报错。阻塞函数。
fn clear_cache_dir(
    root: &CacheRoot,
    keep: &[PathBuf],
    is_protected: impl Fn(&Path) -> bool,
    outcome: &mut CleanCacheOutcome,
) -> Result<()> {
    let io = |path: &Path, source| petalfall_base::Error::Io {
        path: path.to_owned(),
        source,
    };
    let CacheRoot { dir: root, base } = root;
    if !root.is_absolute() || root.components().any(|part| part == Component::ParentDir) {
        return Err(io(root, std::io::Error::other("缓存目录路径不安全")).into());
    }
    // 只检查末级会漏掉联接到别处的 .petalfall。
    let mut linked = None;
    for path in root.ancestors().take_while(|path| path != base) {
        match std::fs::symlink_metadata(path) {
            Ok(meta) if meta.is_symlink() => linked = Some(path),
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(io(path, err).into()),
        }
    }
    if let Some(path) = linked {
        outcome.skip(path, CacheSkipReason::Linked);
        return Ok(());
    }
    if is_protected(root) {
        outcome.skip(root, CacheSkipReason::Protected);
        return Ok(());
    }
    let mut dirs = Vec::new();
    let files = walk_files(root, |path, kind| {
        if keep.iter().any(|kept| kept == path) {
            return false;
        }
        if kind.is_dir() {
            dirs.push(path.to_owned());
        } else if path.is_dir() {
            outcome.skip(path, CacheSkipReason::Linked);
        }
        true
    })?;
    for (path, size) in files {
        match std::fs::remove_file(&path) {
            Ok(()) => {
                outcome.files += 1;
                outcome.bytes += size;
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                outcome.failed_files += 1;
                if outcome.failed_files <= LOGGED_FAILURES {
                    tracing::warn!(path = %path.display(), error = %err, "删除缓存文件失败");
                }
            }
        }
    }
    // 子目录先删，里面有留下的、删不掉的、链接或并发生成的新缓存时保留目录。空目录删不掉只记日志，留着不影响什么。
    for dir in dirs.into_iter().rev() {
        match std::fs::remove_dir(&dir) {
            Ok(()) => {}
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::DirectoryNotEmpty
                ) => {}
            Err(err) => {
                tracing::warn!(dir = %dir.display(), error = %err, "删除空的缓存目录失败");
            }
        }
    }
    Ok(())
}

struct GameDirUsage {
    shared: SharedWalk,
    rest: RestUsage,
    unused: UnusedFiles,
}

/// 游戏目录里除 `libraries/`、`assets/` 以外各部分的字节数。
#[derive(Default)]
struct RestUsage {
    instances: Vec<InstanceUsage>,
    base_versions: u64,
    other: u64,
    world_backups: u64,
    cache: u64,
}

/// 按顶层的项归类：`versions/` 下的版本文件夹按实例库列不列分成实例与依赖版本，元数据区里的存档备份与整合包重试位
/// 另记，其余都算其他文件。`libraries/` 与 `assets/` 由 [`walk_shared`] 量。阻塞函数。
///
/// 资源库合并重复包、把包共享给实例之后，各实例与共享池里的几份是同一个文件的硬链接，只在先走到的那一项里计入。
/// 各层按名字先后走，点开头的元数据区排在 `versions/` 前面：共享池里有的归其他文件，删掉哪个实例都腾不出这部分空间。
fn measure_rest(game_dir: &Path, hidden: &HashSet<String>) -> Result<RestUsage> {
    let mut rest = RestUsage::default();
    let mut counted = HashSet::new();
    for (name, path, is_dir) in entries(game_dir)? {
        if is_dir && (name.eq_ignore_ascii_case("libraries") || name.eq_ignore_ascii_case("assets"))
        {
            continue;
        }
        if is_dir && name.eq_ignore_ascii_case(VERSIONS_DIR) {
            for (id, path, is_dir) in entries(&path)? {
                let bytes = entry_bytes(&path, is_dir, &mut counted)?;
                // 点开头的是启动器自己的元数据目录，不是版本，同 `list_version_dirs`。
                if !is_dir || id.starts_with('.') {
                    rest.other += bytes;
                } else if hidden.contains(&id) {
                    rest.base_versions += bytes;
                } else {
                    rest.instances.push(InstanceUsage { id, bytes });
                }
            }
        } else if is_dir && name.eq_ignore_ascii_case(PETALFALL_META_DIR) {
            for (part, path, is_dir) in entries(&path)? {
                let bytes = entry_bytes(&path, is_dir, &mut counted)?;
                if is_dir && part.eq_ignore_ascii_case(BACKUPS_DIR) {
                    rest.world_backups += bytes;
                } else if is_dir && part.eq_ignore_ascii_case(PACK_CACHE_DIR) {
                    rest.cache += bytes;
                } else {
                    rest.other += bytes;
                }
            }
        } else {
            rest.other += entry_bytes(&path, is_dir, &mut counted)?;
        }
    }
    rest.instances.sort_by(|a, b| {
        b.bytes
            .cmp(&a.bytes)
            .then_with(|| a.id.to_lowercase().cmp(&b.id.to_lowercase()))
    });
    Ok(rest)
}

/// 目录下的一层，按名字排：名字、路径与是否是目录（符号链接与目录联接不算目录）。目录不存在时为空，统计途中消失的
/// 项跳过。阻塞函数。
fn entries(dir: &Path) -> Result<Vec<(String, PathBuf, bool)>> {
    let io = |path: &Path, source: std::io::Error| -> CoreError {
        petalfall_base::Error::Io {
            path: path.to_path_buf(),
            source,
        }
        .into()
    };
    let read = match std::fs::read_dir(dir) {
        Ok(read) => read,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(io(dir, source)),
    };
    let mut listed = Vec::new();
    for entry in read {
        let entry = entry.map_err(|source| io(dir, source))?;
        let path = entry.path();
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(source) => return Err(io(&path, source)),
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        listed.push((name, path, file_type.is_dir()));
    }
    listed.sort();
    Ok(listed)
}

/// 一项的字节数：目录递归统计，其余取自身大小（符号链接只算链接本身）。`counted` 里已有的硬链接文件不再计，统计
/// 途中消失的算 0。阻塞函数。
fn entry_bytes(path: &Path, is_dir: bool, counted: &mut HashSet<FileId>) -> Result<u64> {
    if is_dir {
        return Ok(walk_files(path, |_, _| true)?
            .iter()
            .map(|(path, size)| file_bytes(path, *size, counted))
            .sum());
    }
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(file_bytes(path, meta.len(), counted)),
        Ok(meta) => Ok(meta.len()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(source) => Err(petalfall_base::Error::Io {
            path: path.to_path_buf(),
            source,
        }
        .into()),
    }
}

/// 一个普通文件计入的字节数：还有别的硬链接时，同一份内容只在第一次遇到时计入。打不开的文件认不出有没有硬链接，按
/// 列目录得到的 `listed` 计，不为它放弃整次统计。
fn file_bytes(path: &Path, listed: u64, counted: &mut HashSet<FileId>) -> u64 {
    let opened =
        open_attributes(path).and_then(|file| Ok((file.metadata()?.len(), identity(&file)?)));
    match opened {
        Ok((_, found)) if found.links > 1 && !counted.insert(found.id) => 0,
        Ok((size, _)) => size,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => 0,
        Err(err) => {
            tracing::debug!(path = %path.display(), error = %err, "读不到文件编号，按没有硬链接计入占用");
            listed
        }
    }
}

/// 只为读属性打开。Windows 上不要读内容的权限：被别的程序独占的文件也打得开，杀毒软件也不会挨个扫描。
fn open_attributes(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::access_mode(&mut options, 0);
    #[cfg(not(windows))]
    options.read(true);
    options.open(path)
}

async fn footprint(dir: &Path) -> Result<u64> {
    Ok(dir_footprint(dir).await?.0)
}

/// `versions/` 下的全部版本，以及其中哪些是依赖版本、哪些是联接进来的。
struct Versions {
    /// 实例库扫得到的版本，加上以目录联接或符号链接放进来的版本：实例库不列后者，但它们多半仍在用，不算上的话
    /// 它们用到的文件会被当成没人用删掉，再启动就要重新下载。
    scan: VersionScan,
    /// 依赖版本卡列出的版本。实例与依赖版本的划分照实例库，联接进来的版本不参与。
    hidden: HashSet<String>,
    /// `hidden` 里依赖版本卡清理得了的，判据同依赖版本卡。
    removable: HashSet<String>,
    /// 联接进来的版本。
    linked: HashSet<String>,
}

impl Versions {
    async fn discover(game_dir: &Path) -> Result<Self> {
        let mut scan = discover_versions(game_dir).await?;
        let hidden = hidden_base_version_ids(game_dir, &scan).await;
        // 依赖版本卡只看 `discover_versions` 扫到的，判谁继承着它也一样：在并入联接进来的版本之前判。
        let removable = removable_base_versions(game_dir, &scan, &hidden).await;
        let linked_scan = discover_linked_versions(game_dir).await?;
        let linked = linked_scan
            .versions
            .iter()
            .map(|version| version.id.clone())
            .chain(linked_scan.broken.iter().map(|broken| broken.id.clone()))
            .collect();
        scan.versions.extend(linked_scan.versions);
        scan.broken.extend(linked_scan.broken);
        Ok(Self {
            scan,
            hidden,
            removable,
            linked,
        })
    }

    fn kind(&self, id: &str) -> UnresolvedKind {
        if self.linked.contains(id) {
            UnresolvedKind::Linked
        } else if self.removable.contains(id) {
            UnresolvedKind::BaseVersion
        } else if self.hidden.contains(id) {
            UnresolvedKind::BaseVersionInUse
        } else {
            UnresolvedKind::Instance
        }
    }
}

/// `hidden` 里依赖版本卡清理得了的。依赖版本记录读不出来时按空记录算，同依赖版本卡：这时一个都清理不了。
async fn removable_base_versions(
    game_dir: &Path,
    scan: &VersionScan,
    hidden: &HashSet<String>,
) -> HashSet<String> {
    let recorded = match read_base_versions(game_dir).await {
        Ok(recorded) => recorded,
        Err(err) => {
            let error = error_with_causes(&err);
            tracing::warn!(%error, "依赖版本记录读不出来，依赖版本都按清理不了算");
            Vec::new()
        }
    };
    let mut removable = HashSet::new();
    for id in hidden {
        if is_removable(game_dir, scan, &recorded, id).await {
            removable.insert(id.clone());
        }
    }
    removable
}

/// `versions/` 下每个版本用到的共用文件。有版本的 JSON 读不出来、或推不出它用到的文件时交回这些版本。
async fn files_in_use(
    layout: &GameLayout,
    runtime: &RuntimeContext,
    versions: &Versions,
) -> std::result::Result<InUse, Vec<UnresolvedVersion>> {
    let scan = &versions.scan;
    let mut unresolved: Vec<UnresolvedVersion> = scan
        .broken
        .iter()
        .filter(|broken| {
            matches!(
                broken.reason,
                BrokenReason::Parse { .. } | BrokenReason::Unreadable(_)
            )
        })
        .map(|broken| UnresolvedVersion {
            id: broken.id.clone(),
            reason: UnresolvedReason::VersionJson,
            kind: versions.kind(&broken.id),
        })
        .collect();
    let mut in_use = InUse::default();
    for version in &scan.versions {
        match version_files(layout, runtime, version).await {
            Ok(shared) => in_use.add(layout.root(), shared),
            Err(err) => {
                let error = error_with_causes(&err);
                tracing::warn!(id = %version.id, %error, "推不出版本用到的文件，不清理库文件与资源文件");
                let reason = match err {
                    CoreError::Version(petalfall_version::Error::MissingInherited { .. }) => {
                        UnresolvedReason::MissingParent
                    }
                    _ => UnresolvedReason::Files,
                };
                unresolved.push(UnresolvedVersion {
                    id: version.id.clone(),
                    reason,
                    kind: versions.kind(&version.id),
                });
            }
        }
    }
    if unresolved.is_empty() {
        return Ok(in_use);
    }
    unresolved.sort_by_cached_key(|version| version.id.to_lowercase());
    Err(unresolved)
}

/// 目录名以点或空格结尾这类不能安全拼进路径的版本（Windows 按名字找会落到去掉点与空格的另一个目录），
/// [`read_chain`] 不收，这里只用扫描读到的它自己的版本 JSON 算，不拦清理：它继承的版本在 `versions/` 里时自己照样
/// 算在用。
async fn version_files(
    layout: &GameLayout,
    runtime: &RuntimeContext,
    version: &DiscoveredVersion,
) -> Result<SharedFiles> {
    let chain = if is_safe_instance_id(&version.id) {
        read_chain(layout, &version.id).await?
    } else {
        VersionChain::standalone(version.json.clone())
    };
    shared_files(&chain.merge()?, runtime, layout).await
}

/// 全部版本用到的共用文件，键见 [`path_key`]。
#[derive(Default)]
struct InUse {
    files: HashSet<String>,
    /// 整目录算在用的库目录（加载器处理器产物）。
    dirs: Vec<String>,
    /// 用到的资源索引 id（小写）：`assets/virtual/<id>` 是它展开出的目录。
    asset_indexes: HashSet<String>,
}

impl InUse {
    fn add(&mut self, root: &Path, shared: SharedFiles) {
        self.files
            .extend(shared.files.iter().filter_map(|file| path_key(root, file)));
        self.dirs.extend(
            shared
                .processor_dirs
                .iter()
                .filter_map(|dir| path_key(root, dir)),
        );
        self.asset_indexes
            .extend(shared.asset_index.map(|id| id.to_lowercase()));
    }

    fn covers(&self, key: &str) -> bool {
        if self.files.contains(key) {
            return true;
        }
        if self.dirs.iter().any(|dir| {
            key.strip_prefix(dir.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
        }) {
            return true;
        }
        key.strip_prefix("assets/virtual/")
            .and_then(|rest| rest.split('/').next())
            .is_some_and(|id| self.asset_indexes.contains(id))
    }
}

/// 游戏目录下一个路径比较用的键：相对游戏目录、各段转小写、以 `/` 相连。Windows 上路径不分大小写，版本 JSON 里
/// 写的坐标与盘上目录的大小写可以不同；按小写比只会多算在用，不会多删。不在游戏目录下的为 `None`。
fn path_key(root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    let parts = relative
        .components()
        .map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().to_lowercase()),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    Some(parts.join("/"))
}

/// `libraries/` 与 `assets/` 的字节数，以及其中没有版本在用的文件。
#[derive(Default)]
struct SharedWalk {
    libraries: u64,
    assets: u64,
    unused: Vec<(PathBuf, u64)>,
}

/// 量 `libraries/` 与 `assets/`；给了 `in_use` 时挑出清理范围（[`SWEPT_ROOTS`]）里它不覆盖的文件。阻塞函数。
fn walk_shared(game_dir: &Path, in_use: Option<&InUse>) -> Result<SharedWalk> {
    let mut walked = SharedWalk::default();
    for (top, total) in [
        ("libraries", &mut walked.libraries),
        ("assets", &mut walked.assets),
    ] {
        for (path, size) in walk_files(&game_dir.join(top), |_, _| true)? {
            *total += size;
            let Some(in_use) = in_use else { continue };
            // 算不出键的不碰：只会是走到了游戏目录外面，按理不会发生。
            let Some(key) = path_key(game_dir, &path) else {
                continue;
            };
            let swept = SWEPT_ROOTS.iter().any(|root| {
                key.strip_prefix(root)
                    .is_some_and(|rest| rest.starts_with('/'))
            });
            if swept && !in_use.covers(&key) {
                walked.unused.push((path, size));
            }
        }
    }
    Ok(walked)
}

/// 目录下（递归）的普通文件与大小。不顺着符号链接与目录联接走，链接本身也不列；目录不存在为空，统计途中消失的
/// 项跳过（安装正往里写临时文件）。普通文件以外的项（子目录与链接）先交给 `enter`，子目录返回 false 的不进去。阻塞
/// 函数。
fn walk_files(
    dir: &Path,
    enter: impl FnMut(&Path, FileType) -> bool,
) -> Result<Vec<(PathBuf, u64)>> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) if meta.is_dir() => walk_tree(dir, enter),
        Ok(_) => Ok(Vec::new()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(source) => Err(petalfall_base::Error::Io {
            path: dir.to_path_buf(),
            source,
        }
        .into()),
    }
}

/// 同 [`walk_files`]，只是 `dir` 本身是链接时照样进去。
fn walk_tree(
    dir: &Path,
    mut enter: impl FnMut(&Path, FileType) -> bool,
) -> Result<Vec<(PathBuf, u64)>> {
    let io = |path: &Path, source: std::io::Error| -> CoreError {
        petalfall_base::Error::Io {
            path: path.to_path_buf(),
            source,
        }
        .into()
    };
    let mut files = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(current) = pending.pop() {
        let entries = match std::fs::read_dir(&current) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(source) => return Err(io(&current, source)),
        };
        for entry in entries {
            let entry = entry.map_err(|source| io(&current, source))?;
            let path = entry.path();
            let file_type = match entry.file_type() {
                Ok(file_type) => file_type,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                Err(source) => return Err(io(&path, source)),
            };
            if file_type.is_file() {
                match entry.metadata() {
                    Ok(meta) => files.push((path, meta.len())),
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(source) => return Err(io(&path, source)),
                }
            } else if enter(&path, file_type) && file_type.is_dir() {
                pending.push(path);
            }
        }
    }
    Ok(files)
}

/// 逐个删除，删不掉的计数跳过；已经不在的不算。阻塞函数。
fn delete_unused(game_dir: &Path, unused: Vec<(PathBuf, u64)>) -> CleanupOutcome {
    let (mut deleted_files, mut deleted_bytes, mut failed_files) = (0u64, 0u64, 0u64);
    let mut emptied = BTreeSet::new();
    for (path, size) in unused {
        match std::fs::remove_file(&path) {
            Ok(()) => {
                deleted_files += 1;
                deleted_bytes += size;
                if let Some(parent) = path.parent() {
                    emptied.insert(parent.to_path_buf());
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                failed_files += 1;
                if failed_files <= LOGGED_FAILURES {
                    tracing::warn!(path = %path.display(), error = %err, "删除不再使用的文件失败");
                }
            }
        }
    }
    prune_empty_dirs(game_dir, &emptied);
    CleanupOutcome::Cleaned {
        deleted_files,
        deleted_bytes,
        failed_files,
    }
}

/// 删过文件的目录空了就删掉，再往上一层，到清理范围的根为止（根本身留着）；目录里还有别的就停。几千个资源对象
/// 删完会留下几百个空的分桶目录。删不掉只记日志：文件已经删了，空目录留着不影响什么。
fn prune_empty_dirs(game_dir: &Path, emptied: &BTreeSet<PathBuf>) {
    let roots: Vec<PathBuf> = SWEPT_ROOTS
        .iter()
        .map(|root| {
            root.split('/')
                .fold(game_dir.to_path_buf(), |p, s| p.join(s))
        })
        .collect();
    // 路径按段比较，子目录排在父目录之后：倒着走先删深的。
    for dir in emptied.iter().rev() {
        let mut current = dir.as_path();
        while roots
            .iter()
            .any(|root| current != root.as_path() && current.starts_with(root))
        {
            match remove_if_empty(current) {
                Ok(true) => {}
                Ok(false) => break,
                Err(err) => {
                    tracing::warn!(dir = %current.display(), error = %err, "删除空目录失败");
                    break;
                }
            }
            let Some(parent) = current.parent() else {
                break;
            };
            current = parent;
        }
    }
}

/// 目录空着就删掉；已经不在也算删掉了。
fn remove_if_empty(dir: &Path) -> std::io::Result<bool> {
    match std::fs::read_dir(dir) {
        Ok(mut entries) => {
            if entries.next().is_some() {
                return Ok(false);
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(err) => return Err(err),
    }
    match std::fs::remove_dir(dir) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::instances::tests::{petalfall_at, write_base_record};

    fn put(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// `root` 下以 `/` 分隔的相对路径。
    fn at(root: &Path, relative: &str) -> PathBuf {
        relative
            .split('/')
            .fold(root.to_path_buf(), |p, s| p.join(s))
    }

    /// 写版本 JSON，返回它的字节数。
    fn put_version(game: &Path, id: &str, json: &Value) -> u64 {
        let text = json.to_string();
        put(
            &at(game, &format!("versions/{id}/{id}.json")),
            text.as_bytes(),
        );
        text.len() as u64
    }

    fn hash(digit: char) -> String {
        std::iter::repeat_n(digit, 40).collect()
    }

    fn artifact(name: &str, path: &str) -> Value {
        json!({
            "name": name,
            "downloads": {"artifact": {
                "path": path, "sha1": "0", "size": 1, "url": "https://example.invalid/x.jar"
            }}
        })
    }

    /// 只在 `os` 上用的库。
    fn artifact_on(name: &str, path: &str, os: &str) -> Value {
        let mut library = artifact(name, path);
        library["rules"] = json!([{"action": "allow", "os": {"name": os}}]);
        library
    }

    /// 原版、继承它的 Fabric 实例、别的启动器装的自包含版本（坐标与盘上目录大小写不同）、Forge 版本与旧版资源布局的
    /// 版本用到的都留着：库、本平台的 natives、日志配置、资源索引与对象、处理器产物目录、展开过的旧版资源。没有版本
    /// 用到的库（别的平台的 natives、安装器工具、早已删掉的实例留下的）、资源索引、对象、日志配置与展开目录都删掉，
    /// 删空的目录一并删掉，清理范围的根与游戏自己写的 `assets/skins` 不动。没有版本 JSON 的半截目录不拦清理。
    #[tokio::test]
    async fn only_files_no_version_uses_are_cleaned() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let game = petalfall.game_dir().to_path_buf();
        let (used, stale) = (hash('a'), hash('b'));
        let index = json!({"objects": {"minecraft/lang/zh_cn.json": {"hash": used, "size": 3}}});
        put_version(
            &game,
            "1.21.1",
            &json!({
                "id": "1.21.1",
                "mainClass": "net.minecraft.client.main.Main",
                "assetIndex": {"id": "17", "sha1": "0", "size": 1, "url": "https://example.invalid/17.json"},
                "logging": {"client": {
                    "argument": "-Dlog4j.configurationFile=${path}", "type": "log4j2-xml",
                    "file": {"id": "client-1.12.xml", "sha1": "0", "size": 1, "url": "https://example.invalid/l.xml"}
                }},
                "libraries": [
                    artifact("com.mojang:brigadier:1.3.10", "com/mojang/brigadier/1.3.10/brigadier-1.3.10.jar"),
                    artifact_on(
                        "org.lwjgl:lwjgl:3.3.3:natives-windows",
                        "org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-windows.jar",
                        "windows"
                    ),
                    artifact_on(
                        "org.lwjgl:lwjgl:3.3.3:natives-linux",
                        "org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-linux.jar",
                        "linux"
                    )
                ]
            }),
        );
        put_version(
            &game,
            "Fabric 生存",
            &json!({
                "id": "Fabric 生存",
                "inheritsFrom": "1.21.1",
                "libraries": [{"name": "net.fabricmc:fabric-loader:0.16.10", "url": "https://maven.fabricmc.net/"}]
            }),
        );
        put_version(
            &game,
            "别处装的",
            &json!({
                "id": "别处装的",
                "libraries": [{"name": "com.Example:CaseLib:1", "url": "https://example.invalid/"}]
            }),
        );
        put_version(
            &game,
            "机械动力",
            &json!({
                "id": "机械动力",
                "arguments": {"game": [
                    "--launchTarget", "forgeclient", "--fml.forgeVersion", "47.3.33",
                    "--fml.mcVersion", "1.20.1", "--fml.mcpVersion", "20230612.114412"
                ], "jvm": []},
                "libraries": [artifact(
                    "net.minecraftforge:fmlloader:1.20.1-47.3.33",
                    "net/minecraftforge/fmlloader/1.20.1-47.3.33/fmlloader-1.20.1-47.3.33.jar"
                )]
            }),
        );
        put_version(
            &game,
            "1.5.2",
            &json!({
                "id": "1.5.2",
                "assetIndex": {"id": "pre-1.6", "sha1": "0", "size": 1, "url": "https://example.invalid/p.json"}
            }),
        );
        put(&at(&game, "versions/半截/半截.jar"), b"jar");

        let kept = [
            "libraries/com/mojang/brigadier/1.3.10/brigadier-1.3.10.jar".to_owned(),
            "libraries/org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-windows.jar".to_owned(),
            "libraries/net/fabricmc/fabric-loader/0.16.10/fabric-loader-0.16.10.jar".to_owned(),
            "libraries/com/example/caselib/1/caselib-1.jar".to_owned(),
            "libraries/net/minecraftforge/fmlloader/1.20.1-47.3.33/fmlloader-1.20.1-47.3.33.jar"
                .to_owned(),
            "libraries/net/minecraftforge/forge/1.20.1-47.3.33/forge-1.20.1-47.3.33-client.jar"
                .to_owned(),
            "libraries/net/minecraft/client/1.20.1-20230612.114412/nested/client-srg.jar"
                .to_owned(),
            "assets/log_configs/client-1.12.xml".to_owned(),
            format!("assets/objects/aa/{used}"),
            "assets/virtual/pre-1.6/sound/rain.ogg".to_owned(),
            "assets/skins/ab/abcdef".to_owned(),
        ];
        for path in &kept {
            put(&at(&game, path), b"kept");
        }
        put(
            &at(&game, "assets/indexes/17.json"),
            index.to_string().as_bytes(),
        );
        let removed = [
            (
                "libraries/org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-linux.jar".to_owned(),
                5,
            ),
            (
                "libraries/net/minecraftforge/installertools/1.4.1/installertools-1.4.1.jar"
                    .to_owned(),
                7,
            ),
            ("libraries/old/thing/1/thing-1.jar".to_owned(), 3),
            ("assets/indexes/8.json".to_owned(), 4),
            (format!("assets/objects/bb/{stale}"), 6),
            ("assets/log_configs/client-1.7.xml".to_owned(), 2),
            ("assets/virtual/legacy/sound/rain.ogg".to_owned(), 9),
        ];
        for (path, size) in &removed {
            put(&at(&game, path), &vec![0u8; *size]);
        }
        let removed_bytes: u64 = removed.iter().map(|(_, size)| *size as u64).sum();

        let usage = petalfall.disk_usage().await.unwrap();
        assert_eq!(
            usage.unused,
            UnusedFiles::Known {
                files: removed.len() as u64,
                bytes: removed_bytes,
            }
        );

        let outcome = petalfall.clean_unused_files().await.unwrap();

        assert_eq!(
            outcome,
            CleanupOutcome::Cleaned {
                deleted_files: removed.len() as u64,
                deleted_bytes: removed_bytes,
                failed_files: 0,
            }
        );
        for path in &kept {
            assert!(at(&game, path).is_file(), "{path}");
        }
        assert!(at(&game, "assets/indexes/17.json").is_file());
        for (path, _) in &removed {
            assert!(!at(&game, path).exists(), "{path}");
        }
        for emptied in [
            "libraries/old",
            "libraries/net/minecraftforge/installertools",
            "assets/objects/bb",
            "assets/virtual/legacy",
        ] {
            assert!(!at(&game, emptied).exists(), "{emptied}");
        }
        for root in [
            "assets/virtual",
            "assets/log_configs",
            "libraries/org/lwjgl/lwjgl/3.3.3",
        ] {
            assert!(at(&game, root).is_dir(), "{root}");
        }
        assert_eq!(
            petalfall.disk_usage().await.unwrap().unused,
            UnusedFiles::Known { files: 0, bytes: 0 }
        );
    }

    /// 自己的版本 JSON 读不懂、继承的版本不存在：都推不出它们用到的文件，统计与清理都交回这两个版本，什么都不删；
    /// 继承的版本不存在的单独记作父版本缺失。没有版本 JSON 的半截目录不在其中。
    #[tokio::test]
    async fn versions_whose_files_are_unknown_block_the_cleanup() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let game = petalfall.game_dir().to_path_buf();
        put_version(&game, "好的", &json!({"id": "好的"}));
        put(&at(&game, "versions/坏的/坏的.json"), b"{oops");
        put_version(
            &game,
            "缺前置",
            &json!({"id": "缺前置", "inheritsFrom": "不存在"}),
        );
        put(&at(&game, "versions/半截/半截.jar"), b"jar");
        let stale = at(&game, "libraries/old/thing/1/thing-1.jar");
        put(&stale, b"old");
        let unresolved = vec![
            UnresolvedVersion {
                id: "坏的".to_owned(),
                reason: UnresolvedReason::VersionJson,
                kind: UnresolvedKind::Instance,
            },
            UnresolvedVersion {
                id: "缺前置".to_owned(),
                reason: UnresolvedReason::MissingParent,
                kind: UnresolvedKind::Instance,
            },
        ];

        let usage = petalfall.disk_usage().await.unwrap();
        assert_eq!(usage.unused, UnusedFiles::Unresolved(unresolved.clone()));
        assert_eq!(usage.libraries_bytes, 3, "占用照常统计");

        let outcome = petalfall.clean_unused_files().await.unwrap();

        assert_eq!(outcome, CleanupOutcome::Unresolved(unresolved));
        assert!(stale.is_file());
    }

    /// 目录名以点结尾的版本不按名字读继承链，只按它自己的版本 JSON 算在用的文件，不拦清理；它写的 `inheritsFrom`
    /// 不去找，父版本不在也不算缺。Windows 上建不出这种目录，扫描结果直接造。
    #[tokio::test]
    async fn versions_with_unsafe_names_count_only_their_own_json() {
        let tmp = tempfile::tempdir().unwrap();
        let layout = GameLayout::new(tmp.path());
        let json: petalfall_version::VersionJson = serde_json::from_value(json!({
            "id": "怪名.",
            "inheritsFrom": "不存在",
            "libraries": [artifact("com.mojang:brigadier:1.3.10", "com/mojang/brigadier/1.3.10/brigadier-1.3.10.jar")]
        }))
        .unwrap();
        let dir = tmp.path().join("versions").join("怪名.");
        let versions = Versions {
            scan: VersionScan {
                versions: vec![DiscoveredVersion {
                    id: "怪名.".to_owned(),
                    json_path: dir.join("怪名..json"),
                    jar_path: dir.join("怪名..jar"),
                    dir,
                    loaders: Vec::new(),
                    json,
                }],
                broken: Vec::new(),
            },
            hidden: HashSet::new(),
            removable: HashSet::new(),
            linked: HashSet::new(),
        };

        let in_use = files_in_use(
            &layout,
            &RuntimeContext::new(petalfall_version::OsName::Windows, "x86_64", 64),
            &versions,
        )
        .await
        .unwrap_or_else(|unresolved| panic!("不该拦住清理：{unresolved:?}"));

        assert!(in_use.covers("libraries/com/mojang/brigadier/1.3.10/brigadier-1.3.10.jar"));
        assert!(!in_use.covers("libraries/old/thing/1/thing-1.jar"));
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

    /// 以目录联接放进 `versions/` 的版本：实例库不列它，但它用到的库照样算在用，统计不算作可清理，清理也不删。
    #[tokio::test]
    async fn versions_linked_into_the_game_dir_keep_their_files() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let game = petalfall.game_dir().to_path_buf();
        let elsewhere = tmp.path().join("elsewhere");
        put_version(
            &elsewhere,
            "linked",
            &json!({
                "id": "linked",
                "libraries": [artifact(
                    "com.mojang:brigadier:1.3.10",
                    "com/mojang/brigadier/1.3.10/brigadier-1.3.10.jar"
                )]
            }),
        );
        std::fs::create_dir_all(game.join(VERSIONS_DIR)).unwrap();
        link_dir(
            &at(&game, "versions/linked"),
            &at(&elsewhere, "versions/linked"),
        );
        let used = at(
            &game,
            "libraries/com/mojang/brigadier/1.3.10/brigadier-1.3.10.jar",
        );
        put(&used, b"used");
        let stale = at(&game, "libraries/old/thing/1/thing-1.jar");
        put(&stale, b"old");

        let usage = petalfall.disk_usage().await.unwrap();
        assert_eq!(usage.unused, UnusedFiles::Known { files: 1, bytes: 3 });

        let outcome = petalfall.clean_unused_files().await.unwrap();

        assert_eq!(
            outcome,
            CleanupOutcome::Cleaned {
                deleted_files: 1,
                deleted_bytes: 3,
                failed_files: 0,
            }
        );
        assert!(used.is_file());
        assert!(!stale.exists());
    }

    /// 挡住清理的版本写明各是哪一种：实例库列出的实例、依赖版本卡清理得了的依赖版本、依赖版本卡清理不了的依赖
    /// 版本、以目录联接放进来的版本（版本 JSON 坏了照样列出）。清理不了的有两种：别的启动器装的加载器版本（不在
    /// 依赖版本记录里，有实例继承着才藏起来），与记录里却有玩家的实例继承着的。统计与清理交回的一样。
    #[tokio::test]
    async fn unresolved_versions_tell_instances_base_versions_and_linked_apart() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let game = petalfall.game_dir().to_path_buf();
        put_version(
            &game,
            "缺前置",
            &json!({"id": "缺前置", "inheritsFrom": "不存在"}),
        );
        put_version(
            &game,
            "neoforge-21.1.1",
            &json!({"id": "neoforge-21.1.1", "inheritsFrom": "1.21.1"}),
        );
        put_version(
            &game,
            "fabric-loader-0.16.10-1.20.1",
            &json!({
                "id": "fabric-loader-0.16.10-1.20.1",
                "inheritsFrom": "1.20.1",
                "libraries": [{"name": "net.fabricmc:fabric-loader:0.16.10", "url": "https://maven.fabricmc.net/"}]
            }),
        );
        put_version(
            &game,
            "PCL 生存",
            &json!({"id": "PCL 生存", "inheritsFrom": "fabric-loader-0.16.10-1.20.1"}),
        );
        put_version(
            &game,
            "neoforge-21.4.1",
            &json!({"id": "neoforge-21.4.1", "inheritsFrom": "1.21.4"}),
        );
        put_version(
            &game,
            "叠加",
            &json!({"id": "叠加", "inheritsFrom": "neoforge-21.4.1"}),
        );
        write_base_record(&game, &["neoforge-21.1.1", "neoforge-21.4.1"]);
        let elsewhere = tmp.path().join("elsewhere");
        put(&at(&elsewhere, "versions/外部/外部.json"), b"{oops");
        link_dir(
            &at(&game, "versions/外部"),
            &at(&elsewhere, "versions/外部"),
        );
        let unresolved = vec![
            UnresolvedVersion {
                id: "fabric-loader-0.16.10-1.20.1".to_owned(),
                reason: UnresolvedReason::MissingParent,
                kind: UnresolvedKind::BaseVersionInUse,
            },
            UnresolvedVersion {
                id: "neoforge-21.1.1".to_owned(),
                reason: UnresolvedReason::MissingParent,
                kind: UnresolvedKind::BaseVersion,
            },
            UnresolvedVersion {
                id: "neoforge-21.4.1".to_owned(),
                reason: UnresolvedReason::MissingParent,
                kind: UnresolvedKind::BaseVersionInUse,
            },
            UnresolvedVersion {
                id: "PCL 生存".to_owned(),
                reason: UnresolvedReason::MissingParent,
                kind: UnresolvedKind::Instance,
            },
            UnresolvedVersion {
                id: "叠加".to_owned(),
                reason: UnresolvedReason::MissingParent,
                kind: UnresolvedKind::Instance,
            },
            UnresolvedVersion {
                id: "外部".to_owned(),
                reason: UnresolvedReason::VersionJson,
                kind: UnresolvedKind::Linked,
            },
            UnresolvedVersion {
                id: "缺前置".to_owned(),
                reason: UnresolvedReason::MissingParent,
                kind: UnresolvedKind::Instance,
            },
        ];

        let usage = petalfall.disk_usage().await.unwrap();
        assert_eq!(usage.unused, UnusedFiles::Unresolved(unresolved.clone()));

        let outcome = petalfall.clean_unused_files().await.unwrap();

        assert_eq!(outcome, CleanupOutcome::Unresolved(unresolved));
    }

    /// 游戏目录按顶层归类：实例库列出的实例各算各的（按占用从大到小），依赖版本记录里的合进依赖版本，元数据区里的
    /// 存档备份与整合包重试位分开记，其余都是其他文件。数据目录里的托管 Java 含换新版本的暂存，缓存含整合包重试位。
    #[tokio::test]
    async fn usage_splits_the_game_dir_and_the_launcher_files() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let game = petalfall.game_dir().to_path_buf();
        let data = tmp.path();
        let small = put_version(&game, "小的", &json!({"id": "小的"}));
        let big = put_version(&game, "大的", &json!({"id": "大的"}));
        put(&at(&game, "versions/大的/saves/世界/level.dat"), &[0; 100]);
        let base = put_version(&game, "1.21.1", &json!({"id": "1.21.1"}));
        put(&at(&game, "versions/1.21.1/1.21.1.jar"), &[0; 50]);
        write_base_record(&game, &["1.21.1"]);
        put(&at(&game, "libraries/a/b/1/b-1.jar"), &[0; 10]);
        put(&at(&game, "assets/skins/ab/abcdef"), &[0; 20]);
        put(&at(&game, "saves/共用/level.dat"), &[0; 30]);
        put(&at(&game, "options.txt"), &[0; 5]);
        put(&at(&game, "versions/说明.txt"), &[0; 4]);
        let meta = game.join(PETALFALL_META_DIR);
        put(&at(&meta, "backups/shared/共用/1-auto.zip"), &[0; 40]);
        put(&at(&meta, "modpacks/files-0123abcd-retry/sha1-00"), &[0; 6]);
        put(&at(data, "runtime/21/bin/java.exe"), &[0; 70]);
        put(&at(data, "runtime-update/21/bin/java.exe"), &[0; 8]);
        put(&at(data, "cache/meta/version_manifest.json"), &[0; 9]);
        put(&at(data, "cache/skins/x.png"), &[0; 3]);

        let usage = petalfall.disk_usage().await.unwrap();

        // 依赖版本记录与核对时写下的数据格式记号
        let meta_files: u64 = std::fs::read_dir(&meta)
            .unwrap()
            .map(|entry| entry.unwrap().metadata().unwrap())
            .filter(|meta| meta.is_file())
            .map(|meta| meta.len())
            .sum();
        assert_eq!(
            usage,
            DiskUsage {
                instances: vec![
                    InstanceUsage {
                        id: "大的".to_owned(),
                        bytes: big + 100,
                    },
                    InstanceUsage {
                        id: "小的".to_owned(),
                        bytes: small,
                    },
                ],
                base_versions_bytes: base + 50,
                libraries_bytes: 10,
                assets_bytes: 20,
                other_bytes: 30 + 5 + 4 + meta_files,
                java_bytes: 78,
                world_backups_bytes: 40,
                cache_bytes: 9 + 3 + 6,
                unused: UnusedFiles::Known {
                    files: 1,
                    bytes: 10,
                },
            }
        );
    }

    /// 硬链接到同一份内容的几个文件只计一次：共享池里有的归其他文件，池外两个实例之间的归名字在前的那个；游戏目录外
    /// 还有链接的照常计一次，内容相同但各占空间的副本各计各的。
    #[tokio::test]
    async fn hard_linked_files_count_once() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let game = petalfall.game_dir().to_path_buf();
        let first = put_version(&game, "a", &json!({"id": "a"}));
        let second = put_version(&game, "b", &json!({"id": "b"}));
        let link = |from: &str, to: &str| {
            let to = at(&game, to);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::hard_link(at(&game, from), to).unwrap();
        };
        let pool = ".petalfall/shared/resourcepacks/共享.zip";
        put(&at(&game, pool), &[0; 200]);
        link(pool, "versions/a/resourcepacks/共享.zip");
        link(pool, "versions/b/resourcepacks/共享.zip");
        link(pool, "resourcepacks/共享.zip");
        let between = "versions/a/shaderpacks/两处.zip";
        put(&at(&game, between), &[0; 70]);
        link(between, "versions/b/shaderpacks/两处.zip");
        let outside = "versions/b/resourcepacks/外面也有.zip";
        put(&at(&game, outside), &[0; 11]);
        link(outside, "../外面.zip");
        put(&at(&game, "versions/a/resourcepacks/副本.zip"), &[1; 30]);
        put(&at(&game, "versions/b/resourcepacks/副本.zip"), &[1; 30]);

        let usage = petalfall.disk_usage().await.unwrap();

        assert_eq!(
            usage.instances,
            [
                InstanceUsage {
                    id: "a".to_owned(),
                    bytes: first + 70 + 30,
                },
                InstanceUsage {
                    id: "b".to_owned(),
                    bytes: second + 11 + 30,
                },
            ]
        );
        // 核对时写下的数据格式记号
        let marks: u64 = std::fs::read_dir(game.join(PETALFALL_META_DIR))
            .unwrap()
            .map(|entry| entry.unwrap().metadata().unwrap())
            .filter(|meta| meta.is_file())
            .map(|meta| meta.len())
            .sum();
        assert_eq!(usage.other_bytes, 200 + marks);
    }

    /// 没有跳过任何目录与文件的清理结果。
    fn cleaned(files: u64, bytes: u64) -> CleanCacheOutcome {
        CleanCacheOutcome {
            files,
            bytes,
            failed_files: 0,
            skipped: Vec::new(),
        }
    }

    /// 有文件正被别的程序占用：跳过并计数，同一目录与其他缓存目录里其余的照删；放开后再清理一次就清掉。
    #[cfg(windows)]
    #[tokio::test]
    async fn cleanup_counts_busy_files_and_clears_the_rest() {
        use std::os::windows::fs::OpenOptionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let petalfall = petalfall_at(data);
        let busy = ["cache/art/busy", "cache/meta/busy"];
        let free = [
            "cache/art/image",
            "cache/shots/a.jpg",
            "cache/top",
            ".minecraft/.petalfall/modpacks/retry/b",
        ];
        for file in busy.into_iter().chain(free) {
            put(&at(data, file), b"abc");
        }
        let held: Vec<File> = busy
            .iter()
            .map(|file| {
                File::options()
                    .read(true)
                    .share_mode(0)
                    .open(at(data, file))
                    .unwrap()
            })
            .collect();

        assert_eq!(
            petalfall.clean_launcher_cache().await.unwrap(),
            CleanCacheOutcome {
                failed_files: 2,
                ..cleaned(4, 12)
            }
        );
        for file in free {
            assert!(!at(data, file).exists(), "{file}");
        }
        assert!(!at(data, "cache/shots").exists());

        drop(held);
        for file in busy {
            assert_eq!(std::fs::read(at(data, file)).unwrap(), b"abc");
        }
        assert_eq!(
            petalfall.clean_launcher_cache().await.unwrap(),
            cleaned(2, 6)
        );
        assert!(!at(data, "cache/art").exists());
    }

    #[tokio::test]
    async fn cleanup_matches_cache_usage_and_keeps_unrelated_files() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let mut petalfall = petalfall_at(data);
        petalfall.set_cache_directory(Some(data.join("custom")));
        for file in [
            "cache/art/image",
            "cache/shots/a.jpg",
            "custom/meta/index",
            "custom/modpacks/a",
            ".minecraft/.petalfall/modpacks/retry/b",
        ] {
            put(&at(data, file), b"abc");
        }
        std::fs::create_dir_all(at(data, "cache/empty/nested")).unwrap();
        let keep = [
            "config.json",
            "accounts/secret",
            "runtime/java",
            "logs/latest",
            "custom/notes",
            ".minecraft/.petalfall/backups/shared/w/a.zip",
            ".minecraft/versions/a/saves/w/level.dat",
        ];
        for file in keep {
            put(&at(data, file), b"keep");
        }
        assert_eq!(petalfall.disk_usage().await.unwrap().cache_bytes, 15);
        assert_eq!(
            petalfall.clean_launcher_cache().await.unwrap(),
            cleaned(5, 15)
        );
        assert_eq!(petalfall.disk_usage().await.unwrap().cache_bytes, 0);
        assert!(!at(data, "cache/empty").exists());
        assert!(!at(data, "cache/art").exists());
        for file in keep {
            assert_eq!(std::fs::read(at(data, file)).unwrap(), b"keep");
        }
        assert_eq!(
            petalfall.clean_launcher_cache().await.unwrap(),
            CleanCacheOutcome::default()
        );
    }

    /// 认领的受限文件与手动下载的原版材质落樱不会自己重新下载：清理时留着，缓存大小也不计。设了缓存目录后，默认
    /// 位置里原来认领的同样留着。
    #[tokio::test]
    async fn cleanup_keeps_what_the_player_downloaded_by_hand() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let mut petalfall = petalfall_at(data);
        let keep = [
            "cache/modpacks/claims/curseforge-1/a.jar",
            "cache/vanilla-art/.download-cache/textures/block/stone.png",
        ];
        let cached = [
            "cache/modpacks/pack-retry/pack.zip",
            "cache/vanilla-art/1.21.1/manifest.json",
        ];
        for file in keep {
            put(&at(data, file), b"keep");
        }
        for file in cached {
            put(&at(data, file), b"abc");
        }
        assert_eq!(petalfall.disk_usage().await.unwrap().cache_bytes, 6);
        assert_eq!(
            petalfall.clean_launcher_cache().await.unwrap(),
            cleaned(2, 6)
        );
        for file in cached {
            assert!(!at(data, file).parent().unwrap().exists(), "{file}");
        }

        petalfall.set_cache_directory(Some(data.join("custom")));
        let claimed = "custom/modpacks/claims/curseforge-2/b.jar";
        put(&at(data, claimed), b"keep");
        put(&at(data, "custom/modpacks/pack-retry/pack.zip"), b"abc");
        assert_eq!(petalfall.disk_usage().await.unwrap().cache_bytes, 3);
        assert_eq!(
            petalfall.clean_launcher_cache().await.unwrap(),
            cleaned(1, 3)
        );
        for file in keep.into_iter().chain([claimed]) {
            assert_eq!(std::fs::read(at(data, file)).unwrap(), b"keep");
        }
        assert_eq!(petalfall.disk_usage().await.unwrap().cache_bytes, 0);
    }

    #[tokio::test]
    async fn cleanup_skips_links_and_custom_cache_inside_an_instance() {
        let tmp = tempfile::tempdir().unwrap();
        let mut petalfall = petalfall_at(tmp.path());
        let instance = petalfall.game_dir().join("versions").join("a");
        let keep = at(&instance, "meta/config");
        put(&keep, b"keep");
        petalfall.set_cache_directory(Some(instance.clone()));
        let cache = tmp.path().join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        link_dir(&cache.join("link"), &instance);
        let outcome = petalfall.clean_launcher_cache().await.unwrap();
        assert_eq!((outcome.files, outcome.bytes), (0, 0));
        assert_eq!(
            outcome.skipped,
            vec![
                SkippedCacheDir {
                    path: cache.join("link"),
                    reason: CacheSkipReason::Linked,
                },
                SkippedCacheDir {
                    path: instance.join("meta"),
                    reason: CacheSkipReason::Protected,
                },
            ]
        );
        assert_eq!(std::fs::read(keep).unwrap(), b"keep");
        assert!(cache.join("link").is_symlink());
    }

    /// 数据目录在联接后面、自定义的缓存目录本身是联接：都是玩家把目录搬到了别处，照常清理。
    #[tokio::test]
    async fn cleanup_works_when_the_chosen_directories_are_behind_links() {
        let tmp = tempfile::tempdir().unwrap();
        let moved = tmp.path().join("moved");
        std::fs::create_dir_all(&moved).unwrap();
        link_dir(&tmp.path().join("appdata"), &moved);
        let data = at(tmp.path(), "appdata/Petalfall");
        let mut petalfall = petalfall_at(&data);
        put(&at(&moved, "Petalfall/cache/art/image"), b"abc");
        put(
            &at(
                &moved,
                "Petalfall/.minecraft/.petalfall/modpacks/retry/file",
            ),
            b"abc",
        );
        let elsewhere = tmp.path().join("elsewhere");
        put(&elsewhere.join("meta").join("index"), b"abc");
        let custom = tmp.path().join("custom");
        link_dir(&custom, &elsewhere);
        petalfall.set_cache_directory(Some(custom));

        assert_eq!(petalfall.disk_usage().await.unwrap().cache_bytes, 9);
        assert_eq!(
            petalfall.clean_launcher_cache().await.unwrap(),
            cleaned(3, 9)
        );
        assert_eq!(petalfall.disk_usage().await.unwrap().cache_bytes, 0);
    }

    /// 落樱自己建的那几级是联接时不进去删，交回是哪一处；自定义的缓存目录经联接指进实例里，按写法看不出重叠，仍要
    /// 认出来。
    #[tokio::test]
    async fn cleanup_reports_linked_levels_and_a_link_into_an_instance() {
        let tmp = tempfile::tempdir().unwrap();
        let mut petalfall = petalfall_at(tmp.path());
        let game = petalfall.game_dir().to_path_buf();
        let instance = game.join("versions").join("a");
        let kept = [
            at(&instance, "meta/config"),
            at(tmp.path(), "elsewhere/modpacks/retry/file"),
        ];
        for file in &kept {
            put(file, b"keep");
        }
        let meta = game.join(PETALFALL_META_DIR);
        link_dir(&meta, &tmp.path().join("elsewhere"));
        let custom = tmp.path().join("custom");
        link_dir(&custom, &instance);
        petalfall.set_cache_directory(Some(custom.clone()));
        put(&at(tmp.path(), "cache/art/image"), b"abc");

        let outcome = petalfall.clean_launcher_cache().await.unwrap();

        assert_eq!((outcome.files, outcome.bytes), (1, 3));
        assert_eq!(
            outcome.skipped,
            vec![
                SkippedCacheDir {
                    path: custom.join("meta"),
                    reason: CacheSkipReason::Protected,
                },
                SkippedCacheDir {
                    path: meta,
                    reason: CacheSkipReason::Linked,
                },
            ]
        );
        for file in &kept {
            assert_eq!(std::fs::read(file).unwrap(), b"keep");
        }
    }

    #[tokio::test]
    async fn registered_shot_rebuilds_its_thumbnail_after_cleanup() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let service = petalfall.texture_service();
        let dir = tmp.path().join("screenshots");
        std::fs::create_dir_all(&dir).unwrap();
        image::RgbImage::new(8, 8)
            .save(dir.join("screen.png"))
            .unwrap();
        let files = petalfall_instance::list_screenshots(tmp.path())
            .await
            .unwrap();
        let shots = service.register_shots(&dir, files).await.unwrap();
        let url = format!("/shot-thumb/{}", shots[0].key);
        assert_eq!(service.respond(&url, None).await.status(), 200);
        let cleaned = petalfall.clean_launcher_cache().await.unwrap();
        assert_eq!(cleaned.files, 1);
        assert!(cleaned.bytes > 0);
        assert_eq!(service.respond(&url, None).await.status(), 200);
        assert_eq!(
            petalfall.disk_usage().await.unwrap().cache_bytes,
            cleaned.bytes
        );
        assert!(!petalfall.game_dir().exists());
    }

    /// 游戏目录还不存在：游戏目录各项为 0，落樱自己的照常统计，也不因为统计一下就把目录建出来。
    #[tokio::test]
    async fn absent_game_dir_counts_only_the_launcher_files() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        put(&at(tmp.path(), "runtime/17/release"), &[0; 7]);

        let usage = petalfall.disk_usage().await.unwrap();

        assert!(usage.instances.is_empty());
        assert_eq!(
            (usage.libraries_bytes, usage.other_bytes, usage.java_bytes),
            (0, 0, 7)
        );
        assert_eq!(usage.unused, UnusedFiles::Known { files: 0, bytes: 0 });
        assert!(!petalfall.game_dir().exists());
    }
}
