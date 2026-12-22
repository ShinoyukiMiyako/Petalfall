//! 磁盘占用：当前游戏目录与落樱自己的文件各占多少，以及清理没有任何版本在用的库文件与资源文件。
//!
//! 统计只读，不占锁：遍历途中有安装写进来，数字差一点，重新计算即可。清理经 [`InstanceLocks`] 占住整个游戏目录
//! （[`crate::commands::instances::ScopedLocks::sweep`]）：目录里有安装、补全、启动、运行中的游戏等在做时报
//! `instance_busy`，清理期间这些事报 `game_dir_cleaning`；门面在占住之后按此刻的盘面重算哪些文件没人用。

use petalfall_core::disk_usage::{CacheSkipReason, CleanCacheOutcome, SkippedCacheDir};
use petalfall_core::{
    CleanupOutcome, DiskUsage, InstanceUsage, TextureService, UnresolvedKind, UnresolvedReason,
    UnresolvedVersion, UnusedFiles,
};
use serde::Serialize;
use tauri::State;

use crate::commands::instances::InstanceLocks;
use crate::commands::CommandError;
use crate::facade::Facade;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DiskUsageDto {
    /// 实例库列出的实例，按占用从大到小。
    pub instances: Vec<InstanceUsageDto>,
    pub base_versions_bytes: u64,
    pub libraries_bytes: u64,
    pub assets_bytes: u64,
    pub other_bytes: u64,
    pub java_bytes: u64,
    pub world_backups_bytes: u64,
    pub cache_bytes: u64,
    /// 没有任何版本在用的库文件与资源文件；`unresolved` 不为空时推不出来，为 null。
    pub unused: Option<UnusedFilesDto>,
    /// 推不出用到哪些文件的版本，按 id 不分大小写升序。
    pub unresolved: Vec<UnresolvedVersionDto>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InstanceUsageDto {
    pub id: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UnusedFilesDto {
    pub files: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UnresolvedVersionDto {
    pub id: String,
    /// `version_json`：版本 JSON 读不出来或解析不了；`missing_parent`：继承的版本不在；`files`：推不出它用到的文件
    /// （继承关系有误、资源索引坏了等）。
    pub reason: &'static str,
    /// `instance`：实例库列出的实例；`base_version`：依赖版本卡列出、清理得了的依赖版本；`base_version_in_use`：
    /// 依赖版本卡列出、却清理不了的依赖版本（不在依赖版本记录里，或有实例继承着），要先处理继承它的实例；`linked`：
    /// 以目录联接或符号链接放进 `versions/` 的版本，实例库与依赖版本卡都不列。
    pub kind: &'static str,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CleanupOutcomeDto {
    pub deleted_files: u64,
    pub deleted_bytes: u64,
    /// 删不掉而跳过的文件数。
    pub failed_files: u64,
    /// 不为空时什么都没删，含义同 [`DiskUsageDto::unresolved`]。
    pub unresolved: Vec<UnresolvedVersionDto>,
}

/// 统计当前游戏目录与落樱自己的文件的占用。
#[tauri::command]
pub async fn disk_usage(facade: State<'_, Facade>) -> Result<DiskUsageDto, CommandError> {
    disk_usage_with(&facade).await
}

pub(crate) async fn disk_usage_with(facade: &Facade) -> Result<DiskUsageDto, CommandError> {
    let usage = facade.snapshot().await.disk_usage().await?;
    Ok(disk_usage_dto(usage))
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CleanCacheResultDto {
    pub files: u64,
    pub bytes: u64,
    /// 删不掉而跳过的文件数。
    pub failed_files: u64,
    /// 没有清理的目录。
    pub skipped: Vec<SkippedCacheDto>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SkippedCacheDto {
    pub path: String,
    /// `linked`：是目录联接或符号链接；`protected`：与实例、存档、备份、账户等目录互相包含。
    pub reason: &'static str,
}

/// 清理后忘掉登记过的远程图片、重选材质源，避免继续引用已经移除的图片与下载材质。
#[tauri::command]
pub async fn clean_launcher_cache(
    app: tauri::AppHandle,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
    textures: State<'_, TextureService>,
) -> Result<CleanCacheResultDto, CommandError> {
    let outcome = clean_launcher_cache_with(&facade, &locks, &textures).await;
    crate::textures::refresh_on_success(&app, &outcome).await;
    outcome
}

async fn clean_launcher_cache_with(
    facade: &Facade,
    locks: &InstanceLocks,
    textures: &TextureService,
) -> Result<CleanCacheResultDto, CommandError> {
    let snapshot = facade.snapshot().await;
    let _sweep = locks.in_dir(snapshot.game_dir()).sweep()?;
    let outcome = snapshot.clean_launcher_cache().await?;
    textures.forget_remote_images();
    Ok(clean_cache_dto(outcome))
}

fn clean_cache_dto(outcome: CleanCacheOutcome) -> CleanCacheResultDto {
    CleanCacheResultDto {
        files: outcome.files,
        bytes: outcome.bytes,
        failed_files: outcome.failed_files,
        skipped: outcome
            .skipped
            .into_iter()
            .map(|SkippedCacheDir { path, reason }| SkippedCacheDto {
                path: path.display().to_string(),
                reason: match reason {
                    CacheSkipReason::Linked => "linked",
                    CacheSkipReason::Protected => "protected",
                },
            })
            .collect(),
    }
}

/// 删除当前游戏目录里没有任何版本在用的库文件与资源文件。
#[tauri::command]
pub async fn clean_unused_files(
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<CleanupOutcomeDto, CommandError> {
    clean_unused_files_with(&facade, &locks).await
}

pub(crate) async fn clean_unused_files_with(
    facade: &Facade,
    locks: &InstanceLocks,
) -> Result<CleanupOutcomeDto, CommandError> {
    let snapshot = facade.snapshot().await;
    let _sweep = locks.in_dir(snapshot.game_dir()).sweep()?;
    Ok(match snapshot.clean_unused_files().await? {
        CleanupOutcome::Cleaned {
            deleted_files,
            deleted_bytes,
            failed_files,
        } => CleanupOutcomeDto {
            deleted_files,
            deleted_bytes,
            failed_files,
            unresolved: Vec::new(),
        },
        CleanupOutcome::Unresolved(unresolved) => CleanupOutcomeDto {
            deleted_files: 0,
            deleted_bytes: 0,
            failed_files: 0,
            unresolved: unresolved_dto(unresolved),
        },
    })
}

fn disk_usage_dto(usage: DiskUsage) -> DiskUsageDto {
    // 整个解构：门面加了字段时这里编译不过，免得漏传给界面。
    let DiskUsage {
        instances,
        base_versions_bytes,
        libraries_bytes,
        assets_bytes,
        other_bytes,
        java_bytes,
        world_backups_bytes,
        cache_bytes,
        unused,
    } = usage;
    let (unused, unresolved) = match unused {
        UnusedFiles::Known { files, bytes } => (Some(UnusedFilesDto { files, bytes }), Vec::new()),
        UnusedFiles::Unresolved(unresolved) => (None, unresolved_dto(unresolved)),
    };
    DiskUsageDto {
        instances: instances
            .into_iter()
            .map(|InstanceUsage { id, bytes }| InstanceUsageDto { id, bytes })
            .collect(),
        base_versions_bytes,
        libraries_bytes,
        assets_bytes,
        other_bytes,
        java_bytes,
        world_backups_bytes,
        cache_bytes,
        unused,
        unresolved,
    }
}

fn unresolved_dto(unresolved: Vec<UnresolvedVersion>) -> Vec<UnresolvedVersionDto> {
    unresolved
        .into_iter()
        .map(
            |UnresolvedVersion { id, reason, kind }| UnresolvedVersionDto {
                id,
                reason: match reason {
                    UnresolvedReason::VersionJson => "version_json",
                    UnresolvedReason::MissingParent => "missing_parent",
                    UnresolvedReason::Files => "files",
                },
                kind: match kind {
                    UnresolvedKind::Instance => "instance",
                    UnresolvedKind::BaseVersion => "base_version",
                    UnresolvedKind::BaseVersionInUse => "base_version_in_use",
                    UnresolvedKind::Linked => "linked",
                },
            },
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use petalfall_core::{Petalfall, PetalfallConfig};
    use serde_json::json;

    use super::*;
    use crate::commands::error::code;
    use crate::commands::instances::InstanceActivity;

    struct Env {
        dir: tempfile::TempDir,
        facade: Facade,
    }

    impl Env {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let config = PetalfallConfig {
                game_directory: Some(dir.path().join(".minecraft")),
                ..PetalfallConfig::default()
            };
            let petalfall = Petalfall::open(
                config,
                dir.path().to_path_buf(),
                dir.path().join("config.json"),
            )
            .unwrap();
            Self {
                facade: Facade::new(petalfall),
                dir,
            }
        }

        fn game_dir(&self) -> PathBuf {
            self.dir.path().join(".minecraft")
        }

        fn put(&self, relative: &str, bytes: &[u8]) -> PathBuf {
            let path = relative
                .split('/')
                .fold(self.game_dir(), |p: PathBuf, s| p.join(s));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, bytes).unwrap();
            path
        }
    }

    fn exists(path: &Path) -> bool {
        path.try_exists().unwrap()
    }

    #[tokio::test]
    async fn cache_cleanup_waits_for_games_installs_and_moves() {
        let env = Env::new();
        let locks = InstanceLocks::default();
        let textures = env.facade.snapshot().await.texture_service();
        let retry = env.put(".petalfall/modpacks/retry/file", b"zip");
        for activity in [
            InstanceActivity::Running,
            InstanceActivity::Installing,
            InstanceActivity::Moving,
        ] {
            let _busy = locks
                .in_dir(&env.game_dir())
                .acquire("生存", activity)
                .unwrap();
            let err = clean_launcher_cache_with(&env.facade, &locks, &textures)
                .await
                .unwrap_err();
            assert_eq!(err.code, code::INSTANCE_BUSY);
            assert!(exists(&retry));
        }
        let done = clean_launcher_cache_with(&env.facade, &locks, &textures)
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(done).unwrap(),
            json!({"files": 1, "bytes": 3, "failed_files": 0, "skipped": []})
        );
        assert!(!exists(&retry));
    }

    /// 清理连同登记过的图标文件一起删掉，登记也要忘掉：旧键答「没有登记过」，不再指着已删的文件。
    #[tokio::test]
    async fn cache_cleanup_forgets_registered_icons() {
        let env = Env::new();
        let textures = env.facade.snapshot().await.texture_service();
        let url = "https://cdn.modrinth.com/data/AANobbMI/icon.png";
        let thumbs = env.dir.path().join("cache").join("thumbs");
        std::fs::create_dir_all(&thumbs).unwrap();
        // 文件名是上面这个地址的 SHA-1：缓存里已有这张图，登记不联网
        let icon = thumbs.join("1d1788f7602c5c6bb1a7c064876c66731b2a0246");
        std::fs::write(&icon, b"\x89PNG\r\n\x1a\n").unwrap();
        let key = textures.thumb_register(url).await.unwrap();
        assert!(exists(&icon));

        clean_launcher_cache_with(&env.facade, &InstanceLocks::default(), &textures)
            .await
            .unwrap();

        assert!(!exists(&icon));
        match textures.respond(&format!("/thumb/{key}"), None).await {
            petalfall_core::TexResponse::NotFound(reason) => {
                assert!(reason.contains("没有登记过"), "{reason}")
            }
            other => panic!("期望 404，得到 {other:?}"),
        }
    }

    #[test]
    fn skipped_cache_directories_carry_their_reason() {
        let skipped = |path: &str, reason| SkippedCacheDir {
            path: PathBuf::from(path),
            reason,
        };
        let dto = clean_cache_dto(CleanCacheOutcome {
            files: 0,
            bytes: 0,
            failed_files: 3,
            skipped: vec![
                skipped("modpacks", CacheSkipReason::Linked),
                skipped("meta", CacheSkipReason::Protected),
            ],
        });
        let dto = serde_json::to_value(dto).unwrap();
        assert_eq!(dto["failed_files"], json!(3));
        assert_eq!(
            dto["skipped"],
            json!([
                {"path": "modpacks", "reason": "linked"},
                {"path": "meta", "reason": "protected"},
            ])
        );
    }

    /// 界面拿到的形状：实例、各项字节数与可清理的文件；有版本推不出用到的文件时可清理为 null、列出这些版本。
    #[tokio::test]
    async fn usage_reports_sizes_and_what_can_be_cleaned() {
        let env = Env::new();
        let json =
            r#"{"id":"生存","libraries":[{"name":"a:b:1","url":"https://example.invalid/"}]}"#;
        env.put("versions/生存/生存.json", json.as_bytes());
        env.put("libraries/a/b/1/b-1.jar", &[0; 10]);
        env.put("libraries/old/c/1/c-1.jar", &[0; 7]);

        let usage = disk_usage_with(&env.facade).await.unwrap();

        assert_eq!(
            usage.instances,
            vec![InstanceUsageDto {
                id: "生存".to_owned(),
                bytes: json.len() as u64,
            }]
        );
        assert_eq!(usage.libraries_bytes, 17);
        assert_eq!(usage.unused, Some(UnusedFilesDto { files: 1, bytes: 7 }));
        assert!(usage.unresolved.is_empty());

        env.put("versions/坏的/坏的.json", b"{oops");
        let usage = serde_json::to_value(disk_usage_with(&env.facade).await.unwrap()).unwrap();
        assert_eq!(usage["unused"], json!(null));
        assert_eq!(
            usage["unresolved"],
            json!([{ "id": "坏的", "reason": "version_json", "kind": "instance" }])
        );
    }

    /// 清理占住游戏目录：有游戏在跑时报 `instance_busy`、什么都不删；放开后删掉没人用的，有版本推不出用到的文件时
    /// 交回这些版本、不删。
    #[tokio::test]
    async fn cleaning_holds_the_game_dir_and_deletes_only_unused_files() {
        let env = Env::new();
        let locks = InstanceLocks::default();
        env.put("versions/生存/生存.json", r#"{"id":"生存"}"#.as_bytes());
        let stale = env.put("libraries/old/c/1/c-1.jar", &[0; 7]);

        let game = locks
            .in_dir(&env.game_dir())
            .acquire("生存", InstanceActivity::Running)
            .unwrap();
        let err = clean_unused_files_with(&env.facade, &locks)
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INSTANCE_BUSY);
        assert!(exists(&stale));
        drop(game);

        env.put("versions/坏的/坏的.json", b"{oops");
        let outcome = clean_unused_files_with(&env.facade, &locks).await.unwrap();
        assert_eq!(
            outcome.unresolved,
            vec![UnresolvedVersionDto {
                id: "坏的".to_owned(),
                reason: "version_json",
                kind: "instance",
            }]
        );
        assert!(exists(&stale));

        std::fs::remove_dir_all(env.game_dir().join("versions").join("坏的")).unwrap();
        let outcome = clean_unused_files_with(&env.facade, &locks).await.unwrap();
        assert_eq!(
            outcome,
            CleanupOutcomeDto {
                deleted_files: 1,
                deleted_bytes: 7,
                failed_files: 0,
                unresolved: Vec::new(),
            }
        );
        assert!(!exists(&stale));
        drop(
            locks
                .in_dir(&env.game_dir())
                .acquire("生存", InstanceActivity::Launching)
                .unwrap(),
        );
    }
}
