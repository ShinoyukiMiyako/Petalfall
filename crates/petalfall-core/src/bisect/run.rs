//! 排查的编排：查前提、建副本、扫副本里的 Mod 建计划，逐轮改启停、试跑、判定，最后删副本工作目录、交回报告。
//!
//! 取消与出错时都先结束试跑中的游戏、删掉副本工作目录，再交出取消或原错误；各轮日志留到下次排查开始或落樱下次
//! 打开时删除。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use petalfall_base::error_with_causes;
use petalfall_launch::{KillSwitch, LogLine};
use petalfall_modplatform::scan_mods_dir;
use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;

use super::judge::{Calibration, JudgedTrial, TrialJudge, TrialOutcome};
use super::plan::{BisectPlanner, ModGraph, PlannedTrial};
use super::sandbox::{CopyProgress, Sandbox};
use super::{
    BisectConclusion, BisectEvent, BisectEventSink, BisectOptions, BisectReport,
    BisectUnsupportedReason, TrialKind, TrialRecord, TrialVerdict,
};
use crate::compat::instance_forge_descriptor;
use crate::data_format::GuardMode;
use crate::error::CoreError;
use crate::facade::Petalfall;
use crate::launch::{LaunchEvent, LaunchFailed, TrialLaunch};
use crate::modfs::{MODS_DIR, try_exists};

/// 各轮跑完之后的结果，组装报告用。
struct Outcome {
    /// 按文件名排序。
    candidates: Vec<String>,
    conclusion: BisectConclusion,
    trials: Vec<TrialRecord>,
}

/// 一轮试跑跑完（没被取消）的结果。
struct TrialDone {
    judged: JudgedTrial,
    session_log: Option<PathBuf>,
}

impl Petalfall {
    /// 崩溃排查（见 [`crate::bisect`]）。取消经快照上挂的令牌：试跑中的游戏被结束、副本工作目录删掉后以取消返回。
    /// 实例不存在报 `VersionNotInstalled`；没装加载器或没有启用的 Mod 报 `BisectUnsupported`；放不下副本报
    /// `BisectNoSpace`；某一轮起不来时原样交出那次启动失败。占用槽与实例锁由调用方负责。
    pub async fn crash_bisect(
        &self,
        version_id: &str,
        events: &BisectEventSink,
    ) -> Result<BisectReport, LaunchFailed> {
        self.crash_bisect_with(version_id, events, BisectOptions::default())
            .await
    }

    /// 删掉当前游戏目录里排查留下的整个 `.petalfall/bisect`；不存在不是错误。只在没有排查进行时调用。
    pub async fn discard_bisect_leftovers(&self) -> crate::error::Result<()> {
        Sandbox::remove_all(self.game_dir()).await
    }

    /// [`Petalfall::crash_bisect`] 的可调版本，测试用。
    pub(crate) async fn crash_bisect_with(
        &self,
        version_id: &str,
        events: &BisectEventSink,
        options: BisectOptions,
    ) -> Result<BisectReport, LaunchFailed> {
        // 副本写在游戏目录的元数据区里：记号比这一版新的目录这一版不能往里写。
        self.guard_game_dir(GuardMode::Use).await?;
        let working_dir = self.bisect_source(version_id).await?;

        let progress: CopyProgress = {
            let events = events.clone();
            Arc::new(move |copied_bytes, total_bytes| {
                let _ = events.send(BisectEvent::Copying {
                    copied_bytes,
                    total_bytes,
                });
            })
        };
        let created = Sandbox::create(
            self.game_dir(),
            version_id,
            &working_dir,
            self.cancel_token(),
            progress,
        )
        .await;
        let sandbox = match created {
            Ok(sandbox) => sandbox,
            Err(err) => {
                let _ = events.send(BisectEvent::Cleaning);
                // 没建成就拿不到副本的句柄，只能删整个排查目录。建副本时先清掉了上一次留下的，里面只有这一次的
                // 半成品，没有要留的日志。
                if let Err(cleanup) = Sandbox::remove_all(self.game_dir()).await {
                    tracing::warn!(
                        error = %error_with_causes(&cleanup),
                        version = %version_id,
                        "建副本失败后删除排查目录失败，留到落樱下次打开时删除"
                    );
                }
                return Err(err.into());
            }
        };

        let outcome = self.bisect_in(&sandbox, version_id, events, &options).await;
        let _ = events.send(BisectEvent::Cleaning);
        // 删不掉（多半是文件还被别的进程占着）既不挡下已经得出的结论，也不盖住原来的错误：落樱下次打开时整个排查
        // 目录都会被删掉。
        if let Err(err) = sandbox.discard_work().await {
            tracing::warn!(
                error = %error_with_causes(&err),
                version = %version_id,
                "删除排查副本的工作目录失败，留到落樱下次打开时删除"
            );
        }
        let Outcome {
            candidates,
            conclusion,
            trials,
        } = outcome?;
        Ok(BisectReport {
            version_id: version_id.to_owned(),
            candidates,
            conclusion,
            trials,
            logs_dir: sandbox.logs_root().display().to_string(),
        })
    }

