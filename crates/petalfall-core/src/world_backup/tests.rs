use super::*;
use crate::instances::tests::{petalfall_at, vanilla_json, write_version};
use std::io::Write;
use std::sync::{Arc, Mutex};

/// 一份最小的 level.dat：根复合标签里的 `Data.LevelName`，gzip 压缩。
fn level_dat(name: &str) -> Vec<u8> {
    let mut raw = vec![10, 0, 0, 10];
    raw.extend(4u16.to_be_bytes());
    raw.extend(b"Data");
    raw.push(8);
    raw.extend(9u16.to_be_bytes());
    raw.extend(b"LevelName");
    raw.extend((name.len() as u16).to_be_bytes());
    raw.extend(name.as_bytes());
    raw.extend([0, 0]);
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&raw).unwrap();
    gz.finish().unwrap()
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// 隔离的实例（快照版默认隔离），返回它的 saves 目录。
fn isolated(petalfall: &Petalfall, id: &str) -> PathBuf {
    let dir = write_version(
        petalfall.game_dir(),
        id,
        &format!(r#"{{"id":"{id}","type":"snapshot","mainClass":"m"}}"#),
    );
    dir.join("saves")
}

/// 不隔离的原版正式版实例，返回共用的 saves 目录。
fn shared(petalfall: &Petalfall, id: &str) -> PathBuf {
    write_version(petalfall.game_dir(), id, &vanilla_json(id));
    petalfall.game_dir().join("saves")
}

fn world(saves: &Path, name: &str, level_name: &str) -> PathBuf {
    let dir = saves.join(name);
    write(&dir.join("level.dat"), &level_dat(level_name));
    write(&dir.join("region").join("r.0.0.mca"), b"region-bytes");
    write(&dir.join("session.lock"), "\u{2603}".as_bytes());
    dir
}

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

fn zip_names(zip: &Path) -> Vec<String> {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(zip).unwrap()).unwrap();
    let mut names: Vec<String> = (0..archive.len())
        .map(|i| archive.by_index(i).unwrap().name().unwrap().into_owned())
        .collect();
    names.sort();
    names
}

fn backups_root(petalfall: &Petalfall) -> PathBuf {
    petalfall
        .game_dir()
        .join(petalfall_instance::PETALFALL_META_DIR)
        .join("backups")
}

fn zips_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".zip"))
        .collect();
    names.sort();
    names
}

/// 记下处置的路径并把它挪进 `trash`（测试里不往开发者的回收站里塞东西）。
#[derive(Clone)]
struct RecordingDisposer {
    trash: PathBuf,
    seen: Arc<Mutex<Vec<PathBuf>>>,
}

impl RecordingDisposer {
    fn new(trash: PathBuf) -> Self {
        std::fs::create_dir_all(&trash).unwrap();
        Self {
            trash,
            seen: Arc::default(),
        }
    }
    fn seen(&self) -> Vec<PathBuf> {
        self.seen.lock().unwrap().clone()
    }
}

impl Disposer for RecordingDisposer {
    fn dispose(&self, path: &Path) -> petalfall_instance::Result<()> {
        self.seen.lock().unwrap().push(path.to_path_buf());
        std::fs::rename(path, self.trash.join(path.file_name().unwrap())).unwrap();
        Ok(())
    }
}

fn drain(rx: &mut tokio::sync::mpsc::UnboundedReceiver<CoreEvent>) -> Vec<CoreEvent> {
    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    events
}

fn stages(events: &[CoreEvent]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|e| match e {
            CoreEvent::Stage(s) => Some(s.as_str()),
            _ => None,
        })
        .collect()
}

fn last_download(events: &[CoreEvent]) -> DownloadProgress {
    events
        .iter()
        .rev()
        .find_map(|e| match e {
            CoreEvent::Download(p) => Some(*p),
            _ => None,
        })
        .expect("至少应有一条字节进度")
}

#[tokio::test]
async fn backup_of_an_isolated_world_is_packed_indexed_and_reported() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "生存");
    world(&saves, "新的世界", "周末生存");
    assert_eq!(
        petalfall.world_scope("生存").await.unwrap(),
        WorldScope::Instance("生存".into())
    );

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let outcome = petalfall
        .backup_world("生存", "新的世界", BackupKind::Manual, Some(&tx))
        .await
        .unwrap();
    let dir = backups_root(&petalfall)
        .join("instances")
        .join("生存")
        .join("新的世界");
    let backup = &outcome.backup;
    assert_eq!(backup.kind, BackupKind::Manual);
    assert_eq!(backup.file, format!("{}-manual.zip", backup.created_at));
    assert_eq!(backup.level_name.as_deref(), Some("周末生存"));
    assert_eq!(
        backup.size_bytes,
        std::fs::metadata(dir.join(&backup.file)).unwrap().len()
    );
    assert_eq!(outcome.pruned, 0);
    assert_eq!(
        zip_names(&dir.join(&backup.file)),
        vec![
            "新的世界/",
            "新的世界/level.dat",
            "新的世界/region/",
            "新的世界/region/r.0.0.mca",
        ]
    );
    let index = read_backup_index(&dir).await.unwrap();
    assert_eq!(index.entries.len(), 1);
    assert_eq!(WorldBackup::from(index.entries[0].clone()), *backup);

    let events = drain(&mut rx);
    assert_eq!(stages(&events), vec!["正在打包「新的世界」"]);
    let last = last_download(&events);
    let level_len = level_dat("周末生存").len() as u64;
    assert_eq!((last.total, last.finished), (2, 2));
    assert_eq!(last.bytes, level_len + 12);
    assert_eq!(last.transferred, 0, "备份只碰本机文件，没有网络传输");
    assert_eq!(last.total_bytes, Some(level_len + 12));
}

#[tokio::test]
async fn worlds_of_unisolated_instances_share_one_scope() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let saves = shared(&petalfall, "1.21.1");
    shared(&petalfall, "1.20.1");
    world(&saves, "共用", "共用");
    assert_eq!(
        petalfall.world_scope("1.21.1").await.unwrap(),
        WorldScope::Shared
    );
    petalfall
        .backup_world("1.21.1", "共用", BackupKind::Manual, None)
        .await
        .unwrap();
    // 另一个不隔离的实例看到的是同一份备份。
    let list = petalfall
        .list_world_backups("1.20.1", "共用")
        .await
        .unwrap();
    assert_eq!(list.scope, WorldScope::Shared);
    assert_eq!(
        list.dir,
        backups_root(&petalfall).join("shared").join("共用")
    );
    assert_eq!(list.backups.len(), 1);
}

#[tokio::test]
async fn unsafe_or_missing_worlds_are_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    isolated(&petalfall, "a");
    for bad in ["..", "a/b", "", ".hidden", "C:x"] {
        let err = petalfall
            .backup_world("a", bad, BackupKind::Manual, None)
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                CoreError::Instance(InstanceError::InvalidBackupArgument { field: "world", .. })
            ),
            "{bad:?}: {err:?}"
        );
    }
    let err = petalfall
        .backup_world("a", "不存在", BackupKind::Manual, None)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, CoreError::WorldNotFound { version_id, world } if version_id == "a" && world == "不存在"),
        "{err:?}"
    );
    assert!(!backups_root(&petalfall).exists(), "参数不对时不碰盘");
}

#[tokio::test]
async fn sixth_auto_backup_evicts_the_oldest_auto_and_manuals_stay() {
    let tmp = tempfile::tempdir().unwrap();
    let mut petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "a");
    world(&saves, "w", "w");
    let backup = |petalfall: Petalfall, kind| async move {
        petalfall.backup_world("a", "w", kind, None).await.unwrap()
    };
    let manual = backup(petalfall.clone(), BackupKind::Manual).await;
    let mut autos = Vec::new();
    for _ in 0..5 {
        let outcome = backup(petalfall.clone(), BackupKind::Auto).await;
        assert_eq!(outcome.pruned, 0);
        autos.push(outcome.backup.file);
    }
    let manual2 = backup(petalfall.clone(), BackupKind::Manual).await;
    let sixth = backup(petalfall.clone(), BackupKind::Auto).await;
    assert_eq!(sixth.pruned, 1);

    let dir = backups_root(&petalfall)
        .join("instances")
        .join("a")
        .join("w");
    let mut expected: Vec<String> = autos[1..].to_vec();
    expected.extend([
        manual.backup.file.clone(),
        manual2.backup.file.clone(),
        sixth.backup.file.clone(),
    ]);
    expected.sort();
    assert_eq!(
        zips_in(&dir),
        expected,
        "最旧的自动备份 {} 应被删",
        autos[0]
    );
    let index = read_backup_index(&dir).await.unwrap();
    assert_eq!(index.entries.len(), 7);
    assert!(index.find(&autos[0]).is_none());
    let kinds = |kind| index.entries.iter().filter(|e| e.kind == kind).count();
    assert_eq!((kinds(BackupKind::Auto), kinds(BackupKind::Manual)), (5, 2));

    // 每个存档只留 1 份：一次清掉 5 份旧的自动备份，手动备份一份不少。
    petalfall.set_world_backup(WorldBackupSettings {
        auto: true,
        keep_per_world: 1,
        max_total_gb: 20,
    });
    let last = backup(petalfall.clone(), BackupKind::Auto).await;
    assert_eq!(last.pruned, 5);
    let mut left = vec![
        manual.backup.file,
        manual2.backup.file,
        last.backup.file.clone(),
    ];
    left.sort();
    assert_eq!(zips_in(&dir), left);
}

