//! 从其他启动器导入实例；读取 PCL、HMCL 的版本设置写进同名实例。

use std::path::PathBuf;

use petalfall_core::{
    is_safe_file_name, ForeignBroken, ForeignImportPreview, ForeignInstance, ForeignInstanceRef,
    ForeignLauncher, ForeignSource, IgnoredSetting, IsolationOverride, LauncherSettingsBroken,
    LauncherSettingsEntry, LauncherSettingsPreview, MappedSettings, PackLoader, SettingField,
    SettingsSource,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::{AppHandle, State};

use crate::commands::instances::InstanceLocks;
use crate::commands::CommandError;
use crate::facade::Facade;
use crate::tasks::TaskRegistry;

/// 前端传来的来源实例：`{ kind: "folder", launcher, dir }` 或 `{ kind: "modrinth_app", data_dir, profile }`。
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ForeignInstanceRefArg {
    Folder { launcher: String, dir: String },
    ModrinthApp { data_dir: String, profile: String },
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
    pub unsupported: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct ForeignBrokenDto {
    pub dir: String,
    pub reason: String,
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
    pub reason: String,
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

/// 扫 Prism Launcher、MultiMC、Modrinth App、CurseForge 的默认位置。一个来源整体读不出时该来源照样返回，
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

/// 导入前确认：后端按来源重读实例，算要复制的量、不复制的链接与映射后的设置。只读。
#[tauri::command]
pub async fn preview_foreign_import(
    source: ForeignInstanceRefArg,
    facade: State<'_, Facade>,
) -> Result<ForeignImportPreviewDto, CommandError> {
    preview_foreign_import_with(&facade, source).await
}

pub(crate) async fn preview_foreign_import_with(
    facade: &Facade,
    source: ForeignInstanceRefArg,
) -> Result<ForeignImportPreviewDto, CommandError> {
    let source = parse_source(source)?;
    let petalfall = facade.snapshot().await;
    Ok(preview_dto(
        petalfall.preview_foreign_import(&source).await?,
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

/// 长任务：把其他启动器的实例导入为新实例。占用、清理、游戏目录核对与 install_modpack 相同。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn import_foreign_instance(
    _app: AppHandle,
    _task_id: String,
    _game_dir: String,
    _source: ForeignInstanceRefArg,
    _name: String,
    _facade: State<'_, Facade>,
    _tasks: State<'_, TaskRegistry>,
    _locks: State<'_, InstanceLocks>,
) -> Result<ForeignImportOutcomeDto, CommandError> {
    unimplemented!("分片 S8 实现")
}

/// 逐个占住实例（Modifying）写入。ids 为空报 invalid_argument。
#[tauri::command]
pub async fn apply_launcher_settings(
    _game_dir: String,
    _ids: Vec<String>,
    _facade: State<'_, Facade>,
    _locks: State<'_, InstanceLocks>,
) -> Result<LauncherSettingsAppliedDto, CommandError> {
    unimplemented!("分片 S8 实现")
}

/// 解析前端传来的来源实例。`launcher` 只收 prism、multimc、curseforge（Modrinth App 走另一种形状）；`dir`、
/// `data_dir` 去首尾空白后须非空且为绝对路径；`profile` 是 profiles 下的一个文件夹名，不能含路径分隔符或为 `..`。
/// 不合格的报 invalid_argument，detail：`{ field, reason }`。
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
            .map(|ForeignBroken { dir, reason }| ForeignBrokenDto {
                dir: dir.display().to_string(),
                reason,
            })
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
