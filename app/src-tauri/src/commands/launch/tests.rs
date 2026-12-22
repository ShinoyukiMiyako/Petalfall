use super::*;
use crate::commands::tasks::current_game_dir;
use petalfall_core::{FailureCode, LaunchFailure, LogStream, OtherSession};
use std::collections::BTreeMap;

fn progress(total: u64, finished: u64) -> DownloadProgress {
    DownloadProgress {
        total,
        finished,
        bytes: finished * 100,
        total_bytes: Some(total * 100),
        transferred: finished * 100,
        speed: 50,
    }
}

fn exit(version_id: &str, code: Option<i32>, crashed: bool, killed: bool) -> GameExit {
    GameExit {
        version_id: version_id.to_owned(),
        exit_code: code,
        crashed,
        killed,
        duration_ms: 61_000,
    }
}

#[test]
fn translated_stage_index_never_goes_back_and_downloads_belong_to_stage_four() {
    let mut translator = PhaseTranslator::new("t-1".into(), "1.21".into());
    let script = vec![
        LaunchEvent::Stage(LaunchStage::VerifyAccount),
        LaunchEvent::Stage(LaunchStage::CheckJava),
        LaunchEvent::Log {
            at: 5,
            level: LauncherLevel::Warn,
            text: "路径含中文".into(),
        },
        LaunchEvent::Stage(LaunchStage::VerifyFiles),
        LaunchEvent::Stage(LaunchStage::CompleteLibraries),
        LaunchEvent::Stage(LaunchStage::DownloadMissing),
        LaunchEvent::Download(progress(10, 3)),
        LaunchEvent::Download(progress(10, 10)),
        LaunchEvent::Stage(LaunchStage::ExtractNatives),
        LaunchEvent::Stage(LaunchStage::BuildArguments),
        LaunchEvent::Stage(LaunchStage::SpawnProcess),
        LaunchEvent::Stage(LaunchStage::Running),
    ];
    let mut indices = Vec::new();
    for event in script {
        if let Outgoing::Phase(payload) = translator.translate(event) {
            assert_eq!(payload.task_id, "t-1");
            if let Some(download) = &payload.download {
                assert_eq!(payload.stage_index, 4);
                assert_eq!(payload.phase, LaunchPhase::Downloading);
                assert_eq!(download.total, 10);
            }
            indices.push(payload.stage_index);
        }
    }
    assert_eq!(indices, vec![0, 1, 2, 3, 4, 4, 4, 5, 6, 7, 8]);
    assert!(indices.windows(2).all(|w| w[0] <= w[1]));
}

#[test]
fn phase_payload_serializes_snake_case_and_omits_absent_download() {
    let mut translator = PhaseTranslator::new("t-9".into(), "1.21".into());
    let Outgoing::Phase(stage) =
        translator.translate(LaunchEvent::Stage(LaunchStage::DownloadMissing))
    else {
        panic!("阶段事件应译成阶段负载");
    };
    assert_eq!(
        serde_json::to_value(&stage).unwrap(),
        json!({ "task_id": "t-9", "phase": "downloading", "stage_index": 4 })
    );
    let Outgoing::Phase(download) = translator.translate(LaunchEvent::Download(progress(4, 1)))
    else {
        panic!("进度应译成阶段负载");
    };
    assert_eq!(
        serde_json::to_value(&download).unwrap(),
        json!({
            "task_id": "t-9",
            "phase": "downloading",
            "stage_index": 4,
            "download": { "total": 4, "finished": 1, "bytes": 100, "total_bytes": 400, "speed": 50 }
        })
    );
}

#[test]
fn launcher_and_game_lines_share_one_shape() {
    let mut translator = PhaseTranslator::new("t".into(), "1.21".into());
    let launcher = translator.translate(LaunchEvent::Log {
        at: 1_700,
        level: LauncherLevel::Warn,
        text: "w".into(),
    });
    assert_eq!(
        launcher,
        Outgoing::Log(GameLogDto {
            session_id: "t".into(),
            version_id: "1.21".into(),
            lines: vec![LogLineDto {
                at: 1_700,
                source: LogSource::Launcher,
                level: LauncherLevel::Warn,
                text: "w".into(),
            }],
        })
    );
    let batch = game_log(
        "reattach-4242-133000000000000000",
        "1.21",
        vec![
            LogLine {
                at: 10,
                stream: LogStream::Stdout,
                text: "[main/INFO]: hi".into(),
            },
            LogLine {
                at: 11,
                stream: LogStream::Stderr,
                text: "[Render thread/ERROR]: boom".into(),
            },
        ],
    );
    assert_eq!(
        serde_json::to_value(&batch).unwrap(),
        json!({
            "session_id": "reattach-4242-133000000000000000",
            "version_id": "1.21",
            "lines": [
                { "at": 10, "source": "game", "level": "info", "text": "[main/INFO]: hi" },
                { "at": 11, "source": "game", "level": "error", "text": "[Render thread/ERROR]: boom" }
            ]
        })
    );
}

/// 推进 `work` 一下：还没做完为真。
async fn pending<F: Future + Unpin>(work: &mut F) -> bool {
    tokio::select! {
        biased;
        _ = work => false,
        () = std::future::ready(()) => true,
    }
}

fn unix_now() -> u64 {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    u64::try_from(elapsed.as_millis()).unwrap()
}

/// 测完（含失败）结束掉还在跑的假游戏，不留给系统等它自己退出。
struct Games(Vec<std::process::Child>);

impl Drop for Games {
    fn drop(&mut self) {
        for child in &mut self.0 {
            if let Err(err) = child.kill() {
                eprintln!("结束假游戏 {} 失败：{err}", child.id());
            }
        }
    }
}

/// 两个跑着的假游戏：甲的记录在旧位置，乙的在新目录，两个实例都在当前游戏目录里。
struct TwoRecords {
    _dir: tempfile::TempDir,
    facade: Facade,
    petalfall: Petalfall,
    files: [RecordFile; 2],
    ids: [String; 2],
    _games: Games,
}

async fn two_records() -> TwoRecords {
    let dir = tempfile::tempdir().unwrap();
    let facade = facade_with(dir.path(), &[("甲", None), ("乙", None)]);
    let petalfall = facade.snapshot().await;
    let game_dir = petalfall.game_dir().to_path_buf();
    let games = Games(vec![test_games::spawn(), test_games::spawn()]);
    let started = unix_now();
    let a = test_games::record(&games.0[0], "甲", &game_dir, None, started);
    let b = test_games::record(&games.0[1], "乙", &game_dir, None, started);
    let files = [
        petalfall
            .save_running_record(RecordSlot::Legacy, &a)
            .await
            .unwrap(),
        petalfall
            .save_running_record(RecordSlot::Dir, &b)
            .await
            .unwrap(),
    ];
    TwoRecords {
        _dir: dir,
        facade,
        petalfall,
        files,
        ids: [reattach_session_id(&a), reattach_session_id(&b)],
        _games: games,
    }
}

/// 开机接回，交回接回的各局。
async fn boot(petalfall: &Petalfall, running: &RunningGame, locks: &InstanceLocks) -> Vec<Adopted> {
    let mut adopted = Vec::new();
    reattach_records(
        petalfall,
        running,
        locks,
        |_, _| None,
        |ticket, watched, run| {
            adopted.push(Adopted {
                ticket,
                watched,
                run,
            })
        },
    )
    .await;
    adopted
}

/// 开机时旧位置与新目录各有一份对得上的记录：两局都接回、都进会话表，共用工作目录也照样接回，各自登记 natives
/// 目录与最大堆。坏记录改名留存后交给前端。开机就来问的前端要等接回全部做完才答，答两局，坏记录只交第一次。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_reattaches_both_records_and_answers_only_once_done() {
    let t = two_records().await;
    std::fs::write(
        t.petalfall.running_records_dir().join("1-2.json"),
        b"{ broken",
    )
    .unwrap();
    let running = RunningGame::default();
    let locks = InstanceLocks::default();

    let asking = running_game_now(&running);
    tokio::pin!(asking);
    assert!(pending(&mut asking).await, "接回开始之前不应作答");
    let adopted = boot(&t.petalfall, &running, &locks).await;
    assert!(pending(&mut asking).await, "放行之前不应作答");
    running.mark_startup_done();
    let first = asking.await.unwrap();
    assert_eq!(
        first
            .games
            .iter()
            .map(|game| (
                game.session_id.as_str(),
                game.version_id.as_str(),
                game.reattached
            ))
            .collect::<Vec<_>>(),
        [
            (t.ids[0].as_str(), "甲", true),
            (t.ids[1].as_str(), "乙", true)
        ]
    );
    assert_eq!(
        first
            .broken_records
            .iter()
            .map(|broken| broken.moved_to.clone())
            .collect::<Vec<_>>(),
        [Some(
            t.petalfall
                .running_records_dir()
                .join("1-2.broken.json")
                .display()
                .to_string()
        )]
    );
    let second = running_game_now(&running).await.unwrap();
    assert_eq!(second.games.len(), 2);
    assert!(second.broken_records.is_empty(), "坏记录只交一次");

    assert_eq!(
        adopted
            .iter()
            .map(|game| game.watched.record.clone())
            .collect::<Vec<_>>(),
        [Some(t.files[0].clone()), Some(t.files[1].clone())]
    );
    assert_eq!(locks.activity("甲"), Some(InstanceActivity::Running));
    assert_eq!(locks.activity("乙"), Some(InstanceActivity::Running));
    // 两局的工作目录都是游戏目录，接回不判工作目录，照样都进表；各自登记了 natives 目录与记录里的最大堆。
    assert_eq!(
        running.sessions.others("t-丙"),
        OtherSessions {
            running: ["甲", "乙"]
                .map(|id| OtherSession {
                    version_id: id.to_owned(),
                    max_heap_mb: 4096,
                    natives_dir: Some(t.petalfall.natives_dir_for(id)),
                })
                .into()
        }
    );
}

