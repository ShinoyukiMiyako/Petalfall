use super::*;
use crate::config::PetalfallConfig;
use petalfall_download::CancellationToken;
use petalfall_instance::Resolution;
use petalfall_launch::logfile::SessionOutcome;
use std::sync::Arc;

use crate::data_format::testing::with_fixture;
use crate::instances::tests::{
    Captured, NEWER_STAMP, NEWER_WRITER, disk_state, own_format, write_stamp,
};
use crate::mods::InstanceDirs;

const VERSION: &str = "1.20.1";

/// 冒充 java 的批处理：`-version` 时按真 JDK 的格式报版本，其余时候当作游戏，打一行日志后以给定码退出。
fn fake_java(dir: &Path, major: u32, exit_code: i32) -> PathBuf {
    let path = dir.join(format!("fake-java-{major}-{exit_code}.cmd"));
    let script = format!(
        "@echo off\r\n\
         if \"%~1\"==\"-version\" goto version\r\n\
         echo [12:00:00] [main/INFO]: fake game up\r\n\
         exit /b {exit_code}\r\n\
         :version\r\n\
         >&2 echo openjdk version \"{major}.0.8\" 2023-07-18\r\n\
         >&2 echo OpenJDK 64-Bit Server VM (build {major}.0.8+7, mixed mode)\r\n\
         exit /b 0\r\n"
    );
    std::fs::write(&path, script).unwrap();
    path
}

/// 放在完整运行时目录里的 [`fake_java`]：带 `release` 与 `lib/modules`，启动日志里不会多出
/// 「指定的 Java 缺少文件」的提醒，断言整串提醒的用例用它。
fn complete_fake_java(dir: &Path, major: u32, exit_code: i32) -> PathBuf {
    let home = dir.join(format!("jdk-{major}"));
    std::fs::create_dir_all(home.join("bin")).unwrap();
    std::fs::create_dir_all(home.join("lib")).unwrap();
    std::fs::write(
        home.join("release"),
        format!("JAVA_VERSION=\"{major}.0.8\""),
    )
    .unwrap();
    std::fs::write(home.join("lib").join("modules"), b"image").unwrap();
    fake_java(&home.join("bin"), major, exit_code)
}

/// 一个最小的可启动原版：版本 JSON 不带下载地址，客户端 jar 已在本地。
fn install_version(mc: &Path, java_major: u32, with_jar: bool) {
    let dir = mc.join("versions").join(VERSION);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(format!("{VERSION}.json")),
        format!(
            r#"{{"id":"{VERSION}","type":"release","mainClass":"net.minecraft.client.main.Main","javaVersion":{{"component":"java-runtime-gamma","majorVersion":{java_major}}}}}"#
        ),
    )
    .unwrap();
    if with_jar {
        std::fs::write(dir.join(format!("{VERSION}.jar")), b"jar").unwrap();
    }
}

struct Fixture {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    petalfall: Petalfall,
}

fn fixture() -> Fixture {
    fixture_in(".minecraft")
}

/// 游戏目录叫 `game_dir` 的 [`fixture`]。
fn fixture_in(game_dir: &str) -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    // 关掉自动分配：最大堆取全局的固定值，断言才不随本机此刻的空闲内存漂移。
    // 续期要有 client_id 才装得出微软客户端；请求都打到 mock 端点，值随便填，不靠构建时有没有内嵌。
    let config = PetalfallConfig {
        memory: MemorySettings {
            auto: false,
            ..MemorySettings::default()
        },
        msa_client_id: Some("test-client-id".into()),
        ..PetalfallConfig::default()
    };
    let petalfall = Petalfall::for_test(config, root.clone(), root.join(game_dir));
    Fixture {
        _tmp: tmp,
        root,
        petalfall,
    }
}

fn request() -> LaunchRequest {
    LaunchRequest {
        version_id: VERSION.to_owned(),
        account: LaunchAccount::Offline {
            name: "Steve".to_owned(),
        },
        launcher_version: "9.9.9".to_owned(),
        game_log: None,
        quick_play: None,
        resolved_isolation: None,
        others: OtherSessions::default(),
        skip_pre_launch: false,
    }
}

/// 发起一次启动并收齐它推出的全部事件。
async fn launch(
    petalfall: &Petalfall,
    java: PathBuf,
) -> (Result<GameRun, LaunchFailed>, Vec<LaunchEvent>) {
    launch_request(petalfall, request(), java).await
}

async fn launch_request(
    petalfall: &Petalfall,
    request: LaunchRequest,
    java: PathBuf,
) -> (Result<GameRun, LaunchFailed>, Vec<LaunchEvent>) {
    launch_mode(petalfall, request, false, java).await
}

/// 以离线方式进单人发起一次启动。
async fn launch_fallback(
    petalfall: &Petalfall,
    request: LaunchRequest,
    java: PathBuf,
) -> (Result<GameRun, LaunchFailed>, Vec<LaunchEvent>) {
    launch_mode(petalfall, request, true, java).await
}

async fn launch_mode(
    petalfall: &Petalfall,
    request: LaunchRequest,
    offline_fallback: bool,
    java: PathBuf,
) -> (Result<GameRun, LaunchFailed>, Vec<LaunchEvent>) {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let result = petalfall
        .launch_with_java(request, offline_fallback, &tx, java)
        .await;
    drop(tx);
    let mut events = Vec::new();
    while let Some(event) = rx.recv().await {
        events.push(event);
    }
    (result, events)
}

fn stage_indices(events: &[LaunchEvent]) -> Vec<u8> {
    events
        .iter()
        .filter_map(|event| match event {
            LaunchEvent::Stage(stage) => Some(stage.index()),
            _ => None,
        })
        .collect()
}

fn expect_failure(result: Result<GameRun, LaunchFailed>) -> LaunchFailure {
    match result {
        Err(LaunchFailed::Failure(failure)) => *failure,
        Err(LaunchFailed::Core(err)) => panic!("应是可处理的启动失败，实际：{err:?}"),
        Ok(_) => panic!("应启动失败"),
    }
}

const MS_UUID: &str = "0123456789abcdef0123456789abcdef";
const MS_NAME: &str = "PetalPlayer";

/// Minecraft 令牌早已过期的微软账户：启动必须先续期。
fn stale_microsoft() -> Account {
    let mut account = Account::new(
        MS_UUID,
        MS_NAME,
        AccountCredentials::Microsoft(petalfall_auth::MicrosoftCredentials {
            refresh_token: "CACHED-REFRESH".into(),
            minecraft_token: Some("CACHED-MC".into()),
            minecraft_expires_at: Some(1),
        }),
    );
    account.last_verified_at = Some(7);
    account.xuid = Some("2535400000000001".into());
    account
}

fn stored_request(account: Account) -> LaunchRequest {
    LaunchRequest {
        account: LaunchAccount::Stored(Box::new(account)),
        ..request()
    }
}

/// 游戏参数里与直达有关的四个块，摘自官方 1.20.1 版本 JSON。
const QUICK_PLAY_GAME_ARGS: &str = r#"["--username","${auth_player_name}","--version","${version_name}",
        {"rules":[{"action":"allow","features":{"has_quick_plays_support":true}}],"value":["--quickPlayPath","${quickPlayPath}"]},
        {"rules":[{"action":"allow","features":{"is_quick_play_singleplayer":true}}],"value":["--quickPlaySingleplayer","${quickPlaySingleplayer}"]},
        {"rules":[{"action":"allow","features":{"is_quick_play_multiplayer":true}}],"value":["--quickPlayMultiplayer","${quickPlayMultiplayer}"]},
        {"rules":[{"action":"allow","features":{"is_quick_play_realms":true}}],"value":["--quickPlayRealms","${quickPlayRealms}"]}]"#;

/// 旧式启动参数：有 `--username`，没有 Quick Play 块。
const LEGACY_ARGS: &str =
    r#""minecraftArguments":"--username ${auth_player_name} --version ${version_name}""#;

fn quick_play_json(id: &str) -> String {
    format!(
        r#"{{"id":"{id}","type":"release","mainClass":"net.minecraft.client.main.Main","javaVersion":{{"component":"java-runtime-gamma","majorVersion":17}},"arguments":{{"game":{QUICK_PLAY_GAME_ARGS}}}}}"#
    )
}

fn legacy_json(id: &str) -> String {
    format!(
        r#"{{"id":"{id}","type":"release","mainClass":"net.minecraft.client.main.Main","javaVersion":{{"component":"java-runtime-gamma","majorVersion":17}},{LEGACY_ARGS}}}"#
    )
}

/// 装一个客户端 jar 已在本地、版本 JSON 由调用方给出的实例。
fn install_json(mc: &Path, id: &str, json: &str) {
    let dir = mc.join("versions").join(id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{id}.json")), json).unwrap();
    std::fs::write(dir.join(format!("{id}.jar")), b"jar").unwrap();
}

fn quick_request(version_id: &str, quick_play: QuickPlay) -> LaunchRequest {
    LaunchRequest {
        version_id: version_id.to_owned(),
        quick_play: Some(quick_play),
        ..request()
    }
}

fn msa_endpoints(server: &wiremock::MockServer) -> petalfall_auth::MsaEndpoints {
    petalfall_auth::MsaEndpoints {
        oauth_base: server.uri(),
        xbl_authenticate: format!("{}/xbl", server.uri()),
        xsts_authorize: format!("{}/xsts", server.uri()),
        minecraft_base: server.uri(),
    }
}

/// 刷新令牌端点按给定状态与响应体回应；其后的 XBL 等步骤都没挂，走不到。
async fn mount_token(server: &wiremock::MockServer, response: wiremock::ResponseTemplate) {
    use wiremock::matchers::{method, path};
    wiremock::Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(response)
        .mount(server)
        .await;
}

fn outage_page() -> wiremock::ResponseTemplate {
    wiremock::ResponseTemplate::new(503)
        .insert_header("content-type", "text/html")
        .set_body_string("<html><body>Service Unavailable</body></html>")
}

fn invalid_grant() -> wiremock::ResponseTemplate {
    wiremock::ResponseTemplate::new(400).set_body_json(serde_json::json!({
        "error": "invalid_grant",
        "error_description": "AADSTS70000: refresh token revoked"
    }))
}

/// 门面上布置一个过期的微软账户、指向 mock 的登录端点，返回落库后的账户。
fn with_stale_account(fx: &Fixture, server: &wiremock::MockServer) -> (Petalfall, Account) {
    with_stale_account_as(fx, server, MS_UUID)
}

/// 同 [`with_stale_account`]，账户用指定的 uuid。续期闸按 uuid 在进程内共享：要卡准续期时机的用例单用
/// 一个 uuid，否则满载时会排在别的用例的续期后面，请求迟迟发不出去。
fn with_stale_account_as(
    fx: &Fixture,
    server: &wiremock::MockServer,
    uuid: &str,
) -> (Petalfall, Account) {
    let petalfall = fx
        .petalfall
        .clone()
        .with_msa_endpoints(msa_endpoints(server));
    let mut account = stale_microsoft();
    account.uuid = uuid.to_owned();
    let stored = petalfall.store_account_for_test(account).unwrap();
    (petalfall, stored)
}

/// [`echo_java`] 另存收到的参数的文件，与脚本同目录。
const ECHO_JAVA_ARGS: &str = "echo-java-args.txt";

/// 冒充 java 的批处理：报 Java 17；当作游戏时把收到的全部参数回显成一行游戏输出，并原样另存到
/// [`ECHO_JAVA_ARGS`]：游戏输出里的令牌会被遮掉，要核对真正交给 java 的令牌只能看这份。
fn echo_java(dir: &Path) -> PathBuf {
    let path = dir.join("echo-java.cmd");
    let script = format!(
        "@echo off\r\n\
         if \"%~1\"==\"-version\" goto version\r\n\
         >\"%~dp0{ECHO_JAVA_ARGS}\" echo %*\r\n\
         echo ARGS %*\r\n\
         exit /b 0\r\n\
         :version\r\n\
         >&2 echo openjdk version \"17.0.8\" 2023-07-18\r\n\
         >&2 echo OpenJDK 64-Bit Server VM (build 17.0.8+7, mixed mode)\r\n\
         exit /b 0\r\n"
    );
    std::fs::write(&path, script).unwrap();
    path
}

/// 带旧式 minecraftArguments 的最小原版：鉴权值经占位符原样落进游戏参数，回显出来即可断言。
fn install_legacy_args_version(mc: &Path) {
    let dir = mc.join("versions").join(VERSION);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(format!("{VERSION}.json")),
        format!(
            r#"{{"id":"{VERSION}","type":"release","mainClass":"net.minecraft.client.main.Main","minecraftArguments":"--username ${{auth_player_name}} --uuid ${{auth_uuid}} --accessToken ${{auth_access_token}} --userType ${{user_type}}","javaVersion":{{"component":"java-runtime-gamma","majorVersion":17}}}}"#
        ),
    )
    .unwrap();
    std::fs::write(dir.join(format!("{VERSION}.jar")), b"jar").unwrap();
}

/// 带 pre-1.6 资源索引的远古版本：索引与对象已在本地，走不到下载。
fn install_pre_1_6_version(mc: &Path, id: &str, object: &[u8]) -> String {
    let hash = "ab".repeat(20);
    let index = format!(
        r#"{{"map_to_resources":true,"objects":{{"sound/step/grass1.ogg":{{"hash":"{hash}","size":{}}}}}}}"#,
        object.len()
    );
    let indexes = mc.join("assets").join("indexes");
    std::fs::create_dir_all(&indexes).unwrap();
    std::fs::write(indexes.join("pre-1.6.json"), &index).unwrap();
    let bucket = mc.join("assets").join("objects").join(&hash[..2]);
    std::fs::create_dir_all(&bucket).unwrap();
    std::fs::write(bucket.join(&hash), object).unwrap();
    install_json(
        mc,
        id,
        &format!(
            r#"{{"id":"{id}","type":"old_beta","mainClass":"net.minecraft.launchwrapper.Launch",
                    "javaVersion":{{"component":"java-runtime-gamma","majorVersion":17}},
                    "assets":"pre-1.6",
                    "assetIndex":{{"id":"pre-1.6","sha1":"{hash}","size":{},"url":"http://invalid.test/pre-1.6.json"}},
                    "minecraftArguments":"${{auth_player_name}} --gameDir ${{game_directory}} --assetsDir ${{game_assets}}"}}"#,
            index.len()
        ),
    );
    hash
}

/// 远古版本默认隔离，游戏只读工作目录下的 resources：铺到共享根目录等于没铺，这些版本一个音效都没有。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn isolated_pre_1_6_version_gets_resources_in_its_own_working_dir() {
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_pre_1_6_version(&mc, "b1.7.3", b"ogg!");
    let java = echo_java(&fx.root);
    let request = LaunchRequest {
        version_id: "b1.7.3".to_owned(),
        ..request()
    };

    let (result, _) = launch_request(&fx.petalfall, request, java).await;
    let Ok(run) = result else {
        panic!("应启动成功");
    };
    let finished = run.finish().await;
    assert_eq!(finished.exit.exit_code, Some(0));

    let working_dir = mc.join("versions").join("b1.7.3");
    let resources = working_dir.join("resources");
    assert_eq!(
        std::fs::read(resources.join("sound").join("step").join("grass1.ogg")).unwrap(),
        b"ogg!"
    );
    let log = fx
        .petalfall
        .last_launch_log("b1.7.3")
        .await
        .unwrap()
        .unwrap();
    let args = log
        .lines
        .iter()
        .find(|l| l.source == LogSource::Game && l.text.starts_with("ARGS "))
        .map(|l| l.text.clone())
        .expect("假 java 应回显启动参数");
    // 批处理回显时参数带不带引号由转义规则定，比的是内容。
    assert!(
        args.replace('"', "")
            .contains(&format!("--assetsDir {}", resources.display())),
        "{args}"
    );
}

/// 展开目录里缺的文件在启动时补回来；对象本身就在本地，不下载也不重新校验别的文件。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_pre_1_6_resources_are_restored_on_the_next_launch() {
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_pre_1_6_version(&mc, "b1.7.3", b"ogg!");
    let java = echo_java(&fx.root);
    let request = || LaunchRequest {
        version_id: "b1.7.3".to_owned(),
        ..super::tests::request()
    };

    let (first, _) = launch_request(&fx.petalfall, request(), java.clone()).await;
    let Ok(run) = first else {
        panic!("第一次应启动成功");
    };
    run.finish().await;
    let copied = mc
        .join("versions")
        .join("b1.7.3")
        .join("resources")
        .join("sound")
        .join("step")
        .join("grass1.ogg");
    std::fs::remove_file(&copied).unwrap();

    let (second, _) = launch_request(&fx.petalfall, request(), java).await;
    let Ok(run) = second else {
        panic!("第二次应启动成功");
    };
    run.finish().await;
    assert_eq!(std::fs::read(&copied).unwrap(), b"ogg!");
}

/// [`install_with_ten_sounds`] 的第 `n` 个资源文件：下载路由与内容。
fn sound(n: usize) -> (String, Vec<u8>) {
    let body = format!("sound-{n}").into_bytes();
    let hash = sha1_hex(&body);
    (format!("/{}/{hash}", &hash[..2]), body)
}

/// 带十个资源文件的远古版本，`absent` 里的几个不在本地。
fn install_with_ten_sounds(mc: &Path, id: &str, absent: &[usize]) {
    let mut objects = serde_json::Map::new();
    for n in 0..10 {
        let (route, body) = sound(n);
        let object = mc
            .join("assets")
            .join("objects")
            .join(route.trim_start_matches('/'));
        objects.insert(
            format!("sound/{n}.ogg"),
            serde_json::json!({"hash": sha1_hex(&body), "size": body.len()}),
        );
        std::fs::create_dir_all(object.parent().unwrap()).unwrap();
        if !absent.contains(&n) {
            std::fs::write(object, body).unwrap();
        }
    }
    let index = serde_json::json!({"map_to_resources": true, "objects": objects}).to_string();
    let indexes = mc.join("assets").join("indexes");
    std::fs::create_dir_all(&indexes).unwrap();
    std::fs::write(indexes.join("pre-1.6.json"), &index).unwrap();
    let version = serde_json::json!({
        "id": id,
        "type": "old_beta",
        "mainClass": "net.minecraft.launchwrapper.Launch",
        "javaVersion": {"component": "java-runtime-gamma", "majorVersion": 17},
        "assets": "pre-1.6",
        "assetIndex": {"id": "pre-1.6", "sha1": sha1_hex(index.as_bytes()), "size": index.len(),
            "url": "http://invalid.test/pre-1.6.json"},
        "minecraftArguments": "${auth_player_name} --assetsDir ${game_assets}",
    });
    install_json(mc, id, &version.to_string());
}

/// 安装时放过的资源文件在启动前重新下载；十个里仍有一个下不动时带一条提醒照常启动，下一次启动还会再补。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_few_missing_assets_warn_and_are_fetched_again_on_the_next_launch() {
    let server = wiremock::MockServer::start().await;
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_with_ten_sounds(&mc, "b1.7.3", &[3]);
    let petalfall = fx
        .petalfall
        .clone()
        .with_download_resolver(Arc::new(crate::facade::AssetsToMock(server.uri())));
    let java = complete_fake_java(&fx.root, 17, 0);
    let request = || LaunchRequest {
        version_id: "b1.7.3".to_owned(),
        ..super::tests::request()
    };
    let expanded = mc
        .join("versions")
        .join("b1.7.3")
        .join("resources")
        .join("sound");

    let (first, events) = launch_request(&petalfall, request(), java.clone()).await;
    let run = first.expect("缺一成以内的资源文件不拦启动");

    assert_eq!(run.info().warnings, vec![LaunchWarning::AssetsIncomplete]);
    assert_eq!(
        warn_lines(&events),
        vec![(
            Some(LaunchStage::DownloadMissing.index()),
            "有 1 个资源文件未下载完，游戏中可能缺少部分声音或语言。下次启动前会再次补全"
                .to_owned()
        )]
    );
    assert_eq!(std::fs::read(expanded.join("2.ogg")).unwrap(), b"sound-2");
    assert!(!expanded.join("3.ogg").exists());
    run.finish().await;

    let (route, body) = sound(3);
    wiremock::Mock::given(wiremock::matchers::path(route))
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_bytes(body.clone()))
        .mount(&server)
        .await;
    let (second, events) = launch_request(&petalfall, request(), java).await;
    let run = second.expect("第二次应启动成功");

    assert_eq!(run.info().warnings, Vec::<LaunchWarning>::new());
    assert_eq!(warn_lines(&events), Vec::new());
    assert_eq!(std::fs::read(expanded.join("3.ogg")).unwrap(), body);
    run.finish().await;
}

/// 下载源挂着不回应：缺的只剩放得过的资源文件时，等满耐心上限就带着提醒启动，不等它把重试与超时耗完。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hanging_source_does_not_hold_the_launch_for_a_few_assets() {
    assert_eq!(ASSET_PATIENCE, Duration::from_secs(20));
    let server = wiremock::MockServer::start().await;
    let fx = fixture();
    install_with_ten_sounds(&fx.root.join(".minecraft"), "b1.7.3", &[3]);
    let (route, body) = sound(3);
    wiremock::Mock::given(wiremock::matchers::path(route))
        .respond_with(
            wiremock::ResponseTemplate::new(200)
                .set_body_bytes(body)
                .set_delay(Duration::from_secs(60)),
        )
        .mount(&server)
        .await;
    let mut petalfall = fx
        .petalfall
        .clone()
        .with_download_resolver(Arc::new(crate::facade::AssetsToMock(server.uri())));
    petalfall.asset_patience = Duration::from_millis(400);
    let request = LaunchRequest {
        version_id: "b1.7.3".to_owned(),
        ..request()
    };

    let started = std::time::Instant::now();
    let (result, _) =
        launch_request(&petalfall, request, complete_fake_java(&fx.root, 17, 0)).await;
    let run = result.expect("只缺一个资源文件不拦启动");

    assert!(
        started.elapsed() < Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(run.info().warnings, vec![LaunchWarning::AssetsIncomplete]);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    run.finish().await;
}

/// 缺的资源文件少到放得过时每个源只试一次；超过一成、或不是资源文件的照常重试。
#[test]
fn only_assets_that_may_be_left_get_one_try_per_source() {
    let layout = GameLayout::new("mc");
    let asset = |n: usize| {
        DownloadTask::new(
            "https://example.invalid/a",
            layout.asset_objects_dir().join(n.to_string()),
        )
    };
    let jar = DownloadTask::new("https://example.invalid/jar", "mc/versions/a/a.jar");
    let once = |files: Vec<DownloadTask>| -> Vec<bool> {
        one_try_per_source_for_leftovers(files, &layout, 10)
            .iter()
            .map(|task| task.one_try_per_source)
            .collect()
    };

    assert_eq!(once(vec![jar.clone(), asset(1)]), vec![false, true]);
    assert_eq!(once(vec![jar, asset(1), asset(2)]), vec![false; 3]);
}

/// 补过之后仍缺的超过一成：照旧拦住启动。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn too_many_missing_assets_still_stop_the_launch() {
    let server = wiremock::MockServer::start().await;
    let fx = fixture();
    install_with_ten_sounds(&fx.root.join(".minecraft"), "b1.7.3", &[3, 7]);
    let petalfall = fx
        .petalfall
        .clone()
        .with_download_resolver(Arc::new(crate::facade::AssetsToMock(server.uri())));
    let request = LaunchRequest {
        version_id: "b1.7.3".to_owned(),
        ..request()
    };

    let (result, _) = launch_request(&petalfall, request, fake_java(&fx.root, 17, 0)).await;

    let failure = expect_failure(result);
    assert_eq!(failure.code, FailureCode::FilesFailed);
    assert_eq!(failure.params.get("count"), Some(&Value::from(2)));
}

/// 靠 FMLTweaker 认出来的 Forge 实例：不带库文件，启动时没有东西要下载。
fn forge_json(id: &str, game_version: &str) -> String {
    format!(
        r#"{{"id":"{id}","type":"release","clientVersion":"{game_version}","mainClass":"net.minecraft.launchwrapper.Launch","javaVersion":{{"component":"java-runtime-gamma","majorVersion":17}},"minecraftArguments":"--username ${{auth_player_name}} --tweakClass net.minecraftforge.fml.common.launcher.FMLTweaker"}}"#
    )
}

fn fabric_json(id: &str) -> String {
    format!(
        r#"{{"id":"{id}","type":"release","clientVersion":"1.21","mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient","javaVersion":{{"component":"java-runtime-gamma","majorVersion":17}},{LEGACY_ARGS}}}"#
    )
}

/// 让 `id` 跑一局并崩掉，返回启动日志里的路径提醒原文，和崩溃报告记下的提醒码（前端读到的就是这些字符串）。
async fn path_warnings_of(fx: &Fixture, id: &str) -> (Vec<String>, Value) {
    let java = fake_java(&fx.root, 17, 3);
    let request = LaunchRequest {
        version_id: id.to_owned(),
        ..request()
    };
    let (result, events) = launch_request(&fx.petalfall, request, java).await;
    let Ok(run) = result else {
        panic!("{id} 应启动成功");
    };
    let finished = run.finish().await;
    assert!(finished.problems.is_empty(), "{:?}", finished.problems);
    let crash = fx
        .petalfall
        .last_crash(id)
        .await
        .unwrap()
        .expect("崩溃应落盘");
    let texts = events
        .iter()
        .filter_map(|event| match event {
            LaunchEvent::Log {
                level: LauncherLevel::Warn,
                text,
                ..
            } if text.contains("含字符") => Some(text.clone()),
            _ => None,
        })
        .collect();
    (texts, serde_json::to_value(&crash.warnings).unwrap())
}

/// 代码页表示得了的非 ASCII 字符，提醒只留给 1.17 之前的 Forge：原版、Fabric、新版 Forge 上不吓人，
/// 不管它落在实例名还是游戏目录里。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_ascii_paths_are_not_flagged_where_they_work() {
    let id = "caf\u{e9}";
    for json in [
        quick_play_json(id),
        fabric_json(id),
        forge_json(id, "1.20.1"),
    ] {
        let fx = fixture();
        install_json(&fx.root.join(".minecraft"), id, &json);
        let (texts, codes) = path_warnings_of(&fx, id).await;
        assert_eq!(texts, Vec::<String>::new(), "{json}");
        assert_eq!(codes, serde_json::json!([]), "{json}");
    }
    for json in [
        legacy_json("plain"),
        fabric_json("plain"),
        forge_json("plain", "1.17.1"),
    ] {
        let fx = fixture_in("caf\u{e9}-mc");
        install_json(&fx.root.join("caf\u{e9}-mc"), "plain", &json);
        let (texts, codes) = path_warnings_of(&fx, "plain").await;
        assert_eq!(texts, Vec::<String>::new(), "{json}");
        assert_eq!(codes, serde_json::json!([]), "{json}");
    }
}

