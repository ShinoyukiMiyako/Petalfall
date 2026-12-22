//! 版本继承链、游戏文件校验与下载、旧版资源展开及文件错误归类。

use super::*;

/// 继承链只读目标及其祖先，不扫整个 `versions/`。
pub(super) struct VersionChain {
    pub(super) target: DiscoveredVersion,
    /// 合并后的版本 JSON，有问题的库已经换掉。
    pub(super) merged: VersionJson,
    /// 换掉了哪些库。
    pub(super) replaced: Vec<&'static LibraryReplacement>,
    /// 继承链根（持有客户端 jar 与 natives 的版本）。
    pub(super) base_id: String,
}

/// 读继承链上的一个版本 JSON，内容非法归为 version_broken。
pub(super) async fn read_chain_member(
    versions_dir: &Path,
    id: &str,
) -> Result<Option<VersionJson>, LaunchFailed> {
    read_version_json(versions_dir, id)
        .await
        .map_err(|err| match err {
            CoreError::Version(err) => version_broken(format!("版本 {id} 的 JSON 损坏：{err}"))
                .caused_by(err)
                .into(),
            other => other.into(),
        })
}

/// 启动前查出加载器自带的库或安装器生成的目录缺失：玩家能针对性处理（重新安装加载器），收敛成失败码；完整
/// 路径放进参数，与任务失败时的错误详情同一个键。
pub(super) fn loader_library_missing(err: petalfall_install::Error) -> LaunchFailed {
    let (petalfall_install::Error::LoaderLibraryMissing { path }
    | petalfall_install::Error::LoaderOutputDirMissing { path }) = &err
    else {
        return LaunchFailed::Core(err.into());
    };
    let path = path.display().to_string();
    LaunchFailure::new(FailureCode::LoaderLibraryMissing, err.to_string())
        .param("path", path)
        .caused_by(err)
        .into()
}

/// 启动日志里说明换了哪些库。本地库跟着主件一起换，同一个库只写一次。
pub(super) fn replaced_libraries_text(replaced: &[&LibraryReplacement]) -> String {
    let main = |coordinate: &'static str| {
        coordinate
            .split_once(":natives-")
            .map_or(coordinate, |(main, _)| main)
    };
    let mut swaps: Vec<String> = Vec::new();
    for rule in replaced {
        let swap = format!("{} 换成 {}", main(rule.from), main(rule.to));
        if !swaps.contains(&swap) {
            swaps.push(swap);
        }
    }
    format!("使用 Mojang 修正过的游戏库：{}", swaps.join("；"))
}

pub(super) fn version_broken(reason: impl Into<String>) -> LaunchFailure {
    let reason = reason.into();
    LaunchFailure::new(FailureCode::VersionBroken, reason.clone()).param("reason", reason)
}

/// 读要启动的那个版本自己的 JSON：不在报 [`CoreError::VersionNotInstalled`]，内容非法报 version_broken。
pub(super) async fn read_launch_target(
    versions_dir: &Path,
    version_id: &str,
) -> Result<VersionJson, LaunchFailed> {
    Ok(read_chain_member(versions_dir, version_id)
        .await?
        .ok_or_else(|| CoreError::VersionNotInstalled {
            id: version_id.to_owned(),
        })?)
}

pub(super) async fn read_version_chain(
    game_dir: &Path,
    version_id: &str,
) -> Result<VersionChain, LaunchFailed> {
    let versions_dir = game_dir.join(VERSIONS_DIR);
    let json = read_launch_target(&versions_dir, version_id).await?;

    let mut provider: HashMap<String, VersionJson> = HashMap::new();
    let mut base_id = version_id.to_owned();
    let mut seen = HashSet::from([version_id.to_owned()]);
    let mut next = json.inherits_from.clone();
    while let Some(parent) = next.take() {
        // 环与缺失的前置由 resolve 报出具体原因，这里遇到就停。
        if !seen.insert(parent.clone()) {
            break;
        }
        let Some(parent_json) = read_chain_member(&versions_dir, &parent).await? else {
            break;
        };
        next = parent_json.inherits_from.clone();
        base_id = parent.clone();
        provider.insert(parent, parent_json);
    }
    let mut merged =
        resolve(&json, &provider).map_err(|err| version_broken(err.to_string()).caused_by(err))?;
    let replaced = replace_libraries(&mut merged);
    Ok(VersionChain {
        target: discovered(&versions_dir, version_id, json),
        merged,
        replaced,
        base_id,
    })
}

