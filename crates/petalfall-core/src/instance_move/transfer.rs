use super::*;

// ---- 执行 ----

/// 跨卷复制进暂存的结果：复制时的清单与摘要，校验与查原件有没有变都按它。
pub(super) struct Staged {
    pub(super) instance: TreeScan,
    pub(super) instance_digests: Vec<Sha1Digest>,
    pub(super) backups: Option<(TreeScan, Vec<Sha1Digest>)>,
}

/// 提交失败时原件的下落。
pub(super) enum CommitError {
    /// 原件在原位：删暂存与日志即可。
    Restored(CoreError),
    /// 有东西停在旧目录、改不回去：日志留给启动收尾。
    Stranded(CoreError),
}

impl Petalfall {
    /// [`Petalfall::move_instance_files`] 的本体；测试经 `env` 强制走跨卷路径、改写剩余空间、注入故障。
    pub(crate) async fn move_instance_files_with(
        &self,
        request: &MoveRequest,
        events: Option<EventSink>,
        env: &MoveEnv,
    ) -> Result<MoveOutcome> {
        self.guard_game_dir(GuardMode::Use).await?;
        // 切换过游戏目录后，同名实例在当前目录里是另一个实例：按发起时的请求移它就移错了。
        if !same_path(&request.source_game_dir, self.game_dir()) {
            return Err(CoreError::InstanceMoveBlocked {
                id: request.id.clone(),
                blocker: MoveBlocker::SourceChanged,
            });
        }
        let _gate = self.enter_move_gate().await?;
        let inspection = self
            .inspect_move(&request.id, &request.target_game_dir, env)
            .await?;
        if let Some(blocker) = inspection.preview.blockers.first() {
            return Err(CoreError::InstanceMoveBlocked {
                id: request.id.clone(),
                blocker: blocker.clone(),
            });
        }
        if self.is_cancelled() {
            return Err(InstanceError::Cancelled.into());
        }
        let events = events.as_ref();
        let preview = &inspection.preview;
        let versions = preview.target_game_dir.join(VERSIONS_DIR);
        tokio::fs::create_dir_all(&versions)
            .await
            .map_err(|source| io_error(&versions, source))?;
        // 预检只判断：目标原本不在时记号这时才写得进去，预检之后目标也可能刚被更新的落樱用过。放在写日志之前，被拒时
        // 原件没动、没有日志要收。
        self.guard_game_dir_at(&preview.target_game_dir, GuardMode::Use)
            .await?;
        let mut journal = MoveJournal::new(
            move_journal::new_token()?,
            &preview.id,
            &preview.source_game_dir,
            &preview.target_game_dir,
            preview.same_volume,
            move_journal::now_millis()?,
        );
        // 先写进日志再记进目标的依赖版本记录：记了而日志没记，中断后就没人知道要收回哪些。
        journal.bases = preview.bases_to_copy.clone();
        move_journal::write(self.data_dir(), &journal).await?;
        tracing::info!(
            id = %preview.id,
            source = %preview.source_game_dir.display(),
            target = %preview.target_game_dir.display(),
            same_volume = preview.same_volume,
            token = %journal.token,
            "开始移动实例"
        );

        let steps = Steps::new(events, preview.same_volume);
        if let Err(err) = steps.enter(InstallPhase::MoveDependencies) {
            return Err(self.abandon(&journal, err).await);
        }
        if let Err(err) = self
            .copy_dependencies(&inspection.plan, &preview.target_game_dir, events, env)
            .await
        {
            return Err(self.abandon(&journal, err).await);
        }
        if !preview.same_volume {
            if let Err(err) = steps.enter(InstallPhase::MoveCopy) {
                return Err(self.abandon(&journal, err).await);
            }
            let staged = match self.stage_copies(&inspection, &journal, events, env).await {
                Ok(staged) => staged,
                Err(err) => return Err(self.abandon(&journal, err).await),
            };
            journal.backups_staged = staged.backups.is_some();
            if let Err(err) = steps.enter(InstallPhase::MoveVerify) {
                return Err(self.abandon(&journal, err).await);
            }
            if let Err(err) = self
                .verify_copies(&inspection, &journal, staged, events, env)
                .await
            {
                return Err(self.abandon(&journal, err).await);
            }
        }

        if let Err(err) = steps.enter(InstallPhase::MoveCommit) {
            return Err(self.abandon(&journal, err).await);
        }
        if self.is_cancelled() {
            return Err(self
                .abandon(&journal, InstanceError::Cancelled.into())
                .await);
        }
        // 目标那本账下同名的记录只可能属于那边一个已经不在的同名实例（重名会被拦下），提交后并进来的却是累加：先丢掉。
        // 只能在提交之前做，这时目标里一定没有它；提交之后目标里玩出来的记录就分不开了。
        if let Err(err) = self
            .forget_play_records_in(&preview.target_game_dir, &preview.id)
            .await
        {
            return Err(self.abandon(&journal, err).await);
        }
        journal.stage = MoveStage::Committing;
        if let Err(err) = move_journal::write(self.data_dir(), &journal).await {
            // 原子写失败时盘上还是上一版（复制中），原件没动，照提交前失败处理。
            return Err(self.abandon(&journal, err).await);
        }
        self.commit(&inspection, &journal).await?;
        tracing::info!(id = %journal.id, token = %journal.token, "实例移动已提交");
        flush_committed_target(&journal, env).await;
        journal.stage = MoveStage::Committed;
        if let Err(err) = move_journal::write(self.data_dir(), &journal).await {
            // 实例已经在目标里，不能再报失败。日志停在「提交中」，启动收尾看盘面认得出已经提交。
            let error = error_with_causes(&err);
            tracing::error!(id = %journal.id, %error, "移动日志没记上已提交，接着收尾");
        }
        // 刚提交完、还占着这个实例：原游戏目录里不会有同名的新实例。
        Ok(self.settle(journal, env, false).await.outcome)
    }