/// 按会话 id 结束一局：查不到的 id 什么都不动；结束甲之后乙还在表里、还在跑，甲收尾只删它自己那份记录。
/// 乙还在跑时再启动甲被拒：两个都不隔离，工作目录都是游戏目录，被拒后甲的占用随之放开；乙也退出后才行。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_a_game_ends_only_that_game_and_deletes_only_its_record() {
    let t = two_records().await;
    let running = RunningGame::default();
    let locks = InstanceLocks::default();
    let tasks = TaskRegistry::default();
    let mut adopted = boot(&t.petalfall, &running, &locks).await.into_iter();
    running.mark_startup_done();

    stop_session(&running, "reattach-0-0").await.unwrap();
    assert_eq!(
        running.sessions.running().len(),
        2,
        "查不到的 id 不动任何一局"
    );

    for (index, game) in [0, 1].into_iter().zip(adopted.by_ref()) {
        let Adopted {
            ticket,
            watched,
            run,
        } = game;
        let exits = std::cell::RefCell::new(Vec::new());
        let (_, stopped) = tokio::join!(
            watch(
                &t.facade,
                watched,
                run.finish(),
                || running.sessions.release(ticket),
                |exit| exits.borrow_mut().push(exit),
                |_| {},
            ),
            stop_session(&running, &t.ids[index]),
        );
        stopped.unwrap();
        let exits = exits.into_inner();
        assert_eq!(exits.len(), 1);
        assert_eq!(exits[0].session_id, t.ids[index]);
        assert!(exits[0].killed);
        assert!(!t.files[index].path.exists(), "这一局的记录已删");
        if index == 0 {
            assert!(t.files[1].path.exists(), "另一局的记录还在");
            assert_eq!(
                running
                    .sessions
                    .running()
                    .into_iter()
                    .map(|(id, _)| id)
                    .collect::<Vec<_>>(),
                [t.ids[1].clone()]
            );
            let err = admit_launch(&running, &t.facade, &locks, &tasks, "t-甲", "甲")
                .await
                .err()
                .unwrap();
            assert_eq!(err.code, BUSY);
            assert_eq!(
                err.detail,
                Some(json!({ "reason": "working_dir", "version_id": "乙", "phase": "running" }))
            );
            assert_eq!(locks.activity("甲"), None);
            assert!(!tasks.is_running("t-甲"));
        }
    }
    assert!(running.sessions.occupants().is_empty());
    assert!(
        admit_launch(&running, &t.facade, &locks, &tasks, "t-甲", "甲")
            .await
            .is_ok()
    );
}

/// 旧位置那份记录的实例开机时被占着：只跳过它，记录原样留着，新目录那一局照接。旧位置随即被钉住：乙退出、
/// 表空出来之后新的一局照样写新目录，旧位置那份逐字节不变。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_legacy_record_left_behind_pins_the_legacy_place() {
    let t = two_records().await;
    let running = RunningGame::default();
    let locks = InstanceLocks::default();
    let legacy = std::fs::read(&t.files[0].path).unwrap();

    let held = locks.acquire("甲", InstanceActivity::Installing).unwrap();
    let mut adopted = boot(&t.petalfall, &running, &locks).await;
    running.mark_startup_done();
    assert_eq!(
        adopted
            .iter()
            .map(|game| game.watched.session_id.as_str())
            .collect::<Vec<_>>(),
        [t.ids[1].as_str()]
    );
    assert_eq!(std::fs::read(&t.files[0].path).unwrap(), legacy);
    assert_eq!(locks.activity("甲"), Some(InstanceActivity::Installing));
    drop(held);

    let Adopted { ticket, run, .. } = adopted.pop().unwrap();
    let waiting = tokio::spawn(run.finish());
    stop_session(&running, &t.ids[1]).await.unwrap();
    assert!(waiting.await.unwrap().exit.killed);
    running.sessions.release(ticket);

    let third = Games(vec![test_games::spawn()]);
    let record = test_games::record(&third.0[0], "甲", t.petalfall.game_dir(), None, unix_now());
    let run = test_games::reattached(&t.petalfall, &record).await;
    let Reserved {
        reservation,
        instance: _instance,
        ..
    } = reserve_launch(&running, &locks, &t.petalfall, "t-甲", "甲")
        .await
        .unwrap();
    let saved = save_record(&t.petalfall, &reservation, &run, SystemTime::now())
        .await
        .unwrap();
    assert_eq!(saved.slot, RecordSlot::Dir);
    assert_eq!(
        saved.path.parent(),
        Some(t.petalfall.running_records_dir().as_path())
    );
    assert_eq!(std::fs::read(&t.files[0].path).unwrap(), legacy);
}

/// 旧位置的记录读不了（这里被一个同名目录占着）：原样留着下次再试，钉住旧位置，并交给前端。
#[tokio::test]
async fn an_unreadable_legacy_record_stays_pinned_and_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let facade = facade_with(dir.path(), &[("生存", None)]);
    let petalfall = facade.snapshot().await;
    std::fs::create_dir_all(petalfall.running_record_path()).unwrap();
    let running = RunningGame::default();
    let locks = InstanceLocks::default();

    assert!(boot(&petalfall, &running, &locks).await.is_empty());
    let broken = std::mem::take(&mut *running.broken_records());
    assert_eq!(
        broken
            .iter()
            .map(|broken| (broken.path.clone(), broken.moved_to.clone()))
            .collect::<Vec<_>>(),
        [(petalfall.running_record_path().display().to_string(), None)]
    );
    assert!(petalfall.running_record_path().is_dir());
    let Reserved {
        reservation,
        instance: _instance,
        ..
    } = reserve_launch(&running, &locks, &petalfall, "t-生存", "生存")
        .await
        .unwrap();
    assert_eq!(reservation.claim_record_slot(), RecordSlot::Dir);
}

/// 开机接回还没做完时启动先等着，会话表与任务表都不动，放行后才进表、登记任务。接回一直不做完时到
/// REATTACH_WAIT 报 BUSY（reason 为 reattaching），会话表、任务表、实例占用都没留下东西。
#[tokio::test]
async fn launch_waits_for_the_reattach_attempt_and_gives_up_at_the_bound() {
    let dir = tempfile::tempdir().unwrap();
    let facade = facade_with(dir.path(), &[("生存", None)]);
    let locks = InstanceLocks::default();
    let tasks = TaskRegistry::default();

    let running = RunningGame::default();
    let admitting = admit_launch(&running, &facade, &locks, &tasks, "t1", "生存");
    tokio::pin!(admitting);
    assert!(pending(&mut admitting).await);
    assert!(running.sessions.occupants().is_empty());
    assert!(!tasks.is_running("t1"));
    running.mark_startup_done();
    let admitted = admitting.await.unwrap();
    assert_eq!(
        running
            .sessions
            .occupants()
            .into_iter()
            .map(|occupant| occupant.key)
            .collect::<Vec<_>>(),
        ["t1"]
    );
    assert!(tasks.is_running("t1"));
    assert_eq!(locks.activity("生存"), Some(InstanceActivity::Launching));
    drop(admitted);

    let stuck = RunningGame::default();
    tokio::time::pause();
    let begun = tokio::time::Instant::now();
    let err = admit_launch(&stuck, &facade, &locks, &tasks, "t2", "生存")
        .await
        .err()
        .unwrap();
    let waited = begun.elapsed();
    assert!(
        waited >= REATTACH_WAIT && waited < REATTACH_WAIT + Duration::from_millis(10),
        "{waited:?}"
    );
    assert_eq!(err.code, BUSY);
    assert_eq!(
        err.detail,
        Some(json!({ "reason": "reattaching", "version_id": null, "phase": null }))
    );
    assert!(stuck.sessions.occupants().is_empty());
    assert!(!tasks.is_running("t2"));
    assert_eq!(locks.activity("生存"), None);
}

/// 落樱退出时两局都在跑：两份会话日志都留下说明，并行写、总共只花一个时限以内。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exit_marks_every_running_game_within_one_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let facade = facade_with(dir.path(), &[("甲", None), ("乙", None)]);
    let petalfall = facade.snapshot().await;
    let games = Games(vec![test_games::spawn(), test_games::spawn()]);
    let started = unix_now();
    let mut runs = Vec::new();
    let mut logs = Vec::new();
    for (child, id) in games.0.iter().zip(["甲", "乙"]) {
        let log = dir.path().join(format!("{id}.log"));
        std::fs::write(
            &log,
            format!(
                "{}\n# started_at {started}\n# instance {id}\n",
                concat!("# ", petalfall_base::app_slug!(), "-launch-log 1")
            ),
        )
        .unwrap();
        let record = test_games::record(child, id, petalfall.game_dir(), Some(&log), started);
        runs.push(test_games::reattached(&petalfall, &record).await);
        logs.push(log);
    }
    let snapshots: Vec<_> = runs
        .iter()
        .zip(["s-甲", "s-乙"])
        .map(|(run, id)| (id.to_owned(), run.snapshot()))
        .collect();

    let begun = std::time::Instant::now();
    tokio::task::spawn_blocking(move || mark_games_on_exit(snapshots, EXIT_MARK_DEADLINE))
        .await
        .unwrap();
    assert!(
        begun.elapsed() < EXIT_MARK_DEADLINE,
        "{:?}",
        begun.elapsed()
    );
    for log in &logs {
        let text = std::fs::read_to_string(log).unwrap();
        assert!(text.contains("落樱已关闭，游戏仍在运行"), "{text}");
    }
}

/// 退出钩子跑在主线程上、不在运行时里：限时等待照样能用，超时如实报超时，而不是因为在运行时之外建计时器 panic。
#[test]
fn deadline_wait_works_outside_the_runtime_and_reports_the_timeout() {
    assert_eq!(
        block_on_within(Duration::from_secs(1), async { 42 }).unwrap(),
        42
    );
    assert!(block_on_within(Duration::from_millis(50), std::future::pending::<()>()).is_err());
}

