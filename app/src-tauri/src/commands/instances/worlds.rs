//! 存档备份、恢复、导出与共用存档的读写检查。
//!
//! 备份放在游戏目录下的启动器元数据区，按实例与存档文件夹名分目录；不隔离、共用游戏目录 saves 的存档
//! 归在共用的一份下，几个实例看到的是同一批备份。备份、恢复、导出是长任务，占住实例做「备份」：
//! 与启动、运行、改名、删除、新建、补全互斥，与 Mod 改动、被别的实例当作基底并行。它们只碰存档与备份区，
//! 用不到基底的客户端 jar 与 natives，所以不占基底：基底这期间可以补全，删除与改名有依赖检查挡着。
//! 列表不占实例；删除备份只碰备份区，以「改动」占住实例，挡开改名时挪走备份目录。

use super::*;

/// 一份存档备份。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WorldBackupDto {
    /// 备份文件名，恢复与删除凭它指定。
    pub file: String,
    /// auto：游戏退出后自动备份的；manual：手动备份的。
    pub kind: BackupKind,
    /// 备份时刻（Unix 毫秒）。
    pub created_at: u64,
    pub size_bytes: u64,
    /// 备份时 level.dat 里的存档名；读不出来时为 null。
    pub level_name: Option<String>,
}

/// 一个存档的全部备份。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WorldBackupListDto {
    pub world: String,
    /// instance：实例自己的存档；shared：共用游戏目录 saves 的存档，所有共用的实例看到的是同一份。
    pub scope: &'static str,
    /// 这个存档的备份目录。
    pub dir: String,
    /// 新的在前。
    pub backups: Vec<WorldBackupDto>,
    pub total_bytes: u64,
}

/// 备份归在哪份存档名下；从别处找回时前端把列表里的这一项原样传回来。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "scope", rename_all = "snake_case")]
pub enum WorldSourceDto {
    /// 隔离实例自己的存档；这个实例可能已经删除。
    Instance { id: String },
    /// 不隔离的实例共用的存档。
    Shared,
}

impl WorldSourceDto {
    fn checked_scope(self) -> Result<WorldScope, CommandError> {
        match self {
            Self::Instance { id } => {
                check_instance_id(&id)?;
                Ok(WorldScope::Instance(id))
            }
            Self::Shared => Ok(WorldScope::Shared),
        }
    }
}

impl From<WorldScope> for WorldSourceDto {
    fn from(scope: WorldScope) -> Self {
        match scope {
            WorldScope::Instance(id) => Self::Instance { id },
            WorldScope::Shared => Self::Shared,
        }
    }
}

/// 全部来源的存档备份，按最近备份时间倒序。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AllWorldBackupsDto {
    pub backups_dir: String,
    pub worlds: Vec<SourceWorldBackupsDto>,
    pub unreadable: Vec<String>,
}

/// 共用存档的来源始终存在，隔离存档以实例库当前能否发现为准。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SourceWorldBackupsDto {
    pub world: String,
    pub source: WorldSourceDto,
    pub source_exists: bool,
    pub backups: Vec<WorldBackupDto>,
    pub total_bytes: u64,
}

