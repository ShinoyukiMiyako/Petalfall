//! 将平台整合包实例转为普通实例：停用受管 Mod 并归档整合包与同步元数据。

use serde::Serialize;

use crate::error::{CoreError, Result};
use crate::facade::Petalfall;

/// 实例 `.petalfall/` 下存放已脱离整合包元数据归档的子目录名。
pub const DETACHED_DIR: &str = "detached";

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
    pub async fn detach_modpack(&self, _instance_id: &str) -> Result<DetachOutcome> {
        Err(CoreError::PlatformUnsupported)
    }
}
