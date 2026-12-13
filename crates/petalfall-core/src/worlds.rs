//! 存档的导入、复制、改名与移到回收站。
//!
//! 文件操作在 [`petalfall_instance::world_source`] 与 [`petalfall_instance::level`]，这里负责按实例解析存档目录、与
//! 备份按同一把存档锁排队、进度事件与取消。导入与复制都先写进目标 `saves` 下的临时目录（与恢复备份同一个后缀，
//! 存档列表里看不到；与存档同盘，就位只是改名），全部写完才逐个改名就位，取消或失败时整个删掉：`saves` 里不会
//! 出现写了一半的存档，也不会盖掉已有的。

use std::path::{Path, PathBuf};

use petalfall_download::CancellationToken;
use petalfall_instance::level::{check_level_name, rename_level};
use petalfall_instance::{
    Disposer, FoundWorld, PackProgress, RESTORE_SUFFIX, WorldProblem, WorldSource, place_staged,
    stage_folder_worlds,
};

use crate::InstanceError;
use crate::data_format::GuardMode;
use crate::error::{CoreError, Result};
use crate::event::{CoreEvent, EventSink, emit};
use crate::facade::Petalfall;
use crate::world_backup::{
    Reporter, WORLD_LOCKS, acquire, blocking, ensure_not_in_use, ensure_world_exists, now_millis,
};

impl Petalfall {
    /// 实例的存档目录：工作目录下的 `saves`。不隔离的实例都是游戏目录下共用的那一个。
    pub async fn saves_dir(&self, id: &str) -> Result<PathBuf> {
        Ok(self
            .resolve_working_dir(id)
            .await?
            .working_dir
            .join("saves"))
    }

    /// 在玩家选的压缩包或文件夹里找存档（`level.dat` 所在的那一层，外面套几层都认），按来源里的路径排序。
    /// 压缩包里的条目名先按 UTF-8、再按 GBK 解。一个都没有报 `Instance(WorldUnusable)`。只读，不碰游戏目录。
    pub async fn find_importable_worlds(&self, source: &Path) -> Result<Vec<FoundWorld>> {
        let source = source.to_path_buf();
        blocking(move || WorldSource::open(&source, petalfall_modpack::decode_entry_name)?.worlds())
            .await
    }

    /// 把来源里选中的存档（[`FoundWorld::path`]）放进实例的存档目录，返回实际用的文件夹名，与 `worlds` 一一对应。
    /// 文件夹名取存档在来源里的那一层，重名时加序号，不覆盖已有的存档。压缩包的条目先全部过恢复备份的那套路径
    /// 校验再解出；`session.lock` 不带过来。选中的已经不在来源里报 `Instance(WorldUnusable)`，problem 为 gone。
    ///
    /// 动手之前先核对当前游戏目录的数据格式记号，同 [`Petalfall::backup_world`]。
    pub async fn import_worlds(
        &self,
        id: &str,
        source: &Path,
        worlds: &[String],
        events: Option<&EventSink>,
    ) -> Result<Vec<String>> {
        self.guard_game_dir(GuardMode::Use).await?;
        let saves = self.saves_dir(id).await?;
        let (source, worlds) = (source.to_path_buf(), worlds.to_vec());
        emit(events, CoreEvent::stage("正在读取存档"));
        self.stage_and_place(&saves, events, move |staged, is_cancelled, progress| {
            let mut opened = WorldSource::open(&source, petalfall_modpack::decode_entry_name)?;
            let folders = worlds.iter().map(|world| opened.folder_of(world)).collect();
            opened.stage(&worlds, staged, is_cancelled, progress)?;
            Ok(folders)
        })
        .await
    }

