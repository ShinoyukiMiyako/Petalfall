use super::*;
use crate::layout::GameLayout;

fn layout() -> GameLayout {
    GameLayout::new(PathBuf::from("/mc"))
}

#[test]
fn classify_covers_three_forms() {
    assert_eq!(
        classify_data_value("[net.minecraft:client:1.20.1:mappings@txt]"),
        DataValue::Coordinate("net.minecraft:client:1.20.1:mappings@txt".into())
    );
    assert_eq!(
        classify_data_value("'1.20.1-20230612'"),
        DataValue::Literal("1.20.1-20230612".into())
    );
    assert_eq!(
        classify_data_value("/data/client.lzma"),
        DataValue::ExtractedFile("/data/client.lzma".into())
    );
    assert_eq!(
        classify_data_value("client"),
        DataValue::Literal("client".into())
    );
}

#[test]
fn resolve_data_collapses_to_client_side() {
    let mut data = BTreeMap::new();
    data.insert(
        "MOJMAPS".to_string(),
        SidedData {
            client: "[net.minecraft:client:1.20.1:mappings@txt]".into(),
            server: "[net.minecraft:server:1.20.1:mappings@txt]".into(),
        },
    );
    data.insert(
        "MCP_VERSION".to_string(),
        SidedData {
            client: "'20230612.114412'".into(),
            server: "'20230612.114412'".into(),
        },
    );
    let mut extracted = BTreeMap::new();
    extracted.insert(
        "/data/client.lzma".to_string(),
        PathBuf::from("/tmp/0-client.lzma"),
    );
    data.insert(
        "BINPATCH".to_string(),
        SidedData {
            client: "/data/client.lzma".into(),
            server: "/data/server.lzma".into(),
        },
    );

    let resolved = resolve_data(&data, "client", &layout(), &extracted).unwrap();
    // 坐标解析成客户端 mappings 的库路径。
    let expected_mojmaps = layout()
        .library_path_for_coordinate("net.minecraft:client:1.20.1:mappings@txt")
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert_eq!(resolved["MOJMAPS"], expected_mojmaps);
    assert_eq!(resolved["MCP_VERSION"], "20230612.114412");
    assert_eq!(resolved["BINPATCH"], "/tmp/0-client.lzma");
}

#[test]
fn replace_placeholders_substitutes_and_errors_on_unknown() {
    let mut values = BTreeMap::new();
    values.insert("ROOT".to_string(), "/mc".to_string());
    values.insert("SIDE".to_string(), "client".to_string());
    assert_eq!(
        replace_placeholders("{ROOT}/config-{SIDE}.txt", &values).unwrap(),
        "/mc/config-client.txt"
    );
    let err = replace_placeholders("{NOPE}", &values).unwrap_err();
    assert!(matches!(err, Error::DataKeyMissing { key } if key == "NOPE"));
}

#[test]
fn substitute_arg_resolves_bracket_coordinate() {
    let values = BTreeMap::new();
    let got = substitute_arg(
        "[de.oceanlabs.mcp:mcp_config:1.20.1@zip]",
        &values,
        &layout(),
    )
    .unwrap();
    let expected = layout()
        .library_path_for_coordinate("de.oceanlabs.mcp:mcp_config:1.20.1@zip")
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert_eq!(got, expected);
}

#[test]
fn build_classpath_orders_classpath_then_jar() {
    let cp = vec!["a.b:one:1".to_string(), "a.b:two:2".to_string()];
    let got = build_classpath("a.b:main:3", &cp, &layout()).unwrap();
    let sep = classpath_separator().to_string();
    let p = |c: &str| {
        layout()
            .library_path_for_coordinate(c)
            .unwrap()
            .to_string_lossy()
            .into_owned()
    };
    let expected = [p("a.b:one:1"), p("a.b:two:2"), p("a.b:main:3")].join(&sep);
    assert_eq!(got, expected);
}

/// 处理器参数、data 表与 classpath 里的坐标有能走出库目录的段时，与下载计划一样报路径越界
/// （命令层 install_unsafe_path），不混进「坐标非法」；缺段的坐标仍报坐标非法。
#[test]
fn processor_coordinates_escaping_the_libraries_dir_report_unsafe_path() {
    let l = layout();
    let values = BTreeMap::new();
    let escaping = "evil:..:1";
    let is_unsafe = |result: Result<String>| match result {
        Err(Error::UnsafePath { entry, problem, .. }) => {
            assert_eq!(entry, format!("库 {escaping}"));
            assert_eq!(problem, petalfall_version::UnsafePath::DotSegment);
        }
        other => panic!("应报路径越界，实际：{other:?}"),
    };
    is_unsafe(substitute_arg(&format!("[{escaping}]"), &values, &l));
    is_unsafe(build_classpath(escaping, &[], &l));
    is_unsafe(build_classpath("a.b:main:3", &[escaping.to_owned()], &l));
    let data = BTreeMap::from([(
        "MAPPINGS".to_owned(),
        SidedData {
            client: format!("[{escaping}]"),
            server: String::new(),
        },
    )]);
    is_unsafe(
        resolve_data(&data, "client", &l, &BTreeMap::new())
            .map(|values| values["MAPPINGS"].clone()),
    );

    assert!(matches!(
        substitute_arg("[only:two]", &values, &l),
        Err(Error::InvalidLibraryCoordinate { name }) if name == "only:two"
    ));
}

#[test]
fn parse_main_class_handles_plain_and_continuation() {
    let manifest = "Manifest-Version: 1.0\r\nMain-Class: net.minecraftforge.installertools.ConsoleTool\r\n\r\n";
    assert_eq!(
        parse_main_class(manifest).as_deref(),
        Some("net.minecraftforge.installertools.ConsoleTool")
    );
    // 72 列续行：值被折成两行。
    let wrapped = "Main-Class: com.example.verylongpackage.name.that.wraps.Over\n Seventy\n";
    assert_eq!(
        parse_main_class(wrapped).as_deref(),
        Some("com.example.verylongpackage.name.that.wraps.OverSeventy")
    );
    assert!(parse_main_class("Manifest-Version: 1.0\n").is_none());
}

#[test]
fn side_applies_default_and_filtered() {
    assert!(side_applies(None, "client"));
    assert!(side_applies(Some(&vec!["client".into()]), "client"));
    assert!(!side_applies(Some(&vec!["server".into()]), "client"));
}

#[test]
fn installer_url_builders() {
    assert_eq!(
        forge_installer_url("1.20.1", "47.2.0"),
        "https://maven.minecraftforge.net/net/minecraftforge/forge/1.20.1-47.2.0/forge-1.20.1-47.2.0-installer.jar"
    );
    assert_eq!(
        neoforge_installer_url("21.0.167"),
        "https://maven.neoforged.net/releases/net/neoforged/neoforge/21.0.167/neoforge-21.0.167-installer.jar"
    );
    assert_eq!(
        neoforge_installer_url("47.1.106"),
        "https://maven.neoforged.net/releases/net/neoforged/forge/1.20.1-47.1.106/forge-1.20.1-47.1.106-installer.jar"
    );
}

#[test]
fn parse_representative_install_profile() {
    // 精简自真实 1.20.1 Forge install_profile.json 的关键结构。
    let json = r#"{
            "spec": 1,
            "profile": "forge",
            "version": "1.20.1-forge-47.2.0",
            "minecraft": "1.20.1",
            "json": "/version.json",
            "path": "net.minecraftforge:forge:1.20.1-47.2.0",
            "data": {
                "BINPATCH": {"client": "/data/client.lzma", "server": "/data/server.lzma"},
                "MOJMAPS": {"client": "[net.minecraft:client:1.20.1:mappings@txt]", "server": "[net.minecraft:server:1.20.1:mappings@txt]"}
            },
            "processors": [
                {
                    "sides": ["client"],
                    "jar": "net.minecraftforge:installertools:1.3.0",
                    "classpath": ["net.minecraftforge:installertools:1.3.0", "net.sf.jopt-simple:jopt-simple:5.0.4"],
                    "args": ["--task", "MCP_DATA", "--input", "[de.oceanlabs.mcp:mcp_config:1.20.1@zip]", "--output", "{MOJMAPS}"],
                    "outputs": {}
                },
                {
                    "jar": "net.minecraftforge:jarsplitter:1.1.4",
                    "args": ["--input", "{MINECRAFT_JAR}", "--output", "{BINPATCH}"]
                }
            ],
            "libraries": [
                {"name": "net.minecraftforge:installertools:1.3.0",
                 "downloads": {"artifact": {"path": "net/minecraftforge/installertools/1.3.0/installertools-1.3.0.jar", "sha1": "aa", "size": 10, "url": "https://maven.minecraftforge.net/x.jar"}}}
            ]
        }"#;
    let profile: InstallProfile = serde_json::from_str(json).unwrap();
    assert_eq!(profile.version.as_deref(), Some("1.20.1-forge-47.2.0"));
    assert_eq!(profile.minecraft.as_deref(), Some("1.20.1"));
    assert_eq!(profile.processors.len(), 2);
    assert_eq!(profile.libraries.len(), 1);
    // 第一个处理器限定 client，第二个无 sides（两侧都跑）。
    assert!(side_applies(profile.processors[0].sides.as_ref(), "client"));
    assert!(side_applies(profile.processors[1].sides.as_ref(), "server"));

    // 端到端组一遍 client 侧的第一个处理器 args（不含真正 java 执行）。
    let mut extracted = BTreeMap::new();
    extracted.insert(
        "/data/client.lzma".to_string(),
        PathBuf::from("/tmp/0-client.lzma"),
    );
    let mut values = resolve_data(&profile.data, "client", &layout(), &extracted).unwrap();
    values.insert(
        "MINECRAFT_JAR".to_string(),
        "/mc/versions/1.20.1/1.20.1.jar".to_string(),
    );

    let p0 = &profile.processors[0];
    let args: Vec<String> = p0
        .args
        .iter()
        .map(|a| substitute_arg(a, &values, &layout()).unwrap())
        .collect();
    let mojmaps_path = layout()
        .library_path_for_coordinate("net.minecraft:client:1.20.1:mappings@txt")
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let mcp_input = layout()
        .library_path_for_coordinate("de.oceanlabs.mcp:mcp_config:1.20.1@zip")
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert_eq!(
        args,
        vec![
            "--task".to_string(),
            "MCP_DATA".to_string(),
            "--input".to_string(),
            mcp_input,
            "--output".to_string(),
            mojmaps_path,
        ]
    );
}

/// 造一个 legacy 风格的 installer：install_profile 声明通用 jar 坐标与 zip 内路径，
/// versionInfo 内联版本 JSON（inheritsFrom 原版）。无处理器，不需要 java。
fn legacy_installer_bytes() -> Vec<u8> {
    use std::io::Write;
    let profile = serde_json::json!({
        "install": {
            "path": "net.minecraftforge:forge:1.12.2-14.23.5.2860",
            "filePath": "/forge-universal.jar"
        },
        "versionInfo": {
            "id": "1.12.2-forge-14.23.5.2860",
            "inheritsFrom": "1.12.2",
            "mainClass": "net.minecraft.launchwrapper.Launch",
            "libraries": [{ "name": "net.minecraftforge:forge:1.12.2-14.23.5.2860" }]
        }
    });
    let mut buf = Vec::new();
    {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
        let opts: zip::write::FileOptions<'_, ()> =
            zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
        writer.start_file("install_profile.json", opts).unwrap();
        writer
            .write_all(serde_json::to_string(&profile).unwrap().as_bytes())
            .unwrap();
        writer.start_file("forge-universal.jar", opts).unwrap();
        writer.write_all(b"universal-jar").unwrap();
        writer.finish().unwrap();
    }
    buf
}

fn sha1_hex(bytes: &[u8]) -> String {
    use sha1::{Digest, Sha1};
    base16ct::lower::encode_string(&Sha1::digest(bytes))
}

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    client: reqwest::Client,
    pool: petalfall_download::DownloadPool,
    layout: GameLayout,
    runtime: petalfall_version::RuntimeContext,
    policy: petalfall_base::retry::RetryPolicy,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let client = petalfall_base::http::build_client().unwrap();
    let pool = petalfall_download::DownloadPool::new(
        petalfall_download::Downloader::with_defaults(client.clone()),
        2,
    );
    Fixture {
        layout: GameLayout::new(&root),
        root,
        _dir: dir,
        client,
        pool,
        runtime: petalfall_version::RuntimeContext::new(
            petalfall_version::OsName::Windows,
            "x86_64",
            64,
        ),
        policy: petalfall_base::retry::RetryPolicy {
            max_attempts: 1,
            initial_delay: std::time::Duration::from_millis(1),
            max_delay: std::time::Duration::from_millis(1),
            multiplier: 1.0,
            jitter: false,
        },
    }
}

