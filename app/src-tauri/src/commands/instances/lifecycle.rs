//! 实例删除、改名、跨游戏目录移动与中断恢复。

use super::*;

/// 删除前的预览。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DeletionPreviewDto {
    pub id: String,
    /// 会随实例一起删掉的存档（实例目录里的；共用目录的存档不受影响）。
    pub worlds: Vec<WorldDto>,
    pub size_bytes: u64,
    pub file_count: u64,
    /// 依赖它的实例；非空时删除会报 instance_has_dependents。
    pub dependents: Vec<String>,
    /// 实例此刻在做的事；非空时删除会报 instance_busy。
    pub activity: Option<InstanceActivity>,
    /// 正以它为基底的实例；含义同实例列表的 used_by。
    pub used_by: Option<String>,
    /// 这个实例的存档备份所在目录。备份放在游戏目录下，不随实例删除。
    pub backups_dir: String,
    /// 这个实例名下的备份份数（各存档合计）。
    pub backup_count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DeleteOutcomeDto {
    /// 目录原先是否存在；重复删除时为 false。
    pub existed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RenameOutcomeDto {
    /// 新的实例 id。
    pub id: String,
}

/// 移到其他游戏目录前的预检。字段含义同 [`MovePreview`]。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MovePreviewDto {
    pub id: String,
    /// 实例现在所在的游戏目录（当前目录）。
    pub source: String,
    pub target: String,
    /// 目标在游戏目录列表里的显示名；还没记录的文件夹按同一规则推出，移动成功后就以这个名字记进列表。
    pub target_name: String,
    /// 目标是否已是当前目录或已记录的额外目录。
    pub target_registered: bool,
    pub same_volume: bool,
    pub instance_bytes: u64,
    pub instance_files: u64,
    pub backup_bytes: u64,
    pub backup_count: u32,
    pub dependency_files: u64,
    pub dependency_bytes: u64,
    pub bases_to_copy: Vec<String>,
    pub reused_bases: Vec<String>,
    pub missing_in_source: u64,
    /// 要写进目标盘的字节，不含余量；含余量的要求见 insufficient_space 拦截项的 needed。
    pub required_bytes: u64,
    /// 目标盘剩余的字节。
    pub available_bytes: u64,
    pub isolated: bool,
    /// 形状同 instance_move_blocked 的 detail.blocker（`move_blocker_json`）；为空才能移。
    pub blockers: Vec<Value>,
}

/// 移动完成后没跟过去、要提示玩家的一项。原因是种类加参数，前端按当前语言写成句子。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MoveFollowUpDto {
    /// 游玩记录没挪过去，已记下待补。
    PlayRecords { reason: MoveFollowUpReason },
    /// 存档备份没挪过去，留在原游戏目录。
    WorldBackups { reason: MoveFollowUpReason },
    /// 目标游戏目录的依赖版本记录里没能去掉它，那边的实例库可能不列它，下次启动再去。
    BaseRecord { reason: MoveFollowUpReason },
    /// 原游戏目录里的旧文件没删干净，下次启动再清。
    Cleanup {
        path: String,
        reason: MoveFollowUpReason,
    },
    /// 实例已经移好，配置没存上：原目录的侧栏固定与当前选中还在，目标也还没记进游戏目录列表，下次启动补上。
    Config { reason: MoveFollowUpReason },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MoveOutcomeDto {
    pub id: String,
    pub source: String,
    pub target: String,
    /// 目标在游戏目录列表里的显示名。
    pub target_name: String,
    /// 目标是这次新记进游戏目录列表的；配置没存上时为 false（见 config 跟进项）。
    pub registered: bool,
    /// 为空即全部跟过去了。
    pub follow_ups: Vec<MoveFollowUpDto>,
}

/// 删除预览带上实例此刻在 `game_dir` 里的占用：它在做的事与正以它为基底的实例，删除确认据此提前说明为什么删不了。
pub(super) fn preview_dto(
    preview: DeletionPreview,
    locks: &InstanceLocks,
    game_dir: &Path,
) -> DeletionPreviewDto {
    let (activity, used_by) = locks.in_dir(game_dir).occupancy(&preview.id);
    DeletionPreviewDto {
        activity,
        used_by,
        id: preview.id,
        worlds: preview.worlds.into_iter().map(world_dto).collect(),
        size_bytes: preview.size_bytes,
        file_count: preview.file_count,
        dependents: preview.dependents,
        backups_dir: preview.backups_dir.display().to_string(),
        backup_count: preview.backup_count,
    }
}

