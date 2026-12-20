//! 将平台整合包实例转为普通实例：停用受管 Mod 并归档整合包与同步元数据。

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::data_format::GuardMode;
use crate::error::Result;
use crate::facade::Petalfall;
use crate::instance_install::now_millis;
use crate::modpack::{MODPACK_INFO_FILE, read_instance_modpack};
use crate::pack_landing::fold_case;
use crate::pack_sync::error::SyncError;
use crate::pack_sync::policy::{is_mod_path, strip_disabled};
use crate::pack_sync::store::{
    SUBSCRIPTION_FILE, SYNC_JOURNAL_FILE, SYNC_STATE_FILE, SyncState, load_state, meta_dir,
};

/// 实例 `.petalfall/` 下存放已脱离整合包元数据归档的子目录名。
pub const DETACHED_DIR: &str = "detached";

/// 脱离整合包时需要归档移走的元数据文件（存在则移动）。
const METADATA_FILES: [&str; 4] = [
    MODPACK_INFO_FILE,
    SUBSCRIPTION_FILE,
    SYNC_STATE_FILE,
    SYNC_JOURNAL_FILE,
];

/// 转为普通实例后的结果摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DetachOutcome {
    /// 这次停用的受管 Mod 数量。
    pub disabled: usize,
    /// 元数据文件移入的归档目录路径。
    pub moved_to: String,
}

impl Petalfall {
    /// 停用账本中的受管 Mod，并将整合包信息、订阅绑定与账本文件移入 `.petalfall/detached/<Unix 毫秒>/`。
    ///
    /// 先停用后移动；若停用某项或移动某份元数据失败，自动撤销本次已完成的停用与移动，不留半成品。
    pub async fn detach_modpack(&self, instance_id: &str) -> Result<DetachOutcome> {
        self.guard_game_dir(GuardMode::Use).await?;
        let dir = self.existing_instance_dir(instance_id).await?;
        if read_instance_modpack(&dir).await?.is_none() {
            return Err(SyncError::NotPlatformPack {
                id: instance_id.to_owned(),
            }
            .into());
        }

        let state = load_state(&dir).await?;
        let mods_dir = self
            .resolve_working_dir(instance_id)
            .await?
            .working_dir
            .join("mods");

        // 1. 先停用账本里当前处于启用态的受管 Mod（已停用或已不存在的跳过）。
        let to_disable = match state.as_ref() {
            Some(ledger) => collect_enabled_managed_mods(&mods_dir, ledger).await?,
            None => Vec::new(),
        };
        let disabled_names = if to_disable.is_empty() {
            Vec::new()
        } else {
            disable_or_rollback(self, instance_id, &to_disable).await?
        };

        // 2. 再把元数据文件移入 `.petalfall/detached/<Unix 毫秒>/`；失败时移回已移文件并恢复刚停用的 Mod。
        let meta = meta_dir(&dir);
        let archive_dir = unique_archive_dir(&meta, now_millis()).await?;
        if let Err(err) = move_metadata_to(&meta, &archive_dir).await {
            if !disabled_names.is_empty()
                && let Err(rollback_err) = self
                    .set_mods_enabled(instance_id, &disabled_names, true)
                    .await
            {
                tracing::warn!(
                    instance_id,
                    error = %rollback_err,
                    "脱离整合包移动元数据失败后恢复受管 Mod 启用态也失败"
                );
            }
            return Err(err);
        }

        Ok(DetachOutcome {
            disabled: disabled_names.len(),
            moved_to: archive_dir.to_string_lossy().into_owned(),
        })
    }
}

