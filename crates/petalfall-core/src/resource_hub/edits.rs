//! 先生成本次要改动的目录与文件清单，外壳占齐实例后才执行。池锁覆盖计划到落盘的整个过程。
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use petalfall_instance::{
    Disposer, PackKind, read_instance_packs, select_shader, set_enabled_resource_packs,
};
use serde::{Deserialize, Serialize};
use tokio::sync::OwnedMutexGuard;

use super::catalog::{Entry, Group, PackDirs, WorkDir, mergeable, pool_root, scan};
use super::storage::{FileId, PackDigests, identify, link_volume, place, replace};
use super::{CoreError, GuardMode, Petalfall, Result, invalid, io_error};
use crate::modfs::{ensure_not_held, is_plain_file_name};
use crate::pack_folder;
use crate::resources::{SETTINGS_LOCKS, dispose};

#[derive(Debug, Deserialize)]
pub struct GlobalPackTarget {
    #[serde(alias = "instanceId")]
    pub instance_id: String,
    #[serde(alias = "fileName")]
    pub file_name: String,
}

#[derive(Default, Debug, Serialize)]
pub struct DeduplicatePacksResult {
    pub merged_packs: u32,
    pub replaced_copies: u32,
    pub reclaimed_bytes: u64,
}

enum Change {
    Add {
        from: PathBuf,
        to: PathBuf,
        copy: bool,
    },
    Link {
        pool: PathBuf,
        target: PathBuf,
        expected: FileId,
    },
    Remove {
        path: PathBuf,
        name: String,
        /// 要清理启用项的工作目录，移除共享池的主文件时为空。
        works: Vec<PathBuf>,
        expected: Option<FileId>,
    },
}

/// 目录共用时必须连同所有使用者一起占住。放弃计划会释放池锁，不写包文件。
pub struct PackPlan {
    _lock: OwnedMutexGuard<()>,
    kind: PackKind,
    dirs: PackDirs,
    /// 读不出工作目录的实例，点名到它才报错。
    unreadable: BTreeMap<String, CoreError>,
    affected: BTreeSet<String>,
    pool: PathBuf,
    /// 池所在的卷，见 [`link_volume`]。
    volume: Option<u64>,
    digests: Arc<PackDigests>,
    changes: Vec<Change>,
    merged: HashSet<PathBuf>,
}

fn check_name(name: &str) -> Result<()> {
    if !is_plain_file_name(name) || petalfall_version::check_path_segment(name).is_err() {
        return Err(invalid(format!("包名称不合法：{name}")));
    }
    Ok(())
}

fn check_zip(name: &str) -> Result<()> {
    check_name(name)?;
    if !name.to_ascii_lowercase().ends_with(".zip") {
        return Err(invalid("只有 zip 文件可以加入共享池"));
    }
    Ok(())
}

fn any_running(group: &[WorkDir], running: &[String]) -> bool {
    group.iter().flat_map(|dir| &dir.ids).any(|id| {
        running
            .iter()
            .any(|r| r.to_lowercase() == id.to_lowercase())
    })
}

impl PackPlan {
    /// 实例在扫描期间可能被改名或改了隔离设置，拿到占用后再确认一次。
    pub async fn validate_locations(&self, pf: &Petalfall) -> Result<()> {
        for WorkDir { work, ids, .. } in self.affected_dirs() {
            for id in ids {
                if pf.resolve_working_dir(id).await?.working_dir != *work {
                    return Err(invalid(format!("实例工作目录已改变：{id}")));
                }
            }
        }
        Ok(())
    }

    /// 改动以组为单位，组内的实例要么都受影响，要么都不受影响。
    fn affected_dirs(&self) -> impl Iterator<Item = &WorkDir> {
        self.dirs
            .values()
            .flatten()
            .filter(|dir| dir.ids.iter().any(|id| self.affected.contains(id)))
    }

    pub fn affected_instances(&self) -> impl Iterator<Item = &str> {
        self.affected.iter().map(String::as_str)
    }

    /// 实例所在组的键，见 [`PackDirs`]。
    fn work(&self, id: &str) -> Result<&PathBuf> {
        self.dirs
            .iter()
            .find(|(_, group)| group.iter().any(|dir| dir.ids.iter().any(|x| x == id)))
            .map(|(w, _)| w)
            .ok_or_else(|| crate::CoreError::VersionNotInstalled { id: id.to_owned() })
    }