pub(super) fn move_preview_dto(
    preview: MovePreview,
    target_name: String,
    target_registered: bool,
) -> MovePreviewDto {
    MovePreviewDto {
        id: preview.id,
        source: preview.source_game_dir.display().to_string(),
        target: preview.target_game_dir.display().to_string(),
        target_name,
        target_registered,
        same_volume: preview.same_volume,
        instance_bytes: preview.instance_bytes,
        instance_files: preview.instance_files,
        backup_bytes: preview.backup_bytes,
        backup_count: preview.backup_count,
        dependency_files: preview.dependency_files,
        dependency_bytes: preview.dependency_bytes,
        bases_to_copy: preview.bases_to_copy,
        reused_bases: preview.reused_bases,
        missing_in_source: preview.missing_in_source,
        required_bytes: preview.required_bytes,
        available_bytes: preview.available_bytes,
        isolated: preview.isolated,
        blockers: preview.blockers.iter().map(move_blocker_json).collect(),
    }
}

pub(super) fn move_follow_up_dto(follow_up: MoveFollowUp) -> MoveFollowUpDto {
    match follow_up {
        MoveFollowUp::PlayRecords(reason) => MoveFollowUpDto::PlayRecords { reason },
        MoveFollowUp::WorldBackups(reason) => MoveFollowUpDto::WorldBackups { reason },
        MoveFollowUp::BaseRecord(reason) => MoveFollowUpDto::BaseRecord { reason },
        MoveFollowUp::Cleanup { path, reason } => MoveFollowUpDto::Cleanup {
            path: path.display().to_string(),
            reason,
        },
    }
}

// ---------------------------------------------------------------- 删除与改名