    /// 排查的前提：实例在、装了加载器、此刻的工作目录里 mods 有启用的 jar。返回这个工作目录（副本的复制源）。
    async fn bisect_source(&self, version_id: &str) -> Result<PathBuf, LaunchFailed> {
        let version = self.instance_version(version_id).await?;
        if !version.has_mod_loader() {
            return Err(unsupported(version_id, BisectUnsupportedReason::NoLoader).into());
        }
        let working_dir = self.resolve_working_dir(version_id).await?.working_dir;
        if !has_enabled_jar(&working_dir.join(MODS_DIR)).await? {
            return Err(unsupported(version_id, BisectUnsupportedReason::NoEnabledMods).into());
        }
        Ok(working_dir)
    }

    /// 在建好的副本上扫候选、逐轮试跑直到得出结论。不删副本，由调用方收尾。
    async fn bisect_in(
        &self,
        sandbox: &Sandbox,
        version_id: &str,
        events: &BisectEventSink,
        options: &BisectOptions,
    ) -> Result<Outcome, LaunchFailed> {
        // 候选取副本里的：原实例在复制期间仍可能被改动，二分只认副本此刻的样子。
        let mods_dir = sandbox.work_dir().join(MODS_DIR);
        let mods = if try_exists(&mods_dir).await? {
            let version = self.instance_version(version_id).await?;
            scan_mods_dir(&mods_dir, instance_forge_descriptor(&version))
                .await
                .map_err(CoreError::from)?
        } else {
            Vec::new()
        };
        let graph = ModGraph::from_scan(&mods);
        let order = graph.candidates().to_vec();
        if order.is_empty() {
            return Err(unsupported(version_id, BisectUnsupportedReason::NoEnabledMods).into());
        }
        let mut candidates = order.clone();
        candidates.sort();
        let mut planner = BisectPlanner::new(graph, options.max_search_trials);

        let mut calibration: Option<Calibration> = None;
        let mut trials: Vec<TrialRecord> = Vec::new();
        let mut index = 0;
        while let Some(planned) = planner.next() {
            if self.is_cancelled() {
                return Err(cancelled_error());
            }
            index += 1;
            sandbox.apply_enabled(&order, &planned.enabled).await?;
            let _ = events.send(BisectEvent::TrialStarted {
                index,
                kind: planned.kind,
                enabled: count(planned.enabled.len()),
                suspects: planned.suspects,
            });
            let done = self
                .run_trial(
                    sandbox,
                    version_id,
                    index,
                    &planned,
                    calibration.as_ref(),
                    options,
                    events,
                )
                .await?;
            let verdict = match done.judged.outcome {
                TrialOutcome::Closed => {
                    tracing::info!(version = %version_id, index, "试跑中游戏被正常关闭，排查停止");
                    return Ok(Outcome {
                        candidates,
                        conclusion: BisectConclusion::WindowClosed,
                        trials,
                    });
                }
                TrialOutcome::Verdict(verdict) => verdict,
            };
            if planned.kind == TrialKind::Baseline && verdict == TrialVerdict::Reproduced {
                calibration = Some(done.judged.calibration());
            }
            tracing::info!(
                version = %version_id,
                index,
                kind = ?planned.kind,
                enabled = planned.enabled.len(),
                verdict = ?verdict,
                duration_ms = done.judged.duration_ms,
                "排查试跑判定"
            );
            let record = TrialRecord {
                index,
                kind: planned.kind,
                enabled: planned.enabled,
                verdict,
                duration_ms: done.judged.duration_ms,
                categories: done.judged.categories,
                session_log: done.session_log.map(|path| path.display().to_string()),
            };
            let _ = events.send(BisectEvent::TrialFinished {
                record: record.clone(),
            });
            trials.push(record);
            planner.record(verdict);
        }
        Ok(Outcome {
            candidates,
            conclusion: planner.conclusion(),
            trials,
        })
    }

