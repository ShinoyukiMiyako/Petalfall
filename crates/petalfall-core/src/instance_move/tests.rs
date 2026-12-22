use super::*;
use crate::config::PetalfallConfig;
use crate::instances::tests::{vanilla_json, write_version};
use petalfall_instance::BackupKind;
use serde_json::json;
use std::time::SystemTime;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

const ID: &str = "Pack";
const BASE: &str = "1.21.1";
const HOUR: u64 = 3_600_000;

/// 每种原因的说法与交给界面的形状。
#[test]
fn follow_up_reasons_read_as_sentences_and_carry_parameters() {
    use MoveFollowUpReason::*;
    let original = || PathBuf::from(r"C:\mc\backups");
    let cause = || FailureReason::Io {
        path: PathBuf::from(r"D:\mc"),
        error: "拒绝访问。 (os error 5)".to_owned(),
    };
    let cause_text = r"文件 IO 失败: D:\mc：拒绝访问。 (os error 5)";
    let cause_json = json!({
        "kind": "io",
        "path": r"D:\mc",
        "error": "拒绝访问。 (os error 5)",
    });
    let cases = [
            (
                Failed { cause: cause() },
                cause_text.to_owned(),
                json!({ "kind": "failed", "cause": cause_json }),
            ),
            (
                SourceReused { path: original() },
                r"原游戏目录中已存在同名的新实例（C:\mc\backups）。该名称下的游玩记录无法区分归属，已保留在原游戏目录"
                    .to_owned(),
                json!({ "kind": "source_reused", "path": r"C:\mc\backups" }),
            ),
            (
                BackupsNotMerged {
                    original: original(),
                    cause: None,
                },
                r"原备份未全部合并到目标，仍保留在 C:\mc\backups".to_owned(),
                json!({
                    "kind": "backups_not_merged",
                    "original": r"C:\mc\backups",
                    "cause": null,
                }),
            ),
            (
                BackupsNotMerged {
                    original: original(),
                    cause: Some(cause()),
                },
                format!(r"原备份未全部合并到目标，仍保留在 C:\mc\backups：{cause_text}"),
                json!({
                    "kind": "backups_not_merged",
                    "original": r"C:\mc\backups",
                    "cause": cause_json,
                }),
            ),
            (
                StagedBackupsNotMerged {
                    staged: PathBuf::from(r"D:\mc\staged"),
                    original: original(),
                    cause: Some(cause()),
                },
                format!(
                    r"暂存中仍有未合并到目标的备份（D:\mc\staged），原备份保留在 C:\mc\backups：{cause_text}"
                ),
                json!({
                    "kind": "staged_backups_not_merged",
                    "staged": r"D:\mc\staged",
                    "original": r"C:\mc\backups",
                    "cause": cause_json,
                }),
            ),
            (
                BackupsNotCopied {
                    original: original(),
                },
                r"原备份未复制副本，保留在 C:\mc\backups".to_owned(),
                json!({ "kind": "backups_not_copied", "original": r"C:\mc\backups" }),
            ),
            (
                BackupsMissing {
                    target: PathBuf::from(r"D:\mc\backups"),
                    original: original(),
                },
                r"目标中没有此备份（D:\mc\backups），原备份保留在 C:\mc\backups".to_owned(),
                json!({
                    "kind": "backups_missing",
                    "target": r"D:\mc\backups",
                    "original": r"C:\mc\backups",
                }),
            ),
            (
                BackupsUnreachable {
                    cause: cause(),
                    original: original(),
                },
                format!(r"无法访问目标中的备份（{cause_text}），原备份保留在 C:\mc\backups"),
                json!({
                    "kind": "backups_unreachable",
                    "cause": cause_json,
                    "original": r"C:\mc\backups",
                }),
            ),
            (
                BackupsUnflushed { cause: cause() },
                format!("目标中的备份未能写入磁盘，原备份将保留到下次启动时删除：{cause_text}"),
                json!({ "kind": "backups_unflushed", "cause": cause_json }),
            ),
            (
                InstanceUnflushed { cause: cause() },
                format!("目标中的实例未能写入磁盘，原件将保留到下次启动时删除：{cause_text}"),
                json!({ "kind": "instance_unflushed", "cause": cause_json }),
            ),
            (
                InstanceMissing,
                "目标中没有此实例，已保留原件".to_owned(),
                json!({ "kind": "instance_missing" }),
            ),
            (
                InstanceUnreachable { cause: cause() },
                format!("无法访问目标中的实例（{cause_text}），已保留原件"),
                json!({ "kind": "instance_unreachable", "cause": cause_json }),
            ),
            (
                StagedMaybeOnly,
                "目标中没有此实例，暂存中的副本可能是唯一的一份，未删除".to_owned(),
                json!({ "kind": "staged_maybe_only" }),
            ),
            (
                StagedUndecided { cause: cause() },
                format!("无法访问目标中的实例（{cause_text}），未删除暂存中的副本"),
                json!({ "kind": "staged_undecided", "cause": cause_json }),
            ),
            (
                NotFromMove,
                "不是本次移动放入的内容，未删除".to_owned(),
                json!({ "kind": "not_from_move" }),
            ),
        ];
    for (reason, text, wire) in cases {
        assert_eq!(reason.to_string(), text);
        assert_eq!(serde_json::to_value(&reason).unwrap(), wire, "{text}");
    }
}

/// 数据目录与两个游戏目录，都在一个临时目录里。
struct Dirs {
    tmp: tempfile::TempDir,
    data: PathBuf,
    source: PathBuf,
    target: PathBuf,
}

impl Dirs {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let source = tmp.path().join("源").join(".minecraft");
        let target = tmp.path().join("目标").join(".minecraft");
        std::fs::create_dir_all(&source).unwrap();
        Self {
            tmp,
            data,
            source,
            target,
        }
    }

    fn facade(&self, game_dir: &Path) -> Petalfall {
        Petalfall::for_test(
            PetalfallConfig::default(),
            self.data.clone(),
            game_dir.to_path_buf(),
        )
    }

    fn petalfall(&self) -> Petalfall {
        self.facade(&self.source)
    }

    fn request(&self) -> MoveRequest {
        MoveRequest {
            id: ID.to_owned(),
            source_game_dir: self.source.clone(),
            target_game_dir: self.target.clone(),
        }
    }

    fn instance_in(&self, game_dir: &Path) -> PathBuf {
        game_dir.join("versions").join(ID)
    }

    fn backups_in(&self, game_dir: &Path) -> PathBuf {
        instance_backups_dir_in(game_dir, ID)
    }

    fn journal(&self, same_volume: bool) -> MoveJournal {
        MoveJournal::new(
            move_journal::new_token().unwrap(),
            ID,
            &self.source,
            &self.target,
            same_volume,
            move_journal::now_millis().unwrap(),
        )
    }
}