    /// 把 `from_saves` 下选中的存档（文件夹名）复制到 `to_saves`，返回实际用的文件夹名，与 `worlds` 一一对应：
    /// 重名时加序号，不覆盖已有的存档，所以两处是同一个目录时就是复制一份。`session.lock` 不带过去。进度经
    /// `events` 发下载事件（文件数与字节数按选中的总量算），取消看快照上的令牌，取消或失败时目标里什么都不留。
    ///
    /// 选中的文件夹不在 `from_saves` 下报 `Instance(WorldUnusable)`，problem 为 gone；没有 level.dat 的照样复制，同
    /// 备份。正被游戏打开报 `Instance(WorldInUse)`。只管文件：调用方负责占住两边的实例。
    pub async fn copy_worlds(
        &self,
        from_saves: &Path,
        worlds: &[String],
        to_saves: &Path,
        events: Option<&EventSink>,
    ) -> Result<Vec<String>> {
        for world in worlds {
            check_world_name(world)?;
        }
        let (from, worlds) = (from_saves.to_path_buf(), worlds.to_vec());
        emit(events, CoreEvent::stage("正在复制存档"));
        self.stage_and_place(to_saves, events, move |staged, is_cancelled, progress| {
            stage_folder_worlds(&from, &worlds, staged, is_cancelled, progress)?;
            Ok(worlds)
        })
        .await
    }

    /// 把实例 `id` 的几个存档复制到实例 `target` 的存档目录（可以是它自己），见 [`Petalfall::copy_worlds`]。复制期间与
    /// 这些存档的备份、恢复、导出按存档排队，不隔离的几个实例之间也是。
    pub async fn copy_worlds_between(
        &self,
        id: &str,
        worlds: &[String],
        target: &str,
        events: Option<&EventSink>,
    ) -> Result<Vec<String>> {
        self.guard_game_dir(GuardMode::Use).await?;
        let to = self.saves_dir(target).await?;
        self.copy_worlds_to(id, worlds, &to, events).await
    }

    /// 把实例 `id` 的几个存档复制到 `to_saves`，见 [`Petalfall::copy_worlds`]。期间与这些存档的备份、恢复、导出按存档
    /// 排队；存档不在报 [`CoreError::WorldNotFound`]。不核对数据格式记号，由调用方先核对。
    pub(crate) async fn copy_worlds_to(
        &self,
        id: &str,
        worlds: &[String],
        to_saves: &Path,
        events: Option<&EventSink>,
    ) -> Result<Vec<String>> {
        let mut lock_dirs = Vec::with_capacity(worlds.len());
        for world in worlds {
            let paths = self.world_paths(id, world).await?;
            ensure_world_exists(id, world, &paths.world_dir).await?;
            lock_dirs.push(paths.backup_dir);
        }
        // 按同一个顺序拿锁，两次复制交叉选中同几个存档时不会互相等死。
        lock_dirs.sort();
        lock_dirs.dedup();
        let mut guards = Vec::with_capacity(lock_dirs.len());
        for dir in &lock_dirs {
            guards.push(acquire(&WORLD_LOCKS, dir, self.cancel_token()).await?);
        }
        let from = self.saves_dir(id).await?;
        self.copy_worlds(&from, worlds, to_saves, events).await
    }

