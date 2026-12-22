//! 更新任务：计划命令、开工前取目标、更新本身（复核计划、暂存、换加载器、应用、收尾）。
//!
//! 计划命令与更新任务算的是同一份计划：更新开工时照计划命令的口径重算，摘要哈希与玩家确认时看到的不同、或有理由
//! 没确认过，就不更新，不改用「此刻的最新」。应用日志写下之前随时可以取消，实例不动，暂存区留给下次接着用；写下
//! 之后不看取消，做完为止，中途出错日志留着，由续做收尾。

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use petalfall_base::minisign::SignerKey;
use petalfall_modpack::PackLoaderKind;
use petalfall_modpack::sync_manifest::SignedManifest;
use petalfall_modplatform::Platform;
use reqwest::Url;

use super::apply::{self, JournalInputs};
use super::backfill::backfill;
use super::backups::{ensure_space, rotate_backups};
use super::disk::{self, DiskRequest};
use super::error::SyncError;
use super::loader::natural_versions_for;
use super::model::{
    Action, Attributions, Binding, ConfirmReason, DesiredState, DiskSnapshot, FileFetch,
    LineChange, PackFile, PackLine, PathKey, PlanChoices, PlanItem, PlannedUpdate, StagedSet,
    StagingDir, SyncOutcome, UpdateRequest, UpdateTarget, VersionRef,
};
use super::planner::{self, PlanInput};
use super::policy::DISABLED_SUFFIX;
use super::probe::{ProbeSource, needs_local};
use super::staging::{StagedPack, discard_staging, keepable_files, sweep_stale_staging};
use super::store::{
    self, Established, HashSource, HistoryKind, JournalKind, Lenient, ModifiedVersion, PackRecord,
    Pause, PauseReason, SYNC_STATE_FORMAT, SignedSettlePayload, Subscription, SyncState,
};
use super::summary;
use crate::data_format::GuardMode;
use crate::error::{CoreError, Result};
use crate::event::{EventSink, InstallPhase};
use crate::facade::Petalfall;
use crate::instance_install::{PhaseAnnouncer, now_millis};
use crate::modpack::{InstanceDirCreated, InstanceModpack, read_instance_modpack};
use crate::modpack_summary::RemotePackReader;
use crate::pack_desired_curseforge::{DesiredPackSource, DesiredPurpose};
use crate::pack_signed::source::{
    SIGNED_NEW_HOSTS_CONFIRM_KEY, consume_signed_host_confirmation,
    host_policy_with_confirmed_hosts, is_builtin_platform_host, signed_version_id,
};
use crate::pack_signed::{
    SignedBinding, SignedSyncError, read_binding, read_seen_with_fallback, update_binding_in_place,
};
use crate::revocation::RevocationList;

impl Petalfall {
    /// 对实例 `id` 算一份更新到 `version_id` 的计划：没有账本的老实例先对着当初导入的那一版补账（只在内存里，更新
    /// 任务开头才落盘），再合并期望状态、账本与盘上，带出要确认的理由、给玩家看的摘要与摘要哈希。
    ///
    /// 不改实例里的文件。要核对内容的条目多、或其中有资源包与光影时先把整包下到暂存区，更新时直接用这一份。
    pub async fn plan_modpack_update(
        &self,
        id: &str,
        version_id: &str,
        choices: &PlanChoices,
        events: Option<&EventSink>,
    ) -> Result<PlannedUpdate> {
        until_cancelled(self, async {
            let bound = preflight(self, id).await?;
            match &bound.source {
                BoundSource::Platform { binding, .. } => {
                    let (desired, source) =
                        desired_with_source(self, binding, version_id, DesiredPurpose::Target)
                            .await?;
                    let content = match &source {
                        DesiredPackSource::Remote(reader) => ContentSource::Remote(reader),
                        DesiredPackSource::Local(path) => ContentSource::Local(path),
                    };
                    let computed =
                        compute_plan(self, &bound, &desired, content, choices, events).await?;
                    Ok(computed.planned)
                }
                BoundSource::Signed { binding } => {
                    let desired = signed_desired_for(
                        self,
                        &bound.version_dir,
                        &bound.name,
                        binding,
                        version_id,
                    )
                    .await?;
                    let computed = compute_plan(
                        self,
                        &bound,
                        &desired,
                        ContentSource::Signed,
                        choices,
                        events,
                    )
                    .await?;
                    Ok(computed.planned)
                }
            }
        })
        .await
    }

    /// 更新开工前取目标：命令层要先知道目标的原版与加载器目录，连同实例与继承链一起占住。
    pub async fn begin_modpack_update(&self, id: &str, version_id: &str) -> Result<UpdateTarget> {
        until_cancelled(self, async {
            let bound = preflight(self, id).await?;
            let desired = match &bound.source {
                BoundSource::Platform { binding, .. } => {
                    desired_for(self, binding, version_id, DesiredPurpose::Target).await?
                }
                BoundSource::Signed { binding } => {
                    signed_desired_for(self, &bound.version_dir, &bound.name, binding, version_id)
                        .await?
                }
            };
            let natural_versions = natural_versions_for(&desired);
            Ok(UpdateTarget {
                desired,
                natural_versions,
            })
        })
        .await
    }

