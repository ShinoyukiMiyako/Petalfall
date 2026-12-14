//! 实例页的「资源」标签：资源包与光影的列表、启用停用与排序、切换光影、移至回收站、从本地添加、认出平台来源与检查更新。
//!
//! 启停、排序、切换光影与移除写游戏设置或碰游戏占着的包：本实例，或共用同一个工作目录的不隔离实例开着游戏时报
//! `instance_busy`（[`ensure_game_closed`]），开着的游戏退出时会按内存里的状态重写设置。添加只新增文件，游戏开着也照常放。
//! 这些命令都以「改动 Mod 与资源」占住实例：它们按实例名解析工作目录再写文件，同时被改名或删除的话会写到旧路径上。
//! 检查更新只读文件、问平台，不占实例；按检查结果更新走 `install_resource`。

use std::path::PathBuf;

use petalfall_core::{
    is_mod_file_busy, CoreError, Disposer, InstancePacks, ModVersionInfo, PackInfo, PackKind,
    PackOrigin, Platform, RecycleBin, TextureService,
};
use serde::Serialize;
use tauri::State;

use crate::commands::instances::{
    ensure_game_closed, instance_error, pack_dto, InstanceActivity, InstanceLocks, PackDto,
};
use crate::commands::mods::mods_error;
use crate::commands::CommandError;
use crate::facade::Facade;

/// 包自带的说明与图标。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PackInfoDto {
    /// `pack.mcmeta` 里的说明，去掉了格式代码；没有为 null。
    pub description: Option<String>,
    /// 包里 `pack.png` 在材质协议上的键（`/pack/<键>`）；没有为 null。
    pub icon: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ListedResourcePackDto {
    #[serde(flatten)]
    pub pack: PackDto,
    #[serde(flatten)]
    pub info: PackInfoDto,
    /// 在游戏里启用时的加载顺序（从 1 起，越大越优先）；未启用为 null。
    pub load_order: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ListedShaderPackDto {
    #[serde(flatten)]
    pub pack: PackDto,
    #[serde(flatten)]
    pub info: PackInfoDto,
    /// 是否为当前选用的光影。
    pub active: bool,
}

/// 实例工作目录里的资源包与光影包。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InstancePacksDto {
    pub resource_packs: Vec<ListedResourcePackDto>,
    pub shader_packs: Vec<ListedShaderPackDto>,
    /// 游戏写出了 `options.txt`，能改资源包的启用状态。
    pub resource_settings: bool,
    /// 光影 Mod 写出了设置文件，能切换光影。
    pub shader_settings: bool,
}

/// 一个资源包或光影在平台上的来源，与适合本实例的新版本。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PackOriginDto {
    /// resource_pack / shader。
    pub kind: &'static str,
    /// 文件夹里的文件名，与平台上这个版本的文件名相同。
    pub file_name: String,
    pub platform: Platform,
    pub project_id: String,
    /// 工程名；平台没给为 null。
    pub title: Option<String>,
    /// 装着的版本。
    pub current: ModVersionInfo,
    /// 比装着的新、标明支持实例游戏版本的最新版本；没有、或它的文件已在同一个文件夹里为 null。同一工程并排放着几份时只给
    /// 更新会换下的那几份。
    pub latest: Option<ModVersionInfo>,
    /// 装 `latest` 换不下这份文件：工程在文件夹里的几份（或唯一一份）都是共用工作目录的别的实例在用的，装上只是在旁边另放
    /// 一份新版本。并排几份时只标一份：启用着的，都没启用时最新的那份。`latest` 为 null 时为 false。
    pub keeps_current: bool,
    /// 检查时这份在不在用：资源包在启用列表里，光影是当前光影，口径同列表的 `load_order` 与 `active`。同一工程并排几份时
    /// 新版本报在哪一份上随它变，界面拿它与此刻的列表比，看出检查之后换没换过。
    pub enabled: bool,
}

/// 检查更新查过的一个文件。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CheckedPackDto {
    /// resource_pack / shader。
    pub kind: &'static str,
    pub file_name: String,
}