/// 删除前的预览：会一起删掉的存档、占用空间、依赖它的实例、它此刻在做的事，以及留下来的存档备份在哪、
/// 有几份。
#[tauri::command]
pub async fn preview_instance_deletion(
    id: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<DeletionPreviewDto, CommandError> {
    let petalfall = facade.snapshot().await;
    let preview = petalfall
        .deletion_preview(&id)
        .await
        .map_err(instance_error)?;
    Ok(preview_dto(preview, &locks, petalfall.game_dir()))
}

/// 把实例移入回收站，并从侧栏固定、当前选中与游玩记录里去掉它。实例在忙报 `instance_busy`，被依赖报
/// `instance_has_dependents`；目录已不在时只清引用与记录、返回 `existed: false`。目录与引用都已清掉、
/// 只有游玩记录没清成时报 `play_records_failed`。
#[tauri::command]
pub async fn delete_instance(
    app: AppHandle,
    id: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<DeleteOutcomeDto, CommandError> {
    let outcome = delete_instance_with(&facade, &locks, &id, RecycleBin).await;
    crate::textures::refresh_on_success(&app, &outcome).await;
    outcome
}

pub(crate) async fn delete_instance_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    disposer: impl Disposer + 'static,
) -> Result<DeleteOutcomeDto, CommandError> {
    let snapshot = facade.snapshot().await;
    let _guard = locks
        .in_dir(snapshot.game_dir())
        .acquire(id, InstanceActivity::Deleting)?;
    let existed = snapshot
        .delete_instance_files(id, disposer)
        .await
        .map_err(instance_error)?;
    // 目录已不在（重复删除、在启动器外删掉）时也清：残留的记录会被之后新建的同名实例继承。
    let records = snapshot.forget_play_records(id).await;
    // 按快照的目录清：删除途中切换了当前目录的话，当前配置里同名的固定与选中是新目录里另一个实例的。
    let refs = facade
        .update_if_changed(|petalfall| petalfall.forget_moved_instance(id, snapshot.game_dir()))
        .await;
    follow_up(refs, records, |err| {
        play_records_failed(err, "实例已删除", json!({ "id": id }))
    })?;
    Ok(DeleteOutcomeDto { existed })
}

/// 目录操作完成后的两步收尾：配置里的侧栏固定与当前选中、游玩记录。两步互不拦着，一步失败另一步照做：
/// 记录没跟上就不改引用的话，侧栏固定与当前选中会一直指着已经不在的实例，重试也只会报实例不存在。
/// 两步都失败时报引用的错误（界面上看得见的是它），记录的错误留在日志里，门面已记下待补。
/// 改名还有第三路（存档备份），见 [`follow_up_backups`]。
pub(super) fn follow_up(
    refs: Result<bool, CoreError>,
    records: petalfall_core::Result<()>,
    records_failed: impl FnOnce(CoreError) -> CommandError,
) -> Result<(), CommandError> {
    match (refs, records) {
        (Ok(_), Ok(())) => Ok(()),
        (Ok(_), Err(err)) => Err(records_failed(err)),
        (Err(refs), Ok(())) => Err(refs.into()),
        (Err(refs), Err(records)) => {
            tracing::error!(error = %records, "游玩记录也没能跟着改，已记下待补");
            Err(refs.into())
        }
    }
}

/// 改名、删除本身已经做完、只差游玩记录：单独成码，前端照成功处理（刷新列表、迁移界面状态）再提示。
pub(super) fn play_records_failed(err: CoreError, done: &str, extra: Value) -> CommandError {
    let mut mapped = CommandError::from(err);
    mapped.code = code::PLAY_RECORDS_FAILED;
    mapped.message = format!("{done}，但游玩记录未能同步更新：{}", mapped.message);
    merge_detail(&mut mapped, extra);
    mapped
}

/// 改名收尾的第三路：存档备份目录跟着挪。与前两路互不拦着；只差它没挪成时报 `world_backups_not_moved`，
/// 前两路也有失败时报前两路的错误（侧栏、列表与统计是界面上马上看得见的），备份的错误只进日志。
pub(super) fn follow_up_backups(
    earlier: Result<(), CommandError>,
    backups: petalfall_core::Result<()>,
    not_moved: impl FnOnce(CoreError) -> CommandError,
) -> Result<(), CommandError> {
    match (earlier, backups) {
        (Ok(()), Ok(())) => Ok(()),
        (Ok(()), Err(err)) => Err(not_moved(err)),
        (Err(earlier), Ok(())) => Err(earlier),
        (Err(earlier), Err(backups)) => {
            tracing::error!(error = %backups, "存档备份也没能跟着改名");
            Err(earlier)
        }
    }
}

/// 改名已经做完、只差存档备份：单独成码，前端照成功处理（`renamed_to` 读 detail）再提示备份还留在旧名下。
/// detail.path 是留在旧名下的备份目录，覆盖下层错误自带的 path：用户要去的是那里。
pub(super) fn world_backups_not_moved(
    err: CoreError,
    id: &str,
    new_name: &str,
    left_behind: &Path,
) -> CommandError {
    let mut mapped = CommandError::from(err);
    mapped.code = code::WORLD_BACKUPS_NOT_MOVED;
    mapped.message = format!(
        "实例已重命名为「{new_name}」，但存档备份未能随之移动：{}",
        mapped.message
    );
    merge_detail(
        &mut mapped,
        json!({
            "id": id,
            "renamed_to": new_name,
            "path": left_behind.display().to_string(),
        }),
    );
    mapped
}

/// 实例改名：目录、版本 JSON（文件名与 id）、jar、natives、游玩记录、存档备份、侧栏固定与当前选中一起改。
/// 新名字按命名规则校验（报 `invalid_argument`，detail.rule 为规则码）；实例在忙报 `instance_busy`。
/// 目录与引用都已改好、只有游玩记录没跟上时报 `play_records_failed`，只有存档备份没跟上时报
/// `world_backups_not_moved`，两者的 detail.renamed_to 都是新名字。
#[tauri::command]
pub async fn rename_instance(
    app: AppHandle,
    id: String,
    new_name: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<RenameOutcomeDto, CommandError> {
    let outcome = rename_instance_with(&facade, &locks, &id, &new_name).await;
    crate::textures::refresh_on_success(&app, &outcome).await;
    outcome
}

pub(crate) async fn rename_instance_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    new_name: &str,
) -> Result<RenameOutcomeDto, CommandError> {
    let snapshot = facade.snapshot().await;
    let locks = locks.in_dir(snapshot.game_dir());
    let _old = locks.acquire(id, InstanceActivity::Renaming)?;
    // 新名字也要占住：改名进行中，别的命令不能抢先用这个名字新建实例。只改大小写时是同一个键。
    let _new = if lock_key(id) == lock_key(new_name) {
        None
    } else {
        Some(locks.acquire(new_name, InstanceActivity::Renaming)?)
    };
    // 备份没挪成时要告诉用户它留在哪：改名之前按旧名算好，此时还没有动任何东西。
    let old_backups = snapshot.instance_backups_dir(id).map_err(instance_error)?;
    snapshot
        .rename_instance_files(id, new_name)
        .await
        .map_err(instance_error)?;
    // 游玩记录以实例 id 为键，不跟着挪的话改名后的实例在列表与统计里就成了从没玩过。
    let records = snapshot.rename_play_records(id, new_name).await;
    // 备份按实例 id 分目录放，不跟着挪的话改名后的实例就看不到改名前的备份。
    let backups = snapshot.rename_world_backups(id, new_name).await;
    // 按快照的目录改，理由同删除。
    let refs = facade
        .update_if_changed(|petalfall| {
            petalfall.rename_moved_instance_refs(id, new_name, snapshot.game_dir())
        })
        .await;
    let earlier = follow_up(refs, records, |err| {
        play_records_failed(
            err,
            &format!("实例已重命名为「{new_name}」"),
            json!({ "id": id, "renamed_to": new_name }),
        )
    });
    follow_up_backups(earlier, backups, |err| {
        world_backups_not_moved(err, id, new_name, &old_backups)
    })?;
    Ok(RenameOutcomeDto {
        id: new_name.to_owned(),
    })
}

// ---------------------------------------------------------------- 移到其他游戏目录

/// 把实例从当前游戏目录移到 `target` 前的预检，不写盘、不占实例：要搬多少、目标盘够不够、有没有拦着的问题。
/// `target` 可以是还没记录、甚至还不存在的文件夹；不是绝对路径或含 `!` 时报 `invalid_game_directory`。
#[tauri::command]
pub async fn preview_instance_move(
    id: String,
    target: String,
    facade: State<'_, Facade>,
) -> Result<MovePreviewDto, CommandError> {
    preview_instance_move_with(&facade, &id, &target).await
}

pub(crate) async fn preview_instance_move_with(
    facade: &Facade,
    id: &str,
    target: &str,
) -> Result<MovePreviewDto, CommandError> {
    let target = validate_game_dir(target)?;
    let snapshot = facade.snapshot().await;
    let preview = snapshot
        .preview_instance_move(id, &target)
        .await
        .map_err(instance_error)?;
    Ok(move_preview_dto(
        preview,
        snapshot.game_directory_name(&target),
        snapshot.is_known_game_directory(&target),
    ))
}

/// 把实例从 `source` 移到 `target`：实例目录、存档备份与游玩记录跟过去，目标缺的库、资源与基底版本从原目录
/// 补过去；原目录里的侧栏固定与当前选中去掉，目标还没记录时记进游戏目录列表。长任务：进度经 core-event 推送并带
/// `task_id`，提交开始之前可经 `cancel_task(taskId)` 取消，之后不再理会取消、照常成功返回。
///
/// `source` 是发起时实例所在的游戏目录（入队那一刻的当前目录）。同名实例在别的游戏目录里是另一个实例：执行时
/// 当前目录已经不是它（切换目录后重试）就报 `instance_move_blocked`，detail.blocker 为 `source_changed`，什么都不动。
///
/// 实例在忙报 `instance_busy`；执行前重新预检有拦着的问题报 `instance_move_blocked`（detail.blocker 同预检
/// 的一项）；跨盘复制读回比对不上报 `instance_move_verify_failed`，已回滚、原件没动。文件已经移好、只是配置没能
/// 落盘时照常成功返回，follow_ups 带一项 config：这时原目录的固定与选中还在、目标也没记进列表（registered 为
/// false），下次启动收尾时补上。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn move_instance(
    app: AppHandle,
    task_id: String,
    id: String,
    source: String,
    target: String,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
) -> Result<MoveOutcomeDto, CommandError> {
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = move_instance_with(
        &facade,
        &tasks,
        &locks,
        &task_id,
        MoveArgs {
            id: &id,
            source: &source,
            target: &target,
        },
        events.sink(),
    )
    .await;
    events.finish().await;
    crate::textures::refresh_on_success(&app, &outcome).await;
    outcome
}