#[test]
fn total_cap_is_converted_from_gigabytes() {
    let policy = |gb| {
        retention(WorldBackupSettings {
            auto: true,
            keep_per_world: 3,
            max_total_gb: gb,
        })
    };
    assert_eq!(
        policy(1),
        RetentionPolicy {
            keep_per_world: 3,
            max_total_bytes: 1_073_741_824,
        }
    );
    assert_eq!(policy(1000).max_total_bytes, 1000 * 1_073_741_824);
    assert_eq!(
        retention(WorldBackupSettings::default()).max_total_bytes,
        20 * GIB
    );
}

#[tokio::test]
async fn list_is_newest_first_and_survives_the_world_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "a");
    let dir = world(&saves, "w", "w");
    let first = petalfall
        .backup_world("a", "w", BackupKind::Auto, None)
        .await
        .unwrap();
    let second = petalfall
        .backup_world("a", "w", BackupKind::Manual, None)
        .await
        .unwrap();
    std::fs::remove_dir_all(&dir).unwrap();

    let list = petalfall.list_world_backups("a", "w").await.unwrap();
    assert_eq!(list.world, "w");
    assert_eq!(
        list.backups,
        vec![second.backup.clone(), first.backup.clone()]
    );
    assert_eq!(
        list.total_bytes,
        first.backup.size_bytes + second.backup.size_bytes
    );
    assert!(
        petalfall
            .list_world_backups("a", "从没备份过")
            .await
            .unwrap()
            .backups
            .is_empty()
    );
}

#[tokio::test]
async fn restore_brings_the_backup_back_and_recycles_the_current_world() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "a");
    let dir = world(&saves, "w", "备份时");
    let mut at_backup = snapshot(&dir);
    at_backup.remove("session.lock");
    let backup = petalfall
        .backup_world("a", "w", BackupKind::Manual, None)
        .await
        .unwrap()
        .backup;

    // 之后又玩了一阵：区域文件变了，多了一个文件。
    write(&dir.join("region").join("r.0.0.mca"), b"changed");
    write(&dir.join("region").join("r.1.0.mca"), b"new");
    write(&dir.join("level.dat"), &level_dat("现在的"));
    let current = snapshot(&dir);

    let disposer = RecordingDisposer::new(tmp.path().join("trash"));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let outcome = petalfall
        .restore_world_backup("a", "w", &backup.file, disposer.clone(), Some(&tx))
        .await
        .unwrap();
    assert_eq!(
        outcome,
        RestoreOutcome {
            world: "w".into(),
            previous_in_recycle_bin: true,
        }
    );
    assert_eq!(disposer.seen(), vec![dir.clone()]);
    assert_eq!(snapshot(&dir), at_backup);
    assert_eq!(snapshot(&tmp.path().join("trash").join("w")), current);
    assert_eq!(
        parse_level_name(&std::fs::read(dir.join("level.dat")).unwrap()).as_deref(),
        Some("备份时")
    );
    assert!(!saves.join(format!("w{RESTORE_SUFFIX}")).exists());
    let events = drain(&mut rx);
    assert_eq!(
        stages(&events),
        vec!["正在校验备份", "正在解压备份", "正在将当前存档移至回收站"]
    );
    let last = last_download(&events);
    assert_eq!((last.total, last.finished), (2, 2));
}

#[tokio::test]
async fn restoring_an_unknown_or_vanished_backup_is_not_found() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "a");
    let dir = world(&saves, "w", "w");
    let before = snapshot(&dir);
    let disposer = RecordingDisposer::new(tmp.path().join("trash"));
    let err = petalfall
        .restore_world_backup("a", "w", "1-auto.zip", disposer.clone(), None)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, CoreError::WorldBackupNotFound { version_id, world, file }
            if version_id == "a" && world == "w" && file == "1-auto.zip"),
        "{err:?}"
    );

    let backup = petalfall
        .backup_world("a", "w", BackupKind::Auto, None)
        .await
        .unwrap()
        .backup;
    let zip = backups_root(&petalfall)
        .join("instances")
        .join("a")
        .join("w")
        .join(&backup.file);
    std::fs::remove_file(&zip).unwrap();
    let err = petalfall
        .restore_world_backup("a", "w", &backup.file, disposer.clone(), None)
        .await
        .unwrap_err();
    assert!(
        matches!(err, CoreError::WorldBackupNotFound { .. }),
        "{err:?}"
    );

    // 文件名本身不安全的直接按参数错误拒绝。
    let err = petalfall
        .restore_world_backup("a", "w", "../../x.zip", disposer.clone(), None)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            CoreError::Instance(InstanceError::InvalidBackupArgument { field: "file", .. })
        ),
        "{err:?}"
    );
    assert!(disposer.seen().is_empty());
    assert_eq!(snapshot(&dir), before);
}

#[tokio::test]
async fn tampered_backup_with_parent_traversal_leaves_the_world_byte_for_byte() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "a");
    let dir = world(&saves, "w", "w");
    let backup = petalfall
        .backup_world("a", "w", BackupKind::Auto, None)
        .await
        .unwrap()
        .backup;
    let zip = backups_root(&petalfall)
        .join("instances")
        .join("a")
        .join("w")
        .join(&backup.file);
    let mut writer = zip::ZipWriter::new(std::fs::File::create(&zip).unwrap());
    let options = zip::write::SimpleFileOptions::default();
    writer.start_file("w/level.dat", options).unwrap();
    writer.write_all(&level_dat("w")).unwrap();
    writer.start_file("../escaped.txt", options).unwrap();
    writer.write_all(b"evil").unwrap();
    writer.finish().unwrap();
    let before = snapshot(&dir);

    let disposer = RecordingDisposer::new(tmp.path().join("trash"));
    let err = petalfall
        .restore_world_backup("a", "w", &backup.file, disposer.clone(), None)
        .await
        .unwrap_err();
    match err {
        CoreError::Instance(InstanceError::BackupEntryUnsafe { entry, reason, .. }) => {
            assert_eq!(entry, "../escaped.txt");
            assert_eq!(reason, "parent_traversal");
        }
        other => panic!("应拒绝越界条目，实际：{other:?}"),
    }
    assert!(disposer.seen().is_empty());
    assert_eq!(snapshot(&dir), before);
    assert!(!saves.join("escaped.txt").exists());
    assert!(!saves.join(format!("w{RESTORE_SUFFIX}")).exists());
}

#[tokio::test]
async fn cancelled_restore_leaves_the_world_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "a");
    let dir = world(&saves, "w", "w");
    let backup = petalfall
        .backup_world("a", "w", BackupKind::Auto, None)
        .await
        .unwrap()
        .backup;
    write(&dir.join("region").join("r.0.0.mca"), b"changed");
    let before = snapshot(&dir);

    let token = CancellationToken::new();
    token.cancel();
    let disposer = RecordingDisposer::new(tmp.path().join("trash"));
    let err = petalfall
        .clone()
        .with_cancel(token)
        .restore_world_backup("a", "w", &backup.file, disposer.clone(), None)
        .await
        .unwrap_err();
    assert!(err.is_cancelled(), "{err:?}");
    assert!(disposer.seen().is_empty());
    assert_eq!(snapshot(&dir), before);
}

/// 时钟暂停：取消后还剩多少时限只看定时器先后，机器满载不会把排队的调度算进去。
#[tokio::test(start_paused = true)]
async fn waiting_for_a_busy_world_responds_to_cancellation() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "a");
    world(&saves, "w", "w");
    let backup_dir = backups_root(&petalfall)
        .join("instances")
        .join("a")
        .join("w");
    // 另一个操作正占着这个存档。
    let held = acquire(&WORLD_LOCKS, &backup_dir, None).await.unwrap();

    let token = CancellationToken::new();
    let snapshot = petalfall.clone().with_cancel(token.clone());
    let waiting = tokio::spawn(async move {
        snapshot
            .backup_world("a", "w", BackupKind::Manual, None)
            .await
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!waiting.is_finished(), "锁被占着时应排队");
    token.cancel();
    let err = tokio::time::timeout(Duration::from_secs(1), waiting)
        .await
        .expect("取消后 1 秒内返回")
        .unwrap()
        .unwrap_err();
    assert!(err.is_cancelled(), "{err:?}");
    drop(held);
    assert!(!backup_dir.exists(), "取消在打包之前，不应留下任何东西");
}

#[tokio::test]
async fn delete_recycles_the_zip_and_drops_it_from_the_index() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "a");
    world(&saves, "w", "w");
    let keep = petalfall
        .backup_world("a", "w", BackupKind::Manual, None)
        .await
        .unwrap()
        .backup;
    let gone = petalfall
        .backup_world("a", "w", BackupKind::Auto, None)
        .await
        .unwrap()
        .backup;
    let dir = backups_root(&petalfall)
        .join("instances")
        .join("a")
        .join("w");

    let disposer = RecordingDisposer::new(tmp.path().join("trash"));
    petalfall
        .delete_world_backup("a", "w", &gone.file, disposer.clone())
        .await
        .unwrap();
    assert_eq!(disposer.seen(), vec![dir.join(&gone.file)]);
    assert_eq!(zips_in(&dir), vec![keep.file.clone()]);
    let list = petalfall.list_world_backups("a", "w").await.unwrap();
    assert_eq!(list.backups, vec![keep]);

    let err = petalfall
        .delete_world_backup("a", "w", &gone.file, disposer.clone())
        .await
        .unwrap_err();
    assert!(
        matches!(err, CoreError::WorldBackupNotFound { .. }),
        "{err:?}"
    );
    assert_eq!(disposer.seen().len(), 1);
}

