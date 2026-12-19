//! 下载源测速：对各候选源打一次轻量探针，按首字节时间排出先后，并在进程内缓存一段时间。
//!
//! [`SourceSpeedCache`] 只管「测」与「记」，不认识上层的下载源策略：哪些档位需要测速、测不出来时
//! 退回什么顺序（兜底顺序）都由调用方以 `fallback` 传入。

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use petalfall_base::mirror::MirrorSource;

use crate::error::Result;
use crate::source::{MirrorResolver, SourceResolver, order_by_latency, probe_latencies};

/// 单个源的探针超时。给一个字节都要三秒的源，排序上让它输就是了，没必要等到 HTTP 客户端的
/// 连接超时。
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// 测速结论的有效期。玩家会换网络（家宽、校园网、热点、代理），BMCLAPI 背后的节点状况也变得快，
/// 半小时前测出的快慢已不足为凭。测速只在生成下载计划时发生，一次装机在开头测一轮、之后各处共用
/// 这份结论，所以缩短有效期不会让同一次装机多测；过期后下一次生成计划时重测，代价是一轮几百毫秒的探针。
const SPEED_TTL: Duration = Duration::from_secs(10 * 60);

/// 下载源测速结论的进程内缓存。
///
/// 刻意不落盘：测速量的是「此刻这条线路」，玩家的网络会换（家宽、校园网、热点、代理），把昨天的
/// 结论读回来复用等于拿一个可能已失效的判断替玩家做决定。重启即重测，成本是一轮几百毫秒的探针。
///
/// 结论失效有三种途径：超过有效期、换上一份新的空缓存（[`renewed`](Self::renewed)）、进程退出。
pub struct SourceSpeedCache {
    /// 探针打的样本地址（官方地址，按 `resolver` 解析到各源）。
    sample_url: String,
    resolver: Arc<dyn SourceResolver>,
    ttl: Duration,
    probe_timeout: Duration,
    latest: Mutex<Option<Measurement>>,
    /// 同一时刻只允许一轮探测。装机流程会从多处取顺序，没有这道闸就是同一轮网况被反复打探针。
    probe_gate: tokio::sync::Mutex<()>,
}

/// 一轮至少有一个源回了话的测量。
struct Measurement {
    latencies: Vec<(MirrorSource, Option<Duration>)>,
    taken_at: Instant,
}

impl SourceSpeedCache {
    /// 生产构造：按镜像改写表把 `sample_url` 解析到各源，探针超时 3 秒，结论有效 10 分钟。
    ///
    /// `sample_url` 应选两侧都最热、且在镜像改写表里有对应条目的官方地址（如版本清单）：镜像对
    /// 冷门产物是回源拉取，拿它测出来的是回源耗时而不是线路质量；没有镜像条目的地址在两个源上解析
    /// 成同一个端点，测速就成了自己跟自己比。
    pub fn new(sample_url: impl Into<String>) -> Self {
        Self::with_probe(
            sample_url,
            Arc::new(MirrorResolver),
            SPEED_TTL,
            PROBE_TIMEOUT,
        )
    }

    /// 注入解析器与两个时限构造（测试把各源指向不同的本地服务器）。
    pub fn with_probe(
        sample_url: impl Into<String>,
        resolver: Arc<dyn SourceResolver>,
        ttl: Duration,
        probe_timeout: Duration,
    ) -> Self {
        Self {
            sample_url: sample_url.into(),
            resolver,
            ttl,
            probe_timeout,
            latest: Mutex::new(None),
            probe_gate: tokio::sync::Mutex::new(()),
        }
    }

    /// 当前该用的候选顺序：有未过期且覆盖 `fallback` 全部源的结论，就按实测时延重排 `fallback`；
    /// 否则原样返回 `fallback`。
    ///
    /// 纯读缓存，不发请求：装配下载池是同步路径，不能在这里等网络。
    pub fn order_now(&self, fallback: &[MirrorSource]) -> Vec<MirrorSource> {
        self.fresh_order(fallback)
            .unwrap_or_else(|| fallback.to_vec())
    }