    /// 占执行那一侧的门；等的时候响应取消。
    pub(super) async fn enter_move_gate(&self) -> Result<RwLockReadGuard<'static, ()>> {
        match self.cancel_token() {
            Some(token) => token
                .run_until_cancelled(MOVE_GATE.read())
                .await
                .ok_or_else(|| InstanceError::Cancelled.into()),
            None => Ok(MOVE_GATE.read().await),
        }
    }

    /// 第一步：先把要带的基底版本记进目标的依赖版本记录（落了一半时它们也不会被当成实例列出来），再补共用文件
    /// 与基底版本。目标里已有的跳过、不覆盖：它可能正被目标里的别的实例使用。已经补上的不随失败撤回：它们是目标
    /// 那边共用的缓存，正确且无害。
    pub(super) async fn copy_dependencies(
        &self,
        plan: &DependencyPlan,
        target: &Path,
        events: Option<&EventSink>,
        env: &MoveEnv,
    ) -> Result<()> {
        let bases: Vec<String> = plan.bases.iter().map(|base| base.id.clone()).collect();
        if !bases.is_empty() {
            record_base_versions_in(target, &bases).await?;
        }
        let shared = plan.files.clone();
        let bases = base_copy_order(plan);
        let total = (shared.len() + bases.len()) as u64;
        let total_bytes = shared.iter().chain(&bases).map(|file| file.size).sum();
        let progress = StepProgress::start(events, total, total_bytes);
        let cancel = self.cancel_token().cloned();
        let env = env.clone();
        let reporter = progress.clone();
        blocking(move || {
            copy_dependencies_blocking(&shared, &bases, cancel.as_ref(), &reporter, &env)
        })
        .await?;
        progress.finish();
        Ok(())
    }

    /// 跨卷第一步：重新盘点原件（离预检已经过了补依赖这一步），把实例目录与备份复制进目标盘的暂存。
    pub(super) async fn stage_copies(
        &self,
        inspection: &Inspection,
        journal: &MoveJournal,
        events: Option<&EventSink>,
        env: &MoveEnv,
    ) -> Result<Staged> {
        let (staging, staged_instance, staged_backups) = staging_paths(journal);
        let id = journal.id.clone();
        let source = journal.source_game_dir.clone();
        let instance_dir = inspection.instance_dir.clone();
        let backups_dir = inspection.backups_dir.clone();
        let cancel = self.cancel_token().cloned();
        let sink = events.cloned();
        let env = env.clone();
        blocking(move || {
            let instance = scan_tree(&instance_dir)?;
            let backups = scan_if_present(&backups_dir)?;
            let links = link_paths(
                &id,
                &instance,
                backups.as_ref(),
                &source,
                &instance_dir,
                &backups_dir,
            )?;
            if !links.is_empty() {
                return Err(CoreError::InstanceMoveBlocked {
                    id,
                    blocker: MoveBlocker::Links(links),
                });
            }
            let scans = std::iter::once(&instance).chain(backups.as_ref());
            let (total, total_bytes) = scans.fold((0, 0), |(files, bytes), scan| {
                (files + scan.files.len() as u64, bytes + scan.total_bytes)
            });
            let progress = StepProgress::start(sink.as_ref(), total, total_bytes);
            let report = |bytes, files| progress.advance(bytes, files);
            let control = env.control(cancel.as_ref(), &report);
            std::fs::create_dir_all(&staging).map_err(|source| io_error(&staging, source))?;
            let instance_digests = copy_tree(&instance_dir, &staged_instance, &instance, &control)?;
            let backups = match backups {
                Some(scan) => {
                    let digests = copy_tree(&backups_dir, &staged_backups, &scan, &control)?;
                    Some((scan, digests))
                }
                None => None,
            };
            progress.finish();
            Ok(Staged {
                instance,
                instance_digests,
                backups,
            })
        })
        .await
    }

    /// 跨卷第二步：读回暂存逐个比大小与 SHA-1，再确认原件在复制之后没有变过：多出来的文件不在暂存里，提交后
    /// 原件一删就没了。
    pub(super) async fn verify_copies(
        &self,
        inspection: &Inspection,
        journal: &MoveJournal,
        staged: Staged,
        events: Option<&EventSink>,
        env: &MoveEnv,
    ) -> Result<()> {
        let (_, staged_instance, staged_backups) = staging_paths(journal);
        let instance_dir = inspection.instance_dir.clone();
        let backups_dir = inspection.backups_dir.clone();
        let cancel = self.cancel_token().cloned();
        let sink = events.cloned();
        let env = env.clone();
        blocking(move || {
            let scans =
                std::iter::once(&staged.instance).chain(staged.backups.iter().map(|b| &b.0));
            let (total, total_bytes) = scans.fold((0, 0), |(files, bytes), scan| {
                (files + scan.files.len() as u64, bytes + scan.total_bytes)
            });
            let progress = StepProgress::start(sink.as_ref(), total, total_bytes);
            let report = |bytes, files| progress.advance(bytes, files);
            let control = env.control(cancel.as_ref(), &report);
            verify_tree(
                &staged_instance,
                &staged.instance,
                &staged.instance_digests,
                &control,
            )?;
            if let Some((scan, digests)) = &staged.backups {
                verify_tree(&staged_backups, scan, digests, &control)?;
            }
            ensure_unchanged(&instance_dir, Some(&staged.instance))?;
            ensure_unchanged(&backups_dir, staged.backups.as_ref().map(|b| &b.0))?;
            progress.finish();
            Ok(())
        })
        .await
    }

    /// 提交。同卷：原备份与共用截图联接（有的话）改名进旧目录，再把实例改名到目标。跨卷：原件改名进旧目录，原备份
    /// （有的话）跟进去，再把暂存里的副本改名到目标。哪一步失败都按相反的顺序改回去：都改回去了就删暂存与日志再
    /// 报错；有改不回去的，日志留给启动收尾，报错里带上各处路径。
    pub(super) async fn commit(
        &self,
        inspection: &Inspection,
        journal: &MoveJournal,
    ) -> Result<()> {
        let paths = CommitPaths {
            source: journal.source_game_dir.clone(),
            original: inspection.instance_dir.clone(),
            original_backups: inspection.backups_dir.clone(),
            dest: journal.target_game_dir.join(VERSIONS_DIR).join(&journal.id),
            old_dir: journal.old_dir.clone(),
            old_instance: journal.old_instance(),
            old_backups: journal.old_backups(),
            original_screenshots: inspection.instance_dir.join(SCREENSHOTS_DIR),
            old_screenshots: journal.old_screenshots(),
        };
        let staged = journal.staged_instance();
        let backups_staged = journal.backups_staged;
        let outcome = tokio::task::spawn_blocking(move || match &staged {
            Some(staged) => commit_cross(&paths, staged, backups_staged),
            None => commit_same(&paths),
        })
        .await?;
        match outcome {
            Ok(()) => Ok(()),
            Err(CommitError::Restored(err)) => Err(self.abandon(journal, err).await),
            Err(CommitError::Stranded(err)) => {
                let error = error_with_causes(&err);
                tracing::error!(id = %journal.id, %error, "提交失败且没能全部改回原位，日志留给启动收尾");
                Err(err)
            }
        }
    }
}

