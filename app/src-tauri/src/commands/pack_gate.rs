//! 启动前整合包对齐检查、后台预取缓存、平台不可达记忆与下架确认命令。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use petalfall_core::{
    read_instance_modpack, CoreError, FollowLevel, GateInputs, GateMode, LatestOutcome,
    PackGateVerdict, Petalfall, Platform, RevocationList, SwitchState, UnreachableReason,
};
use semver::Version;
use tauri::{AppHandle, Manager, State};

use crate::commands::instances::{InstanceActivity, InstanceLocks};
use crate::commands::CommandError;
use crate::facade::Facade;
use crate::revocation::{RevocationState, REVOCATION_FETCH_BUDGET};

/// 预取结果的有效期：十分钟内启动前检查直接复用。
pub(crate) const PREFETCH_FRESH: Duration = Duration::from_secs(10 * 60);

/// 平台连不上时的记忆期：二十分钟内不再阻塞等待同一平台。
pub(crate) const UNREACHABLE_MEMO: Duration = Duration::from_secs(20 * 60);

#[derive(Default)]
struct PackGateCacheInner {
    latest: HashMap<(PathBuf, String), (Instant, LatestOutcome)>,
    unreachable_until: Vec<(Platform, Instant, UnreachableReason)>,
}

/// 启动前检查的进程内缓存：保存各实例最近一次 latest 预取结果与各平台不可达记忆期。
#[derive(Default)]
pub struct PackGateCache {
    inner: Mutex<PackGateCacheInner>,
}

impl PackGateCache {
    /// 读取仍在有效期内的预取 latest 结果。
    pub(crate) fn get_latest(
        &self,
        game_dir: &Path,
        instance_id: &str,
        now: Instant,
    ) -> Option<LatestOutcome> {
        let guard = self.inner.lock().expect("启动前检查缓存锁已中毒");
        let (recorded_at, outcome) = guard
            .latest
            .get(&(game_dir.to_path_buf(), instance_id.to_owned()))?;
        (now.saturating_duration_since(*recorded_at) < PREFETCH_FRESH).then(|| outcome.clone())
    }

    /// 写入某实例最新的 latest 结果。
    pub(crate) fn put_latest(
        &self,
        game_dir: PathBuf,
        instance_id: String,
        outcome: LatestOutcome,
        now: Instant,
    ) {
        let mut guard = self.inner.lock().expect("启动前检查缓存锁已中毒");
        guard.latest.insert((game_dir, instance_id), (now, outcome));
    }

    /// 若某平台仍在「连不上」记忆期内，返回当时记录的不可达原因。
    pub(crate) fn unreachable_reason(
        &self,
        platform: Platform,
        now: Instant,
    ) -> Option<UnreachableReason> {
        let guard = self.inner.lock().expect("启动前检查缓存锁已中毒");
        guard
            .unreachable_until
            .iter()
            .find(|(recorded, until, _)| *recorded == platform && now < *until)
            .map(|(_, _, reason)| *reason)
    }

    /// 将某平台及原因记入「连不上」的记忆期。
    pub(crate) fn mark_unreachable(
        &self,
        platform: Platform,
        reason: UnreachableReason,
        now: Instant,
    ) {
        let mut guard = self.inner.lock().expect("启动前检查缓存锁已中毒");
        let until = now + UNREACHABLE_MEMO;
        if let Some((_, existing_until, existing_reason)) = guard
            .unreachable_until
            .iter_mut()
            .find(|(recorded, _, _)| *recorded == platform)
        {
            *existing_until = until;
            *existing_reason = reason;
        } else {
            guard.unreachable_until.push((platform, until, reason));
        }
    }

    /// 清除全部平台的不可达记忆（网络恢复在线时调用）。
    pub(crate) fn forget_unreachable(&self) {
        let mut guard = self.inner.lock().expect("启动前检查缓存锁已中毒");
        guard.unreachable_until.clear();
    }
}