/// 一个能从备份找回的存档。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RecoverableWorldDto {
    pub world: String,
    pub source: WorldSourceDto,
    /// 这个实例自己的存档、文件夹已经不在；为 false 时来自别的实例或共用存档。
    pub missing: bool,
    /// 来源实例已经不在当前游戏目录里。
    pub instance_deleted: bool,
    /// 新的在前，至少一份。
    pub backups: Vec<WorldBackupDto>,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RecoverableWorldsDto {
    /// 这个实例里已经不在的在前，两组各按最近一份备份从新到旧。
    pub worlds: Vec<RecoverableWorldDto>,
    /// 清单读不懂、没能列出的存档备份目录。
    pub unreadable: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BackupResultDto {
    pub backup: WorldBackupDto,
    /// 这次顺带清理掉的旧自动备份份数。
    pub pruned: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RestoreResultDto {
    /// 恢复出的存档文件夹名；从别处找回又撞上同名存档时与备份的存档名不同。
    pub world: String,
    /// 原来的存档是否移进了回收站；恢复时存档文件夹已经不在，或是从别处找回时为 false。
    pub previous_in_recycle_bin: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ExportResultDto {
    pub path: String,
    pub size_bytes: u64,
}

pub(super) fn world_backup_dto(backup: WorldBackup) -> WorldBackupDto {
    WorldBackupDto {
        file: backup.file,
        kind: backup.kind,
        created_at: backup.created_at,
        size_bytes: backup.size_bytes,
        level_name: backup.level_name,
    }
}

pub(super) fn world_scope_key(scope: &WorldScope) -> &'static str {
    match scope {
        WorldScope::Instance(_) => "instance",
        WorldScope::Shared => "shared",
    }
}

pub(super) fn world_backup_list_dto(list: WorldBackupList) -> WorldBackupListDto {
    WorldBackupListDto {
        scope: world_scope_key(&list.scope),
        world: list.world,
        dir: list.dir.display().to_string(),
        backups: list.backups.into_iter().map(world_backup_dto).collect(),
        total_bytes: list.total_bytes,
    }
}

pub(super) fn recoverable_worlds_dto(found: RecoverableWorlds) -> RecoverableWorldsDto {
    RecoverableWorldsDto {
        worlds: found
            .worlds
            .into_iter()
            .map(|world| RecoverableWorldDto {
                world: world.world,
                source: world.source.into(),
                missing: world.missing,
                instance_deleted: world.instance_deleted,
                backups: world.backups.into_iter().map(world_backup_dto).collect(),
                total_bytes: world.total_bytes,
            })
            .collect(),
        unreadable: found
            .unreadable
            .iter()
            .map(|dir| dir.display().to_string())
            .collect(),
    }
}

/// 存档文件夹名与备份文件名都要拼进路径，和实例 id 用同一套路径安全规则。
pub(super) fn check_path_segment(field: &str, value: &str, what: &str) -> Result<(), CommandError> {
    if is_safe_instance_id(value) {
        Ok(())
    } else {
        Err(invalid_field(
            field,
            "unsafe",
            format!("{what}不合法：{value:?}"),
        ))
    }
}

/// 长任务要在登记任务之前挡住不安全的实例 id；报法与门面一致（detail.field 为 id、reason 为 unsafe_id）。
pub(crate) fn check_instance_id(id: &str) -> Result<(), CommandError> {
    if is_safe_instance_id(id) {
        Ok(())
    } else {
        Err(instance_error(CoreError::from(InstanceError::InvalidId {
            id: id.to_owned(),
        })))
    }
}

pub(crate) fn check_world(world: &str) -> Result<(), CommandError> {
    check_path_segment("world", world, "存档文件夹名")
}

pub(super) fn check_backup_file(file: &str) -> Result<(), CommandError> {
    check_path_segment("file", file, "备份文件名")
}

/// 导出位置来自系统保存对话框，这里先挡住词法上就不对的：父目录在不在、是否落在存档里面由门面判断。
pub(crate) fn check_export_dest(dest: &str) -> Result<PathBuf, CommandError> {
    let path = PathBuf::from(dest);
    if !path.is_absolute() {
        return Err(invalid_field(
            "dest",
            "not_absolute",
            format!("导出位置须是绝对路径：{dest}"),
        ));
    }
    let is_zip = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
    if !is_zip {
        return Err(invalid_field(
            "dest",
            "not_zip",
            format!("导出文件须是 .zip：{dest}"),
        ));
    }
    Ok(path)
}

/// 共用存档的跨实例检查。实例锁只管自己这个实例：同一个游戏目录里另一个也不隔离的实例正开着游戏（加载或运行）
/// 时，它可能正打开着这份共用存档，打包会拿到半截、恢复会被它下次保存盖掉。会话表里各局逐一看；别的游戏目录里
/// 的局用的是那个目录的共用存档，按当前目录解析它的实例名得到的是另一个实例，不看。
pub(super) async fn ensure_shared_world_free(
    petalfall: &Petalfall,
    sessions: &GameSessions,
    id: &str,
) -> Result<(), CommandError> {
    let others: Vec<_> = sessions
        .occupants()
        .into_iter()
        // 占着游戏的就是自己时，实例锁已经拦下了。
        .filter(|other| lock_key(&other.version_id) != lock_key(id))
        .filter(|other| same_path(&other.game_dir, petalfall.game_dir()))
        .collect();
    // 没有别的局时不碰盘：每次备份、恢复都会经过这里。
    if others.is_empty() {
        return Ok(());
    }
    if petalfall.world_scope(id).await.map_err(instance_error)? != WorldScope::Shared {
        return Ok(());
    }
    for other in others {
        if petalfall
            .world_scope(&other.version_id)
            .await
            .map_err(instance_error)?
            == WorldScope::Shared
        {
            let activity = if other.running {
                InstanceActivity::Running
            } else {
                InstanceActivity::Launching
            };
            return Err(busy(&other.version_id, activity));
        }
    }
    Ok(())
}

/// 启动前的共用存档检查，与 [`ensure_shared_world_free`] 方向相反：另一个也不隔离的实例正在备份、恢复或
/// 导出共用存档时，这个实例的游戏一起来就可能打开同一份存档，边写边打包得到的备份是半截的。还不隔离的实例在升级，
/// 就是正把共用存档复制进自己的目录（升级前转成隔离），同样算。
pub(crate) async fn ensure_shared_worlds_settled(
    petalfall: &Petalfall,
    locks: &InstanceLocks,
    id: &str,
) -> Result<(), CommandError> {
    // 只看同一个游戏目录里的：共用存档在游戏目录根下，别的目录里备份的不会是这一份。
    let dir = locks.in_dir(petalfall.game_dir());
    let others: Vec<(String, InstanceActivity)> =
        [InstanceActivity::BackingUp, InstanceActivity::Upgrading]
            .into_iter()
            .flat_map(|activity| {
                dir.holding(activity)
                    .into_iter()
                    .map(move |other| (other, activity))
            })
            .filter(|(other, _)| lock_key(other) != lock_key(id))
            .collect();
    // 没有别的实例在备份时不碰盘：每次启动都会经过这里。
    if others.is_empty() {
        return Ok(());
    }
    if petalfall.world_scope(id).await.map_err(instance_error)? != WorldScope::Shared {
        return Ok(());
    }
    for (other, activity) in others {
        if petalfall
            .world_scope(&other)
            .await
            .map_err(instance_error)?
            == WorldScope::Shared
        {
            return Err(busy(&other, activity));
        }
    }
    Ok(())
}

/// 导出整合包要把存档整份读走：本实例在启动、运行、备份或恢复，或共用这份存档的别的实例开着游戏、在备份或
/// 恢复时，存档随时在变，读到的是半截。调用方已占住自己并记下正在读存档，都是先写自己的、再读对方的。
pub(crate) async fn ensure_saves_settled_for_reading(
    petalfall: &Petalfall,
    locks: &InstanceLocks,
    sessions: &GameSessions,
    id: &str,
) -> Result<(), CommandError> {
    if let (
        Some(
            activity @ (InstanceActivity::Launching
            | InstanceActivity::Running
            | InstanceActivity::BackingUp),
        ),
        _,
    ) = locks.in_dir(petalfall.game_dir()).occupancy(id)
    {
        return Err(busy(id, activity));
    }
    ensure_shared_world_free(petalfall, sessions, id).await?;
    ensure_shared_worlds_settled(petalfall, locks, id).await?;
    ensure_saves_not_written(petalfall, locks, id).await
}

/// 装数据包写的是 `saves/<存档>/datapacks`，装地图往 `saves` 里添存档：本实例或共用这份存档的实例在备份、
/// 恢复或把存档打进整合包时，写进去的文件会让打包读到半截、让恢复的改名就位失败。调用方已占住自己并记下正在写存档。
pub(crate) async fn ensure_saves_free_for_writing(
    petalfall: &Petalfall,
    locks: &InstanceLocks,
    id: &str,
) -> Result<(), CommandError> {
    if locks.in_dir(petalfall.game_dir()).occupancy(id).0 == Some(InstanceActivity::BackingUp) {
        return Err(busy(id, InstanceActivity::BackingUp));
    }
    ensure_shared_worlds_settled(petalfall, locks, id).await?;
    ensure_saves_not_read(petalfall, locks, id).await
}

/// 换掉资源包、光影、数据包的旧文件之前的检查：本实例，或共用同一个工作目录的另一个不隔离实例在启动或运行时报
/// instance_busy。开着的游戏占着启用中的包，又会按内存里的状态重写 options.txt 与光影设置，换了也留不住。
pub(crate) async fn ensure_game_closed(
    petalfall: &Petalfall,
    locks: &InstanceLocks,
    id: &str,
) -> Result<(), CommandError> {
    let scoped = locks.in_dir(petalfall.game_dir());
    let in_game: Vec<(String, InstanceActivity)> =
        [InstanceActivity::Launching, InstanceActivity::Running]
            .into_iter()
            .flat_map(|activity| {
                scoped
                    .holding(activity)
                    .into_iter()
                    .map(move |other| (other, activity))
            })
            .collect();
    // 没有别的局时不碰盘。
    if in_game.is_empty() {
        return Ok(());
    }
    if let Some((_, activity)) = in_game
        .iter()
        .find(|(other, _)| lock_key(other) == lock_key(id))
    {
        return Err(busy(id, *activity));
    }
    if petalfall.world_scope(id).await.map_err(instance_error)? != WorldScope::Shared {
        return Ok(());
    }
    for (other, activity) in in_game {
        if petalfall
            .world_scope(&other)
            .await
            .map_err(instance_error)?
            == WorldScope::Shared
        {
            return Err(busy(&other, activity));
        }
    }
    Ok(())
}

/// 启动前的存档检查：别的不隔离实例在备份或恢复共用存档，或者本实例、共用这份存档的实例正把存档打进整合包时，
/// 游戏一起来就可能写这份存档。调用方已占住自己，导出那边先记下再查，两边至少有一方看得到对方。
pub(crate) async fn ensure_saves_free_for_launch(
    petalfall: &Petalfall,
    locks: &InstanceLocks,
    id: &str,
) -> Result<(), CommandError> {
    ensure_shared_worlds_settled(petalfall, locks, id).await?;
    ensure_saves_not_read(petalfall, locks, id).await
}

/// 恢复要替换存档：本实例，或共用这份存档的另一个不隔离实例，正在把存档打进整合包时报 instance_busy，
/// detail 指向导出的那个实例。导出对外是「改动中」，所以 activity 报 modifying，正文写明是在导出。
pub(super) async fn ensure_saves_not_read(
    petalfall: &Petalfall,
    locks: &InstanceLocks,
    id: &str,
) -> Result<(), CommandError> {
    let readers = locks.in_dir(petalfall.game_dir()).reading_saves();
    match saves_holder(petalfall, id, readers).await? {
        Some(reader) => Err(saves_busy(
            &reader,
            format!("实例 {reader} 正在导出带存档的整合包，请稍后重试"),
        )),
        None => Ok(()),
    }
}

/// 备份、恢复、导出存档与带存档的导出整合包：本实例或共用这份存档的实例正在往存档里装数据包、装地图时报
/// instance_busy，detail 指向正在安装的那个实例。
pub(super) async fn ensure_saves_not_written(
    petalfall: &Petalfall,
    locks: &InstanceLocks,
    id: &str,
) -> Result<(), CommandError> {
    let writers = locks.in_dir(petalfall.game_dir()).writing_saves();
    match saves_holder(petalfall, id, writers).await? {
        Some(writer) => Err(saves_busy(
            &writer,
            format!("实例 {writer} 正在安装数据包或地图，请稍后重试"),
        )),
        None => Ok(()),
    }
}

/// `marked` 里和实例 `id` 用同一份存档的那个实例：它自己，或者同为不隔离的实例。
pub(super) async fn saves_holder(
    petalfall: &Petalfall,
    id: &str,
    marked: Vec<String>,
) -> Result<Option<String>, CommandError> {
    // 没有记录时不碰盘：每次恢复、备份都会经过这里。
    if marked.is_empty() {
        return Ok(None);
    }
    if let Some(own) = marked.iter().find(|m| lock_key(m) == lock_key(id)) {
        return Ok(Some(own.clone()));
    }
    if petalfall.world_scope(id).await.map_err(instance_error)? != WorldScope::Shared {
        return Ok(None);
    }
    for other in marked {
        if petalfall
            .world_scope(&other)
            .await
            .map_err(instance_error)?
            == WorldScope::Shared
        {
            return Ok(Some(other));
        }
    }
    Ok(None)
}

/// 导出整合包与装数据包对外都是「改动中」，所以 activity 报 modifying，正文写明在做什么。
pub(super) fn saves_busy(id: &str, message: String) -> CommandError {
    CommandError::new(code::INSTANCE_BUSY, message)
        .with_detail(json!({ "id": id, "activity": InstanceActivity::Modifying }))
}

/// 备份、恢复、导出这三个长任务要用的共享状态。
pub(crate) struct WorldTaskEnv<'a> {
    pub facade: &'a Facade,
    pub tasks: &'a TaskRegistry,
    pub locks: &'a InstanceLocks,
    pub sessions: &'a GameSessions,
}

/// 三个长任务共同的开头（参数已由调用方校验过）：取快照核对游戏目录还是发起时的 `game_dir`，占住实例，
/// 共用存档再查别的实例的游戏，最后登记任务、给快照挂上取消令牌。被拒绝的调用不占任务 id。
pub(crate) async fn begin_world_task<'a>(
    env: &WorldTaskEnv<'a>,
    task_id: &str,
    game_dir: &str,
    id: &str,
    replaces_saves: bool,
) -> Result<(InstanceGuard, TaskHandle<'a>, Petalfall), CommandError> {
    let snapshot = env.facade.snapshot().await;
    ensure_game_dir(&snapshot, game_dir)?;
    let guard = occupy_saves(&snapshot, env.locks, env.sessions, id, replaces_saves).await?;
    let task = env.tasks.register(task_id)?;
    let petalfall = snapshot.with_cancel(task.token().clone());
    Ok((guard, task, petalfall))
}