/// 只有实例名含中文时换游戏目录没用，提醒要指向改名。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn old_forge_under_a_non_ascii_instance_name_points_at_the_name() {
    let id = "caf\u{e9}";
    let fx = fixture();
    install_json(&fx.root.join(".minecraft"), id, &forge_json(id, "1.12.2"));

    let (texts, codes) = path_warnings_of(&fx, id).await;

    assert_eq!(
        texts,
        vec![
            "实例名含字符「\u{e9}」，此版本的 Forge 可能无法读取这样的路径。建议将实例名称更改为纯英文"
                .to_owned()
        ]
    );
    assert_eq!(codes, serde_json::json!(["instance_name"]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn old_forge_under_a_non_ascii_game_dir_points_at_the_game_dir() {
    let fx = fixture_in("caf\u{e9}-mc");
    install_json(
        &fx.root.join("caf\u{e9}-mc"),
        "plain",
        &forge_json("plain", "1.16.5"),
    );

    let (texts, codes) = path_warnings_of(&fx, "plain").await;

    assert_eq!(
        texts,
        vec![
            "游戏目录含字符「\u{e9}」，此版本的 Forge 可能无法读取这样的路径。建议使用纯英文路径"
                .to_owned()
        ]
    );
    assert_eq!(codes, serde_json::json!(["game_path"]));
}

/// 两处都有就各提一条：只改一处，另一处下一局还会冒出来。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_ascii_in_both_places_warns_about_both() {
    let id = "\u{e9}t\u{e9}";
    let fx = fixture_in("caf\u{e9}-mc");
    install_json(&fx.root.join("caf\u{e9}-mc"), id, &forge_json(id, "1.7.10"));

    let (_, codes) = path_warnings_of(&fx, id).await;

    assert_eq!(codes, serde_json::json!(["game_path", "instance_name"]));
}

/// 不隔离时工作目录是游戏目录本身，client jar 与 natives 又在原版目录下：路径里根本没有这个名字，改名什么也不会变。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_instance_name_that_is_on_no_path_is_not_flagged() {
    let id = "caf\u{e9}";
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_json(&mc, "1.12.2", &legacy_json("1.12.2"));
    let child = format!(
        r#"{{"id":"{id}","inheritsFrom":"1.12.2","type":"release","mainClass":"net.minecraft.launchwrapper.Launch","minecraftArguments":"--username ${{auth_player_name}} --tweakClass net.minecraftforge.fml.common.launcher.FMLTweaker"}}"#
    );
    install_json(&mc, id, &child);
    let meta = mc
        .join("versions")
        .join(id)
        .join(petalfall_instance::PETALFALL_META_DIR);
    std::fs::create_dir_all(&meta).unwrap();
    std::fs::write(meta.join("settings.json"), r#"{"isolation":"disabled"}"#).unwrap();

    let (texts, codes) = path_warnings_of(&fx, id).await;

    assert_eq!(texts, Vec::<String>::new());
    assert_eq!(codes, serde_json::json!([]));
}

/// 不隔离的原版实例工作目录里没有实例名，client jar 与 natives 却在实例名底下，名字照样落在路径上。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_vanilla_instance_name_is_on_the_path_through_its_client_jar() {
    let fx = fixture();
    install_json(&fx.root.join(".minecraft"), "a!", &legacy_json("a!"));

    let (_, codes) = path_warnings_of(&fx, "a!").await;

    assert_eq!(codes, serde_json::json!(["instance_name"]));
}

/// 实例 JSON 只是继承了别的版本时，加载器要从合并后的版本上认。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn old_forge_inherited_from_a_parent_version_still_counts() {
    let fx = fixture_in("caf\u{e9}-mc");
    let mc = fx.root.join("caf\u{e9}-mc");
    install_json(&mc, "1.12.2", &legacy_json("1.12.2"));
    install_json(
        &mc,
        "1.12.2-forge",
        r#"{"id":"1.12.2-forge","inheritsFrom":"1.12.2","type":"release","mainClass":"net.minecraft.launchwrapper.Launch","minecraftArguments":"--username ${auth_player_name} --tweakClass net.minecraftforge.fml.common.launcher.FMLTweaker"}"#,
    );
    install_json(
        &mc,
        "plain",
        r#"{"id":"plain","inheritsFrom":"1.12.2-forge","type":"release"}"#,
    );

    let (_, codes) = path_warnings_of(&fx, "plain").await;

    assert_eq!(codes, serde_json::json!(["game_path"]));
}

/// `!` 由 Java 自己的 jar URL 解析绊住，与加载器无关：Fabric 与原版上照样提醒，话里不提 Forge。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bang_is_flagged_on_every_loader_without_blaming_forge() {
    let fx = fixture();
    install_json(&fx.root.join(".minecraft"), "a!", &fabric_json("a!"));
    let (texts, codes) = path_warnings_of(&fx, "a!").await;
    assert_eq!(
        texts,
        vec![
            "实例名含字符「!」，Java 可能将该字符视为 jar 路径的分隔符。建议将实例名称更改为纯英文"
                .to_owned()
        ]
    );
    assert_eq!(codes, serde_json::json!(["instance_name"]));

    let fx = fixture_in("game!");
    install_json(&fx.root.join("game!"), "plain", &legacy_json("plain"));
    let (texts, codes) = path_warnings_of(&fx, "plain").await;
    assert_eq!(
        texts,
        vec![
            "游戏目录含字符「!」，Java 可能将该字符视为 jar 路径的分隔符。建议使用纯英文路径"
                .to_owned()
        ]
    );
    assert_eq!(codes, serde_json::json!(["game_path"]));
}

/// java.exe 按系统代码页读命令行，表示不了的字符变成问号，游戏只会报找不到主类。不起进程，
/// 说清楚是哪个字符。
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn path_outside_the_system_code_page_stops_the_launch() {
    // 扩展 B 区的汉字，不在任何 ANSI 代码页里。
    let id = "\u{20BB7}";
    // 系统代码页切成 UTF-8 的机器上这条路径是合法的。
    if petalfall_launch::path_char_outside_code_page(Path::new(id)).is_none() {
        return;
    }
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_pre_1_6_version(&mc, id, b"ogg!");
    let java = echo_java(&fx.root);
    let request = LaunchRequest {
        version_id: id.to_owned(),
        ..super::tests::request()
    };

    let (result, _) = launch_request(&fx.petalfall, request, java).await;

    let failure = expect_failure(result);
    assert_eq!(failure.code, FailureCode::PathUnsupported);
    assert_eq!(failure.params["char"], Value::from(id));
    let path = failure.params["path"].as_str().unwrap();
    assert!(path.ends_with(&format!("{id}.jar")), "{path}");
}

/// 刷新成功的整条令牌链；`login` 决定 Minecraft 登录那一步怎么回应。
async fn mount_chain(server: &wiremock::MockServer, login: wiremock::ResponseTemplate) {
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, ResponseTemplate};
    mount_token(
        server,
        ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "msa-access",
            "refresh_token": "ROTATED-REFRESH",
            "expires_in": 3600
        })),
    )
    .await;
    for route in ["/xbl", "/xsts"] {
        Mock::given(method("POST"))
            .and(path(route))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "Token": "xbox-token",
                "DisplayClaims": { "xui": [ { "uhs": "uhs" } ] }
            })))
            .mount(server)
            .await;
    }
    Mock::given(method("POST"))
        .and(path("/authentication/login_with_xbox"))
        .respond_with(login)
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/minecraft/profile"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": MS_UUID,
            "name": MS_NAME
        })))
        .mount(server)
        .await;
}

fn refusal(result: Result<GameRun, LaunchFailed>) -> (String, OfflineFallbackRefusal) {
    match result {
        Err(LaunchFailed::Core(CoreError::OfflineFallbackRefused { account, reason })) => {
            (account, reason)
        }
        Err(other) => panic!("应拒绝以离线方式进单人，实际：{other:?}"),
        Ok(_) => panic!("应拒绝以离线方式进单人，实际启动成功"),
    }
}

fn expect_run(result: Result<GameRun, LaunchFailed>) -> GameRun {
    match result {
        Ok(run) => run,
        Err(err) => panic!("启动应成功：{err:?}"),
    }
}

fn failures_of(petalfall: &Petalfall) -> HashMap<String, FailureCode> {
    petalfall.account_failures.lock().unwrap().clone()
}

#[test]
fn offline_fallback_verdict_allows_only_unverifiable_outcomes() {
    assert_eq!(
        offline_fallback_verdict(Some(FailureCode::AccountServiceDown)),
        Ok(FailureCode::AccountServiceDown)
    );
    assert_eq!(
        offline_fallback_verdict(Some(FailureCode::AccountRefreshNetwork)),
        Ok(FailureCode::AccountRefreshNetwork)
    );
    assert_eq!(
        offline_fallback_verdict(Some(FailureCode::AccountRelogin)),
        Err(OfflineFallbackRefusal::ReloginRequired)
    );
    assert_eq!(
        offline_fallback_verdict(None),
        Err(OfflineFallbackRefusal::NoRecentFailure)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offline_fallback_after_service_down_plays_with_cached_identity_and_no_network() {
    let server = wiremock::MockServer::start().await;
    mount_token(&server, outage_page()).await;
    let fx = fixture();
    install_legacy_args_version(&fx.root.join(".minecraft"));
    let (petalfall, stored) = with_stale_account(&fx, &server);
    let java = echo_java(&fx.root);

    let (result, _) =
        launch_request(&petalfall, stored_request(stored.clone()), java.clone()).await;
    assert_eq!(expect_failure(result).code, FailureCode::AccountServiceDown);
    assert_eq!(
        failures_of(&petalfall).get(MS_UUID),
        Some(&FailureCode::AccountServiceDown)
    );
    let before = server.received_requests().await.unwrap().len();

    let (result, events) = launch_fallback(&petalfall, stored_request(stored.clone()), java).await;
    let run = expect_run(result);
    assert!(run.offline());
    // 不续期、不校验：这一局没有打到任何登录端点。
    assert_eq!(server.received_requests().await.unwrap().len(), before);
    // 阶段推进与普通启动相同。
    assert_eq!(stage_indices(&events), vec![0, 1, 2, 3, 4, 5, 6, 7, 8]);
    let warning = format!("以离线方式进单人：{MS_NAME} 本次游戏未验证账户，只能游玩单人游戏");
    assert!(
        events.iter().any(|e| matches!(
            e,
            LaunchEvent::Log { level: LauncherLevel::Warn, text, .. } if *text == warning
        )),
        "{events:?}"
    );
    // 记录取出即消耗，降级成功也不会再写回。
    assert!(failures_of(&petalfall).is_empty());

    let finished = run.finish().await;
    assert_eq!(finished.exit.exit_code, Some(0));
    let log = fx
        .petalfall
        .last_launch_log(VERSION)
        .await
        .unwrap()
        .unwrap();
    assert!(
        log.lines.iter().any(|l| l.source == LogSource::Launcher
            && l.level == Some(LauncherLevel::Warn)
            && l.text == warning),
        "{:?}",
        log.lines
    );
    let echoed = log
        .lines
        .iter()
        .find(|l| l.source == LogSource::Game && l.text.starts_with("ARGS "))
        .map(|l| l.text.clone())
        .expect("假 java 应回显启动参数");
    assert!(
        echoed.contains(&format!(
            "--username {MS_NAME} --uuid {MS_UUID} --accessToken <已隐藏> --userType legacy"
        )),
        "{echoed}"
    );
    let args = std::fs::read_to_string(fx.root.join(ECHO_JAVA_ARGS)).unwrap();
    assert!(args.contains(&format!("--username {MS_NAME} ")), "{args}");
    assert!(args.contains(&format!("--uuid {MS_UUID} ")), "{args}");
    assert!(args.contains("--accessToken 0 "), "{args}");
    assert!(args.contains("--userType legacy"), "{args}");
    for secret in ["CACHED-MC", "CACHED-REFRESH", "MC-TOKEN", "--userType msa"] {
        assert!(!args.contains(secret), "参数里不该出现 {secret}：{args}");
    }

    // 账户状态与凭据不变：降级不写账户库。
    let after = petalfall
        .find_account(MS_UUID)
        .unwrap()
        .expect("账户应仍在库中");
    assert_eq!(after, stored);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offline_fallback_is_refused_for_offline_accounts() {
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 17, true);
    let java = fake_java(&fx.root, 17, 0);

    let (result, events) = launch_fallback(&fx.petalfall, request(), java.clone()).await;
    assert_eq!(
        refusal(result),
        ("Steve".to_owned(), OfflineFallbackRefusal::OfflineAccount)
    );
    assert_eq!(stage_indices(&events), vec![0]);

    let library = fx.petalfall.add_offline_account("Alex", None).unwrap();
    // 即便门面记着它的一次失败，离线账户也没有验证可降级。
    fx.petalfall
        .account_failures
        .lock()
        .unwrap()
        .insert(library.uuid.clone(), FailureCode::AccountServiceDown);
    let (result, _) = launch_fallback(&fx.petalfall, stored_request(library.clone()), java).await;
    assert_eq!(
        refusal(result),
        ("Alex".to_owned(), OfflineFallbackRefusal::OfflineAccount)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_login_without_client_id_points_to_settings_and_sends_nothing() {
    // 这个版本没有 client_id：续期在发请求之前就失败，给失败码指向 client_id 设置；不记账户失败、
    // 不把账户标成失效，降级按「没有最近的失败」拒绝。
    let server = wiremock::MockServer::start().await;
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 17, true);
    let java = fake_java(&fx.root, 17, 0);
    let (mut petalfall, stored) = with_stale_account(&fx, &server);
    petalfall.clear_client_id();

    let (result, events) =
        launch_request(&petalfall, stored_request(stored.clone()), java.clone()).await;
    let failure = expect_failure(result);
    assert_eq!(failure.code, FailureCode::AccountClientIdMissing);
    assert_eq!(failure.params.get("account"), Some(&Value::from(MS_NAME)));
    assert_eq!(stage_indices(&events), vec![0]);
    assert!(server.received_requests().await.unwrap().is_empty());
    assert!(failures_of(&petalfall).is_empty());
    let current = petalfall.find_account(MS_UUID).unwrap().unwrap();
    assert_eq!(current.status, AccountStatus::Ok);
    let (result, _) = launch_fallback(&petalfall, stored_request(current), java).await;
    assert_eq!(
        refusal(result),
        (MS_NAME.to_owned(), OfflineFallbackRefusal::NoRecentFailure)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offline_fallback_is_refused_once_the_login_is_invalid() {
    // 续期被判定失效：账户落为 expired，降级按「需要重新登录」拒绝。
    let server = wiremock::MockServer::start().await;
    mount_token(&server, invalid_grant()).await;
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 17, true);
    let java = fake_java(&fx.root, 17, 0);
    let (petalfall, stored) = with_stale_account(&fx, &server);
    let (result, _) = launch_request(&petalfall, stored_request(stored), java.clone()).await;
    assert_eq!(expect_failure(result).code, FailureCode::AccountRelogin);
    let expired = petalfall.find_account(MS_UUID).unwrap().unwrap();
    assert_eq!(expired.status, AccountStatus::Expired);
    let before = server.received_requests().await.unwrap().len();
    let (result, _) =
        launch_fallback(&petalfall, stored_request(expired.clone()), java.clone()).await;
    assert_eq!(
        refusal(result),
        (MS_NAME.to_owned(), OfflineFallbackRefusal::ReloginRequired)
    );
    assert_eq!(server.received_requests().await.unwrap().len(), before);
    assert_eq!(petalfall.find_account(MS_UUID).unwrap().unwrap(), expired);

    // 应用未获批准：重新登录也解决不了，单独给失败码指向 client_id 设置，不记账户失败，账户也没被
    // 标成失效；没有服务或网络故障的记录，降级按「没有最近的失败」拒绝。
    let server = wiremock::MockServer::start().await;
    mount_chain(
        &server,
        wiremock::ResponseTemplate::new(403).set_body_string(
            r#"{"path":"/authentication/login_with_xbox","errorMessage":"Invalid app registration, see https://aka.ms/AppRegInfo for more information"}"#,
        ),
    )
    .await;
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 17, true);
    let (petalfall, stored) = with_stale_account(&fx, &server);
    let (result, events) = launch_request(&petalfall, stored_request(stored), java.clone()).await;
    let failure = expect_failure(result);
    assert_eq!(failure.code, FailureCode::AccountAppNotApproved);
    assert_eq!(failure.params.get("account"), Some(&Value::from(MS_NAME)));
    assert!(failure.message.contains(MS_NAME), "{}", failure.message);
    assert!(
        failure.message.contains("Invalid app registration"),
        "{}",
        failure.message
    );
    assert_eq!(stage_indices(&events), vec![0]);
    assert!(failures_of(&petalfall).is_empty());
    let current = petalfall.find_account(MS_UUID).unwrap().unwrap();
    assert_eq!(current.status, AccountStatus::Ok);
    let (result, _) = launch_fallback(&petalfall, stored_request(current), java).await;
    assert_eq!(
        refusal(result),
        (MS_NAME.to_owned(), OfflineFallbackRefusal::NoRecentFailure)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offline_fallback_needs_a_recent_failure_and_consumes_it_once() {
    let server = wiremock::MockServer::start().await;
    mount_token(&server, outage_page()).await;
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 17, true);
    let java = fake_java(&fx.root, 17, 0);
    let (petalfall, stored) = with_stale_account(&fx, &server);

    // 没有先前失败：不放行，也不联网。
    let (result, events) =
        launch_fallback(&petalfall, stored_request(stored.clone()), java.clone()).await;
    assert_eq!(
        refusal(result),
        (MS_NAME.to_owned(), OfflineFallbackRefusal::NoRecentFailure)
    );
    assert_eq!(stage_indices(&events), vec![0]);
    assert!(server.received_requests().await.unwrap().is_empty());

    let (result, _) =
        launch_request(&petalfall, stored_request(stored.clone()), java.clone()).await;
    assert_eq!(expect_failure(result).code, FailureCode::AccountServiceDown);

    // 重开门面（同一数据目录）：记录只在内存里，不作数。
    let reopened = Petalfall::for_test(
        fx.petalfall.config().clone(),
        fx.root.clone(),
        fx.root.join(".minecraft"),
    )
    .with_msa_endpoints(msa_endpoints(&server));
    let (result, _) =
        launch_fallback(&reopened, stored_request(stored.clone()), java.clone()).await;
    assert_eq!(
        refusal(result),
        (MS_NAME.to_owned(), OfflineFallbackRefusal::NoRecentFailure)
    );

    // 快照克隆共享同一份记录：在克隆上降级成功，原门面上的记录随之消耗。
    let snapshot = petalfall.clone();
    let (result, _) =
        launch_fallback(&snapshot, stored_request(stored.clone()), java.clone()).await;
    let run = expect_run(result);
    assert!(run.offline());
    run.finish().await;

    // 一次性：紧接着再降级一次就没有可用的失败记录了。
    let (result, _) = launch_fallback(&petalfall, stored_request(stored), java).await;
    assert_eq!(
        refusal(result),
        (MS_NAME.to_owned(), OfflineFallbackRefusal::NoRecentFailure)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offline_fallback_still_warns_about_a_long_player_name() {
    // 降级不经账户验证，但交给游戏的角色名照旧是账户档案名：超长名的提醒不能因为跳过了续期而漏掉。
    const NEW_VERSION: &str = "1.21.1";
    const LONG_NAME: &str = "PetalPlayerLongName01";
    let server = wiremock::MockServer::start().await;
    mount_token(&server, outage_page()).await;
    let fx = fixture();
    let dir = fx
        .root
        .join(".minecraft")
        .join("versions")
        .join(NEW_VERSION);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(format!("{NEW_VERSION}.json")),
        format!(
            r#"{{"id":"{NEW_VERSION}","type":"release","mainClass":"net.minecraft.client.main.Main","javaVersion":{{"component":"java-runtime-delta","majorVersion":17}}}}"#
        ),
    )
    .unwrap();
    std::fs::write(dir.join(format!("{NEW_VERSION}.jar")), b"jar").unwrap();
    let petalfall = fx
        .petalfall
        .clone()
        .with_msa_endpoints(msa_endpoints(&server));
    let mut account = stale_microsoft();
    account.name = LONG_NAME.to_owned();
    let stored = petalfall.store_account_for_test(account).unwrap();
    let java = complete_fake_java(&fx.root, 17, 3);
    let request = || LaunchRequest {
        version_id: NEW_VERSION.to_owned(),
        ..stored_request(stored.clone())
    };

    let (result, _) = launch_request(&petalfall, request(), java.clone()).await;
    assert_eq!(expect_failure(result).code, FailureCode::AccountServiceDown);

    let (result, events) = launch_fallback(&petalfall, request(), java).await;
    let run = expect_run(result);
    assert!(run.offline());
    let mut stage = None;
    let mut warns = Vec::new();
    for event in &events {
        match event {
            LaunchEvent::Stage(s) => stage = Some(s.index()),
            LaunchEvent::Log {
                level: LauncherLevel::Warn,
                text,
                ..
            } => warns.push((stage, text.clone())),
            _ => {}
        }
    }
    assert_eq!(
        warns,
        vec![
            (
                Some(0),
                format!("以离线方式进单人：{LONG_NAME} 本次游戏未验证账户，只能游玩单人游戏")
            ),
            (
                Some(0),
                format!(
                    "角色名 {LONG_NAME} 有 21 个字符，Minecraft 1.20.3 及更高版本只接受 16 个以内，进入存档或服务器时将被拒绝"
                )
            ),
        ]
    );

    let finished = run.finish().await;
    assert!(finished.problems.is_empty(), "{:?}", finished.problems);
    let crash = petalfall
        .last_crash(NEW_VERSION)
        .await
        .unwrap()
        .expect("崩溃应落盘");
    assert_eq!(crash.warnings, vec![LaunchWarning::LongPlayerName]);
    assert_eq!(crash.exit_code, Some(3));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn renamed_vanilla_instance_judges_a_long_player_name_by_its_client_version() {
    // 改过名的原版实例没有 inheritsFrom，继承链根就是它自己，id 是玩家起的名字；游戏版本号只记在
    // clientVersion 里。拿实例名去比 1.20.3 永远比不出结果，超长名的提醒就漏了。
    const LONG_NAME: &str = "PetalPlayerLongName01";
    let server = wiremock::MockServer::start().await;
    mount_token(&server, outage_page()).await;
    let fx = fixture();
    let java = complete_fake_java(&fx.root, 17, 3);
    let petalfall = fx
        .petalfall
        .clone()
        .with_msa_endpoints(msa_endpoints(&server));
    let mut account = stale_microsoft();
    account.name = LONG_NAME.to_owned();
    let stored = petalfall.store_account_for_test(account).unwrap();

    let mut warned = Vec::new();
    for (renamed, client_version) in [("生存 服", "1.21.1"), ("老 存档", "1.20.2")] {
        let dir = fx.root.join(".minecraft").join("versions").join(renamed);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(format!("{renamed}.json")),
            format!(
                r#"{{"id":"{renamed}","clientVersion":"{client_version}","type":"release","mainClass":"net.minecraft.client.main.Main","javaVersion":{{"component":"java-runtime-gamma","majorVersion":17}}}}"#
            ),
        )
        .unwrap();
        std::fs::write(dir.join(format!("{renamed}.jar")), b"jar").unwrap();
        let request = || LaunchRequest {
            version_id: renamed.to_owned(),
            ..stored_request(stored.clone())
        };
        let (result, _) = launch_request(&petalfall, request(), java.clone()).await;
        assert_eq!(expect_failure(result).code, FailureCode::AccountServiceDown);
        let (result, events) = launch_fallback(&petalfall, request(), java.clone()).await;
        let run = expect_run(result);
        let long_name_warns = events
            .iter()
            .filter(|event| {
                matches!(event, LaunchEvent::Log { level: LauncherLevel::Warn, text, .. } if text.starts_with("角色名 "))
            })
            .count();
        run.finish().await;
        let crash = petalfall
            .last_crash(renamed)
            .await
            .unwrap()
            .expect("崩溃应落盘");
        warned.push((
            renamed,
            long_name_warns,
            crash.warnings.contains(&LaunchWarning::LongPlayerName),
        ));
    }
    assert_eq!(warned, vec![("生存 服", 1, true), ("老 存档", 0, false)]);
}

/// 1.20.2、1.20.3 不认含空格或非 ASCII 字符的角色名：这两个版本在验证账户阶段提醒一句，别的版本、只有字母数字与
/// 下划线的名字不提醒。临时离线账户的用户名校验另有一句不分版本的提示，排在前面。提醒照样记进崩溃记录，经
/// `added_warnings` 落盘再读回。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn player_names_with_spaces_or_non_ascii_are_warned_on_1_20_2_and_1_20_3() {
    const OFFLINE_HINT: &str =
        "用户名含空格或非 ASCII 字符，Minecraft 1.20.2 与 1.20.3 将无法进入存档与服务器";
    let fx = fixture();
    let java = complete_fake_java(&fx.root, 17, 3);
    for id in ["1.20.2", "1.20.3", "1.20.4"] {
        let dir = fx.root.join(".minecraft").join("versions").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(format!("{id}.json")),
            format!(
                r#"{{"id":"{id}","type":"release","mainClass":"net.minecraft.client.main.Main","javaVersion":{{"component":"java-runtime-gamma","majorVersion":17}}}}"#
            ),
        )
        .unwrap();
        std::fs::write(dir.join(format!("{id}.jar")), b"jar").unwrap();
    }

    let mut warned = Vec::new();
    for (id, name) in [
        ("1.20.2", "Petal Player"),
        ("1.20.3", "落樱"),
        ("1.20.4", "落樱"),
        ("1.20.3", "Petal_Player"),
    ] {
        let launch = LaunchRequest {
            version_id: id.to_owned(),
            account: LaunchAccount::Offline {
                name: name.to_owned(),
            },
            ..request()
        };
        let (result, events) = launch_request(&fx.petalfall, launch, java.clone()).await;
        let run = expect_run(result);
        let mut stage = None;
        let mut first_stage_warns = Vec::new();
        for event in &events {
            match event {
                LaunchEvent::Stage(s) => stage = Some(s.index()),
                LaunchEvent::Log {
                    level: LauncherLevel::Warn,
                    text,
                    ..
                } if stage == Some(0) => first_stage_warns.push(text.clone()),
                _ => {}
            }
        }
        run.finish().await;
        let crash = fx
            .petalfall
            .last_crash(id)
            .await
            .unwrap()
            .expect("崩溃应落盘");
        warned.push((id, name, first_stage_warns, crash.warnings));
    }
    let rejected = |name: &str| {
        format!(
            "角色名 {name} 含空格或非 ASCII 字符，Minecraft 1.20.2 与 1.20.3 进入存档或服务器时将被拒绝"
        )
    };
    assert_eq!(
        warned,
        vec![
            (
                "1.20.2",
                "Petal Player",
                vec![OFFLINE_HINT.to_owned(), rejected("Petal Player")],
                vec![LaunchWarning::PlayerNameChars]
            ),
            (
                "1.20.3",
                "落樱",
                vec![OFFLINE_HINT.to_owned(), rejected("落樱")],
                vec![LaunchWarning::PlayerNameChars]
            ),
            ("1.20.4", "落樱", vec![OFFLINE_HINT.to_owned()], vec![]),
            ("1.20.3", "Petal_Player", vec![], vec![]),
        ]
    );
}

/// 新建实例的版本 JSON 把 id 换成实例名、去掉了 inheritsFrom，继承链根就是实例自己。Java 失败的文案要写
/// 「Minecraft 1.21.1 需要 Java 21」，拿实例名去填就成了「Minecraft 生存 服 需要 Java 21」。
#[tokio::test]
async fn java_failures_name_the_game_version_not_the_instance() {
    let fx = fixture();
    let renamed = "生存 服";
    let dir = fx.root.join(".minecraft").join("versions").join(renamed);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(format!("{renamed}.json")),
        format!(
            r#"{{"id":"{renamed}","clientVersion":"1.21.1","type":"release","mainClass":"net.minecraft.client.main.Main","javaVersion":{{"component":"java-runtime-delta","majorVersion":21}}}}"#
        ),
    )
    .unwrap();
    let request = || LaunchRequest {
        version_id: renamed.to_owned(),
        ..request()
    };

    let java = fake_java(&fx.root, 17, 0);
    let (result, _) = launch_request(&fx.petalfall, request(), java).await;
    let failure = expect_failure(result);
    assert_eq!(failure.code, FailureCode::JavaTooOld);
    assert_eq!(
        failure.params.get("mc_version"),
        Some(&Value::from("1.21.1"))
    );
    assert_eq!(
        failure.message,
        "实例指定的 Java 17 无法运行 Minecraft 1.21.1，至少需要 Java 21"
    );
}

/// 进程起不来时会话日志不能跟着丢：写缓冲里攒着这次启动的全部阶段，而日志页正是玩家排查 spawn_failed 的地方。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn spawn_failure_keeps_a_finished_session_log() {
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_version(&mc, 17, true);
    // 命令行超过 Windows 的长度上限：Java 探测照常通过，到拉起进程这一步才被系统拒绝。
    petalfall_instance::VersionSettingsStore::for_version_dir(&mc.join(VERSIONS_DIR).join(VERSION))
        .save(&VersionSettings {
            jvm_args: format!("-Dpadding={}", "x".repeat(40_000)),
            ..VersionSettings::default()
        })
        .await
        .unwrap();

    let (result, events) = launch(&fx.petalfall, fake_java(&fx.root, 17, 0)).await;
    let failure = expect_failure(result);
    assert_eq!(failure.code, FailureCode::SpawnFailed);
    assert_eq!(stage_indices(&events), vec![0, 1, 2, 3, 4, 5, 6, 7]);

    let log = fx
        .petalfall
        .last_launch_log(VERSION)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(log.ended.map(|e| e.outcome), Some(SessionOutcome::Failed));
    let lines: Vec<(Option<LauncherLevel>, &str)> = log
        .lines
        .iter()
        .map(|l| (l.level, l.text.as_str()))
        .collect();
    assert!(
        lines.contains(&(Some(LauncherLevel::Info), LaunchStage::SpawnProcess.label())),
        "{lines:?}"
    );
    let last = lines.last().expect("日志里应有这次启动的记录");
    assert_eq!(last.0, Some(LauncherLevel::Error));
    assert!(last.1.starts_with("启动失败：无法启动 "), "{}", last.1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn verified_launch_clears_the_recorded_failure() {
    let down = wiremock::MockServer::start().await;
    mount_token(&down, outage_page()).await;
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 17, true);
    let java = fake_java(&fx.root, 17, 0);
    let (petalfall, stored) = with_stale_account(&fx, &down);
    let (result, _) =
        launch_request(&petalfall, stored_request(stored.clone()), java.clone()).await;
    assert_eq!(expect_failure(result).code, FailureCode::AccountServiceDown);

    // 服务恢复：普通启动续期成功并跑起来，清掉记下的失败。
    let up = wiremock::MockServer::start().await;
    mount_chain(
        &up,
        wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "MC-TOKEN",
            "expires_in": 86400
        })),
    )
    .await;
    let recovered = petalfall.clone().with_msa_endpoints(msa_endpoints(&up));
    let (result, _) =
        launch_request(&recovered, stored_request(stored.clone()), java.clone()).await;
    let run = expect_run(result);
    assert!(!run.offline());
    run.finish().await;
    assert!(failures_of(&petalfall).is_empty());

    let (result, _) = launch_fallback(&petalfall, stored_request(stored), java).await;
    assert_eq!(
        refusal(result),
        (MS_NAME.to_owned(), OfflineFallbackRefusal::NoRecentFailure)
    );
}