/// 按实例安装：installer 内嵌的版本 JSON 原样交回、不写 versions/<forge id>/；通用 jar 解到库目录；
/// 安装成功后 installer 与空的缓存目录被清掉。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn install_for_instance_returns_embedded_json_and_discards_installer() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    let installer = legacy_installer_bytes();
    Mock::given(method("GET"))
        .and(path("/forge-installer.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(installer.clone()))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/forge-installer.jar.sha1"))
        .respond_with(ResponseTemplate::new(200).set_body_string(format!(
            "{}
",
            sha1_hex(&installer)
        )))
        .mount(&server)
        .await;

    let f = fixture();
    let entered = std::sync::Mutex::new(Vec::new());
    let record = |phase: InstallPhase| entered.lock().unwrap().push(phase);
    let cx = InstallContext::new(&f.client, &f.pool, &f.layout, &f.runtime, &f.policy)
        .with_phases(Some(&record));
    let (embedded, summary) = ForgeInstaller::new(cx, "java")
        .install_for_instance(&format!("{}/forge-installer.jar", server.uri()), "周末生存")
        .await
        .unwrap();

    assert_eq!(embedded.inherits_from.as_deref(), Some("1.12.2"));
    assert_eq!(summary.id, "1.12.2-forge-14.23.5.2860");
    assert_eq!(summary.processors, 0);
    // 旧版没有处理器，处理器这一步也照报，步号不断档；下载那一段不报步骤。
    assert_eq!(
        entered.into_inner().unwrap(),
        vec![InstallPhase::LoaderProcessors]
    );
    assert!(
        !f.layout.version_dir("1.12.2-forge-14.23.5.2860").exists(),
        "按实例安装不应另建 forge 版本目录"
    );
    let universal = f
        .layout
        .library_path_for_coordinate("net.minecraftforge:forge:1.12.2-14.23.5.2860")
        .unwrap();
    assert_eq!(std::fs::read(universal).unwrap(), b"universal-jar");
    assert!(
        !f.root
            .join(concat!(".", petalfall_base::app_slug!(), "-cache"))
            .exists(),
        "用完的 installer 与空缓存目录应被清掉"
    );
}

/// 上次安装失败后留在缓存里的 installer 与 Maven 侧 sha1 一致：直接复用，不再下载。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cached_installer_matching_maven_sha1_is_reused() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    let installer = legacy_installer_bytes();
    Mock::given(method("GET"))
        .and(path("/forge-installer.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(installer.clone()))
        .expect(0)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/forge-installer.jar.sha1"))
        .respond_with(ResponseTemplate::new(200).set_body_string(sha1_hex(&installer)))
        .expect(1)
        .mount(&server)
        .await;

    let f = fixture();
    let cache = f
        .root
        .join(concat!(".", petalfall_base::app_slug!(), "-cache"));
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(cache.join("forge-installer.jar"), &installer).unwrap();

    let cx = InstallContext::new(&f.client, &f.pool, &f.layout, &f.runtime, &f.policy);
    ForgeInstaller::new(cx, "java")
        .install_for_instance(&format!("{}/forge-installer.jar", server.uri()), "x")
        .await
        .unwrap();
}

/// 第一个源的 `.sha1` 是错误页：换下一个源取到校验值，缓存里的 installer 照样复用，不重下。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_garbled_sha1_page_moves_on_to_the_next_source() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    let installer = legacy_installer_bytes();
    Mock::given(method("GET"))
        .and(path("/forge-installer.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(installer.clone()))
        .expect(0)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/garbled"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>维护中</html>"))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/clean"))
        .respond_with(ResponseTemplate::new(200).set_body_string(sha1_hex(&installer)))
        .expect(1)
        .mount(&server)
        .await;

    let f = fixture();
    let cache = f
        .root
        .join(concat!(".", petalfall_base::app_slug!(), "-cache"));
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(cache.join("forge-installer.jar"), &installer).unwrap();

    let cx = InstallContext::new(&f.client, &f.pool, &f.layout, &f.runtime, &f.policy);
    ForgeInstaller::new(cx, "java")
        .with_sources(crate::net::tests::plan_between(
            &server, "/garbled", "/clean",
        ))
        .install_for_instance(&format!("{}/forge-installer.jar", server.uri()), "x")
        .await
        .unwrap();
}

/// 另一个 Forge 安装正在跑处理器时，新的安装下完文件就原地等着；前一个结束后它照常装完。等待中取消立刻以
/// 已取消返回。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_install_waits_for_the_running_one_and_can_be_cancelled_meanwhile() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    let installer = legacy_installer_bytes();
    Mock::given(method("GET"))
        .and(path("/forge-installer.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(installer.clone()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/forge-installer.jar.sha1"))
        .respond_with(ResponseTemplate::new(200).set_body_string(sha1_hex(&installer)))
        .mount(&server)
        .await;
    let url = format!("{}/forge-installer.jar", server.uri());
    let f = fixture();

    let running = FORGE_INSTALL.lock().await;
    let token = CancellationToken::new();
    let cancelled = {
        let cx = InstallContext::new(&f.client, &f.pool, &f.layout, &f.runtime, &f.policy)
            .with_cancel(Some(&token));
        let forge = ForgeInstaller::new(cx, "java");
        let attempt = forge.install_for_instance(&url, "排队的");
        tokio::pin!(attempt);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(200), &mut attempt)
                .await
                .is_err(),
            "前一个安装没结束时不该开始"
        );
        token.cancel();
        attempt.await.unwrap_err()
    };
    assert!(
        matches!(
            cancelled,
            Error::Download(petalfall_download::Error::Cancelled)
        ),
        "实际：{cancelled:?}"
    );

    let cx = InstallContext::new(&f.client, &f.pool, &f.layout, &f.runtime, &f.policy);
    let forge = ForgeInstaller::new(cx, "java");
    let waiting = forge.install_for_instance(&url, "后来的");
    tokio::pin!(waiting);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(200), &mut waiting)
            .await
            .is_err()
    );
    drop(running);
    let (_, summary) = waiting.await.unwrap();
    assert_eq!(summary.id, "1.12.2-forge-14.23.5.2860");
    assert!(!server.received_requests().await.unwrap().is_empty());
}

/// 调用方在准备 Java 之前先排队：排队一步在轮到之前就报出来，前一个安装没结束时一直等着，等待中照样能取消。
/// 拿到的凭据交给安装器，安装器不再自己排（锁不可重入，再排就永远等不到），装完凭据随安装器放下。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_taken_ahead_reports_the_queue_and_is_handed_to_the_installer() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    let installer = legacy_installer_bytes();
    Mock::given(method("GET"))
        .and(path("/forge-installer.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(installer.clone()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/forge-installer.jar.sha1"))
        .respond_with(ResponseTemplate::new(200).set_body_string(sha1_hex(&installer)))
        .mount(&server)
        .await;
    let url = format!("{}/forge-installer.jar", server.uri());
    let f = fixture();
    let entered = std::sync::Mutex::new(Vec::new());
    let record = |phase: InstallPhase| entered.lock().unwrap().push(phase);
    let running = FORGE_INSTALL.lock().await;

    let token = CancellationToken::new();
    let cx = InstallContext::new(&f.client, &f.pool, &f.layout, &f.runtime, &f.policy)
        .with_cancel(Some(&token))
        .with_phases(Some(&record));
    let attempt = ForgeTurn::acquire(&cx);
    tokio::pin!(attempt);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(200), &mut attempt)
            .await
            .is_err(),
        "前一个安装没结束时不该轮到"
    );
    token.cancel();
    assert!(matches!(
        attempt.await.err(),
        Some(Error::Download(petalfall_download::Error::Cancelled))
    ));
    assert_eq!(*entered.lock().unwrap(), [InstallPhase::LoaderQueue]);
    entered.lock().unwrap().clear();

    let cx = InstallContext::new(&f.client, &f.pool, &f.layout, &f.runtime, &f.policy)
        .with_phases(Some(&record));
    let waiting = ForgeTurn::acquire(&cx);
    tokio::pin!(waiting);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(200), &mut waiting)
            .await
            .is_err()
    );
    assert_eq!(*entered.lock().unwrap(), [InstallPhase::LoaderQueue]);
    drop(running);
    let turn = waiting.await.unwrap();
    assert!(
        FORGE_INSTALL.try_lock().is_err(),
        "凭据在手时别的安装进不来"
    );

    let (_, summary) = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        ForgeInstaller::new(cx, "java")
            .with_turn(turn)
            .install_for_instance(&url, "排队的"),
    )
    .await
    .expect("带着凭据的安装器不该再排队")
    .unwrap();
    assert_eq!(summary.id, "1.12.2-forge-14.23.5.2860");
    assert_eq!(
        *entered.lock().unwrap(),
        [InstallPhase::LoaderQueue, InstallPhase::LoaderProcessors]
    );
    // 同一 crate 里别的用例也排这把锁，只能等它空出来，不能要求此刻就是空的。
    drop(
        tokio::time::timeout(std::time::Duration::from_secs(30), FORGE_INSTALL.lock())
            .await
            .expect("安装器放下后凭据应随之放下"),
    );
}

/// 两份下载占着缓存里同一个 installer：先装完的一份不删它，后一份装完才删，连同空了的缓存目录。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shared_installer_is_discarded_only_by_the_last_holder() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    let installer = legacy_installer_bytes();
    Mock::given(method("GET"))
        .and(path("/forge-installer.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(installer.clone()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/forge-installer.jar.sha1"))
        .respond_with(ResponseTemplate::new(200).set_body_string(sha1_hex(&installer)))
        .mount(&server)
        .await;
    let url = format!("{}/forge-installer.jar", server.uri());
    let f = fixture();
    let cache = f
        .root
        .join(concat!(".", petalfall_base::app_slug!(), "-cache"));
    let cached = cache.join("forge-installer.jar");

    let cx = InstallContext::new(&f.client, &f.pool, &f.layout, &f.runtime, &f.policy);
    let first = download_forge(cx, None, &url).await.unwrap();
    let second = download_forge(cx, None, &url).await.unwrap();
    let forge = ForgeInstaller::new(cx, "java");

    let (_, summary) = forge.finish_for_instance(first, "先装完的").await.unwrap();
    assert_eq!(summary.id, "1.12.2-forge-14.23.5.2860");
    assert_eq!(
        std::fs::read(&cached).unwrap(),
        installer,
        "另一份下载还占着，installer 不该被删"
    );

    forge.finish_for_instance(second, "后装完的").await.unwrap();
    assert!(!cached.exists(), "最后一份装完应删掉 installer");
    assert!(!cache.exists(), "空了的缓存目录应一并清掉");
}

/// 按给定条目造一个 installer zip，写到 `dir/installer.jar`。
fn write_installer(dir: &Path, entries: &[(&str, &[u8])]) -> PathBuf {
    use std::io::Write;
    let path = dir.join("installer.jar");
    let mut writer = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    let opts: zip::write::FileOptions<'_, ()> =
        zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, bytes) in entries {
        writer.start_file(*name, opts).unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap();
    path
}

/// 1.13 到 1.16.5 的 installer（以及重新打包过的 1.12.2 推荐版）把 Forge 自己的 jar 放在
/// installer 的 `maven/` 下，库条目的下载地址留空：这些库从 installer 里解出来，不去下载。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn libraries_with_an_empty_url_are_extracted_from_the_installer() {
    let universal: &[u8] = b"forge-universal-bytes";
    let shim: &[u8] = b"forge-shim";
    let universal_path =
        "net/minecraftforge/forge/1.16.5-36.2.39/forge-1.16.5-36.2.39-universal.jar";
    let shim_path = "net/minecraftforge/forge/1.16.5-36.2.39/forge-1.16.5-36.2.39.jar";
    let profile = serde_json::json!({
        "spec": 0,
        "version": "1.16.5-forge-36.2.39",
        "minecraft": "1.16.5",
        "json": "/version.json",
        "data": {},
        "processors": [],
        "libraries": [{
            "name": "net.minecraftforge:forge:1.16.5-36.2.39:universal",
            "downloads": {"artifact": {
                "path": universal_path, "url": "",
                "sha1": sha1_hex(universal), "size": universal.len()
            }}
        }]
    });
    let version = serde_json::json!({
        "id": "1.16.5-forge-36.2.39",
        "inheritsFrom": "1.16.5",
        "mainClass": "cpw.mods.modlauncher.Launcher",
        "libraries": [{
            "name": "net.minecraftforge:forge:1.16.5-36.2.39",
            "downloads": {"artifact": {
                "path": shim_path, "url": "",
                "sha1": sha1_hex(shim), "size": shim.len()
            }}
        }]
    });
    let f = fixture();
    let installer = write_installer(
        &f.root,
        &[
            ("install_profile.json", profile.to_string().as_bytes()),
            ("version.json", version.to_string().as_bytes()),
            (&format!("maven/{universal_path}"), universal),
            (&format!("maven/{shim_path}"), shim),
        ],
    );

    let cx = InstallContext::new(&f.client, &f.pool, &f.layout, &f.runtime, &f.policy);
    let summary = ForgeInstaller::new(cx, "java")
        .install_from_installer(&installer)
        .await
        .unwrap();

    assert_eq!(summary.id, "1.16.5-forge-36.2.39");
    assert_eq!(summary.libraries, 0, "没有需要下载的库");
    assert_eq!(
        std::fs::read(f.layout.library_path(universal_path)).unwrap(),
        universal
    );
    assert_eq!(
        std::fs::read(f.layout.library_path(shim_path)).unwrap(),
        shim
    );
}