    /// 改存档在游戏里显示的名字（`level.dat` 的 `LevelName`）。文件夹不动，备份与其他按文件夹名记的东西照旧对得上。
    /// 名字不合规则报 `Instance(InvalidBackupArgument)`，field 为 level_name；存档不在报 [`CoreError::WorldNotFound`]，正被
    /// 游戏打开报 `Instance(WorldInUse)`，level.dat 读不懂报 `Instance(WorldUnusable)`，problem 为 level。
    ///
    /// 动手之前先核对当前游戏目录的数据格式记号，同 [`Petalfall::backup_world`]。
    pub async fn rename_world(&self, id: &str, world: &str, name: &str) -> Result<()> {
        self.guard_game_dir(GuardMode::Use).await?;
        check_level_name(name).map_err(|reason| InstanceError::InvalidBackupArgument {
            field: "level_name",
            reason,
        })?;
        let paths = self.world_paths(id, world).await?;
        ensure_world_exists(id, world, &paths.world_dir).await?;
        let _world = acquire(&WORLD_LOCKS, &paths.backup_dir, self.cancel_token()).await?;
        ensure_not_in_use(&paths.world_dir).await?;
        let level = paths.world_dir.join("level.dat");
        let bytes = match tokio::fs::read(&level).await {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Err(unusable(&paths.world_dir, WorldProblem::NoWorld));
            }
            Err(source) => {
                return Err(petalfall_base::Error::Io {
                    path: level,
                    source,
                }
                .into());
            }
        };
        let renamed = rename_level(&bytes, name).map_err(|err| {
            unusable(
                &paths.world_dir,
                WorldProblem::Level {
                    world: world.to_owned(),
                    cause: err.0,
                },
            )
        })?;
        tracing::info!(id, world, "改存档名");
        petalfall_base::fs::atomic_write(&level, &renamed).await?;
        Ok(())
    }

    /// 把存档文件夹交给 `disposer`（生产是回收站，可以找回）。它的备份留着。存档不在报
    /// [`CoreError::WorldNotFound`]，正被游戏打开报 `Instance(WorldInUse)`。
    ///
    /// 动手之前先核对当前游戏目录的数据格式记号，同 [`Petalfall::backup_world`]。
    pub async fn trash_world(
        &self,
        id: &str,
        world: &str,
        disposer: impl Disposer + 'static,
    ) -> Result<()> {
        self.guard_game_dir(GuardMode::Use).await?;
        let paths = self.world_paths(id, world).await?;
        ensure_world_exists(id, world, &paths.world_dir).await?;
        let _world = acquire(&WORLD_LOCKS, &paths.backup_dir, self.cancel_token()).await?;
        ensure_not_in_use(&paths.world_dir).await?;
        tracing::info!(id, world, "存档移入回收站");
        let dir = paths.world_dir;
        blocking(move || disposer.dispose(&dir)).await
    }

    /// 在 `saves` 下建一个临时目录，交给 `stage` 把存档写进序号目录，返回各自想用的文件夹名；写完再逐个改名就位。
    /// 进度节流成下载事件。临时目录无论成败都删掉（就位后里面已经空了）。
    async fn stage_and_place(
        &self,
        saves: &Path,
        events: Option<&EventSink>,
        stage: impl FnOnce(
            &Path,
            &dyn Fn() -> bool,
            &mut dyn FnMut(PackProgress),
        ) -> petalfall_instance::Result<Vec<String>>
        + Send
        + 'static,
    ) -> Result<Vec<String>> {
        let staged = saves.join(format!("import-{}{RESTORE_SUFFIX}", now_millis()?));
        let cancel = self.cancel_token().cloned();
        let mut reporter = Reporter::new(events);
        let (saves, work) = (saves.to_path_buf(), staged.clone());
        let placed = blocking(move || {
            std::fs::create_dir_all(&work).map_err(|source| petalfall_instance::Error::Io {
                path: work.clone(),
                source,
            })?;
            let is_cancelled = || cancel.as_ref().is_some_and(CancellationToken::is_cancelled);
            let folders = stage(&work, &is_cancelled, &mut |p| reporter.update(p))?;
            reporter.finish();
            // 写完之后、就位之前来的取消也要算数：调用方可能已经不再等结果。
            if is_cancelled() {
                return Err(petalfall_instance::Error::Cancelled);
            }
            place_staged(&work, &folders, &saves)
        })
        .await;
        if let Err(err) = tokio::fs::remove_dir_all(&staged).await
            && err.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(path = %staged.display(), error = %err, "清理导入存档用的临时目录失败");
        }
        placed
    }
}

/// 复制时给的是存档文件夹名，要拼进路径：与备份同一套路径安全规则。
fn check_world_name(world: &str) -> Result<()> {
    if petalfall_instance::is_safe_instance_id(world) {
        Ok(())
    } else {
        Err(InstanceError::InvalidBackupArgument {
            field: "world",
            reason: petalfall_instance::BackupArgumentProblem::UnsafeWorldName(world.to_owned()),
        }
        .into())
    }
}

