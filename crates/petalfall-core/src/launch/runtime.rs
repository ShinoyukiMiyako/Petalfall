//! Java 选择与下载、启动前命令、直达目标预检与游戏命令行。

use super::*;

/// 启动用的固定 Java 是在哪一层固定的：实例设置里指定的，还是实例跟随全局、全局设置固定了默认 Java。
/// 随 `java_pinned_missing`、`java_too_old` 以参数 `pinned_by` 交给界面，修复动作据此改对地方。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PinnedBy {
    Instance,
    Global,
}

impl PinnedBy {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            PinnedBy::Instance => "instance",
            PinnedBy::Global => "global",
        }
    }

    /// 报错与告警里对这个 Java 的称呼。
    pub(super) fn label(self) -> &'static str {
        match self {
            PinnedBy::Instance => "实例指定的 Java",
            PinnedBy::Global => "设置中固定的默认 Java",
        }
    }
}

/// 选定的 Java。
pub(super) enum JavaPlan {
    Ready(JavaInstallation),
    /// 本机没有，阶段 4 下载托管运行时。
    Download {
        major: u32,
    },
}

impl Petalfall {
    pub(super) async fn plan_java(
        &self,
        required_major: u32,
        choice: &JavaChoice,
        pinned_by: PinnedBy,
        mc_version: &str,
        reporter: &mut Reporter<'_>,
    ) -> Result<JavaPlan, LaunchFailed> {
        if let JavaChoice::Path(path) = choice {
            let who = pinned_by.label();
            let probed = probe_java(path.clone(), DetectSource::Path).await?;
            let java = probed.map_err(|reason| {
                LaunchFailure::new(
                    FailureCode::JavaPinnedMissing,
                    format!("{who} 不可用：{}（{reason}）", path.display()),
                )
                .param("path", path.display().to_string())
                .param("pinned_by", pinned_by.as_str())
            })?;
            if java.version.major < required_major {
                return Err(LaunchFailure::new(
                    FailureCode::JavaTooOld,
                    format!(
                        "{who} {} 无法运行 Minecraft {mc_version}，至少需要 Java {required_major}",
                        java.version.major
                    ),
                )
                .param("current", java.version.major)
                .param("major", required_major)
                .param("mc_version", mc_version)
                .param("pinned_by", pinned_by.as_str())
                .into());
            }
            if java.version.major > required_major {
                reporter
                    .warn(format!(
                        "{who} {} 高于要求的 Java {required_major}，旧版 Forge 与部分 Mod 可能报错",
                        java.version.major
                    ))
                    .await;
            }
            // 用户指定的 Java 不完整也照用：缺的文件未必影响启动，替用户换一个就违背了设置。
            if !java.is_complete() {
                reporter
                    .warn(format!(
                        "指定的 Java 缺少 {}，可能不完整。启动失败时请更换 Java",
                        java.missing_files.join("、")
                    ))
                    .await;
            }
            return Ok(JavaPlan::Ready(java));
        }

        // 走带指纹缓存的探测：每次启动都对每个 java 跑一遍 -version 是数百毫秒的白等。
        let installations = self.detect_java().await?;
        if let Some(java) = select_for_major(&installations, required_major) {
            return Ok(JavaPlan::Ready(java.clone()));
        }
        // 自动下载过的托管运行时不在系统探测范围里，按托管目录的固定布局找。
        let managed = crate::java::runtime_install_dir(self.data_dir(), required_major)
            .join("bin")
            .join(if cfg!(windows) { "java.exe" } else { "java" });
        if tokio::fs::try_exists(&managed)
            .await
            .map_err(|source| petalfall_base::Error::Io {
                path: managed.clone(),
                source,
            })?
        {
            match probe_java(managed.clone(), DetectSource::Managed).await? {
                Ok(java) if java.version.major == required_major && java.is_complete() => {
                    return Ok(JavaPlan::Ready(java));
                }
                // 缺文件的托管运行时与自动选择一样跳过：重新下载时已就绪的文件按 sha1 跳过，等于补齐。
                Ok(java) if java.version.major == required_major => {
                    tracing::warn!(path = %managed.display(), missing = ?java.missing_files, "托管运行时缺少运行时文件，重新下载补齐")
                }
                Ok(java) => {
                    tracing::warn!(path = %managed.display(), major = java.version.major, "托管运行时主版本与目录不符，重新下载")
                }
                Err(reason) => {
                    tracing::warn!(path = %managed.display(), %reason, "托管运行时无法运行，重新下载")
                }
            }
        }
        if self.config().auto_download_java {
            reporter
                .info(format!("本机没有 Java {required_major}，将下载托管运行时"))
                .await;
            return Ok(JavaPlan::Download {
                major: required_major,
            });
        }
        Err(LaunchFailure::new(
            FailureCode::JavaMissing,
            format!("未找到 Java {required_major}，且自动下载已关闭"),
        )
        .param("major", required_major)
        .param("mc_version", mc_version)
        .into())
    }