/// 与前端 ipc/launch.ts 的 RunningGameDto 一致的键名与取值。
#[test]
fn running_game_payload_matches_the_frontend_contract() {
    let dto = RunningGameDto {
        games: vec![RunningGameInfoDto {
            session_id: "reattach-4242-133000000000000000".into(),
            version_id: "1.20.1-fabric".into(),
            pid: Some(4242),
            started_at: 1_798_000_000_123,
            running_since: 1_798_000_004_567,
            offline: false,
            reattached: true,
            account: RunningGameAccountDto {
                uuid: "0123456789abcdef0123456789abcdef".into(),
                name: "Steve".into(),
                account_type: AccountType::AuthlibInjector,
            },
        }],
        broken_records: vec![BrokenRecordDto {
            path: "C:/Petalfall/running-games/7-8.json".into(),
            moved_to: Some("C:/Petalfall/running-games/7-8.broken.json".into()),
            message: "无法解析 7-8.json：missing field `pid`".into(),
        }],
    };
    assert_eq!(
        serde_json::to_value(&dto).unwrap(),
        json!({
            "games": [{
                "session_id": "reattach-4242-133000000000000000",
                "version_id": "1.20.1-fabric",
                "pid": 4242,
                "started_at": 1_798_000_000_123_u64,
                "running_since": 1_798_000_004_567_u64,
                "offline": false,
                "reattached": true,
                "account": {
                    "uuid": "0123456789abcdef0123456789abcdef",
                    "name": "Steve",
                    "account_type": "authlib_injector"
                }
            }],
            "broken_records": [{
                "path": "C:/Petalfall/running-games/7-8.json",
                "moved_to": "C:/Petalfall/running-games/7-8.broken.json",
                "message": "无法解析 7-8.json：missing field `pid`"
            }]
        })
    );
}

#[test]
fn launch_failure_keeps_its_code_and_flattens_params() {
    let mut params = BTreeMap::new();
    params.insert("major".to_owned(), json!(21));
    params.insert("mc_version".to_owned(), json!("1.21"));
    let failure = LaunchFailure {
        code: FailureCode::JavaMissing,
        message: "找不到 Java 21".into(),
        params,
        source: None,
    };
    let err = launch_error(LaunchFailed::Failure(Box::new(failure)));
    assert_eq!(err.code, "java_missing");
    assert_eq!(err.message, "找不到 Java 21");
    assert_eq!(
        err.detail,
        Some(json!({ "major": 21, "mc_version": "1.21" }))
    );

    let core = launch_error(LaunchFailed::Core(
        petalfall_core::CoreError::VersionNotInstalled { id: "ghost".into() },
    ));
    assert_eq!(core.code, "version_not_installed");
    let cancelled = launch_error(LaunchFailed::Core(petalfall_core::CoreError::Download(
        petalfall_core::DownloadError::Cancelled,
    )));
    assert!(cancelled.is_cancelled());
}

/// 临时游戏目录上的门面：`versions` 里每项是 (id, inheritsFrom)。
fn facade_with(dir: &std::path::Path, versions: &[(&str, Option<&str>)]) -> Facade {
    for (id, parent) in versions {
        let version_dir = dir.join(".minecraft").join("versions").join(id);
        std::fs::create_dir_all(&version_dir).unwrap();
        let mut body = json!({ "id": id, "type": "release", "mainClass": "M" });
        if let Some(parent) = parent {
            body["inheritsFrom"] = json!(parent);
        }
        std::fs::write(version_dir.join(format!("{id}.json")), body.to_string()).unwrap();
    }
    let config = petalfall_core::PetalfallConfig {
        game_directory: Some(dir.join(".minecraft")),
        ..petalfall_core::PetalfallConfig::default()
    };
    Facade::new(Petalfall::open(config, dir.to_path_buf(), dir.join("config.json")).unwrap())
}

/// 接回的那一局按它自己的游戏目录占实例：另一个游戏目录里的同名那一局不挡当前目录的「生存」启动，同一目录里
/// 的那一局照挡。
#[tokio::test]
async fn a_reattached_game_only_holds_the_name_in_its_own_game_dir() {
    let dir = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let facade = facade_with(dir.path(), &[("生存", None)]);
    let petalfall = facade.snapshot().await;
    let locks = InstanceLocks::default();

    let other = hold_reattached(&locks, &petalfall, "生存", elsewhere.path())
        .await
        .expect("别的目录里的那一局占得住");
    assert_eq!(other.1, None, "别的目录里的不读继承链");
    let running = RunningGame::default();
    let launched = reserve_launch(&running, &locks, &petalfall, "t-生存", "生存")
        .await
        .expect("别的目录里的同名那一局不挡这里的启动");
    drop(launched);
    drop(other);

    let here = hold_reattached(&locks, &petalfall, "生存", petalfall.game_dir())
        .await
        .expect("当前目录里的那一局占得住");
    assert_eq!(here.1.as_deref(), Some("生存"), "链空时链根是自己");
    let running = RunningGame::default();
    let err = reserve_launch(&running, &locks, &petalfall, "t-生存", "生存")
        .await
        .err()
        .unwrap();
    assert_eq!(err.code, crate::commands::error::code::INSTANCE_BUSY);
    drop(here);
}

/// 接回的加载器实例交回的链根是它的原版基底；基底此刻占不住、只占了实例自己时链已读到，照样交回。读链出错
/// 时不知道链根，交回 `None`。
#[tokio::test]
async fn a_reattached_game_hands_back_the_chain_root_it_read() {
    let dir = tempfile::tempdir().unwrap();
    // 版本 JSON 的位置被一个目录占着：读链必出 IO 错误。
    std::fs::create_dir_all(
        dir.path()
            .join(".minecraft")
            .join("versions")
            .join("读不出")
            .join("读不出.json"),
    )
    .unwrap();
    let facade = facade_with(
        dir.path(),
        &[("1.20.1", None), ("Fabric 生存", Some("1.20.1"))],
    );
    let petalfall = facade.snapshot().await;
    let game_dir = petalfall.game_dir().to_path_buf();
    let locks = InstanceLocks::default();

    let (held, root) = hold_reattached(&locks, &petalfall, "Fabric 生存", &game_dir)
        .await
        .unwrap();
    assert_eq!(root.as_deref(), Some("1.20.1"));
    assert_eq!(locks.activity("1.20.1"), Some(InstanceActivity::Inherited));
    drop(held);

    let repairing = locks
        .acquire("1.20.1", InstanceActivity::Repairing)
        .unwrap();
    let (held, root) = hold_reattached(&locks, &petalfall, "Fabric 生存", &game_dir)
        .await
        .unwrap();
    assert_eq!(root.as_deref(), Some("1.20.1"));
    assert_eq!(locks.activity("1.20.1"), Some(InstanceActivity::Repairing));
    assert_eq!(
        locks.activity("Fabric 生存"),
        Some(InstanceActivity::Launching)
    );
    drop(held);
    drop(repairing);

    let (_held, root) = hold_reattached(&locks, &petalfall, "读不出", &game_dir)
        .await
        .unwrap();
    assert_eq!(root, None);
    assert_eq!(locks.activity("读不出"), Some(InstanceActivity::Launching));
}

/// 实例自己正被占着（安装、补全、改名、删除）时先报 instance_busy，不先去读它的版本 JSON：安装途中 JSON
/// 正被替换、一时读不出来时，启动该说「正在安装」，而不是一个读文件的错误。没人占着时读不出来照实报错，
/// 会话表里的这一局与实例占用一并放开。
#[tokio::test]
async fn a_busy_instance_is_reported_before_its_chain_is_read() {
    let dir = tempfile::tempdir().unwrap();
    // 版本 JSON 的位置被一个目录占着：读它必出 IO 错误，而不是「不存在」。
    std::fs::create_dir_all(
        dir.path()
            .join(".minecraft")
            .join("versions")
            .join("装到 一半")
            .join("装到 一半.json"),
    )
    .unwrap();
    let facade = facade_with(dir.path(), &[("生存", None)]);
    let petalfall = facade.snapshot().await;
    let running = RunningGame::default();
    let locks = InstanceLocks::default();

    let installing = locks
        .acquire("装到 一半", InstanceActivity::Installing)
        .unwrap();
    let err = reserve_launch(&running, &locks, &petalfall, "t-装到", "装到 一半")
        .await
        .err()
        .unwrap();
    assert_eq!(err.code, crate::commands::error::code::INSTANCE_BUSY);
    assert_eq!(
        err.detail.unwrap(),
        json!({ "id": "装到 一半", "activity": "installing" })
    );
    drop(installing);

    let err = reserve_launch(&running, &locks, &petalfall, "t-装到", "装到 一半")
        .await
        .err()
        .unwrap();
    assert_eq!(err.code, crate::commands::error::code::IO, "{err:?}");
    assert_eq!(locks.activity("装到 一半"), None);
    assert!(
        reserve_launch(&running, &locks, &petalfall, "t-生存", "生存")
            .await
            .is_ok()
    );
}

/// 实例带着没做完的整合包更新：启动报 modpack_sync_pending，会话表里的这一局与实例占用一并放开；别的实例照常能启动。
#[tokio::test]
async fn a_pending_modpack_update_refuses_to_launch() {
    let dir = tempfile::tempdir().unwrap();
    let facade = facade_with(dir.path(), &[("樱花", None), ("生存", None)]);
    crate::commands::modpack_sync::write_pending_journal(
        &dir.path().join(".minecraft").join("versions").join("樱花"),
    );
    let petalfall = facade.snapshot().await;
    let running = RunningGame::default();
    let locks = InstanceLocks::default();

    let err = reserve_launch(&running, &locks, &petalfall, "t-樱花", "樱花")
        .await
        .err()
        .unwrap();
    assert_eq!(
        err.code,
        crate::commands::error::code::MODPACK_SYNC_PENDING,
        "{err:?}"
    );
    assert_eq!(err.detail.unwrap()["id"], json!("樱花"));
    assert_eq!(locks.activity("樱花"), None);
    assert!(
        reserve_launch(&running, &locks, &petalfall, "t-生存", "生存")
            .await
            .is_ok()
    );
}