/// 重新安装加载器靠这一步补回文件：盘上被删掉的、被改坏的自带库都要从 installer 里重新解出来。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installing_again_restores_deleted_and_corrupted_bundled_libraries() {
    let universal: &[u8] = b"forge-universal-bytes";
    let shim: &[u8] = b"forge-shim";
    let universal_path =
        "net/minecraftforge/forge/1.16.5-36.2.39/forge-1.16.5-36.2.39-universal.jar";
    let shim_path = "net/minecraftforge/forge/1.16.5-36.2.39/forge-1.16.5-36.2.39.jar";
    let artifact = |name: &str, path: &str, bytes: &[u8]| {
        serde_json::json!({
            "name": name,
            "downloads": {"artifact": {
                "path": path, "url": "", "sha1": sha1_hex(bytes), "size": bytes.len()
            }}
        })
    };
    let profile = serde_json::json!({
        "spec": 0,
        "version": "1.16.5-forge-36.2.39",
        "minecraft": "1.16.5",
        "json": "/version.json",
        "data": {},
        "processors": [],
        "libraries": [artifact(
            "net.minecraftforge:forge:1.16.5-36.2.39:universal",
            universal_path,
            universal
        )]
    });
    let version = serde_json::json!({
        "id": "1.16.5-forge-36.2.39",
        "inheritsFrom": "1.16.5",
        "mainClass": "cpw.mods.modlauncher.Launcher",
        "libraries": [artifact("net.minecraftforge:forge:1.16.5-36.2.39", shim_path, shim)]
    });
    let f = fixture();
    let installer = write_installer(
        &f.root,
        &[
            ("install_profile.json", profile.to_string().as_bytes()),
            ("version.json", version.to_string().as_bytes()),
            (&format!("maven/{universal_path}"), universal),
            (&format!("maven/{shim_path}"), shim),
        ],
    );
    let cx = InstallContext::new(&f.client, &f.pool, &f.layout, &f.runtime, &f.policy);
    ForgeInstaller::new(cx, "java")
        .install_from_installer(&installer)
        .await
        .unwrap();

    let corrupted: Vec<u8> = universal.iter().map(|b| b ^ 0xff).collect();
    std::fs::write(f.layout.library_path(universal_path), corrupted).unwrap();
    std::fs::remove_file(f.layout.library_path(shim_path)).unwrap();
    ForgeInstaller::new(cx, "java")
        .install_from_installer(&installer)
        .await
        .unwrap();

    assert_eq!(
        std::fs::read(f.layout.library_path(universal_path)).unwrap(),
        universal
    );
    assert_eq!(
        std::fs::read(f.layout.library_path(shim_path)).unwrap(),
        shim
    );
}

/// 1.20.4 起 version.json 把补丁后的 `:client` jar 也列成地址留空的库，installer 的 `maven/` 下
/// 却没有它：它要等处理器生成。解库这一步不能因此报条目缺失，那样这些版本一次都装不上；
/// 处理器没生成出来时由随后的补全报加载器自带库缺失。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_library_left_for_the_processors_is_not_required_in_the_installer() {
    let patched: &[u8] = b"patched-client";
    let patched_path = "net/minecraftforge/forge/1.21.1-52.0.30/forge-1.21.1-52.0.30-client.jar";
    let library = serde_json::json!({
        "name": "net.minecraftforge:forge:1.21.1-52.0.30:client",
        "downloads": {"artifact": {
            "path": patched_path, "url": "",
            "sha1": sha1_hex(patched), "size": patched.len()
        }}
    });
    let profile = serde_json::json!({
        "spec": 1,
        "version": "1.21.1-forge-52.0.30",
        "minecraft": "1.21.1",
        "json": "/version.json",
        "data": {},
        "processors": [],
        "libraries": []
    });
    let version = serde_json::json!({
        "id": "1.21.1-forge-52.0.30",
        "inheritsFrom": "1.21.1",
        "mainClass": "net.minecraftforge.bootstrap.ForgeBootstrap",
        "libraries": [library]
    });
    let f = fixture();
    let installer = write_installer(
        &f.root,
        &[
            ("install_profile.json", profile.to_string().as_bytes()),
            ("version.json", version.to_string().as_bytes()),
        ],
    );

    let cx = InstallContext::new(&f.client, &f.pool, &f.layout, &f.runtime, &f.policy);
    let summary = ForgeInstaller::new(cx, "java")
        .install_from_installer(&installer)
        .await
        .unwrap();

    assert_eq!(summary.id, "1.21.1-forge-52.0.30");
    assert_eq!(summary.libraries, 0, "这个库没有地址，不进下载批次");
    assert!(
        !f.layout.library_path(patched_path).exists(),
        "它只能由处理器生成，解库这一步什么都不写"
    );
}

/// installer 自带库的路径与 sha1 出自同一份远端文件，sha1 拦不住越界：直给的路径或由坐标算出的
/// 路径能走出库目录时报路径越界，库目录外什么都不写。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bundled_libraries_escaping_the_libraries_dir_are_rejected() {
    let payload: &[u8] = b"escaped-bytes";
    let cases = [
        (
            serde_json::json!({
                "name": "net.minecraftforge:forge:1.16.5-36.2.39",
                "downloads": {"artifact": {
                    "path": "../escaped.jar", "url": "",
                    "sha1": sha1_hex(payload), "size": payload.len()
                }}
            }),
            "maven/../escaped.jar",
        ),
        (
            serde_json::json!({
                "name": "evil:x:1/../../../escaped",
                "downloads": {"artifact": {
                    "url": "", "sha1": sha1_hex(payload), "size": payload.len()
                }}
            }),
            "maven/evil/x/1/../../../escaped/x-1/../../../escaped.jar",
        ),
    ];
    for (library, entry) in cases {
        let profile = serde_json::json!({
            "spec": 0,
            "version": "1.16.5-forge-36.2.39",
            "minecraft": "1.16.5",
            "json": "/version.json",
            "data": {},
            "processors": [],
            "libraries": [library]
        });
        let version = serde_json::json!({
            "id": "1.16.5-forge-36.2.39", "inheritsFrom": "1.16.5", "libraries": []
        });
        let f = fixture();
        let installer = write_installer(
            &f.root,
            &[
                ("install_profile.json", profile.to_string().as_bytes()),
                ("version.json", version.to_string().as_bytes()),
                (entry, payload),
            ],
        );

        let cx = InstallContext::new(&f.client, &f.pool, &f.layout, &f.runtime, &f.policy);
        let err = ForgeInstaller::new(cx, "java")
            .install_from_installer(&installer)
            .await
            .unwrap_err();

        assert!(
            matches!(err, Error::UnsafePath { .. }),
            "{entry}：实际 {err:?}"
        );
        assert!(
            !f.root.join("escaped.jar").exists(),
            "{entry}：库目录外不该写出文件"
        );
        assert!(
            !f.layout.libraries_dir().exists(),
            "{entry}：库目录里也不该有东西"
        );
    }
}

/// install_profile 与 versionInfo 里的版本 id、游戏版本原样拼进 versions/<id>/：能走出版本目录的
/// 一律报路径越界，什么都不写。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_version_ids_escaping_the_versions_dir_are_rejected() {
    let modern = |version: &str, minecraft: &str| {
        let profile = serde_json::json!({
            "spec": 0, "version": version, "minecraft": minecraft, "json": "/version.json",
            "data": {}, "processors": [], "libraries": []
        });
        let embedded =
            serde_json::json!({ "id": version, "inheritsFrom": minecraft, "libraries": [] });
        vec![
            (
                "install_profile.json".to_owned(),
                profile.to_string().into_bytes(),
            ),
            ("version.json".to_owned(), embedded.to_string().into_bytes()),
        ]
    };
    let legacy = |id: &str| {
        let profile = serde_json::json!({
            "install": {
                "path": "net.minecraftforge:forge:1.7.10-10.13.4.1614-1.7.10",
                "filePath": "forge-universal.jar",
                "minecraft": "1.7.10",
                "target": id
            },
            "versionInfo": { "id": id, "inheritsFrom": "1.7.10", "libraries": [] }
        });
        vec![
            (
                "install_profile.json".to_owned(),
                profile.to_string().into_bytes(),
            ),
            ("forge-universal.jar".to_owned(), b"universal".to_vec()),
        ]
    };
    let cases = [
        (r"..\escaped", modern(r"..\escaped", "1.16.5")),
        ("../escaped", modern("../escaped", "1.16.5")),
        ("../escaped", modern("1.16.5-forge-36.2.39", "../escaped")),
        ("../escaped", legacy("../escaped")),
    ];
    for (bad, entries) in cases {
        let f = fixture();
        let named: Vec<(&str, &[u8])> = entries
            .iter()
            .map(|(n, b)| (n.as_str(), b.as_slice()))
            .collect();
        let installer = write_installer(&f.root, &named);
        let cx = InstallContext::new(&f.client, &f.pool, &f.layout, &f.runtime, &f.policy);
        let err = ForgeInstaller::new(cx, "java")
            .install_from_installer(&installer)
            .await
            .unwrap_err();

        assert!(
            matches!(&err, Error::UnsafePath { path, .. } if path == bad),
            "{bad}：实际 {err:?}"
        );
        assert!(
            !f.root.join("escaped.json").exists(),
            "{bad}：版本目录外不该写出文件"
        );
        assert!(
            !f.root.join("versions").exists(),
            "{bad}：versions 下也不该有东西"
        );
        assert!(!f.layout.libraries_dir().exists(), "{bad}：不该解出任何库");
    }
}

/// data 表里 `/jar 内路径` 的文件名原样拼进临时目录：Windows 上反斜杠也是分隔符，`..` 能藏在
/// 文件名里走出临时目录。这种取值报路径越界，临时目录外什么都不写。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn data_files_escaping_the_scratch_dir_are_rejected() {
    let data_path = r"/data/..\..\..\..\..\escaped.lzma";
    let profile = serde_json::json!({
        "spec": 0, "version": "1.16.5-forge-36.2.39", "minecraft": "1.16.5",
        "json": "/version.json",
        "data": {"BINPATCH": {"client": data_path, "server": data_path}},
        "processors": [], "libraries": []
    });
    let version = serde_json::json!({
        "id": "1.16.5-forge-36.2.39", "inheritsFrom": "1.16.5", "libraries": []
    });
    let f = fixture();
    let installer = write_installer(
        &f.root,
        &[
            ("install_profile.json", profile.to_string().as_bytes()),
            ("version.json", version.to_string().as_bytes()),
            (data_path.trim_start_matches('/'), b"escaped-bytes"),
        ],
    );

    let cx = InstallContext::new(&f.client, &f.pool, &f.layout, &f.runtime, &f.policy);
    let err = ForgeInstaller::new(cx, "java")
        .install_from_installer(&installer)
        .await
        .unwrap_err();

    assert!(
        matches!(
            &err,
            Error::UnsafePath { entry, path, problem: petalfall_version::UnsafePath::Backslash }
                if entry == "Forge 安装器的数据项 BINPATCH" && path == data_path
        ),
        "实际：{err:?}"
    );
    // 校验漏掉时，第一个 `..` 抵掉加了序号前缀的那一段，其余四个把文件从 versions/<id>/ 下的
    // 临时目录送回游戏目录根下。
    assert!(!f.root.join("escaped.lzma").exists());
    assert!(!f.root.join("versions").join("escaped.lzma").exists());
}

/// installer 地址由加载器版本号拼出，版本号可以来自导入的整合包：最后一段原样当缓存文件名，Windows 上
/// 反斜杠也是分隔符，`..` 藏在里面能把下到的文件写到缓存目录之外。这种地址报路径越界，不发请求。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installer_file_names_escaping_the_cache_dir_are_rejected() {
    use wiremock::matchers::any;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"installer".to_vec()))
        .expect(0)
        .mount(&server)
        .await;
    let file_name = r"forge-1.20.1-..\..\..\escaped-installer.jar";
    let f = fixture();
    let cx = InstallContext::new(&f.client, &f.pool, &f.layout, &f.runtime, &f.policy);

    let err = ForgeInstaller::new(cx, "java")
        .install(&format!("{}/{file_name}", server.uri()))
        .await
        .unwrap_err();

    assert!(
        matches!(
            &err,
            Error::UnsafePath { entry, path, problem: petalfall_version::UnsafePath::Backslash }
                if entry == "Forge 安装器的缓存文件名" && path == file_name
        ),
        "实际：{err:?}"
    );
    assert!(!f.root.join("escaped-installer.jar").exists());
    assert!(
        !f.root
            .parent()
            .unwrap()
            .join("escaped-installer.jar")
            .exists()
    );
}

/// installer 里那份 jar 与库条目声明的 sha1 对不上：照实报错，不把坏文件留在库目录里。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_embedded_library_with_a_wrong_sha1_is_rejected() {
    let path = "net/minecraftforge/forge/1.12.2-14.23.5.2860/forge-1.12.2-14.23.5.2860.jar";
    let profile = serde_json::json!({
        "version": "1.12.2-forge-14.23.5.2860",
        "minecraft": "1.12.2",
        "json": "/version.json",
        "processors": [],
        "libraries": [{
            "name": "net.minecraftforge:forge:1.12.2-14.23.5.2860",
            "downloads": {"artifact": {
                "path": path, "url": "", "sha1": "0".repeat(40), "size": 4
            }}
        }]
    });
    let version = serde_json::json!({
        "id": "1.12.2-forge-14.23.5.2860", "inheritsFrom": "1.12.2", "libraries": []
    });
    let f = fixture();
    let installer = write_installer(
        &f.root,
        &[
            ("install_profile.json", profile.to_string().as_bytes()),
            ("version.json", version.to_string().as_bytes()),
            (&format!("maven/{path}"), b"evil"),
        ],
    );

    let cx = InstallContext::new(&f.client, &f.pool, &f.layout, &f.runtime, &f.policy);
    let err = ForgeInstaller::new(cx, "java")
        .install_from_installer(&installer)
        .await
        .unwrap_err();

    assert!(
        matches!(err, Error::Base(petalfall_base::Error::HashMismatch { .. })),
        "实际：{err:?}"
    );
    assert!(!f.layout.library_path(path).exists());
}

