//! 从其他启动器导入实例；读取 PCL、HMCL 的版本设置写进同名实例。

use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Mutex;

use petalfall_core::data_format::GuardMode;
use petalfall_core::{
    is_safe_file_name, EventSink, FailureReason, ForeignBroken, ForeignImportOutcome,
    ForeignImportPreview, ForeignInstance, ForeignInstanceRef, ForeignLauncher, ForeignSource,
    IgnoredSetting, InstanceDirCreated, IsolationOverride, LauncherProfile, LauncherSettingsBroken,
    LauncherSettingsEntry, LauncherSettingsPreview, MappedSettings, PackLoader, ProfileLabel,
    ProfilesFile, SettingField, SettingsSource, UnsupportedComponent,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::{AppHandle, State};

use crate::commands::instances::{
    drop_namesake_pins, instance_error, ChainGuard, InstanceActivity, InstanceLocks,
};
use crate::commands::modpack::{discard_failed_import, forget_discarded_import};
use crate::commands::tasks::ensure_game_dir;
use crate::commands::CommandError;
use crate::events::CoreEventForwarder;
use crate::facade::Facade;
use crate::tasks::TaskRegistry;

/// 前端传来的来源实例：`{ kind: "folder", launcher, dir }`、`{ kind: "modrinth_app", data_dir, profile }` 或
/// `{ kind: "official", data_dir, file, profile }`。
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ForeignInstanceRefArg {
    Folder {
        launcher: String,
        dir: String,
    },
    ModrinthApp {
        data_dir: String,
        profile: String,
    },
    Official {
        data_dir: String,
        file: String,
        profile: String,
    },
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ForeignInstanceRefDto {
    Folder {
        launcher: ForeignLauncher,
        dir: String,
    },
    ModrinthApp {
        data_dir: String,
        profile: String,
    },
    Official {
        data_dir: String,
        file: ProfilesFile,
        profile: String,
    },
}

#[derive(Debug, Serialize)]
pub struct ResolutionDto {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Serialize)]
pub struct MappedSettingsDto {
    pub memory_mb: Option<u32>,
    pub java: Option<String>,
    pub jvm_args: Option<String>,
    pub resolution: Option<ResolutionDto>,
    pub fullscreen: Option<bool>,
    /// "enabled" | "disabled"（IsolationOverride 的 serde 名），不改为 null。
    pub isolation: Option<IsolationOverride>,
    pub description: Option<String>,
    pub ignored: Vec<IgnoredSetting>,
}

#[derive(Debug, Serialize)]
pub struct ForeignInstanceDto {
    pub source: ForeignInstanceRefDto,
    pub name: String,
    pub game_dir: String,
    pub minecraft: String,
    pub loader: Option<PackLoader>,
    pub unsupported: Vec<UnsupportedComponent>,
    /// 官方启动器的安装配置才有，别的来源为 null。
    pub profile: Option<LauncherProfile>,
}

#[derive(Debug, Serialize)]
pub struct ForeignBrokenDto {
    pub dir: String,
    pub reason: FailureReason,
    /// 读不出的是官方启动器的安装配置时指认它，别的为 null。
    pub profile: Option<ProfileLabel>,
}

#[derive(Debug, Serialize)]
pub struct ForeignSourceDto {
    pub launcher: ForeignLauncher,
    pub root: String,
    pub instances: Vec<ForeignInstanceDto>,
    pub broken: Vec<ForeignBrokenDto>,
}

#[derive(Debug, Serialize)]
pub struct ForeignImportPreviewDto {
    pub instance: ForeignInstanceDto,
    pub files: u64,
    pub bytes: u64,
    pub links: Vec<String>,
    pub mapped: MappedSettingsDto,
}

#[derive(Debug, Serialize)]
pub struct ForeignImportOutcomeDto {
    pub version_id: String,
    pub version_dir: String,
    pub launcher: ForeignLauncher,
    pub copied_files: u64,
    pub copied_bytes: u64,
    pub skipped_links: Vec<String>,
    pub ignored: Vec<IgnoredSetting>,
    /// 没下完、先放过的资源文件数，启动前会再补；一个都没缺时不带这个键。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_assets: Option<NonZeroUsize>,
}

#[derive(Debug, Serialize)]
pub struct LauncherSettingsEntryDto {
    pub id: String,
    pub source: SettingsSource,
    pub changes: MappedSettingsDto,
    pub kept: Vec<SettingField>,
}

#[derive(Debug, Serialize)]
pub struct LauncherSettingsBrokenDto {
    pub id: String,
    pub path: String,
    pub reason: FailureReason,
}

#[derive(Debug, Serialize)]
pub struct LauncherSettingsPreviewDto {
    pub game_dir: String,
    pub entries: Vec<LauncherSettingsEntryDto>,
    pub broken: Vec<LauncherSettingsBrokenDto>,
}

#[derive(Debug, Serialize)]
pub struct LauncherSettingsAppliedDto {
    /// 实际有改动的实例 id，按入参顺序。
    pub applied: Vec<String>,
}

/// 扫 Prism Launcher、MultiMC、Modrinth App、CurseForge 与官方启动器的默认位置。一个来源整体读不出时该来源照样返回，
/// broken 里一条记根目录与原因，不让整次失败。
#[tauri::command]
pub async fn scan_foreign_launchers(
    facade: State<'_, Facade>,
) -> Result<Vec<ForeignSourceDto>, CommandError> {
    scan_foreign_launchers_with(&facade).await
}

pub(crate) async fn scan_foreign_launchers_with(
    facade: &Facade,
) -> Result<Vec<ForeignSourceDto>, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall
        .scan_foreign_launchers()
        .await
        .into_iter()
        .map(source_dto)
        .collect())
}

