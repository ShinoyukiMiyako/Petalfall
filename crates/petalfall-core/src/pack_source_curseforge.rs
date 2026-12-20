//! CurseForge 平台整合包的最新版本检查、版本列表与文件列表缓存。
//!
//! 整合包文件列表默认不下推加载器与游戏版本，避免平台侧漏掉未贴加载器标签的整合包文件；
//! 若翻到页数上限仍截断，再仅下推版本线的游戏版本重取一次，仍截断则返回 [`UnreachableReason::Incomplete`]。
//! 未截断的全量列表按 `(base_url, project_id)` 缓存 5 分钟；截断后按游戏版本重取且完整的列表按
//! `(base_url, project_id, game_version)` 缓存 5 分钟，互不串线。

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use chrono::{DateTime, FixedOffset};
use petalfall_base::retry::RetryPolicy;
use petalfall_modplatform::{
    CurseForgeClient, CurseForgeFile, CurseForgeFileState, ModVersionInfo, Platform, ReleaseChannel,
};

use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::modpack_follow::{
    LatestOutcome, ModpackVersionBrief, UnreachableReason, VersionLine, brief, mod_loader,
};
use crate::pack_sync::delist::{CurseForgeCurrent, classify_curseforge_current};
use crate::pack_sync::model::{Binding, PackLine, VersionChoice, VersionRef};
use crate::pack_sync::store::ModifiedVersion;

/// CurseForge 整合包版本列表的缓存有效期。
pub(crate) const PACK_LIST_TTL: Duration = Duration::from_secs(5 * 60);

/// 缓存条目上限，超过时先清理过期项。
const PACK_LIST_CACHE_CAPACITY: usize = 256;

/// CurseForge 整合包来源适配入口。
pub(crate) struct CurseForgePackSource;

/// 单次拉取的整合包文件列表及截断标记。
#[derive(Debug, Clone)]
pub(crate) struct PackListing {
    pub(crate) files: Vec<CurseForgeFile>,
    pub(crate) truncated: bool,
}

/// 整合包文件列表的短时缓存：`unfiltered` 按 `(base_url, project_id)` 存，`by_game` 按
/// `(base_url, project_id, game_version)` 存。挂在门面上（[`Petalfall::pack_lists`]）而不是进程全局：
/// 各自新建的门面互不串用，否则两个门面指向同一个地址时会读到对方留下的列表。
#[derive(Debug, Default)]
pub(crate) struct PackListCache {
    unfiltered: Mutex<HashMap<(String, u32), CachedListing>>,
    by_game: Mutex<HashMap<(String, u32, String), CachedListing>>,
}

type CachedListing = (Instant, Arc<PackListing>);

impl CurseForgePackSource {
    /// 把平台错误归类成连不上原因，决定整合包卡与启动前门禁的展示文案。
    pub(crate) fn classify_error(err: &petalfall_modplatform::Error) -> UnreachableReason {
        match err {
            petalfall_modplatform::Error::CurseForgeKeyMissing => UnreachableReason::KeyMissing,
            petalfall_modplatform::Error::Status {
                status: 401 | 403, ..
            } => UnreachableReason::KeyRejected,
            petalfall_modplatform::Error::Status { status: 429, .. } => {
                UnreachableReason::RateLimited
            }
            petalfall_modplatform::Error::Status {
                status: 500..=599, ..
            } => UnreachableReason::ServerError,
            petalfall_modplatform::Error::Status { status: 408, .. } => UnreachableReason::Network,
            petalfall_modplatform::Error::Status { .. } => UnreachableReason::ServerError,
            petalfall_modplatform::Error::Http { .. } => UnreachableReason::Network,
            petalfall_modplatform::Error::Json { .. } => UnreachableReason::Incomplete,
            _ => UnreachableReason::Network,
        }
    }

    /// 拉取整合包文件列表（带 5 分钟缓存）：先不下推任何过滤，截断时再仅下推游戏版本重取一次。
    async fn fetch_listing(
        cache: &PackListCache,
        client: &CurseForgeClient,
        base_url: &str,
        project_id: u32,
        game_version: Option<&str>,
    ) -> std::result::Result<Arc<PackListing>, petalfall_modplatform::Error> {
        let base = normalized_base(base_url);
        let now = Instant::now();
        let unfiltered = match cache_get_unfiltered(cache, &base, project_id, now) {
            Some(cached) => cached,
            None => {
                let list = client.mod_files(project_id, None, None).await?;
                let listing = Arc::new(PackListing {
                    files: list.files,
                    truncated: list.truncated,
                });
                cache_put_unfiltered(
                    cache,
                    base.clone(),
                    project_id,
                    Instant::now(),
                    Arc::clone(&listing),
                );
                listing
            }
        };
        if !unfiltered.truncated {
            return Ok(unfiltered);
        }
        let Some(game_version) = game_version.map(str::trim).filter(|gv| !gv.is_empty()) else {
            return Ok(unfiltered);
        };
        if let Some(cached) =
            cache_get_by_game(cache, &base, project_id, game_version, Instant::now())
        {
            return Ok(cached);
        }
        let list = client
            .mod_files(project_id, None, Some(game_version))
            .await?;
        let listing = Arc::new(PackListing {
            files: list.files,
            truncated: list.truncated,
        });
        if !listing.truncated {
            cache_put_by_game(
                cache,
                base,
                project_id,
                game_version.to_owned(),
                Instant::now(),
                Arc::clone(&listing),
            );
        }
        Ok(listing)
    }

