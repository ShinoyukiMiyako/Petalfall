//! 文件按摘要和长度分组，目录包独立列出。池排在实例前面，作为显示名称的首选。
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use petalfall_base::error_with_causes;
use petalfall_instance::{PETALFALL_META_DIR, PackEntry, PackInfo, PackKind, read_instance_packs};
use serde::Serialize;

use super::storage::{FileId, Identity, identify};
use super::{
    CoreError, Petalfall, ResourceDirs, Result, TextureService, UnreadableInstance, invalid,
    unreadable_list,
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
    pub unreadable: Vec<UnreadableInstance>,
}

pub(super) struct Entry {
    pub work: PathBuf,
    pub ids: Vec<String>,
    pub name: String,
    pub file: Option<Identity>,
    pub active: bool,
    pub info: PackInfo,
}

impl Entry {
    pub fn pool(&self) -> bool {
        self.ids.is_empty()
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

/// 包列表读不出的工作目录（例如 options.txt 写坏了）不进分组，连同原因一并返回；共享池读不出时整体报错。
pub(super) async fn scan(
    pool: &Path,
    dirs: &BTreeMap<PathBuf, Vec<String>>,
    kind: PackKind,
) -> Result<(Groups, BTreeMap<PathBuf, CoreError>)> {
    let mut hashes = HashMap::new();
    let mut groups = Groups::new();
    let mut failed = BTreeMap::new();

    for (work, ids) in std::iter::once((pool, &[][..]))
        .chain(dirs.iter().map(|(w, i)| (w.as_path(), i.as_slice())))
    {
        let packs = match entries(work, kind).await {
            Ok(packs) => packs,
            Err(err) if !ids.is_empty() => {
                tracing::warn!(work = %work.display(), error = %error_with_causes(&err), "工作目录的包列表读不出来，资源库不列出它");
                failed.insert(work.to_owned(), err);
                continue;
            }
            Err(err) => return Err(err),
        };
        for (pack, info, active) in packs {
            let name = pack.file_name;
            let (key, file) = if pack.is_dir {
                let owner = match ids.first() {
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
                    ids: ids.to_vec(),
                    name,
                    file,
                    active,
                    info,
                });
        }
    }
    Ok((groups, failed))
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
    /// 列出资源包或光影，图标与实例侧共用 /pack/ 登记表。
    pub async fn list_global_packs(
        &self,
        kind: PackKind,
        textures: &TextureService,
    ) -> Result<GlobalPackCatalog> {
        let ResourceDirs { dirs, unreadable } = self.resource_dirs().await?;
        let (groups, failed) = scan(&pool_root(self.game_dir()), &dirs, kind).await?;
        let mut unreadable = unreadable_list(&unreadable);
        for (work, err) in &failed {
            unreadable.extend(dirs[work].iter().map(|id| UnreadableInstance {
                instance_id: id.clone(),
                reason: err.into(),
            }));
        }
        unreadable.sort_by(|a, b| a.instance_id.cmp(&b.instance_id));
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
                for id in &entry.ids {
                    item.instances.push(GlobalPackMount {
                        instance_id: id.clone(),
                        file_name: entry.name.clone(),
                        active: entry.active,
                        linked_to_pool: entry.linked(pool),
                        shared_workdir: entry.ids.len() > 1 || entry.work == self.game_dir(),
                    });
                }
            }
            items.push(item);
        }
        items.sort_by(|a, b| a.file_name.cmp(&b.file_name));
        Ok(GlobalPackCatalog {
            total_items: items.len() as u32,
            pooled_items: items.iter().filter(|i| i.in_pool).count() as u32,
            total_reclaimable_bytes: items.iter().map(|i| i.reclaimable_bytes).sum(),
            items,
            unreadable,
        })
    }
}