/// 读用户选的文件夹：启动器数据目录、实例文件夹或放实例的文件夹。认不出时报 `foreign_instance_unsupported`。
/// `path` 为空或不是绝对路径报 `invalid_argument`（detail.field 为 `path`）。
#[tauri::command]
pub async fn scan_foreign_folder(
    path: String,
    facade: State<'_, Facade>,
) -> Result<ForeignSourceDto, CommandError> {
    scan_foreign_folder_with(&facade, &path).await
}

pub(crate) async fn scan_foreign_folder_with(
    facade: &Facade,
    path: &str,
) -> Result<ForeignSourceDto, CommandError> {
    let path = absolute_path("path", path)?;
    let petalfall = facade.snapshot().await;
    Ok(source_dto(petalfall.scan_foreign_folder(&path).await?))
}

/// 导入前确认：后端按来源重读实例，算要复制的量、不复制的链接与映射后的设置。`skip_saves`（前端传 `skipSaves`，
/// 可省，缺省为假）为真时不算存档目录，与导入同一口径。只读。
#[tauri::command]
pub async fn preview_foreign_import(
    source: ForeignInstanceRefArg,
    skip_saves: Option<bool>,
    facade: State<'_, Facade>,
) -> Result<ForeignImportPreviewDto, CommandError> {
    preview_foreign_import_with(&facade, source, skip_saves == Some(true)).await
}

pub(crate) async fn preview_foreign_import_with(
    facade: &Facade,
    source: ForeignInstanceRefArg,
    skip_saves: bool,
) -> Result<ForeignImportPreviewDto, CommandError> {
    let source = parse_source(source)?;
    let petalfall = facade.snapshot().await;
    Ok(preview_dto(
        petalfall
            .preview_foreign_import(&source, skip_saves)
            .await?,
    ))
}

/// 当前游戏目录里各实例的 PCL、HMCL 版本设置：将写入与保留的项、读不出的文件。只读。
#[tauri::command]
pub async fn preview_launcher_settings(
    facade: State<'_, Facade>,
) -> Result<LauncherSettingsPreviewDto, CommandError> {
    preview_launcher_settings_with(&facade).await
}

pub(crate) async fn preview_launcher_settings_with(
    facade: &Facade,
) -> Result<LauncherSettingsPreviewDto, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(launcher_settings_dto(
        petalfall.preview_launcher_settings().await?,
    ))
}

