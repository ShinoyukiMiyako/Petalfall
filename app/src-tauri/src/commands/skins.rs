//! 换皮肤：把本机图片做成草稿、查能传什么、上传、恢复默认。图片字节只留在后端：前端拿草稿键经
//! petalfall-tex 的 /draft/ 取预览，上传也只收键，页面无法把任意本机文件直接发往远端。

use petalfall_core::{SkinFormat, SkinModel, TextureService};
use serde::Serialize;
use tauri::State;

use crate::commands::art::SkinInfoDto;
use crate::commands::error::code;
use crate::commands::CommandError;
use crate::facade::Facade;

/// 做好的草稿。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SkinDraftDto {
    /// /draft/<key>.png 的键，40 位小写十六进制。
    pub key: String,
    /// "modern" | "legacy"
    pub format: SkinFormat,
    /// "wide" | "slim"
    pub suggested_model: SkinModel,
    pub hat: bool,
}

/// 这个账户能从落樱传哪几种材质。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SkinUploadOptionsDto {
    pub skin: bool,
    pub cape: bool,
}

/// 换之前那张皮肤：skin 可以「换回上一张」（键同样经 /draft/ 取图、交回 upload_skin）；default 之前没有皮肤，
/// 换回就是恢复默认；unavailable 旧皮肤的缓存不在或不合规，只能恢复默认。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PreviousSkinDto {
    Skin { key: String, model: SkinModel },
    Default,
    Unavailable,
}

/// 换完之后要另外告诉玩家的情况。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SkinChangeNote {
    /// 服务器接受了，读回的档案还不是新皮肤。
    Stale,
    /// 换好了，但账户在等回音期间被删，没有写回。
    AccountRemoved,
}

/// 换皮肤的结果。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SkinChangeDto {
    /// 换完之后这个账户画哪张，规则同 skin_info；账户已被删时为 null。
    pub skin: Option<SkinInfoDto>,
    pub previous: PreviousSkinDto,
    pub notes: Vec<SkinChangeNote>,
}

/// 把玩家选的本机图片做成草稿：校验、重新编码后登记进材质服务的草稿表，返回取预览与上传用的键。
#[tauri::command]
pub async fn prepare_skin_file(
    path: String,
    textures: State<'_, TextureService>,
) -> Result<SkinDraftDto, CommandError> {
    prepare_skin_file_with(&textures, &path).await
}

/// 这个账户能从落樱传哪几种材质。
#[tauri::command]
pub async fn skin_upload_options(
    account_uuid: String,
    facade: State<'_, Facade>,
) -> Result<SkinUploadOptionsDto, CommandError> {
    skin_upload_options_with(&facade, &account_uuid).await
}

/// 上传一张草稿（或「上一张」）作为这个账户的皮肤。
#[tauri::command]
pub async fn upload_skin(
    account_uuid: String,
    draft_key: String,
    model: SkinModel,
    facade: State<'_, Facade>,
    textures: State<'_, TextureService>,
) -> Result<SkinChangeDto, CommandError> {
    upload_skin_with(&facade, &textures, &account_uuid, &draft_key, model).await
}

/// 把这个账户的皮肤恢复为默认（外置登录为清除皮肤）。
#[tauri::command]
pub async fn reset_skin(
    account_uuid: String,
    facade: State<'_, Facade>,
    textures: State<'_, TextureService>,
) -> Result<SkinChangeDto, CommandError> {
    reset_skin_with(&facade, &textures, &account_uuid).await
}

pub(crate) async fn prepare_skin_file_with(
    textures: &TextureService,
    path: &str,
) -> Result<SkinDraftDto, CommandError> {
    let _ = (textures, path);
    Err(CommandError::new(
        code::INTERNAL,
        "skin-upload 占位：prepare_skin_file 尚未实现",
    ))
}

pub(crate) async fn skin_upload_options_with(
    facade: &Facade,
    account_uuid: &str,
) -> Result<SkinUploadOptionsDto, CommandError> {
    let _ = (facade, account_uuid);
    Err(CommandError::new(
        code::INTERNAL,
        "skin-upload 占位：skin_upload_options 尚未实现",
    ))
}

pub(crate) async fn upload_skin_with(
    facade: &Facade,
    textures: &TextureService,
    account_uuid: &str,
    draft_key: &str,
    model: SkinModel,
) -> Result<SkinChangeDto, CommandError> {
    let _ = (facade, textures, account_uuid, draft_key, model);
    Err(CommandError::new(
        code::INTERNAL,
        "skin-upload 占位：upload_skin 尚未实现",
    ))
}

pub(crate) async fn reset_skin_with(
    facade: &Facade,
    textures: &TextureService,
    account_uuid: &str,
) -> Result<SkinChangeDto, CommandError> {
    let _ = (facade, textures, account_uuid);
    Err(CommandError::new(
        code::INTERNAL,
        "skin-upload 占位：reset_skin 尚未实现",
    ))
}
