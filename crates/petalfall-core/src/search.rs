//! 资源搜索与工程详情：Modrinth + CurseForge 双源。
//!
//! Modrinth 无需鉴权直连；CurseForge 需 API key（运行期环境变量或构建期内嵌，见
//! [`CurseForgeClient::from_env`]）。没有 key 时 CurseForge 不参与，并在结果的 `skipped` 里如实报出
//! 「未配置密钥」，而不是悄悄只剩 Modrinth。聚合、合并、翻页逻辑在 petalfall-modplatform，门面只负责
//! 按配置构建两个客户端并转调。
//!
//! 中文名也在门面这一层接上：含汉字的查询按内置对照表换成英文关键词再发给平台，第一页按相关度排序时
//! 把候选条目挪到最前；所有搜索结果与工程详情都按平台 slug 反查挂上中文名。

use std::borrow::Cow;

use petalfall_modplatform::zh_names::{embedded, plan, zh_kind_of, zh_kinds};
use petalfall_modplatform::{
    AggregateResult, CurseForgeClient, CurseForgeSource, ModrinthClient, Platform, ProjectDetail,
    SearchCursor, SearchEntry, SearchQuery, SkipReason, SortField, ZhIndex, ZhKind, ZhMode, ZhName,
    ZhQuery, aggregate_search, curseforge_detail, modrinth_detail,
};

use crate::error::{CoreError, Result};
use crate::facade::Petalfall;

/// 一页搜索结果，连同中文查询的改写情况。
#[derive(Debug)]
pub struct SearchPage {
    /// 两个平台的聚合结果。
    pub result: AggregateResult,
    /// 查询含汉字且资源类型适用时的改写情况；其余搜索为 `None`。
    pub zh_query: Option<ZhQuery>,
}

impl Petalfall {
    /// 聚合搜索第一页，两个平台都参与（CurseForge 仍受密钥与分类换算约束），中文查询按默认方式改写。
    pub async fn search(&self, query: &SearchQuery) -> Result<AggregateResult> {
        Ok(self
            .search_page(query, None, None, ZhMode::Auto)
            .await?
            .result)
    }

    /// 聚合搜索一页。`only` 为 `Some` 时只搜该平台；`cursor` 为上一页返回的游标，首页传 `None`；
    /// `zh` 是用户对中文查询的选择。
    ///
    /// 单平台失败不影响另一平台（失败记在 [`AggregateResult::errors`]）；没有参与的平台及原因记在
    /// [`AggregateResult::skipped`]。
    pub async fn search_page(
        &self,
        query: &SearchQuery,
        only: Option<Platform>,
        cursor: Option<&SearchCursor>,
        zh: ZhMode,
    ) -> Result<SearchPage> {
        let index = embedded_index().await?;
        self.search_page_with(index, query, only, cursor, zh).await
    }

    /// [`Self::search_page`] 的实现，对照表由调用方给出。
    pub(crate) async fn search_page_with(
        &self,
        index: &'static ZhIndex,
        query: &SearchQuery,
        only: Option<Platform>,
        cursor: Option<&SearchCursor>,
        zh: ZhMode,
    ) -> Result<SearchPage> {
        let zh_plan = match &query.query {
            Some(text) => {
                let text = text.clone();
                let kinds = zh_kinds(&query.effective_types());
                tokio::task::spawn_blocking(move || plan(index, &text, &kinds, zh)).await??
            }
            None => None,
        };
        let sent = match &zh_plan {
            Some(zh_plan) => Cow::Owned(SearchQuery {
                query: Some(zh_plan.sent.clone()),
                ..query.clone()
            }),
            None => Cow::Borrowed(query),
        };

        let modrinth = ModrinthClient::new(self.http()).with_base_url(self.modrinth_base());
        let curseforge = if only == Some(Platform::Modrinth) {
            None
        } else {
            Some(self.configured_curseforge_client()?)
        };
        let curseforge_source = match &curseforge {
            None => CurseForgeSource::Skipped(SkipReason::Filtered),
            Some(None) => CurseForgeSource::Skipped(SkipReason::KeyMissing),
            Some(Some(client)) => CurseForgeSource::Enabled(client),
        };
        let modrinth = (only != Some(Platform::CurseForge)).then_some(&modrinth);
        let mut result = aggregate_search(modrinth, curseforge_source, &sent, cursor).await;
        for entry in &mut result.hits {
            entry.zh_name = zh_name_of(index, entry);
        }
        let zh_query = zh_plan.map(|zh_plan| {
            // 挪前是为了让用户要找的那个条目出现在最上面，只在首页做；用户选了别的排序时要的就是那个顺序，不动。
            if cursor.is_none() && query.sort == SortField::Relevance {
                promote(&mut result.hits, &zh_plan.order);
            }
            zh_plan.query
        });
        Ok(SearchPage { result, zh_query })
    }