/// 长任务：把其他启动器的实例导入为新实例。后端按 `source` 重读来源，不用前端带回的解析结果；来源里的文件只读不改。
/// 进度经 core-event 推送并带 `task_id`，可用 cancel_task 取消；失败或取消后不留半成品实例。
///
/// 占用、清理、游戏目录核对与 install_modpack 相同：实例名一定下来就以「安装」占住，来源要求的原版与加载器版本
/// 以 inherited 占住，直到导入结束、半成品清理完；动手之前先核对当前游戏目录的数据格式记号。`game_dir`（前端传
/// `gameDir`）是入队那一刻的游戏目录，当前目录已经不是它就报 `game_dir_changed`，什么都不动。`source` 不合格报
/// `invalid_argument`（detail.field 指出哪一项），这两种都不登记任务。`skip_saves` 同预览：几个配置共用一个游戏
/// 文件夹时，前端只让其中一个带上存档。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn import_foreign_instance(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    source: ForeignInstanceRefArg,
    name: String,
    skip_saves: Option<bool>,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
) -> Result<ForeignImportOutcomeDto, CommandError> {
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = import_foreign_instance_with(
        &facade,
        &tasks,
        &locks,
        &task_id,
        &game_dir,
        source,
        &name,
        skip_saves == Some(true),
        events.sink(),
    )
    .await;
    events.finish().await;
    crate::textures::refresh_on_success(&app, &outcome).await;
    outcome
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn import_foreign_instance_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    source: ForeignInstanceRefArg,
    name: &str,
    skip_saves: bool,
    events: &EventSink,
) -> Result<ForeignImportOutcomeDto, CommandError> {
    // 先解析入参、核对目录再登记任务：参数非法或目录换了都不该占用任务 id。
    let source = parse_source(source)?;
    let snapshot = facade.snapshot().await;
    ensure_game_dir(&snapshot, game_dir)?;
    let task = tasks.register(task_id)?;
    let petalfall = snapshot
        .with_cancel(task.token().clone())
        .with_pause(task.pause().clone());
    // 占用守卫、实例名与「实例目录是不是这次导入建的」记号放在导入的 future 之外，理由同 install_modpack_with：
    // 取消宽限期满时 future 被丢弃，名字得一直占到下面按名字清理完半成品。
    let reserved: Mutex<Option<(String, ChainGuard, InstanceDirCreated)>> = Mutex::new(None);
    let result = task
        .run(async {
            petalfall.guard_game_dir(GuardMode::Use).await?;
            let prepared = petalfall
                .prepare_foreign_import(&source, name, skip_saves, Some(events))
                .await?;
            // 原版与加载器装进它们的自然版本目录，实例 JSON 要到它们都装完才写出来，删除与改名的依赖检查扫不到，
            // 所以按将要写的 id 一并占住。准备一步没有下载或暂存，占不到时直接返回，没有东西要丢。
            let natural = prepared.natural_versions();
            let guard = locks.acquire_with_bases(
                prepared.name(),
                InstanceActivity::Installing,
                &natural,
            )?;
            // 准备阶段查重与占住之间，别的命令可能抢先建了同名实例：占住之后再查一遍，趁早报重名。
            petalfall.ensure_modpack_name_free(prepared.name()).await?;
            *reserved.lock().expect("导入的占用槽锁已中毒") =
                Some((prepared.name().to_owned(), guard, prepared.dir_created()));
            Ok(petalfall
                .import_foreign_instance(prepared, task_id, Some(events))
                .await?)
        })
        .await;
    match result {
        Ok(outcome) => {
            // 占用守卫还留在 reserved 里，按导入所在的游戏目录清同名的旧引用。
            drop_namesake_pins(facade, petalfall.game_dir(), &outcome.version_id, task_id).await;
            Ok(outcome_dto(outcome))
        }
        Err(err) => {
            let import = reserved
                .lock()
                .expect("导入的占用槽锁已中毒")
                .as_ref()
                .map(|(name, _, created)| (name.clone(), created.clone()));
            // 实例目录不是这次导入建的，discard_failed_import 什么都不动、返回假；删目录只认 created。
            if let Some((name, created)) = import {
                if discard_failed_import(&petalfall, &name, &created, task_id, &err).await {
                    forget_discarded_import(facade, petalfall.game_dir(), &name, task_id).await;
                }
            }
            Err(err)
        }
    }
}