    /// 拉起一轮试跑并等它结束：边收游戏输出边问判定该不该提前结束它，到点或取消时结束游戏，等收尾后判定。
    /// 取消时以取消返回，不判定。
    #[allow(clippy::too_many_arguments)]
    async fn run_trial(
        &self,
        sandbox: &Sandbox,
        version_id: &str,
        index: u32,
        planned: &PlannedTrial,
        calibration: Option<&Calibration>,
        options: &BisectOptions,
        events: &BisectEventSink,
    ) -> Result<TrialDone, LaunchFailed> {
        let logs_dir = sandbox.trial_logs_dir(index);
        let (game_log, mut lines) = mpsc::unbounded_channel::<Vec<LogLine>>();
        // 启动阶段的事件不往外转：排查的进度只到「第几轮、在启动还是在运行」，启动器日志已写进这一轮的会话日志。
        let (launch_events, _) = mpsc::unbounded_channel::<LaunchEvent>();
        let run = self
            .launch_trial(
                TrialLaunch {
                    version_id,
                    working_dir: sandbox.work_dir(),
                    logs_dir: &logs_dir,
                    game_log,
                    java_override: options.java.clone(),
                },
                &launch_events,
            )
            .await?;
        let _ = events.send(BisectEvent::TrialRunning { index });

        let clock = run.clock();
        let kill = run.kill_switch();
        let mut judge = TrialJudge::new(
            planned.kind,
            calibration,
            run.running_since(),
            options.timing,
        );
        let finish = run.finish();
        tokio::pin!(finish);
        let cancel = async {
            match self.cancel_token() {
                Some(token) => token.cancelled().await,
                None => std::future::pending().await,
            }
        };
        tokio::pin!(cancel);
        let mut ticks = tokio::time::interval(options.timing.tick);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);

        let mut output_open = true;
        let mut cancelled = false;
        let mut stopping = false;
        let finished = loop {
            tokio::select! {
                finished = &mut finish => break finished,
                batch = lines.recv(), if output_open => match batch {
                    Some(batch) => feed(&mut judge, &batch),
                    None => output_open = false,
                },
                _ = ticks.tick() => {}
                () = &mut cancel, if !cancelled => cancelled = true,
            }
            if !stopping && (cancelled || judge.should_pass(clock.now())) {
                stopping = true;
                request_stop(kill.clone(), version_id, index);
            }
        };
        // 退出前最后几行可能还在通道里：就绪标记见没见到要算上它们。
        while let Ok(batch) = lines.try_recv() {
            feed(&mut judge, &batch);
        }
        for problem in &finished.problems {
            tracing::warn!(
                error = %error_with_causes(problem),
                version = %version_id,
                index,
                "排查试跑收尾时遇到问题"
            );
        }
        if cancelled {
            return Err(cancelled_error());
        }
        let judged = judge.finish(&finished.exit, finished.crash.as_ref());
        Ok(TrialDone {
            judged,
            session_log: finished.session_log,
        })
    }
}

fn feed(judge: &mut TrialJudge, batch: &[LogLine]) {
    for line in batch {
        judge.on_line(line.at, &line.text);
    }
}

/// 请求结束试跑中的游戏，不在原地等回执：回执要由正在等进程退出的 `finish` 接手发出，同一个循环里原地等它会
/// 互相卡住。结束失败时进程还在，循环照常等它自己退出。
fn request_stop(kill: KillSwitch, version_id: &str, index: u32) {
    let version_id = version_id.to_owned();
    tokio::spawn(async move {
        if let Err(err) = kill.kill().await {
            tracing::error!(
                error = %error_with_causes(&err),
                version = %version_id,
                index,
                "结束排查试跑中的游戏失败"
            );
        }
    });
}