    /// 把实例 `id` 更新到 `target`。
    ///
    /// 步骤：复核计划（重算，内容核对一律先把整包下到暂存区再读）→ 下载与解出要放入的文件，版本线或加载器版本
    /// 变了时同时装目标的原版与加载器 → 先写备份记录与应用日志，再逐步同卷改名。复核出的摘要哈希与 `request.digest`
    /// 不同、或有理由不在 `request.confirmed` 里，报 [`SyncError::PlanChanged`]，带上新的哈希与没确认的理由。
    /// 补账得出的账本在复核通过后先落盘，应用日志与备份记录里的「更新之前」都是它。
    ///
    /// 做完收尾：降级时写暂停，目标不是下架信号指向的版本时清掉信号，记下见过的最晚发布时刻；轮换备份，删暂存区。
    pub async fn update_modpack(
        &self,
        id: &str,
        target: UpdateTarget,
        request: &UpdateRequest,
        task_id: &str,
        events: Option<&EventSink>,
    ) -> Result<SyncOutcome> {
        let mut desired = target.desired;
        // 开工时还不知道要不要换加载器，先按不换排；复核出计划后改写还没走到的部分。
        let announcer = PhaseAnnouncer::new(events, update_phases(&LineChange::Same, None));
        announcer.enter(InstallPhase::ModpackSyncPlan);
        let (bound, computed) = until_cancelled(self, async {
            let bound = preflight(self, id).await?;
            let content = if desired.is_signed() {
                ContentSource::Signed
            } else {
                ContentSource::Staged
            };
            let computed =
                compute_plan(self, &bound, &desired, content, &request.choices, events).await?;
            Ok((bound, computed))
        })
        .await?;
        let Computed {
            planned,
            ledger,
            backfilled,
            staging,
            staged_pack,
        } = computed;
        let mut unconfirmed = summary::unconfirmed(&planned.reasons, &request.confirmed);
        if planned.digest != request.digest || !unconfirmed.is_empty() {
            return Err(SyncError::PlanChanged {
                digest: planned.digest,
                unconfirmed,
            }
            .into());
        }
        // 签名档存在未确认新主机或迁址时，必须确认后才放开该批下载主机并允许落盘写入 confirmed_hosts/moved_to。
        if let (BoundSource::Signed { binding }, Some(meta)) = (&bound.source, &desired.signed) {
            let needs_host_confirm =
                !meta.confirmed_hosts_add.is_empty() || meta.moved_to.is_some();
            if needs_host_confirm {
                let confirmed_by_request = request
                    .confirmed
                    .iter()
                    .any(|key| key == SIGNED_NEW_HOSTS_CONFIRM_KEY);
                let confirmed_by_gate = !confirmed_by_request
                    && consume_signed_host_confirmation(
                        bound.version_dir.as_path(),
                        &desired.version.version_id,
                        &planned.digest,
                        &meta.confirmed_hosts_add,
                        meta.moved_to.as_deref(),
                    );
                if !confirmed_by_request && !confirmed_by_gate {
                    unconfirmed.push(SIGNED_NEW_HOSTS_CONFIRM_KEY.to_owned());
                    return Err(SyncError::PlanChanged {
                        digest: planned.digest,
                        unconfirmed,
                    }
                    .into());
                }
                if let Ok(manifest_url) = Url::parse(&binding.manifest_url) {
                    let upgraded_policy = host_policy_with_confirmed_hosts(
                        &manifest_url,
                        binding,
                        &meta.confirmed_hosts_add,
                    );
                    for file in &mut desired.files {
                        if let FileFetch::Guarded { host_policy, .. } = &mut file.fetch {
                            *host_policy = std::sync::Arc::clone(&upgraded_policy);
                        }
                    }
                }
            }
        }
        let PlannedUpdate {
            plan,
            summary: overview,
            reasons,
            ..
        } = planned;
        crate::pack_gate::ensure_ledger_files_not_revoked(
            id,
            self.active_revocations(),
            &plan.ledger_after,
        )?;
        let staged_pack = if desired.is_signed() {
            None
        } else {
            Some(staged_pack.expect("更新任务复核计划时总先把整包下到暂存区"))
        };
        let loader_moves = !matches!(plan.line_change, LineChange::Same);
        let announcer = PhaseAnnouncer::resume(
            events,
            announcer.revise(update_phases(
                &plan.line_change,
                desired.loader.as_ref().map(|loader| loader.kind),
            )),
        );
        let version_dir = bound.version_dir.as_path();
        stop_if_cancelled(self)?;
        if backfilled {
            store::save_state(version_dir, &ledger).await?;
        }
        ensure_space(version_dir, staged_bytes(&plan.items)).await?;

        let empty_pack = PathBuf::new();
        let pack_path = staged_pack
            .as_ref()
            .map_or(empty_pack.as_path(), |pack| pack.path.as_path());
        let (staged, loader) = if loader_moves {
            // 新版本的文件与新的游戏本体合用一份文件名额同时下，界面上合成「下载」一步。
            let report_phase = |phase| announcer.enter(phase);
            let grouped = self.group_downloads(events);
            let stage = grouped.stage(Some(&report_phase));
            let files_hold = stage.hold();
            let loader_hold = stage.hold();
            let petalfall = grouped.petalfall();
            let files = async {
                let staged = petalfall
                    .stage_files(&staging, pack_path, &plan, &desired, events)
                    .await;
                drop(files_hold);
                staged
            };
            let loader = petalfall.prepare_pack_loader(
                id,
                &desired,
                &staging,
                events,
                &stage,
                Some(loader_hold),
            );
            let (staged, loader) = petalfall_download::join_or_stop(
                grouped.stop(),
                CoreError::is_cancelled,
                Box::pin(files),
                Box::pin(loader),
            )
            .await?;
            (staged, Some(loader))
        } else {
            announcer.enter(InstallPhase::ModpackSyncFetch);
            let staged = self
                .stage_files(&staging, pack_path, &plan, &desired, events)
                .await?;
            (staged, None)
        };
        crate::pack_gate::ensure_staged_not_revoked(
            id,
            self.active_revocations(),
            &plan.ledger_after,
            &staged,
        )
        .await?;
        stop_if_cancelled(self)?;

        announcer.enter(InstallPhase::ModpackSyncApply);
        let now = now_millis();
        let update_id = now.to_string();
        let history =
            summary::history_entry(&update_id, now, HistoryKind::Update, &plan, &overview);
        let modpack_before = match &bound.source {
            BoundSource::Platform { modpack, .. } => Some(modpack.as_ref()),
            BoundSource::Signed { .. } => None,
        };
        let (journal, backups) = until_cancelled(
            self,
            apply::build_journal(
                version_dir,
                id,
                JournalInputs {
                    update_id: &update_id,
                    task_id,
                    kind: JournalKind::Update,
                    plan: &plan,
                    staged: &staged,
                    staged_pack: staged_pack.as_ref(),
                    staging: &staging,
                    loader: loader.as_ref(),
                    ledger_before: Some(&ledger),
                    modpack_before,
                    desired: &desired,
                    history,
                    now,
                },
            ),
        )
        .await?;
        // 报乱了步骤与取消一样，都在写下应用日志之前停：日志一写下，实例就只能做完或移回。
        announcer.check()?;
        stop_if_cancelled(self)?;
        let mut outcome = apply::run_journal_with(version_dir, id, journal, backups, || {
            self.mark_apply_committed();
        })
        .await?;
        outcome.missing_assets = loader.map_or(0, |prep| prep.missing_assets);

        match &bound.source {
            BoundSource::Platform { .. } => {
                let downgrade = reasons
                    .iter()
                    .any(|reason| matches!(reason, ConfirmReason::Downgrade { .. }));
                store::update_subscription(version_dir, |subscription| {
                    settle_subscription(subscription, &desired.version, downgrade, now);
                })
                .await?;
            }
            BoundSource::Signed { .. } => {
                if let Some(signed_meta) = &desired.signed {
                    let payload = SignedSettlePayload {
                        stamp: signed_meta.stamp.clone(),
                        moved_to: signed_meta.moved_to.clone(),
                        confirmed_hosts_add: signed_meta.confirmed_hosts_add.clone(),
                        recommended_memory_mb: desired.recommended_ram_mb,
                        java_major: signed_meta.java_major,
                        new_known_groups: signed_meta.new_known_groups.clone(),
                        new_selected_groups: signed_meta.new_selected_groups.clone(),
                    };
                    update_binding_in_place(version_dir, |binding| {
                        apply_signed_settle(binding, &payload);
                        true
                    })
                    .await?;
                }
            }
        }
        rotate_backups(version_dir, now).await?;
        // 暂存区只是这次更新的中间产物，删不掉不影响实例，过期清理会再删一次。
        if let Err(err) = discard_staging(&staging).await {
            tracing::warn!(
                path = %staging.root.display(),
                error = %err,
                "删除这次整合包更新的暂存区失败"
            );
        }
        Ok(outcome)
    }

