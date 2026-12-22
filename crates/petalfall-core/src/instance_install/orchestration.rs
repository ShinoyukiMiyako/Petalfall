use super::*;

impl Petalfall {
    /// 校验名称，原子地建出实例目录并写下未完成标记，返回写下的标记（结局时原样交回
    /// [`Petalfall::settle_instance_marker`]）。目录已经存在（含并发新建的同名实例）报重名。
    ///
    /// 建任何东西之前先以「使用」方式核对当前游戏目录的数据格式记号：目录被更新的落樱用过、记号读不懂时报错，
    /// 什么都不建。
    pub async fn create_instance_dir(
        &self,
        name: &str,
        request: &InstanceRequest,
    ) -> Result<IncompleteMarker> {
        request.validate()?;
        let checked = self.guard_game_dir(GuardMode::Use).await?;
        self.check_new_instance_name(name).await?;
        let dir = self.instance_dir(name)?;
        let versions = self.layout().versions_dir();
        tokio::fs::create_dir_all(&versions)
            .await
            .map_err(|source| petalfall_base::Error::Io {
                path: versions,
                source,
            })?;
        // 游戏目录是上一步才建出来的：开头核对时它还不在，记号没处写，现在补上。放在建实例目录之前，记号写不进去
        // 时还没有任何实例数据落下。
        if checked == GameDirCheck::Absent {
            self.guard_game_dir(GuardMode::Use).await?;
        }
        match tokio::fs::create_dir(&dir).await {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                return Err(InstanceError::InvalidName {
                    name: name.to_owned(),
                    violation: NameViolation::Duplicate,
                }
                .into());
            }
            Err(source) => return Err(petalfall_base::Error::Io { path: dir, source }.into()),
        }
        // 名字下还留着的记录属于在启动器之外被删掉的同名旧实例，不清掉的话新实例一建出来就带着它的时长。
        // 放在目录建成之后：撞名时那份记录是现有实例的。清不掉不拦新建，改动已记下待补，在这个实例的
        // 第一局记下之前一定先补上。
        if let Err(err) = self.forget_play_records(name).await {
            tracing::warn!(name, error = %err, "清掉同名旧实例的游玩记录失败，已记下待补");
        }
        let marker = IncompleteMarker::pending(
            IncompleteKind::Install {
                spec: request.spec(),
            },
            now_millis(),
        );
        MarkerStore::for_version_dir(&dir).save(&marker).await?;
        tracing::info!(name, mc = %request.mc_version, loader = ?request.loader, "新建实例：目录已建好");
        Ok(marker)
    }

    /// 在已建好的实例目录 `versions/<id>/` 里安装 `request` 描述的版本。
    ///
    /// 动手之前先以「使用」方式核对当前游戏目录的数据格式记号：目录被更新的落樱用过、记号读不懂时报错，不下载、
    /// 不写任何文件。
    pub async fn install_instance(
        &self,
        id: &str,
        request: &InstanceRequest,
        events: Option<&EventSink>,
    ) -> Result<InstanceInstallOutcome> {
        let announcer = PhaseAnnouncer::new(events, install_plan(request));
        self.install_instance_reporting(id, request, events, &announcer)
            .await
    }

    /// [`install_instance`](Self::install_instance) 的本体，步骤经调用方给的 `announcer` 报：安装只是一份更长的
    /// 任务里的几步时（升级游戏版本前后还有备份存档、更新 Mod），整个任务共用一张步骤表。`announcer` 的表里
    /// 必须含 [`install_plan`] 排出的各步。
    pub(crate) async fn install_instance_reporting(
        &self,
        id: &str,
        request: &InstanceRequest,
        events: Option<&EventSink>,
        announcer: &PhaseAnnouncer,
    ) -> Result<InstanceInstallOutcome> {
        request.validate()?;
        // 不看是不是「目录不在」：实例目录在，游戏目录就在；不在时下一步就报实例不存在。新建出来的游戏目录由
        // create_instance_dir 补记号。
        self.guard_game_dir(GuardMode::Use).await?;
        let dir = self.existing_instance_dir(id).await?;
        announcer.enter(InstallPhase::Metadata);
        self.prepare_sources().await?;
        let layout = self.layout();
        let meta_pool = self.download_pool_reporting(events);
        let policy = self.retry_policy();
        let http = self.http();
        let meta_cx = make_context(
            &http,
            &meta_pool,
            &layout,
            self.runtime(),
            &policy,
            self.cancel_token(),
        );
        let mc = request.mc_version.as_str();

        emit(events, CoreEvent::stage(format!("查找原版 {mc}")));
        let vanilla_installer = VanillaInstaller::new(meta_cx)
            .with_manifest_url(self.manifest_url())
            .with_sources(self.source_plan(self.config().version_list_source));
        let staged = dir.join(PETALFALL_META_DIR).join(STAGED_VANILLA_JSON);
        // 先认出这个版本：清单里没有的话，加载器的信息也不必去取。
        let entry = vanilla_installer.find_entry(mc).await?;
        let vanilla_json = async {
            Ok::<_, CoreError>(
                vanilla_installer
                    .download_version_json(&entry, &staged)
                    .await?,
            )
        };
        // Fabric / Quilt 的 profile 不依赖原版 JSON，与它同时取。
        let loader_profile = async {
            let Some(choice @ (LoaderChoice::Fabric | LoaderChoice::Quilt)) = request.loader else {
                return Ok::<_, CoreError>(None);
            };
            let (flavor, base) = match choice {
                LoaderChoice::Fabric => (LoaderFlavor::Fabric, self.fabric_base()),
                _ => (LoaderFlavor::Quilt, self.quilt_base()),
            };
            emit(
                events,
                CoreEvent::stage(format!("获取 {} 加载器信息", choice.display_name())),
            );
            let (_, profile, version) = LoaderInstaller::with_flavor(meta_cx, flavor)
                .with_base_url(base)
                .with_sources(self.source_plan(self.config().version_list_source))
                .fetch_profile(mc, request.loader_version.as_deref())
                .await?;
            Ok(Some((choice, profile, version)))
        };
        // 几路的状态机都很大，装箱放到堆上：整个安装的 future 在调用方的栈上，嵌着它们会把栈撑爆。
        let (vanilla, loader_profile) =
            Box::pin(async { tokio::try_join!(vanilla_json, loader_profile) }).await?;
        let manual = self.http_manual();
        // OptiFine 先在列表里认出要装的这一版：列表里没有、与所选加载器版本合不来时，不必先下完整套游戏文件才失败。
        let optifine = match &request.optifine {
            None => None,
            Some(edition) => {
                emit(events, CoreEvent::stage(format!("查找 OptiFine {edition}")));
                let build = OptiFineInstaller::new(meta_cx, &manual)
                    .with_base_url(self.optifine_base())
                    .find_build(mc, edition)
                    .await?;
                if let (Some(choice), Some(version)) = (request.loader, &request.loader_version)
                    && build.forge.fit(choice.kind(), version) != LoaderFit::Fits
                {
                    return Err(petalfall_install::Error::OptiFineLoaderIncompatible {
                        edition: edition.clone(),
                        loader: choice.display_name(),
                        loader_version: version.clone(),
                    }
                    .into());
                }
                Some(build)
            }
        };

        let major = vanilla
            .java_version
            .as_ref()
            .map_or(LEGACY_JAVA_MAJOR, |java| java.major_version);
        let base = merge_for_instance(id, &vanilla, None)?;
        let loader = match (&loader_profile, request.loader) {
            (Some((choice, _, version)), _) => Some(InstalledLoader {
                choice: *choice,
                version: version.clone(),
            }),
            (None, Some(choice @ (LoaderChoice::Forge | LoaderChoice::NeoForge))) => {
                Some(InstalledLoader {
                    choice,
                    version: request
                        .loader_version
                        .clone()
                        .expect("validate 已保证 Forge / NeoForge 带版本号"),
                })
            }
            _ => None,
        };
        // 记实际装上的版本：Fabric / Quilt 没指定版本时装的是当时的推荐版，日后修复时推荐版可能已经变了。
        // 默认设置不记：重装时实例里已经有玩家自己的设置。与 Forge、NeoForge 一起装的 OptiFine 不记：它是 mods 里的
        // 一个 Mod，玩家删掉以后，照记录重装不该把它放回来。
        let record = InstallSpec {
            mc_version: request.mc_version.clone(),
            loader: request.loader.map(|choice| choice.key().to_owned()),
            loader_version: loader.as_ref().map(|l| l.version.clone()),
            use_template: false,
            optifine: request
                .optifine
                .clone()
                .filter(|_| request.loader.is_none()),
        };

        // 游戏本体、加载器、Java 与 OptiFine 文件合用一份名额同时下，界面上合成「下载」一步；一路失败另一路停下收尾。
        let (merged, placed, downloaded) = {
            let grouped = self.group_downloads(events);
            let petalfall = grouped.petalfall();
            let report_phase = |phase| announcer.enter(phase);
            let stage = grouped.stage(Some(&report_phase));
            let stage_phase = |phase| stage.enter(phase);
            let pool = petalfall.download_pool();
            let cx = make_context(
                &http,
                &pool,
                &layout,
                self.runtime(),
                &policy,
                Some(grouped.stop()),
            )
            .with_phases(Some(&stage_phase));
            match (request.loader, &optifine) {
                (Some(choice @ (LoaderChoice::Forge | LoaderChoice::NeoForge)), _) => {
                    let version = request
                        .loader_version
                        .as_deref()
                        .expect("validate 已保证 Forge / NeoForge 带版本号");
                    let url = match choice {
                        LoaderChoice::Forge => forge_installer_url(mc, version),
                        _ => neoforge_installer_url(version),
                    };
                    emit(
                        events,
                        CoreEvent::stage(format!(
                            "补全原版 {mc} 的文件，同时下载 {} 安装器：{url}",
                            choice.display_name()
                        )),
                    );
                    // 有的老安装器处理器要从客户端 jar 旁边的版本 JSON 里读原版的库清单，实例自己的那份要到装完才合并
                    // 落盘，在的话也给不了处理器：先换成原版的。守卫活到下面写好合并结果才放下，中途失败、任务被丢弃
                    // 或 panic 都会还原。进程被硬杀时留下原版那份，未完成标记里记着这次要装的内容（新建由
                    // create_instance_dir、重装由 begin_repair / begin_loader_reinstall 在这之前写下），补全照它重装。
                    let placed = place_json_for_processors(&layout, &base)?;
                    let sources = self.source_plan(self.config().download_source);
                    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
                    let vanilla_hold = stage.hold();
                    let forge_hold = stage.hold();
                    let vanilla_files = async {
                        let _hold = vanilla_hold;
                        Ok::<_, CoreError>(
                            ensure_complete_signalling(cx, &base, id, Some(ready_tx)).await?,
                        )
                    };
                    let forge = async {
                        let (downloads, (found, java)) = {
                            let _hold = forge_hold;
                            let installer = async {
                                Ok::<_, CoreError>(download_forge(cx, Some(&sources), &url).await?)
                            };
                            petalfall_download::join_or_stop(
                                grouped.stop(),
                                CoreError::is_cancelled,
                                installer,
                                petalfall.resolve_java(major, events),
                            )
                            .await?
                        };
                        // 处理器读客户端 jar、库与 natives，不读资源：这几样就绪就开跑，不等资源下完。没等到说明补全原版
                        // 那一路失败了，交回取消，让它的真错误报出去。
                        if ready_rx.await.is_err() {
                            return Err(CoreError::Download(petalfall_download::Error::Cancelled));
                        }
                        // 同一时刻只装一个 Forge / NeoForge。处理器不看下载池的令牌，取消看的是上下文上挂的那个：
                        // 取消时正在跑的处理器要被结束，不能等宽限期满被丢下。
                        let turn = ForgeTurn::acquire(&cx).await?;
                        let java_major = found.first().map(|picked| picked.version.major);
                        Ok(petalfall
                            .forge_installer(cx, major, java, java_major, events)
                            .with_turn(turn)
                            .finish_for_instance(downloads, id)
                            .await?)
                    };
                    let (_, (embedded, summary)) = Box::pin(petalfall_download::join_or_stop(
                        grouped.stop(),
                        CoreError::is_cancelled,
                        vanilla_files,
                        forge,
                    ))
                    .await?;
                    emit(
                        events,
                        CoreEvent::stage(format!(
                            "{} 安装器执行完成：库 {} / 处理器 {}",
                            choice.display_name(),
                            summary.libraries,
                            summary.processors
                        )),
                    );
                    (
                        merge_for_instance(id, &vanilla, Some(&embedded))?,
                        Some(placed),
                        None,
                    )
                }
                (None, Some(build)) => {
                    // 下到实例自己的元数据目录，重试时校验通过的旧文件直接复用。不放共用的缓存目录：两个实例同时装
                    // 同一版时，先装完的会把后一个还要读的那份删掉。
                    let jar = dir.join(PETALFALL_META_DIR).join(&build.file_name);
                    emit(
                        events,
                        CoreEvent::stage(format!(
                            "补全原版 {mc} 的文件，同时下载 OptiFine：{}",
                            build.file_name
                        )),
                    );
                    let optifine_installer =
                        OptiFineInstaller::new(cx, &manual).with_base_url(self.optifine_base());
                    let (vanilla_hold, file_hold, java_hold) =
                        (stage.hold(), stage.hold(), stage.hold());
                    // 补丁程序以实例目录里的游戏本体为底，原版要补齐。
                    let vanilla_files = async {
                        let _hold = vanilla_hold;
                        Ok::<_, CoreError>(ensure_complete(cx, &base, id).await?)
                    };
                    let file = async {
                        let _hold = file_hold;
                        Ok::<_, CoreError>(optifine_installer.download(build, &jar).await?)
                    };
                    let java = async {
                        let _hold = java_hold;
                        petalfall.resolve_java(major, events).await
                    };
                    let (_, (jar_version, (_, java))) = Box::pin(petalfall_download::join_or_stop(
                        grouped.stop(),
                        CoreError::is_cancelled,
                        vanilla_files,
                        petalfall_download::join_or_stop(
                            grouped.stop(),
                            CoreError::is_cancelled,
                            file,
                            java,
                        ),
                    ))
                    .await?;
                    emit(events, CoreEvent::stage("运行 OptiFine 补丁程序"));
                    let profile = optifine_installer
                        .install_standalone(
                            &java,
                            &vanilla,
                            &layout.version_jar(id),
                            &jar,
                            &jar_version,
                        )
                        .await?;
                    discard_optifine_jar(&jar).await;
                    (
                        merge_for_instance(id, &vanilla, Some(&profile))?,
                        None,
                        None,
                    )
                }
                _ => {
                    let merged = match &loader_profile {
                        Some((_, profile, _)) => merge_for_instance(id, &vanilla, Some(profile))?,
                        None => base.clone(),
                    };
                    write_instance_json(&layout, &merged).await?;
                    InstallRecordStore::for_version_dir(&dir)
                        .save(&record)
                        .await?;
                    let hold = stage.hold();
                    emit(events, CoreEvent::stage("补全库、资源与 natives"));
                    let report = Box::pin(ensure_complete(cx, &merged, id)).await?;
                    drop(hold);
                    (merged, None, Some(report))
                }
            }
        };

        let report = match downloaded {
            Some(report) => report,
            None => {
                write_instance_json(&layout, &merged).await?;
                if let Some(placed) = placed {
                    // 合并结果已经盖掉了给处理器换上的那份。
                    placed.keep();
                }
                InstallRecordStore::for_version_dir(&dir)
                    .save(&record)
                    .await?;
                // Forge / NeoForge 与单独安装的 OptiFine，原版文件与加载器的库在这之前都已下好，这一遍照合并后的版本
                // JSON 再核一遍，合成「校验」一步报。
                announcer.enter(InstallPhase::Verify);
                emit(events, CoreEvent::stage("补全库、资源与 natives"));
                // 库与资源是两批同时核的，合成一组才只报一份进度。
                let grouped = self.group_downloads(events);
                let pool = grouped.petalfall().download_pool();
                let cx = make_context(
                    &http,
                    &pool,
                    &layout,
                    self.runtime(),
                    &policy,
                    Some(grouped.stop()),
                );
                Box::pin(ensure_complete(cx, &merged, id)).await?
            }
        };
        // 与 Forge、NeoForge 一起安装：它们从 mods 目录加载 OptiFine，原样放进去。mods 在哪要看实例隔离不隔离，版本
        // JSON 写好之后才定得下来。
        if let (Some(LoaderChoice::Forge | LoaderChoice::NeoForge), Some(build)) =
            (request.loader, &optifine)
        {
            announcer.enter(InstallPhase::OptiFineDownload);
            let mods = self.resolve_working_dir(id).await?.working_dir.join("mods");
            emit(
                events,
                CoreEvent::stage(format!("将 OptiFine 放入 {}", mods.display())),
            );
            OptiFineInstaller::new(meta_cx, &manual)
                .with_base_url(self.optifine_base())
                .download(build, &mods.join(&build.file_name))
                .await?;
        }
        tokio::fs::remove_file(&staged)
            .await
            .map_err(|source| petalfall_base::Error::Io {
                path: staged.clone(),
                source,
            })?;
        // 放在版本 JSON 写好之后：要不要套看实例隔离不隔离，而隔离取决于版本类型（正式版还是快照），
        // 建目录那一刻还读不到。仍然在第一次启动之前，游戏还没来得及写出自己的默认设置。套失败让安装
        // 失败：重试经补全重装时会再套一次，标记里记着这次请求了套用。
        let template = if request.use_template {
            announcer.enter(InstallPhase::Template);
            let outcome = self.apply_template(id).await?;
            emit(events, CoreEvent::stage(template_stage(&outcome)));
            Some(outcome)
        } else {
            None
        };
        // 报乱了步骤的安装照失败处理：调用方据此把未完成标记记成失败，下次补全照标记重装。
        announcer.check()?;
        emit(
            events,
            CoreEvent::stage(format!(
                "实例 {id} 安装完成：库 {} / 资源 {} / natives {}",
                report.libraries, report.assets, report.natives
            )),
        );
        Ok(InstanceInstallOutcome {
            id: id.to_owned(),
            mc_version: request.mc_version.clone(),
            loader,
            libraries: report.libraries,
            assets: report.assets,
            missing_assets: report.missing_assets,
            natives: report.natives,
            template,
        })
    }

    /// 丢掉一个新建到一半的实例目录（新建被取消时）。目录已经不在不算错。
    ///
    /// 动手之前先以「使用」方式核对当前游戏目录的数据格式记号：目录被更新的落樱用过、记号读不懂时报错，什么都不删。
    pub async fn abandon_instance(&self, id: &str) -> Result<()> {
        self.guard_game_dir(GuardMode::Use).await?;
        let dir = self.instance_dir(id)?;
        match tokio::fs::remove_dir_all(&dir).await {
            Ok(()) => {
                tracing::info!(id, "新建被取消，实例目录已删除");
                Ok(())
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(petalfall_base::Error::Io { path: dir, source }.into()),
        }
    }

    /// 把长任务的结局写进未完成标记。`marker` 是开始时写下的那份。
    ///
    /// 动手之前先以「使用」方式核对当前游戏目录的数据格式记号：目录被更新的落樱用过、记号读不懂时报错，标记不动。
    pub async fn settle_instance_marker(
        &self,
        id: &str,
        marker: IncompleteMarker,
        settlement: MarkerSettlement,
    ) -> Result<()> {
        self.guard_game_dir(GuardMode::Use).await?;
        let store = MarkerStore::for_version_dir(&self.instance_dir(id)?);
        let settled = match settlement {
            MarkerSettlement::Succeeded => return Ok(store.clear().await?),
            MarkerSettlement::Failed(error) => IncompleteMarker {
                outcome: IncompleteOutcome::Failed,
                error: Some(error),
                ..marker
            },
            MarkerSettlement::Cancelled => IncompleteMarker {
                outcome: IncompleteOutcome::Cancelled,
                error: None,
                ..marker
            },
        };
        store.save(&settled).await?;
        Ok(())
    }
}

