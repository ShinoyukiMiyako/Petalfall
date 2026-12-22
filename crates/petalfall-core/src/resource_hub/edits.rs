//! 先生成本次要改动的目录与文件清单，外壳占齐实例后才执行。池锁覆盖计划到落盘的整个过程。
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use petalfall_instance::{
    Disposer, PackKind, read_instance_packs, select_shader, set_enabled_resource_packs,
};
use serde::{Deserialize, Serialize};
use tokio::sync::OwnedMutexGuard;

use super::catalog::{Entry, Group, pool_root, scan};
use super::storage::{FileId, PackDigests, identify, place, replace};
use super::{GuardMode, Petalfall, Result, invalid, io_error};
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
        work: PathBuf,
        name: String,
        pool: bool,
        expected: Option<FileId>,
    },
}

/// 目录共用时必须连同所有使用者一起占住。放弃计划会释放池锁，不写包文件。
pub struct PackPlan {
    _lock: OwnedMutexGuard<()>,
    kind: PackKind,
    dirs: BTreeMap<PathBuf, Vec<String>>,
    affected: BTreeSet<String>,
    pool: PathBuf,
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

impl PackPlan {
    /// 实例在扫描期间可能被改名或改了隔离设置，拿到占用后再确认一次。
    pub async fn validate_locations(&self, pf: &Petalfall) -> Result<()> {
        for id in self.affected_instances() {
            if pf.resolve_working_dir(id).await?.working_dir != *self.work(id)? {
                return Err(invalid(format!("实例工作目录已改变：{id}")));
            }
        }
        Ok(())
    }

    pub fn affected_instances(&self) -> impl Iterator<Item = &str> {
        self.affected.iter().map(String::as_str)
    }

    fn work(&self, id: &str) -> Result<&PathBuf> {
        self.dirs
            .iter()
            .find(|(_, ids)| ids.iter().any(|x| x == id))
            .map(|(w, _)| w)
            .ok_or_else(|| crate::CoreError::VersionNotInstalled { id: id.to_owned() })
    }

    /// 只换算成工作目录，不算作受影响：已经挂载好、无需改动的实例可能正在运行游戏，不该拦住对其他实例的更改。
    fn selected(&self, ids: &[String]) -> Result<BTreeSet<PathBuf>> {
        ids.iter().map(|id| self.work(id).cloned()).collect()
    }

    async fn scan(&self, incoming: &[u64]) -> Result<Vec<Group>> {
        scan(
            self.pool.parent().expect("共享池的分类目录有父目录"),
            &self.dirs,
            self.kind,
            &self.digests,
            incoming,
        )
        .await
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
        self.affected.extend(entry.ids.iter().cloned());
        self.changes.push(Change::Link {
            pool: pool.to_owned(),
            target: entry.path(self.kind),
            expected,
        });
    }

    fn remove(&mut self, entry: &Entry) {
        self.affected.extend(entry.ids.iter().cloned());
        self.changes.push(Change::Remove {
            work: entry.work.clone(),
            name: entry.name.clone(),
            pool: entry.pool(),
            expected: entry.file.map(|file| file.id),
        });
    }

    async fn mount(
        &mut self,
        group: &[Entry],
        pool_name: &str,
        selected: &BTreeSet<PathBuf>,
        exact: bool,
    ) -> Result<()> {
        let pool = self.pool.join(pool_name);
        let origin = group
            .iter()
            .find(|e| e.pool() && e.name == pool_name)
            .and_then(|e| e.file)
            .map(|f| f.id);
        for work in selected {
            let mut found = false;
            for entry in group.iter().filter(|e| e.work == *work) {
                found = true;
                if !entry.linked(origin) {
                    self.link(&pool, entry);
                }
            }
            if !found {
                self.affected.extend(self.dirs[work].iter().cloned());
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
                // 同卷的独立副本没有挂载关系，不能仅因内容碰巧相同就删除。
                let copied = entry.name == pool_name
                    && origin.zip(entry.file).is_some_and(|(a, b)| a.0 != b.id.0);
                if entry.linked(origin) || copied {
                    self.remove(entry);
                }
            }
        }
        Ok(())
    }