    /// 自托管签名整合包首次订阅的甲段：定计划、下载前过一道文件级吊销关口、下载到暂存区、暂存后再过一道，不报步骤。
    ///
    /// 与游戏本体、加载器的安装同时跑：调用方须已持有实例独占锁、开启版本隔离并落盘绑定与 `seen`，但不必等基础安装，
    /// 这里不读实例的版本 JSON，也不碰原版与加载器的文件。首次对齐绝不静默并入未确认新主机或迁址地址。
    /// 要下载的文件登记在 `created` 上，上一次没成时留下的先取回（见 `pack_retry`）；失败时由调用方留存并删目录。
    pub(crate) async fn initial_signed_fetch(
        &self,
        id: &str,
        signed: &SignedManifest,
        revocations: Option<&RevocationList>,
        created: &InstanceDirCreated,
        events: Option<&EventSink>,
    ) -> Result<InitialSignedStaged> {
        let (bound, desired, computed) = until_cancelled(self, async {
            let bound = preflight_initial_signed(self, id, signed).await?;
            let BoundSource::Signed { binding } = &bound.source else {
                return Err(SignedSyncError::NotSubscribed(id.to_owned()).into());
            };
            let mut desired = self
                .build_signed_desired(&bound.name, binding, signed, false)
                .await?;
            // 首次订阅确认页已将清单非平台主机写入 binding.confirmed_hosts；
            // 此处不静默并入任何未确认的新主机或 moved_to 迁址地址。
            if let Some(meta) = desired.signed.as_mut() {
                meta.confirmed_hosts_add.clear();
                meta.moved_to = None;
            }
            let computed = compute_plan(
                self,
                &bound,
                &desired,
                ContentSource::Signed,
                &PlanChoices::default(),
                events,
            )
            .await?;
            Ok((bound, desired, computed))
        })
        .await?;

        let Computed {
            planned,
            ledger,
            staging,
            ..
        } = computed;
        let plan = &planned.plan;

        // 关口 1：下载前先核对计划后账本中非 kept_away 条目的声明哈希是否命中文件级吊销列表。
        if let Some(list) = revocations {
            let declared_revoked = plan
                .ledger_after
                .files
                .iter()
                .filter(|file| !file.kept_away)
                .any(|file| {
                    let sha1 = file
                        .sha1
                        .as_deref()
                        .or_else(|| file.pack.as_str().strip_prefix("sha1:"));
                    list.is_hash_revoked(sha1, file.sha512.as_deref())
                });
            if declared_revoked {
                return Err(CoreError::PackRevoked {
                    id: id.to_owned(),
                    scope: "file",
                });
            }
        }

        let version_dir = bound.version_dir.as_path();
        stop_if_cancelled(self)?;
        // 取回的已经占着磁盘，不能再按整包的大小要空间：上一次几乎下完时，剩下的空间只够补没下完的。
        let reused = self
            .reuse_kept_files(
                created,
                keepable_files(version_dir, &staging, plan, &desired),
            )
            .await?;
        ensure_space(
            version_dir,
            staged_bytes(&plan.items).saturating_sub(reused),
        )
        .await?;

        let staged = self
            .stage_files(&staging, Path::new(""), plan, &desired, events)
            .await?;

        // 关口 2：暂存完成后再核对实算哈希（覆盖清单未声明 sha1 的文件与仅含 sha512 的吊销条目），
        // 无 sha512 吊销条目时不额外读盘，命中即丢弃暂存并阻断。
        if let Some(list) = revocations {
            let check_sha512 = list.hashes.iter().any(|entry| entry.sha512.is_some());
            for file in staged.files.values() {
                let mut revoked = list.is_hash_revoked(file.sha1.as_deref(), None);
                if !revoked && check_sha512 {
                    let actual_sha512 = petalfall_base::fs::sha512_hex(&file.blob).await?;
                    revoked = list.is_hash_revoked(file.sha1.as_deref(), Some(&actual_sha512));
                }
                if revoked {
                    let _ = discard_staging(&staging).await;
                    return Err(CoreError::PackRevoked {
                        id: id.to_owned(),
                        scope: "file",
                    });
                }
            }
        }
        stop_if_cancelled(self)?;
        Ok(InitialSignedStaged {
            bound,
            desired,
            planned,
            ledger,
            staging,
            staged,
        })
    }

