//! 披风：正版在拥有的披风里切换或不显示，外置上传与清除。图片字节只留在后端：拥有的披风的小图经 petalfall-tex 的
//! /cape/ 取，本机图片做成草稿后经 /draft/ 取预览，上传也只收草稿键，页面无法把任意本机文件直接发往远端。

use std::path::Path;

use petalfall_core::{AccountType, CapeDraftError, CapeRef, SkinChangeOutcome, TextureService};
use serde::Serialize;
use serde_json::json;
use tauri::State;

use crate::commands::accounts::find_account;
use crate::commands::art::{cape_info_dto, CapeInfoDto};
use crate::commands::skins::SkinChangeNote;
use crate::commands::CommandError;
use crate::facade::Facade;

/// 正版账户拥有的一件披风。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OwnedCapeDto {
    /// 切换时原样交回 set_cape。
    pub id: String,
    /// 披风名；档案没给时为 null。
    pub alias: Option<String>,
    /// 当前启用的那一件。
    pub active: bool,
    /// 小图的取图键；没下下来时为 null，界面只显示名字。
    pub preview: Option<CapeInfoDto>,
}

/// 做好的披风草稿。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CapeDraftDto {
    /// /draft/<key>.png 的键，40 位小写十六进制；与皮肤草稿同一张表。
    pub key: String,
}

/// 换披风的结果。不带皮肤信息：前端成功后让这个账户的皮肤查询失效重取，披风跟着皮肤信息一起回来。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CapeChangeDto {
    pub notes: Vec<SkinChangeNote>,
}

/// 正版账户拥有的全部披风，预览小图并发准备。读一次档案，不写回账户。
#[tauri::command]
pub async fn list_owned_capes(
    account_uuid: String,
    facade: State<'_, Facade>,
    textures: State<'_, TextureService>,
) -> Result<Vec<OwnedCapeDto>, CommandError> {
    list_owned_capes_with(&facade, &textures, &account_uuid).await
}

/// 正版：显示拥有的一件披风，cape_id 为 null 即不显示披风。
#[tauri::command]
pub async fn set_cape(
    account_uuid: String,
    cape_id: Option<String>,
    facade: State<'_, Facade>,
) -> Result<CapeChangeDto, CommandError> {
    set_cape_with(&facade, &account_uuid, cape_id).await
}

/// 把玩家选的本机披风图做成草稿：只收 64 × 32 的 PNG，校验、重新编码后登记进草稿表。
#[tauri::command]
pub async fn prepare_cape_file(
    path: String,
    textures: State<'_, TextureService>,
) -> Result<CapeDraftDto, CommandError> {
    prepare_cape_file_with(&textures, &path).await
}

/// 外置：把一张草稿上传为这个账户的披风。
#[tauri::command]
pub async fn upload_cape(
    account_uuid: String,
    draft_key: String,
    facade: State<'_, Facade>,
    textures: State<'_, TextureService>,
) -> Result<CapeChangeDto, CommandError> {
    upload_cape_with(&facade, &textures, &account_uuid, &draft_key).await
}

/// 外置：清除这个账户的披风。
#[tauri::command]
pub async fn reset_cape(
    account_uuid: String,
    facade: State<'_, Facade>,
) -> Result<CapeChangeDto, CommandError> {
    reset_cape_with(&facade, &account_uuid).await
}

fn invalid_field(field: &str, reason: &str, message: impl Into<String>) -> CommandError {
    CommandError::invalid_argument(message).with_detail(json!({ "field": field, "reason": reason }))
}

/// 账户类型对不上这条命令时报 unsupported_account：正版没有上传、清除披风的接口，外置没有拥有的披风可列可选。
/// 离线账户放过去，由门面与换皮肤一样报 offline；账户不存在报 AccountNotFound。
async fn require_kind(facade: &Facade, uuid: &str, kind: AccountType) -> Result<(), CommandError> {
    let account = find_account(&facade.snapshot().await, uuid).await?;
    if account.account_type == kind || account.account_type == AccountType::Offline {
        return Ok(());
    }
    let message = match kind {
        AccountType::Microsoft => "外置登录账户的披风只能上传或清除",
        _ => "正版账户的披风只能在已拥有的披风里切换",
    };
    Err(invalid_field("accountUuid", "unsupported_account", message))
}

