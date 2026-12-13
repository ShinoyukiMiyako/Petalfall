//! 存档的导入、复制、改名与移到回收站。导入与复制是长任务：进度经 core-event 推送并带 `task_id`，可取消，取消或
//! 失败时目标里什么都不留。改名与移到回收站很快，直接返回。占用规则与备份相同（见
//! [`occupy_saves`](crate::commands::instances::occupy_saves)）：游戏启动中或运行中、实例在新建补全改名删除时报
//! `instance_busy`；改名与移到回收站动的是已有的存档，另外要等读存档的导出整合包做完。

use std::path::PathBuf;

use petalfall_core::{Disposer, EventSink, FoundWorld, GameSessions, RecycleBin};
use serde::Serialize;
use tauri::{AppHandle, State};

use crate::commands::instances::{
    begin_world_task, check_instance_id, check_world, instance_error, invalid_field, lock_key,
    occupy_saves, InstanceLocks, WorldTaskEnv,
};
use crate::commands::launch::RunningGame;
use crate::commands::tasks::ensure_game_dir;
use crate::commands::CommandError;
use crate::events::CoreEventForwarder;
use crate::facade::Facade;
use crate::tasks::TaskRegistry;

/// 压缩包或文件夹里找到的一个存档。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ImportableWorldDto {
    /// 存档在来源里的路径，以 / 连接；来源本身就是存档时为空串。导入时原样传回。
    pub path: String,
    /// 放进 saves 时用的文件夹名（还没看有没有重名）。
    pub folder: String,
    /// 存档名（level.dat 的 LevelName）；没有时为 null，界面用 folder。
    pub name: Option<String>,
    /// survival / creative / adventure / spectator / hardcore。
    pub mode: Option<&'static str>,
    /// 最后游玩时刻（Unix 毫秒）。
    pub last_played: Option<i64>,
    /// 最后写下它的游戏版本（level.dat 的 Version.Name）；1.9 之前的存档没有。
    pub game_version: Option<String>,
    pub size_bytes: u64,
}

impl From<FoundWorld> for ImportableWorldDto {
    fn from(world: FoundWorld) -> Self {
        Self {
            path: world.path,
            folder: world.folder,
            name: world.level.name,
            mode: world.level.mode.map(|m| m.as_str()),
            last_played: world.level.last_played,
            game_version: world.level.game_version,
            size_bytes: world.size_bytes,
        }
    }
}

/// 导入或复制的结果。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlacedWorldsDto {
    /// 实际用的文件夹名，与传入的存档一一对应；重名时带了序号。
    pub folders: Vec<String>,
}

fn source_path(source: &str) -> Result<PathBuf, CommandError> {
    let path = PathBuf::from(source);
    if path.is_absolute() {
        Ok(path)
    } else {
        Err(invalid_field(
            "source",
            "not_absolute",
            format!("存档来源须是绝对路径：{source}"),
        ))
    }
}

fn require_worlds(worlds: &[String]) -> Result<(), CommandError> {
    if worlds.is_empty() {
        Err(invalid_field("worlds", "empty", "请至少选择一个存档"))
    } else {
        Ok(())
    }
}

/// 在玩家选的 .zip 或文件夹里找存档：level.dat 所在的那一层，外面套几层都认，一个包里几个都列出来。只读，不占实例。
/// 一个都没有、压缩包读不了时报 `world_unusable`。
#[tauri::command]
pub async fn find_importable_worlds(
    source: String,
    facade: State<'_, Facade>,
) -> Result<Vec<ImportableWorldDto>, CommandError> {
    find_importable_worlds_with(&facade, &source).await
}

pub(crate) async fn find_importable_worlds_with(
    facade: &Facade,
    source: &str,
) -> Result<Vec<ImportableWorldDto>, CommandError> {
    let path = source_path(source)?;
    let found = facade
        .snapshot()
        .await
        .find_importable_worlds(&path)
        .await
        .map_err(instance_error)?;
    Ok(found.into_iter().map(Into::into).collect())
}

/// 把来源里选中的存档（[`ImportableWorldDto::path`]）放进实例 `id`。重名加序号，不覆盖已有的存档；`session.lock`
/// 不带过来。选中的已经不在来源里、压缩包里有越界条目时报 `world_unusable`。
///
/// `game_dir`（前端传 `gameDir`）是入队那一刻的游戏目录，当前目录已经不是它就报 `game_dir_changed`，什么都不动。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn import_worlds(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    id: String,
    source: String,
    worlds: Vec<String>,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
    running: State<'_, RunningGame>,
) -> Result<PlacedWorldsDto, CommandError> {
    let env = WorldTaskEnv {
        facade: &facade,
        tasks: &tasks,
        locks: &locks,
        sessions: running.sessions(),
    };
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = import_worlds_with(
        &env,
        &task_id,
        &game_dir,
        &id,
        &source,
        &worlds,
        events.sink(),
    )
    .await;
    events.finish().await;
    outcome
}