    /// 首次签名订阅的乙段：报 `ModpackSyncApply`、写应用日志、落位并结算绑定。
    ///
    /// 调用方须已等甲段与基础安装都完成。清单不含文件时同样经应用日志落盘 `sync-state.json` 并结算 `binding.applied`。
    pub(crate) async fn initial_signed_apply(
        &self,
        id: &str,
        fetched: InitialSignedStaged,
        task_id: &str,
        announcer: &PhaseAnnouncer,
    ) -> Result<SyncOutcome> {
        let InitialSignedStaged {
            bound,
            desired,
            planned,
            ledger,
            staging,
            staged,
        } = fetched;
        let PlannedUpdate {
            plan,
            summary: overview,
            ..
        } = planned;
        let version_dir = bound.version_dir.as_path();

        announcer.enter(InstallPhase::ModpackSyncApply);
        let now = now_millis();
        let update_id = now.to_string();
        let history =
            summary::history_entry(&update_id, now, HistoryKind::Update, &plan, &overview);
        let (journal, backups) = until_cancelled(
            self,
            apply::build_journal(
                version_dir,
                id,
                JournalInputs {
                    update_id: &update_id,
                    task_id,
                    kind: JournalKind::Update,
                    plan: &plan,
                    staged: &staged,
                    staged_pack: None,
                    staging: &staging,
                    loader: None,
                    ledger_before: Some(&ledger),
                    modpack_before: None,
                    desired: &desired,
                    history,
                    now,
                },
            ),
        )
        .await?;
        announcer.check()?;
        stop_if_cancelled(self)?;
        let outcome = apply::run_journal_with(version_dir, id, journal, backups, || {
            self.mark_apply_committed();
        })
        .await?;

        if let Some(signed_meta) = &desired.signed {
            let payload = SignedSettlePayload {
                stamp: signed_meta.stamp.clone(),
                moved_to: None,
                confirmed_hosts_add: Vec::new(),
                recommended_memory_mb: desired.recommended_ram_mb,
                java_major: signed_meta.java_major,
                new_known_groups: signed_meta.new_known_groups.clone(),
                new_selected_groups: signed_meta.new_selected_groups.clone(),
            };
            update_binding_in_place(version_dir, |binding| {
                apply_signed_settle(binding, &payload);
                true
            })
            .await?;
        }
        rotate_backups(version_dir, now).await?;
        if let Err(err) = discard_staging(&staging).await {
            tracing::warn!(
                path = %staging.root.display(),
                error = %err,
                "删除首次签名整合包对齐的暂存区失败"
            );
        }
        Ok(outcome)
    }
}

/// 前置核对过的实例来源。
pub(super) enum BoundSource {
    Platform {
        modpack: Box<InstanceModpack>,
        binding: Binding,
        /// 实例此刻对齐到的整合包版本 id（`modpack.json` 的 `version_id`）。
        current: String,
    },
    Signed {
        binding: Box<SignedBinding>,
    },
}

/// 前置核对过的实例。
pub(super) struct Bound {
    /// 实例名，也是版本目录名。
    pub(super) name: String,
    pub(super) version_dir: PathBuf,
    pub(super) source: BoundSource,
}

/// 计划与更新共同的前置：游戏目录的记号、实例在、隔离着、没有没做完的更新、是平台或自托管签名整合包。
///
/// 隔离着指实例的工作目录就是实例目录：不隔离时游戏读的 `mods/`、`config/` 是别的实例共用的，按这个实例的账本去
/// 改会改到别人的文件。
pub(super) async fn preflight(petalfall: &Petalfall, id: &str) -> Result<Bound> {
    petalfall.guard_game_dir(GuardMode::Use).await?;
    let version_dir = petalfall.existing_instance_dir(id).await?;
    let resolved = petalfall.resolve_working_dir(id).await?;
    if !resolved.isolated || resolved.working_dir != version_dir {
        return Err(SyncError::IsolationOff { id: id.to_owned() }.into());
    }
    petalfall.ensure_no_pending_apply(id).await?;
    if let Some(binding) = read_binding(&version_dir).await? {
        return Ok(Bound {
            name: id.to_owned(),
            version_dir,
            source: BoundSource::Signed {
                binding: Box::new(binding),
            },
        });
    }
    let modpack = read_instance_modpack(&version_dir)
        .await?
        .ok_or_else(|| SyncError::NotPlatformPack { id: id.to_owned() })?;
    let (binding, current) = binding_of(id, &modpack)?;
    Ok(Bound {
        name: id.to_owned(),
        version_dir,
        source: BoundSource::Platform {
            modpack: Box::new(modpack),
            binding,
            current,
        },
    })
}

