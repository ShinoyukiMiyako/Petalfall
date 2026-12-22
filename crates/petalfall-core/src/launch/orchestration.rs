//! 普通启动与试跑共用的阶段编排、进程拉起和会话交接。

use super::*;

/// 这一局的工作目录与会话日志落在哪。
#[derive(Debug, Clone, Copy)]
pub(super) enum Placement<'a> {
    /// 实例自己的：工作目录按隔离设置解析，会话日志进实例的日志轮换。
    Instance,
    /// 崩溃排查的副本：两个目录都由调用方给。试跑的日志若进实例的轮换，几轮下来就把玩家那一局的日志挤掉了。
    Trial {
        working_dir: &'a Path,
        logs_dir: &'a Path,
    },
}

impl Petalfall {
    /// 启动前解析工作目录，结果交给 [`LaunchRequest::resolved_isolation`]。读不出版本时报的码与启动本身读继承链时
    /// 相同：版本 JSON 不在报 [`CoreError::VersionNotInstalled`]，内容非法报 version_broken；不走
    /// [`resolve_working_dir`](Self::resolve_working_dir)，它对这两种情况报的是实例列表口径的 `Broken`，前端认不出
    /// 启动失败，不会重扫实例列表、也给不出修复入口。只读实例自己的 JSON，链上别的环由启动本身报出。
    pub async fn resolve_launch_working_dir(
        &self,
        version_id: &str,
    ) -> Result<ResolvedIsolation, LaunchFailed> {
        let versions_dir = self.game_dir().join(VERSIONS_DIR);
        let json = read_launch_target(&versions_dir, version_id).await?;
        let target = discovered(&versions_dir, version_id, json);
        let settings = self.version_settings(version_id).await?;
        Ok(self
            .resolve_working_dir_from(
                version_id,
                settings.isolation,
                target.has_mod_loader(),
                target.is_release(),
            )
            .await?)
    }

    /// 启动一个已安装版本，返回运行中的游戏。
    pub async fn launch(
        &self,
        request: LaunchRequest,
        events: &LaunchEventSink,
    ) -> Result<GameRun, LaunchFailed> {
        self.launch_inner(request, false, events, None, Placement::Instance)
            .await
    }

    /// 以离线方式进单人：这一局不续期、不校验，用账户上次登录时的档案名与 uuid、离线令牌进游戏，阶段
    /// 推进与普通启动相同。只在这个账户上一次启动因服务或网络故障没能验证时放行，由门面凭自己记下的
    /// 失败判定，不信调用方；不能放行时报 [`CoreError::OfflineFallbackRefused`]。
    pub async fn launch_offline_fallback(
        &self,
        request: LaunchRequest,
        events: &LaunchEventSink,
    ) -> Result<GameRun, LaunchFailed> {
        self.launch_inner(request, true, events, None, Placement::Instance)
            .await
    }

    /// 固定用某个 Java 启动。实例设置还没有 Java 字段，测试要绕开本机 Java 探测只能从这里指定。
    #[cfg(test)]
    pub(crate) async fn launch_with_java(
        &self,
        request: LaunchRequest,
        offline_fallback: bool,
        events: &LaunchEventSink,
        java: PathBuf,
    ) -> Result<GameRun, LaunchFailed> {
        self.launch_inner(
            request,
            offline_fallback,
            events,
            Some(JavaChoice::Path(java)),
            Placement::Instance,
        )
        .await
    }