/// `move_instance` 的参数，两个目录还没校验。
pub(crate) struct MoveArgs<'a> {
    pub id: &'a str,
    pub source: &'a str,
    pub target: &'a str,
}

pub(crate) async fn move_instance_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    args: MoveArgs<'_>,
    events: &EventSink,
) -> Result<MoveOutcomeDto, CommandError> {
    let source = validate_game_dir(args.source)?;
    let target = validate_game_dir(args.target)?;
    let id = args.id;
    let snapshot = facade.snapshot().await;
    // 基底的版本 JSON 与客户端 jar 要补到目标里：移动期间基底不能被删、改名、补全、移走或启动（启动会补写客户端 jar）。
    // 只读这两样，基底的游戏已经在跑时照样能移（见 `Hold::admits`）。
    let _guard = locks
        .in_dir(snapshot.game_dir())
        .acquire_with_chain(id, InstanceActivity::Moving, async {
            snapshot.inheritance_chain(id).await.map_err(instance_error)
        })
        .await?;
    // 目标目录里的同名实例也占住：提交之后到收尾做完之前，实例已经在目标里，切到目标目录的玩家不能改名、删除它，
    // 也不能抢先用这个名字新建实例。目标就是当前目录时不另占，留给预检报 same_directory。
    let _arrival = if same_path(&target, snapshot.game_dir()) {
        None
    } else {
        Some(
            locks
                .in_dir(&target)
                .acquire(id, InstanceActivity::Moving)?,
        )
    };
    let task = tasks.register(task_id)?;
    let petalfall = snapshot.with_cancel(task.token().clone());
    // 不走 TaskHandle::run：门面在提交开始前自己看令牌，提交一旦开始就要做完；宽限期满丢弃 future 只是不再等它，
    // 后台线程照样把目录挪过去，用户却收到「已取消」，实例也放开了，配置里的引用更没人去改。
    let outcome = petalfall
        .move_instance_files(
            &MoveRequest {
                id: id.to_owned(),
                source_game_dir: source,
                target_game_dir: target,
            },
            Some(events.clone()),
        )
        .await
        .map_err(instance_error)?;
    let (refs, saved) = settle_move_refs(facade, &outcome).await;
    let mut follow_ups: Vec<MoveFollowUpDto> = outcome
        .follow_ups
        .into_iter()
        .map(move_follow_up_dto)
        .collect();
    // 文件已经在目标里、原件已删，报错只会让玩家以为没移成；配置等启动收尾补，这里如实告诉他差了哪一步。
    let registered = match saved {
        Ok(()) => refs.registered,
        Err(err) => {
            let reason = MoveFollowUpReason::from(&err);
            tracing::warn!(id = outcome.id, %reason, "实例已移好，配置没存上，下次启动补");
            follow_ups.push(MoveFollowUpDto::Config { reason });
            false
        }
    };
    Ok(MoveOutcomeDto {
        id: outcome.id,
        source: outcome.source_game_dir.display().to_string(),
        target: outcome.target_game_dir.display().to_string(),
        target_name: refs.target_name,
        registered,
        follow_ups,
    })
}