/// 首次签名订阅的前置：与 [`preflight`] 同样核对游戏目录、实例在、隔离着、没有没做完的更新与绑定在，只是版本事实
/// 取自清单而不读版本 JSON：甲段与基础安装同时跑，版本 JSON 这时可能还没写出来。
async fn preflight_initial_signed(
    petalfall: &Petalfall,
    id: &str,
    signed: &SignedManifest,
) -> Result<Bound> {
    petalfall.guard_game_dir(GuardMode::Use).await?;
    let version_dir = petalfall.existing_instance_dir(id).await?;
    let settings = petalfall.version_settings(id).await?;
    // 清单不写版本类型；订阅时隔离已显式开启，判定不看是不是正式版。
    let resolved = petalfall
        .resolve_working_dir_from(
            id,
            settings.isolation,
            signed.manifest.game.loader.is_some(),
            true,
        )
        .await?;
    if !resolved.isolated || resolved.working_dir != version_dir {
        return Err(SyncError::IsolationOff { id: id.to_owned() }.into());
    }
    petalfall.ensure_no_pending_apply(id).await?;
    let binding = read_binding(&version_dir)
        .await?
        .ok_or_else(|| SignedSyncError::NotSubscribed(id.to_owned()))?;
    Ok(Bound {
        name: id.to_owned(),
        version_dir,
        source: BoundSource::Signed {
            binding: Box::new(binding),
        },
    })
}

/// 首次签名订阅甲段的产物：计划、所依据的账本与已过两道吊销关口的暂存文件，交给乙段落位。
pub(crate) struct InitialSignedStaged {
    bound: Bound,
    desired: DesiredState,
    planned: PlannedUpdate,
    ledger: SyncState,
    staging: StagingDir,
    staged: StagedSet,
}

/// 实例缓存的已验签 `seen` 清单，没有为 None。
pub(super) async fn seen_manifest(
    version_dir: &Path,
    binding: &SignedBinding,
) -> Result<Option<SignedManifest>> {
    let signer = SignerKey::from_base64(&binding.signer).map_err(|err| {
        SignedSyncError::Manifest(
            petalfall_modpack::sync_manifest::SyncManifestError::Signature(err),
        )
    })?;
    let manifest_url = Url::parse(&binding.manifest_url)
        .map_err(|err| SignedSyncError::LinkInvalid(format!("绑定中的清单地址无效：{err}")))?;
    read_seen_with_fallback(
        version_dir,
        &signer,
        &manifest_url,
        &binding.confirmed_hosts,
    )
    .await
}

/// 由实例缓存的已验签 `seen` 清单构建签名档期望状态。
///
/// 默认传 `include_new_hosts = false`：未确认新主机仅在 `update_modpack` 核验确认通过后放行。
async fn signed_desired_for(
    petalfall: &Petalfall,
    version_dir: &Path,
    instance_name: &str,
    binding: &SignedBinding,
    version_id: &str,
) -> Result<DesiredState> {
    let Some(seen) = seen_manifest(version_dir, binding).await? else {
        return Err(SyncError::VersionUnavailable {
            version_id: version_id.to_owned(),
        }
        .into());
    };
    if signed_version_id(&seen.manifest.release.stamp) != version_id {
        return Err(SyncError::VersionUnavailable {
            version_id: version_id.to_owned(),
        }
        .into());
    }
    petalfall
        .build_signed_desired(instance_name, binding, &seen, false)
        .await
}

/// 签名档对齐（或中断续做 `Complete`）成功后统一结算绑定：写已应用戳、推荐内存/Java、解除暂停、
/// 并入已确认主机与可选组、落定迁址地址（保留旧主机于 `confirmed_hosts`，且绝不借迁址放大 `allow_lan`）。
pub(crate) fn apply_signed_settle(binding: &mut SignedBinding, payload: &SignedSettlePayload) {
    binding.applied = Some(payload.stamp.clone());
    binding.recommended_memory_mb = payload.recommended_memory_mb;
    binding.java_major = payload.java_major;
    binding.paused = false;
    for host in &payload.confirmed_hosts_add {
        if !is_builtin_platform_host(host)
            && !binding
                .confirmed_hosts
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(host))
        {
            binding.confirmed_hosts.push(host.to_ascii_lowercase());
        }
    }
    if let Some(moved_to) = &payload.moved_to {
        // 保留旧清单地址主机在 confirmed_hosts 中，使旧 seen.json 在新址发版前仍可通过重验并支持缺文件修复。
        if let Ok(old_url) = Url::parse(&binding.manifest_url)
            && let Some(old_host) = old_url.host_str()
            && !is_builtin_platform_host(old_host)
            && !binding
                .confirmed_hosts
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(old_host))
        {
            binding.confirmed_hosts.push(old_host.to_ascii_lowercase());
        }
        binding.manifest_url = moved_to.clone();
    }
    for group_id in &payload.new_known_groups {
        if !binding.known_groups.contains(group_id) {
            binding.known_groups.push(group_id.clone());
        }
    }
    binding.groups = payload.new_selected_groups.clone();
}