    /// 使用给定客户端执行 CurseForge 整合包最新版本检查。
    async fn latest_with_client(
        cache: &PackListCache,
        client: &CurseForgeClient,
        base_url: &str,
        project_id: u32,
        current: u32,
        line: &PackLine,
        seen_published_at: Option<&str>,
    ) -> Result<LatestOutcome> {
        let listing = match Self::fetch_listing(
            cache,
            client,
            base_url,
            project_id,
            Some(line.minecraft.as_str()),
        )
        .await
        {
            Ok(listing) => listing,
            Err(petalfall_modplatform::Error::Status { status: 404, .. }) => {
                return Ok(LatestOutcome::Withdrawn {
                    project_gone: true,
                    latest: None,
                });
            }
            Err(err) => {
                return Ok(LatestOutcome::Unreachable {
                    reason: Self::classify_error(&err),
                });
            }
        };
        if listing.truncated {
            return Ok(LatestOutcome::Unreachable {
                reason: UnreachableReason::Incomplete,
            });
        }

        let current_class =
            match classify_curseforge_current(client, project_id, current, &listing.files).await {
                Ok(classification) => classification,
                Err(CoreError::ModPlatform(err)) => {
                    return Ok(LatestOutcome::Unreachable {
                        reason: Self::classify_error(&err),
                    });
                }
                Err(err) => return Err(err),
            };

        let (current_file, current_listed) = match current_class {
            CurseForgeCurrent::Listed(file) => (file, true),
            CurseForgeCurrent::HiddenByAuthor(file) => (file, false),
            CurseForgeCurrent::Malware => {
                return Ok(LatestOutcome::PlatformMalware {
                    version_id: current.to_string(),
                });
            }
            CurseForgeCurrent::VersionGone => {
                let channel = listing
                    .files
                    .iter()
                    .find(|file| file.id == current)
                    .map(file_release_channel);
                let latest = pick_latest_usable_on_line(&listing.files, current, line, channel);
                return Ok(LatestOutcome::Withdrawn {
                    project_gone: false,
                    latest,
                });
            }
        };

        let (newer, other_line) =
            pick_newer(&listing.files, &current_file, line, seen_published_at);
        Ok(LatestOutcome::Checked {
            newer,
            other_line,
            current_listed,
            content_changed: false,
        })
    }

    /// 使用给定客户端拉取并整理版本下拉列表：只留状态可用（`Usable`）的文件，按发布时刻新到旧排序。
    async fn versions_with_client(
        cache: &PackListCache,
        client: &CurseForgeClient,
        base_url: &str,
        project_id: u32,
        current: Option<&VersionRef>,
        line: &PackLine,
        modified: &[ModifiedVersion],
    ) -> Result<Vec<VersionChoice>> {
        let listing = Self::fetch_listing(
            cache,
            client,
            base_url,
            project_id,
            Some(line.minecraft.as_str()),
        )
        .await?;
        let current_id = current.map(|current| current.version_id.as_str());
        let current_file_id = current_id.and_then(|id| id.parse::<u32>().ok());
        let current_published = current
            .and_then(|current| parse_rfc3339(current.published_at.as_deref()))
            .or_else(|| {
                let id = current_file_id?;
                listing
                    .files
                    .iter()
                    .find(|file| file.id == id)
                    .and_then(|file| parse_rfc3339(file.file_date.as_deref()))
            });
        let version_line = version_line_of(line);
        let mut sortable: Vec<(Option<DateTime<FixedOffset>>, u32, VersionChoice)> = listing
            .files
            .iter()
            .filter(|file| file.state() == CurseForgeFileState::Usable)
            .map(|file| {
                let published = parse_rfc3339(file.file_date.as_deref());
                let info = file.to_version_info();
                let choice = VersionChoice {
                    same_line: version_line.holds(&info),
                    current: current_id == Some(info.version_id.as_str()),
                    newer: current_published
                        .zip(published)
                        .is_some_and(|(cur, cand)| cand > cur),
                    modified_after_publish: modified
                        .iter()
                        .any(|seen| seen.version_id == info.version_id),
                    brief: brief(info),
                };
                (published, file.id, choice)
            })
            .collect();
        // 平台不保证返回顺序：发布时刻新到旧，同一时刻文件 id 大的在前，缺时刻的排末尾。
        sortable.sort_by(|(time_a, id_a, _), (time_b, id_b, _)| {
            match (time_b, time_a) {
                (Some(tb), Some(ta)) => tb.cmp(ta),
                (Some(_), None) => Ordering::Greater,
                (None, Some(_)) => Ordering::Less,
                (None, None) => Ordering::Equal,
            }
            .then_with(|| id_b.cmp(id_a))
        });
        Ok(sortable.into_iter().map(|(_, _, choice)| choice).collect())
    }
}

impl Petalfall {
    /// 检查 CurseForge 整合包工程的最新候选版本。`line` 来自实例绑定，`current` 为当前文件 id。
    pub(crate) async fn curseforge_pack_latest(
        &self,
        project_id: u32,
        current: u32,
        line: &PackLine,
        seen_published_at: Option<&str>,
    ) -> Result<LatestOutcome> {
        self.curseforge_pack_latest_with_retry(project_id, current, line, seen_published_at, None)
            .await
    }

    /// 同 [`Self::curseforge_pack_latest`]，允许调用方覆盖重试策略（如启动前检查用单次尝试）。
    pub(crate) async fn curseforge_pack_latest_with_retry(
        &self,
        project_id: u32,
        current: u32,
        line: &PackLine,
        seen_published_at: Option<&str>,
        retry: Option<RetryPolicy>,
    ) -> Result<LatestOutcome> {
        self.curseforge_pack_latest_with_http(
            self.http(),
            project_id,
            current,
            line,
            seen_published_at,
            retry,
        )
        .await
    }

