use super::*;
use crate::config::PetalfallConfig;
use crate::error::CoreError;
use petalfall_launch::logfile::SessionOutcome;
use petalfall_launch::{LogSource, SessionLog};

const FABRIC_MISSING_DEPENDENCY: &[&str] = &[
    "[19:32:11] [main/INFO]: Loading Minecraft 1.20.1 with Fabric Loader 0.15.7",
    "[19:32:12] [main/ERROR]: Incompatible mod set!",
    "net.fabricmc.loader.impl.FormattedException: Incompatible mod set!",
    "Exception in thread \"main\" java.lang.RuntimeException: Mod resolution failed",
    "\t - Mod 'Sodium' (sodium) 0.5.3 requires version 0.90.0 or later of fabric-api, which is missing!",
];

const HEALTHY: &[&str] = &[
    "[19:30:02] [main/INFO]: Loading 42 mods:",
    "\t - Mod 'Sodium' (sodium) 0.5.3",
    "[19:30:11] [Render thread/INFO]: Setting user: Steve",
];

/// 真实 JVM 崩溃（Java 17，Windows）：进程以 1 退出，只有错误头说得出死在原生代码里。
#[test]
fn jvm_fatal_header_in_hs_err_is_a_native_crash_clue_with_its_line() {
    let hs_err = "#\n# A fatal error has been detected by the Java Runtime Environment:\n#\n#  EXCEPTION_ACCESS_VIOLATION (0xc0000005) at pc=0x00007ffb617ce847, pid=83492, tid=72668\n#\n";
    let report = CrashReport::from_sources(
        &[
            ScanInput {
                source: CrashSource::SessionLog,
                path: Some("session.log".into()),
                lines: numbered(&["[main/INFO]: Loading"], 1),
            },
            ScanInput::numbered(CrashSource::HsErr, Some("hs_err.log".into()), hs_err),
        ],
        Some(1),
    );
    assert_eq!(report.diagnoses.len(), 1);
    let clue = &report.diagnoses[0];
    assert_eq!(clue.category, CrashCategory::NativeCrash);
    assert_eq!(clue.source, CrashSource::HsErr);
    assert_eq!(clue.detail.as_deref(), Some("0xC0000005"));
    assert_eq!(clue.line, 4);
    assert_eq!(
        clue.context,
        vec![
            "# A fatal error has been detected by the Java Runtime Environment:",
            "#"
        ]
    );
}