    /// 下载托管 Java：清单定出要哪些文件，文件交给下载池，与设置里手动安装是同一条路——并发、换源、
    /// 已就绪的按 sha1 跳过，进度和游戏文件一样进阶段 4 的事件。运行时有几百个文件，逐个顺序下载时
    /// 启动进度会停住几十秒到几分钟，首选源上一个文件失败就让整次启动失败。
    pub(super) async fn download_java(
        &self,
        major: u32,
        manifest_url: &str,
        reporter: &mut Reporter<'_>,
    ) -> Result<JavaInstallation, LaunchFailed> {
        reporter.info(format!("下载 Java {major} 托管运行时")).await;
        let _turn = self.runtime_turn(major).await?;
        let install_dir = crate::java::runtime_install_dir(self.data_dir(), major);
        self.prepare_sources().await?;
        let plan = self
            .java_installer(manifest_url)
            .plan(major, &install_dir)
            .await
            .map_err(|err| java_download_failure(major, err))?;
        let tasks = crate::java::runtime_download_tasks(&plan);
        self.download_files_into(tasks, self.data_dir(), reporter)
            .await?;
        plan.finalize()
            .await
            .map_err(|err| java_download_failure(major, err))?;
        let runtime = plan.installed();
        let java = probe_java(runtime.java_executable.clone(), DetectSource::Managed)
            .await?
            .map_err(|reason| {
                LaunchFailure::new(
                    FailureCode::FilesFailed,
                    format!("刚下载的 Java {major} 无法运行：{reason}"),
                )
                .param("count", 1)
                .param(
                    "reason",
                    LaunchCause::new(reason, LaunchCauseKind::JavaUnusable { major }),
                )
            })?;
        reporter
            .info(format!("Java {major} 已就绪：{}", java.path.display()))
            .await;
        Ok(java)
    }