/// 以「备份」占住实例去动它的存档：先占自己，共用存档再查别的实例的游戏，最后查有没有实例正往存档里写或从里面读。
/// `replaces_saves` 为 false 时只读或只往里添（备份、导出、导入、复制），可以和读存档的导出整合包并行；替换或改动
/// 已有存档的（恢复、改名、移到回收站）得等它读完。
pub(crate) async fn occupy_saves(
    snapshot: &Petalfall,
    locks: &InstanceLocks,
    sessions: &GameSessions,
    id: &str,
    replaces_saves: bool,
) -> Result<InstanceGuard, CommandError> {
    let guard = locks
        .in_dir(snapshot.game_dir())
        .acquire(id, InstanceActivity::BackingUp)?;
    ensure_shared_world_free(snapshot, sessions, id).await?;
    if replaces_saves {
        ensure_saves_not_read(snapshot, locks, id).await?;
    }
    ensure_saves_not_written(snapshot, locks, id).await?;
    Ok(guard)
}

/// 已经占住的实例要从共用存档里复制（升级前转成隔离）：同 [`occupy_saves`] 只读的那几条，别的不隔离实例开着游戏、
/// 或有实例正往共用存档里写时报 instance_busy。
pub(crate) async fn ensure_shared_saves_readable(
    snapshot: &Petalfall,
    locks: &InstanceLocks,
    sessions: &GameSessions,
    id: &str,
) -> Result<(), CommandError> {
    ensure_shared_world_free(snapshot, sessions, id).await?;
    ensure_saves_not_written(snapshot, locks, id).await
}

