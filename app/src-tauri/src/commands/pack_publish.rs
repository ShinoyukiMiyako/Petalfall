//! 服主发布自托管签名整合包的预览与发布长任务命令。
//!
//! 暴露 2 条发布工具 IPC 命令：
//! - [`preview_pack_publish`]：只读预览，不占实例锁、不登记任务。
//! - [`publish_pack`]：长任务（归属 `modpack_export` 类别），核对 `game_dir`、占 `Modifying` 锁、
//!   登记 `TaskRegistry` 并转发 `CoreEvent` 进度，完成后登记产物目录供「打开文件夹」使用。
//!
//! 口令参数只经 IPC 传入后端，严禁写入日志、错误 `detail` 或磁盘。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use petalfall_base::minisign::SignerKey;
use petalfall_core::pack_signed::publish::{PublishOutcome, PublishPreview};
use petalfall_core::pack_signed::{
    FileSource, PublishGroup, PublishOptions, PublishServer, PublisherState, SyncPolicy,
};
use petalfall_core::{EventSink, PackLoader, PackLoaderKind};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::{AppHandle, State};

use crate::commands::instances::{ExportedFiles, InstanceActivity, InstanceLocks};
use crate::commands::pack_publish_keys::PublisherDto;
use crate::commands::pack_signed::{SignedLoaderDto, SignedServerDto, SignerDto};
use crate::commands::tasks::ensure_game_dir;
use crate::commands::CommandError;
use crate::events::CoreEventForwarder;
use crate::facade::Facade;
use crate::tasks::TaskRegistry;

// ---------------------------------------------------------------- DTO

/// 发布预览中可纳入的一个顶层目录或根文件及其策略统计。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PublishDirDto {
    pub entry: String,
    pub policy: SyncPolicy,
    pub allowed: Vec<SyncPolicy>,
    pub files: u64,
    pub bytes: u64,
    pub included: bool,
}

/// 发布预览中待发布的一个文件条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PublishFileDto {
    pub path: String,
    pub size: u64,
    pub source: FileSource,
    pub group: Option<String>,
    /// 作者不允许第三方分发的 CurseForge 文件：订阅者下载它依赖「自动下载受限的 CurseForge 文件」。
    pub restricted: bool,
}

/// 发布配置中的可选组定义（同时用于前端传参与回显已保存配置）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishGroupArg {
    pub id: String,
    pub name: String,
    pub summary: Option<String>,
    pub default: bool,
}

/// 前端提交及实例持久化保存的发布参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishOptionsArg {
    pub pack_id: String,
    pub name: String,
    pub summary: Option<String>,
    pub homepage: Option<String>,
    pub manifest_url: String,
    pub files_base: Option<String>,
    pub include: Vec<String>,
    pub policies: BTreeMap<String, SyncPolicy>,
    pub groups: Vec<PublishGroupArg>,
    pub file_groups: BTreeMap<String, String>,
    pub servers: Vec<SignedServerDto>,
    pub version: Option<String>,
    pub notes: Option<String>,
    pub valid_days: Option<u32>,
    pub retired: bool,
    pub moved_to: Option<String>,
    pub memory_mb: Option<u32>,
    pub java_major: Option<u32>,
    pub self_host_all: bool,
}

/// 打开发布弹窗时的预览数据。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PublishPreviewDto {
    pub instance_id: String,
    pub minecraft: String,
    pub loader: Option<SignedLoaderDto>,
    pub entries: Vec<PublishDirDto>,
    pub files: Vec<PublishFileDto>,
    pub saved: Option<PublishOptionsArg>,
    pub publisher: Option<PublisherDto>,
    /// 此刻无法发布的原因，与命令错误同形状（`modpack_export_unsupported`）；可发布为 null。
    pub blocked: Option<CommandError>,
}

/// 发布长任务完成后的产物汇总。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PublishOutcomeDto {
    pub destination: String,
    pub epoch: u64,
    pub serial: u64,
    pub link: String,
    pub new_files: u64,
    pub new_bytes: u64,
    pub platform_files: u64,
    pub owner_files: u64,
}

// ---------------------------------------------------------------- 命令

/// 扫描实例可发布目录与文件、向 Modrinth 与 CurseForge 反查来源并返回上次保存的配置与发布者状态。
#[tauri::command]
pub async fn preview_pack_publish(
    id: String,
    facade: State<'_, Facade>,
) -> Result<PublishPreviewDto, CommandError> {
    preview_pack_publish_with(&facade, &id).await
}