    /// 只换算成工作目录，不算作受影响：已经挂载好、无需改动的实例可能正在运行游戏，不该拦住对其他实例的更改。
    fn selected(&mut self, ids: &[String]) -> Result<BTreeSet<PathBuf>> {
        if let Some(err) = ids.iter().find_map(|id| self.unreadable.remove(id)) {
            return Err(err);
        }
        ids.iter().map(|id| self.work(id).cloned()).collect()
    }

    /// 共用包文件夹的实例有一个在运行游戏，整组都算在用。
    fn in_use(&self, running: &[String]) -> BTreeSet<PathBuf> {
        self.dirs
            .iter()
            .filter(|(_, group)| any_running(group, running))
            .map(|(work, _)| work.clone())
            .collect()
    }

    /// `required` 是这次点名要改的工作目录，其中有读不出的就报错；其余读不出的不参与这次改动。`incoming` 见 [`scan`]。
    async fn scan(&self, required: &BTreeSet<PathBuf>, incoming: &[u64]) -> Result<Vec<Group>> {
        let (groups, mut failed) = scan(
            self.pool.parent().expect("共享池的分类目录有父目录"),
            &self.dirs,
            self.kind,
            &self.digests,
            incoming,
        )
        .await?;
        match required.iter().find_map(|work| failed.remove(work)) {
            Some(err) => Err(err),
            None => Ok(groups),
        }
    }

    async fn add(&mut self, from: &Path, to: &Path, copy: bool) -> Result<()> {
        if tokio::fs::try_exists(to)
            .await
            .map_err(|e| io_error(to, e))?
            || self
                .changes
                .iter()
                .any(|c| matches!(c, Change::Add {to:old,..} if old == to))
        {
            return Err(invalid(format!("已有同名包：{}", to.display())));
        }
        self.changes.push(Change::Add {
            from: from.to_owned(),
            to: to.to_owned(),
            copy,
        });
        Ok(())
    }

    fn link(&mut self, pool: &Path, entry: &Entry) {
        let expected = entry.file.expect("目录包不进入链接计划").id;
        self.affected.extend(entry.ids().cloned());
        self.changes.push(Change::Link {
            pool: pool.to_owned(),
            target: entry.path(self.kind),
            expected,
        });
    }

    fn remove(&mut self, entry: &Entry) {
        self.affected.extend(entry.ids().cloned());
        self.changes.push(Change::Remove {
            path: entry.path(self.kind),
            name: entry.name.clone(),
            works: entry
                .users
                .iter()
                .map(|(dir, _)| dir.work.clone())
                .collect(),
            expected: entry.file.map(|file| file.id),
        });
    }

    /// 只从实例移除，池里的主文件留着。包文件夹就是共享池的实例做不到：移走的会是主文件，其他实例也不能再挂载它。
    fn remove_from_instance(&mut self, entry: &Entry) -> Result<()> {
        if entry.pooled() {
            return Err(CoreError::PackFolderIsPool {
                instances: entry.ids().cloned().collect(),
                kind: self.kind,
            });
        }
        self.remove(entry);
        Ok(())
    }

    async fn mount(
        &mut self,
        group: &[Entry],
        pool_name: &str,
        selected: &BTreeSet<PathBuf>,
        in_use: &BTreeSet<PathBuf>,
        exact: bool,
    ) -> Result<()> {
        let pool = self.pool.join(pool_name);
        let origin = group
            .iter()
            .find(|e| e.pool() && e.name == pool_name)
            .and_then(|e| e.file)
            .map(|f| f.id);
        for work in selected {
            // 包进了池，这里就已经有了；再放一份会与池里的主文件撞名。
            if self.dirs[work].iter().any(|dir| dir.pooled) {
                continue;
            }
            let mut found = false;
            for entry in group.iter().filter(|e| e.work == *work) {
                found = true;
                // 换成链接只为省空间，这个卷建不成硬链接的不换。游戏运行中的目录已有这个包，留着原来的副本，
                // 不拦住对其他实例的更改。
                if entry.linkable(self.volume) && !entry.linked(origin) && !in_use.contains(work) {
                    self.link(&pool, entry);
                }
            }
            if !found {
                self.affected.extend(
                    self.dirs[work]
                        .iter()
                        .flat_map(|dir| dir.ids.iter().cloned()),
                );
                self.add(
                    &pool,
                    &work.join(pack_folder(self.kind)).join(pool_name),
                    false,
                )
                .await?;
            }
        }
        if exact {
            for entry in group
                .iter()
                .filter(|e| !e.pool() && !selected.contains(&e.work))
            {
                // 独立副本在挂载列表里同样显示为已勾选，取消勾选就是要从实例里移除，不分是不是链接。
                self.remove_from_instance(entry)?;
            }
        }
        Ok(())
    }

