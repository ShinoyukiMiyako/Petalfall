//! 下架信号：当前版本不在平台列表里时，分清作者收起、版本没了还是整个工程没了，并记进 subscription.json。

use std::path::Path;

use petalfall_modplatform::{
    CurseForgeClient, CurseForgeFile, CurseForgeFileState, ModrinthClient,
};

use super::model::{Binding, CurrentVisibility};
use super::store::{
    DelistKind, DelistSignal, Lenient, Pause, PauseReason, Subscription, load_subscription,
    update_subscription,
};
use crate::error::Result;

/// CurseForge 整合包当前文件在平台上的可见性与状态分类。
#[derive(Debug, Clone)]
pub enum CurseForgeCurrent {
    /// 当前文件在版本列表里且平台状态可用。
    Listed(Box<CurseForgeFile>),
    /// 当前文件不在公开列表里或处于非公开可用状态，但未被撤下也未被标为恶意。
    HiddenByAuthor(Box<CurseForgeFile>),
    /// 当前文件已被删除、归档，或按文件 id 直查不存在 / 不属于绑定工程。
    VersionGone,
    /// 平台把当前文件标成检出恶意。
    Malware,
}

/// 判断 CurseForge 当前文件在平台上的可见性。
///
/// 列表里已有该文件时直接看 `state()`，不再发请求；列表里没有时按 `(project_id, current_file_id)`
/// 直查一次单文件接口：404、归属工程不符或 `Withdrawn` 判为版本已撤下，`Malware` 判为检出恶意，
/// 其余（含直查仍可用但不在列表中的文件）判为作者收起，不算下架。404 以外的平台错误原样返回。
pub async fn classify_curseforge_current(
    client: &CurseForgeClient,
    project_id: u32,
    current_file_id: u32,
    files: &[CurseForgeFile],
) -> Result<CurseForgeCurrent> {
    if let Some(file) = files.iter().find(|file| file.id == current_file_id) {
        return Ok(match file.state() {
            CurseForgeFileState::Usable => CurseForgeCurrent::Listed(Box::new(file.clone())),
            CurseForgeFileState::Malware => CurseForgeCurrent::Malware,
            CurseForgeFileState::Withdrawn => CurseForgeCurrent::VersionGone,
            CurseForgeFileState::Unusable => {
                CurseForgeCurrent::HiddenByAuthor(Box::new(file.clone()))
            }
        });
    }
    let Some(file) = client.mod_file(project_id, current_file_id).await? else {
        return Ok(CurseForgeCurrent::VersionGone);
    };
    if file.mod_id != project_id {
        return Ok(CurseForgeCurrent::VersionGone);
    }
    Ok(match file.state() {
        CurseForgeFileState::Malware => CurseForgeCurrent::Malware,
        CurseForgeFileState::Withdrawn => CurseForgeCurrent::VersionGone,
        CurseForgeFileState::Usable | CurseForgeFileState::Unusable => {
            CurseForgeCurrent::HiddenByAuthor(Box::new(file))
        }
    })
}

/// 把平台检出恶意的版本 id 记进 subscription.json；已经记着同一个版本时不重写文件。
pub async fn record_platform_malware(version_dir: &Path, version_id: &str) -> Result<()> {
    let already = load_subscription(version_dir)
        .await?
        .and_then(|subscription| subscription.platform_malware_version_id)
        .is_some_and(|recorded| recorded == version_id);
    if already {
        return Ok(());
    }
    update_subscription(version_dir, |subscription| {
        subscription.platform_malware_version_id = Some(version_id.to_owned());
    })
    .await
}

/// 当前版本不再被平台标成恶意时清掉指向它的记录；没有文件或指向别的版本时不碰文件。
pub async fn clear_platform_malware(version_dir: &Path, version_id: &str) -> Result<()> {
    let stale = load_subscription(version_dir)
        .await?
        .and_then(|subscription| subscription.platform_malware_version_id)
        .is_some_and(|recorded| recorded == version_id);
    if !stale {
        return Ok(());
    }
    update_subscription(version_dir, |subscription| {
        if subscription.platform_malware_version_id.as_deref() == Some(version_id) {
            subscription.platform_malware_version_id = None;
        }
    })
    .await
}