/// 一次提交了的移动改在配置上的结果。
pub(super) struct MovedRefs {
    changed: bool,
    /// 目标不在游戏目录列表里、这次要记进去。
    registered: bool,
    target_name: String,
}

/// 移动提交后改配置：`forget_source_refs` 为真才去掉原目录里对实例的引用，为假时原目录里此后又有了同名的新实例，
/// 那些固定与选中是新实例的；目标还不在游戏目录列表里就以推出的名字记进去，否则移过去的实例在哪个列表里都找不到。
/// 在门面的可变副本上现场判断，不用开工时的快照：移动期间玩家可能切换了当前目录，甚至切到了目标。
pub(super) fn apply_move_refs(petalfall: &mut Petalfall, outcome: &MoveOutcome) -> MovedRefs {
    let forgot = outcome.forget_source_refs
        && petalfall.forget_moved_instance(&outcome.id, &outcome.source_game_dir);
    let target = &outcome.target_game_dir;
    let registered = !petalfall.is_known_game_directory(target);
    let target_name = petalfall.game_directory_name(target);
    if registered {
        petalfall.add_game_directory(target_name.clone(), target);
    }
    MovedRefs {
        changed: forgot || registered,
        registered,
        target_name,
    }
}

/// 把提交了的移动落到配置上，存好了（或本来就不用改）才确认。存不上时不确认：移动日志留着，下次启动收尾再交出
/// Completed，照这里再做一遍。返回改动与存盘的结果；存盘失败时门面没换进改动，`registered` 不作数。
pub(super) async fn settle_move_refs(
    facade: &Facade,
    outcome: &MoveOutcome,
) -> (MovedRefs, Result<(), CoreError>) {
    let mut applied = None;
    let saved = facade
        .update_if_changed(|petalfall| {
            let refs = apply_move_refs(petalfall, outcome);
            let changed = refs.changed;
            applied = Some(refs);
            changed
        })
        .await;
    let applied = applied.expect("update_if_changed 总会调用改动闭包");
    if saved.is_ok() {
        confirm_move(facade, outcome).await;
    }
    (applied, saved.map(drop))
}