/// 1.7.10 到 1.12.2 早期构建的 installer：Forge 库条目带着 Maven 仓库地址，那里却只有
/// `-universal.jar`，照坐标去拉是 404；通用 jar 已经从 installer 里解到这个落点，不该再下载。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn legacy_forge_library_is_not_fetched_over_the_extracted_universal_jar() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(404))
        .expect(0)
        .mount(&server)
        .await;
    let profile = serde_json::json!({
        "install": {
            "path": "net.minecraftforge:forge:1.7.10-10.13.4.1614-1.7.10",
            "filePath": "forge-1.7.10-10.13.4.1614-1.7.10-universal.jar"
        },
        "versionInfo": {
            "id": "1.7.10-Forge10.13.4.1614-1.7.10",
            "inheritsFrom": "1.7.10",
            "mainClass": "net.minecraft.launchwrapper.Launch",
            "libraries": [{
                "name": "net.minecraftforge:forge:1.7.10-10.13.4.1614-1.7.10",
                "url": format!("{}/", server.uri())
            }]
        }
    });
    let f = fixture();
    let installer = write_installer(
        &f.root,
        &[
            ("install_profile.json", profile.to_string().as_bytes()),
            (
                "forge-1.7.10-10.13.4.1614-1.7.10-universal.jar",
                b"universal",
            ),
        ],
    );

    let cx = InstallContext::new(&f.client, &f.pool, &f.layout, &f.runtime, &f.policy);
    ForgeInstaller::new(cx, "java")
        .install_from_installer(&installer)
        .await
        .unwrap();

    let universal = f
        .layout
        .library_path_for_coordinate("net.minecraftforge:forge:1.7.10-10.13.4.1614-1.7.10")
        .unwrap();
    assert_eq!(std::fs::read(universal).unwrap(), b"universal");
}

/// 一个三十秒左右才自己退出的子进程，代替不观察取消令牌、一跑好几秒的处理器。
fn long_running() -> Command {
    #[cfg(windows)]
    let mut command = {
        let mut command = Command::new("ping");
        command.args(["-n", "30", "127.0.0.1"]);
        command
    };
    #[cfg(not(windows))]
    let mut command = {
        let mut command = Command::new("sleep");
        command.arg("30");
        command
    };
    command
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    command
}

fn exits_with(code: u8) -> Command {
    #[cfg(windows)]
    let mut command = Command::new("cmd");
    #[cfg(windows)]
    command.args(["/C", &format!("exit {code}")]);
    #[cfg(not(windows))]
    let mut command = Command::new("sh");
    #[cfg(not(windows))]
    command.args(["-c", &format!("exit {code}")]);
    command
}

#[test]
fn processor_command_is_killed_when_its_handle_is_dropped() {
    assert!(processor_command(Path::new("java")).get_kill_on_drop());
}

/// 取消时正在跑的处理器被结束，而且返回那一刻它已经退出了（调用方紧接着就要释放实例锁）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_kills_the_running_processor_before_returning() {
    let mut child = long_running().spawn().unwrap();
    let token = CancellationToken::new();
    let trigger = token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        trigger.cancel();
    });
    let started = std::time::Instant::now();

    let status = wait_or_kill(&mut child, Some(&token)).await.unwrap();

    assert_eq!(status, None);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(10),
        "应在取消后立刻结束，实际等了 {:?}",
        started.elapsed()
    );
    assert!(
        child.try_wait().unwrap().is_some(),
        "返回时子进程必须已经退出"
    );
}

/// 没有取消时照常等处理器跑完，退出码原样交回；不挂令牌也一样。
#[tokio::test]
async fn a_finished_processor_reports_its_exit_code() {
    let token = CancellationToken::new();
    let mut child = exits_with(3).spawn().unwrap();
    let status = wait_or_kill(&mut child, Some(&token))
        .await
        .unwrap()
        .expect("没有取消，应拿到退出状态");
    assert_eq!(status.code(), Some(3));

    let mut child = exits_with(0).spawn().unwrap();
    let status = wait_or_kill(&mut child, None).await.unwrap().unwrap();
    assert!(status.success());
}

// ---- 处理器：缓存命中、输出收集、占用 ----

const OUT_A: &str = "test:out:1:a";
const OUT_B: &str = "test:out:1:b";
const PROCESSOR_JAR: &str = "test:proc:1";

/// 造一个只有一个处理器的现代 installer：产物 A 用 `{占位符}` 键、产物 B 用 `[坐标]` 键，两种
/// 写法都是官方 installer 认的；期望 sha1 走 data 表里的 `'字面量'`。`args` 原样交给处理器。
fn processor_installer(
    f: &Fixture,
    sha_a: &str,
    sha_b: &str,
    args: serde_json::Value,
    with_outputs: bool,
) -> PathBuf {
    let sided = |value: String| serde_json::json!({ "client": value, "server": value });
    let outputs = if with_outputs {
        serde_json::json!({ "{OUT_A}": "{OUT_A_SHA}", format!("[{OUT_B}]"): "{OUT_B_SHA}" })
    } else {
        serde_json::json!({})
    };
    let profile = serde_json::json!({
        "version": "1.20.1-forge-47.2.0",
        "minecraft": "1.20.1",
        "json": "/version.json",
        "data": {
            "OUT_A": sided(format!("[{OUT_A}]")),
            "OUT_A_SHA": sided(format!("'{sha_a}'")),
            "OUT_B_SHA": sided(format!("'{sha_b}'")),
        },
        "processors": [{
            "sides": ["client"],
            "jar": PROCESSOR_JAR,
            "classpath": [],
            "args": args,
            "outputs": outputs,
        }],
        "libraries": []
    });
    let version = serde_json::json!({
        "id": "1.20.1-forge-47.2.0", "inheritsFrom": "1.20.1", "libraries": []
    });
    write_installer(
        &f.root,
        &[
            ("install_profile.json", profile.to_string().as_bytes()),
            ("version.json", version.to_string().as_bytes()),
        ],
    )
}

fn library(f: &Fixture, coordinate: &str) -> PathBuf {
    f.layout.library_path_for_coordinate(coordinate).unwrap()
}

fn put(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// 处理器 jar 本身：只要 MANIFEST.MF 里有 Main-Class，真正执行的是注入的 java。
fn put_processor_jar(f: &Fixture) {
    use std::io::Write;
    let path = library(f, PROCESSOR_JAR);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut writer = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    let opts: zip::write::FileOptions<'_, ()> =
        zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
    writer.start_file("META-INF/MANIFEST.MF", opts).unwrap();
    writer
        .write_all(b"Manifest-Version: 1.0\r\nMain-Class: test.Processor\r\n\r\n")
        .unwrap();
    writer.finish().unwrap();
}

/// 代替 java 的脚本：往 stdout、stderr 各打一行，再以 `code` 退出。
fn fake_java(dir: &Path, stdout: &str, stderr: &str, code: u8) -> PathBuf {
    #[cfg(windows)]
    {
        let path = dir.join("fake-java.cmd");
        std::fs::write(
            &path,
            // 重定向写在前面：`echo x 1>&2` 会把 x 后面的空格也输出。
            format!("@echo off\r\necho {stdout}\r\n1>&2 echo {stderr}\r\nexit /b {code}\r\n"),
        )
        .unwrap();
        path
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("fake-java");
        std::fs::write(
            &path,
            format!("#!/bin/sh\necho '{stdout}'\necho '{stderr}' 1>&2\nexit {code}\n"),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
}

/// 代替 java 的脚本：写下 `started` 后一直跑，代替正在干活、不观察取消令牌的处理器。
///
/// 不能靠子命令拖时间：结束的只是脚本本身，还活着的子命令占着管道，Windows 上读管道在阻塞线程
/// 里，测试运行时收尾时要等它退出。
fn hanging_java(dir: &Path, started: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        // cmd 按控制台代码页读批处理，绝对路径里的中文会读成乱码；%~dp0 由 cmd 从 Unicode 的命令行得出，不受影响。
        let started = started
            .strip_prefix(dir)
            .expect("标记文件在脚本所在目录下")
            .display();
        let path = dir.join("hanging-java.cmd");
        std::fs::write(
            &path,
            format!("@echo off\r\necho up> \"%~dp0{started}\"\r\n:spin\r\ngoto spin\r\n"),
        )
        .unwrap();
        path
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let started = started.display();
        let path = dir.join("hanging-java");
        std::fs::write(
            &path,
            format!("#!/bin/sh\necho up > '{started}'\nexec sleep 30\n"),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
}

async fn install_with(f: &Fixture, java: &Path, installer: &Path) -> Result<ForgeSummary> {
    let cx = InstallContext::new(&f.client, &f.pool, &f.layout, &f.runtime, &f.policy);
    ForgeInstaller::new(cx, java)
        .install_from_installer(installer)
        .await
}

/// 声明的产物都在盘上且 sha1 吻合：处理器整个跳过，不读处理器 jar、不起 java，也不计入执行数。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_processor_whose_outputs_are_all_present_and_valid_is_skipped() {
    let f = fixture();
    let (a, b) = (b"slim-jar".as_slice(), b"extra-jar".as_slice());
    put(&library(&f, OUT_A), a);
    put(&library(&f, OUT_B), b);
    let installer = processor_installer(
        &f,
        &sha1_hex(a),
        &sha1_hex(b),
        serde_json::json!(["--output", "{OUT_A}"]),
        true,
    );

    // 处理器 jar 不在、java 也不存在：只要真去执行就会失败。处理器全跳过时处理器这一步也照报。
    let entered = std::sync::Mutex::new(Vec::new());
    let record = |phase: InstallPhase| entered.lock().unwrap().push(phase);
    let cx = InstallContext::new(&f.client, &f.pool, &f.layout, &f.runtime, &f.policy)
        .with_phases(Some(&record));
    let summary = ForgeInstaller::new(cx, f.root.join("no-such-java.exe"))
        .install_from_installer(&installer)
        .await
        .unwrap();

    assert_eq!(
        entered.into_inner().unwrap(),
        vec![InstallPhase::LoaderProcessors]
    );
    assert_eq!(summary.processors, 0);
    assert_eq!(std::fs::read(library(&f, OUT_A)).unwrap(), a);
    assert_eq!(std::fs::read(library(&f, OUT_B)).unwrap(), b);
}

/// 只有部分产物就绪时照常执行处理器：缺一个、或有一个对不上，都不能跳过。对不上的旧文件先删掉，
/// 已就绪的那一个不动。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_processor_with_only_some_outputs_ready_is_run() {
    let f = fixture();
    put_processor_jar(&f);
    let (a, b) = (b"slim-jar".as_slice(), b"extra-jar".as_slice());
    let installer = processor_installer(
        &f,
        &sha1_hex(a),
        &sha1_hex(b),
        serde_json::json!(["--output", "{OUT_A}"]),
        true,
    );
    let java = f.root.join("no-such-java.exe");

    // A 就绪，B 缺失。
    put(&library(&f, OUT_A), a);
    let err = install_with(&f, &java, &installer).await.unwrap_err();
    assert!(
        matches!(err, Error::JavaLaunch { .. }),
        "应真的去起 java：{err:?}"
    );
    assert_eq!(std::fs::read(library(&f, OUT_A)).unwrap(), a);

    // A 就绪，B 是上次留下的坏文件。
    put(&library(&f, OUT_B), b"stale");
    let err = install_with(&f, &java, &installer).await.unwrap_err();
    assert!(
        matches!(err, Error::JavaLaunch { .. }),
        "应真的去起 java：{err:?}"
    );
    assert_eq!(std::fs::read(library(&f, OUT_A)).unwrap(), a);
    assert!(!library(&f, OUT_B).exists(), "对不上的旧产物应在重跑前删掉");
}

/// 从 installer 解出的补丁包有几 MB，只给处理器读：处理器失败时也要清掉，不留在版本目录里。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_scratch_dir_is_removed_when_a_processor_fails() {
    let f = fixture();
    put_processor_jar(&f);
    let profile = serde_json::json!({
        "version": "1.20.1-forge-47.2.0",
        "minecraft": "1.20.1",
        "json": "/version.json",
        "data": {"BINPATCH": {"client": "/data/client.lzma", "server": "/data/server.lzma"}},
        "processors": [{"jar": PROCESSOR_JAR, "classpath": [], "args": ["{BINPATCH}"]}],
        "libraries": []
    });
    let version = serde_json::json!({
        "id": "1.20.1-forge-47.2.0", "inheritsFrom": "1.20.1", "libraries": []
    });
    let installer = write_installer(
        &f.root,
        &[
            ("install_profile.json", profile.to_string().as_bytes()),
            ("version.json", version.to_string().as_bytes()),
            ("data/client.lzma", b"patches"),
        ],
    );
    let java = fake_java(&f.root, "out", "err", 3);

    let err = install_with(&f, &java, &installer).await.unwrap_err();

    assert!(
        matches!(err, Error::ProcessorFailed { .. }),
        "实际：{err:?}"
    );
    let scratch = f
        .root
        .join(concat!(".", petalfall_base::app_slug!(), "-cache"))
        .join(concat!(".", petalfall_base::app_slug!(), "-forge-tmp"));
    assert!(!scratch.exists(), "临时目录应被清掉：{}", scratch.display());
}

/// 处理器失败时这个 Forge 版本就是没装上：不留版本 JSON，版本目录也不出现。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failing_processor_leaves_no_version_behind() {
    let f = fixture();
    put_processor_jar(&f);
    let installer = processor_installer(
        &f,
        "",
        "",
        serde_json::json!(["--output", "{OUT_A}"]),
        false,
    );
    let java = fake_java(&f.root, "out", "err", 3);

    let err = install_with(&f, &java, &installer).await.unwrap_err();

    assert!(
        matches!(err, Error::ProcessorFailed { .. }),
        "实际：{err:?}"
    );
    assert!(!f.layout.version_dir("1.20.1-forge-47.2.0").exists());
}

/// 取消时正在跑的处理器被结束，同样不留版本 JSON 与版本目录。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_a_running_processor_leaves_no_version_behind() {
    let f = fixture();
    put_processor_jar(&f);
    let installer = processor_installer(
        &f,
        "",
        "",
        serde_json::json!(["--output", "{OUT_A}"]),
        false,
    );
    let started = f.root.join("processor-started");
    let java = hanging_java(&f.root, &started);
    let token = CancellationToken::new();
    let cx = InstallContext::new(&f.client, &f.pool, &f.layout, &f.runtime, &f.policy)
        .with_cancel(Some(&token));
    let forge = ForgeInstaller::new(cx, &java);
    let attempt = forge.install_from_installer(&installer);
    tokio::pin!(attempt);

    let processor_started = async {
        while !started.exists() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    };
    tokio::select! {
        outcome = &mut attempt => panic!("处理器还在跑，安装不该结束：{outcome:?}"),
        () = processor_started => {}
    }
    token.cancel();
    let err = attempt.await.unwrap_err();

    assert!(err.is_cancelled(), "实际：{err:?}");
    assert!(!f.layout.version_dir("1.20.1-forge-47.2.0").exists());
}