/// 游戏目录的数据格式关卡排在读继承链之前：关卡不放行时报它的错，版本 JSON 碰都不碰，会话表里的这一局与实例
/// 占用一并放开；关卡放行了才读。版本 JSON 的位置被一个目录占着，读了必出 IO 错误，报的是哪个错就说明读没读。
#[tokio::test]
async fn the_data_format_gate_runs_before_the_chain_is_read() {
    use crate::commands::error::code;
    use petalfall_core::data_format::{DATA_FORMAT, STAMP_FILE};

    let dir = tempfile::tempdir().unwrap();
    let game_dir = dir.path().join(".minecraft");
    std::fs::create_dir_all(game_dir.join("versions").join("生存").join("生存.json")).unwrap();
    let facade = facade_with(dir.path(), &[]);
    let petalfall = facade.snapshot().await;
    let running = RunningGame::default();
    let locks = InstanceLocks::default();
    let stamp = game_dir
        .join(concat!(".", petalfall_base::app_slug!()))
        .join(STAMP_FILE);
    std::fs::create_dir_all(stamp.parent().unwrap()).unwrap();

    for (contents, expected) in [
        (
            json!({ "data_format": DATA_FORMAT + 1 }).to_string(),
            code::GAME_DIR_DATA_TOO_NEW,
        ),
        (
            json!({ "data_format": u32::MAX }).to_string(),
            code::GAME_DIR_DATA_TOO_NEW,
        ),
        ("[2]".to_owned(), code::DATA_FORMAT_UNREADABLE),
    ] {
        std::fs::write(&stamp, &contents).unwrap();
        let err = reserve_launch(&running, &locks, &petalfall, "t-生存", "生存")
            .await
            .err()
            .unwrap();
        assert_eq!(err.code, expected, "{contents}：{err:?}");
        assert_eq!(
            err.detail.unwrap()["path"],
            json!(game_dir.display().to_string()),
            "{contents}"
        );
        assert_eq!(locks.activity("生存"), None, "{contents}：实例占用随之放开");
        assert!(
            running.sessions.occupants().is_empty(),
            "{contents}：这一局没被留在会话表里"
        );
    }

    std::fs::remove_file(&stamp).unwrap();
    let err = reserve_launch(&running, &locks, &petalfall, "t-生存", "生存")
        .await
        .err()
        .unwrap();
    assert_eq!(err.code, code::IO, "关卡放行之后才读版本 JSON：{err:?}");
}

#[test]
fn service_down_failure_carries_account_status_and_causes() {
    let mut params = BTreeMap::new();
    params.insert("account".to_owned(), json!("PetalPlayer"));
    params.insert("status".to_owned(), json!(503));
    let failure = LaunchFailure {
        code: FailureCode::AccountServiceDown,
        message: "刷新 PetalPlayer 的登录失败：登录服务暂时不可用（刷新令牌：HTTP 503）".into(),
        params,
        source: Some(petalfall_core::CoreError::Auth(
            petalfall_core::AuthError::ServiceUnavailable {
                step: "刷新令牌",
                status: 503,
            },
        )),
    };
    let err = launch_error(LaunchFailed::Failure(Box::new(failure)));
    assert_eq!(err.code, "account_service_down");
    assert_eq!(
        err.detail,
        Some(json!({
            "account": "PetalPlayer",
            "status": 503,
            "causes": ["登录服务暂时不可用（刷新令牌：HTTP 503）"]
        }))
    );
}

#[test]
fn launched_payload_says_whether_the_run_is_offline_and_what_did_not_take_effect() {
    assert_eq!(
        serde_json::to_value(LaunchedDto {
            pid: Some(4242),
            offline: true,
            asset_effects: Vec::new(),
            screenshots_not_shared: false,
        })
        .unwrap(),
        json!({ "pid": 4242, "offline": true })
    );
    assert_eq!(
        serde_json::to_value(LaunchedDto {
            pid: None,
            offline: false,
            asset_effects: vec![
                AssetEffect::Glyphs,
                AssetEffect::Language,
                AssetEffect::Sound
            ],
            screenshots_not_shared: true,
        })
        .unwrap(),
        json!({
            "pid": null,
            "offline": false,
            "asset_effects": ["glyphs", "language", "sound"],
            "screenshots_not_shared": true
        })
    );
}

#[test]
fn quick_play_arg_parses_both_kinds_and_rejects_anything_else() {
    let world: QuickPlayArg =
        serde_json::from_value(json!({ "kind": "singleplayer", "world_dir_name": "New World" }))
            .unwrap();
    assert_eq!(
        QuickPlay::from(world),
        QuickPlay::Singleplayer {
            world_dir_name: "New World".into()
        }
    );
    let server: QuickPlayArg =
        serde_json::from_value(json!({ "kind": "multiplayer", "address": "mc.example.com:25570" }))
            .unwrap();
    assert_eq!(
        QuickPlay::from(server),
        QuickPlay::Multiplayer {
            address: "mc.example.com:25570".into()
        }
    );
    // 前端普通启动传 null。
    assert_eq!(
        serde_json::from_value::<Option<QuickPlayArg>>(Value::Null).unwrap(),
        None
    );

    for bad in [
        json!({ "kind": "realms", "realm_id": "1" }),
        json!({ "kind": "Singleplayer", "world_dir_name": "w" }),
        json!({ "world_dir_name": "w" }),
        json!({ "kind": "singleplayer" }),
        json!({ "kind": "multiplayer", "address": "a", "port": 25565 }),
        json!({ "kind": "singleplayer", "worldDirName": "w" }),
    ] {
        assert!(
            serde_json::from_value::<QuickPlayArg>(bad.clone()).is_err(),
            "{bad} 不该被接受"
        );
    }
}

#[tokio::test]
async fn launch_reserves_the_session_and_the_instance_or_neither() {
    let dir = tempfile::tempdir().unwrap();
    let facade = facade_with(dir.path(), &[("生存", None), ("创造", None)]);
    let petalfall = facade.snapshot().await;
    let running = RunningGame::default();
    let locks = InstanceLocks::default();

    // 实例正在安装：报 instance_busy，会话表里的预留随之放开，别的实例照常能启动。
    let installing = locks.acquire("生存", InstanceActivity::Installing).unwrap();
    let err = reserve_launch(&running, &locks, &petalfall, "t-生存", "生存")
        .await
        .err()
        .unwrap();
    assert_eq!(err.code, crate::commands::error::code::INSTANCE_BUSY);
    assert_eq!(err.detail.unwrap()["activity"], json!("installing"));
    drop(installing);

    let Reserved {
        reservation,
        instance,
        chain_root,
    } = reserve_launch(&running, &locks, &petalfall, "t-生存", "生存")
        .await
        .unwrap();
    assert_eq!(chain_root, "生存", "没有基底时链根是自己");
    assert_eq!(locks.activity("生存"), Some(InstanceActivity::Launching));
    // 加载中：另一个实例进不了会话表，也不会被占住实例。
    let err = reserve_launch(&running, &locks, &petalfall, "t-创造", "创造")
        .await
        .err()
        .unwrap();
    assert_eq!(err.code, BUSY);
    assert_eq!(err.detail.unwrap()["reason"], "loading");
    assert_eq!(locks.activity("创造"), None);
    // 会话 id 与表里那一局重复：先于忙不忙报出来，表与实例占用都不动。
    let err = reserve_launch(&running, &locks, &petalfall, "t-生存", "创造")
        .await
        .err()
        .unwrap();
    assert_eq!(err.code, crate::commands::error::code::INVALID_ARGUMENT);
    assert_eq!(err.detail, Some(json!({ "field": "taskId" })));
    assert_eq!(running.sessions.occupants().len(), 1);
    assert_eq!(locks.activity("创造"), None);

    instance.set_activity(InstanceActivity::Running);
    assert_eq!(locks.activity("生存"), Some(InstanceActivity::Running));
    drop(reservation);
    drop(instance);
    assert_eq!(locks.activity("生存"), None);
    assert!(
        reserve_launch(&running, &locks, &petalfall, "t-创造", "创造")
            .await
            .is_ok()
    );
}

/// 加载器实例从启动到游戏退出都占着它继承的原版：补全、删除、改名原版都以 instance_busy 拒绝，
/// detail 指出是哪个实例在用它。基底被占着做这几件事时，启动反过来被拒，会话表里的这一局一并放开。
#[tokio::test]
async fn a_running_loader_instance_holds_its_base_until_the_game_exits() {
    use crate::commands::instances::{
        delete_instance_with, rename_instance_with, repair_instance_with,
    };
    let dir = tempfile::tempdir().unwrap();
    let facade = facade_with(
        dir.path(),
        &[("1.20.1", None), ("Fabric 生存", Some("1.20.1"))],
    );
    let petalfall = facade.snapshot().await;
    let running = RunningGame::default();
    let locks = InstanceLocks::default();
    let tasks = TaskRegistry::default();
    let (sink, _rx) = mpsc::unbounded_channel::<petalfall_core::CoreEvent>();

    let Reserved {
        reservation,
        instance,
        chain_root,
    } = reserve_launch(&running, &locks, &petalfall, "t-fabric", "Fabric 生存")
        .await
        .unwrap();
    assert_eq!(chain_root, "1.20.1", "加载器实例的链根是它的原版");
    instance.set_activity(InstanceActivity::Running);
    assert_eq!(locks.activity("1.20.1"), Some(InstanceActivity::Inherited));
    let in_use = json!({ "id": "1.20.1", "activity": "inherited", "used_by": "Fabric 生存" });
    let err = repair_instance_with(
        &facade,
        &tasks,
        &locks,
        "r",
        &current_game_dir(&facade).await,
        "1.20.1",
        &sink,
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, crate::commands::error::code::INSTANCE_BUSY);
    assert_eq!(err.detail.unwrap(), in_use);
    assert!(!tasks.is_running("r"), "被拒的补全不占任务 id");
    let err = rename_instance_with(&facade, &locks, "1.20.1", "原版")
        .await
        .unwrap_err();
    assert_eq!(err.detail.unwrap(), in_use);
    let err = delete_instance_with(&facade, &locks, "1.20.1", NeverDispose)
        .await
        .unwrap_err();
    assert_eq!(err.detail.unwrap(), in_use);

    // 游戏退出：实例与基底一起放开，补全原版照常进行。
    drop(reservation);
    drop(instance);
    assert_eq!(locks.activity("1.20.1"), None);
    assert_eq!(locks.activity("Fabric 生存"), None);
    let repaired = repair_instance_with(
        &facade,
        &tasks,
        &locks,
        "r",
        &current_game_dir(&facade).await,
        "1.20.1",
        &sink,
    )
    .await
    .unwrap();
    assert!(!repaired.reinstalled);

    // 原版正在补全：启动以它为基底的实例被拒，detail 说的是原版在做什么，会话表里没留下这一局。
    let repairing = locks
        .acquire("1.20.1", InstanceActivity::Repairing)
        .unwrap();
    let err = reserve_launch(&running, &locks, &petalfall, "t-fabric", "Fabric 生存")
        .await
        .err()
        .unwrap();
    assert_eq!(
        err.detail.unwrap(),
        json!({ "id": "1.20.1", "activity": "repairing" })
    );
    assert_eq!(
        locks.activity("Fabric 生存"),
        None,
        "实例自己的占用随之放开"
    );
    drop(repairing);
    assert!(
        reserve_launch(&running, &locks, &petalfall, "t-fabric", "Fabric 生存")
            .await
            .is_ok()
    );
}