/// 一次启动里要下载的东西。
#[derive(Default)]
pub(super) struct DownloadPlan {
    pub(super) files: Vec<DownloadTask>,
    /// 资源索引本地缺失：下完索引才知道还缺哪些资源对象。
    pub(super) asset_index_missing: bool,
    /// 这个版本的资源文件总数，没下完的算不算少量按它定；索引还不在本地时为 0。
    pub(super) asset_total: usize,
}

/// 旧版资源布局（virtual / resources）要求把对象按逻辑名展开到另一个目录。
pub(super) struct LegacyAssets {
    pub(super) target_dir: PathBuf,
    pub(super) index: AssetObjectsIndex,
}

/// 缺的资源文件少到可以先放过时，它们在每个源上只试一次。[`ASSET_PATIENCE`] 比一个挂着不回应的源把重试用完的
/// 时间短，照常重试的话轮不到后面能用的源，这几个文件每次启动都补不上。缺得多时照常重试：那时放不过，失败了要
/// 拦下启动。
pub(super) fn one_try_per_source_for_leftovers(
    mut files: Vec<DownloadTask>,
    layout: &GameLayout,
    asset_total: usize,
) -> Vec<DownloadTask> {
    let objects_dir = layout.asset_objects_dir();
    let mut assets: Vec<&mut DownloadTask> = files
        .iter_mut()
        .filter(|task| task.dest.starts_with(&objects_dir))
        .collect();
    let leftovers: Vec<&DownloadTask> = assets.iter().map(|task| &**task).collect();
    if petalfall_install::missing_assets::may_leave(&leftovers, layout, asset_total) {
        for task in &mut assets {
            task.one_try_per_source = true;
        }
    }
    files
}

/// 判断还没下完的文件能不能先放过，见 [`petalfall_download::DownloadPool::with_stall_cutoff`]。
pub(super) type MayLeave = Box<dyn Fn(&[&DownloadTask]) -> bool + Send + Sync>;

impl Petalfall {
    /// 客户端 jar 与资源（索引在本地时连资源对象一起）的下载任务，尚未过滤已就绪的文件。索引在本地且
    /// 是旧版布局时一并返回，下载完再检查展开目录。
    pub(super) async fn plan_game_files(
        &self,
        merged: &VersionJson,
        base_id: &str,
        layout: &GameLayout,
        working_dir: &Path,
        plan: &mut DownloadPlan,
    ) -> Result<Option<LegacyAssets>, LaunchFailed> {
        let jar = layout.version_jar(base_id);
        match merged.downloads.as_ref().and_then(|d| d.client.as_ref()) {
            Some(client) => plan.files.push(
                DownloadTask::new(client.url.clone(), jar)
                    .with_sha1(client.sha1.clone())
                    .with_size(client.size),
            ),
            None => {
                if !path_exists(&jar).await? {
                    return Err(LaunchFailure::new(
                        FailureCode::FilesFailed,
                        format!(
                            "客户端 jar {} 缺失，且版本 JSON 未提供下载地址",
                            jar.display()
                        ),
                    )
                    .param("count", 1)
                    .param(
                        "reason",
                        LaunchCause::new(
                            "客户端 jar 缺失且未提供下载地址",
                            LaunchCauseKind::ClientJarMissing,
                        ),
                    )
                    .into());
                }
            }
        }
        if merged.asset_index.is_none() {
            return Ok(None);
        }
        let index_task = petalfall_install::plan::asset_index_task(merged, layout)?;
        if path_exists(&index_task.dest).await? {
            plan.files.push(index_task);
            let (objects, legacy) = self.asset_object_tasks(merged, layout, working_dir).await?;
            plan.asset_total = distinct_files(&objects);
            plan.files.extend(objects);
            Ok(legacy)
        } else {
            plan.asset_index_missing = true;
            plan.files.push(index_task);
            Ok(None)
        }
    }

