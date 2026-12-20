//! 存档里的数据包：列出、从本地添加、移到回收站、启用停用与检查更新。从平台安装、按检查结果更新走
//! `install_resource`。
//!
//! 改动都写存档（`datapacks` 文件夹与 level.dat），与安装数据包同一套占用：以「改动」占住实例，记下正在写存档、等备份与恢复
//! 让开，游戏在开着这个实例或共用这份存档的实例时报 `instance_busy`。开着的游戏会按内存里的状态重写 level.dat，换了也留不住。

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use petalfall_core::{
    DataPackEntry, DataPackUpdate, PackMeta, Petalfall, RecycleBin, WorldDataPacks,
};
use serde::Serialize;
use tauri::State;

use crate::commands::instances::{
    check_world, ensure_game_closed, ensure_saves_free_for_writing, InstanceActivity, InstanceLocks,
};
use crate::commands::CommandError;
use crate::facade::Facade;

/// PNG 文件头。包里的 pack.png 只有真是 PNG 时才交给界面当图片画。
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorldDataPacksDto {
    /// level.dat 里记着启用状态；为 false 时停用不了（存档没被 1.13 及以后的版本打开过）。
    pub recorded: bool,
    /// 按文件名排序。
    pub packs: Vec<DataPackDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DataPackDto {
    pub file_name: String,
    pub is_dir: bool,
    pub size_bytes: u64,
    /// Unix 毫秒。
    pub modified_at: Option<u64>,
    pub enabled: bool,
    pub meta: PackMetaDto,
    /// 包里的 pack.png，`data:image/png;base64,…`；没有、太大或不是 PNG 时为 null。
    pub icon: Option<String>,
}

/// 包里 pack.mcmeta 的读取情况；`missing` 与 `unreadable` 的包游戏不会加载。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PackMetaDto {
    Read { description: Option<String> },
    Missing,
    Unreadable { reason: String },
}

fn world_data_packs_dto(listed: WorldDataPacks) -> WorldDataPacksDto {
    WorldDataPacksDto {
        recorded: listed.recorded,
        packs: listed.packs.into_iter().map(data_pack_dto).collect(),
    }
}

fn data_pack_dto(pack: DataPackEntry) -> DataPackDto {
    DataPackDto {
        file_name: pack.file_name,
        is_dir: pack.is_dir,
        size_bytes: pack.size_bytes,
        modified_at: pack.modified_at,
        enabled: pack.enabled,
        meta: match pack.meta {
            PackMeta::Read { description } => PackMetaDto::Read { description },
            PackMeta::Missing => PackMetaDto::Missing,
            PackMeta::Unreadable(reason) => PackMetaDto::Unreadable { reason },
        },
        icon: pack
            .icon_png
            .filter(|bytes| bytes.starts_with(PNG_SIGNATURE))
            .map(|bytes| format!("data:image/png;base64,{}", STANDARD.encode(bytes))),
    }
}

/// 实例 `id` 里存档 `world` 的数据包。只读，不占实例。存档不在报 `world_not_found`，level.dat 读不懂报
/// `level_dat_unreadable`。
#[tauri::command]
pub async fn list_data_packs(
    id: String,
    world: String,
    facade: State<'_, Facade>,
) -> Result<WorldDataPacksDto, CommandError> {
    check_world(&world)?;
    let petalfall = facade.snapshot().await;
    Ok(world_data_packs_dto(
        petalfall.list_data_packs(&id, &world).await?,
    ))
}