    /// 执行实例的启动前命令。命令原文不进日志：里面可能带着令牌或私人路径，日志会随诊断包分享出去。
    ///
    /// 等它执行完时，输出逐行进会话日志与实时日志；以非 0 退出报 [`FailureCode::PreLaunchFailed`]；取消启动时连同
    /// 它拉起的程序一起结束。不等时拉起就往下走，交回这条命令，游戏拉起之后由
    /// [`follow_background_pre_launch`] 把它的输出与结局接着记进会话日志。两种方式下拉不起来都报
    /// [`FailureCode::PreLaunchFailed`]：玩家要它执行，没执行就不该当作没事。
    pub(super) async fn run_pre_launch(
        &self,
        command: &str,
        wait: bool,
        vars: &HookVars,
        reporter: &mut Reporter<'_>,
    ) -> Result<Option<HookProcess>, LaunchFailed> {
        let not_run = |err: petalfall_launch::LaunchError| -> LaunchFailed {
            LaunchFailure::new(
                FailureCode::PreLaunchFailed,
                format!("启动前命令未能执行：{err}"),
            )
            .param("exit_code", Value::Null)
            .caused_by(err)
            .into()
        };
        if !wait {
            let hook = spawn_hook(command, vars).map_err(not_run)?;
            reporter.info("启动前命令已在后台执行，不等它执行完").await;
            return Ok(Some(hook));
        }
        let mut hook = spawn_hook(command, vars).map_err(not_run)?;
        reporter.info("执行启动前命令，执行完再继续启动").await;
        let cancelled = async {
            match self.cancel_token() {
                Some(token) => token.cancelled().await,
                None => std::future::pending().await,
            }
        };
        tokio::pin!(cancelled);
        let (status, output_cut) = loop {
            let event = tokio::select! {
                event = hook.next() => event.map_err(not_run)?,
                () = &mut cancelled => {
                    // 结束不掉时它在后台继续执行，启动照样取消：玩家要的是这次别开游戏。
                    if let Err(err) = hook.stop() {
                        tracing::warn!(error = %err, "取消启动时结束启动前命令失败");
                    }
                    return Err(CoreError::from(petalfall_download::Error::Cancelled).into());
                }
            };
            match event {
                HookEvent::Line(line) => {
                    reporter.info(format!("[启动前命令] {}", line.text)).await;
                }
                HookEvent::Exited { status, output_cut } => break (status, output_cut),
            }
        };
        if output_cut {
            reporter
                .warn(format!(
                    "启动前命令已退出，但它启动的程序在 {} 秒内仍占用输出，之后的输出不再记录",
                    petalfall_launch::hooks::HOOK_OUTPUT_DRAIN.as_secs()
                ))
                .await;
        }
        match status.code() {
            Some(0) => {
                reporter.info("启动前命令执行完毕").await;
                Ok(None)
            }
            code => Err(LaunchFailure::new(
                FailureCode::PreLaunchFailed,
                match code {
                    Some(code) => format!("启动前命令以退出码 {code} 结束，已停止启动"),
                    None => "启动前命令没有正常结束，已停止启动".to_owned(),
                },
            )
            .param("exit_code", code)
            .into()),
        }
    }

    /// 把这次要拉起的 java 可执行文件设为 Windows 图形设置里的「高性能」。
    ///
    /// 写不进去不挡启动：显卡偏好只影响帧数，游戏照样能玩，按 Windows 默认的显卡启动并在启动日志里说明。
    /// 只有阻塞任务本身异常（程序缺陷）才冒泡。
    pub(super) async fn prefer_dedicated_gpu_for(
        &self,
        exe: &Path,
        reporter: &mut Reporter<'_>,
    ) -> Result<(), LaunchFailed> {
        let store = self.gpu_preferences();
        let path = exe.to_path_buf();
        let outcome = tokio::task::spawn_blocking(move || {
            crate::gpu::prefer_high_performance(&*store, &path)
        })
        .await?;
        match outcome {
            Ok(crate::gpu::GpuPreferenceChange::Written { previous, value }) => {
                tracing::info!(path = %exe.display(), ?previous, %value, "已写入显卡偏好");
                reporter
                    .info(format!(
                        "已在 Windows 图形设置中将 {} 设为使用高性能显卡",
                        exe.display()
                    ))
                    .await;
            }
            Ok(crate::gpu::GpuPreferenceChange::Unchanged) => {}
            Err(err) => {
                tracing::warn!(path = %exe.display(), error = %err, cause = ?std::error::Error::source(&err), "写入显卡偏好失败，按 Windows 默认的显卡启动");
                let reason = match &err {
                    CoreError::GpuPreferenceWrite { source, .. } => source.to_string(),
                    other => other.to_string(),
                };
                reporter
                    .warn(format!(
                        "无法写入显卡偏好（{reason}），本次将使用 Windows 默认的显卡启动"
                    ))
                    .await;
            }
        }
        Ok(())
    }