/// 处置完 zip 后停住，等测试放行：正好卡在删除动完盘、写回清单之前。
#[derive(Clone)]
struct PausingDisposer {
    inner: RecordingDisposer,
    disposed: Arc<tokio::sync::Notify>,
    resume: Arc<std::sync::Barrier>,
}

impl PausingDisposer {
    fn new(trash: PathBuf) -> Self {
        Self {
            inner: RecordingDisposer::new(trash),
            disposed: Arc::default(),
            resume: Arc::new(std::sync::Barrier::new(2)),
        }
    }

    /// 放行停在处置之后的那个线程。只在 `disposed` 响过之后调，对方已经到了屏障跟前，不会久等。
    fn resume(&self) {
        self.resume.wait();
    }
}

impl Disposer for PausingDisposer {
    fn dispose(&self, path: &Path) -> petalfall_instance::Result<()> {
        self.inner.dispose(path)?;
        self.disposed.notify_one();
        self.resume.wait();
        Ok(())
    }
}

/// 改名赶在删除写回清单之前到来：改名不占存档锁，只有备份根锁能让它等。等不住时旧名下会长出一份空清单，
/// 新名下的清单还留着已经进回收站的那份。
#[tokio::test]
async fn rename_waits_for_a_delete_in_progress() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "旧名");
    world(&saves, "w", "w");
    let keep = petalfall
        .backup_world("旧名", "w", BackupKind::Manual, None)
        .await
        .unwrap()
        .backup;
    let gone = petalfall
        .backup_world("旧名", "w", BackupKind::Auto, None)
        .await
        .unwrap()
        .backup;

    let disposer = PausingDisposer::new(tmp.path().join("trash"));
    let deleting = tokio::spawn({
        let (petalfall, file, disposer) = (petalfall.clone(), gone.file.clone(), disposer.clone());
        async move {
            petalfall
                .delete_world_backup("旧名", "w", &file, disposer)
                .await
        }
    });
    disposer.disposed.notified().await;

    let renaming = tokio::spawn({
        let petalfall = petalfall.clone();
        async move { petalfall.rename_world_backups("旧名", "新名").await }
    });
    // 留够改名跑完的时间：它要是不用等，这段时间里已经把目录搬走了。
    tokio::time::sleep(Duration::from_millis(200)).await;
    disposer.resume();
    deleting.await.unwrap().unwrap();
    renaming.await.unwrap().unwrap();

    assert!(
        !petalfall.instance_backups_dir("旧名").unwrap().exists(),
        "旧名下不应重建备份目录"
    );
    let dir = petalfall.instance_backups_dir("新名").unwrap().join("w");
    assert_eq!(zips_in(&dir), vec![keep.file.clone()]);
    let index = read_backup_index(&dir).await.unwrap();
    let listed: Vec<&str> = index.entries.iter().map(|e| e.file.as_str()).collect();
    assert_eq!(listed, vec![keep.file.as_str()]);
}

/// 改名进行中来的删除：拿到备份根锁之前什么都不碰；排到时备份已经搬走，按备份不在报错，旧名下不写东西，
/// 搬走的备份在新名下原样留着。
#[tokio::test]
async fn delete_during_a_rename_leaves_the_moved_backups_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "旧名");
    world(&saves, "w", "w");
    let backup = petalfall
        .backup_world("旧名", "w", BackupKind::Manual, None)
        .await
        .unwrap()
        .backup;
    let from = petalfall.instance_backups_dir("旧名").unwrap();
    let to = petalfall.instance_backups_dir("新名").unwrap();

    // 改名全程持有备份根锁，这里先占住，等删除排上队再搬目录。
    let renaming = acquire(&ROOT_LOCKS, &petalfall.world_backups_root(), None)
        .await
        .unwrap();
    let disposer = RecordingDisposer::new(tmp.path().join("trash"));
    let deleting = tokio::spawn({
        let (petalfall, file, disposer) =
            (petalfall.clone(), backup.file.clone(), disposer.clone());
        async move {
            petalfall
                .delete_world_backup("旧名", "w", &file, disposer)
                .await
        }
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        disposer.seen(),
        Vec::<PathBuf>::new(),
        "拿到根锁之前不应动 zip"
    );

    merge_scope_dir(&from, &to).await.unwrap();
    drop(renaming);
    let err = deleting.await.unwrap().unwrap_err();

    assert!(
        matches!(&err, CoreError::WorldBackupNotFound { file, .. } if *file == backup.file),
        "{err:?}"
    );
    assert_eq!(disposer.seen(), Vec::<PathBuf>::new());
    assert!(!from.exists(), "旧名下不应重建备份目录");
    let dir = to.join("w");
    assert_eq!(zips_in(&dir), vec![backup.file.clone()]);
    assert_eq!(
        read_backup_index(&dir).await.unwrap().entries.len(),
        1,
        "新名下的清单不受影响"
    );
}

#[tokio::test]
async fn export_validates_the_destination_and_overwrites_it() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "a");
    let dir = world(&saves, "w", "w");
    let out = tmp.path().join("导出");
    std::fs::create_dir_all(&out).unwrap();
    for (bad, expected) in [
        (
            PathBuf::from("relative.zip"),
            BackupArgumentProblem::DestNotAbsolute,
        ),
        (out.join("w.rar"), BackupArgumentProblem::DestNotZip),
        (out.join("no-ext"), BackupArgumentProblem::DestNotZip),
        (
            tmp.path().join("missing").join("w.zip"),
            BackupArgumentProblem::DestParentMissing,
        ),
        (
            dir.join("inside.zip"),
            BackupArgumentProblem::DestInsideWorld,
        ),
        (
            dir.join("region").join("deeper.zip"),
            BackupArgumentProblem::DestInsideWorld,
        ),
        (
            out.join("..").join("w.zip"),
            BackupArgumentProblem::DestDotSegment,
        ),
    ] {
        let err = petalfall
            .export_world("a", "w", &bad, None)
            .await
            .unwrap_err();
        assert!(
            matches!(
                &err,
                CoreError::Instance(InstanceError::InvalidBackupArgument { field: "dest", reason })
                    if *reason == expected
            ),
            "{}: {err:?}",
            bad.display()
        );
    }

    let dest = out.join("w.ZIP");
    std::fs::write(&dest, b"old").unwrap();
    let outcome = petalfall.export_world("a", "w", &dest, None).await.unwrap();
    assert_eq!(outcome.path, dest);
    assert_eq!(outcome.size_bytes, std::fs::metadata(&dest).unwrap().len());
    assert_eq!(
        zip_names(&dest),
        vec!["w/", "w/level.dat", "w/region/", "w/region/r.0.0.mca"]
    );
    assert!(
        !backups_root(&petalfall)
            .join("instances")
            .join("a")
            .join("w")
            .exists(),
        "导出不进备份"
    );
}

fn set_mtime(path: &Path, at: SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(at)
        .unwrap();
}

#[tokio::test]
async fn after_a_session_only_worlds_touched_since_it_started_are_backed_up() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "a");
    let started = SystemTime::now() - Duration::from_secs(600);
    let old = world(&saves, "没进过", "没进过");
    set_mtime(&old.join("level.dat"), started - Duration::from_secs(3600));
    world(&saves, "玩过的", "玩过的");
    let busy = world(&saves, "开着的", "开着的");
    // 只有文件夹、没有 level.dat 的不是存档；恢复留下的临时目录也不是。
    std::fs::create_dir_all(saves.join("空文件夹")).unwrap();
    world(&saves, &format!("玩过的{RESTORE_SUFFIX}"), "残留");

    let holder = std::fs::OpenOptions::new()
        .write(true)
        .open(busy.join("session.lock"))
        .unwrap();
    holder.lock().unwrap();
    let outcome = petalfall
        .auto_backup_after_session("a", started)
        .await
        .unwrap();
    holder.unlock().unwrap();

    assert_eq!(outcome.backed_up, vec!["玩过的".to_owned()]);
    assert_eq!(outcome.failed.len(), 1);
    assert_eq!(outcome.failed[0].0, "开着的");
    assert!(
        matches!(
            outcome.failed[0].1,
            CoreError::Instance(InstanceError::WorldInUse { .. })
        ),
        "{:?}",
        outcome.failed[0].1
    );
    let scope = backups_root(&petalfall).join("instances").join("a");
    let indices = scope_backup_indices(&scope).await.unwrap();
    assert_eq!(indices.len(), 1);
    assert_eq!(indices[0].0, scope.join("玩过的"));
    assert_eq!(indices[0].1.entries.len(), 1);
    assert_eq!(indices[0].1.entries[0].kind, BackupKind::Auto);
}

#[tokio::test]
async fn auto_backup_switched_off_produces_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let mut petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "a");
    world(&saves, "w", "w");
    petalfall.set_world_backup(WorldBackupSettings {
        auto: false,
        ..WorldBackupSettings::default()
    });
    let outcome = petalfall
        .auto_backup_after_session("a", SystemTime::UNIX_EPOCH)
        .await
        .unwrap();
    assert!(outcome.backed_up.is_empty() && outcome.failed.is_empty());
    assert!(!backups_root(&petalfall).exists());
}