/// 把 PCL、HMCL 为各版本单独保存的设置写进当前游戏目录里的同名实例：按此刻的盘面逐个重算，只写落樱这边仍是默认值的
/// 项，不用预览的结果。逐个以「改动」占住实例，写完一个放开一个；遇到第一个错误即停并报错，已写的保留（重跑时这些项
/// 已不是默认值，不会重复改）。
///
/// `ids` 为空或含空白项报 `invalid_argument`（detail.field 为 `ids`）；`game_dir`（前端传 `gameDir`）不是当前游戏目录报
/// `game_dir_changed`，这两种什么都不写。实例正被安装、启动、改名等占着报 `instance_busy`。
#[tauri::command]
pub async fn apply_launcher_settings(
    game_dir: String,
    ids: Vec<String>,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<LauncherSettingsAppliedDto, CommandError> {
    apply_launcher_settings_with(&facade, &locks, &game_dir, ids).await
}

pub(crate) async fn apply_launcher_settings_with(
    facade: &Facade,
    locks: &InstanceLocks,
    game_dir: &str,
    ids: Vec<String>,
) -> Result<LauncherSettingsAppliedDto, CommandError> {
    if ids.is_empty() {
        return Err(invalid_field("ids", "empty", "ids 不能为空"));
    }
    if ids.iter().any(|id| id.trim().is_empty()) {
        return Err(invalid_field("ids", "blank", "ids 中有空白的实例名"));
    }
    let petalfall = facade.snapshot().await;
    // 先于占锁：换了目录时该报的是目录换了，而不是新目录里同名实例在忙。
    ensure_game_dir(&petalfall, game_dir)?;
    let scoped = locks.in_dir(petalfall.game_dir());
    let mut applied = Vec::new();
    for id in ids {
        let _guard = scoped.acquire(&id, InstanceActivity::Modifying)?;
        if petalfall
            .apply_launcher_settings(&id)
            .await
            .map_err(instance_error)?
        {
            applied.push(id);
        }
    }
    Ok(LauncherSettingsAppliedDto { applied })
}

/// 解析前端传来的来源实例。`launcher` 只收 prism、multimc、curseforge（Modrinth App 与官方启动器走另外的形状）；
/// `dir`、`data_dir` 去首尾空白后须非空且为绝对路径；Modrinth App 的 `profile` 是 profiles 下的一个文件夹名，不能含
/// 路径分隔符或为 `..`；官方启动器的 `file` 只收 standard、microsoft_store，`profile` 是配置文件里的键，只用来查找、
/// 不拼路径，须非空。不合格的报 invalid_argument，detail：`{ field, reason }`。
pub(crate) fn parse_source(
    source: ForeignInstanceRefArg,
) -> Result<ForeignInstanceRef, CommandError> {
    match source {
        ForeignInstanceRefArg::Folder { launcher, dir } => {
            let launcher = match launcher.as_str() {
                "prism" => ForeignLauncher::Prism,
                "multimc" => ForeignLauncher::MultiMc,
                "curseforge" => ForeignLauncher::CurseForge,
                _ => {
                    return Err(invalid_field(
                        "launcher",
                        "unknown",
                        format!("未知的启动器：{launcher}"),
                    ))
                }
            };
            Ok(ForeignInstanceRef::Folder {
                launcher,
                dir: absolute_path("dir", &dir)?,
            })
        }
        ForeignInstanceRefArg::ModrinthApp { data_dir, profile } => {
            let data_dir = absolute_path("data_dir", &data_dir)?;
            if !is_safe_file_name(&profile) {
                return Err(invalid_field(
                    "profile",
                    "unsafe",
                    format!("实例文件夹名无效：{profile}"),
                ));
            }
            Ok(ForeignInstanceRef::ModrinthApp { data_dir, profile })
        }
        ForeignInstanceRefArg::Official {
            data_dir,
            file,
            profile,
        } => {
            let data_dir = absolute_path("data_dir", &data_dir)?;
            let file = match file.as_str() {
                "standard" => ProfilesFile::Standard,
                "microsoft_store" => ProfilesFile::MicrosoftStore,
                _ => {
                    return Err(invalid_field(
                        "file",
                        "unknown",
                        format!("未知的配置文件：{file}"),
                    ))
                }
            };
            if profile.is_empty() {
                return Err(invalid_field("profile", "empty", "profile 不能为空"));
            }
            Ok(ForeignInstanceRef::Official {
                data_dir,
                file,
                profile,
            })
        }
    }
}

/// 去首尾空白后非空且为绝对路径。
fn absolute_path(field: &str, raw: &str) -> Result<PathBuf, CommandError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(invalid_field(field, "empty", format!("{field} 不能为空")));
    }
    let path = PathBuf::from(trimmed);
    if !path.is_absolute() {
        return Err(invalid_field(
            field,
            "not_absolute",
            format!("{field} 须为绝对路径：{trimmed}"),
        ));
    }
    Ok(path)
}

fn invalid_field(field: &str, reason: &str, message: impl Into<String>) -> CommandError {
    CommandError::invalid_argument(message).with_detail(json!({ "field": field, "reason": reason }))
}

fn ref_dto(source: ForeignInstanceRef) -> ForeignInstanceRefDto {
    match source {
        ForeignInstanceRef::Folder { launcher, dir } => ForeignInstanceRefDto::Folder {
            launcher,
            dir: dir.display().to_string(),
        },
        ForeignInstanceRef::ModrinthApp { data_dir, profile } => {
            ForeignInstanceRefDto::ModrinthApp {
                data_dir: data_dir.display().to_string(),
                profile,
            }
        }
        ForeignInstanceRef::Official {
            data_dir,
            file,
            profile,
        } => ForeignInstanceRefDto::Official {
            data_dir: data_dir.display().to_string(),
            file,
            profile,
        },
    }
}

fn instance_dto(instance: ForeignInstance) -> ForeignInstanceDto {
    ForeignInstanceDto {
        source: ref_dto(instance.source),
        name: instance.name,
        game_dir: instance.game_dir.display().to_string(),
        minecraft: instance.minecraft,
        loader: instance.loader,
        unsupported: instance.unsupported,
        profile: instance.profile,
    }
}

fn source_dto(source: ForeignSource) -> ForeignSourceDto {
    ForeignSourceDto {
        launcher: source.launcher,
        root: source.root.display().to_string(),
        instances: source.instances.into_iter().map(instance_dto).collect(),
        broken: source
            .broken
            .into_iter()
            .map(
                |ForeignBroken {
                     dir,
                     reason,
                     profile,
                 }| ForeignBrokenDto {
                    dir: dir.display().to_string(),
                    reason,
                    profile,
                },
            )
            .collect(),
    }
}