/// 基底自己开着游戏时，补全以它为基底的实例在动文件之前报 instance_busy，detail 说的是基底在做什么；反过来
/// 基底的启动在实例补全期间被拒，detail 指出是谁在用它，会话表里没留下这一局。互斥之前要等写到 natives 才报 IO 错误。
#[tokio::test]
async fn a_base_with_its_own_game_and_an_instance_on_top_of_it_exclude_each_other() {
    use crate::commands::instances::repair_instance_with;
    let dir = tempfile::tempdir().unwrap();
    let facade = facade_with(
        dir.path(),
        &[("1.20.1", None), ("Fabric 生存", Some("1.20.1"))],
    );
    let petalfall = facade.snapshot().await;
    let running = RunningGame::default();
    let locks = InstanceLocks::default();
    let tasks = TaskRegistry::default();
    let (sink, _rx) = mpsc::unbounded_channel::<petalfall_core::CoreEvent>();

    let Reserved {
        reservation,
        instance: game,
        ..
    } = reserve_launch(&running, &locks, &petalfall, "t-1.20.1", "1.20.1")
        .await
        .unwrap();
    let err = repair_instance_with(
        &facade,
        &tasks,
        &locks,
        "r",
        &current_game_dir(&facade).await,
        "Fabric 生存",
        &sink,
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, crate::commands::error::code::INSTANCE_BUSY);
    assert_eq!(
        err.detail.unwrap(),
        json!({ "id": "1.20.1", "activity": "launching" })
    );
    assert!(!tasks.is_running("r"), "被拒的补全不占任务 id");
    assert_eq!(
        locks.activity("Fabric 生存"),
        None,
        "实例自己的占用随之放开"
    );
    game.set_activity(InstanceActivity::Running);
    let err = repair_instance_with(
        &facade,
        &tasks,
        &locks,
        "r",
        &current_game_dir(&facade).await,
        "Fabric 生存",
        &sink,
    )
    .await
    .unwrap_err();
    assert_eq!(
        err.detail.unwrap(),
        json!({ "id": "1.20.1", "activity": "running" })
    );
    drop(reservation);
    drop(game);

    let repairing = locks
        .acquire_with_bases(
            "Fabric 生存",
            InstanceActivity::Repairing,
            &["1.20.1".to_owned()],
        )
        .unwrap();
    let err = reserve_launch(&running, &locks, &petalfall, "t-1.20.1", "1.20.1")
        .await
        .err()
        .unwrap();
    assert_eq!(
        err.detail.unwrap(),
        json!({ "id": "1.20.1", "activity": "inherited", "used_by": "Fabric 生存" })
    );
    drop(repairing);
    assert!(
        reserve_launch(&running, &locks, &petalfall, "t-1.20.1", "1.20.1")
            .await
            .is_ok(),
        "会话表里没留下这一局"
    );
}

/// 同一个原版上的两个加载器实例各自占着它，互不冲突；两边都结束后原版才放开。同一张会话表里加载只放一局，
/// 另有用例，这里各用一张会话表，单看实例互斥这一层。
#[tokio::test]
async fn loader_instances_sharing_a_base_do_not_conflict() {
    use crate::commands::instances::delete_instance_with;
    let dir = tempfile::tempdir().unwrap();
    let facade = facade_with(
        dir.path(),
        &[
            ("1.20.1", None),
            ("fabric-loader-0.15.0-1.20.1", Some("1.20.1")),
            ("Fabric", Some("1.20.1")),
            // 叠在加载器版本上的传统布局：链上两层都占。
            ("OptiFabric", Some("fabric-loader-0.15.0-1.20.1")),
        ],
    );
    let petalfall = facade.snapshot().await;
    let locks = InstanceLocks::default();
    let (first_slot, second_slot) = (RunningGame::default(), RunningGame::default());

    let first = reserve_launch(&first_slot, &locks, &petalfall, "t-1", "Fabric")
        .await
        .unwrap();
    let second = reserve_launch(&second_slot, &locks, &petalfall, "t-2", "OptiFabric")
        .await
        .unwrap();
    assert_eq!(locks.activity("1.20.1"), Some(InstanceActivity::Inherited));
    assert_eq!(
        locks.activity("fabric-loader-0.15.0-1.20.1"),
        Some(InstanceActivity::Inherited)
    );
    let err = delete_instance_with(&facade, &locks, "1.20.1", NeverDispose)
        .await
        .unwrap_err();
    assert_eq!(
        err.detail.unwrap(),
        json!({ "id": "1.20.1", "activity": "inherited", "used_by": "Fabric" }),
        "先占到的那个实例被报出来"
    );
    let err = delete_instance_with(&facade, &locks, "fabric-loader-0.15.0-1.20.1", NeverDispose)
        .await
        .unwrap_err();
    assert_eq!(err.detail.unwrap()["used_by"], json!("OptiFabric"));

    drop(first);
    assert_eq!(
        locks.activity("1.20.1"),
        Some(InstanceActivity::Inherited),
        "另一个实例还在用"
    );
    drop(second);
    assert_eq!(locks.activity("1.20.1"), None);
    assert_eq!(locks.activity("fabric-loader-0.15.0-1.20.1"), None);
}

/// 自然加载器版本不进实例列表，占用照算：链上的实例启动时它被占住，查得到是谁在用，删除照样被挡；
/// 列表里的原版基底照常带着 used_by。
#[tokio::test]
async fn loader_version_left_out_of_the_list_is_still_occupied_by_its_dependents() {
    use crate::commands::instances::{delete_instance_with, list_instances_with};
    const NATURAL: &str = "fabric-loader-0.15.0-1.20.1";
    let dir = tempfile::tempdir().unwrap();
    let facade = facade_with(
        dir.path(),
        &[("1.20.1", None), ("OptiFabric", Some(NATURAL))],
    );
    let natural_dir = dir.path().join(".minecraft").join("versions").join(NATURAL);
    std::fs::create_dir_all(&natural_dir).unwrap();
    std::fs::write(
        natural_dir.join(format!("{NATURAL}.json")),
        json!({
            "id": NATURAL, "inheritsFrom": "1.20.1", "type": "release",
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "libraries": [{ "name": "net.fabricmc:fabric-loader:0.15.0" }]
        })
        .to_string(),
    )
    .unwrap();
    let petalfall = facade.snapshot().await;
    let locks = InstanceLocks::default();
    let slot = RunningGame::default();

    let launching = reserve_launch(&slot, &locks, &petalfall, "t-1", "OptiFabric")
        .await
        .unwrap();

    let list = list_instances_with(
        &facade,
        &locks,
        &crate::commands::instances::test_textures(),
    )
    .await
    .unwrap();
    let ids: Vec<&str> = list.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, ["1.20.1", "OptiFabric"]);
    assert_eq!(list[0].used_by.as_deref(), Some("OptiFabric"));
    assert_eq!(
        locks.occupancy(NATURAL),
        (
            Some(InstanceActivity::Inherited),
            Some("OptiFabric".to_owned())
        )
    );
    let err = delete_instance_with(&facade, &locks, NATURAL, NeverDispose)
        .await
        .unwrap_err();
    assert_eq!(err.detail.unwrap()["used_by"], json!("OptiFabric"));

    drop(launching);
    assert_eq!(locks.occupancy(NATURAL), (None, None));
}

/// 测试里走不到真正的删除：基底被占着时删除命令必须在动目录之前就拒绝。
struct NeverDispose;

impl petalfall_core::Disposer for NeverDispose {
    fn dispose(&self, dir: &std::path::Path) -> Result<(), petalfall_core::InstanceError> {
        panic!("被占着的基底不该被删除：{}", dir.display());
    }
}

