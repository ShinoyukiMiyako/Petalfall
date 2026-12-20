//! 存档里的数据包：列出、从本地添加、移到回收站、启用停用与检查更新。从平台安装与更新走 [`crate::resources`]，检查到的
//! 新版本交给它装，换下的旧文件进回收站、level.dat 里改指新文件。
//!
//! 改动都落在存档里：`datapacks` 文件夹与 level.dat 的启用状态。开着的游戏占着启用中的包，又会按内存里的状态重写
//! level.dat，改动只在游戏没开着这个存档时才留得住，由调用方先确认（外壳在命令里占住实例、核对没有游戏在跑）。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use petalfall_base::PathLocks;
use petalfall_instance::{Disposer, WorldDataPacks};
use petalfall_modplatform::{
    ModHashes, ModVersionInfo, ModrinthVersion, Platform, ResourceType, hash_mod_file,
};
use serde::Serialize;

use crate::compat::Compatibility;
use crate::data_format::GuardMode;
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::modfs::{bounded_map, is_plain_file_name, local_concurrency, refuse, try_exists};
use crate::mods::copy_as_new_file;
use crate::resources::{dispose, file_names_in, is_safe_file_name};

/// level.dat 是读出来改完再整份写回的：同一个存档的两次改写（启停一个包、更新时改指新文件）要排队，后写的才不会盖掉
/// 先写的。键是存档文件夹。
pub(crate) static LEVEL_DAT_LOCKS: PathLocks = PathLocks::new();

/// 从本地复制进来的文件先落到的临时名：`<文件名>.new`，不以 `.zip` 结尾，复制到一半时游戏不会把它当成包。
const STAGED_SUFFIX: &str = ".new";

/// 存档里一个数据包有新版本。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DataPackUpdate {
    /// `datapacks` 文件夹里的文件名。
    pub file_name: String,
    pub platform: Platform,
    pub project_id: String,
    /// 工程名；平台没给时为 `None`。
    pub title: Option<String>,
    /// 装着的版本。
    pub current: ModVersionInfo,
    /// 实例下最合适的版本，与发现页安装面板判「可更新」时要装的是同一个。
    pub latest: ModVersionInfo,
}

impl Petalfall {
    /// 实例 `version_id` 里存档 `world` 的文件夹。存档名在这里校验：不能带路径成分，存档要在。
    pub(crate) async fn world_dir(&self, version_id: &str, world: &str) -> Result<PathBuf> {
        if !is_safe_file_name(world) {
            return Err(CoreError::InvalidResourceTarget(format!(
                "存档名不合法：{world}"
            )));
        }
        let working_dir = self.resolve_working_dir(version_id).await?.working_dir;
        existing_world(&working_dir, version_id, world).await
    }

    /// 存档里的数据包，连同各自的启用状态、说明与图标。
    pub async fn list_data_packs(&self, version_id: &str, world: &str) -> Result<WorldDataPacks> {
        self.guard_game_dir(GuardMode::Use).await?;
        let world_dir = self.world_dir(version_id, world).await?;
        Ok(petalfall_instance::list_data_packs(&world_dir).await?)
    }