    /// 执行前由命令层核对游戏状态。所有包替换都沿用原名，无需重写加载顺序。
    pub async fn apply(self, disposer: impl Disposer + 'static) -> Result<DeduplicatePacksResult> {
        let mut guards = Vec::new();
        for (work, ids) in &self.dirs {
            if ids.iter().any(|id| self.affected.contains(id)) {
                guards.push(SETTINGS_LOCKS.slot(work).lock_owned().await);
            }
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
                    work,
                    name,
                    pool,
                    expected,
                } => {
                    let path = work.join(pack_folder(self.kind)).join(&name);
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
                    if !pool {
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
        Ok(PackPlan {
            _lock: lock,
            kind,
            dirs: self.resource_dirs().await?,
            affected: BTreeSet::new(),
            pool,
            digests: self.pack_digests.clone(),
            changes: Vec::new(),
            merged: HashSet::new(),
        })
    }

    /// 外部文件始终复制，避免外部修改透过链接影响已安装的实例。
    pub async fn import_shared_packs(
        &self,
        kind: PackKind,
        paths: &[String],
        instance_ids: &[String],
    ) -> Result<PackPlan> {
        let mut plan = self.pack_plan(kind).await?;
        let selected = plan.selected(instance_ids)?;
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
        let groups = plan.scan(&lengths).await?;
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
            plan.mount(group, pool_name, &selected, false).await?;
        }
        Ok(plan)
    }

    /// 把来源实例的文件直接链接进共享池，已有相同包时复用池内原名。
    pub async fn promote_pack_to_shared(
        &self,
        kind: PackKind,
        source: &str,
        name: &str,
        ids: &[String],
    ) -> Result<PackPlan> {
        check_zip(name)?;
        let mut plan = self.pack_plan(kind).await?;
        let mut selected = plan.selected(ids)?;
        selected.extend(plan.selected(&[source.to_owned()])?);
        plan.dirs.retain(|w, _| selected.contains(w));
        let groups = plan.scan(&[]).await?;
        let group = groups
            .iter()
            .map(|g| &g.entries)
            .find(|g| {
                g.iter().any(|e| {
                    e.file.is_some() && e.name == name && e.ids.iter().any(|id| id == source)
                })
            })
            .ok_or_else(|| invalid("来源包不存在或为目录"))?;
        let pool_name = if let Some(p) = group.iter().find(|e| e.pool()) {
            &p.name
        } else {
            let from = plan.work(source)?.join(pack_folder(kind)).join(name);
            plan.add(&from, &plan.pool.join(name), false).await?;
            name
        };
        plan.mount(group, pool_name, &selected, false).await?;
        Ok(plan)
    }

    /// 同一工作目录有一个实例勾选就保留，全部取消才移除。
    pub async fn set_shared_pack_instances(
        &self,
        kind: PackKind,
        name: &str,
        ids: &[String],
    ) -> Result<PackPlan> {
        check_zip(name)?;
        let mut plan = self.pack_plan(kind).await?;
        let selected = plan.selected(ids)?;
        let groups = plan.scan(&[]).await?;
        let group = groups
            .iter()
            .map(|g| &g.entries)
            .find(|g| {
                g.iter()
                    .any(|e| e.pool() && e.file.is_some() && e.name == name)
            })
            .ok_or_else(|| invalid("共享包不存在或为目录"))?;
        plan.mount(group, name, &selected, true).await?;
        Ok(plan)
    }

    /// 运行中的实例连同共用目录一起跳过，不作为来源，也不替换。
    pub async fn deduplicate_packs_to_shared(
        &self,
        kind: PackKind,
        skip: &[String],
    ) -> Result<PackPlan> {
        let mut plan = self.pack_plan(kind).await?;
        plan.dirs.retain(|_, ids| {
            !ids.iter()
                .any(|id| skip.iter().any(|s| s.to_lowercase() == id.to_lowercase()))
        });
        for Group { entries: group, .. } in plan.scan(&[]).await? {
            let first = &group[0];
            let Some(origin) = first.file else { continue };
            if group.iter().all(|e| e.work == first.work) {
                continue;
            }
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
                plan.affected.extend(first.ids.iter().cloned());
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

    /// 精确匹配扫描出的条目，同一工作目录的重复目标只移一次。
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
        plan.dirs.retain(|w, _| selected.contains(w));
        let groups = plan.scan(&[]).await?;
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
                plan.remove(entry);
            }
        }
        if remove_from_pool {
            let name = pool_name.ok_or_else(|| invalid("未指定共享包"))?;
            check_name(name)?;
            let entry = groups
                .iter()
                .flat_map(|g| &g.entries)
                .find(|e| e.pool() && e.name == name)
                .ok_or_else(|| invalid("共享包不存在"))?;
            plan.remove(entry);
        }
        Ok(plan)
    }
}