/// 找出账本里记录的受管 Mod（`mods/` 顶层 jar、未标 `kept_away`）中此刻在盘上处于启用态的文件名。
async fn collect_enabled_managed_mods(mods_dir: &Path, state: &SyncState) -> Result<Vec<String>> {
    let mut disk_entries: HashMap<String, String> = HashMap::new();
    match tokio::fs::read_dir(mods_dir).await {
        Ok(mut entries) => {
            while let Some(entry) =
                entries
                    .next_entry()
                    .await
                    .map_err(|source| petalfall_base::Error::Io {
                        path: mods_dir.to_owned(),
                        source,
                    })?
            {
                let file_type =
                    entry
                        .file_type()
                        .await
                        .map_err(|source| petalfall_base::Error::Io {
                            path: entry.path(),
                            source,
                        })?;
                if !file_type.is_file() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                disk_entries.insert(fold_case(&name), name);
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => {
            return Err(petalfall_base::Error::Io {
                path: mods_dir.to_owned(),
                source,
            }
            .into());
        }
    }

    let mut targets = BTreeSet::new();
    for file in &state.files {
        if file.kept_away || !is_mod_path(&file.path) {
            continue;
        }
        let base_name = file
            .path
            .rsplit_once('/')
            .map_or(file.path.as_str(), |(_, name)| name);
        let enabled_name = strip_disabled(base_name);
        if let Some(actual_name) = disk_entries.get(&fold_case(enabled_name)) {
            targets.insert(actual_name.clone());
        }
    }
    Ok(targets.into_iter().collect())
}

/// 批量停用受管 Mod；任一项失败时将本次刚停用的文件恢复为启用态，并返回首个错误。
async fn disable_or_rollback(
    petalfall: &Petalfall,
    instance_id: &str,
    file_names: &[String],
) -> Result<Vec<String>> {
    let outcomes = petalfall
        .set_mods_enabled(instance_id, file_names, false)
        .await?;
    let mut disabled = Vec::with_capacity(outcomes.len());
    let mut first_err = None;
    for outcome in outcomes {
        match outcome.result {
            Ok(switched_path) => {
                if let Some(name) = switched_path.file_name() {
                    disabled.push(name.to_string_lossy().into_owned());
                }
            }
            Err(err) => {
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
        }
    }
    if let Some(err) = first_err {
        if !disabled.is_empty()
            && let Err(rollback_err) = petalfall
                .set_mods_enabled(instance_id, &disabled, true)
                .await
        {
            tracing::warn!(
                instance_id,
                error = %rollback_err,
                "停用受管 Mod 中途失败后恢复已停用项也失败"
            );
        }
        return Err(err);
    }
    Ok(disabled)
}

async fn unique_archive_dir(meta: &Path, now_ms: u64) -> Result<PathBuf> {
    let root = meta.join(DETACHED_DIR);
    let mut candidate = root.join(now_ms.to_string());
    let mut suffix: u32 = 1;
    while tokio::fs::try_exists(&candidate)
        .await
        .map_err(|source| petalfall_base::Error::Io {
            path: candidate.clone(),
            source,
        })?
    {
        candidate = root.join(format!("{now_ms}-{suffix}"));
        suffix += 1;
    }
    Ok(candidate)
}

/// 将存在的元数据文件逐个移入归档目录；任一次移动失败时逆序移回全部已移文件并清理空目录。
async fn move_metadata_to(meta: &Path, archive_dir: &Path) -> Result<()> {
    let mut pairs = Vec::new();
    for file_name in METADATA_FILES {
        let src = meta.join(file_name);
        if tokio::fs::try_exists(&src)
            .await
            .map_err(|source| petalfall_base::Error::Io {
                path: src.clone(),
                source,
            })?
        {
            pairs.push((src, archive_dir.join(file_name)));
        }
    }
    if pairs.is_empty() {
        return Ok(());
    }

    tokio::fs::create_dir_all(archive_dir)
        .await
        .map_err(|source| petalfall_base::Error::Io {
            path: archive_dir.to_owned(),
            source,
        })?;

    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::with_capacity(pairs.len());
    for (src, dst) in pairs {
        if let Err(source) = tokio::fs::rename(&src, &dst).await {
            for (orig_src, moved_dst) in moved.into_iter().rev() {
                if let Err(revert_err) = tokio::fs::rename(&moved_dst, &orig_src).await {
                    tracing::warn!(
                        from = %moved_dst.display(),
                        to = %orig_src.display(),
                        error = %revert_err,
                        "移动整合包元数据失败后移回原位也失败"
                    );
                }
            }
            let _ = tokio::fs::remove_dir(archive_dir).await;
            return Err(petalfall_base::Error::Io { path: dst, source }.into());
        }
        moved.push((src, dst));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use petalfall_instance::IsolationPolicy;
    use petalfall_modpack::{PackFormat, PackLoader, PackLoaderKind};
    use petalfall_modplatform::Platform;

    use super::*;
    use crate::config::PetalfallConfig;
    use crate::error::CoreError;
    use crate::modpack::{InstanceModpack, MODPACK_INFO_SCHEMA, write_instance_modpack};
    use crate::pack_sync::hash::{ChecksumAlgo, checksum_bytes};
    use crate::pack_sync::model::VersionRef;
    use crate::pack_sync::policy::FilePolicy;
    use crate::pack_sync::store::{
        Established, FileOrigin, HashSource, LedgerFile, Lenient, PackRecord, Provenance,
        SYNC_STATE_FORMAT, Subscription, load_subscription, save_state, update_subscription,
    };

    const INSTANCE: &str = "Revoked Pack";

    struct Fixture {
        _tmp: tempfile::TempDir,
        petalfall: Petalfall,
        dir: PathBuf,
    }

    async fn setup_instance() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let config = PetalfallConfig {
            isolation_policy: IsolationPolicy::All,
            ..PetalfallConfig::default()
        };
        let petalfall =
            Petalfall::for_test(config, tmp.path().to_path_buf(), tmp.path().to_path_buf());
        let dir = tmp.path().join("versions").join(INSTANCE);
        tokio::fs::create_dir_all(dir.join("mods")).await.unwrap();
        tokio::fs::create_dir_all(meta_dir(&dir)).await.unwrap();
        tokio::fs::write(
            dir.join(format!("{INSTANCE}.json")),
            br#"{"id":"Revoked Pack","inheritsFrom":"1.20.1"}"#,
        )
        .await
        .unwrap();
        Fixture {
            _tmp: tmp,
            petalfall,
            dir,
        }
    }

    fn ledger_mod(path: &str, kept_away: bool) -> LedgerFile {
        let cs = checksum_bytes(b"mod-bytes", ChecksumAlgo::Sha1);
        LedgerFile {
            path: path.into(),
            origin: Lenient::Known(FileOrigin::Remote),
            policy: Lenient::Known(FilePolicy::Managed),
            pack: cs.clone(),
            pack_size: 9,
            written: cs,
            size: 9,
            mtime_ms: None,
            sha512: None,
            sha1: None,
            provenance: Lenient::Known(Provenance::Platform),
            project_id: Some("ModProj".into()),
            version_id: None,
            from_version: None,
            kept_away,
            extra: Default::default(),
        }
    }

    async fn populate_pack(dir: &Path) {
        write_instance_modpack(
            dir,
            &InstanceModpack {
                schema: MODPACK_INFO_SCHEMA,
                format: PackFormat::Modrinth,
                platform: Some(Platform::Modrinth),
                project_id: Some("Pack123".into()),
                version_id: Some("v1".into()),
                name: "Revoked Pack".into(),
                version: Some("1.0.0".into()),
                minecraft: "1.20.1".into(),
                loader: Some(PackLoader {
                    kind: PackLoaderKind::Fabric,
                    version: "0.16.0".into(),
                }),
                remote_files: 3,
                override_files: 0,
                installed_at: 1_767_225_600,
                recommended_ram_mb: None,
                source_format: None,
            },
        )
        .await
        .unwrap();

        update_subscription(dir, |sub| {
            *sub = Subscription::platform_default();
        })
        .await
        .unwrap();

        let state = SyncState {
            format: SYNC_STATE_FORMAT,
            established: Lenient::Known(Established::Import),
            established_at: 1_767_225_600_000,
            pack: PackRecord {
                platform: Some(Platform::Modrinth),
                project_id: Some("Pack123".into()),
                version: Some(VersionRef {
                    version_id: "v1".into(),
                    version_number: Some("1.0.0".into()),
                    name: None,
                    published_at: None,
                }),
                sha512: None,
                size: None,
                hash_source: Lenient::Known(HashSource::Computed),
                minecraft: "1.20.1".into(),
                loader: None,
                extra: Default::default(),
            },
            files: vec![
                ledger_mod("mods/pack-enabled.jar", false),
                ledger_mod("mods/pack-already-disabled.jar", false),
                ledger_mod("mods/pack-missing.jar", false),
                ledger_mod("mods/pack-kept-away.jar", true),
            ],
            extra: Default::default(),
        };
        save_state(dir, &state).await.unwrap();

        let mods = dir.join("mods");
        tokio::fs::write(mods.join("pack-enabled.jar"), b"mod-a")
            .await
            .unwrap();
        tokio::fs::write(mods.join("pack-already-disabled.jar.disabled"), b"mod-b")
            .await
            .unwrap();
        tokio::fs::write(mods.join("pack-kept-away.jar"), b"mod-k")
            .await
            .unwrap();
        tokio::fs::write(mods.join("player-own.jar"), b"player")
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn detach_disables_enabled_managed_mods_and_archives_metadata() {
        let fx = setup_instance().await;
        populate_pack(&fx.dir).await;

        let outcome = fx.petalfall.detach_modpack(INSTANCE).await.unwrap();
        assert_eq!(outcome.disabled, 1);

        // 实例不再是整合包来源。
        assert_eq!(read_instance_modpack(&fx.dir).await.unwrap(), None);
        assert_eq!(load_subscription(&fx.dir).await.unwrap(), None);
        assert_eq!(load_state(&fx.dir).await.unwrap(), None);

        // 普通实例版本 JSON 完好保留。
        assert!(fx.dir.join(format!("{INSTANCE}.json")).is_file());

        // 受管启用 Mod 已停用，已停用与玩家自装 Mod 原样保留。
        let mods = fx.dir.join("mods");
        assert!(!mods.join("pack-enabled.jar").exists());
        assert!(mods.join("pack-enabled.jar.disabled").is_file());
        assert!(mods.join("pack-already-disabled.jar.disabled").is_file());
        assert!(mods.join("pack-kept-away.jar").is_file());
        assert!(mods.join("player-own.jar").is_file());

        // 三份元数据文件都移进了归档目录。
        let archive = PathBuf::from(&outcome.moved_to);
        assert!(archive.starts_with(meta_dir(&fx.dir).join(DETACHED_DIR)));
        assert!(archive.join(MODPACK_INFO_FILE).is_file());
        assert!(archive.join(SUBSCRIPTION_FILE).is_file());
        assert!(archive.join(SYNC_STATE_FILE).is_file());
    }

    #[tokio::test]
    async fn detach_rejects_plain_instance() {
        let fx = setup_instance().await;
        let err = fx.petalfall.detach_modpack(INSTANCE).await.unwrap_err();
        assert!(matches!(
            err,
            CoreError::PackSync(SyncError::NotPlatformPack { ref id }) if id == INSTANCE
        ));
    }

    #[tokio::test]
    async fn move_metadata_rolls_back_moved_files_on_failure() {
        let fx = setup_instance().await;
        populate_pack(&fx.dir).await;

        let meta = meta_dir(&fx.dir);
        let archive = meta.join(DETACHED_DIR).join("12345");
        // 在第二个文件的目标位置放置非空目录，强制第二次 rename 失败。
        let blocker = archive.join(SUBSCRIPTION_FILE);
        tokio::fs::create_dir_all(&blocker).await.unwrap();
        tokio::fs::write(blocker.join("occupy.txt"), b"busy")
            .await
            .unwrap();

        let err = move_metadata_to(&meta, &archive).await.unwrap_err();
        assert!(matches!(
            err,
            CoreError::Base(petalfall_base::Error::Io { .. })
        ));

        // 第一个已移走的文件 modpack.json 必须被移回原位，元数据完好无损。
        assert!(meta.join(MODPACK_INFO_FILE).is_file());
        assert!(meta.join(SUBSCRIPTION_FILE).is_file());
        assert!(meta.join(SYNC_STATE_FILE).is_file());
        assert!(!archive.join(MODPACK_INFO_FILE).exists());
    }

    #[tokio::test]
    async fn detach_rolls_back_disabled_mods_when_disable_conflicts() {
        let fx = setup_instance().await;
        populate_pack(&fx.dir).await;
        // 给第二个启用 Mod 同时放一份已停用同名副本，触发停用冲突。
        let mods = fx.dir.join("mods");
        tokio::fs::write(mods.join("pack-already-disabled.jar"), b"dup")
            .await
            .unwrap();

        let err = fx.petalfall.detach_modpack(INSTANCE).await.unwrap_err();
        assert!(matches!(
            err,
            CoreError::ModPlatform(petalfall_modplatform::Error::ModStateConflict { .. })
        ));

        // 原本先停用的 pack-enabled.jar 已恢复启用，元数据原样未动。
        assert!(mods.join("pack-enabled.jar").is_file());
        assert!(!mods.join("pack-enabled.jar.disabled").exists());
        assert!(read_instance_modpack(&fx.dir).await.unwrap().is_some());
    }
}