/// 手动备份一个存档（工作目录下 `saves/<world>`）。长任务：进度经 core-event 推送并带 `task_id`，可取消，
/// 取消后不留半截文件。自动备份开着时，备份完按保留策略清理旧的自动备份，手动备份不清理。
///
/// 游戏启动中或运行中报 `instance_busy`（detail.activity 为 launching / running）；共用存档在别的不隔离实例
/// 开着游戏时同样报 `instance_busy`，detail.id 为那个实例。存档不在报 `world_not_found`，被游戏打开着报
/// `world_in_use`。
///
/// `game_dir`（前端传 `gameDir`）是入队那一刻的游戏目录，当前目录已经不是它（切换目录后重试）就报
/// `game_dir_changed`，什么都不动。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn backup_world(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    id: String,
    world: String,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
    running: State<'_, RunningGame>,
) -> Result<BackupResultDto, CommandError> {
    let env = WorldTaskEnv {
        facade: &facade,
        tasks: &tasks,
        locks: &locks,
        sessions: running.sessions(),
    };
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = backup_world_with(&env, &task_id, &game_dir, &id, &world, events.sink()).await;
    events.finish().await;
    outcome
}

pub(crate) async fn backup_world_with(
    env: &WorldTaskEnv<'_>,
    task_id: &str,
    game_dir: &str,
    id: &str,
    world: &str,
    events: &EventSink,
) -> Result<BackupResultDto, CommandError> {
    check_instance_id(id)?;
    check_world(world)?;
    let (_guard, task, petalfall) = begin_world_task(env, task_id, game_dir, id, false).await?;
    let outcome = task
        .run(async {
            petalfall
                .backup_world(id, world, BackupKind::Manual, Some(events))
                .await
                .map_err(instance_error)
        })
        .await?;
    Ok(BackupResultDto {
        backup: world_backup_dto(outcome.backup),
        pruned: outcome.pruned,
    })
}