    /// 同 [`Self::curseforge_pack_latest_with_retry`]，允许注入门禁专用短超时 HTTP 客户端。
    pub(crate) async fn curseforge_pack_latest_with_http(
        &self,
        http: reqwest::Client,
        project_id: u32,
        current: u32,
        line: &PackLine,
        seen_published_at: Option<&str>,
        retry: Option<RetryPolicy>,
    ) -> Result<LatestOutcome> {
        let client = match self.curseforge_client_with_http(http) {
            Ok(client) => match retry {
                Some(policy) => client.with_retry(policy),
                None => client,
            },
            Err(CoreError::ModPlatform(err)) => {
                return Ok(LatestOutcome::Unreachable {
                    reason: CurseForgePackSource::classify_error(&err),
                });
            }
            Err(err) => return Err(err),
        };
        CurseForgePackSource::latest_with_client(
            &self.pack_lists,
            &client,
            self.curseforge_base(),
            project_id,
            current,
            line,
            seen_published_at,
        )
        .await
    }

    /// CurseForge 整合包的版本下拉列表：只留状态可用（`Usable`）的文件，发布时刻新到旧。
    pub(crate) async fn curseforge_pack_versions(
        &self,
        binding: &Binding,
        current: Option<&VersionRef>,
        line: &PackLine,
        modified: &[ModifiedVersion],
    ) -> Result<Vec<VersionChoice>> {
        let project_id: u32 =
            binding
                .project_id
                .parse()
                .map_err(|_| CoreError::ModVersionNotFound {
                    platform: Platform::CurseForge.display_name(),
                    project_id: binding.project_id.clone(),
                    version_id: "*".to_owned(),
                })?;
        let client = self.curseforge_client()?;
        CurseForgePackSource::versions_with_client(
            &self.pack_lists,
            &client,
            self.curseforge_base(),
            project_id,
            current,
            line,
            modified,
        )
        .await
    }
}

fn normalized_base(base_url: &str) -> String {
    base_url.trim_end_matches('/').to_owned()
}

fn cache_get_unfiltered(
    cache: &PackListCache,
    base: &str,
    project_id: u32,
    now: Instant,
) -> Option<Arc<PackListing>> {
    let mut cache = cache
        .unfiltered
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let key = (base.to_owned(), project_id);
    if let Some((inserted, listing)) = cache.get(&key) {
        if now.saturating_duration_since(*inserted) < PACK_LIST_TTL {
            return Some(Arc::clone(listing));
        }
        cache.remove(&key);
    }
    None
}

fn cache_put_unfiltered(
    cache: &PackListCache,
    base: String,
    project_id: u32,
    now: Instant,
    listing: Arc<PackListing>,
) {
    let mut cache = cache
        .unfiltered
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if cache.len() >= PACK_LIST_CACHE_CAPACITY {
        cache.retain(|_, (inserted, _)| now.saturating_duration_since(*inserted) < PACK_LIST_TTL);
        if cache.len() >= PACK_LIST_CACHE_CAPACITY {
            cache.clear();
        }
    }
    cache.insert((base, project_id), (now, listing));
}

fn cache_get_by_game(
    cache: &PackListCache,
    base: &str,
    project_id: u32,
    game_version: &str,
    now: Instant,
) -> Option<Arc<PackListing>> {
    let mut cache = cache.by_game.lock().unwrap_or_else(PoisonError::into_inner);
    let key = (base.to_owned(), project_id, game_version.to_owned());
    if let Some((inserted, listing)) = cache.get(&key) {
        if now.saturating_duration_since(*inserted) < PACK_LIST_TTL {
            return Some(Arc::clone(listing));
        }
        cache.remove(&key);
    }
    None
}

fn cache_put_by_game(
    cache: &PackListCache,
    base: String,
    project_id: u32,
    game_version: String,
    now: Instant,
    listing: Arc<PackListing>,
) {
    let mut cache = cache.by_game.lock().unwrap_or_else(PoisonError::into_inner);
    if cache.len() >= PACK_LIST_CACHE_CAPACITY {
        cache.retain(|_, (inserted, _)| now.saturating_duration_since(*inserted) < PACK_LIST_TTL);
        if cache.len() >= PACK_LIST_CACHE_CAPACITY {
            cache.clear();
        }
    }
    cache.insert((base, project_id, game_version), (now, listing));
}

fn parse_rfc3339(raw: Option<&str>) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(raw?.trim()).ok()
}

/// CurseForge `releaseType` 映射：1 Release、2 Beta、3 Alpha，缺失或未知按 Alpha（3）。
fn file_release_channel(file: &CurseForgeFile) -> ReleaseChannel {
    file.release_type
        .and_then(ReleaseChannel::from_curseforge)
        .unwrap_or(ReleaseChannel::Alpha)
}

fn version_line_of(line: &PackLine) -> VersionLine<'_> {
    VersionLine {
        minecraft: &line.minecraft,
        loader: line.loader.map(mod_loader),
    }
}