/// 设置页在自动备份关闭时禁用两项保留设置并写明「不会清理」：这时手动备份也不能顺手删掉以前的自动备份，
/// 不管份数还是总量超没超。
#[tokio::test]
async fn manual_backup_with_auto_off_keeps_every_earlier_auto_backup() {
    let tmp = tempfile::tempdir().unwrap();
    let mut petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "a");
    world(&saves, "w", "w");
    let mut autos = Vec::new();
    for _ in 0..3 {
        let outcome = petalfall
            .backup_world("a", "w", BackupKind::Auto, None)
            .await
            .unwrap();
        autos.push(outcome.backup.file);
    }

    petalfall.set_world_backup(WorldBackupSettings {
        auto: false,
        keep_per_world: 1,
        max_total_gb: 1,
    });
    let manual = petalfall
        .backup_world("a", "w", BackupKind::Manual, None)
        .await
        .unwrap();
    assert_eq!(manual.pruned, 0);

    let dir = backups_root(&petalfall)
        .join("instances")
        .join("a")
        .join("w");
    let mut expected = autos.clone();
    expected.push(manual.backup.file.clone());
    expected.sort();
    assert_eq!(zips_in(&dir), expected);
    assert_eq!(read_backup_index(&dir).await.unwrap().entries.len(), 4);

    // 重新打开后，下一份自动备份照常清理：每个存档只留 1 份自动备份，以前的 3 份都清掉，手动备份不动。
    petalfall.set_world_backup(WorldBackupSettings {
        auto: true,
        keep_per_world: 1,
        max_total_gb: 20,
    });
    let next = petalfall
        .backup_world("a", "w", BackupKind::Auto, None)
        .await
        .unwrap();
    assert_eq!(next.pruned, 3);
    let mut left = vec![manual.backup.file, next.backup.file];
    left.sort();
    assert_eq!(zips_in(&dir), left);
}

/// 别的存档的清单读不懂只影响清理：这一份备份照常写成、记进自己的清单，自动备份开着时发一条告警。
#[tokio::test]
async fn unreadable_index_of_another_world_only_costs_the_prune() {
    let tmp = tempfile::tempdir().unwrap();
    let mut petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "a");
    world(&saves, "w", "w");
    let elsewhere = isolated(&petalfall, "b");
    world(&elsewhere, "x", "x");
    petalfall
        .backup_world("b", "x", BackupKind::Manual, None)
        .await
        .unwrap();
    write(
        &backups_root(&petalfall)
            .join("instances")
            .join("b")
            .join("x")
            .join(petalfall_instance::BACKUP_INDEX_FILE),
        b"{ broken",
    );
    let dir = backups_root(&petalfall)
        .join("instances")
        .join("a")
        .join("w");

    for (auto, kind, warned) in [
        (false, BackupKind::Manual, false),
        (true, BackupKind::Manual, true),
        (true, BackupKind::Auto, true),
    ] {
        petalfall.set_world_backup(WorldBackupSettings {
            auto,
            ..WorldBackupSettings::default()
        });
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let outcome = petalfall
            .backup_world("a", "w", kind, Some(&tx))
            .await
            .unwrap_or_else(|err| panic!("auto={auto}, {kind:?}: {err:?}"));
        drop(tx);

        assert_eq!(outcome.pruned, 0);
        assert!(dir.join(&outcome.backup.file).exists());
        let index = read_backup_index(&dir).await.unwrap();
        assert!(index.find(&outcome.backup.file).is_some());
        let mut warnings = Vec::new();
        while let Some(event) = rx.recv().await {
            if let CoreEvent::Warning(text) = event {
                warnings.push(text);
            }
        }
        assert_eq!(
            !warnings.is_empty(),
            warned,
            "auto={auto}, {kind:?}: {warnings:?}"
        );
    }

    // 自己这个存档的清单读不懂时仍然不打包：打完包记不进去，备份就成了没人认领的文件。
    write(
        &dir.join(petalfall_instance::BACKUP_INDEX_FILE),
        b"{ broken",
    );
    let before = zips_in(&dir);
    let err = petalfall
        .backup_world("a", "w", BackupKind::Manual, None)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            CoreError::Instance(InstanceError::BackupIndexInvalid { .. })
        ),
        "{err:?}"
    );
    assert_eq!(zips_in(&dir), before);
}

#[tokio::test]
async fn renamed_instance_still_lists_its_backups() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "旧名");
    world(&saves, "w", "w");
    let backup = petalfall
        .backup_world("旧名", "w", BackupKind::Manual, None)
        .await
        .unwrap()
        .backup;

    petalfall
        .rename_instance_files("旧名", "新名")
        .await
        .unwrap();
    petalfall
        .rename_world_backups("旧名", "新名")
        .await
        .unwrap();
    let list = petalfall.list_world_backups("新名", "w").await.unwrap();
    assert_eq!(list.backups, vec![backup]);
    assert_eq!(list.scope, WorldScope::Instance("新名".into()));
    assert!(!petalfall.instance_backups_dir("旧名").unwrap().exists());
    // 旧名下没有备份时是空操作。
    petalfall
        .rename_world_backups("旧名", "新名")
        .await
        .unwrap();
    assert_eq!(
        petalfall
            .list_world_backups("新名", "w")
            .await
            .unwrap()
            .backups
            .len(),
        1
    );
    assert!(matches!(
        petalfall
            .rename_world_backups("..", "新名")
            .await
            .unwrap_err(),
        CoreError::Instance(InstanceError::InvalidId { .. })
    ));
}

#[tokio::test]
async fn deleting_the_instance_keeps_its_backups_and_preview_counts_them() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "a");
    world(&saves, "w1", "w1");
    world(&saves, "w2", "w2");
    for w in ["w1", "w1", "w2"] {
        petalfall
            .backup_world("a", w, BackupKind::Manual, None)
            .await
            .unwrap();
    }
    let preview = petalfall.deletion_preview("a").await.unwrap();
    let backups_dir = backups_root(&petalfall).join("instances").join("a");
    assert_eq!(preview.backups_dir, backups_dir);
    assert_eq!(preview.backup_count, 3);

    let disposer = RecordingDisposer::new(tmp.path().join("trash"));
    assert!(
        petalfall
            .delete_instance_files("a", disposer)
            .await
            .unwrap()
    );
    assert_eq!(zips_in(&backups_dir.join("w1")).len(), 2);
    assert_eq!(zips_in(&backups_dir.join("w2")).len(), 1);
}

#[tokio::test]
async fn a_world_open_in_the_game_is_not_backed_up() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "a");
    let dir = world(&saves, "w", "w");
    let holder = std::fs::OpenOptions::new()
        .write(true)
        .open(dir.join("session.lock"))
        .unwrap();
    holder.lock().unwrap();
    let err = petalfall
        .backup_world("a", "w", BackupKind::Manual, None)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, CoreError::Instance(InstanceError::WorldInUse { path }) if *path == dir),
        "{err:?}"
    );
    holder.unlock().unwrap();
}

/// 一个存档备份目录里的 zip 与清单条目：两者要对得上。
async fn backed_up(dir: &Path) -> (Vec<String>, Vec<String>) {
    let mut listed: Vec<String> = read_backup_index(dir)
        .await
        .unwrap()
        .entries
        .into_iter()
        .map(|entry| entry.file)
        .collect();
    listed.sort();
    (zips_in(dir), listed)
}

/// 跨卷移动：暂存里的备份副本并进目标，同名存档合并，暂存清空；暂存不存在时什么都不做。
#[tokio::test]
async fn staged_backups_merge_into_the_target_and_leave_the_stage_empty() {
    let tmp = tempfile::tempdir().unwrap();
    let source = petalfall_at(&tmp.path().join("源"));
    let target = petalfall_at(&tmp.path().join("目标"));
    let saves = isolated(&source, "生存");
    world(&saves, "w", "w");
    world(&saves, "只在源里", "只在源里");
    for name in ["w", "w", "只在源里"] {
        source
            .backup_world("生存", name, BackupKind::Manual, None)
            .await
            .unwrap();
    }
    let target_saves = isolated(&target, "生存");
    world(&target_saves, "w", "w");
    target
        .backup_world("生存", "w", BackupKind::Auto, None)
        .await
        .unwrap();
    let staged = tmp
        .path()
        .join("目标")
        .join(".minecraft")
        .join(".petalfall")
        .join("moving")
        .join("token")
        .join("backups");
    std::fs::create_dir_all(staged.parent().unwrap()).unwrap();
    std::fs::rename(source.instance_backups_dir("生存").unwrap(), &staged).unwrap();

    merge_staged_backups(&staged, target.game_dir(), "生存")
        .await
        .unwrap();
    assert!(!staged.exists());
    let to = target.instance_backups_dir("生存").unwrap();
    let (zips, listed) = backed_up(&to.join("w")).await;
    assert_eq!(zips.len(), 3);
    assert_eq!(listed, zips);
    let list = target.list_world_backups("生存", "w").await.unwrap();
    assert_eq!(list.backups.len(), 3);
    let (zips, listed) = backed_up(&to.join("只在源里")).await;
    assert_eq!((zips.len(), listed.len()), (1, 1));

    let merged = snapshot(&to);
    merge_staged_backups(&staged, target.game_dir(), "生存")
        .await
        .unwrap();
    assert_eq!(snapshot(&to), merged);
}

// ---- 游戏目录的数据格式记号 ----

use crate::data_format::testing::with_fixture;
use crate::instances::tests::{NEWER_STAMP, NEWER_WRITER, disk_state, own_format, write_stamp};

/// 会往游戏目录写的入口。
const WRITERS: [&str; 4] = [
    "backup_world",
    "restore_world_backup",
    "delete_world_backup",
    "rename_world_backups",
];