fn put(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// 游戏目录下以 `/` 分隔的相对路径。
fn at(game_dir: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(game_dir.to_path_buf(), |path, part| path.join(part))
}

fn object_hash() -> String {
    "a".repeat(40)
}

/// 基底版本声明、源里备着的共用文件（相对游戏目录）与内容。
fn dependency_files() -> Vec<(String, Vec<u8>)> {
    let index = json!({"objects": {
        "minecraft/lang/zh_cn.json": {"hash": object_hash(), "size": 3}
    }})
    .to_string();
    vec![
        (
            "libraries/com/google/code/gson/gson/2.11.0/gson-2.11.0.jar".to_owned(),
            b"gson-bytes".to_vec(),
        ),
        (
            "libraries/net/fabricmc/fabric-loader/0.16.10/fabric-loader-0.16.10.jar".to_owned(),
            b"loader-bytes".to_vec(),
        ),
        ("assets/indexes/17.json".to_owned(), index.into_bytes()),
        (
            format!("assets/objects/aa/{}", object_hash()),
            b"aaa".to_vec(),
        ),
        (
            "assets/log_configs/client-1.12.xml".to_owned(),
            b"<xml/>".to_vec(),
        ),
    ]
}

fn base_json() -> String {
    json!({
            "id": BASE, "type": "release", "mainClass": "net.minecraft.client.main.Main",
            "javaVersion": {"component": "java-runtime-delta", "majorVersion": 21},
            "assetIndex": {"id": "17", "sha1": "0", "size": 1, "url": "https://example.invalid/17.json"},
            "logging": {"client": {
                "argument": "-Dlog4j.configurationFile=${path}", "type": "log4j2-xml",
                "file": {"id": "client-1.12.xml", "sha1": "0", "size": 1, "url": "https://example.invalid/l.xml"}
            }},
            "libraries": [{
                "name": "com.google.code.gson:gson:2.11.0",
                "downloads": {"artifact": {
                    "path": "com/google/code/gson/gson/2.11.0/gson-2.11.0.jar",
                    "sha1": "0", "size": 1, "url": "https://example.invalid/g.jar"
                }}
            }]
        })
        .to_string()
}

fn instance_json() -> String {
    json!({
            "id": ID, "inheritsFrom": BASE, "type": "release",
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "libraries": [{"name": "net.fabricmc:fabric-loader:0.16.10", "url": "https://maven.fabricmc.net/"}]
        })
        .to_string()
}

/// 源里造一个 Fabric 实例（隔离）：继承原版基底，带 Mod、存档、设置、一个跨好几块的大文件与一个空目录；
/// 源里备着它要的库、资源与日志配置；给它的存档打一份备份，记一小时游玩。
async fn build_instance(dirs: &Dirs) {
    write_version(&dirs.source, BASE, &base_json());
    put(
        &at(&dirs.source, &format!("versions/{BASE}/{BASE}.jar")),
        b"client-jar",
    );
    let dir = write_version(&dirs.source, ID, &instance_json());
    put(&dir.join("mods").join("sodium.jar"), b"mod-bytes");
    put(&dir.join("options.txt"), b"lang:zh_cn\n");
    put(&dir.join("saves").join("w").join("level.dat"), b"level");
    put(
        &dir.join("saves").join("w").join("region").join("r.0.0.mca"),
        b"region-bytes",
    );
    put(&dir.join(".petalfall").join("notes.txt"), "卷宗".as_bytes());
    let big: Vec<u8> = (0..3 * 1024 * 1024 + 17u32)
        .map(|i| (i % 251) as u8)
        .collect();
    put(&dir.join("big.bin"), &big);
    std::fs::create_dir_all(dir.join("screenshots")).unwrap();
    for (rel, bytes) in dependency_files() {
        put(&at(&dirs.source, &rel), &bytes);
    }
    dirs.petalfall()
        .backup_world(ID, "w", BackupKind::Manual, None)
        .await
        .unwrap();
    let now = move_journal::now_millis().unwrap();
    crate::playtime::record_play(&dirs.data, &dirs.source, ID, now - 2 * HOUR, now - HOUR)
        .await
        .unwrap();
}

/// 目录树的内容：目录记成 `x/`，文件记成字节。
fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn visit(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let key = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if path.is_dir() {
                out.insert(format!("{key}/"), Vec::new());
                visit(root, &path, out);
            } else {
                out.insert(key, std::fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    visit(dir, dir, &mut out);
    out
}

fn entries(dir: &Path) -> Vec<String> {
    match std::fs::read_dir(dir) {
        Ok(read) => read
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(err) => panic!("{err}"),
    }
}

fn journals(dirs: &Dirs) -> Vec<String> {
    entries(&dirs.data.join("moves"))
}

/// 游戏目录里放移动中间产物的目录；收拾完应当连它也不在。
fn assert_no_moving_dir(game_dir: &Path) {
    let dir = game_dir.join(".petalfall").join("moving");
    assert!(!dir.exists(), "{} 还在：{:?}", dir.display(), entries(&dir));
}

/// 游戏目录的依赖版本记录；没有记录文件为 `None`。
fn base_record(game_dir: &Path) -> Option<serde_json::Value> {
    let path = at(game_dir, ".petalfall/base-versions.json");
    path.exists()
        .then(|| serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap())
}

async fn minutes(dirs: &Dirs, game_dir: &Path) -> Option<u64> {
    dirs.facade(game_dir)
        .play_summaries()
        .await
        .unwrap()
        .get(ID)
        .map(|summary| summary.playtime_min)
}

fn drain(rx: &mut UnboundedReceiver<CoreEvent>) -> Vec<CoreEvent> {
    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    events
}

/// 同卷移动的表里没有复制一步：正式构建里报它不崩，以内部错误交回、不发步骤事件；表里有的步骤照常报。
#[test]
fn a_step_outside_the_plan_fails_the_move_instead_of_panicking_in_release() {
    let (tx, mut rx) = unbounded_channel();
    let mut steps = Steps::new(Some(&tx), true);
    steps.strict = false;
    match steps.enter(InstallPhase::MoveCopy) {
        Err(CoreError::PhaseOrder(message)) => {
            assert!(message.contains("MoveCopy"), "{message}")
        }
        other => panic!("应以步骤顺序出错交回：{other:?}"),
    }
    assert!(drain(&mut rx).is_empty());
    steps.enter(InstallPhase::MoveCommit).unwrap();
    assert_eq!(
        steps_of(&drain(&mut rx))
            .iter()
            .map(|(phase, _)| *phase)
            .collect::<Vec<_>>(),
        vec![InstallPhase::MoveCommit]
    );
}

#[test]
#[should_panic(expected = "步骤表里没有的一步")]
fn a_step_outside_the_plan_panics_in_tests() {
    let _ = Steps::new(None, true).enter(InstallPhase::MoveVerify);
}

/// 按步骤分好的下载进度：`(步骤, 这一步的全部进度快照)`。
fn steps_of(events: &[CoreEvent]) -> Vec<(InstallPhase, Vec<DownloadProgress>)> {
    let mut steps: Vec<(InstallPhase, Vec<DownloadProgress>)> = Vec::new();
    for event in events {
        match event {
            CoreEvent::Phase { plan, index } => steps.push((plan[*index], Vec::new())),
            CoreEvent::Download(progress) => steps.last_mut().unwrap().1.push(*progress),
            _ => {}
        }
    }
    steps
}

fn cross_volume() -> MoveEnv {
    MoveEnv {
        volume: VolumeMode::CrossVolume,
        ..MoveEnv::default()
    }
}

/// 故障只打在暂存里的文件上（补依赖时 copy_file 的临时文件不在 moving 下）。
fn in_staging(path: &Path) -> bool {
    path.components().any(|part| part.as_os_str() == "moving")
}

fn with_fault(
    env: MoveEnv,
    fault: impl Fn(&Path) -> std::io::Result<()> + Send + Sync + 'static,
) -> MoveEnv {
    MoveEnv {
        fault: Some(Arc::new(fault)),
        ..env
    }
}

/// 移动没成之后：原件逐字节不变，目标里没有它，暂存与日志都删了，游玩记录与备份没动。
async fn assert_untouched(
    dirs: &Dirs,
    instance: &BTreeMap<String, Vec<u8>>,
    backups: &BTreeMap<String, Vec<u8>>,
) {
    assert_eq!(&snapshot(&dirs.instance_in(&dirs.source)), instance);
    assert!(!dirs.instance_in(&dirs.target).exists());
    assert_no_moving_dir(&dirs.target);
    assert_no_moving_dir(&dirs.source);
    assert!(journals(dirs).is_empty(), "{:?}", journals(dirs));
    assert_eq!(&snapshot(&dirs.backups_in(&dirs.source)), backups);
    assert!(!dirs.backups_in(&dirs.target).exists());
    assert_eq!(minutes(dirs, &dirs.source).await, Some(60));
    assert_eq!(minutes(dirs, &dirs.target).await, None);
}

/// 实例、依赖、备份与记录都到了目标，原处与中间目录都清干净了；日志等调用方确认，确认后删掉。
async fn assert_moved(
    dirs: &Dirs,
    moved: &MoveOutcome,
    instance: &BTreeMap<String, Vec<u8>>,
    backups: &BTreeMap<String, Vec<u8>>,
) {
    assert!(!dirs.instance_in(&dirs.source).exists());
    assert_eq!(&snapshot(&dirs.instance_in(&dirs.target)), instance);
    for (rel, bytes) in dependency_files() {
        assert_eq!(
            std::fs::read(at(&dirs.target, &rel)).unwrap(),
            bytes,
            "{rel}"
        );
        assert!(
            at(&dirs.source, &rel).exists(),
            "共用文件是复制过去的：{rel}"
        );
    }
    for file in [format!("{BASE}.json"), format!("{BASE}.jar")] {
        let rel = format!("versions/{BASE}/{file}");
        assert_eq!(
            std::fs::read(at(&dirs.target, &rel)).unwrap(),
            std::fs::read(at(&dirs.source, &rel)).unwrap()
        );
    }
    assert_eq!(base_record(&dirs.target), Some(json!({"versions": [BASE]})));
    assert_eq!(&snapshot(&dirs.backups_in(&dirs.target)), backups);
    assert!(!dirs.backups_in(&dirs.source).exists());
    assert_eq!(minutes(dirs, &dirs.target).await, Some(60));
    assert_eq!(minutes(dirs, &dirs.source).await, None);
    assert_no_moving_dir(&dirs.target);
    assert_no_moving_dir(&dirs.source);
    assert_eq!(journals(dirs), [journal_file(&moved.token)]);
    dirs.petalfall()
        .confirm_instance_move(&moved.token)
        .await
        .unwrap();
    assert!(journals(dirs).is_empty(), "{:?}", journals(dirs));
}

fn journal_file(token: &str) -> String {
    format!("{token}.json")
}

/// 全部跟过去、能去掉原游戏目录引用的结果。
fn outcome(dirs: &Dirs, token: &str) -> MoveOutcome {
    MoveOutcome {
        id: ID.to_owned(),
        source_game_dir: dirs.source.clone(),
        target_game_dir: dirs.target.clone(),
        follow_ups: Vec::new(),
        token: token.to_owned(),
        forget_source_refs: true,
    }
}

#[tokio::test]
async fn preview_counts_what_moves_and_what_the_target_lacks() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let preview = dirs
        .petalfall()
        .preview_instance_move(ID, &dirs.target)
        .await
        .unwrap();
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let instance_files: Vec<&Vec<u8>> = instance
        .iter()
        .filter(|(key, _)| !key.ends_with('/'))
        .map(|(_, bytes)| bytes)
        .collect();
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let backup_bytes: u64 = backups.values().map(|bytes| bytes.len() as u64).sum();
    let shared_bytes: u64 = dependency_files()
        .iter()
        .map(|(_, bytes)| bytes.len() as u64)
        .sum();
    let base_bytes = (base_json().len() + b"client-jar".len()) as u64;
    assert_eq!(preview.id, ID);
    assert_eq!(preview.source_game_dir, dirs.source);
    assert_eq!(preview.target_game_dir, dirs.target);
    assert!(preview.same_volume);
    assert_eq!(preview.instance_files, instance_files.len() as u64);
    assert_eq!(
        preview.instance_bytes,
        instance_files
            .iter()
            .map(|bytes| bytes.len() as u64)
            .sum::<u64>()
    );
    assert_eq!(preview.backup_bytes, backup_bytes);
    assert_eq!(preview.backup_count, 1);
    assert_eq!(preview.dependency_files, 5);
    assert_eq!(preview.dependency_bytes, shared_bytes);
    assert_eq!(preview.bases_to_copy, vec![BASE.to_owned()]);
    assert!(preview.reused_bases.is_empty());
    assert_eq!(preview.missing_in_source, 0);
    // 同卷只算要补的依赖（含基底版本）。
    assert_eq!(preview.required_bytes, shared_bytes + base_bytes);
    assert!(preview.available_bytes > 0);
    assert!(preview.isolated);
    assert!(preview.blockers.is_empty(), "{:?}", preview.blockers);

    // 跨卷还要把实例与备份复制过去。
    let cross = dirs
        .petalfall()
        .inspect_move(ID, &dirs.target, &cross_volume())
        .await
        .unwrap()
        .preview;
    assert!(!cross.same_volume);
    assert_eq!(
        cross.required_bytes,
        shared_bytes + base_bytes + preview.instance_bytes + backup_bytes
    );
    assert!(!dirs.target.exists(), "预检不写盘");
}

#[tokio::test]
async fn same_volume_move_renames_the_instance_and_carries_dependencies_backups_and_records() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let (tx, mut rx) = unbounded_channel();

    let moved = dirs
        .petalfall()
        .move_instance_files(&dirs.request(), Some(tx))
        .await
        .unwrap();

    assert!(!moved.token.is_empty());
    assert_eq!(moved, outcome(&dirs, &moved.token));
    assert_moved(&dirs, &moved, &instance, &backups).await;
    let steps = steps_of(&drain(&mut rx));
    let phases: Vec<InstallPhase> = steps.iter().map(|(phase, _)| *phase).collect();
    assert_eq!(
        phases,
        [InstallPhase::MoveDependencies, InstallPhase::MoveCommit]
    );
    let deps = &steps[0].1;
    let (first, last) = (deps.first().unwrap(), deps.last().unwrap());
    assert_eq!((first.finished, first.bytes), (0, 0));
    assert_eq!(
        (last.total, last.finished),
        (7, 7),
        "5 个共用文件加基底的 JSON 与 jar"
    );
    assert_eq!(Some(last.bytes), last.total_bytes);
}

#[tokio::test]
async fn cross_volume_move_copies_verifies_and_removes_the_original() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let old_time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    let options = dirs.instance_in(&dirs.source).join("options.txt");
    std::fs::File::options()
        .write(true)
        .open(&options)
        .unwrap()
        .set_modified(old_time)
        .unwrap();
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let (tx, mut rx) = unbounded_channel();

    let moved = dirs
        .petalfall()
        .move_instance_files_with(&dirs.request(), Some(tx), &cross_volume())
        .await
        .unwrap();

    assert!(!moved.token.is_empty());
    assert_eq!(moved, outcome(&dirs, &moved.token));
    assert_moved(&dirs, &moved, &instance, &backups).await;
    let moved_options = dirs.instance_in(&dirs.target).join("options.txt");
    assert_eq!(
        std::fs::metadata(moved_options)
            .unwrap()
            .modified()
            .unwrap(),
        old_time
    );
    let steps = steps_of(&drain(&mut rx));
    let phases: Vec<InstallPhase> = steps.iter().map(|(phase, _)| *phase).collect();
    assert_eq!(
        phases,
        [
            InstallPhase::MoveDependencies,
            InstallPhase::MoveCopy,
            InstallPhase::MoveVerify,
            InstallPhase::MoveCommit
        ]
    );
    let instance_files = instance.keys().filter(|key| !key.ends_with('/')).count();
    let backup_files = backups.keys().filter(|key| !key.ends_with('/')).count();
    for (phase, progress) in &steps[1..3] {
        let (first, last) = (progress.first().unwrap(), progress.last().unwrap());
        assert_eq!((first.finished, first.bytes), (0, 0), "{phase:?} 从零计数");
        assert_eq!(
            last.total,
            (instance_files + backup_files) as u64,
            "{phase:?}"
        );
        assert_eq!(last.finished, last.total, "{phase:?}");
        assert_eq!(Some(last.bytes), last.total_bytes, "{phase:?}");
    }
}

/// 共用文件写到临时名时出的故障：基底版本排在共用文件之后，一个都没落下。
fn is_shared_temp(path: &Path) -> bool {
    path.to_string_lossy().contains("gson-2.11.0.jar.")
}

/// 补依赖失败：目标的依赖版本记录里先记下的基底版本收回（目录没落下），目标里原有的记录不动。
#[tokio::test]
async fn a_failed_dependency_step_takes_back_the_recorded_bases() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    record_base_versions_in(&dirs.target, &["别人的".to_owned()])
        .await
        .unwrap();
    let env = with_fault(MoveEnv::default(), |path| {
        if is_shared_temp(path) {
            return Err(std::io::Error::other("注入的写失败"));
        }
        Ok(())
    });

    let err = dirs
        .petalfall()
        .move_instance_files_with(&dirs.request(), None, &env)
        .await
        .unwrap_err();

    assert!(
        matches!(&err, CoreError::Base(petalfall_base::Error::Io { path, .. }) if is_shared_temp(path)),
        "{err:?}"
    );
    assert!(!at(&dirs.target, &format!("versions/{BASE}")).exists());
    assert_eq!(
        base_record(&dirs.target),
        Some(json!({"versions": ["别人的"]}))
    );
    assert_untouched(&dirs, &instance, &backups).await;
}

#[tokio::test]
async fn cancelling_the_dependency_step_takes_back_the_recorded_bases() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let token = CancellationToken::new();
    let trigger = token.clone();
    let env = with_fault(cross_volume(), move |path| {
        if is_shared_temp(path) {
            trigger.cancel();
        }
        Ok(())
    });

    let err = dirs
        .petalfall()
        .with_cancel(token)
        .move_instance_files_with(&dirs.request(), None, &env)
        .await
        .unwrap_err();

    assert!(err.is_cancelled(), "{err:?}");
    assert!(!at(&dirs.target, &format!("versions/{BASE}")).exists());
    assert_eq!(base_record(&dirs.target), Some(json!({"versions": []})));
    assert_untouched(&dirs, &instance, &backups).await;
}

#[tokio::test]
async fn a_failed_write_while_staging_leaves_everything_as_it_was() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let env = with_fault(cross_volume(), |path| {
        if in_staging(path) && path.ends_with("options.txt") {
            return Err(std::io::Error::other("注入的写失败"));
        }
        Ok(())
    });

    let err = dirs
        .petalfall()
        .move_instance_files_with(&dirs.request(), None, &env)
        .await
        .unwrap_err();

    assert!(
        matches!(&err, CoreError::Base(petalfall_base::Error::Io { path, .. }) if path.ends_with("options.txt")),
        "{err:?}"
    );
    assert_untouched(&dirs, &instance, &backups).await;
}

#[tokio::test]
async fn a_corrupted_staged_copy_fails_verification_and_is_discarded() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let env = with_fault(cross_volume(), |path| {
        if in_staging(path) && path.ends_with("big.bin") {
            let mut bytes = std::fs::read(path)?;
            bytes[2 * 1024 * 1024] ^= 0xff;
            std::fs::write(path, bytes)?;
        }
        Ok(())
    });

    let err = dirs
        .petalfall()
        .move_instance_files_with(&dirs.request(), None, &env)
        .await
        .unwrap_err();

    assert!(
        matches!(&err, CoreError::InstanceMoveVerifyFailed { path }
                if path.ends_with("big.bin") && path.starts_with(dirs.target.join(".petalfall"))),
        "{err:?}"
    );
    assert_untouched(&dirs, &instance, &backups).await;
}

/// 复制途中原件里多了一个文件：暂存里没有它，提交后原件一删它就没了，所以校验这一步拦下。
#[tokio::test]
async fn a_file_appearing_in_the_original_during_the_copy_stops_the_commit() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let late = dirs.instance_in(&dirs.source).join("mods").join("late.jar");
    let writer = late.clone();
    let env = with_fault(cross_volume(), move |path| {
        if in_staging(path) && path.ends_with("options.txt") {
            std::fs::write(&writer, b"late")?;
        }
        Ok(())
    });

    let err = dirs
        .petalfall()
        .move_instance_files_with(&dirs.request(), None, &env)
        .await
        .unwrap_err();

    assert!(
        matches!(&err, CoreError::InstanceMoveVerifyFailed { path } if *path == late),
        "{err:?}"
    );
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    assert_eq!(instance["mods/late.jar"], b"late");
    assert_untouched(&dirs, &instance, &backups).await;
}

#[tokio::test]
async fn cancelling_while_staging_leaves_everything_as_it_was() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let token = CancellationToken::new();
    let trigger = token.clone();
    let env = with_fault(cross_volume(), move |path| {
        if in_staging(path) {
            trigger.cancel();
        }
        Ok(())
    });

    let err = dirs
        .petalfall()
        .with_cancel(token)
        .move_instance_files_with(&dirs.request(), None, &env)
        .await
        .unwrap_err();

    assert!(err.is_cancelled(), "{err:?}");
    assert_untouched(&dirs, &instance, &backups).await;
}