    /// 补全工作目录里的 options.txt（见 [`crate::game_lang`]）。
    ///
    /// 写不进去不挡启动：这只是省玩家改一次语言、走一遍引导的便利项，不值得为它让这一局起不来。
    pub(super) async fn fill_missing_options(
        &self,
        merged: &VersionJson,
        layout: &GameLayout,
        working_dir: &Path,
        reporter: &mut Reporter<'_>,
    ) {
        let system = self.system_language();
        let inputs = crate::game_lang::OptionsInputs {
            system: system.as_deref(),
            asset_index_id: merged.asset_index.as_ref().map(|index| index.id.as_str()),
            skip_onboarding: self.config().skip_accessibility_onboarding,
            follow_system: self.config().follow_system_game_language,
        };
        let report = crate::game_lang::fill_missing_options(&inputs, layout, working_dir).await;
        for note in report.notes {
            tracing::info!(dir = %working_dir.display(), "{note}");
            reporter.info(note).await;
        }
        for failure in &report.failures {
            let reason = error_with_causes(failure);
            tracing::warn!(dir = %working_dir.display(), error = %reason, "补全 options.txt 失败，按现有设置启动");
            reporter
                .warn(format!(
                    "无法补全 options.txt（{reason}），本次将按现有设置启动"
                ))
                .await;
        }
    }
}

/// 在阻塞线程上跑 `java -version`。外层错误是任务本身异常，内层是这个 Java 不可用的原因。
pub(super) async fn probe_java(
    path: PathBuf,
    source: DetectSource,
) -> Result<Result<JavaInstallation, String>, LaunchFailed> {
    let probed = tokio::task::spawn_blocking(move || petalfall_java::probe(&path, source)).await?;
    Ok(probed.map_err(|err| err.to_string()))
}

/// 拉运行时清单或收尾（建目录、链接、可执行位）失败。取消照原样冒泡，连不上清单算离线。
///
/// 离线与否沿原因链找 HTTP 层错误，而不是只认某个变体：清单在多个源之间回退时，HTTP 错误包在
/// 聚合错误的下层，只看顶层会把「每个源都连不上」误判成文件问题。
pub(super) fn java_download_failure(major: u32, err: petalfall_java::Error) -> LaunchFailed {
    if err.is_cancelled() {
        return CoreError::from(err).into();
    }
    let code = if has_http_cause(&err) {
        FailureCode::FilesOffline
    } else {
        FailureCode::FilesFailed
    };
    LaunchFailure::new(code, format!("下载 Java {major} 运行时失败：{err}"))
        .param("count", 1)
        .param("reason", LaunchCause::java(major, &err))
        .caused_by(err)
        .into()
}

/// 合并游戏版本要求的最低 Java 主版本与签名整合包绑定中的推荐下限。
/// 没有绑定或绑定未指定推荐 Java 主版本时保持原值不变。
pub(super) fn effective_java_major(required_major: u32, binding_java_major: Option<u32>) -> u32 {
    match binding_java_major {
        Some(pack_major) => required_major.max(pack_major),
        None => required_major,
    }
}