/// 从文件列表里挑同线与他线各自最新的一条可用更新：`(newer, other_line)`。
///
/// 候选要求 `state() == Usable`、发布类型不比当前更不稳定、发布时刻按 RFC 3339 解析严格晚于当前。
/// 取发布时刻最晚的一个，同刻取文件 id 大的。
fn pick_newer(
    files: &[CurseForgeFile],
    current: &CurseForgeFile,
    line: &PackLine,
    seen_published_at: Option<&str>,
) -> (Option<ModpackVersionBrief>, Option<ModpackVersionBrief>) {
    let Some(current_time) =
        parse_rfc3339(current.file_date.as_deref()).or_else(|| parse_rfc3339(seen_published_at))
    else {
        return (None, None);
    };
    let current_channel = file_release_channel(current);
    let version_line = version_line_of(line);
    let mut newer: Option<(DateTime<FixedOffset>, u32, ModVersionInfo)> = None;
    let mut other_line: Option<(DateTime<FixedOffset>, u32, ModVersionInfo)> = None;

    for candidate in files {
        if candidate.state() != CurseForgeFileState::Usable {
            continue;
        }
        let Some(candidate_time) = parse_rfc3339(candidate.file_date.as_deref()) else {
            continue;
        };
        if candidate_time <= current_time {
            continue;
        }
        let info = candidate.to_version_info();
        if !current_channel.admits(info.release_channel) {
            continue;
        }
        let slot = if version_line.holds(&info) {
            &mut newer
        } else {
            &mut other_line
        };
        if slot.as_ref().is_none_or(|(best_time, best_id, _)| {
            (candidate_time, candidate.id) > (*best_time, *best_id)
        }) {
            *slot = Some((candidate_time, candidate.id, info));
        }
    }

    (
        newer.map(|(_, _, info)| brief(info)),
        other_line.map(|(_, _, info)| brief(info)),
    )
}