/// 独占打开实例目录里的一个文件，目录就改不了名。
#[cfg(windows)]
fn hold_exclusively(path: &Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::File::options()
        .read(true)
        .share_mode(0)
        .open(path)
        .unwrap()
}

#[cfg(windows)]
#[tokio::test]
async fn same_volume_rename_failure_leaves_the_original_in_place() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let held = hold_exclusively(&dirs.instance_in(&dirs.source).join("options.txt"));

    let err = dirs
        .petalfall()
        .move_instance_files(&dirs.request(), None)
        .await
        .unwrap_err();

    drop(held);
    assert!(
        matches!(&err, CoreError::Base(petalfall_base::Error::Io { path, .. })
                if *path == dirs.instance_in(&dirs.target)),
        "{err:?}"
    );
    assert_untouched(&dirs, &instance, &backups).await;
}

/// 预检之后目标里冒出了同名目录（哪怕是空的）：提交改名绝不盖掉它，原件留在原位。
#[tokio::test]
async fn a_same_named_directory_appearing_before_the_commit_is_never_replaced() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let squatter = dirs.instance_in(&dirs.target);
    let creator = squatter.clone();
    let env = with_fault(MoveEnv::default(), move |path| {
        if is_shared_temp(path) {
            std::fs::create_dir_all(&creator)?;
        }
        Ok(())
    });

    let err = dirs
        .petalfall()
        .move_instance_files_with(&dirs.request(), None, &env)
        .await
        .unwrap_err();

    assert!(
        matches!(&err, CoreError::Base(petalfall_base::Error::Io { path, source })
                if *path == squatter && source.kind() == std::io::ErrorKind::AlreadyExists),
        "{err:?}"
    );
    assert_eq!(snapshot(&dirs.instance_in(&dirs.source)), instance);
    // 同卷提交先把原备份收进旧目录：实例改名失败后改回原位。
    assert_eq!(snapshot(&dirs.backups_in(&dirs.source)), backups);
    assert_no_moving_dir(&dirs.source);
    assert!(squatter.is_dir() && snapshot(&squatter).is_empty());
    assert!(journals(&dirs).is_empty());
    assert_eq!(minutes(&dirs, &dirs.source).await, Some(60));
}

#[cfg(windows)]
#[tokio::test]
async fn cross_volume_commit_failure_leaves_the_original_in_place_and_drops_the_staging() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    // 暂存里的 options.txt 写完之后才独占原件里的它：复制与校验照常，提交时原件改不了名。
    let original = dirs.instance_in(&dirs.source).join("options.txt");
    let held: Arc<Mutex<Option<std::fs::File>>> = Arc::default();
    let holder = held.clone();
    let env = with_fault(cross_volume(), move |path| {
        if in_staging(path) && path.ends_with("options.txt") {
            *holder.lock().unwrap() = Some(hold_exclusively(&original));
        }
        Ok(())
    });

    let err = dirs
        .petalfall()
        .move_instance_files_with(&dirs.request(), None, &env)
        .await
        .unwrap_err();

    assert!(held.lock().unwrap().take().is_some());
    // 第一步改名（原件到旧目录）就失败了：报的是旧目录的位置。
    assert!(
        matches!(&err, CoreError::Base(petalfall_base::Error::Io { path, .. })
                if path.starts_with(dirs.source.join(".petalfall").join("moving"))),
        "{err:?}"
    );
    assert_untouched(&dirs, &instance, &backups).await;
}

/// 预检列出全部拦截项，执行报第一个，什么都不写。
async fn assert_blocked(dirs: &Dirs, env: &MoveEnv, target: &Path, expected: &[MoveBlocker]) {
    let petalfall = dirs.petalfall();
    let preview = petalfall
        .inspect_move(ID, target, env)
        .await
        .unwrap()
        .preview;
    assert_eq!(preview.blockers, expected);
    let request = MoveRequest {
        id: ID.to_owned(),
        source_game_dir: petalfall.game_dir().to_path_buf(),
        target_game_dir: target.to_path_buf(),
    };
    let err = petalfall
        .move_instance_files_with(&request, None, env)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, CoreError::InstanceMoveBlocked { id, blocker } if id == ID && *blocker == expected[0]),
        "{err:?}"
    );
    assert!(dirs.instance_in(&dirs.source).is_dir());
    assert!(journals(dirs).is_empty());
}

#[tokio::test]
async fn a_same_named_version_in_the_target_blocks_regardless_of_case() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    std::fs::create_dir_all(dirs.target.join("versions").join("pack")).unwrap();
    assert_blocked(
        &dirs,
        &MoveEnv::default(),
        &dirs.target,
        &[MoveBlocker::NameTaken],
    )
    .await;
    assert!(!dirs.target.join("libraries").exists(), "拦下时不补依赖");
}

#[tokio::test]
async fn an_instance_inheriting_from_it_blocks() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    write_version(
        &dirs.source,
        "Child",
        &json!({"id": "Child", "inheritsFrom": "pack", "type": "release", "mainClass": "m"})
            .to_string(),
    );
    assert_blocked(
        &dirs,
        &MoveEnv::default(),
        &dirs.target,
        &[MoveBlocker::HasDependents(vec!["Child".to_owned()])],
    )
    .await;
}

/// 继承着它的只有启动器自己落下、没人玩过、自己也没人继承的依赖版本目录时不拦：实例库不列那个目录，玩家没法
/// 先把它移走或删掉。那个目录下面还挂着版本时照样拦。
#[tokio::test]
async fn an_unused_launcher_dropped_dependency_version_inheriting_from_it_does_not_block() {
    const DROPPED: &str = "fabric-loader-0.16.10-pack";
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    write_version(
        &dirs.source,
        DROPPED,
        &json!({"id": DROPPED, "inheritsFrom": "pack", "type": "release", "mainClass": "m"})
            .to_string(),
    );
    record_base_versions_in(&dirs.source, &[DROPPED.to_owned()])
        .await
        .unwrap();
    let blockers = || async {
        dirs.petalfall()
            .inspect_move(ID, &dirs.target, &MoveEnv::default())
            .await
            .unwrap()
            .preview
            .blockers
    };
    assert_eq!(blockers().await, []);

    write_version(
        &dirs.source,
        "Child",
        &json!({"id": "Child", "inheritsFrom": DROPPED, "type": "release", "mainClass": "m"})
            .to_string(),
    );
    assert_eq!(
        blockers().await,
        [MoveBlocker::HasDependents(vec![DROPPED.to_owned()])]
    );
}

#[cfg(windows)]
fn junction(link: &Path, target: &Path) {
    std::fs::create_dir_all(target).unwrap();
    let status = std::process::Command::new("cmd")
        .arg("/c")
        .arg("mklink")
        .arg("/J")
        .arg(link)
        .arg(target)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());
}

#[cfg(windows)]
#[tokio::test]
async fn junctions_in_the_instance_or_its_backups_block() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let elsewhere = dirs.tmp.path().join("别处");
    junction(
        &dirs.instance_in(&dirs.source).join("mods").join("linked"),
        &elsewhere,
    );
    junction(&dirs.backups_in(&dirs.source).join("jl"), &elsewhere);
    assert_blocked(
        &dirs,
        &MoveEnv::default(),
        &dirs.target,
        &[MoveBlocker::Links(vec![
            Path::new("mods").join("linked"),
            Path::new(".petalfall")
                .join("backups")
                .join("instances")
                .join(ID)
                .join("jl"),
        ])],
    )
    .await;
}

/// 实例目录与备份目录本身就是联接：拦截项里给的是实例 id 与备份目录的相对路径，不是空串。
#[cfg(windows)]
#[tokio::test]
async fn an_instance_or_backups_directory_that_is_itself_a_junction_is_named() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let real_instance = dirs.tmp.path().join("别处").join(ID);
    let real_backups = dirs.tmp.path().join("别处").join("backups");
    rename(&dirs.instance_in(&dirs.source), &real_instance);
    rename(&dirs.backups_in(&dirs.source), &real_backups);
    junction(&dirs.instance_in(&dirs.source), &real_instance);
    junction(&dirs.backups_in(&dirs.source), &real_backups);
    assert_blocked(
        &dirs,
        &MoveEnv::default(),
        &dirs.target,
        &[MoveBlocker::Links(vec![
            PathBuf::from(ID),
            Path::new(".petalfall")
                .join("backups")
                .join("instances")
                .join(ID),
        ])],
    )
    .await;
    assert!(real_instance.join(format!("{ID}.json")).is_file());
}

/// 照开着共用截图启动过一次的样子：实例的 `screenshots` 换成指向原游戏目录 `screenshots` 的联接，里面有一张截图。
/// 返回没有截图目录时的实例内容。
#[cfg(windows)]
fn share_screenshots(dirs: &Dirs) -> BTreeMap<String, Vec<u8>> {
    let link = dirs.instance_in(&dirs.source).join("screenshots");
    std::fs::remove_dir(&link).unwrap();
    let without = snapshot(&dirs.instance_in(&dirs.source));
    put(&shared_shot(dirs), b"shot");
    junction(&link, &dirs.source.join("screenshots"));
    without
}

#[cfg(windows)]
fn shared_shot(dirs: &Dirs) -> PathBuf {
    dirs.source.join("screenshots").join("shot.png")
}

/// 共用截图的联接不拦移动，也不带走：目标里没有它，原游戏目录里共用的截图还在。
#[cfg(windows)]
#[tokio::test]
async fn the_shared_screenshots_link_does_not_block_and_stays_behind() {
    for env in [MoveEnv::default(), cross_volume()] {
        let dirs = Dirs::new();
        build_instance(&dirs).await;
        let without = share_screenshots(&dirs);
        let backups = snapshot(&dirs.backups_in(&dirs.source));
        let petalfall = dirs.petalfall();

        let inspection = petalfall
            .inspect_move(ID, &dirs.target, &env)
            .await
            .unwrap();
        let moved = petalfall
            .move_instance_files_with(&dirs.request(), None, &env)
            .await
            .unwrap();

        assert_eq!(inspection.preview.blockers, []);
        assert_eq!(moved, outcome(&dirs, &moved.token));
        assert_moved(&dirs, &moved, &without, &backups).await;
        assert!(!dirs.target.join("screenshots").exists());
        assert_eq!(std::fs::read(shared_shot(&dirs)).unwrap(), b"shot");
    }
}

/// 联接收起之后实例改不了名：联接回到原位，仍指着原游戏目录。
#[cfg(windows)]
#[tokio::test]
async fn a_failed_commit_puts_the_shared_screenshots_link_back() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    share_screenshots(&dirs);
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let held = hold_exclusively(&dirs.instance_in(&dirs.source).join("options.txt"));

    dirs.petalfall()
        .move_instance_files(&dirs.request(), None)
        .await
        .unwrap_err();

    drop(held);
    assert_untouched(&dirs, &instance, &backups).await;
    assert!(is_shared_screenshots_link(&dirs.source, &dirs.instance_in(&dirs.source)).unwrap());
}

/// 联接收起之后、实例改名之前进程没了：启动收尾把联接改回原位。
#[cfg(windows)]
#[tokio::test]
async fn an_interrupted_commit_puts_the_shared_screenshots_link_back() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    share_screenshots(&dirs);
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let mut journal = dirs.journal(true);
    journal.stage = MoveStage::Committing;
    rename(&dirs.backups_in(&dirs.source), &journal.old_backups());
    rename(
        &dirs.instance_in(&dirs.source).join("screenshots"),
        &journal.old_screenshots(),
    );
    move_journal::write(&dirs.data, &journal).await.unwrap();

    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();

    assert_eq!(recovered, [rolled_back(&dirs)]);
    assert_untouched(&dirs, &instance, &backups).await;
    assert!(is_shared_screenshots_link(&dirs.source, &dirs.instance_in(&dirs.source)).unwrap());
}

/// 玩家自己把截图目录联接到别处：照样拦下。
#[cfg(windows)]
#[tokio::test]
async fn a_screenshots_link_to_elsewhere_blocks() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let link = dirs.instance_in(&dirs.source).join("screenshots");
    std::fs::remove_dir(&link).unwrap();
    junction(&link, &dirs.tmp.path().join("别处"));
    assert_blocked(
        &dirs,
        &MoveEnv::default(),
        &dirs.target,
        &[MoveBlocker::Links(vec![PathBuf::from("screenshots")])],
    )
    .await;
}

#[tokio::test]
async fn too_little_space_on_the_target_blocks() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let env = MoveEnv {
        available_space: Some(1000),
        ..cross_volume()
    };
    let required = dirs
        .petalfall()
        .inspect_move(ID, &dirs.target, &env)
        .await
        .unwrap()
        .preview
        .required_bytes;
    assert_blocked(
        &dirs,
        &env,
        &dirs.target,
        &[MoveBlocker::InsufficientSpace {
            needed: required + SPACE_MARGIN,
            available: 1000,
        }],
    )
    .await;
}

#[tokio::test]
async fn the_current_directory_or_one_inside_the_instance_is_not_a_target() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let alias = PathBuf::from(format!(
        "{}/",
        dirs.source.display().to_string().to_uppercase()
    ));
    assert_blocked(
        &dirs,
        &MoveEnv::default(),
        &alias,
        &[MoveBlocker::SameDirectory],
    )
    .await;
    let inside = dirs
        .instance_in(&dirs.source)
        .join("saves")
        .join(".minecraft");
    assert_blocked(
        &dirs,
        &MoveEnv::default(),
        &inside,
        &[MoveBlocker::TargetInsideSource],
    )
    .await;
}