pub(crate) async fn preview_pack_publish_with(
    facade: &Facade,
    id: &str,
) -> Result<PublishPreviewDto, CommandError> {
    let id = require_instance_id(id)?;
    let petalfall = facade.snapshot().await;
    let preview = petalfall.preview_pack_publish(id).await?;
    Ok(preview_dto(preview))
}

/// 将实例发布为签名整合包产物目录（长任务，归属 `modpack_export` 类别）。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn publish_pack(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    id: String,
    options: PublishOptionsArg,
    passphrase: String,
    destination: String,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
    exports: State<'_, ExportedFiles>,
) -> Result<PublishOutcomeDto, CommandError> {
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = publish_pack_with(
        &facade,
        &tasks,
        &locks,
        &task_id,
        &game_dir,
        &id,
        options,
        &passphrase,
        &destination,
        events.sink(),
    )
    .await;
    events.finish().await;
    if let Ok(done) = &outcome {
        exports.record(Path::new(&done.destination));
    }
    outcome
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn publish_pack_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    id: &str,
    options: PublishOptionsArg,
    passphrase: &str,
    destination: &str,
    events: &EventSink,
) -> Result<PublishOutcomeDto, CommandError> {
    let id = require_instance_id(id)?;
    if passphrase.is_empty() {
        return Err(
            CommandError::invalid_argument("口令不能为空").with_detail(json!({
                "field": "passphrase",
                "rule": "empty",
            })),
        );
    }
    let dest_path = validate_destination(destination)?;
    let core_options = options_from_arg(options);

    let snapshot = facade.snapshot().await;
    ensure_game_dir(&snapshot, game_dir)?;
    let _guard = locks
        .in_dir(snapshot.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    let task = tasks.register(task_id)?;
    let petalfall = snapshot.with_cancel(task.token().clone());

    let outcome = task
        .run(async {
            Ok(petalfall
                .publish_pack(id, &core_options, passphrase, &dest_path, Some(events))
                .await?)
        })
        .await?;
    Ok(outcome_dto(outcome))
}

// ---------------------------------------------------------------- 参数与 DTO 转换

fn require_instance_id(id: &str) -> Result<&str, CommandError> {
    if id.trim().is_empty() {
        return Err(
            CommandError::invalid_argument("实例 id 不能为空").with_detail(json!({
                "field": "id",
                "rule": "empty",
            })),
        );
    }
    Ok(id)
}

fn validate_destination(raw: &str) -> Result<PathBuf, CommandError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(
            CommandError::invalid_argument("发布目标文件夹不能为空").with_detail(json!({
                "field": "destination",
                "rule": "empty",
            })),
        );
    }
    let path = PathBuf::from(trimmed);
    if !path.is_absolute() {
        return Err(
            CommandError::invalid_argument("发布目标文件夹必须是完整路径").with_detail(json!({
                "field": "destination",
                "rule": "relative",
            })),
        );
    }
    Ok(path)
}

fn loader_dto(loader: PackLoader) -> SignedLoaderDto {
    let kind = match loader.kind {
        PackLoaderKind::Fabric => "fabric",
        PackLoaderKind::Quilt => "quilt",
        PackLoaderKind::Forge => "forge",
        PackLoaderKind::NeoForge => "neoforge",
    };
    SignedLoaderDto {
        kind: kind.to_owned(),
        version: loader.version,
    }
}

fn signer_dto_from_base64(raw: &str) -> SignerDto {
    match SignerKey::from_base64(raw) {
        Ok(key) => SignerDto {
            key: key.as_base64().to_owned(),
            key_id: key.key_id_hex(),
            fingerprint: key.fingerprint(),
        },
        Err(_) => SignerDto {
            key: raw.to_owned(),
            key_id: String::new(),
            fingerprint: String::new(),
        },
    }
}

fn publisher_dto(state: PublisherState) -> PublisherDto {
    PublisherDto {
        pack_id: state.pack_id,
        signer: signer_dto_from_base64(&state.signer),
        backup_keys: state
            .backup_keys
            .iter()
            .map(|k| signer_dto_from_base64(k))
            .collect(),
        epoch: state.epoch,
        serial: state.serial,
        manifest_url: state.manifest_url,
        files_base: state.files_base,
        backup_exported: state.backup_exported_at > 0,
    }
}