/// 一个存档的全部备份，新的在前。只读，不占实例；存档文件夹已经不在了也照常列出。
#[tauri::command]
pub async fn list_world_backups(
    id: String,
    world: String,
    facade: State<'_, Facade>,
) -> Result<WorldBackupListDto, CommandError> {
    list_world_backups_with(&facade, &id, &world).await
}

pub(crate) async fn list_world_backups_with(
    facade: &Facade,
    id: &str,
    world: &str,
) -> Result<WorldBackupListDto, CommandError> {
    check_world(world)?;
    let petalfall = facade.snapshot().await;
    let list = petalfall
        .list_world_backups(id, world)
        .await
        .map_err(instance_error)?;
    Ok(world_backup_list_dto(list))
}

/// 当前游戏目录下的全部存档备份，不要求存在可用实例。
#[tauri::command]
pub async fn list_all_world_backups(
    facade: State<'_, Facade>,
) -> Result<AllWorldBackupsDto, CommandError> {
    list_all_world_backups_with(&facade).await
}

async fn list_all_world_backups_with(facade: &Facade) -> Result<AllWorldBackupsDto, CommandError> {
    let found = facade
        .snapshot()
        .await
        .list_all_world_backups()
        .await
        .map_err(instance_error)?;
    Ok(AllWorldBackupsDto {
        backups_dir: found.backups_dir.display().to_string(),
        worlds: found
            .worlds
            .into_iter()
            .map(|w| SourceWorldBackupsDto {
                world: w.world,
                source: w.source.into(),
                source_exists: w.source_exists,
                backups: w.backups.into_iter().map(world_backup_dto).collect(),
                total_bytes: w.total_bytes,
            })
            .collect(),
        unreadable: found
            .unreadable
            .iter()
            .map(|dir| dir.display().to_string())
            .collect(),
    })
}

/// 只打开当前游戏目录的备份根，不接受来自页面的路径。
#[tauri::command]
pub async fn open_world_backups_dir(
    app: AppHandle,
    facade: State<'_, Facade>,
) -> Result<(), CommandError> {
    let path = world_backups_dir_with(&facade).await?;
    let text = path.to_str().ok_or_else(|| {
        CommandError::new(code::OPEN_FAILED, "文件夹路径含无法表示的字符")
            .with_detail(json!({ "path": path.display().to_string() }))
    })?;
    app.opener().open_path(text, None::<&str>).map_err(|err| {
        tracing::warn!(path = text, error = %err, "打开存档备份文件夹失败");
        CommandError::new(code::OPEN_FAILED, format!("打开文件夹失败：{err}"))
            .with_detail(json!({ "path": text }))
    })
}

async fn world_backups_dir_with(facade: &Facade) -> Result<PathBuf, CommandError> {
    facade
        .snapshot()
        .await
        .ensure_world_backups_dir()
        .await
        .map_err(instance_error)
}

/// 即使原实例已删除，也要挡住同名实例的改名与移动。共用备份由门面的存档锁串行处理。
fn lock_backup_source(
    petalfall: &Petalfall,
    locks: &InstanceLocks,
    source: WorldSourceDto,
    world: &str,
    file: &str,
) -> Result<(WorldScope, Option<InstanceGuard>), CommandError> {
    check_world(world)?;
    check_backup_file(file)?;
    let scope = source.checked_scope()?;
    let guard = match &scope {
        WorldScope::Instance(id) => Some(
            locks
                .in_dir(petalfall.game_dir())
                .acquire(id, InstanceActivity::Modifying)?,
        ),
        WorldScope::Shared => None,
    };
    Ok((scope, guard))
}

/// 按原来源导出压缩包，无需读取当前存档。长任务：进度经 core-event 推送并带 `task_id`，可取消，取消后不留半截
/// 文件。以「改动」占住来源实例，挡开它的改名与移动，不挡它的游戏：复制的是已经打好的包，不碰存档。
///
/// `game_dir`（前端传 `gameDir`）是入队那一刻的游戏目录，当前目录已经不是它（切换目录后重试）就报
/// `game_dir_changed`，什么都不动。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn export_world_backup_archive(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    source: WorldSourceDto,
    world: String,
    file: String,
    destination: String,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
    running: State<'_, RunningGame>,
    exports: State<'_, ExportedFiles>,
) -> Result<ExportResultDto, CommandError> {
    let env = WorldTaskEnv {
        facade: &facade,
        tasks: &tasks,
        locks: &locks,
        sessions: running.sessions(),
    };
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = export_world_backup_archive_with(
        &env,
        &task_id,
        &game_dir,
        source,
        &world,
        &file,
        &destination,
        events.sink(),
    )
    .await;
    events.finish().await;
    // 完成通知上的「打开所在文件夹」要定位它
    if let Ok(done) = &outcome {
        exports.record(Path::new(&done.path));
    }
    outcome
}