fn draft_error(err: CapeDraftError) -> CommandError {
    match err {
        CapeDraftError::Unknown(_) => {
            invalid_field("draftKey", err.code(), "所选图片已失效，请重新选择图片")
        }
        CapeDraftError::NotCapeSize { width, height } => {
            CommandError::invalid_argument(err.to_string()).with_detail(json!({
                "field": "draftKey",
                "reason": err.code(),
                "width": width,
                "height": height,
            }))
        }
    }
}

fn change_dto(outcome: &SkinChangeOutcome) -> CapeChangeDto {
    let mut notes = Vec::new();
    if outcome.stale {
        notes.push(SkinChangeNote::Stale);
    }
    if outcome.account.is_none() {
        notes.push(SkinChangeNote::AccountRemoved);
    }
    CapeChangeDto { notes }
}

pub(crate) async fn list_owned_capes_with(
    facade: &Facade,
    textures: &TextureService,
    account_uuid: &str,
) -> Result<Vec<OwnedCapeDto>, CommandError> {
    require_kind(facade, account_uuid, AccountType::Microsoft).await?;
    let capes = facade
        .snapshot()
        .await
        .list_owned_capes(account_uuid)
        .await?;
    let previews = textures
        .cape_infos(
            capes
                .iter()
                .map(|cape| CapeRef {
                    url: cape.url.clone(),
                })
                .collect(),
        )
        .await;
    Ok(capes
        .into_iter()
        .zip(previews)
        .map(|(cape, preview)| OwnedCapeDto {
            id: cape.id,
            alias: cape.alias,
            active: cape.active,
            preview: preview.as_ref().map(cape_info_dto),
        })
        .collect())
}

pub(crate) async fn set_cape_with(
    facade: &Facade,
    account_uuid: &str,
    cape_id: Option<String>,
) -> Result<CapeChangeDto, CommandError> {
    require_kind(facade, account_uuid, AccountType::Microsoft).await?;
    let outcome = facade
        .snapshot()
        .await
        .set_cape(account_uuid, cape_id)
        .await?;
    Ok(change_dto(&outcome))
}

pub(crate) async fn prepare_cape_file_with(
    textures: &TextureService,
    path: &str,
) -> Result<CapeDraftDto, CommandError> {
    let source = Path::new(path);
    // 路径来自系统选择文件对话框；相对路径会按进程的当前目录解析，读到的不是玩家选的那张。
    if !source.is_absolute() {
        return Err(invalid_field(
            "path",
            "not_absolute",
            format!("图片路径须是绝对路径：{path}"),
        ));
    }
    let draft = textures.prepare_cape_file(source).await?;
    Ok(CapeDraftDto { key: draft.key })
}

pub(crate) async fn upload_cape_with(
    facade: &Facade,
    textures: &TextureService,
    account_uuid: &str,
    draft_key: &str,
) -> Result<CapeChangeDto, CommandError> {
    // 草稿只在内存里、只留最近几张：重启或被后来的草稿挤出后，前端手里的键就认不出了。
    let png = textures.cape_draft_bytes(draft_key).map_err(draft_error)?;
    require_kind(facade, account_uuid, AccountType::AuthlibInjector).await?;
    let outcome = facade
        .snapshot()
        .await
        .upload_cape(account_uuid, png)
        .await?;
    Ok(change_dto(&outcome))
}

pub(crate) async fn reset_cape_with(
    facade: &Facade,
    account_uuid: &str,
) -> Result<CapeChangeDto, CommandError> {
    require_kind(facade, account_uuid, AccountType::AuthlibInjector).await?;
    let outcome = facade.snapshot().await.reset_cape(account_uuid).await?;
    Ok(change_dto(&outcome))
}

#[cfg(test)]
mod tests;