/// 错误自身或其原因链上有没有 HTTP 层错误。
pub(super) fn has_http_cause(err: &(dyn std::error::Error + 'static)) -> bool {
    let mut current = Some(err);
    while let Some(layer) = current {
        if layer.is::<reqwest::Error>() {
            return true;
        }
        current = layer.source();
    }
    false
}

/// 路径上的字符对应的提醒与启动器日志原文。
pub(super) fn path_warning(warning: PathWarning) -> (LaunchWarning, String) {
    let reason = |ch: char| {
        if ch == '!' {
            "Java 可能将该字符视为 jar 路径的分隔符"
        } else {
            "此版本的 Forge 可能无法读取这样的路径"
        }
    };
    match warning {
        PathWarning::GameDir(ch) => (
            LaunchWarning::GamePath,
            format!("游戏目录含字符「{ch}」，{}。建议使用纯英文路径", reason(ch)),
        ),
        PathWarning::InstanceName(ch) => (
            LaunchWarning::InstanceName,
            format!(
                "实例名含字符「{ch}」，{}。建议将实例名称更改为纯英文",
                reason(ch)
            ),
        ),
    }
}

/// 自定义 JVM 参数的内存问题对应的提醒与启动器日志原文。
pub(super) fn memory_warning(issue: JvmMemoryIssue) -> (LaunchWarning, String) {
    match issue {
        JvmMemoryIssue::BadUnit { arg } => (
            LaunchWarning::JvmMemoryUnit,
            format!(
                "Java 无法识别自定义 JVM 参数 {arg} 的写法。内存单位只能是 k、m、g、t，例如 -Xmx4g"
            ),
        ),
        JvmMemoryIssue::MinOverMax { min_mb, max_mb } => (
            LaunchWarning::JvmMinOverMax,
            format!(
                "自定义 JVM 参数设置的最小内存（{min_mb} MB）大于最大内存（{max_mb} MB），Java 将拒绝启动"
            ),
        ),
        JvmMemoryIssue::MaxTooLow { max_mb } => (
            LaunchWarning::JvmMaxTooLow,
            format!("最大内存只有 {max_mb} MB，低于 512 MB，游戏很可能无法进入主界面"),
        ),
    }
}

/// 依赖体检的一项问题对应的提醒与启动器日志原文。
pub(super) fn dependency_warning(issue: &DependencyIssue) -> (LaunchWarning, String) {
    match issue {
        DependencyIssue::Missing {
            id,
            required_by,
            disabled_providers,
        } => {
            let text = if disabled_providers.is_empty() {
                format!(
                    "缺少前置 {id}：{} 需要它，当前未安装",
                    required_by.join("、")
                )
            } else {
                format!(
                    "前置 {id} 已停用（{}），{} 需要它",
                    disabled_providers.join("、"),
                    required_by.join("、")
                )
            };
            (LaunchWarning::ModMissingDependency, text)
        }
        DependencyIssue::VersionUnsatisfied {
            id,
            version,
            found,
            provider,
            required_by,
        } => (
            LaunchWarning::ModDependencyVersion,
            format!("{required_by} 需要 {id} {version}，已安装的 {provider} 版本为 {found}"),
        ),
        DependencyIssue::Duplicate { id, files } => (
            LaunchWarning::ModDuplicate,
            format!(
                "{id} 有 {} 个已启用的文件：{}",
                files.len(),
                files.join("、")
            ),
        ),
    }
}

/// 直达目标的预检，顺序即报错的先后：版本不支持（不新增失败码，照常作为启动链路错误冒泡）、存档不在
/// 或文件夹名不安全（复用 [`CoreError::WorldNotFound`]）、文件夹名过不了系统代码页
/// （[`CoreError::WorldNameUnencodable`]）、地址写法不对（[`CoreError::InvalidServerAddress`]）。
/// 不查地址连不连得上。有 Quick Play 的版本拿到的是地址原文，由游戏自己解析；走 `--server` / `--port` 的旧版本里，
/// 1.16.5 及更早的拿到就直接连、不查 SRV 记录，所以在这里查好，把记录指向的主机与端口给它。
pub(super) async fn quick_play_target(
    version_id: &str,
    merged: &VersionJson,
    working_dir: &Path,
    quick_play: QuickPlay,
    lookup: &srv::SrvLookup,
) -> Result<QuickPlayTarget, LaunchFailed> {
    let mode = quick_play.mode();
    if !quick_play_support(merged).supports(mode) {
        return Err(petalfall_launch::LaunchError::QuickPlayUnsupported {
            version: version_id.to_owned(),
            mode,
        }
        .into());
    }
    match quick_play {
        QuickPlay::Singleplayer { world_dir_name } => {
            let not_found = || CoreError::WorldNotFound {
                version_id: version_id.to_owned(),
                world: world_dir_name.clone(),
            };
            // 文件夹名会原样拼进路径并交给游戏：带分隔符或 `..` 的名字不可能是 saves 下的一个存档。
            if !crate::resources::is_safe_file_name(&world_dir_name) {
                return Err(not_found().into());
            }
            let world_dir = working_dir.join("saves").join(&world_dir_name);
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
                return Err(not_found().into());
            }
            if let Some(ch) = petalfall_launch::quick_play_lost_char(&world_dir_name) {
                return Err(CoreError::WorldNameUnencodable {
                    version_id: version_id.to_owned(),
                    world: world_dir_name,
                    ch,
                }
                .into());
            }
            Ok(QuickPlayTarget::Singleplayer { world_dir_name })
        }
        QuickPlay::Multiplayer { address } => {
            let mut server = crate::servers::parse_server_address(&address)?;
            if !has_feature_block(merged, FEATURE_MULTIPLAYER) {
                server = srv::resolve(&server, lookup, srv::SRV_TIMEOUT).await?;
            }
            Ok(QuickPlayTarget::Multiplayer {
                address: address.trim().to_owned(),
                host: server.host,
                port: server.port,
            })
        }
    }
}

