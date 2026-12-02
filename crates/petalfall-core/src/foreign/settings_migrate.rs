//! 把当前游戏目录里 PCL、HMCL 为各版本单独保存的设置写进同名实例的设置，只写落樱这边仍是默认值的项。

use std::path::{Path, PathBuf};

use petalfall_instance::VersionSettings;
use serde::Serialize;

use crate::data_format::{GameDirCheck, GuardMode};
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;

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
    pub reason: String,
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
    let reason = petalfall_base::error_with_causes(&err);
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
        let mut dirs = Vec::new();
        for id in self.instance_names().await? {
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

    /// 按此刻的盘面重算一个实例并写入（只写仍是默认值的项）；返回有没有改动。没有来源设置为 Ok(false)。
    pub async fn apply_launcher_settings(&self, id: &str) -> Result<bool> {
        let dir = self.existing_instance_dir(id).await?;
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
                reason: "没有对应的设置项".to_owned(),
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
            reason: "不是 UTF-8".to_owned(),
        };
        let broken = into_broken("a", invalid).unwrap();
        assert_eq!(broken.path, setup);
        assert_eq!(
            broken.reason,
            format!("无法解析 {}：不是 UTF-8", setup.display())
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
}
