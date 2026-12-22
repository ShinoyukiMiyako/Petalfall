//! 把一个实例的游戏设置（键位、视频与界面等设置、声音、服务器列表）应用到其他实例，以及恢复应用之前的设置。
//!
//! 应用与恢复都以「改动」占住来源和每个目标：它们按实例名解析工作目录再读写文件，同时被改名或删除的话会写到旧
//! 路径上。目标（或与它共用工作目录的不隔离实例）开着游戏时报 `instance_busy`（[`ensure_game_closed`]）：开着的
//! 游戏退出时会按内存里的状态重写 options.txt 与服务器列表，写进去的留不住。来源开着游戏可以，读的是此刻盘上的文件。

use std::collections::HashSet;

use petalfall_core::{
    is_safe_instance_id, CoreError, GraphicsBackend, InstanceError, KeysFit, SettingsApplied,
    SettingsBackupInfo, SettingsPart, SettingsSharePlan, SettingsTarget,
};
use serde::Serialize;
use tauri::State;

use crate::commands::instances::{
    ensure_game_closed, instance_error, InstanceActivity, InstanceGuard, InstanceLocks,
};
use crate::commands::CommandError;
use crate::facade::Facade;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SettingsSharePlanDto {
    /// 来源里有内容可带的部分：keys / video / sound / servers。
    pub parts: Vec<&'static str>,
    /// 来源的服务器列表解析不了：servers 不在 parts 里，别的部分照常。
    pub servers_unreadable: bool,
    pub targets: Vec<SettingsTargetDto>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SettingsTargetDto {
    pub id: String,
    /// 键位能不能带过去：same 能；different 写法与来源不同（1.13 前后），unknown 认不出写法，都不带键位。
    pub keys: &'static str,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SettingsAppliedDto {
    /// 写了文件、留了备份的目标。
    pub changed: Vec<String>,
    /// 撤销这次应用时逐个恢复的目标：共用一份设置的几个不隔离目标只列一个。
    pub backed_up: Vec<String>,
    /// 所选的内容已与来源一致、什么都没写的目标。
    pub unchanged: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SettingsBackupDto {
    /// 应用的时刻（Unix 毫秒）。
    pub applied_at: u64,
    /// 设置来自哪个实例（应用当时的名字）。
    pub source: String,
}

fn part_name(part: SettingsPart) -> &'static str {
    match part {
        SettingsPart::Keys => "keys",
        SettingsPart::Video => "video",
        SettingsPart::Sound => "sound",
        SettingsPart::Servers => "servers",
    }
}

fn parse_part(name: &str) -> Result<SettingsPart, CommandError> {
    SettingsPart::ALL
        .into_iter()
        .find(|part| part_name(*part) == name)
        .ok_or_else(|| CommandError::invalid_argument(format!("未知的游戏设置部分：{name}")))
}

impl From<SettingsTarget> for SettingsTargetDto {
    fn from(target: SettingsTarget) -> Self {
        Self {
            id: target.id,
            keys: match target.keys {
                KeysFit::Same => "same",
                KeysFit::Different => "different",
                KeysFit::Unknown => "unknown",
            },
        }
    }
}

impl From<SettingsSharePlan> for SettingsSharePlanDto {
    fn from(plan: SettingsSharePlan) -> Self {
        Self {
            parts: plan.parts.into_iter().map(part_name).collect(),
            servers_unreadable: plan.servers_unreadable,
            targets: plan.targets.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<SettingsApplied> for SettingsAppliedDto {
    fn from(applied: SettingsApplied) -> Self {
        Self {
            changed: applied.changed,
            backed_up: applied.backed_up,
            unchanged: applied.unchanged,
        }
    }
}

impl From<SettingsBackupInfo> for SettingsBackupDto {
    fn from(info: SettingsBackupInfo) -> Self {
        Self {
            applied_at: info.applied_at,
            source: info.source,
        }
    }
}

fn ensure_safe_id(id: &str) -> Result<(), CommandError> {
    // 先于占锁校验：不安全的 id 不该在互斥表里留下一行，报错形状与门面的 InvalidId 相同。
    if is_safe_instance_id(id) {
        Ok(())
    } else {
        Err(CoreError::from(InstanceError::InvalidId { id: id.to_owned() }).into())
    }
}

/// 来源实例有哪几部分可以应用、能应用到哪些实例（与来源共用游戏设置的不隔离实例不在其中），以及各个目标能不能
/// 带键位。只读，不占实例；来源的服务器列表解析不了时 `servers_unreadable` 为 true，别的部分照常给出。
#[tauri::command]
pub async fn game_settings_plan(
    id: String,
    facade: State<'_, Facade>,
) -> Result<SettingsSharePlanDto, CommandError> {
    game_settings_plan_with(&facade, &id).await
}

pub(crate) async fn game_settings_plan_with(
    facade: &Facade,
    id: &str,
) -> Result<SettingsSharePlanDto, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall
        .game_settings_plan(id)
        .await
        .map_err(instance_error)?
        .into())
}

/// 把来源的这几部分（keys / video / sound / servers）一次写进这些实例，写之前给每个目标留一份可恢复的备份。
///
/// 目标为空、部分为空、目标里有来源自己或重复的实例时报 `invalid_argument`；目标与来源共用游戏设置同样是参数错误。
#[tauri::command]
pub async fn apply_game_settings(
    source: String,
    targets: Vec<String>,
    parts: Vec<String>,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<SettingsAppliedDto, CommandError> {
    apply_game_settings_with(&facade, &locks, &source, &targets, &parts).await
}

pub(crate) async fn apply_game_settings_with(
    facade: &Facade,
    locks: &InstanceLocks,
    source: &str,
    targets: &[String],
    parts: &[String],
) -> Result<SettingsAppliedDto, CommandError> {
    let parts = parts
        .iter()
        .map(|name| parse_part(name))
        .collect::<Result<Vec<_>, _>>()?;
    if parts.is_empty() || targets.is_empty() {
        return Err(CommandError::invalid_argument(
            "应用游戏设置至少要选一部分内容和一个目标实例",
        ));
    }
    ensure_safe_id(source)?;
    let mut seen = HashSet::from([source.to_lowercase()]);
    for id in targets {
        ensure_safe_id(id)?;
        // 不分大小写：Windows 上只差大小写的两个名字是同一个实例目录。
        if !seen.insert(id.to_lowercase()) {
            return Err(CommandError::invalid_argument(format!(
                "目标实例 {id} 重复或就是来源实例"
            )));
        }
    }
    let petalfall = facade.snapshot().await;
    let scoped = locks.in_dir(petalfall.game_dir());
    let mut guards: Vec<InstanceGuard> = vec![scoped.acquire(source, InstanceActivity::Modifying)?];
    for id in targets {
        guards.push(scoped.acquire(id, InstanceActivity::Modifying)?);
        ensure_game_closed(&petalfall, locks, id).await?;
    }
    let applied = petalfall
        .apply_game_settings(source, targets, &parts)
        .await
        .map_err(instance_error)?;
    drop(guards);
    Ok(applied.into())
}

/// 实例最近一次被应用游戏设置时留下的备份；没有为 null。
#[tauri::command]
pub async fn game_settings_backup(
    id: String,
    facade: State<'_, Facade>,
) -> Result<Option<SettingsBackupDto>, CommandError> {
    game_settings_backup_with(&facade, &id).await
}

pub(crate) async fn game_settings_backup_with(
    facade: &Facade,
    id: &str,
) -> Result<Option<SettingsBackupDto>, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall
        .game_settings_backup(id)
        .await
        .map_err(instance_error)?
        .map(Into::into))
}

/// 把实例的 options.txt 与服务器列表恢复成最近一次应用之前的样子，应用之后在游戏里改的设置一并丢弃。没有备份时报
/// `game_settings_backup_missing`。
#[tauri::command]
pub async fn restore_game_settings(
    id: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<(), CommandError> {
    restore_game_settings_with(&facade, &locks, &id).await
}

pub(crate) async fn restore_game_settings_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
) -> Result<(), CommandError> {
    ensure_safe_id(id)?;
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    ensure_game_closed(&petalfall, locks, id).await?;
    petalfall
        .restore_game_settings(id)
        .await
        .map_err(instance_error)
}

fn backend_name(backend: GraphicsBackend) -> &'static str {
    match backend {
        GraphicsBackend::Default => "default",
        GraphicsBackend::OpenGl => "opengl",
        GraphicsBackend::Vulkan => "vulkan",
    }
}