/// 处理器自己起的子进程也要一起结束：否则它接着写产物、占着管道，返回之后实例锁已经放开了。
/// 孙进程活着时占着当前目录，目录删不掉，用这一点判断它还在不在。
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_a_processor_ends_the_processes_it_started() {
    use std::time::{Duration, Instant};

    let f = fixture();
    put_processor_jar(&f);
    let installer = processor_installer(
        &f,
        "",
        "",
        serde_json::json!(["--output", "{OUT_A}"]),
        false,
    );
    let cwd = f.root.join("grandchild-cwd");
    std::fs::create_dir_all(&cwd).unwrap();
    let started = f.root.join("processor-started");
    let java = f.root.join("spawning-java.cmd");
    // 两个位置都在脚本所在目录下，经 %~dp0 取：绝对路径写进批处理的话，临时目录带中文时 cmd 会读成乱码。
    std::fs::write(
            &java,
            "@echo off\r\ncd /d \"%~dp0grandchild-cwd\"\r\necho up> \"%~dp0processor-started\"\r\nping -n 60 127.0.0.1 > nul\r\n",
        )
        .unwrap();
    let token = CancellationToken::new();
    let cx = InstallContext::new(&f.client, &f.pool, &f.layout, &f.runtime, &f.policy)
        .with_cancel(Some(&token));
    let forge = ForgeInstaller::new(cx, &java);
    let attempt = forge.install_from_installer(&installer);
    tokio::pin!(attempt);

    let script_started = async {
        while !started.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // 脚本写完标记才起 ping，给它一点时间
        tokio::time::sleep(Duration::from_millis(300)).await;
    };
    tokio::select! {
        outcome = &mut attempt => panic!("处理器还在跑，安装不该结束：{outcome:?}"),
        () = script_started => {}
    }
    token.cancel();
    let err = attempt.await.unwrap_err();
    assert!(err.is_cancelled(), "实际：{err:?}");

    let deadline = Instant::now() + Duration::from_secs(5);
    while let Err(err) = std::fs::remove_dir(&cwd) {
        assert!(Instant::now() < deadline, "孙进程还占着目录：{err}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

const DEPENDENCY: &str = "org.example:dep:1";
const DEPENDENCY_PATH: &str = "/org/example/dep/1/dep-1.jar";

/// 现代 installer：version.json 声明了一个要从 `repository` 下载的库。返回 installer 与版本 id。
fn modern_installer_needing(f: &Fixture, repository: &str) -> (PathBuf, &'static str) {
    let id = "1.16.5-forge-36.2.39";
    let profile = serde_json::json!({
        "spec": 0, "version": id, "minecraft": "1.16.5", "json": "/version.json",
        "data": {}, "processors": [], "libraries": []
    });
    let version = serde_json::json!({
        "id": id, "inheritsFrom": "1.16.5",
        "libraries": [{ "name": DEPENDENCY, "url": repository }]
    });
    let installer = write_installer(
        &f.root,
        &[
            ("install_profile.json", profile.to_string().as_bytes()),
            ("version.json", version.to_string().as_bytes()),
        ],
    );
    (installer, id)
}

/// 旧版 installer：versionInfo 声明了一个要从 `repository` 下载的库。返回 installer 与版本 id。
fn legacy_installer_needing(f: &Fixture, repository: &str) -> (PathBuf, &'static str) {
    let id = "1.7.10-Forge10.13.4.1614-1.7.10";
    let profile = serde_json::json!({
        "install": {
            "path": "net.minecraftforge:forge:1.7.10-10.13.4.1614-1.7.10",
            "filePath": "forge-universal.jar"
        },
        "versionInfo": {
            "id": id, "inheritsFrom": "1.7.10",
            "libraries": [{ "name": DEPENDENCY, "url": repository }]
        }
    });
    let installer = write_installer(
        &f.root,
        &[
            ("install_profile.json", profile.to_string().as_bytes()),
            ("forge-universal.jar", b"universal"),
        ],
    );
    (installer, id)
}

/// 现代与旧版两条路：库下不下来时不留版本 JSON，版本目录也不出现。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_library_download_leaves_no_version_behind() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(DEPENDENCY_PATH))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    let repository = format!("{}/", server.uri());

    for build in [modern_installer_needing, legacy_installer_needing] {
        let f = fixture();
        let (installer, id) = build(&f, &repository);

        let err = install_with(&f, Path::new("java"), &installer)
            .await
            .unwrap_err();

        assert!(
            matches!(err, Error::BatchIncomplete { .. }),
            "{id}：{err:?}"
        );
        assert!(!f.layout.version_dir(id).exists(), "{id}");
    }
}

/// 现代与旧版两条路：取消发生在下库的途中，同样不留版本 JSON 与版本目录。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_the_library_download_leaves_no_version_behind() {
    use std::time::Duration;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    for build in [modern_installer_needing, legacy_installer_needing] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(DEPENDENCY_PATH))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_bytes(b"dep".to_vec())
                    .set_delay(Duration::from_secs(30)),
            )
            .mount(&server)
            .await;
        let f = fixture();
        let (installer, id) = build(&f, &format!("{}/", server.uri()));
        let token = CancellationToken::new();
        let pool = petalfall_download::DownloadPool::new(
            petalfall_download::Downloader::with_defaults(f.client.clone()),
            2,
        )
        .with_cancel(token.clone());
        let cx = InstallContext::new(&f.client, &pool, &f.layout, &f.runtime, &f.policy)
            .with_cancel(Some(&token));
        let forge = ForgeInstaller::new(cx, "java");
        let attempt = forge.install_from_installer(&installer);
        tokio::pin!(attempt);

        let library_requested = async {
            while server.received_requests().await.unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        tokio::select! {
            outcome = &mut attempt => panic!("{id}：库还没回来，安装不该结束：{outcome:?}"),
            () = library_requested => {}
        }
        token.cancel();
        let err = attempt.await.unwrap_err();

        assert!(err.is_cancelled(), "{id}：{err:?}");
        assert!(!f.layout.version_dir(id).exists(), "{id}");
    }
}

/// 全部就绪后版本 JSON 才落位：现代走 installer 里那份的原始字节（保留未建模字段），旧版走内联的
/// versionInfo；版本目录里只有它。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_finished_install_lands_the_version_json_last() {
    let id = "1.16.5-forge-36.2.39";
    let profile = serde_json::json!({
        "spec": 0, "version": id, "minecraft": "1.16.5", "json": "/version.json",
        "data": {"BINPATCH": {"client": "/data/client.lzma", "server": "/data/server.lzma"}},
        "processors": [], "libraries": []
    });
    let version = format!(
        "{{\n  \"id\": \"{id}\",\n  \"inheritsFrom\": \"1.16.5\",\n  \"notModelled\": true\n}}"
    );
    let f = fixture();
    let installer = write_installer(
        &f.root,
        &[
            ("install_profile.json", profile.to_string().as_bytes()),
            ("version.json", version.as_bytes()),
            ("data/client.lzma", b"patches"),
        ],
    );
    install_with(&f, Path::new("java"), &installer)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read(f.layout.version_json(id)).unwrap(),
        version.as_bytes()
    );
    let entries: Vec<String> = std::fs::read_dir(f.layout.version_dir(id))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec![format!("{id}.json")]);

    let f = fixture();
    let (installer, id) = legacy_installer_needing(&f, "http://unused.invalid/");
    put(&library(&f, DEPENDENCY), b"dep");
    install_with(&f, Path::new("java"), &installer)
        .await
        .unwrap();
    let on_disk: serde_json::Value =
        serde_json::from_slice(&std::fs::read(f.layout.version_json(id)).unwrap()).unwrap();
    assert_eq!(on_disk["id"], id);
    assert_eq!(on_disk["inheritsFrom"], "1.7.10");
}

/// 没有声明产物的处理器没有可比的东西，每次都执行（官方 installer 同样如此）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_processor_without_declared_outputs_always_runs() {
    let f = fixture();
    put_processor_jar(&f);
    put(&library(&f, OUT_A), b"slim-jar");
    let installer = processor_installer(
        &f,
        &sha1_hex(b"slim-jar"),
        "",
        serde_json::json!(["--output", "{OUT_A}"]),
        false,
    );
    let err = install_with(&f, &f.root.join("no-such-java.exe"), &installer)
        .await
        .unwrap_err();
    assert!(matches!(err, Error::JavaLaunch { .. }), "实际：{err:?}");
}

/// 处理器失败：退出码与它自己的 stdout、stderr 一起交回，输出挂在原因链上。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failing_processor_reports_its_output_on_the_cause_chain() {
    let f = fixture();
    put_processor_jar(&f);
    let installer = processor_installer(
        &f,
        "",
        "",
        serde_json::json!(["--output", "{OUT_A}"]),
        false,
    );
    let java = fake_java(
        &f.root,
        "Splitting: client.jar",
        "java.lang.IllegalStateException: bad patch",
        3,
    );

    let err = install_with(&f, &java, &installer).await.unwrap_err();

    let Error::ProcessorFailed {
        jar,
        status,
        output,
    } = &err
    else {
        panic!("应为 ProcessorFailed，实际 {err:?}");
    };
    assert_eq!(jar, PROCESSOR_JAR);
    assert_eq!(*status, Some(3));
    assert_eq!(output.dropped, 0);
    let mut lines = output.lines.clone();
    lines.sort();
    assert_eq!(
        lines,
        vec![
            "Splitting: client.jar".to_owned(),
            "java.lang.IllegalStateException: bad patch".to_owned(),
        ]
    );
    let chain: Vec<String> = std::iter::successors(std::error::Error::source(&err), |e| e.source())
        .map(|e| e.to_string())
        .collect();
    assert!(
        chain
            .iter()
            .any(|c| c.contains("java.lang.IllegalStateException: bad patch")),
        "{chain:?}"
    );
}

// ---- 处理器：产物对不上时换 Java 重跑 ----

const OUT_C: &str = "test:out:1:c";
const OUTPUTS: [&str; 3] = [OUT_A, OUT_B, OUT_C];

/// 安装器声明的那一份产物字节。
fn declared_bytes(coordinate: &str) -> Vec<u8> {
    format!("{coordinate} as declared").into_bytes()
}

/// 名为 `java` 的假 java 生成的、与声明不符的那一份。带上生成它的 Java：两个 Java 生成的坏字节各不相同，报错里
/// 的实际 sha1 才分得出是哪一次运行留下的。
fn wrong_bytes(coordinate: &str, java: &str) -> Vec<u8> {
    format!("{coordinate} made by {java}").into_bytes()
}

/// 两个处理器的现代 installer：第一个生成 A、B（像 jarsplitter 拆出 slim 与 extra），第二个生成 C；期望 sha1
/// 都按 [`declared_bytes`] 算。处理器的参数是 `first` / `second`，假 java 据此决定写哪几个产物。
fn regeneration_installer(f: &Fixture) -> PathBuf {
    let sided = |value: String| serde_json::json!({ "client": value, "server": value });
    let sha = |coordinate: &str| sided(format!("'{}'", sha1_hex(&declared_bytes(coordinate))));
    let profile = serde_json::json!({
        "version": "1.13.2-forge-25.0.223",
        "minecraft": "1.13.2",
        "json": "/version.json",
        "data": {
            "OUT_A": sided(format!("[{OUT_A}]")),
            "OUT_A_SHA": sha(OUT_A),
            "OUT_B_SHA": sha(OUT_B),
            "OUT_C_SHA": sha(OUT_C),
        },
        "processors": [
            {
                "jar": PROCESSOR_JAR,
                "classpath": [],
                "args": ["first"],
                "outputs": { "{OUT_A}": "{OUT_A_SHA}", format!("[{OUT_B}]"): "{OUT_B_SHA}" },
            },
            {
                "jar": PROCESSOR_JAR,
                "classpath": [],
                "args": ["second"],
                "outputs": { format!("[{OUT_C}]"): "{OUT_C_SHA}" },
            },
        ],
        "libraries": []
    });
    let version = serde_json::json!({
        "id": "1.13.2-forge-25.0.223", "inheritsFrom": "1.13.2", "libraries": []
    });
    for coordinate in OUTPUTS {
        std::fs::create_dir_all(library(f, coordinate).parent().unwrap()).unwrap();
    }
    write_installer(
        &f.root,
        &[
            ("install_profile.json", profile.to_string().as_bytes()),
            ("version.json", version.to_string().as_bytes()),
        ],
    )
}

