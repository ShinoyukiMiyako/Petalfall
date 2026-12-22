//! 文件按摘要和长度分组，目录包独立列出。池排在实例前面，作为显示名称的首选。
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use petalfall_instance::{
    PETALFALL_META_DIR, PackEntry, PackInfo, PackKind, is_pack_active, read_instance_packs,
};
use serde::Serialize;

use super::storage::{FileId, Identity, identify};
use super::{Petalfall, Result, TextureService, canonical, invalid};
use crate::pack_folder;

#[derive(Debug, Serialize)]
pub struct GlobalPackMount {
    pub instance_id: String,
    pub file_name: String,
    pub active: bool,
    pub linked_to_pool: bool,
    pub shared_workdir: bool,
}

#[derive(Debug, Serialize)]
pub struct GlobalPackItem {
    pub key: String,
    pub file_name: String,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub in_pool: bool,
    pub pool_file_name: Option<String>,
    pub instances: Vec<GlobalPackMount>,
    pub reclaimable_bytes: u64,
}

#[derive(Debug, Serialize)]
pub struct GlobalPackCatalog {
    pub items: Vec<GlobalPackItem>,
    pub total_items: u32,
    pub pooled_items: u32,
    pub total_reclaimable_bytes: u64,
    /// 共用同一个包文件夹的实例，每组至少两个。它们的挂载只能一起改。
    pub shared_folders: Vec<Vec<String>>,
}

#[derive(Clone)]
pub(super) struct WorkDir {
    pub work: PathBuf,
    pub ids: Vec<String>,
}

/// 按包文件夹归组的工作目录，键是组里的第一个，包文件都经它存取。几个工作目录的包文件夹可以联接到同一处：
/// 包文件只有一份，启用项仍各写在各自的设置文件里，所以组内保留每个工作目录。
pub(super) type PackDirs = BTreeMap<PathBuf, Vec<WorkDir>>;

pub(super) struct Entry {
    pub work: PathBuf,
    /// 用到这个包的工作目录与包在其中是否启用，共享池的条目为空。
    pub users: Vec<(WorkDir, bool)>,
    pub name: String,
    pub file: Option<Identity>,
    pub info: PackInfo,
}

impl Entry {
    pub fn pool(&self) -> bool {
        self.users.is_empty()
    }
    pub fn ids(&self) -> impl Iterator<Item = &String> {
        self.users.iter().flat_map(|(dir, _)| &dir.ids)
    }
    pub fn path(&self, kind: PackKind) -> PathBuf {
        self.work.join(pack_folder(kind)).join(&self.name)
    }
    pub fn linked(&self, pool: Option<FileId>) -> bool {
        self.file.is_some_and(|f| Some(f.id) == pool)
    }
}

pub(super) type Groups = BTreeMap<(String, u64), Vec<Entry>>;

pub(super) fn pool_root(game: &Path) -> PathBuf {
    game.join(PETALFALL_META_DIR).join("shared")
}

async fn entries(work: &Path, kind: PackKind) -> Result<Vec<(PackEntry, PackInfo, bool)>> {
    let packs = read_instance_packs(work).await?;
    Ok(match kind {
        PackKind::ResourcePack => packs
            .resource_packs
            .into_iter()
            .map(|p| (p.entry.pack, p.info, p.entry.load_order.is_some()))
            .collect(),
        PackKind::Shader => packs
            .shader_packs
            .into_iter()
            .map(|p| (p.entry.pack, p.info, p.entry.active))
            .collect(),
    })
}

pub(super) async fn scan(pool: &Path, dirs: &PackDirs, kind: PackKind) -> Result<Groups> {
    let mut hashes = HashMap::new();
    let mut groups = Groups::new();

    for (work, members) in std::iter::once((pool, &[][..]))
        .chain(dirs.iter().map(|(w, m)| (w.as_path(), m.as_slice())))
    {
        for (pack, info, active) in entries(work, kind).await? {
            let name = pack.file_name;
            let mut users = Vec::with_capacity(members.len());
            for dir in members {
                let active = if dir.work == work {
                    active
                } else {
                    is_pack_active(&dir.work, kind, &name).await?
                };
                users.push((dir.clone(), active));
            }
            let (key, file) = if pack.is_dir {
                let owner = match members.first().and_then(|dir| dir.ids.first()) {
                    Some(id) if id == "shared" => "instance:shared",
                    Some(id) => id.as_str(),
                    None => "shared",
                };
                (format!("dir:{owner}:{name}"), None)
            } else {
                let path = work.join(pack_folder(kind)).join(&name);
                let source = path.clone();
                let file = tokio::task::spawn_blocking(move || identify(&source)).await??;
                let hash = match hashes.entry(file.id) {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => {
                        e.insert(petalfall_base::fs::sha1_hex(&path).await?)
                    }
                };
                (format!("sha1:{hash}"), Some(file))
            };
            groups
                .entry((key, pack.size_bytes))
                .or_default()
                .push(Entry {
                    work: work.to_owned(),
                    users,
                    name,
                    file,
                    info,
                });
        }
    }
    Ok(groups)
}