/// 跨卷日志的暂存目录，与里面实例副本、备份副本的位置。
pub(super) fn staging_paths(journal: &MoveJournal) -> (PathBuf, PathBuf, PathBuf) {
    const CROSS: &str = "跨卷移动的日志由 MoveJournal::new 带上暂存目录";
    (
        journal.staging_dir.clone().expect(CROSS),
        journal.staged_instance().expect(CROSS),
        journal.staged_backups().expect(CROSS),
    )
}

/// 基底版本的复制顺序：由远及近，每个版本的 JSON 最后。中途断了时，目标里有 JSON 的基底版本一定齐全、它的父版本
/// 也已就位：下次预检把它算作可复用，不会再补。
pub(super) fn base_copy_order(plan: &DependencyPlan) -> Vec<DependencyFile> {
    let mut files = Vec::new();
    for base in plan.bases.iter().rev() {
        let json = format!("{}.json", base.id);
        let (jsons, rest): (Vec<_>, Vec<_>) = base.files.iter().cloned().partition(|file| {
            file.dst
                .file_name()
                .is_some_and(|name| name == json.as_str())
        });
        files.extend(rest);
        files.extend(jsons);
    }
    files
}

/// 在阻塞线程上补依赖：共用文件几个线程一起复制，基底版本按 [`base_copy_order`] 逐个复制。
pub(super) fn copy_dependencies_blocking(
    shared: &[DependencyFile],
    bases: &[DependencyFile],
    cancel: Option<&CancellationToken>,
    progress: &StepProgress,
    env: &MoveEnv,
) -> Result<()> {
    let report = |bytes, files| progress.advance(bytes, files);
    let next = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let failure: Mutex<Option<CoreError>> = Mutex::new(None);
    std::thread::scope(|scope| {
        for _ in 0..DEPENDENCY_WORKERS.min(shared.len()) {
            scope.spawn(|| {
                let control = env.control(cancel, &report);
                while !stop.load(Ordering::Relaxed) {
                    let Some(file) = shared.get(next.fetch_add(1, Ordering::Relaxed)) else {
                        break;
                    };
                    if let Err(err) = copy_dependency(file, cancel, &control, progress) {
                        stop.store(true, Ordering::Relaxed);
                        failure
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .get_or_insert(err);
                        break;
                    }
                }
            });
        }
    });
    if let Some(err) = failure.into_inner().unwrap_or_else(PoisonError::into_inner) {
        return Err(err);
    }
    let control = env.control(cancel, &report);
    for file in bases {
        copy_dependency(file, cancel, &control, progress)?;
    }
    Ok(())
}