#[test]
fn refresh_failures_split_into_relogin_outage_and_network() {
    let outage = CoreError::Auth(petalfall_auth::AuthError::ServiceUnavailable {
        step: "刷新令牌",
        status: 503,
    });
    let LaunchFailed::Failure(failure) = classify_refresh(outage, MS_NAME) else {
        panic!("服务故障应是可处理的启动失败");
    };
    assert_eq!(failure.code, FailureCode::AccountServiceDown);
    assert_eq!(failure.params.get("account"), Some(&Value::from(MS_NAME)));
    assert_eq!(failure.params.get("status"), Some(&Value::from(503u64)));
    assert!(failure.message.contains(MS_NAME), "{}", failure.message);
    assert!(failure.message.contains("HTTP 503"), "{}", failure.message);
    assert!(failure.source.is_some());

    let relogin = CoreError::Auth(petalfall_auth::AuthError::ReloginRequired);
    let LaunchFailed::Failure(failure) = classify_refresh(relogin, MS_NAME) else {
        panic!("凭据被判失效应是可处理的启动失败");
    };
    assert_eq!(failure.code, FailureCode::AccountRelogin);
    assert_eq!(failure.params.get("account"), Some(&Value::from(MS_NAME)));
    assert_eq!(failure.params.get("status"), None);

    // 应用未获批准有自己的失败码，不冒充凭据失效，也不带服务故障的状态码。
    let unapproved = CoreError::Auth(petalfall_auth::AuthError::AppNotApproved);
    let LaunchFailed::Failure(failure) = classify_refresh(unapproved, MS_NAME) else {
        panic!("应用未获批准应是可处理的启动失败");
    };
    assert_eq!(failure.code, FailureCode::AccountAppNotApproved);
    assert_eq!(failure.params.get("account"), Some(&Value::from(MS_NAME)));
    assert_eq!(failure.params.get("status"), None);
    assert!(failure.source.is_some());

    // 没有 client_id 同样有自己的失败码，前端据此给去设置的入口，不是一条只有原文的通知。
    let missing = CoreError::Auth(petalfall_auth::AuthError::MsaClientIdMissing);
    let LaunchFailed::Failure(failure) = classify_refresh(missing, MS_NAME) else {
        panic!("没有 client_id 应是可处理的启动失败");
    };
    assert_eq!(failure.code, FailureCode::AccountClientIdMissing);
    assert_eq!(failure.params.get("account"), Some(&Value::from(MS_NAME)));
    assert_eq!(failure.params.get("status"), None);
    assert!(failure.message.contains(MS_NAME), "{}", failure.message);
    assert!(failure.source.is_some());

    // 其余重新登录解决不了的账户错误原样报出，不冒充凭据失效。
    let terminal = petalfall_auth::AuthError::MinecraftProfileNotFound;
    let failed = classify_refresh(CoreError::Auth(terminal), MS_NAME);
    assert!(
        matches!(failed, LaunchFailed::Core(CoreError::Auth(_))),
        "没有游戏档案不该提示重新登录：{failed:?}"
    );

    // 非账户错误原样冒泡，不冒充账户失败。
    let other = classify_refresh(CoreError::NoJava { major: 17 }, MS_NAME);
    assert!(
        matches!(other, LaunchFailed::Core(CoreError::NoJava { major: 17 })),
        "{other:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refresh_outage_fails_as_service_down_and_leaves_the_account_alone() {
    let server = wiremock::MockServer::start().await;
    mount_token(&server, outage_page()).await;
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 17, true);
    let (petalfall, stored) = with_stale_account(&fx, &server);

    let (result, events) = launch_request(
        &petalfall,
        stored_request(stored.clone()),
        fake_java(&fx.root, 17, 0),
    )
    .await;
    let failure = expect_failure(result);
    assert_eq!(failure.code, FailureCode::AccountServiceDown);
    assert_eq!(failure.params.get("status"), Some(&Value::from(503u64)));
    assert_eq!(failure.params.get("account"), Some(&Value::from(MS_NAME)));
    // 停在阶段 0：账户不可用就不往下走。
    assert_eq!(stage_indices(&events), vec![0]);
    // 服务故障值得按退避重试：默认策略的每一次机会都打到了令牌端点。
    assert_eq!(
        server.received_requests().await.unwrap().len(),
        petalfall_base::retry::RetryPolicy::default().max_attempts as usize
    );
    // 会话日志写了在续期、续了多久没成，但不能写「验证完成」。
    let lines = launcher_lines(&events);
    assert!(
        lines.contains(&format!("微软账户 {MS_NAME} 的令牌已过期，正在续期")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("账户验证未完成，联网用时 ")),
        "{lines:?}"
    );
    assert!(
        !lines.iter().any(|line| line.contains("账户验证完成")),
        "{lines:?}"
    );

    // 账户还在、状态正常、凭据一个字没动。
    let after = petalfall
        .find_account(MS_UUID)
        .unwrap()
        .expect("账户应仍在库中");
    assert_eq!(after.status, petalfall_auth::AccountStatus::Ok);
    assert_eq!(after, stored);
}

/// 启动排在一次后台提前续期后面，后台因服务故障失败：启动沿用这次失败直接报，不再重试一轮，日志写明
/// 是沿用的，没有「联网」那一行。删掉沿用，令牌端点会被打两轮。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launch_behind_a_failing_background_renewal_reports_its_failure_at_once() {
    let server = wiremock::MockServer::start().await;
    mount_token(
        &server,
        outage_page().set_delay(std::time::Duration::from_millis(100)),
    )
    .await;
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 17, true);
    let (petalfall, stored) = with_stale_account(&fx, &server);

    let background = petalfall.clone();
    let ahead = tokio::spawn(async move { background.renew_current_ahead().await });
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        while server.received_requests().await.unwrap().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("后台续期应在 15 秒内打到令牌端点");
    let (result, events) = launch_request(
        &petalfall,
        stored_request(stored.clone()),
        fake_java(&fx.root, 17, 0),
    )
    .await;

    let failure = expect_failure(result);
    assert_eq!(failure.code, FailureCode::AccountServiceDown);
    assert_eq!(failure.params.get("status"), Some(&Value::from(503u64)));
    assert_eq!(
        ahead.await.unwrap().unwrap(),
        crate::auth::AheadOutcome::Unreachable
    );
    assert_eq!(
        server.received_requests().await.unwrap().len(),
        petalfall_base::retry::RetryPolicy::default().max_attempts as usize,
        "只有后台那一轮"
    );
    let lines = launcher_lines(&events);
    let reused = lines
        .iter()
        .find(|line| line.starts_with("排在前面的后台提前续期刚因网络或登录服务故障未能完成"))
        .unwrap_or_else(|| panic!("应写明沿用了后台的结果：{lines:?}"));
    assert!(reused.ends_with(" 毫秒）"), "{reused}");
    assert!(
        !lines
            .iter()
            .any(|line| line.contains("联网") && !line.contains("未再次联网")),
        "{lines:?}"
    );
    // 沿用的失败照样记进账户失败，玩家可以接着以离线方式进单人。
    assert_eq!(
        failures_of(&petalfall).get(MS_UUID),
        Some(&FailureCode::AccountServiceDown)
    );
}

/// 外置账户每次启动都要向验证服务器校验一次：会话日志写开始与联网用时。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn authlib_account_is_verified_online_with_its_duration_logged() {
    use wiremock::matchers::{method, path};
    let server = wiremock::MockServer::start().await;
    wiremock::Mock::given(method("POST"))
        .and(path("/authserver/validate"))
        .respond_with(wiremock::ResponseTemplate::new(204))
        .mount(&server)
        .await;
    let fx = fixture();
    let account = fx
        .petalfall
        .store_account_for_test(Account::new(
            MS_UUID,
            "Hero",
            AccountCredentials::AuthlibInjector(petalfall_auth::YggdrasilCredentials {
                api_root: format!("{}/", server.uri()),
                access_token: "SECRET-ACCESS".into(),
                client_token: "SECRET-CLIENT".into(),
                username: None,
            }),
        ))
        .unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut reporter = Reporter {
        events: &tx,
        clock: SessionClock::start().unwrap(),
        log: None,
        other_games: 0,
    };

    let verified = fx
        .petalfall
        .refresh_for_launch(account, &mut reporter)
        .await
        .unwrap();
    assert!(verified.last_verified_at.is_some());
    drop(tx);
    let mut lines = Vec::new();
    while let Some(event) = rx.recv().await {
        if let LaunchEvent::Log { text, .. } = event {
            lines.push(text);
        }
    }
    let [verifying, done] = lines.as_slice() else {
        panic!("应有开始与完成两行：{lines:?}");
    };
    assert_eq!(verifying, "正在向外置登录服务器验证账户 Hero");
    let millis = done
        .strip_prefix("账户验证完成，联网用时 ")
        .and_then(|rest| rest.strip_suffix(" 毫秒"))
        .unwrap_or_else(|| panic!("完成的一行应写联网用时：{done}"));
    assert!(millis.parse::<u64>().is_ok(), "{done}");
    assert!(lines.iter().all(|line| !line.contains("SECRET-")));
}

/// 用时一行的三种写法：没排队只写联网；排了队再联网两段都写；排队期间别处续好了就写没有联网。
#[test]
fn verify_summary_splits_queueing_from_going_online() {
    use std::time::Duration;
    let timing = |queued: u64, online: Option<u64>| crate::auth::VerifyTiming {
        queued: Duration::from_millis(queued),
        online: online.map(Duration::from_millis),
        reused_failure: false,
    };
    assert_eq!(
        verify_summary("账户验证完成", &timing(0, Some(840))),
        "账户验证完成，联网用时 840 毫秒"
    );
    assert_eq!(
        verify_summary("账户验证完成", &timing(1200, Some(840))),
        "账户验证完成：排队等另一次续期 1200 毫秒，随后联网 840 毫秒"
    );
    assert_eq!(
        verify_summary("账户验证完成", &timing(3100, None)),
        "账户验证完成：排队等另一次续期 3100 毫秒，库中的令牌已由前者更新，本次未联网"
    );
}

/// 每行启动器日志连同它所在的阶段下标。
fn lines_by_stage(events: &[LaunchEvent]) -> Vec<(Option<u8>, String)> {
    let mut stage = None;
    let mut lines = Vec::new();
    for event in events {
        match event {
            LaunchEvent::Stage(s) => stage = Some(s.index()),
            LaunchEvent::Log { text, .. } => lines.push((stage, text.clone())),
            LaunchEvent::Download(_) => {}
        }
    }
    lines
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expired_token_is_renewed_in_the_verify_account_stage_with_its_duration_logged() {
    let server = wiremock::MockServer::start().await;
    mount_chain(
        &server,
        wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "MC-TOKEN",
            "expires_in": 86400
        })),
    )
    .await;
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 17, true);
    let java = fake_java(&fx.root, 17, 0);
    let (petalfall, stored) = with_stale_account(&fx, &server);

    let (result, events) = launch_request(&petalfall, stored_request(stored), java.clone()).await;
    expect_run(result).finish().await;
    let account_stage: Vec<String> = lines_by_stage(&events)
        .into_iter()
        .filter(|(stage, _)| *stage == Some(LaunchStage::VerifyAccount.index()))
        .map(|(_, text)| text)
        .collect();
    let [entered, renewing, renewed] = account_stage.as_slice() else {
        panic!("验证账户阶段应有三行：{account_stage:?}");
    };
    assert_eq!(entered, "验证账户");
    assert_eq!(
        renewing,
        &format!("微软账户 {MS_NAME} 的令牌已过期，正在续期")
    );
    let millis = renewed
        .strip_prefix("账户验证完成，联网用时 ")
        .and_then(|rest| rest.strip_suffix(" 毫秒"))
        .unwrap_or_else(|| panic!("续期完成的一行应写用时：{renewed}"));
    assert!(millis.parse::<u64>().is_ok(), "{renewed}");
    // 日志里只有账户名与用时，不带令牌。
    assert!(
        account_stage
            .iter()
            .all(|line| !line.contains("MC-TOKEN") && !line.contains("REFRESH")),
        "{account_stage:?}"
    );
    assert_eq!(
        lines_by_stage(&events)
            .into_iter()
            .find(|(stage, _)| *stage == Some(LaunchStage::CheckJava.index()))
            .map(|(_, text)| text),
        Some("检查 Java".to_owned())
    );

    // 库里的令牌已续好：下一次启动不联网，验证账户阶段只剩阶段名。
    let requests = server.received_requests().await.unwrap().len();
    let fresh = petalfall
        .find_account(MS_UUID)
        .unwrap()
        .expect("账户应仍在库中");
    let (result, events) = launch_request(&petalfall, stored_request(fresh), java).await;
    expect_run(result).finish().await;
    assert_eq!(server.received_requests().await.unwrap().len(), requests);
    assert_eq!(
        lines_by_stage(&events)
            .into_iter()
            .filter(|(stage, _)| *stage == Some(LaunchStage::VerifyAccount.index()))
            .map(|(_, text)| text)
            .collect::<Vec<_>>(),
        vec!["验证账户".to_owned()]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_grant_fails_as_relogin_and_marks_the_account_expired() {
    let server = wiremock::MockServer::start().await;
    mount_token(&server, invalid_grant()).await;
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 17, true);
    let (petalfall, stored) = with_stale_account(&fx, &server);

    let (result, _) = launch_request(
        &petalfall,
        stored_request(stored.clone()),
        fake_java(&fx.root, 17, 0),
    )
    .await;
    let failure = expect_failure(result);
    assert_eq!(failure.code, FailureCode::AccountRelogin);
    assert_eq!(failure.params.get("account"), Some(&Value::from(MS_NAME)));
    // 凭据失效不重试。
    assert_eq!(server.received_requests().await.unwrap().len(), 1);

    let after = petalfall
        .find_account(MS_UUID)
        .unwrap()
        .expect("账户应仍在库中");
    assert_eq!(after.status, petalfall_auth::AccountStatus::Expired);
    assert_eq!(after.credentials, stored.credentials);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_while_refreshing_is_a_cancel_and_keeps_the_last_account_failure() {
    // 续期还在等服务端回应（服务故障时还要退避重试）就被玩家取消：这不是凭据被判失效，不能报成需要
    // 重新登录，也不能盖掉上一次的服务故障记录，否则紧接着的以离线方式进单人会被错拒。
    const CANCEL_UUID: &str = "c0ffee00c0ffee00c0ffee00c0ffee00";
    let server = wiremock::MockServer::start().await;
    mount_token(&server, outage_page()).await;
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 17, true);
    let java = fake_java(&fx.root, 17, 0);
    let (petalfall, stored) = with_stale_account_as(&fx, &server, CANCEL_UUID);
    let (result, _) =
        launch_request(&petalfall, stored_request(stored.clone()), java.clone()).await;
    assert_eq!(expect_failure(result).code, FailureCode::AccountServiceDown);

    server.reset().await;
    mount_token(
        &server,
        wiremock::ResponseTemplate::new(503).set_delay(std::time::Duration::from_secs(30)),
    )
    .await;
    let token = CancellationToken::new();
    let cancelling = petalfall.clone().with_cancel(token.clone());
    // 等续期请求真的发出才取消：定时取消在满载时会赶在请求之前，测的就不是「等回音时被取消」了。
    let cancel_once_sent = async {
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            while server.received_requests().await.unwrap().is_empty() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("续期请求应已发出");
        token.cancel();
    };
    let (_, (result, events)) = tokio::join!(
        cancel_once_sent,
        launch_request(&cancelling, stored_request(stored.clone()), java.clone())
    );
    match result {
        Err(err) => assert!(err.is_cancelled(), "{err:?}"),
        Ok(_) => panic!("取消后不应拉起进程"),
    }
    assert_eq!(stage_indices(&events), vec![0]);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    assert_eq!(
        failures_of(&petalfall).get(CANCEL_UUID),
        Some(&FailureCode::AccountServiceDown)
    );
    let log = fx
        .petalfall
        .last_launch_log(VERSION)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        log.ended.map(|e| e.outcome),
        Some(SessionOutcome::Cancelled)
    );
    assert_eq!(
        petalfall.find_account(CANCEL_UUID).unwrap().unwrap(),
        stored
    );

    // 记录完好：降级照常放行。
    let (result, _) = launch_fallback(&petalfall, stored_request(stored), java).await;
    let run = expect_run(result);
    assert!(run.offline());
    run.finish().await;
}

fn singleplayer(world: &str) -> QuickPlay {
    QuickPlay::Singleplayer {
        world_dir_name: world.to_owned(),
    }
}