/// `listed` 是平台列表里状态为 listed 的版本 id。当前版本在其中不发请求；不在时按 id 直查一次，取得到且属于
/// 绑定的工程就是作者收起了；取不到（或属于别的工程）再查一次工程，工程也 404 才算整个工程没了。404 以外的
/// 失败照实报错，不当成查不到。
pub async fn classify_current(
    client: &ModrinthClient,
    binding: &Binding,
    current_version: &str,
    listed: &[String],
) -> Result<CurrentVisibility> {
    if listed.iter().any(|id| id == current_version) {
        return Ok(CurrentVisibility::Listed);
    }
    if let Some(version) = client.version(current_version).await?
        && version.project_id == binding.project_id
    {
        return Ok(CurrentVisibility::HiddenByAuthor);
    }
    match client.project(&binding.project_id).await {
        Ok(_) => Ok(CurrentVisibility::VersionGone),
        Err(petalfall_modplatform::Error::Status { status: 404, .. }) => {
            Ok(CurrentVisibility::ProjectGone)
        }
        Err(err) => Err(err.into()),
    }
}

/// 写进 subscription.json：VersionGone、ProjectGone 记下架信号并写暂停（reason delisted）；Listed 与 HiddenByAuthor
/// 清掉指向当前版本的信号（按 id 取得到就不是被撤下），暂停留着等玩家恢复。返回此刻的信号。
///
/// 已经暂停着（不论原因）不改暂停，同一个信号已记着不改它的时刻：检查每次打开实例页都会跑，信号与暂停记的是
/// 第一次看到的时刻。没有要改的就不写文件，没有 subscription.json 的实例在版本正常时也不会多出这个文件。
pub async fn record_visibility(
    version_dir: &Path,
    current_version: &str,
    visibility: CurrentVisibility,
    now: u64,
) -> Result<Option<DelistSignal>> {
    let mut seen = load_subscription(version_dir)
        .await?
        .unwrap_or_else(Subscription::platform_default);
    if !note_visibility(&mut seen, current_version, visibility, now) {
        return Ok(seen.delisted);
    }
    // 读与写之间可能有别处改过这份文件，在锁里对最新的内容重做一遍；同样的输入重做结果相同。
    update_subscription(version_dir, |subscription| {
        note_visibility(subscription, current_version, visibility, now);
        subscription.delisted.clone()
    })
    .await
}

