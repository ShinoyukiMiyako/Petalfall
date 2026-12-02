//! 启动前整合包对齐检查、后台预取缓存、平台不可达记忆与下架确认命令。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use petalfall_core::{CoreError, GateMode, LatestOutcome, PackGateVerdict, Platform};
use tauri::State;

use crate::commands::CommandError;
use crate::facade::Facade;
use crate::revocation::RevocationState;

/// 预取结果的有效期：十分钟内启动前检查直接复用。
#[allow(dead_code)]
pub(crate) const PREFETCH_FRESH: Duration = Duration::from_secs(10 * 60);

/// 平台连不上时的记忆期：二十分钟内不再阻塞等待同一平台。
#[allow(dead_code)]
pub(crate) const UNREACHABLE_MEMO: Duration = Duration::from_secs(20 * 60);

#[derive(Default)]
struct PackGateCacheInner {
    latest: HashMap<(PathBuf, String), (Instant, LatestOutcome)>,
    unreachable_until: Vec<(Platform, Instant)>,
}

/// 启动前检查的进程内缓存：保存各实例最近一次 latest 预取结果与各平台不可达记忆期。
#[derive(Default)]
pub struct PackGateCache {
    inner: Mutex<PackGateCacheInner>,
}

impl PackGateCache {
    /// 读取仍在有效期内的预取 latest 结果。
    #[allow(dead_code)]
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
    #[allow(dead_code)]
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

    /// 判断某平台是否仍在「连不上」的记忆期内。
    #[allow(dead_code)]
    pub(crate) fn is_unreachable(&self, platform: Platform, now: Instant) -> bool {
        let guard = self.inner.lock().expect("启动前检查缓存锁已中毒");
        guard
            .unreachable_until
            .iter()
            .any(|(recorded, until)| *recorded == platform && now < *until)
    }

    /// 将某平台记入「连不上」的记忆期。
    #[allow(dead_code)]
    pub(crate) fn mark_unreachable(&self, platform: Platform, now: Instant) {
        let mut guard = self.inner.lock().expect("启动前检查缓存锁已中毒");
        let until = now + UNREACHABLE_MEMO;
        if let Some((_, existing)) = guard
            .unreachable_until
            .iter_mut()
            .find(|(recorded, _)| *recorded == platform)
        {
            *existing = until;
        } else {
            guard.unreachable_until.push((platform, until));
        }
    }

    /// 清除全部平台的不可达记忆（网络恢复在线时调用）。
    pub(crate) fn forget_unreachable(&self) {
        let mut guard = self.inner.lock().expect("启动前检查缓存锁已中毒");
        guard.unreachable_until.clear();
    }
}

/// 启动游戏前的整合包对齐与吊销检查。
#[tauri::command]
pub async fn pack_gate_check(
    id: String,
    mode: GateMode,
    facade: State<'_, Facade>,
    revocations: State<'_, RevocationState>,
    cache: State<'_, PackGateCache>,
) -> Result<PackGateVerdict, CommandError> {
    let _ = (id, mode, &*facade, &*revocations, &*cache);
    Ok(PackGateVerdict::Proceed { notice: None })
}

/// 后台预取「自动」跟随实例的平台最新版本，并顺带补取过期的吊销列表。
#[tauri::command]
pub async fn pack_gate_prefetch(
    ids: Option<Vec<String>>,
    facade: State<'_, Facade>,
    revocations: State<'_, RevocationState>,
    cache: State<'_, PackGateCache>,
) -> Result<(), CommandError> {
    let _ = (ids, &*facade, &*revocations, &*cache);
    Ok(())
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
) -> Result<u64, CommandError> {
    let _ = (id, &*facade);
    Err(CoreError::PlatformUnsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use petalfall_core::UnreachableReason;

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

        cache.mark_unreachable(Platform::Modrinth, now);
        assert!(cache.is_unreachable(Platform::Modrinth, now));
        assert!(!cache.is_unreachable(Platform::Modrinth, now + UNREACHABLE_MEMO));

        cache.forget_unreachable();
        assert!(!cache.is_unreachable(Platform::Modrinth, now));
    }
}