/// 别的目录移进来、还没迁完记录的同名实例（大小写不同也算）：收尾前不能再移它。
#[tokio::test]
async fn an_unfinished_move_of_the_same_instance_blocks() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let mut journal = MoveJournal::new(
        move_journal::new_token().unwrap(),
        "PACK",
        &dirs.tmp.path().join("别的").join(".minecraft"),
        &dirs.source,
        true,
        1,
    );
    journal.stage = MoveStage::Committed;
    move_journal::write(&dirs.data, &journal).await.unwrap();
    let preview = dirs
        .petalfall()
        .preview_instance_move(ID, &dirs.target)
        .await
        .unwrap();
    assert_eq!(preview.blockers, [MoveBlocker::Pending]);
    let err = dirs
        .petalfall()
        .move_instance_files(&dirs.request(), None)
        .await
        .unwrap_err();
    assert!(
        matches!(
            &err,
            CoreError::InstanceMoveBlocked {
                blocker: MoveBlocker::Pending,
                ..
            }
        ),
        "{err:?}"
    );
    assert_eq!(journals(&dirs).len(), 1);
}

/// 另一个同名实例从目标移走、还没确认：这时移进目标也要等它完成，否则它的收尾会把移进来的当成原目录里的同名新实例。
#[tokio::test]
async fn an_unfinished_move_out_of_the_target_blocks_moving_in() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let mut journal = MoveJournal::new(
        move_journal::new_token().unwrap(),
        ID,
        &dirs.target,
        &dirs.tmp.path().join("别的").join(".minecraft"),
        true,
        1,
    );
    journal.stage = MoveStage::Settled;
    move_journal::write(&dirs.data, &journal).await.unwrap();
    let preview = dirs
        .petalfall()
        .preview_instance_move(ID, &dirs.target)
        .await
        .unwrap();
    assert_eq!(preview.blockers, [MoveBlocker::Pending]);

    journal.config_done = true;
    move_journal::write(&dirs.data, &journal).await.unwrap();
    let preview = dirs
        .petalfall()
        .preview_instance_move(ID, &dirs.target)
        .await
        .unwrap();
    assert!(preview.blockers.is_empty(), "{:?}", preview.blockers);
}

#[tokio::test]
async fn an_unisolated_instance_previews_as_shared() {
    let dirs = Dirs::new();
    write_version(&dirs.source, "Plain", &vanilla_json("Plain"));
    let preview = dirs
        .petalfall()
        .preview_instance_move("Plain", &dirs.target)
        .await
        .unwrap();
    assert!(!preview.isolated);
    assert!(preview.blockers.is_empty(), "{:?}", preview.blockers);
    assert_eq!((preview.backup_count, preview.backup_bytes), (0, 0));
}

#[tokio::test]
async fn an_id_in_another_case_is_not_the_instance() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let err = dirs
        .petalfall()
        .preview_instance_move("pack", &dirs.target)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, CoreError::VersionNotInstalled { id } if id == "pack"),
        "{err:?}"
    );
}

// ---- 启动收尾 ----

fn copy_all(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let dst = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_all(&entry.path(), &dst);
        } else {
            std::fs::copy(entry.path(), dst).unwrap();
        }
    }
}

fn rename(from: &Path, to: &Path) {
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    std::fs::rename(from, to).unwrap();
}

fn rolled_back(dirs: &Dirs) -> MoveRecovery {
    MoveRecovery::RolledBack {
        id: ID.to_owned(),
        source_game_dir: dirs.source.clone(),
        target_game_dir: dirs.target.clone(),
    }
}

#[tokio::test]
async fn an_interrupted_copy_is_rolled_back_by_dropping_the_staging() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let mut journal = dirs.journal(false);
    journal.bases = vec![BASE.to_owned()];
    let staging = journal.staging_dir.clone().unwrap();
    put(
        &journal.staged_instance().unwrap().join("options.txt"),
        b"half",
    );
    record_base_versions_in(&dirs.target, &[BASE.to_owned(), "别人的".to_owned()])
        .await
        .unwrap();
    move_journal::write(&dirs.data, &journal).await.unwrap();

    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();

    assert_eq!(recovered, [rolled_back(&dirs)]);
    assert!(!staging.exists());
    // 基底没落下：记录里收回它，别的记录不动。
    assert_eq!(
        base_record(&dirs.target),
        Some(json!({"versions": ["别人的"]}))
    );
    assert_untouched(&dirs, &instance, &backups).await;
}

/// 原件与原备份都已收进旧目录、暂存还没改名到目标：两样都改回原位。
#[tokio::test]
async fn a_commit_interrupted_after_the_first_rename_puts_the_original_back() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let mut journal = dirs.journal(false);
    journal.stage = MoveStage::Committing;
    journal.backups_staged = true;
    let (staging, old) = (
        journal.staging_dir.clone().unwrap(),
        journal.old_dir.clone(),
    );
    copy_all(
        &dirs.instance_in(&dirs.source),
        &journal.staged_instance().unwrap(),
    );
    copy_all(
        &dirs.backups_in(&dirs.source),
        &journal.staged_backups().unwrap(),
    );
    rename(&dirs.instance_in(&dirs.source), &journal.old_instance());
    rename(&dirs.backups_in(&dirs.source), &journal.old_backups());
    move_journal::write(&dirs.data, &journal).await.unwrap();

    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();

    assert_eq!(recovered, [rolled_back(&dirs)]);
    assert!(!old.exists() && !staging.exists());
    assert_untouched(&dirs, &instance, &backups).await;
}

/// 两步改名都做完了、记录还没迁：认作已提交，补迁记录与备份，删旧目录与暂存。
#[tokio::test]
async fn a_commit_interrupted_after_the_second_rename_is_completed() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let mut journal = dirs.journal(false);
    journal.stage = MoveStage::Committing;
    journal.backups_staged = true;
    let (staging, old) = (
        journal.staging_dir.clone().unwrap(),
        journal.old_dir.clone(),
    );
    copy_all(
        &dirs.backups_in(&dirs.source),
        &journal.staged_backups().unwrap(),
    );
    copy_all(
        &dirs.instance_in(&dirs.source),
        &dirs.instance_in(&dirs.target),
    );
    rename(&dirs.instance_in(&dirs.source), &journal.old_instance());
    rename(&dirs.backups_in(&dirs.source), &journal.old_backups());
    move_journal::write(&dirs.data, &journal).await.unwrap();

    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();

    assert_eq!(
        recovered,
        [MoveRecovery::Completed(outcome(&dirs, &journal.token))]
    );
    assert!(!old.exists() && !staging.exists());
    assert_eq!(snapshot(&dirs.instance_in(&dirs.target)), instance);
    assert_eq!(snapshot(&dirs.backups_in(&dirs.target)), backups);
    assert!(!dirs.backups_in(&dirs.source).exists());
    assert_eq!(minutes(&dirs, &dirs.target).await, Some(60));
    assert_eq!(minutes(&dirs, &dirs.source).await, None);
    // 调用方还没确认：日志留着，记下已经收拾完。
    assert_eq!(journals(&dirs), [journal_file(&journal.token)]);
    let left = move_journal::read(&dirs.data, &journal.token)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (left.stage, left.records_moved, left.config_done),
        (MoveStage::Settled, true, false)
    );
}

/// 复制过备份、可暂存与目标里都没有那份副本（目标那边被人删过）：收在旧目录里的原备份是唯一的一份，不删，记跟进项。
#[tokio::test]
async fn source_backups_stay_when_their_staged_copy_is_gone() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let mut journal = dirs.journal(false);
    journal.stage = MoveStage::Committed;
    journal.backups_staged = true;
    copy_all(
        &dirs.instance_in(&dirs.source),
        &dirs.instance_in(&dirs.target),
    );
    std::fs::remove_dir_all(dirs.instance_in(&dirs.source)).unwrap();
    rename(&dirs.backups_in(&dirs.source), &journal.old_backups());
    move_journal::write(&dirs.data, &journal).await.unwrap();

    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();

    let [MoveRecovery::Completed(outcome)] = &recovered[..] else {
        panic!("{recovered:?}");
    };
    assert!(
        matches!(&outcome.follow_ups[..], [MoveFollowUp::WorldBackups(
                MoveFollowUpReason::BackupsMissing { target, original },
            )] if *target == dirs.backups_in(&dirs.target) && *original == journal.old_backups()),
        "{:?}",
        outcome.follow_ups
    );
    assert_eq!(snapshot(&journal.old_backups()), backups);
    assert!(!dirs.backups_in(&dirs.source).exists());
    assert_eq!(minutes(&dirs, &dirs.target).await, Some(60));
    // 原备份还在旧目录里：确认之后日志也留着，下次启动再看。
    dirs.petalfall()
        .confirm_instance_move(&journal.token)
        .await
        .unwrap();
    assert_eq!(journals(&dirs), [journal_file(&journal.token)]);
}

/// 已提交、旧目录还在：补完收尾；没确认之前再收一遍，同样交出 Completed，什么都不多做（游玩记录不会再并一次）；
/// 确认之后日志删掉，再收什么都没有。
#[tokio::test]
async fn a_committed_move_with_the_old_directory_left_is_completed_and_reentrant() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let mut journal = dirs.journal(false);
    journal.stage = MoveStage::Committed;
    let old = journal.old_dir.clone();
    copy_all(
        &dirs.instance_in(&dirs.source),
        &dirs.instance_in(&dirs.target),
    );
    rename(&dirs.instance_in(&dirs.source), &journal.old_instance());
    move_journal::write(&dirs.data, &journal).await.unwrap();

    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();

    let completed = MoveRecovery::Completed(outcome(&dirs, &journal.token));
    assert_eq!(recovered, std::slice::from_ref(&completed));
    assert!(!old.exists());
    assert_eq!(snapshot(&dirs.instance_in(&dirs.target)), instance);
    assert_eq!(minutes(&dirs, &dirs.target).await, Some(60));
    // 收尾只按 token 路径处理备份：原游戏目录里按 id 放着的那份不碰。
    assert_eq!(snapshot(&dirs.backups_in(&dirs.source)), backups);
    assert_eq!(journals(&dirs), [journal_file(&journal.token)]);

    let again = dirs.petalfall().recover_instance_moves().await.unwrap();
    assert_eq!(again, [completed]);
    assert_eq!(minutes(&dirs, &dirs.target).await, Some(60));
    assert_eq!(journals(&dirs), [journal_file(&journal.token)]);

    dirs.petalfall()
        .confirm_instance_move(&journal.token)
        .await
        .unwrap();
    assert!(journals(&dirs).is_empty());
    assert!(
        dirs.petalfall()
            .recover_instance_moves()
            .await
            .unwrap()
            .is_empty()
    );
}

/// 确认过、只剩清理的日志再收时不再迁记录：原游戏目录里这时的同名实例的记录是它自己的。
#[tokio::test]
async fn a_settled_move_only_cleans_up() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let mut journal = dirs.journal(false);
    journal.stage = MoveStage::Settled;
    journal.config_done = true;
    let old = journal.old_dir.clone();
    put(&journal.old_instance().join("leftover.txt"), b"x");
    copy_all(
        &dirs.instance_in(&dirs.source),
        &dirs.instance_in(&dirs.target),
    );
    move_journal::write(&dirs.data, &journal).await.unwrap();

    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();

    // 配置引用当时已经改过：这次交出 Settled，不是 Completed。
    assert_eq!(
        recovered,
        [MoveRecovery::Settled {
            id: ID.to_owned(),
            source_game_dir: dirs.source.clone(),
            target_game_dir: dirs.target.clone(),
        }]
    );
    assert!(!old.exists());
    assert_no_moving_dir(&dirs.source);
    assert_eq!(minutes(&dirs, &dirs.source).await, Some(60));
    assert_eq!(minutes(&dirs, &dirs.target).await, None);
    assert!(dirs.backups_in(&dirs.source).exists());
    assert!(journals(&dirs).is_empty());
}

/// 只剩清理、残留还是删不掉：推迟，日志留着下次再删，原因里写着删不掉的目录。
#[cfg(windows)]
#[tokio::test]
async fn a_settled_move_whose_leftovers_stay_locked_is_deferred() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let mut journal = dirs.journal(false);
    journal.stage = MoveStage::Settled;
    journal.config_done = true;
    let old = journal.old_dir.clone();
    let locked = journal.old_instance().join("locked.txt");
    put(&locked, b"x");
    copy_all(
        &dirs.instance_in(&dirs.source),
        &dirs.instance_in(&dirs.target),
    );
    move_journal::write(&dirs.data, &journal).await.unwrap();
    let held = hold_exclusively(&locked);

    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();

    drop(held);
    assert!(
        matches!(&recovered[..], [MoveRecovery::Deferred { id, reason }]
                if id == ID && reason.contains(&journal.old_instance().display().to_string())),
        "{recovered:?}"
    );
    assert_eq!(journals(&dirs).len(), 1);
    let again = dirs.petalfall().recover_instance_moves().await.unwrap();
    assert!(
        matches!(&again[..], [MoveRecovery::Settled { .. }]),
        "{again:?}"
    );
    assert!(!old.exists());
    assert!(journals(&dirs).is_empty());
}

/// 目标游戏目录整个不在了、上级还在（目录被删了，不是盘拔了）：按「目标里什么都没有」判定，复制中的照常回滚，
/// 也不在原处重新建出目标目录。
#[tokio::test]
async fn a_deleted_target_game_dir_rolls_an_interrupted_copy_back() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let mut journal = dirs.journal(false);
    journal.bases = vec![BASE.to_owned()];
    move_journal::write(&dirs.data, &journal).await.unwrap();
    assert!(!dirs.target.exists() && !dirs.target.parent().unwrap().exists());

    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();

    assert_eq!(recovered, [rolled_back(&dirs)]);
    assert!(!dirs.target.exists());
    assert_untouched(&dirs, &instance, &backups).await;
}

/// 原件已经改名到旧目录、目标游戏目录却被删了：改回原位。
#[tokio::test]
async fn a_deleted_target_game_dir_puts_a_half_committed_original_back() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let mut journal = dirs.journal(false);
    journal.stage = MoveStage::Committing;
    let old = journal.old_dir.clone();
    rename(&dirs.instance_in(&dirs.source), &journal.old_instance());
    move_journal::write(&dirs.data, &journal).await.unwrap();

    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();

    assert_eq!(recovered, [rolled_back(&dirs)]);
    assert!(!old.exists() && !dirs.target.exists());
    assert_untouched(&dirs, &instance, &backups).await;
}