/// 确认失败只记日志：配置已经存好，日志留着的话下次启动收尾再交出一次 Completed，按同样的口径再改一遍不会多改。
pub(super) async fn confirm_move(facade: &Facade, outcome: &MoveOutcome) {
    let confirmed = facade
        .snapshot()
        .await
        .confirm_instance_move(&outcome.token)
        .await;
    if let Err(err) = confirmed {
        tracing::warn!(
            id = outcome.id,
            token = outcome.token,
            error = %petalfall_base::error_with_causes(&err),
            "移动的配置已存好，日志没删掉，下次启动再确认"
        );
    }
}

/// 启动时在后台收尾上次中断的移动。
pub fn recover_moves_in_background(app: &AppHandle) {
    use tauri::Manager;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        recover_moves(&app.state::<Facade>()).await;
    });
}

/// 结论与失败都只进日志：这时还没有界面能提示，而移动日志留着，下次启动会再收一次；为它拦住启动的话，
/// 启动器就打不开了。
pub(crate) async fn recover_moves(facade: &Facade) {
    let recoveries = match facade.snapshot().await.recover_instance_moves().await {
        Ok(recoveries) => recoveries,
        Err(err) => {
            tracing::error!(error = %err, "收尾中断的实例移动失败，下次启动再试");
            return;
        }
    };
    for recovery in recoveries {
        settle_move_recovery(facade, recovery).await;
    }
}

/// 只有 Completed 改配置并确认，照正常移动的口径：命令当时没能把配置存好并确认（中途退出了，或配置存不上）。
pub(super) async fn settle_move_recovery(facade: &Facade, recovery: MoveRecovery) {
    match recovery {
        MoveRecovery::RolledBack {
            id,
            source_game_dir,
            target_game_dir,
        } => tracing::info!(
            id,
            source = %source_game_dir.display(),
            target = %target_game_dir.display(),
            "中断的实例移动已回滚，实例留在原游戏目录"
        ),
        MoveRecovery::Completed(outcome) => {
            let (refs, saved) = settle_move_refs(facade, &outcome).await;
            match saved {
                Ok(()) => tracing::info!(
                    id = outcome.id,
                    source = %outcome.source_game_dir.display(),
                    target = %outcome.target_game_dir.display(),
                    forget_source_refs = outcome.forget_source_refs,
                    registered = refs.registered,
                    follow_ups = ?outcome.follow_ups,
                    "中断的实例移动已补完"
                ),
                Err(err) => tracing::error!(
                    id = outcome.id,
                    source = %outcome.source_game_dir.display(),
                    target = %outcome.target_game_dir.display(),
                    error = %petalfall_base::error_with_causes(&err),
                    "中断的实例移动已补完，但配置没能保存，下次启动再补"
                ),
            }
        }
        // 配置在确认的那一次已经存好；再改的话，原目录里此后新建的同名实例会被摘掉固定与选中。
        MoveRecovery::Settled {
            id,
            source_game_dir,
            target_game_dir,
        } => tracing::info!(
            id,
            source = %source_game_dir.display(),
            target = %target_game_dir.display(),
            "中断的实例移动早已迁完，这次清掉了残留"
        ),
        MoveRecovery::Deferred { id, reason } => {
            tracing::warn!(id, reason, "中断的实例移动这次收不了尾，下次启动再试")
        }
    }
}