fn options_to_arg(options: PublishOptions) -> PublishOptionsArg {
    PublishOptionsArg {
        pack_id: options.pack_id,
        name: options.name,
        summary: options.summary,
        homepage: options.homepage,
        manifest_url: options.manifest_url,
        files_base: options.files_base,
        include: options.include,
        policies: options.policies,
        groups: options
            .groups
            .into_iter()
            .map(|g| PublishGroupArg {
                id: g.id,
                name: g.name,
                summary: g.summary,
                default: g.default,
            })
            .collect(),
        file_groups: options.file_groups,
        servers: options
            .servers
            .into_iter()
            .map(|s| SignedServerDto {
                name: s.name,
                address: s.address,
            })
            .collect(),
        version: options.version,
        notes: options.notes,
        valid_days: options.valid_days,
        retired: options.retired,
        moved_to: options.moved_to,
        memory_mb: options.memory_mb,
        java_major: options.java_major,
        self_host_all: options.self_host_all,
    }
}

pub(crate) fn options_from_arg(arg: PublishOptionsArg) -> PublishOptions {
    PublishOptions {
        pack_id: arg.pack_id,
        name: arg.name,
        summary: arg.summary,
        homepage: arg.homepage,
        manifest_url: arg.manifest_url,
        files_base: arg.files_base,
        include: arg.include,
        policies: arg.policies,
        groups: arg
            .groups
            .into_iter()
            .map(|g| PublishGroup {
                id: g.id,
                name: g.name,
                summary: g.summary,
                default: g.default,
            })
            .collect(),
        file_groups: arg.file_groups,
        servers: arg
            .servers
            .into_iter()
            .map(|s| PublishServer {
                name: s.name,
                address: s.address,
            })
            .collect(),
        version: arg.version,
        notes: arg.notes,
        valid_days: arg.valid_days,
        retired: arg.retired,
        moved_to: arg.moved_to,
        memory_mb: arg.memory_mb,
        java_major: arg.java_major,
        self_host_all: arg.self_host_all,
    }
}

fn preview_dto(preview: PublishPreview) -> PublishPreviewDto {
    PublishPreviewDto {
        instance_id: preview.instance_id,
        minecraft: preview.minecraft,
        loader: preview.loader.map(loader_dto),
        entries: preview
            .entries
            .into_iter()
            .map(|e| PublishDirDto {
                entry: e.entry,
                policy: e.policy,
                allowed: e.allowed,
                files: e.files,
                bytes: e.bytes,
                included: e.included,
            })
            .collect(),
        files: preview
            .files
            .into_iter()
            .map(|f| PublishFileDto {
                path: f.path,
                size: f.size,
                source: f.source,
                group: f.group,
                restricted: f.restricted,
            })
            .collect(),
        saved: preview.saved.map(options_to_arg),
        publisher: preview.publisher.map(publisher_dto),
        blocked: preview.blocked.as_ref().map(CommandError::describe),
    }
}