pub(crate) async fn import_worlds_with(
    env: &WorldTaskEnv<'_>,
    task_id: &str,
    game_dir: &str,
    id: &str,
    source: &str,
    worlds: &[String],
    events: &EventSink,
) -> Result<PlacedWorldsDto, CommandError> {
    check_instance_id(id)?;
    let source = source_path(source)?;
    require_worlds(worlds)?;
    let (_guard, _task, petalfall) = begin_world_task(env, task_id, game_dir, id, false).await?;
    // 不走 TaskHandle::run：解出与复制自己每 64 KiB 看一次令牌，就位只是改名；宽限期满丢弃 future 的话，后台线程
    // 照样把存档放进去，玩家却收到「已取消」。
    let folders = petalfall
        .import_worlds(id, &source, worlds, Some(events))
        .await
        .map_err(instance_error)?;
    Ok(PlacedWorldsDto { folders })
}

/// 把实例 `id` 的几个存档（文件夹名）复制到实例 `target`（可以是它自己，那就是多一份）。两边都以「备份」占住；
/// 重名加序号，`session.lock` 不带过去。存档不在报 `world_not_found`，正被游戏打开报 `world_in_use`。
///
/// `game_dir`（前端传 `gameDir`）是入队那一刻的游戏目录，当前目录已经不是它就报 `game_dir_changed`，什么都不动。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn copy_worlds(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    id: String,
    worlds: Vec<String>,
    target: String,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
    running: State<'_, RunningGame>,
) -> Result<PlacedWorldsDto, CommandError> {
    let env = WorldTaskEnv {
        facade: &facade,
        tasks: &tasks,
        locks: &locks,
        sessions: running.sessions(),
    };
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = copy_worlds_with(
        &env,
        &task_id,
        &game_dir,
        &id,
        &worlds,
        &target,
        events.sink(),
    )
    .await;
    events.finish().await;
    outcome
}

pub(crate) async fn copy_worlds_with(
    env: &WorldTaskEnv<'_>,
    task_id: &str,
    game_dir: &str,
    id: &str,
    worlds: &[String],
    target: &str,
    events: &EventSink,
) -> Result<PlacedWorldsDto, CommandError> {
    check_instance_id(id)?;
    check_instance_id(target)?;
    require_worlds(worlds)?;
    for world in worlds {
        check_world(world)?;
    }
    let snapshot = env.facade.snapshot().await;
    ensure_game_dir(&snapshot, game_dir)?;
    let _source = occupy_saves(&snapshot, env.locks, env.sessions, id, false).await?;
    let _target = if lock_key(target) == lock_key(id) {
        None
    } else {
        Some(occupy_saves(&snapshot, env.locks, env.sessions, target, false).await?)
    };
    let task = env.tasks.register(task_id)?;
    let petalfall = snapshot.with_cancel(task.token().clone());
    // 同导入，不走 TaskHandle::run。
    let folders = petalfall
        .copy_worlds_between(id, worlds, target, Some(events))
        .await
        .map_err(instance_error)?;
    Ok(PlacedWorldsDto { folders })
}

/// 改存档在游戏里显示的名字（level.dat 的 LevelName），文件夹不动，备份照旧对得上。名字为空、超长或带换行这类
/// 控制字符时报 `invalid_argument`，detail.field 为 level_name、reason 为 empty / too_long / control_char。
#[tauri::command]
pub async fn rename_world(
    id: String,
    world: String,
    name: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
    running: State<'_, RunningGame>,
) -> Result<(), CommandError> {
    rename_world_with(&facade, &locks, running.sessions(), &id, &world, &name).await
}

pub(crate) async fn rename_world_with(
    facade: &Facade,
    locks: &InstanceLocks,
    sessions: &GameSessions,
    id: &str,
    world: &str,
    name: &str,
) -> Result<(), CommandError> {
    check_instance_id(id)?;
    check_world(world)?;
    let petalfall = facade.snapshot().await;
    let _guard = occupy_saves(&petalfall, locks, sessions, id, true).await?;
    petalfall
        .rename_world(id, world, name)
        .await
        .map_err(instance_error)
}