/// 新建要走的各步。游戏本体、加载器、Java 与 OptiFine 文件同时下，合成「下载」一步。Forge / NeoForge 的处理器在
/// 客户端 jar、库与 natives 就绪后就排队开跑，加载器装好后照合并后的版本 JSON 再补一遍，这一遍合成「校验」一步报。
/// 单独安装 OptiFine 的补丁程序以游戏本体为底，下载都完了才跑；与 Forge、NeoForge 一起安装的 OptiFine 在校验之后放进
/// mods。
pub(crate) fn install_plan(request: &InstanceRequest) -> Vec<InstallPhase> {
    use InstallPhase::*;
    let mut plan = vec![Metadata, Downloads];
    match request.loader {
        None if request.optifine.is_some() => plan.extend([OptiFinePatch, Verify]),
        None | Some(LoaderChoice::Fabric | LoaderChoice::Quilt) => {}
        Some(LoaderChoice::Forge | LoaderChoice::NeoForge) => {
            plan.extend([LoaderQueue, LoaderProcessors, Verify]);
        }
    }
    if request.loader.is_some() && request.optifine.is_some() {
        plan.push(OptiFineDownload);
    }
    if request.use_template {
        plan.push(Template);
    }
    plan
}

/// 补丁打完，OptiFine 文件就用不上了。删不掉不影响安装结果，只记日志。
pub(super) async fn discard_optifine_jar(jar: &Path) {
    if let Err(err) = tokio::fs::remove_file(jar).await {
        tracing::warn!(path = %jar.display(), %err, "删除已用完的 OptiFine 文件失败");
    }
}