/// 这些路径都要经 java.exe 的命令行。走不通时在下载之前停下：起进程只会等来一句找不到主类。
pub(super) fn ensure_paths_reach_java<'a>(
    paths: impl IntoIterator<Item = &'a PathBuf>,
) -> Result<(), LaunchFailed> {
    for path in paths {
        if let Some(ch) = path_char_outside_code_page(path) {
            return Err(LaunchFailure::new(
                FailureCode::PathUnsupported,
                format!(
                    "路径中的「{ch}」不在系统代码页中，Java 无法读取：{}",
                    path.display()
                ),
            )
            .param("char", ch.to_string())
            .param("path", path.display().to_string())
            .into());
        }
    }
    Ok(())
}

/// 起进程；起不来就是 spawn_failed，原样带上系统给的原因。
pub(super) fn spawn_game(
    command: &LaunchCommand,
    clock: SessionClock,
    log: &mut Option<SessionLog>,
    game_log: Option<LogBatchSink>,
) -> Result<GameSession, LaunchFailed> {
    petalfall_launch::spawn(command, clock, log, game_log).map_err(|err| {
        let cause = LaunchCause::spawn(&err);
        LaunchFailure::new(FailureCode::SpawnFailed, cause.message.clone())
            .param("message", cause)
            .caused_by(err)
            .into()
    })
}

/// 不等它执行完的启动前命令，拉起游戏之前由它看着。游戏拉起后经 [`Self::follow`] 记进这一局的会话日志。启动中途失败
/// 或取消时命令照样在执行（它的作业对象不随句柄关闭结束进程），放掉时同样跟到它结束，只是没有会话日志可写，改记
/// 启动器日志：不跟的话读输出的任务发不出去，之后的输出与退出码就无处可查。
pub(super) struct BackgroundPreLaunch(pub(super) Option<HookProcess>);

impl BackgroundPreLaunch {
    pub(super) fn follow(mut self, marker: LogMarker) {
        if let Some(hook) = self.0.take() {
            follow_background_pre_launch(hook, Some(marker));
        }
    }
}

impl Drop for BackgroundPreLaunch {
    fn drop(&mut self) {
        if let Some(hook) = self.0.take() {
            tracing::info!("启动没有完成，后台执行的启动前命令之后的输出与结局记在启动器日志里");
            follow_background_pre_launch(hook, None);
        }
    }
}