/// 把存档移进回收站，可以从回收站找回；它的备份留着。存档不在报 `world_not_found`。
#[tauri::command]
pub async fn trash_world(
    id: String,
    world: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
    running: State<'_, RunningGame>,
) -> Result<(), CommandError> {
    trash_world_with(&facade, &locks, running.sessions(), &id, &world, RecycleBin).await
}

pub(crate) async fn trash_world_with(
    facade: &Facade,
    locks: &InstanceLocks,
    sessions: &GameSessions,
    id: &str,
    world: &str,
    disposer: impl Disposer + 'static,
) -> Result<(), CommandError> {
    check_instance_id(id)?;
    check_world(world)?;
    let petalfall = facade.snapshot().await;
    let _guard = occupy_saves(&petalfall, locks, sessions, id, true).await?;
    petalfall
        .trash_world(id, world, disposer)
        .await
        .map_err(instance_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::Path;

    use petalfall_core::{IsolationPolicy, Petalfall, PetalfallConfig};

    use crate::commands::error::code;
    use crate::commands::instances::tests::level_dat;
    use crate::commands::instances::InstanceActivity;
    use crate::commands::tasks::current_game_dir;

    struct Env {
        dir: tempfile::TempDir,
        facade: Facade,
        tasks: TaskRegistry,
        locks: InstanceLocks,
        sessions: GameSessions,
    }

    impl Env {
        /// 全量隔离的游戏目录，里面两个原版实例「生存」「创造」，各有空的 saves。
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let config = PetalfallConfig {
                game_directory: Some(dir.path().join(".minecraft")),
                ..PetalfallConfig::default()
            };
            let mut petalfall = Petalfall::open(
                config,
                dir.path().to_path_buf(),
                dir.path().join("config.json"),
            )
            .unwrap();
            petalfall.set_isolation_policy(IsolationPolicy::All);
            let env = Self {
                facade: Facade::new(petalfall),
                dir,
                tasks: TaskRegistry::default(),
                locks: InstanceLocks::default(),
                sessions: GameSessions::new(Some(1)),
            };
            for id in ["生存", "创造"] {
                let instance = env.saves(id).parent().unwrap().to_path_buf();
                std::fs::create_dir_all(instance.join("saves")).unwrap();
                std::fs::write(
                    instance.join(format!("{id}.json")),
                    format!(r#"{{"id":"{id}","type":"release","mainClass":"M"}}"#),
                )
                .unwrap();
            }
            env
        }

        fn ctx(&self) -> WorldTaskEnv<'_> {
            WorldTaskEnv {
                facade: &self.facade,
                tasks: &self.tasks,
                locks: &self.locks,
                sessions: &self.sessions,
            }
        }

        fn game_dir(&self) -> std::path::PathBuf {
            self.dir.path().join(".minecraft")
        }

        fn saves(&self, id: &str) -> std::path::PathBuf {
            self.game_dir().join("versions").join(id).join("saves")
        }

        fn world(&self, id: &str, world: &str, name: &str) -> std::path::PathBuf {
            let dir = self.saves(id).join(world);
            std::fs::create_dir_all(dir.join("region")).unwrap();
            std::fs::write(dir.join("level.dat"), level_dat(name)).unwrap();
            std::fs::write(dir.join("region").join("r.0.0.mca"), b"region").unwrap();
            dir
        }

        /// 实例 `id` 的游戏开着（启动命令占着它）。
        fn running(&self, id: &str) -> crate::commands::instances::InstanceGuard {
            self.locks
                .in_dir(&self.game_dir())
                .acquire(id, InstanceActivity::Running)
                .unwrap()
        }
    }

    fn listed(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn sink() -> (
        EventSink,
        tokio::sync::mpsc::UnboundedReceiver<petalfall_core::CoreEvent>,
    ) {
        tokio::sync::mpsc::unbounded_channel()
    }

    /// 地图包外面套了一层、里面两个存档：列得出来；游戏开着时导入报 instance_busy、什么都不写，关了再导就放进去。
    #[tokio::test]
    async fn worlds_in_a_zip_are_listed_and_imported_when_the_game_is_closed() {
        let env = Env::new();
        let zip = env.dir.path().join("地图.zip");
        let mut writer = zip::ZipWriter::new(std::fs::File::create(&zip).unwrap());
        for (name, body) in [
            ("地图/Sky/level.dat", level_dat("空岛")),
            ("地图/Sky/region/r.0.0.mca", b"sky".to_vec()),
            ("地图/Cave/level.dat", level_dat("洞穴")),
        ] {
            writer
                .start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(&body).unwrap();
        }
        writer.finish().unwrap();
        let source = zip.display().to_string();

        let found = find_importable_worlds_with(&env.facade, &source)
            .await
            .unwrap();
        let listed_paths: Vec<(&str, Option<&str>)> = found
            .iter()
            .map(|w| (w.path.as_str(), w.name.as_deref()))
            .collect();
        assert_eq!(
            listed_paths,
            [("地图/Cave", Some("洞穴")), ("地图/Sky", Some("空岛"))]
        );

        let game_dir = current_game_dir(&env.facade).await;
        let (events, _rx) = sink();
        let picked = vec!["地图/Sky".to_owned()];
        let game = env.running("生存");
        let err = import_worlds_with(
            &env.ctx(),
            "t1",
            &game_dir,
            "生存",
            &source,
            &picked,
            &events,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::INSTANCE_BUSY, "{err:?}");
        assert!(listed(&env.saves("生存")).is_empty());
        drop(game);

        let empty = import_worlds_with(&env.ctx(), "t2", &game_dir, "生存", &source, &[], &events)
            .await
            .unwrap_err();
        assert_eq!(empty.code, code::INVALID_ARGUMENT);

        let placed = import_worlds_with(
            &env.ctx(),
            "t3",
            &game_dir,
            "生存",
            &source,
            &picked,
            &events,
        )
        .await
        .unwrap();
        assert_eq!(placed.folders, ["Sky"]);
        assert_eq!(listed(&env.saves("生存")), ["Sky"]);
        assert_eq!(
            std::fs::read(
                env.saves("生存")
                    .join("Sky")
                    .join("region")
                    .join("r.0.0.mca")
            )
            .unwrap(),
            b"sky"
        );
    }

    /// 复制到别的实例时两边都占住：目标的游戏开着报 instance_busy；放开后复制过去，重名加序号。
    #[tokio::test]
    async fn copying_to_another_instance_holds_both() {
        let env = Env::new();
        env.world("生存", "家", "家");
        env.world("创造", "家", "创造里的家");
        let game_dir = current_game_dir(&env.facade).await;
        let (events, _rx) = sink();
        let picked = vec!["家".to_owned()];

        let game = env.running("创造");
        let err = copy_worlds_with(
            &env.ctx(),
            "t1",
            &game_dir,
            "生存",
            &picked,
            "创造",
            &events,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::INSTANCE_BUSY, "{err:?}");
        assert_eq!(err.detail.unwrap()["id"], serde_json::json!("创造"));
        drop(game);

        let placed = copy_worlds_with(
            &env.ctx(),
            "t2",
            &game_dir,
            "生存",
            &picked,
            "创造",
            &events,
        )
        .await
        .unwrap();
        assert_eq!(placed.folders, ["家 (1)"]);
        assert_eq!(listed(&env.saves("创造")), ["家", "家 (1)"]);
        assert_eq!(listed(&env.saves("生存")), ["家"]);
    }

    /// 存档被游戏打开着（session.lock 锁着）时改名与移到回收站都报 world_in_use，存档原样。
    #[tokio::test]
    async fn a_world_open_in_the_game_is_left_alone() {
        let env = Env::new();
        let world = env.world("生存", "家", "家");
        let lock = std::fs::File::create(world.join("session.lock")).unwrap();
        lock.lock().unwrap();
        let before = std::fs::read(world.join("level.dat")).unwrap();

        let renamed =
            rename_world_with(&env.facade, &env.locks, &env.sessions, "生存", "家", "新家")
                .await
                .unwrap_err();
        assert_eq!(renamed.code, code::WORLD_IN_USE, "{renamed:?}");
        let trashed = trash_world_with(
            &env.facade,
            &env.locks,
            &env.sessions,
            "生存",
            "家",
            RecycleBin,
        )
        .await
        .unwrap_err();
        assert_eq!(trashed.code, code::WORLD_IN_USE, "{trashed:?}");
        assert_eq!(std::fs::read(world.join("level.dat")).unwrap(), before);
        assert_eq!(listed(&env.saves("生存")), ["家"]);
        lock.unlock().unwrap();
        drop(lock);

        rename_world_with(&env.facade, &env.locks, &env.sessions, "生存", "家", "新家")
            .await
            .unwrap();
        let content = env
            .facade
            .snapshot()
            .await
            .instance_content("生存")
            .await
            .unwrap();
        assert_eq!(content.worlds[0].dir_name, "家");
        assert!(matches!(
            &content.worlds[0].level,
            petalfall_core::LevelInfo::Read(level) if level.name.as_deref() == Some("新家")
        ));
    }
}