    /// 拉起一轮试跑。阶段与失败的语义同 [`Petalfall::launch`]。
    pub(crate) async fn launch_trial(
        &self,
        trial: TrialLaunch<'_>,
        events: &LaunchEventSink,
    ) -> Result<TrialRun, LaunchFailed> {
        let TrialLaunch {
            version_id,
            working_dir,
            logs_dir,
            game_log,
            java_override,
        } = trial;
        let request = LaunchRequest {
            version_id: version_id.to_owned(),
            account: LaunchAccount::Offline {
                name: crate::bisect::TRIAL_PLAYER_NAME.to_owned(),
            },
            // 桌面应用在门面上记着应用版本；命令行与测试的门面没有，取本 crate 的版本号，与命令行启动时一致。
            launcher_version: self
                .app_version
                .clone()
                .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned()),
            game_log: Some(game_log),
            quick_play: None,
            resolved_isolation: None,
            others: OtherSessions::default(),
            // 试跑不执行启动前命令，见 launch_with
            skip_pre_launch: true,
        };
        let run = self
            .launch_inner(
                request,
                false,
                events,
                java_override,
                Placement::Trial {
                    working_dir,
                    logs_dir,
                },
            )
            .await?;
        Ok(TrialRun::new(run))
    }

    pub(super) async fn launch_inner(
        &self,
        request: LaunchRequest,
        offline_fallback: bool,
        events: &LaunchEventSink,
        java_override: Option<JavaChoice>,
        placement: Placement<'_>,
    ) -> Result<GameRun, LaunchFailed> {
        // 建会话日志、补文件、起进程都会写进游戏目录：记号比这一版新的目录这一版不能往里写，读不懂或时限内
        // 看不出结论时也不能当作没事往下走。
        self.guard_game_dir(GuardMode::Use).await?;
        let clock = SessionClock::start()?;
        let chain = read_version_chain(self.game_dir(), &request.version_id).await?;
        let session_logs = match placement {
            Placement::Instance => logs_dir(&chain.target.dir),
            Placement::Trial { logs_dir, .. } => logs_dir.to_path_buf(),
        };
        let (log, log_error) = match SessionLog::create(
            &session_logs,
            &request.version_id,
            clock.started_at(),
        )
        .await
        {
            Ok(log) => (Some(log), None),
            Err(err) => (None, Some(err)),
        };
        let mut reporter = Reporter {
            events,
            clock,
            log,
            other_games: request.others.running.len(),
        };
        // 日志只是现场记录，建不起来不值得挡住这一局；但要让玩家在启动日志里看到这一次没有文件可查。
        if let Some(err) = log_error {
            tracing::warn!(error = %err, version = %request.version_id, "会话日志创建失败，本次启动不留日志");
            reporter
                .warn(format!(
                    "本次启动的日志文件创建失败（{err}），崩溃诊断只能依据最近的输出"
                ))
                .await;
        }
        let stored_uuid = match &request.account {
            LaunchAccount::Stored(account) => Some(account.uuid.clone()),
            LaunchAccount::Offline { .. } => None,
        };
        let result = self
            .launch_with(
                request,
                offline_fallback,
                chain,
                &mut reporter,
                java_override,
                placement,
            )
            .await;
        if let Some(uuid) = stored_uuid {
            self.record_account_outcome(uuid, &result);
        }
        match result {
            Ok(run) => Ok(run),
            Err(err) => {
                let outcome = if err.is_cancelled() {
                    SessionOutcome::Cancelled
                } else {
                    reporter
                        .emit(LauncherLevel::Error, format!("启动失败：{err}"))
                        .await;
                    SessionOutcome::Failed
                };
                if let Some(log) = reporter.log.take()
                    && let Err(log_err) = log.finish(clock.now(), outcome).await
                {
                    tracing::warn!(error = %log_err, "会话日志收尾失败");
                }
                Err(err)
            }
        }
    }

    pub(super) async fn launch_with(
        &self,
        request: LaunchRequest,
        offline_fallback: bool,
        chain: VersionChain,
        reporter: &mut Reporter<'_>,
        java_override: Option<JavaChoice>,
        placement: Placement<'_>,
    ) -> Result<GameRun, LaunchFailed> {
        let LaunchRequest {
            version_id,
            account,
            launcher_version,
            game_log,
            quick_play,
            resolved_isolation,
            others,
            skip_pre_launch,
        } = request;
        let merged = &chain.merged;
        // 继承链根就是原版：加载器版本的 inheritsFrom 可能指向另一个加载器版本，不能直接当游戏版本号。
        let mc_version = chain.base_id.clone();

        // -- 0 验证账户（与 1 检查 Java 一样是开局就要知道能不能继续的事，不能等文件都校验完才报）
        reporter.stage(LaunchStage::VerifyAccount).await;
        let LaunchIdentity {
            auth,
            authlib_root: authlib,
            offline,
            account: record_account,
        } = self
            .launch_identity(account, offline_fallback, reporter)
            .await?;
        let mut warnings = Vec::new();
        // 离线名与正版名本来就不超过 16 个字符，超长的只会来自外置登录的皮肤站，但对谁都查一遍不费事。
        // 查的是真正交给游戏的角色名：以离线方式进单人时它同样取自账户上次登录的档案名。
        // 改过名的原版实例没有 inheritsFrom，继承链根的 id 是玩家起的名字，游戏版本号只在 clientVersion 里。
        let game_version = merged
            .client_version
            .as_deref()
            .filter(|version| !version.is_empty())
            .unwrap_or(&mc_version);
        if long_player_name(&auth.player_name, game_version) {
            warnings.push(LaunchWarning::LongPlayerName);
            reporter
                .warn(format!(
                    "角色名 {} 有 {} 个字符，Minecraft 1.20.3 及更高版本只接受 16 个以内，进入存档或服务器时将被拒绝",
                    auth.player_name,
                    auth.player_name.encode_utf16().count()
                ))
                .await;
        }
        // 正版名只有字母、数字与下划线，离线名与皮肤站的角色名可能带空格或中文。
        if player_name_chars_rejected(&auth.player_name, game_version) {
            warnings.push(LaunchWarning::PlayerNameChars);
            reporter
                .warn(format!(
                    "角色名 {} 含空格或非 ASCII 字符，Minecraft 1.20.2 与 1.20.3 进入存档或服务器时将被拒绝",
                    auth.player_name
                ))
                .await;
        }

        // -- 1 检查 Java
        reporter.stage(LaunchStage::CheckJava).await;
        let mut settings =
            effective_settings(self.version_settings(&version_id).await?, self.config());
        let mut hooks = LaunchHooksStore::for_version_dir(&chain.target.dir)
            .load()
            .await?;
        hooks.env = merged_env(&self.config().global_env_vars, hooks.env);
        if let Some(java) = java_override {
            settings.java = java;
        }
        // 实例跟随全局、全局又固定了默认 Java 时，按固定路径对待：找不到或版本不够同样要报出来，
        // 不能悄悄换成自动挑选的另一个 Java。失败时要说清固定在哪一层：实例本来就是自动选择时，
        // 把实例改回自动选择什么也不会改变，界面得指向设置里的默认 Java。
        let mut pinned_by = PinnedBy::Instance;
        if settings.java == JavaChoice::Auto
            && let Some(path) = &self.config().default_java
        {
            settings.java = JavaChoice::Path(path.clone());
            pinned_by = PinnedBy::Global;
        }
        let signed_java_major = crate::pack_signed::read_binding(&chain.target.dir)
            .await?
            .and_then(|binding| binding.java_major);
        let required_major = effective_java_major(required_java_major(merged), signed_java_major);
        let mut java_plan = self
            .plan_java(
                required_major,
                &settings.java,
                pinned_by,
                game_version,
                reporter,
            )
            .await?;

        // -- 2 校验游戏文件：工作目录、主类、客户端 jar 与资源
        reporter.stage(LaunchStage::VerifyFiles).await;
        let (working_dir, isolated_name, dir_note) = match placement {
            Placement::Instance => {
                // 调用方给出的那份是它登记进会话表、拿去判工作目录互斥的：加载期间实例设置还能改，这里再解析一次
                // 可能得出另一个目录，两局就会在调用方以为分开的目录里撞上。
                let resolved = match resolved_isolation {
                    Some(resolved) => resolved,
                    None => {
                        self.resolve_working_dir_from(
                            &version_id,
                            settings.isolation,
                            chain.target.has_mod_loader(),
                            chain.target.is_release(),
                        )
                        .await?
                    }
                };
                (
                    resolved.working_dir,
                    resolved.isolated.then_some(version_id.as_str()),
                    if resolved.isolated {
                        "（已隔离）"
                    } else {
                        ""
                    },
                )
            }
            // 副本在游戏目录的元数据区里，路径上除了游戏目录只有固定的 ASCII 名字，实例名不在其中。
            Placement::Trial { working_dir, .. } => {
                (working_dir.to_path_buf(), None, "（崩溃排查用的副本）")
            }
        };
        tokio::fs::create_dir_all(&working_dir)
            .await
            .map_err(|source| petalfall_base::Error::Io {
                path: working_dir.clone(),
                source,
            })?;
        #[cfg(not(windows))]
        let screenshots_not_shared = false;
        #[cfg(windows)]
        let mut screenshots_not_shared = false;
        #[cfg(windows)]
        if matches!(placement, Placement::Instance) && working_dir != self.game_dir() {
            let share = self.config().shared_screenshots;
            if let Err(err) = screenshots::prepare(self.game_dir(), &working_dir, share).await {
                tracing::warn!(path = %working_dir.display(), share, error = %err, "切换截图目录失败，继续启动");
                if share {
                    screenshots_not_shared = true;
                    reporter
                        .warn(format!(
                            "无法共用截图文件夹，截图仍保存在实例自己的文件夹。原因：{err}"
                        ))
                        .await;
                }
            }
        }
        // 排在扫描 Mod 之前：启动前命令常用来同步整合包，之后的依赖体检与自动内存要看到它写下的 Mod。崩溃排查的
        // 试跑不执行：它要复现的是玩家那一局的文件，同步一下就不是同一份了。
        let mut background_pre_launch = BackgroundPreLaunch(None);
        if let (Placement::Instance, Some(command)) = (placement, &hooks.pre_launch) {
            if skip_pre_launch {
                reporter.info("本次启动跳过启动前命令").await;
            } else {
                // 命令里能用 INST_JAVA，Java 要先就位：本机没有时提前到这里下载，阶段 4 就不再下载。
                let java = match java_plan {
                    JavaPlan::Ready(java) => java,
                    JavaPlan::Download { major } => {
                        reporter
                            .info("启动前命令要用到 Java 的路径，先下载 Java")
                            .await;
                        self.download_java(major, self.java_runtime_url(), reporter)
                            .await?
                    }
                };
                let vars = HookVars {
                    instance_id: version_id.clone(),
                    instance_dir: chain.target.dir.clone(),
                    game_dir: working_dir.clone(),
                    java: java.path.clone(),
                };
                java_plan = JavaPlan::Ready(java);
                background_pre_launch = BackgroundPreLaunch(
                    self.run_pre_launch(command, hooks.wait_pre_launch, &vars, reporter)
                        .await?,
                );
            }
        }
        let paths = GamePaths::standard(self.game_dir(), &chain.base_id);
        ensure_paths_reach_java([&paths.client_jar, &paths.natives_dir, &working_dir])?;
        // 不隔离时工作目录就是游戏目录，路径上只剩继承链根的名字（client jar 与 natives 在它底下）。
        let names_on_path = isolated_name.into_iter().chain([chain.base_id.as_str()]);
        let non_ascii_at_risk = non_ascii_path_at_risk(&detect_loaders(merged), game_version);
        for warning in path_warnings(self.game_dir(), names_on_path, non_ascii_at_risk) {
            let (warning, text) = path_warning(warning);
            warnings.push(warning);
            reporter.warn(text).await;
        }
        if let Some(provider) = sync_folder(&working_dir, &sync_roots_from_env()) {
            let (warning, name) = match provider {
                SyncProvider::OneDrive => (LaunchWarning::OnedriveFolder, "OneDrive"),
                SyncProvider::ICloud => (LaunchWarning::IcloudFolder, "iCloud"),
            };
            warnings.push(warning);
            reporter
                .warn(format!(
                    "游戏目录位于 {name} 同步的文件夹中（{}），同步时文件可能被占用或替换。建议更换为 {name} 之外的游戏目录",
                    working_dir.display()
                ))
                .await;
        }
        // 依赖体检与生成启动参数时的自动内存共用这一次扫描。启动期间 Mod 仍可改动，到那时再扫一次也只是
        // 换个时刻的快照，游戏实际加载的是它自己启动那一刻的目录。
        let loaded_mods = scan_loaded_mods(&chain.target, &working_dir).await?;
        // 体检只提醒、不阻断：判定是近似的，误报时挡下一局本能进得去的游戏，代价比漏报大。
        for issue in &check_dependencies(&loaded_mods).issues {
            let (warning, text) = dependency_warning(issue);
            // 同一种问题在崩溃页只占一张卡，逐条的细节留在启动日志里。
            if !warnings.contains(&warning) {
                warnings.push(warning);
            }
            reporter.warn(text).await;
        }
        if merged.main_class.is_none() {
            return Err(LaunchFailure::new(
                FailureCode::VersionBroken,
                format!("版本 {version_id} 缺少主类（mainClass），版本 JSON 可能未正确合并"),
            )
            .param("reason", "missing_main_class")
            .into());
        }
        let quick_play = match quick_play {
            Some(quick_play) => {
                let target = quick_play_target(
                    &version_id,
                    merged,
                    &working_dir,
                    quick_play,
                    &srv::system_lookup(),
                )
                .await?;
                reporter
                    .info(match &target {
                        QuickPlayTarget::Singleplayer { world_dir_name } => {
                            format!("直接进入存档「{world_dir_name}」")
                        }
                        QuickPlayTarget::Multiplayer { address, .. } => {
                            format!("直接加入服务器 {address}")
                        }
                    })
                    .await;
                Some(target)
            }
            None => None,
        };
        let layout = self.layout();
        let mut plan = DownloadPlan::default();
        let mut legacy = self
            .plan_game_files(merged, &chain.base_id, &layout, &working_dir, &mut plan)
            .await?;

        // -- 3 补全库文件
        reporter.stage(LaunchStage::CompleteLibraries).await;
        if !chain.replaced.is_empty() {
            reporter
                .info(replaced_libraries_text(&chain.replaced))
                .await;
        }
        let libraries = petalfall_install::plan::library_tasks(merged, self.runtime(), &layout)?;
        plan.files.extend(libraries);
        if let Some(logging) = petalfall_install::plan::logging_task(merged, &layout)? {
            plan.files.push(logging);
        }
        let mut plan = DownloadPlan {
            files: missing_files(plan.files).await?,
            asset_index_missing: plan.asset_index_missing,
            asset_total: plan.asset_total,
        };
        petalfall_install::complete::reject_missing_bundled(&plan.files)
            .map_err(loader_library_missing)?;
        petalfall_install::complete::reject_missing_processor_outputs(merged, &layout)
            .await
            .map_err(loader_library_missing)?;

        // -- 4 下载缺失文件（游戏文件、托管 Java、authlib-injector）
        reporter.stage(LaunchStage::DownloadMissing).await;
        let nothing_to_download = plan.files.is_empty()
            && !plan.asset_index_missing
            && !matches!(java_plan, JavaPlan::Download { .. })
            && authlib.is_none();
        let mut missing_assets = MissingAssets::default();
        if nothing_to_download {
            reporter.download(DownloadProgress {
                total: 0,
                finished: 0,
                bytes: 0,
                total_bytes: Some(0),
                transferred: 0,
                speed: 0,
            });
        } else {
            if !plan.files.is_empty() {
                reporter
                    .info(format!("缺少 {} 个游戏文件，开始下载", plan.files.len()))
                    .await;
            }
            missing_assets = self
                .download_game_files(
                    std::mem::take(&mut plan.files),
                    &layout,
                    plan.asset_total,
                    reporter,
                )
                .await?;
            if plan.asset_index_missing {
                let (objects, asset_total, found) = self
                    .missing_asset_objects(merged, &layout, &working_dir)
                    .await?;
                legacy = found;
                missing_assets = self
                    .download_game_files(objects, &layout, asset_total, reporter)
                    .await?;
            }
        }
        let mut asset_effects = Vec::new();
        if !missing_assets.is_empty() {
            warnings.push(LaunchWarning::AssetsIncomplete);
            asset_effects = self
                .asset_effects(merged, &layout, &working_dir, &missing_assets)
                .await;
            reporter
                .warn(missing_assets_warning(missing_assets.len(), &asset_effects))
                .await;
        }
        if let Some(legacy) = legacy {
            self.ensure_legacy_assets(&layout, legacy, &missing_assets, reporter)
                .await?;
        }
        let java = match java_plan {
            JavaPlan::Ready(java) => java,
            JavaPlan::Download { major } => {
                self.download_java(major, self.java_runtime_url(), reporter)
                    .await?
            }
        };
        if self.config().prefer_dedicated_gpu {
            self.prefer_dedicated_gpu_for(&java.path, reporter).await?;
        }
        let authlib = match authlib {
            Some(api_root) => Some(
                self.prepare_authlib(&api_root, &auth.player_name, reporter)
                    .await?,
            ),
            None => None,
        };

        // -- 5 解压本地库
        reporter.stage(LaunchStage::ExtractNatives).await;
        let natives_dir = layout.natives_dir(&chain.base_id);
        match others.natives_holder(&natives_dir) {
            // 共用基底的另一局游戏映射着这个目录里的动态库：沿用得上就一个文件都不碰；要重写的话覆盖会写到一半
            // 失败、留下新旧混杂的目录，所以在动文件之前停下。
            Some(holder) => {
                let reusable = petalfall_install::natives::natives_reusable(
                    merged,
                    self.runtime(),
                    &layout,
                    &chain.base_id,
                    self.cancel_token(),
                )
                .await
                .map_err(|err| natives_failure("核对", err))?;
                if !reusable {
                    let dir = natives_dir.display().to_string();
                    return Err(LaunchFailure::new(
                        FailureCode::NativesInUse,
                        format!(
                            "本地库目录 {dir} 需要重新解压，但运行中的 {holder} 正在使用它，未改动其中的文件"
                        ),
                    )
                    .param("instance", holder)
                    .param("dir", dir)
                    .into());
                }
            }
            None => {
                petalfall_install::natives::extract_all_natives(
                    merged,
                    self.runtime(),
                    &layout,
                    &chain.base_id,
                    self.cancel_token(),
                )
                .await
                .map_err(|err| natives_failure("解压", err))?;
            }
        }

        // -- 6 生成启动参数
        reporter.stage(LaunchStage::BuildArguments).await;
        let global_memory = self.config().memory;
        let auto = if settings.memory_mb.is_none() && global_memory.auto {
            let profile = self.memory_profile(&chain.target, &loaded_mods).await?;
            let system = crate::memory::read_system_memory().await?;
            Some((estimate_memory(&profile, system, java.is_64bit), system))
        } else {
            None
        };
        let memory = resolve_memory(
            settings.memory_mb,
            global_memory,
            auto.as_ref().map(|(estimate, _)| estimate.recommended_mb),
        );
        if let Some(issue) = jvm_memory_issue(&settings.jvm_args, memory) {
            let (warning, text) = memory_warning(issue);
            warnings.push(warning);
            reporter.warn(text).await;
        }
        // 崩溃诊断拿它解释内存耗尽：写的要是内存设置而不是 -Xmx，诊断就会说一个这局根本没用上的数。
        let max_heap_mb = effective_max_heap_mb(&settings.jvm_args, memory);
        // 自定义 JVM 参数里写了别的 -Xmx 时自动值没生效，再说「给了多少、空闲够不够」只会误导。
        if let Some((estimate, system)) = &auto
            && max_heap_mb == estimate.recommended_mb
        {
            reporter
                .info(crate::memory::auto_memory_log(estimate))
                .await;
            let texts = crate::memory::auto_memory_warnings(estimate, *system);
            // 两种情况可能同时出现，卡片上一条说清就够，具体的数留在启动日志里。
            if !texts.is_empty() {
                warnings.push(LaunchWarning::AutoMemoryShort);
            }
            for text in texts {
                reporter.warn(text).await;
            }
        }
        // 自动内存只看这一局；同时开着的几局各自的上限加起来才是这台机器可能被要走的量。手动内存同样要判。
        // 只记启动日志，不记启动提醒：崩溃页的卡片说的是这一局自己的设置。
        if !others.running.is_empty() {
            let total_mb = match &auto {
                Some((_, system)) => system.total_mb,
                None => crate::memory::read_system_memory().await?.total_mb,
            };
            if let Some(text) = crate::memory::combined_heap_warning(total_mb, max_heap_mb, &others)
            {
                reporter.warn(text).await;
            }
        }
        let mut command = assemble_command(
            merged,
            self.runtime(),
            &java.path,
            java.version.major,
            paths,
            &working_dir,
            auth,
            &version_id,
            &launcher_version,
            memory,
            &settings,
            authlib,
            quick_play,
        )?;
        // 试跑同样带上：变量是这个实例运行环境的一部分，少了它复现的就不是玩家那一局。值可能是令牌，日志只写名字。
        if !hooks.env.is_empty() {
            let names: Vec<&str> = hooks.env.iter().map(|var| var.name.as_str()).collect();
            reporter
                .info(format!("传给游戏的环境变量：{}", names.join("、")))
                .await;
            command.env = hooks.env;
        }
        reporter
            .info(format!(
                "Java {} {}；最大内存 {} MB；工作目录 {}{}",
                java.version.major,
                java.path.display(),
                max_heap_mb,
                working_dir.display(),
                dir_note
            ))
            .await;

        // -- 7 启动游戏进程。这里是最后一个可取消的点：进程一旦起来就归运行中的会话管，不再随取消丢弃。
        reporter.stage(LaunchStage::SpawnProcess).await;
        if self.is_cancelled() {
            return Err(CoreError::from(petalfall_download::Error::Cancelled).into());
        }
        // 放在取消检查之后：取消或中途失败的启动不碰玩家的设置，这时资源索引也一定在本地了。
        self.fill_missing_options(merged, &layout, &working_dir, reporter)
            .await;
        // 拉起之后日志就归运行中的会话了，路径在这之前取。
        let session_log = reporter.log.as_ref().map(|log| log.path().to_owned());
        let session = spawn_game(&command, reporter.clock, &mut reporter.log, game_log)?;
        background_pre_launch.follow(session.log_marker());
        let pid = session.id();
        let _ = reporter
            .events
            .send(LaunchEvent::Stage(LaunchStage::Running));

        Ok(GameRun::new(
            crate::session::RunInfo {
                version_id,
                version_dir: chain.target.dir.clone(),
                working_dir,
                data_dir: self.data_dir().to_path_buf(),
                game_dir: self.game_dir().to_path_buf(),
                clock: reporter.clock,
                running_since: reporter.clock.now(),
                java: crate::session::JavaUsed {
                    major: java.version.major,
                    path: java.path.display().to_string(),
                    is_64bit: java.is_64bit,
                },
                max_memory_mb: max_heap_mb,
                warnings,
                asset_effects,
                screenshots_not_shared,
                pid,
                offline,
                session_log,
                account: record_account,
            },
            session,
        ))
    }
}