fn mapped_dto(mapped: MappedSettings) -> MappedSettingsDto {
    MappedSettingsDto {
        memory_mb: mapped.memory_mb,
        java: mapped.java.map(|java| java.display().to_string()),
        jvm_args: mapped.jvm_args,
        resolution: mapped.resolution.map(|resolution| ResolutionDto {
            width: resolution.width,
            height: resolution.height,
        }),
        fullscreen: mapped.fullscreen,
        isolation: mapped.isolation,
        description: mapped.description,
        ignored: mapped.ignored,
    }
}

fn preview_dto(preview: ForeignImportPreview) -> ForeignImportPreviewDto {
    ForeignImportPreviewDto {
        instance: instance_dto(preview.instance),
        files: preview.files,
        bytes: preview.bytes,
        links: preview.links,
        mapped: mapped_dto(preview.mapped),
    }
}

fn outcome_dto(outcome: ForeignImportOutcome) -> ForeignImportOutcomeDto {
    ForeignImportOutcomeDto {
        version_id: outcome.version_id,
        version_dir: outcome.version_dir.display().to_string(),
        launcher: outcome.launcher,
        copied_files: outcome.copied_files,
        copied_bytes: outcome.copied_bytes,
        skipped_links: outcome.skipped_links,
        ignored: outcome.ignored,
        missing_assets: NonZeroUsize::new(outcome.missing_assets),
    }
}

