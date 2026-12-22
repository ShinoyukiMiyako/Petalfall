use super::*;

impl Petalfall {
    /// 提交前失败或取消：删暂存、收回没落下的基底记录、删日志，交回原来的错误。前两样没做成时日志留着，启动收尾
    /// 再做。
    pub(super) async fn abandon(&self, journal: &MoveJournal, err: CoreError) -> CoreError {
        if let Err(cleanup) = self.discard(journal).await {
            let error = error_with_causes(&cleanup);
            tracing::warn!(id = %journal.id, %error, "移动没成，暂存或基底记录没收拾完，日志留着下次启动再收");
        }
        err
    }

    /// 回滚的收拾：收进旧目录的原备份与共用截图联接改回原位；删暂存；要带的基底版本里没复制完的目录（没有版本
    /// JSON 的只有这次复制的一部分）整个删掉，再从目标的依赖版本记录里收回没落下的（不收回的话，日后玩家在那边装出
    /// 同名版本会被当成依赖版本藏起来）；旧目录空了删掉。都成了再删日志（日志删不掉只记日志：再来一遍做的是同样的
    /// 事）。原件改回原位由调用方先做：旧目录里还有东西时删不掉它，报错，日志留着。
    pub(super) async fn discard(&self, journal: &MoveJournal) -> Result<()> {
        restore_original_backups(journal).await?;
        restore_screenshots_link(journal).await?;
        if let Some(staging) = journal.staging_dir.clone() {
            blocking(move || remove_tree(&staging)).await?;
        }
        if !journal.bases.is_empty() {
            remove_partial_bases(&journal.target_game_dir, &journal.bases).await?;
            forget_unlanded_base_versions_in(&journal.target_game_dir, &journal.bases).await?;
        }
        remove_empty_dir(&journal.old_dir).await?;
        self.drop_journal(journal).await;
        prune_moving_dirs(journal).await;
        Ok(())
    }

    pub(super) async fn drop_journal(&self, journal: &MoveJournal) {
        if let Err(err) = move_journal::remove(self.data_dir(), &journal.token).await {
            let error = error_with_causes(&err);
            tracing::warn!(id = %journal.id, token = %journal.token, %error, "移动日志删不掉");
        }
    }

    /// 提交之后的收尾：备份、游玩记录、目标的依赖版本记录，再删旧目录与暂存。执行成功后与启动收尾都走这里，可以
    /// 重入：备份只并按 token 收着、还没并过去的，游玩记录迁过一次就记进日志，三样都收拾完记下
    /// [`MoveStage::Settled`]，之后再来只做清理。失败只记跟进项：实例已经在目标里，不能再报移动失败。调用方确认过、
    /// 收拾完了、残留也清完了才删日志。
    ///
    /// `source_reused`：原位置此刻有同名的目录，即原游戏目录里有了同名的新实例。这时原账下这个名字的游玩记录分不清
    /// 是谁的，不迁；结果里告诉调用方别去掉原游戏目录的配置引用。
    pub(super) async fn settle(
        &self,
        mut journal: MoveJournal,
        env: &MoveEnv,
        source_reused: bool,
    ) -> Settlement {
        let mut follow_ups = Vec::new();
        let mut unfinished = Vec::new();
        let backups_carried = settle_backups(&journal, env, &mut follow_ups).await;
        if journal.stage != MoveStage::Settled {
            let records_done = self
                .settle_records(&mut journal, source_reused, &mut follow_ups)
                .await;
            let bases_done = match forget_base_versions_in(
                &journal.target_game_dir,
                std::slice::from_ref(&journal.id),
            )
            .await
            {
                Ok(()) => true,
                Err(err) => {
                    // 目标那边陈旧的同名依赖版本记录会把移过去的实例藏起来；没去掉就停在已提交，下次启动再去。
                    // 玩家切过去可能在实例库里找不到它，所以与记录、备份一样记跟进项告诉他；日志仍因阶段停在已提交而留着。
                    let error = MoveFollowUpReason::from(&err);
                    tracing::warn!(id = %journal.id, %error, "目标的依赖版本记录没去掉它，下次启动再去");
                    follow_ups.push(MoveFollowUp::BaseRecord(error));
                    false
                }
            };
            journal.stage = if backups_carried && records_done && bases_done {
                MoveStage::Settled
            } else {
                MoveStage::Committed
            };
            if let Err(err) = move_journal::write(self.data_dir(), &journal).await {
                // 下次启动按盘上的旧进度再来一遍也对：并备份只并还没并过去的，游玩记录在原账下已经没有它时什么都不做。
                let error = error_with_causes(&err);
                tracing::error!(id = %journal.id, %error, "移动日志没记上收尾进度，下次启动再来一遍");
            }
        }
        let leftovers_remain = clean_up(&journal, env, &mut follow_ups).await;
        if leftovers_remain {
            unfinished.push("旧目录或暂存还没删完".to_owned());
        }
        if journal.stage != MoveStage::Settled {
            unfinished.push("备份或游玩记录还没收拾完".to_owned());
        }
        if journal.config_done && unfinished.is_empty() {
            self.drop_journal(&journal).await;
        }
        prune_moving_dirs(&journal).await;
        // 整份写进日志：归到「其余错误」的原因在英文与繁体界面上不显示原文，只请用户看日志。
        tracing::info!(
            id = %journal.id,
            stage = ?journal.stage,
            ?follow_ups,
            unfinished = unfinished.len(),
            "实例移动收尾完成"
        );
        Settlement {
            outcome: MoveOutcome {
                token: journal.token.clone(),
                id: journal.id,
                source_game_dir: journal.source_game_dir,
                target_game_dir: journal.target_game_dir,
                follow_ups,
                forget_source_refs: !source_reused,
            },
            unfinished,
        }
    }