/// 把这次看到的可见性记进订阅，返回改没改。
fn note_visibility(
    subscription: &mut Subscription,
    current_version: &str,
    visibility: CurrentVisibility,
    now: u64,
) -> bool {
    let kind = match visibility {
        CurrentVisibility::Listed | CurrentVisibility::HiddenByAuthor => {
            let points_here = subscription
                .delisted
                .as_ref()
                .is_some_and(|signal| signal.version_id == current_version);
            if points_here {
                subscription.delisted = None;
                subscription.clear_takedown_ack();
            }
            return points_here;
        }
        CurrentVisibility::VersionGone => DelistKind::Version,
        CurrentVisibility::ProjectGone => DelistKind::Project,
    };
    let mut changed = false;
    let version_changed = subscription
        .delisted
        .as_ref()
        .is_none_or(|signal| signal.version_id != current_version);
    let already = subscription.delisted.as_ref().is_some_and(|signal| {
        signal.version_id == current_version && signal.kind == Lenient::Known(kind)
    });
    if !already {
        subscription.delisted = Some(DelistSignal {
            kind: Lenient::Known(kind),
            version_id: current_version.to_owned(),
            seen_at: now,
            extra: Default::default(),
        });
        if version_changed {
            subscription.clear_takedown_ack();
        }
        changed = true;
    }
    if subscription.paused.is_none() {
        subscription.paused = Some(Pause {
            reason: Lenient::Known(PauseReason::Delisted),
            at: now,
            extra: Default::default(),
        });
        changed = true;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::CoreError;
    use crate::pack_sync::store::{SUBSCRIPTION_FILE, meta_dir};
    use petalfall_modplatform::Platform;
    use serde_json::{Value, json};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const PROJECT: &str = "1KVo5zza";
    const CURRENT: &str = "CurVer01";

    fn binding() -> Binding {
        Binding {
            platform: Platform::Modrinth,
            project_id: PROJECT.into(),
        }
    }

    /// 失败不退避重试，500 的用例不必等满默认退避。
    fn client(server: &MockServer) -> ModrinthClient {
        ModrinthClient::new(reqwest::Client::new())
            .with_base_url(server.uri())
            .with_retry(petalfall_base::retry::RetryPolicy {
                max_attempts: 1,
                initial_delay: std::time::Duration::from_millis(1),
                max_delay: std::time::Duration::from_millis(1),
                multiplier: 1.0,
                jitter: false,
            })
    }

    fn version_json(project_id: &str, status: &str) -> Value {
        json!({
            "id": CURRENT,
            "project_id": project_id,
            "name": "Petal Pack 1.0.0",
            "version_number": "1.0.0",
            "version_type": "release",
            "status": status,
            "date_published": "2025-01-01T00:00:00Z",
            "files": []
        })
    }

    fn project_json() -> Value {
        json!({
            "id": PROJECT,
            "title": "Petal Pack",
            "description": "",
            "project_type": "modpack",
            "downloads": 0
        })
    }

    async fn mount(server: &MockServer, route: &str, response: ResponseTemplate) {
        Mock::given(method("GET"))
            .and(path(route))
            .respond_with(response)
            .mount(server)
            .await;
    }

    async fn routes(server: &MockServer) -> Vec<String> {
        server
            .received_requests()
            .await
            .expect("mock 记录请求")
            .iter()
            .map(|request| request.url.path().to_owned())
            .collect()
    }

    const VERSION_ROUTE: &str = "/version/CurVer01";
    const PROJECT_ROUTE: &str = "/project/1KVo5zza";

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn listed_current_version_sends_no_request() {
        let server = MockServer::start().await;
        let listed = vec!["NewVer02".to_owned(), CURRENT.to_owned()];

        let visibility = classify_current(&client(&server), &binding(), CURRENT, &listed)
            .await
            .unwrap();

        assert_eq!(visibility, CurrentVisibility::Listed);
        assert!(routes(&server).await.is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn version_still_reachable_by_id_is_hidden_by_author() {
        let server = MockServer::start().await;
        mount(
            &server,
            VERSION_ROUTE,
            ResponseTemplate::new(200).set_body_json(version_json(PROJECT, "unlisted")),
        )
        .await;

        let visibility = classify_current(&client(&server), &binding(), CURRENT, &[])
            .await
            .unwrap();

        assert_eq!(visibility, CurrentVisibility::HiddenByAuthor);
        assert_eq!(routes(&server).await, vec![VERSION_ROUTE]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn version_gone_while_the_project_remains() {
        let server = MockServer::start().await;
        mount(&server, VERSION_ROUTE, ResponseTemplate::new(404)).await;
        mount(
            &server,
            PROJECT_ROUTE,
            ResponseTemplate::new(200).set_body_json(project_json()),
        )
        .await;

        let visibility = classify_current(&client(&server), &binding(), CURRENT, &[])
            .await
            .unwrap();

        assert_eq!(visibility, CurrentVisibility::VersionGone);
        assert_eq!(routes(&server).await, vec![VERSION_ROUTE, PROJECT_ROUTE]);
    }

    /// 按 id 取到的版本属于别的工程：对绑定的工程来说这个版本没了。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn version_of_another_project_counts_as_gone() {
        let server = MockServer::start().await;
        mount(
            &server,
            VERSION_ROUTE,
            ResponseTemplate::new(200).set_body_json(version_json("OtherPrj", "listed")),
        )
        .await;
        mount(
            &server,
            PROJECT_ROUTE,
            ResponseTemplate::new(200).set_body_json(project_json()),
        )
        .await;

        let visibility = classify_current(&client(&server), &binding(), CURRENT, &[])
            .await
            .unwrap();

        assert_eq!(visibility, CurrentVisibility::VersionGone);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn project_gone_when_both_lookups_are_404() {
        let server = MockServer::start().await;
        mount(&server, VERSION_ROUTE, ResponseTemplate::new(404)).await;
        mount(&server, PROJECT_ROUTE, ResponseTemplate::new(404)).await;

        let visibility = classify_current(&client(&server), &binding(), CURRENT, &[])
            .await
            .unwrap();

        assert_eq!(visibility, CurrentVisibility::ProjectGone);
    }

    /// 404 以外的失败不当成查不到：版本与工程任一请求出错都照实报。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn other_failures_are_reported() {
        let server = MockServer::start().await;
        mount(&server, VERSION_ROUTE, ResponseTemplate::new(500)).await;
        let err = classify_current(&client(&server), &binding(), CURRENT, &[])
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::ModPlatform(petalfall_modplatform::Error::Status { status: 500, .. })
        ));
        assert_eq!(routes(&server).await, vec![VERSION_ROUTE]);

        let server = MockServer::start().await;
        mount(&server, VERSION_ROUTE, ResponseTemplate::new(404)).await;
        mount(&server, PROJECT_ROUTE, ResponseTemplate::new(503)).await;
        let err = classify_current(&client(&server), &binding(), CURRENT, &[])
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::ModPlatform(petalfall_modplatform::Error::Status { status: 503, .. })
        ));
    }

    fn signal(kind: DelistKind, version_id: &str, seen_at: u64) -> DelistSignal {
        DelistSignal {
            kind: Lenient::Known(kind),
            version_id: version_id.into(),
            seen_at,
            extra: Default::default(),
        }
    }

    fn pause(reason: PauseReason, at: u64) -> Pause {
        Pause {
            reason: Lenient::Known(reason),
            at,
            extra: Default::default(),
        }
    }

    async fn stored(dir: &Path) -> Subscription {
        load_subscription(dir)
            .await
            .unwrap()
            .expect("应已写下 subscription.json")
    }

    /// 版本没了：记版本信号与暂停；再看到一次不改时刻；之后看到工程也没了，信号换成工程一类，暂停不动。
    #[tokio::test]
    async fn gone_records_a_signal_and_pauses_once() {
        let dir = tempfile::tempdir().unwrap();

        let recorded = record_visibility(dir.path(), CURRENT, CurrentVisibility::VersionGone, 100)
            .await
            .unwrap();

        assert_eq!(recorded, Some(signal(DelistKind::Version, CURRENT, 100)));
        let subscription = stored(dir.path()).await;
        assert_eq!(subscription.delisted, recorded);
        assert_eq!(subscription.paused, Some(pause(PauseReason::Delisted, 100)));

        let again = record_visibility(dir.path(), CURRENT, CurrentVisibility::VersionGone, 200)
            .await
            .unwrap();
        assert_eq!(again, Some(signal(DelistKind::Version, CURRENT, 100)));
        assert_eq!(stored(dir.path()).await, subscription);

        let project = record_visibility(dir.path(), CURRENT, CurrentVisibility::ProjectGone, 300)
            .await
            .unwrap();
        assert_eq!(project, Some(signal(DelistKind::Project, CURRENT, 300)));
        let subscription = stored(dir.path()).await;
        assert_eq!(subscription.delisted, project);
        assert_eq!(subscription.paused, Some(pause(PauseReason::Delisted, 100)));
    }

    /// 已因回到上一版暂停着：记信号，暂停的原因与时刻照旧；跟随级别等其余字段不动。
    #[tokio::test]
    async fn gone_keeps_an_existing_pause() {
        let dir = tempfile::tempdir().unwrap();
        update_subscription(dir.path(), |subscription| {
            subscription.level = Lenient::Known(crate::pack_sync::store::FollowLevel::None);
            subscription.paused = Some(pause(PauseReason::Rollback, 50));
        })
        .await
        .unwrap();

        record_visibility(dir.path(), CURRENT, CurrentVisibility::VersionGone, 100)
            .await
            .unwrap();

        let subscription = stored(dir.path()).await;
        assert_eq!(subscription.paused, Some(pause(PauseReason::Rollback, 50)));
        assert_eq!(
            subscription.level,
            Lenient::Known(crate::pack_sync::store::FollowLevel::None)
        );
        assert_eq!(
            subscription.delisted,
            Some(signal(DelistKind::Version, CURRENT, 100))
        );
    }

    /// 当前版本回到列表里：指向它的信号清掉，暂停留着等玩家恢复。
    #[tokio::test]
    async fn listed_clears_the_signal_but_keeps_the_pause() {
        let dir = tempfile::tempdir().unwrap();
        record_visibility(dir.path(), CURRENT, CurrentVisibility::VersionGone, 100)
            .await
            .unwrap();

        let recorded = record_visibility(dir.path(), CURRENT, CurrentVisibility::Listed, 200)
            .await
            .unwrap();

        assert_eq!(recorded, None);
        let subscription = stored(dir.path()).await;
        assert_eq!(subscription.delisted, None);
        assert_eq!(subscription.paused, Some(pause(PauseReason::Delisted, 100)));
    }

    /// 按 id 取得到（作者收起）同样说明没被撤下：清掉指向当前版本的信号。指向别的版本的信号不动。
    #[tokio::test]
    async fn hidden_clears_only_a_signal_for_the_current_version() {
        let dir = tempfile::tempdir().unwrap();
        record_visibility(dir.path(), "OldVer00", CurrentVisibility::VersionGone, 100)
            .await
            .unwrap();
        let before = std::fs::read(meta_dir(dir.path()).join(SUBSCRIPTION_FILE)).unwrap();

        let other = record_visibility(dir.path(), CURRENT, CurrentVisibility::HiddenByAuthor, 200)
            .await
            .unwrap();
        assert_eq!(other, Some(signal(DelistKind::Version, "OldVer00", 100)));
        assert_eq!(
            std::fs::read(meta_dir(dir.path()).join(SUBSCRIPTION_FILE)).unwrap(),
            before,
            "没有要改的不重写文件"
        );

        let cleared = record_visibility(
            dir.path(),
            "OldVer00",
            CurrentVisibility::HiddenByAuthor,
            300,
        )
        .await
        .unwrap();
        assert_eq!(cleared, None);
        assert_eq!(stored(dir.path()).await.delisted, None);
    }

    /// 没有 subscription.json 的实例在版本正常时不多出这个文件。
    #[tokio::test]
    async fn nothing_to_record_writes_no_file() {
        let dir = tempfile::tempdir().unwrap();
        for visibility in [CurrentVisibility::Listed, CurrentVisibility::HiddenByAuthor] {
            let recorded = record_visibility(dir.path(), CURRENT, visibility, 100)
                .await
                .unwrap();
            assert_eq!(recorded, None);
        }
        assert!(!meta_dir(dir.path()).join(SUBSCRIPTION_FILE).exists());
    }

    fn cf_client(server: &MockServer) -> CurseForgeClient {
        CurseForgeClient::new(reqwest::Client::new(), "test-cf-key")
            .with_base_url(server.uri())
            .with_retry(petalfall_base::retry::RetryPolicy {
                max_attempts: 1,
                initial_delay: std::time::Duration::from_millis(1),
                max_delay: std::time::Duration::from_millis(1),
                multiplier: 1.0,
                jitter: false,
            })
    }

    fn cf_file_value(mod_id: u32, id: u32, status: u8, available: bool) -> Value {
        json!({
            "id": id,
            "modId": mod_id,
            "displayName": format!("Pack {id}"),
            "fileName": format!("pack-{id}.zip"),
            "releaseType": 1,
            "fileDate": "2026-01-01T00:00:00Z",
            "fileStatus": status,
            "isAvailable": available
        })
    }

    fn cf_file_obj(mod_id: u32, id: u32, status: u8, available: bool) -> CurseForgeFile {
        serde_json::from_value(cf_file_value(mod_id, id, status, available)).unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn curseforge_classify_handles_list_and_direct_lookup() {
        use petalfall_modplatform::file_status;

        const MOD_ID: u32 = 925200;
        const FILE_ID: u32 = 6048413;

        // 1. 列表里已有：不发任何请求，按 state() 分类
        let server = MockServer::start().await;
        let usable = cf_file_obj(MOD_ID, FILE_ID, file_status::APPROVED, true);
        assert!(matches!(
            classify_curseforge_current(&cf_client(&server), MOD_ID, FILE_ID, &[usable])
                .await
                .unwrap(),
            CurseForgeCurrent::Listed(_)
        ));
        let malware = cf_file_obj(MOD_ID, FILE_ID, file_status::MALWARE_DETECTED, false);
        assert!(matches!(
            classify_curseforge_current(&cf_client(&server), MOD_ID, FILE_ID, &[malware])
                .await
                .unwrap(),
            CurseForgeCurrent::Malware
        ));
        let archived = cf_file_obj(MOD_ID, FILE_ID, file_status::ARCHIVED, true);
        assert!(matches!(
            classify_curseforge_current(&cf_client(&server), MOD_ID, FILE_ID, &[archived])
                .await
                .unwrap(),
            CurseForgeCurrent::VersionGone
        ));
        let review = cf_file_obj(MOD_ID, FILE_ID, 3, true);
        assert!(matches!(
            classify_curseforge_current(&cf_client(&server), MOD_ID, FILE_ID, &[review])
                .await
                .unwrap(),
            CurseForgeCurrent::HiddenByAuthor(_)
        ));
        assert!(routes(&server).await.is_empty());

        // 2. 不在列表：直查为 Usable -> HiddenByAuthor
        let server = MockServer::start().await;
        let route = format!("/v1/mods/{MOD_ID}/files/{FILE_ID}");
        mount(
            &server,
            &route,
            ResponseTemplate::new(200).set_body_json(json!({
                "data": cf_file_value(MOD_ID, FILE_ID, file_status::RELEASED, true)
            })),
        )
        .await;
        assert!(matches!(
            classify_curseforge_current(&cf_client(&server), MOD_ID, FILE_ID, &[])
                .await
                .unwrap(),
            CurseForgeCurrent::HiddenByAuthor(_)
        ));
        assert_eq!(routes(&server).await, vec![route.clone()]);

        // 3. 不在列表：直查 404 / 属于别的工程 / 归档 -> VersionGone
        let server = MockServer::start().await;
        mount(&server, &route, ResponseTemplate::new(404)).await;
        assert!(matches!(
            classify_curseforge_current(&cf_client(&server), MOD_ID, FILE_ID, &[])
                .await
                .unwrap(),
            CurseForgeCurrent::VersionGone
        ));

        let server = MockServer::start().await;
        mount(
            &server,
            &route,
            ResponseTemplate::new(200).set_body_json(json!({
                "data": cf_file_value(999_999, FILE_ID, file_status::APPROVED, true)
            })),
        )
        .await;
        assert!(matches!(
            classify_curseforge_current(&cf_client(&server), MOD_ID, FILE_ID, &[])
                .await
                .unwrap(),
            CurseForgeCurrent::VersionGone
        ));

        // 4. 不在列表：直查为恶意 -> Malware；500 照实报错
        let server = MockServer::start().await;
        mount(
            &server,
            &route,
            ResponseTemplate::new(200).set_body_json(json!({
                "data": cf_file_value(MOD_ID, FILE_ID, file_status::MALWARE_DETECTED, true)
            })),
        )
        .await;
        assert!(matches!(
            classify_curseforge_current(&cf_client(&server), MOD_ID, FILE_ID, &[])
                .await
                .unwrap(),
            CurseForgeCurrent::Malware
        ));

        let server = MockServer::start().await;
        mount(&server, &route, ResponseTemplate::new(500)).await;
        let err = classify_curseforge_current(&cf_client(&server), MOD_ID, FILE_ID, &[])
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::ModPlatform(petalfall_modplatform::Error::Status { status: 500, .. })
        ));
    }

    #[tokio::test]
    async fn platform_malware_records_and_clears_without_spurious_writes() {
        let dir = tempfile::tempdir().unwrap();
        clear_platform_malware(dir.path(), "6048413").await.unwrap();
        assert!(!meta_dir(dir.path()).join(SUBSCRIPTION_FILE).exists());

        record_platform_malware(dir.path(), "6048413")
            .await
            .unwrap();
        assert_eq!(
            stored(dir.path())
                .await
                .platform_malware_version_id
                .as_deref(),
            Some("6048413")
        );

        // 清别的版本 id 不动已有记录
        clear_platform_malware(dir.path(), "9999999").await.unwrap();
        assert_eq!(
            stored(dir.path())
                .await
                .platform_malware_version_id
                .as_deref(),
            Some("6048413")
        );

        clear_platform_malware(dir.path(), "6048413").await.unwrap();
        assert_eq!(stored(dir.path()).await.platform_malware_version_id, None);
    }

    #[test]
    fn note_visibility_clears_takedown_ack_on_clear_or_version_switch() {
        let mut sub = Subscription::platform_default();
        sub.delisted = Some(signal(DelistKind::Version, "v1", 100));
        sub.paused = Some(pause(PauseReason::Delisted, 100));
        sub.takedown_ack_until_ms = Some(999_999);
        sub.takedown_ack_version_id = Some("v1".into());

        // 同版本同类别重复记录：不改写也不清确认期。
        assert!(!note_visibility(
            &mut sub,
            "v1",
            CurrentVisibility::VersionGone,
            200
        ));
        assert_eq!(sub.takedown_ack_until_ms, Some(999_999));
        assert_eq!(sub.takedown_ack_version_id.as_deref(), Some("v1"));

        // 切换到另一个下架版本 v2：清空旧版本确认期。
        assert!(note_visibility(
            &mut sub,
            "v2",
            CurrentVisibility::VersionGone,
            300
        ));
        assert_eq!(sub.delisted.as_ref().unwrap().version_id, "v2");
        assert_eq!(sub.takedown_ack_until_ms, None);
        assert_eq!(sub.takedown_ack_version_id, None);

        // v2 重新确认后恢复上架（Listed）：清 delisted 的同时清空确认期。
        sub.takedown_ack_until_ms = Some(888_888);
        sub.takedown_ack_version_id = Some("v2".into());
        assert!(note_visibility(
            &mut sub,
            "v2",
            CurrentVisibility::Listed,
            400
        ));
        assert_eq!(sub.delisted, None);
        assert_eq!(sub.takedown_ack_until_ms, None);
        assert_eq!(sub.takedown_ack_version_id, None);
    }
}