#[allow(clippy::too_many_arguments)]
async fn export_world_backup_archive_with(
    env: &WorldTaskEnv<'_>,
    task_id: &str,
    game_dir: &str,
    source: WorldSourceDto,
    world: &str,
    file: &str,
    destination: &str,
    events: &EventSink,
) -> Result<ExportResultDto, CommandError> {
    let dest = check_export_dest(destination)?;
    let snapshot = env.facade.snapshot().await;
    ensure_game_dir(&snapshot, game_dir)?;
    let (scope, _guard) = lock_backup_source(&snapshot, env.locks, source, world, file)?;
    let task = env.tasks.register(task_id)?;
    let petalfall = snapshot.with_cancel(task.token().clone());
    let result = task
        .run(async {
            petalfall
                .export_world_backup_archive(&scope, world, file, &dest, Some(events))
                .await
                .map_err(instance_error)
        })
        .await?;
    Ok(ExportResultDto {
        path: result.path.display().to_string(),
        size_bytes: result.size_bytes,
    })
}

/// 按原来源把备份移至回收站，并从该来源的清单中删除。
#[tauri::command]
pub async fn delete_source_world_backup(
    source: WorldSourceDto,
    world: String,
    file: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<(), CommandError> {
    delete_source_world_backup_with(&facade, &locks, source, &world, &file, RecycleBin).await
}

async fn delete_source_world_backup_with(
    facade: &Facade,
    locks: &InstanceLocks,
    source: WorldSourceDto,
    world: &str,
    file: &str,
    disposer: impl Disposer + 'static,
) -> Result<(), CommandError> {
    let petalfall = facade.snapshot().await;
    let (scope, _guard) = lock_backup_source(&petalfall, locks, source, world, file)?;
    petalfall
        .delete_source_world_backup(&scope, world, file, disposer)
        .await
        .map_err(instance_error)
}

/// 这个实例能从备份找回的存档：它自己的存档里文件夹已经不在的，加上别的实例（含已删除的）与共用存档留下的备份。
/// 只读，不占实例。
#[tauri::command]
pub async fn list_recoverable_worlds(
    id: String,
    facade: State<'_, Facade>,
) -> Result<RecoverableWorldsDto, CommandError> {
    list_recoverable_worlds_with(&facade, &id).await
}

pub(crate) async fn list_recoverable_worlds_with(
    facade: &Facade,
    id: &str,
) -> Result<RecoverableWorldsDto, CommandError> {
    let petalfall = facade.snapshot().await;
    let found = petalfall
        .recoverable_worlds(id)
        .await
        .map_err(instance_error)?;
    Ok(recoverable_worlds_dto(found))
}

/// 用一份备份替换现在的存档：先解压到临时目录并确认 level.dat 读得出，再把现在的存档移入回收站、换上新的。
/// 长任务，解压期间可取消，取消或失败时现在的存档原样不动；开始换存档之后不再响应取消，换完才返回，结果按
/// 实际报。占用规则与 `backup_world` 相同。备份不在报 `world_backup_not_found`，备份损坏或有越界条目报
/// `world_backup_corrupt`；原存档已进回收站、新的没放到位时报 `world_restore_incomplete`，detail.staged 为恢复
/// 出的副本。
///
/// 带上 `source`（`list_recoverable_worlds` 给出的来源）时改为找回：`world` 与 `file` 指来源名下的那份备份，恢复成
/// 实例 `id` 的新存档，从不替换已有的存档，见 [`recover_world_with`]。
///
/// `game_dir`（前端传 `gameDir`）是入队那一刻的游戏目录，当前目录已经不是它（切换目录后重试）就报
/// `game_dir_changed`，什么都不动。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn restore_world_backup(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    id: String,
    world: String,
    file: String,
    source: Option<WorldSourceDto>,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
    running: State<'_, RunningGame>,
) -> Result<RestoreResultDto, CommandError> {
    let env = WorldTaskEnv {
        facade: &facade,
        tasks: &tasks,
        locks: &locks,
        sessions: running.sessions(),
    };
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let sink = events.sink();
    let outcome = match source {
        None => {
            restore_world_backup_with(
                &env, &task_id, &game_dir, &id, &world, &file, RecycleBin, sink,
            )
            .await
        }
        Some(source) => {
            recover_world_with(&env, &task_id, &game_dir, &id, source, &world, &file, sink).await
        }
    };
    events.finish().await;
    outcome
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn restore_world_backup_with(
    env: &WorldTaskEnv<'_>,
    task_id: &str,
    game_dir: &str,
    id: &str,
    world: &str,
    file: &str,
    disposer: impl Disposer + 'static,
    events: &EventSink,
) -> Result<RestoreResultDto, CommandError> {
    check_instance_id(id)?;
    check_world(world)?;
    check_backup_file(file)?;
    let (_guard, _task, petalfall) = begin_world_task(env, task_id, game_dir, id, true).await?;
    // 不走 TaskHandle::run：解压阶段自己看令牌，取消时很快停下；换存档一旦开始就停不下来了，宽限期满丢弃
    // future 只是不再等它，后台线程照样换完，用户却收到「已取消」，实例也放开了，半途就能启动游戏。
    // 新副本没能就位时也得照实报出它在哪，不能被 run 盖成取消。
    let outcome = petalfall
        .restore_world_backup(id, world, file, disposer, Some(events))
        .await
        .map_err(instance_error)?;
    Ok(RestoreResultDto {
        world: outcome.world,
        previous_in_recycle_bin: outcome.previous_in_recycle_bin,
    })
}

/// 把 `source` 名下存档 `world` 的一份备份恢复成实例 `id` 的新存档；已有同名存档文件夹时另起名字，出参的 `world`
/// 是实际的文件夹名。占用规则、取消与报错同恢复；来源是别的隔离实例时还以「改动」占住它，挡开改名时挪走备份目录，
/// 它的游戏开着、存档在备份都不碍事。
#[allow(clippy::too_many_arguments)]
pub(crate) async fn recover_world_with(
    env: &WorldTaskEnv<'_>,
    task_id: &str,
    game_dir: &str,
    id: &str,
    source: WorldSourceDto,
    world: &str,
    file: &str,
    events: &EventSink,
) -> Result<RestoreResultDto, CommandError> {
    check_instance_id(id)?;
    check_world(world)?;
    check_backup_file(file)?;
    let source = source.checked_scope()?;
    let (_guard, _task, petalfall) = begin_world_task(env, task_id, game_dir, id, true).await?;
    let _source_guard = match &source {
        WorldScope::Instance(other) if lock_key(other) != lock_key(id) => Some(
            env.locks
                .in_dir(petalfall.game_dir())
                .acquire(other, InstanceActivity::Modifying)?,
        ),
        _ => None,
    };
    // 不走 TaskHandle::run，理由同恢复：就位一旦开始就停不下来，结果按实际报。
    let outcome = petalfall
        .recover_world(id, &source, world, file, Some(events))
        .await
        .map_err(instance_error)?;
    Ok(RestoreResultDto {
        world: outcome.world,
        previous_in_recycle_bin: outcome.previous_in_recycle_bin,
    })
}

/// 把一份备份移入回收站并从备份列表里去掉。可以从回收站找回，所以不需要确认。只碰备份区，以「改动」占住实例：
/// 游戏运行中、备份进行中照常能删（与同一存档的备份、恢复由门面按存档排队），改名、删除实例、新建、补全进行中
/// 报 `instance_busy`。备份不在报 `world_backup_not_found`。
#[tauri::command]
pub async fn delete_world_backup(
    id: String,
    world: String,
    file: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<(), CommandError> {
    delete_world_backup_with(&facade, &locks, &id, &world, &file, RecycleBin).await
}

pub(crate) async fn delete_world_backup_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    world: &str,
    file: &str,
    disposer: impl Disposer + 'static,
) -> Result<(), CommandError> {
    check_world(world)?;
    check_backup_file(file)?;
    // 备份目录按实例名放，改名时整个挪走，挪的时候不看存档锁：不占住实例的话，这边删到一半，清单会按旧路径
    // 重新写出来，挪过去的清单里却还记着删掉的那份。
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    petalfall
        .delete_world_backup(id, world, file, disposer)
        .await
        .map_err(instance_error)
}

/// 把存档打包导出到 `dest`（系统保存对话框选的位置，已存在则覆盖）：zip 里是一层存档文件夹，解压进 saves
/// 就能直接用。长任务，可取消；占用规则与 `backup_world` 相同。`dest` 不是绝对路径、不是 .zip、父目录不在
/// 或落在这个存档里面时报 `invalid_argument`，detail.field 为 dest。
///
/// `game_dir`（前端传 `gameDir`）是入队那一刻的游戏目录，当前目录已经不是它（切换目录后重试）就报
/// `game_dir_changed`，什么都不动。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn export_world(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    id: String,
    world: String,
    dest: String,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
    running: State<'_, RunningGame>,
    exports: State<'_, ExportedFiles>,
) -> Result<ExportResultDto, CommandError> {
    let env = WorldTaskEnv {
        facade: &facade,
        tasks: &tasks,
        locks: &locks,
        sessions: running.sessions(),
    };
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome =
        export_world_with(&env, &task_id, &game_dir, &id, &world, &dest, events.sink()).await;
    events.finish().await;
    // 完成通知上的「打开所在文件夹」要定位它
    if let Ok(done) = &outcome {
        exports.record(Path::new(&done.path));
    }
    outcome
}