/// 已提交、目标游戏目录却被删了：补完会在原处重新建出它、迁走记录与备份，不动，推迟。
#[tokio::test]
async fn a_committed_move_into_a_deleted_target_game_dir_is_left_alone() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    std::fs::remove_dir_all(dirs.instance_in(&dirs.source)).unwrap();
    let mut journal = dirs.journal(true);
    journal.stage = MoveStage::Committed;
    move_journal::write(&dirs.data, &journal).await.unwrap();

    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();

    assert!(
        matches!(&recovered[..], [MoveRecovery::Deferred { id, reason }]
                if id == ID && reason.contains("目标游戏目录已经不在了")),
        "{recovered:?}"
    );
    assert!(!dirs.target.exists());
    assert_eq!(snapshot(&dirs.backups_in(&dirs.source)), backups);
    assert_eq!(minutes(&dirs, &dirs.source).await, Some(60));
    assert_eq!(journals(&dirs).len(), 1);
}

/// 源游戏目录整个不在了、上级还在：已提交的照常补完，记录迁到目标那本账。
#[tokio::test]
async fn a_deleted_source_game_dir_does_not_hold_up_a_committed_move() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    copy_all(
        &dirs.instance_in(&dirs.source),
        &dirs.instance_in(&dirs.target),
    );
    std::fs::remove_dir_all(&dirs.source).unwrap();
    let mut journal = dirs.journal(false);
    journal.stage = MoveStage::Committed;
    move_journal::write(&dirs.data, &journal).await.unwrap();

    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();

    assert_eq!(
        recovered,
        [MoveRecovery::Completed(outcome(&dirs, &journal.token))]
    );
    assert_eq!(snapshot(&dirs.instance_in(&dirs.target)), instance);
    assert_eq!(minutes(&dirs, &dirs.target).await, Some(60));
    assert!(!dirs.source.exists(), "不在原处重新建出源目录");
    assert_eq!(journals(&dirs), [journal_file(&journal.token)]);
}

/// 一个此刻没有分配的盘符。
#[cfg(windows)]
fn unassigned_drive() -> PathBuf {
    ('D'..='Z')
        .rev()
        .map(|letter| PathBuf::from(format!("{letter}:\\")))
        .find(|root| std::fs::metadata(root).is_err())
        .expect("没有空闲的盘符")
}

#[cfg(windows)]
#[tokio::test]
async fn unreachable_directories_defer_and_unreadable_journals_are_kept_aside() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let gone = unassigned_drive().join("Games").join(".minecraft");
    let journal = MoveJournal::new(
        move_journal::new_token().unwrap(),
        ID,
        &dirs.source,
        &gone,
        false,
        1,
    );
    move_journal::write(&dirs.data, &journal).await.unwrap();
    put(&dirs.data.join("moves").join("9-9.json"), b"{ broken");

    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();

    assert_eq!(
        recovered,
        [MoveRecovery::Deferred {
            id: ID.to_owned(),
            reason: format!("{} 现在访问不到", gone.display()),
        }]
    );
    let mut left = journals(&dirs);
    left.sort();
    assert_eq!(
        left,
        [
            format!("{}.json", journal.token),
            "9-9.json.broken".to_owned()
        ]
    );
    assert!(dirs.instance_in(&dirs.source).is_dir());
}

/// 日志说已提交、目标里却没有实例而旧目录还在：动哪边都可能删掉唯一的一份，不动，日志留着。
#[tokio::test]
async fn a_disk_that_contradicts_the_journal_is_left_alone() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    std::fs::create_dir_all(&dirs.target).unwrap();
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let mut journal = dirs.journal(false);
    journal.stage = MoveStage::Committed;
    let old = journal.old_instance();
    rename(&dirs.instance_in(&dirs.source), &old);
    move_journal::write(&dirs.data, &journal).await.unwrap();

    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();

    assert!(
        matches!(&recovered[..], [MoveRecovery::Deferred { id, reason }]
                if id == ID && reason.contains(&journal.old_dir.display().to_string())),
        "{recovered:?}"
    );
    assert_eq!(snapshot(&old), instance);
    assert_eq!(journals(&dirs).len(), 1);
    assert_eq!(minutes(&dirs, &dirs.source).await, Some(60));
}

// ---- 审查修复：按 token 收起原件与原备份、原目录里的同名新实例、确认协议 ----

/// 原游戏目录里新建一个同名的实例：自己的存档、一份备份（清单加 zip）、半小时游玩记录（记在原账下）。返回它的
/// 实例目录与备份目录的快照。
async fn build_newcomer(dirs: &Dirs) -> (BTreeMap<String, Vec<u8>>, BTreeMap<String, Vec<u8>>) {
    assert!(!dirs.instance_in(&dirs.source).exists());
    assert!(!dirs.backups_in(&dirs.source).exists());
    let dir = write_version(&dirs.source, ID, &instance_json());
    put(&dir.join("options.txt"), b"lang:en_us\n");
    put(
        &dir.join("saves").join("w").join("level.dat"),
        b"newcomer-level",
    );
    dirs.petalfall()
        .backup_world(ID, "w", BackupKind::Manual, None)
        .await
        .unwrap();
    let now = move_journal::now_millis().unwrap();
    crate::playtime::record_play(&dirs.data, &dirs.source, ID, now - HOUR / 2, now)
        .await
        .unwrap();
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    assert!(
        backups.keys().any(|key| key.ends_with(".zip")),
        "{:?}",
        backups.keys()
    );
    (snapshot(&dir), backups)
}

/// 推迟收尾期间（跨卷，日志停在已提交、游玩记录没迁）原游戏目录里建了同名的新实例，带着它的备份与游玩记录。收尾
/// 照常补完这次移动，但原目录里按 id 的东西一样不碰：新实例、它的备份、原账下的时长原样留着，调用方被告知别去掉
/// 原目录的配置引用。
#[tokio::test]
async fn a_newcomer_with_the_same_name_survives_a_deferred_cross_volume_finish() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let mut journal = dirs.journal(false);
    journal.stage = MoveStage::Committed;
    journal.backups_staged = true;
    copy_all(
        &dirs.instance_in(&dirs.source),
        &dirs.instance_in(&dirs.target),
    );
    copy_all(
        &dirs.backups_in(&dirs.source),
        &journal.staged_backups().unwrap(),
    );
    rename(&dirs.instance_in(&dirs.source), &journal.old_instance());
    rename(&dirs.backups_in(&dirs.source), &journal.old_backups());
    move_journal::write(&dirs.data, &journal).await.unwrap();
    let (newcomer, newcomer_backups) = build_newcomer(&dirs).await;
    assert_eq!(minutes(&dirs, &dirs.source).await, Some(90));

    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();

    let [MoveRecovery::Completed(outcome)] = &recovered[..] else {
        panic!("{recovered:?}");
    };
    assert!(!outcome.forget_source_refs);
    assert_eq!(outcome.token, journal.token);
    assert!(
        matches!(&outcome.follow_ups[..], [MoveFollowUp::PlayRecords(
                MoveFollowUpReason::SourceReused { path },
            )] if *path == dirs.instance_in(&dirs.source)),
        "{:?}",
        outcome.follow_ups
    );
    assert_eq!(snapshot(&dirs.instance_in(&dirs.source)), newcomer);
    assert_eq!(snapshot(&dirs.backups_in(&dirs.source)), newcomer_backups);
    assert_eq!(minutes(&dirs, &dirs.source).await, Some(90));
    assert_eq!(minutes(&dirs, &dirs.target).await, None);
    // 移过去的那个照常补完：备份副本并进目标，旧目录里的原件与原备份删掉。
    assert_eq!(snapshot(&dirs.instance_in(&dirs.target)), instance);
    assert_eq!(snapshot(&dirs.backups_in(&dirs.target)), backups);
    assert!(!journal.old_dir.exists());
    assert_no_moving_dir(&dirs.source);
    assert_no_moving_dir(&dirs.target);
    assert_eq!(journals(&dirs), [journal_file(&journal.token)]);
}

/// 同卷版本：原备份在提交时收进了旧目录，收尾把它并进目标；原目录里新实例的备份与时长不动。
#[tokio::test]
async fn a_newcomer_with_the_same_name_survives_a_deferred_same_volume_finish() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let mut journal = dirs.journal(true);
    journal.stage = MoveStage::Committed;
    rename(&dirs.backups_in(&dirs.source), &journal.old_backups());
    rename(
        &dirs.instance_in(&dirs.source),
        &dirs.instance_in(&dirs.target),
    );
    move_journal::write(&dirs.data, &journal).await.unwrap();
    let (newcomer, newcomer_backups) = build_newcomer(&dirs).await;

    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();

    let [MoveRecovery::Completed(outcome)] = &recovered[..] else {
        panic!("{recovered:?}");
    };
    assert!(!outcome.forget_source_refs);
    assert!(
        matches!(&outcome.follow_ups[..], [MoveFollowUp::PlayRecords(_)]),
        "{:?}",
        outcome.follow_ups
    );
    assert_eq!(snapshot(&dirs.instance_in(&dirs.source)), newcomer);
    assert_eq!(snapshot(&dirs.backups_in(&dirs.source)), newcomer_backups);
    assert_eq!(minutes(&dirs, &dirs.source).await, Some(90));
    assert_eq!(minutes(&dirs, &dirs.target).await, None);
    assert_eq!(snapshot(&dirs.instance_in(&dirs.target)), instance);
    assert_eq!(snapshot(&dirs.backups_in(&dirs.target)), backups);
    assert!(!journal.old_dir.exists());
    assert_no_moving_dir(&dirs.source);
}

/// 同卷提交改完名、还没记上「已提交」就被杀了，下次打开落樱之前，玩家用别的启动器玩了同名版本，原位置又建出了
/// 一个同名目录（没有落樱的备份）。日志停在「提交中」、两边都有这个实例，盘面证明不了哪份是原件：回滚会把收起的
/// 备份改名给原位置那个新实例，再删掉日志，目标里移过去的实例就没人认领了。所以不动，日志留着、原因里带上各处路径。
#[tokio::test]
async fn a_same_volume_commit_interrupted_before_committed_with_a_newcomer_is_left_alone() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let source_minutes = minutes(&dirs, &dirs.source).await;
    assert!(source_minutes.is_some());
    let mut journal = dirs.journal(true);
    journal.stage = MoveStage::Committing;
    rename(&dirs.backups_in(&dirs.source), &journal.old_backups());
    rename(
        &dirs.instance_in(&dirs.source),
        &dirs.instance_in(&dirs.target),
    );
    move_journal::write(&dirs.data, &journal).await.unwrap();
    // 别的启动器建出的同名版本目录：只有版本 JSON 与它自己的文件，没有落樱的元数据与备份。
    let newcomer_dir = write_version(&dirs.source, ID, &instance_json());
    put(&newcomer_dir.join("options.txt"), b"lang:en_us\n");
    let newcomer = snapshot(&newcomer_dir);

    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();

    let [MoveRecovery::Deferred { id, reason }] = &recovered[..] else {
        panic!("{recovered:?}");
    };
    assert_eq!(id, ID);
    for path in [
        dirs.instance_in(&dirs.source),
        dirs.instance_in(&dirs.target),
    ] {
        assert!(
            reason.contains(&path.display().to_string()),
            "原因里应有 {}：{reason}",
            path.display()
        );
    }
    assert_eq!(snapshot(&dirs.instance_in(&dirs.target)), instance);
    assert_eq!(snapshot(&journal.old_backups()), backups);
    assert!(
        !dirs.backups_in(&dirs.source).exists(),
        "收起的备份不能改名给原位置的新实例"
    );
    assert_eq!(snapshot(&newcomer_dir), newcomer);
    assert_eq!(minutes(&dirs, &dirs.source).await, source_minutes);
    assert_eq!(minutes(&dirs, &dirs.target).await, None);
    assert_eq!(journals(&dirs).len(), 1, "日志要留着");

    // 再收一遍结果相同，什么都不动。
    let again = dirs.petalfall().recover_instance_moves().await.unwrap();
    assert!(
        matches!(&again[..], [MoveRecovery::Deferred { .. }]),
        "{again:?}"
    );
    assert_eq!(snapshot(&journal.old_backups()), backups);
    assert_eq!(snapshot(&dirs.instance_in(&dirs.target)), instance);
}

/// 日志说已提交（或已收拾完），目标里却没有实例、暂存里还有、旧目录里的原件也没了：第二步改名没落盘，从校验过的
/// 暂存往前补完，目标里的实例逐字节完整。
#[tokio::test]
async fn a_lost_second_rename_is_rolled_forward_from_the_verified_staging() {
    for (stage, config_done) in [
        (MoveStage::Committed, false),
        (MoveStage::Settled, false),
        (MoveStage::Settled, true),
    ] {
        let dirs = Dirs::new();
        build_instance(&dirs).await;
        let instance = snapshot(&dirs.instance_in(&dirs.source));
        std::fs::create_dir_all(dirs.target.join("versions")).unwrap();
        let mut journal = dirs.journal(false);
        journal.stage = stage;
        journal.records_moved = stage == MoveStage::Settled;
        journal.config_done = config_done;
        copy_all(
            &dirs.instance_in(&dirs.source),
            &journal.staged_instance().unwrap(),
        );
        std::fs::remove_dir_all(dirs.instance_in(&dirs.source)).unwrap();
        move_journal::write(&dirs.data, &journal).await.unwrap();

        let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();

        let expected = if config_done {
            MoveRecovery::Settled {
                id: ID.to_owned(),
                source_game_dir: dirs.source.clone(),
                target_game_dir: dirs.target.clone(),
            }
        } else {
            MoveRecovery::Completed(outcome(&dirs, &journal.token))
        };
        assert_eq!(recovered, [expected], "{stage:?}");
        assert_eq!(
            snapshot(&dirs.instance_in(&dirs.target)),
            instance,
            "{stage:?}"
        );
        assert_no_moving_dir(&dirs.target);
        assert_eq!(journals(&dirs).is_empty(), config_done, "{stage:?}");
    }
}

