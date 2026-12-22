//! 全局资源库。扫描与写入都使用门面快照，实例占用覆盖整批实际落盘操作。
use std::path::PathBuf;

use petalfall_core::resource_hub::{
    DeduplicatePacksResult as DeduplicatePacksResultDto, GlobalPackCatalog as GlobalPackCatalogDto,
    GlobalPackTarget as GlobalPackTargetDto, GlobalScreenshotList as GlobalScreenshotListDto,
    GlobalScreenshotTarget as GlobalScreenshotTargetDto, PackPlan,
};
use petalfall_core::{
    is_mod_file_busy, is_screenshot_file_name, CoreError, Disposer, PackKind, Petalfall,
    RecycleBin, TextureService,
};
use serde::Deserialize;
use serde_json::json;
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::commands::error::code;
use crate::commands::instances::{
    ensure_game_closed, instance_error, invalid_field, InstanceActivity, InstanceLocks,
};
use crate::commands::mods::mods_error;
use crate::commands::CommandError;
use crate::facade::Facade;

#[cfg(test)]
mod tests;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackKindDto {
    ResourcePack,
    Shader,
}

impl From<PackKindDto> for PackKind {
    fn from(value: PackKindDto) -> Self {
        match value {
            PackKindDto::ResourcePack => Self::ResourcePack,
            PackKindDto::Shader => Self::Shader,
        }
    }
}

#[tauri::command]
pub async fn list_all_screenshots(
    facade: State<'_, Facade>,
    textures: State<'_, TextureService>,
) -> Result<GlobalScreenshotListDto, CommandError> {
    facade
        .snapshot()
        .await
        .list_all_screenshots_with(&textures)
        .await
        .map_err(instance_error)
}

fn check_shot(name: &str) -> Result<(), CommandError> {
    if is_screenshot_file_name(name) {
        Ok(())
    } else {
        Err(invalid_field(
            "file_name",
            "unsafe",
            format!("截图文件名不合法：{name:?}"),
        ))
    }
}

async fn shot_path(pf: &Petalfall, id: Option<&str>, name: &str) -> Result<PathBuf, CommandError> {
    check_shot(name)?;
    pf.global_screenshot_path(id, name)
        .await
        .map_err(instance_error)?
        .ok_or_else(|| {
            CommandError::invalid_argument(format!("截图 {name} 已不存在，可能已移动或删除"))
                .with_detail(
                    json!({"field":"file_name","reason":"screenshot_missing","file_name":name}),
                )
        })
}

#[tauri::command]
pub async fn reveal_global_screenshot(
    app: AppHandle,
    instance_id: Option<String>,
    file_name: String,
    facade: State<'_, Facade>,
) -> Result<(), CommandError> {
    let path = shot_path(&facade.snapshot().await, instance_id.as_deref(), &file_name).await?;
    app.opener().reveal_item_in_dir(&path).map_err(|err| {
        CommandError::new(code::OPEN_FAILED, format!("打开所在文件夹失败：{err}"))
            .with_detail(json!({"path":path.display().to_string()}))
    })
}

#[tauri::command]
pub async fn copy_global_screenshot(
    app: AppHandle,
    instance_id: Option<String>,
    file_name: String,
    facade: State<'_, Facade>,
) -> Result<(), CommandError> {
    let path = shot_path(&facade.snapshot().await, instance_id.as_deref(), &file_name).await?;
    copy_image(app, path).await
}

#[cfg(windows)]
async fn copy_image(app: AppHandle, path: PathBuf) -> Result<(), CommandError> {
    use tauri::Manager;
    let window = app
        .get_webview_window(crate::window::MAIN_WINDOW)
        .ok_or_else(|| CommandError::new(code::INTERNAL, "找不到主窗口"))?;
    let owner = window
        .hwnd()
        .map_err(|e| CommandError::new(code::INTERNAL, format!("取不到主窗口的句柄：{e}")))?
        .0 as isize;
    tokio::task::spawn_blocking(move || {
        let image = petalfall_core::clipboard_image(&path).map_err(CoreError::from)?;
        crate::clipboard::put_image(windows::Win32::Foundation::HWND(owner as _), &image)
            .map_err(|message| CommandError::new(code::CLIPBOARD_FAILED, message))
    })
    .await
    .map_err(CoreError::from)?
}

#[cfg(not(windows))]
async fn copy_image(_app: AppHandle, _path: PathBuf) -> Result<(), CommandError> {
    Err(CoreError::PlatformUnsupported.into())
}