pub(crate) async fn export_world_with(
    env: &WorldTaskEnv<'_>,
    task_id: &str,
    game_dir: &str,
    id: &str,
    world: &str,
    dest: &str,
    events: &EventSink,
) -> Result<ExportResultDto, CommandError> {
    check_instance_id(id)?;
    check_world(world)?;
    let dest = check_export_dest(dest)?;
    let (_guard, task, petalfall) = begin_world_task(env, task_id, game_dir, id, false).await?;
    let outcome = task
        .run(async {
            petalfall
                .export_world(id, world, &dest, Some(events))
                .await
                .map_err(instance_error)
        })
        .await?;
    Ok(ExportResultDto {
        path: outcome.path.display().to_string(),
        size_bytes: outcome.size_bytes,
    })
}

#[cfg(test)]
mod global_backup_tests {
    use super::*;
    use crate::commands::tasks::{assert_game_dir_changed, current_game_dir};
    use petalfall_core::{CoreEvent, PetalfallConfig};

    struct TestBin(PathBuf);

    impl Disposer for TestBin {
        fn dispose(&self, path: &Path) -> Result<(), InstanceError> {
            std::fs::rename(path, &self.0).map_err(|source| InstanceError::Io {
                path: path.to_owned(),
                source,
            })
        }
    }

