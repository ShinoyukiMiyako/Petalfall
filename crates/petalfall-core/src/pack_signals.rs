//! 整合包自动更新的来源信号检查：新引入冷门/新创依赖、新上传者与工程归属变化。

use std::collections::{BTreeSet, HashMap, HashSet};

use chrono::{DateTime, TimeDelta, Utc};
use petalfall_modplatform::{CurseForgeMod, ModrinthProject, ModrinthVersion, Platform};

use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::pack_sync::model::{ConfirmReason, OwnerSnapshot};

/// 新引入依赖的工程创建不满这么多天视为很新。
pub const NEW_PROJECT_DAYS: i64 = 30;
/// 新引入依赖的工程总下载量低于此阈值视为体量较小。
pub const SMALL_DOWNLOADS: u64 = 1_000;

/// Modrinth 批量拉取工程详情的单片上限，避免查询串过长。
const MODRINTH_PROJECT_BATCH: usize = 100;
/// CurseForge 批量拉取工程详情的单片上限。
const CURSEFORGE_PROJECT_BATCH: usize = 200;

/// 平台上的依赖工程引用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRef {
    pub platform: Platform,
    pub project_id: String,
}

/// 来源信号核对结果：给出额外确认理由，或判定工程归属已变化（降回提示级别）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignalOutcome {
    Signals(Vec<ConfirmReason>),
    OwnershipChanged,
}

impl Petalfall {
    /// 对新版本计算来源信号；任一平台查询未完整成功均返回 `Err`，交由调用方按未能核对处理。
    #[allow(clippy::too_many_arguments)]
    pub async fn source_signals(
        &self,
        platform: Platform,
        project_id: &str,
        new_version_id: &str,
        new_refs: &[ProjectRef],
        current_refs: &[ProjectRef],
        snapshot: Option<&OwnerSnapshot>,
    ) -> Result<SignalOutcome> {
        self.source_signals_at(
            platform,
            project_id,
            new_version_id,
            new_refs,
            current_refs,
            snapshot,
            Utc::now(),
        )
        .await
    }