    /// 把本地的 `.zip` 数据包复制进存档的 `datapacks` 文件夹，返回落盘的文件名，顺序与入参一致。
    ///
    /// 先把每一个都核对完再动手：有一个不是 `.zip` 结尾的普通文件、名字不能照原样落盘，整批不动。已有同名的包时换掉它，
    /// 旧文件交给 `disposer`：同名就是同一个包 id，启用状态照旧。
    pub async fn add_data_packs(
        &self,
        version_id: &str,
        world: &str,
        sources: &[PathBuf],
        disposer: impl Disposer + 'static,
    ) -> Result<Vec<String>> {
        self.guard_game_dir(GuardMode::Use).await?;
        let dir = self.world_dir(version_id, world).await?.join("datapacks");
        let mut names = Vec::with_capacity(sources.len());
        for source in sources {
            names.push(local_pack_name(source).await?);
        }
        let disposer = Arc::new(disposer);
        for (source, name) in sources.iter().zip(&names) {
            let dest = dir.join(name);
            let staged = dir.join(format!("{name}{STAGED_SUFFIX}"));
            if let Err(err) = copy_as_new_file(source, &staged).await {
                if let Err(cleanup) = tokio::fs::remove_file(&staged).await
                    && cleanup.kind() != std::io::ErrorKind::NotFound
                {
                    tracing::warn!(path = %staged.display(), error = %cleanup, "没复制完的数据包未能删除");
                }
                return Err(err);
            }
            if try_exists(&dest).await? {
                dispose(&disposer, dest.clone()).await?;
            }
            tokio::fs::rename(&staged, &dest)
                .await
                .map_err(|source| petalfall_base::Error::Io { path: dest, source })?;
        }
        tracing::info!(dir = %dir.display(), ?names, "从本地添加了数据包");
        Ok(names)
    }

    /// 把存档里的数据包 `file_name`（文件或文件夹）交给 `disposer`。level.dat 不用改：游戏打开存档时自己去掉不在的包。
    pub async fn trash_data_pack(
        &self,
        version_id: &str,
        world: &str,
        file_name: &str,
        disposer: impl Disposer + 'static,
    ) -> Result<()> {
        self.guard_game_dir(GuardMode::Use).await?;
        let world_dir = self.world_dir(version_id, world).await?;
        let path = existing_pack(&world_dir, file_name).await?;
        dispose(&Arc::new(disposer), path.clone()).await?;
        tracing::info!(path = %path.display(), "数据包已移入回收站");
        Ok(())
    }

    /// 启用或停用存档里的数据包 `file_name`，写在 level.dat 里。存档没记着启用状态（没被 1.13 及以后的版本打开过）时报错。
    pub async fn set_data_pack_enabled(
        &self,
        version_id: &str,
        world: &str,
        file_name: &str,
        enabled: bool,
    ) -> Result<()> {
        self.guard_game_dir(GuardMode::Use).await?;
        let world_dir = self.world_dir(version_id, world).await?;
        existing_pack(&world_dir, file_name).await?;
        let _level = LEVEL_DAT_LOCKS.slot(&world_dir).lock_owned().await;
        petalfall_instance::set_data_pack_enabled(&world_dir, file_name, enabled).await?;
        Ok(())
    }

    /// 存档里哪些数据包有新版本。
    ///
    /// 数据包没有卷宗，按文件的哈希向平台反查：先 Modrinth（SHA-1），认不出的再问 CurseForge（指纹）；都认不出的（本地做的、
    /// 改过内容的）不报。认出来的按实例挑最合适的版本，与发现页判「可更新」同一口径，但与资源包、光影一样只认标明支持实例
    /// 游戏版本的：平台没标游戏版本、认不出实例的游戏版本时不报，拿不准能不能用的版本不当成更新推给玩家。盘上的文件名要与
    /// 平台给的一致：更新时按文件名认旧文件，改过名的认不出，装上新版本就成了新旧两份同时生效。文件夹形式的包不是从平台下的，
    /// 不查。
    pub async fn check_data_pack_updates(
        &self,
        version_id: &str,
        world: &str,
    ) -> Result<Vec<DataPackUpdate>> {
        self.guard_game_dir(GuardMode::Use).await?;
        let instance = self.resolve_instance(version_id).await?;
        let dir = self.world_dir(version_id, world).await?.join("datapacks");
        let zips: Vec<String> = file_names_in(&dir)
            .await?
            .into_iter()
            .filter(|name| name.to_ascii_lowercase().ends_with(".zip"))
            .collect();
        if zips.is_empty() {
            return Ok(Vec::new());
        }
        let hashed = bounded_map(zips, local_concurrency(), |name: String| {
            let path = dir.join(&name);
            async move {
                let hashes = hash_mod_file(&path).await?;
                Ok((name, hashes))
            }
        })
        .await?;
        let identified = self.identify_packs(&hashed).await?;

        let mut updates = Vec::new();
        let mut seen = HashSet::new();
        for (file_name, current) in identified {
            if current.file_name != file_name
                || !seen.insert((current.platform.display_name(), current.project_id.clone()))
            {
                continue;
            }
            let (versions, compatibility, best) = self
                .best_for_instance(
                    &instance,
                    current.platform,
                    &current.project_id,
                    ResourceType::DataPack,
                )
                .await?;
            let Some(latest) = best.filter(|_| compatibility == Compatibility::Match) else {
                continue;
            };
            // 列表按发布时间倒序：装着的比挑出来的还新（玩家装了别的 MC 版本的包、或更新的测试版）时不算有更新。
            let rank = |id: &str| versions.iter().position(|version| version.version_id == id);
            let newer = match (rank(&latest.version_id), rank(&current.version_id)) {
                (Some(latest_at), Some(current_at)) => latest_at < current_at,
                _ => latest.version_id != current.version_id,
            };
            if newer {
                updates.push(DataPackUpdate {
                    file_name,
                    platform: current.platform,
                    project_id: current.project_id.clone(),
                    title: None,
                    current,
                    latest,
                });
            }
        }
        self.fill_titles(&mut updates).await?;
        Ok(updates)
    }

