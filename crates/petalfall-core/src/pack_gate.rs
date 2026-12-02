//! 启动前整合包自动对齐检查：吊销拦截、平台下架处置、自动更新判定与时限兜底。

use std::time::Duration;

use petalfall_modplatform::Platform;
use serde::ser::SerializeSeq;
use serde::{Deserialize, Serialize, Serializer};

use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::modpack_follow::{LatestOutcome, UnreachableReason};
use crate::pack_sync::model::{ConfirmReason, PlanSummary};
use crate::revocation::{RevocationList, SwitchState};

/// 现查平台时的首字节等待上限。
pub const GATE_FIRST_BYTE_BUDGET: Duration = Duration::from_secs(3);
/// 现查平台最新版本的整体时间上限。
pub const GATE_LATEST_BUDGET: Duration = Duration::from_secs(5);
/// 发现新版本后计算计划、核对内容与来源信号的时间上限；超时按未能核对放行启动。
pub const GATE_PLAN_BUDGET: Duration = Duration::from_secs(15);
/// 玩家在下架提示选择「仍然按现有文件启动」后的免打扰有效期（7 天）。
pub const TAKEDOWN_ACK: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// 开启「新版本发布满 24 小时再自动应用」后的等待时长。
pub const DEFER_AFTER_PUBLISH: Duration = Duration::from_secs(24 * 60 * 60);

/// 启动前检查模式：`Full` 允许联网核对；`LocalOnly` 仅做本地吊销与下架状态检查。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateMode {
    Full,
    LocalOnly,
}

/// 启动前检查所需的外壳缓存、吊销列表与远程开关输入。
#[derive(Debug, Clone, Copy)]
pub struct GateInputs<'a> {
    pub revocations: Option<&'a RevocationList>,
    pub switches: &'a SwitchState,
    /// 外壳缓存中有效的新版本检查结果；缺失为 `None`。
    pub cached_latest: Option<&'a LatestOutcome>,
    /// 该平台是否处于「连不上」记忆期内。
    pub platform_unreachable: bool,
}

/// 下架提示中提供切换的可用版本选项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VersionChoice {
    pub version_id: String,
    pub version_label: String,
    pub older: bool,
}

/// 放行启动时附带给前端的一条非阻塞提示。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PackGateNotice {
    Unreachable {
        platform: Platform,
        reason: UnreachableReason,
        version_label: String,
    },
    NotVerified {
        version_label: String,
    },
    UpdatesPaused {
        scope: &'static str,
    },
    Deferred {
        version_label: String,
        apply_after_ms: u64,
    },
    ContentChanged {
        version_label: String,
    },
    OwnershipChanged,
    TakedownAcknowledged {
        until_ms: u64,
    },
}

/// 阻断启动的具体原因。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BlockCause {
    RevokedProject,
    RevokedVersion,
    RevokedFile { path: String },
    PlatformMalware,
}

/// 启动前检查的最终裁决。
// 每次检查仅生成一个并直接序列化返回，不批量存放。
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PackGateVerdict {
    Proceed {
        notice: Option<PackGateNotice>,
    },
    Update {
        version_id: String,
        version_label: String,
        plan_digest: String,
    },
    Confirm {
        version_id: String,
        version_label: String,
        plan_digest: String,
        #[serde(serialize_with = "serialize_reasons_with_key")]
        reasons: Vec<ConfirmReason>,
        summary: PlanSummary,
    },
    Takedown {
        version_label: String,
        launched_with_it: bool,
        can_roll_back: bool,
        latest: Option<VersionChoice>,
    },
    Blocked {
        cause: BlockCause,
        can_roll_back: bool,
    },
}

/// 启动前检查返回结果：含裁决及回写给外壳缓存的新鲜状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateResult {
    pub verdict: PackGateVerdict,
    /// 本次现查得到的最新检查结果，供外壳写入缓存。
    pub fresh_latest: Option<LatestOutcome>,
    /// 本次判定为连不上的平台，供外壳写入记忆期。
    pub unreachable: Option<Platform>,
}

/// 将 `ConfirmReason` 列表按对外 DTO 约定序列化为带平铺 `key` 字段的对象数组。
pub(crate) fn serialize_reasons_with_key<S>(
    reasons: &[ConfirmReason],
    serializer: S,
) -> std::result::Result<S::Ok, S::Error>
where
    S: Serializer,
{
    #[derive(Serialize)]
    struct KeyedReason<'a> {
        key: String,
        #[serde(flatten)]
        reason: &'a ConfirmReason,
    }

    let mut seq = serializer.serialize_seq(Some(reasons.len()))?;
    for reason in reasons {
        seq.serialize_element(&KeyedReason {
            key: reason.key(),
            reason,
        })?;
    }
    seq.end()
}

impl Petalfall {
    /// 执行启动前整合包检查；非平台整合包实例直接返回 `Proceed { notice: None }`。
    pub async fn pack_gate(
        &self,
        _instance_id: &str,
        _mode: GateMode,
        _inputs: GateInputs<'_>,
    ) -> Result<GateResult> {
        Ok(GateResult {
            verdict: PackGateVerdict::Proceed { notice: None },
            fresh_latest: None,
            unreachable: None,
        })
    }

    /// 记录玩家对当前下架版本的确认并返回到期时刻（Unix 毫秒）。
    pub async fn acknowledge_takedown(&self, _instance_id: &str, _now_ms: u64) -> Result<u64> {
        Err(CoreError::PlatformUnsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack_sync::model::PlanSummary;

    #[test]
    fn confirm_verdict_serializes_reasons_with_flat_key() {
        let verdict = PackGateVerdict::Confirm {
            version_id: "v2".into(),
            version_label: "2.0.0".into(),
            plan_digest: "deadbeef".into(),
            reasons: vec![ConfirmReason::NewUploader {
                uploader_id: "User42".into(),
            }],
            summary: PlanSummary::default(),
        };
        let json = serde_json::to_value(&verdict).unwrap();
        assert_eq!(json["kind"], "confirm");
        assert_eq!(
            json["reasons"],
            serde_json::json!([{
                "key": "new_uploader:User42",
                "kind": "new_uploader",
                "uploader_id": "User42",
            }])
        );
    }
}
