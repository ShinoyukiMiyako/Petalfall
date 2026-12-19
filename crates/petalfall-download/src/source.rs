//! 下载源调度：官方源与 BMCLAPI 镜像之间的优先级列表、URL 解析与测速探针。
//!
//! [`SourcePlan`] 持有一组按优先级排列的 [`MirrorSource`]，并通过 [`SourceResolver`] 把一个
//! 官方 URL 展开成一组「候选具体 URL」（去重、保序）。引擎按此列表依次尝试，某源重试耗尽即切换
//! 下一个。一个源在别处有同内容的副本时，副本的地址紧跟在它后面（见 [`SourceResolver::backup`]），副本不算
//! 单独的源，不参与排序与测速。解析器是可注入的接口：生产用 [`MirrorResolver`]（走 petalfall-base 的镜像改写表），
//! 单元测试可注入自定义映射把不同源指向不同的本地 mock 端点。测速结论的缓存见
//! [`crate::speed::SourceSpeedCache`]。

use std::sync::Arc;
use std::time::{Duration, Instant};

use petalfall_base::mirror::{self, MirrorSource};
use tokio::task::JoinSet;

use crate::error::{Error, Result, peer_kind};
use crate::health::SourceHealth;

/// 把「官方 URL + 下载源」解析为该源上的具体请求 URL。
pub trait SourceResolver: Send + Sync {
    /// 解析。非法 URL 等应返回错误而非静默兜底。
    fn resolve(&self, url: &str, source: MirrorSource) -> Result<String>;

    /// 该源取不到时接着试的副本地址，没有就返回 `None`。
    fn backup(&self, _url: &str, _source: MirrorSource) -> Result<Option<String>> {
        Ok(None)
    }
}

/// 生产用解析器：直接套用 [`petalfall_base::mirror::rewrite`] 的官方与 BMCLAPI 之间的改写规则，
/// BMCLAPI 的副本是高校镜像站联合（[`petalfall_base::mirror::mirrorz_url`]）。
pub struct MirrorResolver;

impl SourceResolver for MirrorResolver {
    fn resolve(&self, url: &str, source: MirrorSource) -> Result<String> {
        Ok(mirror::rewrite(url, source)?)
    }

    fn backup(&self, url: &str, source: MirrorSource) -> Result<Option<String>> {
        Ok(match source {
            MirrorSource::Official => None,
            MirrorSource::BmclApi => mirror::mirrorz_url(url)?,
        })
    }
}

/// 下载源优先级方案。
#[derive(Clone)]
pub struct SourcePlan {
    /// 按优先级排列的下载源，引擎从头到尾依次尝试。
    pub sources: Vec<MirrorSource>,
    resolver: Arc<dyn SourceResolver>,
    /// 挂了健康表时，候选里冷却中的主机沉底。下载引擎自己持有健康表，不走这里；走这里的是不经引擎的
    /// 元数据抓取。
    health: Option<Arc<SourceHealth>>,
}

impl std::fmt::Debug for SourcePlan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SourcePlan")
            .field("sources", &self.sources)
            .finish_non_exhaustive()
    }
}

impl Default for SourcePlan {
    /// 默认官方优先、BMCLAPI 兜底：直连可用时走官方，被墙/超时后自动切镜像。
    fn default() -> Self {
        Self::new(vec![MirrorSource::Official, MirrorSource::BmclApi])
    }
}

impl SourcePlan {
    /// 用默认（镜像表）解析器构造。
    pub fn new(sources: Vec<MirrorSource>) -> Self {
        Self {
            sources,
            resolver: Arc::new(MirrorResolver),
            health: None,
        }
    }

    /// 注入自定义解析器构造（测试或特殊源改写场景）。
    pub fn with_resolver(sources: Vec<MirrorSource>, resolver: Arc<dyn SourceResolver>) -> Self {
        Self {
            sources,
            resolver,
            health: None,
        }
    }

    /// 让 [`candidates`](Self::candidates) 按这张健康表把冷却中的主机排到后面。
    pub fn with_health(mut self, health: Arc<SourceHealth>) -> Self {
        self.health = Some(health);
        self
    }

    /// 把一个官方 URL 展开为按优先级排列、去重后的候选 URL 列表。
    ///
    /// 去重很关键：无镜像的域名（如 Modrinth）在所有源下解析结果相同，去重后只尝试一次，
    /// 不做无谓的重复请求；列表恒非空（源为空时回退到原始 URL）。
    pub fn candidates(&self, url: &str) -> Result<Vec<String>> {
        let mut out: Vec<String> = Vec::new();
        for &source in &self.sources {
            let resolved = self.resolver.resolve(url, source)?;
            let backup = self.resolver.backup(url, source)?;
            for candidate in std::iter::once(resolved).chain(backup) {
                if !out.contains(&candidate) {
                    out.push(candidate);
                }
            }
        }
        if out.is_empty() {
            out.push(url.to_owned());
        }
        Ok(match &self.health {
            Some(health) => health.prioritize(out),
            None => out,
        })
    }