/// 跨卷提交的改名都做了、日志也记上了已提交，可目标卷上「暂存改名到目标」那一步没落盘（断电、拔盘），暂存里校验过
/// 的副本还在；收尾推迟期间，玩家在目标里导入或改名出一个同名实例。目标里那个不是移过去的：补完会删掉旧目录里的
/// 原件与暂存里的副本，两份都不剩，备份与游玩记录还会并给那个新实例。所以不动，日志留着、原因里带上各处路径。
#[tokio::test]
async fn a_newcomer_in_the_target_beside_the_intact_staging_is_left_alone() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let source_minutes = minutes(&dirs, &dirs.source).await;
    assert!(source_minutes.is_some());
    let mut journal = dirs.journal(false);
    journal.stage = MoveStage::Committed;
    journal.backups_staged = true;
    let (staged, staged_backups) = (
        journal.staged_instance().unwrap(),
        journal.staged_backups().unwrap(),
    );
    copy_all(&dirs.instance_in(&dirs.source), &staged);
    copy_all(&dirs.backups_in(&dirs.source), &staged_backups);
    rename(&dirs.instance_in(&dirs.source), &journal.old_instance());
    rename(&dirs.backups_in(&dirs.source), &journal.old_backups());
    move_journal::write(&dirs.data, &journal).await.unwrap();
    // 别人在目标里新建的同名实例：自己的设置与存档，没有备份。
    let newcomer_dir = write_version(&dirs.target, ID, &instance_json());
    put(&newcomer_dir.join("options.txt"), b"lang:en_us\n");
    put(
        &newcomer_dir.join("saves").join("w").join("level.dat"),
        b"newcomer-level",
    );
    let newcomer = snapshot(&newcomer_dir);

    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();

    let [MoveRecovery::Deferred { id, reason }] = &recovered[..] else {
        panic!("{recovered:?}");
    };
    assert_eq!(id, ID);
    assert!(
        reason.starts_with("日志说已提交，可目标里和暂存里都有这个实例"),
        "{reason}"
    );
    for path in [
        dirs.instance_in(&dirs.source),
        dirs.instance_in(&dirs.target),
        journal.old_dir.clone(),
        staged.clone(),
    ] {
        assert!(
            reason.contains(&path.display().to_string()),
            "原因里应有 {}：{reason}",
            path.display()
        );
    }
    let left_alone = || {
        assert_eq!(
            snapshot(&journal.old_instance()),
            instance,
            "旧目录里的原件"
        );
        assert_eq!(snapshot(&staged), instance, "暂存里的副本");
        assert_eq!(snapshot(&newcomer_dir), newcomer, "目标里的新实例");
        assert_eq!(snapshot(&journal.old_backups()), backups, "原备份");
        assert_eq!(snapshot(&staged_backups), backups, "暂存里的备份副本");
        assert!(
            !dirs.backups_in(&dirs.target).exists(),
            "备份不能并给目标里的新实例"
        );
        assert_eq!(
            journals(&dirs),
            [journal_file(&journal.token)],
            "日志要留着"
        );
    };
    left_alone();
    assert_eq!(minutes(&dirs, &dirs.source).await, source_minutes);
    assert_eq!(minutes(&dirs, &dirs.target).await, None);

    // 再收一遍结果相同，什么都不动。
    let again = dirs.petalfall().recover_instance_moves().await.unwrap();
    assert_eq!(again, recovered);
    left_alone();
    assert_eq!(minutes(&dirs, &dirs.source).await, source_minutes);
    assert_eq!(minutes(&dirs, &dirs.target).await, None);
}

/// 复制阶段中断时暂存看着齐全也没校验过：删暂存，原件不动，绝不往前补完。
#[tokio::test]
async fn an_interrupted_copy_is_never_rolled_forward() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let journal = dirs.journal(false);
    copy_all(
        &dirs.instance_in(&dirs.source),
        &journal.staged_instance().unwrap(),
    );
    copy_all(
        &dirs.backups_in(&dirs.source),
        &journal.staged_backups().unwrap(),
    );
    move_journal::write(&dirs.data, &journal).await.unwrap();

    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();

    assert_eq!(recovered, [rolled_back(&dirs)]);
    assert_untouched(&dirs, &instance, &backups).await;
}

/// 切换过游戏目录后，按发起时的请求移的是另一个目录里的同名实例：报 SourceChanged，什么都不动。同一个目录换个
/// 写法（大小写、末尾分隔符）不算换了。
#[tokio::test]
async fn a_request_made_in_another_current_directory_is_refused_before_anything_moves() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let stale = MoveRequest {
        source_game_dir: dirs.tmp.path().join("别的").join(".minecraft"),
        ..dirs.request()
    };

    let err = dirs
        .petalfall()
        .move_instance_files(&stale, None)
        .await
        .unwrap_err();

    assert!(
        matches!(&err, CoreError::InstanceMoveBlocked { id, blocker: MoveBlocker::SourceChanged } if id == ID),
        "{err:?}"
    );
    assert!(!dirs.target.exists());
    assert_untouched(&dirs, &instance, &backups).await;

    let alias = MoveRequest {
        source_game_dir: PathBuf::from(format!(
            "{}/",
            dirs.source.display().to_string().to_uppercase()
        )),
        ..dirs.request()
    };
    let moved = dirs
        .petalfall()
        .move_instance_files(&alias, None)
        .await
        .unwrap();
    assert_eq!(moved, outcome(&dirs, &moved.token));
}

/// 跨卷提交后目标没能刷到盘上：原件留在旧目录、日志留着（确认了也留着），下次启动刷成了再删。那时原目录里新建的
/// 同名实例与它的备份不受影响：收尾只认 token 路径。
#[tokio::test]
async fn an_unflushed_target_keeps_the_original_until_the_next_start() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let dest = dirs.instance_in(&dirs.target);
    let refused = dest.clone();
    let env = MoveEnv {
        flush_fault: Some(Arc::new(move |path: &Path| {
            if path == refused {
                return Err(std::io::Error::other("注入的刷盘失败"));
            }
            Ok(())
        })),
        ..cross_volume()
    };

    let moved = dirs
        .petalfall()
        .move_instance_files_with(&dirs.request(), None, &env)
        .await
        .unwrap();

    let journal = move_journal::read(&dirs.data, &moved.token)
        .await
        .unwrap()
        .unwrap();
    let original = journal.old_instance();
    assert!(
        matches!(&moved.follow_ups[..], [MoveFollowUp::Cleanup { path, reason }]
                if *path == original
                    && matches!(reason, MoveFollowUpReason::InstanceUnflushed { .. })
                    && reason.to_string().contains("注入的刷盘失败")),
        "{:?}",
        moved.follow_ups
    );
    assert_eq!(snapshot(&original), instance);
    assert_eq!(snapshot(&dest), instance);
    // 备份那边刷成了：原备份照常删掉。
    assert_eq!(snapshot(&dirs.backups_in(&dirs.target)), backups);
    assert!(!journal.old_backups().exists());
    assert_eq!(minutes(&dirs, &dirs.target).await, Some(60));
    assert_no_moving_dir(&dirs.target);
    dirs.petalfall()
        .confirm_instance_move(&moved.token)
        .await
        .unwrap();
    assert_eq!(journals(&dirs), [journal_file(&moved.token)]);
    let (newcomer, newcomer_backups) = build_newcomer(&dirs).await;

    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();

    assert_eq!(
        recovered,
        [MoveRecovery::Settled {
            id: ID.to_owned(),
            source_game_dir: dirs.source.clone(),
            target_game_dir: dirs.target.clone(),
        }]
    );
    assert!(!journal.old_dir.exists());
    assert_no_moving_dir(&dirs.source);
    assert!(journals(&dirs).is_empty());
    assert_eq!(snapshot(&dest), instance);
    assert_eq!(snapshot(&dirs.instance_in(&dirs.source)), newcomer);
    assert_eq!(snapshot(&dirs.backups_in(&dirs.source)), newcomer_backups);
    assert_eq!(minutes(&dirs, &dirs.source).await, Some(30));
    assert_eq!(minutes(&dirs, &dirs.target).await, Some(60));
}

/// 数据目录里唯一那份移动日志此刻在盘上记的进度。
fn stage_on_disk(data: &Path) -> MoveStage {
    let files: Vec<PathBuf> = std::fs::read_dir(data.join("moves"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    let [file] = &files[..] else {
        panic!("应当正好一份日志：{files:?}");
    };
    serde_json::from_slice::<MoveJournal>(&std::fs::read(file).unwrap())
        .unwrap()
        .stage
}

/// 同卷、跨卷提交之后，头两次刷盘都是目标里的实例目录与 versions，那时盘上的日志还停在提交中：「已提交」写在
/// 目标里的改名落盘之后。
#[tokio::test]
async fn the_target_is_flushed_before_the_journal_says_committed() {
    for (label, env) in [("同卷", MoveEnv::default()), ("跨卷", cross_volume())] {
        let dirs = Dirs::new();
        build_instance(&dirs).await;
        let flushed: Arc<Mutex<Vec<(PathBuf, MoveStage)>>> = Arc::default();
        let (log, data) = (flushed.clone(), dirs.data.clone());
        let env = MoveEnv {
            flush_fault: Some(Arc::new(move |path: &Path| {
                let stage = stage_on_disk(&data);
                log.lock().unwrap().push((path.to_path_buf(), stage));
                Ok(())
            })),
            ..env
        };

        let moved = dirs
            .petalfall()
            .move_instance_files_with(&dirs.request(), None, &env)
            .await
            .unwrap();

        assert_eq!(moved, outcome(&dirs, &moved.token), "{label}");
        let flushed = flushed.lock().unwrap();
        assert_eq!(
            flushed.get(..2),
            Some(
                &[
                    (dirs.instance_in(&dirs.target), MoveStage::Committing),
                    (dirs.target.join(VERSIONS_DIR), MoveStage::Committing),
                ][..]
            ),
            "{label}：{flushed:?}"
        );
    }
}

/// 回滚时，要带的基底版本里只复制了 jar、还没有版本 JSON 的目录整个删掉、记录收回；JSON 已经落下的留着。
#[tokio::test]
async fn a_rollback_removes_bases_left_without_their_json() {
    const LANDED: &str = "1.20.1";
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    put(
        &at(&dirs.target, &format!("versions/{BASE}/{BASE}.jar")),
        b"client-jar",
    );
    write_version(&dirs.target, LANDED, &vanilla_json(LANDED));
    record_base_versions_in(
        &dirs.target,
        &[BASE.to_owned(), LANDED.to_owned(), "别人的".to_owned()],
    )
    .await
    .unwrap();
    let mut journal = dirs.journal(false);
    journal.bases = vec![BASE.to_owned(), LANDED.to_owned()];
    move_journal::write(&dirs.data, &journal).await.unwrap();

    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();

    assert_eq!(recovered, [rolled_back(&dirs)]);
    assert!(!at(&dirs.target, &format!("versions/{BASE}")).exists());
    assert!(at(&dirs.target, &format!("versions/{LANDED}/{LANDED}.json")).is_file());
    assert_eq!(
        base_record(&dirs.target),
        Some(json!({"versions": [LANDED, "别人的"]}))
    );
    assert_untouched(&dirs, &instance, &backups).await;
}

/// 执行中复制基底版本的 JSON 时失败：只有 jar 的基底目录随回滚删掉，记录收回。
#[tokio::test]
async fn a_failed_base_copy_leaves_no_half_base_behind() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let base_json_temp = format!("{BASE}.json.");
    let env = with_fault(MoveEnv::default(), move |path| {
        if path.to_string_lossy().contains(&base_json_temp) {
            return Err(std::io::Error::other("注入的写失败"));
        }
        Ok(())
    });

    let err = dirs
        .petalfall()
        .move_instance_files_with(&dirs.request(), None, &env)
        .await
        .unwrap_err();

    assert!(
        matches!(&err, CoreError::Base(petalfall_base::Error::Io { path, .. })
                if path.to_string_lossy().contains(&format!("{BASE}.json."))),
        "{err:?}"
    );
    assert!(!at(&dirs.target, &format!("versions/{BASE}")).exists());
    assert_eq!(base_record(&dirs.target), Some(json!({"versions": []})));
    assert_untouched(&dirs, &instance, &backups).await;
}

/// 推迟收尾期间在目标里玩过：收尾把原账的时长并进目标那本账，不盖掉在目标里新玩的。
#[tokio::test]
async fn time_played_in_the_target_before_a_deferred_finish_is_kept() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let mut journal = dirs.journal(true);
    journal.stage = MoveStage::Committed;
    rename(&dirs.backups_in(&dirs.source), &journal.old_backups());
    rename(
        &dirs.instance_in(&dirs.source),
        &dirs.instance_in(&dirs.target),
    );
    move_journal::write(&dirs.data, &journal).await.unwrap();
    let now = move_journal::now_millis().unwrap();
    crate::playtime::record_play(&dirs.data, &dirs.target, ID, now - HOUR / 2, now)
        .await
        .unwrap();

    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();

    assert_eq!(
        recovered,
        [MoveRecovery::Completed(outcome(&dirs, &journal.token))]
    );
    assert_eq!(minutes(&dirs, &dirs.target).await, Some(90));
    assert_eq!(minutes(&dirs, &dirs.source).await, None);
}