#[test]
fn busy_names_the_occupant_and_its_phase() {
    let dir = Path::new(r"C:\games\.minecraft");
    let limited = GameSessions::new(Some(1));
    let _loading = limited.reserve_loading("t1", "1.20.1-fabric", dir).unwrap();
    let err = refused(limited.reserve_loading("t2", "1.21", dir).err().unwrap());
    assert_eq!(err.code, BUSY);
    assert_eq!(
        err.detail,
        Some(json!({ "reason": "limit", "version_id": "1.20.1-fabric", "phase": "loading" }))
    );

    let unlimited = GameSessions::new(None);
    let _loading = unlimited
        .reserve_loading("t1", "1.20.1-fabric", dir)
        .unwrap();
    let err = refused(unlimited.reserve_loading("t2", "1.21", dir).err().unwrap());
    assert_eq!(err.code, BUSY);
    assert_eq!(
        err.detail,
        Some(json!({ "reason": "loading", "version_id": "1.20.1-fabric", "phase": "loading" }))
    );

    let err = busy(SessionBusy {
        reason: petalfall_core::BusyReason::WorkingDir,
        version_id: "生存".into(),
        running: true,
    });
    assert_eq!(err.code, BUSY);
    assert_eq!(
        err.message,
        "生存 正在运行，与此实例共用工作目录。请为其中一个实例开启隔离后再同时运行"
    );
    assert_eq!(
        err.detail,
        Some(json!({ "reason": "working_dir", "version_id": "生存", "phase": "running" }))
    );
}

/// 让实例 `id` 隔离：实例目录的 mods 里有东西就强制隔离，工作目录是 `versions/<id>`。
fn isolate(dir: &Path, id: &str) {
    let mods = dir
        .join(".minecraft")
        .join("versions")
        .join(id)
        .join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    std::fs::write(mods.join("a.jar"), b"jar").unwrap();
}

/// 让准入后的这一局跑起来：拿一个真进程当这一局的游戏，进程起来后转为运行中，实例转「运行」。最大堆照
/// [`test_games::record`] 记的 4096 MB。交回凭据与实例占用，测完由调用方放开。
async fn run_admitted(
    admitted: Admitted<'_>,
    id: &str,
    child: &std::process::Child,
) -> (SessionTicket, ChainGuard) {
    let Admitted {
        reservation,
        instance,
        petalfall,
        ..
    } = admitted;
    let record = test_games::record(child, id, petalfall.game_dir(), None, unix_now());
    let run = test_games::reattached(&petalfall, &record).await;
    let ticket = reservation.occupy(run.kill_switch(), run.snapshot());
    instance.set_activity(InstanceActivity::Running);
    (ticket, instance)
}

/// 两个隔离实例：甲在加载时乙报 BUSY（loading），乙的占用随之放开；甲跑起来后乙照常进表，交给 core 的别的局
/// 里是甲的最大堆与 natives 目录。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_isolated_instances_run_together_once_the_first_is_running() {
    let dir = tempfile::tempdir().unwrap();
    let facade = facade_with(dir.path(), &[("甲", None), ("乙", None)]);
    isolate(dir.path(), "甲");
    isolate(dir.path(), "乙");
    let petalfall = facade.snapshot().await;
    let running = RunningGame::default();
    running.mark_startup_done();
    let locks = InstanceLocks::default();
    let tasks = TaskRegistry::default();
    let games = Games(vec![test_games::spawn()]);

    let first = admit_launch(&running, &facade, &locks, &tasks, "t-甲", "甲")
        .await
        .unwrap();
    assert_eq!(first.others, OtherSessions::default());
    assert_eq!(
        first.resolved.working_dir,
        petalfall.version_dir("甲"),
        "交给 core 的是占住实例后解析的那一份"
    );
    let err = admit_launch(&running, &facade, &locks, &tasks, "t-乙", "乙")
        .await
        .err()
        .unwrap();
    assert_eq!(err.code, BUSY);
    assert_eq!(
        err.detail,
        Some(json!({ "reason": "loading", "version_id": "甲", "phase": "loading" }))
    );
    assert_eq!(locks.activity("乙"), None);
    assert!(!tasks.is_running("t-乙"));

    let (_ticket, _instance) = run_admitted(first, "甲", &games.0[0]).await;
    let second = admit_launch(&running, &facade, &locks, &tasks, "t-乙", "乙")
        .await
        .unwrap();
    assert_eq!(
        second.others,
        OtherSessions {
            running: vec![OtherSession {
                version_id: "甲".into(),
                max_heap_mb: 4096,
                natives_dir: Some(petalfall.natives_dir_for("甲")),
            }]
        }
    );
    assert_eq!(locks.activity("乙"), Some(InstanceActivity::Launching));
    assert_eq!(
        running
            .sessions
            .occupants()
            .into_iter()
            .map(|occupant| (occupant.key, occupant.running))
            .collect::<Vec<_>>(),
        [("t-甲".to_owned(), true), ("t-乙".to_owned(), false)]
    );
}

/// 两个不隔离的实例工作目录都是游戏目录：甲在跑时乙报 BUSY（working_dir），乙在会话表里的这一局与实例占用
/// 随之放开，立刻能改名。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_shared_instances_refuse_the_second_and_release_it_at_once() {
    use crate::commands::instances::rename_instance_with;
    let dir = tempfile::tempdir().unwrap();
    let facade = facade_with(dir.path(), &[("甲", None), ("乙", None)]);
    let running = RunningGame::default();
    running.mark_startup_done();
    let locks = InstanceLocks::default();
    let tasks = TaskRegistry::default();
    let games = Games(vec![test_games::spawn()]);

    let first = admit_launch(&running, &facade, &locks, &tasks, "t-甲", "甲")
        .await
        .unwrap();
    let (_ticket, _instance) = run_admitted(first, "甲", &games.0[0]).await;
    let err = admit_launch(&running, &facade, &locks, &tasks, "t-乙", "乙")
        .await
        .err()
        .unwrap();
    assert_eq!(err.code, BUSY);
    assert_eq!(
        err.detail,
        Some(json!({ "reason": "working_dir", "version_id": "甲", "phase": "running" }))
    );
    assert_eq!(locks.activity("乙"), None);
    assert!(!tasks.is_running("t-乙"));
    assert_eq!(
        running
            .sessions
            .occupants()
            .into_iter()
            .map(|occupant| occupant.key)
            .collect::<Vec<_>>(),
        ["t-甲"]
    );
    rename_instance_with(&facade, &locks, "乙", "丙")
        .await
        .unwrap();
}

/// 实例目录还在、版本 JSON 在启动器之外被删掉或写坏：准入报的码与 core 启动读不出版本时相同，JSON 不在报
/// version_not_installed（前端据此重扫实例列表），写坏报 version_broken 并带原因（前端给出修复入口）；会话表
/// 与实例的占用随之放开。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_or_broken_version_json_fails_with_the_launch_codes() {
    let dir = tempfile::tempdir().unwrap();
    let facade = facade_with(dir.path(), &[("甲", None), ("乙", None)]);
    let versions = dir.path().join(".minecraft").join("versions");
    std::fs::remove_file(versions.join("甲").join("甲.json")).unwrap();
    std::fs::write(versions.join("乙").join("乙.json"), b"{ \"id\": ").unwrap();
    let running = RunningGame::default();
    running.mark_startup_done();
    let locks = InstanceLocks::default();
    let tasks = TaskRegistry::default();

    let missing = admit_launch(&running, &facade, &locks, &tasks, "t-甲", "甲")
        .await
        .err()
        .unwrap();
    assert_eq!(
        missing.code,
        crate::commands::error::code::VERSION_NOT_INSTALLED
    );
    let broken = admit_launch(&running, &facade, &locks, &tasks, "t-乙", "乙")
        .await
        .err()
        .unwrap();
    assert_eq!(broken.code, FailureCode::VersionBroken.as_str());
    let reason = broken
        .detail
        .as_ref()
        .and_then(|detail| detail["reason"].as_str())
        .unwrap();
    assert!(reason.starts_with("版本 乙 的 JSON 损坏"), "{reason}");
    assert_eq!(locks.activity("甲"), None);
    assert_eq!(locks.activity("乙"), None);
    assert!(running.sessions.occupants().is_empty());
    assert!(!tasks.is_running("t-甲"));
    assert!(!tasks.is_running("t-乙"));
}

/// 基底在跑时启动以它为基底的实例报 instance_busy（基底在运行），反过来以它为基底的实例在跑时启动基底也报
/// instance_busy（基底被它占着）；被拒的那一局都没留在会话表里。两个实例都隔离，挡住它们的只有实例锁。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_base_and_an_instance_on_top_of_it_never_run_together() {
    let dir = tempfile::tempdir().unwrap();
    let facade = facade_with(
        dir.path(),
        &[("1.20.1", None), ("Fabric 生存", Some("1.20.1"))],
    );
    isolate(dir.path(), "1.20.1");
    isolate(dir.path(), "Fabric 生存");
    let running = RunningGame::default();
    running.mark_startup_done();
    let locks = InstanceLocks::default();
    let tasks = TaskRegistry::default();
    let games = Games(vec![test_games::spawn(), test_games::spawn()]);
    let keys = || {
        running
            .sessions
            .occupants()
            .into_iter()
            .map(|occupant| occupant.key)
            .collect::<Vec<_>>()
    };

    let base = admit_launch(&running, &facade, &locks, &tasks, "t-1.20.1", "1.20.1")
        .await
        .unwrap();
    let (ticket, instance) = run_admitted(base, "1.20.1", &games.0[0]).await;
    let err = admit_launch(&running, &facade, &locks, &tasks, "t-fabric", "Fabric 生存")
        .await
        .err()
        .unwrap();
    assert_eq!(err.code, crate::commands::error::code::INSTANCE_BUSY);
    assert_eq!(
        err.detail,
        Some(json!({ "id": "1.20.1", "activity": "running" }))
    );
    assert_eq!(keys(), ["t-1.20.1"]);
    drop(instance);
    running.sessions.release(ticket);

    let fabric = admit_launch(&running, &facade, &locks, &tasks, "t-fabric", "Fabric 生存")
        .await
        .unwrap();
    let (_ticket, _instance) = run_admitted(fabric, "Fabric 生存", &games.0[1]).await;
    let err = admit_launch(&running, &facade, &locks, &tasks, "t-1.20.1", "1.20.1")
        .await
        .err()
        .unwrap();
    assert_eq!(err.code, crate::commands::error::code::INSTANCE_BUSY);
    assert_eq!(
        err.detail,
        Some(json!({ "id": "1.20.1", "activity": "inherited", "used_by": "Fabric 生存" }))
    );
    assert_eq!(keys(), ["t-fabric"]);
}