fn launcher_settings_dto(preview: LauncherSettingsPreview) -> LauncherSettingsPreviewDto {
    LauncherSettingsPreviewDto {
        game_dir: preview.game_dir.display().to_string(),
        entries: preview
            .entries
            .into_iter()
            .map(
                |LauncherSettingsEntry {
                     id,
                     source,
                     changes,
                     kept,
                 }| LauncherSettingsEntryDto {
                    id,
                    source,
                    changes: mapped_dto(changes),
                    kept,
                },
            )
            .collect(),
        broken: preview
            .broken
            .into_iter()
            .map(
                |LauncherSettingsBroken { id, path, reason }| LauncherSettingsBrokenDto {
                    id,
                    path: path.display().to_string(),
                    reason,
                },
            )
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use petalfall_core::{
        CoreEvent, DownloadSourcePolicy, Petalfall, PetalfallConfig, VersionSettings,
    };
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::commands::error::code;
    use crate::commands::tasks::{assert_game_dir_changed, current_game_dir, disk_state};

    fn facade_in(dir: &Path) -> Facade {
        let config = PetalfallConfig {
            game_directory: Some(dir.join(".minecraft")),
            ..PetalfallConfig::default()
        };
        Facade::new(Petalfall::open(config, dir.to_path_buf(), dir.join("config.json")).unwrap())
    }

    fn folder(launcher: &str, dir: &str) -> ForeignInstanceRefArg {
        ForeignInstanceRefArg::Folder {
            launcher: launcher.to_owned(),
            dir: dir.to_owned(),
        }
    }

    fn modrinth(data_dir: &str, profile: &str) -> ForeignInstanceRefArg {
        ForeignInstanceRefArg::ModrinthApp {
            data_dir: data_dir.to_owned(),
            profile: profile.to_owned(),
        }
    }

    /// 本机的一个绝对路径（不要求存在）。
    fn absolute(name: &str) -> PathBuf {
        std::env::temp_dir().join(name)
    }

    /// 报 invalid_argument，detail 为 `{ field, reason }`。
    fn assert_invalid(err: CommandError, field: &str, reason: &str) {
        assert_eq!(err.code, code::INVALID_ARGUMENT, "{err:?}");
        assert_eq!(
            err.detail,
            Some(json!({ "field": field, "reason": reason })),
            "{err:?}"
        );
    }

    /// 另一个游戏目录：入队之后切走了，前端带回的是它。
    fn elsewhere() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let game_dir = dir.path().join(".minecraft").display().to_string();
        (dir, game_dir)
    }

    /// `root/PrismLauncher/instances/生存`：原版 test 的实例，单独设了最大内存，游戏文件夹里一个 mod（64 字节）与
    /// options.txt（11 字节）。
    fn prism_instance(root: &Path) -> PathBuf {
        let dir = root.join("PrismLauncher").join("instances").join("生存");
        let game = dir.join("minecraft");
        std::fs::create_dir_all(game.join("mods")).unwrap();
        std::fs::write(
            dir.join("instance.cfg"),
            "[General]\nInstanceType=OneSix\nname=生存\nOverrideMemory=true\nMaxMemAlloc=4096\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("mmc-pack.json"),
            r#"{"formatVersion":1,"components":[{"uid":"net.minecraft","version":"test"}]}"#,
        )
        .unwrap();
        std::fs::write(game.join("mods").join("sodium.jar"), [7u8; 64]).unwrap();
        std::fs::write(game.join("options.txt"), "lang:zh_cn\n").unwrap();
        dir
    }

    /// 版本清单只列原版 test，它的 JSON 不带库与资源：装原版只下这一个文件。
    async fn mount_vanilla(server: &MockServer) {
        let base = server.uri();
        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"latest":{{"release":"test","snapshot":"test"}},
                    "versions":[{{"id":"test","type":"release","url":"{base}/test.json",
                    "time":"t","releaseTime":"t"}}]}}"#
            )))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/test.json"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(r#"{"id":"test","type":"release","mainClass":"M"}"#),
            )
            .mount(server)
            .await;
    }

    /// 导入用的门面：游戏目录在 `dir/.minecraft`，版本清单走模拟端点。
    fn importing_facade(dir: &Path, server: &MockServer) -> Facade {
        let config = PetalfallConfig {
            game_directory: Some(dir.join(".minecraft")),
            download_source: DownloadSourcePolicy::OfficialFirst,
            version_list_source: DownloadSourcePolicy::OfficialFirst,
            ..PetalfallConfig::default()
        };
        let petalfall = Petalfall::open(config, dir.to_path_buf(), dir.join("config.json"))
            .unwrap()
            .with_manifest_url(format!("{}/manifest.json", server.uri()));
        Facade::new(petalfall)
    }

    #[test]
    fn sources_parse_from_tagged_objects() {
        let prism = absolute("PrismLauncher").join("instances").join("生存");
        for (launcher, expected) in [
            ("prism", ForeignLauncher::Prism),
            ("multimc", ForeignLauncher::MultiMc),
            ("curseforge", ForeignLauncher::CurseForge),
        ] {
            let arg: ForeignInstanceRefArg = serde_json::from_value(json!({
                "kind": "folder", "launcher": launcher, "dir": format!("  {}  ", prism.display())
            }))
            .unwrap();
            assert_eq!(
                parse_source(arg).unwrap(),
                ForeignInstanceRef::Folder {
                    launcher: expected,
                    dir: prism.clone(),
                }
            );
        }

        let data_dir = absolute("ModrinthApp");
        let arg: ForeignInstanceRefArg = serde_json::from_value(json!({
            "kind": "modrinth_app", "data_dir": data_dir.display().to_string(), "profile": "生存 1.20.1"
        }))
        .unwrap();
        assert_eq!(
            parse_source(arg).unwrap(),
            ForeignInstanceRef::ModrinthApp {
                data_dir,
                profile: "生存 1.20.1".to_owned(),
            }
        );

        // 官方启动器的配置键只用来在文件里查找，不拼路径，带分隔符也照收。
        let minecraft = absolute(".minecraft");
        for (file, expected) in [
            ("standard", ProfilesFile::Standard),
            ("microsoft_store", ProfilesFile::MicrosoftStore),
        ] {
            let arg: ForeignInstanceRefArg = serde_json::from_value(json!({
                "kind": "official", "data_dir": minecraft.display().to_string(), "file": file,
                "profile": "a/b"
            }))
            .unwrap();
            assert_eq!(
                parse_source(arg).unwrap(),
                ForeignInstanceRef::Official {
                    data_dir: minecraft.clone(),
                    file: expected,
                    profile: "a/b".to_owned(),
                }
            );
        }

        assert!(serde_json::from_value::<ForeignInstanceRefArg>(
            json!({ "kind": "pcl", "dir": prism.display().to_string() })
        )
        .is_err());
    }

    #[test]
    fn bad_sources_name_the_field() {
        let abs = absolute("PrismLauncher").display().to_string();
        // Modrinth App 只走另一种形状，按文件夹传来的不认。
        for launcher in ["modrinth_app", "hmcl", ""] {
            assert_invalid(
                parse_source(folder(launcher, &abs)).unwrap_err(),
                "launcher",
                "unknown",
            );
        }
        assert_invalid(
            parse_source(folder("prism", "instances/生存")).unwrap_err(),
            "dir",
            "not_absolute",
        );
        assert_invalid(
            parse_source(folder("curseforge", "   ")).unwrap_err(),
            "dir",
            "empty",
        );
        assert_invalid(
            parse_source(modrinth("ModrinthApp", "生存")).unwrap_err(),
            "data_dir",
            "not_absolute",
        );
        assert_invalid(
            parse_source(modrinth("", "生存")).unwrap_err(),
            "data_dir",
            "empty",
        );
        // profile 拼在 profiles 下面：分隔符、`..` 会把读取带出 Modrinth App 的实例目录。
        for profile in ["..", ".", "", "a/b", "a\\b", "..\\..\\Windows", "C:x"] {
            assert_invalid(
                parse_source(modrinth(&abs, profile)).unwrap_err(),
                "profile",
                "unsafe",
            );
        }
        let official = |data_dir: &str, file: &str, profile: &str| {
            serde_json::from_value::<ForeignInstanceRefArg>(json!({
                "kind": "official", "data_dir": data_dir, "file": file, "profile": profile
            }))
            .unwrap()
        };
        assert_invalid(
            parse_source(official(".minecraft", "standard", "a")).unwrap_err(),
            "data_dir",
            "not_absolute",
        );
        assert_invalid(
            parse_source(official(&abs, "launcher_profiles.json", "a")).unwrap_err(),
            "file",
            "unknown",
        );
        assert_invalid(
            parse_source(official(&abs, "standard", "")).unwrap_err(),
            "profile",
            "empty",
        );
        // 官方启动器只走配置的形状，按文件夹传来的不认。
        assert_invalid(
            parse_source(folder("official", &abs)).unwrap_err(),
            "launcher",
            "unknown",
        );
    }

    #[tokio::test]
    async fn bad_import_arguments_are_rejected_before_registering() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let registry = TaskRegistry::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
        let err = import_foreign_instance_with(
            &facade,
            &registry,
            &InstanceLocks::default(),
            "fi",
            &current_game_dir(&facade).await,
            folder("prism", "instances/生存"),
            "生存",
            false,
            &sink,
        )
        .await
        .unwrap_err();
        assert_invalid(err, "dir", "not_absolute");
        assert!(!registry.is_running("fi"));
    }

    /// 切换目录后重试导入：报 game_dir_changed，游戏目录与来源都原样，任务 id 与实例名都没占。
    #[tokio::test]
    async fn import_retried_after_switching_directories_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let source = dir
            .path()
            .join("PrismLauncher")
            .join("instances")
            .join("生存");
        std::fs::create_dir_all(source.join("minecraft").join("mods")).unwrap();
        std::fs::write(source.join("instance.cfg"), "name=生存\n").unwrap();
        std::fs::write(source.join("minecraft").join("options.txt"), "lang:zh_cn\n").unwrap();
        let before = disk_state(dir.path());
        let (_other, expected) = elsewhere();
        let registry = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
        let import = || {
            import_foreign_instance_with(
                &facade,
                &registry,
                &locks,
                "fi",
                &expected,
                folder("prism", &source.display().to_string()),
                "生存",
                false,
                &sink,
            )
        };

        let err = import().await.unwrap_err();
        assert_game_dir_changed(&err, &expected, &dir.path().join(".minecraft"));
        assert_eq!(disk_state(dir.path()), before);
        // 同一个任务 id 此刻还登记着也先报目录换了：核对在登记任务之前。
        let held = registry.register("fi").unwrap();
        let err = import().await.unwrap_err();
        assert_game_dir_changed(&err, &expected, &dir.path().join(".minecraft"));
        drop(held);
        drop(registry.register("fi").unwrap());
        drop(locks.acquire("生存", InstanceActivity::Installing).unwrap());
    }

    /// 目标实例名正被别的事占着（例如同名改名进行中）时，导入在建目录前以 instance_busy 拒绝：不留实例目录，任务
    /// 随之结束，原版的占用一并放开，别人的占用原样，来源不动。
    #[tokio::test]
    async fn import_into_a_busy_name_is_refused_before_creating_anything() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let source = prism_instance(dir.path());
        let before = disk_state(&source);
        let registry = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
        let _held = locks.acquire("撞名", InstanceActivity::Renaming).unwrap();

        let err = import_foreign_instance_with(
            &facade,
            &registry,
            &locks,
            "fi-busy",
            &current_game_dir(&facade).await,
            folder("prism", &source.display().to_string()),
            "撞名",
            false,
            &sink,
        )
        .await
        .unwrap_err();

        assert_eq!(err.code, code::INSTANCE_BUSY, "{err:?}");
        assert_eq!(err.detail.unwrap()["activity"], json!("renaming"));
        assert!(!dir
            .path()
            .join(".minecraft")
            .join("versions")
            .join("撞名")
            .exists());
        assert!(!registry.is_running("fi-busy"));
        assert_eq!(locks.activity("撞名"), Some(InstanceActivity::Renaming));
        assert_eq!(locks.activity("test"), None);
        assert_eq!(disk_state(&source), before);
    }

    /// 导入成功：返回新实例与复制的量，游戏文件夹的内容与单独设的最大内存进了新实例，任务结束、实例名与原版的
    /// 占用全部放开，来源一个字节都不动。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn successful_import_copies_the_instance_and_releases_its_name() {
        let server = MockServer::start().await;
        mount_vanilla(&server).await;
        let dir = tempfile::tempdir().unwrap();
        let facade = importing_facade(dir.path(), &server);
        let source = prism_instance(dir.path());
        let before = disk_state(&source);
        let registry = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();

        let outcome = import_foreign_instance_with(
            &facade,
            &registry,
            &locks,
            "fi-ok",
            &current_game_dir(&facade).await,
            folder("prism", &source.display().to_string()),
            "樱花生存",
            false,
            &sink,
        )
        .await
        .unwrap();

        let instance = dir
            .path()
            .join(".minecraft")
            .join("versions")
            .join("樱花生存");
        assert_eq!(outcome.version_id, "樱花生存");
        assert_eq!(outcome.version_dir, instance.display().to_string());
        assert_eq!(outcome.launcher, ForeignLauncher::Prism);
        assert_eq!((outcome.copied_files, outcome.copied_bytes), (2, 64 + 11));
        assert!(outcome.skipped_links.is_empty());
        assert!(outcome.ignored.is_empty(), "{:?}", outcome.ignored);
        assert!(instance.join("樱花生存.json").is_file());
        assert_eq!(
            std::fs::read(instance.join("mods").join("sodium.jar")).unwrap(),
            [7u8; 64]
        );
        let settings = facade
            .snapshot()
            .await
            .version_settings("樱花生存")
            .await
            .unwrap();
        assert_eq!(settings.memory_mb, Some(4096));
        assert!(!registry.is_running("fi-ok"));
        assert_eq!(locks.activity("樱花生存"), None);
        assert_eq!(locks.activity("test"), None);
        assert_eq!(disk_state(&source), before);
    }

    #[tokio::test]
    async fn empty_or_blank_ids_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let locks = InstanceLocks::default();
        let game_dir = current_game_dir(&facade).await;
        let err = apply_launcher_settings_with(&facade, &locks, &game_dir, Vec::new())
            .await
            .unwrap_err();
        assert_invalid(err, "ids", "empty");
        let err = apply_launcher_settings_with(
            &facade,
            &locks,
            &game_dir,
            vec!["生存".to_owned(), "  ".to_owned()],
        )
        .await
        .unwrap_err();
        assert_invalid(err, "ids", "blank");
    }

    /// 切换目录后写入：报 game_dir_changed，盘上什么都没写。
    #[tokio::test]
    async fn apply_after_switching_directories_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let version = dir.path().join(".minecraft").join("versions").join("生存");
        std::fs::create_dir_all(version.join("PCL")).unwrap();
        std::fs::write(
            version.join("PCL").join("Setup.ini"),
            "VersionRamType:1\r\n",
        )
        .unwrap();
        let before = disk_state(dir.path());
        let (_other, expected) = elsewhere();
        let err = apply_launcher_settings_with(
            &facade,
            &InstanceLocks::default(),
            &expected,
            vec!["生存".to_owned()],
        )
        .await
        .unwrap_err();
        assert_game_dir_changed(&err, &expected, &dir.path().join(".minecraft"));
        assert_eq!(disk_state(dir.path()), before);
    }

    /// 实例正被别的事占着时报 instance_busy，不去读写它的设置。
    #[tokio::test]
    async fn busy_instance_is_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let locks = InstanceLocks::default();
        let game_dir = current_game_dir(&facade).await;
        let _installing = locks
            .in_dir(&dir.path().join(".minecraft"))
            .acquire("生存", InstanceActivity::Installing)
            .unwrap();
        let err = apply_launcher_settings_with(&facade, &locks, &game_dir, vec!["生存".to_owned()])
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INSTANCE_BUSY, "{err:?}");
    }

    /// 写入成功：按 ids 的顺序只报实际有改动的实例，PCL 的单独设置写进同名实例，没有版本设置的实例不动，占用随写随
    /// 放；再写一遍各项已不是默认值，什么都不报。来源的设置文件不动。
    #[tokio::test]
    async fn apply_writes_the_listed_instances_and_reports_the_changed_ones() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let locks = InstanceLocks::default();
        let versions = dir.path().join(".minecraft").join("versions");
        let setup = versions.join("生存").join("PCL").join("Setup.ini");
        std::fs::create_dir_all(setup.parent().unwrap()).unwrap();
        std::fs::write(
            &setup,
            "VersionRamType:1\r\nVersionRamCustom:15\r\nVersionAdvanceJvm:-Xss4M\r\n",
        )
        .unwrap();
        std::fs::create_dir_all(versions.join("原版")).unwrap();
        let before = std::fs::read(&setup).unwrap();
        let game_dir = current_game_dir(&facade).await;
        let ids = || vec!["原版".to_owned(), "生存".to_owned()];

        let applied = apply_launcher_settings_with(&facade, &locks, &game_dir, ids())
            .await
            .unwrap();
        assert_eq!(applied.applied, ["生存"]);
        let petalfall = facade.snapshot().await;
        let settings = petalfall.version_settings("生存").await.unwrap();
        assert_eq!(settings.memory_mb, Some(3072));
        assert_eq!(settings.jvm_args, "-Xss4M");
        assert_eq!(
            petalfall.version_settings("原版").await.unwrap(),
            VersionSettings::default()
        );
        assert_eq!(locks.activity("生存"), None);

        let again = apply_launcher_settings_with(&facade, &locks, &game_dir, ids())
            .await
            .unwrap();
        assert!(again.applied.is_empty(), "{:?}", again.applied);
        assert_eq!(std::fs::read(&setup).unwrap(), before);
    }
}