/// 代替 java 的脚本：每跑一次往 `log` 里记一行 `name`，再按参数里的 `first` / `second` 写对应的产物：`wrong` 里
/// 列出的写它自己的那份坏字节（[`wrong_bytes`]），其余写声明的那份。产物已在时不重写：jarsplitter 带着自己的
/// 缓存文件，产物不删就不会重新生成。
fn producing_java(f: &Fixture, name: &str, log: &Path, wrong: &[&str]) -> PathBuf {
    let [a, b, c] = OUTPUTS.map(|coordinate| {
        let source = f
            .root
            .join("produced")
            .join(format!("{name}-{}", coordinate.replace(':', "-")));
        let bytes = if wrong.contains(&coordinate) {
            wrong_bytes(coordinate, name)
        } else {
            declared_bytes(coordinate)
        };
        put(&source, &bytes);
        (source, library(f, coordinate))
    });
    #[cfg(windows)]
    {
        // cmd 按控制台代码页读批处理，绝对路径里的中文（系统临时目录在中文用户名下）会读成乱码。脚本与它用到的
        // 文件都在夹具根目录下，写成 `%~dp0` 加相对路径：%~dp0 由 cmd 从 Unicode 的命令行得出，不受代码页影响。
        let here = |path: &Path| {
            format!(
                "%~dp0{}",
                path.strip_prefix(&f.root)
                    .expect("假 java 用到的文件都在夹具根目录下")
                    .display()
            )
        };
        let copy = |(source, dest): &(PathBuf, PathBuf)| {
            format!(
                "    if not exist \"{dest}\" copy /y \"{source}\" \"{dest}\" >nul\r\n",
                dest = here(dest),
                source = here(source)
            )
        };
        let path = f.root.join(format!("{name}.cmd"));
        std::fs::write(
                &path,
                format!(
                    "@echo off\r\n>>\"{log}\" echo {name}\r\nfor %%a in (%*) do (\r\n  if \"%%~a\"==\"first\" (\r\n{}{}  )\r\n  if \"%%~a\"==\"second\" (\r\n{}  )\r\n)\r\nexit /b 0\r\n",
                    copy(&a),
                    copy(&b),
                    copy(&c),
                    log = here(log)
                ),
            )
            .unwrap();
        path
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let copy = |(source, dest): &(PathBuf, PathBuf)| {
            format!(
                "[ -e '{dest}' ] || cp '{source}' '{dest}'; ",
                dest = dest.display(),
                source = source.display()
            )
        };
        let path = f.root.join(name);
        std::fs::write(
                &path,
                format!(
                    "#!/bin/sh\necho '{name}' >> '{log}'\nfor arg in \"$@\"; do\n  case \"$arg\" in\n    first) {}{};;\n    second) {};;\n  esac\ndone\nexit 0\n",
                    copy(&a),
                    copy(&b),
                    copy(&c),
                    log = log.display()
                ),
            )
            .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
}

/// 假 java 按先后跑过的名字。
fn java_runs(log: &Path) -> Vec<String> {
    match std::fs::read_to_string(log) {
        Ok(text) => text.lines().map(|line| line.trim().to_owned()).collect(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(err) => panic!("读不了假 java 的运行记录：{err}"),
    }
}

/// 每次求值都记一笔、交回 `outcome()` 的备用 Java 来源。
fn fallback_from<'a>(
    calls: &'a std::sync::atomic::AtomicUsize,
    outcome: impl Fn() -> std::result::Result<JavaExecutable, FallbackJavaError> + Send + Sync + 'a,
) -> FallbackJava<'a> {
    Box::new(move || {
        calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let result = outcome();
        Box::pin(async move { result })
    })
}

fn java_of(path: &Path, major: u32) -> JavaExecutable {
    JavaExecutable {
        path: path.to_path_buf(),
        major: Some(major),
    }
}

/// 处理器先用 `java` 跑，主版本照样交给安装器。
async fn install_with_fallback<'a>(
    f: &'a Fixture,
    java: &JavaExecutable,
    installer: &Path,
    fallback: Option<FallbackJava<'a>>,
) -> Result<ForgeSummary> {
    let cx = InstallContext::new(&f.client, &f.pool, &f.layout, &f.runtime, &f.policy);
    ForgeInstaller::new(cx, &java.path)
        .with_java_major(java.major)
        .with_fallback_java(fallback)
        .install_from_installer(installer)
        .await
}

fn mismatch_of(
    err: &Error,
) -> (
    &str,
    &Path,
    &str,
    &str,
    &JavaExecutable,
    Option<&JavaExecutable>,
) {
    match err {
        Error::ProcessorOutputMismatch(mismatch) => (
            mismatch.jar.as_str(),
            mismatch.path.as_path(),
            mismatch.expected.as_str(),
            mismatch.actual.as_str(),
            &mismatch.java,
            mismatch.retried_with.as_ref(),
        ),
        other => panic!("应为 ProcessorOutputMismatch，实际 {other:?}"),
    }
}

/// 老的 Java 生成的产物对不上：取一次备用 Java，删掉对不上的产物后用它重跑这个处理器，产物换成它生成的那份；
/// 后面的处理器也用它跑（老的 Java 生成的 C 同样对不上，用老的跑就装不上）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mismatched_outputs_are_regenerated_with_the_fallback_java() {
    let f = fixture();
    put_processor_jar(&f);
    let installer = regeneration_installer(&f);
    let log = f.root.join("java-runs.log");
    let old = producing_java(&f, "java-8", &log, &OUTPUTS);
    let new = producing_java(&f, "java-17", &log, &[]);
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let fallback = fallback_from(&calls, || Ok(java_of(&new, 17)));

    let summary = install_with_fallback(&f, &java_of(&old, 8), &installer, Some(fallback))
        .await
        .unwrap();

    assert_eq!(summary.processors, 2);
    for coordinate in OUTPUTS {
        assert_eq!(
            std::fs::read(library(&f, coordinate)).unwrap(),
            declared_bytes(coordinate),
            "{coordinate}"
        );
    }
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(java_runs(&log), ["java-8", "java-17", "java-17"]);
    assert!(f.layout.version_json("1.13.2-forge-25.0.223").is_file());
}

/// 产物都对得上时不去取备用 Java：取的时候可能要下载一个运行时。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_fallback_java_is_not_fetched_while_outputs_match() {
    let f = fixture();
    put_processor_jar(&f);
    let installer = regeneration_installer(&f);
    let log = f.root.join("java-runs.log");
    let java = producing_java(&f, "java-17", &log, &[]);
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let fallback = fallback_from(&calls, || panic!("产物对得上，不该去取备用 Java"));

    let summary = install_with_fallback(&f, &java_of(&java, 17), &installer, Some(fallback))
        .await
        .unwrap();

    assert_eq!(summary.processors, 2);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(java_runs(&log), ["java-17", "java-17"]);
}

/// 没有备用来源：报产物对不上，指认处理器、对不上的产物与两边的 sha1，后面的处理器不再跑，版本不算装上。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mismatch_without_a_fallback_names_the_processor_and_the_output() {
    let f = fixture();
    put_processor_jar(&f);
    let installer = regeneration_installer(&f);
    let log = f.root.join("java-runs.log");
    let old = producing_java(&f, "java-8", &log, &OUTPUTS);

    let err = install_with_fallback(&f, &java_of(&old, 8), &installer, None)
        .await
        .unwrap_err();

    // 产物按声明的键排序核对，`[坐标]` 写法的 B 排在 `{占位符}` 写法的 A 前面。
    let path = library(&f, OUT_B);
    let expected = sha1_hex(&declared_bytes(OUT_B));
    let actual = sha1_hex(&wrong_bytes(OUT_B, "java-8"));
    assert_eq!(
        mismatch_of(&err),
        (
            PROCESSOR_JAR,
            path.as_path(),
            expected.as_str(),
            actual.as_str(),
            &java_of(&old, 8),
            None
        )
    );
    assert_eq!(
        err.to_string(),
        format!(
            "处理器 {PROCESSOR_JAR} 使用 Java 8 生成的 out-1-b.jar 与安装器声明的不符。文件 {}，期望 sha1 {expected}，实际 {actual}。Java 位于 {}",
            path.display(),
            old.display()
        )
    );
    assert!(std::error::Error::source(&err).is_none());
    assert_eq!(java_runs(&log), ["java-8"]);
    assert!(!library(&f, OUT_C).exists(), "后面的处理器不该再跑");
    assert!(!f.layout.version_dir("1.13.2-forge-25.0.223").exists());
}

/// 备用 Java 重跑之后仍对不上：报的是重跑之后的结果，两个 Java 都写进正文。Java 8 把 A、B 都生成错了（先对不上
/// 的是 B），Java 17 只错了 A、生成的坏字节也与 Java 8 的不同：报出的是 A 与 Java 17 那份坏字节的 sha1。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fallback_java_that_also_mismatches_reports_both_javas() {
    let f = fixture();
    put_processor_jar(&f);
    let installer = regeneration_installer(&f);
    let log = f.root.join("java-runs.log");
    let old = producing_java(&f, "java-8", &log, &OUTPUTS);
    let new = producing_java(&f, "java-17", &log, &[OUT_A]);
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let fallback = fallback_from(&calls, || Ok(java_of(&new, 17)));

    let err = install_with_fallback(&f, &java_of(&old, 8), &installer, Some(fallback))
        .await
        .unwrap_err();

    let path = library(&f, OUT_A);
    let expected = sha1_hex(&declared_bytes(OUT_A));
    let actual = sha1_hex(&wrong_bytes(OUT_A, "java-17"));
    assert_ne!(actual, sha1_hex(&wrong_bytes(OUT_A, "java-8")));
    assert_eq!(
        mismatch_of(&err),
        (
            PROCESSOR_JAR,
            path.as_path(),
            expected.as_str(),
            actual.as_str(),
            &java_of(&old, 8),
            Some(&java_of(&new, 17))
        )
    );
    assert_eq!(
        err.to_string(),
        format!(
            "处理器 {PROCESSOR_JAR} 使用 Java 8 生成的 out-1-a.jar 与安装器声明的不符。已换用 Java 17 重新运行，两次均不符。文件 {}，期望 sha1 {expected}，实际 {actual}。首次使用的 Java 位于 {}，重新运行使用的位于 {}",
            path.display(),
            old.display(),
            new.display()
        )
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(java_runs(&log), ["java-8", "java-17"]);
    assert!(!petalfall_base::retry::RetryableError::is_retryable(&err));
}

/// 一次安装最多取一次备用 Java：第一个处理器换上 Java 17 之后对上了，第二个处理器在 Java 17 上又对不上时不再去
/// 取，直接报错，报的 Java 是 Java 17、没有重跑。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_fallback_java_is_fetched_at_most_once_per_install() {
    let f = fixture();
    put_processor_jar(&f);
    let installer = regeneration_installer(&f);
    let log = f.root.join("java-runs.log");
    let old = producing_java(&f, "java-8", &log, &OUTPUTS);
    let new = producing_java(&f, "java-17", &log, &[OUT_C]);
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let fallback = fallback_from(&calls, || Ok(java_of(&new, 17)));

    let err = install_with_fallback(&f, &java_of(&old, 8), &installer, Some(fallback))
        .await
        .unwrap_err();

    let path = library(&f, OUT_C);
    let expected = sha1_hex(&declared_bytes(OUT_C));
    let actual = sha1_hex(&wrong_bytes(OUT_C, "java-17"));
    assert_eq!(
        mismatch_of(&err),
        (
            PROCESSOR_JAR,
            path.as_path(),
            expected.as_str(),
            actual.as_str(),
            &java_of(&new, 17),
            None
        )
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(java_runs(&log), ["java-8", "java-17", "java-17"]);
    for coordinate in [OUT_A, OUT_B] {
        assert_eq!(
            std::fs::read(library(&f, coordinate)).unwrap(),
            declared_bytes(coordinate),
            "{coordinate}"
        );
    }
}

/// 来源认出取回的备用 Java 就是正在用的那个：不删产物、不重跑，照没换 Java 报产物对不上。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fallback_that_is_the_same_java_is_not_rerun() {
    let f = fixture();
    put_processor_jar(&f);
    let installer = regeneration_installer(&f);
    let log = f.root.join("java-runs.log");
    let old = producing_java(&f, "java-8", &log, &OUTPUTS);
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let fallback = fallback_from(&calls, || Err(FallbackJavaError::SameJava));

    let err = install_with_fallback(&f, &java_of(&old, 8), &installer, Some(fallback))
        .await
        .unwrap_err();

    let path = library(&f, OUT_B);
    let expected = sha1_hex(&declared_bytes(OUT_B));
    let actual = sha1_hex(&wrong_bytes(OUT_B, "java-8"));
    assert_eq!(
        mismatch_of(&err),
        (
            PROCESSOR_JAR,
            path.as_path(),
            expected.as_str(),
            actual.as_str(),
            &java_of(&old, 8),
            None
        )
    );
    assert_eq!(
        err.to_string(),
        format!(
            "处理器 {PROCESSOR_JAR} 使用 Java 8 生成的 out-1-b.jar 与安装器声明的不符。文件 {}，期望 sha1 {expected}，实际 {actual}。Java 位于 {}",
            path.display(),
            old.display()
        )
    );
    assert!(std::error::Error::source(&err).is_none());
    assert_first_run_outputs_kept(&f);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(java_runs(&log), ["java-8"]);
}

/// 取不到备用 Java：不重跑，报产物对不上，取不到的原因原文写进正文，原因链上不再挂同一句。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unavailable_fallback_java_is_reported_with_its_reason() {
    let f = fixture();
    put_processor_jar(&f);
    let installer = regeneration_installer(&f);
    let log = f.root.join("java-runs.log");
    let old = producing_java(&f, "java-8", &log, &OUTPUTS);
    let reason = "未找到匹配 Java 17 的运行时，且自动下载已关闭";
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let fallback = fallback_from(&calls, || {
        Err(FallbackJavaError::Unavailable(Box::new(
            std::io::Error::other(reason),
        )))
    });

    let err = install_with_fallback(&f, &java_of(&old, 8), &installer, Some(fallback))
        .await
        .unwrap_err();

    let (jar, path, expected, actual, java, retried_with) = mismatch_of(&err);
    assert_eq!(
        (jar, path, java, retried_with),
        (
            PROCESSOR_JAR,
            library(&f, OUT_B).as_path(),
            &java_of(&old, 8),
            None
        )
    );
    assert_eq!(
        err.to_string(),
        format!(
            "处理器 {PROCESSOR_JAR} 使用 Java 8 生成的 out-1-b.jar 与安装器声明的不符。无法获取用于重新运行的其他 Java：{reason}。文件 {}，期望 sha1 {expected}，实际 {actual}。Java 位于 {}",
            path.display(),
            old.display()
        )
    );
    assert!(std::error::Error::source(&err).is_none());
    assert_eq!(java_runs(&log), ["java-8"]);
}