    /// 读本地资源索引，展开成资源对象任务；旧版布局连同索引一起返回。
    pub(super) async fn asset_object_tasks(
        &self,
        merged: &VersionJson,
        layout: &GameLayout,
        working_dir: &Path,
    ) -> Result<(Vec<DownloadTask>, Option<LegacyAssets>), LaunchFailed> {
        let asset_index = merged
            .asset_index
            .as_ref()
            .expect("调用方已确认 assetIndex 存在");
        let index = read_asset_index(layout, &asset_index.id).await?;
        let tasks = petalfall_install::plan::asset_object_tasks(&index, layout)?;
        let target_dir = match index.layout() {
            AssetLayout::Standard => return Ok((tasks, None)),
            AssetLayout::Virtual => layout.asset_virtual_dir(&asset_index.id)?,
            // 这些版本只认工作目录下的 resources。隔离实例的工作目录是实例自己，共享根目录那份它读不到。
            AssetLayout::MapToResources => working_dir.join("resources"),
        };
        Ok((tasks, Some(LegacyAssets { target_dir, index })))
    }

    /// 缺的资源对象、资源文件总数与旧版布局的索引。
    pub(super) async fn missing_asset_objects(
        &self,
        merged: &VersionJson,
        layout: &GameLayout,
        working_dir: &Path,
    ) -> Result<(Vec<DownloadTask>, usize, Option<LegacyAssets>), LaunchFailed> {
        let (objects, legacy) = self.asset_object_tasks(merged, layout, working_dir).await?;
        let total = distinct_files(&objects);
        Ok((missing_files(objects).await?, total, legacy))
    }

    /// 先放过的资源文件让这一局变成什么样（见 [`crate::asset_effect`]）。
    ///
    /// 推不出来不挡启动：这只决定提醒怎么写，仍有「有几个资源文件未下载完」那一条。
    pub(super) async fn asset_effects(
        &self,
        merged: &VersionJson,
        layout: &GameLayout,
        working_dir: &Path,
        missing: &MissingAssets,
    ) -> Vec<AssetEffect> {
        let asset_index = merged
            .asset_index
            .as_ref()
            .expect("有资源文件没下完的版本一定有 assetIndex");
        let system = self
            .system_language()
            .filter(|_| self.config().follow_system_game_language);
        let effects = async {
            let index = read_asset_index(layout, &asset_index.id).await?;
            let language =
                crate::game_lang::upcoming_language(system.as_deref(), &index, working_dir).await?;
            Ok::<_, CoreError>(effects_of_missing(
                missing,
                layout,
                &index,
                language.as_deref(),
            ))
        };
        match effects.await {
            Ok(effects) => effects,
            Err(err) => {
                tracing::warn!(dir = %working_dir.display(), error = %error_with_causes(&err), "无法判断缺少的资源文件影响哪些内容");
                Vec::new()
            }
        }
    }

