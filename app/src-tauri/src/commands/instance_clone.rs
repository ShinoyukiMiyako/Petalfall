//! 复制实例：预检与执行。执行是长任务，进度经 core-event 推送并带 `task_id`；换位提交开始之后不再理会取消。

use petalfall_core::{CloneOutcome, ClonePreview, EventSink};
use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, State};

use crate::commands::error::clone_blocker_json;
use crate::commands::instances::{
    drop_namesake_pins, instance_error, InstanceActivity, InstanceLocks,
};
use crate::commands::tasks::ensure_game_dir;
use crate::commands::CommandError;
use crate::events::CoreEventForwarder;
use crate::facade::Facade;
use crate::tasks::TaskRegistry;

/// 复制前的预检结果。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ClonePreviewDto {
    pub id: String,
    /// 要复制的字节数与文件数，不随复制的部分已去掉。
    pub bytes: u64,
    pub files: u64,
    /// 游戏目录所在盘的剩余空间。
    pub available_bytes: u64,
    /// 实例隔离；为 false 时副本与原实例共用 Mod 与存档。
    pub isolated: bool,
    /// 拦着复制的问题，每项形状同 [`clone_blocker_json`](crate::commands::error::clone_blocker_json)。
    pub blockers: Vec<Value>,
}

/// 一次复制的结果。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CloneOutcomeDto {
    pub id: String,
    pub new_id: String,
    pub bytes: u64,
    pub files: u64,
}

impl From<CloneOutcome> for CloneOutcomeDto {
    fn from(outcome: CloneOutcome) -> Self {
        Self {
            id: outcome.id,
            new_id: outcome.new_id,
            bytes: outcome.bytes,
            files: outcome.files,
        }
    }
}

pub(crate) fn clone_preview_dto(preview: ClonePreview) -> ClonePreviewDto {
    ClonePreviewDto {
        blockers: preview.blockers.iter().map(clone_blocker_json).collect(),
        id: preview.id,
        bytes: preview.bytes,
        files: preview.files,
        available_bytes: preview.available_bytes,
        isolated: preview.isolated,
    }
}

/// 复制前的预检，不写盘、不占实例。
#[tauri::command]
pub async fn preview_instance_clone(
    id: String,
    facade: State<'_, Facade>,
) -> Result<ClonePreviewDto, CommandError> {
    preview_instance_clone_with(&facade, &id).await
}

async fn preview_instance_clone_with(
    facade: &Facade,
    id: &str,
) -> Result<ClonePreviewDto, CommandError> {
    let preview = facade
        .snapshot()
        .await
        .preview_instance_clone(id)
        .await
        .map_err(instance_error)?;
    Ok(clone_preview_dto(preview))
}