fn numbered(lines: &[&'static str], first: u64) -> Vec<(&'static str, u64)> {
    lines
        .iter()
        .enumerate()
        .map(|(i, l)| (*l, first + i as u64))
        .collect()
}

/// 只有会话日志一个来源、没有退出码时的报告。
fn session_only(lines: &[&'static str], first: u64) -> CrashReport {
    CrashReport::from_sources(
        &[ScanInput {
            source: CrashSource::SessionLog,
            path: None,
            lines: numbered(lines, first),
        }],
        None,
    )
}

fn petalfall_at(root: &Path) -> Petalfall {
    Petalfall::for_test(
        PetalfallConfig::default(),
        root.to_path_buf(),
        root.join(".minecraft"),
    )
}

fn put_version(root: &Path, id: &str) -> PathBuf {
    let dir = root.join(".minecraft").join("versions").join(id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(format!("{id}.json")),
        format!(r#"{{"id":"{id}","type":"release","mainClass":"m"}}"#),
    )
    .unwrap();
    dir
}

/// 一个只有 fabric.mod.json 的最小 jar。
fn put_fabric_mod(mods_dir: &Path, file_name: &str, mod_id: &str) {
    use std::io::Write;
    std::fs::create_dir_all(mods_dir).unwrap();
    let file = std::fs::File::create(mods_dir.join(file_name)).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
        .unwrap();
    write!(
        zip,
        r#"{{"schemaVersion":1,"id":"{mod_id}","version":"1.0.0","name":"{mod_id}"}}"#
    )
    .unwrap();
    zip.finish().unwrap();
}

#[test]
fn clues_carry_absolute_line_numbers_and_two_lines_of_context() {
    let report = session_only(FABRIC_MISSING_DEPENDENCY, 120);
    assert_eq!(report.diagnoses.len(), 1);
    let clue = &report.diagnoses[0];
    assert_eq!(clue.category, CrashCategory::MissingDependency);
    assert_eq!(clue.detail.as_deref(), Some("fabric-api"));
    // 第一条命中「Incompatible mod set」的是输入的第 2 行，即日志第 121 行。
    assert_eq!(clue.line, 121);
    assert_eq!(clue.context, vec![FABRIC_MISSING_DEPENDENCY[0].to_owned()]);
    let ids: Vec<&str> = report.suspects.iter().map(|s| s.mod_id.as_str()).collect();
    assert_eq!(ids, vec!["sodium", "fabric-api"]);
}

#[test]
fn context_is_capped_at_two_lines() {
    let lines = ["a", "b", "c", "java.lang.OutOfMemoryError: Java heap space"];
    let report = session_only(&lines, 1);
    assert_eq!(report.diagnoses[0].line, 4);
    assert_eq!(report.diagnoses[0].context, vec!["b", "c"]);
}

#[test]
fn manual_debug_crash_drops_other_clues_and_suspects() {
    let report = CrashReport::from_sources(
        &[
            ScanInput {
                source: CrashSource::SessionLog,
                path: None,
                lines: numbered(FABRIC_MISSING_DEPENDENCY, 1),
            },
            ScanInput {
                source: CrashSource::CrashReport,
                path: None,
                lines: numbered(&["Description: Manually triggered debug crash"], 5),
            },
        ],
        Some(-1),
    );
    assert_eq!(report.diagnoses.len(), 1);
    assert_eq!(
        report.diagnoses[0].category,
        CrashCategory::ManualDebugCrash
    );
    assert_eq!(report.diagnoses[0].source, CrashSource::CrashReport);
    assert_eq!(report.diagnoses[0].line, 5);
    assert!(report.suspects.is_empty());
}

#[test]
fn healthy_log_names_no_suspects() {
    let report = session_only(HEALTHY, 1);
    assert!(report.diagnoses.is_empty());
    assert!(report.suspects.is_empty());
}

#[test]
fn file_name_join_requires_prefix_plus_separator() {
    assert!(file_name_matches_mod_id(
        "sodium-fabric-0.5.3.jar",
        "sodium"
    ));
    assert!(file_name_matches_mod_id("JEI_1.20.1-15.2.0.27.jar", "jei"));
    assert!(file_name_matches_mod_id("lithium.jar.disabled", "lithium"));
    assert!(!file_name_matches_mod_id("fabric-api-0.92.2.jar", "api"));
    assert!(!file_name_matches_mod_id("sodium-0.5.3.jar", "sod"));
}

#[tokio::test]
async fn suspects_join_mod_ids_to_files_by_metadata_then_name() {
    let tmp = tempfile::tempdir().unwrap();
    let mods = tmp.path().join("mods");
    // 文件名与 mod id 毫无关系，只能靠 jar 里的元数据认出来。
    put_fabric_mod(&mods, "zz-renderer-5.jar", "sodium");
    // 不是 jar：没有元数据，按文件名惯例认。
    std::fs::write(mods.join("fabric-api-0.92.2.jar.disabled"), b"not a zip").unwrap();
    let mut report = session_only(FABRIC_MISSING_DEPENDENCY, 1);
    report.join_suspects(tmp.path()).await.unwrap();
    assert_eq!(
        report.suspects,
        vec![
            CrashSuspect {
                mod_id: "sodium".into(),
                file_name: Some("zz-renderer-5.jar".into()),
            },
            CrashSuspect {
                mod_id: "fabric-api".into(),
                file_name: Some("fabric-api-0.92.2.jar.disabled".into()),
            },
        ]
    );
}

#[tokio::test]
async fn missing_mods_dir_leaves_suspects_unjoined() {
    let tmp = tempfile::tempdir().unwrap();
    let mut report = session_only(FABRIC_MISSING_DEPENDENCY, 1);
    report.join_suspects(tmp.path()).await.unwrap();
    assert!(report.suspects.iter().all(|s| s.file_name.is_none()));
}

/// 加载器读不开 jar 时的报错：路径与原因在同一行，jar 读不出 mod id，日志也就点不了名。
const CORRUPTED_PFBAD: &str =
    r"java.util.zip.ZipException: zip END header not found: D:\mc\mods\pfbad-1.0.0.jar";

/// 不是合法 zip 的 jar：扫描照样列出它，只是没有元数据。
fn put_broken_jar(mods_dir: &Path, file_name: &str) {
    std::fs::create_dir_all(mods_dir).unwrap();
    std::fs::write(mods_dir.join(file_name), b"not a zip").unwrap();
}

fn suspect(mod_id: &str, file_name: &str) -> CrashSuspect {
    CrashSuspect {
        mod_id: mod_id.into(),
        file_name: Some(file_name.into()),
    }
}

#[tokio::test]
async fn corrupted_jar_in_mods_joins_suspects_by_file_name() {
    let tmp = tempfile::tempdir().unwrap();
    let mods = tmp.path().join("mods");
    put_broken_jar(&mods, "pfbad-1.0.0.jar");
    put_fabric_mod(&mods, "sodium-0.5.3.jar", "sodium");
    let mut report = session_only(&[CORRUPTED_PFBAD], 1);
    assert_eq!(report.diagnoses[0].category, CrashCategory::CorruptedJar);
    assert!(report.suspects.is_empty(), "日志本身点不出这个 Mod");

    report.join_suspects(tmp.path()).await.unwrap();

    assert_eq!(
        report.suspects,
        vec![suspect("pfbad-1.0.0", "pfbad-1.0.0.jar")]
    );
}

#[tokio::test]
async fn corrupted_jar_leads_the_suspects_and_is_not_listed_twice() {
    let tmp = tempfile::tempdir().unwrap();
    let mods = tmp.path().join("mods");
    put_broken_jar(&mods, "pfbad-1.0.0.jar");
    put_fabric_mod(&mods, "zz-renderer-5.jar", "sodium");
    let lines = [FABRIC_MISSING_DEPENDENCY, &[CORRUPTED_PFBAD]].concat();
    let mut report = session_only(&lines, 1);
    report.join_suspects(tmp.path()).await.unwrap();
    assert_eq!(
        report.suspects,
        vec![
            suspect("pfbad-1.0.0", "pfbad-1.0.0.jar"),
            suspect("sodium", "zz-renderer-5.jar"),
            CrashSuspect {
                mod_id: "fabric-api".into(),
                file_name: None,
            },
        ]
    );

    // 日志已经点了名、也对上了这个文件：不再多出一行
    let tmp = tempfile::tempdir().unwrap();
    put_broken_jar(&tmp.path().join("mods"), "sodium-0.5.3.jar");
    let named = r"error in opening zip file D:\mc\mods\sodium-0.5.3.jar";
    let lines = [FABRIC_MISSING_DEPENDENCY, &[named]].concat();
    let mut report = session_only(&lines, 1);
    report.join_suspects(tmp.path()).await.unwrap();
    assert_eq!(
        report.suspects,
        vec![
            suspect("sodium", "sodium-0.5.3.jar"),
            CrashSuspect {
                mod_id: "fabric-api".into(),
                file_name: None,
            },
        ]
    );
}

#[tokio::test]
async fn corrupted_jar_needs_a_mods_path_and_a_file_on_disk() {
    let tmp = tempfile::tempdir().unwrap();
    put_broken_jar(&tmp.path().join("mods"), "pfbad-1.0.0.jar");
    for line in [
        // 不在 mods 目录下：同名只是巧合，该走修复而不是停用 Mod
        r"Error: Invalid or corrupt jarfile D:\mc\libraries\pfbad-1.0.0.jar",
        // 这一行没写路径
        "java.util.zip.ZipException: zip END header not found",
        // 写了路径，盘上没有这个文件：不猜
        r"zip file is empty D:\mc\mods\ghost-2.0.jar",
    ] {
        let mut report = session_only(&[line], 1);
        report.join_suspects(tmp.path()).await.unwrap();
        assert_eq!(report.suspects, vec![], "{line}");
    }
}

#[tokio::test]
async fn corrupted_jar_match_takes_the_whole_file_name() {
    let tmp = tempfile::tempdir().unwrap();
    let mods = tmp.path().join("mods");
    // 列表按文件名排序，bad 在 pfbad 前：子串匹配会先撞上它
    put_broken_jar(&mods, "bad-1.0.0.jar");
    put_broken_jar(&mods, "pfbad-1.0.0.jar");
    let mut report = session_only(&[CORRUPTED_PFBAD], 1);
    report.join_suspects(tmp.path()).await.unwrap();
    assert_eq!(
        report.suspects,
        vec![suspect("pfbad-1.0.0", "pfbad-1.0.0.jar")]
    );
}

#[tokio::test]
async fn corrupted_jar_match_tolerates_separators_case_and_the_disabled_state() {
    let tmp = tempfile::tempdir().unwrap();
    // 崩溃之后玩家把它停用了，再粘贴日志来诊断
    put_broken_jar(&tmp.path().join("mods"), "PFBad-1.0.0.jar.disabled");
    let mut report = session_only(
        &["error in opening zip file file:/D:/mc/Mods/pfbad-1.0.0.jar"],
        1,
    );
    report.join_suspects(tmp.path()).await.unwrap();
    assert_eq!(
        report.suspects,
        vec![suspect("PFBad-1.0.0", "PFBad-1.0.0.jar.disabled")]
    );
}

#[tokio::test]
async fn corrupted_jar_with_readable_metadata_reports_its_mod_id() {
    let tmp = tempfile::tempdir().unwrap();
    put_fabric_mod(&tmp.path().join("mods"), "pfbad-1.0.0.jar", "pfbad");
    let mut report = session_only(&[CORRUPTED_PFBAD], 1);
    report.join_suspects(tmp.path()).await.unwrap();
    assert_eq!(report.suspects, vec![suspect("pfbad", "pfbad-1.0.0.jar")]);
}

#[tokio::test]
async fn corrupted_jar_without_a_mods_dir_is_not_an_error() {
    let tmp = tempfile::tempdir().unwrap();
    let mut report = session_only(&[CORRUPTED_PFBAD], 1);
    report.join_suspects(tmp.path()).await.unwrap();
    assert_eq!(report.suspects, vec![]);
}

#[tokio::test]
async fn saved_report_round_trips_and_finds_its_log_after_rotation() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let version_dir = put_version(tmp.path(), "1.20.1-fabric");
    assert_eq!(petalfall.last_crash("1.20.1-fabric").await.unwrap(), None);

    let logs = logs_dir(&version_dir);
    let mut log = SessionLog::create(&logs, "1.20.1-fabric", 1_000)
        .await
        .unwrap();
    log.write(1_500, LogSource::Game, None, "boom")
        .await
        .unwrap();
    log.finish(2_000, SessionOutcome::Crashed).await.unwrap();

    let mut report = session_only(FABRIC_MISSING_DEPENDENCY, 1);
    report.at = Some(2_000);
    report.exit_code = Some(-1);
    report.session_started_at = Some(1_000);
    report.max_memory_mb = Some(4096);
    report.warnings = vec![LaunchWarning::GamePath];
    report.log_path = Some("不会被存下来".into());
    save_crash_report(&version_dir, &report).await.unwrap();

    let loaded = petalfall
        .last_crash("1.20.1-fabric")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(loaded.exit_code, Some(-1));
    assert_eq!(loaded.max_memory_mb, Some(4096));
    assert_eq!(loaded.warnings, vec![LaunchWarning::GamePath]);
    assert_eq!(loaded.diagnoses, report.diagnoses);
    assert_eq!(
        loaded.log_path,
        Some(logs.join(LATEST_LOG).display().to_string())
    );

    // 下一次启动把那份日志滚动成 1000.log，报告照样找得回来。
    SessionLog::create(&logs, "1.20.1-fabric", 9_000)
        .await
        .unwrap();
    let loaded = petalfall
        .last_crash("1.20.1-fabric")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        loaded.log_path,
        Some(logs.join("1000.log").display().to_string())
    );
}

/// 数据格式号为 1 的版本不认得的提醒另存在 `added_warnings`，崩溃页读到的仍是按启动阶段排好的整份提醒。
#[tokio::test]
async fn warnings_added_after_format_1_are_saved_aside_and_read_back() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let version_dir = put_version(tmp.path(), "1.20.3");
    let mut report = session_only(FABRIC_MISSING_DEPENDENCY, 1);
    report.at = Some(3_000);
    report.warnings = vec![
        LaunchWarning::LongPlayerName,
        LaunchWarning::PlayerNameChars,
        LaunchWarning::OnedriveFolder,
    ];
    save_crash_report(&version_dir, &report).await.unwrap();

    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(crash_report_path(&version_dir)).unwrap()).unwrap();
    assert_eq!(
        written["report"]["warnings"],
        serde_json::json!(["long_player_name", "onedrive_folder"])
    );
    assert_eq!(
        written["report"]["added_warnings"],
        serde_json::json!(["player_name_chars"])
    );

    let loaded = petalfall.last_crash("1.20.3").await.unwrap().unwrap();
    assert_eq!(loaded.warnings, report.warnings);
    assert_eq!(last_crash_at(&version_dir).await.unwrap(), Some(3_000));
    // 界面拿到的是并回之后的一份，不带另存的键。
    let wire = serde_json::to_value(&loaded).unwrap();
    assert_eq!(
        wire["warnings"],
        serde_json::json!(["long_player_name", "player_name_chars", "onedrive_folder"])
    );
    assert!(wire.get("added_warnings").is_none(), "{wire}");
}