/// 一次检查更新的结果。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PackUpdatesDto {
    /// 这次查过的文件（两个文件夹里的 `.zip`），认不出来源的也在里面；检查之后才放进来的不在。
    pub checked: Vec<CheckedPackDto>,
    /// 认出来源的那些。
    pub origins: Vec<PackOriginDto>,
}

fn origin_dto(origin: PackOrigin) -> PackOriginDto {
    PackOriginDto {
        kind: pack_kind_name(origin.kind),
        file_name: origin.file_name,
        platform: origin.platform,
        project_id: origin.project_id,
        title: origin.title,
        current: origin.current,
        latest: origin.latest,
        keeps_current: origin.keeps_current,
        enabled: origin.enabled,
    }
}

/// 命令参数与错误 detail 里包的种类名。
pub(crate) fn pack_kind_name(kind: PackKind) -> &'static str {
    match kind {
        PackKind::ResourcePack => "resource_pack",
        PackKind::Shader => "shader",
    }
}

fn parse_pack_kind(kind: &str) -> Result<PackKind, CommandError> {
    match kind {
        "resource_pack" => Ok(PackKind::ResourcePack),
        "shader" => Ok(PackKind::Shader),
        other => Err(CommandError::invalid_argument(format!(
            "未知的包种类：{other}"
        ))),
    }
}

/// 文件被占用时与 Mod 一样报 `mod_file_busy`，移至回收站失败带上路径与原因。
fn pack_error(err: CoreError) -> CommandError {
    if is_mod_file_busy(&err) {
        mods_error(err)
    } else {
        instance_error(err)
    }
}

fn info_dto(info: PackInfo, textures: &TextureService) -> PackInfoDto {
    PackInfoDto {
        description: info.description,
        icon: info.icon.map(|png| textures.register_pack_icon(png)),
    }
}

fn packs_dto(packs: InstancePacks, textures: &TextureService) -> InstancePacksDto {
    InstancePacksDto {
        resource_packs: packs
            .resource_packs
            .into_iter()
            .map(|listed| ListedResourcePackDto {
                pack: pack_dto(listed.entry.pack),
                info: info_dto(listed.info, textures),
                load_order: listed.entry.load_order,
            })
            .collect(),
        shader_packs: packs
            .shader_packs
            .into_iter()
            .map(|listed| ListedShaderPackDto {
                pack: pack_dto(listed.entry.pack),
                info: info_dto(listed.info, textures),
                active: listed.entry.active,
            })
            .collect(),
        resource_settings: packs.resource_settings,
        shader_settings: packs.shader_settings,
    }
}

/// 实例工作目录里的资源包与光影包，带图标与说明。图标登记到材质协议上，界面按键去取。
#[tauri::command]
pub async fn list_packs(
    id: String,
    facade: State<'_, Facade>,
    textures: State<'_, TextureService>,
) -> Result<InstancePacksDto, CommandError> {
    let petalfall = facade.snapshot().await;
    let packs = petalfall
        .instance_packs(&id)
        .await
        .map_err(instance_error)?;
    Ok(packs_dto(packs, &textures))
}

/// 资源包的启用列表整份换成 `enabled`（按加载顺序，先加载的在前）。游戏还没写出 `options.txt` 时报
/// `pack_settings_missing`。
#[tauri::command]
pub async fn set_resource_packs(
    id: String,
    enabled: Vec<String>,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<(), CommandError> {
    set_resource_packs_with(&facade, &locks, &id, &enabled).await
}

pub(crate) async fn set_resource_packs_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    enabled: &[String],
) -> Result<(), CommandError> {
    let _guard = locks.acquire(id, InstanceActivity::Modifying)?;
    let petalfall = facade.snapshot().await;
    ensure_game_closed(&petalfall, locks, id).await?;
    petalfall
        .set_resource_packs(id, enabled)
        .await
        .map_err(instance_error)
}

/// 选用光影 `file_name`；null 为关闭光影。光影 Mod 还没写出设置文件时报 `pack_settings_missing`。
#[tauri::command]
pub async fn select_shader(
    id: String,
    file_name: Option<String>,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<(), CommandError> {
    select_shader_with(&facade, &locks, &id, file_name.as_deref()).await
}

pub(crate) async fn select_shader_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    file_name: Option<&str>,
) -> Result<(), CommandError> {
    let _guard = locks.acquire(id, InstanceActivity::Modifying)?;
    let petalfall = facade.snapshot().await;
    ensure_game_closed(&petalfall, locks, id).await?;
    petalfall
        .select_shader(id, file_name)
        .await
        .map_err(instance_error)
}

