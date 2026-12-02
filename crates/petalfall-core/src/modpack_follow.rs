//! 整合包实例在平台上有没有新版本（「提示」级别的检查）。只读：不写实例里的任何文件，不占实例。
//!
//! 一次检查只问 Modrinth 一次工程的全量版本列表；当前版本不在列表里时再按 id 直查一次，才分得清
//! 「作者把它收起来了」与「平台上已经没有」。列表请求不带加载器与游戏版本：平台标签只拿来分版本线，
//! 作者没贴标签的版本不能在平台那一侧就被筛掉。
//!
//! 不走版本列表的 5 分钟进程内缓存：那份缓存存的是归一后的版本视图，没有平台状态，而这里要按状态只推
//! listed 的版本。重复打开实例页不重复请求，靠前端的资源缓存。
//!
//! 新旧的口径与 Mod 更新检查一致：按发布时刻的字符串比，只推当前发布类型放行的；当前发布类型认不出时
//! 按正式版，只会少报测试版。

use petalfall_modpack::PackLoaderKind;
use petalfall_modplatform::{ModLoader, ModVersionInfo, ModrinthVersion, Platform, ReleaseChannel};
use serde::Serialize;

use crate::error::Result;
use crate::facade::Petalfall;
use crate::instance_install::now_millis;
use crate::modpack::read_instance_modpack;

/// 平台上的一个整合包版本，整合包卡用到的几项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModpackVersionBrief {
    /// Modrinth 版本 id。
    pub version_id: String,
    /// 作者写的版本号。
    pub version_number: String,
    /// 作者写的版本名。
    pub name: String,
    pub release_channel: ReleaseChannel,
    /// 平台给的发布时刻，ISO 8601。
    pub date_published: String,
    /// 平台列表里贴的游戏版本标签。
    pub game_versions: Vec<String>,
    /// 平台列表里贴的加载器标签，认不出的已丢弃。
    pub loaders: Vec<ModLoader>,
}

/// 一次检查的结果。
// 每次检查只造一个、随即序列化给前端，不成批存放，变体大小不一不值得为它装箱。
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ModpackUpdateCheck {
    /// 不检查：不是整合包实例，从本地文件导入，整合包记录缺平台、工程或版本 id，或来源平台这一版不检查（CurseForge）。
    /// 这种结果不发任何请求。
    NotChecked,
    /// 当前版本在平台上查不到：版本列表里没有，按版本 id 直查也取不到。
    CurrentMissing { checked_at_ms: u64 },
    /// 查过了。`newer`：同一条版本线上、平台状态为 listed、发布类型被当前版本放行、发布时刻晚于当前版本的最新一个。
    /// `other_line`：别的版本线上同样条件的最新一个。
    Checked {
        checked_at_ms: u64,
        newer: Option<ModpackVersionBrief>,
        other_line: Option<ModpackVersionBrief>,
    },
}

impl Petalfall {
    /// 整合包实例 `version_id`（实例名）在平台上有没有新版本。
    ///
    /// 实例不存在报 [`VersionNotInstalled`](crate::error::CoreError::VersionNotInstalled)；平台请求失败原样报错。
    pub async fn check_modpack_update(&self, version_id: &str) -> Result<ModpackUpdateCheck> {
        let instance = self.resolve_instance(version_id).await?;
        let Some(modpack) = read_instance_modpack(&instance.dir).await? else {
            return Ok(ModpackUpdateCheck::NotChecked);
        };
        let (Some(Platform::Modrinth), Some(project_id), Some(current_id)) = (
            modpack.platform,
            modpack.project_id.as_deref(),
            modpack.version_id.as_deref(),
        ) else {
            return Ok(ModpackUpdateCheck::NotChecked);
        };
        let client = self.modrinth_client();
        let versions = client.versions(project_id, &[], &[]).await?;
        let fetched;
        let current = match versions.iter().find(|version| version.id == current_id) {
            Some(listed) => listed,
            None => match client.version(current_id).await? {
                Some(version) => {
                    fetched = version;
                    &fetched
                }
                None => {
                    return Ok(ModpackUpdateCheck::CurrentMissing {
                        checked_at_ms: now_millis(),
                    });
                }
            },
        };
        let line = VersionLine {
            minecraft: &modpack.minecraft,
            loader: modpack
                .loader
                .as_ref()
                .map(|loader| mod_loader(loader.kind)),
        };
        let (newer, other_line) = pick_newer(&versions, current, &line);
        Ok(ModpackUpdateCheck::Checked {
            checked_at_ms: now_millis(),
            newer,
            other_line,
        })
    }
}