/// mods 目录里有没有启用的 jar。只看顶层的普通文件（不跟随链接），与副本扫出的候选同一口径；目录不在即没有。
async fn has_enabled_jar(mods_dir: &Path) -> crate::error::Result<bool> {
    let io = |source: std::io::Error| {
        CoreError::Base(petalfall_base::Error::Io {
            path: mods_dir.to_owned(),
            source,
        })
    };
    let mut entries = match tokio::fs::read_dir(mods_dir).await {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(io(err)),
    };
    while let Some(entry) = entries.next_entry().await.map_err(io)? {
        if entry.file_name().to_string_lossy().ends_with(".jar")
            && entry.file_type().await.map_err(io)?.is_file()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn unsupported(version_id: &str, reason: BisectUnsupportedReason) -> CoreError {
    CoreError::BisectUnsupported {
        version_id: version_id.to_owned(),
        reason,
    }
}

fn cancelled_error() -> LaunchFailed {
    petalfall_download::Error::Cancelled.into()
}

fn count(len: usize) -> u32 {
    u32::try_from(len).expect("候选个数不会超过 u32")
}

#[cfg(all(test, windows))]
mod tests {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use petalfall_launch::logfile::logs_dir;
    use tokio::sync::mpsc;

    use super::super::{
        BisectConclusion, BisectEvent, BisectOptions, BisectReport, BisectTiming,
        MAX_SEARCH_TRIALS, TrialKind, TrialRecord, TrialVerdict,
    };
    use super::Sandbox;
    use crate::CancellationToken;
    use crate::config::{MemorySettings, PetalfallConfig};
    use crate::facade::Petalfall;
    use crate::launch::{JavaChoice, LaunchFailed};

    const ID: &str = "1.20.1-forge";
    const BAD: &str = "bad.jar";

    /// 冒充 java 的批处理里游戏的行为。
    #[derive(Clone, Copy)]
    enum Game {
        /// 工作目录的 `mods\bad.jar` 在就崩，否则正常加载。
        CrashWithBad,
        /// 无论启用什么都崩。
        AlwaysCrash,
        /// 从不崩。
        NeverCrash,
    }

    /// 冒充 java 的批处理：`-version` 时按真 JDK 的格式报 17；当作游戏时崩溃就打崩溃报告头、以 1 退出，不崩就
    /// 打就绪标记后原地空转等被结束。空转不借 ping 之类的子进程：结束只结束批处理自己，子进程会留下来占着输出
    /// 管道和工作目录。
    fn fake_java(dir: &Path, game: Game) -> PathBuf {
        let crash_when = match game {
            Game::CrashWithBad => "if exist \"mods\\bad.jar\" goto crash\r\n",
            Game::AlwaysCrash => "goto crash\r\n",
            Game::NeverCrash => "",
        };
        let path = dir.join("fake-java.cmd");
        let script = format!(
            "@echo off\r\n\
             if \"%~1\"==\"-version\" goto version\r\n\
             {crash_when}\
             echo [12:00:00] [Sound Library Loader/INFO]: Sound engine started\r\n\
             :spin\r\n\
             goto spin\r\n\
             :crash\r\n\
             echo ---- Minecraft Crash Report ----\r\n\
             echo // Who set us up the TNT?\r\n\
             exit /b 1\r\n\
             :version\r\n\
             >&2 echo openjdk version \"17.0.8\" 2023-07-18\r\n\
             >&2 echo OpenJDK 64-Bit Server VM (build 17.0.8+7, mixed mode)\r\n\
             exit /b 0\r\n"
        );
        std::fs::write(&path, script).unwrap();
        path
    }

    /// 毫秒级的时限：基准不崩时 `baseline_cap` 后判没复现。
    fn options(java: PathBuf, baseline_cap: Duration) -> BisectOptions {
        BisectOptions {
            timing: BisectTiming {
                baseline_cap,
                ready_grace: Duration::from_millis(200),
                min_margin: Duration::from_millis(300),
                tick: Duration::from_millis(25),
            },
            max_search_trials: MAX_SEARCH_TRIALS,
            java: Some(JavaChoice::Path(java)),
        }
    }

    struct Fixture {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        game_dir: PathBuf,
        petalfall: Petalfall,
        /// 原实例的 mods 目录。
        mods: PathBuf,
    }

    /// 靠 FMLTweaker 认出来的 Forge 实例（不带库文件，启动时没有东西要下载），mods 里放 `jars`，另有一个停用的。
    async fn fixture(jars: &[&str]) -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let game_dir = root.join(".minecraft");
        let version_dir = game_dir.join("versions").join(ID);
        std::fs::create_dir_all(&version_dir).unwrap();
        std::fs::write(
            version_dir.join(format!("{ID}.json")),
            format!(
                r#"{{"id":"{ID}","type":"release","clientVersion":"1.20.1","mainClass":"net.minecraft.launchwrapper.Launch","javaVersion":{{"component":"java-runtime-gamma","majorVersion":17}},"minecraftArguments":"--username ${{auth_player_name}} --tweakClass net.minecraftforge.fml.common.launcher.FMLTweaker"}}"#
            ),
        )
        .unwrap();
        std::fs::write(version_dir.join(format!("{ID}.jar")), b"jar").unwrap();
        // 关掉自动分配：最大堆不随本机此刻的空闲内存漂移，启动日志里不多出内存提醒。
        let config = PetalfallConfig {
            memory: MemorySettings {
                auto: false,
                ..MemorySettings::default()
            },
            ..PetalfallConfig::default()
        };
        let petalfall = Petalfall::for_test(config, root.clone(), game_dir.clone());
        let mods = petalfall
            .resolve_working_dir(ID)
            .await
            .unwrap()
            .working_dir
            .join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        for jar in jars {
            std::fs::write(mods.join(jar), format!("jar {jar}")).unwrap();
        }
        std::fs::write(mods.join("off.jar.disabled"), b"jar off").unwrap();
        Fixture {
            _tmp: tmp,
            root,
            game_dir,
            petalfall,
            mods,
        }
    }

    /// 原实例里排查不该碰的东西：mods 目录与会话日志目录，文件名到内容；目录不在为 `None`。
    fn untouched(fx: &Fixture) -> [Option<BTreeMap<String, Vec<u8>>>; 2] {
        let logs = logs_dir(&fx.game_dir.join("versions").join(ID));
        [files_in(&fx.mods), files_in(&logs)]
    }

    fn files_in(dir: &Path) -> Option<BTreeMap<String, Vec<u8>>> {
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
            Err(err) => panic!("读 {} 失败：{err}", dir.display()),
        };
        Some(
            entries
                .map(|entry| {
                    let entry = entry.unwrap();
                    (
                        entry.file_name().to_string_lossy().into_owned(),
                        std::fs::read(entry.path()).unwrap(),
                    )
                })
                .collect(),
        )
    }

    fn work_dir(fx: &Fixture) -> PathBuf {
        Sandbox::root_in(&fx.game_dir).join("work")
    }

    /// 一次排查最多等多久。
    const BISECT_TIMEOUT: Duration = Duration::from_secs(120);

    /// 跑完一次排查，收齐它推出的全部事件。
    async fn bisect(
        petalfall: &Petalfall,
        options: BisectOptions,
    ) -> (Result<BisectReport, LaunchFailed>, Vec<BisectEvent>) {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let result = tokio::time::timeout(
            BISECT_TIMEOUT,
            petalfall.crash_bisect_with(ID, &tx, options),
        )
        .await
        .expect("排查应在两分钟内结束");
        drop(tx);
        let mut events = Vec::new();
        while let Some(event) = rx.recv().await {
            events.push(event);
        }
        (result, events)
    }

    /// 事件与报告对得上：先复制、最后删副本；每一轮依次是开始、进程起来、判定，轮次从 1 连续编号，判定事件带的
    /// 记录就是报告里的那一条。
    fn assert_events_match(events: &[BisectEvent], report: &BisectReport) {
        assert!(
            matches!(events.first(), Some(BisectEvent::Copying { .. })),
            "{events:?}"
        );
        assert_eq!(events.last(), Some(&BisectEvent::Cleaning));
        let indices: Vec<u32> = report.trials.iter().map(|trial| trial.index).collect();
        assert_eq!(
            indices,
            (1..=count(report.trials.len())).collect::<Vec<_>>()
        );
        let steps: Vec<(u32, &str)> = events
            .iter()
            .filter_map(|event| match event {
                BisectEvent::TrialStarted { index, .. } => Some((*index, "started")),
                BisectEvent::TrialRunning { index } => Some((*index, "running")),
                BisectEvent::TrialFinished { record } => Some((record.index, "finished")),
                BisectEvent::Copying { .. } | BisectEvent::Cleaning => None,
            })
            .collect();
        let expected: Vec<(u32, &str)> = indices
            .iter()
            .flat_map(|&index| [(index, "started"), (index, "running"), (index, "finished")])
            .collect();
        assert_eq!(steps, expected);
        let recorded: Vec<&TrialRecord> = events
            .iter()
            .filter_map(|event| match event {
                BisectEvent::TrialFinished { record } => Some(record),
                _ => None,
            })
            .collect();
        assert_eq!(recorded, report.trials.iter().collect::<Vec<_>>());
    }

    fn count(len: usize) -> u32 {
        u32::try_from(len).unwrap()
    }

    fn kinds_and_verdicts(report: &BisectReport) -> Vec<(TrialKind, TrialVerdict)> {
        report
            .trials
            .iter()
            .map(|trial| (trial.kind, trial.verdict))
            .collect()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn finds_the_crashing_mod_and_leaves_the_instance_alone() {
        let fx = fixture(&["a.jar", "b.jar", BAD, "c.jar"]).await;
        let before = untouched(&fx);
        let java = fake_java(&fx.root, Game::CrashWithBad);
        // 启用 bad.jar 的轮次要自己崩出来才算复现：按 300 毫秒的余量，满载的机器上晚崩几百毫秒就会被按时间判成通过。
        // 余量放到排查的总时限之外，崩溃的轮次只看进程自己崩没崩；通过的轮次照旧由就绪标记加宽限判定，不会变慢。
        let mut options = options(java, Duration::from_secs(30));
        options.timing.min_margin = BISECT_TIMEOUT;

        let (result, events) = bisect(&fx.petalfall, options).await;
        let report = result.unwrap();

        assert_eq!(
            report.conclusion,
            BisectConclusion::Found {
                culprits: vec![BAD.to_owned()],
                disable: vec![BAD.to_owned()],
                verified: true,
            }
        );
        assert_eq!(report.version_id, ID);
        assert_eq!(report.candidates, ["a.jar", "b.jar", BAD, "c.jar"]);
        // 四个候选：基准、全部停用、二分、复跑，不超过 3 + 2⌈log2 4⌉ 轮。
        assert!(report.trials.len() <= 7, "{:?}", report.trials);
        let kinds: Vec<TrialKind> = report.trials.iter().map(|trial| trial.kind).collect();
        assert_eq!(kinds.first(), Some(&TrialKind::Baseline));
        assert_eq!(kinds.get(1), Some(&TrialKind::NoMods));
        assert_eq!(kinds.last(), Some(&TrialKind::Verify));
        // 副本里 bad.jar 启用的每一轮都崩、停用的每一轮都撑到被结束：启停确实落在副本上，判定与之对得上。
        for trial in &report.trials {
            let expected = if trial.enabled.iter().any(|jar| jar == BAD) {
                TrialVerdict::Reproduced
            } else {
                TrialVerdict::Passed
            };
            assert_eq!(trial.verdict, expected, "{trial:?}");
            let log = trial.session_log.as_deref().expect("每一轮都有会话日志");
            assert!(Path::new(log).starts_with(&report.logs_dir), "{log}");
        }
        assert_events_match(&events, &report);

        assert!(!work_dir(&fx).exists(), "副本工作目录应已删除");
        assert!(Path::new(&report.logs_dir).is_dir(), "各轮日志应留下");
        assert_eq!(untouched(&fx), before);
        assert!(
            fx.petalfall.last_crash(ID).await.unwrap().is_none(),
            "试跑的崩溃不该存成原实例的崩溃报告"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_baseline_that_does_not_crash_is_not_reproduced() {
        let fx = fixture(&["a.jar", "b.jar"]).await;
        let before = untouched(&fx);
        let java = fake_java(&fx.root, Game::CrashWithBad);

        let (result, events) =
            bisect(&fx.petalfall, options(java, Duration::from_millis(800))).await;
        let report = result.unwrap();

        assert_eq!(report.conclusion, BisectConclusion::NotReproduced);
        assert_eq!(
            kinds_and_verdicts(&report),
            [(TrialKind::Baseline, TrialVerdict::Passed)]
        );
        assert_eq!(report.trials[0].enabled, ["a.jar", "b.jar"]);
        assert_events_match(&events, &report);
        assert!(!work_dir(&fx).exists());
        assert_eq!(untouched(&fx), before);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn crashing_with_every_mod_disabled_is_not_mod_related() {
        let fx = fixture(&["a.jar", "b.jar"]).await;
        let before = untouched(&fx);
        let java = fake_java(&fx.root, Game::AlwaysCrash);
        // 两轮的游戏都只会自己崩。基准一起来就崩，量出的标尺很短，按 300 毫秒的余量，全部停用那一轮在满载的机器上
        // 晚起来几百毫秒就会被按时间判成通过、结束掉。两道按时间判通过的时限都放到排查的总时限之外，判定只看进程
        // 自己崩没崩。
        let mut options = options(java, BISECT_TIMEOUT);
        options.timing.min_margin = BISECT_TIMEOUT;

        let (result, events) = bisect(&fx.petalfall, options).await;
        let report = result.unwrap();

        assert_eq!(report.conclusion, BisectConclusion::NotModRelated);
        assert_eq!(
            kinds_and_verdicts(&report),
            [
                (TrialKind::Baseline, TrialVerdict::Reproduced),
                (TrialKind::NoMods, TrialVerdict::Reproduced),
            ]
        );
        assert_eq!(report.trials[1].enabled, Vec::<String>::new());
        assert_events_match(&events, &report);
        assert!(!work_dir(&fx).exists());
        assert_eq!(untouched(&fx), before);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancelling_mid_trial_ends_the_game_and_removes_the_copy() {
        let fx = fixture(&["a.jar", "b.jar"]).await;
        let before = untouched(&fx);
        let java = fake_java(&fx.root, Game::NeverCrash);
        let token = CancellationToken::new();
        let petalfall = fx.petalfall.clone().with_cancel(token.clone());
        // 基准时限放到一分钟：这一轮只会因为取消而结束。
        let options = options(java, Duration::from_secs(60));

        let (tx, mut rx) = mpsc::unbounded_channel();
        let run = petalfall.crash_bisect_with(ID, &tx, options);
        tokio::pin!(run);
        let mut events = Vec::new();
        loop {
            tokio::select! {
                result = &mut run => panic!("取消之前排查不该结束：{:?}", result.map(|report| report.conclusion)),
                event = rx.recv() => {
                    let event = event.expect("排查进行中事件通道不会关闭");
                    let running = matches!(event, BisectEvent::TrialRunning { index: 1 });
                    events.push(event);
                    if running {
                        break;
                    }
                }
            }
        }
        token.cancel();
        let result = tokio::time::timeout(Duration::from_secs(30), run)
            .await
            .expect("取消后应很快结束");
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }

        let err = result.map(|report| report.conclusion).unwrap_err();
        assert!(err.is_cancelled(), "{err:?}");
        // 副本工作目录是试跑游戏的当前目录：进程还在时 Windows 删不掉它，删掉了就说明游戏已被结束。
        assert!(!work_dir(&fx).exists(), "副本工作目录应已删除");
        assert_eq!(events.last(), Some(&BisectEvent::Cleaning));
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, BisectEvent::TrialFinished { .. })),
            "被取消的一轮不该有判定：{events:?}"
        );
        assert_eq!(untouched(&fx), before);
    }
}