    /// 取工程详情。CurseForge 的工程 id 必须是十进制数字。
    pub async fn project_detail(
        &self,
        platform: Platform,
        project_id: &str,
    ) -> Result<ProjectDetail> {
        let index = embedded_index().await?;
        self.project_detail_with(index, platform, project_id).await
    }

    /// [`Self::project_detail`] 的实现，对照表由调用方给出。
    pub(crate) async fn project_detail_with(
        &self,
        index: &ZhIndex,
        platform: Platform,
        project_id: &str,
    ) -> Result<ProjectDetail> {
        let mut detail = match platform {
            Platform::Modrinth => {
                let client = ModrinthClient::new(self.http()).with_base_url(self.modrinth_base());
                modrinth_detail(&client, project_id).await?
            }
            Platform::CurseForge => {
                let mod_id: u32 = project_id
                    .parse()
                    .map_err(|_| CoreError::InvalidProjectId {
                        platform: Platform::CurseForge.display_name(),
                        project_id: project_id.to_owned(),
                    })?;
                let client = self.curseforge_client()?;
                curseforge_detail(&client, mod_id).await?
            }
        };
        detail.zh_name = zh_kind_of(detail.resource_type).and_then(|kind| {
            source_zh_name(
                index,
                kind,
                detail.platform,
                detail.slug.as_deref(),
                &detail.project_id,
            )
        });
        Ok(detail)
    }

    /// 搜索用的 CurseForge 客户端：没有可用 key 返回 `Ok(None)`，由搜索结果报 `key_missing`；
    /// 其余构建失败照常冒泡。安装、详情等必须用到 CurseForge 的路径走 `curseforge_client`，缺 key 即报错。
    pub(crate) fn configured_curseforge_client(&self) -> Result<Option<CurseForgeClient>> {
        match CurseForgeClient::from_env(self.http()) {
            Ok(client) => Ok(Some(client.with_base_url(self.curseforge_base()))),
            Err(petalfall_modplatform::Error::CurseForgeKeyMissing) => {
                tracing::info!("没有可用的 CurseForge API key，CurseForge 不参与");
                Ok(None)
            }
            Err(other) => Err(other.into()),
        }
    }
}

/// 内嵌对照表的索引。第一次调用要解析整张表，放到阻塞线程池里做。
async fn embedded_index() -> Result<&'static ZhIndex> {
    Ok(tokio::task::spawn_blocking(embedded)
        .await?
        .map_err(petalfall_modplatform::Error::ZhTable)?)
}

/// 一条结果的中文名：先按主来源查，查不到再按另一个平台的来源查。
fn zh_name_of(index: &ZhIndex, entry: &SearchEntry) -> Option<ZhName> {
    let kind = zh_kind_of(entry.resource_type)?;
    source_zh_name(
        index,
        kind,
        entry.platform,
        entry.slug.as_deref(),
        &entry.project_id,
    )
    .or_else(|| {
        entry
            .sources
            .iter()
            .filter(|source| source.platform != entry.platform)
            .find_map(|source| {
                source_zh_name(
                    index,
                    kind,
                    source.platform,
                    source.slug.as_deref(),
                    &source.project_id,
                )
            })
    })
}

/// 按某个平台上的工程反查中文名。表的 Modrinth 列可能写的是项目 id 而不是 slug，所以 Modrinth 一侧
/// slug 查不到再按项目 id 查；CurseForge 一侧只认 slug。
fn source_zh_name(
    index: &ZhIndex,
    kind: ZhKind,
    platform: Platform,
    slug: Option<&str>,
    project_id: &str,
) -> Option<ZhName> {
    slug.and_then(|slug| index.lookup(kind, platform, slug))
        .or_else(|| match platform {
            Platform::Modrinth => index.lookup(kind, platform, project_id),
            Platform::CurseForge => None,
        })
}

/// 中文名落在 `order` 里的条目按 `order` 的名次挪到最前；`sort_by_key` 是稳定排序，其余条目保持原有相对顺序。
fn promote(hits: &mut [SearchEntry], order: &[(ZhKind, u32)]) {
    hits.sort_by_key(|entry| {
        entry
            .zh_name
            .as_ref()
            .and_then(|name| {
                order
                    .iter()
                    .position(|&ranked| ranked == (name.kind, name.mcmod_id))
            })
            .unwrap_or(order.len())
    });
}