/// 当前版本已撤下但工程仍在时，挑同线上最新的一个可用文件（不要求比当前晚，供下架提示提供切换入口）。
fn pick_latest_usable_on_line(
    files: &[CurseForgeFile],
    current: u32,
    line: &PackLine,
    channel: Option<ReleaseChannel>,
) -> Option<ModpackVersionBrief> {
    let version_line = version_line_of(line);
    let mut best: Option<(DateTime<FixedOffset>, u32, ModVersionInfo)> = None;
    for candidate in files {
        if candidate.id == current || candidate.state() != CurseForgeFileState::Usable {
            continue;
        }
        let Some(candidate_time) = parse_rfc3339(candidate.file_date.as_deref()) else {
            continue;
        };
        let info = candidate.to_version_info();
        if let Some(channel) = channel
            && !channel.admits(info.release_channel)
        {
            continue;
        }
        if !version_line.holds(&info) {
            continue;
        }
        if best.as_ref().is_none_or(|(best_time, best_id, _)| {
            (candidate_time, candidate.id) > (*best_time, *best_id)
        }) {
            best = Some((candidate_time, candidate.id, info));
        }
    }
    best.map(|(_, _, info)| brief(info))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering as AtomicOrdering};

    use super::*;
    use crate::config::PetalfallConfig;
    use petalfall_modpack::PackLoaderKind;
    use petalfall_modplatform::{MOD_FILES_MAX_PAGES, MOD_FILES_PAGE_SIZE, ModLoader, file_status};
    use serde_json::{Value, json};
    use wiremock::matchers::{method, path, query_param, query_param_is_missing};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// 每次给一个没用过的工程 id。
    fn next_project_id() -> u32 {
        static NEXT: AtomicU32 = AtomicU32::new(910_000);
        NEXT.fetch_add(1, AtomicOrdering::Relaxed)
    }

    fn fast_retry() -> RetryPolicy {
        RetryPolicy {
            max_attempts: 1,
            initial_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(1),
            multiplier: 1.0,
            jitter: false,
        }
    }

    fn line_forge_1201() -> PackLine {
        PackLine {
            minecraft: "1.20.1".to_owned(),
            loader: Some(PackLoaderKind::Forge),
        }
    }

    fn petalfall_for(server: &MockServer) -> Petalfall {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.keep();
        Petalfall::for_test(PetalfallConfig::default(), root.clone(), root)
            .with_curseforge_base(server.uri())
            .with_curseforge_key("test-cf-key")
    }

    fn cf_file(
        mod_id: u32,
        id: u32,
        date: &str,
        release_type: u8,
        status: u8,
        available: bool,
    ) -> Value {
        json!({
            "id": id,
            "modId": mod_id,
            "displayName": format!("Pack {id}"),
            "fileName": format!("pack-{id}.zip"),
            "releaseType": release_type,
            "fileDate": date,
            "fileLength": 4096,
            "gameVersions": ["1.20.1", "Forge"],
            "fileStatus": status,
            "isAvailable": available
        })
    }

    fn with_fields(mut file: Value, fields: Value) -> Value {
        for (k, v) in fields.as_object().unwrap() {
            file[k.as_str()] = v.clone();
        }
        file
    }

    async fn mount_files(server: &MockServer, mod_id: u32, files: Vec<Value>) {
        let total = files.len();
        Mock::given(method("GET"))
            .and(path(format!("/v1/mods/{mod_id}/files")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": files,
                "pagination": {
                    "index": 0,
                    "pageSize": MOD_FILES_PAGE_SIZE,
                    "resultCount": total,
                    "totalCount": total
                }
            })))
            .mount(server)
            .await;
    }

    /// 较新的归档、删除、审核中、缺失状态或不可下载文件都不当候选，选更早但 Usable 的文件；
    /// 首轮请求不下推 modLoaderType 与 gameVersion。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn archived_and_unusable_newer_files_are_ignored_without_loader_pushdown() {
        let project_id = next_project_id();
        let server = MockServer::start().await;
        let mut missing_available = cf_file(
            project_id,
            105,
            "2026-05-01T00:00:00Z",
            1,
            file_status::APPROVED,
            true,
        );
        missing_available
            .as_object_mut()
            .unwrap()
            .remove("isAvailable");
        let mut missing_status = cf_file(
            project_id,
            106,
            "2026-06-01T00:00:00Z",
            1,
            file_status::APPROVED,
            true,
        );
        missing_status.as_object_mut().unwrap().remove("fileStatus");

        mount_files(
            &server,
            project_id,
            vec![
                cf_file(
                    project_id,
                    101,
                    "2026-01-01T00:00:00Z",
                    1,
                    file_status::APPROVED,
                    true,
                ),
                cf_file(
                    project_id,
                    102,
                    "2026-02-01T00:00:00Z",
                    1,
                    file_status::RELEASED,
                    true,
                ),
                cf_file(
                    project_id,
                    103,
                    "2026-03-01T00:00:00Z",
                    1,
                    file_status::ARCHIVED,
                    true,
                ),
                cf_file(
                    project_id,
                    104,
                    "2026-04-01T00:00:00Z",
                    1,
                    file_status::DELETED,
                    true,
                ),
                cf_file(
                    project_id,
                    107,
                    "2026-07-01T00:00:00Z",
                    1,
                    file_status::APPROVED,
                    false,
                ),
                cf_file(project_id, 108, "2026-08-01T00:00:00Z", 1, 3, true),
                missing_available,
                missing_status,
            ],
        )
        .await;

        let pf = petalfall_for(&server);
        let outcome = pf
            .curseforge_pack_latest(project_id, 101, &line_forge_1201(), None)
            .await
            .unwrap();

        match outcome {
            LatestOutcome::Checked {
                newer,
                other_line,
                current_listed,
                content_changed,
            } => {
                assert!(current_listed);
                assert!(!content_changed);
                assert_eq!(newer.as_ref().map(|v| v.version_id.as_str()), Some("102"));
                assert_eq!(other_line, None);
            }
            other => panic!("应为 Checked，实际为 {other:?}"),
        }

        let sent = server.received_requests().await.unwrap();
        assert_eq!(sent.len(), 1);
        let keys: Vec<String> = sent[0]
            .url
            .query_pairs()
            .map(|(k, _)| k.into_owned())
            .collect();
        assert!(!keys.iter().any(|k| k == "modLoaderType"), "{keys:?}");
        assert!(!keys.iter().any(|k| k == "gameVersion"), "{keys:?}");
    }

    /// 同线较新的 Beta 在当前为 Release 时不当候选；当前为 Beta 时 Beta 和 Release 都可当候选、缺失 releaseType（按 Alpha）不当候选。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn release_channel_filtering_respects_current_stability() {
        let project_id = next_project_id();
        let server = MockServer::start().await;
        let mut missing_release_type = cf_file(
            project_id,
            205,
            "2026-05-01T00:00:00Z",
            1,
            file_status::APPROVED,
            true,
        );
        missing_release_type
            .as_object_mut()
            .unwrap()
            .remove("releaseType");

        mount_files(
            &server,
            project_id,
            vec![
                cf_file(
                    project_id,
                    201,
                    "2026-01-01T00:00:00Z",
                    1,
                    file_status::APPROVED,
                    true,
                ),
                cf_file(
                    project_id,
                    202,
                    "2026-01-15T00:00:00Z",
                    2,
                    file_status::APPROVED,
                    true,
                ),
                cf_file(
                    project_id,
                    203,
                    "2026-02-01T00:00:00Z",
                    1,
                    file_status::APPROVED,
                    true,
                ),
                cf_file(
                    project_id,
                    204,
                    "2026-03-01T00:00:00Z",
                    2,
                    file_status::APPROVED,
                    true,
                ),
                missing_release_type,
            ],
        )
        .await;

        let pf = petalfall_for(&server);
        let on_release = pf
            .curseforge_pack_latest(project_id, 201, &line_forge_1201(), None)
            .await
            .unwrap();
        match on_release {
            LatestOutcome::Checked { newer, .. } => {
                assert_eq!(newer.as_ref().map(|v| v.version_id.as_str()), Some("203"));
            }
            other => panic!("应为 Checked，实际为 {other:?}"),
        }

        let on_beta = pf
            .curseforge_pack_latest(project_id, 202, &line_forge_1201(), None)
            .await
            .unwrap();
        match on_beta {
            LatestOutcome::Checked { newer, .. } => {
                let newer = newer.expect("Beta 应接受更新的 Beta");
                assert_eq!(newer.version_id, "204");
                assert_eq!(newer.release_channel, ReleaseChannel::Beta);
            }
            other => panic!("应为 Checked，实际为 {other:?}"),
        }
    }

    /// 没标标签的较新文件当同线候选；标了别的游戏版本或加载器的记为 other_line。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn untagged_files_match_same_line_and_mismatched_go_to_other_line() {
        let project_id = next_project_id();
        let server = MockServer::start().await;
        mount_files(
            &server,
            project_id,
            vec![
                cf_file(
                    project_id,
                    301,
                    "2026-01-01T00:00:00Z",
                    1,
                    file_status::APPROVED,
                    true,
                ),
                with_fields(
                    cf_file(
                        project_id,
                        302,
                        "2026-02-01T00:00:00Z",
                        1,
                        file_status::APPROVED,
                        true,
                    ),
                    json!({"gameVersions": []}),
                ),
                with_fields(
                    cf_file(
                        project_id,
                        303,
                        "2026-03-01T00:00:00Z",
                        1,
                        file_status::APPROVED,
                        true,
                    ),
                    json!({"gameVersions": ["1.21.1", "NeoForge"]}),
                ),
                with_fields(
                    cf_file(
                        project_id,
                        304,
                        "2026-04-01T00:00:00Z",
                        1,
                        file_status::APPROVED,
                        true,
                    ),
                    json!({"gameVersions": ["1.20.1", "Fabric"]}),
                ),
            ],
        )
        .await;

        let pf = petalfall_for(&server);
        let outcome = pf
            .curseforge_pack_latest(project_id, 301, &line_forge_1201(), None)
            .await
            .unwrap();

        match outcome {
            LatestOutcome::Checked {
                newer,
                other_line,
                current_listed,
                ..
            } => {
                assert!(current_listed);
                assert_eq!(newer.as_ref().map(|v| v.version_id.as_str()), Some("302"));
                let other = other_line.expect("应报出其他线上的最新文件");
                assert_eq!(other.version_id, "304");
                assert_eq!(other.loaders, vec![ModLoader::Fabric]);
            }
            other => panic!("应为 Checked，实际为 {other:?}"),
        }
    }

    /// 当前文件不在列表、直查为 Usable 时不算下架（current_listed=false），照常找新版本。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn current_missing_from_list_but_usable_by_id_is_hidden_not_withdrawn() {
        let project_id = next_project_id();
        let server = MockServer::start().await;
        mount_files(
            &server,
            project_id,
            vec![cf_file(
                project_id,
                402,
                "2026-02-01T00:00:00Z",
                1,
                file_status::APPROVED,
                true,
            )],
        )
        .await;
        Mock::given(method("GET"))
            .and(path(format!("/v1/mods/{project_id}/files/401")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": cf_file(project_id, 401, "2026-01-01T00:00:00Z", 1, file_status::APPROVED, true)
            })))
            .mount(&server)
            .await;

        let pf = petalfall_for(&server);
        let outcome = pf
            .curseforge_pack_latest(project_id, 401, &line_forge_1201(), None)
            .await
            .unwrap();

        match outcome {
            LatestOutcome::Checked {
                newer,
                current_listed,
                ..
            } => {
                assert!(!current_listed);
                assert_eq!(newer.as_ref().map(|v| v.version_id.as_str()), Some("402"));
            }
            other => panic!("应为 Checked，实际为 {other:?}"),
        }
    }

    /// 当前文件不在列表且直查 404 算版本下架，并带出同线最新可用候选；列表 404 算整个工程下架且不发单文件请求。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn direct_404_and_project_404_report_withdrawn() {
        let project_id = next_project_id();
        let server = MockServer::start().await;
        mount_files(
            &server,
            project_id,
            vec![cf_file(
                project_id,
                502,
                "2026-02-01T00:00:00Z",
                1,
                file_status::APPROVED,
                true,
            )],
        )
        .await;
        Mock::given(method("GET"))
            .and(path(format!("/v1/mods/{project_id}/files/501")))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let pf = petalfall_for(&server);
        let version_gone = pf
            .curseforge_pack_latest(project_id, 501, &line_forge_1201(), None)
            .await
            .unwrap();
        match version_gone {
            LatestOutcome::Withdrawn {
                project_gone,
                latest,
            } => {
                assert!(!project_gone);
                assert_eq!(latest.as_ref().map(|v| v.version_id.as_str()), Some("502"));
            }
            other => panic!("应为 Withdrawn(project_gone=false)，实际为 {other:?}"),
        }

        let gone_project_id = next_project_id();
        let gone_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(format!("/v1/mods/{gone_project_id}/files")))
            .respond_with(ResponseTemplate::new(404))
            .mount(&gone_server)
            .await;
        let pf_gone = petalfall_for(&gone_server);
        let project_gone = pf_gone
            .curseforge_pack_latest(gone_project_id, 501, &line_forge_1201(), None)
            .await
            .unwrap();
        assert_eq!(
            project_gone,
            LatestOutcome::Withdrawn {
                project_gone: true,
                latest: None,
            }
        );
        assert_eq!(gone_server.received_requests().await.unwrap().len(), 1);
    }

    /// 直查返回 fileStatus=6（检出恶意）出 PlatformMalware。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn direct_lookup_malware_returns_platform_malware() {
        let project_id = next_project_id();
        let server = MockServer::start().await;
        mount_files(&server, project_id, vec![]).await;
        Mock::given(method("GET"))
            .and(path(format!("/v1/mods/{project_id}/files/601")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": cf_file(project_id, 601, "2026-01-01T00:00:00Z", 1, file_status::MALWARE_DETECTED, false)
            })))
            .mount(&server)
            .await;

        let pf = petalfall_for(&server);
        let outcome = pf
            .curseforge_pack_latest(project_id, 601, &line_forge_1201(), None)
            .await
            .unwrap();

        assert_eq!(
            outcome,
            LatestOutcome::PlatformMalware {
                version_id: "601".to_owned(),
            }
        );
    }

    /// API 401/403 归为 KeyRejected，429 归为 RateLimited，5xx 归为 ServerError，坏 JSON 归为 Incomplete，无 key 归为 KeyMissing。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn platform_errors_map_to_expected_unreachable_reasons() {
        assert_eq!(
            CurseForgePackSource::classify_error(
                &petalfall_modplatform::Error::CurseForgeKeyMissing
            ),
            UnreachableReason::KeyMissing
        );

        for (status, expected) in [
            (401, UnreachableReason::KeyRejected),
            (403, UnreachableReason::KeyRejected),
            (429, UnreachableReason::RateLimited),
            (500, UnreachableReason::ServerError),
            (503, UnreachableReason::ServerError),
        ] {
            let project_id = next_project_id();
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path(format!("/v1/mods/{project_id}/files")))
                .respond_with(ResponseTemplate::new(status))
                .mount(&server)
                .await;
            let pf = petalfall_for(&server);
            let outcome = pf
                .curseforge_pack_latest_with_retry(
                    project_id,
                    1,
                    &line_forge_1201(),
                    None,
                    Some(fast_retry()),
                )
                .await
                .unwrap();
            assert_eq!(
                outcome,
                LatestOutcome::Unreachable { reason: expected },
                "status={status}"
            );
        }

        let json_project_id = next_project_id();
        let bad_json_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(format!("/v1/mods/{json_project_id}/files")))
            .respond_with(ResponseTemplate::new(200).set_body_string("{not-json"))
            .mount(&bad_json_server)
            .await;
        let pf_json = petalfall_for(&bad_json_server);
        assert_eq!(
            pf_json
                .curseforge_pack_latest_with_retry(
                    json_project_id,
                    1,
                    &line_forge_1201(),
                    None,
                    Some(fast_retry()),
                )
                .await
                .unwrap(),
            LatestOutcome::Unreachable {
                reason: UnreachableReason::Incomplete,
            }
        );

        let net_project_id = next_project_id();
        let unreachable_pf = {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.keep();
            Petalfall::for_test(PetalfallConfig::default(), root.clone(), root)
                .with_curseforge_base("http://127.0.0.1:1")
                .with_curseforge_key("test-cf-key")
        };
        assert_eq!(
            unreachable_pf
                .curseforge_pack_latest_with_retry(
                    net_project_id,
                    1,
                    &line_forge_1201(),
                    None,
                    Some(fast_retry()),
                )
                .await
                .unwrap(),
            LatestOutcome::Unreachable {
                reason: UnreachableReason::Network,
            }
        );
    }

    /// 构造一页满 50 条、totalCount 超出 10 页上限的响应，用来触发截断。
    fn truncated_page(mod_id: u32, page_index: u32, id_offset: u32) -> Value {
        let total = u64::from(MOD_FILES_MAX_PAGES * MOD_FILES_PAGE_SIZE) + 50;
        let files: Vec<Value> = (0..MOD_FILES_PAGE_SIZE)
            .map(|i| {
                let id = id_offset + page_index * MOD_FILES_PAGE_SIZE + i + 1;
                cf_file(
                    mod_id,
                    id,
                    "2025-01-01T00:00:00Z",
                    1,
                    file_status::APPROVED,
                    true,
                )
            })
            .collect();
        json!({
            "data": files,
            "pagination": {
                "index": page_index * MOD_FILES_PAGE_SIZE,
                "pageSize": MOD_FILES_PAGE_SIZE,
                "resultCount": MOD_FILES_PAGE_SIZE,
                "totalCount": total
            }
        })
    }

    /// 首轮不下推过滤截断后，改按线的游戏版本重取（仍不下推加载器）；若重取完整则返回 Checked，
    /// 若重取仍截断则返回 Unreachable(Incomplete)。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn truncated_listing_refetches_by_game_version_and_reports_incomplete_if_still_truncated()
    {
        // 场景 A：首轮截断，按游戏版本重取成功
        let project_id = next_project_id();
        let server = MockServer::start().await;
        for page in 0..MOD_FILES_MAX_PAGES {
            Mock::given(method("GET"))
                .and(path(format!("/v1/mods/{project_id}/files")))
                .and(query_param_is_missing("gameVersion"))
                .and(query_param(
                    "index",
                    (page * MOD_FILES_PAGE_SIZE).to_string(),
                ))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(truncated_page(project_id, page, 1000)),
                )
                .mount(&server)
                .await;
        }
        Mock::given(method("GET"))
            .and(path(format!("/v1/mods/{project_id}/files")))
            .and(query_param("gameVersion", "1.20.1"))
            .and(query_param_is_missing("modLoaderType"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [
                    cf_file(project_id, 701, "2026-01-01T00:00:00Z", 1, file_status::APPROVED, true),
                    cf_file(project_id, 702, "2026-02-01T00:00:00Z", 1, file_status::APPROVED, true)
                ],
                "pagination": {
                    "index": 0,
                    "pageSize": MOD_FILES_PAGE_SIZE,
                    "resultCount": 2,
                    "totalCount": 2
                }
            })))
            .mount(&server)
            .await;

        let pf = petalfall_for(&server);
        let outcome = pf
            .curseforge_pack_latest(project_id, 701, &line_forge_1201(), None)
            .await
            .unwrap();
        match outcome {
            LatestOutcome::Checked { newer, .. } => {
                assert_eq!(newer.as_ref().map(|v| v.version_id.as_str()), Some("702"));
            }
            other => panic!("应为 Checked，实际为 {other:?}"),
        }
        let sent = server.received_requests().await.unwrap();
        assert_eq!(sent.len(), (MOD_FILES_MAX_PAGES + 1) as usize);
        assert!(
            sent.iter()
                .all(|req| { !req.url.query_pairs().any(|(k, _)| k == "modLoaderType") })
        );

        // 5 分钟内第二次对同一游戏版本查，命中两级缓存，不再发请求
        let second = pf
            .curseforge_pack_latest(project_id, 701, &line_forge_1201(), None)
            .await
            .unwrap();
        assert!(matches!(second, LatestOutcome::Checked { .. }));
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            (MOD_FILES_MAX_PAGES + 1) as usize
        );

        // 场景 B：按游戏版本重取仍截断 -> Unreachable(Incomplete)
        let still_project_id = next_project_id();
        let still_server = MockServer::start().await;
        for page in 0..MOD_FILES_MAX_PAGES {
            Mock::given(method("GET"))
                .and(path(format!("/v1/mods/{still_project_id}/files")))
                .and(query_param(
                    "index",
                    (page * MOD_FILES_PAGE_SIZE).to_string(),
                ))
                .respond_with(ResponseTemplate::new(200).set_body_json(truncated_page(
                    still_project_id,
                    page,
                    5000,
                )))
                .mount(&still_server)
                .await;
        }
        let pf_still = petalfall_for(&still_server);
        let incomplete = pf_still
            .curseforge_pack_latest(still_project_id, 5001, &line_forge_1201(), None)
            .await
            .unwrap();
        assert_eq!(
            incomplete,
            LatestOutcome::Unreachable {
                reason: UnreachableReason::Incomplete,
            }
        );
    }

    /// 五分钟内第二次对同一 (base_url, project_id) 不再发请求。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn second_call_within_ttl_uses_cache_without_network() {
        let project_id = next_project_id();
        let server = MockServer::start().await;
        mount_files(
            &server,
            project_id,
            vec![
                cf_file(
                    project_id,
                    801,
                    "2026-01-01T00:00:00Z",
                    1,
                    file_status::APPROVED,
                    true,
                ),
                cf_file(
                    project_id,
                    802,
                    "2026-02-01T00:00:00Z",
                    1,
                    file_status::APPROVED,
                    true,
                ),
            ],
        )
        .await;

        let pf = petalfall_for(&server);
        let first = pf
            .curseforge_pack_latest(project_id, 801, &line_forge_1201(), None)
            .await
            .unwrap();
        let second = pf
            .curseforge_pack_latest(project_id, 801, &line_forge_1201(), None)
            .await
            .unwrap();

        assert_eq!(first, second);
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    /// 文件列表缓存跟着门面走：另建的门面指向同一个接口地址、查同一个工程，也读不到别的门面缓存下来的列表。
    /// 测试的假服务器会在用例之间复用端口，缓存若是进程级的，用同一个工程号的两条用例会读到对方的列表。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_separate_facade_does_not_see_another_facades_cached_listing() {
        let project_id = next_project_id();
        let server = MockServer::start().await;
        let old_file = cf_file(
            project_id,
            801,
            "2026-01-01T00:00:00Z",
            1,
            file_status::APPROVED,
            true,
        );
        let new_file = cf_file(
            project_id,
            802,
            "2026-02-01T00:00:00Z",
            1,
            file_status::APPROVED,
            true,
        );
        mount_files(&server, project_id, vec![old_file.clone()]).await;
        let first = petalfall_for(&server);
        let outcome = first
            .curseforge_pack_latest(project_id, 801, &line_forge_1201(), None)
            .await
            .unwrap();
        assert!(
            matches!(outcome, LatestOutcome::Checked { newer: None, .. }),
            "{outcome:?}"
        );

        server.reset().await;
        mount_files(&server, project_id, vec![old_file, new_file]).await;
        let second = petalfall_for(&server);
        let outcome = second
            .curseforge_pack_latest(project_id, 801, &line_forge_1201(), None)
            .await
            .unwrap();
        let LatestOutcome::Checked {
            newer: Some(newer), ..
        } = outcome
        else {
            panic!("另建的门面应当自己去取列表，看到新发布的 802：{outcome:?}");
        };
        assert_eq!(newer.version_id, "802");

        // 原来的门面还在有效期内，用的仍是它自己缓存的那一份
        let outcome = first
            .curseforge_pack_latest(project_id, 801, &line_forge_1201(), None)
            .await
            .unwrap();
        assert!(
            matches!(outcome, LatestOutcome::Checked { newer: None, .. }),
            "{outcome:?}"
        );
    }

    /// fileDate 带小数秒与不带小数秒的比较正确（RFC 3339），解析不了的不当候选，同一时刻取文件 id 大的。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rfc3339_fractional_seconds_and_file_id_tiebreaker() {
        let project_id = next_project_id();
        let server = MockServer::start().await;
        mount_files(
            &server,
            project_id,
            vec![
                // 当前版本不带小数秒
                cf_file(
                    project_id,
                    900,
                    "2026-01-01T00:00:00Z",
                    1,
                    file_status::APPROVED,
                    true,
                ),
                // 带小数秒的更晚（字符串比会误判 '.' < 'Z'）
                cf_file(
                    project_id,
                    901,
                    "2026-01-01T00:00:00.500Z",
                    1,
                    file_status::APPROVED,
                    true,
                ),
                // 与 901 同一瞬间的另一写法（.5Z == .500Z），id 更大应胜出
                cf_file(
                    project_id,
                    905,
                    "2026-01-01T00:00:00.5Z",
                    1,
                    file_status::APPROVED,
                    true,
                ),
                // 解析不了的时间戳不当候选
                cf_file(
                    project_id,
                    999,
                    "not-a-timestamp",
                    1,
                    file_status::APPROVED,
                    true,
                ),
            ],
        )
        .await;

        let pf = petalfall_for(&server);
        let outcome = pf
            .curseforge_pack_latest(project_id, 900, &line_forge_1201(), None)
            .await
            .unwrap();

        match outcome {
            LatestOutcome::Checked { newer, .. } => {
                assert_eq!(newer.as_ref().map(|v| v.version_id.as_str()), Some("905"));
            }
            other => panic!("应为 Checked，实际为 {other:?}"),
        }
    }
}