/// 同一个原版上的两个隔离的加载器实例可以同开：后一局照常进表，交给 core 的别的局里，前一局登记的 natives 目录
/// 是原版的那一份，core 据此判 natives 是否被占。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn loader_instances_on_one_base_run_together_and_name_the_shared_natives() {
    let dir = tempfile::tempdir().unwrap();
    let facade = facade_with(
        dir.path(),
        &[
            ("1.20.1", None),
            ("Fabric 生存", Some("1.20.1")),
            ("Fabric 创造", Some("1.20.1")),
        ],
    );
    isolate(dir.path(), "Fabric 生存");
    isolate(dir.path(), "Fabric 创造");
    let petalfall = facade.snapshot().await;
    let running = RunningGame::default();
    running.mark_startup_done();
    let locks = InstanceLocks::default();
    let tasks = TaskRegistry::default();
    let games = Games(vec![test_games::spawn()]);

    let first = admit_launch(&running, &facade, &locks, &tasks, "t-生存", "Fabric 生存")
        .await
        .unwrap();
    let (_ticket, _instance) = run_admitted(first, "Fabric 生存", &games.0[0]).await;
    let second = admit_launch(&running, &facade, &locks, &tasks, "t-创造", "Fabric 创造")
        .await
        .unwrap();
    assert_eq!(
        second.others,
        OtherSessions {
            running: vec![OtherSession {
                version_id: "Fabric 生存".into(),
                max_heap_mb: 4096,
                natives_dir: Some(petalfall.natives_dir_for("1.20.1")),
            }]
        }
    );
    assert_eq!(
        second
            .others
            .natives_holder(&petalfall.natives_dir_for("1.20.1")),
        Some("Fabric 生存")
    );
}

/// 开机接回的一局不经准入，但登记了工作目录、natives 目录与最大堆：与它同一工作目录的新启动报 BUSY
/// （working_dir），隔离的照常进表，交给 core 的别的局里有它；别的游戏目录里接回的那一局没读继承链，natives
/// 目录为 None。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reattached_game_counts_for_later_launches() {
    let dir = tempfile::tempdir().unwrap();
    let elsewhere = dir.path().join("别处").join(".minecraft");
    let facade = facade_with(dir.path(), &[("甲", None), ("乙", None), ("丙", None)]);
    isolate(dir.path(), "丙");
    let petalfall = facade.snapshot().await;
    let games = Games(vec![test_games::spawn(), test_games::spawn()]);
    let started = unix_now();
    let here = test_games::record(&games.0[0], "甲", petalfall.game_dir(), None, started);
    let there = test_games::record(&games.0[1], "丁", &elsewhere, None, started);
    petalfall
        .save_running_record(RecordSlot::Legacy, &here)
        .await
        .unwrap();
    petalfall
        .save_running_record(RecordSlot::Dir, &there)
        .await
        .unwrap();
    let running = RunningGame::default();
    let locks = InstanceLocks::default();
    let tasks = TaskRegistry::default();
    let adopted = boot(&petalfall, &running, &locks).await;
    running.mark_startup_done();
    assert_eq!(adopted.len(), 2);

    let err = admit_launch(&running, &facade, &locks, &tasks, "t-乙", "乙")
        .await
        .err()
        .unwrap();
    assert_eq!(err.code, BUSY);
    assert_eq!(
        err.detail,
        Some(json!({ "reason": "working_dir", "version_id": "甲", "phase": "running" }))
    );
    assert_eq!(locks.activity("乙"), None);

    let admitted = admit_launch(&running, &facade, &locks, &tasks, "t-丙", "丙")
        .await
        .unwrap();
    assert_eq!(
        admitted.others,
        OtherSessions {
            running: vec![
                OtherSession {
                    version_id: "甲".into(),
                    max_heap_mb: 4096,
                    natives_dir: Some(petalfall.natives_dir_for("甲")),
                },
                OtherSession {
                    version_id: "丁".into(),
                    max_heap_mb: 4096,
                    natives_dir: None,
                },
            ]
        }
    );
}

#[tokio::test]
async fn crash_and_kill_exits_map_to_the_event_payload() {
    let crashed = settle("t-1", async {
        Finished {
            exit: exit("1.21", Some(3), true, false),
            problems: Vec::new(),
        }
    })
    .await;
    assert_eq!(
        serde_json::to_value(&crashed).unwrap(),
        json!({ "session_id": "t-1", "version_id": "1.21", "exit_code": 3, "crashed": true, "killed": false, "duration_ms": 61_000 })
    );
    // 收尾出了问题（例如等待进程失败）也照门面给的结局推出去，玩家点过结束的仍是 killed。
    let killed = settle("reattach-4242-133000000000000000", async {
        Finished {
            exit: exit("1.21", None, false, true),
            problems: vec![petalfall_core::CoreError::PlatformUnsupported],
        }
    })
    .await;
    assert_eq!(
        serde_json::to_value(&killed).unwrap(),
        json!({ "session_id": "reattach-4242-133000000000000000", "version_id": "1.21", "exit_code": null, "crashed": false, "killed": true, "duration_ms": 61_000 })
    );
}

/// 游戏目录在临时目录下的门面，自动备份按 `auto` 开关。
fn facade_in(dir: &std::path::Path, auto: bool) -> Facade {
    let config = petalfall_core::PetalfallConfig {
        game_directory: Some(dir.join(".minecraft")),
        world_backup: petalfall_core::WorldBackupSettings {
            auto,
            ..petalfall_core::WorldBackupSettings::default()
        },
        ..petalfall_core::PetalfallConfig::default()
    };
    Facade::new(
        petalfall_core::Petalfall::open(config, dir.to_path_buf(), dir.join("config.json"))
            .unwrap(),
    )
}

fn finished(version_id: &str) -> Finished {
    Finished {
        exit: exit(version_id, Some(0), false, false),
        problems: Vec::new(),
    }
}