/// 读取当前内存/本机已验签的吊销列表，并按本启动器版本计算生效的远程开关状态。
pub(crate) async fn active_revocations_and_switches(
    facade: &Facade,
    revocations: &RevocationState,
    launcher_version: &Version,
) -> (Option<Arc<RevocationList>>, SwitchState) {
    let list = revocations.current(facade).await;
    let switches = list
        .as_ref()
        .map(|active| active.switches_for(launcher_version))
        .unwrap_or_default();
    (list, switches)
}

/// 解析实例已绑定的平台来源（平台与非空工程 id 均存在才视为平台整合包）。
pub(crate) async fn instance_platform_binding(
    petalfall: &Petalfall,
    id: &str,
) -> Option<(Platform, String)> {
    let dir = petalfall.instance_dir(id).ok()?;
    let modpack = read_instance_modpack(&dir).await.ok()??;
    let platform = modpack.platform?;
    let project_id = modpack
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())?
        .to_owned();
    Some((platform, project_id))
}

/// 检查 `stop_apply` / `stop_source(platform)` 是否暂停了当前平台的计划、更新或续做操作。
pub(crate) fn ensure_apply_allowed(
    switches: &SwitchState,
    platform: Option<Platform>,
) -> Result<(), CommandError> {
    if switches.stop_apply {
        return Err(CoreError::PackUpdatesSuspended {
            scope: "apply",
            platform: None,
        }
        .into());
    }
    if let Some(platform) = platform {
        if switches.stopped_sources.contains(&platform) {
            return Err(CoreError::PackUpdatesSuspended {
                scope: "source",
                platform: Some(platform),
            }
            .into());
        }
    }
    Ok(())
}

/// 检查 `stop_source(platform)` 是否暂停了当前平台的来源检查。
pub(crate) fn ensure_source_allowed(
    switches: &SwitchState,
    platform: Option<Platform>,
) -> Result<(), CommandError> {
    if let Some(platform) = platform {
        if switches.stopped_sources.contains(&platform) {
            return Err(CoreError::PackUpdatesSuspended {
                scope: "source",
                platform: Some(platform),
            }
            .into());
        }
    }
    Ok(())
}

/// 检查指定工程或目标版本是否命中吊销列表；命中时返回 `pack_revoked`（工程优先于版本）。
pub(crate) fn ensure_target_not_revoked(
    revocations: Option<&RevocationList>,
    instance_id: &str,
    platform: Platform,
    project_id: &str,
    version_id: &str,
) -> Result<(), CommandError> {
    let Some(list) = revocations else {
        return Ok(());
    };
    if list
        .projects
        .iter()
        .any(|entry| entry.platform == platform && entry.project_id == project_id)
    {
        return Err(CoreError::PackRevoked {
            id: instance_id.to_owned(),
            scope: "project",
        }
        .into());
    }
    if list.is_version_revoked(platform, project_id, version_id) {
        return Err(CoreError::PackRevoked {
            id: instance_id.to_owned(),
            scope: "version",
        }
        .into());
    }
    Ok(())
}

/// 检查自托管签名整合包当前绑定的签名密钥是否命中吊销列表；命中时返回 `pack_revoked`（`scope = "signer"`）。
pub(crate) async fn ensure_signed_not_revoked(
    petalfall: &Petalfall,
    revocations: Option<&RevocationList>,
    instance_id: &str,
) -> Result<(), CommandError> {
    let Some(list) = revocations else {
        return Ok(());
    };
    if petalfall
        .is_instance_signer_revoked(instance_id, list)
        .await
    {
        return Err(CoreError::PackRevoked {
            id: instance_id.to_owned(),
            scope: "signer",
        }
        .into());
    }
    Ok(())
}