/// 实例所在的版本线：整合包记录里的游戏版本与加载器。
struct VersionLine<'a> {
    minecraft: &'a str,
    loader: Option<ModLoader>,
}

impl VersionLine<'_> {
    /// 候选在不在这条线上。作者没贴的那一维不拿来排除；实例没有加载器时，贴了加载器的版本算别的线。
    fn holds(&self, candidate: &ModVersionInfo) -> bool {
        let game = candidate.game_versions.is_empty()
            || candidate
                .game_versions
                .iter()
                .any(|version| version == self.minecraft);
        let loader = match self.loader {
            Some(loader) => candidate.loaders.is_empty() || candidate.loaders.contains(&loader),
            None => candidate.loaders.is_empty(),
        };
        game && loader
    }
}

/// 整合包记录里的加载器在平台标签里对应哪一个。
fn mod_loader(kind: PackLoaderKind) -> ModLoader {
    match kind {
        PackLoaderKind::Fabric => ModLoader::Fabric,
        PackLoaderKind::Quilt => ModLoader::Quilt,
        PackLoaderKind::Forge => ModLoader::Forge,
        PackLoaderKind::NeoForge => ModLoader::NeoForge,
    }
}

/// 从全量版本列表里挑这条线上与别的线上各自最新的一个更新版本：`(newer, other_line)`。
///
/// 候选要平台状态为 listed、有可装的主文件、发布类型被当前版本放行、发布时刻严格晚于当前版本（当前版本的
/// 发布时刻非空，所以没有发布时刻的候选也过不了这一条）。平台不保证列表的顺序，所以按发布时刻挑，同一时刻
/// 留列表里靠前的。当前版本没有发布时刻时无从证明「更新」，两个都不报。
fn pick_newer(
    versions: &[ModrinthVersion],
    current: &ModrinthVersion,
    line: &VersionLine<'_>,
) -> (Option<ModpackVersionBrief>, Option<ModpackVersionBrief>) {
    if current.date_published.is_empty() {
        return (None, None);
    }
    let channel =
        ReleaseChannel::from_modrinth(&current.version_type).unwrap_or(ReleaseChannel::Release);
    let mut newer: Option<ModVersionInfo> = None;
    let mut other_line: Option<ModVersionInfo> = None;
    for candidate in versions {
        if candidate.status.as_deref() != Some("listed")
            || candidate.date_published <= current.date_published
        {
            continue;
        }
        let Some(info) = candidate.to_version_info() else {
            continue;
        };
        if !channel.admits(info.release_channel) {
            continue;
        }
        let slot = if line.holds(&info) {
            &mut newer
        } else {
            &mut other_line
        };
        if slot
            .as_ref()
            .is_none_or(|best| info.date_published > best.date_published)
        {
            *slot = Some(info);
        }
    }
    (newer.map(brief), other_line.map(brief))
}