/// 隔离实例「a」的存档 w 带一份手动备份，返回备份的文件名。各入口真走下去都会改盘：打新包、换掉存档、
/// 处置备份、把备份目录搬到「b」名下。
async fn instance_with_a_backup(petalfall: &Petalfall) -> String {
    let saves = isolated(petalfall, "a");
    world(&saves, "w", "w");
    petalfall
        .backup_world("a", "w", BackupKind::Manual, None)
        .await
        .unwrap()
        .backup
        .file
}

async fn call_writer(
    petalfall: &Petalfall,
    entry: &str,
    file: &str,
    disposer: &RecordingDisposer,
) -> Result<()> {
    match entry {
        "backup_world" => petalfall
            .backup_world("a", "w", BackupKind::Manual, None)
            .await
            .map(drop),
        "restore_world_backup" => petalfall
            .restore_world_backup("a", "w", file, disposer.clone(), None)
            .await
            .map(drop),
        "delete_world_backup" => {
            petalfall
                .delete_world_backup("a", "w", file, disposer.clone())
                .await
        }
        "rename_world_backups" => petalfall.rename_world_backups("a", "b").await,
        other => panic!("表里没有这个入口：{other}"),
    }
}

/// 当前游戏目录被更新的落樱用过：每个写入口都报游戏目录太新，数据目录与游戏目录里的文件内容、修改时间都不变，
/// 没有多出文件，也没有处置任何东西。
#[tokio::test]
async fn writers_refuse_a_newer_game_dir_and_touch_no_file() {
    for entry in WRITERS {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let file = instance_with_a_backup(&petalfall).await;
        let disposer = RecordingDisposer::new(tmp.path().join("trash"));
        write_stamp(petalfall.game_dir(), NEWER_STAMP);
        let before = disk_state(tmp.path());

        let err = with_fixture(
            own_format(2),
            call_writer(&petalfall, entry, &file, &disposer),
        )
        .await
        .unwrap_err();

        match err {
            CoreError::GameDirDataTooNew {
                path,
                found,
                supported,
                written_by,
            } => {
                assert_eq!(path, petalfall.game_dir(), "{entry}");
                assert_eq!((found, supported), (3, 2), "{entry}");
                assert_eq!(written_by.as_deref(), Some(NEWER_WRITER), "{entry}");
            }
            other => panic!("{entry} 应报游戏目录太新，实际是 {other:?}"),
        }
        assert_eq!(disk_state(tmp.path()), before, "{entry}");
        assert_eq!(disposer.seen(), Vec::<PathBuf>::new(), "{entry}");
    }
}

/// 不换本版号：记号读不懂与号是多少无关，生产的这条路同样在碰任何文件之前拦下。
#[tokio::test]
async fn writers_refuse_an_unreadable_stamp_and_touch_no_file() {
    for entry in ["backup_world", "delete_world_backup"] {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let file = instance_with_a_backup(&petalfall).await;
        let disposer = RecordingDisposer::new(tmp.path().join("trash"));
        write_stamp(petalfall.game_dir(), r#"{"data_format":"3"}"#);
        let before = disk_state(tmp.path());

        let err = call_writer(&petalfall, entry, &file, &disposer)
            .await
            .unwrap_err();

        assert!(
            matches!(&err, CoreError::DataFormatUnreadable { path, .. } if path == petalfall.game_dir()),
            "{entry}：{err:?}"
        );
        assert_eq!(disk_state(tmp.path()), before, "{entry}");
    }
}

/// 退出游戏后的自动备份经 backup_world 写盘：游戏目录被更新的落樱用过时，玩过的存档各记一条游戏目录太新的失败，
/// 什么都不写。
#[tokio::test]
async fn auto_backup_in_a_newer_game_dir_fails_each_world_and_writes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "a");
    world(&saves, "w", "w");
    write_stamp(petalfall.game_dir(), NEWER_STAMP);
    let before = disk_state(tmp.path());

    let outcome = with_fixture(
        own_format(2),
        petalfall.auto_backup_after_session("a", SystemTime::UNIX_EPOCH),
    )
    .await
    .unwrap();

    assert_eq!(outcome.backed_up, Vec::<String>::new());
    assert_eq!(outcome.failed.len(), 1);
    assert_eq!(outcome.failed[0].0, "w");
    assert!(
        matches!(
            &outcome.failed[0].1,
            CoreError::GameDirDataTooNew {
                found: 3,
                supported: 2,
                ..
            }
        ),
        "{:?}",
        outcome.failed[0].1
    );
    assert_eq!(disk_state(tmp.path()), before);
}

const RESTORE_PLAN: [InstallPhase; 3] = [
    InstallPhase::RestoreVerify,
    InstallPhase::RestoreExtract,
    InstallPhase::RestoreCommit,
];

/// 事件流的骨架：步骤写成「步骤 <步骤> <下标>」，阶段照抄，连着的一串进度快照并成一条「进度」。步骤事件
/// 带的表另由 assert_restore_plans 核对。
fn timeline(events: &[CoreEvent]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for event in events {
        let item = match event {
            CoreEvent::Phase { plan, index } => format!("步骤 {:?} {index}", plan[*index]),
            CoreEvent::Stage(text) => text.clone(),
            CoreEvent::Warning(text) => format!("告警 {text}"),
            CoreEvent::Download(_) => "进度".to_owned(),
            other => format!("{other:?}"),
        };
        if item != "进度" || out.last().is_none_or(|last| last != "进度") {
            out.push(item);
        }
    }
    out
}

fn assert_restore_plans(events: &[CoreEvent]) {
    for event in events {
        if let CoreEvent::Phase { plan, .. } = event {
            assert_eq!(plan.as_slice(), RESTORE_PLAN.as_slice());
        }
    }
}

/// 完整恢复一次：校验在「正在校验备份」之前，解压在「正在解压备份」与第一条进度快照之前，就位在最后一条
/// 进度快照之后、「正在把现在的存档移入回收站」之前。额外区域文件的份数（含零份）与大小随机。
#[tokio::test]
async fn restore_reports_verify_extract_and_commit_around_their_stages() {
    let seed = fastrand::u64(..);
    let mut rng = fastrand::Rng::with_seed(seed);
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "a");
    let dir = world(&saves, "w", "备份时");
    let extra = rng.usize(0..=6);
    for n in 0..extra {
        let mut bytes = vec![0u8; rng.usize(1..=256 * 1024)];
        rng.fill(&mut bytes);
        write(&dir.join("region").join(format!("r.{n}.1.mca")), &bytes);
    }
    let backup = petalfall
        .backup_world("a", "w", BackupKind::Manual, None)
        .await
        .unwrap()
        .backup;
    write(&dir.join("level.dat"), &level_dat("现在的"));

    let disposer = RecordingDisposer::new(tmp.path().join("trash"));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    petalfall
        .restore_world_backup("a", "w", &backup.file, disposer.clone(), Some(&tx))
        .await
        .unwrap();
    assert_eq!(disposer.seen(), vec![dir.clone()], "seed {seed}");
    assert_eq!(
        parse_level_name(&std::fs::read(dir.join("level.dat")).unwrap()).as_deref(),
        Some("备份时"),
        "seed {seed}"
    );
    let events = drain(&mut rx);
    assert_eq!(
        timeline(&events),
        vec![
            "步骤 RestoreVerify 0",
            "正在校验备份",
            "步骤 RestoreExtract 1",
            "正在解压备份",
            "进度",
            "步骤 RestoreCommit 2",
            "正在将当前存档移至回收站",
        ],
        "seed {seed}"
    );
    assert_restore_plans(&events);
    // 就位之前的那条进度快照是解压的终点，不是半途。
    let files = 2 + extra as u64;
    let last = last_download(&events);
    assert_eq!((last.total, last.finished), (files, files), "seed {seed}");
}

/// 现在的存档文件夹不在时没有东西要移走，「移入回收站」不发，但解好的目录仍要改名就位，就位这一步照报。
/// 备份里只有一个 level.dat，是解压这一步只解一个文件的边界。
#[tokio::test]
async fn restore_into_a_missing_world_still_reports_the_commit_step() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "a");
    let dir = saves.join("w");
    write(&dir.join("level.dat"), &level_dat("只有它"));
    let backup = petalfall
        .backup_world("a", "w", BackupKind::Manual, None)
        .await
        .unwrap()
        .backup;
    std::fs::remove_dir_all(&dir).unwrap();

    let disposer = RecordingDisposer::new(tmp.path().join("trash"));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let outcome = petalfall
        .restore_world_backup("a", "w", &backup.file, disposer.clone(), Some(&tx))
        .await
        .unwrap();
    assert_eq!(
        outcome,
        RestoreOutcome {
            world: "w".into(),
            previous_in_recycle_bin: false,
        }
    );
    assert!(disposer.seen().is_empty());
    assert_eq!(
        parse_level_name(&std::fs::read(dir.join("level.dat")).unwrap()).as_deref(),
        Some("只有它")
    );
    let events = drain(&mut rx);
    assert_eq!(
        timeline(&events),
        vec![
            "步骤 RestoreVerify 0",
            "正在校验备份",
            "步骤 RestoreExtract 1",
            "正在解压备份",
            "进度",
            "步骤 RestoreCommit 2",
        ]
    );
    assert_restore_plans(&events);
    let last = last_download(&events);
    assert_eq!((last.total, last.finished), (1, 1));
}