    #[tokio::test]
    async fn global_commands_work_without_instances_and_respect_source_locks() {
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join(".minecraft");
        let config = PetalfallConfig {
            game_directory: Some(game.clone()),
            ..PetalfallConfig::default()
        };
        let facade = Facade::new(
            Petalfall::open(
                config,
                tmp.path().to_owned(),
                tmp.path().join("config.json"),
            )
            .unwrap(),
        );
        let locks = InstanceLocks::default();
        let root = game.join(".petalfall").join("backups");
        let empty = list_all_world_backups_with(&facade).await.unwrap();
        assert!(empty.worlds.is_empty());
        assert_eq!(empty.backups_dir, root.display().to_string());
        assert!(!root.exists());
        assert_eq!(world_backups_dir_with(&facade).await.unwrap(), root);
        assert!(root.is_dir());
        let dir = root.join("instances").join("gone").join("w");
        let file = "1-manual.zip";
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(file), b"archive").unwrap();
        let index = json!({"version": 1, "entries": [{"file": file, "kind": "manual", "created_at": 1, "size_bytes": 7}]});
        std::fs::write(dir.join("index.json"), index.to_string()).unwrap();
        let found = list_all_world_backups_with(&facade).await.unwrap();
        assert_eq!(found.worlds.len(), 1);
        let source = found.worlds[0].source.clone();
        assert_eq!(
            serde_json::to_value(&source).unwrap(),
            json!({"scope":"instance", "id":"gone"})
        );
        assert!(!found.worlds[0].source_exists);
        assert_eq!(found.worlds[0].total_bytes, 7);
        let dest = tmp.path().join("out.zip");
        let dest = dest.to_str().unwrap();
        let bin = tmp.path().join("recycled.zip");
        let moving = locks
            .in_dir(&game)
            .acquire("gone", InstanceActivity::Moving)
            .unwrap();
        let err = delete_source_world_backup_with(
            &facade,
            &locks,
            source.clone(),
            "w",
            file,
            TestBin(bin.clone()),
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::INSTANCE_BUSY);
        let tasks = TaskRegistry::default();
        let sessions = GameSessions::new(Some(1));
        let env = WorldTaskEnv {
            facade: &facade,
            tasks: &tasks,
            locks: &locks,
            sessions: &sessions,
        };
        let (events, mut received) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
        let game_dir = current_game_dir(&facade).await;
        let export = async |game_dir: &str, world: &str| {
            export_world_backup_archive_with(
                &env,
                "ex",
                game_dir,
                source.clone(),
                world,
                file,
                dest,
                &events,
            )
            .await
        };
        // 目录对不上先于占用报出来：不让新目录里同名实例的占用盖过它。
        let elsewhere = tmp.path().join("另一个目录").display().to_string();
        let err = export(&elsewhere, "w").await.unwrap_err();
        assert_game_dir_changed(&err, &elsewhere, &game);
        let err = export(&game_dir, "w").await.unwrap_err();
        assert_eq!(err.code, code::INSTANCE_BUSY);
        drop(moving);
        let err = export(&game_dir, "..").await.unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        // 排队时就点了取消：登记时已经是取消状态，什么都不写。
        tasks.cancel("ex");
        let err = export(&game_dir, "w").await.unwrap_err();
        assert!(err.is_cancelled(), "{err:?}");
        assert!(!Path::new(dest).exists());
        assert!(received.try_recv().is_err(), "没开工的导出不报进度");
        // 复制的是打好的包，来源实例的游戏开着也能导出。
        let playing = locks
            .in_dir(&game)
            .acquire("gone", InstanceActivity::Launching)
            .unwrap();
        let done = export(&game_dir, "w").await.unwrap();
        drop(playing);
        assert_eq!(done.size_bytes, 7);
        assert_eq!(done.path, dest);
        assert_eq!(std::fs::read(dest).unwrap(), b"archive");
        assert!(!tasks.is_running("ex"));
        let mut bytes = None;
        while let Ok(event) = received.try_recv() {
            if let CoreEvent::Download(p) = event {
                bytes = Some((p.bytes, p.total_bytes));
            }
        }
        assert_eq!(bytes, Some((7, Some(7))));
        delete_source_world_backup_with(&facade, &locks, source, "w", file, TestBin(bin.clone()))
            .await
            .unwrap();
        assert_eq!(std::fs::read(bin).unwrap(), b"archive");
        assert!(list_all_world_backups_with(&facade)
            .await
            .unwrap()
            .worlds
            .is_empty());
    }
}