    /// `candidate` 是不是跟在某个源后面的副本地址（见 [`SourceResolver::backup`]），而不是源本身的地址。
    pub(crate) fn is_backup(&self, url: &str, candidate: &str) -> Result<bool> {
        for &source in &self.sources {
            if self.resolver.backup(url, source)?.as_deref() == Some(candidate) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// 上报元数据抓取的一次成功：这个候选所在的主机恢复。没挂健康表时什么也不做。
    pub fn record_success(&self, url: &str) {
        if let Some(health) = &self.health {
            health.record_success(url);
        }
    }

    /// 上报元数据抓取的一次失败，`fault` 的含义见 [`SourceHealth::record_failure`]。
    pub fn record_failure(&self, url: &str, fault: bool) {
        if let Some(health) = &self.health {
            health.record_failure(url, fault);
        }
    }
}

/// 按时延升序排序：`Some(时延)` 之间比大小，`None`（探测失败/超时）一律沉到末尾。稳定排序保留同级原序。
pub fn order_by_latency(mut measured: Vec<(MirrorSource, Option<Duration>)>) -> Vec<MirrorSource> {
    use std::cmp::Ordering;
    measured.sort_by(|a, b| match (a.1, b.1) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    });
    measured.into_iter().map(|(source, _)| source).collect()
}

/// 并发对各源发起一次极小的 Range 探测并计时（响应头到达即止，不读响应体）。成功（2xx）记时延，
/// 失败或超时记 `None`，原因各记一行 INFO：一轮测速只有几个源，诊断包里要看得出某个源为什么测不出。
///
/// 并发而非逐个：串行时每个不通的源都要各自等满超时，网络整体不佳（探针全数失败正是这种情形）时
/// 光探测就白搭进「源数 × 超时」，而这段延迟发生在下载开始前，直接计入玩家的等待。
///
/// 返回顺序与 `sources` 一致：[`order_by_latency`] 的稳定排序靠它保留同级源原有的优先级。
/// 解析失败在发出任何探针前整体返回错误；探测任务异常终止返回 [`Error::TaskJoin`]。
pub async fn probe_latencies(
    client: &reqwest::Client,
    sample_url: &str,
    sources: &[MirrorSource],
    resolver: &dyn SourceResolver,
    per_probe_timeout: Duration,
) -> Result<Vec<(MirrorSource, Option<Duration>)>> {
    let targets = sources
        .iter()
        .map(|&source| resolver.resolve(sample_url, source))
        .collect::<Result<Vec<_>>>()?;

    let mut set = JoinSet::new();
    for (index, (source, url)) in sources.iter().copied().zip(targets).enumerate() {
        let client = client.clone();
        set.spawn(async move {
            let started = Instant::now();
            let probe = tokio::time::timeout(
                per_probe_timeout,
                client
                    .get(url.as_str())
                    .header(reqwest::header::RANGE, "bytes=0-0")
                    .send(),
            )
            .await;
            let latency = match probe {
                Ok(Ok(resp)) if resp.status().is_success() => Some(started.elapsed()),
                Ok(Ok(resp)) => {
                    let remote = resp.remote_addr();
                    tracing::info!(
                        source = source.display_name(),
                        %url,
                        status = resp.status().as_u16(),
                        remote = remote.map(tracing::field::display),
                        remote_kind = remote.map(|addr| peer_kind(addr.ip())),
                        "下载源探针返回非 2xx"
                    );
                    None
                }
                Ok(Err(err)) => {
                    tracing::info!(
                        source = source.display_name(),
                        %url,
                        error = %petalfall_base::error_with_causes(&err),
                        "下载源探针失败"
                    );
                    None
                }
                Err(_) => {
                    tracing::info!(
                        source = source.display_name(),
                        %url,
                        timeout_ms = per_probe_timeout.as_millis() as u64,
                        "下载源探针超时"
                    );
                    None
                }
            };
            (index, latency)
        });
    }

    let mut latencies = vec![None; sources.len()];
    while let Some(joined) = set.join_next().await {
        let (index, latency) = joined.map_err(Error::TaskJoin)?;
        latencies[index] = latency;
    }
    Ok(sources.iter().copied().zip(latencies).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_with_health_sinks_a_tripped_host_and_keeps_the_rest_in_order() {
        let official = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
        let mirror = "https://bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json";
        let health = Arc::new(SourceHealth::new());
        let mirror_first = || vec![MirrorSource::BmclApi, MirrorSource::Official];
        let plan = SourcePlan::new(mirror_first()).with_health(health.clone());
        assert_eq!(
            plan.candidates(official).unwrap(),
            vec![mirror.to_owned(), official.to_owned()],
            "都健康时保留原序"
        );

        for _ in 0..3 {
            health.record_failure(mirror, true);
        }

        assert_eq!(
            plan.candidates(official).unwrap(),
            vec![official.to_owned(), mirror.to_owned()]
        );
        assert_eq!(
            SourcePlan::new(mirror_first())
                .candidates(official)
                .unwrap(),
            vec![mirror.to_owned(), official.to_owned()],
            "没挂健康表的方案不受影响"
        );
    }

    #[test]
    fn candidates_dedup_unmapped_host_to_single() {
        // Modrinth 无 BMCLAPI 镜像，官方与镜像解析同一 URL，去重后只剩一个候选。
        let plan = SourcePlan::default();
        let got = plan
            .candidates("https://api.modrinth.com/v2/search?query=sodium")
            .unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0], "https://api.modrinth.com/v2/search?query=sodium");
    }