#[tokio::test]
async fn unknown_instance_is_an_error_not_an_empty_record() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    for err in [
        petalfall.last_crash("ghost").await.unwrap_err(),
        petalfall.last_launch_log("ghost").await.unwrap_err(),
        petalfall.launch_sessions("ghost").await.unwrap_err(),
        petalfall.launch_log("ghost", 1).await.unwrap_err(),
        petalfall.diagnose_crash("ghost", "x").await.unwrap_err(),
    ] {
        assert!(
            matches!(&err, CoreError::VersionNotInstalled { id } if id == "ghost"),
            "{err:?}"
        );
    }
}

/// 带路径成分的 id 在拼路径前就被拦下：游戏目录之外即便真有一份崩溃记录与日志也读不到。
#[tokio::test]
async fn unsafe_instance_id_is_rejected_before_touching_the_disk() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    put_version(tmp.path(), "1.21");
    let outside = tmp.path().join("outside");
    let report_path = crash_report_path(&outside);
    std::fs::create_dir_all(report_path.parent().unwrap()).unwrap();
    std::fs::write(&report_path, r#"{"format":1,"report":{}}"#).unwrap();
    std::fs::create_dir_all(logs_dir(&outside)).unwrap();
    std::fs::write(
        logs_dir(&outside).join(LATEST_LOG),
        "[+0.000] [game] secret\n",
    )
    .unwrap();

    for id in [r"..\..\outside", "../../outside", r"..\outside"] {
        for err in [
            petalfall.last_crash(id).await.unwrap_err(),
            petalfall.last_launch_log(id).await.unwrap_err(),
        ] {
            assert!(
                matches!(&err, CoreError::Instance(crate::InstanceError::InvalidId { id: bad }) if bad == id),
                "{id}：{err:?}"
            );
        }
    }
}