fn launcher_lines(events: &[LaunchEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            LaunchEvent::Log { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// 旧版要直达存档：在校验游戏文件阶段就失败，存档在不在都不看，也不会走到补全与下载。
#[tokio::test]
async fn legacy_singleplayer_fails_while_verifying_files_before_any_download() {
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_json(&mc, "1.12.2", &legacy_json("1.12.2"));
    let java = fake_java(&fx.root, 17, 0);

    let (result, events) = launch_request(
        &fx.petalfall,
        quick_request("1.12.2", singleplayer("New World")),
        java,
    )
    .await;
    match result {
        Err(LaunchFailed::Core(CoreError::Launch(
            petalfall_launch::LaunchError::QuickPlayUnsupported { version, mode },
        ))) => {
            assert_eq!(version, "1.12.2");
            assert_eq!(mode, QuickPlayMode::Singleplayer);
        }
        other => panic!("应报不支持直达存档，实际：{:?}", other.err()),
    }
    assert_eq!(stage_indices(&events), vec![0, 1, 2]);
    assert!(
        !events.iter().any(|e| matches!(e, LaunchEvent::Download(_))),
        "不该推出下载进度：{events:?}"
    );
    let log = fx
        .petalfall
        .last_launch_log("1.12.2")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(log.ended.map(|e| e.outcome), Some(SessionOutcome::Failed));
}

#[tokio::test]
async fn missing_or_unsafe_world_is_world_not_found_with_the_given_name() {
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_json(&mc, VERSION, &quick_play_json(VERSION));
    // 同名的是文件不是文件夹：也不是存档。
    std::fs::create_dir_all(mc.join("saves")).unwrap();
    std::fs::write(mc.join("saves").join("只是文件"), b"x").unwrap();
    let java = fake_java(&fx.root, 17, 0);

    for world in ["New World", "../New World", "只是文件", ""] {
        let (result, events) = launch_request(
            &fx.petalfall,
            quick_request(VERSION, singleplayer(world)),
            java.clone(),
        )
        .await;
        match result {
            Err(LaunchFailed::Core(CoreError::WorldNotFound {
                version_id,
                world: got,
            })) => {
                assert_eq!(version_id, VERSION);
                assert_eq!(got, world);
            }
            other => panic!("{world:?} 应报存档不存在，实际：{:?}", other.err()),
        }
        assert_eq!(stage_indices(&events), vec![0, 1, 2], "{world:?}");
    }
}

/// 名字过不了系统代码页时停在校验阶段：起进程只会停在游戏里那句世界标识符无效，玩家不知道为什么。
/// 系统代码页是 UTF-8 的机器上什么字符都到得了，这条无从验证。
#[cfg(windows)]
#[tokio::test]
async fn world_name_outside_the_system_code_page_is_refused_before_the_game_starts() {
    const WORLD: &str = "𠮷野の里";
    let Some(lost) = petalfall_launch::quick_play_lost_char(WORLD) else {
        return;
    };
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_json(&mc, VERSION, &quick_play_json(VERSION));
    std::fs::create_dir_all(mc.join("saves").join(WORLD)).unwrap();
    let java = fake_java(&fx.root, 17, 0);

    let (result, events) = launch_request(
        &fx.petalfall,
        quick_request(VERSION, singleplayer(WORLD)),
        java,
    )
    .await;

    match result {
        Err(LaunchFailed::Core(CoreError::WorldNameUnencodable {
            version_id,
            world,
            ch,
        })) => {
            assert_eq!(version_id, VERSION);
            assert_eq!(world, WORLD);
            assert_eq!(ch, lost);
        }
        other => panic!("应报存档名带不过去，实际：{:?}", other.err()),
    }
    assert_eq!(stage_indices(&events), vec![0, 1, 2]);
}

#[tokio::test]
async fn invalid_server_address_fails_while_verifying_files() {
    let fx = fixture();
    install_json(
        &fx.root.join(".minecraft"),
        VERSION,
        &quick_play_json(VERSION),
    );
    let java = fake_java(&fx.root, 17, 0);
    let (result, events) = launch_request(
        &fx.petalfall,
        quick_request(
            VERSION,
            QuickPlay::Multiplayer {
                address: "mc.example.com:0".to_owned(),
            },
        ),
        java,
    )
    .await;
    assert!(
        matches!(&result, Err(LaunchFailed::Core(CoreError::InvalidServerAddress { address, .. })) if address == "mc.example.com:0"),
        "{:?}",
        result.as_ref().err()
    );
    assert_eq!(stage_indices(&events), vec![0, 1, 2]);
}

/// 存档在的时候照常走完九个阶段，启动日志写明直达了哪个存档。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quick_play_into_an_existing_world_reaches_running() {
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_json(&mc, VERSION, &quick_play_json(VERSION));
    std::fs::create_dir_all(mc.join("saves").join("New World")).unwrap();
    let java = fake_java(&fx.root, 17, 0);

    let (result, events) = launch_request(
        &fx.petalfall,
        quick_request(VERSION, singleplayer("New World")),
        java.clone(),
    )
    .await;
    let run = match result {
        Ok(run) => run,
        Err(err) => panic!("启动应成功：{err:?}"),
    };
    assert_eq!(stage_indices(&events), vec![0, 1, 2, 3, 4, 5, 6, 7, 8]);
    assert!(
        launcher_lines(&events).contains(&"直接进入存档「New World」".to_owned()),
        "{:?}",
        launcher_lines(&events)
    );
    run.finish().await;

    let (result, events) = launch_request(
        &fx.petalfall,
        quick_request(
            VERSION,
            QuickPlay::Multiplayer {
                address: " mc.example.com:25570 ".to_owned(),
            },
        ),
        java,
    )
    .await;
    let run = match result {
        Ok(run) => run,
        Err(err) => panic!("启动应成功：{err:?}"),
    };
    assert!(
        launcher_lines(&events).contains(&"直接加入服务器 mc.example.com:25570".to_owned()),
        "{:?}",
        launcher_lines(&events)
    );
    run.finish().await;
}

fn assembled(
    merged: &VersionJson,
    quick_play: Option<QuickPlayTarget>,
) -> Result<LaunchCommand, LaunchFailed> {
    let root = PathBuf::from(r"D:\mc\.minecraft");
    assemble_command(
        merged,
        &RuntimeContext::new(petalfall_version::OsName::Windows, "x86_64", 64),
        Path::new(r"C:\jdk\bin\java.exe"),
        17,
        GamePaths::standard(&root, &merged.id),
        &root,
        AuthValues::offline("Steve", "0123456789abcdef0123456789abcdef"),
        &merged.id,
        "9.9.9",
        MemoryConfig::fixed(2048),
        &InstanceLaunchSettings::default(),
        None,
        quick_play,
    )
}

fn tail(args: &[String], n: usize) -> Vec<&str> {
    args[args.len() - n..].iter().map(String::as_str).collect()
}

/// 预检得出的目标原样进命令行：新版走 Quick Play、地址不补端口；旧版换算成 --server/--port，
/// 有 SRV 记录的用记录指向的主机与端口，没有的显式写 25565，IPv6 不带方括号。
#[tokio::test]
async fn checked_targets_reach_the_command_line() {
    let tmp = tempfile::tempdir().unwrap();
    let modern = VersionJson::from_json_str(&quick_play_json(VERSION)).unwrap();
    let legacy = VersionJson::from_json_str(&legacy_json("1.12.2")).unwrap();
    let multiplayer = |address: &str| QuickPlay::Multiplayer {
        address: address.to_owned(),
    };
    let lookup = srv::tests::fixed_lookup(
        "play.example.com",
        vec![srv::tests::record(0, 5, "node.example.net", 30001)],
    );

    // 游戏自己会查 SRV 的版本，这里不查。
    let bare = quick_play_target(
        VERSION,
        &modern,
        tmp.path(),
        multiplayer(" play.example.com "),
        &lookup,
    )
    .await
    .unwrap();
    assert_eq!(
        bare,
        QuickPlayTarget::Multiplayer {
            address: "play.example.com".to_owned(),
            host: "play.example.com".to_owned(),
            port: 25565,
        }
    );
    let args = assembled(&modern, Some(bare)).unwrap().args;
    assert_eq!(
        tail(&args, 2),
        vec!["--quickPlayMultiplayer", "play.example.com"]
    );
    assert!(
        !args
            .iter()
            .any(|a| a == "--server" || a == "--quickPlayPath")
    );

    let behind_srv = quick_play_target(
        "1.12.2",
        &legacy,
        tmp.path(),
        multiplayer("play.example.com"),
        &lookup,
    )
    .await
    .unwrap();
    let args = assembled(&legacy, Some(behind_srv)).unwrap().args;
    assert_eq!(
        tail(&args, 4),
        vec!["--server", "node.example.net", "--port", "30001"]
    );

    let default_port = quick_play_target(
        "1.12.2",
        &legacy,
        tmp.path(),
        multiplayer("mc.example.com"),
        &lookup,
    )
    .await
    .unwrap();
    let args = assembled(&legacy, Some(default_port)).unwrap().args;
    assert_eq!(
        tail(&args, 4),
        vec!["--server", "mc.example.com", "--port", "25565"]
    );

    let ipv6 = quick_play_target(
        "1.12.2",
        &legacy,
        tmp.path(),
        multiplayer("[2001:db8::1]:25570"),
        &lookup,
    )
    .await
    .unwrap();
    let args = assembled(&legacy, Some(ipv6)).unwrap().args;
    assert_eq!(
        tail(&args, 4),
        vec!["--server", "2001:db8::1", "--port", "25570"]
    );

    // 不带直达时命令行里没有任何直达参数。
    let plain = assembled(&modern, None).unwrap().args;
    assert!(
        !plain
            .iter()
            .any(|a| a.starts_with("--quickPlay") || a.contains("${quickPlay"))
    );
}

/// 拼命令时才发现不支持（调用方没预检）也照原样报不支持，不并进 version_broken。
#[test]
fn unsupported_target_at_assembly_is_not_version_broken() {
    let legacy = VersionJson::from_json_str(&legacy_json("1.12.2")).unwrap();
    let result = assembled(
        &legacy,
        Some(QuickPlayTarget::Singleplayer {
            world_dir_name: "New World".to_owned(),
        }),
    );
    assert!(
        matches!(
            &result,
            Err(LaunchFailed::Core(CoreError::Launch(
                petalfall_launch::LaunchError::QuickPlayUnsupported { version, mode: QuickPlayMode::Singleplayer }
            ))) if version == "1.12.2"
        ),
        "{:?}",
        result.as_ref().err()
    );
}

#[test]
fn stage_table_maps_to_phases_in_order() {
    let stages = [
        LaunchStage::VerifyAccount,
        LaunchStage::CheckJava,
        LaunchStage::VerifyFiles,
        LaunchStage::CompleteLibraries,
        LaunchStage::DownloadMissing,
        LaunchStage::ExtractNatives,
        LaunchStage::BuildArguments,
        LaunchStage::SpawnProcess,
        LaunchStage::Running,
    ];
    let indices: Vec<u8> = stages.iter().map(|s| s.index()).collect();
    assert_eq!(indices, (0..9).collect::<Vec<u8>>());
    let phases: Vec<LaunchPhase> = stages.iter().map(|s| s.phase()).collect();
    assert_eq!(
        phases,
        vec![
            LaunchPhase::Preparing,
            LaunchPhase::Preparing,
            LaunchPhase::Preparing,
            LaunchPhase::Preparing,
            LaunchPhase::Downloading,
            LaunchPhase::Launching,
            LaunchPhase::Launching,
            LaunchPhase::Launching,
            LaunchPhase::Running,
        ]
    );
}

#[test]
fn memory_follows_instance_then_global_and_drops_impossible_min() {
    let global = MemorySettings {
        max_mb: 4096,
        min_mb: Some(1024),
        auto: false,
    };
    let both = resolve_memory(None, global, None);
    assert_eq!((both.max_mb, both.min_mb), (4096, Some(1024)));
    let instance = resolve_memory(Some(6144), global, None);
    assert_eq!((instance.max_mb, instance.min_mb), (6144, Some(1024)));
    // 实例最大堆比全局最小堆还小：带上 -Xms 会让 JVM 拒绝启动。
    let small = resolve_memory(Some(768), global, None);
    assert_eq!((small.max_mb, small.min_mb), (768, None));
    let edge = resolve_memory(Some(1024), global, None);
    assert_eq!((edge.max_mb, edge.min_mb), (1024, Some(1024)));

    // 自动分配：没有实例覆盖时用此刻的推荐值，实例覆盖仍然优先。
    let auto = MemorySettings {
        auto: true,
        ..global
    };
    let recommended = resolve_memory(None, auto, Some(3584));
    assert_eq!((recommended.max_mb, recommended.min_mb), (3584, Some(1024)));
    let pinned = resolve_memory(Some(2048), auto, None);
    assert_eq!(pinned.max_mb, 2048);
    // 推荐值低于全局最小堆：-Xms 不带。
    let tight = resolve_memory(None, auto, Some(768));
    assert_eq!((tight.max_mb, tight.min_mb), (768, None));
}

#[test]
fn launch_defaults_respect_instance_window_and_argument_order() {
    let mut config = PetalfallConfig {
        default_resolution: Some(Resolution {
            width: 1600,
            height: 900,
        }),
        global_jvm_args: vec!["-Dname=a b".into(), "-Xmx2G".into()],
        ..Default::default()
    };
    let instance = VersionSettings {
        jvm_args: "-Xmx4G -Dname=local".into(),
        ..Default::default()
    };
    let settings = effective_settings(instance.clone(), &config);
    assert_eq!(settings.resolution, Some((1600, 900)));
    assert!(!settings.fullscreen);
    assert_eq!(
        settings.jvm_args,
        ["-Dname=a b", "-Xmx2G", "-Xmx4G", "-Dname=local"]
    );

    let fullscreen = effective_settings(
        VersionSettings {
            fullscreen: true,
            ..instance.clone()
        },
        &config,
    );
    assert!(fullscreen.fullscreen);
    assert_eq!(fullscreen.resolution, None);

    config.default_fullscreen = true;
    let inherited = effective_settings(instance.clone(), &config);
    assert!(inherited.fullscreen);
    assert_eq!(inherited.resolution, None);
    let custom = effective_settings(
        VersionSettings {
            resolution: Resolution {
                width: 1920,
                height: 1080,
            },
            ..instance.clone()
        },
        &config,
    );
    assert!(!custom.fullscreen);
    assert_eq!(custom.resolution, Some((1920, 1080)));
    // 单独设置成默认窗口的实例不受全局全屏与尺寸影响。
    let own_default = effective_settings(
        VersionSettings {
            window_follows_global: Some(false),
            ..instance
        },
        &config,
    );
    assert!(!own_default.fullscreen);
    assert_eq!(own_default.resolution, Some((1280, 720)));
    assert_eq!(
        effective_settings(VersionSettings::default(), &PetalfallConfig::default()).resolution,
        Some((1280, 720))
    );
}

/// 标记为跟随全局时，实例里留着的尺寸与全屏不生效；全局没有指定尺寸时用默认尺寸，而不是留着的那一个。
#[test]
fn following_window_ignores_the_values_left_in_the_instance() {
    let instance = VersionSettings {
        resolution: Resolution {
            width: 1920,
            height: 1080,
        },
        fullscreen: true,
        window_follows_global: Some(true),
        ..Default::default()
    };
    let unset = effective_settings(instance.clone(), &PetalfallConfig::default());
    assert!(!unset.fullscreen);
    assert_eq!(unset.resolution, Some((1280, 720)));

    let sized = effective_settings(
        instance,
        &PetalfallConfig {
            default_resolution: Some(Resolution {
                width: 1600,
                height: 900,
            }),
            ..Default::default()
        },
    );
    assert!(!sized.fullscreen);
    assert_eq!(sized.resolution, Some((1600, 900)));
}

#[test]
fn instance_env_replaces_global_case_insensitively_even_with_empty_value() {
    let var = |name: &str, value: &str| EnvVar {
        name: name.into(),
        value: value.into(),
    };
    let global = [var("FIRST", "1"), var("Test", "global")];
    let instance = vec![var("TEST", ""), var("Last", "3")];
    assert_eq!(
        merged_env(&global, instance),
        [var("FIRST", "1"), var("TEST", ""), var("Last", "3")]
    );
}

#[test]
fn instance_settings_map_every_launch_field() {
    let windowed = InstanceLaunchSettings::from_settings(VersionSettings {
        description: Some("周末生存".into()),
        cover: Some("cherry_planks".into()),
        cover_image: Some("block-0123456789abcdef.png".into()),
        cover_image_hue: Some(30),
        background: petalfall_instance::CoverBackground::Texture,
        background_image: None,
        isolation: IsolationOverride::Enabled,
        memory_mb: Some(6144),
        java: JavaSelection::Path(PathBuf::from(r"C:\jdk\bin\java.exe")),
        jvm_args: "  -XX:+UseG1GC\t-Dfoo=bar \n".into(),
        resolution: petalfall_instance::Resolution {
            width: 1920,
            height: 1080,
        },
        fullscreen: false,
        window_follows_global: Some(false),
    });
    assert_eq!(
        windowed,
        InstanceLaunchSettings {
            isolation: IsolationOverride::Enabled,
            memory_mb: Some(6144),
            java: JavaChoice::Path(PathBuf::from(r"C:\jdk\bin\java.exe")),
            jvm_args: vec!["-XX:+UseG1GC".into(), "-Dfoo=bar".into()],
            resolution: Some((1920, 1080)),
            fullscreen: false,
        }
    );

    let fullscreen = InstanceLaunchSettings::from_settings(VersionSettings {
        fullscreen: true,
        ..VersionSettings::default()
    });
    assert_eq!(fullscreen.resolution, None);
    assert!(fullscreen.fullscreen);
    assert_eq!(fullscreen.java, JavaChoice::Auto);
    assert_eq!(fullscreen.memory_mb, None);
    assert!(fullscreen.jvm_args.is_empty());
}

/// 一个真实的 reqwest 错误：地址解析失败，不联网。
fn http_error() -> petalfall_auth::AuthError {
    let source = reqwest::Client::new()
        .get("not a url")
        .build()
        .expect_err("非法地址应当构造失败");
    petalfall_auth::AuthError::Http {
        context: "测试",
        source,
    }
}

#[test]
fn only_rejected_credentials_ask_for_relogin_before_launch() {
    use petalfall_auth::AuthError;
    let relogin = classify_refresh(CoreError::Auth(AuthError::ReloginRequired), "Steve");
    let LaunchFailed::Failure(failure) = relogin else {
        panic!("凭据被判失效应给出失败码：{relogin:?}");
    };
    assert_eq!(failure.code, FailureCode::AccountRelogin);
    assert_eq!(failure.params["account"], Value::from("Steve"));

    let network = classify_refresh(CoreError::Auth(http_error()), "Steve");
    let LaunchFailed::Failure(failure) = network else {
        panic!("连不上应给出失败码：{network:?}");
    };
    assert_eq!(failure.code, FailureCode::AccountRefreshNetwork);

    // 重新登录也解决不了的失败按门面错误原样报出，错误码与原文由命令层照常映射。
    for err in [
        AuthError::XstsBanned,
        AuthError::MinecraftProfileNotFound,
        AuthError::Response {
            context: "XBL 认证",
            detail: "HTTP 503".into(),
        },
        AuthError::Dpapi {
            operation: "解密",
            message: "拒绝访问".into(),
        },
        AuthError::AccountNotFound("0000".into()),
    ] {
        let name = format!("{err:?}");
        let failed = classify_refresh(CoreError::Auth(err), "Steve");
        assert!(
            matches!(failed, LaunchFailed::Core(CoreError::Auth(_))),
            "{name} 不该提示重新登录：{failed:?}"
        );
    }

    let cancelled = classify_refresh(CoreError::Auth(AuthError::Cancelled), "Steve");
    assert!(cancelled.is_cancelled(), "取消应原样认得出：{cancelled:?}");
}

#[test]
fn unreadable_auth_server_metadata_does_not_ask_for_relogin() {
    const SERVER: &str = "https://skin.example/api/yggdrasil";
    let network = authlib_metadata_failure(http_error(), SERVER, "Steve");
    let LaunchFailed::Failure(failure) = network else {
        panic!("连不上验证服务器应给出失败码：{network:?}");
    };
    assert_eq!(failure.code, FailureCode::AccountRefreshNetwork);
    assert_eq!(failure.params["server"], Value::from(SERVER));

    let not_yggdrasil = authlib_metadata_failure(
        petalfall_auth::AuthError::NotYggdrasilServer {
            url: SERVER.into(),
            detail: "API 根地址返回 HTTP 502 Bad Gateway".into(),
        },
        SERVER,
        "Steve",
    );
    assert!(
        matches!(
            not_yggdrasil,
            LaunchFailed::Core(CoreError::Auth(
                petalfall_auth::AuthError::NotYggdrasilServer { .. }
            ))
        ),
        "服务器回错页不该提示重新登录：{not_yggdrasil:?}"
    );

    // 服务故障和续期时一样归到登录服务故障：账户是好的，玩家可以稍后重试或先以离线方式进单人。
    let outage = authlib_metadata_failure(
        petalfall_auth::AuthError::ServiceUnavailable {
            step: "读取验证服务器信息",
            status: 503,
        },
        SERVER,
        "Steve",
    );
    let LaunchFailed::Failure(failure) = outage else {
        panic!("验证服务器服务故障应给出失败码：{outage:?}");
    };
    assert_eq!(failure.code, FailureCode::AccountServiceDown);
    assert_eq!(failure.params["account"], Value::from("Steve"));
    assert_eq!(failure.params["status"], Value::from(503u64));
    assert_eq!(failure.params["server"], Value::from(SERVER));
}

/// 查最新构建与预取元数据这两次联网都不挂下载池的令牌，线路黑洞时要等连接超时才回来。对端这里一直
/// 不回，取消后还能立刻以取消返回，才说明两处都接上了令牌。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_while_preparing_authlib_returns_without_waiting_for_the_network() {
    use wiremock::matchers::{method, path};
    let stalled =
        wiremock::ResponseTemplate::new(503).set_delay(std::time::Duration::from_secs(60));

    for stall_latest in [true, false] {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(method("GET"))
            .and(path("/latest"))
            .respond_with(if stall_latest {
                stalled.clone()
            } else {
                wiremock::ResponseTemplate::new(404)
            })
            .mount(&server)
            .await;
        wiremock::Mock::given(method("GET"))
            .and(path("/yggdrasil"))
            .respond_with(stalled.clone())
            .mount(&server)
            .await;
        let fx = fixture();
        // 查不到最新构建时沿用这一份，流程才走得到预取元数据。
        let dir = crate::authlib::agent_dir(&fx.root);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(crate::authlib::agent_jar(&dir, 1), b"agent").unwrap();

        let token = CancellationToken::new();
        let petalfall = fx
            .petalfall
            .clone()
            .with_authlib_latest_url(format!("{}/latest", server.uri()))
            .with_cancel(token.clone());
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut reporter = Reporter {
            events: &tx,
            clock: SessionClock::start().unwrap(),
            log: None,
            other_games: 0,
        };
        let api_root = format!("{}/yggdrasil", server.uri());
        let cancel_once_stuck = async {
            let stuck_on = if stall_latest {
                "/latest"
            } else {
                "/yggdrasil"
            };
            while !server
                .received_requests()
                .await
                .unwrap()
                .iter()
                .any(|request| request.url.path() == stuck_on)
            {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            token.cancel();
        };
        let (_, result) = tokio::time::timeout(std::time::Duration::from_secs(15), async {
            tokio::join!(
                cancel_once_stuck,
                petalfall.prepare_authlib(&api_root, "Steve", &mut reporter)
            )
        })
        .await
        .unwrap_or_else(|_| panic!("取消没有打断等待（stall_latest={stall_latest}）"));
        match result {
            Err(err) => assert!(err.is_cancelled(), "{err:?}"),
            Ok(_) => panic!("取消后不该拿到 agent"),
        }
    }
}

/// 查到了新版却下载不了，或者下下来校验不过：本地有旧版就沿用并记一条提醒，没有才启动失败。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_update_that_cannot_be_fetched_falls_back_to_the_local_one() {
    use wiremock::matchers::{method, path};
    for (response, reason) in [
        (wiremock::ResponseTemplate::new(404), "404"),
        (
            wiremock::ResponseTemplate::new(200).set_body_string("不是它声明的那份"),
            "校验不通过",
        ),
    ] {
        let server = wiremock::MockServer::start().await;
        let latest = serde_json::json!({
            "build_number": 54,
            "version": "1.2.6",
            "download_url": format!("{}/agent.jar", server.uri()),
            "checksums": { "sha256": "0".repeat(64) },
        });
        for (route, response) in [
            (
                "/latest",
                wiremock::ResponseTemplate::new(200).set_body_json(latest),
            ),
            ("/agent.jar", response),
        ] {
            wiremock::Mock::given(method("GET"))
                .and(path(route))
                .respond_with(response)
                .mount(&server)
                .await;
        }
        let fx = fixture();
        let petalfall = fx
            .petalfall
            .clone()
            .with_authlib_latest_url(format!("{}/latest", server.uri()));
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut reporter = Reporter {
            events: &tx,
            clock: SessionClock::start().unwrap(),
            log: None,
            other_games: 0,
        };

        let err = petalfall
            .ensure_authlib_agent(&mut reporter)
            .await
            .unwrap_err();
        let LaunchFailed::Failure(failure) = &err else {
            panic!("本地没有旧版时应给出失败码：{err:?}");
        };
        assert_eq!(failure.code, FailureCode::FilesFailed);
        assert!(failure.to_string().contains(reason), "{failure}");

        let dir = crate::authlib::agent_dir(&fx.root);
        std::fs::create_dir_all(&dir).unwrap();
        let old = crate::authlib::agent_jar(&dir, 53);
        std::fs::write(&old, b"agent 53").unwrap();
        // 同一构建号的坏文件不算退路。
        let broken = crate::authlib::agent_jar(&dir, 54);
        std::fs::write(&broken, b"damaged").unwrap();

        let agent = petalfall.ensure_authlib_agent(&mut reporter).await.unwrap();

        assert_eq!(agent, old);
        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        let warnings = warn_lines(&events);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        let text = &warnings[0].1;
        assert!(
            text.contains("1.2.6") && text.contains(reason) && text.ends_with("沿用本地版本"),
            "{text}"
        );
    }
}

#[test]
fn instance_jvm_args_keep_quoted_values_in_one_argument() {
    let settings = InstanceLaunchSettings::from_settings(VersionSettings {
        jvm_args: r#"-javaagent:"C:\Program Files\agent\agent.jar" -Dfoo="a b" -Dempty="" -Xss4m"#
            .into(),
        ..VersionSettings::default()
    });
    assert_eq!(
        settings.jvm_args,
        vec![
            r"-javaagent:C:\Program Files\agent\agent.jar".to_owned(),
            "-Dfoo=a b".to_owned(),
            "-Dempty=".to_owned(),
            "-Xss4m".to_owned(),
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stages_advance_monotonically_to_running_and_crash_is_recorded() {
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 17, true);
    let java = fake_java(&fx.root, 17, 3);

    let (result, events) = launch(&fx.petalfall, java.clone()).await;
    let run = match result {
        Ok(run) => run,
        Err(err) => panic!("启动应成功：{err:?}"),
    };
    assert_eq!(stage_indices(&events), vec![0, 1, 2, 3, 4, 5, 6, 7, 8]);
    // 没有要下载的文件时，阶段 4 推一份全零进度后立刻进入阶段 5。
    let download_at = events
        .iter()
        .position(
            |e| matches!(e, LaunchEvent::Download(p) if p.total == 0 && p.total_bytes == Some(0)),
        )
        .expect("阶段 4 应推一份进度");
    let stage = |index: u8| {
        events
            .iter()
            .position(|e| matches!(e, LaunchEvent::Stage(s) if s.index() == index))
            .unwrap()
    };
    assert!(stage(4) < download_at && download_at < stage(5));
    assert!(run.pid().is_some());

    let finished = run.finish().await;
    assert!(finished.problems.is_empty(), "{:?}", finished.problems);
    let exit = finished.exit;
    assert_eq!(exit.version_id, VERSION);
    assert_eq!(exit.exit_code, Some(3));
    assert!(exit.crashed);
    assert!(!exit.killed);

    let crash = fx
        .petalfall
        .last_crash(VERSION)
        .await
        .unwrap()
        .expect("崩溃应落盘");
    assert_eq!(crash.exit_code, Some(3));
    assert_eq!(crash.java.as_ref().map(|j| j.major), Some(17));
    assert_eq!(
        crash.java.as_ref().map(|j| j.path.clone()),
        Some(java.display().to_string())
    );
    assert_eq!(crash.max_memory_mb, Some(4096));
    assert!(crash.log_path.is_some());

    let log = fx
        .petalfall
        .last_launch_log(VERSION)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(log.ended.map(|e| e.outcome), Some(SessionOutcome::Crashed));
    assert!(
        log.lines
            .iter()
            .any(|l| l.source == LogSource::Game && l.text.contains("fake game up")),
        "{:?}",
        log.lines
    );
    // 跑起来过的会话才记游玩。
    assert!(
        fx.petalfall
            .play_summaries()
            .await
            .unwrap()
            .contains_key(VERSION)
    );
}

#[test]
fn launch_warning_codes_keep_their_wire_names() {
    let all = [
        LaunchWarning::GamePath,
        LaunchWarning::OnedriveFolder,
        LaunchWarning::IcloudFolder,
        LaunchWarning::LongPlayerName,
        LaunchWarning::PlayerNameChars,
        LaunchWarning::JvmMemoryUnit,
        LaunchWarning::JvmMinOverMax,
        LaunchWarning::JvmMaxTooLow,
        LaunchWarning::AutoMemoryShort,
        LaunchWarning::ModMissingDependency,
        LaunchWarning::ModDependencyVersion,
        LaunchWarning::ModDuplicate,
    ];
    let json = serde_json::to_value(all).unwrap();
    assert_eq!(
        json,
        serde_json::json!([
            "game_path",
            "onedrive_folder",
            "icloud_folder",
            "long_player_name",
            "player_name_chars",
            "jvm_memory_unit",
            "jvm_min_over_max",
            "jvm_max_too_low",
            "auto_memory_short",
            "mod_missing_dependency",
            "mod_dependency_version",
            "mod_duplicate"
        ])
    );
    let back: Vec<LaunchWarning> = serde_json::from_value(json).unwrap();
    assert_eq!(back, all);
}

/// 带提醒的最小记录，只为看落盘约定本身。
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
struct Noted {
    label: String,
    warnings: Vec<LaunchWarning>,
}

impl RecordsLaunchWarnings for Noted {
    fn launch_warnings(&mut self) -> &mut Vec<LaunchWarning> {
        &mut self.warnings
    }
}

fn noted(warnings: Vec<LaunchWarning>) -> Noted {
    Noted {
        label: "生存服".into(),
        warnings,
    }
}

fn stored_json(record: Noted) -> serde_json::Value {
    serde_json::to_value(WithAddedWarnings::store(record)).unwrap()
}

fn read_back(json: serde_json::Value) -> Noted {
    serde_json::from_value::<WithAddedWarnings<Noted>>(json)
        .unwrap()
        .restore()
}

#[test]
fn warnings_added_after_format_1_are_stored_aside_and_put_back_in_stage_order() {
    let record = noted(vec![
        LaunchWarning::LongPlayerName,
        LaunchWarning::PlayerNameChars,
        LaunchWarning::GamePath,
        LaunchWarning::OnedriveFolder,
        LaunchWarning::JvmMaxTooLow,
    ]);
    let json = stored_json(record.clone());
    assert_eq!(
        json,
        serde_json::json!({
            "label": "生存服",
            "warnings": ["long_player_name", "game_path", "onedrive_folder", "jvm_max_too_low"],
            "added_warnings": ["player_name_chars"],
        })
    );
    assert_eq!(read_back(json), record);

    // 验证账户阶段的提醒排在校验文件阶段之前：只是接在后面的话，崩溃页会把它列到路径提醒之后。
    let record = noted(vec![
        LaunchWarning::PlayerNameChars,
        LaunchWarning::InstanceName,
    ]);
    let json = stored_json(record.clone());
    assert_eq!(json["warnings"], serde_json::json!(["instance_name"]));
    assert_eq!(read_back(json), record);

    let record = noted(vec![LaunchWarning::PlayerNameChars]);
    let json = stored_json(record.clone());
    assert_eq!(json["warnings"], serde_json::json!([]));
    assert_eq!(
        json["added_warnings"],
        serde_json::json!(["player_name_chars"])
    );
    assert_eq!(read_back(json), record);

    // 自动内存的提醒与自定义 JVM 参数的同属生成启动参数阶段，读回时接在它们后面、不越到前面去。
    let record = noted(vec![
        LaunchWarning::OnedriveFolder,
        LaunchWarning::JvmMaxTooLow,
        LaunchWarning::AutoMemoryShort,
    ]);
    let json = stored_json(record.clone());
    assert_eq!(
        json["warnings"],
        serde_json::json!(["onedrive_folder", "jvm_max_too_low"])
    );
    assert_eq!(
        json["added_warnings"],
        serde_json::json!(["auto_memory_short"])
    );
    assert_eq!(read_back(json), record);
}

/// 启动按阶段先后记提醒，任一组合存下再读回都与原样相同。
#[test]
fn every_combination_of_warnings_survives_the_round_trip() {
    const LAUNCH_ORDER: [LaunchWarning; 13] = [
        LaunchWarning::LongPlayerName,
        LaunchWarning::PlayerNameChars,
        LaunchWarning::GamePath,
        LaunchWarning::InstanceName,
        LaunchWarning::OnedriveFolder,
        LaunchWarning::IcloudFolder,
        LaunchWarning::ModMissingDependency,
        LaunchWarning::ModDependencyVersion,
        LaunchWarning::ModDuplicate,
        LaunchWarning::JvmMemoryUnit,
        LaunchWarning::JvmMinOverMax,
        LaunchWarning::JvmMaxTooLow,
        LaunchWarning::AutoMemoryShort,
    ];
    for mask in 0u32..(1 << LAUNCH_ORDER.len()) {
        let warnings: Vec<LaunchWarning> = LAUNCH_ORDER
            .iter()
            .enumerate()
            .filter(|(bit, _)| mask & (1 << bit) != 0)
            .map(|(_, &warning)| warning)
            .collect();
        let record = noted(warnings);
        let json = stored_json(record.clone());
        let kept: Vec<LaunchWarning> = serde_json::from_value(json["warnings"].clone()).unwrap();
        assert!(
            kept.iter().all(|warning| warning.known_to_format_1()),
            "{mask:#b}：{kept:?}"
        );
        assert_eq!(read_back(json), record, "{mask:#b}");
    }
}

#[test]
fn records_without_added_warnings_keep_the_old_shape() {
    let json = stored_json(noted(vec![LaunchWarning::GamePath]));
    assert_eq!(
        json,
        serde_json::json!({ "label": "生存服", "warnings": ["game_path"] })
    );
    // 旧版本写下的记录没有这个键，照常读入。
    assert_eq!(
        read_back(serde_json::json!({
            "label": "生存服",
            "warnings": ["long_player_name", "jvm_min_over_max"],
        })),
        noted(vec![
            LaunchWarning::LongPlayerName,
            LaunchWarning::JvmMinOverMax
        ])
    );
}

#[test]
fn added_warnings_this_version_does_not_know_are_skipped() {
    let record = read_back(serde_json::json!({
        "label": "生存服",
        "warnings": ["game_path"],
        "added_warnings": ["from_a_newer_petalfall", "player_name_chars"],
    }));
    assert_eq!(
        record,
        noted(vec![
            LaunchWarning::PlayerNameChars,
            LaunchWarning::GamePath
        ])
    );
    // 只容忍认不得的字符串：类型对不上仍按记录读不懂报错。
    let wrong_type = serde_json::from_value::<WithAddedWarnings<Noted>>(serde_json::json!({
        "label": "生存服",
        "warnings": [],
        "added_warnings": [3],
    }));
    let message = wrong_type.err().expect("数字不是提醒").to_string();
    assert!(message.contains("untagged enum AddedWarning"), "{message}");
    let wrong_type = serde_json::from_value::<WithAddedWarnings<Noted>>(serde_json::json!({
        "label": "生存服",
        "warnings": [],
        "added_warnings": "player_name_chars",
    }));
    let message = wrong_type.err().expect("单个字符串不是列表").to_string();
    assert!(message.contains("expected a sequence"), "{message}");
}

#[test]
fn memory_issues_map_to_their_warning_and_log_text() {
    assert_eq!(
        memory_warning(petalfall_launch::JvmMemoryIssue::BadUnit {
            arg: "-Xmx4GB".into()
        }),
        (
            LaunchWarning::JvmMemoryUnit,
            "Java 无法识别自定义 JVM 参数 -Xmx4GB 的写法。内存单位只能是 k、m、g、t，例如 -Xmx4g"
                .to_owned()
        )
    );
    assert_eq!(
        memory_warning(petalfall_launch::JvmMemoryIssue::MinOverMax {
            min_mb: 4096,
            max_mb: 2048
        }),
        (
            LaunchWarning::JvmMinOverMax,
            "自定义 JVM 参数设置的最小内存（4096 MB）大于最大内存（2048 MB），Java 将拒绝启动"
                .to_owned()
        )
    );
    assert_eq!(
        memory_warning(petalfall_launch::JvmMemoryIssue::MaxTooLow { max_mb: 256 }),
        (
            LaunchWarning::JvmMaxTooLow,
            "最大内存只有 256 MB，低于 512 MB，游戏很可能无法进入主界面".to_owned()
        )
    );
}

/// 自定义 -Xmx 排在内存设置之后，这一局真正的上限是它：诊断要解释内存耗尽，记内存设置就是在说一个没用上的数。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn crash_report_records_the_max_heap_that_actually_applied() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    let config = PetalfallConfig {
        memory: MemorySettings {
            auto: false,
            ..MemorySettings::default()
        },
        ..PetalfallConfig::default()
    };
    let petalfall = Petalfall::for_test(config, root.clone(), root.join(".minecraft"));
    install_version(&root.join(".minecraft"), 17, true);
    petalfall_instance::VersionSettingsStore::for_version_dir(
        &root.join(".minecraft").join(VERSIONS_DIR).join(VERSION),
    )
    .save(&VersionSettings {
        jvm_args: "-Xmx64M".into(),
        ..VersionSettings::default()
    })
    .await
    .unwrap();
    let java = complete_fake_java(&root, 17, 3);

    let (result, _) = launch(&petalfall, java).await;
    let run = match result {
        Ok(run) => run,
        Err(err) => panic!("过小的 -Xmx 只提醒，不阻断启动：{err:?}"),
    };
    assert!(run.finish().await.exit.crashed);
    let crash = petalfall
        .last_crash(VERSION)
        .await
        .unwrap()
        .expect("崩溃应落盘");
    assert_eq!(crash.max_memory_mb, Some(64));
    let log = petalfall.last_launch_log(VERSION).await.unwrap().unwrap();
    assert!(
        log.lines.iter().any(|l| l.text.contains("最大内存 64 MB")),
        "{:?}",
        log.lines
    );
}

/// 自动内存生效时启动日志写明来由，32 位 Java 封顶并提醒换 64 位，启动提醒里也记一条；自定义 -Xmx 盖过它时
/// 不再说自动给了多少，也不记这条提醒。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auto_memory_is_explained_in_the_launch_log_only_when_it_applies() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    let petalfall = Petalfall::for_test(
        PetalfallConfig::default(),
        root.clone(),
        root.join(".minecraft"),
    );
    install_version(&root.join(".minecraft"), 17, true);
    let java = complete_fake_java(&root, 17, 0);
    let script = std::fs::read_to_string(&java).unwrap();
    std::fs::write(&java, script.replace("64-Bit Server VM", "Client VM")).unwrap();
    let texts = |log: crate::crashdiag::LaunchLog| -> Vec<String> {
        log.lines.into_iter().map(|l| l.text).collect()
    };

    let (result, _) = launch(&petalfall, java.clone()).await;
    let run = result.expect("32 位 Java 照常启动");
    // 日志里的那句之外，启动提醒里也记一条，崩溃页的卡片才看得到。
    assert_eq!(run.info().warnings, vec![LaunchWarning::AutoMemoryShort]);
    run.finish().await;
    let system = crate::memory::read_system_memory().await.unwrap();
    let vanilla = petalfall_launch::MemoryProfile {
        loader: petalfall_launch::LoaderClass::Vanilla,
        enabled_mods: 0,
        modpack_recommended_mb: None,
        distant_horizons: false,
    };
    let estimate = estimate_memory(&vanilla, system, false);
    assert_eq!(estimate.recommended_mb, 1024, "开发机物理内存高于 1 GB");
    let lines = texts(petalfall.last_launch_log(VERSION).await.unwrap().unwrap());
    assert!(
        lines.contains(
            &"自动内存：需要 2560 MB（原版基数 2560 MB），本机上限 1024 MB（32 位 Java），分配 1024 MB"
                .to_owned()
        ),
        "{lines:?}"
    );
    assert!(
        lines.contains(
            &"32 位 Java 最多分配 1024 MB，此实例估计需要 2560 MB，改用 64 位 Java 才能满足"
                .to_owned()
        ),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.contains("最大内存 1024 MB")),
        "{lines:?}"
    );

    petalfall_instance::VersionSettingsStore::for_version_dir(
        &root.join(".minecraft").join(VERSIONS_DIR).join(VERSION),
    )
    .save(&VersionSettings {
        jvm_args: "-Xmx2G".into(),
        ..VersionSettings::default()
    })
    .await
    .unwrap();
    let (result, _) = launch(&petalfall, java).await;
    let run = result.expect("自定义 -Xmx 照常启动");
    assert_eq!(run.info().warnings, Vec::<LaunchWarning>::new());
    run.finish().await;
    let lines = texts(petalfall.last_launch_log(VERSION).await.unwrap().unwrap());
    assert!(
        !lines
            .iter()
            .any(|l| l.starts_with("自动内存") || l.starts_with("32 位 Java")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.contains("最大内存 2048 MB")),
        "{lines:?}"
    );
}

