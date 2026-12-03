//! 启动前整合包自动对齐检查：吊销拦截、平台下架处置、自动更新判定与时限兜底。

use std::path::Path;
use std::time::Duration;

use chrono::DateTime;
use petalfall_base::minisign::SignerKey;
use petalfall_base::retry::RetryPolicy;
use petalfall_modplatform::Platform;
use serde::ser::SerializeSeq;
use serde::{Deserialize, Serialize, Serializer};

use crate::error::Result;
use crate::facade::Petalfall;
use crate::instance_install::now_millis;
use crate::modpack::{InstanceModpack, read_instance_modpack};
use crate::modpack_follow::{LatestOutcome, ModpackVersionBrief, UnreachableReason};
use crate::pack_signals::{ProjectRef, SignalOutcome};
use crate::pack_sync::backups::{rollback_target, target_visible};
use crate::pack_sync::delist::{record_platform_malware, record_visibility};
use crate::pack_sync::disk;
use crate::pack_sync::model::{
    Binding, ConfirmReason, CurrentVisibility, LineChange, PackLine, PathKey, PlanChoices,
    PlanSummary, PlannedUpdate,
};
use crate::pack_sync::policy::FilePolicy;
use crate::pack_sync::store::{
    AutoConsent, FollowLevel, Lenient, Pause, PauseReason, Provenance, Subscription, SyncState,
    load_state, load_subscription, update_subscription,
};
use crate::revocation::{
    InstancePackFacts, LedgerFileHash, RevocationHit, RevocationList, SwitchState,
};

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

/// 签名者公钥与展示指纹（对应前端 `SignerDto`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SignerInfo {
    pub key: String,
    pub key_id: String,
    pub fingerprint: String,
}

impl SignerInfo {
    pub fn from_key(signer: &SignerKey) -> Self {
        Self {
            key: signer.as_base64().to_owned(),
            key_id: signer.key_id_hex(),
            fingerprint: signer.fingerprint(),
        }
    }
}

/// 签名整合包主机的用途角色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SignedHostRole {
    Manifest,
    Files,
}

/// 签名整合包主机描述（对应前端 `SignedHostDto`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SignedHostInfo {
    pub host: String,
    pub encrypted: bool,
    pub lan: bool,
    pub role: SignedHostRole,
}

/// 签名整合包可选组描述（对应前端 `SignedGroupDto`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SignedGroupInfo {
    pub id: String,
    pub name: String,
    pub summary: Option<String>,
    pub default: bool,
    pub files: usize,
    pub bytes: u64,
}

/// 签名整合包版本线展示描述（对应前端 `SignedConfirmReason.game_changed` 的两端）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SignedGameLine {
    pub minecraft: String,
    pub loader: Option<String>,
}

/// 签名整合包特有的确认理由（对应前端 `SignedConfirmReason`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SignedConfirmReason {
    NewHosts {
        hosts: Vec<SignedHostInfo>,
    },
    GameChanged {
        from: SignedGameLine,
        to: SignedGameLine,
    },
    AskMode {
        serial: u64,
        version: Option<String>,
    },
}

/// 签名整合包阻断项（对应前端 `SignedBlock`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SignedBlock {
    SignatureInvalid,
    UnknownSigner { key_id: Option<String> },
    SignerRevoked,
    NeedsNewerLauncher { capabilities: Vec<String> },
}

/// 签名整合包非阻断提示（对应前端 `SignedNotice`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SignedNotice {
    Unreachable { serial: Option<u64>, ask: bool },
    Expired { valid_until: String },
    Retired,
    Moved { to: String },
    SignerRotated { signer: SignerInfo },
    NewGroups { groups: Vec<SignedGroupInfo> },
}

/// 启动前检查结果中附带的签名档信息（对应前端 `SignedCheckDto`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SignedCheck {
    pub confirm: Vec<SignedConfirmReason>,
    pub block: Option<SignedBlock>,
    pub notices: Vec<SignedNotice>,
}