    /// 游玩记录并进目标那本账（累加，原账清掉），返回这一项收拾完了没有。原游戏目录里有了同名的新实例时不迁也算完。
    pub(super) async fn settle_records(
        &self,
        journal: &mut MoveJournal,
        source_reused: bool,
        follow_ups: &mut Vec<MoveFollowUp>,
    ) -> bool {
        if journal.records_moved {
            return true;
        }
        if source_reused {
            let reason = MoveFollowUpReason::SourceReused {
                path: journal.source_game_dir.join(VERSIONS_DIR).join(&journal.id),
            };
            tracing::warn!(id = %journal.id, %reason, "游玩记录不迁");
            follow_ups.push(MoveFollowUp::PlayRecords(reason));
            return true;
        }
        match self
            .move_play_records(
                &journal.id,
                &journal.source_game_dir,
                &journal.target_game_dir,
            )
            .await
        {
            Ok(()) => {
                journal.records_moved = true;
                true
            }
            Err(err) => {
                let reason = MoveFollowUpReason::from(&err);
                tracing::warn!(id = %journal.id, %reason, "游玩记录没挪过去，下次启动再迁");
                follow_ups.push(MoveFollowUp::PlayRecords(reason));
                false
            }
        }
    }
}

/// 一次收尾的结局。
pub(super) struct Settlement {
    pub(super) outcome: MoveOutcome,
    /// 日志还得留着的原因（备份或记录没收拾完、依赖版本记录没改上、残留没删完）；都做完了为空。跟进项另在 `outcome` 里。
    pub(super) unfinished: Vec<String>,
}