/// 按开工时排定的步骤表报步骤。报来的步骤不在表里、比上一步靠前或报了两遍，说明表排错了，是程序缺陷：前端
/// 拿到这样的下标只会算出倒退的进度。测试与 debug 构建当场崩，排错的表混不过测试；正式构建不为一条进度崩掉
/// 整个启动器，记 error 日志、这一步与之后的步骤都不再报，任务交出结果之前经 [`check`](Self::check) 以内部
/// 错误失败。
///
/// 开工时还排不准的任务（导入整合包读到包之前不知道加载器与有没有远程文件）先按已知情况排一份，读清楚后经
/// [`revise`](Self::revise) 改写还没报到的步骤，再经 [`resume`](Self::resume) 接着报。
///
/// 事件出口自己拿一份，不借用：导出整合包与恢复存档有的步骤是在阻塞线程里进入的（写完最后一个文件转校验、
/// 校验通过转解压），播报器要能放进 `Arc` 带过去。
pub(crate) struct PhaseAnnouncer {
    pub(super) events: Option<EventSink>,
    pub(super) plan: Vec<InstallPhase>,
    /// 下一步最小的合法下标。
    pub(super) next: AtomicUsize,
    /// 第一次违约的说明。之后的违约都是它的连带，不再记。
    pub(super) broken: OnceLock<String>,
    /// 违约时当场崩：测试与 debug 构建为真，正式构建为假。
    pub(super) strict: bool,
}