/// 补一个文件：目标已有就跳过（算作完成）；复制途中别处抢先写成了也算跳过。
pub(super) fn copy_dependency(
    file: &DependencyFile,
    cancel: Option<&CancellationToken>,
    control: &CopyControl,
    progress: &StepProgress,
) -> Result<()> {
    if cancel.is_some_and(CancellationToken::is_cancelled) {
        return Err(InstanceError::Cancelled.into());
    }
    if path_exists_blocking(&file.dst)? {
        progress.advance(file.size, 1);
        return Ok(());
    }
    match copy_file(&file.src, &file.dst, control) {
        Ok(()) => Ok(()),
        Err(CoreError::Base(petalfall_base::Error::Io { source, .. }))
            if source.kind() == std::io::ErrorKind::AlreadyExists =>
        {
            progress.advance(0, 1);
            Ok(())
        }
        Err(err) => Err(err),
    }
}

/// 根目录（可以不在）在复制之后有没有变：文件多了、少了、大小变了，冒出链接或目录。变了就不能提交。
pub(super) fn ensure_unchanged(root: &Path, copied: Option<&TreeScan>) -> Result<()> {
    let now = scan_if_present(root)?;
    let changed = match (copied, &now) {
        (None, None) => None,
        (None, Some(_)) | (Some(_), None) => Some(PathBuf::new()),
        (Some(before), Some(after)) => first_difference(before, after),
    };
    match changed {
        None => Ok(()),
        Some(rel) if rel.as_os_str().is_empty() => Err(CoreError::InstanceMoveVerifyFailed {
            path: root.to_path_buf(),
        }),
        Some(rel) => Err(CoreError::InstanceMoveVerifyFailed {
            path: root.join(rel),
        }),
    }
}