#[tokio::test]
async fn corrupt_report_file_is_an_error() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let version_dir = put_version(tmp.path(), "1.21");
    let path = crash_report_path(&version_dir);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, r#"{"format":99,"report":{}}"#).unwrap();
    assert!(petalfall.last_crash("1.21").await.is_err());
    std::fs::write(&path, "{ broken").unwrap();
    assert!(petalfall.last_crash("1.21").await.is_err());
}

#[tokio::test]
async fn diagnose_crash_joins_against_the_instance_mods() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    put_version(tmp.path(), "1.20.1");
    // 原版正式版在默认隔离档位下共用 .minecraft 根。
    put_fabric_mod(
        &tmp.path().join(".minecraft").join("mods"),
        "s.jar",
        "sodium",
    );
    let report = petalfall
        .diagnose_crash("1.20.1", &FABRIC_MISSING_DEPENDENCY.join("\n"))
        .await
        .unwrap();
    assert_eq!(report.at, None);
    assert_eq!(report.diagnoses[0].line, 2);
    assert_eq!(report.suspects[0].file_name.as_deref(), Some("s.jar"));
    // 粘贴的文本不是文件：没有参与扫描的文件，也没有退出码说明。
    assert!(report.scanned_files.is_empty());
    assert_eq!(report.exit_code_note, None);
    assert_eq!(report.diagnoses[0].source, CrashSource::SessionLog);
}

fn now_ms() -> u64 {
    petalfall_launch::unix_millis().unwrap()
}

/// 写一个文件并把修改时间设为某个 Unix 毫秒。
fn put_file_at(path: &Path, text: &str, mtime_ms: u64) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(UNIX_EPOCH + std::time::Duration::from_millis(mtime_ms))
        .unwrap();
}

#[tokio::test]
async fn crash_file_finders_take_only_this_sessions_files() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let started = now_ms();
    const MINUTE: u64 = 60_000;

    // 什么都没有：两个都找不到，也不是错误。
    assert_eq!(find_hs_err(dir, Some(4242), started).await.unwrap(), None);
    assert_eq!(find_crash_report(dir, started).await.unwrap(), None);

    let ours = dir.join("hs_err_pid4242.log");
    put_file_at(&ours, "# A fatal error", started + 5_000);
    put_file_at(&dir.join("hs_err_pid99.log"), "old", started - 60 * MINUTE);
    assert_eq!(
        find_hs_err(dir, Some(4242), started).await.unwrap(),
        Some(ours.clone())
    );
    // 别的 pid 的旧文件不认；pid 未知时不找。
    assert_eq!(find_hs_err(dir, Some(99), started).await.unwrap(), None);
    assert_eq!(find_hs_err(dir, None, started).await.unwrap(), None);
    // pid 对得上但写在会话开始前 10 分钟：pid 被复用了，不是这一次的。
    put_file_at(&ours, "# A fatal error", started - 10 * MINUTE);
    assert_eq!(find_hs_err(dir, Some(4242), started).await.unwrap(), None);
    // 2 秒的修改时间精度余量：恰在余量边上算，再早 1 毫秒不算。
    put_file_at(&ours, "x", started - MTIME_SLACK_MS);
    assert_eq!(
        find_hs_err(dir, Some(4242), started).await.unwrap(),
        Some(ours.clone())
    );
    put_file_at(&ours, "x", started - MTIME_SLACK_MS - 1);
    assert_eq!(find_hs_err(dir, Some(4242), started).await.unwrap(), None);

    let reports = dir.join(CRASH_REPORTS_DIR);
    put_file_at(
        &reports.join("crash-2026-10-31_11.00.00-client.txt"),
        "before",
        started - MINUTE,
    );
    put_file_at(
        &reports.join("crash-2026-10-31_12.00.01-client.txt"),
        "after 1",
        started + 1_000,
    );
    let newest = reports.join("crash-2026-10-31_12.00.03-client.txt");
    put_file_at(&newest, "after 2", started + 3_000);
    // 更晚但名字不像崩溃报告的，以及名字像但其实是目录的，都不算。
    put_file_at(&reports.join("notes.txt"), "x", started + 9_000);
    put_file_at(&reports.join("crash-a.log"), "x", started + 9_000);
    std::fs::create_dir_all(reports.join("crash-folder.txt")).unwrap();
    assert_eq!(find_crash_report(dir, started).await.unwrap(), Some(newest));
    // 会话开始后一份都没有：不拿旧的凑数。
    assert_eq!(
        find_crash_report(dir, started + 60 * MINUTE).await.unwrap(),
        None
    );
}

#[tokio::test]
async fn read_head_reads_lossily_and_stops_at_the_cap() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("hs_err_pid1.log");
    let mut bytes = b"# C  [ig9icd64.dll+0x1]\n\xff\xfe gbk\n".to_vec();
    bytes.resize(CRASH_FILE_HEAD_BYTES as usize + 4096, b'x');
    std::fs::write(&path, &bytes).unwrap();
    let head = read_head_for_diagnosis(&path).await.unwrap();
    assert!(head.starts_with("# C  [ig9icd64.dll+0x1]\n\u{FFFD}\u{FFFD} gbk\n"));
    // 两个非法字节各换成一个 3 字节的替换字符，其余原样：总长 = 上限 + 2 * (3 - 1)。
    assert_eq!(head.len(), CRASH_FILE_HEAD_BYTES as usize + 4);
    assert!(
        read_head_for_diagnosis(&tmp.path().join("missing.log"))
            .await
            .is_err()
    );
}

const FAKE_TOKEN: &str = "eyJhbGciOiJIUzI1NiJ9.eyJ4dWlkIjoiMjUzNTQwMDAwMDAwMDAwMCIsInN1YiI6InBldGFsZmFsbCJ9.Zm9yLXRlc3RzLW9ubHktbm90LWEtcmVhbC1zaWduYXR1cmU";
const FAKE_UUID: &str = "0123456789abcdef0123456789abcdef";