/// 取备用 Java 的途中被取消：安装以取消结束，不报成产物对不上。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_while_fetching_the_fallback_java_ends_as_cancelled() {
    let f = fixture();
    put_processor_jar(&f);
    let installer = regeneration_installer(&f);
    let log = f.root.join("java-runs.log");
    let old = producing_java(&f, "java-8", &log, &OUTPUTS);
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let fallback = fallback_from(&calls, || Err(FallbackJavaError::Cancelled));

    let err = install_with_fallback(&f, &java_of(&old, 8), &installer, Some(fallback))
        .await
        .unwrap_err();

    assert!(err.is_cancelled(), "实际：{err:?}");
    assert_eq!(java_runs(&log), ["java-8"]);
    assert!(!f.layout.version_dir("1.13.2-forge-25.0.223").exists());
}

/// 带取消令牌跑 [`regeneration_installer`]，处理器先用 Java 8。
async fn install_cancellable<'a>(
    f: &'a Fixture,
    token: &'a CancellationToken,
    java: &Path,
    installer: &Path,
    fallback: FallbackJava<'a>,
) -> Result<ForgeSummary> {
    let cx = InstallContext::new(&f.client, &f.pool, &f.layout, &f.runtime, &f.policy)
        .with_cancel(Some(token));
    ForgeInstaller::new(cx, java)
        .with_java_major(Some(8))
        .with_fallback_java(Some(fallback))
        .install_from_installer(installer)
        .await
}

/// 第一次运行留下的、对不上的 A 与 B 原样还在：取消之后不删产物。
fn assert_first_run_outputs_kept(f: &Fixture) {
    for coordinate in [OUT_A, OUT_B] {
        assert_eq!(
            std::fs::read(library(f, coordinate)).unwrap(),
            wrong_bytes(coordinate, "java-8"),
            "{coordinate}"
        );
    }
}

/// 取备用 Java 的途中被取消，来源报的却是取不到：以取消结束，不报成产物对不上。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unavailable_fallback_after_cancelling_ends_as_cancelled() {
    let f = fixture();
    put_processor_jar(&f);
    let installer = regeneration_installer(&f);
    let log = f.root.join("java-runs.log");
    let old = producing_java(&f, "java-8", &log, &OUTPUTS);
    let token = CancellationToken::new();
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let fallback = fallback_from(&calls, || {
        token.cancel();
        Err(FallbackJavaError::Unavailable(Box::new(
            std::io::Error::other("探测被打断"),
        )))
    });

    let err = install_cancellable(&f, &token, &old, &installer, fallback)
        .await
        .unwrap_err();

    assert!(err.is_cancelled(), "实际：{err:?}");
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(java_runs(&log), ["java-8"]);
    assert_first_run_outputs_kept(&f);
}

/// 取到备用 Java 时已经取消了：不删对不上的产物，也不再用它起处理器。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fallback_java_fetched_after_cancelling_is_not_run() {
    let f = fixture();
    put_processor_jar(&f);
    let installer = regeneration_installer(&f);
    let log = f.root.join("java-runs.log");
    let old = producing_java(&f, "java-8", &log, &OUTPUTS);
    let new = producing_java(&f, "java-17", &log, &[]);
    let token = CancellationToken::new();
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let fallback = fallback_from(&calls, || {
        token.cancel();
        Ok(java_of(&new, 17))
    });

    let err = install_cancellable(&f, &token, &old, &installer, fallback)
        .await
        .unwrap_err();

    assert!(err.is_cancelled(), "实际：{err:?}");
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(java_runs(&log), ["java-8"]);
    assert_first_run_outputs_kept(&f);
    assert!(!f.layout.version_dir("1.13.2-forge-25.0.223").exists());
}

/// 第一次运行结束、发现产物对不上之后才取消：不再去取备用 Java（取的时候要发阶段事件、可能要下载）。
///
/// 处理器自己已经退出，留下的孙进程占着输出管道，读剩余输出要等满时限：在这段时间里取消，取消落在「处理器
/// 跑完之后、取备用 Java 之前」。
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_after_the_first_run_does_not_fetch_the_fallback_java() {
    use std::time::Duration;

    let f = fixture();
    put_processor_jar(&f);
    let installer = regeneration_installer(&f);
    let log = f.root.join("java-runs.log");
    let here = |path: &Path| {
        format!(
            "%~dp0{}",
            path.strip_prefix(&f.root)
                .expect("假 java 用到的文件都在夹具根目录下")
                .display()
        )
    };
    let mut copies = String::new();
    for coordinate in [OUT_A, OUT_B] {
        let source = f
            .root
            .join("produced")
            .join(format!("lingering-{}", coordinate.replace(':', "-")));
        put(&source, &wrong_bytes(coordinate, "java-8"));
        copies.push_str(&format!(
            "copy /y \"{}\" \"{}\" >nul\r\n",
            here(&source),
            here(&library(&f, coordinate))
        ));
    }
    let finished = f.root.join("first-run-finished");
    let old = f.root.join("lingering-java-8.cmd");
    std::fs::write(
            &old,
            format!(
                "@echo off\r\n>>\"{}\" echo java-8\r\n{copies}start \"\" /b ping -n 6 127.0.0.1\r\necho done> \"{}\"\r\nexit /b 0\r\n",
                here(&log),
                here(&finished)
            ),
        )
        .unwrap();
    let token = CancellationToken::new();
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let fallback = fallback_from(&calls, || {
        Err(FallbackJavaError::Unavailable(Box::new(
            std::io::Error::other("取消之后不该来取"),
        )))
    });
    let attempt = install_cancellable(&f, &token, &old, &installer, fallback);
    tokio::pin!(attempt);

    // 一边等一边接着推进安装：处理器退出要被安装这边先看到，取消才落在它跑完之后。
    let first_run_over = async {
        while !finished.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    };
    tokio::select! {
        outcome = &mut attempt => panic!("输出管道还被占着，安装不该结束：{outcome:?}"),
        () = first_run_over => {}
    }
    token.cancel();
    let err = attempt.await.unwrap_err();

    assert!(err.is_cancelled(), "实际：{err:?}");
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(java_runs(&log), ["java-8"]);
    assert_first_run_outputs_kept(&f);
}

const OUTPUT_LINE_CAP: usize = 16 * 1024;

fn cut_line(kept: &str, cut: usize) -> String {
    format!("{kept}（此行过长，已略去后面 {cut} 字节）")
}

/// 单行超过上限时只留开头并标明略去多少；下一行不受影响。正好到上限的不算超。
#[tokio::test]
async fn a_line_over_the_cap_is_cut_and_marked() {
    let kept = "x".repeat(OUTPUT_LINE_CAP);
    for (over, expected) in [
        (0, kept.clone()),
        (1, cut_line(&kept, 1)),
        (5000, cut_line(&kept, 5000)),
        (3 * OUTPUT_LINE_CAP, cut_line(&kept, 3 * OUTPUT_LINE_CAP)),
    ] {
        let mut stream = vec![b'x'; OUTPUT_LINE_CAP + over];
        stream.extend_from_slice(b"\nnext line\n");
        let tail = collected();

        collect_lines(stream.as_slice(), tail.clone()).await;

        assert_eq!(lines_of(&tail), vec![expected, "next line".to_owned()]);
    }
}

/// 一直不换行的输出（比如把二进制打到了 stdout）读到结束：缓冲不跟着涨，只留上限内的开头。
#[tokio::test]
async fn output_that_never_ends_a_line_stays_within_the_cap() {
    let stream = vec![b'y'; 64 * OUTPUT_LINE_CAP];
    let tail = collected();

    collect_lines(stream.as_slice(), tail.clone()).await;

    assert_eq!(
        lines_of(&tail),
        vec![cut_line(&"y".repeat(OUTPUT_LINE_CAP), 63 * OUTPUT_LINE_CAP)]
    );
}

/// 换行符落在哪一段读取里都一样：随机长度的行连成一串读出来，逐行与预期一致。
#[tokio::test]
async fn lines_of_random_lengths_read_back_one_by_one() {
    let seed = fastrand::u64(..);
    let mut rng = fastrand::Rng::with_seed(seed);
    let mut stream = Vec::new();
    let mut expected = Vec::new();
    for _ in 0..OUTPUT_TAIL_LINES {
        let len = rng.usize(0..2 * OUTPUT_LINE_CAP);
        let ending: &[u8] = if rng.bool() { b"\n" } else { b"\r\n" };
        stream.extend(std::iter::repeat_n(b'z', len));
        stream.extend_from_slice(ending);
        // 换行符之前的字节都算这一行的长度，CR 也在内。
        let body = len + ending.len() - 1;
        expected.push(if body <= OUTPUT_LINE_CAP {
            "z".repeat(len)
        } else {
            cut_line(&"z".repeat(OUTPUT_LINE_CAP), body - OUTPUT_LINE_CAP)
        });
    }
    let tail = collected();

    collect_lines(stream.as_slice(), tail.clone()).await;

    assert_eq!(lines_of(&tail), expected, "seed {seed}");
}

/// 普通输出照旧：去掉行尾的 CRLF，空行留着，最后一行没有换行符也不丢。
#[tokio::test]
async fn ordinary_lines_come_through_unchanged() {
    let tail = collected();

    collect_lines(b"first\r\n\nlast".as_slice(), tail.clone()).await;

    assert_eq!(lines_of(&tail), vec!["first", "", "last"]);
}

/// 读到一半管道出错：已经读到的半行不丢，后面跟上中断的原因。
#[tokio::test]
async fn a_read_error_keeps_the_partial_line() {
    struct BreaksAfter(Option<&'static [u8]>);

    impl tokio::io::AsyncRead for BreaksAfter {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(match self.0.take() {
                Some(bytes) => {
                    buf.put_slice(bytes);
                    Ok(())
                }
                None => Err(std::io::Error::other("管道断了")),
            })
        }
    }

    let tail = collected();

    collect_lines(BreaksAfter(Some(b"partial")), tail.clone()).await;

    assert_eq!(
        lines_of(&tail),
        vec!["partial", "（读取处理器输出中断：管道断了）"]
    );
}

/// 两路管道都被还活着的孙进程占着：一共只等一个时限，不是每路各等一个，安装不多卡两秒；读到的
/// 输出照常交回，每路各记一笔没读完。
#[tokio::test(start_paused = true)]
async fn both_pipes_share_one_drain_grace() {
    let tail = collected();
    push_line(&tail, "already read".to_owned());
    let capture = OutputCapture {
        tail,
        readers: vec![
            tokio::spawn(std::future::pending()),
            tokio::spawn(std::future::pending()),
        ],
    };
    let started = tokio::time::Instant::now();

    let output = capture.finish().await;

    let waited = started.elapsed();
    assert!(
        waited >= OUTPUT_DRAIN_GRACE
            && waited < OUTPUT_DRAIN_GRACE + std::time::Duration::from_secs(1),
        "实际等了 {waited:?}"
    );
    let unfinished = "（处理器已退出，管道仍被占用，后续输出未读完）";
    assert_eq!(output.lines, vec!["already read", unfinished, unfinished]);
}

/// 排在后面的那一路在时限内读完了：时限到点时不算它超时，它读到的不丢。
#[tokio::test(start_paused = true)]
async fn a_pipe_that_finished_within_the_grace_is_not_given_up_on() {
    let tail = collected();
    let late = tail.clone();
    let capture = OutputCapture {
        tail,
        readers: vec![
            tokio::spawn(std::future::pending()),
            tokio::spawn(async move {
                tokio::time::sleep(OUTPUT_DRAIN_GRACE / 2).await;
                push_line(&late, "from the second pipe".to_owned());
            }),
        ],
    };

    let output = capture.finish().await;

    assert_eq!(
        output.lines,
        vec![
            "from the second pipe",
            "（处理器已退出，管道仍被占用，后续输出未读完）"
        ]
    );
}

/// 输出只留末尾：超出的行从最早的丢起并计数。
#[test]
fn processor_output_keeps_only_the_tail() {
    let tail = std::sync::Mutex::new(OutputTail::default());
    for n in 0..OUTPUT_TAIL_LINES + 5 {
        push_line(&tail, format!("line {n}"));
    }
    let tail = tail.into_inner().unwrap();
    assert_eq!(tail.dropped, 5);
    assert_eq!(tail.lines.len(), OUTPUT_TAIL_LINES);
    assert_eq!(tail.lines.front().map(String::as_str), Some("line 5"));
    assert_eq!(
        tail.lines.back().map(String::as_str),
        Some(format!("line {}", OUTPUT_TAIL_LINES + 4).as_str())
    );

    let shown = ProcessorOutput {
        lines: vec!["a".into(), "b".into()],
        dropped: 3,
    };
    assert_eq!(shown.to_string(), "处理器输出（略去前 3 行）：\na\nb");
    assert_eq!(ProcessorOutput::default().to_string(), "处理器无任何输出");
}

fn collected() -> std::sync::Arc<std::sync::Mutex<OutputTail>> {
    std::sync::Arc::new(std::sync::Mutex::new(OutputTail::default()))
}

fn lines_of(tail: &std::sync::Mutex<OutputTail>) -> Vec<String> {
    let tail = tail.lock().unwrap();
    tail.lines.iter().cloned().collect()
}

/// 「游戏目录」的 GBK 字节。按 UTF-8 解码时前半截全成替换符，后半截的「目录」恰好是合法 UTF-8，
/// 会变成「Ŀ¼」，所以不能先试 UTF-8 再退回代码页。
#[cfg(windows)]
const GBK_GAME_DIR: &[u8] = b"\xD3\xCE\xCF\xB7\xC4\xBF\xC2\xBC";