    /// 旧版布局的展开目录不全时按逻辑名补齐。对象此时都在本地：缺的刚在下载阶段下完，没下完的（`missing_assets`）
    /// 不展开。隔离实例第一次启动、玩家删过资源目录时走到这里。
    pub(super) async fn ensure_legacy_assets(
        &self,
        layout: &GameLayout,
        legacy: LegacyAssets,
        missing_assets: &MissingAssets,
        reporter: &mut Reporter<'_>,
    ) -> Result<(), LaunchFailed> {
        let LegacyAssets { target_dir, index } = legacy;
        // 借用「缺失或大小不符」的检查：这些任务只用来比对展开目录，不会交给下载池。
        let expanded: Vec<DownloadTask> = index
            .objects
            .iter()
            .filter(|(_, object)| !missing_assets.contains(&layout.asset_object_path(&object.hash)))
            .map(|(logical, object)| {
                let dest =
                    petalfall_install::layout::materialized_asset_path(&target_dir, logical)?;
                Ok(DownloadTask::new(String::new(), dest).with_size(object.size))
            })
            .collect::<Result<_, petalfall_install::Error>>()?;
        let missing = missing_files(expanded).await?.len();
        if missing == 0 {
            return Ok(());
        }
        reporter
            .info(format!("旧版资源目录缺少 {missing} 个文件，从资源库补齐"))
            .await;
        petalfall_install::complete::materialize_objects(
            layout,
            &index,
            &target_dir,
            missing_assets,
            self.cancel_token(),
        )
        .await
        .map_err(|err| -> LaunchFailed {
            if err.is_cancelled() {
                return CoreError::from(err).into();
            }
            LaunchFailure::new(FailureCode::FilesFailed, format!("补全旧版资源失败：{err}"))
                .param("count", missing)
                .param("reason", LaunchCause::install(&err))
                .caused_by(err)
                .into()
        })?;
        Ok(())
    }

    /// 下载一批游戏文件，返回没下完、先放过的资源文件（判据见 [`MissingAssets::tolerate`]，`asset_total` 是这个
    /// 版本的资源文件总数）；别的文件失败、资源文件缺得太多照旧让启动失败。没下完的只剩放得过的资源文件、又一直没有
    /// 进展时不等它们重试完，见 [`ASSET_PATIENCE`]。
    pub(super) async fn download_game_files(
        &self,
        files: Vec<DownloadTask>,
        layout: &GameLayout,
        asset_total: usize,
        reporter: &mut Reporter<'_>,
    ) -> Result<MissingAssets, LaunchFailed> {
        let count = files.len();
        let root = self.game_dir();
        let files = one_try_per_source_for_leftovers(files, layout, asset_total);
        let may_leave: MayLeave = {
            let layout = layout.clone();
            Box::new(move |unfinished| {
                petalfall_install::missing_assets::may_leave(unfinished, &layout, asset_total)
            })
        };
        let report = self
            .fetch_files(files, root, Some(may_leave), reporter)
            .await?;
        MissingAssets::tolerate(&report, layout, asset_total)
            .ok_or_else(|| classify_download(&report, count, root, reporter.other_games).into())
    }

    /// 下载一批落在游戏目录里的文件，有一个没下完就让启动失败。
    pub(super) async fn download_files(
        &self,
        files: Vec<DownloadTask>,
        reporter: &mut Reporter<'_>,
    ) -> Result<(), LaunchFailed> {
        self.download_files_into(files, self.game_dir(), reporter)
            .await
    }

    /// 下载一批落在 `root` 下的文件，有一个没下完就让启动失败。
    pub(super) async fn download_files_into(
        &self,
        files: Vec<DownloadTask>,
        root: &Path,
        reporter: &mut Reporter<'_>,
    ) -> Result<(), LaunchFailed> {
        let count = files.len();
        let report = self.fetch_files(files, root, None, reporter).await?;
        if report.is_success() {
            return Ok(());
        }
        Err(classify_download(&report, count, root, reporter.other_games).into())
    }

