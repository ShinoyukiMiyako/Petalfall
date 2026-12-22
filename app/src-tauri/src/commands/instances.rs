//! 实例：列表、设置、内容、侧栏固定、新建（按实例名安装）、补全、删除、改名、移到其他游戏目录、打开文件夹、
//! 存档备份与恢复，以及新建页要的版本清单、加载器版本与所需 Java。
//!
//! 会改动实例目录的操作（新建、整合包导入、补全、改名、删除、移动，启动与运行中的游戏，装、删、启停、
//! 更新、回滚 Mod 与装资源，以及备份、恢复、导出存档与删除存档备份）经 [`InstanceLocks`] 互斥，冲突时报 `instance_busy`
//! 并在 detail 里带上正在做的事。Mod 与资源的改动彼此之间、与启动和运行中的游戏、与存档备份之间可以并行
//! （运行中改不了的文件由门面的占用探测把关），与其余操作互斥。启动到游戏退出、补全、导入整合包与移动期间，实例继承链上的
//! 基底版本（客户端 jar 与 natives 所在的原版，导入时还有它要写的加载器版本）以 inherited 一并占住，启动、删除、
//! 改名、移动、补全基底报 `instance_busy` 并带上正在用它的实例；基底自己开着游戏时，这几件事反过来被基底挡住。
//! 移动只读基底，基底的游戏已经跑起来时照样能移它上面的实例。

use std::collections::{HashMap, HashSet};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use petalfall_core::folders::{same_path, validate_game_dir};
use petalfall_core::instance_install::{
    LoaderRefusal, RepairRefusal, SpecSource, UnknownLoader, UnrepairableKind,
};
use petalfall_core::{
    is_safe_instance_id, BackupKind, BrokenReason, CoreError, CoverBackground, CoverImageSlot,
    DeletionPreview, Disposer, EnvVar, EventSink, FailureReason, FileFault, GameSessions,
    IncompleteKind, IncompleteMarker, IncompleteOutcome, InstallSpec, InstanceContent,
    InstanceError, InstanceInstallOutcome, InstanceRequest, InstanceSummary, InstanceVersion,
    IsolationOverride, JavaSelection, LaunchHooks, LevelInfo, LevelSummary, LoaderChoice,
    LoaderFit, LoaderKind, ManifestOverview, MarkerError, MarkerSettlement, MoveFollowUp,
    MoveFollowUpReason, MoveOutcome, MovePreview, MoveRecovery, MoveRequest, PackEntry, Petalfall,
    Platform, PlaySummary, Readable, RecoverableWorlds, RecycleBin, RepairOutcome, Resolution,
    TemplateInfo, TemplateOutcome, TemplateSkip, TextureService, VersionSettings, WorldBackup,
    WorldBackupList, WorldEntry, WorldScope,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::commands::launch::RunningGame;
use crate::commands::tasks::ensure_game_dir;
use crate::commands::CommandError;
use crate::events::CoreEventForwarder;
use crate::facade::Facade;
use crate::tasks::{TaskHandle, TaskRegistry};

// 本领域的 instance_busy、instance_has_dependents、open_failed 与通用码一起登记在 error::code。
use crate::commands::error::{code, move_blocker_json};

mod catalog;
mod content;
mod install;
mod lifecycle;
mod locks;
mod worlds;

// 命令宏生成的隐藏入口也要经原路径交给 generate_handler!。
pub use self::catalog::*;
pub use self::content::*;
pub use self::install::*;
pub use self::lifecycle::*;
pub use self::locks::*;
pub use self::worlds::*;

#[allow(unused_imports)]
use self::catalog::*;
#[allow(unused_imports)]
use self::content::*;
#[allow(unused_imports)]
use self::install::*;
#[allow(unused_imports)]
use self::lifecycle::*;
#[allow(unused_imports)]
use self::locks::*;
#[allow(unused_imports)]
use self::worlds::*;

// ---------------------------------------------------------------- 错误映射

/// 实例领域的门面错误：依赖冲突单独成码，其余照通用映射（参数类问题在那里统一报 `invalid_argument`），
/// 并补上实例 id 等定位信息。
pub(crate) fn instance_error(err: CoreError) -> CommandError {
    let message = err.to_string();
    let (code, detail) = match &err {
        CoreError::Instance(InstanceError::HasDependents { id, dependents }) => (
            code::INSTANCE_HAS_DEPENDENTS,
            json!({ "id": id, "dependents": dependents }),
        ),
        CoreError::Instance(InstanceError::Broken { id, reason }) => {
            let extra = json!({ "id": id, "reason": reason });
            let mut mapped = CommandError::from(err);
            merge_detail(&mut mapped, extra);
            return mapped;
        }
        CoreError::Instance(InstanceError::Recycle { path, reason }) => {
            let extra = json!({ "path": path.display().to_string(), "reason": reason });
            let mut mapped = CommandError::from(err);
            merge_detail(&mut mapped, extra);
            return mapped;
        }
        _ => return err.into(),
    };
    tracing::warn!(code, %message, "命令失败");
    CommandError::new(code, message).with_detail(detail)
}

fn merge_detail(err: &mut CommandError, extra: Value) {
    let Value::Object(extra) = extra else {
        unreachable!("detail 一律是对象");
    };
    match &mut err.detail {
        Some(Value::Object(existing)) => existing.extend(extra),
        _ => err.detail = Some(Value::Object(extra)),
    }
}

pub(crate) fn invalid_field(field: &str, reason: &str, message: impl Into<String>) -> CommandError {
    CommandError::invalid_argument(message).with_detail(json!({ "field": field, "reason": reason }))
}

#[cfg(test)]
pub(crate) mod tests;