#[cfg(test)]
mod tests {
    use super::zh_name_of;
    use crate::config::PetalfallConfig;
    use crate::error::CoreError;
    use crate::facade::Petalfall;
    use petalfall_modplatform::{
        HitSource, Platform, ResourceType, SearchEntry, SearchQuery, SkipReason, SortField,
        ZhCandidate, ZhIndex, ZhKind, ZhMode, ZhName, ZhOutcome, ZhQuery,
    };
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn modrinth_search_body() -> &'static str {
        r#"{"hits":[{"project_id":"AABBCC","slug":"sodium","title":"Sodium",
            "description":"性能优化","project_type":"mod","downloads":123456,"follows":10,
            "author":"jellysquid","date_modified":"2026-01-01T00:00:00Z"}],
            "offset":0,"limit":20,"total_hits":1}"#
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn search_returns_modrinth_hits_and_reports_curseforge_state() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/search"))
            .respond_with(ResponseTemplate::new(200).set_body_string(modrinth_search_body()))
            .mount(&server)
            .await;
        // 把 CurseForge 端点也指向 mock：若测试环境恰好有 API key，也不会打到生产端点。
        Mock::given(method("GET"))
            .and(path("/v1/mods/search"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"{"data":[],"pagination":{"index":0,"pageSize":20,"resultCount":0,"totalCount":0}}"#,
            ))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let petalfall = Petalfall::for_test(
            PetalfallConfig::default(),
            tmp.path().to_path_buf(),
            tmp.path().to_path_buf(),
        )
        .with_modrinth_base(server.uri())
        .with_curseforge_base(server.uri());

        let result = petalfall.search(&SearchQuery::new("sodium")).await.unwrap();

        let hit = result
            .hits
            .iter()
            .find(|h| h.slug.as_deref() == Some("sodium"))
            .unwrap();
        assert_eq!(hit.platform, Platform::Modrinth);
        assert_eq!(hit.downloads, 123456);
        assert_eq!(hit.title, "Sodium");
        // 有没有 key 取决于运行环境；两种情况都必须有明确交代：要么 CurseForge 参与，要么报未配置。
        let curseforge_configured = petalfall.configured_curseforge_client().unwrap().is_some();
        let reported_missing = result
            .skipped
            .iter()
            .any(|s| s.platform == Platform::CurseForge && s.reason == SkipReason::KeyMissing);
        assert_eq!(reported_missing, !curseforge_configured);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn only_modrinth_filters_curseforge_out() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/search"))
            .respond_with(ResponseTemplate::new(200).set_body_string(modrinth_search_body()))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = Petalfall::for_test(
            PetalfallConfig::default(),
            tmp.path().to_path_buf(),
            tmp.path().to_path_buf(),
        )
        .with_modrinth_base(server.uri())
        .with_curseforge_base(server.uri());

        let result = petalfall
            .search_page(
                &SearchQuery::new("sodium"),
                Some(Platform::Modrinth),
                None,
                ZhMode::Auto,
            )
            .await
            .unwrap()
            .result;
        assert_eq!(result.hits.len(), 1);
        assert_eq!(result.skipped.len(), 1);
        assert_eq!(result.skipped[0].platform, Platform::CurseForge);
        assert_eq!(result.skipped[0].reason, SkipReason::Filtered);
        assert!(result.is_complete());
    }

    #[tokio::test]
    async fn curseforge_detail_rejects_non_numeric_id_before_network() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = Petalfall::for_test(
            PetalfallConfig::default(),
            tmp.path().to_path_buf(),
            tmp.path().to_path_buf(),
        );
        let err = petalfall
            .project_detail(Platform::CurseForge, "jei")
            .await
            .unwrap_err();
        assert!(
            matches!(&err, crate::error::CoreError::InvalidProjectId { project_id, .. } if project_id == "jei"),
            "实际：{err:?}"
        );
    }

    /// 测试用对照表。Sodium 的 mr 列写的是 Modrinth 项目 id 而不是 slug；JEI 只有 CurseForge 链接。
    const ZH_TABLE: &str = "m\t2021\tcreate\tcreate\t机械动力\tCreate\t\n\
        m\t2023\tcreate-steam-n-rails\tcreate-steam-n-rails\t机械动力：蒸汽与铁路\tCreate: Steam 'n' Rails\t\n\
        m\t2785\t\tAANobbMI\t钠\tSodium\t\n\
        m\t1\tjei\t\tJEI物品管理器/物品管理器\tJust Enough Items\tJEI\n\
        p\t2\tcreate-above-and-beyond\tcreate-above-and-beyond\t机械动力：天空之城\tCreate: Above and Beyond\t\n";

    fn zh_index() -> &'static ZhIndex {
        Box::leak(Box::new(ZhIndex::parse(ZH_TABLE).unwrap()))
    }

    fn mod_candidate(mcmod_id: u32, zh: &str, en: &str) -> ZhCandidate {
        ZhCandidate {
            kind: ZhKind::Mod,
            mcmod_id,
            zh: zh.to_owned(),
            en: Some(en.to_owned()),
        }
    }

    fn create_candidate() -> ZhCandidate {
        mod_candidate(2021, "机械动力", "Create")
    }

    fn rails_candidate() -> ZhCandidate {
        mod_candidate(2023, "机械动力：蒸汽与铁路", "Create: Steam 'n' Rails")
    }

    fn mock_petalfall(dir: &std::path::Path, server: &MockServer) -> Petalfall {
        Petalfall::for_test(
            PetalfallConfig::default(),
            dir.to_path_buf(),
            dir.to_path_buf(),
        )
        .with_modrinth_base(server.uri())
        .with_curseforge_base(server.uri())
    }

    /// Modrinth 搜索响应。每条命中是（项目 id，slug，工程类型），标题取 slug，作者都相同。
    fn modrinth_page(hits: &[(&str, &str, &str)], total: u64) -> serde_json::Value {
        let hits: Vec<serde_json::Value> = hits
            .iter()
            .map(|(id, slug, project_type)| {
                serde_json::json!({
                    "project_id": id, "slug": slug, "title": slug, "description": "d",
                    "project_type": project_type, "downloads": 1, "follows": 1,
                    "author": "someone", "date_modified": "2026-01-01T00:00:00Z"
                })
            })
            .collect();
        serde_json::json!({"hits": hits, "offset": 0, "limit": 20, "total_hits": total})
    }

    async fn mount_modrinth_search(server: &MockServer, offset: u32, body: serde_json::Value) {
        Mock::given(method("GET"))
            .and(path("/search"))
            .and(query_param("offset", offset.to_string()))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(server)
            .await;
    }

    /// 发到 `at` 的各次请求里查询参数 `name` 的值，按收到的先后；某次没带该参数记为 `None`。
    async fn sent_param(server: &MockServer, at: &str, name: &str) -> Vec<Option<String>> {
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.url.path() == at)
            .map(|request| {
                request
                    .url
                    .query_pairs()
                    .find(|(key, _)| key == name)
                    .map(|(_, value)| value.into_owned())
            })
            .collect()
    }

    fn some(text: &str) -> Option<String> {
        Some(text.to_owned())
    }

    /// 每条结果的（slug，中文主名）。
    fn slugs_and_names(hits: &[SearchEntry]) -> Vec<(&str, Option<&str>)> {
        hits.iter()
            .map(|hit| {
                (
                    hit.slug.as_deref().unwrap(),
                    hit.zh_name.as_ref().map(|name| name.zh.as_str()),
                )
            })
            .collect()
    }

    /// 首页先是没有候选的 Sodium 与 other-a，候选「机械动力」与「蒸汽与铁路」排在后面。
    fn candidates_late_page() -> serde_json::Value {
        modrinth_page(
            &[
                ("AANobbMI", "sodium", "mod"),
                ("a1", "other-a", "mod"),
                ("s1", "create-steam-n-rails", "mod"),
                ("b1", "other-b", "mod"),
                ("c1", "create", "mod"),
            ],
            5,
        )
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn chinese_query_sends_english_keyword_to_both_platforms() {
        let server = MockServer::start().await;
        mount_modrinth_search(
            &server,
            0,
            modrinth_page(&[("AANobbMI", "sodium", "mod"), ("c1", "create", "mod")], 2),
        )
        .await;
        // CurseForge 一侧的 create 与 Modrinth 的同名同作者，会合成一张卡；JEI 只在 CurseForge 上。
        Mock::given(method("GET"))
            .and(path("/v1/mods/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [
                    {"id": 238222, "name": "jei", "slug": "jei", "summary": "d",
                     "downloadCount": 1, "classId": 6, "authors": [{"id": 1, "name": "someone"}]},
                    {"id": 328085, "name": "create", "slug": "create", "summary": "d",
                     "downloadCount": 1, "classId": 6, "authors": [{"id": 1, "name": "someone"}]}
                ],
                "pagination": {"index": 0, "pageSize": 20, "resultCount": 2, "totalCount": 2}
            })))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = mock_petalfall(tmp.path(), &server);

        let page = petalfall
            .search_page_with(
                zh_index(),
                &SearchQuery::new("机械动力"),
                None,
                None,
                ZhMode::Auto,
            )
            .await
            .unwrap();

        assert_eq!(
            page.zh_query,
            Some(ZhQuery {
                input: "机械动力".to_owned(),
                sent: "Create".to_owned(),
                outcome: ZhOutcome::Auto,
                used: Some(create_candidate()),
                others: vec![rails_candidate()],
            })
        );
        assert_eq!(
            sent_param(&server, "/search", "query").await,
            [some("Create")]
        );
        let curseforge_sent = sent_param(&server, "/v1/mods/search", "searchFilter").await;
        if petalfall.configured_curseforge_client().unwrap().is_some() {
            assert_eq!(curseforge_sent, [some("Create")]);
            // 交织后是 sodium、jei、create（合并卡），候选 create 挪到最前；JEI 按 CurseForge slug 挂名。
            assert_eq!(
                slugs_and_names(&page.result.hits),
                [
                    ("create", Some("机械动力")),
                    ("sodium", Some("钠")),
                    ("jei", Some("JEI物品管理器")),
                ]
            );
            assert_eq!(page.result.hits[0].sources.len(), 2);
        } else {
            assert!(curseforge_sent.is_empty());
            assert_eq!(
                slugs_and_names(&page.result.hits),
                [("create", Some("机械动力")), ("sodium", Some("钠"))]
            );
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn first_page_moves_candidates_to_front_in_rank_order() {
        let server = MockServer::start().await;
        mount_modrinth_search(&server, 0, candidates_late_page()).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = mock_petalfall(tmp.path(), &server);

        let page = petalfall
            .search_page_with(
                zh_index(),
                &SearchQuery::new("机械动力"),
                Some(Platform::Modrinth),
                None,
                ZhMode::Auto,
            )
            .await
            .unwrap();

        assert_eq!(
            slugs_and_names(&page.result.hits),
            [
                ("create", Some("机械动力")),
                ("create-steam-n-rails", Some("机械动力：蒸汽与铁路")),
                ("sodium", Some("钠")),
                ("other-a", None),
                ("other-b", None),
            ]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn sort_by_downloads_keeps_platform_order() {
        let server = MockServer::start().await;
        mount_modrinth_search(&server, 0, candidates_late_page()).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = mock_petalfall(tmp.path(), &server);
        let query = SearchQuery {
            sort: SortField::Downloads,
            ..SearchQuery::new("机械动力")
        };

        let page = petalfall
            .search_page_with(
                zh_index(),
                &query,
                Some(Platform::Modrinth),
                None,
                ZhMode::Auto,
            )
            .await
            .unwrap();

        // 关键词照样改写，只是不挪。
        assert_eq!(
            sent_param(&server, "/search", "query").await,
            [some("Create")]
        );
        assert_eq!(page.zh_query.map(|zh| zh.outcome), Some(ZhOutcome::Auto));
        assert_eq!(
            slugs_and_names(&page.result.hits),
            [
                ("sodium", Some("钠")),
                ("other-a", None),
                ("create-steam-n-rails", Some("机械动力：蒸汽与铁路")),
                ("other-b", None),
                ("create", Some("机械动力")),
            ]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn later_pages_keep_platform_order() {
        let server = MockServer::start().await;
        mount_modrinth_search(
            &server,
            0,
            modrinth_page(
                &[
                    ("a1", "other-a", "mod"),
                    ("b1", "other-b", "mod"),
                    ("c1", "other-c", "mod"),
                    ("d1", "other-d", "mod"),
                    ("e1", "other-e", "mod"),
                ],
                10,
            ),
        )
        .await;
        mount_modrinth_search(
            &server,
            5,
            modrinth_page(
                &[
                    ("f1", "other-f", "mod"),
                    ("s1", "create-steam-n-rails", "mod"),
                    ("g1", "other-g", "mod"),
                    ("c1", "create", "mod"),
                    ("h1", "other-h", "mod"),
                ],
                10,
            ),
        )
        .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = mock_petalfall(tmp.path(), &server);
        let query = SearchQuery {
            limit: 5,
            ..SearchQuery::new("机械动力")
        };

        let first = petalfall
            .search_page_with(
                zh_index(),
                &query,
                Some(Platform::Modrinth),
                None,
                ZhMode::Auto,
            )
            .await
            .unwrap();
        let cursor = first.result.next_cursor.unwrap();
        let second = petalfall
            .search_page_with(
                zh_index(),
                &query,
                Some(Platform::Modrinth),
                Some(&cursor),
                ZhMode::Auto,
            )
            .await
            .unwrap();

        assert_eq!(
            sent_param(&server, "/search", "query").await,
            [some("Create"), some("Create")]
        );
        assert_eq!(
            slugs_and_names(&second.result.hits),
            [
                ("other-f", None),
                ("create-steam-n-rails", Some("机械动力：蒸汽与铁路")),
                ("other-g", None),
                ("create", Some("机械动力")),
                ("other-h", None),
            ]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pick_sends_chosen_candidate_and_moves_it_first() {
        let server = MockServer::start().await;
        mount_modrinth_search(
            &server,
            0,
            modrinth_page(
                &[
                    ("c1", "create", "mod"),
                    ("s1", "create-steam-n-rails", "mod"),
                ],
                2,
            ),
        )
        .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = mock_petalfall(tmp.path(), &server);
        let pick = ZhMode::Pick {
            kind: ZhKind::Mod,
            mcmod_id: 2023,
        };

        let page = petalfall
            .search_page_with(
                zh_index(),
                &SearchQuery::new("机械动力"),
                Some(Platform::Modrinth),
                None,
                pick,
            )
            .await
            .unwrap();

        assert_eq!(
            sent_param(&server, "/search", "query").await,
            [some("Create Steam n Rails")]
        );
        assert_eq!(
            page.zh_query,
            Some(ZhQuery {
                input: "机械动力".to_owned(),
                sent: "Create Steam n Rails".to_owned(),
                outcome: ZhOutcome::Picked,
                used: Some(rails_candidate()),
                others: vec![create_candidate()],
            })
        );
        assert_eq!(
            slugs_and_names(&page.result.hits),
            [
                ("create-steam-n-rails", Some("机械动力：蒸汽与铁路")),
                ("create", Some("机械动力")),
            ]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn raw_and_unmatched_queries_send_input_unchanged() {
        let server = MockServer::start().await;
        mount_modrinth_search(
            &server,
            0,
            modrinth_page(&[("AANobbMI", "sodium", "mod"), ("c1", "create", "mod")], 2),
        )
        .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = mock_petalfall(tmp.path(), &server);

        let raw = petalfall
            .search_page_with(
                zh_index(),
                &SearchQuery::new("机械动力"),
                Some(Platform::Modrinth),
                None,
                ZhMode::Raw,
            )
            .await
            .unwrap();
        let unmatched = petalfall
            .search_page_with(
                zh_index(),
                &SearchQuery::new("量子纠缠"),
                Some(Platform::Modrinth),
                None,
                ZhMode::Auto,
            )
            .await
            .unwrap();

        assert_eq!(
            sent_param(&server, "/search", "query").await,
            [some("机械动力"), some("量子纠缠")]
        );
        assert_eq!(
            raw.zh_query,
            Some(ZhQuery {
                input: "机械动力".to_owned(),
                sent: "机械动力".to_owned(),
                outcome: ZhOutcome::Raw,
                used: None,
                others: vec![create_candidate(), rails_candidate()],
            })
        );
        // 按原文搜时不挪：create 仍在 sodium 之后。
        assert_eq!(
            slugs_and_names(&raw.result.hits),
            [("sodium", Some("钠")), ("create", Some("机械动力"))]
        );
        assert_eq!(
            unmatched.zh_query,
            Some(ZhQuery {
                input: "量子纠缠".to_owned(),
                sent: "量子纠缠".to_owned(),
                outcome: ZhOutcome::NoMatch,
                used: None,
                others: Vec::new(),
            })
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pick_of_unknown_entry_fails_before_any_request() {
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = mock_petalfall(tmp.path(), &server);
        let pick = ZhMode::Pick {
            kind: ZhKind::Modpack,
            mcmod_id: 999,
        };

        let err = petalfall
            .search_page_with(zh_index(), &SearchQuery::new("机械动力"), None, None, pick)
            .await
            .unwrap_err();

        assert!(
            matches!(
                err,
                CoreError::ModPlatform(petalfall_modplatform::Error::ZhPickUnknown {
                    kind: "modpack",
                    mcmod_id: 999
                })
            ),
            "实际：{err:?}"
        );
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn english_search_and_browse_still_get_names() {
        let server = MockServer::start().await;
        mount_modrinth_search(
            &server,
            0,
            modrinth_page(
                &[
                    ("c1", "create", "mod"),
                    ("AANobbMI", "sodium", "mod"),
                    ("x1", "other", "mod"),
                ],
                3,
            ),
        )
        .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = mock_petalfall(tmp.path(), &server);

        let english = petalfall
            .search_page_with(
                zh_index(),
                &SearchQuery::new("create"),
                Some(Platform::Modrinth),
                None,
                ZhMode::Auto,
            )
            .await
            .unwrap();
        let browse = petalfall
            .search_page_with(
                zh_index(),
                &SearchQuery::default(),
                Some(Platform::Modrinth),
                None,
                ZhMode::Auto,
            )
            .await
            .unwrap();

        assert_eq!(
            sent_param(&server, "/search", "query").await,
            [some("create"), None]
        );
        let expected = [
            ("create", Some("机械动力")),
            ("sodium", Some("钠")),
            ("other", None),
        ];
        for page in [&english, &browse] {
            assert_eq!(page.zh_query, None);
            assert_eq!(slugs_and_names(&page.result.hits), expected);
        }
        assert_eq!(
            english.result.hits[0].zh_name,
            Some(ZhName {
                kind: ZhKind::Mod,
                mcmod_id: 2021,
                zh: "机械动力".to_owned(),
                en: Some("Create".to_owned()),
                mcmod_url: "https://www.mcmod.cn/class/2021.html".to_owned(),
            })
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn resource_packs_are_neither_rewritten_nor_named() {
        let server = MockServer::start().await;
        mount_modrinth_search(
            &server,
            0,
            modrinth_page(&[("r1", "create", "resourcepack")], 1),
        )
        .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = mock_petalfall(tmp.path(), &server);
        let query =
            SearchQuery::new("机械动力").with_resource_types(vec![ResourceType::ResourcePack]);

        let page = petalfall
            .search_page_with(
                zh_index(),
                &query,
                Some(Platform::Modrinth),
                None,
                ZhMode::Auto,
            )
            .await
            .unwrap();

        assert_eq!(
            sent_param(&server, "/search", "query").await,
            [some("机械动力")]
        );
        assert_eq!(page.zh_query, None);
        assert_eq!(page.result.hits.len(), 1);
        assert_eq!(
            page.result.hits[0].resource_type,
            ResourceType::ResourcePack
        );
        assert_eq!(page.result.hits[0].zh_name, None);
    }

    fn source(platform: Platform, project_id: &str, slug: &str) -> HitSource {
        HitSource {
            platform,
            project_id: project_id.to_owned(),
            slug: Some(slug.to_owned()),
            page_url: None,
            downloads: 0,
            follows: None,
        }
    }

    /// 一张结果卡，展示字段取第一个来源。
    fn card(resource_type: ResourceType, sources: Vec<HitSource>) -> SearchEntry {
        let primary = sources[0].clone();
        SearchEntry {
            platform: primary.platform,
            project_id: primary.project_id,
            slug: primary.slug,
            title: "t".to_owned(),
            description: String::new(),
            author: None,
            downloads: 0,
            follows: None,
            icon_url: None,
            gallery_url: None,
            hue: None,
            categories: Vec::new(),
            loaders: Vec::new(),
            resource_type,
            date_modified: None,
            page_url: None,
            sources,
            zh_name: None,
        }
    }

    /// 合并卡要两个平台同时参与，搜索用例里 CurseForge 是否参与取决于运行环境，这里直接造卡。
    #[test]
    fn merged_card_is_named_by_primary_source_then_the_other() {
        use Platform::{CurseForge, Modrinth};
        let index = zh_index();
        let named = |entry: &SearchEntry| zh_name_of(index, entry).map(|name| name.mcmod_id);

        // 两个来源各自对得上不同条目时取主来源的。
        let both = card(
            ResourceType::Mod,
            vec![
                source(Modrinth, "c1", "create"),
                source(CurseForge, "9", "create-steam-n-rails"),
            ],
        );
        assert_eq!(named(&both), Some(2021));
        // 主来源 slug 不在表里而项目 id 在：按 Modrinth 项目 id 挂，不轮到另一来源。
        let by_id = card(
            ResourceType::Mod,
            vec![
                source(Modrinth, "AANobbMI", "sodium"),
                source(CurseForge, "9", "create"),
            ],
        );
        assert_eq!(named(&by_id), Some(2785));
        // 主来源查不到，按另一来源的 CurseForge slug 挂。
        let fallback = card(
            ResourceType::Mod,
            vec![
                source(Modrinth, "u6dRKJwZ", "jei"),
                source(CurseForge, "238222", "jei"),
            ],
        );
        assert_eq!(
            zh_name_of(index, &fallback),
            Some(ZhName {
                kind: ZhKind::Mod,
                mcmod_id: 1,
                zh: "JEI物品管理器".to_owned(),
                en: Some("Just Enough Items".to_owned()),
                mcmod_url: "https://www.mcmod.cn/class/1.html".to_owned(),
            })
        );
        // CurseForge 一侧只认 slug：项目 id 恰好等于表里某个 Modrinth 值也不算。
        let curseforge_id = card(
            ResourceType::Mod,
            vec![source(CurseForge, "AANobbMI", "unknown")],
        );
        assert_eq!(named(&curseforge_id), None);
        // 整合包查整合包表；同一个 slug 当模组查不到，资源包不挂。
        let modpack = card(
            ResourceType::Modpack,
            vec![source(CurseForge, "5", "create-above-and-beyond")],
        );
        assert_eq!(
            zh_name_of(index, &modpack).map(|name| (name.kind, name.mcmod_id)),
            Some((ZhKind::Modpack, 2))
        );
        let as_mod = card(
            ResourceType::Mod,
            vec![source(CurseForge, "5", "create-above-and-beyond")],
        );
        assert_eq!(named(&as_mod), None);
        let resource_pack = card(
            ResourceType::ResourcePack,
            vec![source(Modrinth, "c1", "create")],
        );
        assert_eq!(named(&resource_pack), None);
    }

    async fn mount_modrinth_project(server: &MockServer, key: &str, project: serde_json::Value) {
        Mock::given(method("GET"))
            .and(path(format!("/project/{key}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(project))
            .mount(server)
            .await;
        for tail in ["members", "version"] {
            Mock::given(method("GET"))
                .and(path(format!("/project/{key}/{tail}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
                .mount(server)
                .await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn project_detail_is_named_by_slug_or_modrinth_id() {
        let server = MockServer::start().await;
        mount_modrinth_project(
            &server,
            "create",
            serde_json::json!({
                "id": "LNytGWDc", "slug": "create", "title": "Create", "description": "d",
                "project_type": "mod", "downloads": 1
            }),
        )
        .await;
        mount_modrinth_project(
            &server,
            "sodium",
            serde_json::json!({
                "id": "AANobbMI", "slug": "sodium", "title": "Sodium", "description": "d",
                "project_type": "mod", "downloads": 1
            }),
        )
        .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = mock_petalfall(tmp.path(), &server);

        let create = petalfall
            .project_detail_with(zh_index(), Platform::Modrinth, "create")
            .await
            .unwrap();
        let sodium = petalfall
            .project_detail_with(zh_index(), Platform::Modrinth, "sodium")
            .await
            .unwrap();

        assert_eq!(
            create.zh_name,
            Some(ZhName {
                kind: ZhKind::Mod,
                mcmod_id: 2021,
                zh: "机械动力".to_owned(),
                en: Some("Create".to_owned()),
                mcmod_url: "https://www.mcmod.cn/class/2021.html".to_owned(),
            })
        );
        // 表里 Sodium 的 mr 列是项目 id，slug 查不到，按项目 id 挂上。
        assert_eq!(
            sodium
                .zh_name
                .map(|name| (name.kind, name.mcmod_id, name.zh)),
            Some((ZhKind::Mod, 2785, "钠".to_owned()))
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn empty_table_skips_chinese_rewrite_and_naming() {
        let server = MockServer::start().await;
        mount_modrinth_search(&server, 0, modrinth_page(&[("c1", "create", "mod")], 1)).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = mock_petalfall(tmp.path(), &server);
        let empty: &'static ZhIndex = Box::leak(Box::new(ZhIndex::default()));

        let page = petalfall
            .search_page_with(
                empty,
                &SearchQuery::new("机械动力"),
                Some(Platform::Modrinth),
                None,
                ZhMode::Auto,
            )
            .await
            .unwrap();

        assert_eq!(
            sent_param(&server, "/search", "query").await,
            [some("机械动力")]
        );
        assert_eq!(page.zh_query, None);
        assert_eq!(page.result.hits.len(), 1);
        assert_eq!(page.result.hits[0].zh_name, None);
    }
}