/// 校验不过的备份（不是 zip、有越界条目）只报到校验这一步：之后没有别的步骤事件，也没有进度快照。
#[tokio::test]
async fn backup_failing_verification_reports_only_the_verify_step() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "a");
    let dir = world(&saves, "w", "w");
    let backup = petalfall
        .backup_world("a", "w", BackupKind::Auto, None)
        .await
        .unwrap()
        .backup;
    let zip = backups_root(&petalfall)
        .join("instances")
        .join("a")
        .join("w")
        .join(&backup.file);
    type Corrupt = fn(&Path);
    type Expected = fn(&CoreError) -> bool;
    let cases: [(&str, Corrupt, Expected); 2] = [
        (
            "不是 zip",
            |zip| std::fs::write(zip, b"not a zip archive").unwrap(),
            |err| {
                matches!(
                    err,
                    CoreError::Instance(InstanceError::BackupArchive { .. })
                )
            },
        ),
        (
            "越界条目",
            |zip| {
                let mut writer = zip::ZipWriter::new(std::fs::File::create(zip).unwrap());
                let options = zip::write::SimpleFileOptions::default();
                writer.start_file("w/level.dat", options).unwrap();
                writer.write_all(&level_dat("w")).unwrap();
                writer.start_file("../escaped.txt", options).unwrap();
                writer.write_all(b"evil").unwrap();
                writer.finish().unwrap();
            },
            |err| {
                matches!(
                    err,
                    CoreError::Instance(InstanceError::BackupEntryUnsafe {
                        reason: "parent_traversal",
                        ..
                    })
                )
            },
        ),
    ];
    for (label, corrupt, expected) in cases {
        corrupt(&zip);
        let before = snapshot(&dir);
        let disposer = RecordingDisposer::new(tmp.path().join("trash"));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let err = petalfall
            .restore_world_backup("a", "w", &backup.file, disposer.clone(), Some(&tx))
            .await
            .unwrap_err();
        assert!(expected(&err), "{label}: {err:?}");
        let events = drain(&mut rx);
        assert_eq!(
            timeline(&events),
            vec!["步骤 RestoreVerify 0", "正在校验备份"],
            "{label}"
        );
        assert_restore_plans(&events);
        assert!(disposer.seen().is_empty(), "{label}");
        assert_eq!(snapshot(&dir), before, "{label}");
    }
}

/// 没有 level.dat 的备份条目名与结构都合格，过得了校验，要解出来才发现读不到存档：报到解压这一步就失败，
/// 不报就位，现在的存档原样不动。
#[tokio::test]
async fn backup_without_level_dat_fails_inside_the_extract_step() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "a");
    let dir = saves.join("w");
    write(&dir.join("region").join("r.0.0.mca"), b"region-bytes");
    let backup = petalfall
        .backup_world("a", "w", BackupKind::Manual, None)
        .await
        .unwrap()
        .backup;
    write(&dir.join("level.dat"), &level_dat("现在的"));
    let before = snapshot(&dir);

    let disposer = RecordingDisposer::new(tmp.path().join("trash"));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let err = petalfall
        .restore_world_backup("a", "w", &backup.file, disposer.clone(), Some(&tx))
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            CoreError::Instance(InstanceError::BackupLevelUnreadable { .. })
        ),
        "{err:?}"
    );
    let events = drain(&mut rx);
    assert_eq!(
        timeline(&events),
        vec![
            "步骤 RestoreVerify 0",
            "正在校验备份",
            "步骤 RestoreExtract 1",
            "正在解压备份",
            "进度",
        ]
    );
    assert_restore_plans(&events);
    assert!(disposer.seen().is_empty());
    assert_eq!(snapshot(&dir), before);
    assert!(!saves.join(format!("w{RESTORE_SUFFIX}")).exists());
}

/// 取消在动手前就已触发：等锁那里就按取消返回，一条步骤事件都不报。解完才发现取消、不报就位的那条路要在
/// 阻塞线程解完与回到异步侧检查之间触发取消，测试里没有确定的办法卡进这个空档，不在这里覆盖。
#[tokio::test]
async fn restore_cancelled_before_it_starts_reports_no_step() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "a");
    world(&saves, "w", "w");
    let backup = petalfall
        .backup_world("a", "w", BackupKind::Auto, None)
        .await
        .unwrap()
        .backup;

    let token = CancellationToken::new();
    token.cancel();
    let disposer = RecordingDisposer::new(tmp.path().join("trash"));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let err = petalfall
        .clone()
        .with_cancel(token)
        .restore_world_backup("a", "w", &backup.file, disposer.clone(), Some(&tx))
        .await
        .unwrap_err();
    assert!(err.is_cancelled(), "{err:?}");
    assert_eq!(timeline(&drain(&mut rx)), Vec::<String>::new());
    assert!(disposer.seen().is_empty());
}

/// 备份与导出存档只有打包一段，不分步：事件流里只有打包的阶段与进度快照，一条步骤事件都没有。
#[tokio::test]
async fn backup_and_export_report_no_steps() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "a");
    world(&saves, "w", "w");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

    petalfall
        .backup_world("a", "w", BackupKind::Manual, Some(&tx))
        .await
        .unwrap();
    assert_eq!(timeline(&drain(&mut rx)), vec!["正在打包「w」", "进度"]);

    let dest = tmp.path().join("w.zip");
    petalfall
        .export_world("a", "w", &dest, Some(&tx))
        .await
        .unwrap();
    assert_eq!(timeline(&drain(&mut rx)), vec!["正在打包「w」", "进度"]);
}

/// 不收事件（events 为 None）时播报器没有出口，照样按表走，恢复结果与收事件时一样。
#[tokio::test]
async fn restore_without_an_event_sink_still_succeeds() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "a");
    let dir = world(&saves, "w", "备份时");
    let mut at_backup = snapshot(&dir);
    at_backup.remove("session.lock");
    let backup = petalfall
        .backup_world("a", "w", BackupKind::Manual, None)
        .await
        .unwrap()
        .backup;
    write(&dir.join("region").join("r.0.0.mca"), b"changed");

    let disposer = RecordingDisposer::new(tmp.path().join("trash"));
    let outcome = petalfall
        .restore_world_backup("a", "w", &backup.file, disposer.clone(), None)
        .await
        .unwrap();
    assert_eq!(
        outcome,
        RestoreOutcome {
            world: "w".into(),
            previous_in_recycle_bin: true,
        }
    );
    assert_eq!(disposer.seen(), vec![dir.clone()]);
    assert_eq!(snapshot(&dir), at_backup);
    assert!(!saves.join(format!("w{RESTORE_SUFFIX}")).exists());
}

/// 直接写一份清单：列出能找回的存档只读清单，不碰 zip。
async fn indexed(petalfall: &Petalfall, scope: &WorldScope, world: &str, at: &[u64]) {
    let entries = at
        .iter()
        .map(|&t| BackupEntry {
            file: BackupKind::Auto.file_name(t),
            kind: BackupKind::Auto,
            created_at: t,
            size_bytes: t,
            level_name: None,
        })
        .collect();
    let index = petalfall_instance::BackupIndex {
        version: petalfall_instance::BACKUP_INDEX_VERSION,
        entries,
    };
    let dir = BackupLayout::new(petalfall.game_dir()).world_dir(scope, world);
    write_backup_index(&dir, &index).await.unwrap();
}

#[tokio::test]
async fn global_backups_include_live_shared_and_deleted_sources() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = petalfall_at(tmp.path());
    let empty = pf.list_all_world_backups().await.unwrap();
    assert_eq!(empty.backups_dir, backups_root(&pf));
    assert!(empty.worlds.is_empty());
    assert!(!empty.backups_dir.exists());
    assert_eq!(
        pf.ensure_world_backups_dir().await.unwrap(),
        empty.backups_dir
    );
    assert!(empty.backups_dir.is_dir());
    let live = WorldScope::Instance("a".into());
    let gone = WorldScope::Instance("b".into());
    world(&isolated(&pf, "a"), "w", "w");
    indexed(&pf, &live, "w", &[10, 40]).await;
    indexed(&pf, &gone, "w", &[30]).await;
    indexed(&pf, &WorldScope::Shared, "w", &[20]).await;
    indexed(&pf, &gone, "empty", &[]).await;
    let broken = pf.backup_layout().world_dir(&gone, "broken");
    write(&broken.join(petalfall_instance::BACKUP_INDEX_FILE), b"{");
    let all = pf.list_all_world_backups().await.unwrap();
    assert_eq!(all.unreadable, vec![broken]);
    assert_eq!(
        all.worlds
            .iter()
            .map(|w| (&w.source, w.source_exists, w.total_bytes))
            .collect::<Vec<_>>(),
        vec![
            (&live, true, 50),
            (&gone, false, 30),
            (&WorldScope::Shared, true, 20)
        ]
    );
    assert_eq!(all.worlds[0].backups[0].created_at, 40);
}