/// `modpack.json` 里的平台来源与当前版本。本地文件导入的、记录缺工程或版本 id 的不是平台整合包。
fn binding_of(
    id: &str,
    modpack: &InstanceModpack,
) -> std::result::Result<(Binding, String), SyncError> {
    match (modpack.platform, &modpack.project_id, &modpack.version_id) {
        (
            Some(platform @ (Platform::Modrinth | Platform::CurseForge)),
            Some(project_id),
            Some(version_id),
        ) => Ok((
            Binding {
                platform,
                project_id: project_id.clone(),
            },
            version_id.clone(),
        )),
        _ => Err(SyncError::NotPlatformPack { id: id.to_owned() }),
    }
}

/// 按平台分派期望状态构建（只需期望状态本身，如开工取目标与补账）。
pub(super) async fn desired_for(
    petalfall: &Petalfall,
    binding: &Binding,
    version_id: &str,
    purpose: DesiredPurpose,
) -> Result<DesiredState> {
    match binding.platform {
        Platform::Modrinth => petalfall
            .modrinth_desired(binding, version_id)
            .await
            .map(|(desired, _)| desired),
        Platform::CurseForge => {
            let (project_id, file_id) = parse_curseforge_ids(&binding.project_id, version_id)?;
            petalfall
                .curseforge_pack_desired(project_id, file_id, purpose)
                .await
        }
    }
}

/// 按平台分派期望状态构建，并带回已打开的远端读包器或本地认领包路径供计划阶段核对内容。
async fn desired_with_source(
    petalfall: &Petalfall,
    binding: &Binding,
    version_id: &str,
    purpose: DesiredPurpose,
) -> Result<(DesiredState, DesiredPackSource)> {
    match binding.platform {
        Platform::Modrinth => {
            let (desired, reader) = petalfall.modrinth_desired(binding, version_id).await?;
            Ok((desired, DesiredPackSource::Remote(Box::new(reader))))
        }
        Platform::CurseForge => {
            let (project_id, file_id) = parse_curseforge_ids(&binding.project_id, version_id)?;
            petalfall
                .curseforge_pack_desired_with_source(project_id, file_id, purpose)
                .await
        }
    }
}

fn parse_curseforge_ids(project_id: &str, version_id: &str) -> Result<(u32, u32)> {
    let invalid = || CoreError::InvalidProjectId {
        platform: Platform::CurseForge.display_name(),
        project_id: format!("{project_id}/{version_id}"),
    };
    let project_id: u32 = project_id.parse().map_err(|_| invalid())?;
    let file_id: u32 = version_id.parse().map_err(|_| invalid())?;
    Ok((project_id, file_id))
}