/// 备份跟过去，返回该并的都并过去了没有。原备份在提交时按 token 收进了旧目录，这里只按 token 路径处理，绝不按实例
/// id 去动原游戏目录：那里此时可能已经有了同名的新实例和它的备份。同卷并的就是原备份本身；跨卷并的是暂存里校验
/// 过的副本，副本全部并过去、目标里有、刷到盘上之后才删原备份，否则原备份留着、记跟进项。只剩清理时
/// （[`MoveStage::Settled`]）不再并：那时还有没并过去的，只能是盘面后来变过，不敢再动，留给玩家。
pub(super) async fn settle_backups(
    journal: &MoveJournal,
    env: &MoveEnv,
    follow_ups: &mut Vec<MoveFollowUp>,
) -> bool {
    let (target, id) = (&journal.target_game_dir, journal.id.as_str());
    let original = journal.old_backups();
    let pending = journal.staged_backups().unwrap_or_else(|| original.clone());
    let mut cause = None;
    if journal.stage != MoveStage::Settled
        && (journal.same_volume || journal.backups_staged)
        && let Err(err) = merge_staged_backups(&pending, target, id).await
    {
        let reason = FailureReason::from(&err);
        tracing::warn!(id, %reason, "备份没全部并进目标");
        cause = Some(reason);
    }
    let left = match has_entries(&pending).await {
        Ok(left) => left,
        Err(err) => {
            cause.get_or_insert_with(|| FailureReason::from(&err));
            true
        }
    };
    if left {
        let reason = if journal.same_volume {
            MoveFollowUpReason::BackupsNotMerged {
                original: pending,
                cause,
            }
        } else {
            MoveFollowUpReason::StagedBackupsNotMerged {
                staged: pending,
                original,
                cause,
            }
        };
        follow_ups.push(MoveFollowUp::WorldBackups(reason));
        return false;
    }
    if journal.same_volume {
        return true;
    }
    match path_exists(&original).await {
        Ok(false) => return true,
        Ok(true) => {}
        Err(err) => {
            follow_ups.push(MoveFollowUp::Cleanup {
                path: original,
                reason: MoveFollowUpReason::from(&err),
            });
            return true;
        }
    }
    if !journal.backups_staged {
        // 提交时核对过原备份在不在与有没有副本一致，到这里只能是盘面后来变过：没有副本的原备份不删。
        follow_ups.push(MoveFollowUp::WorldBackups(
            MoveFollowUpReason::BackupsNotCopied { original },
        ));
        return true;
    }
    // 副本全部并过去了也可能不在目标里（目标那边被删过）：这时原备份是唯一的一份。
    let merged = instance_backups_dir_in(target, id);
    match path_exists(&merged).await {
        Ok(true) => {}
        Ok(false) => {
            follow_ups.push(MoveFollowUp::WorldBackups(
                MoveFollowUpReason::BackupsMissing {
                    target: merged,
                    original,
                },
            ));
            return true;
        }
        Err(err) => {
            follow_ups.push(MoveFollowUp::WorldBackups(
                MoveFollowUpReason::BackupsUnreachable {
                    cause: FailureReason::from(&err),
                    original,
                },
            ));
            return true;
        }
    }
    // 副本是改名并进目标的；两边不在一个卷上，原备份这边的删除先落了盘、目标那边的改名没落盘，断电后副本回到暂存，
    // 而日志可能已经说收拾完了：先把目标那边刷到盘上。
    let flushed = {
        let env = env.clone();
        let merged = merged.clone();
        blocking(move || {
            env.flush_dir(&merged)?;
            match merged.parent() {
                Some(parent) => env.flush_dir(parent),
                None => Ok(()),
            }
        })
        .await
    };
    if let Err(err) = flushed {
        let reason = MoveFollowUpReason::BackupsUnflushed {
            cause: FailureReason::from(&err),
        };
        tracing::warn!(id, %reason, "原备份先不删");
        follow_ups.push(MoveFollowUp::Cleanup {
            path: original,
            reason,
        });
        return true;
    }
    remove_leftover(id, original, follow_ups).await;
    true
}

/// 写「已提交」之前把目标里的实例目录与它所在的 `versions` 刷到盘上。日志在数据目录里，与目标不一定在一个卷上：
/// 日志先落了盘、目标里的改名还在系统缓存里时断电，同卷的收尾看到原位置有、目标里没有，分不清只能不动；跨卷的要
/// 靠暂存副本往前补。刷不下去（有的文件系统不支持刷目录）只记日志、照旧往下走，由启动收尾按上面的办法兜底，
/// 与删原件前刷不下去时一样不让移动失败：实例已经在目标里了。
pub(super) async fn flush_committed_target(journal: &MoveJournal, env: &MoveEnv) {
    let versions = journal.target_game_dir.join(VERSIONS_DIR);
    let dest = versions.join(&journal.id);
    let env = env.clone();
    let flushed = blocking(move || {
        env.flush_dir(&dest)?;
        env.flush_dir(&versions)
    })
    .await;
    if let Err(err) = flushed {
        let error = error_with_causes(&err);
        tracing::warn!(id = %journal.id, %error, "提交后目标没能刷到盘上，照旧记已提交，断电时由启动收尾兜底");
    }
}