    /// 执行前由命令层核对游戏状态。所有包替换都沿用原名，无需重写加载顺序。
    pub async fn apply(self, disposer: impl Disposer + 'static) -> Result<DeduplicatePacksResult> {
        // 资源包与光影的归组可以不同，统一按工作目录的顺序取锁，两种计划同时执行时才不会互相等待。
        let works: BTreeSet<_> = self.affected_dirs().map(|dir| &dir.work).collect();
        let mut guards = Vec::new();
        for work in works {
            guards.push(SETTINGS_LOCKS.slot(work).lock_owned().await);
        }
        let mut result = DeduplicatePacksResult::default();
        let disposer = Arc::new(disposer);
        let mut merged = self.merged;
        for change in self.changes {
            match change {
                Change::Add { from, to, copy } => {
                    tokio::task::spawn_blocking(move || place(&from, &to, copy)).await??;
                }
                Change::Link {
                    pool,
                    target,
                    expected,
                } => {
                    ensure_not_held(vec![target.clone()]).await?;
                    let source = pool.clone();
                    let saved =
                        tokio::task::spawn_blocking(move || -> Result<_> {
                            let before = identify(&target)?;
                            let size = std::fs::metadata(&target)
                                .map_err(|e| io_error(&target, e))?
                                .len();
                            Ok(replace(&source, &target, expected)?
                                .then_some(if before.links == 1 { size } else { 0 }))
                        })
                        .await??;
                    if let Some(bytes) = saved {
                        merged.insert(pool);
                        result.replaced_copies += 1;
                        result.reclaimed_bytes += bytes;
                    }
                }
                Change::Remove {
                    path,
                    name,
                    works,
                    expected,
                } => {
                    let meta = tokio::fs::symlink_metadata(&path)
                        .await
                        .map_err(|e| io_error(&path, e))?;
                    if let Some(expected) = expected {
                        let target = path.clone();
                        if tokio::task::spawn_blocking(move || identify(&target))
                            .await??
                            .id
                            != expected
                        {
                            return Err(invalid(format!("包文件已经变化：{}", path.display())));
                        }
                        ensure_not_held(vec![path.clone()]).await?;
                    } else if !meta.is_dir() {
                        return Err(invalid("原来的目录包已经不存在"));
                    }
                    dispose(&disposer, path).await?;
                    for work in works {
                        disable(&work, self.kind, &name).await?;
                    }
                }
            }
        }
        result.merged_packs = merged.len() as u32;
        Ok(result)
    }
}

async fn disable(work: &Path, kind: PackKind, name: &str) -> Result<()> {
    match kind {
        PackKind::ResourcePack => {
            let packs = read_instance_packs(work).await?;
            let mut enabled: Vec<_> = packs
                .resource_packs
                .into_iter()
                .filter_map(|p| Some((p.entry.load_order?, p.entry.pack.file_name)))
                .collect();
            if petalfall_instance::selected_packs(work, kind)
                .await?
                .iter()
                .any(|n| n == name)
            {
                enabled.sort_by_key(|(order, _)| *order);
                let keep: Vec<_> = enabled
                    .into_iter()
                    .map(|(_, n)| n)
                    .filter(|n| n != name)
                    .collect();
                set_enabled_resource_packs(work, &keep).await?;
            }
        }
        PackKind::Shader => {
            if petalfall_instance::is_pack_active(work, kind, name).await? {
                select_shader(work, None).await?;
            }
        }
    }
    Ok(())
}