/// 不等它执行完的启动前命令：游戏拉起之后，把它的输出与结局接着写进这一局的会话日志，它失败时玩家在日志里看得到
/// 原因。拉起游戏之前它写的行攒在 [`HookProcess`] 里，这时一并补上。没有会话（启动没有完成）、会话已经收尾、日志
/// 没开成或写不进时改记启动器日志。
pub(super) fn follow_background_pre_launch(mut hook: HookProcess, marker: Option<LogMarker>) {
    tokio::spawn(async move {
        loop {
            let (level, text) = match hook.next().await {
                Ok(HookEvent::Line(line)) => {
                    let text = format!("[启动前命令] {}", line.text);
                    background_note(marker.as_ref(), LauncherLevel::Info, &text).await;
                    continue;
                }
                Ok(HookEvent::Exited { status, output_cut }) => {
                    if output_cut {
                        let text = format!(
                            "启动前命令已退出，但它启动的程序在 {} 秒内仍占用输出，之后的输出不再记录",
                            petalfall_launch::hooks::HOOK_OUTPUT_DRAIN.as_secs()
                        );
                        background_note(marker.as_ref(), LauncherLevel::Warn, &text).await;
                    }
                    match status.code() {
                        Some(0) => (LauncherLevel::Info, "启动前命令执行完毕".to_owned()),
                        Some(code) => (
                            LauncherLevel::Warn,
                            format!("启动前命令以退出码 {code} 结束"),
                        ),
                        None => (LauncherLevel::Warn, "启动前命令没有正常结束".to_owned()),
                    }
                }
                Err(err) => (
                    LauncherLevel::Error,
                    format!("等待启动前命令结束失败：{}", error_with_causes(&err)),
                ),
            };
            background_note(marker.as_ref(), level, &text).await;
            return;
        }
    });
}

/// 后台启动前命令的一行记录：写进会话日志；没有会话或写不进时记启动器日志。
pub(super) async fn background_note(marker: Option<&LogMarker>, level: LauncherLevel, text: &str) {
    // 写失败时汇流那边已经记下原因并停写，这里只管换个地方留下这一行。
    if let Some(marker) = marker
        && let Ok(true) = marker.mark(level, text).await
    {
        return;
    }
    match level {
        LauncherLevel::Error => tracing::error!("{text}"),
        LauncherLevel::Warn => tracing::warn!("{text}"),
        LauncherLevel::Info => tracing::info!("{text}"),
    }
}

/// 用合并后的版本 JSON、路径、鉴权值与实例设置拼出启动命令。版本不支持直达时的错误照常冒泡，不归为
/// version_broken：版本本身没坏，换个启动方式就能进。
#[allow(clippy::too_many_arguments)]
pub(super) fn assemble_command(
    merged: &VersionJson,
    runtime: &RuntimeContext,
    java: &Path,
    java_major: u32,
    paths: GamePaths,
    working_dir: &Path,
    auth: AuthValues,
    version_name: &str,
    launcher_version: &str,
    memory: MemoryConfig,
    settings: &InstanceLaunchSettings,
    authlib: Option<AuthlibInjector>,
    quick_play: Option<QuickPlayTarget>,
) -> Result<LaunchCommand, LaunchFailed> {
    let mut builder = CommandBuilder::new(
        merged,
        runtime.clone(),
        java,
        paths,
        working_dir,
        auth,
        launcher_version,
    )
    .with_java_major(java_major)
    .with_memory(memory)
    .with_version_name(version_name)
    .fullscreen(settings.fullscreen)
    .add_jvm_args(settings.jvm_args.iter().cloned());
    if let Some((width, height)) = settings.resolution {
        builder = builder.with_resolution(width, height);
    }
    if let Some(authlib) = authlib {
        builder = builder.with_authlib(authlib);
    }
    if let Some(target) = quick_play {
        builder = builder.with_quick_play(target);
    }
    builder.build().map_err(|err| match err {
        petalfall_launch::LaunchError::MissingMainClass { .. }
        | petalfall_launch::LaunchError::InvalidLibraryCoordinate { .. }
        | petalfall_launch::LaunchError::UnsafePath { .. } => {
            version_broken(err.to_string()).caused_by(err).into()
        }
        other => other.into(),
    })
}