/// 删旧目录与暂存里能删的，返回还有没有残留。原件（旧目录里的 `instance/`）要等目标里的实例刷到盘上才删：两边不在
/// 一个卷上，原件这边的删除先落了盘、目标那边的改名没落盘，断电后两边就都没有了。暂存里的实例副本在目标里没有
/// 实例时不删：那时它可能是唯一的一份。两处备份由 [`settle_backups`] 处理；这里删掉空了的容器，容器里不认得的东西
/// 不删。
pub(super) async fn clean_up(
    journal: &MoveJournal,
    env: &MoveEnv,
    follow_ups: &mut Vec<MoveFollowUp>,
) -> bool {
    let id = journal.id.as_str();
    if let Some(staged) = journal.staged_instance() {
        let versions = journal.target_game_dir.join(VERSIONS_DIR);
        let dest = versions.join(id);
        let dest_state = path_exists(&dest)
            .await
            .map_err(|err| FailureReason::from(&err));
        let original = journal.old_instance();
        if present(&original, follow_ups).await {
            match &dest_state {
                Ok(true) => {
                    let flushed = {
                        let env = env.clone();
                        let (dest, versions) = (dest.clone(), versions.clone());
                        blocking(move || {
                            env.flush_dir(&dest)?;
                            env.flush_dir(&versions)
                        })
                        .await
                    };
                    match flushed {
                        Ok(()) => {
                            remove_leftover(id, original, follow_ups).await;
                        }
                        Err(err) => {
                            let reason = MoveFollowUpReason::InstanceUnflushed {
                                cause: FailureReason::from(&err),
                            };
                            tracing::warn!(id, %reason, "原件先不删");
                            follow_ups.push(MoveFollowUp::Cleanup {
                                path: original,
                                reason,
                            });
                        }
                    }
                }
                Ok(false) => follow_ups.push(MoveFollowUp::Cleanup {
                    path: original,
                    reason: MoveFollowUpReason::InstanceMissing,
                }),
                Err(cause) => follow_ups.push(MoveFollowUp::Cleanup {
                    path: original,
                    reason: MoveFollowUpReason::InstanceUnreachable {
                        cause: cause.clone(),
                    },
                }),
            }
        }
        if present(&staged, follow_ups).await {
            match &dest_state {
                Ok(true) => {
                    remove_leftover(id, staged, follow_ups).await;
                }
                Ok(false) => follow_ups.push(MoveFollowUp::Cleanup {
                    path: staged,
                    reason: MoveFollowUpReason::StagedMaybeOnly,
                }),
                Err(cause) => follow_ups.push(MoveFollowUp::Cleanup {
                    path: staged,
                    reason: MoveFollowUpReason::StagedUndecided {
                        cause: cause.clone(),
                    },
                }),
            }
        }
    }
    // 联接不带走：目标那边下次启动时按开关另建。删的只是联接，原游戏目录里共用的截图不动。
    let screenshots = journal.old_screenshots();
    if present(&screenshots, follow_ups).await {
        remove_leftover(id, screenshots.clone(), follow_ups).await;
    }
    let mut remain = remove_container(
        &journal.old_dir,
        &[journal.old_instance(), journal.old_backups(), screenshots],
        follow_ups,
    )
    .await;
    if let (Some(staging), Some(instance), Some(backups)) = (
        &journal.staging_dir,
        journal.staged_instance(),
        journal.staged_backups(),
    ) {
        remain |= remove_container(staging, &[instance, backups], follow_ups).await;
    }
    remain
}

/// 路径上有没有东西；看不了时记跟进项，按没有处理（不去动它）。
pub(super) async fn present(path: &Path, follow_ups: &mut Vec<MoveFollowUp>) -> bool {
    match path_exists(path).await {
        Ok(present) => present,
        Err(err) => {
            follow_ups.push(MoveFollowUp::Cleanup {
                path: path.to_path_buf(),
                reason: MoveFollowUpReason::from(&err),
            });
            false
        }
    }
}

