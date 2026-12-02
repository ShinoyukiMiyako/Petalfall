//! 整合包自动更新的来源信号检查：新引入冷门/新创依赖、新上传者与工程归属变化。

use petalfall_modplatform::Platform;

use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::pack_sync::model::{ConfirmReason, OwnerSnapshot};

/// 新引入依赖的工程创建不满这么多天视为很新。
pub const NEW_PROJECT_DAYS: i64 = 30;
/// 新引入依赖的工程总下载量低于此阈值视为体量较小。
pub const SMALL_DOWNLOADS: u64 = 1_000;

/// 平台上的依赖工程引用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRef {
    pub platform: Platform,
    pub project_id: String,
}

/// 来源信号核对结果：给出额外确认理由，或判定工程归属已变化（降回提示级别）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignalOutcome {
    Signals(Vec<ConfirmReason>),
    OwnershipChanged,
}

impl Petalfall {
    /// 对新版本计算来源信号；任一平台查询未完整成功均返回 `Err`，交由调用方按未能核对处理。
    #[allow(clippy::too_many_arguments)]
    pub async fn source_signals(
        &self,
        _platform: Platform,
        _project_id: &str,
        _new_version_id: &str,
        _new_refs: &[ProjectRef],
        _current_refs: &[ProjectRef],
        _snapshot: Option<&OwnerSnapshot>,
    ) -> Result<SignalOutcome> {
        Err(CoreError::PlatformUnsupported)
    }

    /// 拉取指定平台工程当前的归属快照（Modrinth 团队/组织或 CurseForge 作者 id 列表）。
    pub async fn owner_snapshot(
        &self,
        _platform: Platform,
        _project_id: &str,
    ) -> Result<OwnerSnapshot> {
        Err(CoreError::PlatformUnsupported)
    }
}
