//! 内容相同的文件归为一组，目录包独立列出。池排在实例前面，作为显示名称的首选。
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use petalfall_base::error_with_causes;
use petalfall_instance::{
    PETALFALL_META_DIR, PackEntry, PackInfo, PackKind, is_pack_active, read_instance_packs,
};
use serde::Serialize;

use super::storage::{FileId, Identity, PackDigests, identify, link_volume};
use super::{
    CoreError, Petalfall, ResourceDirs, Result, TextureService, UnreadableInstance, canonical,
    invalid, unreadable_list,
};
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
    pub unreadable: Vec<UnreadableInstance>,
}

#[derive(Clone)]
pub(super) struct WorkDir {
    pub work: PathBuf,
    pub ids: Vec<String>,
    /// 包文件夹与共享池是同一个文件夹：池里有什么它就有什么，不能单独增减。同组的工作目录取值相同。
    pub pooled: bool,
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
    /// 实例里的这一份就是池里的那一份，见 [`WorkDir::pooled`]。
    pub fn pooled(&self) -> bool {
        self.users.iter().any(|(dir, _)| dir.pooled)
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
    /// 能否换成指向池的硬链接，`volume` 是池所在的卷。不能的话，挂载给它的是一份独立的复制。
    pub fn linkable(&self, volume: Option<u64>) -> bool {
        self.file.is_some_and(|f| Some(f.id.0) == volume)
    }

    /// 界面认行用的标识，取自一组里的第一份。文件用编号而不用摘要：独有的包没有摘要，出现同长度的包后又会有；
    /// 收进共享池是硬链接，编号不变。
    fn key(&self) -> String {
        if let Some(file) = self.file {
            return format!("file:{:x}-{:x}", file.id.0, file.id.1);
        }
        let owner = match self.ids().next() {
            Some(id) if id == "shared" => "instance:shared",
            Some(id) => id.as_str(),
            None => "shared",
        };
        format!("dir:{owner}:{}", self.name)
    }
}

/// 内容相同的文件，或单独一个目录包；包文件夹就是共享池的实例，目录包与池里的是同一个，并在一起。
pub(super) struct Group {
    pub size: u64,
    /// 没有别的文件与它一样长时不算。
    pub digest: Option<String>,
    pub entries: Vec<Entry>,
}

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

/// 一组共用的包文件夹里的包，连同组里每个工作目录是否启用它。
async fn group_entries(
    work: &Path,
    members: &[WorkDir],
    kind: PackKind,
) -> Result<Vec<(PackEntry, PackInfo, Vec<(WorkDir, bool)>)>> {
    let mut found = Vec::new();
    for (pack, info, active) in entries(work, kind).await? {
        let mut users = Vec::with_capacity(members.len());
        for dir in members {
            let active = if dir.work == work {
                active
            } else {
                is_pack_active(&dir.work, kind, &pack.file_name).await?
            };
            users.push((dir.clone(), active));
        }
        found.push((pack, info, users));
    }
    Ok(found)
}

/// 长度不同内容必然不同，只有一样长的文件才读内容算摘要。`incoming` 是还没落盘的导入文件的长度，与它们一样长的也要算。
/// 包列表读不出的工作目录（例如 options.txt 写坏了）不进分组，连同原因一并返回；共享池读不出时整体报错。
pub(super) async fn scan(
    pool: &Path,
    dirs: &PackDirs,
    kind: PackKind,
    digests: &PackDigests,
    incoming: &[u64],
) -> Result<(Vec<Group>, BTreeMap<PathBuf, CoreError>)> {
    let mut found = Vec::new();
    let mut failed = BTreeMap::new();

    for (work, members) in std::iter::once((pool, &[][..]))
        .chain(dirs.iter().map(|(w, m)| (w.as_path(), m.as_slice())))
    {
        let packs = match group_entries(work, members, kind).await {
            Ok(packs) => packs,
            Err(err) if !members.is_empty() => {
                tracing::warn!(work = %work.display(), error = %error_with_causes(&err), "工作目录的包列表读不出来，资源库不列出它");
                failed.insert(work.to_owned(), err);
                continue;
            }
            Err(err) => return Err(err),
        };
        for (pack, info, users) in packs {
            let name = pack.file_name;
            let file = if pack.is_dir {
                None
            } else {
                let path = work.join(pack_folder(kind)).join(&name);
                Some(tokio::task::spawn_blocking(move || identify(&path)).await??)
            };
            let entry = Entry {
                work: work.to_owned(),
                users,
                name,
                file,
                info,
            };
            found.push((file.map_or(pack.size_bytes, |f| f.len), entry));
        }
    }

    let mut lengths = HashMap::<u64, HashSet<FileId>>::new();
    for file in found.iter().filter_map(|(_, e)| e.file) {
        lengths.entry(file.len).or_default().insert(file.id);
    }
    let mut groups = Vec::<Group>::new();
    for (size, entry) in found {
        let digest = match entry.file {
            Some(file) if lengths[&size].len() > 1 || incoming.contains(&size) => {
                Some(digests.get(&entry.path(kind), file).await?)
            }
            _ => None,
        };
        // 都没有摘要而长度相同，说明这个长度只有一个文件编号，是同一份的硬链接。
        let same = groups.iter_mut().find(|g| {
            let first = &g.entries[0];
            if entry.file.is_none() {
                return entry.pooled()
                    && first.pool()
                    && first.file.is_none()
                    && first.name == entry.name;
            }
            first.file.is_some() && g.size == size && g.digest == digest
        });
        match same {
            Some(group) => group.entries.push(entry),
            None => groups.push(Group {
                size,
                digest,
                entries: vec![entry],
            }),
        }
    }
    Ok((groups, failed))
}

/// 一组里能并成一份的副本，首项作来源；没有可并的为空。别的盘上的副本换不成链接，算进来只会在池所在的盘多占一份。
pub(super) fn mergeable(group: &[Entry], volume: Option<u64>) -> Vec<&Entry> {
    let mut found: Vec<_> = group.iter().filter(|e| e.linkable(volume)).collect();
    if found.iter().all(|e| e.work == found[0].work) {
        found.clear();
    }
    found
}

/// 只计所有链接都在本次替换范围内的副本。
pub(super) fn reclaimable(group: &[Entry], size: u64, volume: Option<u64>) -> u64 {
    let group = mergeable(group, volume);
    let Some(first) = group.first().and_then(|e| e.file) else {
        return 0;
    };
    let mut counts = HashMap::new();
    for entry in group.iter().filter(|e| !e.pool()) {
        if let Some(file) = entry.file
            && file.id != first.id
        {
            let left = counts.entry(file.id).or_insert(file.links);
            *left = left.saturating_sub(1);
        }
    }
    size * counts.values().filter(|&&n| n == 0).count() as u64
}

impl Petalfall {
    /// 只按工作目录归组会把联接到同一处的包文件夹算成几份，从一个实例移除时另一个实例的包也会消失。
    /// 连同读不出工作目录的实例与原因一起返回。
    pub(super) async fn pack_dirs(
        &self,
        kind: PackKind,
    ) -> Result<(PackDirs, BTreeMap<String, CoreError>)> {
        let ResourceDirs { dirs, unreadable } = self.resource_dirs().await?;
        let pool = canonical(&pool_root(self.game_dir()).join(pack_folder(kind))).await?;
        let mut folders = BTreeMap::<PathBuf, Vec<WorkDir>>::new();
        for (work, ids) in dirs {
            let folder = canonical(&work.join(pack_folder(kind))).await?;
            let pooled = folder == pool;
            folders
                .entry(folder)
                .or_default()
                .push(WorkDir { work, ids, pooled });
        }
        let dirs = folders
            .into_values()
            .map(|members| (members[0].work.clone(), members))
            .collect();
        Ok((dirs, unreadable))
    }