    /// 按哈希认出各文件是平台上哪个版本：先 Modrinth，剩下的合成一次 CurseForge 指纹查询。认不出的不在结果里；`K` 是
    /// 调用方用来认回文件的键，原样带回。
    pub(crate) async fn identify_packs<K: Clone>(
        &self,
        hashed: &[(K, ModHashes)],
    ) -> Result<Vec<(K, ModVersionInfo)>> {
        let sha1s: Vec<String> = hashed.iter().map(|(_, h)| h.sha1.clone()).collect();
        let by_hash = self.modrinth_client().versions_by_hashes(&sha1s).await?;
        let mut identified = Vec::new();
        let mut pending = Vec::new();
        for (name, hashes) in hashed {
            match by_hash
                .get(&hashes.sha1)
                .and_then(ModrinthVersion::to_version_info)
            {
                Some(info) => identified.push((name.clone(), info)),
                None => pending.push((name, hashes.curseforge_fingerprint)),
            }
        }
        let fingerprints: Vec<u32> = pending.iter().map(|(_, print)| *print).collect();
        let curseforge = self.curseforge_fingerprint_lookup(&fingerprints).await?;
        for (name, print) in pending {
            if let Some(file) = curseforge.get(&print) {
                identified.push((name.clone(), file.to_version_info()));
            }
        }
        Ok(identified)
    }

    /// 补上工程名。
    async fn fill_titles(&self, updates: &mut [DataPackUpdate]) -> Result<()> {
        let projects: Vec<(Platform, String)> = updates
            .iter()
            .map(|update| (update.platform, update.project_id.clone()))
            .collect();
        let titles = self.project_titles(&projects).await?;
        for update in updates {
            update.title = titles
                .get(&(update.platform.display_name(), update.project_id.clone()))
                .cloned();
        }
        Ok(())
    }