/// JVM 写下的 hs_err 带着整条启动参数，形状取自 JDK 26 实际写下的文件：开头摘要的 `Command Line:` 在扫描范围里，
/// 进程段的 `java_command:` 也读进了内存。读出来令牌已遮掉、其余照旧，磁盘上的原文件不动。
#[tokio::test]
async fn read_head_hides_the_access_token_in_hs_err_command_lines() {
    let args = format!(
        "net.minecraft.client.main.Main --username Steve --version 1.21.1 --uuid {FAKE_UUID} --accessToken {FAKE_TOKEN} --userType msa"
    );
    let hs_err = format!(
        "#\n\
             # A fatal error has been detected by the Java Runtime Environment:\n\
             #\n\
             #  fatal error: OutOfMemory encountered: Java heap space\n\
             \n\
             ---------------  S U M M A R Y ------------\n\
             \n\
             Command Line: -Xmx4096m {args}\n\
             \n\
             Host: AMD Ryzen 9, 32 cores, 93G,  Windows 11 , 64 bit Build 26100\n\
             \n\
             ---------------  P R O C E S S  ---------------\n\
             \n\
             VM Arguments:\n\
             jvm_args: -Xmx4096m\n\
             java_command: {args}\n\
             Launcher Type: SUN_STANDARD\n"
    );
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("hs_err_pid4242.log");
    std::fs::write(&path, &hs_err).unwrap();

    let head = read_head_for_diagnosis(&path).await.unwrap();
    let hidden = format!(
        "net.minecraft.client.main.Main --username Steve --version 1.21.1 --uuid {FAKE_UUID} --accessToken <已隐藏> --userType msa"
    );
    assert_eq!(head, hs_err.replace(&args, &hidden));
    assert!(!head.contains(FAKE_TOKEN));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), hs_err);
}

/// 旧版本存下的报告没经过遮挡：1.7.10 原版启动时打的会话 id 落在显卡线索的上下文里，Java 拒绝的参数带着令牌，
/// 命中了 JVM 参数线索，令牌也进了提取出的信息。读报告时这三处都遮掉，其余照旧。
#[tokio::test]
async fn last_crash_hides_tokens_left_in_reports_saved_before_redaction() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let version_dir = put_version(tmp.path(), "1.7.10");
    let session_id =
        format!("[Client thread/INFO]: (Session ID is token:{FAKE_TOKEN}:{FAKE_UUID})");
    let rejected = format!("Unrecognized option: --accessToken={FAKE_TOKEN}");
    let lines = [
        "[Client thread/INFO]: Setting user: Steve",
        session_id.as_str(),
        "[Client thread/ERROR]: Couldn't set pixel format",
        "org.lwjgl.LWJGLException: Pixel format not accelerated",
        rejected.as_str(),
    ];
    let numbered: Vec<(&str, u64)> = lines
        .iter()
        .enumerate()
        .map(|(i, l)| (*l, i as u64 + 1))
        .collect();
    let mut crash = CrashReport::from_sources(
        &[ScanInput {
            source: CrashSource::SessionLog,
            path: None,
            lines: numbered,
        }],
        Some(1),
    );
    crash.at = Some(9_000);
    save_crash_report(&version_dir, &crash).await.unwrap();
    let stored = std::fs::read_to_string(crash_report_path(&version_dir)).unwrap();
    assert!(
        stored.contains(FAKE_TOKEN),
        "报告构建与保存本身不遮，遮挡在读报告时：{stored}"
    );

    /// 类别、命中行、上下文、提取的信息、行号。
    type ClueView<'a> = (CrashCategory, &'a str, Vec<&'a str>, Option<&'a str>, u64);
    let loaded = petalfall.last_crash("1.7.10").await.unwrap().unwrap();
    let view: Vec<ClueView<'_>> = loaded
        .diagnoses
        .iter()
        .map(|c| {
            (
                c.category,
                c.matched.as_str(),
                c.context.iter().map(String::as_str).collect(),
                c.detail.as_deref(),
                c.line,
            )
        })
        .collect();
    let hidden_session_id =
        format!("[Client thread/INFO]: (Session ID is token:<已隐藏>:{FAKE_UUID})");
    assert_eq!(
        view,
        vec![
            (
                CrashCategory::JvmArgsInvalid,
                "Unrecognized option: --accessToken=<已隐藏>",
                vec![
                    "[Client thread/ERROR]: Couldn't set pixel format",
                    "org.lwjgl.LWJGLException: Pixel format not accelerated",
                ],
                Some("--accessToken=<已隐藏>"),
                5,
            ),
            (
                CrashCategory::GraphicsDriver,
                "org.lwjgl.LWJGLException: Pixel format not accelerated",
                vec![
                    hidden_session_id.as_str(),
                    "[Client thread/ERROR]: Couldn't set pixel format",
                ],
                None,
                4,
            ),
        ]
    );
}

const HS_ERR: &str = "#\n\
        # A fatal error has been detected by the Java Runtime Environment:\n\
        #\n\
        #  EXCEPTION_ACCESS_VIOLATION (0xc0000005) at pc=0x00007ffb49f76a27, pid=4242, tid=6484\n\
        #\n\
        # JRE version: OpenJDK Runtime Environment (17.0.8+7) (build 17.0.8+7)\n\
        # Problematic frame:\n\
        # C  [ig9icd64.dll+0x57a41c]\n\
        #\n\
        Dynamic libraries:\n\
        0x00007ffb49000000 - 0x00007ffb4a9f6000 \tC:\\WINDOWS\\System32\\DriverStore\\FileRepository\\iigd_dch.inf_amd64_f1c2\\ig9icd64.dll\n";