    /// 是否持有未过期的结论。
    pub fn is_fresh(&self) -> bool {
        self.lock()
            .as_ref()
            .is_some_and(|measurement| measurement.taken_at.elapsed() < self.ttl)
    }

    /// 取候选顺序：缓存可用就直接用，否则对 `fallback` 里的源现测一轮并记下结论。
    ///
    /// 有一轮探测在途时，后到的调用等它测完直接用它的结论（最多多等一个探针超时），不叠第二轮。
    /// 探针全部超时或非 2xx 时返回 `fallback` 且不写缓存：那时排出来的只是入参原序，不是测量结果，
    /// 缓存它等于把噪声当结论用十分钟。单个源探不通不是错误，它在结果里沉底。
    ///
    /// 返回 `Err` 只有两种情况：样本地址在某个源上解析失败（此时不发任何探针），或探测后台任务
    /// 异常终止。
    pub async fn measured_order(
        &self,
        client: &reqwest::Client,
        fallback: &[MirrorSource],
    ) -> Result<Vec<MirrorSource>> {
        if let Some(order) = self.fresh_order(fallback) {
            return Ok(order);
        }
        let _gate = self.probe_gate.lock().await;
        // 等闸期间前一轮可能已经测完。
        if let Some(order) = self.fresh_order(fallback) {
            return Ok(order);
        }

        let measured = probe_latencies(
            client,
            &self.sample_url,
            fallback,
            self.resolver.as_ref(),
            self.probe_timeout,
        )
        .await?;
        // 各源探不通的原因已由 probe_latencies 逐个记下，这里只记结论。
        if measured.iter().all(|(_, latency)| latency.is_none()) {
            tracing::warn!(
                order = ?names(fallback),
                "所有下载源探针均未返回，本次按兜底顺序下载且不写缓存"
            );
            return Ok(fallback.to_vec());
        }

        let order = order_by_latency(measured.clone());
        tracing::info!(
            probes = ?measured
                .iter()
                .map(|&(source, latency)| (source.display_name(), latency))
                .collect::<Vec<_>>(),
            order = ?names(&order),
            "下载源测速完成，按首字节时间排定先后"
        );
        *self.lock() = Some(Measurement {
            latencies: measured,
            taken_at: Instant::now(),
        });
        Ok(order)
    }

    /// 测法相同、还没有结论的一份新缓存。改了代理之后用它换下原来那份，下次取顺序时重测。
    ///
    /// 不在原缓存上清空：改代理之前开始的任务仍用旧客户端、仍拿着原来那份，在途的或之后再测的一轮会把经旧线路
    /// 测出的结论写回去，新任务又照它排先后。
    pub fn renewed(&self) -> Self {
        Self::with_probe(
            self.sample_url.clone(),
            self.resolver.clone(),
            self.ttl,
            self.probe_timeout,
        )
    }

    /// 用未过期的结论重排 `fallback`；结论过期、缺失或没测过其中某个源时返回 `None`。
    fn fresh_order(&self, fallback: &[MirrorSource]) -> Option<Vec<MirrorSource>> {
        let latest = self.lock();
        let measurement = latest
            .as_ref()
            .filter(|measurement| measurement.taken_at.elapsed() < self.ttl)?;
        let ranked = fallback
            .iter()
            .map(|&source| {
                measurement
                    .latencies
                    .iter()
                    .find(|(measured, _)| *measured == source)
                    .map(|&(_, latency)| (source, latency))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(order_by_latency(ranked))
    }

    fn lock(&self) -> MutexGuard<'_, Option<Measurement>> {
        // 锁内只有整值赋值与查找，不会留下半截状态；别处 panic 毒化了锁，照常读写即可。
        self.latest.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// 源的先后换成名字，进日志用。
fn names(sources: &[MirrorSource]) -> Vec<&'static str> {
    sources.iter().map(|source| source.display_name()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_cache_keeps_conclusions_for_ten_minutes() {
        let cache = SourceSpeedCache::new(
            "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json",
        );
        assert_eq!(cache.ttl, Duration::from_secs(600));
        assert_eq!(cache.probe_timeout, Duration::from_secs(3));
        assert!(!cache.is_fresh(), "刚建好时没有结论");
    }
}