/// 旧目录或暂存这样的容器空了就删掉，返回它还在不在。`known` 是容器里这次移动放的东西（留着的都已记过跟进项）；
/// 别的东西不是这次移动放的，记跟进项、不删。
pub(super) async fn remove_container(
    dir: &Path,
    known: &[PathBuf],
    follow_ups: &mut Vec<MoveFollowUp>,
) -> bool {
    let mut read = match tokio::fs::read_dir(dir).await {
        Ok(read) => read,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return false,
        Err(source) => {
            follow_ups.push(MoveFollowUp::Cleanup {
                path: dir.to_path_buf(),
                reason: MoveFollowUpReason::from(&io_error(dir, source)),
            });
            return true;
        }
    };
    let mut entries = Vec::new();
    loop {
        match read.next_entry().await {
            Ok(Some(entry)) => entries.push(entry.path()),
            Ok(None) => break,
            Err(source) => {
                follow_ups.push(MoveFollowUp::Cleanup {
                    path: dir.to_path_buf(),
                    reason: MoveFollowUpReason::from(&io_error(dir, source)),
                });
                return true;
            }
        }
    }
    drop(read);
    if entries.is_empty() {
        return match remove_empty_dir(dir).await {
            Ok(()) => false,
            Err(err) => {
                follow_ups.push(MoveFollowUp::Cleanup {
                    path: dir.to_path_buf(),
                    reason: MoveFollowUpReason::from(&err),
                });
                true
            }
        };
    }
    for path in entries.into_iter().filter(|path| !known.contains(path)) {
        follow_ups.push(MoveFollowUp::Cleanup {
            path,
            reason: MoveFollowUpReason::NotFromMove,
        });
    }
    true
}

/// 删移动留下的一个中间目录；删不掉记跟进项。返回删干净了没有。
pub(super) async fn remove_leftover(
    id: &str,
    dir: PathBuf,
    follow_ups: &mut Vec<MoveFollowUp>,
) -> bool {
    let target = dir.clone();
    match blocking(move || remove_tree(&target)).await {
        Ok(()) => true,
        Err(err) => {
            let reason = MoveFollowUpReason::from(&err);
            tracing::warn!(id, path = %dir.display(), %reason, "移动留下的目录没删干净，下次启动再删");
            follow_ups.push(MoveFollowUp::Cleanup { path: dir, reason });
            false
        }
    }
}

/// 回滚时把收进旧目录的原备份改回原位。原位已经有东西时改名失败、报错：那不是这个实例的备份，不能盖掉。
pub(super) async fn restore_original_backups(journal: &MoveJournal) -> Result<()> {
    let stashed = journal.old_backups();
    let original = instance_backups_dir_in(&journal.source_game_dir, &journal.id);
    blocking(move || {
        if !path_exists_blocking(&stashed)? {
            return Ok(());
        }
        if let Some(parent) = original.parent() {
            std::fs::create_dir_all(parent).map_err(|source| io_error(parent, source))?;
        }
        rename_no_replace(&stashed, &original)
    })
    .await
}

/// 回滚时把收进旧目录的共用截图联接改回实例里。实例已经不在，或那里又有了 `screenshots`，就删掉收着的联接：它每次
/// 启动按开关重建，不值得为它留着日志。
pub(super) async fn restore_screenshots_link(journal: &MoveJournal) -> Result<()> {
    let stashed = journal.old_screenshots();
    let instance = journal.source_game_dir.join(VERSIONS_DIR).join(&journal.id);
    blocking(move || {
        if !path_exists_blocking(&stashed)? {
            return Ok(());
        }
        let original = instance.join(SCREENSHOTS_DIR);
        if path_exists_blocking(&instance)? && !path_exists_blocking(&original)? {
            rename_no_replace(&stashed, &original)
        } else {
            remove_tree(&stashed)
        }
    })
    .await
}

/// 回滚时删掉要带的基底版本里没复制完的目录。它们移动前在目标里没有（有的话会算作冲突或可复用），版本 JSON 最后
/// 复制，所以没有 JSON 的目录里只有这次复制的一部分；留着的话，下次预检会把它当成内容不同的同名基底拦下。
pub(super) async fn remove_partial_bases(target: &Path, bases: &[String]) -> Result<()> {
    let versions = target.join(VERSIONS_DIR);
    let bases = bases.to_vec();
    blocking(move || {
        for base in &bases {
            if !is_safe_instance_id(base) {
                return Err(InstanceError::InvalidId { id: base.clone() }.into());
            }
            let dir = versions.join(base);
            if !path_exists_blocking(&dir)? {
                continue;
            }
            let json = dir.join(format!("{base}.json"));
            let landed = match std::fs::metadata(&json) {
                Ok(meta) => meta.is_file(),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
                Err(source) => return Err(io_error(&json, source)),
            };
            if !landed {
                tracing::info!(base, path = %dir.display(), "回滚：删掉没复制完的基底版本目录");
                remove_tree(&dir)?;
            }
        }
        Ok(())
    })
    .await
}