/// 内容核对从哪读。
#[derive(Clone, Copy)]
enum ContentSource<'a> {
    /// 计划命令：远端按范围读；要核对的条目多、或有资源包与光影时先下整包。
    Remote(&'a RemotePackReader),
    /// 计划命令：受限包本体已认领到本地暂存位，直接读本地文件。
    Local(&'a Path),
    /// 更新任务：后面暂存文件总要用整包，一开始就下好，一律读本地。
    Staged,
    /// 自托管签名整合包：没有外层包文件，不走内容探测。
    Signed,
}

/// 算好的计划，连同更新任务接着要用的事实。
struct Computed {
    planned: PlannedUpdate,
    /// 计划所依据的账本；没有账本的实例是补账得出、还没落盘的那一份。
    ledger: SyncState,
    backfilled: bool,
    staging: StagingDir,
    /// 整包已在暂存区时的位置与本地算出的 SHA-512。
    staged_pack: Option<StagedPack>,
}

/// 计划命令与更新任务共用的一次计划：补账（需要时）→ 对盘 → 平台归属 → 内容核对 → 合并，再出理由、摘要与哈希。
async fn compute_plan(
    petalfall: &Petalfall,
    bound: &Bound,
    desired: &DesiredState,
    content: ContentSource<'_>,
    choices: &PlanChoices,
    events: Option<&EventSink>,
) -> Result<Computed> {
    let version_dir = bound.version_dir.as_path();
    sweep_stale_staging(version_dir, SystemTime::now()).await;
    let staging = StagingDir::for_target(version_dir, desired);
    let mut staged_pack = match content {
        ContentSource::Staged => Some(
            petalfall
                .stage_pack_verified(&staging, &desired.pack, events)
                .await?,
        ),
        ContentSource::Remote(_) | ContentSource::Local(_) | ContentSource::Signed => None,
    };
    let subscription = store::load_subscription(version_dir).await?;
    let modified: &[ModifiedVersion] = subscription.as_ref().map_or(&[], |subscription| {
        subscription.modified_versions.as_slice()
    });

    let (ledger, backfill_report, disk) =
        match store::load_state(version_dir).await? {
            Some(ledger) => {
                let requests = disk::requests_for(desired, Some(&ledger));
                let disk = disk::snapshot(version_dir, &requests, Some(&ledger)).await?;
                (ledger, None, disk)
            }
            None => match &bound.source {
                BoundSource::Platform {
                    binding, current, ..
                } => {
                    let imported =
                        match desired_for(petalfall, binding, current, DesiredPurpose::Backfill)
                            .await
                        {
                            Err(CoreError::PackSync(SyncError::VersionUnavailable { .. })) => {
                                return Err(SyncError::BackfillUnavailable {
                                    version_id: current.clone(),
                                }
                                .into());
                            }
                            other => other?,
                        };
                    let read =
                        disk::snapshot(version_dir, &disk::requests_for(&imported, None), None)
                            .await?;
                    let (ledger, report) = backfill(&imported, &read, choices, now_millis());
                    let disk = snapshot_after_backfill(version_dir, desired, &ledger, read).await?;
                    (ledger, Some(report), disk)
                }
                BoundSource::Signed { .. } => {
                    let empty = SyncState {
                        format: SYNC_STATE_FORMAT,
                        established: Lenient::Known(Established::Import),
                        established_at: now_millis(),
                        pack: PackRecord {
                            platform: None,
                            project_id: None,
                            version: None,
                            sha512: None,
                            size: None,
                            hash_source: Lenient::Known(HashSource::Computed),
                            minecraft: desired.minecraft.clone(),
                            loader: desired.loader.clone(),
                            extra: Default::default(),
                        },
                        files: Vec::new(),
                        extra: Default::default(),
                    };
                    let requests = disk::requests_for(desired, Some(&empty));
                    let disk = disk::snapshot(version_dir, &requests, Some(&empty)).await?;
                    (empty, None, disk)
                }
            },
        };
    let backfilled = backfill_report.is_some();

    let from = match (&bound.source, &ledger.pack.version) {
        (BoundSource::Platform { binding, .. }, Some(version)) => {
            Some(with_published_at(petalfall, binding, &ledger, version.clone(), modified).await?)
        }
        (BoundSource::Signed { .. }, Some(version)) => Some(version.clone()),
        (_, None) => None,
    };
    let attributions = match &bound.source {
        BoundSource::Platform { binding, .. } if binding.platform == Platform::Modrinth => {
            petalfall
                .modrinth_attribute(&planner::attribution_requests(desired, &ledger, &disk))
                .await?
        }
        BoundSource::Platform { binding, .. } if binding.platform == Platform::CurseForge => {
            petalfall
                .curseforge_attribute(&planner::curseforge_attribution_targets(
                    desired, &ledger, &disk,
                ))
                .await?
        }
        BoundSource::Platform { .. } | BoundSource::Signed { .. } => Attributions::default(),
    };
    let keys = planner::content_fact_requests(desired, &ledger, &disk, &attributions);
    let content_gates = if keys.is_empty() || matches!(content, ContentSource::Signed) {
        HashMap::new()
    } else {
        match content {
            ContentSource::Remote(reader) if !needs_local(desired, &keys) => {
                petalfall
                    .probe_pack_content(
                        desired,
                        &keys,
                        ProbeSource::Remote(reader),
                        &staging,
                        events,
                    )
                    .await?
            }
            ContentSource::Local(path) => {
                petalfall
                    .probe_pack_content(desired, &keys, ProbeSource::Local(path), &staging, events)
                    .await?
            }
            ContentSource::Signed => HashMap::new(),
            _ => {
                let staged = match staged_pack.take() {
                    Some(staged) => staged,
                    None => {
                        petalfall
                            .stage_pack_verified(&staging, &desired.pack, events)
                            .await?
                    }
                };
                let gates = petalfall
                    .probe_pack_content(
                        desired,
                        &keys,
                        ProbeSource::Local(&staged.path),
                        &staging,
                        events,
                    )
                    .await?;
                staged_pack = Some(staged);
                gates
            }
        }
    };

    let plan = planner::plan(PlanInput {
        instance_name: &bound.name,
        layout: &petalfall.layout(),
        desired,
        from: from.as_ref(),
        ledger: &ledger,
        disk: &disk,
        attributions: &attributions,
        content_gates: &content_gates,
        choices,
        backfill: backfill_report,
    })?;
    let reasons = summary::reasons(&plan, modified);
    let recently_delisted = subscription
        .as_ref()
        .is_some_and(|subscription| subscription.delisted.is_some());
    let overview = summary::summarize(&plan, &disk, recently_delisted);
    let digest = summary::digest(&plan, choices);
    let pack_bytes = match content {
        ContentSource::Local(_) | ContentSource::Signed => 0,
        ContentSource::Remote(_) | ContentSource::Staged => {
            pack_bytes_to_fetch(&staging, &desired.pack).await?
        }
    };
    Ok(Computed {
        planned: PlannedUpdate {
            plan,
            summary: overview,
            reasons,
            digest,
            pack_bytes,
        },
        ledger,
        backfilled,
        staging,
        staged_pack,
    })
}

/// 补账刚按当初那一版的口径把盘整份读过一遍：账本里的文件就是那一版的文件，校验值的算法也相同（written 与 pack
/// 同算法），直接沿用，不读第二遍。补账写下的大小与修改时间也就不会让玩家改过的文件走「没变就信账本」的快路径。
async fn snapshot_after_backfill(
    version_dir: &Path,
    desired: &DesiredState,
    ledger: &SyncState,
    read: DiskSnapshot,
) -> Result<DiskSnapshot> {
    let requests = disk::requests_for(desired, Some(ledger));
    let all_keys: HashSet<PathKey> = requests.iter().map(|request| request.key.clone()).collect();
    let (known, rest): (Vec<DiskRequest>, Vec<DiskRequest>) = requests
        .into_iter()
        .partition(|request| already_read(&read, request, &all_keys));
    let mut snapshot = disk::snapshot(version_dir, &rest, Some(ledger)).await?;
    for request in known {
        if let Some(file) = read.files.get(&request.key) {
            snapshot.files.insert(request.key, file.clone());
        }
    }
    Ok(snapshot)
}

/// 先前那次读盘已经按 `request` 要的算法算过这个落点（要 sha1 的也算了 sha1）。
/// 若此前靠停用名退回找到的文件在新版里成了独立落点，不能沿用退回结果，改由本轮按原名归属重新对盘。
fn already_read(read: &DiskSnapshot, request: &DiskRequest, all_keys: &HashSet<PathKey>) -> bool {
    read.files.get(&request.key).is_some_and(|file| {
        let collided = file.disabled
            && all_keys.contains(&PathKey::of(&format!(
                "{}{DISABLED_SUFFIX}",
                request.key.as_str()
            )));
        !collided
            && file.checksum.algo() == Some(request.algo)
            && (!request.want_sha1 || file.sha1.is_some())
    })
}

/// 补上当前版本的发布时刻：导入时还不知道，向平台补查；判降级要拿它与目标比。当前版本已不在平台时就缺着，
/// 不判降级。
async fn with_published_at(
    petalfall: &Petalfall,
    binding: &Binding,
    ledger: &SyncState,
    mut current: VersionRef,
    modified: &[ModifiedVersion],
) -> Result<VersionRef> {
    if current.published_at.is_some() {
        return Ok(current);
    }
    let published = match binding.platform {
        Platform::Modrinth => {
            let line = PackLine {
                minecraft: ledger.pack.minecraft.clone(),
                loader: ledger.pack.loader.as_ref().map(|loader| loader.kind),
            };
            petalfall
                .modrinth_pack_versions(binding, Some(&current), &line, modified)
                .await?
                .into_iter()
                .find(|choice| choice.brief.version_id == current.version_id)
                .map(|choice| choice.brief.date_published)
        }
        Platform::CurseForge => {
            let (project_id, file_id) =
                parse_curseforge_ids(&binding.project_id, &current.version_id)?;
            petalfall
                .curseforge_client()?
                .mod_file(project_id, file_id)
                .await?
                .and_then(|file| file.file_date)
                .filter(|date| !date.is_empty())
        }
    };
    current.published_at = published;
    Ok(current)
}

/// 整包还要下多少字节：暂存区里已有同样大小的一份（计划时为核对内容下过，或上次更新取消后留下的）时，更新核对
/// 校验值后直接用它，不再下载。
async fn pack_bytes_to_fetch(staging: &StagingDir, pack: &PackFile) -> Result<u64> {
    let path = staging.pack_path();
    match tokio::fs::metadata(&path).await {
        Ok(meta) if meta.is_file() && meta.len() == pack.size => Ok(0),
        Ok(_) => Ok(pack.size),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(pack.size),
        Err(source) => Err(petalfall_base::Error::Io { path, source }.into()),
    }
}

/// 更新任务的步骤表。版本线或加载器版本变了时，新版本的文件与目标的原版、加载器同时下，合成「下载」一步，
/// Forge / NeoForge 另有排队与执行安装器；两路的守卫开跑前就拿好，取原版元数据算在下载这一步里，不单列。
fn update_phases(line: &LineChange, loader: Option<PackLoaderKind>) -> Vec<InstallPhase> {
    use InstallPhase::*;
    if matches!(line, LineChange::Same) {
        return vec![ModpackSyncPlan, ModpackSyncFetch, ModpackSyncApply];
    }
    let mut plan = vec![ModpackSyncPlan, Downloads];
    if let Some(PackLoaderKind::Forge | PackLoaderKind::NeoForge) = loader {
        plan.extend([LoaderQueue, LoaderProcessors]);
    }
    plan.push(ModpackSyncApply);
    plan
}

/// 暂存区还要放下的字节：要放入的文件，远程下载的与从包里解出的都算。整包在复核时已经下好；换下来的旧文件同卷
/// 改名进备份，不占新的空间。
pub(super) fn staged_bytes(items: &[PlanItem]) -> u64 {
    items
        .iter()
        .filter(|item| matches!(item.action, Action::Add | Action::Replace { .. }))
        .map(|item| item.size)
        .sum()
}

/// 更新做完后改订阅：降级写暂停，免得之后的检查又把玩家刚选的旧版本推回新版；下架信号指向别的版本时清掉，
/// 换走之后它说的已不是当前版本；见过的最晚发布时刻取较晚的（发布时刻按字符串比，与新版本检查同一口径）。
pub(crate) fn settle_subscription(
    subscription: &mut Subscription,
    target: &VersionRef,
    downgrade: bool,
    now: u64,
) {
    if downgrade {
        subscription.paused = Some(Pause {
            reason: Lenient::Known(PauseReason::Downgrade),
            at: now,
            extra: Default::default(),
        });
    }
    if subscription
        .delisted
        .as_ref()
        .is_some_and(|signal| signal.version_id != target.version_id)
    {
        subscription.delisted = None;
    }
    subscription.clear_takedown_ack();
    if let Some(published) = &target.published_at
        && subscription
            .latest_seen_published_at
            .as_deref()
            .is_none_or(|seen| seen < published.as_str())
    {
        subscription.latest_seen_published_at = Some(published.clone());
    }
}

/// 应用日志写下之前的几段里，平台请求不经下载池、自己不看令牌：取消后立即放弃等待，不等平台慢慢回。只包丢下也不
/// 留半截改动的段落（读盘、问平台、往暂存区里下、排日志步骤）；暂存文件与装加载器经下载池自己响应取消，收拾完再
/// 返回，不在这里丢。
pub(super) async fn until_cancelled<T>(
    petalfall: &Petalfall,
    work: impl Future<Output = Result<T>>,
) -> Result<T> {
    match petalfall.cancel_token() {
        Some(token) => token
            .run_until_cancelled(work)
            .await
            .unwrap_or_else(|| Err(cancelled())),
        None => work.await,
    }
}

pub(super) fn stop_if_cancelled(petalfall: &Petalfall) -> Result<()> {
    if petalfall.is_cancelled() {
        return Err(cancelled());
    }
    Ok(())
}

fn cancelled() -> CoreError {
    petalfall_modpack::Error::Cancelled.into()
}

#[cfg(test)]
mod tests;