/// 隔离实例 `id`（实例目录下已有 saves），里面放一个存档，level.dat 的修改时刻为 `modified`。
fn world(dir: &std::path::Path, id: &str, world: &str, modified: SystemTime) {
    let version = dir.join(".minecraft").join("versions").join(id);
    std::fs::create_dir_all(&version).unwrap();
    std::fs::write(
        version.join(format!("{id}.json")),
        format!(r#"{{"id":"{id}","type":"release","mainClass":"M"}}"#),
    )
    .unwrap();
    let world = version.join("saves").join(world);
    std::fs::create_dir_all(world.join("region")).unwrap();
    std::fs::write(world.join("region").join("r.0.0.mca"), b"region").unwrap();
    let level = std::fs::File::create(world.join("level.dat")).unwrap();
    level.set_modified(modified).unwrap();
}

/// 关着自动备份：实例与会话表里的这一局在退出事件之前一起放开，不转成「备份」，也不推备份事件。前端收到
/// 退出事件就可能立即启动下一个实例，放开必须先于推送。
#[tokio::test]
async fn without_auto_backup_everything_is_released_before_the_exit_event() {
    let dir = tempfile::tempdir().unwrap();
    let facade = facade_in(dir.path(), false);
    let started = SystemTime::now();
    world(
        dir.path(),
        "1.21",
        "新的世界",
        started + std::time::Duration::from_secs(60),
    );
    let locks = InstanceLocks::default();
    let guard = locks
        .acquire_with_bases("1.21", InstanceActivity::Running, &["原版".to_owned()])
        .unwrap();
    // 这一局的接回记录在新目录：收尾做完、从会话表放开之前就该删掉，下次打开落樱不再去认一个已经退出的
    // 进程。旧位置那份是别的局的，不动。
    let others = dir.path().join(petalfall_core::reattach::RUNNING_GAME_FILE);
    std::fs::write(&others, b"{}").unwrap();
    let own = dir
        .path()
        .join(petalfall_core::reattach::RUNNING_GAMES_DIR)
        .join("4242-133000000000000000.json");
    std::fs::create_dir_all(own.parent().unwrap()).unwrap();
    std::fs::write(&own, b"{}").unwrap();
    let order = std::cell::RefCell::new(Vec::new());
    watch(
        &facade,
        Watched {
            session_id: "t-1".into(),
            version_id: "1.21".into(),
            session_started: started,
            game_dir: dir.path().join(".minecraft"),
            instance: guard,
            record: Some(RecordFile {
                slot: RecordSlot::Dir,
                path: own.clone(),
            }),
        },
        async { finished("1.21") },
        || {
            assert!(!own.exists(), "放开这一局之前它的接回记录已删");
            assert!(others.exists(), "别的局的接回记录不动");
            order.borrow_mut().push("release".to_owned())
        },
        |exit| {
            assert_eq!(locks.activity("1.21"), None, "退出事件之前实例已放开");
            assert_eq!(locks.activity("原版"), None, "退出事件之前基底已放开");
            order
                .borrow_mut()
                .push(format!("exit {:?}", exit.exit_code))
        },
        |backup| order.borrow_mut().push(format!("backup {backup:?}")),
    )
    .await;
    assert_eq!(order.into_inner(), vec!["release", "exit Some(0)"]);
    assert_eq!(locks.activity("1.21"), None);
    let backups = dir
        .path()
        .join(".minecraft")
        .join(concat!(".", petalfall_base::app_slug!()))
        .join("backups");
    assert!(!backups.exists(), "关着自动备份不碰盘");
}

/// 开着自动备份：从会话表放开、退出事件推出时实例正在「备份」，只备份这一局写过 level.dat 的存档，
/// 备份事件在退出事件之后，推出时实例已放开，带着这一局的会话 id。
#[tokio::test]
async fn auto_backup_runs_after_the_exit_event_and_releases_the_instance_last() {
    let dir = tempfile::tempdir().unwrap();
    let facade = facade_in(dir.path(), true);
    let started = SystemTime::now();
    let hour = std::time::Duration::from_secs(3600);
    world(dir.path(), "1.21", "这局玩的", started + hour);
    world(dir.path(), "1.21", "上周玩的", started - hour);
    let locks = InstanceLocks::default();
    let guard = locks
        .acquire_with_bases("1.21", InstanceActivity::Launching, &[])
        .unwrap();
    guard.set_activity(InstanceActivity::Running);
    let order = std::cell::RefCell::new(Vec::new());
    let delivered = std::cell::RefCell::new(None);
    watch(
        &facade,
        Watched {
            session_id: "t-1".into(),
            version_id: "1.21".into(),
            session_started: started,
            game_dir: dir.path().join(".minecraft"),
            instance: guard,
            record: None,
        },
        async { finished("1.21") },
        || {
            assert_eq!(locks.activity("1.21"), Some(InstanceActivity::BackingUp));
            order.borrow_mut().push("release")
        },
        |_| {
            assert_eq!(locks.activity("1.21"), Some(InstanceActivity::BackingUp));
            // 备份期间实例不能再次启动，Mod 改动照常。
            let err = locks
                .acquire("1.21", InstanceActivity::Launching)
                .err()
                .unwrap();
            assert_eq!(err.detail.unwrap()["activity"], "backing_up");
            drop(locks.acquire("1.21", InstanceActivity::Modifying).unwrap());
            order.borrow_mut().push("exit")
        },
        |backup| {
            assert_eq!(locks.activity("1.21"), None, "推备份事件时实例已放开");
            order.borrow_mut().push("backup");
            *delivered.borrow_mut() = Some(backup);
        },
    )
    .await;
    assert_eq!(order.into_inner(), vec!["release", "exit", "backup"]);
    assert_eq!(locks.activity("1.21"), None);
    let payload = delivered.into_inner().unwrap();
    assert_eq!(payload.session_id, "t-1");
    assert_eq!(payload.instance_id, "1.21");
    assert_eq!(payload.backed_up, vec!["这局玩的".to_owned()]);
    assert!(payload.failed.is_empty(), "{:?}", payload.failed);
    let list = facade
        .snapshot()
        .await
        .list_world_backups("1.21", "这局玩的")
        .await
        .unwrap();
    assert_eq!(list.backups.len(), 1);
    assert_eq!(list.backups[0].kind, petalfall_core::BackupKind::Auto);
    let untouched = facade
        .snapshot()
        .await
        .list_world_backups("1.21", "上周玩的")
        .await
        .unwrap();
    assert!(untouched.backups.is_empty());
}

/// 这一局没进过任何存档：照样推一条两个列表都空的备份事件，推时实例已放开，前端靠它重读实例的活动。
#[tokio::test]
async fn auto_backup_with_nothing_played_still_reports_the_release() {
    let dir = tempfile::tempdir().unwrap();
    let facade = facade_in(dir.path(), true);
    let started = SystemTime::now();
    world(
        dir.path(),
        "1.21",
        "旧档",
        started - std::time::Duration::from_secs(60),
    );
    let locks = InstanceLocks::default();
    let guard = locks
        .acquire_with_bases("1.21", InstanceActivity::Running, &[])
        .unwrap();
    let order = std::cell::RefCell::new(Vec::new());
    let delivered = std::cell::RefCell::new(None);
    watch(
        &facade,
        Watched {
            session_id: "t-1".into(),
            version_id: "1.21".into(),
            session_started: started,
            game_dir: dir.path().join(".minecraft"),
            instance: guard,
            record: None,
        },
        async { finished("1.21") },
        || {},
        |_| order.borrow_mut().push("exit"),
        |backup| {
            assert_eq!(locks.activity("1.21"), None, "推备份事件时实例已放开");
            order.borrow_mut().push("backup");
            *delivered.borrow_mut() = Some(backup);
        },
    )
    .await;
    assert_eq!(order.into_inner(), vec!["exit", "backup"]);
    let payload = delivered.into_inner().unwrap();
    assert_eq!(payload.instance_id, "1.21");
    assert!(payload.backed_up.is_empty());
    assert!(payload.failed.is_empty());
    let list = facade
        .snapshot()
        .await
        .list_world_backups("1.21", "旧档")
        .await
        .unwrap();
    assert!(list.backups.is_empty(), "会话前写过的存档不备份");
}

/// 加载器实例退出后转去自动备份：备份只读实例自己的版本 JSON、设置与存档，基底在这一局从会话表放开之前就
/// 放开，基底这时能启动；实例自己一直占到备份做完。
#[tokio::test]
async fn auto_backup_frees_the_base_before_the_session_and_holds_only_the_instance() {
    let dir = tempfile::tempdir().unwrap();
    let facade = facade_in(dir.path(), true);
    let started = SystemTime::now();
    world(
        dir.path(),
        "Fabric 生存",
        "这局玩的",
        started + std::time::Duration::from_secs(3600),
    );
    let locks = InstanceLocks::default();
    let guard = locks
        .acquire_with_bases(
            "Fabric 生存",
            InstanceActivity::Running,
            &["1.20.1".to_owned()],
        )
        .unwrap();
    let backed_up = std::cell::RefCell::new(None);
    watch(
        &facade,
        Watched {
            session_id: "t-1".into(),
            version_id: "Fabric 生存".into(),
            session_started: started,
            game_dir: dir.path().join(".minecraft"),
            instance: guard,
            record: None,
        },
        async { finished("Fabric 生存") },
        || assert_eq!(locks.activity("1.20.1"), None, "放开这一局时基底已放开"),
        |_| {
            assert_eq!(
                locks.activity("Fabric 生存"),
                Some(InstanceActivity::BackingUp)
            );
            assert_eq!(locks.occupancy("1.20.1"), (None, None));
            // 前端收到退出事件就可能启动基底，这时实例还在备份。
            drop(
                locks
                    .acquire("1.20.1", InstanceActivity::Launching)
                    .unwrap(),
            );
        },
        |backup| {
            assert_eq!(locks.activity("Fabric 生存"), None);
            *backed_up.borrow_mut() = Some(backup.backed_up);
        },
    )
    .await;
    assert_eq!(
        backed_up.into_inner(),
        Some(vec!["这局玩的".to_owned()]),
        "备份事件要推出来"
    );
}

/// 游戏运行期间切换了当前目录：退出后的自动备份照这一局启动时的目录来，备份那边这局玩过的存档；新目录里
/// 同名实例是另一个实例，这局也写过的存档不碰。
#[tokio::test]
async fn auto_backup_follows_the_directory_the_session_ran_in() {
    let dir = tempfile::tempdir().unwrap();
    let facade = facade_in(dir.path(), true);
    let started = SystemTime::now();
    let hour = std::time::Duration::from_secs(3600);
    let home = dir.path().join(".minecraft");
    let elsewhere = dir.path().join("另一个");
    world(dir.path(), "1.21", "这局玩的", started + hour);
    world(&elsewhere, "1.21", "那边的", started + hour);
    let locks = InstanceLocks::default();
    let guard = locks
        .acquire_with_bases("1.21", InstanceActivity::Running, &[])
        .unwrap();
    let delivered = std::cell::RefCell::new(None);
    watch(
        &facade,
        Watched {
            session_id: "t-1".into(),
            version_id: "1.21".into(),
            session_started: started,
            game_dir: home.clone(),
            instance: guard,
            record: None,
        },
        async {
            facade
                .update(|petalfall| {
                    petalfall.set_game_directory(elsewhere.join(".minecraft"));
                    Ok::<_, CommandError>(())
                })
                .await
                .unwrap();
            finished("1.21")
        },
        || {},
        |_| {},
        |backup| *delivered.borrow_mut() = Some(backup),
    )
    .await;
    let payload = delivered.into_inner().unwrap();
    assert_eq!(payload.backed_up, vec!["这局玩的".to_owned()]);
    assert!(payload.failed.is_empty(), "{:?}", payload.failed);
    let mut launched = facade.snapshot().await;
    launched.set_game_dir(home);
    let list = launched
        .list_world_backups("1.21", "这局玩的")
        .await
        .unwrap();
    assert_eq!(list.backups.len(), 1);
    assert_eq!(list.backups[0].kind, petalfall_core::BackupKind::Auto);
    let current = facade.snapshot().await;
    assert!(current
        .list_world_backups("1.21", "那边的")
        .await
        .unwrap()
        .backups
        .is_empty());
    assert!(
        !elsewhere
            .join(".minecraft")
            .join(concat!(".", petalfall_base::app_slug!()))
            .join("backups")
            .exists(),
        "新目录里什么都不该备份"
    );
}

/// 单个存档失败带着它的错误码进 failed；整场没能开始时 failed 只有一项，存档名为 `*`。
#[test]
fn auto_backup_failures_keep_their_codes() {
    let payload = world_backup_event(
        "t-1",
        "生存",
        Ok(AutoBackupOutcome {
            backed_up: vec!["a".into()],
            failed: vec![(
                "b".into(),
                petalfall_core::CoreError::WorldNotFound {
                    version_id: "生存".into(),
                    world: "b".into(),
                },
            )],
        }),
    );
    assert_eq!(payload.backed_up, vec!["a".to_owned()]);
    assert_eq!(payload.failed.len(), 1);
    assert_eq!(payload.failed[0].world, "b");
    assert_eq!(payload.failed[0].error.code, "world_not_found");
    let json = serde_json::to_value(&payload).unwrap();
    assert_eq!(json["failed"][0]["error"]["code"], "world_not_found");
    assert_eq!(json["instance_id"], "生存");
    assert_eq!(json["session_id"], "t-1");

    let whole = world_backup_event(
        "t-1",
        "生存",
        Err(petalfall_core::CoreError::VersionNotInstalled {
            id: "生存".into()
        }),
    );
    assert!(whole.backed_up.is_empty());
    assert_eq!(whole.failed.len(), 1);
    assert_eq!(whole.failed[0].world, "*");
    assert_eq!(whole.failed[0].error.code, "version_not_installed");
}