/// 目录里还有没有东西；不在或空着为没有，空着的顺手删掉。
pub(super) async fn has_entries(dir: &Path) -> Result<bool> {
    let mut read = match tokio::fs::read_dir(dir).await {
        Ok(read) => read,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(source) => return Err(io_error(dir, source)),
    };
    if read
        .next_entry()
        .await
        .map_err(|source| io_error(dir, source))?
        .is_some()
    {
        return Ok(true);
    }
    drop(read);
    remove_empty_dir(dir).await?;
    Ok(false)
}

/// 删一个空目录；不在算成功，不空照实报错。
pub(super) async fn remove_empty_dir(dir: &Path) -> Result<()> {
    match tokio::fs::remove_dir(dir).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(io_error(dir, source)),
    }
}

/// 两边游戏目录里的 `.petalfall/moving` 空了就删掉。只删空目录：别的移动可能正在里面放东西。删不掉只记日志，空
/// 目录不碍事。
pub(super) async fn prune_moving_dirs(journal: &MoveJournal) {
    let parents = journal
        .staging_dir
        .iter()
        .chain(std::iter::once(&journal.old_dir))
        .filter_map(|dir| dir.parent());
    for dir in parents {
        match tokio::fs::remove_dir(dir).await {
            Ok(()) => {}
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::DirectoryNotEmpty
                ) => {}
            Err(err) => {
                tracing::warn!(path = %dir.display(), error = %err, "移动用的空目录删不掉");
            }
        }
    }
}

// ---- 启动收尾 ----

/// 一份日志涉及的几处位置此刻在不在。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Disk {
    /// 原位置 `<源>/versions/<id>`。提交之后它在，就是原游戏目录里有了同名的新实例（或改名没落盘）。
    pub(super) source: bool,
    /// 目标位置 `<目标>/versions/<id>`。
    pub(super) target: bool,
    /// 跨卷时原件提交中改名到的位置（旧目录里的 `instance/`）。
    pub(super) old: bool,
    /// 跨卷时暂存里的实例副本。
    pub(super) staged: bool,
    /// 目标游戏目录本身。
    pub(super) target_root: bool,
}

/// 按日志与盘面得出的收尾办法。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Verdict {
    /// 已经提交：补做记录迁移与清理。
    Finish,
    /// 已经提交、目标里却没有，只剩校验过的暂存副本：改名到目标，再补做记录迁移与清理。
    RollForward,
    /// 原件停在旧目录：改回原位，原备份也改回去，再删暂存。
    RenameBack,
    /// 原件在原位（或没有我们的东西可保）：原备份改回原位，删暂存。
    Discard,
    /// 盘面与日志对不上，动哪边都可能删掉唯一的一份：不动，留给玩家。
    Stuck(&'static str),
}

/// 收尾办法。原则：原件或它唯一的副本绝不删；能确认提交过才补完，否则回滚；复制阶段的暂存没校验过，绝不往前补完。
pub(super) fn judge(stage: MoveStage, same_volume: bool, disk: Disk) -> Verdict {
    let verdict = if same_volume {
        judge_same_volume(stage, disk)
    } else {
        judge_cross_volume(stage, disk)
    };
    // 目标游戏目录整个不在了（被删了，盘还在）：补完会在原处重新建出它（并备份、改依赖版本记录都要建目录），把
    // 记录迁进一个已经没有的地方。只剩清理的不受影响：清理只删两边以 token 命名的中间目录。
    if !disk.target_root
        && stage != MoveStage::Settled
        && matches!(verdict, Verdict::Finish | Verdict::RollForward)
    {
        return Verdict::Stuck("日志说已提交，可目标游戏目录已经不在了");
    }
    verdict
}