fn unusable(path: &Path, problem: WorldProblem) -> CoreError {
    InstanceError::WorldUnusable {
        path: path.to_path_buf(),
        problem,
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instances::tests::{petalfall_at, vanilla_json, write_version};
    use petalfall_instance::level::parse_level_dat;
    use std::io::Write;
    use std::sync::{Arc, Mutex};

    /// 一份最小的 level.dat：`Data` 里只有 `LevelName`，gzip 压缩。
    fn level_dat(name: &str) -> Vec<u8> {
        let mut raw = vec![10, 0, 0, 10];
        raw.extend(4u16.to_be_bytes());
        raw.extend(b"Data");
        raw.push(8);
        raw.extend(9u16.to_be_bytes());
        raw.extend(b"LevelName");
        raw.extend((name.len() as u16).to_be_bytes());
        raw.extend(name.as_bytes());
        raw.extend([0, 0]);
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&raw).unwrap();
        gz.finish().unwrap()
    }

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn world(saves: &Path, name: &str, level_name: &str) -> PathBuf {
        let dir = saves.join(name);
        write(&dir.join("level.dat"), &level_dat(level_name));
        write(&dir.join("region").join("r.0.0.mca"), b"region-bytes");
        write(&dir.join("session.lock"), b"lock");
        dir
    }

    /// 隔离的实例（快照版默认隔离），返回它的 saves 目录。
    fn isolated(petalfall: &Petalfall, id: &str) -> PathBuf {
        let dir = write_version(
            petalfall.game_dir(),
            id,
            &format!(r#"{{"id":"{id}","type":"snapshot","mainClass":"m"}}"#),
        );
        dir.join("saves")
    }

    fn level_name(world_dir: &Path) -> Option<String> {
        parse_level_dat(&std::fs::read(world_dir.join("level.dat")).unwrap())
            .unwrap()
            .name
    }

    /// saves 下看得到的文件夹（不含临时目录）。
    fn listed(saves: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(saves)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn zip_with(path: &Path, entries: &[(&str, &[u8])]) {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, body) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(body).unwrap();
        }
        zip.finish().unwrap();
    }

    #[tokio::test]
    async fn worlds_in_an_archive_are_imported_beside_existing_ones() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let saves = isolated(&petalfall, "生存");
        world(&saves, "Sky", "旧的空岛");
        let zip = tmp.path().join("maps.zip");
        let level = level_dat("空岛");
        zip_with(
            &zip,
            &[
                ("pack/saves/Sky/level.dat", &level),
                ("pack/saves/Sky/session.lock", b"lock"),
                ("pack/saves/Sky/region/r.0.0.mca", b"sky"),
                ("pack/saves/Other/level.dat", &level_dat("另一个")),
            ],
        );

        let found = petalfall.find_importable_worlds(&zip).await.unwrap();
        let paths: Vec<&str> = found.iter().map(|w| w.path.as_str()).collect();
        assert_eq!(paths, ["pack/saves/Other", "pack/saves/Sky"]);

        let placed = petalfall
            .import_worlds("生存", &zip, &["pack/saves/Sky".to_owned()], None)
            .await
            .unwrap();
        assert_eq!(placed, ["Sky (1)"]);
        assert_eq!(listed(&saves), ["Sky", "Sky (1)"]);
        assert_eq!(level_name(&saves.join("Sky")).as_deref(), Some("旧的空岛"));
        let copy = saves.join("Sky (1)");
        assert_eq!(std::fs::read(copy.join("level.dat")).unwrap(), level);
        assert_eq!(
            std::fs::read(copy.join("region").join("r.0.0.mca")).unwrap(),
            b"sky"
        );
        assert!(!copy.join("session.lock").exists());
    }

    /// 取消时目标里什么都不留，临时目录也删掉。
    #[tokio::test]
    async fn a_cancelled_import_leaves_nothing_behind() {
        let tmp = tempfile::tempdir().unwrap();
        let token = CancellationToken::new();
        token.cancel();
        let petalfall = petalfall_at(tmp.path()).with_cancel(token);
        let saves = isolated(&petalfall, "生存");
        let source = tmp.path().join("下载").join("地图");
        world(&source, "Map", "地图");
        let err = petalfall
            .import_worlds("生存", &source, &["Map".to_owned()], None)
            .await
            .unwrap_err();
        assert!(err.is_cancelled(), "{err:?}");
        assert!(!saves.exists() || listed(&saves).is_empty());
    }

    #[tokio::test]
    async fn worlds_are_copied_between_instances_without_the_session_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let from = isolated(&petalfall, "生存");
        let to = isolated(&petalfall, "创造");
        world(&from, "a", "甲");
        world(&from, "b", "乙");
        world(&to, "a", "别的甲");
        let (sink, mut rx) = tokio::sync::mpsc::unbounded_channel();

        let placed = petalfall
            .copy_worlds_between(
                "生存",
                &["a".to_owned(), "b".to_owned()],
                "创造",
                Some(&sink),
            )
            .await
            .unwrap();
        assert_eq!(placed, ["a (1)", "b"]);
        assert_eq!(listed(&to), ["a", "a (1)", "b"]);
        assert_eq!(level_name(&to.join("a")).as_deref(), Some("别的甲"));
        assert_eq!(level_name(&to.join("a (1)")).as_deref(), Some("甲"));
        assert!(!to.join("b").join("session.lock").exists());
        assert!(from.join("a").join("session.lock").exists());
        let mut last = None;
        while let Ok(event) = rx.try_recv() {
            if let CoreEvent::Download(progress) = event {
                last = Some(progress);
            }
        }
        let last = last.expect("复制要报进度");
        assert_eq!((last.finished, last.total), (4, 4));

        // 复制到自己就是多一份。
        let again = petalfall
            .copy_worlds_between("生存", &["b".to_owned()], "生存", None)
            .await
            .unwrap();
        assert_eq!(again, ["b (1)"]);
        assert_eq!(listed(&from), ["a", "b", "b (1)"]);

        let missing = petalfall
            .copy_worlds_between("生存", &["c".to_owned()], "创造", None)
            .await
            .unwrap_err();
        assert!(
            matches!(missing, CoreError::WorldNotFound { .. }),
            "{missing:?}"
        );
    }

    #[tokio::test]
    async fn renaming_changes_only_the_level_name() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        write_version(petalfall.game_dir(), "1.21.1", &vanilla_json("1.21.1"));
        let saves = petalfall.game_dir().join("saves");
        let dir = world(&saves, "New World", "新的世界");
        std::fs::remove_file(dir.join("session.lock")).unwrap();

        petalfall
            .rename_world("1.21.1", "New World", "周末的家")
            .await
            .unwrap();
        assert_eq!(level_name(&dir).as_deref(), Some("周末的家"));
        assert_eq!(listed(&saves), ["New World"]);

        let err = petalfall
            .rename_world("1.21.1", "New World", " ")
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                CoreError::Instance(InstanceError::InvalidBackupArgument {
                    field: "level_name",
                    ..
                })
            ),
            "{err:?}"
        );
        assert_eq!(level_name(&dir).as_deref(), Some("周末的家"));
    }

    #[derive(Clone, Default)]
    struct Recorded(Arc<Mutex<Vec<PathBuf>>>);

    impl Disposer for Recorded {
        fn dispose(&self, path: &Path) -> petalfall_instance::Result<()> {
            self.0.lock().unwrap().push(path.to_path_buf());
            std::fs::remove_dir_all(path).unwrap();
            Ok(())
        }
    }

    #[tokio::test]
    async fn trashing_hands_the_world_folder_to_the_disposer() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let saves = isolated(&petalfall, "生存");
        let dir = world(&saves, "a", "甲");
        let disposer = Recorded::default();
        petalfall
            .trash_world("生存", "a", disposer.clone())
            .await
            .unwrap();
        assert_eq!(*disposer.0.lock().unwrap(), [dir]);
        let again = petalfall
            .trash_world("生存", "a", disposer)
            .await
            .unwrap_err();
        assert!(matches!(again, CoreError::WorldNotFound { .. }));
    }
}