/// 启动游戏前的整合包对齐与吊销检查。
#[tauri::command]
pub async fn pack_gate_check(
    app: AppHandle,
    id: String,
    mode: GateMode,
    facade: State<'_, Facade>,
    revocations: State<'_, RevocationState>,
    cache: State<'_, PackGateCache>,
    locks: State<'_, InstanceLocks>,
) -> Result<PackGateVerdict, CommandError> {
    pack_gate_check_with(
        &facade,
        &revocations,
        &cache,
        &locks,
        &app.package_info().version,
        &id,
        mode,
        Instant::now(),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn pack_gate_check_with(
    facade: &Facade,
    revocations: &RevocationState,
    cache: &PackGateCache,
    locks: &InstanceLocks,
    launcher_version: &Version,
    id: &str,
    mode: GateMode,
    now: Instant,
) -> Result<PackGateVerdict, CommandError> {
    let id = id.trim();
    if id.is_empty() {
        return Err(CommandError::invalid_argument("id 不能为空"));
    }
    let snapshot = facade.snapshot().await;
    let dir = snapshot.instance_dir(id)?;
    let _guard = locks
        .in_dir(snapshot.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    let modpack = read_instance_modpack(&dir).await?;
    let platform = modpack.as_ref().and_then(|info| {
        info.platform.filter(|_| {
            info.project_id
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
        })
    });
    let is_signed = petalfall_core::pack_signed::read_binding(&dir)
        .await?
        .is_some();
    if platform.is_none() && !is_signed {
        return Ok(PackGateVerdict::Proceed {
            notice: None,
            signed: None,
        });
    }

    // 仅在完整检查模式且实例来自平台或签名档时尝试补取过期吊销列表；LocalOnly 保持纯本地不联网。
    if mode == GateMode::Full {
        let _ = revocations
            .refresh_if_stale(facade, REVOCATION_FETCH_BUDGET)
            .await;
    }
    let (revocation_list, switches) =
        active_revocations_and_switches(facade, revocations, launcher_version).await;

    // 自托管签名整合包不走预取缓存，也不计入平台不可达记忆期。
    if is_signed {
        let result = snapshot
            .pack_gate(
                id,
                mode,
                GateInputs {
                    revocations: revocation_list.as_deref(),
                    switches: &switches,
                    cached_latest: None,
                    platform_unreachable: None,
                },
            )
            .await?;
        return Ok(result.verdict);
    }

    let platform = platform.expect("已确认存在平台来源");
    let cached_latest = cache.get_latest(snapshot.game_dir(), id, now);
    let platform_unreachable = cache.unreachable_reason(platform, now);

    let result = snapshot
        .pack_gate(
            id,
            mode,
            GateInputs {
                revocations: revocation_list.as_deref(),
                switches: &switches,
                cached_latest: cached_latest.as_ref(),
                platform_unreachable,
            },
        )
        .await?;

    if let Some(fresh) = result.fresh_latest {
        cache.put_latest(snapshot.game_dir().to_path_buf(), id.to_owned(), fresh, now);
    }
    if let Some((down_platform, reason)) = result.unreachable {
        cache.mark_unreachable(down_platform, reason, now);
    }

    Ok(result.verdict)
}

/// 后台预取「自动」跟随实例的平台最新版本，并顺带补取过期的吊销列表。
#[tauri::command]
pub async fn pack_gate_prefetch(
    app: AppHandle,
    ids: Option<Vec<String>>,
    _facade: State<'_, Facade>,
    _revocations: State<'_, RevocationState>,
    _cache: State<'_, PackGateCache>,
) -> Result<(), CommandError> {
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let facade = handle.state::<Facade>();
        let revocations = handle.state::<RevocationState>();
        let cache = handle.state::<PackGateCache>();
        pack_gate_prefetch_with(
            &facade,
            &revocations,
            &cache,
            &handle.package_info().version,
            ids,
            Instant::now(),
        )
        .await;
    });
    Ok(())
}

pub(crate) async fn pack_gate_prefetch_with(
    facade: &Facade,
    revocations: &RevocationState,
    cache: &PackGateCache,
    launcher_version: &Version,
    ids: Option<Vec<String>>,
    now: Instant,
) {
    let _ = revocations
        .refresh_if_stale(facade, REVOCATION_FETCH_BUDGET)
        .await;
    let (_list, switches) =
        active_revocations_and_switches(facade, revocations, launcher_version).await;
    if switches.stop_apply || switches.stop_auto {
        return;
    }

    let petalfall = facade.snapshot().await;
    let targets: Vec<String> = match ids {
        Some(list) => list,
        None => match petalfall.list_instances().await {
            Ok(instances) => instances.into_iter().map(|inst| inst.id).collect(),
            Err(err) => {
                tracing::warn!(error = %err, "后台预取列举实例失败");
                return;
            }
        },
    };

    for id in targets {
        // 隐私约束：自托管签名整合包绝不参与后台预取或后台轮询，只在点启动与手动检查更新时请求服主服务器。
        if let Ok(dir) = petalfall.instance_dir(&id) {
            if petalfall_core::pack_signed::read_binding(&dir)
                .await
                .ok()
                .flatten()
                .is_some()
            {
                continue;
            }
        }
        let Ok(status) = petalfall.modpack_sync_status(&id).await else {
            continue;
        };
        let Some(binding) = status.binding else {
            continue;
        };
        if status.level != FollowLevel::Auto || status.paused.is_some() {
            continue;
        }
        if switches.stopped_sources.contains(&binding.platform) {
            continue;
        }
        if cache.get_latest(petalfall.game_dir(), &id, now).is_some()
            || cache.unreachable_reason(binding.platform, now).is_some()
        {
            continue;
        }

        match petalfall.prefetch_pack_latest(&id).await {
            Ok(Some((platform, LatestOutcome::Unreachable { reason }))) => {
                cache.mark_unreachable(platform, reason, now);
            }
            Ok(Some((_, outcome))) => {
                cache.put_latest(petalfall.game_dir().to_path_buf(), id, outcome, now);
            }
            Ok(None) => {}
            Err(err) => {
                tracing::warn!(id = %id, error = %err, "后台预取整合包最新版本失败");
                if matches!(err, CoreError::ModPlatform(_) | CoreError::Fetch { .. }) {
                    cache.mark_unreachable(binding.platform, UnreachableReason::Network, now);
                }
            }
        }
    }
}

/// 清除所有平台的不可达记忆。
#[tauri::command]
pub async fn pack_gate_forget_unreachable(
    cache: State<'_, PackGateCache>,
) -> Result<(), CommandError> {
    cache.forget_unreachable();
    Ok(())
}

/// 记录玩家在下架提示中选择了「仍然按现有文件启动」，返回七天免询问到期时刻（Unix 毫秒）。
#[tauri::command]
pub async fn pack_gate_acknowledge_takedown(
    id: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<u64, CommandError> {
    pack_gate_acknowledge_takedown_with(&facade, &locks, &id, current_unix_ms()).await
}

pub(crate) async fn pack_gate_acknowledge_takedown_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    now_ms: u64,
) -> Result<u64, CommandError> {
    let id = id.trim();
    if id.is_empty() {
        return Err(CommandError::invalid_argument("id 不能为空"));
    }
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    Ok(petalfall.acknowledge_takedown(id, now_ms).await?)
}

fn current_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use petalfall_core::pack_sync::store::{self, AutoConsent, DelistKind, DelistSignal, Lenient};
    use petalfall_core::{
        InstanceModpack, PackFormat, PackGateNotice, PackLoader, PackLoaderKind, PetalfallConfig,
    };
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn facade_in(root: &Path, base: &str) -> Facade {
        let data_dir = root.join("data");
        let game_dir = root.join(".minecraft");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&game_dir).unwrap();
        let config = PetalfallConfig {
            game_directory: Some(game_dir),
            ..PetalfallConfig::default()
        };
        let petalfall = Petalfall::open(config, data_dir.clone(), data_dir.join("config.json"))
            .unwrap()
            .with_platform_bases(base, base);
        Facade::new(petalfall)
    }

    async fn create_auto_pack_instance(game_dir: &Path, id: &str) -> PathBuf {
        let dir = game_dir.join("versions").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(format!("{id}.json")),
            serde_json::to_vec(&json!({ "id": id, "type": "release" })).unwrap(),
        )
        .unwrap();
        let modpack = InstanceModpack {
            schema: 1,
            format: PackFormat::Modrinth,
            platform: Some(Platform::Modrinth),
            project_id: Some("Sakura01".into()),
            version_id: Some("Ver12345".into()),
            name: "樱花整合包".into(),
            version: Some("1.0.0".into()),
            minecraft: "1.21.1".into(),
            loader: Some(PackLoader {
                kind: PackLoaderKind::Fabric,
                version: "0.16.10".into(),
            }),
            remote_files: 0,
            override_files: 0,
            installed_at: 1_700_000_000_000,
            recommended_ram_mb: None,
            source_format: None,
        };
        let meta = store::meta_dir(&dir);
        std::fs::create_dir_all(&meta).unwrap();
        std::fs::write(
            meta.join("modpack.json"),
            serde_json::to_vec_pretty(&modpack).unwrap(),
        )
        .unwrap();
        store::update_subscription(&dir, |sub| {
            sub.level = Lenient::Known(FollowLevel::Auto);
            sub.auto_consent = Some(AutoConsent {
                at: 1_700_000_000_000,
                team_id: Some("team1".into()),
                organization_id: None,
                members: vec!["alice".into()],
                author_ids: Vec::new(),
                extra: Default::default(),
            });
            sub.latest_seen_published_at = Some("2026-01-01T00:00:00Z".into());
        })
        .await
        .unwrap();
        dir
    }

    #[test]
    fn cache_tracks_fresh_latest_and_unreachable_window() {
        let cache = PackGateCache::default();
        let now = Instant::now();
        let dir = PathBuf::from("D:/mc");

        cache.put_latest(
            dir.clone(),
            "pack-a".into(),
            LatestOutcome::Unreachable {
                reason: UnreachableReason::Network,
            },
            now,
        );
        assert!(cache.get_latest(&dir, "pack-a", now).is_some());
        assert!(cache
            .get_latest(&dir, "pack-a", now + PREFETCH_FRESH)
            .is_none());

        cache.mark_unreachable(Platform::Modrinth, UnreachableReason::RateLimited, now);
        assert_eq!(
            cache.unreachable_reason(Platform::Modrinth, now),
            Some(UnreachableReason::RateLimited)
        );
        assert_eq!(
            cache.unreachable_reason(Platform::Modrinth, now + UNREACHABLE_MEMO),
            None
        );

        cache.forget_unreachable();
        assert_eq!(cache.unreachable_reason(Platform::Modrinth, now), None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn gate_check_hits_fresh_cache_respects_unreachable_memo_and_forgets_it() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/project/Sakura01/version"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
                "id": "Ver12345",
                "project_id": "Sakura01",
                "name": "樱花 1.0.0",
                "version_number": "1.0.0",
                "version_type": "release",
                "game_versions": ["1.21.1"],
                "loaders": ["fabric"],
                "date_published": "2026-01-01T00:00:00Z",
                "status": "listed",
                "files": [{
                    "hashes": { "sha1": "aa".repeat(20), "sha512": "bb".repeat(64) },
                    "url": "https://cdn.modrinth.com/pack.mrpack",
                    "filename": "pack.mrpack",
                    "primary": true,
                    "size": 100
                }]
            }])))
            .expect(1)
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), &server.uri());
        let game_dir = facade.snapshot().await.game_dir().to_path_buf();
        create_auto_pack_instance(&game_dir, "樱花").await;

        let revocations = RevocationState::for_test(String::new(), vec![]);
        let cache = PackGateCache::default();
        let locks = InstanceLocks::default();
        let ver = Version::new(1, 0, 0);
        let t0 = Instant::now();

        // 首次现查，命中平台 1 次，结果写入十分钟缓存。
        let first = pack_gate_check_with(
            &facade,
            &revocations,
            &cache,
            &locks,
            &ver,
            "樱花",
            GateMode::Full,
            t0,
        )
        .await
        .unwrap();
        assert_eq!(
            first,
            PackGateVerdict::Proceed {
                notice: None,
                signed: None,
            }
        );
        assert_eq!(server.received_requests().await.unwrap().len(), 1);

        // 十分钟内再查直接复用缓存，不再发平台请求。
        let second = pack_gate_check_with(
            &facade,
            &revocations,
            &cache,
            &locks,
            &ver,
            "樱花",
            GateMode::Full,
            t0 + Duration::from_secs(9 * 60),
        )
        .await
        .unwrap();
        assert_eq!(
            second,
            PackGateVerdict::Proceed {
                notice: None,
                signed: None,
            }
        );
        assert_eq!(server.received_requests().await.unwrap().len(), 1);

        // 记入平台不可达记忆期并在缓存过期后检查：直接按原样记录的 UnreachableReason 放行，不现查平台。
        let t_expired = t0 + PREFETCH_FRESH + Duration::from_secs(1);
        cache.mark_unreachable(
            Platform::Modrinth,
            UnreachableReason::RateLimited,
            t_expired,
        );
        let memo_hit = pack_gate_check_with(
            &facade,
            &revocations,
            &cache,
            &locks,
            &ver,
            "樱花",
            GateMode::Full,
            t_expired + Duration::from_secs(60),
        )
        .await
        .unwrap();
        assert!(matches!(
            memo_hit,
            PackGateVerdict::Proceed {
                notice: Some(PackGateNotice::Unreachable {
                    platform: Platform::Modrinth,
                    reason: UnreachableReason::RateLimited,
                    ..
                }),
                ..
            }
        ));
        assert_eq!(server.received_requests().await.unwrap().len(), 1);

        // 清除不可达记忆后生效。
        cache.forget_unreachable();
        assert_eq!(
            cache.unreachable_reason(Platform::Modrinth, t_expired + Duration::from_secs(60)),
            None
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn acknowledge_takedown_records_seven_day_window_and_respects_instance_lock() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), "http://127.0.0.1:9");
        let game_dir = facade.snapshot().await.game_dir().to_path_buf();
        let inst_dir = create_auto_pack_instance(&game_dir, "樱花").await;
        store::update_subscription(&inst_dir, |sub| {
            sub.delisted = Some(DelistSignal {
                kind: Lenient::Known(DelistKind::Version),
                version_id: "Ver12345".into(),
                seen_at: 1_700_000_000_000,
                extra: Default::default(),
            });
        })
        .await
        .unwrap();

        let locks = InstanceLocks::default();
        let busy = locks
            .in_dir(&game_dir)
            .acquire("樱花", InstanceActivity::Installing)
            .unwrap();
        let err = pack_gate_acknowledge_takedown_with(&facade, &locks, "樱花", 1_700_000_100_000)
            .await
            .unwrap_err();
        assert_eq!(err.code, crate::commands::error::code::INSTANCE_BUSY);
        drop(busy);

        let now_ms = 1_700_000_100_000u64;
        let until_ms = pack_gate_acknowledge_takedown_with(&facade, &locks, "樱花", now_ms)
            .await
            .unwrap();
        assert_eq!(until_ms, now_ms + 7 * 24 * 60 * 60 * 1000);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn prefetch_populates_cache_for_auto_instances_without_planning() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/project/Sakura01/version"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
                "id": "Ver12345",
                "project_id": "Sakura01",
                "name": "樱花 1.0.0",
                "version_number": "1.0.0",
                "version_type": "release",
                "game_versions": ["1.21.1"],
                "loaders": ["fabric"],
                "date_published": "2026-01-01T00:00:00Z",
                "status": "listed",
                "files": [{
                    "hashes": { "sha1": "aa".repeat(20), "sha512": "bb".repeat(64) },
                    "url": "https://cdn.modrinth.com/pack.mrpack",
                    "filename": "pack.mrpack",
                    "primary": true,
                    "size": 100
                }]
            }])))
            .expect(1)
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), &server.uri());
        let game_dir = facade.snapshot().await.game_dir().to_path_buf();
        create_auto_pack_instance(&game_dir, "樱花").await;

        let revocations = RevocationState::for_test(String::new(), vec![]);
        let cache = PackGateCache::default();
        let now = Instant::now();
        pack_gate_prefetch_with(
            &facade,
            &revocations,
            &cache,
            &Version::new(1, 0, 0),
            None,
            now,
        )
        .await;

        assert!(matches!(
            cache.get_latest(&game_dir, "樱花", now),
            Some(LatestOutcome::Checked {
                newer: None,
                current_listed: true,
                ..
            })
        ));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn prefetch_preserves_withdrawn_latest_and_unreachable_reason_and_gate_check_holds_lock()
    {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/project/Sakura01/version"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
                "id": "Ver20000",
                "project_id": "Sakura01",
                "name": "樱花 2.0.0",
                "version_number": "2.0.0",
                "version_type": "release",
                "game_versions": ["1.21.1"],
                "loaders": ["fabric"],
                "date_published": "2026-02-01T00:00:00Z",
                "status": "listed",
                "files": [{
                    "hashes": { "sha1": "aa".repeat(20), "sha512": "bb".repeat(64) },
                    "url": "https://cdn.modrinth.com/pack.mrpack",
                    "filename": "pack.mrpack",
                    "primary": true,
                    "size": 100
                }]
            }])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/version/Ver12345"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/project/Sakura01"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "Sakura01",
                "title": "樱花整合包",
                "description": "",
                "project_type": "modpack",
                "downloads": 100
            })))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), &server.uri());
        let game_dir = facade.snapshot().await.game_dir().to_path_buf();
        create_auto_pack_instance(&game_dir, "樱花").await;

        let revocations = RevocationState::for_test(String::new(), vec![]);
        let cache = PackGateCache::default();
        let now = Instant::now();
        pack_gate_prefetch_with(
            &facade,
            &revocations,
            &cache,
            &Version::new(1, 0, 0),
            None,
            now,
        )
        .await;

        // 预取通过 latest_for 保留下架时的 latest 候选。
        assert!(matches!(
            cache.get_latest(&game_dir, "樱花", now),
            Some(LatestOutcome::Withdrawn {
                project_gone: false,
                latest: Some(ref brief),
            }) if brief.version_id == "Ver20000"
        ));

        // pack_gate_check_with 获取 InstanceLocks(Modifying)，与 Deleting 互斥。
        let locks = InstanceLocks::default();
        let deleting = locks
            .in_dir(&game_dir)
            .acquire("樱花", InstanceActivity::Deleting)
            .unwrap();
        let err = pack_gate_check_with(
            &facade,
            &revocations,
            &cache,
            &locks,
            &Version::new(1, 0, 0),
            "樱花",
            GateMode::Full,
            now,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, crate::commands::error::code::INSTANCE_BUSY);
        drop(deleting);

        // 429 不可达时预取按原样记录 UnreachableReason::RateLimited。
        let rate_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/project/Sakura01/version"))
            .respond_with(ResponseTemplate::new(429))
            .mount(&rate_server)
            .await;
        let rate_dir = tempfile::tempdir().unwrap();
        let rate_facade = facade_in(rate_dir.path(), &rate_server.uri());
        let rate_game_dir = rate_facade.snapshot().await.game_dir().to_path_buf();
        create_auto_pack_instance(&rate_game_dir, "樱花").await;
        let rate_cache = PackGateCache::default();
        pack_gate_prefetch_with(
            &rate_facade,
            &revocations,
            &rate_cache,
            &Version::new(1, 0, 0),
            None,
            now,
        )
        .await;
        assert_eq!(
            rate_cache.unreachable_reason(Platform::Modrinth, now),
            Some(UnreachableReason::RateLimited)
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn prefetch_strictly_skips_signed_pack_instances_with_zero_requests() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string("{}"))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), &server.uri());
        let game_dir = facade.snapshot().await.game_dir().to_path_buf();

        let id = "签名测试服";
        let inst_dir = game_dir.join("versions").join(id);
        let meta = store::meta_dir(&inst_dir);
        std::fs::create_dir_all(&meta).unwrap();
        std::fs::write(
            inst_dir.join(format!("{id}.json")),
            serde_json::to_vec(&json!({ "id": id, "type": "release" })).unwrap(),
        )
        .unwrap();
        let key = petalfall_base::minisign::generate_key("pass").unwrap();
        let binding = petalfall_core::pack_signed::SignedBinding {
            schema: petalfall_core::pack_signed::BINDING_SCHEMA,
            manifest_url: format!("{}/manifest.json", server.uri()),
            signer: key.public.as_base64().to_owned(),
            epoch: 1,
            next_key: None,
            backup_keys: Vec::new(),
            mode: petalfall_core::pack_signed::SignedMode::Auto,
            groups: Vec::new(),
            known_groups: Vec::new(),
            confirmed_hosts: Vec::new(),
            allow_lan: true,
            paused: false,
            applied: Some(petalfall_core::pack_signed::ReleaseStamp {
                epoch: 1,
                serial: 1,
            }),
            recommended_memory_mb: None,
            java_major: None,
            subscribed_at: 1_767_225_600,
            checked_at_ms: None,
        };
        std::fs::write(
            meta.join(petalfall_core::pack_signed::BINDING_FILE),
            serde_json::to_vec_pretty(&binding).unwrap(),
        )
        .unwrap();

        let revocations = RevocationState::for_test(String::new(), vec![]);
        let cache = PackGateCache::default();
        let now = Instant::now();
        pack_gate_prefetch_with(
            &facade,
            &revocations,
            &cache,
            &Version::new(1, 0, 0),
            None,
            now,
        )
        .await;

        assert!(
            server.received_requests().await.unwrap().is_empty(),
            "pack_gate_prefetch 绝不能向签名档服务器发起任何网络请求"
        );
        assert!(cache.get_latest(&game_dir, id, now).is_none());

        // 但点启动触发 pack_gate_check 时命中吊销密钥仍立即阻断（且不写缓存）。
        let revoked_state = RevocationState::with_list(
            RevocationList {
                serial: 1,
                issued_at: "2026-12-20T00:00:00Z".into(),
                projects: Vec::new(),
                versions: Vec::new(),
                hashes: Vec::new(),
                signer_keys: vec![key.public.clone()],
                switches: Vec::new(),
            },
            Some(1_700_000_000_000),
        );
        let locks = InstanceLocks::default();
        let verdict = pack_gate_check_with(
            &facade,
            &revoked_state,
            &cache,
            &locks,
            &Version::new(1, 0, 0),
            id,
            GateMode::LocalOnly,
            now,
        )
        .await
        .unwrap();
        assert!(matches!(
            verdict,
            PackGateVerdict::Blocked {
                can_roll_back: false,
                signed: Some(petalfall_core::pack_gate::SignedCheck {
                    block: Some(petalfall_core::pack_gate::SignedBlock::SignerRevoked),
                    ..
                }),
                ..
            }
        ));
    }
}