/// 在某个阶段里推出的启动器提醒，按出现先后。
fn warns_in_stage(events: &[LaunchEvent], index: u8) -> Vec<String> {
    let mut stage = None;
    let mut warns = Vec::new();
    for event in events {
        match event {
            LaunchEvent::Stage(s) => stage = Some(s.index()),
            LaunchEvent::Log {
                level: LauncherLevel::Warn,
                text,
                ..
            } if stage == Some(index) => warns.push(text.clone()),
            _ => {}
        }
    }
    warns
}

/// 有别的局在跑时，这一局与它们的最大内存合计超过物理内存四分之三，就在生成启动参数阶段多一条提醒，手动与
/// 自动内存都判；没有别的局时一条都不多。这条只进启动日志，不记启动提醒。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn combined_heap_of_running_games_is_warned_while_building_arguments() {
    let total_mb = crate::memory::read_system_memory().await.unwrap().total_mb;
    // 另一局一家就开到整机的物理内存：不论这一局分到多少，合计都过线。
    let crowd = OtherSessions {
        running: vec![OtherSession {
            version_id: "另一局".into(),
            max_heap_mb: total_mb,
            natives_dir: None,
        }],
    };
    let combined = |run: &GameRun| {
        format!(
            "同时运行的 2 个游戏最大内存合计 {} MB，超过本机物理内存 {total_mb} MB 的四分之三，\
             内存紧张时可能卡顿或崩溃。可结束部分游戏或调小内存",
            u64::from(run.max_memory_mb()) + u64::from(total_mb)
        )
    };
    let stage = LaunchStage::BuildArguments.index();

    for auto in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let config = PetalfallConfig {
            memory: MemorySettings {
                auto,
                ..MemorySettings::default()
            },
            ..PetalfallConfig::default()
        };
        let petalfall = Petalfall::for_test(config, root.clone(), root.join(".minecraft"));
        install_version(&root.join(".minecraft"), 17, true);
        let java = complete_fake_java(&root, 17, 0);

        let (result, events) = launch(&petalfall, java.clone()).await;
        let run = result.expect("照常启动");
        let alone = warns_in_stage(&events, stage);
        let alone_warnings = run.info().warnings.clone();
        run.finish().await;

        let (result, events) = launch_request(
            &petalfall,
            LaunchRequest {
                others: crowd.clone(),
                ..request()
            },
            java,
        )
        .await;
        let run = result.expect("合计过线只提醒，不阻断启动");
        let expected = combined(&run);
        let crowded = warns_in_stage(&events, stage);
        assert_eq!(run.info().warnings, alone_warnings, "auto={auto}");
        run.finish().await;
        if auto {
            // 自动内存另有一句「此刻空闲不够」，有没有随这一刻的空闲内存而变：只核对合计这一句。
            let combined_lines =
                |warns: &[String]| warns.iter().filter(|t| t.starts_with("同时运行的")).count();
            assert_eq!(combined_lines(&alone), 0, "{alone:?}");
            assert_eq!(
                crowded.iter().filter(|t| **t == expected).count(),
                1,
                "{crowded:?}"
            );
            assert_eq!(combined_lines(&crowded), 1, "{crowded:?}");
        } else {
            assert_eq!(alone, Vec::<String>::new());
            assert_eq!(crowded, vec![expected.clone()]);
            let log = petalfall.last_launch_log(VERSION).await.unwrap().unwrap();
            assert!(
                log.lines
                    .iter()
                    .any(|l| l.text == expected && l.level == Some(LauncherLevel::Warn)),
                "{:?}",
                log.lines
            );
        }
    }
}

/// 调用方给出的隔离结果照用：这一局的工作目录是给的那个，不是按实例设置再解析出的那个。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn working_dir_resolved_by_the_caller_is_used_as_given() {
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 17, true);
    let java = fake_java(&fx.root, 17, 0);
    let given = fx.root.join("given-working-dir");
    let own = fx.petalfall.resolve_working_dir(VERSION).await.unwrap();
    assert_ne!(own.working_dir, given);

    let (result, _) = launch_request(
        &fx.petalfall,
        LaunchRequest {
            resolved_isolation: Some(ResolvedIsolation {
                isolated: true,
                working_dir: given.clone(),
                forced_by_local_data: false,
            }),
            ..request()
        },
        java,
    )
    .await;
    let run = result.expect("照常启动");
    assert_eq!(run.working_dir(), given);
    assert!(given.is_dir());
    run.finish().await;
}

/// 旧版本 JSON 装出来的加载器实例：启动用的是换过的库，旧库不在本地也不去补，类路径里只有新的那份；启动日志
/// 写明换了什么，磁盘上的版本 JSON 不动。命令行照所选的 Java 带上 Base64 漏洞的缓解参数。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_loader_instance_launches_with_the_replaced_libraries() {
    const BASE: &str = "26.1.2";
    const LOADER: &str = "fabric-loader-0.19.3-26.1.2";
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    let library = |name: &str, path: &str| {
        serde_json::json!({"name": name, "downloads": {"artifact": {
            "path": path, "sha1": "0", "size": 1, "url": format!("https://libraries.minecraft.net/{path}")
        }}})
    };
    let base = serde_json::json!({
        "id": BASE, "type": "release", "mainClass": "net.minecraft.client.main.Main",
        "javaVersion": {"component": "java-runtime-epsilon", "majorVersion": 25},
        // install_json 放的客户端 jar 是 3 个字节，启动前只比大小。
        "downloads": {"client": {
            "sha1": "4e618f09a0c649dde3fdf829df443ce0b8831e65", "size": 3,
            "url": "https://piston-data.mojang.com/v1/objects/4e618f09a0c649dde3fdf829df443ce0b8831e65/client.jar"
        }},
        "arguments": {
            "game": ["--username", "${auth_player_name}"],
            "jvm": ["-Djava.library.path=${natives_directory}/java", "-cp", "${classpath}"]
        },
        "libraries": [
            library("org.lwjgl:lwjgl-freetype:3.4.1", "org/lwjgl/lwjgl-freetype/3.4.1/lwjgl-freetype-3.4.1.jar"),
            library("org.lwjgl:lwjgl-freetype:3.4.1:natives-windows", "org/lwjgl/lwjgl-freetype/3.4.1/lwjgl-freetype-3.4.1-natives-windows.jar"),
            library("org.lwjgl:lwjgl:3.4.1", "org/lwjgl/lwjgl/3.4.1/lwjgl-3.4.1.jar")
        ]
    })
    .to_string();
    install_json(&mc, BASE, &base);
    install_json(
        &mc,
        LOADER,
        &format!(
            r#"{{"id":"{LOADER}","inheritsFrom":"{BASE}","mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient"}}"#
        ),
    );
    // 只放换上的那几个 jar：启动前只比大小，内容不必是真的。
    let chain = read_version_chain(&mc, LOADER)
        .await
        .unwrap_or_else(|err| panic!("{err}"));
    let tasks = petalfall_install::plan::library_tasks(
        &chain.merged,
        fx.petalfall.runtime(),
        &fx.petalfall.layout(),
    )
    .unwrap();
    for task in &tasks {
        std::fs::create_dir_all(task.dest.parent().unwrap()).unwrap();
        let jar = std::fs::File::create(&task.dest).unwrap();
        jar.set_len(task.size.unwrap()).unwrap();
    }
    let java = fx.root.join("java.cmd");
    std::fs::write(
        &java,
        "@echo off\r\n\
         if \"%~1\"==\"-version\" goto version\r\n\
         echo %*>\"%~dp0args.txt\"\r\n\
         exit /b 0\r\n\
         :version\r\n\
         >&2 echo openjdk version \"25.0.1\" 2025-10-21\r\n\
         >&2 echo OpenJDK 64-Bit Server VM (build 25.0.1+8, mixed mode)\r\n\
         exit /b 0\r\n",
    )
    .unwrap();

    let (result, events) = launch_request(
        &fx.petalfall,
        LaunchRequest {
            version_id: LOADER.to_owned(),
            ..request()
        },
        java,
    )
    .await;
    let run = match result {
        Ok(run) => run,
        Err(err) => panic!("启动应成功：{err:?}"),
    };
    run.finish().await;

    let args = std::fs::read_to_string(fx.root.join("args.txt")).unwrap();
    let mut jars: Vec<&str> = args
        .split([';', ' ', '\\', '"'])
        .filter(|part| part.starts_with("lwjgl") && part.ends_with(".jar"))
        .collect();
    jars.sort_unstable();
    assert_eq!(
        jars,
        vec![
            "lwjgl-3.4.1-unsafe.jar",
            "lwjgl-freetype-3.4.1-mojang-2.15.0.3-natives-windows.jar",
            "lwjgl-freetype-3.4.1-mojang-2.15.0.3.jar",
        ],
        "{args}"
    );
    assert!(
        args.contains("-XX:+UnlockDiagnosticVMOptions -XX:-UseBASE64Intrinsics"),
        "{args}"
    );
    assert!(
        launcher_lines(&events).contains(
            &"使用 Mojang 修正过的游戏库：\
              org.lwjgl:lwjgl-freetype:3.4.1 换成 org.lwjgl:lwjgl-freetype:3.4.1-mojang-2.15.0.3；\
              org.lwjgl:lwjgl:3.4.1 换成 org.lwjgl:lwjgl:3.4.1:unsafe"
                .to_owned()
        ),
        "{:?}",
        launcher_lines(&events)
    );
    let on_disk = mc
        .join(VERSIONS_DIR)
        .join(BASE)
        .join(format!("{BASE}.json"));
    assert_eq!(std::fs::read_to_string(on_disk).unwrap(), base);
}

const NATIVE_JAR: &str = "org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-windows.jar";

/// 装一个带一个 native jar 的原版：jar 与客户端 jar 已在本地，版本 JSON 给 native jar 声明 `sha1`（natives
/// 戳记按它认 jar，换掉它就要重新解压）。
fn install_native_version(mc: &Path, sha1: &str) {
    use std::io::Write;
    let jar = mc.join("libraries").join(NATIVE_JAR);
    if !jar.exists() {
        std::fs::create_dir_all(jar.parent().unwrap()).unwrap();
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&jar).unwrap());
        zip.start_file("lwjgl.dll", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"fake-dll-bytes").unwrap();
        zip.finish().unwrap();
    }
    let size = std::fs::metadata(&jar).unwrap().len();
    install_json(
        mc,
        VERSION,
        &format!(
            r#"{{"id":"{VERSION}","type":"release","mainClass":"net.minecraft.client.main.Main","javaVersion":{{"component":"java-runtime-gamma","majorVersion":17}},"libraries":[{{"name":"org.lwjgl:lwjgl:3.3.3:natives-windows","downloads":{{"artifact":{{"path":"{NATIVE_JAR}","sha1":"{sha1}","size":{size},"url":"https://libraries.minecraft.net/{NATIVE_JAR}"}}}}}}]}}"#
        ),
    );
}

/// 目录里每个文件的内容与修改时间。
fn natives_state(dir: &Path) -> Vec<(PathBuf, Vec<u8>, std::time::SystemTime)> {
    let mut state: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
            (path.clone(), std::fs::read(&path).unwrap(), modified)
        })
        .collect();
    state.sort();
    state
}

/// 共用 natives 目录的另一局在跑：要重新解压时报 natives_in_use，指名那一局与目录，停在解压本地库阶段，目录里
/// 一个文件都没动；戳记对得上时照常启动，同样不重写。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn natives_held_by_another_game_are_checked_but_never_rewritten() {
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_native_version(&mc, "aaa");
    let java = fake_java(&fx.root, 17, 0);
    let natives = mc
        .join(VERSIONS_DIR)
        .join(VERSION)
        .join(format!("{VERSION}-natives"));
    let held = || OtherSessions {
        running: vec![OtherSession {
            version_id: "共用基底".into(),
            max_heap_mb: 1024,
            natives_dir: Some(natives.clone()),
        }],
    };

    let (result, _) = launch(&fx.petalfall, java.clone()).await;
    result.expect("没有别的局时照常解压并启动").finish().await;
    let extracted = natives_state(&natives);
    assert_eq!(extracted.len(), 2, "dll 与戳记：{extracted:?}");

    install_native_version(&mc, "bbb");
    let (result, events) = launch_request(
        &fx.petalfall,
        LaunchRequest {
            others: held(),
            ..request()
        },
        java.clone(),
    )
    .await;
    let failure = expect_failure(result);
    assert_eq!(failure.code, FailureCode::NativesInUse);
    assert_eq!(
        failure.params.get("instance"),
        Some(&Value::from("共用基底"))
    );
    assert_eq!(
        failure.params.get("dir"),
        Some(&Value::from(natives.display().to_string()))
    );
    assert_eq!(stage_indices(&events), vec![0, 1, 2, 3, 4, 5]);
    assert_eq!(natives_state(&natives), extracted);

    install_native_version(&mc, "aaa");
    let (result, _) = launch_request(
        &fx.petalfall,
        LaunchRequest {
            others: held(),
            ..request()
        },
        java,
    )
    .await;
    result.expect("戳记对得上时照常启动").finish().await;
    assert_eq!(natives_state(&natives), extracted);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sync_folder_and_bad_jvm_memory_are_warned_in_their_stages() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("OneDrive").join("games");
    std::fs::create_dir_all(&root).unwrap();
    let config = PetalfallConfig {
        memory: MemorySettings {
            auto: false,
            ..MemorySettings::default()
        },
        ..PetalfallConfig::default()
    };
    let petalfall = Petalfall::for_test(config, root.clone(), root.join(".minecraft"));
    install_version(&root.join(".minecraft"), 17, true);
    petalfall_instance::VersionSettingsStore::for_version_dir(
        &root.join(".minecraft").join(VERSIONS_DIR).join(VERSION),
    )
    .save(&VersionSettings {
        jvm_args: "-XX:+UseG1GC -Xmx4GB".into(),
        ..VersionSettings::default()
    })
    .await
    .unwrap();
    let java = complete_fake_java(&root, 17, 3);

    let (result, events) = launch(&petalfall, java).await;
    let run = match result {
        Ok(run) => run,
        Err(err) => panic!("提醒不阻断启动：{err:?}"),
    };
    // 每条提醒记下它出现在哪个阶段。
    let mut stage = None;
    let mut warns = Vec::new();
    for event in &events {
        match event {
            LaunchEvent::Stage(s) => stage = Some(s.index()),
            LaunchEvent::Log {
                level: LauncherLevel::Warn,
                text,
                ..
            } => warns.push((stage, text.clone())),
            _ => {}
        }
    }
    assert_eq!(warns.len(), 2, "{warns:?}");
    assert_eq!(warns[0].0, Some(2));
    assert!(
        warns[0]
            .1
            .starts_with("游戏目录位于 OneDrive 同步的文件夹中（")
            && warns[0].1.ends_with("建议更换为 OneDrive 之外的游戏目录"),
        "{}",
        warns[0].1
    );
    assert_eq!(
        warns[1],
        (
            Some(6),
            "Java 无法识别自定义 JVM 参数 -Xmx4GB 的写法。内存单位只能是 k、m、g、t，例如 -Xmx4g"
                .to_owned()
        )
    );

    let finished = run.finish().await;
    assert!(finished.problems.is_empty(), "{:?}", finished.problems);
    let crash = petalfall
        .last_crash(VERSION)
        .await
        .unwrap()
        .expect("崩溃应落盘");
    assert_eq!(
        crash.warnings,
        vec![LaunchWarning::OnedriveFolder, LaunchWarning::JvmMemoryUnit]
    );
}