fn parse_backend(name: &str) -> Result<GraphicsBackend, CommandError> {
    [
        GraphicsBackend::Default,
        GraphicsBackend::OpenGl,
        GraphicsBackend::Vulkan,
    ]
    .into_iter()
    .find(|backend| backend_name(*backend) == name)
    .ok_or_else(|| CommandError::invalid_argument(format!("未知的图形 API：{name}")))
}

/// 更改实例 options.txt 里的图形 API（default / opengl / vulkan），返回原来的取值；没有这份文件时新建。
#[tauri::command]
pub async fn set_graphics_backend(
    id: String,
    backend: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<&'static str, CommandError> {
    set_graphics_backend_with(&facade, &locks, &id, &backend).await
}

pub(crate) async fn set_graphics_backend_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    backend: &str,
) -> Result<&'static str, CommandError> {
    let backend = parse_backend(backend)?;
    ensure_safe_id(id)?;
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    ensure_game_closed(&petalfall, locks, id).await?;
    petalfall
        .set_graphics_backend(id, backend)
        .await
        .map(backend_name)
        .map_err(instance_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::error::code;
    use petalfall_core::{IsolationPolicy, Petalfall, PetalfallConfig};
    use serde_json::json;
    use std::path::Path;

    async fn facade(root: &Path) -> (Facade, std::path::PathBuf) {
        let mc = root.join(".minecraft");
        for id in ["源", "目标"] {
            let dir = mc.join("versions").join(id);
            tokio::fs::create_dir_all(&dir).await.unwrap();
            tokio::fs::write(
                dir.join(format!("{id}.json")),
                format!(
                    r#"{{"id":"{id}","clientVersion":"1.21.1","type":"release","mainClass":"m"}}"#
                ),
            )
            .await
            .unwrap();
        }
        tokio::fs::write(
            mc.join("versions").join("源").join("options.txt"),
            "fov:0.5\n",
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
        petalfall.set_isolation_policy(IsolationPolicy::All);
        (Facade::new(petalfall), mc)
    }

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    /// 目标开着游戏时报 instance_busy、什么都不写；关了之后写进去、留下备份，恢复后备份没了，再恢复报没有备份。
    #[tokio::test]
    async fn a_running_target_is_refused_and_restore_needs_a_backup() {
        let tmp = tempfile::tempdir().unwrap();
        let (facade, mc) = facade(tmp.path()).await;
        let locks = InstanceLocks::default();
        let target = mc.join("versions").join("目标").join("options.txt");
        let plan = game_settings_plan_with(&facade, "源").await.unwrap();
        assert_eq!(
            serde_json::to_value(&plan).unwrap(),
            json!({
                "parts": ["video"],
                "servers_unreadable": false,
                "targets": [{ "id": "目标", "keys": "same" }]
            })
        );

        let running = locks.acquire("目标", InstanceActivity::Running).unwrap();
        let busy = apply_game_settings_with(
            &facade,
            &locks,
            "源",
            &strings(&["目标"]),
            &strings(&["video"]),
        )
        .await
        .unwrap_err();
        assert_eq!(busy.code, code::INSTANCE_BUSY);
        assert!(!target.exists());
        drop(running);

        let applied = apply_game_settings_with(
            &facade,
            &locks,
            "源",
            &strings(&["目标"]),
            &strings(&["video"]),
        )
        .await
        .unwrap();
        assert_eq!(applied.changed, strings(&["目标"]));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "fov:0.5\n");
        assert_eq!(
            game_settings_backup_with(&facade, "目标")
                .await
                .unwrap()
                .map(|backup| backup.source),
            Some("源".to_owned())
        );

        restore_game_settings_with(&facade, &locks, "目标")
            .await
            .unwrap();
        assert!(!target.exists());
        assert_eq!(
            game_settings_backup_with(&facade, "目标").await.unwrap(),
            None
        );
        let missing = restore_game_settings_with(&facade, &locks, "目标")
            .await
            .unwrap_err();
        assert_eq!(missing.code, code::GAME_SETTINGS_BACKUP_MISSING);
        assert_eq!(missing.detail, Some(json!({ "id": "目标" })));
    }

    /// 开着游戏时不写：游戏退出时会按内存里的旧值写回来。关了之后写进去，返回原来的取值；不认识的取值不写。
    #[tokio::test]
    async fn the_graphics_backend_is_written_only_while_the_game_is_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let (facade, mc) = facade(tmp.path()).await;
        let locks = InstanceLocks::default();
        let options = mc.join("versions").join("源").join("options.txt");

        let running = locks.acquire("源", InstanceActivity::Running).unwrap();
        let busy = set_graphics_backend_with(&facade, &locks, "源", "opengl")
            .await
            .unwrap_err();
        assert_eq!(busy.code, code::INSTANCE_BUSY);
        drop(running);
        let unknown = set_graphics_backend_with(&facade, &locks, "源", "metal")
            .await
            .unwrap_err();
        assert_eq!(unknown.code, code::INVALID_ARGUMENT);
        assert_eq!(std::fs::read_to_string(&options).unwrap(), "fov:0.5\n");

        for (backend, before) in [("opengl", "default"), ("vulkan", "opengl")] {
            assert_eq!(
                set_graphics_backend_with(&facade, &locks, "源", backend)
                    .await
                    .unwrap(),
                before
            );
        }
        assert_eq!(
            std::fs::read_to_string(&options).unwrap(),
            "fov:0.5\npreferredGraphicsBackend:\"vulkan\"\n"
        );
    }

    #[tokio::test]
    async fn bad_arguments_are_refused_before_anything_is_locked() {
        let tmp = tempfile::tempdir().unwrap();
        let (facade, _) = facade(tmp.path()).await;
        let locks = InstanceLocks::default();
        for (targets, parts) in [
            (strings(&["目标"]), strings(&["colors"])),
            (strings(&["目标"]), strings(&[])),
            (strings(&[]), strings(&["video"])),
            (strings(&["源"]), strings(&["video"])),
            (strings(&["目标", "目标"]), strings(&["video"])),
        ] {
            let err = apply_game_settings_with(&facade, &locks, "源", &targets, &parts)
                .await
                .unwrap_err();
            assert_eq!(err.code, code::INVALID_ARGUMENT, "{targets:?} {parts:?}");
        }
    }
}