    /// 下载一批落在 `root` 下的文件，进度转成阶段 4 的事件；下载前先看 `root` 所在的盘够不够。失败的文件照样交回，
    /// 由调用方决定怎么处置。给了 `may_leave` 时，剩下的文件都可以先放过、又一直没有进展就不再等。
    pub(super) async fn fetch_files(
        &self,
        files: Vec<DownloadTask>,
        root: &Path,
        may_leave: Option<MayLeave>,
        reporter: &mut Reporter<'_>,
    ) -> Result<BatchReport, LaunchFailed> {
        if files.is_empty() {
            return Ok(BatchReport {
                total: 0,
                succeeded: 0,
                failures: Vec::new(),
            });
        }
        if let Some(needed) = files.iter().map(|task| task.size).sum::<Option<u64>>() {
            let available =
                fs2::available_space(root).map_err(|source| petalfall_base::Error::Io {
                    path: root.to_path_buf(),
                    source,
                })?;
            if available < needed {
                return Err(disk_full(root, needed - available).into());
            }
        }
        self.run_download(files, may_leave, reporter).await
    }

    pub(super) async fn run_download(
        &self,
        files: Vec<DownloadTask>,
        may_leave: Option<MayLeave>,
        reporter: &mut Reporter<'_>,
    ) -> Result<BatchReport, LaunchFailed> {
        self.prepare_sources().await?;
        let (tx, mut rx) = mpsc::unbounded_channel::<CoreEvent>();
        let mut pool = self.download_pool_reporting(Some(&tx));
        if let Some(may_leave) = may_leave {
            pool = pool.with_stall_cutoff(self.asset_patience, may_leave);
        }
        drop(tx);
        // 进度直接转进启动事件通道；等转发任务收完最后一份快照再往下走，阶段事件才不会插到进度前面。
        let events = reporter.events.clone();
        let forward = tokio::spawn(async move {
            while let Some(event) = rx.recv().await {
                if let CoreEvent::Download(progress) = event {
                    let _ = events.send(LaunchEvent::Download(progress));
                }
            }
        });
        let result = pool.download_all(files, None).await;
        drop(pool);
        forward.await?;
        Ok(result?)
    }
}

/// 读本地的资源索引。
pub(crate) async fn read_asset_index(
    layout: &GameLayout,
    id: &str,
) -> Result<AssetObjectsIndex, CoreError> {
    let path = layout.asset_index_json(id)?;
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|source| petalfall_base::Error::Io {
            path: path.clone(),
            source,
        })?;
    AssetObjectsIndex::from_json_str(&String::from_utf8_lossy(&bytes))
        .map_err(|err| petalfall_install::Error::from(err).into())
}

pub(super) async fn path_exists(path: &Path) -> Result<bool, LaunchFailed> {
    tokio::fs::try_exists(path).await.map_err(|source| {
        petalfall_base::Error::Io {
            path: path.to_path_buf(),
            source,
        }
        .into()
    })
}

/// 去重后的文件数：几个逻辑名可以指向同一个资源对象，落点相同的只算一个，与下载池去重后的个数一致。
pub(super) fn distinct_files(tasks: &[DownloadTask]) -> usize {
    tasks
        .iter()
        .map(|task| task.dest.as_path())
        .collect::<HashSet<_>>()
        .len()
}