/// 一个 Fabric Mod jar 的字节：`descriptor` 是它的 fabric.mod.json，`nested` 按（条目路径, 字节）放进 jar。
fn fabric_mod(descriptor: Value, nested: &[(&str, Vec<u8>)]) -> Vec<u8> {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    zip.start_file("fabric.mod.json", options).unwrap();
    zip.write_all(descriptor.to_string().as_bytes()).unwrap();
    for (path, bytes) in nested {
        zip.start_file(*path, options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// 实例按自己的隔离设置算出的启动器目录（mods 目录与元数据缓存的落点），mods 目录已建好。
async fn mod_dirs_of(petalfall: &Petalfall, id: &str) -> InstanceDirs {
    let version = petalfall.instance_version(id).await.unwrap();
    let dirs = petalfall.instance_dirs(&version).await.unwrap();
    std::fs::create_dir_all(&dirs.mods_dir).unwrap();
    dirs
}

/// 每条警告级的启动器日志和它所在的阶段下标。
fn warn_lines(events: &[LaunchEvent]) -> Vec<(Option<u8>, String)> {
    let mut stage = None;
    let mut warns = Vec::new();
    for event in events {
        match event {
            LaunchEvent::Stage(s) => stage = Some(s.index()),
            LaunchEvent::Log {
                level: LauncherLevel::Warn,
                text,
                ..
            } => warns.push((stage, text.clone())),
            _ => {}
        }
    }
    warns
}

/// 模组实例的缺前置、前置停用、版本不符、重复都在校验游戏文件阶段逐条写进启动日志，每种问题只记一条
/// 启动提醒，游戏照常启动。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mod_dependency_problems_are_warned_without_blocking_the_launch() {
    let fx = fixture();
    install_json(
        &fx.root.join(".minecraft"),
        "modded",
        &fabric_json("modded"),
    );
    let mods = mod_dirs_of(&fx.petalfall, "modded").await.mods_dir;
    let put = |file: &str, descriptor: Value| {
        std::fs::write(mods.join(file), fabric_mod(descriptor, &[])).unwrap();
    };
    put(
        "a.jar",
        serde_json::json!({"id": "a", "version": "1.0.0", "depends": {"cloth-config": "*", "minecraft": "1.21"}}),
    );
    put(
        "b.jar",
        serde_json::json!({"id": "b", "version": "1.0.0", "depends": {"sodium": "*"}}),
    );
    put(
        "sodium.jar.disabled",
        serde_json::json!({"id": "sodium", "version": "0.5.8"}),
    );
    put(
        "c.jar",
        serde_json::json!({"id": "c", "version": "1.0.0", "depends": {"cloth-config": "*", "lib": ">=2.0"}}),
    );
    put(
        "lib.jar",
        serde_json::json!({"id": "lib", "version": "1.5.0"}),
    );
    put(
        "lithium-a.jar",
        serde_json::json!({"id": "lithium", "version": "0.11.2"}),
    );
    put(
        "lithium-b.jar",
        serde_json::json!({"id": "lithium", "version": "0.11.3"}),
    );
    let request = LaunchRequest {
        version_id: "modded".to_owned(),
        ..request()
    };

    let (result, events) =
        launch_request(&fx.petalfall, request, complete_fake_java(&fx.root, 17, 0)).await;

    let run = match result {
        Ok(run) => run,
        Err(err) => panic!("依赖问题不阻断启动：{err:?}"),
    };
    assert_eq!(
        run.info().warnings,
        vec![
            LaunchWarning::ModMissingDependency,
            LaunchWarning::ModDependencyVersion,
            LaunchWarning::ModDuplicate,
        ]
    );
    run.finish().await;
    let warn = |text: &str| (Some(LaunchStage::VerifyFiles.index()), text.to_owned());
    assert_eq!(
        warn_lines(&events),
        vec![
            warn("缺少前置 cloth-config：a.jar、c.jar 需要它，当前未安装"),
            warn("前置 sodium 已停用（sodium.jar.disabled），b.jar 需要它"),
            warn("c.jar 需要 lib >=2.0，已安装的 lib.jar 版本为 1.5.0"),
            warn("lithium 有 2 个已启用的文件：lithium-a.jar、lithium-b.jar"),
        ]
    );
}

/// fabric-api 的内嵌子模块与它 provides 的 id 都算已提供，平台 id 不算前置：齐全时不写日志、不记提醒。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn satisfied_mod_dependencies_add_no_warning() {
    let fx = fixture();
    install_json(
        &fx.root.join(".minecraft"),
        "modded",
        &fabric_json("modded"),
    );
    let mods = mod_dirs_of(&fx.petalfall, "modded").await.mods_dir;
    let base = fabric_mod(
        serde_json::json!({"id": "fabric-api-base", "version": "0.4.31"}),
        &[],
    );
    std::fs::write(
        mods.join("fabric-api.jar"),
        fabric_mod(
            serde_json::json!({
                "id": "fabric-api",
                "version": "0.92.2",
                "provides": ["fabric"],
                "jars": [{"file": "META-INF/jars/fabric-api-base.jar"}],
            }),
            &[("META-INF/jars/fabric-api-base.jar", base)],
        ),
    )
    .unwrap();
    std::fs::write(
        mods.join("x.jar"),
        fabric_mod(
            serde_json::json!({
                "id": "x",
                "version": "1.0.0",
                "depends": {
                    "fabric-api-base": "*",
                    "fabric": ">=0.90.0",
                    "fabricloader": ">=0.15.0",
                    "minecraft": "1.21",
                    "java": ">=17",
                },
            }),
            &[],
        ),
    )
    .unwrap();
    let request = LaunchRequest {
        version_id: "modded".to_owned(),
        ..request()
    };

    let (result, events) =
        launch_request(&fx.petalfall, request, complete_fake_java(&fx.root, 17, 0)).await;

    let run = result.expect("依赖齐全的模组实例应启动成功");
    assert_eq!(run.info().warnings, Vec::<LaunchWarning>::new());
    run.finish().await;
    assert_eq!(warn_lines(&events), Vec::new());
}

/// 原版实例的游戏不读 mods 目录：里面的 Mod 缺前置也不提醒，目录根本不扫（元数据缓存没有写出）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_vanilla_instance_does_not_scan_its_mods_dir() {
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 17, true);
    let dirs = mod_dirs_of(&fx.petalfall, VERSION).await;
    std::fs::write(
        dirs.mods_dir.join("a.jar"),
        fabric_mod(
            serde_json::json!({"id": "a", "version": "1.0.0", "depends": {"cloth-config": "*"}}),
            &[],
        ),
    )
    .unwrap();

    let (result, events) = launch(&fx.petalfall, complete_fake_java(&fx.root, 17, 0)).await;

    let run = result.expect("原版实例应启动成功");
    assert_eq!(run.info().warnings, Vec::<LaunchWarning>::new());
    assert!(
        !dirs.metadata_cache.exists(),
        "原版实例不应扫 mods 目录：{}",
        dirs.metadata_cache.display()
    );
    run.finish().await;
    assert_eq!(warn_lines(&events), Vec::new());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failure_before_running_records_no_playtime() {
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 17, false);
    let java = fake_java(&fx.root, 17, 0);

    let (result, events) = launch(&fx.petalfall, java).await;
    let failure = expect_failure(result);
    assert_eq!(failure.code, FailureCode::FilesFailed);
    assert_eq!(failure.params.get("count"), Some(&Value::from(1)));
    // 停在阶段 2（校验游戏文件），不会走到后面的阶段。
    assert_eq!(stage_indices(&events), vec![0, 1, 2]);
    assert!(fx.petalfall.play_summaries().await.unwrap().is_empty());
    assert!(!fx.root.join(crate::playtime::PLAYTIME_FILE).exists());
    let log = fx
        .petalfall
        .last_launch_log(VERSION)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(log.ended.map(|e| e.outcome), Some(SessionOutcome::Failed));
    assert_eq!(fx.petalfall.last_crash(VERSION).await.unwrap(), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancellation_before_spawn_starts_nothing() {
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 17, true);
    let java = fake_java(&fx.root, 17, 0);
    let token = CancellationToken::new();
    token.cancel();
    let petalfall = fx.petalfall.clone().with_cancel(token);

    let (result, events) = launch(&petalfall, java).await;
    match result {
        Err(err) => assert!(err.is_cancelled(), "{err:?}"),
        Ok(_) => panic!("取消后不应拉起进程"),
    }
    assert_eq!(stage_indices(&events), vec![0, 1, 2, 3, 4, 5, 6, 7]);
    let log = fx
        .petalfall
        .last_launch_log(VERSION)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        log.ended.map(|e| e.outcome),
        Some(SessionOutcome::Cancelled)
    );
    assert!(fx.petalfall.play_summaries().await.unwrap().is_empty());
}

/// 冒充 java 的批处理，当作游戏时把环境变量 PF_HOOK_VAR 打成一行日志后正常退出。
fn env_echo_java(dir: &Path) -> PathBuf {
    let path = dir.join("env-echo-java.cmd");
    std::fs::write(
        &path,
        "@echo off\r\n\
         if \"%~1\"==\"-version\" goto version\r\n\
         echo [12:00:00] [main/INFO]: var=%PF_HOOK_VAR%\r\n\
         exit /b 0\r\n\
         :version\r\n\
         >&2 echo openjdk version \"17.0.8\" 2023-07-18\r\n\
         exit /b 0\r\n",
    )
    .unwrap();
    path
}

async fn save_hooks(fx: &Fixture, hooks: &petalfall_instance::LaunchHooks) {
    let dir = fx.root.join(".minecraft").join(VERSIONS_DIR).join(VERSION);
    LaunchHooksStore::for_version_dir(&dir)
        .save(hooks)
        .await
        .unwrap();
}