/// 把本地的 `.zip` 数据包（`paths` 为绝对路径）复制进存档的 datapacks 文件夹，返回落盘的文件名。同名的包换掉，旧文件
/// 移入回收站。占用规则见模块说明。
#[tauri::command]
pub async fn add_data_packs(
    id: String,
    world: String,
    paths: Vec<String>,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<Vec<String>, CommandError> {
    check_world(&world)?;
    if paths.is_empty() || paths.iter().any(|path| path.trim().is_empty()) {
        return Err(CommandError::invalid_argument(
            "paths 不能为空，也不能有空路径",
        ));
    }
    let sources: Vec<std::path::PathBuf> = paths.iter().map(std::path::PathBuf::from).collect();
    let petalfall = facade.snapshot().await;
    writing_world(&petalfall, &locks, &id, async {
        petalfall
            .add_data_packs(&id, &world, &sources, RecycleBin)
            .await
    })
    .await
}

/// 把存档里的数据包（文件或文件夹）移入回收站。占用规则见模块说明。
#[tauri::command]
pub async fn trash_data_pack(
    id: String,
    world: String,
    file_name: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<(), CommandError> {
    check_world(&world)?;
    let petalfall = facade.snapshot().await;
    writing_world(&petalfall, &locks, &id, async {
        petalfall
            .trash_data_pack(&id, &world, &file_name, RecycleBin)
            .await
    })
    .await
}

/// 启用或停用存档里的数据包，写进 level.dat。存档没记着启用状态时报 `level_dat_unreadable`。占用规则见模块说明。
#[tauri::command]
pub async fn set_data_pack_enabled(
    id: String,
    world: String,
    file_name: String,
    enabled: bool,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<(), CommandError> {
    check_world(&world)?;
    let petalfall = facade.snapshot().await;
    writing_world(&petalfall, &locks, &id, async {
        petalfall
            .set_data_pack_enabled(&id, &world, &file_name, enabled)
            .await
    })
    .await
}

/// 存档里哪些数据包有新版本：按文件哈希向 Modrinth 与 CurseForge 反查，只读，不占实例。
#[tauri::command]
pub async fn check_data_pack_updates(
    id: String,
    world: String,
    facade: State<'_, Facade>,
) -> Result<Vec<DataPackUpdate>, CommandError> {
    check_world(&world)?;
    let petalfall = facade.snapshot().await;
    Ok(petalfall.check_data_pack_updates(&id, &world).await?)
}

/// 占住实例、记下正在写存档，确认游戏没开着之后再做 `work`。
async fn writing_world<T>(
    petalfall: &Petalfall,
    locks: &InstanceLocks,
    id: &str,
    work: impl std::future::Future<Output = petalfall_core::Result<T>>,
) -> Result<T, CommandError> {
    let scoped = locks.in_dir(petalfall.game_dir());
    let _guard = scoped.acquire(id, InstanceActivity::Modifying)?;
    // 先记下再查，与备份、恢复先占后查对称：两边同时发起时至少有一方被挡住。
    let _writing = scoped.write_saves(id);
    ensure_saves_free_for_writing(petalfall, locks, id).await?;
    ensure_game_closed(petalfall, locks, id).await?;
    Ok(work.await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::error::code;

    /// 游戏开着这个实例时不动存档，关了之后照常做。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn writes_wait_for_the_game_to_close() {
        let dir = tempfile::tempdir().unwrap();
        let version_dir = dir.path().join(".minecraft/versions/生存");
        std::fs::create_dir_all(&version_dir).unwrap();
        std::fs::write(
            version_dir.join("生存.json"),
            r#"{"id":"生存","type":"release","mainClass":"m"}"#,
        )
        .unwrap();
        let config = petalfall_core::PetalfallConfig {
            game_directory: Some(dir.path().join(".minecraft")),
            isolation_policy: petalfall_core::IsolationPolicy::All,
            ..petalfall_core::PetalfallConfig::default()
        };
        let petalfall = Petalfall::open(
            config,
            dir.path().to_path_buf(),
            dir.path().join("config.json"),
        )
        .unwrap();
        let locks = InstanceLocks::default();
        let mut ran = false;

        let game = locks.acquire("生存", InstanceActivity::Running).unwrap();
        let refused = writing_world(&petalfall, &locks, "生存", async {
            ran = true;
            Ok(())
        })
        .await
        .unwrap_err();
        assert_eq!(refused.code, code::INSTANCE_BUSY);
        assert!(!ran);

        drop(game);
        writing_world(&petalfall, &locks, "生存", async {
            ran = true;
            Ok(())
        })
        .await
        .unwrap();
        assert!(ran);
    }

    #[test]
    fn only_png_icons_become_data_urls() {
        let pack = |icon: &[u8]| DataPackEntry {
            file_name: "a.zip".to_owned(),
            is_dir: false,
            size_bytes: 1,
            modified_at: None,
            enabled: true,
            meta: PackMeta::Unreadable("坏了".to_owned()),
            icon_png: Some(icon.to_vec()),
        };
        let png = data_pack_dto(pack(b"\x89PNG\r\n\x1a\nrest"));
        assert_eq!(
            png.icon.as_deref(),
            Some("data:image/png;base64,iVBORw0KGgpyZXN0")
        );
        assert_eq!(data_pack_dto(pack(b"GIF89a")).icon, None);
        let json = serde_json::to_value(&png).unwrap();
        assert_eq!(
            json["meta"],
            serde_json::json!({ "kind": "unreadable", "reason": "坏了" })
        );
    }
}