/// 把一个资源包或光影包（`kind` 为 resource_pack / shader）移至回收站。
#[tauri::command]
pub async fn remove_pack(
    id: String,
    kind: String,
    file_name: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<(), CommandError> {
    remove_pack_with(&facade, &locks, &id, &kind, &file_name, RecycleBin).await
}

pub(crate) async fn remove_pack_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    kind: &str,
    file_name: &str,
    disposer: impl Disposer + 'static,
) -> Result<(), CommandError> {
    let kind = parse_pack_kind(kind)?;
    let _guard = locks.acquire(id, InstanceActivity::Modifying)?;
    let petalfall = facade.snapshot().await;
    ensure_game_closed(&petalfall, locks, id).await?;
    petalfall
        .remove_pack(id, kind, file_name, disposer)
        .await
        .map_err(pack_error)
}

/// 实例的资源包与光影各自来自哪个平台的哪一版，以及适合本实例的新版本，连同查过哪些文件。按文件哈希向 Modrinth 与
/// CurseForge 反查，认不出的不在 `origins` 里。只读，不占实例。
#[tauri::command]
pub async fn check_pack_updates(
    id: String,
    facade: State<'_, Facade>,
) -> Result<PackUpdatesDto, CommandError> {
    let petalfall = facade.snapshot().await;
    let updates = petalfall.check_pack_updates(&id).await?;
    Ok(PackUpdatesDto {
        checked: updates
            .checked
            .into_iter()
            .map(|(kind, file_name)| CheckedPackDto {
                kind: pack_kind_name(kind),
                file_name,
            })
            .collect(),
        origins: updates.origins.into_iter().map(origin_dto).collect(),
    })
}

/// 添加本地包时一个文件的结果；失败项带上与命令错误同形状的 `error`。
#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum LocalPackResultDto {
    Ok {
        source: String,
        file_name: String,
        /// resource_pack / shader。
        kind: &'static str,
    },
    Error {
        source: String,
        error: CommandError,
    },
}