fn outcome_dto(outcome: PublishOutcome) -> PublishOutcomeDto {
    PublishOutcomeDto {
        destination: outcome.destination.display().to_string(),
        epoch: outcome.epoch,
        serial: outcome.serial,
        link: outcome.link,
        new_files: outcome.new_files,
        new_bytes: outcome.new_bytes,
        platform_files: outcome.platform_files,
        owner_files: outcome.owner_files,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use petalfall_base::minisign::generate_key;
    use petalfall_core::pack_signed::publish::PublishFilePreview;
    use petalfall_core::pack_signed::PublisherState;
    use petalfall_core::{CoreError, CoreEvent, ExportBlock, Petalfall, PetalfallConfig};

    use super::*;
    use crate::commands::error::code;
    use crate::commands::tasks::{assert_game_dir_changed, current_game_dir};

    const ID: &str = "cmd-publish-inst";
    const FABRIC_JSON: &str = r#"{"id":"cmd-publish-inst","inheritsFrom":"1.21.1","type":"release",
        "mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient",
        "libraries":[{"name":"net.fabricmc:fabric-loader:0.16.10"}]}"#;
    const SECRET_PASS: &str = "ultra-secret-passphrase-never-leak";

    async fn setup_facade() -> (tempfile::TempDir, Facade) {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let mc = tmp.path().join("mc");
        let version_dir = mc.join("versions").join(ID);
        std::fs::create_dir_all(version_dir.join("config")).unwrap();
        std::fs::write(version_dir.join(format!("{ID}.json")), FABRIC_JSON).unwrap();
        std::fs::write(version_dir.join("config/app.toml"), b"mode = 1\n").unwrap();

        let main_key = generate_key(SECRET_PASS).unwrap();
        let backup_key = generate_key(SECRET_PASS).unwrap();
        let pub_dir = data.join("sync-publisher").join("lotus-cmd");
        std::fs::create_dir_all(&pub_dir).unwrap();
        let state = PublisherState {
            schema: 1,
            pack_id: "lotus-cmd".into(),
            signer: main_key.public.as_base64().to_owned(),
            backup_keys: vec![backup_key.public.as_base64().to_owned()],
            epoch: 1,
            serial: 0,
            manifest_url: None,
            files_base: None,
            published_files: BTreeSet::new(),
            backup_exported_at: 1_767_225_600,
        };
        std::fs::write(
            pub_dir.join("state.json"),
            serde_json::to_vec_pretty(&state).unwrap(),
        )
        .unwrap();
        std::fs::write(pub_dir.join("signer.key"), main_key.secret.0.as_bytes()).unwrap();

        let config = PetalfallConfig {
            game_directory: Some(mc),
            ..PetalfallConfig::default()
        };
        let petalfall = Petalfall::open(config, data.clone(), data.join("config.json")).unwrap();
        (tmp, Facade::new(petalfall))
    }

    fn sample_args() -> PublishOptionsArg {
        PublishOptionsArg {
            pack_id: "lotus-cmd".into(),
            name: "莲华测试".into(),
            summary: None,
            homepage: None,
            manifest_url: "https://pack.example.org/manifest.json".into(),
            files_base: Some("https://pack.example.org/files/".into()),
            include: vec!["config".into()],
            policies: BTreeMap::from([("config".into(), SyncPolicy::Soft)]),
            groups: Vec::new(),
            file_groups: BTreeMap::new(),
            servers: Vec::new(),
            version: Some("1.0.0".into()),
            notes: None,
            valid_days: None,
            retired: false,
            moved_to: None,
            memory_mb: None,
            java_major: None,
            self_host_all: false,
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn preview_and_publish_commands_round_trip_and_protect_passphrase() {
        let (tmp, facade) = setup_facade().await;
        let tasks = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let game_dir = current_game_dir(&facade).await;

        // 1. 预览返回实例信息与待发布文件。
        let preview = preview_pack_publish_with(&facade, ID).await.unwrap();
        assert_eq!(preview.instance_id, ID);
        assert_eq!(preview.minecraft, "1.21.1");
        assert_eq!(
            preview.loader,
            Some(SignedLoaderDto {
                kind: "fabric".into(),
                version: "0.16.10".into(),
            })
        );
        assert_eq!(preview.blocked, None);
        assert_eq!(preview.files.len(), 1);
        assert_eq!(preview.files[0].path, "config/app.toml");
        assert!(!preview.files[0].restricted);

        // 2. 口令错报 publisher_passphrase_wrong 且绝不在 message/detail 中泄露口令。
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let bad_pass = "wrong-secret-token-xyz";
        let err = publish_pack_with(
            &facade,
            &tasks,
            &locks,
            "pub-wrong-pass",
            &game_dir,
            ID,
            sample_args(),
            bad_pass,
            &tmp.path().join("out-bad").display().to_string(),
            &tx,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::PUBLISHER_PASSPHRASE_WRONG);
        assert!(!err.message.contains(bad_pass));
        assert!(
            !err.detail
                .as_ref()
                .map(|d| d.to_string().contains(bad_pass))
                .unwrap_or(false),
            "错误详情绝不能包含口令"
        );

        // 3. 正确口令发布成功并上报阶段事件，再次预览能回显 saved 与 publisher。
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let dest = tmp.path().join("out-ok");
        let outcome = publish_pack_with(
            &facade,
            &tasks,
            &locks,
            "pub-ok",
            &game_dir,
            ID,
            sample_args(),
            SECRET_PASS,
            &dest.display().to_string(),
            &tx,
        )
        .await
        .unwrap();
        assert_eq!(outcome.epoch, 1);
        assert_eq!(outcome.serial, 1);
        assert_eq!(outcome.new_files, 1);
        assert_eq!(outcome.owner_files, 1);
        assert_eq!(outcome.platform_files, 0);
        assert!(dest.join("manifest.json").is_file());
        assert!(dest.join("manifest.json.minisig").is_file());

        let mut saw_phase = false;
        while let Ok(ev) = rx.try_recv() {
            if matches!(ev, CoreEvent::Phase { .. }) {
                saw_phase = true;
            }
        }
        assert!(saw_phase, "发布长任务应上报阶段事件");

        let preview_after = preview_pack_publish_with(&facade, ID).await.unwrap();
        assert!(preview_after.saved.is_some());
        let publisher = preview_after
            .publisher
            .expect("发布后再次预览应带上发布者状态");
        assert_eq!(publisher.pack_id, "lotus-cmd");
        assert_eq!(publisher.serial, 1);
        assert!(publisher.backup_exported);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn publish_command_enforces_game_dir_lock_and_destination_rules() {
        let (tmp, facade) = setup_facade().await;
        let tasks = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let game_dir = current_game_dir(&facade).await;
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();

        // 相对路径拒绝。
        let err = publish_pack_with(
            &facade,
            &tasks,
            &locks,
            "pub-rel",
            &game_dir,
            ID,
            sample_args(),
            SECRET_PASS,
            "relative/out",
            &tx,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);

        // game_dir 不一致报 game_dir_changed。
        let wrong_dir = tmp.path().join("other-mc").display().to_string();
        let err = publish_pack_with(
            &facade,
            &tasks,
            &locks,
            "pub-dir",
            &wrong_dir,
            ID,
            sample_args(),
            SECRET_PASS,
            &tmp.path().join("out-dir").display().to_string(),
            &tx,
        )
        .await
        .unwrap_err();
        assert_game_dir_changed(&err, &wrong_dir, &tmp.path().join("mc"));

        // 其他游戏目录的同名实例锁不应阻塞当前目录的发布。
        let _other_dir_held = locks
            .in_dir(&tmp.path().join("other-mc"))
            .acquire(ID, InstanceActivity::Installing)
            .unwrap();
        // 当前游戏目录的同名实例被占用时拒绝。
        let _held = locks
            .in_dir(&tmp.path().join("mc"))
            .acquire(ID, InstanceActivity::Installing)
            .unwrap();
        let err = publish_pack_with(
            &facade,
            &tasks,
            &locks,
            "pub-busy",
            &game_dir,
            ID,
            sample_args(),
            SECRET_PASS,
            &tmp.path().join("out-busy").display().to_string(),
            &tx,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::INSTANCE_BUSY);
        drop(_held);

        // 保持 _other_dir_held 仍被占用：非空目标目录应越过锁检查并报 publish_destination_not_empty。
        let occupied = tmp.path().join("occupied");
        std::fs::create_dir_all(&occupied).unwrap();
        std::fs::write(occupied.join("existing.txt"), b"x").unwrap();
        let err = publish_pack_with(
            &facade,
            &tasks,
            &locks,
            "pub-occupied",
            &game_dir,
            ID,
            sample_args(),
            SECRET_PASS,
            &occupied.display().to_string(),
            &tx,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::PUBLISH_DESTINATION_NOT_EMPTY);
        drop(_other_dir_held);
    }

    /// 受限标记逐个文件带到前端，前端据此提示订阅者要开启的设置。
    #[test]
    fn preview_dto_carries_restricted_flag_per_file() {
        let file = |path: &str, restricted: bool| PublishFilePreview {
            path: path.into(),
            size: 7,
            source: FileSource::Platform,
            group: None,
            restricted,
        };
        let preview = PublishPreview {
            instance_id: ID.into(),
            minecraft: "1.21.1".into(),
            loader: None,
            entries: Vec::new(),
            files: vec![file("mods/slime.jar", true), file("mods/jei.jar", false)],
            saved: None,
            publisher: None,
            blocked: None,
        };
        let json = serde_json::to_value(preview_dto(preview)).unwrap();
        assert_eq!(json["files"][0]["path"], "mods/slime.jar");
        assert_eq!(json["files"][0]["restricted"], true);
        assert_eq!(json["files"][1]["path"], "mods/jei.jar");
        assert_eq!(json["files"][1]["restricted"], false);
        assert_eq!(json["blocked"], serde_json::Value::Null);
    }

    /// 无法发布的原因与导出时报的是同一个错误：带错误码、种类与加载器名，前端按界面语言写句子。
    #[test]
    fn preview_dto_gives_the_block_as_a_command_error() {
        let preview = PublishPreview {
            instance_id: ID.into(),
            minecraft: "1.21.1".into(),
            loader: None,
            entries: Vec::new(),
            files: Vec::new(),
            saved: None,
            publisher: None,
            blocked: Some(CoreError::ModpackExportUnsupported {
                id: ID.into(),
                reason: ExportBlock::LoaderUnsupported,
                loader: Some("OptiFine".into()),
            }),
        };
        let json = serde_json::to_value(preview_dto(preview)).unwrap();
        assert_eq!(
            json["blocked"],
            json!({
                "code": "modpack_export_unsupported",
                "message": "整合包格式不支持 OptiFine，只支持 Fabric、Quilt、Forge、NeoForge",
                "detail": { "id": ID, "reason": "loader_unsupported", "loader": "OptiFine" },
            })
        );
    }
}