pub(super) fn first_difference(before: &TreeScan, after: &TreeScan) -> Option<PathBuf> {
    let files = |scan: &TreeScan| -> BTreeMap<PathBuf, u64> {
        scan.files
            .iter()
            .map(|file| (file.rel.clone(), file.size))
            .collect()
    };
    let (was, now) = (files(before), files(after));
    let file = was
        .iter()
        .find(|(rel, size)| now.get(*rel) != Some(size))
        .map(|(rel, _)| rel)
        .or_else(|| now.keys().find(|rel| !was.contains_key(*rel)));
    if let Some(rel) = file {
        return Some(rel.clone());
    }
    if let Some(link) = after.links.iter().find(|link| !before.links.contains(link)) {
        return Some(link.clone());
    }
    after
        .dirs
        .iter()
        .find(|dir| !before.dirs.contains(dir))
        .or_else(|| before.dirs.iter().find(|dir| !after.dirs.contains(dir)))
        .cloned()
}

/// 提交要动的几处位置。
pub(super) struct CommitPaths {
    /// 原游戏目录 `<源>`。
    pub(super) source: PathBuf,
    /// 原件 `<源>/versions/<id>` 与原备份 `<源>/.petalfall/backups/instances/<id>`。
    pub(super) original: PathBuf,
    pub(super) original_backups: PathBuf,
    /// 目标位置 `<目标>/versions/<id>`。
    pub(super) dest: PathBuf,
    /// 原游戏目录里按 token 收东西的旧目录，与原件、原备份在里面的位置。
    pub(super) old_dir: PathBuf,
    pub(super) old_instance: PathBuf,
    pub(super) old_backups: PathBuf,
    /// 原件里的 `screenshots`，与它是共用截图联接时同卷提交在旧目录里收它的位置。
    pub(super) original_screenshots: PathBuf,
    pub(super) old_screenshots: PathBuf,
}