#[tokio::test]
async fn global_export_and_delete_use_only_the_indexed_source() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = petalfall_at(tmp.path());
    let gone = WorldScope::Instance("gone".into());
    let shared = WorldScope::Shared;
    let file = "3-auto.zip";
    let zip = pf.backup_layout().world_dir(&gone, "w").join(file);
    let other = pf.backup_layout().world_dir(&shared, "w").join(file);
    indexed(&pf, &gone, "w", &[2, 3]).await;
    indexed(&pf, &shared, "w", &[3]).await;
    write(&zip, b"abc");
    write(&other, b"def");
    let dest = tmp.path().join("out.zip");
    write(&dest, b"old contents");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let done = pf
        .export_world_backup_archive(&gone, "w", file, &dest, Some(&tx))
        .await
        .unwrap();
    assert_eq!(done.path, dest);
    assert_eq!(done.size_bytes, 3);
    let events = drain(&mut rx);
    assert_eq!(timeline(&events), vec!["正在复制「w」的备份", "进度"]);
    let last = last_download(&events);
    assert_eq!((last.finished, last.total), (1, 1));
    assert_eq!((last.bytes, last.total_bytes), (3, Some(3)));
    assert_eq!(std::fs::read(&dest).unwrap(), b"abc");
    assert_eq!(std::fs::read(&zip).unwrap(), b"abc");
    let disposer = RecordingDisposer::new(tmp.path().join("trash"));
    pf.delete_source_world_backup(&gone, "w", file, disposer.clone())
        .await
        .unwrap();
    assert_eq!(disposer.seen(), vec![zip.clone()]);
    assert!(!zip.exists());
    assert_eq!(std::fs::read(&other).unwrap(), b"def");
    let index = read_backup_index(zip.parent().unwrap()).await.unwrap();
    assert_eq!(index.entries.len(), 1);
    assert_eq!(index.entries[0].file, "2-auto.zip");
    pf.export_world_backup_archive(&shared, "w", file, &dest, None)
        .await
        .unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), b"def");
    pf.delete_source_world_backup(
        &shared,
        "w",
        file,
        RecordingDisposer::new(tmp.path().join("bin")),
    )
    .await
    .unwrap();
    assert!(
        read_backup_index(other.parent().unwrap())
            .await
            .unwrap()
            .entries
            .is_empty()
    );
    assert!(!other.exists());
}

#[tokio::test]
async fn global_operations_reject_unsafe_and_unindexed_archives() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = petalfall_at(tmp.path());
    let source = WorldScope::Shared;
    indexed(&pf, &source, "w", &[1, 2]).await;
    let dir = pf.backup_layout().world_dir(&source, "w");
    let file = "1-auto.zip";
    let dest = tmp.path().join("out.zip");
    write(&dest, b"old");
    write(&dir.join(file), b"one");
    write(&dir.join("loose.zip"), b"unindexed");
    let bin = RecordingDisposer::new(tmp.path().join("trash"));
    for (scope, name, archive) in [
        (WorldScope::Instance("..".into()), "w", file),
        (source.clone(), "../w", file),
        (source.clone(), "w", "../1-auto.zip"),
        (source.clone(), "w", "index.json"),
        (source.clone(), "w", "loose.zip"),
    ] {
        assert!(
            pf.export_world_backup_archive(&scope, name, archive, &dest, None)
                .await
                .is_err()
        );
        assert!(
            pf.delete_source_world_backup(&scope, name, archive, bin.clone())
                .await
                .is_err()
        );
    }
    assert!(matches!(
        pf.export_world_backup_archive(&source, "w", "2-auto.zip", &dest, None)
            .await,
        Err(CoreError::WorldBackupNotFound { .. })
    ));
    for bad in [
        dir.join(file),
        dir.join("loose.zip"),
        tmp.path().join("out.txt"),
    ] {
        assert!(matches!(
            pf.export_world_backup_archive(&source, "w", file, &bad, None)
                .await,
            Err(CoreError::Instance(
                InstanceError::InvalidBackupArgument { .. }
            ))
        ));
    }
    assert!(bin.seen().is_empty());
    assert_eq!(std::fs::read(dest).unwrap(), b"old");
    assert_eq!(std::fs::read(dir.join("loose.zip")).unwrap(), b"unindexed");
    assert_eq!(read_backup_index(&dir).await.unwrap().entries.len(), 2);
}

/// 复制途中取消，或全部写完、刷盘期间取消：都报已取消，玩家选定的旧文件不变，临时文件不留。
#[tokio::test]
async fn cancelled_archive_export_keeps_the_old_file_and_leaves_no_partial() {
    // 每块之前查一次，读到末尾的那次读之前也查一次，刷完盘再查一次：3 块的包第 5 次就是刷盘之后那次。
    for (cancel_at, copied) in [(2, EXPORT_CHUNK as u64), (5, 3 * EXPORT_CHUNK as u64)] {
        let tmp = tempfile::tempdir().unwrap();
        let pf = petalfall_at(tmp.path());
        let source = WorldScope::Shared;
        let file = "1-auto.zip";
        indexed(&pf, &source, "w", &[1]).await;
        let zip = pf.backup_layout().world_dir(&source, "w").join(file);
        let content = vec![7u8; 3 * EXPORT_CHUNK];
        write(&zip, &content);
        let out = tmp.path().join("out");
        let dest = out.join("w.zip");
        write(&dest, b"old");

        let checks = std::cell::Cell::new(0);
        let mut seen = Vec::new();
        let err = copy_archive(
            std::fs::File::open(&zip).unwrap(),
            &zip,
            &dest,
            &pf.world_backups_root(),
            &|| {
                checks.set(checks.get() + 1);
                checks.get() >= cancel_at
            },
            &mut |p| seen.push((p.files_done, p.bytes_done)),
        )
        .unwrap_err();

        assert!(err.is_cancelled(), "第 {cancel_at} 次：{err:?}");
        assert_eq!(seen.last(), Some(&(0, copied)), "第 {cancel_at} 次");
        assert_eq!(
            snapshot(&out),
            BTreeMap::from([("w.zip".to_owned(), b"old".to_vec())]),
            "第 {cancel_at} 次"
        );
        assert_eq!(std::fs::read(&zip).unwrap(), content);
    }
}

/// 复制途中进程没了，收尾代码跑不到（这里用 panic 代替）：留下的临时文件能按落点收掉，玩家选定的旧文件不变。
#[tokio::test]
async fn a_partial_archive_export_is_discarded_by_its_destination() {
    let tmp = tempfile::tempdir().unwrap();
    let zip = tmp.path().join("1-auto.zip");
    write(&zip, b"abc");
    let root = tmp.path().join("backups");
    std::fs::create_dir(&root).unwrap();
    let out = tmp.path().join("out");
    let dest = out.join("w.zip");
    write(&dest, b"old");

    let input = std::fs::File::open(&zip).unwrap();
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        copy_archive(input, &zip, &dest, &root, &|| panic!("中断"), &mut |_| {})
    }))
    .unwrap_err();
    assert_eq!(snapshot(&out).len(), 2, "应留下一个临时文件");

    assert_eq!(crate::discard_export_leftovers(&dest).await, 1);
    assert_eq!(
        snapshot(&out),
        BTreeMap::from([("w.zip".to_owned(), b"old".to_vec())])
    );
}

/// 令牌已触发时不去打开备份，导出位置什么都不写。
#[tokio::test]
async fn archive_export_cancelled_before_it_starts_writes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = petalfall_at(tmp.path());
    let source = WorldScope::Shared;
    let file = "1-auto.zip";
    indexed(&pf, &source, "w", &[1]).await;
    write(
        &pf.backup_layout().world_dir(&source, "w").join(file),
        b"abc",
    );
    let token = CancellationToken::new();
    token.cancel();
    let before = snapshot(tmp.path());
    let err = pf
        .with_cancel(token)
        .export_world_backup_archive(&source, "w", file, &tmp.path().join("w.zip"), None)
        .await
        .unwrap_err();
    assert!(err.is_cancelled(), "{err:?}");
    assert_eq!(snapshot(tmp.path()), before);
}

/// 打开之后就不占锁：复制期间照样能删掉这份备份、给同一游戏目录写清单，复制出来的内容仍然完整。
#[tokio::test]
async fn an_opened_archive_survives_its_deletion_and_holds_no_lock() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = petalfall_at(tmp.path());
    let source = WorldScope::Shared;
    let file = "1-auto.zip";
    indexed(&pf, &source, "w", &[1]).await;
    let zip = pf.backup_layout().world_dir(&source, "w").join(file);
    write(&zip, b"abc");
    let input = pf
        .open_backup_archive("shared", &source, "w", file)
        .await
        .unwrap();

    let disposer = RecordingDisposer::new(tmp.path().join("trash"));
    tokio::time::timeout(
        Duration::from_secs(5),
        pf.delete_source_world_backup(&source, "w", file, disposer.clone()),
    )
    .await
    .expect("删除不应等复制做完")
    .unwrap();
    assert_eq!(disposer.seen(), vec![zip.clone()]);
    assert!(!zip.exists());

    let dest = tmp.path().join("w.zip");
    let done = copy_archive(
        input,
        &zip,
        &dest,
        &pf.world_backups_root(),
        &|| false,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(done.size_bytes, 3);
    assert_eq!(std::fs::read(&dest).unwrap(), b"abc");
}

/// 目录联接不要管理员权限，玩家把备份挪到别的盘时就这样建。
#[cfg(windows)]
fn junction(link: &Path, target: &Path) {
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::fs::create_dir_all(target).unwrap();
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
}

/// 报错里的路径；不是读写错误就让测试挂掉。
#[cfg(windows)]
fn io_path<T: std::fmt::Debug>(result: Result<T>) -> PathBuf {
    match result {
        Err(CoreError::Base(petalfall_base::Error::Io { path, .. })) => path,
        other => panic!("应报读写错误：{other:?}"),
    }
}