    /// 列出资源包或光影，图标与实例侧共用 /pack/ 登记表。
    pub async fn list_global_packs(
        &self,
        kind: PackKind,
        textures: &TextureService,
    ) -> Result<GlobalPackCatalog> {
        let (dirs, unreadable) = self.pack_dirs(kind).await?;
        let pool = pool_root(self.game_dir());
        let (groups, failed) = scan(&pool, &dirs, kind, &self.pack_digests, &[]).await?;
        let folder = pool.join(pack_folder(kind));
        let volume = tokio::task::spawn_blocking(move || link_volume(&folder)).await??;
        let mut unreadable = unreadable_list(&unreadable);
        for (work, err) in &failed {
            unreadable.extend(dirs[work].iter().flat_map(|dir| &dir.ids).map(|id| {
                UnreadableInstance {
                    instance_id: id.clone(),
                    reason: err.into(),
                }
            }));
        }
        unreadable.sort_by(|a, b| a.instance_id.cmp(&b.instance_id));
        let mut items = Vec::new();
        let mut seen = HashSet::new();
        for Group {
            size: size_bytes,
            entries: mut group,
            ..
        } in groups
        {
            let key = group[0].key();
            if !seen.insert(key.clone()) {
                return Err(invalid("包的标识冲突"));
            }
            let reclaimable_bytes = reclaimable(&group, size_bytes, volume);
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
                            linked_to_pool: entry.linked(pool) || entry.pooled(),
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
            unreadable,
        })
    }
}