/// 经管道读到的字节按系统代码页解码：JVM 往管道写时用的就是它（`native.encoding`）。
#[cfg(windows)]
#[tokio::test]
async fn processor_output_is_read_in_the_system_code_page() {
    use windows_sys::Win32::Globalization::GetACP;

    let stream = [b"C:\\", GBK_GAME_DIR, b"\\.minecraft\r\n"].concat();
    let tail = collected();

    collect_lines(stream.as_slice(), tail.clone()).await;

    // SAFETY: GetACP 没有参数，只读进程的代码页设置。
    let expected = match unsafe { GetACP() } {
        936 => r"C:\游戏目录\.minecraft".to_owned(),
        other => decode_code_page(&stream[..stream.len() - 2], other),
    };
    assert_eq!(lines_of(&tail), vec![expected]);
}

/// 代码页由参数决定，不依赖这台机器的系统设置：GBK 与系统启用 UTF-8 时的 65001 都解得对，空串不算
/// 失败（空输入调系统函数会报参数错误），行尾残缺的多字节序列不让整行读不出来。
#[cfg(windows)]
#[test]
fn decode_code_page_reads_the_bytes_of_that_code_page() {
    assert_eq!(decode_code_page(GBK_GAME_DIR, 936), "游戏目录");
    assert_eq!(decode_code_page("游戏目录".as_bytes(), 65001), "游戏目录");
    assert_eq!(decode_code_page(b"", 936), "");
    assert_eq!(decode_code_page(b"plain ascii", 936), "plain ascii");
    let cut = decode_code_page(&GBK_GAME_DIR[..3], 936);
    assert!(cut.starts_with('游'), "{cut:?}");
}

/// 系统不认的代码页：输出只用于排查，退回按 UTF-8 有损解码，不让这一行消失。
#[cfg(windows)]
#[test]
fn an_unknown_code_page_falls_back_to_lossy_utf8() {
    const NO_SUCH_CODE_PAGE: u32 = 12345;
    assert_eq!(
        decode_code_page("补丁失败".as_bytes(), NO_SUCH_CODE_PAGE),
        "补丁失败"
    );
}

/// JVM 读 jar 的打开方式：放行读写共享、不放行删除共享。另一个实例的游戏就这样占着库里的 jar。
#[cfg(windows)]
fn hold_like_a_running_game(path: &Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0x1 | 0x2)
        .open(path)
        .unwrap()
}

/// 要重跑的处理器有一个对不上的旧产物，而它正被运行中的游戏占着：动手前就报占用，不报笼统的
/// IO 失败，也不去起 java。
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stale_output_held_by_a_running_game_is_reported_as_locked() {
    let f = fixture();
    put_processor_jar(&f);
    let (a, b) = (b"slim-jar".as_slice(), b"extra-jar".as_slice());
    put(&library(&f, OUT_A), b"older-slim-jar");
    put(&library(&f, OUT_B), b);
    let installer = processor_installer(
        &f,
        &sha1_hex(a),
        &sha1_hex(b),
        serde_json::json!(["--output", "{OUT_A}"]),
        true,
    );
    let _game = hold_like_a_running_game(&library(&f, OUT_A));

    let err = install_with(&f, &f.root.join("no-such-java.exe"), &installer)
        .await
        .unwrap_err();

    match &err {
        Error::ProcessorOutputLocked { jar, path, output } => {
            assert_eq!(jar, PROCESSOR_JAR);
            assert_eq!(path, &library(&f, OUT_A));
            assert!(output.is_none(), "还没起处理器，不该有输出");
        }
        other => panic!("应为 ProcessorOutputLocked，实际 {other:?}"),
    }
    assert!(!petalfall_base::retry::RetryableError::is_retryable(&err));
    assert!(err.to_string().contains("正被其他程序占用"), "{err}");
    assert_eq!(
        std::fs::read(library(&f, OUT_A)).unwrap(),
        b"older-slim-jar"
    );
}

/// 没声明产物的处理器（如 binarypatcher）写库里一个被占着的 jar 而失败：报占用并带上处理器输出。
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_processor_failing_on_a_held_library_file_is_reported_as_locked() {
    let f = fixture();
    put_processor_jar(&f);
    put(&library(&f, OUT_A), b"patched-client");
    let installer = processor_installer(
        &f,
        "",
        "",
        serde_json::json!(["--output", "{OUT_A}"]),
        false,
    );
    let java = fake_java(
        &f.root,
        "Patching client",
        "java.nio.file.FileSystemException: being used by another process",
        1,
    );
    let _game = hold_like_a_running_game(&library(&f, OUT_A));

    let err = install_with(&f, &java, &installer).await.unwrap_err();

    match &err {
        Error::ProcessorOutputLocked { path, output, .. } => {
            assert_eq!(path, &library(&f, OUT_A));
            let output = output.as_ref().expect("处理器跑过，应带着它的输出");
            assert!(
                output
                    .lines
                    .iter()
                    .any(|line| line.contains("FileSystemException")),
                "{output:?}"
            );
        }
        other => panic!("应为 ProcessorOutputLocked，实际 {other:?}"),
    }
}

/// 同一个失败的处理器，没有文件被占着时照常报 ProcessorFailed：占用的判定不会张冠李戴。
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_processor_failure_without_a_held_file_is_not_reported_as_locked() {
    let f = fixture();
    put_processor_jar(&f);
    put(&library(&f, OUT_A), b"patched-client");
    let installer = processor_installer(
        &f,
        "",
        "",
        serde_json::json!(["--output", "{OUT_A}"]),
        false,
    );
    let java = fake_java(&f.root, "Patching client", "OutOfMemoryError", 1);

    let err = install_with(&f, &java, &installer).await.unwrap_err();

    assert!(
        matches!(
            err,
            Error::ProcessorFailed {
                status: Some(1),
                ..
            }
        ),
        "实际：{err:?}"
    );
}

const LEGACY_UNIVERSAL: &str = "net.minecraftforge:forge:1.7.10-10.13.4.1614-1.7.10";

/// 旧版安装要把通用 jar 解到库目录，而同一 Forge 版本的游戏正占着它：报占用并指认文件，不报笼统的
/// IO 失败，原来的系统错误留在原因链上；旧 jar 不动，版本也不算装上。
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_universal_jar_held_by_a_running_game_is_reported_as_locked() {
    let f = fixture();
    let (installer, id) = legacy_installer_needing(&f, "http://unused.invalid/");
    let universal = library(&f, LEGACY_UNIVERSAL);
    put(&universal, b"older-universal");
    let _game = hold_like_a_running_game(&universal);

    let err = install_with(&f, Path::new("java"), &installer)
        .await
        .unwrap_err();

    match &err {
        Error::LibraryFileLocked { path, source } => {
            assert_eq!(path, &universal);
            assert!(
                matches!(source, petalfall_base::Error::Io { path, .. } if *path == universal),
                "{source:?}"
            );
        }
        other => panic!("应为 LibraryFileLocked，实际 {other:?}"),
    }
    assert!(!petalfall_base::retry::RetryableError::is_retryable(&err));
    let shown = err.to_string();
    assert!(shown.contains(&universal.display().to_string()), "{shown}");
    assert!(shown.contains("正被其他程序占用"), "{shown}");
    assert_eq!(std::fs::read(&universal).unwrap(), b"older-universal");
    assert!(!f.layout.version_dir(id).exists());
}

/// 旧版通用 jar 没有 sha1 可比，内容相同时也不写：同一 Forge 版本的游戏开着时这次安装本可以成。
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_universal_jar_identical_to_the_held_one_is_left_alone() {
    let f = fixture();
    let (installer, _) = legacy_installer_needing(&f, "http://unused.invalid/");
    let universal = library(&f, LEGACY_UNIVERSAL);
    put(&universal, b"universal");
    let _game = hold_like_a_running_game(&universal);

    extract_universal_jar(&installer, "forge-universal.jar", &universal)
        .await
        .unwrap();

    assert_eq!(std::fs::read(&universal).unwrap(), b"universal");
}

const BUNDLED_REL: &str = "net/minecraftforge/forge/1.16.5/forge-1.16.5.jar";

/// 地址留空、没写 sha1 的自带库，由 installer 里的 `bytes` 提供。
fn bundled_library(f: &Fixture, bytes: &[u8]) -> (PathBuf, petalfall_version::Library) {
    let installer = write_installer(&f.root, &[(&format!("maven/{BUNDLED_REL}"), bytes)]);
    let library = serde_json::from_value(serde_json::json!({
        "name": "net.minecraftforge:forge:1.16.5",
        "downloads": {"artifact": {"path": BUNDLED_REL, "url": "", "sha1": "", "size": bytes.len()}}
    }))
    .unwrap();
    (installer, library)
}

/// 现代路径的自带库与旧版通用 jar 同一处理：内容不同又被占着时报占用并指认文件。
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bundled_library_held_by_a_running_game_is_reported_as_locked() {
    let f = fixture();
    let (installer, lib) = bundled_library(&f, b"new-bytes");
    let dest = f.layout.library_path(BUNDLED_REL);
    put(&dest, b"older-bytes");
    let _game = hold_like_a_running_game(&dest);

    let err = extract_bundled_libraries(&installer, &[lib], &f.layout)
        .await
        .unwrap_err();

    assert!(
        matches!(&err, Error::LibraryFileLocked { path, .. } if *path == dest),
        "实际：{err:?}"
    );
    assert_eq!(std::fs::read(&dest).unwrap(), b"older-bytes");
}

/// 自带库没写 sha1 时同样按字节比：内容相同就不碰被占着的文件。
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bundled_library_identical_to_the_held_one_is_left_alone() {
    let f = fixture();
    let (installer, lib) = bundled_library(&f, b"same-bytes");
    let dest = f.layout.library_path(BUNDLED_REL);
    put(&dest, b"same-bytes");
    let _game = hold_like_a_running_game(&dest);

    extract_bundled_libraries(&installer, &[lib], &f.layout)
        .await
        .unwrap();

    assert_eq!(std::fs::read(&dest).unwrap(), b"same-bytes");
}

/// 写不进去的原因不是占用（落点是个目录）：不张冠李戴，照原样报 IO 失败。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_universal_jar_failing_for_another_reason_keeps_its_own_error() {
    let f = fixture();
    let (installer, _) = legacy_installer_needing(&f, "http://unused.invalid/");
    let universal = library(&f, LEGACY_UNIVERSAL);
    std::fs::create_dir_all(&universal).unwrap();

    let err = install_with(&f, Path::new("java"), &installer)
        .await
        .unwrap_err();

    assert!(
        matches!(&err, Error::Base(petalfall_base::Error::Io { path, .. }) if *path == universal),
        "实际：{err:?}"
    );
}

/// installer 的 `.sha1` 迟迟不回时取消：不等它，立即以已取消返回，不当成「拿不到校验值」接着下 installer。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_while_fetching_the_installer_sha1_stops_the_install() {
    use std::time::{Duration, Instant};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/forge-installer.jar.sha1"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string("0".repeat(40))
                .set_delay(Duration::from_secs(10)),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/forge-installer.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(legacy_installer_bytes()))
        .expect(0)
        .mount(&server)
        .await;
    let f = fixture();
    let token = CancellationToken::new();
    let cx = InstallContext::new(&f.client, &f.pool, &f.layout, &f.runtime, &f.policy)
        .with_cancel(Some(&token));
    let forge = ForgeInstaller::new(cx, "java");
    let url = format!("{}/forge-installer.jar", server.uri());
    let attempt = forge.install_for_instance(&url, "x");
    tokio::pin!(attempt);

    // 等 `.sha1` 请求真正落到服务器（排队等别的 Forge 安装的时间不算）再取消。
    let sha1_requested = async {
        while server.received_requests().await.unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::select! {
        _ = &mut attempt => panic!(".sha1 还没回来，安装不该结束"),
        () = sha1_requested => {}
    }
    let cancelled_at = Instant::now();
    token.cancel();
    let err = attempt.await.unwrap_err();

    assert!(err.is_cancelled(), "实际：{err:?}");
    // .sha1 要 10 秒才回话，以它为界。
    assert!(
        cancelled_at.elapsed() < Duration::from_secs(10),
        "实际等了 {:?}",
        cancelled_at.elapsed()
    );
}

/// installer 的缓存文件名取自地址的最后一段，地址里的加载器版本号来自远端版本列表或整合包清单。
/// 带反斜杠的版本号在 Windows 上会把落点带出缓存目录：报路径越界，不发请求、不写文件。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_installer_file_name_escaping_the_cache_dir_is_rejected() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(legacy_installer_bytes()))
        .expect(0)
        .mount(&server)
        .await;
    let f = fixture();
    let cx = InstallContext::new(&f.client, &f.pool, &f.layout, &f.runtime, &f.policy);
    let file_name = r"forge-1.20.1-47.2.0\..\..\escaped-installer.jar";
    let url = format!("{}/{file_name}", server.uri());

    let err = ForgeInstaller::new(cx, "java")
        .install_for_instance(&url, "x")
        .await
        .unwrap_err();

    match err {
        Error::UnsafePath {
            entry,
            path,
            problem,
        } => {
            assert_eq!(entry, "Forge 安装器的缓存文件名");
            assert_eq!(path, file_name);
            assert_eq!(problem, petalfall_version::UnsafePath::Backslash);
        }
        other => panic!("应报路径越界，实际：{other:?}"),
    }
    assert!(!f.root.join("escaped-installer.jar").exists());
    assert!(
        !f.root
            .join(concat!(".", petalfall_base::app_slug!(), "-cache"))
            .exists()
    );
}