pub(super) fn judge_same_volume(stage: MoveStage, disk: Disk) -> Verdict {
    use MoveStage::{Committed, Committing, Copying, Settled};
    // 同卷的提交是一次改名，要么在原位要么在目标。
    match stage {
        // 实例在原位、不在目标：可能是改名没落盘，那原位置的就是它本身，补完会把它的备份并去目标；也可能是目标里的
        // 被删了、原目录里又建了同名的新实例。分不清，不动。
        Committed if !disk.target && disk.source => {
            Verdict::Stuck("日志说已提交，可目标里没有这个实例，原位置却有")
        }
        Committed | Settled => Verdict::Finish,
        Committing if disk.target && !disk.source => Verdict::Finish,
        // 改名成了、「已提交」还没写上就被杀，之后原目录里又建出同名的新实例；也可能是改名前目标里先冒出了同名目录。
        // 两边都在，分不清哪份是原件：回滚会把收起的备份改名给原位置那份，再删日志，目标里那份就没人认领了。
        Committing if disk.target && disk.source => {
            Verdict::Stuck("日志停在提交中，原位置和目标里都有这个实例")
        }
        Copying | Committing => Verdict::Discard,
    }
}

pub(super) fn judge_cross_volume(stage: MoveStage, disk: Disk) -> Verdict {
    use MoveStage::{Committed, Committing, Copying, Settled};
    match stage {
        // 「已提交」写在两步改名都成了之后，暂存副本是校验过的：目标里没有、暂存里还有，是第二步改名没落盘（两边不在
        // 一个卷上，各自落盘），补做这一步。原件在不在旧目录都一样：原件要等目标刷到盘上才删。
        Committed | Settled if !disk.target && disk.staged => Verdict::RollForward,
        Committed | Settled if !disk.target && disk.old => {
            Verdict::Stuck("日志说已提交，可目标里没有这个实例，原件的旧目录还在")
        }
        // 第二步改名成了，暂存里的副本就成了目标里的实例，两处不会都在。都在，是这一步没落盘（断电、拔盘），目标里那个
        // 是之后才建出来的同名实例（导入、改名都不看移动日志）：补完会删掉旧目录里的原件与暂存里的副本，两份都不剩，
        // 备份与游玩记录还会并给那个同名实例。
        Committed | Settled if disk.target && disk.staged => {
            Verdict::Stuck("日志说已提交，可目标里和暂存里都有这个实例")
        }
        Committed | Settled => Verdict::Finish,
        Committing if disk.target && !disk.staged && !disk.source => Verdict::Finish,
        // 「提交中」写在校验通过之后，暂存副本是校验过的。
        Committing if !disk.target && disk.staged && !disk.source && !disk.old => {
            Verdict::RollForward
        }
        Copying | Committing if disk.old && !disk.source => Verdict::RenameBack,
        Copying | Committing if disk.old => Verdict::Stuck("原位置和旧目录里都有这个实例"),
        Copying | Committing if !disk.source && disk.staged => {
            Verdict::Stuck("原位置和旧目录里都没有这个实例，只剩暂存里的副本")
        }
        Copying | Committing => Verdict::Discard,
    }
}

/// 限时判断一个游戏目录此刻看不看得清：它在，或者它不在而最近的已存在上级在（目录被删了，盘还在），都算看得清，
/// 交给判定表按「那里什么都没有」处理；一路往上都访问不到（盘拔了、网络断了）或超时，才算不可达。
pub(super) async fn probe_reachable(path: &Path) -> bool {
    let owned = path.to_path_buf();
    let probe = tokio::task::spawn_blocking(move || {
        for dir in owned.ancestors() {
            match std::fs::metadata(dir) {
                Ok(_) => return true,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return false,
            }
        }
        false
    });
    match tokio::time::timeout(DIR_PROBE_TIMEOUT, probe).await {
        Ok(Ok(reachable)) => reachable,
        Ok(Err(join)) => {
            tracing::warn!(path = %path.display(), error = %join, "目录探测线程异常结束，按不可达处理");
            false
        }
        Err(_) => {
            tracing::info!(path = %path.display(), "目录探测超时，按不可达处理");
            false
        }
    }
}

impl Petalfall {
    pub(super) async fn recover_move(&self, journal: MoveJournal, env: &MoveEnv) -> MoveRecovery {
        let id = journal.id.clone();
        for dir in [&journal.source_game_dir, &journal.target_game_dir] {
            if !probe_reachable(dir).await {
                tracing::info!(id, path = %dir.display(), "中断的移动涉及的目录访问不到，下次启动再收尾");
                return MoveRecovery::Deferred {
                    id,
                    reason: format!("{} 现在访问不到", dir.display()),
                };
            }
        }
        match self.resume_move(journal, env).await {
            Ok(recovery) => recovery,
            Err(err) => {
                let reason = error_with_causes(&err);
                tracing::error!(id, %reason, "中断的移动没能收尾，日志留着下次启动再试");
                MoveRecovery::Deferred { id, reason }
            }
        }
    }