    const LIBRARY: &str = "https://libraries.minecraft.net/foo/1/foo-1.jar";
    const LIBRARY_BMCL: &str = "https://bmclapi2.bangbang93.com/maven/foo/1/foo-1.jar";
    const LIBRARY_MIRRORZ: &str = "https://mirrors.cernet.edu.cn/bmclapi/foo/1/foo-1.jar";

    /// 源的先后决定候选的先后，MirrorZ 不管哪一档都紧跟 BMCLAPI。
    #[test]
    fn library_candidates_keep_mirrorz_right_after_bmclapi_in_every_order() {
        assert_eq!(
            SourcePlan::default().candidates(LIBRARY).unwrap(),
            [LIBRARY, LIBRARY_BMCL, LIBRARY_MIRRORZ]
        );
        assert_eq!(
            SourcePlan::new(vec![MirrorSource::BmclApi, MirrorSource::Official])
                .candidates(LIBRARY)
                .unwrap(),
            [LIBRARY_BMCL, LIBRARY_MIRRORZ, LIBRARY]
        );
    }

    /// BMCLAPI 有、MirrorZ 没有的地址仍是两个候选。
    #[test]
    fn candidates_outside_the_maven_artifacts_have_no_mirrorz() {
        for (official, bmcl) in [
            (
                "https://resources.download.minecraft.net/e3/e3a1b2c3",
                "https://bmclapi2.bangbang93.com/assets/e3/e3a1b2c3",
            ),
            (
                "https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml",
                "https://bmclapi2.bangbang93.com/maven/net/minecraftforge/forge/maven-metadata.xml",
            ),
        ] {
            assert_eq!(
                SourcePlan::default().candidates(official).unwrap(),
                [official, bmcl]
            );
        }
    }

    /// BMCLAPI 熔断只沉它自己，MirrorZ 留在原位，镜像在前的顺序里由它顶上。
    #[test]
    fn mirrorz_takes_the_lead_when_bmclapi_is_tripped() {
        let health = Arc::new(SourceHealth::new());
        let plan = SourcePlan::new(vec![MirrorSource::BmclApi, MirrorSource::Official])
            .with_health(health.clone());
        for _ in 0..3 {
            health.record_failure(LIBRARY_BMCL, true);
        }
        assert_eq!(
            plan.candidates(LIBRARY).unwrap(),
            [LIBRARY_MIRRORZ, LIBRARY, LIBRARY_BMCL]
        );
    }

    #[test]
    fn empty_sources_fall_back_to_raw_url() {
        let plan = SourcePlan::new(vec![]);
        let got = plan.candidates("https://host/x").unwrap();
        assert_eq!(got, vec!["https://host/x".to_string()]);
    }

    #[test]
    fn order_by_latency_sorts_ascending_failed_last() {
        let measured = vec![
            (MirrorSource::Official, Some(Duration::from_millis(300))),
            (MirrorSource::BmclApi, Some(Duration::from_millis(80))),
        ];
        assert_eq!(
            order_by_latency(measured),
            vec![MirrorSource::BmclApi, MirrorSource::Official]
        );

        let with_failure = vec![
            (MirrorSource::Official, None),
            (MirrorSource::BmclApi, Some(Duration::from_millis(500))),
        ];
        assert_eq!(
            order_by_latency(with_failure),
            vec![MirrorSource::BmclApi, MirrorSource::Official]
        );
    }
}