#[test]
fn hs_err_frame_is_a_clue_numbered_by_its_own_file() {
    let session = numbered(HEALTHY, 300);
    let inputs = [
        ScanInput {
            source: CrashSource::SessionLog,
            path: Some(r"D:\mc\logs\latest.log".into()),
            lines: session,
        },
        ScanInput::numbered(
            CrashSource::HsErr,
            Some(r"D:\mc\hs_err_pid4242.log".into()),
            HS_ERR,
        ),
    ];
    let report = CrashReport::from_sources(&inputs, Some(-1_073_741_819));
    assert_eq!(report.diagnoses.len(), 1, "{:?}", report.diagnoses);
    let clue = &report.diagnoses[0];
    assert_eq!(clue.category, CrashCategory::IntelGraphicsDriver);
    assert_eq!(clue.source, CrashSource::HsErr);
    assert_eq!(clue.line, 8);
    assert_eq!(clue.detail.as_deref(), Some("ig9icd64.dll"));
    assert_eq!(
        clue.context,
        vec![
            "# JRE version: OpenJDK Runtime Environment (17.0.8+7) (build 17.0.8+7)",
            "# Problematic frame:"
        ]
    );
    // 规则命中了，退出码只给说明、不再兜底出 native_crash。
    assert_eq!(report.exit_code, Some(-1_073_741_819));
    assert_eq!(
        report.exit_code_note.as_ref().map(|n| n.hex.as_str()),
        Some("0xC0000005")
    );
    assert_eq!(
        report.scanned_files,
        vec![
            ScannedFile {
                kind: CrashSource::SessionLog,
                path: r"D:\mc\logs\latest.log".into(),
            },
            ScannedFile {
                kind: CrashSource::HsErr,
                path: r"D:\mc\hs_err_pid4242.log".into(),
            },
        ]
    );
    // hs_err 带着 JVM 致命错误头，崩溃迹象成立，会话日志里点名的 sodium 列为嫌疑。
    let ids: Vec<&str> = report.suspects.iter().map(|s| s.mod_id.as_str()).collect();
    assert_eq!(ids, vec!["sodium"]);
}

/// JVM 错误日志的进程全貌一段记着已捕获的内部异常与加载过的 dll，它们不是这次崩溃的现场：被 Mod 接住的
/// UnsatisfiedLinkError 不是线索。这段之前的错误头与调用栈照常扫，行号仍按整份文件计。
#[test]
fn hs_err_process_section_is_not_scanned() {
    const FULL: &str = "#\n\
            # A fatal error has been detected by the Java Runtime Environment:\n\
            #\n\
            #  EXCEPTION_ACCESS_VIOLATION (0xc0000005) at pc=0x00007ffe, pid=4242, tid=11\n\
            \n\
            ---------------  T H R E A D  ---------------\n\
            \n\
            Native frames: (J=compiled Java code, j=interpreted, Vv=VM code, C=native code)\n\
            C  [ig9icd64.dll+0x57a41c]\n\
            \n\
            ---------------  P R O C E S S  ---------------\n\
            \n\
            Internal exceptions (1 events):\n\
            Event: 1.2 Thread 0x1 Exception <a 'java/lang/UnsatisfiedLinkError'{0x1}: no jinput-dx8_64 in java.library.path> (0x1)\n\
            \n\
            Dynamic libraries:\n\
            0x00007ffe - 0x00007fff \tC:\\Windows\\System32\\ig9icd64.dll\n\
            \n\
            VM Arguments:\n\
            jvm_args: -XX:+HeapDumpOnOutOfMemoryError\n";
    let inputs = [ScanInput::numbered(
        CrashSource::HsErr,
        Some(r"D:\mc\hs_err_pid4242.log".into()),
        FULL,
    )];
    let report = CrashReport::from_sources(&inputs, Some(-1_073_741_819));
    let categories: Vec<CrashCategory> = report.diagnoses.iter().map(|c| c.category).collect();
    assert_eq!(categories, vec![CrashCategory::IntelGraphicsDriver]);
    assert_eq!(report.diagnoses[0].line, 9);

    // 别的来源里出现同样的字样不受影响：这道截断只属于 JVM 错误日志。
    let inputs = [ScanInput::numbered(CrashSource::CrashReport, None, FULL)];
    let report = CrashReport::from_sources(&inputs, None);
    assert!(
        report
            .diagnoses
            .iter()
            .any(|c| c.category == CrashCategory::NativeLibraryMissing),
        "{:?}",
        report.diagnoses
    );
}

#[test]
fn earlier_source_wins_a_category_and_later_sources_add_new_ones() {
    let session = [
        "[main/INFO]: Loading 42 mods",
        "[Render thread/ERROR]: java.lang.OutOfMemoryError: Java heap space",
    ];
    let crash_report = "---- Minecraft Crash Report ----\n\
            java.lang.OutOfMemoryError: Java heap space\n\
            Caused by: java.lang.UnsatisfiedLinkError: Failed to locate library: lwjgl.dll\n";
    let inputs = [
        ScanInput {
            source: CrashSource::SessionLog,
            path: None,
            lines: numbered(&session, 40),
        },
        ScanInput::numbered(
            CrashSource::CrashReport,
            Some("crash.txt".into()),
            crash_report,
        ),
    ];
    let report = CrashReport::from_sources(&inputs, Some(1));
    let found: Vec<(CrashCategory, CrashSource, u64)> = report
        .diagnoses
        .iter()
        .map(|c| (c.category, c.source, c.line))
        .collect();
    assert_eq!(
        found,
        vec![
            (CrashCategory::OutOfMemory, CrashSource::SessionLog, 41),
            (
                CrashCategory::NativeLibraryMissing,
                CrashSource::CrashReport,
                3
            ),
        ]
    );
    // 退出码 1 只给说明。
    assert_eq!(
        report.exit_code_note.map(|n| n.kind),
        Some(petalfall_launch::ExitCodeKind::GenericFailure)
    );
    // 没有路径的来源不进参与扫描的文件。
    assert_eq!(report.scanned_files.len(), 1);
    assert_eq!(report.scanned_files[0].kind, CrashSource::CrashReport);
}

#[test]
fn exit_code_fallback_is_a_clue_but_not_a_crash_sign_for_suspects() {
    for (code, hex, kind) in [
        (
            -1_073_741_819,
            "0xC0000005",
            petalfall_launch::ExitCodeKind::AccessViolation,
        ),
        (
            -1_073_740_791,
            "0xC0000409",
            petalfall_launch::ExitCodeKind::StackBufferOverrun,
        ),
    ] {
        let report = CrashReport::from_sources(
            &[ScanInput {
                source: CrashSource::SessionLog,
                path: None,
                lines: numbered(HEALTHY, 1),
            }],
            Some(code),
        );
        assert_eq!(report.diagnoses.len(), 1);
        let clue = &report.diagnoses[0];
        assert_eq!(clue.category, CrashCategory::NativeCrash);
        assert_eq!(clue.source, CrashSource::ExitCode);
        assert_eq!(clue.detail.as_deref(), Some(hex));
        assert_eq!((clue.line, clue.matched.as_str()), (0, ""));
        assert!(clue.context.is_empty());
        // 兜底线索与报告的退出码说明指的是同一个码。
        let note = report.exit_code_note.as_ref().expect("认得的退出码带说明");
        assert_eq!((note.code, note.hex.as_str(), note.kind), (code, hex, kind));
        // 正常加载日志里列出的 sodium 不因兜底线索变成嫌疑。
        assert!(report.suspects.is_empty());
    }
    let quiet = session_only(HEALTHY, 1);
    assert!(quiet.diagnoses.is_empty());
    assert_eq!(quiet.exit_code_note, None);
}