    pub(super) async fn resume_move(
        &self,
        journal: MoveJournal,
        env: &MoveEnv,
    ) -> Result<MoveRecovery> {
        let original = journal.source_game_dir.join(VERSIONS_DIR).join(&journal.id);
        let dest = journal.target_game_dir.join(VERSIONS_DIR).join(&journal.id);
        let staged = journal.staged_instance();
        let old = (!journal.same_volume).then(|| journal.old_instance());
        let disk = Disk {
            source: path_exists(&original).await?,
            target: path_exists(&dest).await?,
            old: match &old {
                Some(old) => path_exists(old).await?,
                None => false,
            },
            staged: match &staged {
                Some(staged) => path_exists(staged).await?,
                None => false,
            },
            target_root: path_exists(&journal.target_game_dir).await?,
        };
        let verdict = judge(journal.stage, journal.same_volume, disk);
        tracing::info!(id = %journal.id, stage = ?journal.stage, config_done = journal.config_done, ?disk, ?verdict, "收尾中断的移动");
        let rolled_back = |journal: &MoveJournal| MoveRecovery::RolledBack {
            id: journal.id.clone(),
            source_game_dir: journal.source_game_dir.clone(),
            target_game_dir: journal.target_game_dir.clone(),
        };
        match verdict {
            Verdict::Finish | Verdict::RollForward => {
                if verdict == Verdict::RollForward {
                    let staged = staged.expect("跨卷日志带暂存目录");
                    blocking(move || rename_no_replace(&staged, &dest)).await?;
                }
                let config_done = journal.config_done;
                // 提交之后原位置又有了同名目录：那是原游戏目录里的同名新实例，按 id 动原目录的事一概不做。
                let settlement = self.settle(journal, env, disk.source).await;
                if !config_done {
                    return Ok(MoveRecovery::Completed(settlement.outcome));
                }
                // 调用方早已确认、配置当时改过：这次只补完记录与清理，不能再交出 Completed 让调用方重改一遍。
                let outcome = settlement.outcome;
                if outcome.follow_ups.is_empty() && settlement.unfinished.is_empty() {
                    return Ok(MoveRecovery::Settled {
                        id: outcome.id,
                        source_game_dir: outcome.source_game_dir,
                        target_game_dir: outcome.target_game_dir,
                    });
                }
                let left: Vec<String> = outcome
                    .follow_ups
                    .iter()
                    .map(|follow_up| match follow_up {
                        MoveFollowUp::Cleanup { path, reason } => {
                            format!("{}（{reason}）", path.display())
                        }
                        MoveFollowUp::PlayRecords(reason) | MoveFollowUp::WorldBackups(reason) => {
                            reason.to_string()
                        }
                        MoveFollowUp::BaseRecord(reason) => {
                            format!("目标的依赖版本记录里还记着它：{reason}")
                        }
                    })
                    .chain(settlement.unfinished)
                    .collect();
                Ok(MoveRecovery::Deferred {
                    id: outcome.id,
                    reason: format!("上次移动还有没收完的：{}", left.join("；")),
                })
            }
            Verdict::RenameBack => {
                let old = old.expect("只有跨卷日志判出改回原位");
                blocking(move || rename_no_replace(&old, &original)).await?;
                self.discard(&journal).await?;
                Ok(rolled_back(&journal))
            }
            Verdict::Discard => {
                self.discard(&journal).await?;
                Ok(rolled_back(&journal))
            }
            Verdict::Stuck(why) => Ok(MoveRecovery::Deferred {
                id: journal.id.clone(),
                reason: format!(
                    "{why}，没有动它：原位置 {}，目标 {}，旧目录 {}，暂存 {}",
                    original.display(),
                    dest.display(),
                    journal.old_dir.display(),
                    staged.map_or_else(|| "无".to_owned(), |path| path.display().to_string()),
                ),
            }),
        }
    }
}