    /// 拉取指定平台工程当前的归属快照（Modrinth 团队/组织或 CurseForge 作者 id 列表）。
    pub async fn owner_snapshot(
        &self,
        platform: Platform,
        project_id: &str,
    ) -> Result<OwnerSnapshot> {
        match platform {
            Platform::Modrinth => {
                let project = self.modrinth_client().project(project_id).await?;
                Ok(OwnerSnapshot {
                    team_id: normalize_opt(project.team),
                    organization_id: normalize_opt(project.organization),
                    author_ids: Vec::new(),
                })
            }
            Platform::CurseForge => {
                let mod_id = parse_curseforge_project_id(project_id)?;
                let project = self.curseforge_client()?.get_mod(mod_id).await?;
                let mut author_ids: Vec<u32> =
                    project.authors.iter().map(|author| author.id).collect();
                author_ids.sort_unstable();
                author_ids.dedup();
                Ok(OwnerSnapshot {
                    team_id: None,
                    organization_id: None,
                    author_ids,
                })
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn source_signals_at(
        &self,
        platform: Platform,
        project_id: &str,
        new_version_id: &str,
        new_refs: &[ProjectRef],
        current_refs: &[ProjectRef],
        snapshot: Option<&OwnerSnapshot>,
        now: DateTime<Utc>,
    ) -> Result<SignalOutcome> {
        // 没有记录归属快照（老绑定）按归属变化处理，迫使玩家重新确认。
        let Some(recorded) = snapshot else {
            return Ok(SignalOutcome::OwnershipChanged);
        };

        let current_owner = self.owner_snapshot(platform, project_id).await?;
        if !owner_matches(platform, &current_owner, recorded) {
            return Ok(SignalOutcome::OwnershipChanged);
        }

        let mut reasons = Vec::new();

        if platform == Platform::Modrinth {
            let versions = self
                .modrinth_client()
                .versions(project_id, &[], &[])
                .await?;
            if let Some(reason) = detect_new_uploader(project_id, new_version_id, &versions)? {
                reasons.push(reason);
            }
        }

        let dep_reasons = self
            .detect_new_dependencies(new_refs, current_refs, now)
            .await?;
        reasons.extend(dep_reasons);

        Ok(SignalOutcome::Signals(reasons))
    }

    async fn detect_new_dependencies(
        &self,
        new_refs: &[ProjectRef],
        current_refs: &[ProjectRef],
        now: DateTime<Utc>,
    ) -> Result<Vec<ConfirmReason>> {
        let existing: HashSet<(u8, &str)> = current_refs
            .iter()
            .map(|r| (platform_order(r.platform), r.project_id.as_str()))
            .collect();

        let mut modrinth_ids = BTreeSet::new();
        let mut curseforge_ids = BTreeSet::new();
        for item in new_refs {
            if existing.contains(&(platform_order(item.platform), item.project_id.as_str())) {
                continue;
            }
            match item.platform {
                Platform::Modrinth => {
                    modrinth_ids.insert(item.project_id.clone());
                }
                Platform::CurseForge => {
                    let mod_id = parse_curseforge_project_id(&item.project_id)?;
                    curseforge_ids.insert(mod_id);
                }
            }
        }

        let mut reasons = Vec::new();

        if !curseforge_ids.is_empty() {
            let requested: Vec<u32> = curseforge_ids.into_iter().collect();
            let client = self.curseforge_client()?;
            let mut fetched: HashMap<u32, CurseForgeMod> = HashMap::with_capacity(requested.len());
            for chunk in requested.chunks(CURSEFORGE_PROJECT_BATCH) {
                for project in client.get_mods(chunk).await? {
                    fetched.insert(project.id, project);
                }
            }
            for mod_id in requested {
                let project = fetched.get(&mod_id).ok_or_else(|| {
                    CoreError::PrecheckFailed(format!("CurseForge 未返回依赖工程 {mod_id} 的信息"))
                })?;
                if is_risky_dependency(project.date_created.as_deref(), project.download_count, now)
                {
                    reasons.push(ConfirmReason::NewDependency {
                        platform: Platform::CurseForge,
                        project_id: project.id.to_string(),
                        title: project.name.clone(),
                        created_at: project.date_created.clone(),
                        downloads: project.download_count,
                    });
                }
            }
        }

        if !modrinth_ids.is_empty() {
            let requested: Vec<String> = modrinth_ids.into_iter().collect();
            let client = self.modrinth_client();
            let mut by_id: HashMap<String, ModrinthProject> =
                HashMap::with_capacity(requested.len());
            let mut by_slug: HashMap<String, String> = HashMap::new();
            for chunk in requested.chunks(MODRINTH_PROJECT_BATCH) {
                for project in client.projects(chunk).await? {
                    if let Some(slug) = &project.slug {
                        by_slug.insert(slug.clone(), project.id.clone());
                    }
                    by_id.insert(project.id.clone(), project);
                }
            }
            let mut seen_canonical = HashSet::new();
            for id in requested {
                let project = by_id
                    .get(&id)
                    .or_else(|| by_slug.get(&id).and_then(|canonical| by_id.get(canonical)))
                    .ok_or_else(|| {
                        CoreError::PrecheckFailed(format!("Modrinth 未返回依赖工程 {id} 的信息"))
                    })?;
                if !seen_canonical.insert(project.id.clone()) {
                    continue;
                }
                if is_risky_dependency(project.published.as_deref(), project.downloads, now) {
                    reasons.push(ConfirmReason::NewDependency {
                        platform: Platform::Modrinth,
                        project_id: project.id.clone(),
                        title: project.title.clone(),
                        created_at: project.published.clone(),
                        downloads: project.downloads,
                    });
                }
            }
        }

        reasons.sort_by(|a, b| match (a, b) {
            (
                ConfirmReason::NewDependency {
                    platform: pa,
                    project_id: ia,
                    ..
                },
                ConfirmReason::NewDependency {
                    platform: pb,
                    project_id: ib,
                    ..
                },
            ) => platform_order(*pa)
                .cmp(&platform_order(*pb))
                .then_with(|| ia.cmp(ib)),
            _ => std::cmp::Ordering::Equal,
        });

        Ok(reasons)
    }
}

fn parse_curseforge_project_id(project_id: &str) -> Result<u32> {
    project_id.parse().map_err(|_| CoreError::InvalidProjectId {
        platform: Platform::CurseForge.display_name(),
        project_id: project_id.to_owned(),
    })
}

fn normalize_opt(value: Option<String>) -> Option<String> {
    value.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

fn normalize_opt_ref(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

fn owner_matches(platform: Platform, current: &OwnerSnapshot, recorded: &OwnerSnapshot) -> bool {
    match platform {
        Platform::Modrinth => {
            normalize_opt_ref(current.team_id.as_deref())
                == normalize_opt_ref(recorded.team_id.as_deref())
                && normalize_opt_ref(current.organization_id.as_deref())
                    == normalize_opt_ref(recorded.organization_id.as_deref())
        }
        Platform::CurseForge => {
            let current_authors: BTreeSet<u32> = current.author_ids.iter().copied().collect();
            let recorded_authors: BTreeSet<u32> = recorded.author_ids.iter().copied().collect();
            current_authors == recorded_authors
        }
    }
}

fn detect_new_uploader(
    project_id: &str,
    new_version_id: &str,
    versions: &[ModrinthVersion],
) -> Result<Option<ConfirmReason>> {
    let target = versions
        .iter()
        .find(|version| version.id == new_version_id)
        .ok_or_else(|| CoreError::ModVersionNotFound {
            platform: Platform::Modrinth.display_name(),
            project_id: project_id.to_owned(),
            version_id: new_version_id.to_owned(),
        })?;

    let new_uploader = normalize_opt_ref(target.author_id.as_deref()).ok_or_else(|| {
        CoreError::PrecheckFailed(format!("Modrinth 版本 {new_version_id} 缺少上传者信息"))
    })?;
    let target_published = parse_rfc3339_utc(&target.date_published).ok_or_else(|| {
        CoreError::PrecheckFailed(format!("Modrinth 版本 {new_version_id} 的发布时间格式无效"))
    })?;

    let mut earlier_uploaders = HashSet::new();
    for version in versions {
        if version.id == new_version_id {
            continue;
        }
        let published = parse_rfc3339_utc(&version.date_published).ok_or_else(|| {
            CoreError::PrecheckFailed(format!("Modrinth 版本 {} 的发布时间格式无效", version.id))
        })?;
        if published < target_published {
            let uploader = normalize_opt_ref(version.author_id.as_deref()).ok_or_else(|| {
                CoreError::PrecheckFailed(format!("Modrinth 版本 {} 缺少上传者信息", version.id))
            })?;
            earlier_uploaders.insert(uploader);
        }
    }

    if earlier_uploaders.contains(new_uploader) {
        Ok(None)
    } else {
        Ok(Some(ConfirmReason::NewUploader {
            uploader_id: new_uploader.to_owned(),
        }))
    }
}

fn is_risky_dependency(created_at: Option<&str>, downloads: u64, now: DateTime<Utc>) -> bool {
    downloads < SMALL_DOWNLOADS || is_young_project(created_at, now)
}

fn is_young_project(created_at: Option<&str>, now: DateTime<Utc>) -> bool {
    let Some(created) = created_at.and_then(parse_rfc3339_utc) else {
        // 缺失或无法解析创建时间时无法证明工程已满阈值天数，按偏新处理以触发确认。
        return true;
    };
    now.signed_duration_since(created) < TimeDelta::days(NEW_PROJECT_DAYS)
}

fn parse_rfc3339_utc(raw: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

fn platform_order(platform: Platform) -> u8 {
    match platform {
        Platform::CurseForge => 0,
        Platform::Modrinth => 1,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use serde_json::{Value, json};
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::config::PetalfallConfig;

    fn test_facade(modrinth_base: &str, curseforge_base: &str) -> Petalfall {
        Petalfall::for_test(
            PetalfallConfig::default(),
            PathBuf::from("/data"),
            PathBuf::from("/data/.minecraft"),
        )
        .with_modrinth_base(modrinth_base)
        .with_curseforge_base(curseforge_base)
        .with_curseforge_key("test-cf-key")
    }

    fn fixed_now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn modrinth_project_json(
        id: &str,
        title: &str,
        downloads: u64,
        published: Option<&str>,
        team: Option<&str>,
        organization: Option<&str>,
    ) -> Value {
        json!({
            "id": id,
            "slug": id,
            "title": title,
            "description": "desc",
            "project_type": "mod",
            "downloads": downloads,
            "published": published,
            "team": team,
            "organization": organization,
        })
    }

    fn modrinth_version_json(
        id: &str,
        project_id: &str,
        published: &str,
        author_id: Option<&str>,
    ) -> Value {
        json!({
            "id": id,
            "project_id": project_id,
            "name": format!("Version {id}"),
            "version_number": id,
            "version_type": "release",
            "date_published": published,
            "files": [],
            "status": "listed",
            "author_id": author_id,
        })
    }

    fn curseforge_mod_json(
        id: u32,
        name: &str,
        downloads: u64,
        date_created: Option<&str>,
        authors: &[(u32, &str)],
    ) -> Value {
        let authors_json: Vec<Value> = authors
            .iter()
            .map(|(aid, aname)| json!({ "id": aid, "name": aname }))
            .collect();
        json!({
            "id": id,
            "name": name,
            "slug": format!("mod-{id}"),
            "summary": "summary",
            "downloadCount": downloads,
            "dateCreated": date_created,
            "authors": authors_json,
        })
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn owner_snapshot_modrinth_reads_team_and_organization() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/project/pack1"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(modrinth_project_json(
                    "pack1",
                    "Petal Pack",
                    5000,
                    Some("2025-01-01T00:00:00Z"),
                    Some("team-a"),
                    Some("org-1"),
                )),
            )
            .mount(&server)
            .await;

        let pf = test_facade(&server.uri(), &server.uri());
        let snapshot = pf
            .owner_snapshot(Platform::Modrinth, "pack1")
            .await
            .unwrap();
        assert_eq!(
            snapshot,
            OwnerSnapshot {
                team_id: Some("team-a".into()),
                organization_id: Some("org-1".into()),
                author_ids: Vec::new(),
            }
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn owner_snapshot_curseforge_sorts_and_deduplicates_authors() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/925200"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": curseforge_mod_json(
                    925200,
                    "CF Pack",
                    20_000,
                    Some("2024-01-01T00:00:00Z"),
                    &[(30, "C"), (10, "A"), (20, "B"), (10, "A-dup")],
                )
            })))
            .mount(&server)
            .await;

        let pf = test_facade(&server.uri(), &server.uri());
        let snapshot = pf
            .owner_snapshot(Platform::CurseForge, "925200")
            .await
            .unwrap();
        assert_eq!(
            snapshot,
            OwnerSnapshot {
                team_id: None,
                organization_id: None,
                author_ids: vec![10, 20, 30],
            }
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn owner_snapshot_curseforge_rejects_invalid_project_id() {
        let server = MockServer::start().await;
        let pf = test_facade(&server.uri(), &server.uri());
        let err = pf
            .owner_snapshot(Platform::CurseForge, "not-a-number")
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::InvalidProjectId { ref project_id, .. } if project_id == "not-a-number"
        ));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn missing_snapshot_returns_ownership_changed_without_requests() {
        let server = MockServer::start().await;
        let pf = test_facade(&server.uri(), &server.uri());
        let outcome = pf
            .source_signals(Platform::Modrinth, "pack1", "v2", &[], &[], None)
            .await
            .unwrap();
        assert_eq!(outcome, SignalOutcome::OwnershipChanged);
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn modrinth_ownership_change_triggers_on_team_or_organization_diff() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/project/pack1"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(modrinth_project_json(
                    "pack1",
                    "Petal Pack",
                    5000,
                    Some("2025-01-01T00:00:00Z"),
                    Some("team-new"),
                    Some("org-1"),
                )),
            )
            .mount(&server)
            .await;