#[tokio::test]
async fn suspected_mods_from_crash_report_join_to_mod_files() {
    let tmp = tempfile::tempdir().unwrap();
    put_fabric_mod(&tmp.path().join("mods"), "zz-flow-engine-0.5.jar", "create");
    let crash_report = "---- Minecraft Crash Report ----\n\
            Description: Ticking block entity\n\
            \n\
            java.lang.NullPointerException: boom\n\
            Suspected Mod: \n\
            \tCreate (create), Version: 0.5.1.f\n\
            \t\tIssue tracker URL: https://github.com/Creators-of-Create/Create/issues\n\
            \t\tat TRANSFORMER/create@0.5.1.f/com.simibubi.create.Foo.tick(Foo.java:10)\n\
            Stacktrace:\n";
    let session =
        ["[Render thread/ERROR]: Mixin apply failed sodium.mixins.json:X from mod sodium"];
    let inputs = [
        ScanInput {
            source: CrashSource::SessionLog,
            path: None,
            lines: numbered(&session, 1),
        },
        ScanInput::numbered(CrashSource::CrashReport, Some("c.txt".into()), crash_report),
    ];
    let mut report = CrashReport::from_sources(&inputs, Some(-1));
    report.join_suspects(tmp.path()).await.unwrap();
    // 崩溃报告点名的排在前，日志措辞里捞出的接在后。
    assert_eq!(
        report.suspects,
        vec![
            CrashSuspect {
                mod_id: "create".into(),
                file_name: Some("zz-flow-engine-0.5.jar".into()),
            },
            CrashSuspect {
                mod_id: "sodium".into(),
                file_name: None,
            },
        ]
    );
}

#[tokio::test]
async fn format_1_report_reads_with_defaults() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let version_dir = put_version(tmp.path(), "1.20.1");
    let path = crash_report_path(&version_dir);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
            &path,
            r#"{"format":1,"report":{"at":2000,"exit_code":-1073740791,"session_started_at":null,"log_path":null,
                "diagnoses":[{"category":"out_of_memory","summary":"内存不足","advice":"调高内存","detail":null,
                  "matched":"java.lang.OutOfMemoryError: Java heap space","line":12,"context":["a","b"]}],
                "suspects":[{"mod_id":"sodium","file_name":null}],"java":null,"max_memory_mb":2048,"warnings":["game_path"]}}"#,
        )
        .unwrap();
    let report = petalfall.last_crash("1.20.1").await.unwrap().unwrap();
    assert_eq!(report.warnings, vec![LaunchWarning::GamePath]);
    assert_eq!(report.diagnoses.len(), 1);
    assert_eq!(report.diagnoses[0].source, CrashSource::SessionLog);
    assert_eq!(report.diagnoses[0].line, 12);
    assert!(report.scanned_files.is_empty());
    let note = report.exit_code_note.expect("退出码说明按退出码现算");
    assert_eq!(note.hex, "0xC0000409");
    assert_eq!(
        note.kind,
        petalfall_launch::ExitCodeKind::StackBufferOverrun
    );
    assert_eq!(last_crash_at(&version_dir).await.unwrap(), Some(2000));
}

#[tokio::test]
async fn saved_report_keeps_crash_files_and_refinds_the_session_log() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let version_dir = put_version(tmp.path(), "1.20.1");
    let logs = logs_dir(&version_dir);
    let log = SessionLog::create(&logs, "1.20.1", 1_000).await.unwrap();
    log.finish(2_000, SessionOutcome::Crashed).await.unwrap();

    let session_path = logs.join(LATEST_LOG).display().to_string();
    let inputs = [
        ScanInput {
            source: CrashSource::SessionLog,
            path: Some(session_path.clone()),
            lines: numbered(FABRIC_MISSING_DEPENDENCY, 1),
        },
        ScanInput::numbered(
            CrashSource::CrashReport,
            Some(r"E:\mc\crash-reports\crash-2026-10-29_19.04.12-client.txt".into()),
            "---- Minecraft Crash Report ----",
        ),
        ScanInput::numbered(
            CrashSource::HsErr,
            Some(r"E:\mc\hs_err_pid4242.log".into()),
            HS_ERR,
        ),
    ];
    let mut report = CrashReport::from_sources(&inputs, Some(-1_073_741_819));
    report.at = Some(2_000);
    report.session_started_at = Some(1_000);
    save_crash_report(&version_dir, &report).await.unwrap();

    // 落盘的是格式 2，会话日志一项与退出码说明不存。
    let stored: serde_json::Value =
        serde_json::from_slice(&std::fs::read(crash_report_path(&version_dir)).unwrap()).unwrap();
    assert_eq!(stored["format"], 2);
    assert_eq!(stored["report"]["exit_code_note"], serde_json::Value::Null);
    assert_eq!(
        stored["report"]["scanned_files"],
        serde_json::json!([
            { "kind": "crash_report", "path": r"E:\mc\crash-reports\crash-2026-10-29_19.04.12-client.txt" },
            { "kind": "hs_err", "path": r"E:\mc\hs_err_pid4242.log" }
        ])
    );

    let loaded = petalfall.last_crash("1.20.1").await.unwrap().unwrap();
    let kinds: Vec<CrashSource> = loaded.scanned_files.iter().map(|f| f.kind).collect();
    assert_eq!(
        kinds,
        vec![
            CrashSource::SessionLog,
            CrashSource::CrashReport,
            CrashSource::HsErr
        ]
    );
    assert_eq!(loaded.scanned_files[0].path, session_path);
    assert_eq!(loaded.scanned_files[1..], report.scanned_files[1..]);
    assert_eq!(loaded.exit_code_note, report.exit_code_note);
    assert_eq!(loaded.diagnoses, report.diagnoses);
    let sources: Vec<CrashSource> = loaded.diagnoses.iter().map(|c| c.source).collect();
    assert_eq!(sources, vec![CrashSource::SessionLog, CrashSource::HsErr]);

    // 日志被滚动淘汰后，会话日志一项随之消失，崩溃文件照旧。
    std::fs::remove_dir_all(&logs).unwrap();
    let loaded = petalfall.last_crash("1.20.1").await.unwrap().unwrap();
    let kinds: Vec<CrashSource> = loaded.scanned_files.iter().map(|f| f.kind).collect();
    assert_eq!(kinds, vec![CrashSource::CrashReport, CrashSource::HsErr]);
}