fn launcher_texts(log: &crate::crashdiag::LaunchLog) -> Vec<&str> {
    log.lines
        .iter()
        .filter(|l| l.source == LogSource::Launcher)
        .map(|l| l.text.as_str())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hooks_run_around_the_game_and_env_vars_reach_only_the_game() {
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 17, true);
    let java = env_echo_java(&fx.root);
    save_hooks(
        &fx,
        &petalfall_instance::LaunchHooks {
            pre_launch: Some("echo before $INST_ID& echo %INST_JAVA%".into()),
            wait_pre_launch: true,
            post_exit: Some("echo after %INST_NAME%".into()),
            env: vec![petalfall_instance::EnvVar {
                name: "PF_HOOK_VAR".into(),
                value: "secret-value".into(),
            }],
        },
    )
    .await;

    let (result, events) = launch(&fx.petalfall, java.clone()).await;
    let run = result.unwrap_or_else(|err| panic!("启动应成功：{err:?}"));
    assert_eq!(stage_indices(&events), vec![0, 1, 2, 3, 4, 5, 6, 7, 8]);
    let finished = run.finish().await;
    assert!(finished.problems.is_empty(), "{:?}", finished.problems);
    assert!(!finished.exit.crashed);

    let log = fx
        .petalfall
        .last_launch_log(VERSION)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(log.ended.map(|e| e.outcome), Some(SessionOutcome::Exited));
    let launcher = launcher_texts(&log);
    let java_line = format!("[启动前命令] {}", java.display());
    for expected in [
        "执行启动前命令，执行完再继续启动",
        "[启动前命令] before 1.20.1",
        java_line.as_str(),
        "启动前命令执行完毕",
        "传给游戏的环境变量：PF_HOOK_VAR",
        "执行退出后命令",
        "[退出后命令] after 1.20.1",
        "退出后命令执行完毕",
    ] {
        assert!(launcher.contains(&expected), "缺 {expected}：{launcher:?}");
    }
    // 输出在会话日志里的先后：启动前命令在游戏之前，退出后命令在游戏之后
    let at = |text: &str| log.lines.iter().position(|l| l.text == text).unwrap();
    assert!(at("启动前命令执行完毕") < at("[12:00:00] [main/INFO]: var=secret-value"));
    assert!(at("[12:00:00] [main/INFO]: var=secret-value") < at("执行退出后命令"));
    // 变量的值只在游戏自己的输出里出现，落樱写的行只有名字
    assert!(launcher.iter().all(|line| !line.contains("secret-value")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failing_pre_launch_command_stops_the_launch_until_skipped_once() {
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 17, true);
    let java = fake_java(&fx.root, 17, 0);
    save_hooks(
        &fx,
        &petalfall_instance::LaunchHooks {
            pre_launch: Some("echo sync failed& exit /b 7".into()),
            ..Default::default()
        },
    )
    .await;

    let (result, events) = launch(&fx.petalfall, java.clone()).await;
    let failure = expect_failure(result);
    assert_eq!(failure.code, FailureCode::PreLaunchFailed);
    assert_eq!(failure.params.get("exit_code"), Some(&Value::from(7)));
    assert_eq!(stage_indices(&events), vec![0, 1, 2]);
    let log = fx
        .petalfall
        .last_launch_log(VERSION)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(log.ended.map(|e| e.outcome), Some(SessionOutcome::Failed));
    assert!(launcher_texts(&log).contains(&"[启动前命令] sync failed"));

    let skipped = LaunchRequest {
        skip_pre_launch: true,
        ..request()
    };
    let (result, _) = launch_request(&fx.petalfall, skipped, java).await;
    let run = result.unwrap_or_else(|err| panic!("跳过后应能启动：{err:?}"));
    run.finish().await;
    let log = fx
        .petalfall
        .last_launch_log(VERSION)
        .await
        .unwrap()
        .unwrap();
    let launcher = launcher_texts(&log);
    assert!(launcher.contains(&"本次启动跳过启动前命令"), "{launcher:?}");
    assert!(!launcher.contains(&"[启动前命令] sync failed"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_background_pre_launch_command_does_not_hold_the_launch() {
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 17, true);
    let java = fake_java(&fx.root, 17, 0);
    save_hooks(
        &fx,
        &petalfall_instance::LaunchHooks {
            pre_launch: Some("ping -n 30 127.0.0.1 >nul& exit /b 9".into()),
            wait_pre_launch: false,
            ..Default::default()
        },
    )
    .await;

    let started = std::time::Instant::now();
    let (result, _) = launch(&fx.petalfall, java).await;
    let run = result.unwrap_or_else(|err| panic!("不等时应照常启动：{err:?}"));
    assert!(started.elapsed() < Duration::from_secs(20));
    run.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_background_pre_launch_command_logs_its_output_once_the_game_is_up() {
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 17, true);
    // 游戏多跑两秒：后台命令在拉起游戏之前就结束了，它的输出与结局要等游戏起来后才写进会话日志
    let java = fx.root.join("lingering-java.cmd");
    std::fs::write(
        &java,
        "@echo off\r\n\
         if \"%~1\"==\"-version\" goto version\r\n\
         echo [12:00:00] [main/INFO]: fake game up\r\n\
         ping -n 3 127.0.0.1 >nul\r\n\
         exit /b 0\r\n\
         :version\r\n\
         >&2 echo openjdk version \"17.0.8\" 2023-07-18\r\n\
         exit /b 0\r\n",
    )
    .unwrap();
    save_hooks(
        &fx,
        &petalfall_instance::LaunchHooks {
            pre_launch: Some("echo sync failed& exit /b 9".into()),
            wait_pre_launch: false,
            ..Default::default()
        },
    )
    .await;

    let (result, _) = launch(&fx.petalfall, java).await;
    let run = result.unwrap_or_else(|err| panic!("不等时命令失败也照常启动：{err:?}"));
    let finished = run.finish().await;
    assert!(finished.problems.is_empty(), "{:?}", finished.problems);
    let log = fx
        .petalfall
        .last_launch_log(VERSION)
        .await
        .unwrap()
        .unwrap();
    let launcher = launcher_texts(&log);
    for expected in [
        "启动前命令已在后台执行，不等它执行完",
        "[启动前命令] sync failed",
        "启动前命令以退出码 9 结束",
    ] {
        assert!(launcher.contains(&expected), "缺 {expected}：{launcher:?}");
    }
}

/// 不等执行完的启动前命令拉起之后启动失败：命令照样执行完，它的输出与结局改记进启动器日志。用单线程运行时：
/// 跟随它的任务与用例在同一条线程上，装在这条线程上的订阅器才收得到那几行。
#[tokio::test]
async fn a_background_pre_launch_command_is_still_followed_when_the_launch_fails() {
    let captured = Captured::new();
    let _subscriber = captured.install();
    let fx = fixture();
    // 没有客户端 jar、版本 JSON 也没给下载地址：拉起命令之后，校验游戏文件这一步失败
    install_version(&fx.root.join(".minecraft"), 17, false);
    let java = fake_java(&fx.root, 17, 0);
    save_hooks(
        &fx,
        &petalfall_instance::LaunchHooks {
            pre_launch: Some("echo sync failed& exit /b 9".into()),
            wait_pre_launch: false,
            ..Default::default()
        },
    )
    .await;

    let (result, _) = launch(&fx.petalfall, java).await;
    assert_eq!(expect_failure(result).code, FailureCode::FilesFailed);
    tokio::time::timeout(Duration::from_secs(20), async {
        while captured.lines_with("启动前命令以退出码 9 结束").is_empty() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("命令结束后应记下它的退出码");
    assert_eq!(captured.lines_with("[启动前命令] sync failed").len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_while_waiting_for_the_pre_launch_command_ends_it() {
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 17, true);
    let java = fake_java(&fx.root, 17, 0);
    save_hooks(
        &fx,
        &petalfall_instance::LaunchHooks {
            pre_launch: Some("ping -n 30 127.0.0.1 >nul".into()),
            ..Default::default()
        },
    )
    .await;
    let token = CancellationToken::new();
    let petalfall = fx.petalfall.clone().with_cancel(token.clone());
    let cancel = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(800)).await;
        token.cancel();
    });

    let (result, events) = tokio::time::timeout(Duration::from_secs(20), launch(&petalfall, java))
        .await
        .expect("取消后应立刻返回，不等命令执行完");
    cancel.await.unwrap();
    match result {
        Err(err) => assert!(err.is_cancelled(), "{err:?}"),
        Ok(_) => panic!("取消后不应拉起游戏"),
    }
    assert_eq!(stage_indices(&events), vec![0, 1, 2]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_during_the_post_exit_command_ends_the_command() {
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 17, true);
    let java = fake_java(&fx.root, 17, 0);
    // 命令一开始就写下这个标记文件，用例据此知道命令确实已在执行
    let started = fx.root.join("post-exit-started");
    save_hooks(
        &fx,
        &petalfall_instance::LaunchHooks {
            post_exit: Some(format!(
                "echo started>\"{}\"& ping -n 30 127.0.0.1 >nul",
                started.display()
            )),
            ..Default::default()
        },
    )
    .await;

    let (result, _) = launch(&fx.petalfall, java).await;
    let run = result.unwrap_or_else(|err| panic!("启动应成功：{err:?}"));
    let switch = run.kill_switch();
    let finish = tokio::spawn(run.finish());
    // 假游戏一起来就退出，接着执行退出后命令。命令开始之前排着的结束请求按游戏已退出作答，不结束命令，
    // 所以等标记文件出现、命令确实在执行了再发结束请求
    tokio::time::timeout(Duration::from_secs(20), async {
        while !started.exists() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("退出后命令应已开始执行");
    assert!(switch.kill().await.unwrap(), "结束请求应由退出后命令接下");
    let finished = tokio::time::timeout(Duration::from_secs(15), finish)
        .await
        .expect("结束之后收尾应很快做完")
        .unwrap();
    // 游戏是自己正常退出的，结束的只是命令
    assert!(!finished.exit.killed);
    assert!(!finished.exit.crashed);
    let log = fx
        .petalfall
        .last_launch_log(VERSION)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(log.ended.map(|e| e.outcome), Some(SessionOutcome::Exited));
    assert!(launcher_texts(&log).contains(&"退出后命令已结束"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pinned_java_failures_carry_their_parameters() {
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 21, true);

    let missing = fx.root.join("no-such-java.exe");
    let (result, _) = launch(&fx.petalfall, missing.clone()).await;
    let failure = expect_failure(result);
    assert_eq!(failure.code, FailureCode::JavaPinnedMissing);
    assert_eq!(
        failure.params.get("path"),
        Some(&Value::from(missing.display().to_string()))
    );
    assert_eq!(
        failure.params.get("pinned_by"),
        Some(&Value::from("instance"))
    );
    assert!(
        failure.message.starts_with("实例指定的 Java 不可用："),
        "{}",
        failure.message
    );

    let (result, _) = launch(&fx.petalfall, fake_java(&fx.root, 17, 0)).await;
    let failure = expect_failure(result);
    assert_eq!(failure.code, FailureCode::JavaTooOld);
    assert_eq!(failure.params.get("current"), Some(&Value::from(17)));
    assert_eq!(failure.params.get("major"), Some(&Value::from(21)));
    assert_eq!(
        failure.params.get("mc_version"),
        Some(&Value::from(VERSION))
    );
    assert_eq!(
        failure.params.get("pinned_by"),
        Some(&Value::from("instance"))
    );
}

#[tokio::test]
async fn global_default_java_is_used_as_a_pinned_java() {
    let mut fx = fixture();
    install_version(&fx.root.join(".minecraft"), 21, true);
    let old = fake_java(&fx.root, 17, 0);
    fx.petalfall.set_default_java(Some(old.clone()));

    // 实例没有指定 Java：全局固定的 Java 17 被当作指定的 Java，版本不够时报出来，
    // 而不是悄悄换成自动挑选的另一个。
    let (tx, mut rx) = mpsc::unbounded_channel();
    let result = fx.petalfall.launch(request(), &tx).await;
    drop(tx);
    while rx.recv().await.is_some() {}
    let failure = expect_failure(result);
    assert_eq!(failure.code, FailureCode::JavaTooOld);
    assert_eq!(failure.params.get("current"), Some(&Value::from(17)));
    assert_eq!(failure.params.get("major"), Some(&Value::from(21)));
    // 固定在全局：把实例改回自动选择不会有任何变化，界面要据此改指设置里的默认 Java。
    assert_eq!(
        failure.params.get("pinned_by"),
        Some(&Value::from("global"))
    );
    assert_eq!(
        failure.message,
        format!("设置中固定的默认 Java 17 无法运行 Minecraft {VERSION}，至少需要 Java 21")
    );

    let missing = fx.root.join("gone").join("java.exe");
    fx.petalfall.set_default_java(Some(missing.clone()));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let result = fx.petalfall.launch(request(), &tx).await;
    drop(tx);
    while rx.recv().await.is_some() {}
    let failure = expect_failure(result);
    assert_eq!(failure.code, FailureCode::JavaPinnedMissing);
    assert_eq!(
        failure.params.get("path"),
        Some(&Value::from(missing.display().to_string()))
    );
    assert_eq!(
        failure.params.get("pinned_by"),
        Some(&Value::from("global"))
    );
    assert!(
        failure
            .message
            .starts_with("设置中固定的默认 Java 不可用："),
        "{}",
        failure.message
    );
}

fn log_texts(events: &[LaunchEvent], want: LauncherLevel) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            LaunchEvent::Log { level, text, .. } if *level == want => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// 按给定开关、换上替身写入器启动一次，断言启动成功并等游戏退出，返回推出的事件。
async fn launch_preferring_gpu(
    fx: &Fixture,
    store: Arc<crate::gpu::testing::MemoryGpuPreferences>,
    enabled: bool,
    java: PathBuf,
) -> Vec<LaunchEvent> {
    let mut petalfall = fx.petalfall.clone().with_gpu_preference_store(store);
    petalfall.set_prefer_dedicated_gpu(enabled);
    let (result, events) = launch(&petalfall, java).await;
    match result {
        Ok(run) => {
            run.finish().await;
        }
        Err(err) => panic!("启动应成功：{err:?}"),
    }
    assert_eq!(stage_indices(&events), vec![0, 1, 2, 3, 4, 5, 6, 7, 8]);
    events
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gpu_preference_is_left_alone_when_the_switch_is_off() {
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 17, true);
    let java = fake_java(&fx.root, 17, 0);
    let store = Arc::new(crate::gpu::testing::MemoryGpuPreferences::default());

    let events = launch_preferring_gpu(&fx, store.clone(), false, java).await;
    assert!(store.writes().is_empty(), "开关关着不该写显卡偏好");
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, LaunchEvent::Log { text, .. } if text.contains("显卡"))),
        "开关关着不该提到显卡"
    );
}

/// 写的正是这次拉起的那个 java，取值是高性能；已有的别的片段保留。写在拉起进程之前。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gpu_preference_is_written_for_the_launched_java_before_spawn() {
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 17, true);
    let java = fake_java(&fx.root, 17, 0);

    let fresh = Arc::new(crate::gpu::testing::MemoryGpuPreferences::default());
    let events = launch_preferring_gpu(&fx, fresh.clone(), true, java.clone()).await;
    assert_eq!(
        fresh.writes(),
        vec![(java.clone(), "GpuPreference=2;".to_owned())]
    );
    let notice = format!(
        "已在 Windows 图形设置中将 {} 设为使用高性能显卡",
        java.display()
    );
    let notice_at = events
        .iter()
        .position(|e| matches!(e, LaunchEvent::Log { text, .. } if *text == notice))
        .expect("应在启动日志里说明写了显卡偏好");
    let spawn_at = events
        .iter()
        .position(|e| matches!(e, LaunchEvent::Stage(LaunchStage::SpawnProcess)))
        .unwrap();
    assert!(notice_at < spawn_at, "显卡偏好要在拉起进程之前写好");

    let existing = Arc::new(crate::gpu::testing::MemoryGpuPreferences::with_value(
        &java,
        "AppStatus=0;",
    ));
    launch_preferring_gpu(&fx, existing.clone(), true, java.clone()).await;
    assert_eq!(
        existing.writes(),
        vec![(java.clone(), "AppStatus=0;GpuPreference=2;".to_owned())]
    );

    // 已经是高性能：不写也不提示。
    let events = launch_preferring_gpu(&fx, existing.clone(), true, java).await;
    assert_eq!(existing.writes().len(), 1);
    assert!(!log_texts(&events, LauncherLevel::Info).contains(&notice));
}

/// 指定的 Java 缺运行时文件：照常启动，启动日志里提醒一句；补齐之后不再提醒。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn incomplete_pinned_java_warns_but_still_launches() {
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 17, true);
    let home = fx.root.join("half-jdk");
    std::fs::create_dir_all(home.join("bin")).unwrap();
    let java = fake_java(&home.join("bin"), 17, 0);
    let store = Arc::new(crate::gpu::testing::MemoryGpuPreferences::default());
    let reminder = "指定的 Java 缺少 release、lib/modules，可能不完整。启动失败时请更换 Java";

    let events = launch_preferring_gpu(&fx, store.clone(), false, java.clone()).await;
    assert!(
        log_texts(&events, LauncherLevel::Warn).contains(&reminder.to_owned()),
        "{:?}",
        log_texts(&events, LauncherLevel::Warn)
    );

    std::fs::write(home.join("release"), b"JAVA_VERSION=\"17.0.8\"").unwrap();
    std::fs::create_dir_all(home.join("lib")).unwrap();
    std::fs::write(home.join("lib").join("modules"), b"image").unwrap();
    let events = launch_preferring_gpu(&fx, store, false, java).await;
    assert!(
        !log_texts(&events, LauncherLevel::Warn)
            .iter()
            .any(|text| text.contains("可能不完整")),
        "{:?}",
        log_texts(&events, LauncherLevel::Warn)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gpu_preference_failure_warns_and_still_launches() {
    let fx = fixture();
    install_version(&fx.root.join(".minecraft"), 17, true);
    let java = fake_java(&fx.root, 17, 0);
    let store = Arc::new(crate::gpu::testing::MemoryGpuPreferences::failing());

    let events = launch_preferring_gpu(&fx, store.clone(), true, java).await;
    assert!(store.writes().is_empty());
    assert!(
        log_texts(&events, LauncherLevel::Warn).contains(
            &"无法写入显卡偏好（拒绝访问），本次将使用 Windows 默认的显卡启动".to_owned()
        ),
        "{:?}",
        log_texts(&events, LauncherLevel::Warn)
    );
}

#[tokio::test]
async fn unknown_and_broken_versions_fail_before_any_stage() {
    let fx = fixture();
    let java = fake_java(&fx.root, 17, 0);
    let (result, events) = launch(&fx.petalfall, java.clone()).await;
    assert!(
        matches!(&result, Err(LaunchFailed::Core(CoreError::VersionNotInstalled { id })) if id == VERSION),
        "{:?}",
        result.as_ref().err()
    );
    assert!(events.is_empty());

    let dir = fx.root.join(".minecraft").join("versions").join(VERSION);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{VERSION}.json")), "{ not json").unwrap();
    let (result, _) = launch(&fx.petalfall, java).await;
    let failure = expect_failure(result);
    assert_eq!(failure.code, FailureCode::VersionBroken);
    assert!(failure.params.contains_key("reason"));
}

/// 经两个公开入口发起一次启动并收齐事件。不指定 Java：用例先把全局默认 Java 固定好。
async fn launch_entry(
    petalfall: &Petalfall,
    request: LaunchRequest,
    offline_fallback: bool,
) -> (Result<GameRun, LaunchFailed>, Vec<LaunchEvent>) {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let result = if offline_fallback {
        petalfall.launch_offline_fallback(request, &tx).await
    } else {
        petalfall.launch(request, &tx).await
    };
    drop(tx);
    let mut events = Vec::new();
    while let Some(event) = rx.recv().await {
        events.push(event);
    }
    (result, events)
}

fn expect_newer_game_dir(result: Result<GameRun, LaunchFailed>, game_dir: &Path) {
    match result {
        Err(LaunchFailed::Core(CoreError::GameDirDataTooNew {
            path,
            found,
            supported,
            written_by,
        })) => {
            assert_eq!(path, game_dir);
            assert_eq!((found, supported), (3, 2));
            assert_eq!(written_by.as_deref(), Some(NEWER_WRITER));
        }
        Err(other) => panic!("应报游戏目录太新，实际：{other:?}"),
        Ok(_) => panic!("游戏目录比这一版新时不该拉起游戏"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launch_refuses_a_newer_game_dir_before_writing_or_spawning_anything() {
    let mut fx = fixture();
    let game = fx.root.join(".minecraft");
    install_version(&game, 17, true);
    fx.petalfall.set_default_java(Some(echo_java(&fx.root)));
    write_stamp(&game, NEWER_STAMP);
    let before = disk_state(&game);

    let (result, events) =
        with_fixture(own_format(2), launch_entry(&fx.petalfall, request(), false)).await;
    expect_newer_game_dir(result, &game);
    // 没进任何阶段、没建会话日志，假 java 也没被当作游戏拉起来。
    assert!(events.is_empty(), "{events:?}");
    assert_eq!(disk_state(&game), before);
    assert!(!fx.root.join(ECHO_JAVA_ARGS).exists());

    // 对照：记号等于这一版时，同一个实例照常拉起。
    write_stamp(&game, r#"{"data_format":2}"#);
    let (result, events) =
        with_fixture(own_format(2), launch_entry(&fx.petalfall, request(), false)).await;
    let run = expect_run(result);
    assert_eq!(stage_indices(&events), vec![0, 1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(run.finish().await.exit.exit_code, Some(0));
    assert!(fx.root.join(ECHO_JAVA_ARGS).exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offline_fallback_refuses_a_newer_game_dir_and_keeps_the_failure_record() {
    let server = wiremock::MockServer::start().await;
    let mut fx = fixture();
    let game = fx.root.join(".minecraft");
    install_legacy_args_version(&game);
    fx.petalfall.set_default_java(Some(echo_java(&fx.root)));
    let (petalfall, stored) = with_stale_account(&fx, &server);
    // 上一次启动碰上了服务故障：这个账户本可以离线进单人。
    petalfall
        .account_failures
        .lock()
        .unwrap()
        .insert(MS_UUID.to_owned(), FailureCode::AccountServiceDown);
    write_stamp(&game, NEWER_STAMP);
    let before = disk_state(&game);

    let (result, events) = with_fixture(
        own_format(2),
        launch_entry(&petalfall, stored_request(stored.clone()), true),
    )
    .await;
    expect_newer_game_dir(result, &game);
    assert!(events.is_empty(), "{events:?}");
    assert_eq!(disk_state(&game), before);
    assert!(!fx.root.join(ECHO_JAVA_ARGS).exists());
    // 这次没走到降级：失败记录还在，也没联网。
    assert_eq!(
        failures_of(&petalfall).get(MS_UUID),
        Some(&FailureCode::AccountServiceDown)
    );
    assert!(server.received_requests().await.unwrap().is_empty());

    // 对照：记号等于这一版时，同样的请求以离线方式拉起游戏，失败记录随之消耗。
    write_stamp(&game, r#"{"data_format":2}"#);
    let (result, _) = with_fixture(
        own_format(2),
        launch_entry(&petalfall, stored_request(stored), true),
    )
    .await;
    let run = expect_run(result);
    assert!(run.offline());
    assert_eq!(run.finish().await.exit.exit_code, Some(0));
    assert!(fx.root.join(ECHO_JAVA_ARGS).exists());
    assert!(failures_of(&petalfall).is_empty());
}

/// 加载器安装器自带的库（版本 JSON 里地址留空）被删掉后启动：报只能重装加载器，不把空地址交给下载池
/// 去报地址解析失败。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deleted_bundled_loader_library_stops_launch_with_loader_library_missing() {
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_version(&mc, 17, true);
    let json = serde_json::json!({
        "id": VERSION,
        "type": "release",
        "mainClass": "cpw.mods.modlauncher.Launcher",
        "javaVersion": {"component": "java-runtime-gamma", "majorVersion": 17},
        "libraries": [{
            "name": "net.minecraftforge:forge:1.20.1-47.2.0:universal",
            "downloads": {"artifact": {
                "path": "net/minecraftforge/forge/1.20.1-47.2.0/forge-1.20.1-47.2.0-universal.jar",
                "url": "", "sha1": "0".repeat(40), "size": 4
            }}
        }]
    });
    let dir = mc.join("versions").join(VERSION);
    std::fs::write(dir.join(format!("{VERSION}.json")), json.to_string()).unwrap();
    let java = fake_java(&fx.root, 17, 0);

    let (result, _) = launch(&fx.petalfall, java).await;

    let expected = mc
        .join("libraries")
        .join("net/minecraftforge/forge/1.20.1-47.2.0/forge-1.20.1-47.2.0-universal.jar");
    let failure = expect_failure(result);
    assert_eq!(failure.code, FailureCode::LoaderLibraryMissing);
    assert_eq!(
        failure.params["path"].as_str().map(Path::new),
        Some(expected.as_path())
    );
    assert_eq!(
        failure.message,
        "加载器自带的库 forge-1.20.1-47.2.0-universal.jar 缺失或已损坏。该库只能由加载器安装器生成，需要重新安装加载器"
    );
}

/// NeoForge 21.1 的处理器产物不在库清单里：补丁 jar 缺失时启动停在补全库文件这一步，报加载器文件缺失、带上
/// 补丁 jar 的完整路径，不下载、不拉起游戏；反混淆目录不在或是空的同样拦下，路径给目录。都在时照常启动。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_processor_outputs_stop_launch_while_completing_libraries() {
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    let json = serde_json::json!({
        "id": VERSION,
        "type": "release",
        "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
        "javaVersion": {"component": "java-runtime-gamma", "majorVersion": 17},
        "arguments": {"game": [
            "--fml.neoForgeVersion", "21.1.250", "--fml.fmlVersion", "4.0.44",
            "--fml.mcVersion", "1.21.1", "--fml.neoFormVersion", "20240808.144430",
            "--launchTarget", "forgeclient"
        ], "jvm": []}
    });
    install_json(&mc, VERSION, &json.to_string());
    let java = echo_java(&fx.root);
    let libraries = mc.join("libraries");
    let patched = libraries.join("net/neoforged/neoforge/21.1.250/neoforge-21.1.250-client.jar");
    let deobf = libraries.join("net/minecraft/client/1.21.1-20240808.144430");
    let stopped_at = |events: &[LaunchEvent], failure: &LaunchFailure, path: &Path| {
        assert_eq!(failure.code, FailureCode::LoaderLibraryMissing);
        assert_eq!(failure.params["path"].as_str().map(Path::new), Some(path));
        assert_eq!(stage_indices(events), vec![0, 1, 2, 3]);
        assert!(
            !events.iter().any(|e| matches!(e, LaunchEvent::Download(_))),
            "不该推出下载进度：{events:?}"
        );
        assert!(!fx.root.join(ECHO_JAVA_ARGS).exists(), "不该拉起游戏");
    };

    let (result, events) = launch(&fx.petalfall, java.clone()).await;
    let failure = expect_failure(result);
    stopped_at(&events, &failure, &patched);
    assert_eq!(
        failure.message,
        "加载器自带的库 neoforge-21.1.250-client.jar 缺失或已损坏。该库只能由加载器安装器生成，需要重新安装加载器"
    );

    std::fs::create_dir_all(patched.parent().unwrap()).unwrap();
    std::fs::write(&patched, b"patched").unwrap();
    let (result, events) = launch(&fx.petalfall, java.clone()).await;
    stopped_at(&events, &expect_failure(result), &deobf);

    std::fs::create_dir_all(&deobf).unwrap();
    let (result, events) = launch(&fx.petalfall, java.clone()).await;
    let failure = expect_failure(result);
    stopped_at(&events, &failure, &deobf);
    assert_eq!(
        failure.message,
        "加载器生成的目录 1.21.1-20240808.144430 缺失或为空。该目录只能由加载器安装器生成，需要重新安装加载器"
    );

    std::fs::write(deobf.join("client-1.21.1-20240808.144430-srg.jar"), b"srg").unwrap();
    let (result, events) = launch(&fx.petalfall, java).await;
    let run = expect_run(result);
    assert_eq!(stage_indices(&events), vec![0, 1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(run.finish().await.exit.exit_code, Some(0));
    assert!(fx.root.join(ECHO_JAVA_ARGS).exists());
}

/// 没有 `--fml.*` 参数的旧式 Forge 不推处理器产物，库目录是空的也照常启动。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn versions_without_fml_arguments_launch_without_processor_outputs() {
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    let json = serde_json::json!({
        "id": VERSION,
        "type": "release",
        "mainClass": "net.minecraft.launchwrapper.Launch",
        "javaVersion": {"component": "java-runtime-gamma", "majorVersion": 17},
        "minecraftArguments": "--username ${auth_player_name} --tweakClass net.minecraftforge.fml.common.launcher.FMLTweaker"
    });
    install_json(&mc, VERSION, &json.to_string());

    let (result, _) = launch(&fx.petalfall, echo_java(&fx.root)).await;

    let run = expect_run(result);
    assert_eq!(run.finish().await.exit.exit_code, Some(0));
    assert!(fx.root.join(ECHO_JAVA_ARGS).exists());
    assert!(!mc.join("libraries").exists());
}

#[test]
fn failure_codes_match_the_wire_names() {
    let all = [
        (FailureCode::JavaMissing, "java_missing"),
        (FailureCode::JavaPinnedMissing, "java_pinned_missing"),
        (FailureCode::JavaTooOld, "java_too_old"),
        (FailureCode::AccountRelogin, "account_relogin"),
        (
            FailureCode::AccountRefreshNetwork,
            "account_refresh_network",
        ),
        (FailureCode::AccountServiceDown, "account_service_down"),
        (
            FailureCode::AccountAppNotApproved,
            "account_app_not_approved",
        ),
        (
            FailureCode::AccountClientIdMissing,
            "account_client_id_missing",
        ),
        (FailureCode::FilesOffline, "files_offline"),
        (FailureCode::FilesFailed, "files_failed"),
        (FailureCode::DiskFull, "disk_full"),
        (FailureCode::VersionBroken, "version_broken"),
        (FailureCode::LoaderLibraryMissing, "loader_library_missing"),
        (FailureCode::PathUnsupported, "path_unsupported"),
        (FailureCode::SpawnFailed, "spawn_failed"),
        (FailureCode::NativesInUse, "natives_in_use"),
        (FailureCode::PreLaunchFailed, "pre_launch_failed"),
    ];
    for (code, name) in all {
        assert_eq!(code.as_str(), name);
        assert_eq!(serde_json::to_value(code).unwrap(), Value::from(name));
    }
}

fn failed(error: petalfall_download::Error) -> petalfall_download::TaskFailure {
    petalfall_download::TaskFailure {
        task: DownloadTask::new("https://libraries.minecraft.net/a.jar", "D:/mc/a.jar")
            .with_size(2048),
        error,
    }
}

/// 拉 Java 运行时清单失败：HTTP 层错误（不论直接还是压在逐源回退的聚合错误下面）判离线，
/// 内容读不懂判文件失败。
#[tokio::test]
async fn java_manifest_failures_are_classified_by_http_cause() {
    let all_sources_failed =
        |last: petalfall_java::Error| petalfall_java::Error::AllSourcesFailed {
            context: "Java 运行时总清单",
            attempts: vec![
                "https://piston-meta.mojang.com/all.json：HTTP 请求失败".to_owned(),
                format!("https://bmclapi2.bangbang93.com/all.json：{last}"),
            ],
            last: Box::new(last),
        };

    let http = petalfall_base::http::build_client().unwrap();
    let unreachable = || async {
        petalfall_java::Error::Http {
            url: "::not-a-url".into(),
            source: http.get("::not-a-url").send().await.unwrap_err(),
        }
    };
    let code_of = |failed: LaunchFailed| match failed {
        LaunchFailed::Failure(failure) => failure.code,
        LaunchFailed::Core(err) => panic!("应归为可处理的失败，实际：{err:?}"),
    };

    assert_eq!(
        code_of(java_download_failure(17, unreachable().await)),
        FailureCode::FilesOffline
    );
    let garbled = petalfall_java::Error::Json {
        context: "all.json".into(),
        source: serde_json::from_str::<serde_json::Value>("<html>").unwrap_err(),
    };
    assert_eq!(
        code_of(java_download_failure(17, garbled)),
        FailureCode::FilesFailed
    );
    // 两个源都没取到：最后一个源连不上仍判离线，最后一个源回的是读不懂的内容判文件失败。
    assert_eq!(
        code_of(java_download_failure(
            17,
            all_sources_failed(unreachable().await)
        )),
        FailureCode::FilesOffline
    );
    let garbled = petalfall_java::Error::Json {
        context: "all.json".into(),
        source: serde_json::from_str::<serde_json::Value>("<html>").unwrap_err(),
    };
    assert_eq!(
        code_of(java_download_failure(17, all_sources_failed(garbled))),
        FailureCode::FilesFailed
    );
}

#[tokio::test]
async fn download_failures_are_classified_through_source_fallback() {
    let http = petalfall_base::http::build_client().unwrap();
    // 变体才是归类的依据；用解析不了的地址造一个传输层错误，不必真的去等一次连接超时。
    let unreachable = || async {
        let source = http.get("::not-a-url").send().await.unwrap_err();
        petalfall_download::Error::Request {
            url: "::not-a-url".into(),
            source,
            remote: None,
        }
    };
    // 官方源与镜像都连不上：换源层把最后一个源的错误包在里面，仍应认作离线。
    let exhausted = petalfall_download::Error::AllSourcesExhausted {
        url: "https://libraries.minecraft.net/a.jar".into(),
        last: Box::new(unreachable().await),
    };
    let report = BatchReport {
        total: 3,
        succeeded: 1,
        failures: vec![failed(exhausted), failed(unreachable().await)],
    };
    let offline = classify_download(&report, 3, Path::new(r"D:\mc"), 0);
    assert_eq!(offline.code, FailureCode::FilesOffline);
    assert_eq!(offline.params.get("count"), Some(&Value::from(3)));

    // 有一个源回了 404：不是离线，报下载失败并带上真正的原因。
    let not_found = petalfall_download::Error::AllSourcesExhausted {
        url: "https://libraries.minecraft.net/a.jar".into(),
        last: Box::new(petalfall_download::Error::Status {
            url: "https://bmclapi2.bangbang93.com/maven/a.jar".into(),
            status: 404,
        }),
    };
    let report = BatchReport {
        total: 3,
        succeeded: 1,
        failures: vec![failed(not_found), failed(unreachable().await)],
    };
    let files = classify_download(&report, 3, Path::new(r"D:\mc"), 0);
    assert_eq!(files.code, FailureCode::FilesFailed);
    assert_eq!(files.params.get("count"), Some(&Value::from(2)));
    assert_eq!(
        files.params.get("reason"),
        Some(&serde_json::json!({
            "message": "HTTP 状态码 404: https://bmclapi2.bangbang93.com/maven/a.jar",
            "kind": "status",
            "url": "https://bmclapi2.bangbang93.com/maven/a.jar",
            "status": 404,
        }))
    );
}

/// 文件被别的进程占着（共享冲突 32、锁冲突 33，包在换源错误里）且有别的局在跑时，下载失败多带在跑的局数；
/// 没有别的局、或失败与占用无关时不带。
#[test]
fn sharing_conflicts_point_at_the_other_running_games() {
    let held = |code| petalfall_download::Error::AllSourcesExhausted {
        url: "https://libraries.minecraft.net/a.jar".into(),
        last: Box::new(petalfall_download::Error::Base(petalfall_base::Error::Io {
            path: PathBuf::from(r"D:\mc\libraries\a.jar"),
            source: std::io::Error::from_raw_os_error(code),
        })),
    };
    let not_found = || petalfall_download::Error::Status {
        url: "https://libraries.minecraft.net/b.jar".into(),
        status: 404,
    };
    let report = |error| BatchReport {
        total: 3,
        succeeded: 1,
        failures: vec![failed(not_found()), failed(error)],
    };

    for code in [32, 33] {
        let busy = classify_download(&report(held(code)), 3, Path::new(r"D:\mc"), 2);
        assert_eq!(busy.code, FailureCode::FilesFailed, "{code}");
        assert_eq!(busy.params.get("count"), Some(&Value::from(2)), "{code}");
        assert_eq!(
            busy.params.get("other_games"),
            Some(&Value::from(2)),
            "{code}"
        );

        let alone = classify_download(&report(held(code)), 3, Path::new(r"D:\mc"), 0);
        assert_eq!(alone.code, FailureCode::FilesFailed, "{code}");
        assert_eq!(alone.params.get("other_games"), None, "{code}");
    }

    let unrelated = classify_download(&report(not_found()), 3, Path::new(r"D:\mc"), 2);
    assert_eq!(unrelated.code, FailureCode::FilesFailed);
    assert_eq!(unrelated.params.get("other_games"), None);
    // 拒绝访问（5）不是占用：别的局在跑也不往它们身上引。
    let denied = classify_download(&report(held(5)), 3, Path::new(r"D:\mc"), 2);
    assert_eq!(denied.params.get("other_games"), None);
}

#[test]
fn drive_label_takes_the_windows_drive() {
    assert_eq!(drive_label(Path::new(r"D:\Games\.minecraft")), "D:");
    let disk = disk_full(Path::new(r"E:\mc"), 1_048_576);
    assert_eq!(disk.code, FailureCode::DiskFull);
    assert_eq!(disk.params.get("drive"), Some(&Value::from("E:")));
    assert_eq!(
        disk.params.get("needed_bytes"),
        Some(&Value::from(1_048_576u64))
    );
}

/// 本地 mock 的一套两文件运行时清单；返回清单地址与各文件内容（java 本体放在第一个）。
async fn mount_runtime(server: &wiremock::MockServer) -> (String, Vec<Vec<u8>>) {
    use sha1::{Digest, Sha1};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, ResponseTemplate};

    let base = server.uri();
    let hex = |bytes: &[u8]| -> String {
        Sha1::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    };
    let files = vec![
        b"MZ-not-really-java".to_vec(),
        b"modules image body".to_vec(),
    ];
    let component = format!(
        r#"{{"files":{{
                "bin":{{"type":"directory"}},
                "lib":{{"type":"directory"}},
                "bin/{exe}":{{"type":"file","executable":true,"downloads":{{"raw":{{"sha1":"{s0}","size":{n0},"url":"{base}/objects/java"}}}}}},
                "lib/modules":{{"type":"file","executable":false,"downloads":{{"raw":{{"sha1":"{s1}","size":{n1},"url":"{base}/objects/modules"}}}}}}
            }}}}"#,
        exe = petalfall_java::JAVA_EXE,
        s0 = hex(&files[0]),
        n0 = files[0].len(),
        s1 = hex(&files[1]),
        n1 = files[1].len(),
    );
    let all = format!(
        r#"{{"{platform}":{{"java-runtime-gamma":[{{"manifest":{{"sha1":"{sha}","url":"{base}/gamma.json"}},"version":{{"name":"17.0.8"}}}}]}}}}"#,
        platform = petalfall_java::current_platform(),
        sha = hex(component.as_bytes()),
    );
    for (route, body) in [
        ("/all.json", all.into_bytes()),
        ("/gamma.json", component.into_bytes()),
        ("/objects/java", files[0].clone()),
        ("/objects/modules", files[1].clone()),
    ] {
        Mock::given(method("GET"))
            .and(path(route))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
            .mount(server)
            .await;
    }
    (format!("{base}/all.json"), files)
}

/// 冒充 java 的批处理：报 Java 17；当作游戏时把当前目录下的 options.txt 打成游戏输出，证明游戏起来时
/// 文件已经在它的工作目录里了。
fn options_reading_java(dir: &Path) -> PathBuf {
    let path = dir.join("options-reading-java.cmd");
    let script = "@echo off\r\n\
         if \"%~1\"==\"-version\" goto version\r\n\
         type options.txt\r\n\
         exit /b 0\r\n\
         :version\r\n\
         >&2 echo openjdk version \"17.0.8\" 2023-07-18\r\n\
         >&2 echo OpenJDK 64-Bit Server VM (build 17.0.8+7, mixed mode)\r\n\
         exit /b 0\r\n";
    std::fs::write(&path, script).unwrap();
    path
}

const LANG_OBJECT: &[u8] = b"{}";
const LANG_INDEX_ID: &str = "lang-test";

fn sha1_hex(bytes: &[u8]) -> String {
    use sha1::{Digest, Sha1};
    Sha1::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// 只有一个语言文件的资源索引，与语言文件对象的哈希。
fn language_index(key: &str) -> (String, String) {
    let hash = sha1_hex(LANG_OBJECT);
    let index = format!(
        r#"{{"objects":{{"{key}":{{"hash":"{hash}","size":{}}}}}}}"#,
        LANG_OBJECT.len()
    );
    (index, hash)
}

fn put_language_object(mc: &Path, hash: &str) {
    let bucket = mc.join("assets").join("objects").join(&hash[..2]);
    std::fs::create_dir_all(&bucket).unwrap();
    std::fs::write(bucket.join(hash), LANG_OBJECT).unwrap();
}

fn language_version_json(id: &str, kind: &str, index: &str, url: &str) -> String {
    format!(
        r#"{{"id":"{id}","type":"{kind}","mainClass":"net.minecraft.client.main.Main",
                "javaVersion":{{"component":"java-runtime-gamma","majorVersion":17}},
                "assetIndex":{{"id":"{LANG_INDEX_ID}","sha1":"{}","size":{},"url":"{url}"}}}}"#,
        sha1_hex(index.as_bytes()),
        index.len()
    )
}

/// 索引与语言文件都在本地的版本，走不到下载。默认策略下 `release` 共用游戏目录，`snapshot` 隔离。
fn install_with_language(mc: &Path, id: &str, kind: &str, key: &str) {
    let (index, hash) = language_index(key);
    let indexes = mc.join("assets").join("indexes");
    std::fs::create_dir_all(&indexes).unwrap();
    std::fs::write(indexes.join(format!("{LANG_INDEX_ID}.json")), &index).unwrap();
    put_language_object(mc, &hash);
    let json = language_version_json(id, kind, &index, "http://invalid.test/lang-test.json");
    install_json(mc, id, &json);
}

fn chinese_system(fx: &Fixture) -> Petalfall {
    fx.petalfall
        .clone()
        .with_system_language(|| Some("zh-CN".to_owned()))
}

/// 放过的文件里有中文字形与当前语言：照样启动，日志写明后果，启动结果里也带着，界面据此弹通知。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_font_and_language_files_say_what_the_player_will_see() {
    let server = wiremock::MockServer::start().await;
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    let absent = ["minecraft/font/unifont.zip", "minecraft/lang/zh_cn.json"];
    let mut objects = serde_json::Map::new();
    let sounds = (0..20).map(|n| format!("minecraft/sounds/{n}.ogg"));
    for name in absent.map(str::to_owned).into_iter().chain(sounds) {
        let hash = sha1_hex(name.as_bytes());
        let object = serde_json::json!({ "hash": hash, "size": name.len() });
        if !absent.contains(&name.as_str()) {
            let bucket = mc.join("assets").join("objects").join(&hash[..2]);
            std::fs::create_dir_all(&bucket).unwrap();
            std::fs::write(bucket.join(&hash), &name).unwrap();
        }
        objects.insert(name, object);
    }
    let index = serde_json::json!({ "objects": objects }).to_string();
    let indexes = mc.join("assets").join("indexes");
    std::fs::create_dir_all(&indexes).unwrap();
    std::fs::write(indexes.join(format!("{LANG_INDEX_ID}.json")), &index).unwrap();
    let json = language_version_json(
        VERSION,
        "release",
        &index,
        "http://invalid.test/lang-test.json",
    );
    install_json(&mc, VERSION, &json);
    let petalfall = chinese_system(&fx)
        .with_download_resolver(Arc::new(crate::facade::AssetsToMock(server.uri())));
    let java = complete_fake_java(&fx.root, 17, 0);

    let (result, events) = launch_request(&petalfall, request(), java).await;
    let run = result.expect("缺一成以内的资源文件不拦启动");

    assert_eq!(
        run.asset_effects(),
        [AssetEffect::Glyphs, AssetEffect::Language]
    );
    assert_eq!(run.info().warnings, vec![LaunchWarning::AssetsIncomplete]);
    assert_eq!(
        warn_lines(&events),
        vec![(
            Some(LaunchStage::DownloadMissing.index()),
            "有 2 个资源文件未下载完，游戏中可能中文显示为方块、界面变为英文。下次启动前会再次补全"
                .to_owned()
        )]
    );
    run.finish().await;
}

/// 开着共用截图文件夹却建不成时照样启动，启动日志与启动结果都说得出来；关着时失败不提，本来就不共用。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn screenshots_that_cannot_be_shared_are_reported_without_stopping_the_launch() {
    let mut fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_version(&mc, 17, true);
    let version_dir = mc.join(VERSIONS_DIR).join(VERSION);
    petalfall_instance::VersionSettingsStore::for_version_dir(&version_dir)
        .save(&VersionSettings {
            isolation: IsolationOverride::Enabled,
            ..VersionSettings::default()
        })
        .await
        .unwrap();
    let own = version_dir.join("screenshots");
    std::fs::write(&own, b"file").unwrap();
    let java = complete_fake_java(&fx.root, 17, 0);

    fx.petalfall.set_shared_screenshots(true);
    let (result, events) = launch(&fx.petalfall, java.clone()).await;
    let run = result.expect("截图共用不成不拦启动");
    assert!(run.screenshots_not_shared());
    assert_eq!(run.info().warnings, vec![]);
    assert_eq!(
        warn_lines(&events),
        vec![(
            Some(LaunchStage::VerifyFiles.index()),
            "无法共用截图文件夹，截图仍保存在实例自己的文件夹。原因：实例截图路径不是文件夹"
                .to_owned()
        )]
    );
    run.finish().await;
    assert_eq!(std::fs::read(&own).unwrap(), b"file");

    fx.petalfall.set_shared_screenshots(false);
    let (result, events) = launch(&fx.petalfall, java).await;
    let run = result.expect("没开共用时与截图目录无关");
    assert!(!run.screenshots_not_shared());
    assert_eq!(warn_lines(&events), vec![]);
    run.finish().await;
}

/// 启动到游戏退出，返回游戏的输出与启动过程的事件。
async fn play_to_exit(
    petalfall: &Petalfall,
    id: &str,
    java: PathBuf,
) -> (Vec<String>, Vec<LaunchEvent>) {
    let request = LaunchRequest {
        version_id: id.to_owned(),
        ..request()
    };
    let (result, events) = launch_request(petalfall, request, java).await;
    let Ok(run) = result else {
        panic!("应启动成功");
    };
    assert_eq!(run.finish().await.exit.exit_code, Some(0));
    let log = petalfall.last_launch_log(id).await.unwrap().unwrap();
    let game = log
        .lines
        .iter()
        .filter(|line| line.source == LogSource::Game)
        .map(|line| line.text.clone())
        .collect();
    (game, events)
}

/// 共用 .minecraft 的实例：写到共用目录，游戏起来时已经读得到。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_launch_of_a_shared_instance_follows_the_system_language() {
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_with_language(&mc, VERSION, "release", "minecraft/lang/zh_cn.json");
    let java = options_reading_java(&fx.root);

    let (game, events) = play_to_exit(&chinese_system(&fx), VERSION, java).await;

    assert_eq!(
        std::fs::read(mc.join("options.txt")).unwrap(),
        b"lang:zh_cn\nonboardAccessibility:false\n"
    );
    assert_eq!(game, ["lang:zh_cn", "onboardAccessibility:false"]);
    let instance_options = mc.join("versions").join(VERSION).join("options.txt");
    assert!(!instance_options.exists());
    let info = log_texts(&events, LauncherLevel::Info);
    assert!(info.contains(&"游戏语言设为 zh_cn，跟随系统语言 zh-CN".to_owned()));
    assert!(info.contains(&"已跳过游戏的首次无障碍引导".to_owned()));
}

/// 隔离的实例：写到实例自己的目录，语言码的大小写跟着这个版本的索引，共用目录不受影响。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_launch_of_an_isolated_instance_follows_the_system_language() {
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_with_language(&mc, "14w21b", "snapshot", "minecraft/lang/zh_CN.lang");
    let java = options_reading_java(&fx.root);

    let (game, _) = play_to_exit(&chinese_system(&fx), "14w21b", java).await;

    assert_eq!(
        std::fs::read(mc.join("versions").join("14w21b").join("options.txt")).unwrap(),
        b"lang:zh_CN\nonboardAccessibility:false\n"
    );
    assert_eq!(game, ["lang:zh_CN", "onboardAccessibility:false"]);
    assert!(!mc.join("options.txt").exists());
}

/// 关掉开关的共用实例：语言照写，不写引导，还要让游戏别把引导标成走过。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn switch_off_on_a_shared_instance_leaves_onboarding_to_the_game() {
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_with_language(&mc, VERSION, "release", "minecraft/lang/zh_cn.json");
    let java = options_reading_java(&fx.root);
    let mut petalfall = chinese_system(&fx);
    petalfall.set_skip_accessibility_onboarding(false);

    let (game, _) = play_to_exit(&petalfall, VERSION, java).await;

    assert_eq!(
        std::fs::read(mc.join("options.txt")).unwrap(),
        b"version:3319\nlang:zh_cn\n"
    );
    assert_eq!(game, ["version:3319", "lang:zh_cn"]);
}

/// 关掉开关的隔离实例：同样落在实例自己的目录。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn switch_off_on_an_isolated_instance_leaves_onboarding_to_the_game() {
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_with_language(&mc, "14w21b", "snapshot", "minecraft/lang/zh_CN.lang");
    let java = fake_java(&fx.root, 17, 0);
    let mut petalfall = chinese_system(&fx);
    petalfall.set_skip_accessibility_onboarding(false);

    play_to_exit(&petalfall, "14w21b", java).await;

    assert_eq!(
        std::fs::read(mc.join("versions").join("14w21b").join("options.txt")).unwrap(),
        b"version:3319\nlang:zh_CN\n"
    );
    assert!(!mc.join("options.txt").exists());
}

/// 英文系统又关了开关：没什么要写，不创建文件。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn switch_off_on_an_english_system_creates_no_options_file() {
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_with_language(&mc, VERSION, "release", "minecraft/lang/zh_cn.json");
    let java = fake_java(&fx.root, 17, 0);
    let mut petalfall = fx
        .petalfall
        .clone()
        .with_system_language(|| Some("en-US".to_owned()));
    petalfall.set_skip_accessibility_onboarding(false);

    play_to_exit(&petalfall, VERSION, java).await;

    assert!(!mc.join("options.txt").exists());
}