impl Petalfall {
    async fn pack_plan(&self, kind: PackKind) -> Result<PackPlan> {
        if self.guard_game_dir(GuardMode::Use).await? == super::GameDirCheck::Absent {
            tokio::fs::create_dir_all(self.game_dir())
                .await
                .map_err(|e| io_error(self.game_dir(), e))?;
            self.guard_game_dir(GuardMode::Use).await?;
        }
        let pool = pool_root(self.game_dir()).join(pack_folder(kind));
        let lock = SETTINGS_LOCKS.slot(&pool).lock_owned().await;
        let folder = pool.clone();
        let volume = tokio::task::spawn_blocking(move || link_volume(&folder)).await??;
        let (dirs, unreadable) = self.pack_dirs(kind).await?;
        Ok(PackPlan {
            _lock: lock,
            kind,
            dirs,
            unreadable,
            affected: BTreeSet::new(),
            pool,
            volume,
            digests: self.pack_digests.clone(),
            changes: Vec::new(),
            merged: HashSet::new(),
        })
    }

    /// 外部文件始终复制，避免外部修改透过链接影响已安装的实例。`running` 是游戏在启动或运行的实例。
    pub async fn import_shared_packs(
        &self,
        kind: PackKind,
        paths: &[String],
        instance_ids: &[String],
        running: &[String],
    ) -> Result<PackPlan> {
        let mut plan = self.pack_plan(kind).await?;
        let selected = plan.selected(instance_ids)?;
        let in_use = plan.in_use(running);
        plan.dirs.retain(|w, _| selected.contains(w));
        let mut files = Vec::new();
        for raw in paths {
            let path = Path::new(raw);
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| invalid("缺少文件名"))?;
            check_zip(name)?;
            let source = path.to_owned();
            let file = tokio::task::spawn_blocking(move || identify(&source)).await??;
            files.push((path, name, file));
        }
        let lengths: Vec<_> = files.iter().map(|(_, _, file)| file.len).collect();
        let groups = plan.scan(&selected, &lengths).await?;
        let mut added = HashSet::new();
        for (path, name, file) in files {
            let unique = lengths.iter().filter(|len| **len == file.len).count() == 1
                && groups.iter().all(|g| g.size != file.len);
            let group = if unique {
                None
            } else {
                let digest = plan.digests.get(path, file).await?;
                if !added.insert(digest.clone()) {
                    continue;
                }
                groups
                    .iter()
                    .find(|g| g.size == file.len && g.digest.as_ref() == Some(&digest))
            };
            let group = group.map_or(&[][..], |g| &g.entries);
            let pool_name = if let Some(p) = group.iter().find(|e| e.pool()) {
                &p.name
            } else {
                plan.add(path, &plan.pool.join(name), true).await?;
                name
            };
            plan.mount(group, pool_name, &selected, &in_use, false)
                .await?;
        }
        Ok(plan)
    }

    /// 把来源实例的文件直接链接进共享池，建不成硬链接时复制一份。已有相同包时复用池内原名。`running` 不豁免来源，
    /// 它在运行游戏时仍会拦下。
    pub async fn promote_pack_to_shared(
        &self,
        kind: PackKind,
        source: &str,
        name: &str,
        ids: &[String],
        running: &[String],
    ) -> Result<PackPlan> {
        check_zip(name)?;
        let mut plan = self.pack_plan(kind).await?;
        let mut selected = plan.selected(ids)?;
        selected.extend(plan.selected(&[source.to_owned()])?);
        let mut in_use = plan.in_use(running);
        in_use.remove(plan.work(source)?);
        plan.dirs.retain(|w, _| selected.contains(w));
        let groups = plan.scan(&selected, &[]).await?;
        let group = groups
            .iter()
            .map(|g| &g.entries)
            .find(|g| {
                g.iter()
                    .any(|e| e.file.is_some() && e.name == name && e.ids().any(|id| id == source))
            })
            .ok_or_else(|| invalid("来源包不存在或为目录"))?;
        let pool_name = if let Some(p) = group.iter().find(|e| e.pool()) {
            &p.name
        } else {
            let work = plan.work(source)?.clone();
            let from = work.join(pack_folder(kind)).join(name);
            // 复制进池时来源自己没有改动，读完之前仍要占住它。
            plan.affected
                .extend(plan.dirs[&work].iter().flat_map(|dir| &dir.ids).cloned());
            plan.add(&from, &plan.pool.join(name), false).await?;
            name
        };
        plan.mount(group, pool_name, &selected, &in_use, false)
            .await?;
        Ok(plan)
    }

    /// 共用包文件夹的实例有一个勾选就保留，全部取消才移除，独立副本也一样。
    pub async fn set_shared_pack_instances(
        &self,
        kind: PackKind,
        name: &str,
        ids: &[String],
        running: &[String],
    ) -> Result<PackPlan> {
        check_zip(name)?;
        let mut plan = self.pack_plan(kind).await?;
        let selected = plan.selected(ids)?;
        let in_use = plan.in_use(running);
        let groups = plan.scan(&selected, &[]).await?;
        let group = groups
            .iter()
            .map(|g| &g.entries)
            .find(|g| {
                g.iter()
                    .any(|e| e.pool() && e.file.is_some() && e.name == name)
            })
            .ok_or_else(|| invalid("共享包不存在或为目录"))?;
        plan.mount(group, name, &selected, &in_use, true).await?;
        Ok(plan)
    }

    /// 运行中的实例连同共用目录一起跳过，不作为来源，也不替换。
    pub async fn deduplicate_packs_to_shared(
        &self,
        kind: PackKind,
        skip: &[String],
    ) -> Result<PackPlan> {
        let mut plan = self.pack_plan(kind).await?;
        plan.dirs.retain(|_, group| !any_running(group, skip));
        for Group { entries, .. } in plan.scan(&BTreeSet::new(), &[]).await? {
            let group = mergeable(&entries, plan.volume);
            let Some((first, origin)) = group.first().and_then(|e| Some((e, e.file?))) else {
                continue;
            };
            let mut pool = plan.pool.join(&first.name);
            if !first.pool() {
                check_zip(&first.name)?;
                let mut n = 2;
                while tokio::fs::try_exists(&pool)
                    .await
                    .map_err(|e| io_error(&pool, e))?
                    || plan
                        .changes
                        .iter()
                        .any(|c| matches!(c, Change::Add {to,..} if to == &pool))
                {
                    pool = plan
                        .pool
                        .join(format!("{} ({n}).zip", &first.name[..first.name.len() - 4]));
                    n += 1;
                }
                plan.affected.extend(first.ids().cloned());
                plan.add(&first.path(kind), &pool, false).await?;
                plan.merged.insert(pool.clone());
            }
            for entry in group
                .iter()
                .filter(|e| !e.pool() && !e.linked(Some(origin.id)))
            {
                plan.link(&pool, entry);
            }
        }
        Ok(plan)
    }

    /// 精确匹配扫描出的条目，共用包文件夹的重复目标只移一次。
    pub async fn remove_global_pack(
        &self,
        kind: PackKind,
        pool_name: Option<&str>,
        targets: &[GlobalPackTarget],
        remove_from_pool: bool,
    ) -> Result<PackPlan> {
        let mut plan = self.pack_plan(kind).await?;
        let selected = plan.selected(
            &targets
                .iter()
                .map(|t| t.instance_id.clone())
                .collect::<Vec<_>>(),
        )?;
        // 从池里移除时，包文件夹就是共享池的实例没点名也会一起失去这个包。
        plan.dirs.retain(|w, group| {
            selected.contains(w) || remove_from_pool && group.iter().any(|dir| dir.pooled)
        });
        let groups = plan.scan(&selected, &[]).await?;
        let mut seen = HashSet::new();
        for target in targets {
            check_name(&target.file_name)?;
            let work = plan.work(&target.instance_id)?;
            let entry = groups
                .iter()
                .flat_map(|g| &g.entries)
                .find(|e| e.work == *work && e.name == target.file_name)
                .ok_or_else(|| invalid("实例中的包不存在"))?;
            if seen.insert(entry.path(kind)) {
                if remove_from_pool {
                    plan.remove(entry);
                } else {
                    plan.remove_from_instance(entry)?;
                }
            }
        }
        if remove_from_pool {
            let name = pool_name.ok_or_else(|| invalid("未指定共享包"))?;
            check_name(name)?;
            // 有实例的包文件夹就是共享池时用实例那一条：文件是同一个，启用项随它一起清理，点名过的不再移第二次。
            let entry = groups
                .iter()
                .flat_map(|g| &g.entries)
                .filter(|e| (e.pool() || e.pooled()) && e.name == name)
                .max_by_key(|e| e.pooled())
                .ok_or_else(|| invalid("共享包不存在"))?;
            if seen.insert(entry.path(kind)) {
                plan.remove(entry);
            }
        }
        Ok(plan)
    }
}
