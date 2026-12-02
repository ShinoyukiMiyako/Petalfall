//! 换皮肤：把本机图片做成草稿、查能传什么、上传、恢复默认。图片字节只留在后端：前端拿草稿键经
//! petalfall-tex 的 /draft/ 取预览，上传也只收键，页面无法把任意本机文件直接发往远端。

use std::path::Path;

use petalfall_core::{
    CoreError, SkinChange, SkinChangeOutcome, SkinFormat, SkinModel, TextureService,
};
use serde::Serialize;
use serde_json::json;
use tauri::State;

use crate::commands::art::{account_skin, SkinInfoDto};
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

fn invalid_field(field: &str, reason: &str, message: impl Into<String>) -> CommandError {
    CommandError::invalid_argument(message).with_detail(json!({ "field": field, "reason": reason }))
}

pub(crate) async fn prepare_skin_file_with(
    textures: &TextureService,
    path: &str,
) -> Result<SkinDraftDto, CommandError> {
    let source = Path::new(path);
    // 路径来自系统选择文件对话框；相对路径会按进程的当前目录解析，读到的不是玩家选的那张。
    if !source.is_absolute() {
        return Err(invalid_field(
            "path",
            "not_absolute",
            format!("图片路径须是绝对路径：{path}"),
        ));
    }
    let source = source.to_path_buf();
    // 读盘、解码与重新编码都是同步的 CPU 活，放到阻塞线程池，不占异步工作线程。
    let draft = tokio::task::spawn_blocking(move || petalfall_core::prepare_skin_file(&source))
        .await
        .map_err(CoreError::from)?
        .map_err(CoreError::from)?;
    let key = textures.register_draft(draft.png, draft.format);
    Ok(SkinDraftDto {
        key,
        format: draft.format,
        suggested_model: draft.suggested_model,
        hat: draft.hat,
    })
}

pub(crate) async fn skin_upload_options_with(
    facade: &Facade,
    account_uuid: &str,
) -> Result<SkinUploadOptionsDto, CommandError> {
    let options = facade
        .snapshot()
        .await
        .skin_upload_options(account_uuid)
        .await?;
    Ok(SkinUploadOptionsDto {
        skin: options.skin,
        cape: options.cape,
    })
}

pub(crate) async fn upload_skin_with(
    facade: &Facade,
    textures: &TextureService,
    account_uuid: &str,
    draft_key: &str,
    model: SkinModel,
) -> Result<SkinChangeDto, CommandError> {
    // 草稿只在内存里、只留最近几张：重启或被后来的草稿挤出后，前端手里的键就认不出了。
    let draft = textures.draft(account_uuid, draft_key).ok_or_else(|| {
        invalid_field(
            "draftKey",
            "unknown_draft",
            "所选图片已失效，请重新选择图片",
        )
    })?;
    // 旧格式只有宽臂的贴图布局，服务器收下细臂后怎么处理没有定论，不发出去试探。
    if draft.format == SkinFormat::Legacy && model == SkinModel::Slim {
        return Err(invalid_field(
            "model",
            "slim_needs_modern",
            "64x32 的旧格式皮肤只支持宽臂",
        ));
    }
    let outcome = facade
        .snapshot()
        .await
        .change_skin(
            account_uuid,
            SkinChange::Upload {
                png: draft.png,
                model,
            },
        )
        .await?;
    change_dto(textures, account_uuid, outcome).await
}

pub(crate) async fn reset_skin_with(
    facade: &Facade,
    textures: &TextureService,
    account_uuid: &str,
) -> Result<SkinChangeDto, CommandError> {
    let outcome = facade
        .snapshot()
        .await
        .change_skin(account_uuid, SkinChange::Reset)
        .await?;
    change_dto(textures, account_uuid, outcome).await
}

/// 换完之后的回答。新皮肤照 `skin_info` 命令的规则给，这一步顺带把它下进皮肤缓存，下次再换时它就能当「上一张」。
/// 换下的那张在换完之后才从缓存登记：旧地址的缓存要到下次启动清理时才删，换完再读与换之前读是同一张，门面因此
/// 不必持有外壳托管的材质服务。
async fn change_dto(
    textures: &TextureService,
    account_uuid: &str,
    outcome: SkinChangeOutcome,
) -> Result<SkinChangeDto, CommandError> {
    let skin = match outcome.account.as_ref() {
        Some(account) => {
            let remote = match account.skin.as_ref() {
                Some(skin) => textures.skin_info(skin).await,
                None => None,
            };
            account_skin(account, remote.as_ref(), textures.status().default_skins)?
        }
        None => None,
    };
    let previous = match outcome.previous.as_ref() {
        None => PreviousSkinDto::Default,
        Some(old) => match textures.hold_previous(account_uuid, old).await {
            Some(key) => PreviousSkinDto::Skin {
                key,
                model: old.model,
            },
            None => PreviousSkinDto::Unavailable,
        },
    };
    let mut notes = Vec::new();
    if outcome.stale {
        notes.push(SkinChangeNote::Stale);
    }
    if outcome.account.is_none() {
        notes.push(SkinChangeNote::AccountRemoved);
    }
    Ok(SkinChangeDto {
        skin,
        previous,
        notes,
    })
}

#[cfg(test)]
mod tests;