/// `.petalfall` 或 `.petalfall/backups` 是联接时，列出、打开文件夹、导出与两种删除都照常，动的是联接指向的文件。
#[cfg(windows)]
#[tokio::test]
async fn backups_moved_to_another_place_by_a_junction_still_work() {
    for (link, inside) in [(".petalfall", "backups"), (r".petalfall\backups", "")] {
        let tmp = tempfile::tempdir().unwrap();
        let pf = petalfall_at(tmp.path());
        world(&isolated(&pf, "a"), "w", "w");
        let moved = tmp.path().join("moved");
        junction(&pf.game_dir().join(link), &moved);

        let root = pf.ensure_world_backups_dir().await.unwrap();
        assert_eq!(root, backups_root(&pf), "{link}");
        let source = WorldScope::Instance("a".into());
        indexed(&pf, &source, "w", &[1, 2, 3]).await;
        let real = moved.join(inside).join("instances").join("a").join("w");
        for (name, bytes) in [("1-auto.zip", b"one"), ("2-auto.zip", b"two")] {
            write(&real.join(name), bytes);
        }

        let all = pf.list_all_world_backups().await.unwrap();
        assert_eq!(all.worlds.len(), 1, "{link}");
        assert_eq!(all.worlds[0].source, source);
        assert_eq!(all.worlds[0].backups.len(), 3);

        let dest = tmp.path().join("out.zip");
        pf.export_world_backup_archive(&source, "w", "1-auto.zip", &dest, None)
            .await
            .unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"one");

        let bin = RecordingDisposer::new(tmp.path().join("trash"));
        pf.delete_world_backup("a", "w", "1-auto.zip", bin.clone())
            .await
            .unwrap();
        pf.delete_source_world_backup(&source, "w", "2-auto.zip", bin.clone())
            .await
            .unwrap();
        let dir = root.join("instances").join("a").join("w");
        assert_eq!(
            bin.seen(),
            vec![dir.join("1-auto.zip"), dir.join("2-auto.zip")]
        );
        assert_eq!(zips_in(&real), Vec::<String>::new(), "{link}");
        let left = read_backup_index(&real).await.unwrap().entries;
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].file, "3-auto.zip");
    }
}

/// 备份根本身是联接也不放宽下面各级：实例目录、存档目录是联接时照样拒绝，联接指向的文件不动。
#[cfg(windows)]
#[tokio::test]
async fn links_below_the_backups_root_are_still_refused() {
    for level in ["instances", r"instances\a", r"instances\a\w"] {
        let tmp = tempfile::tempdir().unwrap();
        let pf = petalfall_at(tmp.path());
        let root = backups_root(&pf);
        junction(&root, &tmp.path().join("moved"));
        let elsewhere = tmp.path().join("elsewhere");
        junction(&root.join(level), &elsewhere);
        let source = WorldScope::Instance("a".into());
        indexed(&pf, &source, "w", &[1]).await;
        let zip = root.join(r"instances\a\w\1-auto.zip");
        write(&zip, b"one");

        let bin = RecordingDisposer::new(tmp.path().join("trash"));
        let deleted = pf
            .delete_source_world_backup(&source, "w", "1-auto.zip", bin.clone())
            .await;
        assert_eq!(io_path(deleted), root.join(level));
        let dest = tmp.path().join("out.zip");
        let exported = pf
            .export_world_backup_archive(&source, "w", "1-auto.zip", &dest, None)
            .await;
        assert_eq!(io_path(exported), root.join(level));
        assert!(bin.seen().is_empty());
        assert!(!dest.exists());
        assert_eq!(std::fs::read(&zip).unwrap(), b"one");
    }
}

/// 联接指向的盘没接上时报错，不当成一份备份都没有。
#[cfg(windows)]
#[tokio::test]
async fn a_junction_to_a_missing_place_is_an_error_instead_of_an_empty_list() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = petalfall_at(tmp.path());
    let root = backups_root(&pf);
    let moved = tmp.path().join("moved");
    junction(&root, &moved);
    std::fs::remove_dir(&moved).unwrap();
    assert_eq!(io_path(pf.list_all_world_backups().await), root);
    assert_eq!(io_path(pf.ensure_world_backups_dir().await), root);
}

fn listed(found: &RecoverableWorlds) -> Vec<(&str, WorldScope, bool, bool, u64)> {
    found
        .worlds
        .iter()
        .map(|w| {
            (
                w.world.as_str(),
                w.source.clone(),
                w.missing,
                w.instance_deleted,
                w.backups[0].created_at,
            )
        })
        .collect()
}

#[tokio::test]
async fn recoverable_worlds_put_missing_ones_first_then_everything_left_elsewhere() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "a");
    world(&saves, "w", "w");
    isolated(&petalfall, "b");
    shared(&petalfall, "1.21.1");
    let (a, b) = (
        WorldScope::Instance("a".into()),
        WorldScope::Instance("b".into()),
    );
    let gone = WorldScope::Instance("已删除".into());
    indexed(&petalfall, &a, "删掉了", &[10, 30]).await;
    indexed(&petalfall, &a, "w", &[50]).await;
    indexed(&petalfall, &b, "x", &[20]).await;
    indexed(&petalfall, &b, "没有备份", &[]).await;
    indexed(&petalfall, &gone, "y", &[40]).await;
    indexed(&petalfall, &WorldScope::Shared, "s", &[25]).await;
    let broken = backups_root(&petalfall)
        .join("instances")
        .join("b")
        .join("坏的");
    write(
        &broken.join(petalfall_instance::BACKUP_INDEX_FILE),
        b"{ broken",
    );

    let found = petalfall.recoverable_worlds("a").await.unwrap();
    assert_eq!(
        listed(&found),
        vec![
            ("删掉了", a.clone(), true, false, 30),
            ("y", gone.clone(), false, true, 40),
            ("s", WorldScope::Shared, false, false, 25),
            ("x", b.clone(), false, false, 20),
        ],
        "a 自己还在的 w 与一份备份都没有的不列"
    );
    let first = &found.worlds[0];
    assert_eq!(
        first
            .backups
            .iter()
            .map(|b| b.created_at)
            .collect::<Vec<_>>(),
        vec![30, 10]
    );
    assert_eq!(first.total_bytes, 40);
    assert_eq!(found.unreadable, vec![broken.clone()]);

    // 不隔离的实例：共用存档里不在的 s 排前面，a 自己还在的 w 对它来说是别处的备份。
    let found = petalfall.recoverable_worlds("1.21.1").await.unwrap();
    assert_eq!(
        listed(&found),
        vec![
            ("s", WorldScope::Shared, true, false, 25),
            ("w", a.clone(), false, false, 50),
            ("y", gone, false, true, 40),
            ("删掉了", a, false, false, 30),
            ("x", b, false, false, 20),
        ]
    );
    assert_eq!(found.unreadable, vec![broken]);
}

#[tokio::test]
async fn recovering_brings_a_backup_from_elsewhere_in_as_a_new_world() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let from = isolated(&petalfall, "a");
    let source = world(&from, "w", "旧的");
    let mut at_backup = snapshot(&source);
    at_backup.remove("session.lock");
    let backup = petalfall
        .backup_world("a", "w", BackupKind::Manual, None)
        .await
        .unwrap()
        .backup;
    let disposer = RecordingDisposer::new(tmp.path().join("trash"));
    assert!(
        petalfall
            .delete_instance_files("a", disposer.clone())
            .await
            .unwrap()
    );
    let saves = isolated(&petalfall, "b");
    let own = world(&saves, "w", "b 的");
    let untouched = snapshot(&own);
    let a = WorldScope::Instance("a".into());

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let outcome = petalfall
        .recover_world("b", &a, "w", &backup.file, Some(&tx))
        .await
        .unwrap();
    assert_eq!(
        outcome,
        RestoreOutcome {
            world: "w (1)".into(),
            previous_in_recycle_bin: false,
        }
    );
    assert_eq!(snapshot(&saves.join("w (1)")), at_backup);
    assert_eq!(snapshot(&own), untouched, "同名的现有存档原样不动");
    assert!(!saves.join(format!("w{RESTORE_SUFFIX}")).exists());
    assert_eq!(
        stages(&drain(&mut rx)),
        vec!["正在校验备份", "正在解压备份"]
    );
    assert_eq!(
        petalfall
            .recover_world("b", &a, "w", &backup.file, None)
            .await
            .unwrap()
            .world,
        "w (2)"
    );
    // 备份留在原处，还能再找回。
    let index = read_backup_index(&BackupLayout::new(petalfall.game_dir()).world_dir(&a, "w"))
        .await
        .unwrap();
    assert_eq!(index.entries.len(), 1);

    let err = petalfall
        .recover_world("b", &a, "w", "1-auto.zip", None)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, CoreError::WorldBackupNotFound { version_id, world, file }
            if version_id == "a" && world == "w" && file == "1-auto.zip"),
        "{err:?}"
    );
    let err = petalfall
        .recover_world(
            "b",
            &WorldScope::Instance("..".into()),
            "w",
            &backup.file,
            None,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, CoreError::Instance(InstanceError::InvalidId { .. })),
        "{err:?}"
    );
    assert!(disposer.seen().iter().all(|path| !path.starts_with(&saves)));
}

#[tokio::test]
async fn a_world_deleted_in_the_game_comes_back_under_its_own_name() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let saves = isolated(&petalfall, "a");
    let dir = world(&saves, "w", "w");
    let mut at_backup = snapshot(&dir);
    at_backup.remove("session.lock");
    let backup = petalfall
        .backup_world("a", "w", BackupKind::Auto, None)
        .await
        .unwrap()
        .backup;
    std::fs::remove_dir_all(&dir).unwrap();

    let source = petalfall.recoverable_worlds("a").await.unwrap().worlds[0]
        .source
        .clone();
    let outcome = petalfall
        .recover_world("a", &source, "w", &backup.file, None)
        .await
        .unwrap();
    assert_eq!(outcome.world, "w");
    assert_eq!(snapshot(&dir), at_backup);
    assert!(
        petalfall
            .recoverable_worlds("a")
            .await
            .unwrap()
            .worlds
            .is_empty()
    );
}