/// 游玩记录没迁上（记录文件读不懂）：记跟进项，日志停在已提交，确认了也留着；记录文件好了之后下次启动再迁，迁完
/// 才算收拾完、删日志。
#[tokio::test]
async fn a_failed_play_record_move_stays_committed_and_is_retried() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let mut journal = dirs.journal(true);
    journal.stage = MoveStage::Committed;
    rename(&dirs.backups_in(&dirs.source), &journal.old_backups());
    rename(
        &dirs.instance_in(&dirs.source),
        &dirs.instance_in(&dirs.target),
    );
    move_journal::write(&dirs.data, &journal).await.unwrap();
    let book = dirs.data.join(crate::playtime::PLAYTIME_FILE);
    let good = std::fs::read(&book).unwrap();
    std::fs::write(&book, b"{ not json").unwrap();

    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();

    let [MoveRecovery::Completed(outcome)] = &recovered[..] else {
        panic!("{recovered:?}");
    };
    assert!(outcome.forget_source_refs);
    assert!(
        matches!(&outcome.follow_ups[..], [MoveFollowUp::PlayRecords(_)]),
        "{:?}",
        outcome.follow_ups
    );
    let left = move_journal::read(&dirs.data, &journal.token)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (left.stage, left.records_moved),
        (MoveStage::Committed, false)
    );
    dirs.petalfall()
        .confirm_instance_move(&journal.token)
        .await
        .unwrap();
    assert_eq!(journals(&dirs), [journal_file(&journal.token)]);

    std::fs::write(&book, good).unwrap();
    let again = dirs.petalfall().recover_instance_moves().await.unwrap();

    assert_eq!(
        again,
        [MoveRecovery::Settled {
            id: ID.to_owned(),
            source_game_dir: dirs.source.clone(),
            target_game_dir: dirs.target.clone(),
        }]
    );
    assert!(journals(&dirs).is_empty());
    assert_eq!(minutes(&dirs, &dirs.target).await, Some(60));
    assert_eq!(minutes(&dirs, &dirs.source).await, None);
}

/// 目标那本账里有已经不在的同名实例留下的时长：提交前丢掉，移过去的实例只带着自己的时长。
#[tokio::test]
async fn stale_time_under_the_same_name_in_the_target_is_dropped_before_the_commit() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let now = move_journal::now_millis().unwrap();
    crate::playtime::record_play(&dirs.data, &dirs.target, ID, now - 4 * HOUR, now - 3 * HOUR)
        .await
        .unwrap();
    assert_eq!(minutes(&dirs, &dirs.target).await, Some(60));
    let ours = dirs.petalfall().play_summaries().await.unwrap()[ID].last_played_at;

    let moved = dirs
        .petalfall()
        .move_instance_files(&dirs.request(), None)
        .await
        .unwrap();

    assert_eq!(moved, outcome(&dirs, &moved.token));
    assert_eq!(minutes(&dirs, &dirs.target).await, Some(60));
    assert_eq!(minutes(&dirs, &dirs.source).await, None);
    // 留下的是移过去的那一局，不是旧的那一局（三小时前就结束了）。
    let summaries = dirs.facade(&dirs.target).play_summaries().await.unwrap();
    assert_eq!(summaries[ID].last_played_at, ours);
    assert_ne!(ours, now - 3 * HOUR);
}

/// 目标的依赖版本记录里留着同名的陈旧记录（那边以前有个同名的依赖版本）：收尾时去掉，否则移过去的实例会被当成
/// 依赖版本藏起来。别的记录不动。
#[tokio::test]
async fn a_stale_base_record_under_the_same_name_in_the_target_is_dropped() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    record_base_versions_in(&dirs.target, &[ID.to_owned(), "别人的".to_owned()])
        .await
        .unwrap();

    let moved = dirs
        .petalfall()
        .move_instance_files(&dirs.request(), None)
        .await
        .unwrap();

    assert_eq!(moved, outcome(&dirs, &moved.token));
    assert_eq!(
        base_record(&dirs.target),
        Some(json!({"versions": ["别人的", BASE]}))
    );
}

/// 目标的依赖版本记录改不了（记录文件的位置被一个同名目录占着）：实例、备份与游玩记录照常补完，跟进项里带着这
/// 一项、原因写明记录文件；日志停在已提交。确认之后再收尾仍改不了时，留着日志、原因里说是依赖版本记录；能改了
/// 就去掉陈旧的同名记录，收尾完成、删掉日志。
#[tokio::test]
async fn a_base_record_that_cannot_be_updated_is_reported_and_retried() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let mut journal = dirs.journal(true);
    journal.stage = MoveStage::Committed;
    rename(&dirs.backups_in(&dirs.source), &journal.old_backups());
    rename(
        &dirs.instance_in(&dirs.source),
        &dirs.instance_in(&dirs.target),
    );
    move_journal::write(&dirs.data, &journal).await.unwrap();
    let record = at(&dirs.target, ".petalfall/base-versions.json");
    std::fs::create_dir_all(&record).unwrap();

    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();

    let [MoveRecovery::Completed(outcome)] = &recovered[..] else {
        panic!("{recovered:?}");
    };
    assert!(
        matches!(&outcome.follow_ups[..], [MoveFollowUp::BaseRecord(reason)]
                if reason.to_string().contains(&record.display().to_string())),
        "{:?}",
        outcome.follow_ups
    );
    assert_eq!(snapshot(&dirs.instance_in(&dirs.target)), instance);
    assert_eq!(snapshot(&dirs.backups_in(&dirs.target)), backups);
    assert_eq!(minutes(&dirs, &dirs.target).await, Some(60));
    assert_eq!(minutes(&dirs, &dirs.source).await, None);
    let left = move_journal::read(&dirs.data, &journal.token)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (left.stage, left.records_moved),
        (MoveStage::Committed, true)
    );

    dirs.petalfall()
        .confirm_instance_move(&journal.token)
        .await
        .unwrap();
    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();
    let [MoveRecovery::Deferred { id, reason }] = &recovered[..] else {
        panic!("{recovered:?}");
    };
    assert_eq!(id, ID);
    assert!(
        reason.contains("目标的依赖版本记录里还记着它")
            && reason.contains(&record.display().to_string()),
        "{reason}"
    );
    assert_eq!(journals(&dirs), [journal_file(&journal.token)]);

    std::fs::remove_dir(&record).unwrap();
    record_base_versions_in(&dirs.target, &[ID.to_owned(), "别人的".to_owned()])
        .await
        .unwrap();
    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();
    assert_eq!(
        recovered,
        [MoveRecovery::Settled {
            id: ID.to_owned(),
            source_game_dir: dirs.source.clone(),
            target_game_dir: dirs.target.clone(),
        }]
    );
    assert_eq!(
        base_record(&dirs.target),
        Some(json!({"versions": ["别人的"]}))
    );
    assert!(journals(&dirs).is_empty(), "{:?}", journals(&dirs));
}

/// 执行完日志留着、挡住同一个实例再移，等调用方确认；没确认就退出的，启动收尾再交出 Completed；确认后日志删掉，
/// 再收尾什么都没有。重复确认算成功，不像日志编号的确认报错。
#[tokio::test]
async fn the_journal_waits_for_the_callers_confirmation() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let elsewhere = dirs.tmp.path().join("别处").join(".minecraft");

    let moved = dirs
        .petalfall()
        .move_instance_files(&dirs.request(), None)
        .await
        .unwrap();

    assert_eq!(journals(&dirs), [journal_file(&moved.token)]);
    let from_target = dirs.facade(&dirs.target);
    let preview = from_target
        .preview_instance_move(ID, &elsewhere)
        .await
        .unwrap();
    assert_eq!(preview.blockers, [MoveBlocker::Pending]);

    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();
    assert_eq!(
        recovered,
        [MoveRecovery::Completed(outcome(&dirs, &moved.token))]
    );
    assert_eq!(minutes(&dirs, &dirs.target).await, Some(60));
    assert_eq!(journals(&dirs), [journal_file(&moved.token)]);

    dirs.petalfall()
        .confirm_instance_move(&moved.token)
        .await
        .unwrap();
    assert!(journals(&dirs).is_empty());
    assert!(
        dirs.petalfall()
            .recover_instance_moves()
            .await
            .unwrap()
            .is_empty()
    );
    let preview = from_target
        .preview_instance_move(ID, &elsewhere)
        .await
        .unwrap();
    assert!(preview.blockers.is_empty(), "{:?}", preview.blockers);
    dirs.petalfall()
        .confirm_instance_move(&moved.token)
        .await
        .unwrap();
    let err = dirs
        .petalfall()
        .confirm_instance_move(r"..\moves")
        .await
        .unwrap_err();
    assert!(
        matches!(&err, CoreError::Base(petalfall_base::Error::Io { source, .. })
                if source.kind() == std::io::ErrorKind::InvalidInput),
        "{err:?}"
    );
}

/// 暂存里的备份副本有并不过去的（清单外的文件）：原备份留在旧目录、记跟进项，日志停在已提交，确认了也留着。
#[tokio::test]
async fn backups_left_in_the_staging_keep_the_original_backups() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let mut journal = dirs.journal(false);
    journal.stage = MoveStage::Committed;
    journal.backups_staged = true;
    let staged_backups = journal.staged_backups().unwrap();
    copy_all(
        &dirs.instance_in(&dirs.source),
        &dirs.instance_in(&dirs.target),
    );
    write_version(&dirs.target, BASE, &base_json());
    copy_all(&dirs.backups_in(&dirs.source), &staged_backups);
    put(&staged_backups.join("w").join("stray.txt"), b"stray");
    rename(&dirs.instance_in(&dirs.source), &journal.old_instance());
    rename(&dirs.backups_in(&dirs.source), &journal.old_backups());
    // 目标里已有这个存档的备份目录：合并逐个挪 zip，清单外的文件挪不走。
    dirs.facade(&dirs.target)
        .backup_world(ID, "w", BackupKind::Manual, None)
        .await
        .unwrap();
    move_journal::write(&dirs.data, &journal).await.unwrap();

    let recovered = dirs.petalfall().recover_instance_moves().await.unwrap();

    let [MoveRecovery::Completed(outcome)] = &recovered[..] else {
        panic!("{recovered:?}");
    };
    assert!(
        matches!(&outcome.follow_ups[..], [MoveFollowUp::WorldBackups(
                MoveFollowUpReason::StagedBackupsNotMerged { staged, original, .. },
            )] if *staged == staged_backups && *original == journal.old_backups()),
        "{:?}",
        outcome.follow_ups
    );
    assert_eq!(snapshot(&journal.old_backups()), backups);
    assert_eq!(
        snapshot(&staged_backups).into_keys().collect::<Vec<_>>(),
        ["w/", "w/stray.txt"]
    );
    // 原件那边照常收拾：目标在，旧目录里的原件删掉。
    assert!(!journal.old_instance().exists());
    let left = move_journal::read(&dirs.data, &journal.token)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (left.stage, left.records_moved),
        (MoveStage::Committed, true)
    );
    dirs.petalfall()
        .confirm_instance_move(&journal.token)
        .await
        .unwrap();
    assert_eq!(journals(&dirs), [journal_file(&journal.token)]);
}

/// 跨卷提交到最后一步（暂存改名到目标）才失败：原备份与原件按相反的顺序改回原位，暂存与日志删掉。
#[tokio::test]
async fn a_cross_volume_commit_failing_at_the_last_rename_puts_both_back() {
    let dirs = Dirs::new();
    build_instance(&dirs).await;
    let instance = snapshot(&dirs.instance_in(&dirs.source));
    let backups = snapshot(&dirs.backups_in(&dirs.source));
    let squatter = dirs.instance_in(&dirs.target);
    let creator = squatter.clone();
    let env = with_fault(cross_volume(), move |path| {
        if in_staging(path) && path.ends_with("options.txt") {
            std::fs::create_dir_all(&creator)?;
        }
        Ok(())
    });

    let err = dirs
        .petalfall()
        .move_instance_files_with(&dirs.request(), None, &env)
        .await
        .unwrap_err();

    assert!(
        matches!(&err, CoreError::Base(petalfall_base::Error::Io { path, source })
                if *path == squatter && source.kind() == std::io::ErrorKind::AlreadyExists),
        "{err:?}"
    );
    assert_eq!(snapshot(&dirs.instance_in(&dirs.source)), instance);
    assert_eq!(snapshot(&dirs.backups_in(&dirs.source)), backups);
    assert!(squatter.is_dir() && snapshot(&squatter).is_empty());
    assert_no_moving_dir(&dirs.source);
    assert_no_moving_dir(&dirs.target);
    assert!(journals(&dirs).is_empty());
    assert_eq!(minutes(&dirs, &dirs.source).await, Some(60));
}