/// 英文系统开着开关：不写语言，只补引导那一行。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn english_system_only_gets_the_onboarding_line() {
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_with_language(&mc, VERSION, "release", "minecraft/lang/zh_cn.json");
    let java = fake_java(&fx.root, 17, 0);
    let petalfall = fx
        .petalfall
        .clone()
        .with_system_language(|| Some("en-US".to_owned()));

    play_to_exit(&petalfall, VERSION, java).await;

    assert_eq!(
        std::fs::read(mc.join("options.txt")).unwrap(),
        b"onboardAccessibility:false\n"
    );
}

/// 关掉「游戏语言跟随系统语言」：中文系统也不写语言，引导那一行照补。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn language_switch_off_writes_no_language() {
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_with_language(&mc, VERSION, "release", "minecraft/lang/zh_cn.json");
    let java = fake_java(&fx.root, 17, 0);
    let mut petalfall = chinese_system(&fx);
    petalfall.set_follow_system_game_language(false);

    let (_, events) = play_to_exit(&petalfall, VERSION, java).await;

    assert_eq!(
        std::fs::read(mc.join("options.txt")).unwrap(),
        b"onboardAccessibility:false\n"
    );
    let info = log_texts(&events, LauncherLevel::Info);
    assert!(
        info.contains(&"「游戏语言跟随系统语言」已在设置里关闭，游戏语言保持默认".to_owned()),
        "{info:?}"
    );
}

/// 整合包带着模组的默认设置：语言补进那份文件，不抢先建 options.txt，模组才会把作者的设置铺过去。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mod_defaults_get_the_language_and_no_options_file_is_created() {
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_with_language(&mc, "14w21b", "snapshot", "minecraft/lang/zh_CN.lang");
    let instance = mc.join("versions").join("14w21b");
    let defaults = instance
        .join("config")
        .join("defaultoptions")
        .join("options.txt");
    std::fs::create_dir_all(defaults.parent().unwrap()).unwrap();
    std::fs::write(
        &defaults,
        b"version:3955\nfov:0.8\nonboardAccessibility:false\n",
    )
    .unwrap();
    let java = fake_java(&fx.root, 17, 0);

    let (_, events) = play_to_exit(&chinese_system(&fx), "14w21b", java).await;

    assert_eq!(
        std::fs::read(&defaults).unwrap(),
        b"version:3955\nfov:0.8\nonboardAccessibility:false\nlang:zh_CN\n"
    );
    assert!(!instance.join("options.txt").exists());
    assert!(!mc.join("options.txt").exists());
    let info = log_texts(&events, LauncherLevel::Info);
    assert!(
        info.contains(
            &"options.txt 尚不存在，config/defaultoptions/options.txt 将在首次启动时生效，缺少的行补入此文件"
                .to_owned()
        ),
        "{info:?}"
    );
}

/// 玩家选过的语言不动，缺的引导行跟着原文件的换行补上。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launch_leaves_a_chosen_language_alone() {
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_with_language(&mc, VERSION, "release", "minecraft/lang/zh_cn.json");
    std::fs::write(mc.join("options.txt"), b"lang:en_us\r\nfov:0.5\r\n").unwrap();
    let java = fake_java(&fx.root, 17, 0);

    play_to_exit(&chinese_system(&fx), VERSION, java).await;

    assert_eq!(
        std::fs::read(mc.join("options.txt")).unwrap(),
        b"lang:en_us\r\nfov:0.5\r\nonboardAccessibility:false\r\n"
    );
}

/// 默认策略下原版实例共用 options.txt：新版留下的 `zh_cn` 轮到老版时，游戏读到的是老版认的 `zh_CN`。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn older_version_reads_the_language_in_its_own_spelling() {
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_with_language(&mc, VERSION, "release", "minecraft/lang/zh_CN.lang");
    std::fs::write(
        mc.join("options.txt"),
        b"lang:zh_cn\r\nonboardAccessibility:false\r\n",
    )
    .unwrap();
    let java = options_reading_java(&fx.root);

    let (game, events) = play_to_exit(&chinese_system(&fx), VERSION, java).await;

    assert_eq!(game, ["lang:zh_CN", "onboardAccessibility:false"]);
    assert_eq!(
        std::fs::read(mc.join("options.txt")).unwrap(),
        b"lang:zh_CN\r\nonboardAccessibility:false\r\n"
    );
    let info = log_texts(&events, LauncherLevel::Info);
    assert!(info.contains(&"游戏语言的写法已更换为此版本的大小写".to_owned()));
}

/// 反方向：老版的 `zh_CN` 留在带 `version:` 的文件里，新版不走自己的迁移，也要换回小写。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn newer_version_reads_the_language_in_its_own_spelling() {
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_with_language(&mc, VERSION, "release", "minecraft/lang/zh_cn.json");
    std::fs::write(
        mc.join("options.txt"),
        b"version:2586\nlang:zh_CN\nonboardAccessibility:false\n",
    )
    .unwrap();
    let java = options_reading_java(&fx.root);

    let (game, _) = play_to_exit(&chinese_system(&fx), VERSION, java).await;

    assert_eq!(
        game,
        ["version:2586", "lang:zh_cn", "onboardAccessibility:false"]
    );
}

/// 两行都有时文件一个字节都不变。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launch_leaves_a_complete_options_file_alone() {
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_with_language(&mc, VERSION, "release", "minecraft/lang/zh_cn.json");
    let original = b"lang:en_us\r\nonboardAccessibility:true\r\nfov:0.5";
    std::fs::write(mc.join("options.txt"), original).unwrap();
    let java = fake_java(&fx.root, 17, 0);

    play_to_exit(&chinese_system(&fx), VERSION, java).await;

    assert_eq!(std::fs::read(mc.join("options.txt")).unwrap(), original);
}

/// 补全路径：索引是这一局才下载的，语言码同样查得到。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn asset_index_downloaded_by_this_launch_decides_the_language() {
    use wiremock::matchers::{method, path};
    let server = wiremock::MockServer::start().await;
    let (index, hash) = language_index("minecraft/lang/zh_cn.json");
    wiremock::Mock::given(method("GET"))
        .and(path("/lang-test.json"))
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(index.clone()))
        .mount(&server)
        .await;
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    put_language_object(&mc, &hash);
    let url = format!("{}/lang-test.json", server.uri());
    let json = language_version_json(VERSION, "release", &index, &url);
    install_json(&mc, VERSION, &json);
    let java = options_reading_java(&fx.root);

    let (game, _) = play_to_exit(&chinese_system(&fx), VERSION, java).await;

    assert_eq!(game, ["lang:zh_cn", "onboardAccessibility:false"]);
}

/// 写不进去只留一条带系统原因的提醒，游戏照常启动，文件保持原样。
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn options_write_failure_warns_and_still_launches() {
    use std::os::windows::fs::OpenOptionsExt;
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_with_language(&mc, VERSION, "release", "minecraft/lang/zh_cn.json");
    let options = mc.join("options.txt");
    std::fs::write(&options, b"fov:0.5\n").unwrap();
    // 只放行读（FILE_SHARE_READ）：读得到 options.txt，换不掉它。
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&options)
        .unwrap();
    let java = complete_fake_java(&fx.root, 17, 0);

    let (_, events) = play_to_exit(&chinese_system(&fx), VERSION, java).await;
    drop(held);

    let warnings = log_texts(&events, LauncherLevel::Warn);
    let [warning] = warnings.as_slice() else {
        panic!("应只有一条提醒：{warnings:?}");
    };
    assert!(warning.starts_with("无法补全 options.txt（"), "{warning}");
    assert!(
        warning.contains(&options.display().to_string()),
        "{warning}"
    );
    // 系统错误在原因链第二层，只显示顶层的话看不到它。
    assert!(warning.contains("(os error "), "{warning}");
    assert_eq!(std::fs::read(&options).unwrap(), b"fov:0.5\n");
}

/// 读不出 options.txt 同样只算这个便利项失败。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unreadable_options_file_warns_and_still_launches() {
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_with_language(&mc, VERSION, "release", "minecraft/lang/zh_cn.json");
    std::fs::create_dir_all(mc.join("options.txt")).unwrap();
    let java = complete_fake_java(&fx.root, 17, 0);

    let (_, events) = play_to_exit(&chinese_system(&fx), VERSION, java).await;

    let warnings = log_texts(&events, LauncherLevel::Warn);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].starts_with("无法补全 options.txt（"),
        "{warnings:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_launch_leaves_the_options_file_alone() {
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_with_language(&mc, VERSION, "release", "minecraft/lang/zh_cn.json");
    let token = CancellationToken::new();
    token.cancel();
    let petalfall = chinese_system(&fx).with_cancel(token);
    let java = fake_java(&fx.root, 17, 0);

    let (result, _) = launch(&petalfall, java).await;

    assert!(result.err().is_some_and(|err| err.is_cancelled()));
    assert!(!mc.join("options.txt").exists());
}

/// 启动时缺 Java 自动下载走下载池：阶段 4 推出带总数与总字节的进度，文件落进托管目录。冒充的
/// 运行时跑不起来，于是停在「刚下载的 Java 无法运行」——证明文件确实已经全部下完。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auto_java_download_runs_through_the_pool_and_reports_progress() {
    let server = wiremock::MockServer::start().await;
    let (manifest, files) = mount_runtime(&server).await;
    let fx = fixture();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut reporter = Reporter {
        events: &tx,
        clock: SessionClock::start().unwrap(),
        log: None,
        other_games: 0,
    };

    let result = fx
        .petalfall
        .download_java(17, &manifest, &mut reporter)
        .await;
    drop(reporter);
    drop(tx);

    let failure = match result {
        Err(LaunchFailed::Failure(failure)) => *failure,
        other => panic!("冒充的运行时应在探测时失败：{other:?}"),
    };
    assert_eq!(failure.code, FailureCode::FilesFailed);
    assert!(failure.message.contains("无法运行"), "{}", failure.message);
    let home = crate::java::runtime_install_dir(&fx.root, 17);
    assert_eq!(
        std::fs::read(petalfall_java::java_exe_in_home(&home)).unwrap(),
        files[0]
    );
    assert_eq!(
        std::fs::read(home.join("lib").join("modules")).unwrap(),
        files[1]
    );

    let mut progress = Vec::new();
    while let Some(event) = rx.recv().await {
        if let LaunchEvent::Download(snapshot) = event {
            progress.push(snapshot);
        }
    }
    let last = progress.last().expect("自动下载 Java 应推出下载进度");
    assert_eq!((last.total, last.finished), (2, 2));
    assert_eq!(
        last.total_bytes,
        Some(files.iter().map(|f| f.len() as u64).sum())
    );
}

/// 试跑的两个目录：游戏目录元数据区里的副本（已建好）与第 1 轮的会话日志目录（还没建）。
fn trial_dirs(mc: &Path) -> (PathBuf, PathBuf) {
    let bisect = mc
        .join(petalfall_instance::PETALFALL_META_DIR)
        .join("bisect");
    let work = bisect.join("work");
    std::fs::create_dir_all(&work).unwrap();
    (work, bisect.join("trials").join("1"))
}

struct TrialStarted {
    result: Result<TrialRun, LaunchFailed>,
    events: Vec<LaunchEvent>,
    game_log: mpsc::UnboundedReceiver<Vec<petalfall_launch::LogLine>>,
}

async fn start_trial(
    petalfall: &Petalfall,
    java: PathBuf,
    working_dir: &Path,
    logs_dir: &Path,
) -> TrialStarted {
    let (log_tx, game_log) = mpsc::unbounded_channel();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let result = petalfall
        .launch_trial(
            TrialLaunch {
                version_id: VERSION,
                working_dir,
                logs_dir,
                game_log: log_tx,
                java_override: Some(JavaChoice::Path(java)),
            },
            &tx,
        )
        .await;
    drop(tx);
    let mut events = Vec::new();
    while let Some(event) = rx.recv().await {
        events.push(event);
    }
    TrialStarted {
        result,
        events,
        game_log,
    }
}

/// 原实例那边一样都没多：日志轮换里没有新文件、没有崩溃报告、没有游玩记录、账户库里没有试跑的离线账户。
async fn assert_instance_untouched(fx: &Fixture, mc: &Path) {
    assert!(
        !logs_dir(&mc.join("versions").join(VERSION)).exists(),
        "试跑的日志不该进实例的日志轮换"
    );
    assert!(
        fx.petalfall
            .last_launch_log(VERSION)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(fx.petalfall.last_crash(VERSION).await.unwrap(), None);
    assert!(fx.petalfall.play_summaries().await.unwrap().is_empty());
    assert!(!fx.root.join(crate::playtime::PLAYTIME_FILE).exists());
    assert!(
        fx.petalfall
            .accounts()
            .unwrap()
            .iter()
            .all(|account| account.name != crate::bisect::TRIAL_PLAYER_NAME)
    );
}

/// 试跑在副本里以离线角色启动：工作目录与会话日志都在给定的目录，交给 java 的是离线占位令牌。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn trial_runs_in_the_given_dirs_as_the_offline_trial_player() {
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_json(
        &mc,
        VERSION,
        &format!(
            r#"{{"id":"{VERSION}","type":"release","mainClass":"net.minecraft.client.main.Main","minecraftArguments":"--username ${{auth_player_name}} --accessToken ${{auth_access_token}} --userType ${{user_type}} --gameDir ${{game_directory}}","javaVersion":{{"component":"java-runtime-gamma","majorVersion":17}}}}"#
        ),
    );
    let (work, logs) = trial_dirs(&mc);
    let java = echo_java(&fx.root);

    let mut started = start_trial(&fx.petalfall, java, &work, &logs).await;
    let Ok(trial) = started.result else {
        panic!("试跑应启动成功");
    };
    assert_eq!(
        stage_indices(&started.events),
        vec![0, 1, 2, 3, 4, 5, 6, 7, 8]
    );
    let note = format!("工作目录 {}（崩溃排查用的副本）", work.display());
    assert!(
        started.events.iter().any(|e| matches!(
            e,
            LaunchEvent::Log { level: LauncherLevel::Info, text, .. } if text.ends_with(&note)
        )),
        "{:?}",
        started.events
    );
    let finished = trial.finish().await;

    assert!(finished.problems.is_empty(), "{:?}", finished.problems);
    assert_eq!(finished.exit.exit_code, Some(0));
    assert!(finished.crash.is_none());
    let session_log = logs.join(petalfall_launch::logfile::LATEST_LOG);
    assert_eq!(finished.session_log.as_deref(), Some(session_log.as_path()));
    let tail = petalfall_launch::read_log_tail(&session_log, 1 << 20, 100)
        .await
        .unwrap();
    assert_eq!(
        tail.ended.map(|ended| ended.outcome),
        Some(SessionOutcome::Exited)
    );
    assert!(
        tail.entries
            .iter()
            .any(|e| e.source == LogSource::Launcher && e.text.ends_with(&note)),
        "启动日志应写明工作目录是排查副本"
    );
    let mut forwarded = Vec::new();
    while let Some(batch) = started.game_log.recv().await {
        forwarded.extend(batch);
    }
    assert!(
        forwarded.iter().any(|line| line.text.starts_with("ARGS ")),
        "游戏输出应转发给调用方：{forwarded:?}"
    );

    let args = std::fs::read_to_string(fx.root.join(ECHO_JAVA_ARGS)).unwrap();
    let args = args.replace('"', "");
    assert!(
        args.contains(&format!(
            "--username {} --accessToken {} --userType legacy",
            crate::bisect::TRIAL_PLAYER_NAME,
            petalfall_launch::OFFLINE_ACCESS_TOKEN
        )),
        "{args}"
    );
    assert!(
        args.contains(&format!("--gameDir {}", work.display())),
        "{args}"
    );
    assert_instance_untouched(&fx, &mc).await;
}

/// 试跑崩溃：按副本里游戏写下的崩溃报告诊断，报告交回调用方，原实例不存崩溃报告。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn trial_crash_is_diagnosed_from_the_copy_and_handed_back() {
    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_version(&mc, 17, true);
    let (work, logs) = trial_dirs(&mc);
    // 当作游戏时在工作目录里写一份崩溃报告后以 1 退出。
    let java = fx.root.join("crash-java.cmd");
    std::fs::write(
        &java,
        "@echo off\r\n\
         if \"%~1\"==\"-version\" goto version\r\n\
         echo [12:00:00] [main/INFO]: fake game up\r\n\
         if not exist crash-reports mkdir crash-reports\r\n\
         (echo ---- Minecraft Crash Report ----& echo java.lang.OutOfMemoryError: Java heap space)>crash-reports\\crash-2026-12-02_12.00.00-client.txt\r\n\
         exit /b 1\r\n\
         :version\r\n\
         >&2 echo openjdk version \"17.0.8\" 2023-07-18\r\n\
         >&2 echo OpenJDK 64-Bit Server VM (build 17.0.8+7, mixed mode)\r\n\
         exit /b 0\r\n",
    )
    .unwrap();

    let started = start_trial(&fx.petalfall, java, &work, &logs).await;
    let Ok(trial) = started.result else {
        panic!("试跑应启动成功");
    };
    let finished = trial.finish().await;

    assert!(finished.problems.is_empty(), "{:?}", finished.problems);
    assert_eq!(finished.exit.exit_code, Some(1));
    assert!(finished.exit.crashed);
    let crash = finished.crash.expect("崩溃时应交回诊断");
    assert_eq!(
        crash
            .diagnoses
            .iter()
            .map(|clue| clue.category)
            .collect::<Vec<_>>(),
        [petalfall_launch::CrashCategory::OutOfMemory]
    );
    let session_log = logs.join(petalfall_launch::logfile::LATEST_LOG);
    let report = work
        .join("crash-reports")
        .join("crash-2026-12-02_12.00.00-client.txt");
    assert_eq!(
        crash
            .scanned_files
            .iter()
            .map(|file| (file.kind, file.path.clone()))
            .collect::<Vec<_>>(),
        [
            (
                crate::crashdiag::CrashSource::SessionLog,
                session_log.display().to_string()
            ),
            (
                crate::crashdiag::CrashSource::CrashReport,
                report.display().to_string()
            ),
        ]
    );
    let tail = petalfall_launch::read_log_tail(&session_log, 1 << 20, 100)
        .await
        .unwrap();
    assert_eq!(
        tail.ended.map(|ended| ended.outcome),
        Some(SessionOutcome::Crashed)
    );
    assert!(!mc.join("crash-reports").exists());
    assert_instance_untouched(&fx, &mc).await;
}

#[tokio::test]
async fn signed_pack_java_major_raises_minimum_java_requirement() {
    use crate::pack_signed::{BINDING_SCHEMA, SignedBinding, SignedMode, write_binding};

    assert_eq!(effective_java_major(17, None), 17);
    assert_eq!(effective_java_major(17, Some(21)), 21);
    assert_eq!(effective_java_major(21, Some(17)), 21);

    let fx = fixture();
    let mc = fx.root.join(".minecraft");
    install_version(&mc, 17, true);
    let version_dir = mc.join("versions").join(VERSION);
    let binding = SignedBinding {
        schema: BINDING_SCHEMA,
        manifest_url: "https://pack.example.com/manifest.json".into(),
        signer: "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3".into(),
        epoch: 1,
        next_key: None,
        backup_keys: Vec::new(),
        mode: SignedMode::Auto,
        groups: Vec::new(),
        known_groups: Vec::new(),
        confirmed_hosts: vec!["pack.example.com".into()],
        allow_lan: false,
        paused: false,
        applied: None,
        recommended_memory_mb: Some(4096),
        java_major: Some(21),
        subscribed_at: 1_767_225_600,
        checked_at_ms: None,
    };
    write_binding(&version_dir, &binding).await.unwrap();

    // 游戏版本 JSON 仅要求 Java 17，但签名整合包绑定要求 Java 21：指定 Java 17 应判过旧且提示要求 21。
    let (result, _) = launch(&fx.petalfall, fake_java(&fx.root, 17, 0)).await;
    let failure = expect_failure(result);
    assert_eq!(failure.code, FailureCode::JavaTooOld);
    assert_eq!(failure.params.get("current"), Some(&Value::from(17)));
    assert_eq!(failure.params.get("major"), Some(&Value::from(21)));

    // 换用 Java 21 满足取大后的下限，可顺利启动并正常退出。
    let _ = play_to_exit(&fx.petalfall, VERSION, complete_fake_java(&fx.root, 21, 0)).await;
}