/// 复制实例（长任务）。新名字按命名规则校验（invalid_argument，detail.rule）；实例在忙报 instance_busy；
/// 被拦下报 instance_clone_blocked；切换过游戏目录报 game_dir_changed。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn clone_instance(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    id: String,
    new_name: String,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
) -> Result<CloneOutcomeDto, CommandError> {
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = clone_instance_with(
        &facade,
        &tasks,
        &locks,
        &task_id,
        &game_dir,
        &id,
        &new_name,
        events.sink(),
    )
    .await;
    events.finish().await;
    crate::textures::refresh_on_success(&app, &outcome).await;
    outcome
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn clone_instance_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    id: &str,
    new_name: &str,
    events: &EventSink,
) -> Result<CloneOutcomeDto, CommandError> {
    let snapshot = facade.snapshot().await;
    // 先于查名与占锁：换了目录时该报的是目录换了，而不是新目录里恰好重名或被占着。
    ensure_game_dir(&snapshot, game_dir)?;
    // 名字在占锁之前查：新名字是一个正在运行的实例时，该报的是名字已被占用，而不是那个实例在忙。门面开工后在
    // 占住名字的情况下还会再查一次，挡住这里查完之后才冒出来的同名实例。
    snapshot
        .check_new_instance_name(new_name)
        .await
        .map_err(instance_error)?;
    let locks = locks.in_dir(snapshot.game_dir());
    let _source = locks.acquire(id, InstanceActivity::Cloning)?;
    // 新名字也占住：复制进行中，别的命令不能抢先用这个名字新建、导入或改名。与源同键（不分大小写）时不另占，否则
    // 会被自己的复制挡住；这时源在的话上面的名字校验已报重名，源不在的话门面报实例不存在。
    let _arrival = if id.to_lowercase() == new_name.to_lowercase() {
        None
    } else {
        Some(locks.acquire(new_name, InstanceActivity::Installing)?)
    };
    let task = tasks.register(task_id)?;
    let petalfall = snapshot.with_cancel(task.token().clone());
    // 不走 TaskHandle::run：门面在换位提交之前自己看令牌，提交一旦开始就要做完；宽限期满丢弃 future 只是不再等它，
    // 后台线程照样把暂存换成新实例，用户却收到「已取消」，新名字的占用也提前放开了。
    let outcome = petalfall
        .clone_instance_files(id, new_name, Some(events))
        .await
        .map_err(instance_error)?;
    // 新实例目录是这次建出来的：配置里与它同名的旧固定只可能来自落樱之外删掉的同名旧实例，留着的话副本一出现就是固定的。
    drop_namesake_pins(facade, petalfall.game_dir(), &outcome.new_id, task_id).await;
    Ok(outcome.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    use petalfall_core::{
        BrokenReason, CloneBlocker, CoreEvent, InstallPhase, IsolationPolicy, NotReadyReason,
        Petalfall, PetalfallConfig,
    };
    use serde_json::json;

    use crate::commands::error::code;
    use crate::commands::tasks::{assert_game_dir_changed, current_game_dir, disk_state};

    const SOURCE: &str = "生存";
    const COPY: &str = "生存 副本";
    const TASK: &str = "clone-1";

    const SOURCE_JSON: &str = r#"{"id":"生存","type":"release","mainClass":"M"}"#;
    const CLIENT_JAR: &[u8] = b"client";
    const MOD_JAR: &[u8] = b"mod-bytes";

    struct Env {
        dir: tempfile::TempDir,
        facade: Facade,
        tasks: TaskRegistry,
        locks: InstanceLocks,
    }

    impl Env {
        /// 全量隔离的游戏目录，里面一个原版实例「生存」：版本 JSON、客户端 jar 与 mods 下一个 Mod。
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let config = PetalfallConfig {
                game_directory: Some(dir.path().join(".minecraft")),
                ..PetalfallConfig::default()
            };
            let mut petalfall = Petalfall::open(
                config,
                dir.path().to_path_buf(),
                dir.path().join("config.json"),
            )
            .unwrap();
            petalfall.set_isolation_policy(IsolationPolicy::All);
            let env = Self {
                facade: Facade::new(petalfall),
                dir,
                tasks: TaskRegistry::default(),
                locks: InstanceLocks::default(),
            };
            let source = env.instance_dir(SOURCE);
            std::fs::create_dir_all(source.join("mods")).unwrap();
            std::fs::write(source.join(format!("{SOURCE}.json")), SOURCE_JSON).unwrap();
            std::fs::write(source.join(format!("{SOURCE}.jar")), CLIENT_JAR).unwrap();
            std::fs::write(source.join("mods").join("a.jar"), MOD_JAR).unwrap();
            env
        }

        fn game_dir(&self) -> PathBuf {
            self.dir.path().join(".minecraft")
        }

        fn instance_dir(&self, id: &str) -> PathBuf {
            self.game_dir().join("versions").join(id)
        }

        /// 复制的暂存区里此刻剩下的条目（暂存区还没建出来时为空）。
        fn staging_leftovers(&self) -> Vec<PathBuf> {
            match std::fs::read_dir(self.game_dir().join(".petalfall").join("cloning")) {
                Ok(entries) => entries.map(|entry| entry.unwrap().path()).collect(),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
                Err(err) => panic!("读不了复制暂存区：{err}"),
            }
        }

        async fn clone_as(
            &self,
            game_dir: &str,
            new_name: &str,
            events: &EventSink,
        ) -> Result<CloneOutcomeDto, CommandError> {
            clone_instance_with(
                &self.facade,
                &self.tasks,
                &self.locks,
                TASK,
                game_dir,
                SOURCE,
                new_name,
                events,
            )
            .await
        }

        async fn clone_to(&self, new_name: &str) -> Result<CloneOutcomeDto, CommandError> {
            let (events, _rx) = sink();
            let game_dir = current_game_dir(&self.facade).await;
            self.clone_as(&game_dir, new_name, &events).await
        }

        /// 命令被拒之后的共同结局：任务没登记、两个名字都没占着、源原样、没有新实例与暂存残留。
        fn assert_untouched(&self, before: &std::collections::BTreeMap<String, Option<Vec<u8>>>) {
            assert!(!self.tasks.is_running(TASK), "被拒时不登记任务");
            assert_eq!(self.locks.occupancy(SOURCE), (None, None));
            assert_eq!(self.locks.occupancy(COPY), (None, None));
            assert_eq!(&disk_state(&self.instance_dir(SOURCE)), before);
            assert!(!self.instance_dir(COPY).exists());
            assert_eq!(self.staging_leftovers(), Vec::<PathBuf>::new());
        }
    }

    fn sink() -> (EventSink, tokio::sync::mpsc::UnboundedReceiver<CoreEvent>) {
        tokio::sync::mpsc::unbounded_channel::<CoreEvent>()
    }

    /// 相对路径统一成 `/` 分隔，拦截项里的路径按平台分隔符给出。
    fn slash_paths(paths: &Value) -> Vec<String> {
        paths
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p.as_str().unwrap().replace('\\', "/"))
            .collect()
    }

    #[cfg(windows)]
    fn link_dir(link: &Path, target: &Path) {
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

    #[cfg(unix)]
    fn link_dir(link: &Path, target: &Path) {
        std::fs::create_dir_all(target).unwrap();
        std::os::unix::fs::symlink(target, link).unwrap();
    }

    /// 预检结果原样搬进 DTO，拦截项逐个按 clone_blocker_json 的形状给出、次序不变。
    #[test]
    fn preview_dto_carries_every_blocker_in_order() {
        let dto = clone_preview_dto(ClonePreview {
            id: SOURCE.into(),
            bytes: 4096,
            files: 3,
            available_bytes: 100,
            isolated: false,
            blockers: vec![
                CloneBlocker::NotReady {
                    reason: NotReadyReason::Broken(BrokenReason::MissingJson),
                },
                CloneBlocker::Links(vec![PathBuf::from("saves/链接")]),
                CloneBlocker::InsufficientSpace {
                    needed: 268_439_552,
                    available: 100,
                },
            ],
        });
        assert_eq!(
            dto,
            ClonePreviewDto {
                id: SOURCE.into(),
                bytes: 4096,
                files: 3,
                available_bytes: 100,
                isolated: false,
                blockers: vec![
                    json!({ "kind": "not_ready", "reason": { "kind": "missing_json" } }),
                    json!({ "kind": "links", "paths": ["saves/链接"] }),
                    json!({ "kind": "insufficient_space", "needed": 268_439_552_u64, "available": 100 }),
                ],
            }
        );
        assert_eq!(
            serde_json::to_value(&dto).unwrap(),
            json!({
                "id": SOURCE,
                "bytes": 4096,
                "files": 3,
                "available_bytes": 100,
                "isolated": false,
                "blockers": dto.blockers,
            })
        );
    }

    /// 预检不写盘：给出要复制的大小、文件数、可用空间与隔离；实例不在报 version_not_installed。
    #[tokio::test]
    async fn preview_reports_size_and_isolation_without_writing() {
        let env = Env::new();
        let before = disk_state(&env.instance_dir(SOURCE));

        let preview = preview_instance_clone_with(&env.facade, SOURCE)
            .await
            .unwrap();
        assert_eq!(preview.id, SOURCE);
        assert_eq!(
            preview.bytes,
            (SOURCE_JSON.len() + CLIENT_JAR.len() + MOD_JAR.len()) as u64
        );
        assert_eq!(preview.files, 3);
        assert!(preview.available_bytes > 0);
        assert!(preview.isolated);
        assert_eq!(preview.blockers, Vec::<Value>::new());
        assert_eq!(disk_state(&env.instance_dir(SOURCE)), before);

        let err = preview_instance_clone_with(&env.facade, "不存在")
            .await
            .unwrap_err();
        assert_eq!(err.code, code::VERSION_NOT_INSTALLED);
        assert_eq!(err.detail.unwrap()["id"], "不存在");
    }

    /// 复制成功：实例库里多出副本，版本 JSON 的 id、jar 名跟着新名字，Mod 照搬，源逐字节不变；配置里与副本同名的
    /// 旧固定去掉、源的固定留着；进度事件带着复制的步骤表；任务与两个名字的占用都放开。源被别的实例当作基底、另有
    /// 一份复制在读它时照样能复制。
    #[tokio::test]
    async fn clone_adds_the_copy_and_leaves_the_source_untouched() {
        let env = Env::new();
        env.facade
            .update(|petalfall| {
                petalfall.set_sidebar_pins(vec![SOURCE.into(), COPY.into()]);
                Ok::<_, CommandError>(())
            })
            .await
            .unwrap();
        let before = disk_state(&env.instance_dir(SOURCE));
        let other_clone = env
            .locks
            .acquire(SOURCE, InstanceActivity::Cloning)
            .unwrap();
        let as_base = env
            .locks
            .acquire_with_bases("别的", InstanceActivity::Launching, &[SOURCE.into()])
            .unwrap();
        let (events, mut rx) = sink();

        let game_dir = current_game_dir(&env.facade).await;
        let outcome = env.clone_as(&game_dir, COPY, &events).await.unwrap();
        assert_eq!(
            outcome,
            CloneOutcomeDto {
                id: SOURCE.into(),
                new_id: COPY.into(),
                bytes: (SOURCE_JSON.len() + CLIENT_JAR.len() + MOD_JAR.len()) as u64,
                files: 3,
            }
        );

        let snapshot = env.facade.snapshot().await;
        assert_eq!(
            snapshot.instance_names().await.unwrap(),
            vec![SOURCE.to_owned(), COPY.to_owned()]
        );
        let copy = env.instance_dir(COPY);
        let json: Value =
            serde_json::from_slice(&std::fs::read(copy.join(format!("{COPY}.json"))).unwrap())
                .unwrap();
        assert_eq!(json["id"], COPY);
        assert!(!copy.join(format!("{SOURCE}.json")).exists());
        assert_eq!(
            std::fs::read(copy.join(format!("{COPY}.jar"))).unwrap(),
            CLIENT_JAR
        );
        assert!(!copy.join(format!("{SOURCE}.jar")).exists());
        assert_eq!(
            std::fs::read(copy.join("mods").join("a.jar")).unwrap(),
            MOD_JAR
        );
        assert_eq!(disk_state(&env.instance_dir(SOURCE)), before);
        assert_eq!(env.staging_leftovers(), Vec::<PathBuf>::new());

        assert_eq!(
            env.facade.read().await.config().sidebar_pins,
            vec![SOURCE.to_owned()]
        );

        let mut plans = Vec::new();
        while let Ok(event) = rx.try_recv() {
            if let CoreEvent::Phase { plan, .. } = event {
                plans.push(plan);
            }
        }
        assert!(!plans.is_empty(), "复制应推送步骤事件");
        assert!(plans
            .iter()
            .all(|plan| plan == &[InstallPhase::CloneCopy, InstallPhase::CloneCommit]));

        assert!(!env.tasks.is_running(TASK));
        assert_eq!(env.locks.occupancy(COPY), (None, None));
        assert_eq!(
            env.locks.holding(InstanceActivity::Cloning),
            vec![SOURCE.to_owned()],
            "只剩另一份复制的占用"
        );
        drop((other_clone, as_base));
        assert_eq!(env.locks.occupancy(SOURCE), (None, None));
    }

    /// 源在运行、在改动或正被改名时不能复制，新名字正被别的事占着时也不能：报 instance_busy 并指明是谁在忙，
    /// 不登记任务、不占名字、什么都不写。
    #[tokio::test]
    async fn a_busy_source_or_name_refuses_before_anything_is_written() {
        let env = Env::new();
        let before = disk_state(&env.instance_dir(SOURCE));

        for (activity, wire) in [
            (InstanceActivity::Running, "running"),
            (InstanceActivity::Modifying, "modifying"),
            (InstanceActivity::Renaming, "renaming"),
        ] {
            let held = env.locks.acquire(SOURCE, activity).unwrap();
            let err = env.clone_to(COPY).await.unwrap_err();
            assert_eq!(err.code, code::INSTANCE_BUSY);
            assert_eq!(
                err.detail.unwrap(),
                json!({ "id": SOURCE, "activity": wire })
            );
            assert_eq!(env.locks.occupancy(SOURCE).0, Some(activity));
            drop(held);
            env.assert_untouched(&before);
        }

        let arriving = env
            .locks
            .acquire(COPY, InstanceActivity::Installing)
            .unwrap();
        let err = env.clone_to(COPY).await.unwrap_err();
        assert_eq!(err.code, code::INSTANCE_BUSY);
        assert_eq!(
            err.detail.unwrap(),
            json!({ "id": COPY, "activity": "installing" })
        );
        assert_eq!(
            env.locks.occupancy(SOURCE),
            (None, None),
            "被新名字挡住时源的占用一并放开"
        );
        drop(arriving);
        env.assert_untouched(&before);
    }

    /// 新名字不合法或与现有实例重名（含源自己、只差大小写）时报 invalid_argument，detail 带规则码；先于占锁，
    /// 重名的那个实例正在运行时报的也是重名。
    #[tokio::test]
    async fn an_invalid_name_is_refused_with_its_rule() {
        let env = Env::new();
        std::fs::create_dir_all(env.instance_dir("alpha")).unwrap();
        std::fs::write(
            env.instance_dir("alpha").join("alpha.json"),
            r#"{"id":"alpha","type":"release","mainClass":"M"}"#,
        )
        .unwrap();
        let before = disk_state(&env.instance_dir(SOURCE));
        let alpha_running = env
            .locks
            .acquire("alpha", InstanceActivity::Running)
            .unwrap();

        for (name, rule) in [
            ("坏/名字", "illegal_char"),
            ("", "empty"),
            (SOURCE, "duplicate"),
            ("ALPHA", "duplicate"),
        ] {
            let err = env.clone_to(name).await.unwrap_err();
            assert_eq!(err.code, code::INVALID_ARGUMENT, "{name}：{err:?}");
            assert_eq!(
                err.detail.unwrap(),
                json!({ "field": "name", "rule": rule, "name": name })
            );
            env.assert_untouched(&before);
            assert_eq!(
                env.locks.occupancy("ALPHA").0,
                Some(InstanceActivity::Running)
            );
        }
        drop(alpha_running);
    }

    /// 发起后切换了游戏目录：报 game_dir_changed，先于名字与占用的检查（源此刻在运行也一样），什么都不动。
    #[tokio::test]
    async fn a_switched_game_directory_is_refused_first() {
        let env = Env::new();
        let before = disk_state(&env.instance_dir(SOURCE));
        let elsewhere = env
            .dir
            .path()
            .join("别处")
            .join(".minecraft")
            .display()
            .to_string();
        let (events, _rx) = sink();

        let err = env.clone_as(&elsewhere, COPY, &events).await.unwrap_err();
        assert_game_dir_changed(&err, &elsewhere, &env.game_dir());
        env.assert_untouched(&before);

        let running = env
            .locks
            .acquire(SOURCE, InstanceActivity::Running)
            .unwrap();
        let err = env
            .clone_as(&elsewhere, "坏/名字", &events)
            .await
            .unwrap_err();
        assert_game_dir_changed(&err, &elsewhere, &env.game_dir());
        drop(running);
        env.assert_untouched(&before);
    }

    /// 实例里有目录联接（或符号链接）：预检列出它，执行报 instance_clone_blocked，detail 是 `{ id, blocker }`，
    /// blocker 与预检的那一项相同；不登记任务、不留新实例与暂存。
    #[tokio::test]
    async fn a_link_inside_the_instance_blocks_the_clone() {
        let env = Env::new();
        link_dir(
            &env.instance_dir(SOURCE).join("mods").join("linked"),
            &env.dir.path().join("别处"),
        );

        let preview = preview_instance_clone_with(&env.facade, SOURCE)
            .await
            .unwrap();
        assert_eq!(preview.blockers.len(), 1, "{:?}", preview.blockers);
        let blocker = preview.blockers[0].clone();
        assert_eq!(blocker["kind"], "links");
        assert_eq!(
            slash_paths(&blocker["paths"]),
            vec!["mods/linked".to_owned()]
        );

        let err = env.clone_to(COPY).await.unwrap_err();
        assert_eq!(err.code, code::INSTANCE_CLONE_BLOCKED);
        assert_eq!(
            err.detail.unwrap(),
            json!({ "id": SOURCE, "blocker": blocker })
        );
        assert!(!env.tasks.is_running(TASK));
        assert_eq!(env.locks.occupancy(SOURCE), (None, None));
        assert_eq!(env.locks.occupancy(COPY), (None, None));
        assert!(!env.instance_dir(COPY).exists());
        assert_eq!(env.staging_leftovers(), Vec::<PathBuf>::new());
    }

    /// 取消：报 cancelled，没有新实例、暂存已删，源逐字节不变，配置里的固定不动，任务与占用都放开。取消在登记之前
    /// 到达时，登记拿到的就是已取消的令牌，与复制途中取消走同一条路。
    #[tokio::test]
    async fn a_cancelled_clone_leaves_no_copy_behind() {
        let env = Env::new();
        env.facade
            .update(|petalfall| {
                petalfall.set_sidebar_pins(vec![SOURCE.into(), COPY.into()]);
                Ok::<_, CommandError>(())
            })
            .await
            .unwrap();
        let before = disk_state(&env.instance_dir(SOURCE));
        assert!(!env.tasks.cancel(TASK));

        let err = env.clone_to(COPY).await.unwrap_err();
        assert_eq!(err.code, code::CANCELLED, "{err:?}");
        env.assert_untouched(&before);
        assert_eq!(
            env.facade.snapshot().await.instance_names().await.unwrap(),
            vec![SOURCE.to_owned()]
        );
        assert_eq!(
            env.facade.read().await.config().sidebar_pins,
            vec![SOURCE.to_owned(), COPY.to_owned()],
            "没建出副本时不动配置"
        );
    }
}