/// 只计同卷、所有链接都在本次替换范围内的副本。
pub(super) fn reclaimable(group: &[Entry], size: u64) -> u64 {
    let Some(first) = group[0].file else { return 0 };
    if !group[0].pool() && group.iter().all(|e| e.work == group[0].work) {
        return 0;
    }
    let mut counts = HashMap::new();
    for entry in group.iter().filter(|e| !e.pool()) {
        if let Some(file) = entry.file
            && file.id != first.id
            && file.id.0 == first.id.0
        {
            let left = counts.entry(file.id).or_insert(file.links);
            *left = left.saturating_sub(1);
        }
    }
    size * counts.values().filter(|&&n| n == 0).count() as u64
}

impl Petalfall {
    /// 只按工作目录归组会把联接到同一处的包文件夹算成几份，从一个实例移除时另一个实例的包也会消失。
    pub(super) async fn pack_dirs(&self, kind: PackKind) -> Result<PackDirs> {
        let mut folders = BTreeMap::<PathBuf, Vec<WorkDir>>::new();
        for (work, ids) in self.resource_dirs().await? {
            let folder = canonical(&work.join(pack_folder(kind))).await?;
            folders
                .entry(folder)
                .or_default()
                .push(WorkDir { work, ids });
        }
        Ok(folders
            .into_values()
            .map(|members| (members[0].work.clone(), members))
            .collect())
    }

    /// 列出资源包或光影，图标与实例侧共用 /pack/ 登记表。
    pub async fn list_global_packs(
        &self,
        kind: PackKind,
        textures: &TextureService,
    ) -> Result<GlobalPackCatalog> {
        let dirs = self.pack_dirs(kind).await?;
        let groups = scan(&pool_root(self.game_dir()), &dirs, kind).await?;
        let mut items = Vec::new();
        let mut seen = HashSet::new();
        for ((key, size_bytes), mut group) in groups {
            if !seen.insert(key.clone()) {
                return Err(invalid("包的标识冲突"));
            }
            let reclaimable_bytes = reclaimable(&group, size_bytes);
            let first = &mut group[0];
            let in_pool = first.pool();
            let pool = first.file.filter(|_| in_pool).map(|f| f.id);
            let mut item = GlobalPackItem {
                key,
                file_name: first.name.clone(),
                description: first.info.description.take(),
                icon: first
                    .info
                    .icon
                    .take()
                    .map(|png| textures.register_pack_icon(png)),
                is_dir: first.file.is_none(),
                size_bytes,
                in_pool,
                pool_file_name: in_pool.then(|| first.name.clone()),
                instances: Vec::new(),
                reclaimable_bytes,
            };
            for entry in group {
                let shared = entry.ids().nth(1).is_some();
                for (dir, active) in &entry.users {
                    for id in &dir.ids {
                        item.instances.push(GlobalPackMount {
                            instance_id: id.clone(),
                            file_name: entry.name.clone(),
                            active: *active,
                            linked_to_pool: entry.linked(pool),
                            shared_workdir: shared || dir.work == self.game_dir(),
                        });
                    }
                }
            }
            items.push(item);
        }
        items.sort_by(|a, b| a.file_name.cmp(&b.file_name));
        Ok(GlobalPackCatalog {
            total_items: items.len() as u32,
            pooled_items: items.iter().filter(|i| i.in_pool).count() as u32,
            total_reclaimable_bytes: items.iter().map(|i| i.reclaimable_bytes).sum(),
            shared_folders: dirs
                .into_values()
                .map(|members| {
                    members
                        .into_iter()
                        .flat_map(|dir| dir.ids)
                        .collect::<Vec<_>>()
                })
                .filter(|ids| ids.len() > 1)
                .collect(),
            items,
        })
    }
}