/// 报到一半的步骤表与下一步最小的合法下标：改写步骤表之后交给 [`PhaseAnnouncer::resume`] 接着报。
#[derive(Debug, Clone)]
pub(crate) struct PhaseCursor {
    pub(super) plan: Vec<InstallPhase>,
    pub(super) next: usize,
    /// 改写之前或改写时违约过：接着报的播报器照样交出那次的错误。
    pub(super) broken: Option<String>,
}

impl PhaseAnnouncer {
    pub(crate) fn new(events: Option<&EventSink>, plan: Vec<InstallPhase>) -> Self {
        Self::resume(
            events,
            PhaseCursor {
                plan,
                next: 0,
                broken: None,
            },
        )
    }

    /// 接着 `cursor` 报：已经报过的步骤不能再报，下标照旧只许变大。
    pub(crate) fn resume(events: Option<&EventSink>, cursor: PhaseCursor) -> Self {
        Self {
            events: events.cloned(),
            plan: cursor.plan,
            next: AtomicUsize::new(cursor.next),
            broken: cursor.broken.map_or_else(OnceLock::new, OnceLock::from),
            strict: cfg!(any(test, debug_assertions)),
        }
    }

    /// 按正式构建的方式处理违约（不崩），测的就是正式构建里那条路。
    #[cfg(test)]
    pub(super) fn lenient(mut self) -> Self {
        self.strict = false;
        self
    }