    /// 工程在平台上的名字，每个平台一次批量请求。键是平台名与工程 id（平台不能当键，用它的名字）；平台没给或给的是空白
    /// 的不在表里。
    pub(crate) async fn project_titles(
        &self,
        projects: &[(Platform, String)],
    ) -> Result<HashMap<(&'static str, String), String>> {
        let ids = |platform: Platform| -> Vec<String> {
            let mut ids: Vec<String> = projects
                .iter()
                .filter(|(of, _)| *of == platform)
                .map(|(_, id)| id.clone())
                .collect();
            ids.sort();
            ids.dedup();
            ids
        };
        let modrinth = ids(Platform::Modrinth);
        let curseforge: Vec<u32> = ids(Platform::CurseForge)
            .iter()
            .filter_map(|id| id.parse().ok())
            .collect();
        let mut titles: HashMap<(&'static str, String), String> = HashMap::new();
        if !modrinth.is_empty() {
            for project in self.modrinth_client().projects(&modrinth).await? {
                titles.insert(
                    (Platform::Modrinth.display_name(), project.id),
                    project.title,
                );
            }
        }
        if !curseforge.is_empty() {
            for project in self.curseforge_client()?.mods(&curseforge).await? {
                titles.insert(
                    (Platform::CurseForge.display_name(), project.id.to_string()),
                    project.name,
                );
            }
        }
        titles.retain(|_, title| !title.trim().is_empty());
        Ok(titles)
    }
}

/// 工作目录 `working_dir` 里的存档 `world`；不在时报 [`CoreError::WorldNotFound`]。存档名由调用方先校验过。
pub(crate) async fn existing_world(
    working_dir: &Path,
    version_id: &str,
    world: &str,
) -> Result<PathBuf> {
    let world_dir = working_dir.join("saves").join(world);
    let is_dir = match tokio::fs::metadata(&world_dir).await {
        Ok(meta) => meta.is_dir(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(source) => {
            return Err(petalfall_base::Error::Io {
                path: world_dir,
                source,
            }
            .into());
        }
    };
    if !is_dir {
        return Err(CoreError::WorldNotFound {
            version_id: version_id.to_owned(),
            world: world.to_owned(),
        });
    }
    Ok(world_dir)
}

/// 存档 `world_dir` 里数据包 `file_name` 的路径；名字带路径成分或包已经不在时报错。
async fn existing_pack(world_dir: &Path, file_name: &str) -> Result<PathBuf> {
    if !is_plain_file_name(file_name) {
        return Err(CoreError::InvalidResourceTarget(format!(
            "数据包的文件名不合法：{file_name}"
        )));
    }
    let path = world_dir.join("datapacks").join(file_name);
    if !try_exists(&path).await? {
        return Err(refuse(
            &path,
            std::io::ErrorKind::NotFound,
            format!("数据包 {file_name} 已不在存档的 datapacks 文件夹中"),
        ));
    }
    Ok(path)
}

/// 本地文件落进 `datapacks` 时用的名字：原名，要是 `.zip` 结尾的普通文件，名字能照原样落盘。
async fn local_pack_name(source: &Path) -> Result<String> {
    let invalid = |reason: String| refuse(source, std::io::ErrorKind::InvalidInput, reason);
    let Some(name) = source.file_name().and_then(|name| name.to_str()) else {
        return Err(invalid(format!("{} 不是可用的文件名", source.display())));
    };
    if !name.to_ascii_lowercase().ends_with(".zip") {
        return Err(invalid(format!("{name} 不是 .zip 文件")));
    }
    if !is_plain_file_name(name) {
        return Err(invalid(format!(
            "{name} 不是可放入 datapacks 文件夹的文件名"
        )));
    }
    let meta = tokio::fs::metadata(source)
        .await
        .map_err(|err| petalfall_base::Error::Io {
            path: source.to_owned(),
            source: err,
        })?;
    if !meta.is_file() {
        return Err(invalid(format!("{name} 不是文件")));
    }
    Ok(name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::PetalfallConfig;
    use crate::resources::tests::{level_dat, put_version};
    use petalfall_instance::IsolationPolicy;

    /// 把旧文件挪进给定的目录，代替系统回收站。
    struct MoveTo(PathBuf);

    impl Disposer for MoveTo {
        fn dispose(&self, path: &Path) -> petalfall_instance::Result<()> {
            std::fs::rename(path, self.0.join(path.file_name().unwrap())).unwrap();
            Ok(())
        }
    }

    struct World {
        tmp: tempfile::TempDir,
        petalfall: Petalfall,
    }

    impl World {
        /// 隔离着的实例 1.21.1，存档「甲」记着启用状态。
        async fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let mc = tmp.path().join("mc");
            put_version(&mc, "1.21.1").await;
            let mut petalfall =
                Petalfall::for_test(PetalfallConfig::default(), mc.clone(), mc.clone());
            petalfall.set_isolation_policy(IsolationPolicy::All);
            std::fs::create_dir_all(tmp.path().join("trash")).unwrap();
            let world = Self { tmp, petalfall };
            world.put("level.dat", &level_dat(&["vanilla", "file/a.zip"], &[]));
            world
        }

        fn at(&self, relative: &str) -> PathBuf {
            self.tmp
                .path()
                .join("mc/versions/1.21.1/saves/甲")
                .join(relative)
        }

        fn put(&self, relative: &str, bytes: &[u8]) {
            let path = self.at(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }

        fn names(&self, dir: &Path) -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(dir)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }

        fn trash(&self) -> MoveTo {
            MoveTo(self.tmp.path().join("trash"))
        }
    }

    /// 本地的包整批核对过才复制；同名的换掉，旧文件进回收站。
    #[tokio::test]
    async fn local_packs_are_copied_in_and_replace_the_same_name() {
        let world = World::new().await;
        world.put("datapacks/a.zip", b"old");
        let outside = world.tmp.path().join("下载");
        std::fs::create_dir_all(&outside).unwrap();
        for (name, bytes) in [("a.zip", &b"new"[..]), ("B.ZIP", b"b"), ("notes.txt", b"t")] {
            std::fs::write(outside.join(name), bytes).unwrap();
        }

        let refused = world
            .petalfall
            .add_data_packs(
                "1.21.1",
                "甲",
                &[outside.join("B.ZIP"), outside.join("notes.txt")],
                world.trash(),
            )
            .await
            .unwrap_err();
        assert!(refused.to_string().contains("notes.txt"), "{refused}");
        assert_eq!(world.names(&world.at("datapacks")), ["a.zip"]);

        let added = world
            .petalfall
            .add_data_packs(
                "1.21.1",
                "甲",
                &[outside.join("a.zip"), outside.join("B.ZIP")],
                world.trash(),
            )
            .await
            .unwrap();
        assert_eq!(added, ["a.zip", "B.ZIP"]);
        assert_eq!(world.names(&world.at("datapacks")), ["B.ZIP", "a.zip"]);
        assert_eq!(std::fs::read(world.at("datapacks/a.zip")).unwrap(), b"new");
        assert_eq!(world.names(&world.tmp.path().join("trash")), ["a.zip"]);
    }

    #[tokio::test]
    async fn packs_are_disabled_in_level_dat_and_moved_to_the_trash() {
        let world = World::new().await;
        world.put("datapacks/a.zip", b"a");

        world
            .petalfall
            .set_data_pack_enabled("1.21.1", "甲", "a.zip", false)
            .await
            .unwrap();
        let listed = world
            .petalfall
            .list_data_packs("1.21.1", "甲")
            .await
            .unwrap();
        assert_eq!(
            listed
                .packs
                .iter()
                .map(|p| (p.file_name.as_str(), p.enabled))
                .collect::<Vec<_>>(),
            [("a.zip", false)]
        );

        world
            .petalfall
            .trash_data_pack("1.21.1", "甲", "a.zip", world.trash())
            .await
            .unwrap();
        assert_eq!(world.names(&world.tmp.path().join("trash")), ["a.zip"]);
        let gone = world
            .petalfall
            .set_data_pack_enabled("1.21.1", "甲", "a.zip", true)
            .await
            .unwrap_err();
        assert!(
            matches!(&gone, CoreError::Base(petalfall_base::Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound),
            "{gone:?}"
        );
        let outside = world
            .petalfall
            .trash_data_pack("1.21.1", "甲", "../level.dat", world.trash())
            .await
            .unwrap_err();
        assert!(
            matches!(outside, CoreError::InvalidResourceTarget(_)),
            "{outside:?}"
        );
        let missing = world
            .petalfall
            .list_data_packs("1.21.1", "乙")
            .await
            .unwrap_err();
        assert!(
            matches!(missing, CoreError::WorldNotFound { .. }),
            "{missing:?}"
        );
        assert!(world.at("level.dat").exists());
    }
}