/// 版本隔离的实例在自己的目录里运行，崩溃报告与 hs_err 都写在实例目录下；实例改名后目录整体搬走，
/// 记下的路径必须跟着到新目录，否则「复制路径」给出的是一个已经不存在的文件。
#[tokio::test]
async fn scanned_files_inside_the_instance_follow_a_rename() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let old_dir = put_version(tmp.path(), "整合包 旧");
    let inside_report = old_dir
        .join(CRASH_REPORTS_DIR)
        .join("crash-2026-10-31_12.00.00-client.txt");
    let inside_hs_err = old_dir.join("hs_err_pid4242.log");
    let outside = tmp.path().join("共享 目录").join("hs_err_pid7.log");
    let inputs = [
        ScanInput::numbered(
            CrashSource::CrashReport,
            Some(inside_report.display().to_string()),
            "---- Minecraft Crash Report ----",
        ),
        ScanInput::numbered(
            CrashSource::HsErr,
            Some(inside_hs_err.display().to_string()),
            HS_ERR,
        ),
        ScanInput::numbered(
            CrashSource::HsErr,
            Some(outside.display().to_string()),
            HS_ERR,
        ),
    ];
    let mut report = CrashReport::from_sources(&inputs, Some(-1_073_741_819));
    report.at = Some(2_000);
    save_crash_report(&old_dir, &report).await.unwrap();

    // 改名前读出的仍是完整路径。
    let before = petalfall.last_crash("整合包 旧").await.unwrap().unwrap();
    assert_eq!(before.scanned_files, report.scanned_files);

    petalfall
        .rename_instance_files("整合包 旧", "整合包 新")
        .await
        .unwrap();
    let new_dir = tmp
        .path()
        .join(".minecraft")
        .join("versions")
        .join("整合包 新");
    let loaded = petalfall.last_crash("整合包 新").await.unwrap().unwrap();
    assert_eq!(
        loaded.scanned_files,
        vec![
            ScannedFile {
                kind: CrashSource::CrashReport,
                path: new_dir
                    .join(CRASH_REPORTS_DIR)
                    .join("crash-2026-10-31_12.00.00-client.txt")
                    .display()
                    .to_string(),
            },
            ScannedFile {
                kind: CrashSource::HsErr,
                path: new_dir.join("hs_err_pid4242.log").display().to_string(),
            },
            // 实例目录之外的文件不随改名移动，原样保留。
            ScannedFile {
                kind: CrashSource::HsErr,
                path: outside.display().to_string(),
            },
        ]
    );
}

#[tokio::test]
async fn last_launch_log_returns_tail_with_outcome() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let version_dir = put_version(tmp.path(), "1.21");
    assert_eq!(petalfall.last_launch_log("1.21").await.unwrap(), None);

    let mut log = SessionLog::create(&logs_dir(&version_dir), "1.21", 5_000)
        .await
        .unwrap();
    for i in 0..(LAUNCH_LOG_MAX_LINES + 3) {
        log.write(
            5_000 + i as u64,
            LogSource::Game,
            None,
            &format!("line {i}"),
        )
        .await
        .unwrap();
    }
    log.finish(99_000, SessionOutcome::Exited).await.unwrap();

    let got = petalfall.last_launch_log("1.21").await.unwrap().unwrap();
    assert_eq!(got.started_at, 5_000);
    assert_eq!(got.lines.len(), LAUNCH_LOG_MAX_LINES);
    assert_eq!(got.omitted, 3);
    assert_eq!(got.lines[0].text, "line 3");
    assert_eq!(
        got.ended,
        Some(SessionEnded {
            at: 99_000,
            outcome: SessionOutcome::Exited,
        })
    );
}

/// 以前的某一局按开始时刻读回，读的是轮换后的那份归档；淘汰了的那一局读不到，也找不到文件。
#[tokio::test]
async fn an_earlier_session_is_read_back_by_its_start_until_rotated_out() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let version_dir = put_version(tmp.path(), "1.21");
    let logs = logs_dir(&version_dir);
    assert_eq!(petalfall.launch_sessions("1.21").await.unwrap(), Vec::new());
    assert_eq!(petalfall.launch_log_path("1.21", None).await.unwrap(), None);
    for (started_at, outcome) in [
        (1_000, SessionOutcome::Crashed),
        (2_000, SessionOutcome::Exited),
    ] {
        let mut log = SessionLog::create(&logs, "1.21", started_at).await.unwrap();
        log.write(
            started_at + 1,
            LogSource::Game,
            None,
            &format!("from {started_at}"),
        )
        .await
        .unwrap();
        log.finish(started_at + 500, outcome).await.unwrap();
    }

    let sessions = petalfall.launch_sessions("1.21").await.unwrap();
    let starts: Vec<u64> = sessions.iter().map(|s| s.started_at).collect();
    assert_eq!(starts, [2_000, 1_000]);
    let earlier = petalfall.launch_log("1.21", 1_000).await.unwrap().unwrap();
    assert_eq!(earlier.started_at, 1_000);
    assert_eq!(earlier.lines[0].text, "from 1000");
    assert_eq!(
        earlier.ended,
        Some(SessionEnded {
            at: 1_500,
            outcome: SessionOutcome::Crashed,
        })
    );
    assert_eq!(
        petalfall
            .launch_log_path("1.21", Some(1_000))
            .await
            .unwrap(),
        Some(logs.join("1000.log"))
    );
    assert_eq!(
        petalfall.launch_log_path("1.21", None).await.unwrap(),
        Some(logs.join(LATEST_LOG))
    );

    for started_at in 3_000..3_004 {
        SessionLog::create(&logs, "1.21", started_at)
            .await
            .unwrap()
            .finish(started_at + 1, SessionOutcome::Exited)
            .await
            .unwrap();
    }
    assert_eq!(petalfall.launch_log("1.21", 1_000).await.unwrap(), None);
    assert_eq!(
        petalfall
            .launch_log_path("1.21", Some(1_000))
            .await
            .unwrap(),
        None
    );
    assert_eq!(petalfall.launch_sessions("1.21").await.unwrap().len(), 5);
}