/// 同卷：原备份与共用截图联接（有的话）改名进旧目录，再把实例改名到目标。联接指着原游戏目录，跟着走的话，移过去的
/// 实例会接着往那边存截图；先改名收着而不直接删，提交失败时才能原样改回去。
pub(super) fn commit_same(paths: &CommitPaths) -> std::result::Result<(), CommitError> {
    let has_backups =
        path_exists_blocking(&paths.original_backups).map_err(CommitError::Restored)?;
    let has_link = is_shared_screenshots_link(&paths.source, &paths.original)
        .map_err(CommitError::Restored)?;
    if has_backups || has_link {
        std::fs::create_dir_all(&paths.old_dir)
            .map_err(|source| CommitError::Restored(io_error(&paths.old_dir, source)))?;
    }
    let mut moved = Vec::new();
    if has_backups {
        rename_no_replace(&paths.original_backups, &paths.old_backups)
            .map_err(CommitError::Restored)?;
        moved.push((&paths.old_backups, &paths.original_backups));
    }
    if has_link {
        if let Err(err) = rename_no_replace(&paths.original_screenshots, &paths.old_screenshots) {
            return put_back(err, &moved);
        }
        moved.push((&paths.old_screenshots, &paths.original_screenshots));
    }
    match rename_no_replace(&paths.original, &paths.dest) {
        Ok(()) => Ok(()),
        Err(err) => put_back(err, &moved),
    }
}

/// 跨卷：原件改名进旧目录，原备份（有的话）跟进去，再把暂存里的副本改名到目标。
pub(super) fn commit_cross(
    paths: &CommitPaths,
    staged: &Path,
    backups_staged: bool,
) -> std::result::Result<(), CommitError> {
    let has_backups =
        path_exists_blocking(&paths.original_backups).map_err(CommitError::Restored)?;
    if has_backups != backups_staged {
        // 校验之后原备份冒出来或没了，与暂存里的副本对不上：照样提交的话，收尾会把没有副本的原备份当成并过去删掉，
        // 或者把已经删掉的备份并回去。
        return Err(CommitError::Restored(CoreError::InstanceMoveVerifyFailed {
            path: paths.original_backups.clone(),
        }));
    }
    std::fs::create_dir_all(&paths.old_dir)
        .map_err(|source| CommitError::Restored(io_error(&paths.old_dir, source)))?;
    rename_no_replace(&paths.original, &paths.old_instance).map_err(CommitError::Restored)?;
    let mut moved = vec![(&paths.old_instance, &paths.original)];
    if has_backups {
        if let Err(err) = rename_no_replace(&paths.original_backups, &paths.old_backups) {
            return put_back(err, &moved);
        }
        moved.push((&paths.old_backups, &paths.original_backups));
    }
    match rename_no_replace(staged, &paths.dest) {
        Ok(()) => Ok(()),
        Err(err) => put_back(err, &moved),
    }
}

/// 提交中途失败：已经改了名的（现在的位置，原来的位置）按相反的顺序改回去。都改回去了原件就在原位；有改不回去的，
/// 日志留给启动收尾，报错里带上两边的路径。
pub(super) fn put_back(
    err: CoreError,
    moved: &[(&PathBuf, &PathBuf)],
) -> std::result::Result<(), CommitError> {
    let mut stuck = Vec::new();
    for (now, back) in moved.iter().rev() {
        if let Err(again) = rename_no_replace(now, back) {
            stuck.push(format!(
                "{} 移回 {} 失败（{}）",
                now.display(),
                back.display(),
                error_with_causes(&again)
            ));
        }
    }
    let Some((first, _)) = moved.first().filter(|_| !stuck.is_empty()) else {
        return Err(CommitError::Restored(err));
    };
    let message = format!(
        "{}，将在下次启动时移回。提交失败的原因：{}",
        stuck.join("；"),
        error_with_causes(&err)
    );
    Err(CommitError::Stranded(io_error(
        first,
        std::io::Error::other(message),
    )))
}

// ---- 步骤与进度 ----

/// 这次移动的步骤表，开工时排定、全程不变。
pub(super) struct Steps<'a> {
    pub(super) sink: Option<&'a EventSink>,
    pub(super) plan: Vec<InstallPhase>,
    /// 报错步骤时当场崩（测试与 debug 构建）还是让这次移动失败（正式构建）。
    pub(super) strict: bool,
}