fn brief(info: ModVersionInfo) -> ModpackVersionBrief {
    ModpackVersionBrief {
        version_id: info.version_id,
        version_number: info.version_number,
        name: info.name,
        release_channel: info.release_channel,
        date_published: info.date_published,
        game_versions: info.game_versions,
        loaders: info.loaders,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::PetalfallConfig;
    use crate::error::CoreError;
    use crate::modpack::{InstanceModpack, MODPACK_INFO_SCHEMA};
    use petalfall_instance::PETALFALL_META_DIR;
    use petalfall_modpack::{PackFormat, PackLoader};
    use serde_json::{Value, json};
    use std::path::Path;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const PROJECT: &str = "1KVo5zza";
    const LIST_ROUTE: &str = "/project/1KVo5zza/version";
    const INSTANCE: &str = "petal-pack";

    fn petalfall_at(mc: &Path, base: &str) -> Petalfall {
        // CurseForge 端点也指向 mock：不该发的请求无论打向哪个平台都会被记下。
        Petalfall::for_test(
            PetalfallConfig::default(),
            mc.to_path_buf(),
            mc.to_path_buf(),
        )
        .with_modrinth_base(base)
        .with_curseforge_base(base)
    }

    /// 在游戏目录里放一个实例；`modpack` 为 `None` 时是不从整合包来的普通实例。
    async fn put_instance(mc: &Path, id: &str, modpack: Option<&InstanceModpack>) {
        let dir = mc.join("versions").join(id);
        let meta = dir.join(PETALFALL_META_DIR);
        tokio::fs::create_dir_all(&meta).await.unwrap();
        let version_json = json!({
            "id": id, "inheritsFrom": "1.20.1", "type": "release",
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "libraries": [{"name": "net.fabricmc:fabric-loader:0.15.11"}]
        });
        tokio::fs::write(dir.join(format!("{id}.json")), version_json.to_string())
            .await
            .unwrap();
        if let Some(modpack) = modpack {
            tokio::fs::write(
                meta.join("modpack.json"),
                serde_json::to_vec(modpack).unwrap(),
            )
            .await
            .unwrap();
        }
    }

    /// 从 Modrinth 装来的 1.20.1 Fabric 整合包，当前版本 `current`。
    fn modrinth_pack(current: &str) -> InstanceModpack {
        InstanceModpack {
            schema: MODPACK_INFO_SCHEMA,
            format: PackFormat::Modrinth,
            platform: Some(Platform::Modrinth),
            project_id: Some(PROJECT.to_owned()),
            version_id: Some(current.to_owned()),
            name: "Petal Pack".to_owned(),
            version: Some("1.0.0".to_owned()),
            minecraft: "1.20.1".to_owned(),
            loader: Some(PackLoader {
                kind: PackLoaderKind::Fabric,
                version: "0.15.11".to_owned(),
            }),
            remote_files: 2,
            override_files: 1,
            installed_at: 1_700_000_000,
            recommended_ram_mb: None,
        }
    }

    /// 平台上的一个整合包版本：正式版、listed、1.20.1 Fabric、一个主文件。
    fn pack_version(id: &str, date: &str) -> Value {
        json!({
            "id": id,
            "project_id": PROJECT,
            "name": format!("Petal Pack {id}"),
            "version_number": format!("{id}+1.20.1"),
            "version_type": "release",
            "status": "listed",
            "date_published": date,
            "game_versions": ["1.20.1"],
            "loaders": ["fabric"],
            "files": [{
                "hashes": {"sha1": "0123456789abcdef0123456789abcdef01234567"},
                "url": format!("https://cdn.modrinth.com/data/{PROJECT}/versions/{id}/pack.mrpack"),
                "filename": format!("{id}.mrpack"),
                "primary": true,
                "size": 1024
            }]
        })
    }

    /// 在 [`pack_version`] 上改几个字段。
    fn with(mut version: Value, fields: Value) -> Value {
        for (key, value) in fields.as_object().unwrap() {
            version[key.as_str()] = value.clone();
        }
        version
    }

    async fn mount_list(server: &MockServer, versions: Vec<Value>) {
        Mock::given(method("GET"))
            .and(path(LIST_ROUTE))
            .respond_with(ResponseTemplate::new(200).set_body_json(Value::Array(versions)))
            .mount(server)
            .await;
    }

    async fn requests(server: &MockServer) -> Vec<wiremock::Request> {
        server.received_requests().await.expect("mock 记录请求")
    }

    fn checked(
        result: ModpackUpdateCheck,
    ) -> (Option<ModpackVersionBrief>, Option<ModpackVersionBrief>) {
        match result {
            ModpackUpdateCheck::Checked {
                checked_at_ms,
                newer,
                other_line,
            } => {
                assert!(checked_at_ms > 0);
                (newer, other_line)
            }
            other => panic!("应为 Checked，实际为 {other:?}"),
        }
    }

    fn id_of(brief: &Option<ModpackVersionBrief>) -> Option<&str> {
        brief.as_ref().map(|brief| brief.version_id.as_str())
    }

    /// 同线上更新的正式版报为 newer，挑的是发布时刻最晚的而不是列表里排在前面的；整个检查只发一次列表请求，
    /// 不带加载器与游戏版本过滤。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn newer_release_on_the_same_line_is_reported_with_one_unfiltered_request() {
        let server = MockServer::start().await;
        mount_list(
            &server,
            vec![
                pack_version("v2", "2026-02-01T00:00:00Z"),
                pack_version("v3", "2026-03-01T00:00:00Z"),
                pack_version("v1", "2026-01-01T00:00:00Z"),
                pack_version("v0", "2025-12-01T00:00:00Z"),
            ],
        )
        .await;
        let tmp = tempfile::tempdir().unwrap();
        put_instance(tmp.path(), INSTANCE, Some(&modrinth_pack("v1"))).await;
        let petalfall = petalfall_at(tmp.path(), &server.uri());

        let (newer, other_line) = checked(petalfall.check_modpack_update(INSTANCE).await.unwrap());

        assert_eq!(
            newer,
            Some(ModpackVersionBrief {
                version_id: "v3".to_owned(),
                version_number: "v3+1.20.1".to_owned(),
                name: "Petal Pack v3".to_owned(),
                release_channel: ReleaseChannel::Release,
                date_published: "2026-03-01T00:00:00Z".to_owned(),
                game_versions: vec!["1.20.1".to_owned()],
                loaders: vec![ModLoader::Fabric],
            })
        );
        assert_eq!(other_line, None);
        let sent = requests(&server).await;
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].url.path(), LIST_ROUTE);
        let keys: Vec<String> = sent[0]
            .url
            .query_pairs()
            .map(|(key, _)| key.into_owned())
            .collect();
        assert!(!keys.iter().any(|key| key == "loaders"), "{keys:?}");
        assert!(!keys.iter().any(|key| key == "game_versions"), "{keys:?}");
    }

    /// 当前是正式版时更新的测试版不报，报的是更新的正式版；当前是测试版时更新的测试版照报。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn newer_beta_is_offered_only_to_a_beta() {
        let server = MockServer::start().await;
        mount_list(
            &server,
            vec![
                pack_version("v1", "2026-01-01T00:00:00Z"),
                with(
                    pack_version("b1", "2026-01-15T00:00:00Z"),
                    json!({"version_type": "beta"}),
                ),
                pack_version("v2", "2026-02-01T00:00:00Z"),
                with(
                    pack_version("b3", "2026-03-01T00:00:00Z"),
                    json!({"version_type": "beta"}),
                ),
            ],
        )
        .await;
        let tmp = tempfile::tempdir().unwrap();
        put_instance(tmp.path(), "on-release", Some(&modrinth_pack("v1"))).await;
        put_instance(tmp.path(), "on-beta", Some(&modrinth_pack("b1"))).await;
        let petalfall = petalfall_at(tmp.path(), &server.uri());

        let (newer, _) = checked(petalfall.check_modpack_update("on-release").await.unwrap());
        assert_eq!(id_of(&newer), Some("v2"));
        let (newer, _) = checked(petalfall.check_modpack_update("on-beta").await.unwrap());
        assert_eq!(id_of(&newer), Some("b3"));
        assert_eq!(newer.unwrap().release_channel, ReleaseChannel::Beta);
    }

    /// 更新但平台状态为 archived 或响应里没有状态的版本不报，报的是更早一些但 listed 的那个。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn archived_or_statusless_versions_are_not_offered() {
        let server = MockServer::start().await;
        let mut statusless = pack_version("v4", "2026-04-01T00:00:00Z");
        statusless.as_object_mut().unwrap().remove("status");
        mount_list(
            &server,
            vec![
                pack_version("v1", "2026-01-01T00:00:00Z"),
                pack_version("v2", "2026-02-01T00:00:00Z"),
                with(
                    pack_version("v3", "2026-03-01T00:00:00Z"),
                    json!({"status": "archived"}),
                ),
                statusless,
            ],
        )
        .await;
        let tmp = tempfile::tempdir().unwrap();
        put_instance(tmp.path(), INSTANCE, Some(&modrinth_pack("v1"))).await;
        let petalfall = petalfall_at(tmp.path(), &server.uri());

        let (newer, other_line) = checked(petalfall.check_modpack_update(INSTANCE).await.unwrap());

        assert_eq!(id_of(&newer), Some("v2"));
        assert_eq!(other_line, None);
    }

    /// 换了游戏版本或加载器的更新版本只出现在 other_line；两样都没贴标签的版本算在同一条线上。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn versions_for_another_game_version_or_loader_are_other_line() {
        let server = MockServer::start().await;
        mount_list(
            &server,
            vec![
                pack_version("v1", "2026-01-01T00:00:00Z"),
                with(
                    pack_version("v2", "2026-02-01T00:00:00Z"),
                    json!({"game_versions": [], "loaders": []}),
                ),
                with(
                    pack_version("v3", "2026-03-01T00:00:00Z"),
                    json!({"game_versions": ["1.21.1"]}),
                ),
                with(
                    pack_version("v4", "2026-04-01T00:00:00Z"),
                    json!({"loaders": ["quilt"]}),
                ),
            ],
        )
        .await;
        let tmp = tempfile::tempdir().unwrap();
        put_instance(tmp.path(), INSTANCE, Some(&modrinth_pack("v1"))).await;
        let petalfall = petalfall_at(tmp.path(), &server.uri());

        let (newer, other_line) = checked(petalfall.check_modpack_update(INSTANCE).await.unwrap());

        assert_eq!(id_of(&newer), Some("v2"));
        assert_eq!(id_of(&other_line), Some("v4"));
        assert_eq!(other_line.unwrap().loaders, vec![ModLoader::Quilt]);
    }

    /// 当前版本不在列表里（作者收起了）而按 id 直查取得到时照常比较，前后共两次请求。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn current_version_outside_the_list_is_fetched_by_id() {
        let server = MockServer::start().await;
        mount_list(
            &server,
            vec![
                pack_version("v2", "2026-02-01T00:00:00Z"),
                pack_version("v3", "2026-03-01T00:00:00Z"),
            ],
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/version/v1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(with(
                pack_version("v1", "2026-01-01T00:00:00Z"),
                json!({"status": "unlisted"}),
            )))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        put_instance(tmp.path(), INSTANCE, Some(&modrinth_pack("v1"))).await;
        let petalfall = petalfall_at(tmp.path(), &server.uri());

        let (newer, other_line) = checked(petalfall.check_modpack_update(INSTANCE).await.unwrap());

        assert_eq!(id_of(&newer), Some("v3"));
        assert_eq!(other_line, None);
        let paths: Vec<String> = requests(&server)
            .await
            .iter()
            .map(|request| request.url.path().to_owned())
            .collect();
        assert_eq!(paths, vec![LIST_ROUTE.to_owned(), "/version/v1".to_owned()]);
    }

    /// 列表里没有、直查 404：当前版本在平台上查不到。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn current_version_missing_everywhere_is_reported() {
        let server = MockServer::start().await;
        mount_list(&server, vec![pack_version("v2", "2026-02-01T00:00:00Z")]).await;
        Mock::given(method("GET"))
            .and(path("/version/v1"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        put_instance(tmp.path(), INSTANCE, Some(&modrinth_pack("v1"))).await;
        let petalfall = petalfall_at(tmp.path(), &server.uri());

        let result = petalfall.check_modpack_update(INSTANCE).await.unwrap();

        match result {
            ModpackUpdateCheck::CurrentMissing { checked_at_ms } => assert!(checked_at_ms > 0),
            other => panic!("应为 CurrentMissing，实际为 {other:?}"),
        }
    }

    /// 本地文件导入、CurseForge 来源、记录缺版本 id 与不是整合包的实例都不检查，平台一个请求都收不到；
    /// 实例不存在报未安装。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn instances_that_are_not_checked_send_no_request() {
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let local = InstanceModpack {
            platform: None,
            project_id: None,
            version_id: None,
            ..modrinth_pack("v1")
        };
        let curseforge = InstanceModpack {
            format: PackFormat::CurseForge,
            platform: Some(Platform::CurseForge),
            project_id: Some("925200".to_owned()),
            version_id: Some("6048413".to_owned()),
            ..modrinth_pack("v1")
        };
        let without_version = InstanceModpack {
            version_id: None,
            ..modrinth_pack("v1")
        };
        put_instance(tmp.path(), "local", Some(&local)).await;
        put_instance(tmp.path(), "curseforge", Some(&curseforge)).await;
        put_instance(tmp.path(), "without-version", Some(&without_version)).await;
        put_instance(tmp.path(), "plain", None).await;
        let petalfall = petalfall_at(tmp.path(), &server.uri());

        for id in ["local", "curseforge", "without-version", "plain"] {
            assert_eq!(
                petalfall.check_modpack_update(id).await.unwrap(),
                ModpackUpdateCheck::NotChecked,
                "{id}"
            );
        }
        let missing = petalfall.check_modpack_update("missing").await;
        assert!(
            matches!(missing, Err(CoreError::VersionNotInstalled { ref id }) if id == "missing"),
            "{missing:?}"
        );
        assert!(requests(&server).await.is_empty());
    }

    /// 平台回 500 时把错误交回调用方，不当成「已是最新」。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn platform_failure_is_an_error() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(LIST_ROUTE))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        put_instance(tmp.path(), INSTANCE, Some(&modrinth_pack("v1"))).await;
        let petalfall = petalfall_at(tmp.path(), &server.uri());

        let result = petalfall.check_modpack_update(INSTANCE).await;

        assert!(
            matches!(
                result,
                Err(CoreError::ModPlatform(
                    petalfall_modplatform::Error::Status { status: 500, .. }
                ))
            ),
            "{result:?}"
        );
    }
}