/// 启动前检查的最终裁决。
// 每次检查仅生成一个并直接序列化返回，不批量存放。
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PackGateVerdict {
    Proceed {
        notice: Option<PackGateNotice>,
        #[serde(skip_serializing_if = "Option::is_none")]
        signed: Option<SignedCheck>,
    },
    Update {
        version_id: String,
        version_label: String,
        plan_digest: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        signed: Option<SignedCheck>,
    },
    Confirm {
        version_id: String,
        version_label: String,
        plan_digest: String,
        #[serde(serialize_with = "serialize_reasons_with_key")]
        reasons: Vec<ConfirmReason>,
        summary: PlanSummary,
        #[serde(skip_serializing_if = "Option::is_none")]
        signed: Option<SignedCheck>,
    },
    Takedown {
        version_label: String,
        launched_with_it: bool,
        can_roll_back: bool,
        latest: Option<VersionChoice>,
        #[serde(skip_serializing_if = "Option::is_none")]
        signed: Option<SignedCheck>,
    },
    Blocked {
        cause: BlockCause,
        can_roll_back: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        signed: Option<SignedCheck>,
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

/// 本地判定表的纯输入事实。
struct LocalGateFacts<'a> {
    platform: Platform,
    version_label: &'a str,
    revocation_hit: Option<RevocationHit>,
    platform_malware: bool,
    delisted_current: bool,
    takedown_ack_until_ms: Option<u64>,
    launched_with_it: bool,
    level: FollowLevel,
    paused: bool,
    switches: &'a SwitchState,
    mode: GateMode,
    now_ms: u64,
}

/// 本地判定表的纯输出。
#[derive(Debug, Clone, PartialEq, Eq)]
enum LocalDecision {
    Blocked {
        cause: BlockCause,
    },
    Takedown {
        version_label: String,
        launched_with_it: bool,
    },
    Proceed {
        notice: Option<PackGateNotice>,
    },
    CheckOnline,
}

/// 本地启动前门禁判定表（纯函数）。
///
/// 判定先后：
/// 1. 维护者吊销列表命中 -> `Blocked`；
/// 2. 订阅中记着的平台检出恶意 -> `Blocked`；
/// 3. 当前版本下架信号：7 天确认期内 -> `Proceed(TakedownAcknowledged)`，否则 -> `Takedown`；
/// 4. 非「自动」或已暂停 -> `Proceed(None)`；
/// 5. 远程开关生效（`stop_apply` / `stop_source(本平台)` / `stop_auto`）-> `Proceed(UpdatesPaused)`；
/// 6. `GateMode::LocalOnly` -> `Proceed(None)`；
/// 7. 其余进入联网检查 `CheckOnline`。
fn decide(facts: &LocalGateFacts<'_>) -> LocalDecision {
    if let Some(hit) = &facts.revocation_hit {
        let cause = match hit {
            RevocationHit::Project => BlockCause::RevokedProject,
            RevocationHit::Version => BlockCause::RevokedVersion,
            RevocationHit::File { path } => BlockCause::RevokedFile { path: path.clone() },
        };
        return LocalDecision::Blocked { cause };
    }
    if facts.platform_malware {
        return LocalDecision::Blocked {
            cause: BlockCause::PlatformMalware,
        };
    }
    if facts.delisted_current {
        if let Some(until_ms) = facts.takedown_ack_until_ms
            && facts.now_ms < until_ms
        {
            return LocalDecision::Proceed {
                notice: Some(PackGateNotice::TakedownAcknowledged { until_ms }),
            };
        }
        return LocalDecision::Takedown {
            version_label: facts.version_label.to_owned(),
            launched_with_it: facts.launched_with_it,
        };
    }
    if facts.level != FollowLevel::Auto || facts.paused {
        return LocalDecision::Proceed { notice: None };
    }
    if facts.switches.stop_apply {
        return LocalDecision::Proceed {
            notice: Some(PackGateNotice::UpdatesPaused { scope: "apply" }),
        };
    }
    if facts.switches.stopped_sources.contains(&facts.platform) {
        return LocalDecision::Proceed {
            notice: Some(PackGateNotice::UpdatesPaused { scope: "source" }),
        };
    }
    if facts.switches.stop_auto {
        return LocalDecision::Proceed {
            notice: Some(PackGateNotice::UpdatesPaused { scope: "auto" }),
        };
    }
    if facts.mode == GateMode::LocalOnly {
        return LocalDecision::Proceed { notice: None };
    }
    LocalDecision::CheckOnline
}

impl Petalfall {
    /// 执行启动前整合包检查；非平台整合包实例直接返回 `Proceed { notice: None }`。
    pub async fn pack_gate(
        &self,
        instance_id: &str,
        mode: GateMode,
        inputs: GateInputs<'_>,
    ) -> Result<GateResult> {
        self.pack_gate_with_budgets(
            instance_id,
            mode,
            inputs,
            GATE_LATEST_BUDGET,
            GATE_PLAN_BUDGET,
            now_millis(),
        )
        .await
    }

    /// 记录玩家对当前下架版本的确认并返回到期时刻（Unix 毫秒）。
    pub async fn acknowledge_takedown(&self, instance_id: &str, now_ms: u64) -> Result<u64> {
        let instance = self.resolve_instance(instance_id).await?;
        let until_ms = now_ms.saturating_add(duration_ms(TAKEDOWN_ACK));
        update_subscription(&instance.dir, |subscription| {
            subscription.takedown_ack_until_ms = Some(until_ms);
        })
        .await?;
        Ok(until_ms)
    }

    /// 检查自托管签名整合包当前绑定的签名密钥是否命中吊销列表。
    pub async fn is_instance_signer_revoked(
        &self,
        instance_id: &str,
        revocations: &RevocationList,
    ) -> bool {
        let Ok(version_dir) = self.instance_dir(instance_id) else {
            return false;
        };
        let Ok(Some(binding)) = crate::pack_signed::read_binding(&version_dir).await else {
            return false;
        };
        let Ok(signer) = petalfall_base::minisign::SignerKey::from_base64(&binding.signer) else {
            return false;
        };
        revocations.is_signer_revoked(&signer)
    }

    #[allow(clippy::too_many_arguments)]
    async fn pack_gate_with_budgets(
        &self,
        instance_id: &str,
        mode: GateMode,
        inputs: GateInputs<'_>,
        latest_budget: Duration,
        plan_budget: Duration,
        now_ms: u64,
    ) -> Result<GateResult> {
        let instance = self.resolve_instance(instance_id).await?;
        let dir = instance.dir.as_path();
        if let Some(signed_binding) = crate::pack_signed::read_binding(dir).await? {
            let now = DateTime::from_timestamp_millis(i64::try_from(now_ms).unwrap_or(0))
                .unwrap_or_else(chrono::Utc::now);
            return self
                .signed_pack_gate(
                    instance_id,
                    dir,
                    signed_binding,
                    mode,
                    inputs.revocations,
                    inputs.switches,
                    latest_budget,
                    plan_budget,
                    now,
                )
                .await;
        }
        let Some(modpack) = read_instance_modpack(dir).await? else {
            return Ok(proceed_plain());
        };
        let (Some(platform), Some(project_id)) = (modpack.platform, modpack.project_id.as_deref())
        else {
            return Ok(proceed_plain());
        };
        let current_id = modpack.version_id.as_deref();
        let version_label = modpack_version_label(&modpack);
        let binding = Binding {
            platform,
            project_id: project_id.to_owned(),
        };

        let subscription = load_subscription(dir)
            .await?
            .unwrap_or_else(Subscription::platform_default);
        let ledger = load_state(dir).await?;
        let ledger_hashes = collect_ledger_hashes(ledger.as_ref());

        let revocation_hit = inputs.revocations.and_then(|list| {
            list.match_instance(&InstancePackFacts {
                platform,
                project_id,
                version_id: current_id,
                files: &ledger_hashes,
            })
        });
        let platform_malware = current_id.is_some()
            && subscription.platform_malware_version_id.as_deref() == current_id;
        let delisted_current = current_id.is_some()
            && subscription
                .delisted
                .as_ref()
                .is_some_and(|signal| Some(signal.version_id.as_str()) == current_id);
        let launched_with_it =
            current_id.is_some() && subscription.launched_version_id.as_deref() == current_id;
        let level = subscription
            .level
            .known()
            .copied()
            .unwrap_or(FollowLevel::Prompt);

        let local = decide(&LocalGateFacts {
            platform,
            version_label: &version_label,
            revocation_hit,
            platform_malware,
            delisted_current,
            takedown_ack_until_ms: subscription.takedown_ack_until_ms,
            launched_with_it,
            level,
            paused: subscription.paused.is_some(),
            switches: inputs.switches,
            mode,
            now_ms,
        });

        match local {
            LocalDecision::Blocked { cause } => {
                let can_roll_back = self
                    .can_roll_back_for(
                        dir,
                        &binding,
                        current_id,
                        mode,
                        inputs.revocations,
                        inputs.platform_unreachable,
                        latest_budget,
                    )
                    .await;
                return Ok(GateResult {
                    verdict: PackGateVerdict::Blocked {
                        cause,
                        can_roll_back,
                        signed: None,
                    },
                    fresh_latest: None,
                    unreachable: None,
                });
            }
            LocalDecision::Takedown {
                version_label,
                launched_with_it,
            } => {
                let can_roll_back = self
                    .can_roll_back_for(
                        dir,
                        &binding,
                        current_id,
                        mode,
                        inputs.revocations,
                        inputs.platform_unreachable,
                        latest_budget,
                    )
                    .await;
                let latest = inputs.cached_latest.and_then(|cached| match cached {
                    LatestOutcome::Withdrawn { latest, .. } => latest.as_ref().map(|brief| {
                        version_choice_from_brief(
                            brief,
                            current_published_at(ledger.as_ref(), &subscription),
                        )
                    }),
                    _ => None,
                });
                return Ok(GateResult {
                    verdict: PackGateVerdict::Takedown {
                        version_label,
                        launched_with_it,
                        can_roll_back,
                        latest,
                        signed: None,
                    },
                    fresh_latest: None,
                    unreachable: None,
                });
            }
            LocalDecision::Proceed { notice } => {
                record_launched_version(dir, current_id, &subscription).await?;
                return Ok(GateResult {
                    verdict: PackGateVerdict::Proceed {
                        notice,
                        signed: None,
                    },
                    fresh_latest: None,
                    unreachable: None,
                });
            }
            LocalDecision::CheckOnline => {}
        }

        let Some(current_id_str) = current_id else {
            return Ok(proceed_plain());
        };

        // 获取最新检查结果：优先外壳缓存，其次平台连不上记忆期，最后限时现查。
        let (outcome, fresh_latest, live_fetch) = if let Some(cached) = inputs.cached_latest {
            (cached.clone(), None, false)
        } else if inputs.platform_unreachable {
            record_launched_version(dir, current_id, &subscription).await?;
            return Ok(GateResult {
                verdict: PackGateVerdict::Proceed {
                    notice: Some(PackGateNotice::Unreachable {
                        platform,
                        reason: UnreachableReason::Network,
                        version_label,
                    }),
                    signed: None,
                },
                fresh_latest: None,
                unreachable: None,
            });
        } else {
            let line = PackLine {
                minecraft: modpack.minecraft.clone(),
                loader: modpack.loader.as_ref().map(|loader| loader.kind),
            };
            let recorded_sha512 = ledger
                .as_ref()
                .and_then(|state| state.pack.sha512.as_deref());
            let fetched = tokio::time::timeout(
                latest_budget,
                self.latest_for(
                    &binding,
                    current_id_str,
                    &line,
                    subscription.latest_seen_published_at.as_deref(),
                    recorded_sha512,
                    Some(single_attempt_retry()),
                ),
            )
            .await;
            match fetched {
                Ok(Ok(outcome)) => {
                    let cacheable = if matches!(outcome, LatestOutcome::Unreachable { .. }) {
                        None
                    } else {
                        Some(outcome.clone())
                    };
                    (outcome, cacheable, true)
                }
                Ok(Err(err)) => {
                    tracing::warn!(
                        instance = instance_id,
                        error = %err,
                        "启动前检查平台最新版本失败，按连不上处理"
                    );
                    (
                        LatestOutcome::Unreachable {
                            reason: UnreachableReason::Network,
                        },
                        None,
                        true,
                    )
                }
                Err(_) => {
                    tracing::warn!(
                        instance = instance_id,
                        budget_ms = duration_ms(latest_budget),
                        "启动前检查平台最新版本超时，按连不上处理"
                    );
                    (
                        LatestOutcome::Unreachable {
                            reason: UnreachableReason::Network,
                        },
                        None,
                        true,
                    )
                }
            }
        };

        match outcome {
            LatestOutcome::Unreachable { reason } => {
                record_launched_version(dir, current_id, &subscription).await?;
                Ok(GateResult {
                    verdict: PackGateVerdict::Proceed {
                        notice: Some(PackGateNotice::Unreachable {
                            platform,
                            reason,
                            version_label,
                        }),
                        signed: None,
                    },
                    fresh_latest: None,
                    unreachable: live_fetch.then_some(platform),
                })
            }
            LatestOutcome::PlatformMalware { version_id } => {
                record_platform_malware(dir, &version_id).await?;
                let can_roll_back = self
                    .can_roll_back_for(
                        dir,
                        &binding,
                        current_id,
                        mode,
                        inputs.revocations,
                        inputs.platform_unreachable,
                        latest_budget,
                    )
                    .await;
                Ok(GateResult {
                    verdict: PackGateVerdict::Blocked {
                        cause: BlockCause::PlatformMalware,
                        can_roll_back,
                        signed: None,
                    },
                    fresh_latest,
                    unreachable: None,
                })
            }
            LatestOutcome::Withdrawn {
                project_gone,
                latest,
            } => {
                let visibility = if project_gone {
                    CurrentVisibility::ProjectGone
                } else {
                    CurrentVisibility::VersionGone
                };
                record_visibility(dir, current_id_str, visibility, now_ms).await?;
                let can_roll_back = self
                    .can_roll_back_for(
                        dir,
                        &binding,
                        current_id,
                        mode,
                        inputs.revocations,
                        inputs.platform_unreachable,
                        latest_budget,
                    )
                    .await;
                let latest_choice = latest.as_ref().map(|brief| {
                    version_choice_from_brief(
                        brief,
                        current_published_at(ledger.as_ref(), &subscription),
                    )
                });
                Ok(GateResult {
                    verdict: PackGateVerdict::Takedown {
                        version_label,
                        launched_with_it,
                        can_roll_back,
                        latest: latest_choice,
                        signed: None,
                    },
                    fresh_latest,
                    unreachable: None,
                })
            }
            LatestOutcome::Checked {
                newer,
                other_line: _,
                current_listed: _,
                content_changed,
            } => {
                if content_changed {
                    record_launched_version(dir, current_id, &subscription).await?;
                    return Ok(GateResult {
                        verdict: PackGateVerdict::Proceed {
                            notice: Some(PackGateNotice::ContentChanged { version_label }),
                            signed: None,
                        },
                        fresh_latest,
                        unreachable: None,
                    });
                }

                if let Some(candidate) = newer {
                    return self
                        .evaluate_candidate(
                            instance_id,
                            dir,
                            &binding,
                            current_id,
                            &version_label,
                            &candidate,
                            &subscription,
                            ledger.as_ref(),
                            inputs.revocations,
                            fresh_latest,
                            plan_budget,
                            now_ms,
                        )
                        .await;
                }

                // 无同线新版本：若账本存在且盘上缺受管文件，尝试计划修复（目标为当前版本）。
                if let Some(state) = ledger.as_ref()
                    && has_missing_managed_files(dir, state).await?
                {
                    let planned = match tokio::time::timeout(
                        plan_budget,
                        self.plan_modpack_update(
                            instance_id,
                            current_id_str,
                            &PlanChoices::default(),
                            None,
                        ),
                    )
                    .await
                    {
                        Ok(Ok(planned)) => planned,
                        Ok(Err(err)) => {
                            tracing::warn!(
                                instance = instance_id,
                                error = %err,
                                "受管文件缺失但重算当前版本计划失败，按未能核对放行"
                            );
                            record_launched_version(dir, current_id, &subscription).await?;
                            return Ok(GateResult {
                                verdict: PackGateVerdict::Proceed {
                                    notice: Some(PackGateNotice::NotVerified { version_label }),
                                    signed: None,
                                },
                                fresh_latest,
                                unreachable: None,
                            });
                        }
                        Err(_) => {
                            tracing::warn!(
                                instance = instance_id,
                                "受管文件缺失但重算当前版本计划超时，按未能核对放行"
                            );
                            record_launched_version(dir, current_id, &subscription).await?;
                            return Ok(GateResult {
                                verdict: PackGateVerdict::Proceed {
                                    notice: Some(PackGateNotice::NotVerified { version_label }),
                                    signed: None,
                                },
                                fresh_latest,
                                unreachable: None,
                            });
                        }
                    };
                    let verdict = verdict_from_planned(
                        current_id_str.to_owned(),
                        version_label,
                        planned,
                        Vec::new(),
                    );
                    return Ok(GateResult {
                        verdict,
                        fresh_latest,
                        unreachable: None,
                    });
                }

                record_launched_version(dir, current_id, &subscription).await?;
                Ok(GateResult {
                    verdict: PackGateVerdict::Proceed {
                        notice: None,
                        signed: None,
                    },
                    fresh_latest,
                    unreachable: None,
                })
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn evaluate_candidate(
        &self,
        instance_id: &str,
        dir: &Path,
        binding: &Binding,
        current_id: Option<&str>,
        current_version_label: &str,
        candidate: &ModpackVersionBrief,
        subscription: &Subscription,
        ledger: Option<&SyncState>,
        revocations: Option<&RevocationList>,
        fresh_latest: Option<LatestOutcome>,
        plan_budget: Duration,
        now_ms: u64,
    ) -> Result<GateResult> {
        let candidate_label = brief_label(candidate);

        // 目标版本已被维护者吊销时不自动装入。
        if revocations.is_some_and(|list| {
            list.is_version_revoked(binding.platform, &binding.project_id, &candidate.version_id)
        }) {
            record_launched_version(dir, current_id, subscription).await?;
            return Ok(GateResult {
                verdict: PackGateVerdict::Proceed {
                    notice: Some(PackGateNotice::NotVerified {
                        version_label: current_version_label.to_owned(),
                    }),
                    signed: None,
                },
                fresh_latest,
                unreachable: None,
            });
        }

        // 24 小时延迟生效期：新版本发布不满 24 小时先按当前版本启动。
        if subscription.delay_24h {
            match defer_until_ms(&candidate.date_published, now_ms) {
                DeferCheck::Deferred(apply_after_ms) => {
                    record_launched_version(dir, current_id, subscription).await?;
                    return Ok(GateResult {
                        verdict: PackGateVerdict::Proceed {
                            notice: Some(PackGateNotice::Deferred {
                                version_label: candidate_label,
                                apply_after_ms,
                            }),
                            signed: None,
                        },
                        fresh_latest,
                        unreachable: None,
                    });
                }
                DeferCheck::Unparseable => {
                    record_launched_version(dir, current_id, subscription).await?;
                    return Ok(GateResult {
                        verdict: PackGateVerdict::Proceed {
                            notice: Some(PackGateNotice::NotVerified {
                                version_label: current_version_label.to_owned(),
                            }),
                            signed: None,
                        },
                        fresh_latest,
                        unreachable: None,
                    });
                }
                DeferCheck::Ready => {}
            }
        }

        let current_refs = ledger
            .map(|state| project_refs_from_ledger(binding.platform, state))
            .unwrap_or_default();
        let snapshot = subscription
            .auto_consent
            .as_ref()
            .map(AutoConsent::owner_snapshot);

        // 在 GATE_PLAN_BUDGET 内完成计划与来源信号核对，任一步失败或超时均按未能核对放行。
        let evaluation = tokio::time::timeout(plan_budget, async {
            let planned = self
                .plan_modpack_update(
                    instance_id,
                    &candidate.version_id,
                    &PlanChoices::default(),
                    None,
                )
                .await?;
            let new_refs = project_refs_from_ledger(binding.platform, &planned.plan.ledger_after);
            let signals = self
                .source_signals(
                    binding.platform,
                    &binding.project_id,
                    &candidate.version_id,
                    &new_refs,
                    &current_refs,
                    snapshot.as_ref(),
                )
                .await?;
            Result::Ok((planned, signals))
        })
        .await;

        let (planned, signals) = match evaluation {
            Ok(Ok(pair)) => pair,
            Ok(Err(err)) => {
                tracing::warn!(
                    instance = instance_id,
                    target = %candidate.version_id,
                    error = %err,
                    "启动前计划或来源信号核对失败，按未能核对放行"
                );
                record_launched_version(dir, current_id, subscription).await?;
                return Ok(GateResult {
                    verdict: PackGateVerdict::Proceed {
                        notice: Some(PackGateNotice::NotVerified {
                            version_label: current_version_label.to_owned(),
                        }),
                        signed: None,
                    },
                    fresh_latest,
                    unreachable: None,
                });
            }
            Err(_) => {
                tracing::warn!(
                    instance = instance_id,
                    target = %candidate.version_id,
                    budget_ms = duration_ms(plan_budget),
                    "启动前计划与来源信号核对超时，按未能核对放行"
                );
                record_launched_version(dir, current_id, subscription).await?;
                return Ok(GateResult {
                    verdict: PackGateVerdict::Proceed {
                        notice: Some(PackGateNotice::NotVerified {
                            version_label: current_version_label.to_owned(),
                        }),
                        signed: None,
                    },
                    fresh_latest,
                    unreachable: None,
                });
            }
        };

        // 若目标版本实际改变了版本线（清单核实跨 MC 版本或跨加载器种类），只提示不自动应用。
        if matches!(
            planned.plan.line_change,
            LineChange::Line {
                from: _,
                to: _,
                loader_from: _,
                loader_to: _,
            }
        ) {
            record_launched_version(dir, current_id, subscription).await?;
            return Ok(GateResult {
                verdict: PackGateVerdict::Proceed {
                    notice: None,
                    signed: None,
                },
                fresh_latest,
                unreachable: None,
            });
        }

        // 若目标版本包含命中文件级吊销列表的文件，不自动应用。
        if revocations.is_some_and(|list| {
            planned
                .plan
                .ledger_after
                .files
                .iter()
                .any(|file| list.is_hash_revoked(file.sha1.as_deref(), file.sha512.as_deref()))
        }) {
            record_launched_version(dir, current_id, subscription).await?;
            return Ok(GateResult {
                verdict: PackGateVerdict::Proceed {
                    notice: Some(PackGateNotice::NotVerified {
                        version_label: current_version_label.to_owned(),
                    }),
                    signed: None,
                },
                fresh_latest,
                unreachable: None,
            });
        }

        match signals {
            SignalOutcome::OwnershipChanged => {
                update_subscription(dir, |sub| {
                    sub.level = Lenient::Known(FollowLevel::Prompt);
                    sub.paused = Some(Pause {
                        reason: Lenient::Known(PauseReason::TeamChanged),
                        at: now_ms,
                        extra: Default::default(),
                    });
                    if let Some(id) = current_id {
                        sub.launched_version_id = Some(id.to_owned());
                    }
                })
                .await?;
                Ok(GateResult {
                    verdict: PackGateVerdict::Proceed {
                        notice: Some(PackGateNotice::OwnershipChanged),
                        signed: None,
                    },
                    fresh_latest,
                    unreachable: None,
                })
            }
            SignalOutcome::Signals(extra_reasons) => {
                let verdict = verdict_from_planned(
                    candidate.version_id.clone(),
                    candidate_label,
                    planned,
                    extra_reasons,
                );
                Ok(GateResult {
                    verdict,
                    fresh_latest,
                    unreachable: None,
                })
            }
        }
    }

    /// 合成 `can_roll_back`：本地备份完整存在、上一版未被吊销、且在平台上仍可见。
    #[allow(clippy::too_many_arguments)]
    async fn can_roll_back_for(
        &self,
        dir: &Path,
        binding: &Binding,
        current_id: Option<&str>,
        mode: GateMode,
        revocations: Option<&RevocationList>,
        platform_unreachable: bool,
        budget: Duration,
    ) -> bool {
        let Some(current_id) = current_id else {
            return false;
        };
        let target = match rollback_target(dir, current_id).await {
            Ok(Some(target)) => target,
            Ok(None) => return false,
            Err(err) => {
                tracing::warn!(dir = %dir.display(), error = %err, "检查回滚备份失败，按不可回滚处理");
                return false;
            }
        };
        if revocations.is_some_and(|list| {
            list.is_version_revoked(
                binding.platform,
                &binding.project_id,
                &target.version.version_id,
            )
        }) {
            return false;
        }
        if mode == GateMode::LocalOnly || platform_unreachable {
            return false;
        }
        match tokio::time::timeout(
            budget,
            target_visible(self, binding, &target.version.version_id),
        )
        .await
        {
            Ok(Ok(visible)) => visible,
            Ok(Err(err)) => {
                tracing::warn!(
                    project = %binding.project_id,
                    target = %target.version.version_id,
                    error = %err,
                    "核对回滚目标平台可见性失败，按不可回滚处理"
                );
                false
            }
            Err(_) => {
                tracing::warn!(
                    project = %binding.project_id,
                    target = %target.version.version_id,
                    "核对回滚目标平台可见性超时，按不可回滚处理"
                );
                false
            }
        }
    }
}

enum DeferCheck {
    Ready,
    Deferred(u64),
    Unparseable,
}

fn defer_until_ms(published_at: &str, now_ms: u64) -> DeferCheck {
    let Ok(parsed) = DateTime::parse_from_rfc3339(published_at) else {
        return DeferCheck::Unparseable;
    };
    let Ok(published_ms) = u64::try_from(parsed.timestamp_millis()) else {
        return DeferCheck::Unparseable;
    };
    let apply_after_ms = published_ms.saturating_add(duration_ms(DEFER_AFTER_PUBLISH));
    if now_ms < apply_after_ms {
        DeferCheck::Deferred(apply_after_ms)
    } else {
        DeferCheck::Ready
    }
}

fn verdict_from_planned(
    version_id: String,
    version_label: String,
    planned: PlannedUpdate,
    mut extra_reasons: Vec<ConfirmReason>,
) -> PackGateVerdict {
    let mut reasons = planned.reasons;
    reasons.append(&mut extra_reasons);
    if reasons.is_empty() {
        PackGateVerdict::Update {
            version_id,
            version_label,
            plan_digest: planned.digest,
            signed: None,
        }
    } else {
        PackGateVerdict::Confirm {
            version_id,
            version_label,
            plan_digest: planned.digest,
            reasons,
            summary: planned.summary,
            signed: None,
        }
    }
}

async fn has_missing_managed_files(dir: &Path, ledger: &SyncState) -> Result<bool> {
    let managed: Vec<_> = ledger
        .files
        .iter()
        .filter(|file| !file.kept_away && file.policy.known() == Some(&FilePolicy::Managed))
        .collect();
    if managed.is_empty() {
        return Ok(false);
    }
    let requests: Vec<_> = managed
        .iter()
        .map(|file| disk::ledger_request(file))
        .collect();
    let snapshot = disk::snapshot_skipping_links(dir, &requests, Some(ledger)).await?;
    Ok(managed
        .iter()
        .any(|file| !snapshot.files.contains_key(&PathKey::of(&file.path))))
}

fn project_refs_from_ledger(platform: Platform, ledger: &SyncState) -> Vec<ProjectRef> {
    ledger
        .files
        .iter()
        .filter(|file| file.provenance == Lenient::Known(Provenance::Platform))
        .filter_map(|file| {
            file.project_id.as_ref().map(|project_id| ProjectRef {
                platform,
                project_id: project_id.clone(),
            })
        })
        .collect()
}

fn collect_ledger_hashes(ledger: Option<&SyncState>) -> Vec<LedgerFileHash> {
    let Some(state) = ledger else {
        return Vec::new();
    };
    state
        .files
        .iter()
        .map(|file| LedgerFileHash {
            path: file.path.clone(),
            sha1: file.sha1.clone(),
            sha512: file.sha512.clone(),
        })
        .collect()
}

async fn record_launched_version(
    dir: &Path,
    current_id: Option<&str>,
    subscription: &Subscription,
) -> Result<()> {
    let Some(current_id) = current_id else {
        return Ok(());
    };
    if subscription.launched_version_id.as_deref() == Some(current_id) {
        return Ok(());
    }
    update_subscription(dir, |sub| {
        sub.launched_version_id = Some(current_id.to_owned());
    })
    .await
}

fn proceed_plain() -> GateResult {
    GateResult {
        verdict: PackGateVerdict::Proceed {
            notice: None,
            signed: None,
        },
        fresh_latest: None,
        unreachable: None,
    }
}

fn modpack_version_label(modpack: &InstanceModpack) -> String {
    modpack
        .version
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(modpack.version_id.as_deref())
        .unwrap_or_default()
        .to_owned()
}

fn brief_label(brief: &ModpackVersionBrief) -> String {
    if !brief.version_number.is_empty() {
        brief.version_number.clone()
    } else if !brief.name.is_empty() {
        brief.name.clone()
    } else {
        brief.version_id.clone()
    }
}

fn current_published_at<'a>(
    ledger: Option<&'a SyncState>,
    subscription: &'a Subscription,
) -> Option<&'a str> {
    ledger
        .and_then(|state| state.pack.version.as_ref())
        .and_then(|version| version.published_at.as_deref())
        .or(subscription.latest_seen_published_at.as_deref())
}

fn version_choice_from_brief(
    brief: &ModpackVersionBrief,
    current_published_at: Option<&str>,
) -> VersionChoice {
    let older = match (
        DateTime::parse_from_rfc3339(&brief.date_published).ok(),
        current_published_at.and_then(|raw| DateTime::parse_from_rfc3339(raw).ok()),
    ) {
        (Some(candidate), Some(current)) => candidate < current,
        _ => false,
    };
    VersionChoice {
        version_id: brief.version_id.clone(),
        version_label: brief_label(brief),
        older,
    }
}

fn single_attempt_retry() -> RetryPolicy {
    RetryPolicy {
        max_attempts: 1,
        initial_delay: Duration::from_millis(1),
        max_delay: Duration::from_millis(1),
        multiplier: 1.0,
        jitter: false,
    }
}

fn duration_ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::PetalfallConfig;
    use crate::modpack::MODPACK_INFO_SCHEMA;
    use crate::pack_sync::hash::{Checksum, FileMark};
    use crate::pack_sync::model::{PlanSummary, VersionRef};
    use crate::pack_sync::store::{
        BackupClass, BackupFile, BackupOrigin, BackupRecord, DelistKind, DelistSignal, Established,
        FileOrigin, HashSource, LedgerFile, PackRecord, SYNC_BACKUP_FORMAT, SYNC_STATE_FORMAT,
        backup_dir, save_backup_record, save_state,
    };
    use crate::revocation::{RevokedProject, RevokedVersion};
    use petalfall_instance::PETALFALL_META_DIR;
    use petalfall_modpack::{PackFormat, PackLoader, PackLoaderKind};
    use petalfall_modplatform::{ModLoader, ReleaseChannel};
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const INSTANCE: &str = "petal-pack";
    const PROJECT: &str = "1KVo5zza";
    const NOW_MS: u64 = 1_770_000_000_000;

    fn base_facts<'a>(switches: &'a SwitchState) -> LocalGateFacts<'a> {
        LocalGateFacts {
            platform: Platform::Modrinth,
            version_label: "1.0.0",
            revocation_hit: None,
            platform_malware: false,
            delisted_current: false,
            takedown_ack_until_ms: None,
            launched_with_it: false,
            level: FollowLevel::Auto,
            paused: false,
            switches,
            mode: GateMode::Full,
            now_ms: NOW_MS,
        }
    }

    #[test]
    fn decide_truth_table_covers_every_priority_row() {
        let none_switches = SwitchState::default();

        // 1. 吊销命中优先于平台恶意、下架与一切放行。
        for (hit, expected) in [
            (RevocationHit::Project, BlockCause::RevokedProject),
            (RevocationHit::Version, BlockCause::RevokedVersion),
            (
                RevocationHit::File {
                    path: "mods/bad.jar".into(),
                },
                BlockCause::RevokedFile {
                    path: "mods/bad.jar".into(),
                },
            ),
        ] {
            let mut f = base_facts(&none_switches);
            f.revocation_hit = Some(hit);
            f.platform_malware = true;
            f.delisted_current = true;
            assert_eq!(decide(&f), LocalDecision::Blocked { cause: expected });
        }

        // 2. 平台检出恶意优先于下架。
        {
            let mut f = base_facts(&none_switches);
            f.platform_malware = true;
            f.delisted_current = true;
            assert_eq!(
                decide(&f),
                LocalDecision::Blocked {
                    cause: BlockCause::PlatformMalware,
                }
            );
        }

        // 3. 下架未确认 -> Takedown；确认已过期 -> Takedown；确认期内 -> Proceed(TakedownAcknowledged)。
        {
            let mut f = base_facts(&none_switches);
            f.delisted_current = true;
            f.launched_with_it = true;
            assert_eq!(
                decide(&f),
                LocalDecision::Takedown {
                    version_label: "1.0.0".into(),
                    launched_with_it: true,
                }
            );

            f.takedown_ack_until_ms = Some(NOW_MS);
            assert_eq!(
                decide(&f),
                LocalDecision::Takedown {
                    version_label: "1.0.0".into(),
                    launched_with_it: true,
                }
            );

            f.takedown_ack_until_ms = Some(NOW_MS + 1);
            assert_eq!(
                decide(&f),
                LocalDecision::Proceed {
                    notice: Some(PackGateNotice::TakedownAcknowledged {
                        until_ms: NOW_MS + 1,
                    }),
                }
            );
        }

        // 4. 非自动或已暂停 -> Proceed(None)，即便远程开关生效也不额外提示自动更新暂停。
        let all_switches = SwitchState {
            stop_auto: true,
            stop_apply: true,
            stopped_sources: vec![Platform::Modrinth],
        };
        for (level, paused) in [
            (FollowLevel::None, false),
            (FollowLevel::Prompt, false),
            (FollowLevel::Auto, true),
        ] {
            let mut f = base_facts(&all_switches);
            f.level = level;
            f.paused = paused;
            assert_eq!(decide(&f), LocalDecision::Proceed { notice: None });
        }

        // 5. 远程开关三级判定。
        {
            let sw_apply = SwitchState {
                stop_auto: true,
                stop_apply: true,
                stopped_sources: vec![Platform::Modrinth],
            };
            assert_eq!(
                decide(&base_facts(&sw_apply)),
                LocalDecision::Proceed {
                    notice: Some(PackGateNotice::UpdatesPaused { scope: "apply" }),
                }
            );

            let sw_source = SwitchState {
                stop_auto: true,
                stop_apply: false,
                stopped_sources: vec![Platform::Modrinth],
            };
            assert_eq!(
                decide(&base_facts(&sw_source)),
                LocalDecision::Proceed {
                    notice: Some(PackGateNotice::UpdatesPaused { scope: "source" }),
                }
            );

            let sw_other_source = SwitchState {
                stop_auto: false,
                stop_apply: false,
                stopped_sources: vec![Platform::CurseForge],
            };
            assert_eq!(
                decide(&base_facts(&sw_other_source)),
                LocalDecision::CheckOnline
            );

            let sw_auto = SwitchState {
                stop_auto: true,
                stop_apply: false,
                stopped_sources: Vec::new(),
            };
            assert_eq!(
                decide(&base_facts(&sw_auto)),
                LocalDecision::Proceed {
                    notice: Some(PackGateNotice::UpdatesPaused { scope: "auto" }),
                }
            );
        }

        // 6. LocalOnly 到此为止。
        {
            let mut f = base_facts(&none_switches);
            f.mode = GateMode::LocalOnly;
            assert_eq!(decide(&f), LocalDecision::Proceed { notice: None });
        }

        // 7. 正常自动跟随进入联网检查。
        assert_eq!(
            decide(&base_facts(&none_switches)),
            LocalDecision::CheckOnline
        );
    }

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
            signed: None,
        };
        let json = serde_json::to_value(&verdict).unwrap();
        assert_eq!(json["kind"], "confirm");
        assert_eq!(
            json["reasons"],
            json!([{
                "key": "new_uploader:User42",
                "kind": "new_uploader",
                "uploader_id": "User42",
            }])
        );
    }

    fn facade(mc: &Path, base: &str) -> Petalfall {
        Petalfall::for_test(
            PetalfallConfig::default(),
            mc.join("data"),
            mc.to_path_buf(),
        )
        .with_modrinth_base(base)
        .with_curseforge_base(base)
    }

    fn modrinth_pack(current_id: &str) -> InstanceModpack {
        InstanceModpack {
            schema: MODPACK_INFO_SCHEMA,
            format: PackFormat::Modrinth,
            platform: Some(Platform::Modrinth),
            project_id: Some(PROJECT.to_owned()),
            version_id: Some(current_id.to_owned()),
            name: "Petal Pack".to_owned(),
            version: Some("1.0.0".to_owned()),
            minecraft: "1.20.1".to_owned(),
            loader: Some(PackLoader {
                kind: PackLoaderKind::Fabric,
                version: "0.15.11".to_owned(),
            }),
            remote_files: 1,
            override_files: 0,
            installed_at: 1_700_000_000,
            recommended_ram_mb: None,
        }
    }

    async fn put_instance(
        mc: &Path,
        id: &str,
        modpack: Option<&InstanceModpack>,
        sub: Option<Subscription>,
    ) -> std::path::PathBuf {
        let dir = mc.join("versions").join(id);
        let meta = dir.join(PETALFALL_META_DIR);
        tokio::fs::create_dir_all(&meta).await.unwrap();
        let version_json = json!({
            "id": id,
            "inheritsFrom": "1.20.1",
            "type": "release",
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "libraries": [{"name": "net.fabricmc:fabric-loader:0.15.11"}]
        });
        tokio::fs::write(dir.join(format!("{id}.json")), version_json.to_string())
            .await
            .unwrap();
        if let Some(modpack) = modpack {
            tokio::fs::write(
                meta.join("modpack.json"),
                serde_json::to_vec(modpack).unwrap(),
            )
            .await
            .unwrap();
        }
        if let Some(sub) = sub {
            update_subscription(&dir, |stored| *stored = sub)
                .await
                .unwrap();
        }
        dir
    }

    fn auto_subscription(delay_24h: bool) -> Subscription {
        Subscription {
            level: Lenient::Known(FollowLevel::Auto),
            delay_24h,
            auto_consent: Some(AutoConsent {
                at: 1_760_000_000_000,
                team_id: Some("team-old".into()),
                organization_id: None,
                members: vec!["author".into()],
                author_ids: Vec::new(),
                extra: Default::default(),
            }),
            ..Subscription::platform_default()
        }
    }

    fn candidate_brief(id: &str, published_at: &str) -> ModpackVersionBrief {
        ModpackVersionBrief {
            version_id: id.into(),
            version_number: format!("{id}-num"),
            name: format!("Petal Pack {id}"),
            release_channel: ReleaseChannel::Release,
            date_published: published_at.into(),
            game_versions: vec!["1.20.1".into()],
            loaders: vec![ModLoader::Fabric],
        }
    }

    async fn seed_backup(dir: &Path, prev_version: &str, current_version: &str) {
        let backup_id = "1760000000000-pack";
        let blob_path = backup_dir(dir, backup_id).join("blobs").join("0.bak");
        tokio::fs::create_dir_all(blob_path.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&blob_path, b"old-mod").await.unwrap();
        let record = BackupRecord {
            format: SYNC_BACKUP_FORMAT,
            backup_id: backup_id.into(),
            update_id: "1760000000000".into(),
            class: Lenient::Known(BackupClass::Pack),
            origin: Lenient::Known(BackupOrigin::Update),
            created_at: 1_760_000_000_000,
            version: Some(VersionRef {
                version_id: prev_version.into(),
                version_number: Some("0.9.0".into()),
                name: None,
                published_at: None,
            }),
            replaced_by: Some(current_version.into()),
            files: vec![BackupFile {
                path: "mods/a.jar".into(),
                blob: "blobs/0.bak".into(),
                mark: FileMark {
                    sha1: "0".repeat(40),
                    size: 7,
                },
                disabled: false,
                extra: Default::default(),
            }],
            added: Vec::new(),
            ledger_before: None,
            modpack_before: None,
            instance_json_blob: None,
            filled_lines_before: Default::default(),
            extra: Default::default(),
        };
        save_backup_record(dir, &record).await.unwrap();
    }

    #[tokio::test]
    async fn non_platform_instance_proceeds_without_touching_subscription() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = put_instance(tmp.path(), INSTANCE, None, None).await;
        let petalfall = facade(tmp.path(), "http://127.0.0.1:9");
        let switches = SwitchState::default();

        let result = petalfall
            .pack_gate(
                INSTANCE,
                GateMode::Full,
                GateInputs {
                    revocations: None,
                    switches: &switches,
                    cached_latest: None,
                    platform_unreachable: false,
                },
            )
            .await
            .unwrap();

        assert_eq!(
            result.verdict,
            PackGateVerdict::Proceed {
                notice: None,
                signed: None,
            }
        );
        assert_eq!(load_subscription(&dir).await.unwrap(), None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn latest_budget_timeout_reports_unreachable_and_records_launched_version() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(format!("/project/{PROJECT}/version")))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_millis(400))
                    .set_body_json(json!([])),
            )
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let dir = put_instance(
            tmp.path(),
            INSTANCE,
            Some(&modrinth_pack("v1")),
            Some(auto_subscription(false)),
        )
        .await;
        let petalfall = facade(tmp.path(), &server.uri());
        let switches = SwitchState::default();

        let result = petalfall
            .pack_gate_with_budgets(
                INSTANCE,
                GateMode::Full,
                GateInputs {
                    revocations: None,
                    switches: &switches,
                    cached_latest: None,
                    platform_unreachable: false,
                },
                Duration::from_millis(60),
                Duration::from_millis(200),
                NOW_MS,
            )
            .await
            .unwrap();

        assert_eq!(
            result.verdict,
            PackGateVerdict::Proceed {
                notice: Some(PackGateNotice::Unreachable {
                    platform: Platform::Modrinth,
                    reason: UnreachableReason::Network,
                    version_label: "1.0.0".into(),
                }),
                signed: None,
            }
        );
        assert_eq!(result.unreachable, Some(Platform::Modrinth));
        assert_eq!(result.fresh_latest, None);

        let sub = load_subscription(&dir).await.unwrap().unwrap();
        assert_eq!(sub.launched_version_id.as_deref(), Some("v1"));
    }

    #[tokio::test]
    async fn delay_24h_defers_recent_release_until_publish_plus_24h() {
        let tmp = tempfile::tempdir().unwrap();
        put_instance(
            tmp.path(),
            INSTANCE,
            Some(&modrinth_pack("v1")),
            Some(auto_subscription(true)),
        )
        .await;
        let petalfall = facade(tmp.path(), "http://127.0.0.1:9");
        let switches = SwitchState::default();
        // 发布于 2026-02-01T00:00:00Z，当前只过了 2 小时。
        let published = "2026-02-01T00:00:00Z";
        let published_ms = DateTime::parse_from_rfc3339(published)
            .unwrap()
            .timestamp_millis() as u64;
        let two_hours_later = published_ms + 2 * 60 * 60 * 1000;
        let cached = LatestOutcome::Checked {
            newer: Some(candidate_brief("v2", published)),
            other_line: None,
            current_listed: true,
            content_changed: false,
        };

        let result = petalfall
            .pack_gate_with_budgets(
                INSTANCE,
                GateMode::Full,
                GateInputs {
                    revocations: None,
                    switches: &switches,
                    cached_latest: Some(&cached),
                    platform_unreachable: false,
                },
                Duration::from_secs(1),
                Duration::from_secs(1),
                two_hours_later,
            )
            .await
            .unwrap();

        assert_eq!(
            result.verdict,
            PackGateVerdict::Proceed {
                notice: Some(PackGateNotice::Deferred {
                    version_label: "v2-num".into(),
                    apply_after_ms: published_ms + duration_ms(DEFER_AFTER_PUBLISH),
                }),
                signed: None,
            }
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn plan_failure_falls_back_to_not_verified() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/version/v2"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        put_instance(
            tmp.path(),
            INSTANCE,
            Some(&modrinth_pack("v1")),
            Some(auto_subscription(false)),
        )
        .await;
        let petalfall = facade(tmp.path(), &server.uri());
        let switches = SwitchState::default();
        let cached = LatestOutcome::Checked {
            newer: Some(candidate_brief("v2", "2026-01-01T00:00:00Z")),
            other_line: None,
            current_listed: true,
            content_changed: false,
        };

        let result = petalfall
            .pack_gate_with_budgets(
                INSTANCE,
                GateMode::Full,
                GateInputs {
                    revocations: None,
                    switches: &switches,
                    cached_latest: Some(&cached),
                    platform_unreachable: false,
                },
                Duration::from_secs(1),
                Duration::from_millis(200),
                NOW_MS,
            )
            .await
            .unwrap();

        assert_eq!(
            result.verdict,
            PackGateVerdict::Proceed {
                notice: Some(PackGateNotice::NotVerified {
                    version_label: "1.0.0".into(),
                }),
                signed: None,
            }
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn acknowledge_takedown_defers_takedown_card_for_seven_days() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/version/v0"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "v0",
                "project_id": PROJECT,
                "name": "0.9.0",
                "version_number": "0.9.0",
                "version_type": "release",
                "status": "listed",
                "date_published": "2025-12-01T00:00:00Z",
                "game_versions": ["1.20.1"],
                "loaders": ["fabric"],
                "files": []
            })))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let mut sub = auto_subscription(false);
        sub.delisted = Some(DelistSignal {
            kind: Lenient::Known(DelistKind::Version),
            version_id: "v1".into(),
            seen_at: NOW_MS - 1000,
            extra: Default::default(),
        });
        sub.launched_version_id = Some("v1".into());
        let dir = put_instance(tmp.path(), INSTANCE, Some(&modrinth_pack("v1")), Some(sub)).await;
        seed_backup(&dir, "v0", "v1").await;

        let petalfall = facade(tmp.path(), &server.uri());
        let switches = SwitchState::default();

        // 确认前给出 Takedown，且因备份存在、未吊销、平台可见，can_roll_back 为真。
        let before = petalfall
            .pack_gate_with_budgets(
                INSTANCE,
                GateMode::Full,
                GateInputs {
                    revocations: None,
                    switches: &switches,
                    cached_latest: None,
                    platform_unreachable: false,
                },
                Duration::from_secs(2),
                Duration::from_secs(2),
                NOW_MS,
            )
            .await
            .unwrap();
        assert_eq!(
            before.verdict,
            PackGateVerdict::Takedown {
                version_label: "1.0.0".into(),
                launched_with_it: true,
                can_roll_back: true,
                latest: None,
                signed: None,
            }
        );

        // 确认后 7 天内直接放行并附带 TakedownAcknowledged。
        let until = petalfall
            .acknowledge_takedown(INSTANCE, NOW_MS)
            .await
            .unwrap();
        assert_eq!(until, NOW_MS + duration_ms(TAKEDOWN_ACK));

        let acked = petalfall
            .pack_gate_with_budgets(
                INSTANCE,
                GateMode::Full,
                GateInputs {
                    revocations: None,
                    switches: &switches,
                    cached_latest: None,
                    platform_unreachable: false,
                },
                Duration::from_secs(2),
                Duration::from_secs(2),
                NOW_MS + 10_000,
            )
            .await
            .unwrap();
        assert_eq!(
            acked.verdict,
            PackGateVerdict::Proceed {
                notice: Some(PackGateNotice::TakedownAcknowledged { until_ms: until }),
                signed: None,
            }
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn revocation_blocks_launch_and_disables_rollback_when_project_or_prev_revoked() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/version/v0"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "v0",
                "project_id": PROJECT,
                "name": "0.9.0",
                "version_number": "0.9.0",
                "version_type": "release",
                "status": "listed",
                "date_published": "2025-12-01T00:00:00Z",
                "game_versions": ["1.20.1"],
                "loaders": ["fabric"],
                "files": []
            })))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let dir = put_instance(
            tmp.path(),
            INSTANCE,
            Some(&modrinth_pack("v1")),
            Some(auto_subscription(false)),
        )
        .await;
        seed_backup(&dir, "v0", "v1").await;
        let petalfall = facade(tmp.path(), &server.uri());
        let switches = SwitchState::default();

        // 仅当前版本 v1 被吊销、上一版 v0 可见且未吊销 -> can_roll_back 为真。
        let version_revoked = RevocationList {
            serial: 1,
            issued_at: "2026-12-20T00:00:00Z".into(),
            projects: Vec::new(),
            versions: vec![RevokedVersion {
                platform: Platform::Modrinth,
                project_id: PROJECT.into(),
                version_id: "v1".into(),
            }],
            hashes: Vec::new(),
            signer_keys: Vec::new(),
            switches: Vec::new(),
        };
        let res_ver = petalfall
            .pack_gate_with_budgets(
                INSTANCE,
                GateMode::Full,
                GateInputs {
                    revocations: Some(&version_revoked),
                    switches: &switches,
                    cached_latest: None,
                    platform_unreachable: false,
                },
                Duration::from_secs(2),
                Duration::from_secs(2),
                NOW_MS,
            )
            .await
            .unwrap();
        assert_eq!(
            res_ver.verdict,
            PackGateVerdict::Blocked {
                cause: BlockCause::RevokedVersion,
                can_roll_back: true,
                signed: None,
            }
        );

        // 整个工程被吊销 -> can_roll_back 必须为假。
        let project_revoked = RevocationList {
            serial: 2,
            issued_at: "2026-12-20T00:00:00Z".into(),
            projects: vec![RevokedProject {
                platform: Platform::Modrinth,
                project_id: PROJECT.into(),
            }],
            versions: Vec::new(),
            hashes: Vec::new(),
            signer_keys: Vec::new(),
            switches: Vec::new(),
        };
        let res_proj = petalfall
            .pack_gate_with_budgets(
                INSTANCE,
                GateMode::Full,
                GateInputs {
                    revocations: Some(&project_revoked),
                    switches: &switches,
                    cached_latest: None,
                    platform_unreachable: false,
                },
                Duration::from_secs(2),
                Duration::from_secs(2),
                NOW_MS,
            )
            .await
            .unwrap();
        assert_eq!(
            res_proj.verdict,
            PackGateVerdict::Blocked {
                cause: BlockCause::RevokedProject,
                can_roll_back: false,
                signed: None,
            }
        );
    }

    #[tokio::test]
    async fn platform_malware_from_latest_is_persisted_and_blocks() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = put_instance(
            tmp.path(),
            INSTANCE,
            Some(&modrinth_pack("v1")),
            Some(auto_subscription(false)),
        )
        .await;
        let petalfall = facade(tmp.path(), "http://127.0.0.1:9");
        let switches = SwitchState::default();
        let cached = LatestOutcome::PlatformMalware {
            version_id: "v1".into(),
        };

        let result = petalfall
            .pack_gate_with_budgets(
                INSTANCE,
                GateMode::Full,
                GateInputs {
                    revocations: None,
                    switches: &switches,
                    cached_latest: Some(&cached),
                    platform_unreachable: false,
                },
                Duration::from_secs(1),
                Duration::from_secs(1),
                NOW_MS,
            )
            .await
            .unwrap();

        assert_eq!(
            result.verdict,
            PackGateVerdict::Blocked {
                cause: BlockCause::PlatformMalware,
                can_roll_back: false,
                signed: None,
            }
        );
        let stored = load_subscription(&dir).await.unwrap().unwrap();
        assert_eq!(stored.platform_malware_version_id.as_deref(), Some("v1"));
    }

    #[tokio::test]
    async fn content_changed_and_missing_managed_files_follow_expected_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = put_instance(
            tmp.path(),
            INSTANCE,
            Some(&modrinth_pack("v1")),
            Some(auto_subscription(false)),
        )
        .await;
        let petalfall = facade(tmp.path(), "http://127.0.0.1:9");
        let switches = SwitchState::default();

        // 内容被改过 -> Proceed(ContentChanged)。
        let changed = LatestOutcome::Checked {
            newer: None,
            other_line: None,
            current_listed: true,
            content_changed: true,
        };
        let res = petalfall
            .pack_gate_with_budgets(
                INSTANCE,
                GateMode::Full,
                GateInputs {
                    revocations: None,
                    switches: &switches,
                    cached_latest: Some(&changed),
                    platform_unreachable: false,
                },
                Duration::from_secs(1),
                Duration::from_secs(1),
                NOW_MS,
            )
            .await
            .unwrap();
        assert_eq!(
            res.verdict,
            PackGateVerdict::Proceed {
                notice: Some(PackGateNotice::ContentChanged {
                    version_label: "1.0.0".into(),
                }),
                signed: None,
            }
        );

        // 账本里记着受管文件 mods/missing.jar，盘上没有 -> 触发当前版本计划（无服务响应时回退 NotVerified）。
        let ledger = SyncState {
            format: SYNC_STATE_FORMAT,
            established: Lenient::Known(Established::Import),
            established_at: NOW_MS,
            pack: PackRecord {
                platform: Some(Platform::Modrinth),
                project_id: Some(PROJECT.into()),
                version: Some(VersionRef {
                    version_id: "v1".into(),
                    version_number: Some("1.0.0".into()),
                    name: None,
                    published_at: None,
                }),
                sha512: Some("ab".repeat(64)),
                size: Some(1024),
                hash_source: Lenient::Known(HashSource::Computed),
                minecraft: "1.20.1".into(),
                loader: Some(PackLoader {
                    kind: PackLoaderKind::Fabric,
                    version: "0.15.11".into(),
                }),
                extra: Default::default(),
            },
            files: vec![LedgerFile {
                path: "mods/missing.jar".into(),
                origin: Lenient::Known(FileOrigin::Remote),
                policy: Lenient::Known(FilePolicy::Managed),
                pack: Checksum::sha1(&"0".repeat(40)),
                pack_size: 10,
                written: Checksum::sha1(&"0".repeat(40)),
                size: 10,
                mtime_ms: None,
                sha512: None,
                sha1: Some("0".repeat(40)),
                provenance: Lenient::Known(Provenance::Platform),
                project_id: Some("mod-a".into()),
                version_id: Some("mv1".into()),
                from_version: Some("v1".into()),
                kept_away: false,
                extra: Default::default(),
            }],
            extra: Default::default(),
        };
        save_state(&dir, &ledger).await.unwrap();
        assert!(has_missing_managed_files(&dir, &ledger).await.unwrap());

        let quiet = LatestOutcome::Checked {
            newer: None,
            other_line: None,
            current_listed: true,
            content_changed: false,
        };
        let repair_attempt = petalfall
            .pack_gate_with_budgets(
                INSTANCE,
                GateMode::Full,
                GateInputs {
                    revocations: None,
                    switches: &switches,
                    cached_latest: Some(&quiet),
                    platform_unreachable: false,
                },
                Duration::from_millis(100),
                Duration::from_millis(100),
                NOW_MS,
            )
            .await
            .unwrap();
        assert_eq!(
            repair_attempt.verdict,
            PackGateVerdict::Proceed {
                notice: Some(PackGateNotice::NotVerified {
                    version_label: "1.0.0".into(),
                }),
                signed: None,
            }
        );
    }

    /// 构造一个合法的最小 .mrpack 字节串（无远程文件、无覆盖文件，1.20.1 Fabric 0.15.11）。
    fn minimal_mrpack_bytes() -> Vec<u8> {
        use std::io::Write;
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            writer.start_file("modrinth.index.json", options).unwrap();
            writer
                .write_all(
                    json!({
                        "formatVersion": 1,
                        "game": "minecraft",
                        "versionId": "2.0.0",
                        "name": "Petal Pack",
                        "dependencies": {
                            "minecraft": "1.20.1",
                            "fabric-loader": "0.15.11"
                        },
                        "files": []
                    })
                    .to_string()
                    .as_bytes(),
                )
                .unwrap();
            writer.finish().unwrap();
        }
        cursor.into_inner()
    }

    fn sha512_hex_bytes(bytes: &[u8]) -> String {
        use sha2::{Digest, Sha512};
        Sha512::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    fn sha1_hex_bytes(bytes: &[u8]) -> String {
        use sha1::{Digest, Sha1};
        Sha1::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    fn range_responder(bytes: Vec<u8>) -> impl wiremock::Respond {
        move |req: &wiremock::Request| {
            let total = bytes.len();
            if let Some(range_header) = req.headers.get("range").and_then(|v| v.to_str().ok())
                && let Some(spec) = range_header.strip_prefix("bytes=")
                && let Some((start_s, end_s)) = spec.split_once('-')
            {
                let (start, end) = if start_s.is_empty() {
                    let suffix: usize = end_s.parse().unwrap_or(total).min(total);
                    (total.saturating_sub(suffix), total.saturating_sub(1))
                } else {
                    let s: usize = start_s.parse().unwrap_or(0);
                    let e: usize = end_s
                        .parse()
                        .unwrap_or_else(|_| total.saturating_sub(1))
                        .min(total.saturating_sub(1));
                    (s, e)
                };
                if start <= end && end < total {
                    return ResponseTemplate::new(206)
                        .insert_header("content-range", format!("bytes {start}-{end}/{total}"))
                        .set_body_bytes(bytes[start..=end].to_vec());
                }
            }
            ResponseTemplate::new(200)
                .insert_header("accept-ranges", "bytes")
                .set_body_bytes(bytes.clone())
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn candidate_evaluation_handles_update_confirm_and_ownership_downgrade() {
        let pack_bytes = minimal_mrpack_bytes();
        let pack_sha512 = sha512_hex_bytes(&pack_bytes);
        let pack_sha1 = sha1_hex_bytes(&pack_bytes);

        async fn setup_case(
            team: &str,
            v2_uploader: &str,
            pack_bytes: &[u8],
            pack_sha1: &str,
            pack_sha512: &str,
        ) -> (MockServer, tempfile::TempDir, std::path::PathBuf, Petalfall) {
            let server = MockServer::start().await;
            let pack_url = format!("{}/pack.mrpack", server.uri());
            Mock::given(method("HEAD"))
                .and(path("/pack.mrpack"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .insert_header("accept-ranges", "bytes")
                        .insert_header("content-length", pack_bytes.len().to_string()),
                )
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/pack.mrpack"))
                .respond_with(range_responder(pack_bytes.to_vec()))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/version/v2"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "id": "v2",
                    "project_id": PROJECT,
                    "name": "Petal Pack v2",
                    "version_number": "2.0.0",
                    "version_type": "release",
                    "status": "listed",
                    "author_id": v2_uploader,
                    "date_published": "2026-01-10T00:00:00Z",
                    "game_versions": ["1.20.1"],
                    "loaders": ["fabric"],
                    "files": [{
                        "hashes": { "sha1": pack_sha1, "sha512": pack_sha512 },
                        "url": pack_url,
                        "filename": "pack-2.0.0.mrpack",
                        "primary": true,
                        "size": pack_bytes.len()
                    }]
                })))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path(format!("/project/{PROJECT}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "id": PROJECT,
                    "slug": "petal-pack",
                    "title": "Petal Pack",
                    "description": "",
                    "project_type": "modpack",
                    "team": team,
                    "downloads": 5000
                })))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path(format!("/project/{PROJECT}/version")))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                    {
                        "id": "v1",
                        "project_id": PROJECT,
                        "name": "Petal Pack v1",
                        "version_number": "1.0.0",
                        "version_type": "release",
                        "status": "listed",
                        "author_id": "author-1",
                        "date_published": "2026-01-01T00:00:00Z",
                        "game_versions": ["1.20.1"],
                        "loaders": ["fabric"],
                        "files": []
                    },
                    {
                        "id": "v2",
                        "project_id": PROJECT,
                        "name": "Petal Pack v2",
                        "version_number": "2.0.0",
                        "version_type": "release",
                        "status": "listed",
                        "author_id": v2_uploader,
                        "date_published": "2026-01-10T00:00:00Z",
                        "game_versions": ["1.20.1"],
                        "loaders": ["fabric"],
                        "files": []
                    }
                ])))
                .mount(&server)
                .await;

            let tmp = tempfile::tempdir().unwrap();
            let dir = put_instance(
                tmp.path(),
                INSTANCE,
                Some(&modrinth_pack("v1")),
                Some(auto_subscription(false)),
            )
            .await;
            let ledger = SyncState {
                format: SYNC_STATE_FORMAT,
                established: Lenient::Known(Established::Import),
                established_at: 1_760_000_000_000,
                pack: PackRecord {
                    platform: Some(Platform::Modrinth),
                    project_id: Some(PROJECT.into()),
                    version: Some(VersionRef {
                        version_id: "v1".into(),
                        version_number: Some("1.0.0".into()),
                        name: None,
                        published_at: Some("2026-01-01T00:00:00Z".into()),
                    }),
                    sha512: Some("00".repeat(64)),
                    size: Some(128),
                    hash_source: Lenient::Known(HashSource::Computed),
                    minecraft: "1.20.1".into(),
                    loader: Some(PackLoader {
                        kind: PackLoaderKind::Fabric,
                        version: "0.15.11".into(),
                    }),
                    extra: Default::default(),
                },
                files: Vec::new(),
                extra: Default::default(),
            };
            save_state(&dir, &ledger).await.unwrap();

            let config = PetalfallConfig {
                isolation_policy: petalfall_instance::IsolationPolicy::All,
                ..PetalfallConfig::default()
            };
            let petalfall =
                Petalfall::for_test(config, tmp.path().join("data"), tmp.path().to_path_buf())
                    .with_modrinth_base(server.uri())
                    .with_curseforge_base(server.uri());
            (server, tmp, dir, petalfall)
        }

        let switches = SwitchState::default();
        let cached = LatestOutcome::Checked {
            newer: Some(candidate_brief("v2", "2026-01-10T00:00:00Z")),
            other_line: None,
            current_listed: true,
            content_changed: false,
        };

        // 1. 归属未变、无新上传者、无确认理由 -> Update。
        {
            let (_server, _tmp, _dir, petalfall) = setup_case(
                "team-old",
                "author-1",
                &pack_bytes,
                &pack_sha1,
                &pack_sha512,
            )
            .await;
            let res = petalfall
                .pack_gate_with_budgets(
                    INSTANCE,
                    GateMode::Full,
                    GateInputs {
                        revocations: None,
                        switches: &switches,
                        cached_latest: Some(&cached),
                        platform_unreachable: false,
                    },
                    Duration::from_secs(2),
                    Duration::from_secs(5),
                    NOW_MS,
                )
                .await
                .unwrap();
            assert!(
                matches!(
                    res.verdict,
                    PackGateVerdict::Update {
                        ref version_id,
                        ref version_label,
                        ref plan_digest,
                        ..
                    } if version_id == "v2" && version_label == "v2-num" && !plan_digest.is_empty()
                ),
                "{:?}",
                res.verdict
            );
        }

        // 2. 新上传者信号 -> Confirm，且 reasons 中含 NewUploader。
        {
            let (_server, _tmp, _dir, petalfall) = setup_case(
                "team-old",
                "author-new",
                &pack_bytes,
                &pack_sha1,
                &pack_sha512,
            )
            .await;
            let res = petalfall
                .pack_gate_with_budgets(
                    INSTANCE,
                    GateMode::Full,
                    GateInputs {
                        revocations: None,
                        switches: &switches,
                        cached_latest: Some(&cached),
                        platform_unreachable: false,
                    },
                    Duration::from_secs(2),
                    Duration::from_secs(5),
                    NOW_MS,
                )
                .await
                .unwrap();
            assert!(
                matches!(
                    res.verdict,
                    PackGateVerdict::Confirm {
                        ref version_id,
                        ref reasons,
                        ..
                    } if version_id == "v2"
                        && reasons.contains(&ConfirmReason::NewUploader {
                            uploader_id: "author-new".into(),
                        })
                ),
                "{:?}",
                res.verdict
            );
        }

        // 3. 归属变化 -> 降回 Prompt、写入 TeamChanged 暂停并返回 Proceed(OwnershipChanged)。
        {
            let (_server, _tmp, dir, petalfall) = setup_case(
                "team-new",
                "author-1",
                &pack_bytes,
                &pack_sha1,
                &pack_sha512,
            )
            .await;
            let res = petalfall
                .pack_gate_with_budgets(
                    INSTANCE,
                    GateMode::Full,
                    GateInputs {
                        revocations: None,
                        switches: &switches,
                        cached_latest: Some(&cached),
                        platform_unreachable: false,
                    },
                    Duration::from_secs(2),
                    Duration::from_secs(5),
                    NOW_MS,
                )
                .await
                .unwrap();
            assert_eq!(
                res.verdict,
                PackGateVerdict::Proceed {
                    notice: Some(PackGateNotice::OwnershipChanged),
                    signed: None,
                }
            );
            let sub = load_subscription(&dir).await.unwrap().unwrap();
            assert_eq!(sub.level, Lenient::Known(FollowLevel::Prompt));
            assert_eq!(
                sub.paused.map(|p| p.reason),
                Some(Lenient::Known(PauseReason::TeamChanged))
            );
            assert_eq!(sub.launched_version_id.as_deref(), Some("v1"));
        }
    }

    // ---------------------------------------------------------------- 自托管签名整合包门禁测试

    const SIGNED_PASS: &str = "signed-gate-pass";

    fn signed_keypair() -> petalfall_base::minisign::GeneratedKey {
        petalfall_base::minisign::generate_key(SIGNED_PASS).unwrap()
    }

    fn sign_raw_manifest(
        key: &petalfall_base::minisign::GeneratedKey,
        manifest_url: &reqwest::Url,
        body: &serde_json::Value,
    ) -> (Vec<u8>, String) {
        let bytes = serde_json::to_vec_pretty(body).unwrap();
        let comment =
            match petalfall_modpack::sync_manifest::parse_sync_manifest(&bytes, manifest_url) {
                Ok(parsed) => petalfall_modpack::sync_manifest::trusted_comment_for(&parsed),
                Err(_) => {
                    // 允许测试构造带未知 requires 能力的清单，仍按 4 键可信注释签名。
                    let pack_id = body["pack"]["id"].as_str().unwrap_or("lotus");
                    let epoch = body["release"]["epoch"].as_u64().unwrap_or(1);
                    let serial = body["release"]["serial"].as_u64().unwrap_or(1);
                    format!("format:petalfall-sync\tpack:{pack_id}\tepoch:{epoch}\tserial:{serial}")
                }
            };
        let sig =
            petalfall_base::minisign::sign_detached(&key.secret, SIGNED_PASS, &bytes, &comment)
                .unwrap();
        (bytes, sig)
    }

    async fn put_signed_instance(
        mc: &Path,
        id: &str,
        binding: &crate::pack_signed::SignedBinding,
        seen: Option<&petalfall_modpack::sync_manifest::SignedManifest>,
    ) -> std::path::PathBuf {
        let dir = put_instance(mc, id, None, None).await;
        crate::pack_signed::write_binding(&dir, binding)
            .await
            .unwrap();
        if let Some(seen) = seen {
            crate::pack_signed::write_seen(&dir, seen).await.unwrap();
        }
        dir
    }

    fn signed_binding_at(
        url: &str,
        signer: &SignerKey,
        mode: crate::pack_signed::SignedMode,
    ) -> crate::pack_signed::SignedBinding {
        crate::pack_signed::SignedBinding {
            schema: crate::pack_signed::BINDING_SCHEMA,
            manifest_url: url.to_owned(),
            signer: signer.as_base64().to_owned(),
            epoch: 1,
            next_key: None,
            backup_keys: Vec::new(),
            mode,
            groups: Vec::new(),
            known_groups: Vec::new(),
            confirmed_hosts: Vec::new(),
            allow_lan: true,
            paused: false,
            applied: Some(petalfall_modpack::sync_manifest::ReleaseStamp {
                epoch: 1,
                serial: 1,
            }),
            recommended_memory_mb: None,
            java_major: None,
            subscribed_at: 1_767_225_600,
        }
    }

    #[test]
    fn signed_check_dto_serializes_exact_frontend_contract() {
        let key = signed_keypair();
        let verdict = PackGateVerdict::Confirm {
            version_id: "signed-1-5".into(),
            version_label: "1.5.0".into(),
            plan_digest: "abcd".into(),
            reasons: Vec::new(),
            summary: PlanSummary::default(),
            signed: Some(SignedCheck {
                confirm: vec![
                    SignedConfirmReason::NewHosts {
                        hosts: vec![SignedHostInfo {
                            host: "192.168.1.20".into(),
                            encrypted: false,
                            lan: true,
                            role: SignedHostRole::Files,
                        }],
                    },
                    SignedConfirmReason::GameChanged {
                        from: SignedGameLine {
                            minecraft: "1.20.1".into(),
                            loader: Some("Fabric 0.15.11".into()),
                        },
                        to: SignedGameLine {
                            minecraft: "1.21.1".into(),
                            loader: Some("NeoForge 21.1.70".into()),
                        },
                    },
                    SignedConfirmReason::AskMode {
                        serial: 5,
                        version: Some("1.5.0".into()),
                    },
                ],
                block: None,
                notices: vec![
                    SignedNotice::Unreachable {
                        serial: Some(4),
                        ask: true,
                    },
                    SignedNotice::Expired {
                        valid_until: "2026-11-01T00:00:00Z".into(),
                    },
                    SignedNotice::Retired,
                    SignedNotice::Moved {
                        to: "https://new.example.org/manifest.json".into(),
                    },
                    SignedNotice::SignerRotated {
                        signer: SignerInfo::from_key(&key.public),
                    },
                    SignedNotice::NewGroups {
                        groups: vec![SignedGroupInfo {
                            id: "opt".into(),
                            name: "附加".into(),
                            summary: None,
                            default: false,
                            files: 2,
                            bytes: 512,
                        }],
                    },
                ],
            }),
        };
        let value = serde_json::to_value(&verdict).unwrap();
        assert_eq!(value["kind"], "confirm");
        assert_eq!(value["signed"]["block"], serde_json::Value::Null);
        assert_eq!(value["signed"]["confirm"][0]["kind"], "new_hosts");
        assert_eq!(value["signed"]["confirm"][0]["hosts"][0]["role"], "files");
        assert_eq!(
            value["signed"]["confirm"][0]["hosts"][0]["encrypted"],
            false
        );
        assert_eq!(value["signed"]["confirm"][0]["hosts"][0]["lan"], true);
        assert_eq!(value["signed"]["confirm"][1]["kind"], "game_changed");
        assert_eq!(value["signed"]["confirm"][2]["kind"], "ask_mode");
        assert_eq!(value["signed"]["notices"][0]["kind"], "unreachable");
        assert_eq!(value["signed"]["notices"][0]["ask"], true);
        assert_eq!(value["signed"]["notices"][1]["kind"], "expired");
        assert_eq!(value["signed"]["notices"][2]["kind"], "retired");
        assert_eq!(value["signed"]["notices"][3]["kind"], "moved");
        assert_eq!(value["signed"]["notices"][4]["kind"], "signer_rotated");
        assert_eq!(value["signed"]["notices"][5]["kind"], "new_groups");
    }

    async fn mount_signed(server: &MockServer, bytes: Vec<u8>, sig: String) {
        server.reset().await;
        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/manifest.json.minisig"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sig))
            .mount(server)
            .await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn signed_gate_handles_revoked_offline_expired_retired_moved_and_rotation() {
        let switches = SwitchState::default();
        let key = signed_keypair();
        let backup = signed_keypair();
        let stranger = signed_keypair();

        // 1. 签名者被吊销 -> LocalOnly 与 Full 均强制 Blocked 且 can_roll_back = false。
        {
            let tmp = tempfile::tempdir().unwrap();
            let binding = signed_binding_at(
                "http://127.0.0.1:9/manifest.json",
                &key.public,
                crate::pack_signed::SignedMode::Auto,
            );
            put_signed_instance(tmp.path(), INSTANCE, &binding, None).await;
            let mut petalfall = facade(tmp.path(), "http://127.0.0.1:9");
            petalfall.set_isolation_policy(petalfall_instance::IsolationPolicy::All);
            let revoked_list = RevocationList {
                serial: 1,
                issued_at: "2026-12-20T00:00:00Z".into(),
                projects: Vec::new(),
                versions: Vec::new(),
                hashes: Vec::new(),
                signer_keys: vec![key.public.clone()],
                switches: Vec::new(),
            };
            let res = petalfall
                .pack_gate_with_budgets(
                    INSTANCE,
                    GateMode::LocalOnly,
                    GateInputs {
                        revocations: Some(&revoked_list),
                        switches: &switches,
                        cached_latest: None,
                        platform_unreachable: false,
                    },
                    Duration::from_secs(2),
                    Duration::from_secs(2),
                    NOW_MS,
                )
                .await
                .unwrap();
            assert_eq!(
                res.verdict,
                PackGateVerdict::Blocked {
                    cause: BlockCause::RevokedProject,
                    can_roll_back: false,
                    signed: Some(SignedCheck {
                        confirm: Vec::new(),
                        block: Some(SignedBlock::SignerRevoked),
                        notices: Vec::new(),
                    }),
                }
            );
        }

        // 2. 离线时 offline: "ask" 与 "launch" 分别产出 Confirm(unreachable ask=true) 与 Proceed(unreachable ask=false)。
        for (offline, expect_ask) in [("launch", false), ("ask", true)] {
            let tmp = tempfile::tempdir().unwrap();
            let url = reqwest::Url::parse("http://127.0.0.1:9/manifest.json").unwrap();
            let binding = signed_binding_at(
                url.as_str(),
                &key.public,
                crate::pack_signed::SignedMode::Auto,
            );
            let (raw, sig) = sign_raw_manifest(
                &key,
                &url,
                &json!({
                    "format": "petalfall-sync",
                    "requires": ["sync@1"],
                    "pack": { "id": "lotus", "name": "Lotus" },
                    "release": { "epoch": 1, "serial": 1, "version": "1.0.0" },
                    "game": { "minecraft": "1.20.1" },
                    "offline": offline,
                    "files": []
                }),
            );
            let seen = petalfall_modpack::sync_manifest::open_signed_manifest(
                &raw,
                &sig,
                &key.public,
                &url,
            )
            .unwrap();
            put_signed_instance(tmp.path(), INSTANCE, &binding, Some(&seen)).await;
            let mut petalfall = facade(tmp.path(), "http://127.0.0.1:9");
            petalfall.set_isolation_policy(petalfall_instance::IsolationPolicy::All);

            let res = petalfall
                .pack_gate_with_budgets(
                    INSTANCE,
                    GateMode::Full,
                    GateInputs {
                        revocations: None,
                        switches: &switches,
                        cached_latest: None,
                        platform_unreachable: false,
                    },
                    Duration::from_millis(500),
                    Duration::from_secs(2),
                    NOW_MS,
                )
                .await
                .unwrap();
            if expect_ask {
                assert!(matches!(
                    res.verdict,
                    PackGateVerdict::Confirm {
                        signed: Some(SignedCheck {
                            block: None,
                            ref notices,
                            ..
                        }),
                        ..
                    } if notices == &[SignedNotice::Unreachable { serial: Some(1), ask: true }]
                ));
            } else {
                assert_eq!(
                    res.verdict,
                    PackGateVerdict::Proceed {
                        notice: None,
                        signed: Some(SignedCheck {
                            confirm: Vec::new(),
                            block: None,
                            notices: vec![SignedNotice::Unreachable {
                                serial: Some(1),
                                ask: false,
                            }],
                        }),
                    }
                );
            }
        }

        // 3. 过期、停服、未背书签名者、需要更新应用、迁址与背书换钥。
        let server = MockServer::start().await;
        let url = reqwest::Url::parse(&format!("{}/manifest.json", server.uri())).unwrap();

        // 3a. 过期清单 -> Proceed(Expired)，不应用变更。
        {
            let tmp = tempfile::tempdir().unwrap();
            let binding = signed_binding_at(
                url.as_str(),
                &key.public,
                crate::pack_signed::SignedMode::Auto,
            );
            put_signed_instance(tmp.path(), INSTANCE, &binding, None).await;
            let mut petalfall = facade(tmp.path(), &server.uri());
            petalfall.set_isolation_policy(petalfall_instance::IsolationPolicy::All);

            let (raw, sig) = sign_raw_manifest(
                &key,
                &url,
                &json!({
                    "format": "petalfall-sync",
                    "requires": ["sync@1"],
                    "pack": { "id": "lotus", "name": "Lotus" },
                    "release": {
                        "epoch": 1,
                        "serial": 2,
                        "valid_until": "2026-01-01T00:00:00Z"
                    },
                    "game": { "minecraft": "1.20.1" },
                    "files": []
                }),
            );
            mount_signed(&server, raw, sig).await;

            let res = petalfall
                .pack_gate_with_budgets(
                    INSTANCE,
                    GateMode::Full,
                    GateInputs {
                        revocations: None,
                        switches: &switches,
                        cached_latest: None,
                        platform_unreachable: false,
                    },
                    Duration::from_secs(2),
                    Duration::from_secs(2),
                    NOW_MS,
                )
                .await
                .unwrap();
            assert!(matches!(
                res.verdict,
                PackGateVerdict::Proceed {
                    notice: None,
                    signed: Some(SignedCheck {
                        block: None,
                        ref notices,
                        ..
                    }),
                } if matches!(notices.as_slice(), [SignedNotice::Expired { .. }])
            ));
        }

        // 3b. 停服 -> Proceed(Retired)。
        {
            let tmp = tempfile::tempdir().unwrap();
            let binding = signed_binding_at(
                url.as_str(),
                &key.public,
                crate::pack_signed::SignedMode::Auto,
            );
            put_signed_instance(tmp.path(), INSTANCE, &binding, None).await;
            let mut petalfall = facade(tmp.path(), &server.uri());
            petalfall.set_isolation_policy(petalfall_instance::IsolationPolicy::All);

            let (raw, sig) = sign_raw_manifest(
                &key,
                &url,
                &json!({
                    "format": "petalfall-sync",
                    "requires": ["sync@1"],
                    "pack": { "id": "lotus", "name": "Lotus" },
                    "release": { "epoch": 1, "serial": 2 },
                    "game": { "minecraft": "1.20.1" },
                    "retired": true,
                    "files": []
                }),
            );
            mount_signed(&server, raw, sig).await;

            let res = petalfall
                .pack_gate_with_budgets(
                    INSTANCE,
                    GateMode::Full,
                    GateInputs {
                        revocations: None,
                        switches: &switches,
                        cached_latest: None,
                        platform_unreachable: false,
                    },
                    Duration::from_secs(2),
                    Duration::from_secs(2),
                    NOW_MS,
                )
                .await
                .unwrap();
            assert_eq!(
                res.verdict,
                PackGateVerdict::Proceed {
                    notice: None,
                    signed: Some(SignedCheck {
                        confirm: Vec::new(),
                        block: None,
                        notices: vec![SignedNotice::Retired],
                    }),
                }
            );
        }

        // 3c. 未背书新钥 -> Confirm(block: UnknownSigner)。
        {
            let tmp = tempfile::tempdir().unwrap();
            let binding = signed_binding_at(
                url.as_str(),
                &key.public,
                crate::pack_signed::SignedMode::Auto,
            );
            put_signed_instance(tmp.path(), INSTANCE, &binding, None).await;
            let mut petalfall = facade(tmp.path(), &server.uri());
            petalfall.set_isolation_policy(petalfall_instance::IsolationPolicy::All);

            let (raw, sig) = sign_raw_manifest(
                &stranger,
                &url,
                &json!({
                    "format": "petalfall-sync",
                    "requires": ["sync@1"],
                    "pack": { "id": "lotus", "name": "Lotus" },
                    "release": { "epoch": 1, "serial": 2 },
                    "game": { "minecraft": "1.20.1" },
                    "files": []
                }),
            );
            mount_signed(&server, raw, sig).await;

            let res = petalfall
                .pack_gate_with_budgets(
                    INSTANCE,
                    GateMode::Full,
                    GateInputs {
                        revocations: None,
                        switches: &switches,
                        cached_latest: None,
                        platform_unreachable: false,
                    },
                    Duration::from_secs(2),
                    Duration::from_secs(2),
                    NOW_MS,
                )
                .await
                .unwrap();
            assert!(matches!(
                res.verdict,
                PackGateVerdict::Confirm {
                    signed: Some(SignedCheck {
                        block: Some(SignedBlock::UnknownSigner { .. }),
                        ..
                    }),
                    ..
                }
            ));
        }

        // 3d. 未知能力 requires -> Confirm(block: NeedsNewerLauncher)。
        {
            let tmp = tempfile::tempdir().unwrap();
            let binding = signed_binding_at(
                url.as_str(),
                &key.public,
                crate::pack_signed::SignedMode::Auto,
            );
            put_signed_instance(tmp.path(), INSTANCE, &binding, None).await;
            let mut petalfall = facade(tmp.path(), &server.uri());
            petalfall.set_isolation_policy(petalfall_instance::IsolationPolicy::All);

            let (raw, sig) = sign_raw_manifest(
                &key,
                &url,
                &json!({
                    "format": "petalfall-sync",
                    "requires": ["sync@1", "sync@2"],
                    "pack": { "id": "lotus", "name": "Lotus" },
                    "release": { "epoch": 1, "serial": 2 },
                    "game": { "minecraft": "1.20.1" },
                    "files": []
                }),
            );
            mount_signed(&server, raw, sig).await;

            let res = petalfall
                .pack_gate_with_budgets(
                    INSTANCE,
                    GateMode::Full,
                    GateInputs {
                        revocations: None,
                        switches: &switches,
                        cached_latest: None,
                        platform_unreachable: false,
                    },
                    Duration::from_secs(2),
                    Duration::from_secs(2),
                    NOW_MS,
                )
                .await
                .unwrap();
            assert!(matches!(
                res.verdict,
                PackGateVerdict::Confirm {
                    signed: Some(SignedCheck {
                        block: Some(SignedBlock::NeedsNewerLauncher { ref capabilities }),
                        ..
                    }),
                    ..
                } if capabilities == &vec!["sync@2".to_owned()]
            ));
        }

        // 3e. moved_to 触发新主机确认 + Moved 提示；背书换钥触发 Update + SignerRotated 提示。
        {
            let tmp = tempfile::tempdir().unwrap();
            let mut binding = signed_binding_at(
                url.as_str(),
                &key.public,
                crate::pack_signed::SignedMode::Auto,
            );
            binding.backup_keys = vec![backup.public.as_base64().to_owned()];
            let dir = put_signed_instance(tmp.path(), INSTANCE, &binding, None).await;
            let mut petalfall = facade(tmp.path(), &server.uri());
            petalfall.set_isolation_policy(petalfall_instance::IsolationPolicy::All);

            let (raw, sig) = sign_raw_manifest(
                &backup,
                &url,
                &json!({
                    "format": "petalfall-sync",
                    "requires": ["sync@1"],
                    "pack": { "id": "lotus", "name": "Lotus" },
                    "release": { "epoch": 2, "serial": 1, "version": "2.0.0" },
                    "game": { "minecraft": "1.20.1" },
                    "moved_to": "https://new.lotus.example.org/manifest.json",
                    "files": []
                }),
            );
            mount_signed(&server, raw, sig).await;

            let res = petalfall
                .pack_gate_with_budgets(
                    INSTANCE,
                    GateMode::Full,
                    GateInputs {
                        revocations: None,
                        switches: &switches,
                        cached_latest: None,
                        platform_unreachable: false,
                    },
                    Duration::from_secs(2),
                    Duration::from_secs(2),
                    NOW_MS,
                )
                .await
                .unwrap();
            match res.verdict {
                PackGateVerdict::Confirm {
                    version_id,
                    plan_digest,
                    signed: Some(check),
                    ..
                } => {
                    assert_eq!(version_id, "signed-2-1");
                    assert!(!plan_digest.is_empty());
                    assert!(check.confirm.iter().any(|r| matches!(
                        r,
                        SignedConfirmReason::NewHosts { hosts }
                            if hosts.iter().any(|h| h.host == "new.lotus.example.org" && h.role == SignedHostRole::Manifest)
                    )));
                    assert!(check.notices.iter().any(|n| matches!(
                        n,
                        SignedNotice::Moved { to } if to == "https://new.lotus.example.org/manifest.json"
                    )));
                    assert!(check.notices.iter().any(|n| matches!(
                        n,
                        SignedNotice::SignerRotated { signer } if signer.key == backup.public.as_base64()
                    )));
                }
                other => panic!("期望 Confirm（迁址新主机 + 换钥提示），实际为 {other:?}"),
            }
            // 绑定已切换至新签名者与纪元 2（未确认应用前 manifest_url 尚保持原值）。
            let stored = crate::pack_signed::read_binding(&dir)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(stored.signer, backup.public.as_base64());
            assert_eq!(stored.epoch, 2);
            assert_eq!(stored.manifest_url, url.as_str());
        }
    }

    #[tokio::test]
    async fn signed_gate_blocks_revoked_installed_file_in_local_only_and_skips_revoked_plan_target()
    {
        let server = MockServer::start().await;
        let url = reqwest::Url::parse(&format!("{}/manifest.json", server.uri())).unwrap();
        let key = petalfall_base::minisign::generate_key(SIGNED_PASS).unwrap();
        let switches = SwitchState::default();
        let bad_sha1 = "1111111111111111111111111111111111111111";
        let kept_away_sha1 = "2222222222222222222222222222222222222222";
        let bad_sha256 = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let file_revocations = RevocationList {
            serial: 7,
            issued_at: "2026-06-01T00:00:00Z".into(),
            projects: Vec::new(),
            versions: Vec::new(),
            hashes: vec![crate::revocation::RevokedHash {
                sha1: Some(bad_sha1.into()),
                sha512: None,
            }],
            signer_keys: Vec::new(),
            switches: Vec::new(),
        };

        // 1. 本机账本已安装命中吊销列表的文件 -> LocalOnly 与 Full 均直接阻断启动（RevokedFile）。
        {
            let tmp = tempfile::tempdir().unwrap();
            let binding = signed_binding_at(
                url.as_str(),
                &key.public,
                crate::pack_signed::SignedMode::Auto,
            );
            let dir = put_signed_instance(tmp.path(), INSTANCE, &binding, None).await;
            let state = SyncState {
                format: crate::pack_sync::store::SYNC_STATE_FORMAT,
                established: Lenient::Known(Established::Import),
                established_at: NOW_MS,
                pack: PackRecord {
                    platform: None,
                    project_id: None,
                    version: Some(VersionRef {
                        version_id: "signed-1-1".into(),
                        version_number: Some("1.0.0".into()),
                        name: Some("Lotus".into()),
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
                    LedgerFile {
                        path: "mods/kept-away.jar".into(),
                        origin: Lenient::Known(FileOrigin::Remote),
                        policy: Lenient::Known(FilePolicy::Managed),
                        pack: Checksum::sha256(bad_sha256),
                        pack_size: 10,
                        written: Checksum::sha256(bad_sha256),
                        size: 10,
                        mtime_ms: None,
                        sha512: None,
                        sha1: Some(kept_away_sha1.into()),
                        provenance: Lenient::Known(Provenance::Bundled),
                        project_id: None,
                        version_id: None,
                        from_version: Some("signed-1-1".into()),
                        kept_away: true,
                        extra: Default::default(),
                    },
                    LedgerFile {
                        path: "mods/bad.jar".into(),
                        origin: Lenient::Known(FileOrigin::Remote),
                        policy: Lenient::Known(FilePolicy::Managed),
                        pack: Checksum::sha256(bad_sha256),
                        pack_size: 10,
                        written: Checksum::sha256(bad_sha256),
                        size: 10,
                        mtime_ms: None,
                        sha512: None,
                        sha1: Some(bad_sha1.into()),
                        provenance: Lenient::Known(Provenance::Bundled),
                        project_id: None,
                        version_id: None,
                        from_version: Some("signed-1-1".into()),
                        kept_away: false,
                        extra: Default::default(),
                    },
                ],
                extra: Default::default(),
            };
            crate::pack_sync::store::save_state(&dir, &state)
                .await
                .unwrap();

            let mut petalfall = facade(tmp.path(), &server.uri());
            petalfall.set_isolation_policy(petalfall_instance::IsolationPolicy::All);
            for mode in [GateMode::LocalOnly, GateMode::Full] {
                let res = petalfall
                    .pack_gate_with_budgets(
                        INSTANCE,
                        mode,
                        GateInputs {
                            revocations: Some(&file_revocations),
                            switches: &switches,
                            cached_latest: None,
                            platform_unreachable: false,
                        },
                        Duration::from_secs(2),
                        Duration::from_secs(2),
                        NOW_MS,
                    )
                    .await
                    .unwrap();
                assert_eq!(
                    res.verdict,
                    PackGateVerdict::Blocked {
                        cause: BlockCause::RevokedFile {
                            path: "mods/bad.jar".into(),
                        },
                        can_roll_back: false,
                        signed: None,
                    }
                );
            }
        }

        // 2. 新版清单引入的新文件命中 list.hashes（通过 FileFetch::Guarded.sha1）-> 计划阶段拦截，不返回 Update。
        {
            let tmp = tempfile::tempdir().unwrap();
            let binding = signed_binding_at(
                url.as_str(),
                &key.public,
                crate::pack_signed::SignedMode::Auto,
            );
            let _dir = put_signed_instance(tmp.path(), INSTANCE, &binding, None).await;
            let mut petalfall = facade(tmp.path(), &server.uri());
            petalfall.set_isolation_policy(petalfall_instance::IsolationPolicy::All);

            let (raw, sig) = sign_raw_manifest(
                &key,
                &url,
                &json!({
                    "format": "petalfall-sync",
                    "requires": ["sync@1"],
                    "pack": { "id": "lotus", "name": "Lotus" },
                    "release": { "epoch": 1, "serial": 2, "version": "1.1.0" },
                    "game": { "minecraft": "1.20.1" },
                    "files_base": format!("{}/files/", server.uri()),
                    "files": [{
                        "path": "mods/evil-new.jar",
                        "sha256": bad_sha256,
                        "sha1": bad_sha1,
                        "size": 100
                    }]
                }),
            );
            mount_signed(&server, raw, sig).await;

            let res = petalfall
                .pack_gate_with_budgets(
                    INSTANCE,
                    GateMode::Full,
                    GateInputs {
                        revocations: Some(&file_revocations),
                        switches: &switches,
                        cached_latest: None,
                        platform_unreachable: false,
                    },
                    Duration::from_secs(2),
                    Duration::from_secs(2),
                    NOW_MS,
                )
                .await
                .unwrap();
            assert!(
                matches!(
                    res.verdict,
                    PackGateVerdict::Proceed {
                        notice: Some(PackGateNotice::NotVerified { .. }),
                        ..
                    }
                ),
                "命中文件级吊销的新版计划不得自动应用，实际为 {:?}",
                res.verdict
            );
        }
    }

    #[tokio::test]
    async fn signed_gate_preserves_concurrent_mode_change_and_does_not_resurrect_unsubscribed_instance()
     {
        struct ConcurrentMutator {
            body: Vec<u8>,
            dir: std::path::PathBuf,
            unsubscribe: bool,
        }

        impl wiremock::Respond for ConcurrentMutator {
            fn respond(&self, _request: &wiremock::Request) -> ResponseTemplate {
                let binding_file = self
                    .dir
                    .join(petalfall_instance::PETALFALL_META_DIR)
                    .join(crate::pack_signed::BINDING_FILE);
                if self.unsubscribe {
                    let _ = std::fs::remove_file(&binding_file);
                } else if let Ok(bytes) = std::fs::read(&binding_file)
                    && let Ok(mut b) =
                        serde_json::from_slice::<crate::pack_signed::SignedBinding>(&bytes)
                {
                    b.mode = crate::pack_signed::SignedMode::Ask;
                    b.groups = vec!["shaders".into()];
                    let _ = std::fs::write(&binding_file, serde_json::to_vec_pretty(&b).unwrap());
                }
                ResponseTemplate::new(200).set_body_bytes(self.body.clone())
            }
        }

        let key = petalfall_base::minisign::generate_key(SIGNED_PASS).unwrap();
        let next = petalfall_base::minisign::generate_key(SIGNED_PASS).unwrap();
        let switches = SwitchState::default();

        // 1. 拉取清单期间实例并发退订 -> 绝不复活 pack-sync-signed.json 或 seen.json。
        {
            let server = MockServer::start().await;
            let url = reqwest::Url::parse(&format!("{}/manifest.json", server.uri())).unwrap();
            let tmp = tempfile::tempdir().unwrap();
            let binding = signed_binding_at(
                url.as_str(),
                &key.public,
                crate::pack_signed::SignedMode::Auto,
            );
            let dir = put_signed_instance(tmp.path(), INSTANCE, &binding, None).await;
            let (raw, sig) = sign_raw_manifest(
                &key,
                &url,
                &json!({
                    "format": "petalfall-sync",
                    "requires": ["sync@1"],
                    "pack": { "id": "lotus", "name": "Lotus" },
                    "release": { "epoch": 1, "serial": 2 },
                    "game": { "minecraft": "1.20.1" },
                    "files": []
                }),
            );
            Mock::given(method("GET"))
                .and(path("/manifest.json"))
                .respond_with(ConcurrentMutator {
                    body: raw,
                    dir: dir.clone(),
                    unsubscribe: true,
                })
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/manifest.json.minisig"))
                .respond_with(ResponseTemplate::new(200).set_body_string(sig))
                .mount(&server)
                .await;

            let mut petalfall = facade(tmp.path(), &server.uri());
            petalfall.set_isolation_policy(petalfall_instance::IsolationPolicy::All);
            let res = petalfall
                .pack_gate_with_budgets(
                    INSTANCE,
                    GateMode::Full,
                    GateInputs {
                        revocations: None,
                        switches: &switches,
                        cached_latest: None,
                        platform_unreachable: false,
                    },
                    Duration::from_secs(2),
                    Duration::from_secs(2),
                    NOW_MS,
                )
                .await
                .unwrap();
            assert!(matches!(res.verdict, PackGateVerdict::Proceed { .. }));
            assert!(
                crate::pack_signed::read_binding(&dir)
                    .await
                    .unwrap()
                    .is_none(),
                "并发退订后门禁绝不能复活 pack-sync-signed.json"
            );
            assert!(
                !dir.join(petalfall_instance::PETALFALL_META_DIR)
                    .join(crate::pack_signed::SIGNED_DIR)
                    .join("seen.json")
                    .exists(),
                "并发退订后门禁绝不能写回 seen.json"
            );
        }

        // 2. 拉取清单期间玩家并发改 mode=Ask 与 groups=["shaders"]，清单触发背书换钥 ->
        //    原地合并仅更新身份字段，完整保留并发改写的 mode 与 groups。
        {
            let server = MockServer::start().await;
            let url = reqwest::Url::parse(&format!("{}/manifest.json", server.uri())).unwrap();
            let tmp = tempfile::tempdir().unwrap();
            let mut binding = signed_binding_at(
                url.as_str(),
                &key.public,
                crate::pack_signed::SignedMode::Auto,
            );
            binding.next_key = Some(next.public.as_base64().to_owned());
            let dir = put_signed_instance(tmp.path(), INSTANCE, &binding, None).await;
            let (raw, sig) = sign_raw_manifest(
                &next,
                &url,
                &json!({
                    "format": "petalfall-sync",
                    "requires": ["sync@1"],
                    "pack": { "id": "lotus", "name": "Lotus" },
                    "release": { "epoch": 2, "serial": 1 },
                    "game": { "minecraft": "1.20.1" },
                    "files": []
                }),
            );
            Mock::given(method("GET"))
                .and(path("/manifest.json"))
                .respond_with(ConcurrentMutator {
                    body: raw,
                    dir: dir.clone(),
                    unsubscribe: false,
                })
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/manifest.json.minisig"))
                .respond_with(ResponseTemplate::new(200).set_body_string(sig))
                .mount(&server)
                .await;

            let mut petalfall = facade(tmp.path(), &server.uri());
            petalfall.set_isolation_policy(petalfall_instance::IsolationPolicy::All);
            let res = petalfall
                .pack_gate_with_budgets(
                    INSTANCE,
                    GateMode::Full,
                    GateInputs {
                        revocations: None,
                        switches: &switches,
                        cached_latest: None,
                        platform_unreachable: false,
                    },
                    Duration::from_secs(2),
                    Duration::from_secs(2),
                    NOW_MS,
                )
                .await
                .unwrap();
            // 保留了并发改写的 mode=Ask，因此结论应为 Confirm(AskMode)。
            assert!(matches!(
                res.verdict,
                PackGateVerdict::Confirm {
                    signed: Some(SignedCheck { ref confirm, .. }),
                    ..
                } if confirm.iter().any(|r| matches!(r, SignedConfirmReason::AskMode { .. }))
            ));
            let stored = crate::pack_signed::read_binding(&dir)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(stored.signer, next.public.as_base64());
            assert_eq!(stored.epoch, 2);
            assert_eq!(stored.mode, crate::pack_signed::SignedMode::Ask);
            assert_eq!(stored.groups, vec!["shaders"]);
        }
    }

    #[tokio::test]
    async fn moved_to_migration_retains_old_host_so_read_seen_offline_ask_keeps_working() {
        let tmp = tempfile::tempdir().unwrap();
        let key = petalfall_base::minisign::generate_key(SIGNED_PASS).unwrap();
        let old_url = reqwest::Url::parse("https://old.lotus.example.org/manifest.json").unwrap();
        let new_url = reqwest::Url::parse("https://new.lotus.example.org/manifest.json").unwrap();
        let (raw, sig) = sign_raw_manifest(
            &key,
            &old_url,
            &json!({
                "format": "petalfall-sync",
                "requires": ["sync@1"],
                "pack": { "id": "lotus", "name": "Lotus" },
                "release": { "epoch": 1, "serial": 3 },
                "game": { "minecraft": "1.20.1" },
                "files_base": "https://old.lotus.example.org/files/",
                "moved_to": new_url.as_str(),
                "offline": "ask",
                "files": []
            }),
        );
        let seen = petalfall_modpack::sync_manifest::open_signed_manifest(
            &raw,
            &sig,
            &key.public,
            &old_url,
        )
        .unwrap();

        // 迁址完成后，binding.manifest_url 已指向不可达新址，old.lotus.example.org 保留在 confirmed_hosts 中。
        let mut binding = signed_binding_at(
            "http://127.0.0.1:9/manifest.json",
            &key.public,
            crate::pack_signed::SignedMode::Auto,
        );
        binding.confirmed_hosts = vec!["old.lotus.example.org".into()];
        binding.applied = Some(petalfall_modpack::sync_manifest::ReleaseStamp {
            epoch: 1,
            serial: 3,
        });
        let _dir = put_signed_instance(tmp.path(), INSTANCE, &binding, Some(&seen)).await;

        let mut petalfall = facade(tmp.path(), "http://127.0.0.1:9");
        petalfall.set_isolation_policy(petalfall_instance::IsolationPolicy::All);
        let res = petalfall
            .pack_gate_with_budgets(
                INSTANCE,
                GateMode::Full,
                GateInputs {
                    revocations: None,
                    switches: &SwitchState::default(),
                    cached_latest: None,
                    platform_unreachable: false,
                },
                Duration::from_millis(500),
                Duration::from_secs(2),
                NOW_MS,
            )
            .await
            .unwrap();
        assert!(
            matches!(
                res.verdict,
                PackGateVerdict::Confirm {
                    signed: Some(SignedCheck { ref notices, .. }),
                    ..
                } if matches!(notices.as_slice(), [SignedNotice::Unreachable { serial: Some(3), ask: true }])
            ),
            "迁址后新址离线应仍保留旧 seen.json 的 offline=ask 策略，实际为 {:?}",
            res.verdict
        );
    }
}