    /// 把还没报到的步骤改写成 `plan`。自己不发事件，下一次 [`enter`](Self::enter) 发出的事件带新表。
    ///
    /// 已经报过的步骤（前端据此算过进度、画过「第几步」）必须原样留在新表的同一位置，否则前端拿到的是一份
    /// 前后对不上的表：新表的前 `next` 项与旧表不同就是违约，按类型文档处理，违约随返回的游标带下去。
    pub(crate) fn revise(self, plan: Vec<InstallPhase>) -> PhaseCursor {
        let next = self.next.load(Ordering::Relaxed);
        if self.broken.get().is_none() && plan.get(..next) != self.plan.get(..next) {
            self.violate(format!(
                "改写步骤表动了已经报过的前 {next} 步：旧表 {:?}，新表 {plan:?}",
                self.plan
            ));
        }
        PhaseCursor {
            plan,
            next,
            broken: self.broken.into_inner(),
        }
    }

    /// 这次的表里有没有 `phase`。可有可无的步骤报不报照这个判断，不再读一遍排表时读过的状态：那份状态在
    /// 排表之后可能变了，再读会报出表外的步骤。
    pub(crate) fn plans(&self, phase: InstallPhase) -> bool {
        self.plan.contains(&phase)
    }

    /// 不返回结果：安装链路经没有返回值的回调报步骤。违约由 [`check`](Self::check) 交出。
    pub(crate) fn enter(&self, phase: InstallPhase) {
        // 违约过之后表已经对不上，再报只会让前端算出更乱的进度。
        if self.broken.get().is_some() {
            return;
        }
        let Some(index) = self.plan.iter().position(|p| *p == phase) else {
            self.violate(format!(
                "步骤 {phase:?} 不在这次的步骤表 {:?} 里",
                self.plan
            ));
            return;
        };
        let floor = self.next.swap(index + 1, Ordering::Relaxed);
        // 两种违约分开报：一眼分得清是把刚报过的一步又报了一遍，还是退回了更早的一步。
        if index + 1 == floor {
            self.violate(format!(
                "步骤 {phase:?} 报了两遍：上一步报的就是它，步骤表 {:?}",
                self.plan
            ));
            return;
        }
        if index < floor {
            self.violate(format!(
                "步骤 {phase:?} 报在了它后面的步骤之后：步骤表 {:?}",
                self.plan
            ));
            return;
        }
        emit(
            self.events.as_ref(),
            CoreEvent::Phase {
                plan: self.plan.clone(),
                index,
            },
        );
    }