#[tauri::command]
pub async fn trash_global_screenshots(
    items: Vec<GlobalScreenshotTargetDto>,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<usize, CommandError> {
    trash(&facade.snapshot().await, &locks, &items, RecycleBin).await
}

async fn trash(
    pf: &Petalfall,
    locks: &InstanceLocks,
    items: &[GlobalScreenshotTargetDto],
    disposer: impl Disposer + 'static,
) -> Result<usize, CommandError> {
    let scoped = locks.in_dir(pf.game_dir());
    let mut guards = Vec::new();
    for item in items {
        check_shot(&item.file_name)?;
        if let Some(id) = &item.instance_id {
            guards.push(scoped.acquire(id, InstanceActivity::Modifying)?);
        }
    }
    pf.trash_global_screenshots(items, disposer)
        .await
        .map_err(instance_error)
}

#[tauri::command]
pub async fn list_global_packs(
    kind: PackKindDto,
    facade: State<'_, Facade>,
    textures: State<'_, TextureService>,
) -> Result<GlobalPackCatalogDto, CommandError> {
    facade
        .snapshot()
        .await
        .list_global_packs(kind.into(), &textures)
        .await
        .map_err(instance_error)
}

/// 游戏在启动或运行的实例。
fn in_game(pf: &Petalfall, locks: &InstanceLocks) -> Vec<String> {
    let scoped = locks.in_dir(pf.game_dir());
    [InstanceActivity::Launching, InstanceActivity::Running]
        .into_iter()
        .flat_map(|activity| scoped.holding(activity))
        .collect()
}

async fn apply(
    pf: &Petalfall,
    locks: &InstanceLocks,
    plan: PackPlan,
    disposer: impl Disposer + 'static,
) -> Result<DeduplicatePacksResultDto, CommandError> {
    let scoped = locks.in_dir(pf.game_dir());
    let mut guards = Vec::new();
    for id in plan.affected_instances() {
        guards.push(scoped.acquire(id, InstanceActivity::Modifying)?);
        ensure_game_closed(pf, locks, id).await?;
    }
    plan.validate_locations(pf).await.map_err(instance_error)?;
    plan.apply(disposer).await.map_err(|e| {
        if is_mod_file_busy(&e) {
            mods_error(e)
        } else {
            instance_error(e)
        }
    })
}

#[tauri::command]
pub async fn import_shared_packs(
    kind: PackKindDto,
    paths: Vec<String>,
    instance_ids: Vec<String>,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<(), CommandError> {
    let pf = facade.snapshot().await;
    let running = in_game(&pf, &locks);
    let plan = pf
        .import_shared_packs(kind.into(), &paths, &instance_ids, &running)
        .await
        .map_err(instance_error)?;
    apply(&pf, &locks, plan, RecycleBin).await?;
    Ok(())
}

#[tauri::command]
pub async fn promote_pack_to_shared(
    kind: PackKindDto,
    source_instance: String,
    file_name: String,
    instance_ids: Vec<String>,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<(), CommandError> {
    let pf = facade.snapshot().await;
    let running = in_game(&pf, &locks);
    let plan = pf
        .promote_pack_to_shared(
            kind.into(),
            &source_instance,
            &file_name,
            &instance_ids,
            &running,
        )
        .await
        .map_err(instance_error)?;
    apply(&pf, &locks, plan, RecycleBin).await?;
    Ok(())
}

#[tauri::command]
pub async fn set_shared_pack_instances(
    kind: PackKindDto,
    pool_file_name: String,
    instance_ids: Vec<String>,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<(), CommandError> {
    set_instances(
        &facade.snapshot().await,
        &locks,
        kind.into(),
        &pool_file_name,
        &instance_ids,
        RecycleBin,
    )
    .await
}

async fn set_instances(
    pf: &Petalfall,
    locks: &InstanceLocks,
    kind: PackKind,
    name: &str,
    ids: &[String],
    disposer: impl Disposer + 'static,
) -> Result<(), CommandError> {
    let running = in_game(pf, locks);
    let plan = pf
        .set_shared_pack_instances(kind, name, ids, &running)
        .await
        .map_err(instance_error)?;
    apply(pf, locks, plan, disposer).await?;
    Ok(())
}

async fn deduplicate(
    pf: &Petalfall,
    locks: &InstanceLocks,
    kind: PackKind,
) -> Result<DeduplicatePacksResultDto, CommandError> {
    let plan = pf
        .deduplicate_packs_to_shared(kind, &in_game(pf, locks))
        .await
        .map_err(instance_error)?;
    apply(pf, locks, plan, RecycleBin).await
}

#[tauri::command]
pub async fn deduplicate_packs_to_shared(
    kind: PackKindDto,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<DeduplicatePacksResultDto, CommandError> {
    deduplicate(&facade.snapshot().await, &locks, kind.into()).await
}

#[tauri::command]
pub async fn remove_global_pack(
    kind: PackKindDto,
    pool_file_name: Option<String>,
    instance_targets: Vec<GlobalPackTargetDto>,
    remove_from_pool: bool,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<(), CommandError> {
    let pf = facade.snapshot().await;
    let plan = pf
        .remove_global_pack(
            kind.into(),
            pool_file_name.as_deref(),
            &instance_targets,
            remove_from_pool,
        )
        .await
        .map_err(instance_error)?;
    apply(&pf, &locks, plan, RecycleBin).await?;
    Ok(())
}