#[test]
fn the_verdict_never_drops_the_only_copy() {
    use MoveStage::{Committed, Committing, Copying, Settled};
    let disk = |source, target, old, staged| Disk {
        source,
        target,
        old,
        staged,
        target_root: true,
    };
    // 目标游戏目录本身不在：目标位置与暂存（在目标里）自然也不在。
    let no_target = |source, old| Disk {
        source,
        target: false,
        old,
        staged: false,
        target_root: false,
    };
    let only_staged = Verdict::Stuck("原位置和旧目录里都没有这个实例，只剩暂存里的副本");
    let target_gone = Verdict::Stuck("日志说已提交，可目标游戏目录已经不在了");
    let target_and_staged = Verdict::Stuck("日志说已提交，可目标里和暂存里都有这个实例");
    let cases = [
        // 同卷：一次改名，在目标且不在原位才算提交了。
        (
            Copying,
            true,
            disk(true, false, false, false),
            Verdict::Discard,
        ),
        (
            Committing,
            true,
            disk(false, true, false, false),
            Verdict::Finish,
        ),
        (
            Committing,
            true,
            disk(true, false, false, false),
            Verdict::Discard,
        ),
        // 两边都有：可能是改名后原目录里又建了同名新实例，回滚会把收起的备份交给它，不动。
        (
            Committing,
            true,
            disk(true, true, false, false),
            Verdict::Stuck("日志停在提交中，原位置和目标里都有这个实例"),
        ),
        (
            Committed,
            true,
            disk(false, true, false, false),
            Verdict::Finish,
        ),
        // 原目录里有了同名的新实例：目标里在就照常补完（收尾不碰原目录里按 id 的东西）；目标里不在，分不清是改名
        // 没落盘还是新实例，不动。
        (
            Committed,
            true,
            disk(true, true, false, false),
            Verdict::Finish,
        ),
        (
            Committed,
            true,
            disk(true, false, false, false),
            Verdict::Stuck("日志说已提交，可目标里没有这个实例，原位置却有"),
        ),
        (
            Settled,
            true,
            disk(true, false, false, false),
            Verdict::Finish,
        ),
        // 跨卷复制中：原件在原位，删暂存。
        (
            Copying,
            false,
            disk(true, false, false, true),
            Verdict::Discard,
        ),
        (
            Copying,
            false,
            disk(false, false, true, true),
            Verdict::RenameBack,
        ),
        (Copying, false, disk(false, false, false, true), only_staged),
        // 复制阶段的暂存没校验过：目标里有东西也不往前补完。
        (
            Copying,
            false,
            disk(true, true, false, true),
            Verdict::Discard,
        ),
        (Copying, false, disk(false, true, false, true), only_staged),
        // 跨卷提交中的各个时刻。
        (
            Committing,
            false,
            disk(true, false, false, true),
            Verdict::Discard,
        ),
        (
            Committing,
            false,
            disk(false, false, true, true),
            Verdict::RenameBack,
        ),
        (
            Committing,
            false,
            disk(false, true, true, false),
            Verdict::Finish,
        ),
        (
            Committing,
            false,
            disk(false, true, false, false),
            Verdict::Finish,
        ),
        (
            Committing,
            false,
            disk(false, false, false, true),
            Verdict::RollForward,
        ),
        (
            Committing,
            false,
            disk(false, true, true, true),
            Verdict::RenameBack,
        ),
        (
            Committing,
            false,
            disk(true, false, true, true),
            Verdict::Stuck("原位置和旧目录里都有这个实例"),
        ),
        (
            Committing,
            false,
            disk(false, true, false, true),
            only_staged,
        ),
        // 已提交。
        (
            Committed,
            false,
            disk(false, true, true, false),
            Verdict::Finish,
        ),
        (
            Settled,
            false,
            disk(false, true, false, false),
            Verdict::Finish,
        ),
        (
            Committed,
            false,
            disk(false, false, true, false),
            Verdict::Stuck("日志说已提交，可目标里没有这个实例，原件的旧目录还在"),
        ),
        (
            Committed,
            false,
            disk(true, true, false, false),
            Verdict::Finish,
        ),
        // 已提交、目标里没有、暂存里还有：第二步改名没落盘，往前补完；原件在不在旧目录、原目录里有没有同名的新
        // 实例都一样。
        (
            Committed,
            false,
            disk(false, false, false, true),
            Verdict::RollForward,
        ),
        (
            Settled,
            false,
            disk(false, false, false, true),
            Verdict::RollForward,
        ),
        (
            Committed,
            false,
            disk(false, false, true, true),
            Verdict::RollForward,
        ),
        (
            Committed,
            false,
            disk(true, false, false, true),
            Verdict::RollForward,
        ),
        // 已提交、目标里有、暂存里也还有：第二步改名没落盘，目标里那个是后来别人建的同名实例。补完会删掉旧目录里的
        // 原件与暂存里的副本，不动；原件在不在旧目录、原目录里有没有同名的新实例都一样。
        (
            Committed,
            false,
            disk(false, true, true, true),
            target_and_staged,
        ),
        (
            Committed,
            false,
            disk(false, true, false, true),
            target_and_staged,
        ),
        (
            Committed,
            false,
            disk(true, true, false, true),
            target_and_staged,
        ),
        (
            Committed,
            false,
            disk(true, true, true, true),
            target_and_staged,
        ),
        (
            Settled,
            false,
            disk(false, true, true, true),
            target_and_staged,
        ),
        (
            Settled,
            false,
            disk(false, true, false, true),
            target_and_staged,
        ),
        // 目标游戏目录整个不在：回滚照常，补完一律不做；只剩清理的照常清理。
        (Copying, false, no_target(true, false), Verdict::Discard),
        (
            Committing,
            false,
            no_target(false, true),
            Verdict::RenameBack,
        ),
        (Committing, true, no_target(true, false), Verdict::Discard),
        (Committed, true, no_target(false, false), target_gone),
        (Committed, false, no_target(false, false), target_gone),
        (Settled, true, no_target(false, false), Verdict::Finish),
        (Settled, false, no_target(false, false), Verdict::Finish),
    ];
    for (stage, same_volume, disk, expected) in cases {
        assert_eq!(
            judge(stage, same_volume, disk),
            expected,
            "{stage:?} same_volume={same_volume} {disk:?}"
        );
    }
}

#[test]
fn lexical_keys_ignore_case_separators_dots_and_trailing_slashes() {
    assert_eq!(
        lexical_key(Path::new(r"E:\Games\.minecraft\")),
        lexical_key(Path::new("e:/games/./x/../.minecraft"))
    );
    assert!(is_within(
        Path::new("E:/Games/.minecraft/versions/Pack/sub"),
        Path::new(r"e:\games\.minecraft\versions\pack")
    ));
    assert!(!is_within(
        Path::new("E:/Games/.minecraft/versions/Pack2"),
        Path::new("E:/Games/.minecraft/versions/Pack")
    ));
}

// ---- 目标游戏目录的数据格式记号 ----

use crate::data_format::testing::{GuardFixture, LookFn, with_fixture};
use crate::data_format::{DirLook, STAMP_FILE};
use petalfall_instance::PETALFALL_META_DIR;
use petalfall_release::data_format::{StampFile, StampRead, parse_stamp};

/// 测试里当作这一版的数据格式号：号为 1 时一个记号都不写，看不出写没写。
const OWN: u32 = 2;
/// 比 [`OWN`] 新的记号与写下它的版本。
const NEWER_STAMP: &str = r#"{"data_format":3,"written_by":"1.1.0-dev.57"}"#;
const NEWER_WRITER: &str = "1.1.0-dev.57";
const UNREADABLE_STAMP: &str = r#"{"data_format":"3"}"#;

fn own() -> GuardFixture {
    GuardFixture {
        own: OWN,
        look: None,
    }
}

fn stamp_file(game_dir: &Path) -> PathBuf {
    game_dir.join(PETALFALL_META_DIR).join(STAMP_FILE)
}

fn unreadable_reason() -> StampProblem {
    match parse_stamp(StampFile::Contents(UNREADABLE_STAMP.as_bytes())) {
        StampRead::Unreadable { reason } => reason,
        other => panic!("夹具应当读不懂，实际是 {other:?}"),
    }
}

/// 目录下每个文件的修改时间，键是以 `/` 分隔的相对路径。
fn mtimes(dir: &Path) -> BTreeMap<String, SystemTime> {
    fn visit(root: &Path, dir: &Path, out: &mut BTreeMap<String, SystemTime>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                visit(root, &path, out);
            } else {
                let key = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(key, std::fs::metadata(&path).unwrap().modified().unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    visit(dir, dir, &mut out);
    out
}

/// 目标的记号比这一版新、读不懂：预检照常给出结果，两种情况各列为一个拦截项，不写盘；执行时被同一个拦截项挡下，
/// 原件的字节与修改时间都不变，不留日志。
#[tokio::test]
async fn a_newer_or_unreadable_target_is_a_blocker_and_nothing_moves() {
    for stamp in [NEWER_STAMP, UNREADABLE_STAMP] {
        let dirs = Dirs::new();
        build_instance(&dirs).await;
        put(&stamp_file(&dirs.target), stamp.as_bytes());
        let expected = if stamp == NEWER_STAMP {
            MoveBlocker::DataTooNew {
                path: dirs.target.clone(),
                found: 3,
                supported: OWN,
                written_by: Some(NEWER_WRITER.to_owned()),
            }
        } else {
            MoveBlocker::DataFormatUnreadable {
                path: dirs.target.clone(),
                reason: unreadable_reason(),
            }
        };
        let instance = snapshot(&dirs.instance_in(&dirs.source));
        let backups = snapshot(&dirs.backups_in(&dirs.source));
        let instance_times = mtimes(&dirs.instance_in(&dirs.source));
        let target = snapshot(&dirs.target);

        let preview = with_fixture(
            own(),
            dirs.petalfall().preview_instance_move(ID, &dirs.target),
        )
        .await
        .unwrap();
        assert_eq!(
            preview.blockers,
            std::slice::from_ref(&expected),
            "记号 {stamp}"
        );
        assert_eq!(snapshot(&dirs.target), target, "预检不写盘");

        let err = with_fixture(
            own(),
            dirs.petalfall().move_instance_files(&dirs.request(), None),
        )
        .await
        .unwrap_err();
        assert!(
            matches!(&err, CoreError::InstanceMoveBlocked { id, blocker } if id == ID && *blocker == expected),
            "记号 {stamp}：{err:?}"
        );
        assert!(!err.to_string().contains(NEWER_WRITER), "{err}");
        assert_untouched(&dirs, &instance, &backups).await;
        assert_eq!(mtimes(&dirs.instance_in(&dirs.source)), instance_times);
        assert_eq!(snapshot(&dirs.target), target);
    }
}

/// 预检放行之后、写日志之前，目标被更新的落樱用过或记号坏了：执行在建好 `versions/` 之后以「使用」方式核对时
/// 拒绝，原件的字节与修改时间都不变，不留日志。
#[tokio::test]
async fn a_target_refused_after_the_preview_stops_the_move_before_the_journal() {
    for later in [NEWER_STAMP, UNREADABLE_STAMP] {
        let dirs = Dirs::new();
        build_instance(&dirs).await;
        let instance = snapshot(&dirs.instance_in(&dirs.source));
        let backups = snapshot(&dirs.backups_in(&dirs.source));
        let instance_times = mtimes(&dirs.instance_in(&dirs.source));
        let checks = Arc::new(AtomicUsize::new(0));
        let look: LookFn = {
            let (checks, target) = (checks.clone(), dirs.target.clone());
            Arc::new(move |dir: &Path| {
                // 目标第一次（预检）还没有记号，第二次（执行）读到 `later`；别的目录一律没有记号。
                let read = if dir == target && checks.fetch_add(1, Ordering::SeqCst) > 0 {
                    parse_stamp(StampFile::Contents(later.as_bytes()))
                } else {
                    parse_stamp(StampFile::Missing)
                };
                Box::pin(async move { DirLook::Stamp(read) })
            })
        };
        let fixture = GuardFixture {
            own: OWN,
            look: Some(look),
        };

        let err = with_fixture(
            fixture,
            dirs.petalfall().move_instance_files(&dirs.request(), None),
        )
        .await
        .unwrap_err();

        match err {
            CoreError::GameDirDataTooNew {
                path,
                found,
                supported,
                written_by,
            } if later == NEWER_STAMP => {
                assert_eq!(path, dirs.target);
                assert_eq!((found, supported), (3, OWN));
                assert_eq!(written_by.as_deref(), Some(NEWER_WRITER));
            }
            CoreError::DataFormatUnreadable { path, reason } if later == UNREADABLE_STAMP => {
                assert_eq!(path, dirs.target);
                assert_eq!(reason, unreadable_reason());
            }
            other => panic!("记号 {later} 应拒绝移动，实际是 {other:?}"),
        }
        assert_eq!(checks.load(Ordering::SeqCst), 2, "预检一次、执行一次");
        assert_untouched(&dirs, &instance, &backups).await;
        assert_eq!(mtimes(&dirs.instance_in(&dirs.source)), instance_times);
        assert!(!dirs.target.join("libraries").exists(), "拒绝时还没补依赖");
    }
}

/// 目标原本不在、在而没有记号：移动成功后目标有记号，号是这一版的号。记号已经等于这一版时原样不动。
#[tokio::test]
async fn a_moved_into_target_carries_the_stamp() {
    let equal = r#"{"data_format":2,"written_by":"1.0.0"}"#;
    for existing in [None, Some(None), Some(Some(equal))] {
        let dirs = Dirs::new();
        build_instance(&dirs).await;
        match existing {
            None => {}
            Some(None) => std::fs::create_dir_all(&dirs.target).unwrap(),
            Some(Some(stamp)) => put(&stamp_file(&dirs.target), stamp.as_bytes()),
        }

        let moved = with_fixture(
            own(),
            dirs.petalfall().move_instance_files(&dirs.request(), None),
        )
        .await
        .unwrap();

        assert_eq!(moved, outcome(&dirs, &moved.token), "目标 {existing:?}");
        assert!(dirs.instance_in(&dirs.target).is_dir());
        let expected = match existing {
            Some(Some(stamp)) => stamp,
            _ => r#"{"data_format":2}"#,
        };
        assert_eq!(
            std::fs::read_to_string(stamp_file(&dirs.target)).unwrap(),
            expected,
            "目标 {existing:?}"
        );
    }
}

use crate::instances::tests::disk_state;

/// 源目录（当前游戏目录）被更新的落樱用过、记号读不懂：预检与执行（任务中心重试走的也是执行）都整次报错，不当作
/// 拦截项；数据目录、源与目标里的文件内容与修改时间都不变，没有多出文件，不留日志。
#[tokio::test]
async fn a_newer_or_unreadable_source_refuses_the_whole_move() {
    for stamp in [NEWER_STAMP, UNREADABLE_STAMP] {
        let dirs = Dirs::new();
        build_instance(&dirs).await;
        put(&stamp_file(&dirs.source), stamp.as_bytes());
        let before = disk_state(dirs.tmp.path());
        let check = |err: CoreError, call: &str| match err {
            CoreError::GameDirDataTooNew {
                path,
                found,
                supported,
                written_by,
            } if stamp == NEWER_STAMP => {
                assert_eq!(path, dirs.source, "{call}");
                assert_eq!((found, supported), (3, OWN), "{call}");
                assert_eq!(written_by.as_deref(), Some(NEWER_WRITER), "{call}");
            }
            CoreError::DataFormatUnreadable { path, reason } if stamp == UNREADABLE_STAMP => {
                assert_eq!(path, dirs.source, "{call}");
                assert_eq!(reason, unreadable_reason(), "{call}");
            }
            other => panic!("记号 {stamp} 应拒绝{call}，实际是 {other:?}"),
        };

        let err = with_fixture(
            own(),
            dirs.petalfall().preview_instance_move(ID, &dirs.target),
        )
        .await
        .unwrap_err();
        check(err, "预检");
        let err = with_fixture(
            own(),
            dirs.petalfall().move_instance_files(&dirs.request(), None),
        )
        .await
        .unwrap_err();
        check(err, "移动");

        assert_eq!(disk_state(dirs.tmp.path()), before, "记号 {stamp}");
        assert!(journals(&dirs).is_empty(), "{:?}", journals(&dirs));
    }
}