/// 过滤出缺失或大小不符的文件。只看元数据不算哈希，几千个文件放在一个阻塞任务里一口气查完。
pub(super) async fn missing_files(
    tasks: Vec<DownloadTask>,
) -> Result<Vec<DownloadTask>, LaunchFailed> {
    let checked = tokio::task::spawn_blocking(move || {
        let mut missing = Vec::new();
        for task in tasks {
            match std::fs::metadata(&task.dest) {
                Ok(meta) => {
                    if task.size.is_some_and(|size| size != meta.len()) {
                        missing.push(task);
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => missing.push(task),
                Err(source) => {
                    return Err(petalfall_base::Error::Io {
                        path: task.dest.clone(),
                        source,
                    });
                }
            }
        }
        Ok(missing)
    })
    .await??;
    Ok(checked)
}

/// 下载批次失败的归类：全是连不上就当没网；有磁盘写满就报磁盘；其余报下载失败并带上第一条原因。有文件被别的
/// 进程占着、此刻又有 `other_games` 局别的游戏在跑时，另带 `other_games`：最可能占着它的就是那些游戏。
pub(super) fn classify_download(
    report: &BatchReport,
    planned: usize,
    game_dir: &Path,
    other_games: usize,
) -> LaunchFailure {
    let failures = &report.failures;
    if failures.iter().any(|f| is_storage_full(&f.error)) {
        let needed = failures.iter().filter_map(|f| f.task.size).sum::<u64>();
        return disk_full(game_dir, needed);
    }
    if failures.iter().all(|f| {
        matches!(
            innermost(&f.error),
            petalfall_download::Error::Request { .. }
        )
    }) {
        return LaunchFailure::new(
            FailureCode::FilesOffline,
            format!("仍缺少 {planned} 个文件，所有下载源均无法连接"),
        )
        .param("count", planned);
    }
    let first = failures
        .first()
        .map(|f| LaunchCause::download(innermost(&f.error)))
        .expect("调用方只在有失败时归类");
    let failure = LaunchFailure::new(
        FailureCode::FilesFailed,
        format!("有 {} 个文件下载失败：{}", failures.len(), first.message),
    )
    .param("count", failures.len())
    .param("reason", first);
    if other_games > 0 && failures.iter().any(|f| is_sharing_conflict(&f.error)) {
        return failure.param("other_games", other_games);
    }
    failure
}

/// 换源下载全部失败时，真正的原因在最后一个源的错误里。
pub(super) fn innermost(err: &petalfall_download::Error) -> &petalfall_download::Error {
    match err {
        petalfall_download::Error::AllSourcesExhausted { last, .. } => innermost(last),
        other => other,
    }
}

pub(super) fn is_storage_full(err: &petalfall_download::Error) -> bool {
    let mut current: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(cause) = current {
        if let Some(io) = cause.downcast_ref::<std::io::Error>()
            && io.kind() == std::io::ErrorKind::StorageFull
        {
            return true;
        }
        current = cause.source();
    }
    false
}

/// Windows 的共享冲突（ERROR_SHARING_VIOLATION）与锁冲突（ERROR_LOCK_VIOLATION）：文件正被别的进程以不许
/// 写入的方式打开，或其中一段被锁着。别的平台上这两个数是别的错误。
pub(super) const SHARING_CONFLICT_CODES: [i32; 2] = [32, 33];

/// 原因链上有没有共享冲突或锁冲突。
pub(super) fn is_sharing_conflict(err: &petalfall_download::Error) -> bool {
    let mut current: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(cause) = current {
        if let Some(io) = cause.downcast_ref::<std::io::Error>()
            && cfg!(windows)
            && io
                .raw_os_error()
                .is_some_and(|code| SHARING_CONFLICT_CODES.contains(&code))
        {
            return true;
        }
        current = cause.source();
    }
    false
}

/// natives 解压或核对失败：取消照原样冒泡，其余按一个文件出错报。
pub(super) fn natives_failure(what: &str, err: petalfall_install::Error) -> LaunchFailed {
    if err.is_cancelled() {
        return CoreError::from(err).into();
    }
    LaunchFailure::new(FailureCode::FilesFailed, format!("{what}本地库失败：{err}"))
        .param("count", 1)
        .param("reason", LaunchCause::install(&err))
        .caused_by(err)
        .into()
}

pub(super) fn disk_full(game_dir: &Path, needed_bytes: u64) -> LaunchFailure {
    let drive = drive_label(game_dir);
    LaunchFailure::new(
        FailureCode::DiskFull,
        format!("{drive} 空间不足，仍需 {needed_bytes} 字节"),
    )
    .param("drive", drive)
    .param("needed_bytes", needed_bytes)
}

/// 路径所在的盘：Windows 上是 `D:` 这样的盘符，其余平台取根。
pub(super) fn drive_label(path: &Path) -> String {
    match path.components().next() {
        Some(std::path::Component::Prefix(prefix)) => {
            prefix.as_os_str().to_string_lossy().into_owned()
        }
        Some(first) => first.as_os_str().to_string_lossy().into_owned(),
        None => path.display().to_string(),
    }
}
