//! 把当前游戏目录里 PCL、HMCL 为各版本单独保存的设置写进同名实例的设置，只写落樱这边仍是默认值的项。

use std::path::{Path, PathBuf};

use petalfall_instance::{VersionSettings, discover_versions};
use serde::Serialize;

use crate::data_format::{GameDirCheck, GuardMode};
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::failure::FailureReason;
use crate::instances::{hidden_base_version_ids, hide_base_versions};

use super::{MappedSettings, SettingField, apply_mapped, map_settings, read_launcher_settings};

/// 版本设置来自哪家。serde 名即 IPC 里的取值。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingsSource {
    Pcl,
    Hmcl,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LauncherSettingsEntry {
    pub id: String,
    pub source: SettingsSource,
    /// 将写入的项（已去掉落樱这边已自定义的项）；`is_empty()` 为无需写入。ignored 是来源里读到但不迁移的。
    pub changes: MappedSettings,
    /// 落樱这边已自定义、保持不变的项。
    pub kept: Vec<SettingField>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LauncherSettingsBroken {
    pub id: String,
    pub path: PathBuf,
    pub reason: FailureReason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LauncherSettingsPreview {
    pub game_dir: PathBuf,
    /// 有 PCL 或 HMCL 设置文件的实例，按 id 不分大小写排序。
    pub entries: Vec<LauncherSettingsEntry>,
    pub broken: Vec<LauncherSettingsBroken>,
}

/// 一个实例按此刻的设置算出的迁移结果。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Migration {
    /// 写入后的整份设置。
    settings: VersionSettings,
    /// 将写入的项。
    changes: MappedSettings,
    /// 落樱这边已自定义、保持不变的项。
    kept: Vec<SettingField>,
}

/// 由实例此刻的设置与来源设置的映射结果算出要写什么：只取落樱这边仍是默认值的项。预览与写入共用，
/// 两边对「改哪几项」的判断不会走样。
fn plan_migration(current: &VersionSettings, mapped: &MappedSettings) -> Migration {
    let mut settings = current.clone();
    let kept = apply_mapped(&mut settings, mapped, true);
    Migration {
        settings,
        changes: mapped.without(&kept),
        kept,
    }
}

/// 读一个版本目录里 PCL 或 HMCL 的设置并映射成落樱的取值；没有设置文件为 `Ok(None)`。阻塞（读文件、查 Java）。
fn read_mapped(version_dir: &Path) -> Result<Option<(SettingsSource, MappedSettings)>> {
    Ok(read_launcher_settings(version_dir)?
        .map(|(source, foreign)| (source, map_settings(&foreign))))
}

/// 读不出的文件：来源的设置文件读不懂、读文件出错，或落樱自己的实例设置读不出。交回出问题的文件，预览把它列进
/// broken，不让一个实例拖垮整份预览；其余错误（实例目录不见了、阻塞任务异常结束等）不属于这一类。
fn unreadable_file(err: &CoreError) -> Option<&Path> {
    match err {
        CoreError::ForeignInstanceInvalid { path, .. }
        | CoreError::Base(petalfall_base::Error::Io { path, .. })
        | CoreError::Instance(
            petalfall_instance::Error::Io { path, .. }
            | petalfall_instance::Error::Json { path, .. },
        ) => Some(path),
        _ => None,
    }
}

/// 读不出的错误收成一条 broken，其余错误原样交回。
fn into_broken(id: &str, err: CoreError) -> Result<LauncherSettingsBroken> {
    let Some(path) = unreadable_file(&err) else {
        return Err(err);
    };
    let path = path.to_owned();
    let reason = FailureReason::from(&err);
    tracing::warn!(id, path = %path.display(), error = %reason, "读取 PCL、HMCL 版本设置失败");
    Ok(LauncherSettingsBroken {
        id: id.to_owned(),
        path,
        reason,
    })
}

impl Petalfall {
    /// 当前游戏目录里各实例的 PCL、HMCL 版本设置。先以「使用」方式核对游戏目录。只读。
    pub async fn preview_launcher_settings(&self) -> Result<LauncherSettingsPreview> {
        let game_dir = self.game_dir().to_path_buf();
        // 关卡已判定目录不存在：不再去列关卡之后才冒出来、没核对过记号的目录。
        if self.guard_game_dir(GuardMode::Use).await? == GameDirCheck::Absent {
            return Ok(LauncherSettingsPreview {
                game_dir,
                entries: Vec::new(),
                broken: Vec::new(),
            });
        }
        // 与实例库同一口径：排除隐藏的依赖版本目录，避免把版本设置写进去留下元数据痕迹、让依赖版本出现在实例库。
        let mut scan = discover_versions(&game_dir).await?;
        hide_base_versions(&game_dir, &mut scan).await;
        let mut dirs = Vec::with_capacity(scan.versions.len() + scan.broken.len());
        for id in scan
            .versions
            .into_iter()
            .map(|version| version.id)
            .chain(scan.broken.into_iter().map(|broken| broken.id))
        {
            let dir = self.instance_dir(&id)?;
            dirs.push((id, dir));
        }
        // 各实例的来源设置在一个阻塞任务里读完，免得每个实例各起一个。
        let read = tokio::task::spawn_blocking(move || {
            dirs.into_iter()
                .map(|(id, dir)| {
                    let mapped = read_mapped(&dir);
                    (id, mapped)
                })
                .collect::<Vec<_>>()
        })
        .await?;

        let mut entries = Vec::new();
        let mut broken = Vec::new();
        for (id, mapped) in read {
            let (source, mapped) = match mapped {
                Ok(Some(found)) => found,
                Ok(None) => continue,
                Err(err) => {
                    broken.push(into_broken(&id, err)?);
                    continue;
                }
            };
            let current = match self.instance_settings(&id).await {
                Ok(current) => current,
                Err(err) => {
                    broken.push(into_broken(&id, err)?);
                    continue;
                }
            };
            let Migration { changes, kept, .. } = plan_migration(&current, &mapped);
            entries.push(LauncherSettingsEntry {
                id,
                source,
                changes,
                kept,
            });
        }
        entries.sort_by_cached_key(|entry| entry.id.to_lowercase());
        broken.sort_by_cached_key(|entry| entry.id.to_lowercase());
        Ok(LauncherSettingsPreview {
            game_dir,
            entries,
            broken,
        })
    }

    /// 按此刻的盘面重算一个实例并写入（只写仍是默认值的项）；返回有没有改动。没有来源设置，或目录属于实例库隐藏的
    /// 依赖版本时为 Ok(false)。
    pub async fn apply_launcher_settings(&self, id: &str) -> Result<bool> {
        self.guard_game_dir(GuardMode::Use).await?;
        let dir = self.existing_instance_dir(id).await?;
        // 写入同样排除隐藏的依赖版本：避免往依赖版本目录建出元数据目录，使其变成玩家的实例或挡住父版本的改动。
        let scan = discover_versions(self.game_dir()).await?;
        let hidden = hidden_base_version_ids(self.game_dir(), &scan).await;
        let key = id.to_lowercase();
        if hidden.iter().any(|name| name.to_lowercase() == key) {
            return Ok(false);
        }
        let Some((_, mapped)) = tokio::task::spawn_blocking(move || read_mapped(&dir)).await??
        else {
            return Ok(false);
        };
        let current = self.instance_settings(id).await?;
        let migration = plan_migration(&current, &mapped);
        if migration.changes.is_empty() {
            return Ok(false);
        }
        // 整份写回：核对游戏目录、校验各字段都在 set_instance_settings 里做。
        self.set_instance_settings(id, &migration.settings).await?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use petalfall_instance::{IsolationOverride, JavaSelection, Resolution};

    use super::super::ForeignLaunchSettings;
    use super::*;

    /// 不含 Java 路径的来源设置：映射不查文件，结果只由取值决定。
    fn mapped(foreign: ForeignLaunchSettings) -> MappedSettings {
        assert!(foreign.java.is_none(), "测试里的映射不应查文件");
        map_settings(&foreign)
    }

    fn sample_source() -> ForeignLaunchSettings {
        ForeignLaunchSettings {
            isolation: Some(true),
            max_memory_mb: Some(4000),
            jvm_args: Some("  -XX:+UseG1GC  ".to_owned()),
            resolution: Some((1920, 1080)),
            fullscreen: Some(true),
            description: Some("生存服".to_owned()),
            ..Default::default()
        }
    }

    #[test]
    fn all_defaults_take_every_mapped_value() {
        let migration = plan_migration(&VersionSettings::default(), &mapped(sample_source()));

        assert!(migration.kept.is_empty());
        assert_eq!(migration.changes.memory_mb, Some(4096));
        assert_eq!(migration.changes.jvm_args.as_deref(), Some("-XX:+UseG1GC"));
        assert_eq!(
            migration.settings,
            VersionSettings {
                isolation: IsolationOverride::Enabled,
                memory_mb: Some(4096),
                jvm_args: "-XX:+UseG1GC".to_owned(),
                resolution: Resolution {
                    width: 1920,
                    height: 1080
                },
                fullscreen: true,
                window_follows_global: Some(false),
                description: Some("生存服".to_owned()),
                ..VersionSettings::default()
            }
        );
        migration.settings.validate().unwrap();
    }

    #[test]
    fn customized_memory_is_kept_and_left_out_of_changes() {
        let current = VersionSettings {
            memory_mb: Some(6144),
            ..VersionSettings::default()
        };
        let migration = plan_migration(&current, &mapped(sample_source()));

        assert_eq!(migration.kept, vec![SettingField::MemoryMb]);
        assert_eq!(migration.changes.memory_mb, None);
        assert_eq!(migration.settings.memory_mb, Some(6144));
        // 别的项照常写入。
        assert_eq!(
            migration.changes.isolation,
            Some(IsolationOverride::Enabled)
        );
        assert_eq!(migration.settings.isolation, IsolationOverride::Enabled);
    }

    #[test]
    fn isolation_maps_both_ways_and_respects_a_customized_value() {
        let off = mapped(ForeignLaunchSettings {
            isolation: Some(false),
            ..Default::default()
        });
        let migration = plan_migration(&VersionSettings::default(), &off);
        assert_eq!(
            migration.changes.isolation,
            Some(IsolationOverride::Disabled)
        );
        assert_eq!(migration.settings.isolation, IsolationOverride::Disabled);

        let on = mapped(ForeignLaunchSettings {
            isolation: Some(true),
            ..Default::default()
        });
        let migration = plan_migration(&VersionSettings::default(), &on);
        assert_eq!(migration.settings.isolation, IsolationOverride::Enabled);

        let customized = VersionSettings {
            isolation: IsolationOverride::Enabled,
            ..VersionSettings::default()
        };
        let migration = plan_migration(&customized, &off);
        assert_eq!(migration.kept, vec![SettingField::Isolation]);
        assert!(migration.changes.is_empty());
        assert_eq!(migration.settings, customized);
    }

    #[test]
    fn source_without_overrides_needs_no_write_but_keeps_ignored() {
        let foreign = ForeignLaunchSettings {
            ignored: vec![super::super::IgnoredSetting {
                key: "VersionAdvanceGame".to_owned(),
                reason: super::super::IgnoredReason::NoCounterpart,
            }],
            ..Default::default()
        };
        let current = VersionSettings {
            memory_mb: Some(2048),
            java: JavaSelection::Auto,
            ..VersionSettings::default()
        };
        let migration = plan_migration(&current, &mapped(foreign.clone()));

        assert!(migration.changes.is_empty());
        assert!(migration.kept.is_empty());
        assert_eq!(migration.changes.ignored, foreign.ignored);
        assert_eq!(migration.settings, current);
    }

    #[test]
    fn a_second_run_changes_nothing() {
        let source = mapped(sample_source());
        let first = plan_migration(&VersionSettings::default(), &source);
        let second = plan_migration(&first.settings, &source);

        assert!(second.changes.is_empty());
        assert_eq!(second.settings, first.settings);
        assert_eq!(second.kept.len(), 6);
    }

    #[test]
    fn only_unreadable_files_become_broken_entries() {
        let setup = PathBuf::from(r"C:\mc\versions\a\PCL\Setup.ini");
        let invalid = CoreError::ForeignInstanceInvalid {
            path: setup.clone(),
            reason: super::super::ForeignInvalidReason::NotUtf8,
        };
        let broken = into_broken("a", invalid).unwrap();
        assert_eq!(broken.path, setup);
        assert_eq!(
            broken.reason.to_string(),
            format!("无法解析 {}：文件不是 UTF-8 编码的文本", setup.display())
        );

        let cfg = PathBuf::from(r"C:\mc\versions\a\hmclversion.cfg");
        let io = CoreError::Base(petalfall_base::Error::Io {
            path: cfg.clone(),
            source: std::io::Error::from(std::io::ErrorKind::PermissionDenied),
        });
        assert_eq!(into_broken("a", io).unwrap().path, cfg);

        let settings = PathBuf::from(r"C:\mc\versions\a\.petalfall\settings.json");
        let corrupt = CoreError::Instance(petalfall_instance::Error::Json {
            context: "版本设置",
            path: settings.clone(),
            source: serde_json::from_str::<VersionSettings>("{").unwrap_err(),
        });
        assert_eq!(into_broken("a", corrupt).unwrap().path, settings);

        let gone = CoreError::Instance(petalfall_instance::Error::InvalidId { id: "a".to_owned() });
        assert!(into_broken("a", gone).is_err());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn hidden_base_versions_are_excluded_from_preview_and_apply() {
        use std::fs;

        use petalfall_instance::PETALFALL_META_DIR;

        use crate::instances::tests::{
            RecordingDisposer, petalfall_at, vanilla_json, write_base_record, write_version,
        };

        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let game_dir = petalfall.game_dir().to_path_buf();

        let write_ini = |id: &str, body: &str| {
            let path = game_dir
                .join("versions")
                .join(id)
                .join("PCL")
                .join("Setup.ini");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, body).unwrap();
        };

        // 记录里的依赖版本（无实例痕迹）：应隐藏，既不出现在预览，直接写入也不落盘。
        write_version(&game_dir, "1.20.1", &vanilla_json("1.20.1"));
        write_ini("1.20.1", "VersionArgumentIndieV2:False\r\n");

        // 另一个无继承者的隐藏依赖版本：用来验证走完预览与写入后仍能被依赖版本清理删除。
        write_version(&game_dir, "1.18.2", &vanilla_json("1.18.2"));
        write_ini("1.18.2", "VersionArgumentIndieV2:False\r\n");

        // 记录里已有玩家存档痕迹的版本：实例库可见，应照常参与迁移。
        write_version(&game_dir, "1.19.4", &vanilla_json("1.19.4"));
        fs::create_dir_all(
            game_dir
                .join("versions")
                .join("1.19.4")
                .join("saves")
                .join("world"),
        )
        .unwrap();
        write_ini("1.19.4", "VersionArgumentIndieV2:False\r\n");

        write_base_record(&game_dir, &["1.20.1", "1.18.2", "1.19.4"]);

        // 不在记录里、由玩家实例继承的加载器自然版本（无实例痕迹）：同样由实例库隐藏，不能写入。
        let loader_id = "fabric-loader-0.16.10-1.20.1";
        write_version(
            &game_dir,
            loader_id,
            &format!(
                r#"{{"id":"{loader_id}","inheritsFrom":"1.20.1","type":"release",
                    "mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient",
                    "libraries":[{{"name":"net.fabricmc:fabric-loader:0.16.10"}}]}}"#
            ),
        );
        write_ini(loader_id, "VersionRamType:1\r\nVersionRamCustom:15\r\n");

        // 玩家可见实例：应照常预览与写入。
        write_version(
            &game_dir,
            "我的实例",
            &format!(r#"{{"id":"我的实例","inheritsFrom":"{loader_id}","type":"release"}}"#),
        );
        write_ini("我的实例", "VersionRamType:1\r\nVersionRamCustom:15\r\n");

        let preview = petalfall.preview_launcher_settings().await.unwrap();
        let preview_ids: Vec<&str> = preview.entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(preview_ids, ["1.19.4", "我的实例"]);
        assert!(preview.broken.is_empty(), "{:?}", preview.broken);

        // 即使跳过预览直接按 id 调用写入，隐藏的依赖版本也不写盘、不建元数据目录。
        for hidden_id in ["1.20.1", "1.18.2", loader_id] {
            assert!(!petalfall.apply_launcher_settings(hidden_id).await.unwrap());
            assert!(
                !game_dir
                    .join("versions")
                    .join(hidden_id)
                    .join(PETALFALL_META_DIR)
                    .exists(),
                "{hidden_id} 不应生成元数据目录"
            );
        }

        // 可见实例照常写入。
        assert!(petalfall.apply_launcher_settings("我的实例").await.unwrap());
        assert_eq!(
            petalfall
                .instance_settings("我的实例")
                .await
                .unwrap()
                .memory_mb,
            Some(3072)
        );

        // 实例库不出现被隐藏的依赖版本，依赖版本清理仍可将无继承者的隐藏版本移走。
        let visible_ids: Vec<String> = petalfall
            .list_instances()
            .await
            .unwrap()
            .into_iter()
            .map(|inst| inst.id)
            .collect();
        assert_eq!(visible_ids, ["1.19.4", "我的实例"]);
        let disposer = RecordingDisposer::default();
        assert!(
            petalfall
                .delete_hidden_version_files("1.18.2", disposer)
                .await
                .unwrap()
        );
    }
}