impl<'a> Steps<'a> {
    pub(super) fn new(sink: Option<&'a EventSink>, same_volume: bool) -> Self {
        let plan = if same_volume {
            vec![InstallPhase::MoveDependencies, InstallPhase::MoveCommit]
        } else {
            vec![
                InstallPhase::MoveDependencies,
                InstallPhase::MoveCopy,
                InstallPhase::MoveVerify,
                InstallPhase::MoveCommit,
            ]
        };
        Self {
            sink,
            plan,
            strict: cfg!(any(test, debug_assertions)),
        }
    }

    /// 报进到哪一步。报的步骤不在表里是程序缺陷：测试与 debug 构建当场崩；正式构建记 error 并让这次移动以内部
    /// 错误失败（照常走收拾暂存的路），不把整个程序带崩。
    pub(super) fn enter(&self, phase: InstallPhase) -> Result<()> {
        let Some(index) = self.plan.iter().position(|planned| *planned == phase) else {
            let violation = format!("移动报了步骤表里没有的一步 {phase:?}，表是 {:?}", self.plan);
            tracing::error!(%violation, "报步骤违反了开工时排定的步骤表（程序缺陷）");
            if self.strict {
                panic!("{violation}");
            }
            return Err(CoreError::PhaseOrder(violation));
        };
        emit(
            self.sink,
            CoreEvent::Phase {
                plan: self.plan.clone(),
                index,
            },
        );
        Ok(())
    }
}

/// 一步里的文件进度，节流成下载事件：开始时先发一条从零起的，之后两条之间至少隔 100 ms，最后一条必发；速度按
/// 从这一步开始算起的平均值。复制可能在几个线程上同时报进度，状态放在锁里。
pub(crate) struct StepProgress {
    pub(super) sink: Option<EventSink>,
    pub(super) total: u64,
    pub(super) total_bytes: u64,
    pub(super) started: Instant,
    pub(super) state: Mutex<ProgressState>,
}

#[derive(Default)]
pub(super) struct ProgressState {
    pub(super) finished: u64,
    pub(super) bytes: u64,
    pub(super) last_sent: Option<Instant>,
    pub(super) unsent: bool,
}

impl StepProgress {
    pub(crate) fn start(sink: Option<&EventSink>, total: u64, total_bytes: u64) -> Arc<Self> {
        let progress = Arc::new(Self {
            sink: sink.cloned(),
            total,
            total_bytes,
            started: Instant::now(),
            state: Mutex::default(),
        });
        progress.send(&mut progress.lock(), Instant::now());
        progress
    }

    pub(crate) fn advance(&self, bytes: u64, files: u64) {
        let mut state = self.lock();
        state.bytes += bytes;
        state.finished += files;
        state.unsent = true;
        let now = Instant::now();
        if state
            .last_sent
            .is_none_or(|sent| now.duration_since(sent) >= PROGRESS_INTERVAL)
        {
            self.send(&mut state, now);
        }
    }

    pub(crate) fn finish(&self) {
        let mut state = self.lock();
        if state.unsent {
            self.send(&mut state, Instant::now());
        }
    }

    pub(super) fn lock(&self) -> std::sync::MutexGuard<'_, ProgressState> {
        // 锁里只有计数，持锁时 panic 也不会留下改了一半的状态。
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn send(&self, state: &mut ProgressState, now: Instant) {
        state.last_sent = Some(now);
        state.unsent = false;
        let elapsed_ms = now.duration_since(self.started).as_millis() as u64;
        let speed = match elapsed_ms {
            0 => 0,
            ms => state.bytes.saturating_mul(1000) / ms,
        };
        emit(
            self.sink.as_ref(),
            CoreEvent::Download(DownloadProgress {
                total: self.total,
                finished: state.finished,
                bytes: state.bytes,
                total_bytes: Some(self.total_bytes),
                transferred: 0,
                speed,
            }),
        );
    }
}
