//! 启动前整合包自动对齐检查：吊销拦截、平台下架处置、自动更新判定与时限兜底。

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use chrono::DateTime;
use petalfall_base::minisign::SignerKey;
use petalfall_base::retry::RetryPolicy;
use petalfall_modplatform::Platform;
use serde::ser::SerializeSeq;
use serde::{Deserialize, Serialize, Serializer};

use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::instance_install::now_millis;
use crate::modpack::{InstanceModpack, read_instance_modpack};
use crate::modpack_follow::{
    LatestOutcome, ModpackVersionBrief, UnreachableReason, same_instance_pack,
};
use crate::pack_signals::{ProjectRef, SignalOutcome};
use crate::pack_sync::backups::{rollback_target, target_visible};
use crate::pack_sync::delist::{record_platform_malware, record_visibility};
use crate::pack_sync::disk;
use crate::pack_sync::model::{
    Binding, ConfirmReason, CurrentVisibility, LineChange, PackLine, PathKey, PlanChoices,
    PlanSummary, PlannedUpdate, RollbackTarget, StagedSet,
};
use crate::pack_sync::policy::{FilePolicy, strip_disabled};
use crate::pack_sync::steps::INSTANCE_JSON_TARGET;
use crate::pack_sync::store::{
    ApplyJournal, AutoConsent, FollowLevel, LedgerFile, Lenient, Pause, PauseReason, Provenance,
    Subscription, SyncState, backup_dir, list_backups, load_state, load_subscription, meta_dir,
    update_subscription,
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
    /// 该平台是否处于「连不上」记忆期内及当时记录的原因。
    pub platform_unreachable: Option<UnreachableReason>,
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
    /// 组内作者不允许第三方分发的 CurseForge 文件数。
    pub restricted_files: u64,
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
    /// 整合包版本没变，只是改选了可选组；两项都是组名。
    GroupsChanged {
        added: Vec<String>,
        removed: Vec<String>,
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
    RestrictedFilesDisabled { count: u64 },
    HttpOnlyDownloads { path: String },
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
    /// 有新版本待应用时，服主为这一版写的更新说明（已过滤）。
    pub update_notes: Option<String>,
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
    /// 本次判定为连不上的平台及原因，供外壳写入记忆期。
    pub unreachable: Option<(Platform, UnreachableReason)>,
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
        self.pack_gate_with_all_budgets(
            instance_id,
            mode,
            inputs,
            GATE_FIRST_BYTE_BUDGET,
            GATE_LATEST_BUDGET,
            GATE_PLAN_BUDGET,
            now_millis(),
        )
        .await
    }

    /// 为后台预取查询平台整合包最新状态（保留下架时的 `latest` 候选与不可达原因，不写 `subscription.json`）。
    pub async fn prefetch_pack_latest(
        &self,
        instance_id: &str,
    ) -> Result<Option<(Platform, LatestOutcome)>> {
        let instance = self.resolve_instance(instance_id).await?;
        let dir = instance.dir.as_path();
        let Some(modpack) = read_instance_modpack(dir).await? else {
            return Ok(None);
        };
        let (Some(platform), Some(project_id), Some(current_id)) = (
            modpack.platform,
            modpack.project_id.as_deref(),
            modpack.version_id.as_deref(),
        ) else {
            return Ok(None);
        };
        let binding = Binding {
            platform,
            project_id: project_id.to_owned(),
        };
        let subscription = load_subscription(dir)
            .await?
            .unwrap_or_else(Subscription::platform_default);
        let ledger = load_state(dir).await?;
        let outcome = self
            .fetch_gate_latest(
                &instance.id,
                &binding,
                current_id,
                &modpack,
                &subscription,
                ledger.as_ref(),
                GATE_FIRST_BYTE_BUDGET,
                GATE_LATEST_BUDGET,
            )
            .await;
        Ok(Some((platform, outcome)))
    }

    /// 记录玩家对当前下架版本的确认并返回到期时刻（Unix 毫秒），确认期绑定到当前下架版本 id。
    pub async fn acknowledge_takedown(&self, instance_id: &str, now_ms: u64) -> Result<u64> {
        let instance = self.resolve_instance(instance_id).await?;
        let current_id = read_instance_modpack(&instance.dir)
            .await?
            .and_then(|modpack| modpack.version_id);
        let until_ms = now_ms.saturating_add(duration_ms(TAKEDOWN_ACK));
        update_subscription(&instance.dir, |subscription| {
            let bound_version = current_id.or_else(|| {
                subscription
                    .delisted
                    .as_ref()
                    .map(|signal| signal.version_id.clone())
            });
            subscription.takedown_ack_until_ms = Some(until_ms);
            subscription.takedown_ack_version_id = bound_version;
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

    #[cfg(test)]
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
        self.pack_gate_with_all_budgets(
            instance_id,
            mode,
            inputs,
            GATE_FIRST_BYTE_BUDGET,
            latest_budget,
            plan_budget,
            now_ms,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn pack_gate_with_all_budgets(
        &self,
        instance_id: &str,
        mode: GateMode,
        inputs: GateInputs<'_>,
        first_byte_budget: Duration,
        latest_budget: Duration,
        plan_budget: Duration,
        now_ms: u64,
    ) -> Result<GateResult> {
        let instance = self.resolve_instance(instance_id).await?;
        let canonical_id = instance.id.as_str();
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
        let takedown_ack_until_ms =
            subscription.takedown_ack_until_ms.filter(|_| {
                match subscription.takedown_ack_version_id.as_deref() {
                    Some(ack_version) => current_id == Some(ack_version),
                    None => true,
                }
            });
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
            takedown_ack_until_ms,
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
                        inputs.platform_unreachable.is_some(),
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
                if let Some(LatestOutcome::PlatformMalware { version_id }) = inputs.cached_latest {
                    if let Some(current_id_str) = current_id
                        && same_instance_pack(
                            dir,
                            canonical_id,
                            platform,
                            project_id,
                            current_id_str,
                        )
                        .await?
                    {
                        record_platform_malware(dir, version_id).await?;
                    }
                    let can_roll_back = self
                        .can_roll_back_for(
                            dir,
                            &binding,
                            current_id,
                            mode,
                            inputs.revocations,
                            inputs.platform_unreachable.is_some(),
                            latest_budget,
                        )
                        .await;
                    return Ok(GateResult {
                        verdict: PackGateVerdict::Blocked {
                            cause: BlockCause::PlatformMalware,
                            can_roll_back,
                            signed: None,
                        },
                        fresh_latest: None,
                        unreachable: None,
                    });
                }
                let mut fresh_latest = None;
                let mut unreachable = None;
                let published = current_published_at(ledger.as_ref(), &subscription);
                let latest = match inputs.cached_latest {
                    Some(LatestOutcome::Withdrawn { latest, .. }) => select_unrevoked_latest(
                        latest.as_ref(),
                        &binding,
                        inputs.revocations,
                        published,
                    ),
                    _ if mode == GateMode::Full
                        && inputs.platform_unreachable.is_none()
                        && !inputs.switches.stopped_sources.contains(&platform) =>
                    {
                        if let Some(current_id_str) = current_id {
                            let outcome = self
                                .fetch_gate_latest(
                                    canonical_id,
                                    &binding,
                                    current_id_str,
                                    &modpack,
                                    &subscription,
                                    ledger.as_ref(),
                                    first_byte_budget,
                                    latest_budget,
                                )
                                .await;
                            match &outcome {
                                LatestOutcome::Withdrawn { latest, .. } => {
                                    let choice = select_unrevoked_latest(
                                        latest.as_ref(),
                                        &binding,
                                        inputs.revocations,
                                        published,
                                    );
                                    fresh_latest = Some(outcome);
                                    choice
                                }
                                LatestOutcome::Checked { newer, .. } => {
                                    let choice = select_unrevoked_latest(
                                        newer.as_ref(),
                                        &binding,
                                        inputs.revocations,
                                        published,
                                    );
                                    fresh_latest = Some(outcome);
                                    choice
                                }
                                LatestOutcome::PlatformMalware { version_id } => {
                                    if same_instance_pack(
                                        dir,
                                        canonical_id,
                                        platform,
                                        project_id,
                                        current_id_str,
                                    )
                                    .await?
                                    {
                                        record_platform_malware(dir, version_id).await?;
                                    }
                                    let can_roll_back = self
                                        .can_roll_back_for(
                                            dir,
                                            &binding,
                                            current_id,
                                            mode,
                                            inputs.revocations,
                                            inputs.platform_unreachable.is_some(),
                                            latest_budget,
                                        )
                                        .await;
                                    return Ok(GateResult {
                                        verdict: PackGateVerdict::Blocked {
                                            cause: BlockCause::PlatformMalware,
                                            can_roll_back,
                                            signed: None,
                                        },
                                        fresh_latest: Some(outcome),
                                        unreachable: None,
                                    });
                                }
                                LatestOutcome::Unreachable { reason } => {
                                    unreachable = Some((platform, *reason));
                                    None
                                }
                            }
                        } else {
                            None
                        }
                    }
                    _ => None,
                };
                let can_roll_back = self
                    .can_roll_back_for(
                        dir,
                        &binding,
                        current_id,
                        mode,
                        inputs.revocations,
                        inputs.platform_unreachable.is_some() || unreachable.is_some(),
                        latest_budget,
                    )
                    .await;
                return Ok(GateResult {
                    verdict: PackGateVerdict::Takedown {
                        version_label,
                        launched_with_it,
                        can_roll_back,
                        latest,
                        signed: None,
                    },
                    fresh_latest,
                    unreachable,
                });
            }
            LocalDecision::Proceed { notice } => {
                if matches!(notice, Some(PackGateNotice::TakedownAcknowledged { .. }))
                    && let Some(LatestOutcome::PlatformMalware { version_id }) =
                        inputs.cached_latest
                {
                    if let Some(current_id_str) = current_id
                        && same_instance_pack(
                            dir,
                            canonical_id,
                            platform,
                            project_id,
                            current_id_str,
                        )
                        .await?
                    {
                        record_platform_malware(dir, version_id).await?;
                    }
                    let can_roll_back = self
                        .can_roll_back_for(
                            dir,
                            &binding,
                            current_id,
                            mode,
                            inputs.revocations,
                            inputs.platform_unreachable.is_some(),
                            latest_budget,
                        )
                        .await;
                    return Ok(GateResult {
                        verdict: PackGateVerdict::Blocked {
                            cause: BlockCause::PlatformMalware,
                            can_roll_back,
                            signed: None,
                        },
                        fresh_latest: None,
                        unreachable: None,
                    });
                }
                record_launched_version(dir, canonical_id, &binding, current_id, &subscription)
                    .await?;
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
        } else if let Some(reason) = inputs.platform_unreachable {
            record_launched_version(dir, canonical_id, &binding, current_id, &subscription).await?;
            return Ok(GateResult {
                verdict: PackGateVerdict::Proceed {
                    notice: Some(PackGateNotice::Unreachable {
                        platform,
                        reason,
                        version_label,
                    }),
                    signed: None,
                },
                fresh_latest: None,
                unreachable: None,
            });
        } else {
            let outcome = self
                .fetch_gate_latest(
                    canonical_id,
                    &binding,
                    current_id_str,
                    &modpack,
                    &subscription,
                    ledger.as_ref(),
                    first_byte_budget,
                    latest_budget,
                )
                .await;
            let cacheable = if matches!(outcome, LatestOutcome::Unreachable { .. }) {
                None
            } else {
                Some(outcome.clone())
            };
            (outcome, cacheable, true)
        };

        match outcome {
            LatestOutcome::Unreachable { reason } => {
                record_launched_version(dir, canonical_id, &binding, current_id, &subscription)
                    .await?;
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
                    unreachable: live_fetch.then_some((platform, reason)),
                })
            }
            LatestOutcome::PlatformMalware { version_id } => {
                if same_instance_pack(dir, canonical_id, platform, project_id, current_id_str)
                    .await?
                {
                    record_platform_malware(dir, &version_id).await?;
                }
                let can_roll_back = self
                    .can_roll_back_for(
                        dir,
                        &binding,
                        current_id,
                        mode,
                        inputs.revocations,
                        inputs.platform_unreachable.is_some(),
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
                if same_instance_pack(dir, canonical_id, platform, project_id, current_id_str)
                    .await?
                {
                    record_visibility(dir, current_id_str, visibility, now_ms).await?;
                }
                let can_roll_back = self
                    .can_roll_back_for(
                        dir,
                        &binding,
                        current_id,
                        mode,
                        inputs.revocations,
                        inputs.platform_unreachable.is_some(),
                        latest_budget,
                    )
                    .await;
                let latest_choice = select_unrevoked_latest(
                    latest.as_ref(),
                    &binding,
                    inputs.revocations,
                    current_published_at(ledger.as_ref(), &subscription),
                );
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
                    record_launched_version(dir, canonical_id, &binding, current_id, &subscription)
                        .await?;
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
                            canonical_id,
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
                            canonical_id,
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
                                instance = canonical_id,
                                error = %err,
                                "受管文件缺失但重算当前版本计划失败，按未能核对放行"
                            );
                            record_launched_version(
                                dir,
                                canonical_id,
                                &binding,
                                current_id,
                                &subscription,
                            )
                            .await?;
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
                                instance = canonical_id,
                                "受管文件缺失但重算当前版本计划超时，按未能核对放行"
                            );
                            record_launched_version(
                                dir,
                                canonical_id,
                                &binding,
                                current_id,
                                &subscription,
                            )
                            .await?;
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
                    if inputs.revocations.is_some_and(|list| {
                        find_revoked_ledger_file(list, &planned.plan.ledger_after).is_some()
                    }) {
                        record_launched_version(
                            dir,
                            canonical_id,
                            &binding,
                            current_id,
                            &subscription,
                        )
                        .await?;
                        return Ok(GateResult {
                            verdict: PackGateVerdict::Proceed {
                                notice: Some(PackGateNotice::NotVerified { version_label }),
                                signed: None,
                            },
                            fresh_latest,
                            unreachable: None,
                        });
                    }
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

                record_launched_version(dir, canonical_id, &binding, current_id, &subscription)
                    .await?;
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
    async fn fetch_gate_latest(
        &self,
        instance_id: &str,
        binding: &Binding,
        current_id: &str,
        modpack: &InstanceModpack,
        subscription: &Subscription,
        ledger: Option<&SyncState>,
        first_byte_budget: Duration,
        latest_budget: Duration,
    ) -> LatestOutcome {
        let http = match self.gate_http(first_byte_budget) {
            Ok(http) => http,
            Err(err) => {
                tracing::warn!(
                    instance = instance_id,
                    error = %err,
                    "构建门禁短超时 HTTP 客户端失败，按连不上处理"
                );
                return LatestOutcome::Unreachable {
                    reason: UnreachableReason::Network,
                };
            }
        };
        let line = PackLine {
            minecraft: modpack.minecraft.clone(),
            loader: modpack.loader.as_ref().map(|loader| loader.kind),
        };
        let recorded_sha512 = ledger.and_then(|state| state.pack.sha512.as_deref());
        let fetched = tokio::time::timeout(
            latest_budget,
            self.latest_for_with_http(
                http,
                binding,
                current_id,
                &line,
                subscription.latest_seen_published_at.as_deref(),
                recorded_sha512,
                Some(single_attempt_retry()),
            ),
        )
        .await;
        match fetched {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(err)) => {
                tracing::warn!(
                    instance = instance_id,
                    error = %err,
                    "启动前检查平台最新版本失败，按连不上处理"
                );
                LatestOutcome::Unreachable {
                    reason: UnreachableReason::Network,
                }
            }
            Err(_) => {
                tracing::warn!(
                    instance = instance_id,
                    budget_ms = duration_ms(latest_budget),
                    "启动前检查平台最新版本超时，按连不上处理"
                );
                LatestOutcome::Unreachable {
                    reason: UnreachableReason::Network,
                }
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
            record_launched_version(dir, instance_id, binding, current_id, subscription).await?;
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
                    record_launched_version(dir, instance_id, binding, current_id, subscription)
                        .await?;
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
                    record_launched_version(dir, instance_id, binding, current_id, subscription)
                        .await?;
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
                record_launched_version(dir, instance_id, binding, current_id, subscription)
                    .await?;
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
                record_launched_version(dir, instance_id, binding, current_id, subscription)
                    .await?;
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
            record_launched_version(dir, instance_id, binding, current_id, subscription).await?;
            return Ok(GateResult {
                verdict: PackGateVerdict::Proceed {
                    notice: None,
                    signed: None,
                },
                fresh_latest,
                unreachable: None,
            });
        }

        // 若目标版本包含命中文件级吊销列表的文件（跳过 kept_away，file.sha1 缺失时回退提取 file.pack 的 sha1: 前缀），不自动应用。
        if revocations.is_some_and(|list| {
            find_revoked_ledger_file(list, &planned.plan.ledger_after).is_some()
        }) {
            record_launched_version(dir, instance_id, binding, current_id, subscription).await?;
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
                let can_write = match current_id {
                    Some(id) => {
                        same_instance_pack(
                            dir,
                            instance_id,
                            binding.platform,
                            &binding.project_id,
                            id,
                        )
                        .await?
                    }
                    None => false,
                };
                if can_write {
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
                }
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

    /// 合成 `can_roll_back`：本地备份完整存在、上一版及其非 `kept_away` 文件未被吊销、且在平台上仍可见。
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
        if let Some(list) = revocations {
            if list.is_version_revoked(
                binding.platform,
                &binding.project_id,
                &target.version.version_id,
            ) {
                return false;
            }
            match backup_has_revoked_file(dir, &target.pack_backup, list).await {
                Ok(true) => return false,
                Ok(false) => {}
                Err(err) => {
                    tracing::warn!(
                        dir = %dir.display(),
                        backup = %target.pack_backup,
                        error = %err,
                        "核对回滚备份文件哈希吊销状态失败，按不可回滚处理"
                    );
                    return false;
                }
            }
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

/// 受管按 [`LedgerFile::effective_policy`] 认：旧版本记成其余路径、现行规则已收进受管的文件缺了也要补回。
async fn has_missing_managed_files(dir: &Path, ledger: &SyncState) -> Result<bool> {
    let managed: Vec<_> = ledger
        .files
        .iter()
        .filter(|file| !file.kept_away && file.effective_policy() == FilePolicy::Managed)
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
        .filter(|file| file.provenance != Lenient::Known(Provenance::Bundled))
        .filter_map(|file| {
            file.project_id.as_ref().map(|project_id| ProjectRef {
                platform,
                project_id: project_id.clone(),
            })
        })
        .collect()
}

/// 提取账本文件的有效 SHA-1：优先 `file.sha1`，缺失时回退提取 `file.pack` 中的 `sha1:<40hex>` 前缀。
pub fn ledger_file_sha1(file: &LedgerFile) -> Option<&str> {
    file.sha1.as_deref().or_else(|| {
        file.pack
            .as_str()
            .strip_prefix("sha1:")
            .filter(|hex| hex.len() == 40 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
    })
}

/// 检查账本中所有未标记 `kept_away` 的文件是否命中文件级吊销列表，命中返回对应相对路径。
pub fn find_revoked_ledger_file<'a>(
    list: &RevocationList,
    ledger: &'a SyncState,
) -> Option<&'a str> {
    if list.hashes.is_empty() {
        return None;
    }
    ledger.files.iter().find_map(|file| {
        if file.kept_away {
            return None;
        }
        let sha1 = ledger_file_sha1(file);
        list.is_hash_revoked(sha1, file.sha512.as_deref())
            .then_some(file.path.as_str())
    })
}

/// 计划阶段或账本级文件吊销拦截：命中即返回 `CoreError::PackRevoked { scope: "file" }`。
pub fn ensure_ledger_files_not_revoked(
    id: &str,
    revocations: Option<&RevocationList>,
    ledger: &SyncState,
) -> Result<()> {
    if let Some(list) = revocations
        && find_revoked_ledger_file(list, ledger).is_some()
    {
        return Err(CoreError::PackRevoked {
            id: id.to_owned(),
            scope: "file",
        });
    }
    Ok(())
}

/// 暂存完成、落盘写日志前的最终文件级吊销拦截：对 `ledger_after.files` 中所有非 `kept_away` 文件
/// （含覆盖层 `.jar`/`.zip` 等暂存文件实算的 `sha1`，若吊销表含 `sha512` 条目且账本缺失则现算 `sha512`）复核。
pub(crate) async fn ensure_staged_not_revoked(
    id: &str,
    revocations: Option<&RevocationList>,
    ledger_after: &SyncState,
    staged: &StagedSet,
) -> Result<()> {
    let Some(list) = revocations else {
        return Ok(());
    };
    if list.hashes.is_empty() {
        return Ok(());
    }
    let need_sha512 = list.hashes.iter().any(|entry| entry.sha512.is_some());
    for file in &ledger_after.files {
        if file.kept_away {
            continue;
        }
        let staged_file = staged.files.get(&PathKey::of(&file.path));
        let sha1 = staged_file
            .map(|item| item.mark.sha1.as_str())
            .or_else(|| ledger_file_sha1(file));
        if list.is_hash_revoked(sha1, file.sha512.as_deref()) {
            return Err(CoreError::PackRevoked {
                id: id.to_owned(),
                scope: "file",
            });
        }
        if need_sha512
            && file.sha512.is_none()
            && let Some(item) = staged_file
        {
            let computed = petalfall_base::fs::sha512_hex(&item.blob).await?;
            if list.is_hash_revoked(None, Some(&computed)) {
                return Err(CoreError::PackRevoked {
                    id: id.to_owned(),
                    scope: "file",
                });
            }
        }
    }
    Ok(())
}

/// 检查指定 `pack` 备份对应的旧版本账本与备份文件是否包含被吊销的文件（跳过 `kept_away`）。
pub async fn backup_has_revoked_file(
    dir: &Path,
    backup_id: &str,
    list: &RevocationList,
) -> Result<bool> {
    if list.hashes.is_empty() {
        return Ok(false);
    }
    let records = list_backups(dir).await?;
    let Some(record) = records.into_iter().find(|item| item.backup_id == backup_id) else {
        return Ok(false);
    };
    if let Some(ledger) = record.ledger_before.as_ref()
        && find_revoked_ledger_file(list, ledger).is_some()
    {
        return Ok(true);
    }
    let kept_away: HashSet<PathKey> = record
        .ledger_before
        .iter()
        .flat_map(|ledger| &ledger.files)
        .filter(|file| file.kept_away)
        .map(|file| PathKey::of(&file.path))
        .collect();
    let has_sha512: HashSet<PathKey> = record
        .ledger_before
        .iter()
        .flat_map(|ledger| &ledger.files)
        .filter(|file| file.sha512.is_some())
        .map(|file| PathKey::of(&file.path))
        .collect();
    let need_sha512 = list.hashes.iter().any(|entry| entry.sha512.is_some());
    let root = backup_dir(dir, backup_id);
    for file in &record.files {
        let key = PathKey::of(&file.path);
        if kept_away.contains(&key) {
            continue;
        }
        if list.is_hash_revoked(Some(&file.mark.sha1), None) {
            return Ok(true);
        }
        if need_sha512 && !has_sha512.contains(&key) {
            let blob = root.join(&file.blob);
            if tokio::fs::metadata(&blob)
                .await
                .is_ok_and(|meta| meta.is_file())
            {
                let computed = petalfall_base::fs::sha512_hex(&blob).await?;
                if list.is_hash_revoked(None, Some(&computed)) {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

/// 校验回滚目标的工程、版本及备份文件均未命中吊销列表。
pub async fn ensure_backup_not_revoked(
    dir: &Path,
    id: &str,
    binding: Option<&Binding>,
    target: &RollbackTarget,
    list: &RevocationList,
) -> Result<()> {
    if let Some(binding) = binding {
        ensure_version_not_revoked(id, binding, &target.version.version_id, list)?;
    }
    if backup_has_revoked_file(dir, &target.pack_backup, list).await? {
        return Err(CoreError::PackRevoked {
            id: id.to_owned(),
            scope: "file",
        });
    }
    Ok(())
}

/// 校验待续做完成的 `ApplyJournal` 目标工程、版本及将落盘的文件均未命中吊销列表。
pub async fn ensure_journal_not_revoked(
    dir: &Path,
    id: &str,
    binding: Option<&Binding>,
    journal: &ApplyJournal,
    list: &RevocationList,
) -> Result<()> {
    if let Some(binding) = binding {
        ensure_version_not_revoked(id, binding, &journal.to_version.version_id, list)?;
    }
    ensure_ledger_files_not_revoked(id, Some(list), &journal.ledger_after)?;
    if list.hashes.is_empty() {
        return Ok(());
    }
    let has_sha512: HashSet<PathKey> = journal
        .ledger_after
        .files
        .iter()
        .filter(|file| file.sha512.is_some())
        .map(|file| PathKey::of(&file.path))
        .collect();
    let need_sha512 = list.hashes.iter().any(|entry| entry.sha512.is_some());
    let meta = meta_dir(dir);
    for step in &journal.steps {
        if step.target == INSTANCE_JSON_TARGET {
            continue;
        }
        let Some(after) = step.after.as_ref() else {
            continue;
        };
        if list.is_hash_revoked(Some(&after.sha1), None) {
            return Err(CoreError::PackRevoked {
                id: id.to_owned(),
                scope: "file",
            });
        }
        let key = PathKey::of(strip_disabled(&step.target));
        if need_sha512
            && !has_sha512.contains(&key)
            && !has_sha512.contains(&PathKey::of(&step.target))
        {
            let staged_candidate = match step.staged.as_deref() {
                Some(staged_rel) => match petalfall_modpack::SafeRelativePath::new(staged_rel) {
                    Ok(safe)
                        if crate::link_guard::first_link_level(&meta, &safe)
                            .await?
                            .is_none() =>
                    {
                        let staged_path = meta.join(safe.as_str());
                        is_regular_non_symlink(&staged_path)
                            .await
                            .then_some(staged_path)
                    }
                    _ => None,
                },
                None => None,
            };
            let file_to_hash = match staged_candidate {
                Some(path) => Some(path),
                None => match petalfall_modpack::SafeRelativePath::new(&step.target) {
                    Ok(safe)
                        if crate::link_guard::first_link_level(dir, &safe)
                            .await?
                            .is_none() =>
                    {
                        let landed = dir.join(safe.as_str());
                        is_regular_non_symlink(&landed).await.then_some(landed)
                    }
                    _ => None,
                },
            };
            if let Some(path) = file_to_hash {
                let computed = petalfall_base::fs::sha512_hex(&path).await?;
                if list.is_hash_revoked(None, Some(&computed)) {
                    return Err(CoreError::PackRevoked {
                        id: id.to_owned(),
                        scope: "file",
                    });
                }
            }
        }
    }
    Ok(())
}

async fn is_regular_non_symlink(path: &Path) -> bool {
    tokio::fs::symlink_metadata(path)
        .await
        .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.is_file())
}

pub(crate) fn ensure_version_not_revoked(
    id: &str,
    binding: &Binding,
    version_id: &str,
    list: &RevocationList,
) -> Result<()> {
    if list
        .projects
        .iter()
        .any(|entry| entry.platform == binding.platform && entry.project_id == binding.project_id)
    {
        return Err(CoreError::PackRevoked {
            id: id.to_owned(),
            scope: "project",
        });
    }
    if list.is_version_revoked(binding.platform, &binding.project_id, version_id) {
        return Err(CoreError::PackRevoked {
            id: id.to_owned(),
            scope: "version",
        });
    }
    Ok(())
}

fn select_unrevoked_latest(
    brief: Option<&ModpackVersionBrief>,
    binding: &Binding,
    revocations: Option<&RevocationList>,
    current_published_at: Option<&str>,
) -> Option<VersionChoice> {
    let brief = brief?;
    if revocations.is_some_and(|list| {
        list.is_version_revoked(binding.platform, &binding.project_id, &brief.version_id)
    }) {
        return None;
    }
    Some(version_choice_from_brief(brief, current_published_at))
}

fn collect_ledger_hashes(ledger: Option<&SyncState>) -> Vec<LedgerFileHash> {
    let Some(state) = ledger else {
        return Vec::new();
    };
    state
        .files
        .iter()
        .filter(|file| !file.kept_away)
        .map(|file| LedgerFileHash {
            path: file.path.clone(),
            sha1: ledger_file_sha1(file).map(str::to_owned),
            sha512: file.sha512.clone(),
        })
        .collect()
}

async fn record_launched_version(
    dir: &Path,
    instance_name: &str,
    binding: &Binding,
    current_id: Option<&str>,
    subscription: &Subscription,
) -> Result<()> {
    let Some(current_id) = current_id else {
        return Ok(());
    };
    if subscription.launched_version_id.as_deref() == Some(current_id) {
        return Ok(());
    }
    if !same_instance_pack(
        dir,
        instance_name,
        binding.platform,
        &binding.project_id,
        current_id,
    )
    .await?
    {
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
mod tests;