/// 把玩家选的或拖进来的本地 `.zip` 与文件夹按内容放进资源包或光影文件夹，逐个给出结果（顺序同入参）。单个被拒
/// （`local_pack_refused`，message 可以直接给玩家看）不影响其余；整次调用只在参数不合法、实例被占或实例本身解析不了时
/// 失败。游戏开着也照常添加。
#[tauri::command]
pub async fn add_local_packs(
    id: String,
    paths: Vec<String>,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<Vec<LocalPackResultDto>, CommandError> {
    add_local_packs_with(&facade, &locks, &id, &paths).await
}

pub(crate) async fn add_local_packs_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    paths: &[String],
) -> Result<Vec<LocalPackResultDto>, CommandError> {
    if paths.is_empty() || paths.iter().any(|path| path.trim().is_empty()) {
        return Err(CommandError::invalid_argument(
            "paths 不能为空，也不能含空路径",
        ));
    }
    let _guard = locks.acquire(id, InstanceActivity::Modifying)?;
    let petalfall = facade.snapshot().await;
    let sources: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
    let outcomes = petalfall
        .add_local_packs(id, &sources)
        .await
        .map_err(instance_error)?;
    Ok(outcomes
        .into_iter()
        .map(|outcome| {
            let source = outcome.source.display().to_string();
            match outcome.result {
                Ok((file_name, kind)) => LocalPackResultDto::Ok {
                    source,
                    file_name,
                    kind: pack_kind_name(kind),
                },
                Err(err) => LocalPackResultDto::Error {
                    source,
                    error: instance_error(err),
                },
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::error::code;
    use petalfall_core::{IsolationPolicy, Petalfall, PetalfallConfig};
    use serde_json::json;
    use std::path::Path;

    const ID: &str = "1.21";

    /// 不隔离的原版实例：工作目录就是游戏目录，与别的不隔离实例共用 options.txt。
    async fn facade_with_instance(root: &Path) -> (Facade, PathBuf) {
        let mc = root.join(".minecraft");
        let dir = mc.join("versions").join(ID);
        tokio::fs::create_dir_all(&dir).await.unwrap();
        tokio::fs::write(
            dir.join(format!("{ID}.json")),
            format!(r#"{{"id":"{ID}","type":"release","mainClass":"m"}}"#),
        )
        .await
        .unwrap();
        let mut petalfall = Petalfall::open(
            PetalfallConfig::default(),
            root.to_path_buf(),
            root.join("config.json"),
        )
        .unwrap();
        petalfall.set_game_dir(&mc);
        petalfall.set_isolation_policy(IsolationPolicy::Disabled);
        (Facade::new(petalfall), mc)
    }

    /// 游戏开着时启停、切光影、移除报 instance_busy，添加照常放进去；设置文件不在时报 pack_settings_missing 并带种类。
    #[tokio::test]
    async fn settings_wait_for_the_game_while_adding_does_not() {
        let tmp = tempfile::tempdir().unwrap();
        let (facade, mc) = facade_with_instance(tmp.path()).await;
        let locks = InstanceLocks::default();
        let source = tmp.path().join("BSL");
        tokio::fs::create_dir_all(source.join("shaders"))
            .await
            .unwrap();

        let running = locks.acquire(ID, InstanceActivity::Running).unwrap();
        let busy = set_resource_packs_with(&facade, &locks, ID, &[])
            .await
            .unwrap_err();
        assert_eq!(busy.code, code::INSTANCE_BUSY);
        let busy = select_shader_with(&facade, &locks, ID, None)
            .await
            .unwrap_err();
        assert_eq!(busy.code, code::INSTANCE_BUSY);
        let busy = remove_pack_with(&facade, &locks, ID, "shader", "BSL", RecycleBin)
            .await
            .unwrap_err();
        assert_eq!(busy.code, code::INSTANCE_BUSY);
        let added = add_local_packs_with(&facade, &locks, ID, &[source.display().to_string()])
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(&added).unwrap(),
            json!([{ "status": "ok", "source": source.display().to_string(), "file_name": "BSL", "kind": "shader" }])
        );
        assert!(mc.join("shaderpacks").join("BSL").join("shaders").is_dir());
        drop(running);

        let missing = select_shader_with(&facade, &locks, ID, Some("BSL"))
            .await
            .unwrap_err();
        assert_eq!(missing.code, code::PACK_SETTINGS_MISSING);
        assert_eq!(missing.detail, Some(json!({ "kind": "shader" })));
        let missing = set_resource_packs_with(&facade, &locks, ID, &[])
            .await
            .unwrap_err();
        assert_eq!(missing.detail, Some(json!({ "kind": "resource_pack" })));
    }

    /// 被拒的文件带上路径、原因与参数，界面按原因写别的语言的句子；未知的包种类是参数错误。
    #[tokio::test]
    async fn refused_packs_carry_their_reason() {
        let tmp = tempfile::tempdir().unwrap();
        let (facade, mc) = facade_with_instance(tmp.path()).await;
        let locks = InstanceLocks::default();
        let taken = mc.join("shaderpacks").join("BSL");
        tokio::fs::create_dir_all(taken.join("shaders"))
            .await
            .unwrap();
        let source = tmp.path().join("BSL");
        tokio::fs::create_dir_all(source.join("shaders"))
            .await
            .unwrap();

        let added = add_local_packs_with(&facade, &locks, ID, &[source.display().to_string()])
            .await
            .unwrap();
        let LocalPackResultDto::Error { error, .. } = &added[0] else {
            panic!("重名的应当被拒：{added:?}");
        };
        assert_eq!(error.code, code::LOCAL_PACK_REFUSED);
        assert_eq!(
            error.detail,
            Some(json!({
                "path": source.display().to_string(),
                "reason": "name_taken",
                "file_name": "BSL",
                "folder": "shaderpacks",
            }))
        );
        let err = remove_pack_with(&facade, &locks, ID, "datapack", "x.zip", RecycleBin)
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
    }
}