    /// 报步骤违约过就交出那次的内部错误。任务在交出结果之前调它：回调里的违约只有在这里才报得出来，不调的话
    /// 正式构建里违约的任务会带着报乱的进度显示成功。
    pub(crate) fn check(&self) -> Result<()> {
        match self.broken.get() {
            Some(violation) => Err(CoreError::PhaseOrder(violation.clone())),
            None => Ok(()),
        }
    }

    pub(super) fn violate(&self, violation: String) {
        tracing::error!(%violation, "报步骤违反了开工时排定的步骤表（程序缺陷）");
        if self.strict {
            panic!("{violation}");
        }
        self.broken.get_or_init(|| violation);
    }
}

/// 套默认设置这一步的进度文案。
pub(crate) fn template_stage(outcome: &TemplateOutcome) -> String {
    match outcome {
        TemplateOutcome::Applied {
            copied,
            kept,
            left_to_mods,
        } => {
            let mut untouched = Vec::new();
            if !kept.is_empty() {
                untouched.push(format!("保留已有的 {}", kept.join("、")));
            }
            if !left_to_mods.is_empty() {
                untouched.push(format!(
                    "{} 交由整合包中 Mod 的默认设置处理",
                    left_to_mods.join("、")
                ));
            }
            let untouched = untouched.join("；");
            if copied.is_empty() {
                format!("沿用默认设置：{untouched}")
            } else if untouched.is_empty() {
                format!("沿用默认设置：补充 {}", copied.join("、"))
            } else {
                format!("沿用默认设置：补充 {}（{untouched}）", copied.join("、"))
            }
        }
        TemplateOutcome::Skipped(reason) => format!("未沿用默认设置：{}", reason.describe()),
    }
}