        let pf = test_facade(&server.uri(), &server.uri());
        let old_team = OwnerSnapshot {
            team_id: Some("team-old".into()),
            organization_id: Some("org-1".into()),
            author_ids: Vec::new(),
        };
        assert_eq!(
            pf.source_signals(Platform::Modrinth, "pack1", "v2", &[], &[], Some(&old_team))
                .await
                .unwrap(),
            SignalOutcome::OwnershipChanged
        );

        let old_org = OwnerSnapshot {
            team_id: Some("team-new".into()),
            organization_id: None,
            author_ids: Vec::new(),
        };
        assert_eq!(
            pf.source_signals(Platform::Modrinth, "pack1", "v2", &[], &[], Some(&old_org))
                .await
                .unwrap(),
            SignalOutcome::OwnershipChanged
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn curseforge_ownership_compares_author_sets_order_insensitively() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/925200"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": curseforge_mod_json(
                    925200,
                    "CF Pack",
                    50_000,
                    Some("2024-01-01T00:00:00Z"),
                    &[(20, "Bob"), (10, "Alice")],
                )
            })))
            .mount(&server)
            .await;

        let pf = test_facade(&server.uri(), &server.uri());

        let same_set = OwnerSnapshot {
            team_id: None,
            organization_id: None,
            author_ids: vec![10, 20],
        };
        assert_eq!(
            pf.source_signals(
                Platform::CurseForge,
                "925200",
                "500",
                &[],
                &[],
                Some(&same_set)
            )
            .await
            .unwrap(),
            SignalOutcome::Signals(Vec::new())
        );

        let added_author = OwnerSnapshot {
            team_id: None,
            organization_id: None,
            author_ids: vec![10],
        };
        assert_eq!(
            pf.source_signals(
                Platform::CurseForge,
                "925200",
                "500",
                &[],
                &[],
                Some(&added_author),
            )
            .await
            .unwrap(),
            SignalOutcome::OwnershipChanged
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn modrinth_uploader_signal_triggers_only_when_not_in_earlier_versions() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/project/pack1"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(modrinth_project_json(
                    "pack1",
                    "Petal Pack",
                    5000,
                    Some("2025-01-01T00:00:00Z"),
                    Some("team-a"),
                    None,
                )),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/project/pack1/version"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                modrinth_version_json("v1", "pack1", "2026-01-01T00:00:00Z", Some("user-old")),
                modrinth_version_json("v2", "pack1", "2026-06-01T00:00:00Z", Some("user-old")),
                modrinth_version_json("v3", "pack1", "2026-07-01T00:00:00Z", Some("user-new")),
                modrinth_version_json("v4", "pack1", "2026-08-01T00:00:00Z", Some("user-new")),
            ])))
            .mount(&server)
            .await;

        let pf = test_facade(&server.uri(), &server.uri());
        let snapshot = OwnerSnapshot {
            team_id: Some("team-a".into()),
            organization_id: None,
            author_ids: Vec::new(),
        };

        // v2 由历史上传者发布：不触发新上传者信号。
        let known = pf
            .source_signals_at(
                Platform::Modrinth,
                "pack1",
                "v2",
                &[],
                &[],
                Some(&snapshot),
                fixed_now(),
            )
            .await
            .unwrap();
        assert_eq!(known, SignalOutcome::Signals(Vec::new()));

        // v3 由首次出现的上传者发布（即使更晚的 v4 也是同一人）：触发 NewUploader。
        let newcomer = pf
            .source_signals_at(
                Platform::Modrinth,
                "pack1",
                "v3",
                &[],
                &[],
                Some(&snapshot),
                fixed_now(),
            )
            .await
            .unwrap();
        assert_eq!(
            newcomer,
            SignalOutcome::Signals(vec![ConfirmReason::NewUploader {
                uploader_id: "user-new".into(),
            }])
        );

        // v4 时 user-new 已在更早的 v3 出现过：不再触发。
        let repeat = pf
            .source_signals_at(
                Platform::Modrinth,
                "pack1",
                "v4",
                &[],
                &[],
                Some(&snapshot),
                fixed_now(),
            )
            .await
            .unwrap();
        assert_eq!(repeat, SignalOutcome::Signals(Vec::new()));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn modrinth_uploader_compares_rfc3339_timestamps_accurately() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/project/pack1"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(modrinth_project_json(
                    "pack1",
                    "Petal Pack",
                    5000,
                    Some("2025-01-01T00:00:00Z"),
                    Some("team-a"),
                    None,
                )),
            )
            .mount(&server)
            .await;
        // 含小数秒与不含小数秒比较：2026-01-01T00:00:00Z 早于 2026-01-01T00:00:00.500Z，
        // 同一时刻的并列版本 v-same 不应算作「更早」。
        Mock::given(method("GET"))
            .and(path("/project/pack1/version"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                modrinth_version_json("v1", "pack1", "2026-01-01T00:00:00Z", Some("user-a")),
                modrinth_version_json(
                    "v-frac",
                    "pack1",
                    "2026-01-01T00:00:00.500Z",
                    Some("user-a")
                ),
                modrinth_version_json("v-same-1", "pack1", "2026-02-01T00:00:00Z", Some("user-b")),
                modrinth_version_json("v-same-2", "pack1", "2026-02-01T00:00:00Z", Some("user-b")),
            ])))
            .mount(&server)
            .await;

        let pf = test_facade(&server.uri(), &server.uri());
        let snapshot = OwnerSnapshot {
            team_id: Some("team-a".into()),
            organization_id: None,
            author_ids: Vec::new(),
        };

        assert_eq!(
            pf.source_signals_at(
                Platform::Modrinth,
                "pack1",
                "v-frac",
                &[],
                &[],
                Some(&snapshot),
                fixed_now(),
            )
            .await
            .unwrap(),
            SignalOutcome::Signals(Vec::new())
        );

        assert_eq!(
            pf.source_signals_at(
                Platform::Modrinth,
                "pack1",
                "v-same-2",
                &[],
                &[],
                Some(&snapshot),
                fixed_now(),
            )
            .await
            .unwrap(),
            SignalOutcome::Signals(vec![ConfirmReason::NewUploader {
                uploader_id: "user-b".into(),
            }])
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn modrinth_missing_author_id_or_target_version_fails() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/project/pack1"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(modrinth_project_json(
                    "pack1",
                    "Petal Pack",
                    5000,
                    Some("2025-01-01T00:00:00Z"),
                    Some("team-a"),
                    None,
                )),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/project/pack1/version"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                modrinth_version_json("v1", "pack1", "2026-01-01T00:00:00Z", None),
                modrinth_version_json("v2", "pack1", "2026-02-01T00:00:00Z", Some("user-a")),
                modrinth_version_json("v3", "pack1", "2026-03-01T00:00:00Z", None),
            ])))
            .mount(&server)
            .await;

        let pf = test_facade(&server.uri(), &server.uri());
        let snapshot = OwnerSnapshot {
            team_id: Some("team-a".into()),
            organization_id: None,
            author_ids: Vec::new(),
        };

        // 更早版本 v1 缺少 author_id -> 失败。
        assert!(
            pf.source_signals_at(
                Platform::Modrinth,
                "pack1",
                "v2",
                &[],
                &[],
                Some(&snapshot),
                fixed_now(),
            )
            .await
            .is_err()
        );

        // 目标版本 v3 本身缺少 author_id -> 失败。
        assert!(
            pf.source_signals_at(
                Platform::Modrinth,
                "pack1",
                "v3",
                &[],
                &[],
                Some(&snapshot),
                fixed_now(),
            )
            .await
            .is_err()
        );

        // 目标版本不在列表里 -> 失败。
        assert!(matches!(
            pf.source_signals_at(
                Platform::Modrinth,
                "pack1",
                "v-missing",
                &[],
                &[],
                Some(&snapshot),
                fixed_now(),
            )
            .await,
            Err(CoreError::ModVersionNotFound { ref version_id, .. }) if version_id == "v-missing"
        ));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn modrinth_new_dependencies_evaluate_age_and_download_thresholds_and_keep_raw_title() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/project/pack1"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(modrinth_project_json(
                    "pack1",
                    "Petal Pack",
                    5000,
                    Some("2025-01-01T00:00:00Z"),
                    Some("team-a"),
                    None,
                )),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/project/pack1/version"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                modrinth_version_json("v1", "pack1", "2026-01-01T00:00:00Z", Some("user-a")),
                modrinth_version_json("v2", "pack1", "2026-11-20T00:00:00Z", Some("user-a")),
            ])))
            .mount(&server)
            .await;

        // now = 2026-12-01T00:00:00Z，满 30 天边界为 2026-11-01T00:00:00Z。
        Mock::given(method("GET"))
            .and(path("/projects"))
            .and(query_param(
                "ids",
                r#"["dep-established","dep-no-date","dep-small","dep-young"]"#,
            ))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!([
                    // 恰好满 30 天且下载量恰好 1000：不触发。
                    modrinth_project_json(
                        "dep-established",
                        "Established Mod",
                        SMALL_DOWNLOADS,
                        Some("2026-11-01T00:00:00Z"),
                        Some("t1"),
                        None,
                    ),
                    // 不满 30 天（差 1 秒）但下载量很高：触发，标题原样返回不过滤。
                    modrinth_project_json(
                        "dep-young",
                        "Fresh\u{202e}Mod",
                        50_000,
                        Some("2026-11-01T00:00:01Z"),
                        Some("t2"),
                        None,
                    ),
                    // 超过 30 天但下载量 999：触发。
                    modrinth_project_json(
                        "dep-small",
                        "Small Mod",
                        SMALL_DOWNLOADS - 1,
                        Some("2024-05-01T00:00:00Z"),
                        Some("t3"),
                        None,
                    ),
                    // 缺失创建时间：按偏新保守触发，created_at 为 None。
                    modrinth_project_json(
                        "dep-no-date",
                        "Undated Mod",
                        99_999,
                        None,
                        Some("t4"),
                        None,
                    ),
                ])),
            )
            .mount(&server)
            .await;

        let pf = test_facade(&server.uri(), &server.uri());
        let snapshot = OwnerSnapshot {
            team_id: Some("team-a".into()),
            organization_id: None,
            author_ids: Vec::new(),
        };
        let current_refs = vec![ProjectRef {
            platform: Platform::Modrinth,
            project_id: "dep-already-there".into(),
        }];
        let new_refs = vec![
            ProjectRef {
                platform: Platform::Modrinth,
                project_id: "dep-already-there".into(),
            },
            ProjectRef {
                platform: Platform::Modrinth,
                project_id: "dep-young".into(),
            },
            // 重复引用去重，不重复产出理由。
            ProjectRef {
                platform: Platform::Modrinth,
                project_id: "dep-young".into(),
            },
            ProjectRef {
                platform: Platform::Modrinth,
                project_id: "dep-established".into(),
            },
            ProjectRef {
                platform: Platform::Modrinth,
                project_id: "dep-small".into(),
            },
            ProjectRef {
                platform: Platform::Modrinth,
                project_id: "dep-no-date".into(),
            },
        ];

        let outcome = pf
            .source_signals_at(
                Platform::Modrinth,
                "pack1",
                "v2",
                &new_refs,
                &current_refs,
                Some(&snapshot),
                fixed_now(),
            )
            .await
            .unwrap();

        assert_eq!(
            outcome,
            SignalOutcome::Signals(vec![
                ConfirmReason::NewDependency {
                    platform: Platform::Modrinth,
                    project_id: "dep-no-date".into(),
                    title: "Undated Mod".into(),
                    created_at: None,
                    downloads: 99_999,
                },
                ConfirmReason::NewDependency {
                    platform: Platform::Modrinth,
                    project_id: "dep-small".into(),
                    title: "Small Mod".into(),
                    created_at: Some("2024-05-01T00:00:00Z".into()),
                    downloads: 999,
                },
                ConfirmReason::NewDependency {
                    platform: Platform::Modrinth,
                    project_id: "dep-young".into(),
                    title: "Fresh\u{202e}Mod".into(),
                    created_at: Some("2026-11-01T00:00:01Z".into()),
                    downloads: 50_000,
                },
            ])
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn existing_dependencies_skip_batch_project_requests() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/925200"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": curseforge_mod_json(
                    925200,
                    "CF Pack",
                    50_000,
                    Some("2024-01-01T00:00:00Z"),
                    &[(10, "Alice")],
                )
            })))
            .mount(&server)
            .await;

        let pf = test_facade(&server.uri(), &server.uri());
        let snapshot = OwnerSnapshot {
            team_id: None,
            organization_id: None,
            author_ids: vec![10],
        };
        let refs = vec![ProjectRef {
            platform: Platform::CurseForge,
            project_id: "12345".into(),
        }];

        // 未挂载 POST /v1/mods，若发起批量请求会 404 失败；全为已有依赖应直接通过。
        let outcome = pf
            .source_signals_at(
                Platform::CurseForge,
                "925200",
                "777",
                &refs,
                &refs,
                Some(&snapshot),
                fixed_now(),
            )
            .await
            .unwrap();
        assert_eq!(outcome, SignalOutcome::Signals(Vec::new()));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn curseforge_new_dependencies_detect_young_and_small_and_skip_established() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/925200"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": curseforge_mod_json(
                    925200,
                    "CF Pack",
                    50_000,
                    Some("2024-01-01T00:00:00Z"),
                    &[(10, "Alice")],
                )
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/mods"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [
                    curseforge_mod_json(
                        100,
                        "Old Popular",
                        50_000,
                        Some("2023-01-01T00:00:00Z"),
                        &[(1, "Dev")],
                    ),
                    curseforge_mod_json(
                        200,
                        "Brand New CF",
                        10_000,
                        Some("2026-11-20T12:00:00Z"),
                        &[(2, "Dev2")],
                    ),
                    curseforge_mod_json(
                        300,
                        "Tiny CF",
                        250,
                        Some("2022-01-01T00:00:00Z"),
                        &[(3, "Dev3")],
                    ),
                ]
            })))
            .mount(&server)
            .await;

        let pf = test_facade(&server.uri(), &server.uri());
        let snapshot = OwnerSnapshot {
            team_id: None,
            organization_id: None,
            author_ids: vec![10],
        };
        let new_refs = vec![
            ProjectRef {
                platform: Platform::CurseForge,
                project_id: "100".into(),
            },
            ProjectRef {
                platform: Platform::CurseForge,
                project_id: "200".into(),
            },
            ProjectRef {
                platform: Platform::CurseForge,
                project_id: "300".into(),
            },
        ];

        let outcome = pf
            .source_signals_at(
                Platform::CurseForge,
                "925200",
                "777",
                &new_refs,
                &[],
                Some(&snapshot),
                fixed_now(),
            )
            .await
            .unwrap();
        assert_eq!(
            outcome,
            SignalOutcome::Signals(vec![
                ConfirmReason::NewDependency {
                    platform: Platform::CurseForge,
                    project_id: "200".into(),
                    title: "Brand New CF".into(),
                    created_at: Some("2026-11-20T12:00:00Z".into()),
                    downloads: 10_000,
                },
                ConfirmReason::NewDependency {
                    platform: Platform::CurseForge,
                    project_id: "300".into(),
                    title: "Tiny CF".into(),
                    created_at: Some("2022-01-01T00:00:00Z".into()),
                    downloads: 250,
                },
            ])
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn any_request_failure_or_incomplete_batch_fails_the_whole_check() {
        let snapshot_mr = OwnerSnapshot {
            team_id: Some("team-a".into()),
            organization_id: None,
            author_ids: Vec::new(),
        };
        let snapshot_cf = OwnerSnapshot {
            team_id: None,
            organization_id: None,
            author_ids: vec![10],
        };

        // 1. 工程归属请求失败（404）-> Err。
        {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/project/pack1"))
                .respond_with(ResponseTemplate::new(404))
                .mount(&server)
                .await;
            let pf = test_facade(&server.uri(), &server.uri());
            assert!(
                pf.source_signals_at(
                    Platform::Modrinth,
                    "pack1",
                    "v2",
                    &[],
                    &[],
                    Some(&snapshot_mr),
                    fixed_now(),
                )
                .await
                .is_err()
            );
        }

        // 2. Modrinth 版本列表请求失败（403）-> Err。
        {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/project/pack1"))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(modrinth_project_json(
                        "pack1",
                        "Petal Pack",
                        5000,
                        Some("2025-01-01T00:00:00Z"),
                        Some("team-a"),
                        None,
                    )),
                )
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/project/pack1/version"))
                .respond_with(ResponseTemplate::new(403))
                .mount(&server)
                .await;
            let pf = test_facade(&server.uri(), &server.uri());
            assert!(
                pf.source_signals_at(
                    Platform::Modrinth,
                    "pack1",
                    "v2",
                    &[],
                    &[],
                    Some(&snapshot_mr),
                    fixed_now(),
                )
                .await
                .is_err()
            );
        }

        // 3. Modrinth 批量依赖请求只返回部分工程 -> Err。
        {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/project/pack1"))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(modrinth_project_json(
                        "pack1",
                        "Petal Pack",
                        5000,
                        Some("2025-01-01T00:00:00Z"),
                        Some("team-a"),
                        None,
                    )),
                )
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/project/pack1/version"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                    modrinth_version_json("v1", "pack1", "2026-01-01T00:00:00Z", Some("user-a")),
                    modrinth_version_json("v2", "pack1", "2026-06-01T00:00:00Z", Some("user-a")),
                ])))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/projects"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                    modrinth_project_json(
                        "dep-a",
                        "Dep A",
                        50_000,
                        Some("2024-01-01T00:00:00Z"),
                        Some("t1"),
                        None,
                    )
                ])))
                .mount(&server)
                .await;
            let pf = test_facade(&server.uri(), &server.uri());
            let new_refs = vec![
                ProjectRef {
                    platform: Platform::Modrinth,
                    project_id: "dep-a".into(),
                },
                ProjectRef {
                    platform: Platform::Modrinth,
                    project_id: "dep-missing".into(),
                },
            ];
            assert!(
                pf.source_signals_at(
                    Platform::Modrinth,
                    "pack1",
                    "v2",
                    &new_refs,
                    &[],
                    Some(&snapshot_mr),
                    fixed_now(),
                )
                .await
                .is_err()
            );
        }

        // 4. CurseForge 批量依赖请求失败（403）或缺失条目 -> Err。
        {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/v1/mods/925200"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "data": curseforge_mod_json(
                        925200,
                        "CF Pack",
                        50_000,
                        Some("2024-01-01T00:00:00Z"),
                        &[(10, "Alice")],
                    )
                })))
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path("/v1/mods"))
                .respond_with(ResponseTemplate::new(403))
                .mount(&server)
                .await;
            let pf = test_facade(&server.uri(), &server.uri());
            let new_refs = vec![ProjectRef {
                platform: Platform::CurseForge,
                project_id: "100".into(),
            }];
            assert!(
                pf.source_signals_at(
                    Platform::CurseForge,
                    "925200",
                    "777",
                    &new_refs,
                    &[],
                    Some(&snapshot_cf),
                    fixed_now(),
                )
                .await
                .is_err()
            );
        }

        // 5. CurseForge 批量依赖响应缺失条目 -> Err。
        {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/v1/mods/925200"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "data": curseforge_mod_json(
                        925200,
                        "CF Pack",
                        50_000,
                        Some("2024-01-01T00:00:00Z"),
                        &[(10, "Alice")],
                    )
                })))
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path("/v1/mods"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "data": [
                        curseforge_mod_json(
                            100,
                            "Dep 100",
                            50_000,
                            Some("2024-01-01T00:00:00Z"),
                            &[(1, "Dev")],
                        )
                    ]
                })))
                .mount(&server)
                .await;
            let pf = test_facade(&server.uri(), &server.uri());
            let new_refs = vec![
                ProjectRef {
                    platform: Platform::CurseForge,
                    project_id: "100".into(),
                },
                ProjectRef {
                    platform: Platform::CurseForge,
                    project_id: "200".into(),
                },
            ];
            assert!(
                pf.source_signals_at(
                    Platform::CurseForge,
                    "925200",
                    "777",
                    &new_refs,
                    &[],
                    Some(&snapshot_cf),
                    fixed_now(),
                )
                .await
                .is_err()
            );
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn combines_new_uploader_and_new_dependency_signals() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/project/pack1"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(modrinth_project_json(
                    "pack1",
                    "Petal Pack",
                    5000,
                    Some("2025-01-01T00:00:00Z"),
                    Some("team-a"),
                    None,
                )),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/project/pack1/version"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                modrinth_version_json("v1", "pack1", "2026-01-01T00:00:00Z", Some("user-old")),
                modrinth_version_json("v2", "pack1", "2026-11-25T00:00:00Z", Some("user-fresh")),
            ])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/projects"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!([modrinth_project_json(
                    "dep-tiny",
                    "Tiny Dep",
                    12,
                    Some("2026-11-24T00:00:00Z"),
                    Some("t9"),
                    None,
                )])),
            )
            .mount(&server)
            .await;

        let pf = test_facade(&server.uri(), &server.uri());
        let snapshot = OwnerSnapshot {
            team_id: Some("team-a".into()),
            organization_id: None,
            author_ids: Vec::new(),
        };
        let new_refs = vec![ProjectRef {
            platform: Platform::Modrinth,
            project_id: "dep-tiny".into(),
        }];

        let outcome = pf
            .source_signals(
                Platform::Modrinth,
                "pack1",
                "v2",
                &new_refs,
                &[],
                Some(&snapshot),
            )
            .await
            .unwrap();
        assert_eq!(
            outcome,
            SignalOutcome::Signals(vec![
                ConfirmReason::NewUploader {
                    uploader_id: "user-fresh".into(),
                },
                ConfirmReason::NewDependency {
                    platform: Platform::Modrinth,
                    project_id: "dep-tiny".into(),
                    title: "Tiny Dep".into(),
                    created_at: Some("2026-11-24T00:00:00Z".into()),
                    downloads: 12,
                },
            ])
        );
    }
}
