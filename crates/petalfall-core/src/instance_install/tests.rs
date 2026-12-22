use super::*;
use crate::instances::tests::{petalfall_at, vanilla_json, write_version};

fn marker_path(instance_dir: &std::path::Path) -> std::path::PathBuf {
    MarkerStore::for_version_dir(instance_dir)
        .path()
        .to_path_buf()
}
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn request(mc: &str, loader: Option<LoaderChoice>, version: Option<&str>) -> InstanceRequest {
    InstanceRequest {
        mc_version: mc.to_owned(),
        loader,
        loader_version: version.map(str::to_owned),
        use_template: false,
        optifine: None,
    }
}

/// 清单里一个空壳原版（无下载、无资源）与 Fabric meta。
async fn mock_meta(server: &MockServer) {
    let base = server.uri();
    Mock::given(method("GET"))
        .and(path("/manifest.json"))
        .respond_with(ResponseTemplate::new(200).set_body_string(format!(
            r#"{{"latest":{{"release":"1.21.1","snapshot":"1.21.1"}},
                    "versions":[{{"id":"1.21.1","type":"release","url":"{base}/1.21.1.json",
                    "time":"t","releaseTime":"t"}}]}}"#
        )))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/1.21.1.json"))
        .respond_with(ResponseTemplate::new(200).set_body_string(vanilla_json("1.21.1")))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/versions/loader/1.21.1/0.16.10/profile/json"))
        .respond_with(ResponseTemplate::new(200).set_body_string(format!(
            r#"{{"id":"fabric-loader-0.16.10-1.21.1","inheritsFrom":"1.21.1","type":"release",
                    "mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient",
                    "libraries":[{{"name":"net.example:loader:0.16.10","url":"{base}/"}}]}}"#
        )))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/net/example/loader/0.16.10/loader-0.16.10.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"loader".to_vec()))
        .mount(server)
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fabric_instance_is_self_contained_under_its_name() {
    let server = MockServer::start().await;
    mock_meta(&server).await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path())
        .with_manifest_url(format!("{}/manifest.json", server.uri()))
        .with_fabric_base(server.uri());
    let req = request("1.21.1", Some(LoaderChoice::Fabric), Some("0.16.10"));

    let marker = petalfall
        .create_instance_dir("周末生存", &req)
        .await
        .unwrap();
    let dir = petalfall.game_dir().join("versions").join("周末生存");
    assert!(marker_path(&dir).is_file(), "安装开始前就写下标记");
    let outcome = petalfall
        .install_instance("周末生存", &req, None)
        .await
        .unwrap();
    petalfall
        .settle_instance_marker("周末生存", marker, MarkerSettlement::Succeeded)
        .await
        .unwrap();

    assert_eq!(outcome.id, "周末生存");
    assert_eq!(
        outcome.loader,
        Some(InstalledLoader {
            choice: LoaderChoice::Fabric,
            version: "0.16.10".into()
        })
    );
    assert_eq!(outcome.libraries, 1);
    assert!(!marker_path(&dir).exists(), "成功后标记删除");
    assert!(
        !dir.join(PETALFALL_META_DIR)
            .join(STAGED_VANILLA_JSON)
            .exists()
    );
    // versions/ 下只有这一个实例，没有多出原版或 fabric-loader-* 目录。
    assert_eq!(
        petalfall.instance_names().await.unwrap(),
        vec!["周末生存".to_owned()]
    );
    let json: VersionJson =
        serde_json::from_slice(&std::fs::read(dir.join("周末生存.json")).unwrap()).unwrap();
    assert_eq!(json.id, "周末生存");
    assert_eq!(json.inherits_from, None);
    assert_eq!(json.client_version.as_deref(), Some("1.21.1"));
    assert_eq!(json.java_version.unwrap().major_version, 21);

    let list = petalfall.list_instances().await.unwrap();
    let crate::instances::InstanceVersion::Ready(ready) = &list[0].version else {
        panic!("新实例应可用");
    };
    assert_eq!(ready.mc_version.as_deref(), Some("1.21.1"));
    assert_eq!(ready.loaders[0].kind, petalfall_version::LoaderKind::Fabric);
    assert!(list[0].incomplete.is_none());
}

/// 加载器的库与资源一起下：资源索引的响应被拖住时，Fabric 加载器的库照样先下到，安装等资源到了才完成。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fabric_libraries_land_while_the_asset_index_is_held_back() {
    use sha1::{Digest, Sha1};
    let server = MockServer::start().await;
    let base = server.uri();
    mock_meta(&server).await;
    let index = br#"{"objects":{}}"#.to_vec();
    let index_sha1: String = Sha1::digest(&index)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let mut version: serde_json::Value = serde_json::from_str(&vanilla_json("1.21.1")).unwrap();
    version["assetIndex"] = serde_json::json!({
        "id": "17", "sha1": index_sha1, "size": index.len(), "url": format!("{base}/17.json"),
    });
    // 比 mock_meta 里那份先挂上的同路由优先：换成带资源索引的原版 JSON。
    Mock::given(method("GET"))
        .and(path("/1.21.1.json"))
        .respond_with(ResponseTemplate::new(200).set_body_string(version.to_string()))
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/17.json"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(index)
                .set_delay(std::time::Duration::from_secs(3)),
        )
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path())
        .with_manifest_url(format!("{base}/manifest.json"))
        .with_fabric_base(server.uri());
    let req = request("1.21.1", Some(LoaderChoice::Fabric), Some("0.16.10"));
    petalfall.create_instance_dir("织布", &req).await.unwrap();
    let library = petalfall
        .layout()
        .libraries_dir()
        .join("net/example/loader/0.16.10/loader-0.16.10.jar");

    let installing = tokio::spawn({
        let petalfall = petalfall.clone();
        let req = req.clone();
        async move { petalfall.install_instance("织布", &req, None).await }
    });
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    while !library.is_file() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "资源索引被拖住时加载器的库也没下到"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(
        !installing.is_finished(),
        "资源索引还没到，安装不该已经完成"
    );

    let outcome = installing.await.unwrap().unwrap();
    assert_eq!(std::fs::read(&library).unwrap(), b"loader");
    assert_eq!(outcome.libraries, 1);
}

/// 十个资源文件里有一个下不动：新建照常完成并报出缺了几个；源上有了以后，补全把它补上。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_asset_is_reported_and_filled_in_by_a_repair() {
    use sha1::{Digest, Sha1};
    let sha1_hex = |bytes: &[u8]| -> String {
        Sha1::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    };
    let server = MockServer::start().await;
    let serve = |route: String, body: Vec<u8>| {
        Mock::given(method("GET"))
            .and(path(route))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
            .mount(&server)
    };
    let base = server.uri();
    let mut objects = serde_json::Map::new();
    let mut held_back = None;
    for n in 0..10 {
        let body = format!("sound-{n}").into_bytes();
        let hash = sha1_hex(&body);
        objects.insert(
            format!("minecraft/sounds/{n}.ogg"),
            serde_json::json!({"hash": hash, "size": body.len()}),
        );
        let route = format!("/{}/{hash}", &hash[..2]);
        if n == 3 {
            held_back = Some((route, hash, body));
        } else {
            serve(route, body).await;
        }
    }
    let (route, hash, body) = held_back.unwrap();
    let index = serde_json::json!({"objects": objects})
        .to_string()
        .into_bytes();
    let mut version: serde_json::Value = serde_json::from_str(&vanilla_json("1.21.1")).unwrap();
    version["assetIndex"] = serde_json::json!({
        "id": "17", "sha1": sha1_hex(&index), "size": index.len(), "url": format!("{base}/17.json"),
    });
    let manifest = serde_json::json!({
        "latest": {"release": "1.21.1", "snapshot": "1.21.1"},
        "versions": [{"id": "1.21.1", "type": "release", "url": format!("{base}/1.21.1.json"),
            "time": "t", "releaseTime": "t"}],
    });
    serve("/manifest.json".into(), manifest.to_string().into_bytes()).await;
    serve("/1.21.1.json".into(), version.to_string().into_bytes()).await;
    serve("/17.json".into(), index).await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path())
        .with_manifest_url(format!("{base}/manifest.json"))
        .with_download_resolver(std::sync::Arc::new(crate::facade::AssetsToMock(base)));
    let req = request("1.21.1", None, None);

    let marker = petalfall.create_instance_dir("原版", &req).await.unwrap();
    let installed = petalfall
        .install_instance("原版", &req, None)
        .await
        .unwrap();
    petalfall
        .settle_instance_marker("原版", marker, MarkerSettlement::Succeeded)
        .await
        .unwrap();

    assert_eq!((installed.assets, installed.missing_assets), (9, 1));
    let object = petalfall.layout().asset_object_path(&hash);
    assert!(!object.exists());

    serve(route, body.clone()).await;
    let (plan, _) = petalfall.begin_repair("原版").await.unwrap();
    assert_eq!(plan, RepairPlan::Complete);
    let repaired = petalfall
        .repair_instance("原版", &plan, None)
        .await
        .unwrap();

    assert_eq!((repaired.assets, repaired.missing_assets), (10, 0));
    assert_eq!(std::fs::read(object).unwrap(), body);
}

fn put_template(petalfall: &Petalfall, files: &[(&str, &[u8])]) {
    let dir = petalfall.template_dir();
    std::fs::create_dir_all(&dir).unwrap();
    for (name, bytes) in files {
        std::fs::write(dir.join(name), bytes).unwrap();
    }
}

fn stages(mut rx: tokio::sync::mpsc::UnboundedReceiver<CoreEvent>) -> Vec<String> {
    let mut stages = Vec::new();
    while let Ok(event) = rx.try_recv() {
        if let CoreEvent::Stage(stage) = event {
            stages.push(stage);
        }
    }
    stages
}

/// 请求了套用：版本 JSON 写好后补上模板文件，标记里记着这次请求；没请求的实例一个文件都不多。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn requested_template_is_applied_once_the_instance_is_installed() {
    let server = MockServer::start().await;
    mock_meta(&server).await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path())
        .with_manifest_url(format!("{}/manifest.json", server.uri()))
        .with_fabric_base(server.uri());
    let servers: Vec<u8> = (0..fastrand::usize(1..2048))
        .map(|_| fastrand::u8(..))
        .collect();
    put_template(
        &petalfall,
        &[
            ("options.txt", b"fov:90\nrenderDistance:16"),
            ("servers.dat", &servers),
        ],
    );
    let req = InstanceRequest {
        use_template: true,
        ..request("1.21.1", Some(LoaderChoice::Fabric), Some("0.16.10"))
    };

    petalfall
        .create_instance_dir("周末生存", &req)
        .await
        .unwrap();
    let dir = petalfall.game_dir().join("versions").join("周末生存");
    let stored = MarkerStore::for_version_dir(&dir)
        .load()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.kind, IncompleteKind::Install { spec: req.spec() });
    assert!(req.spec().use_template);
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let outcome = petalfall
        .install_instance("周末生存", &req, Some(&tx))
        .await
        .unwrap();
    drop(tx);

    assert_eq!(
        outcome.template,
        Some(TemplateOutcome::Applied {
            copied: vec!["options.txt", "servers.dat"],
            kept: vec![],
            left_to_mods: vec![],
        })
    );
    assert_eq!(
        std::fs::read(dir.join("options.txt")).unwrap(),
        b"fov:90\nrenderDistance:16"
    );
    assert_eq!(std::fs::read(dir.join("servers.dat")).unwrap(), servers);
    let stages = stages(rx);
    let at = stages
        .iter()
        .position(|s| s == "沿用默认设置：补充 options.txt、servers.dat")
        .unwrap_or_else(|| panic!("{stages:?}"));
    assert!(
        stages[at + 1].starts_with("实例 周末生存 安装完成"),
        "{stages:?}"
    );

    let plain = request("1.21.1", Some(LoaderChoice::Fabric), Some("0.16.10"));
    petalfall.create_instance_dir("不套", &plain).await.unwrap();
    let outcome = petalfall
        .install_instance("不套", &plain, None)
        .await
        .unwrap();
    assert_eq!(outcome.template, None);
    let other = petalfall.game_dir().join("versions").join("不套");
    assert!(!other.join("options.txt").exists());
    assert!(!other.join("servers.dat").exists());
}

/// 原版正式版在默认档位下不隔离：版本 JSON 写好后才判得出来，判出来就不碰共用的根目录。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn template_is_skipped_for_an_instance_sharing_the_game_dir() {
    let server = MockServer::start().await;
    mock_meta(&server).await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall =
        petalfall_at(tmp.path()).with_manifest_url(format!("{}/manifest.json", server.uri()));
    put_template(&petalfall, &[("options.txt", b"fov:90")]);
    std::fs::create_dir_all(petalfall.game_dir()).unwrap();
    std::fs::write(petalfall.game_dir().join("options.txt"), b"fov:70").unwrap();
    let req = InstanceRequest {
        use_template: true,
        ..request("1.21.1", None, None)
    };

    petalfall.create_instance_dir("原版", &req).await.unwrap();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let outcome = petalfall
        .install_instance("原版", &req, Some(&tx))
        .await
        .unwrap();
    drop(tx);

    assert_eq!(
        outcome.template,
        Some(TemplateOutcome::Skipped(
            crate::template::TemplateSkip::SharedWorkingDir
        ))
    );
    assert_eq!(
        std::fs::read(petalfall.game_dir().join("options.txt")).unwrap(),
        b"fov:70"
    );
    let dir = petalfall.game_dir().join("versions").join("原版");
    assert!(!dir.join("options.txt").exists());
    assert!(
        stages(rx)
            .iter()
            .any(|s| s == "未沿用默认设置：此实例与其他未隔离的实例共用 .minecraft 中的设置"),
    );
}

fn drain(mut rx: tokio::sync::mpsc::UnboundedReceiver<CoreEvent>) -> Vec<CoreEvent> {
    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    events
}

/// 步骤事件按到达先后的 (步骤表, 下标)。
fn phases_of(events: &[CoreEvent]) -> Vec<(Vec<InstallPhase>, usize)> {
    events
        .iter()
        .filter_map(|event| match event {
            CoreEvent::Phase { plan, index } => Some((plan.clone(), *index)),
            _ => None,
        })
        .collect()
}

/// 新建一路报出的步骤：第一条事件就是第一步，表里每一步按先后各报一次、一步不跳，整份表全程不变。
/// 套默认设置时这一步照报，哪怕实例共用游戏目录、最后没有套。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn install_announces_every_phase_once_in_plan_order() {
    use InstallPhase::*;
    let server = MockServer::start().await;
    mock_meta(&server).await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path())
        .with_manifest_url(format!("{}/manifest.json", server.uri()))
        .with_fabric_base(server.uri());
    put_template(&petalfall, &[("options.txt", b"fov:90")]);
    let cases = [
        (
            "织布",
            request("1.21.1", Some(LoaderChoice::Fabric), Some("0.16.10")),
            vec![Metadata, Downloads],
        ),
        (
            "原版",
            InstanceRequest {
                use_template: true,
                ..request("1.21.1", None, None)
            },
            vec![Metadata, Downloads, Template],
        ),
    ];

    for (name, req, plan) in cases {
        petalfall.create_instance_dir(name, &req).await.unwrap();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        petalfall
            .install_instance(name, &req, Some(&tx))
            .await
            .unwrap();
        drop(tx);

        let events = drain(rx);
        assert!(
            matches!(events[0], CoreEvent::Phase { index: 0, .. }),
            "{name}: {events:?}"
        );
        assert_eq!(
            phases_of(&events),
            (0..plan.len())
                .map(|i| (plan.clone(), i))
                .collect::<Vec<_>>(),
            "{name}"
        );
    }
}

#[test]
fn plans_list_the_steps_each_loader_goes_through() {
    use InstallPhase::*;
    let plan = |loader, version: Option<&str>, use_template| {
        install_plan(&InstanceRequest {
            use_template,
            ..request("1.20.1", loader, version)
        })
    };
    for use_template in [false, true] {
        let tail: &[InstallPhase] = if use_template { &[Template] } else { &[] };
        let expect = |steps: &[InstallPhase]| [steps, tail].concat();
        assert_eq!(
            plan(None, None, use_template),
            expect(&[Metadata, Downloads])
        );
        for choice in [LoaderChoice::Fabric, LoaderChoice::Quilt] {
            assert_eq!(
                plan(Some(choice), None, use_template),
                expect(&[Metadata, Downloads])
            );
        }
        for (choice, version) in [
            (LoaderChoice::Forge, "47.2.0"),
            (LoaderChoice::NeoForge, "21.1.77"),
        ] {
            assert_eq!(
                plan(Some(choice), Some(version), use_template),
                expect(&[Metadata, Downloads, LoaderQueue, LoaderProcessors, Verify])
            );
        }
    }
}

/// 单独安装的 OptiFine 与原版文件一起下，下完打补丁，最后整遍校验；与 Forge、NeoForge 一起安装的在加载器校验之后
/// 放进 mods。
#[test]
fn optifine_steps_follow_the_vanilla_files_or_the_forge_install() {
    use InstallPhase::*;
    let with_optifine = |loader, version: Option<&str>| {
        install_plan(&InstanceRequest {
            optifine: Some("HD_U_I6".into()),
            use_template: true,
            ..request("1.20.1", loader, version)
        })
    };
    assert_eq!(
        with_optifine(None, None),
        [Metadata, Downloads, OptiFinePatch, Verify, Template]
    );
    for (choice, version) in [
        (LoaderChoice::Forge, "47.2.18"),
        (LoaderChoice::NeoForge, "26.3.0.119"),
    ] {
        assert_eq!(
            with_optifine(Some(choice), Some(version)),
            [
                Metadata,
                Downloads,
                LoaderQueue,
                LoaderProcessors,
                Verify,
                OptiFineDownload,
                Template
            ],
            "{choice:?}"
        );
    }
}

/// OptiFine 只能单独安装或与 Forge、NeoForge 一起安装；版本号只认字母、数字与下划线。
#[test]
fn optifine_goes_alone_or_with_forge_or_neoforge_and_needs_a_plain_edition() {
    let with = |loader, version: Option<&str>, edition: &str| InstanceRequest {
        optifine: Some(edition.to_owned()),
        ..request("1.20.1", loader, version)
    };
    with(None, None, "HD_U_I6").validate().unwrap();
    with(Some(LoaderChoice::Forge), Some("47.2.18"), "HD_U_I6")
        .validate()
        .unwrap();
    with(Some(LoaderChoice::NeoForge), Some("26.3.0.119"), "HD_U_K3")
        .validate()
        .unwrap();
    for (choice, version) in [
        (LoaderChoice::Fabric, Some("0.16.10")),
        (LoaderChoice::Quilt, None),
    ] {
        match with(Some(choice), version, "HD_U_I6").validate() {
            Err(CoreError::Install(petalfall_install::Error::OptiFineLoaderUnsupported {
                loader,
            })) => assert_eq!(loader, choice.display_name()),
            other => panic!("{choice:?} 应拒绝一起安装 OptiFine，实际：{other:?}"),
        }
    }
    for edition in ["", "HD_U_I6/../x", "HD U I6"] {
        assert!(
            matches!(
                with(None, None, edition).validate(),
                Err(CoreError::Install(
                    petalfall_install::Error::OptiFineBuildNotFound { .. }
                ))
            ),
            "{edition}"
        );
    }
}

#[test]
#[should_panic(expected = "报了两遍")]
fn announcing_a_phase_twice_panics() {
    let announcer =
        PhaseAnnouncer::new(None, vec![InstallPhase::Metadata, InstallPhase::Downloads]);
    announcer.enter(InstallPhase::Downloads);
    announcer.enter(InstallPhase::Downloads);
}

#[test]
#[should_panic(expected = "不在这次的步骤表")]
fn announcing_a_phase_outside_the_plan_panics() {
    let announcer =
        PhaseAnnouncer::new(None, vec![InstallPhase::Metadata, InstallPhase::Downloads]);
    announcer.enter(InstallPhase::Template);
}

fn phase_order_message(checked: Result<()>) -> String {
    match checked {
        Err(CoreError::PhaseOrder(message)) => message,
        other => panic!("应以步骤顺序出错失败，实际是 {other:?}"),
    }
}

/// 正式构建里违约不崩：违约的这一步与之后的步骤都不报，check 交出第一次违约的内部错误，后来的违约不覆盖它。
#[test]
fn a_lenient_announcer_stops_reporting_and_fails_on_the_first_violation() {
    use InstallPhase::*;
    let plan = vec![Metadata, Downloads, LoaderQueue];
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let announcer = PhaseAnnouncer::new(Some(&tx), plan.clone()).lenient();
    announcer.enter(Metadata);
    announcer.check().expect("还没违约");
    announcer.enter(Template);
    announcer.enter(Downloads);
    announcer.enter(Downloads);
    assert_eq!(
        phase_order_message(announcer.check()),
        format!("步骤 Template 不在这次的步骤表 {plan:?} 里")
    );
    drop(announcer);
    drop(tx);
    assert_eq!(phases_of(&drain(rx)), vec![(plan, 0)]);
}

/// 报两遍与往回报在正式构建里也各自交出说明，违约之前报的照常发出。
#[test]
fn a_lenient_announcer_names_each_kind_of_violation() {
    use InstallPhase::*;
    let plan = vec![Metadata, Downloads, LoaderQueue];
    for (steps, expected, reported) in [
        (
            vec![Metadata, Metadata],
            format!("步骤 Metadata 报了两遍：上一步报的就是它，步骤表 {plan:?}"),
            vec![0],
        ),
        (
            vec![Metadata, LoaderQueue, Downloads],
            format!("步骤 Downloads 报在了它后面的步骤之后：步骤表 {plan:?}"),
            vec![0, 2],
        ),
    ] {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let announcer = PhaseAnnouncer::new(Some(&tx), plan.clone()).lenient();
        for phase in &steps {
            announcer.enter(*phase);
        }
        assert_eq!(
            phase_order_message(announcer.check()),
            expected,
            "{steps:?}"
        );
        drop(announcer);
        drop(tx);
        assert_eq!(
            phases_of(&drain(rx)),
            reported
                .into_iter()
                .map(|index| (plan.clone(), index))
                .collect::<Vec<_>>(),
            "{steps:?}"
        );
    }
}

/// 正式构建里改写动了已报过的步骤同样不崩：违约随游标带给接着报的播报器，它一步都不再报，check 交出这次违约。
#[test]
fn a_lenient_revision_carries_the_violation_into_the_resumed_announcer() {
    use InstallPhase::*;
    let announcer = PhaseAnnouncer::new(None, prelude_plan()).lenient();
    announcer.enter(ModpackDownload);
    announcer.enter(ModpackRead);
    let mut revised = prelude_plan();
    revised[1] = Metadata;
    let cursor = announcer.revise(revised.clone());
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let resumed = PhaseAnnouncer::resume(Some(&tx), cursor);
    resumed.enter(Downloads);
    assert_eq!(
        phase_order_message(resumed.check()),
        format!(
            "改写步骤表动了已经报过的前 2 步：旧表 {:?}，新表 {revised:?}",
            prelude_plan()
        )
    );
    drop(resumed);
    drop(tx);
    assert_eq!(
        phases_of(&drain(rx)),
        Vec::<(Vec<InstallPhase>, usize)>::new()
    );
}

/// 导入整合包开工时预排的表（加载器、远程文件与覆盖文件都还不知道）。
fn prelude_plan() -> Vec<InstallPhase> {
    use InstallPhase::*;
    vec![ModpackDownload, ModpackRead, Downloads, ModpackOverrides]
}

/// 改写本身不发事件；改写之后的每一条步骤事件都带新表，下标按新表算，跳过的步骤不占事件。
#[test]
fn steps_after_a_revision_carry_the_revised_plan() {
    use InstallPhase::*;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let announcer = PhaseAnnouncer::new(Some(&tx), prelude_plan());
    announcer.enter(ModpackDownload);
    announcer.enter(ModpackRead);
    let exact = vec![
        ModpackDownload,
        ModpackRead,
        Downloads,
        LoaderQueue,
        LoaderProcessors,
        ModpackOverrides,
        Template,
    ];
    let cursor = announcer.revise(exact.clone());
    let before_resume = std::iter::from_fn(|| rx.try_recv().ok()).collect::<Vec<_>>();
    assert_eq!(
        phases_of(&before_resume),
        vec![(prelude_plan(), 0), (prelude_plan(), 1)]
    );

    let resumed = PhaseAnnouncer::resume(Some(&tx), cursor);
    resumed.enter(Downloads);
    resumed.enter(LoaderProcessors);
    resumed.enter(Template);
    drop(resumed);
    drop(tx);
    assert_eq!(
        phases_of(&drain(rx)),
        vec![(exact.clone(), 2), (exact.clone(), 4), (exact, 6)]
    );
}

/// 只改还没报到的步骤都不算违约，紧挨着已报前缀的那一步也可以换掉；一步都没报时整张表随便改；表里每一步
/// 都报过之后还可以往后接。随机切一刀：前 `cut` 步报过，后面换成随机挑的另一些步骤，接着报的下标从 `cut` 起。
#[test]
fn revising_only_the_unreported_steps_is_allowed() {
    use InstallPhase::*;
    let seed = fastrand::get_seed();

    // 一步都没报：从预排的表改成毫不相干的表，第一步的下标是 0。
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let cursor = PhaseAnnouncer::new(Some(&tx), prelude_plan()).revise(vec![Verify, Template]);
    PhaseAnnouncer::resume(Some(&tx), cursor).enter(Verify);
    drop(tx);
    assert_eq!(phases_of(&drain(rx)), vec![(vec![Verify, Template], 0)]);

    // 紧挨着已报前缀的那一步（ModpackRead）被删掉，Downloads 顶到下标 1。
    let announcer = PhaseAnnouncer::new(None, prelude_plan());
    announcer.enter(ModpackDownload);
    let cursor = announcer.revise(vec![ModpackDownload, Downloads, ModpackOverrides]);
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    PhaseAnnouncer::resume(Some(&tx), cursor).enter(Downloads);
    drop(tx);
    assert_eq!(
        phases_of(&drain(rx)),
        vec![(vec![ModpackDownload, Downloads, ModpackOverrides], 1)]
    );

    // 整张表都报完了：新表原样保留全部旧步骤，再接一步。
    let announcer = PhaseAnnouncer::new(None, vec![ModpackRead, Metadata]);
    announcer.enter(ModpackRead);
    announcer.enter(Metadata);
    let cursor = announcer.revise(vec![ModpackRead, Metadata, Template]);
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    PhaseAnnouncer::resume(Some(&tx), cursor).enter(Template);
    drop(tx);
    assert_eq!(
        phases_of(&drain(rx)),
        vec![(vec![ModpackRead, Metadata, Template], 2)]
    );

    let prelude = prelude_plan();
    let cut = fastrand::usize(0..=prelude.len());
    let mut tail = vec![
        Metadata,
        LoaderQueue,
        LoaderProcessors,
        OptiFineDownload,
        OptiFinePatch,
        Verify,
        Template,
    ];
    fastrand::shuffle(&mut tail);
    tail.truncate(fastrand::usize(1..=tail.len()));
    let revised = [&prelude[..cut], &tail[..]].concat();
    let announcer = PhaseAnnouncer::new(None, prelude.clone());
    for phase in &prelude[..cut] {
        announcer.enter(*phase);
    }
    let cursor = announcer.revise(revised.clone());
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let resumed = PhaseAnnouncer::resume(Some(&tx), cursor);
    for phase in &tail {
        resumed.enter(*phase);
    }
    drop(resumed);
    drop(tx);
    assert_eq!(
        phases_of(&drain(rx)),
        (cut..revised.len())
            .map(|i| (revised.clone(), i))
            .collect::<Vec<_>>(),
        "seed {seed}，切在 {cut}，后接 {tail:?}"
    );
}

/// 表里有的步骤答有、没有的答没有，报没报过都不影响；改写之后按新表答：新加的答有，删掉的答没有。
#[test]
fn plans_answers_against_the_current_plan() {
    use InstallPhase::*;
    let announcer = PhaseAnnouncer::new(None, prelude_plan());
    for phase in prelude_plan() {
        assert!(announcer.plans(phase), "{phase:?}");
    }
    for phase in [Template, Verify, Metadata, LoaderQueue, LoaderProcessors] {
        assert!(!announcer.plans(phase), "{phase:?}");
    }
    announcer.enter(ModpackDownload);
    announcer.enter(ModpackRead);
    assert!(announcer.plans(ModpackDownload), "报过的步骤仍在表里");

    let revised = vec![
        ModpackDownload,
        ModpackRead,
        Downloads,
        LoaderQueue,
        Template,
    ];
    let resumed = PhaseAnnouncer::resume(None, announcer.revise(revised.clone()));
    for phase in &revised {
        assert!(resumed.plans(*phase), "{phase:?}");
    }
    for phase in [ModpackOverrides, Metadata, Verify] {
        assert!(!resumed.plans(phase), "{phase:?}");
    }
}

/// 接着报时已报过的步骤不能再报：回到更早的一步。
#[test]
#[should_panic(expected = "报在了它后面的步骤之后：")]
fn a_resumed_announcer_refuses_to_go_back() {
    use InstallPhase::*;
    let announcer = PhaseAnnouncer::new(None, prelude_plan());
    announcer.enter(ModpackDownload);
    announcer.enter(ModpackRead);
    let resumed = PhaseAnnouncer::resume(None, announcer.revise(prelude_plan()));
    resumed.enter(ModpackDownload);
}

/// 接着报时已报过的步骤不能再报：把改写前最后报的那一步再报一遍。
#[test]
#[should_panic(expected = "报了两遍：上一步报的就是它")]
fn a_resumed_announcer_refuses_the_last_reported_step_again() {
    use InstallPhase::*;
    let announcer = PhaseAnnouncer::new(None, prelude_plan());
    announcer.enter(ModpackRead);
    let resumed = PhaseAnnouncer::resume(None, announcer.revise(prelude_plan()));
    resumed.enter(ModpackRead);
}

/// 已报前缀的最后一步（下标 1）被换掉，哪怕后面原样不动也是违约。
#[test]
#[should_panic(expected = "改写步骤表动了已经报过的前 2 步")]
fn revising_the_last_reported_step_panics() {
    use InstallPhase::*;
    let announcer = PhaseAnnouncer::new(None, prelude_plan());
    announcer.enter(ModpackDownload);
    announcer.enter(ModpackRead);
    let mut revised = prelude_plan();
    revised[1] = Metadata;
    announcer.revise(revised);
}

/// 新表比已报前缀还短，同样是动了已报过的步骤。
#[test]
#[should_panic(expected = "改写步骤表动了已经报过的前 3 步")]
fn revising_to_a_plan_shorter_than_the_reported_prefix_panics() {
    use InstallPhase::*;
    let announcer = PhaseAnnouncer::new(None, prelude_plan());
    announcer.enter(ModpackDownload);
    announcer.enter(Downloads);
    announcer.revise(vec![ModpackDownload, ModpackRead]);
}

#[test]
fn request_round_trips_through_the_marker_spec() {
    for use_template in [true, false] {
        for (loader, version) in [
            (None, None),
            (Some(LoaderChoice::Fabric), None),
            (Some(LoaderChoice::Quilt), Some("0.27.1")),
            (Some(LoaderChoice::Forge), Some("47.4.20")),
            (Some(LoaderChoice::NeoForge), Some("21.1.77")),
        ] {
            let req = InstanceRequest {
                use_template,
                ..request("1.21.1", loader, version)
            };
            let spec = req.spec();
            assert_eq!(spec.use_template, use_template);
            assert_eq!(InstanceRequest::from_spec("x", &spec).unwrap(), req);
        }
    }
}

#[test]
fn template_stage_names_copied_and_kept_files() {
    use crate::template::TemplateSkip;
    assert_eq!(
        template_stage(&TemplateOutcome::Applied {
            copied: vec!["servers.dat"],
            kept: vec!["options.txt", "optionsof.txt"],
            left_to_mods: vec![],
        }),
        "沿用默认设置：补充 servers.dat（保留已有的 options.txt、optionsof.txt）"
    );
    assert_eq!(
        template_stage(&TemplateOutcome::Applied {
            copied: vec![],
            kept: vec!["options.txt"],
            left_to_mods: vec![],
        }),
        "沿用默认设置：保留已有的 options.txt"
    );
    assert_eq!(
        template_stage(&TemplateOutcome::Applied {
            copied: vec!["options.txt", "servers.dat"],
            kept: vec![],
            left_to_mods: vec![],
        }),
        "沿用默认设置：补充 options.txt、servers.dat"
    );
    assert_eq!(
        template_stage(&TemplateOutcome::Applied {
            copied: vec!["optionsof.txt"],
            kept: vec!["optionsshaders.txt"],
            left_to_mods: vec!["options.txt", "servers.dat"],
        }),
        "沿用默认设置：补充 optionsof.txt（保留已有的 optionsshaders.txt；options.txt、servers.dat 交由整合包中 Mod 的默认设置处理）"
    );
    assert_eq!(
        template_stage(&TemplateOutcome::Applied {
            copied: vec!["servers.dat"],
            kept: vec![],
            left_to_mods: vec!["options.txt"],
        }),
        "沿用默认设置：补充 servers.dat（options.txt 交由整合包中 Mod 的默认设置处理）"
    );
    assert_eq!(
        template_stage(&TemplateOutcome::Applied {
            copied: vec![],
            kept: vec![],
            left_to_mods: vec!["options.txt"],
        }),
        "沿用默认设置：options.txt 交由整合包中 Mod 的默认设置处理"
    );
    assert_eq!(
        template_stage(&TemplateOutcome::Skipped(TemplateSkip::Empty)),
        "未沿用默认设置：暂无默认设置"
    );
    assert_eq!(
        template_stage(&TemplateOutcome::Skipped(TemplateSkip::Disabled)),
        "未沿用默认设置：新建实例时沿用默认设置已在「设置 · 游戏」中关闭"
    );
}

#[tokio::test]
async fn creating_an_existing_name_reports_duplicate_and_leaves_it_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let dir = write_version(petalfall.game_dir(), "Survival", &vanilla_json("1.21.1"));
    let err = petalfall
        .create_instance_dir("survival", &request("1.21.1", None, None))
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        CoreError::Instance(InstanceError::InvalidName {
            violation: NameViolation::Duplicate,
            ..
        })
    ));
    assert!(!marker_path(&dir).exists());

    let err = petalfall
        .create_instance_dir("x", &request("1.21.1", Some(LoaderChoice::Forge), None))
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        CoreError::Install(petalfall_install::Error::LoaderVersionNotFound { .. })
    ));
    assert!(!petalfall.game_dir().join("versions").join("x").exists());
}

/// 同名旧实例在启动器之外（资源管理器、共用游戏目录的别的启动器）被删掉后，它的游玩记录还在；新建的
/// 同名实例从零算起。撞名失败时不动已有实例的记录，别的实例与别的游戏目录的记录也不动。
#[tokio::test]
async fn new_instance_does_not_inherit_records_of_a_vanished_namesake() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let other = tmp.path().join("HMCL").join(".minecraft");
    let hour = 3_600_000;
    for (game_dir, id) in [
        (petalfall.game_dir(), "周末生存"),
        (petalfall.game_dir(), "Survival"),
        (petalfall.game_dir(), "别的"),
        (other.as_path(), "周末生存"),
    ] {
        crate::playtime::record_play(tmp.path(), game_dir, id, 0, hour)
            .await
            .unwrap();
    }
    write_version(petalfall.game_dir(), "Survival", &vanilla_json("1.21.1"));

    petalfall
        .create_instance_dir("survival", &request("1.21.1", None, None))
        .await
        .unwrap_err();
    petalfall
        .create_instance_dir("周末生存", &request("1.21.1", None, None))
        .await
        .unwrap();

    let summaries = petalfall.play_summaries().await.unwrap();
    assert_eq!(
        summaries.keys().collect::<Vec<_>>(),
        vec!["Survival", "别的"]
    );
    assert_eq!(summaries["Survival"].playtime_min, 60);
    let elsewhere = Petalfall::for_test(
        crate::config::PetalfallConfig::default(),
        tmp.path().to_path_buf(),
        other,
    );
    assert_eq!(
        elsewhere.play_summaries().await.unwrap()["周末生存"].playtime_min,
        60
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_install_keeps_the_directory_with_a_failed_marker_and_repair_reinstalls() {
    let server = MockServer::start().await;
    mock_meta(&server).await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path())
        .with_manifest_url(format!("{}/manifest.json", server.uri()))
        .with_fabric_base(server.uri());
    // 不存在的 loader 版本：meta 404，安装失败。
    let bad = request("1.21.1", Some(LoaderChoice::Fabric), Some("9.9.9"));
    let marker = petalfall.create_instance_dir("半成品", &bad).await.unwrap();
    let err = petalfall
        .install_instance("半成品", &bad, None)
        .await
        .unwrap_err();
    petalfall
        .settle_instance_marker(
            "半成品",
            marker,
            MarkerSettlement::Failed(MarkerError {
                code: "install_failed".into(),
                message: err.to_string(),
            }),
        )
        .await
        .unwrap();

    let dir = petalfall.game_dir().join("versions").join("半成品");
    let stored = MarkerStore::for_version_dir(&dir)
        .load()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.outcome, IncompleteOutcome::Failed);
    assert_eq!(stored.error.as_ref().unwrap().code, "install_failed");
    assert_eq!(stored.kind, IncompleteKind::Install { spec: bad.spec() });

    // 修复照标记里的内容重装；把标记里的版本改成存在的那个，模拟「网络恢复后重试」。
    let good = request("1.21.1", Some(LoaderChoice::Fabric), Some("0.16.10"));
    MarkerStore::for_version_dir(&dir)
        .save(&IncompleteMarker {
            kind: IncompleteKind::Install { spec: good.spec() },
            ..stored
        })
        .await
        .unwrap();
    let (plan, marker) = petalfall.begin_repair("半成品").await.unwrap();
    assert_eq!(plan, RepairPlan::Reinstall(good));
    assert_eq!(marker.outcome, IncompleteOutcome::Pending);
    let outcome = petalfall
        .repair_instance("半成品", &plan, None)
        .await
        .unwrap();
    assert!(outcome.reinstalled);
    petalfall
        .settle_instance_marker("半成品", marker, MarkerSettlement::Succeeded)
        .await
        .unwrap();
    assert!(!marker_path(&dir).exists(), "修复成功后标记清掉");
    assert!(dir.join("半成品.json").is_file());
}

#[tokio::test]
async fn repair_of_a_complete_instance_writes_then_clears_a_repair_marker() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let dir = write_version(
        petalfall.game_dir(),
        "1.21.1",
        r#"{"id":"1.21.1","type":"release","mainClass":"M"}"#,
    );
    let (plan, marker) = petalfall.begin_repair("1.21.1").await.unwrap();
    assert_eq!(plan, RepairPlan::Complete);
    let on_disk = MarkerStore::for_version_dir(&dir)
        .load()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(on_disk.kind, IncompleteKind::Repair);
    assert_eq!(on_disk.outcome, IncompleteOutcome::Pending);

    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let outcome = petalfall
        .repair_instance("1.21.1", &plan, Some(&tx))
        .await
        .unwrap();
    drop(tx);
    assert!(!outcome.reinstalled);
    assert_eq!(outcome.libraries, 0);
    assert_eq!(
        phases_of(&drain(rx)),
        vec![(vec![InstallPhase::Downloads], 0)]
    );
    petalfall
        .settle_instance_marker("1.21.1", marker.clone(), MarkerSettlement::Succeeded)
        .await
        .unwrap();
    assert!(!marker_path(&dir).exists());

    // 被取消时标记留下并记为 cancelled。
    petalfall
        .settle_instance_marker("1.21.1", marker, MarkerSettlement::Cancelled)
        .await
        .unwrap();
    let cancelled = MarkerStore::for_version_dir(&dir)
        .load()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cancelled.outcome, IncompleteOutcome::Cancelled);
}

/// 整合包导入中断的实例即使版本 JSON 已经写好也不能按「补全」处理：报不可补全，标记原样留着。
/// 装好之后版本 JSON 被手工删掉或写坏：这时已经没有未完成标记，只有安装记录说得出当初装的是什么。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lost_version_json_is_reinstalled_from_the_install_record() {
    let server = MockServer::start().await;
    mock_meta(&server).await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path())
        .with_manifest_url(format!("{}/manifest.json", server.uri()))
        .with_fabric_base(server.uri());
    let id = "周末生存";
    let req = request("1.21.1", Some(LoaderChoice::Fabric), Some("0.16.10"));
    let marker = petalfall.create_instance_dir(id, &req).await.unwrap();
    petalfall.install_instance(id, &req, None).await.unwrap();
    petalfall
        .settle_instance_marker(id, marker, MarkerSettlement::Succeeded)
        .await
        .unwrap();
    let dir = petalfall.game_dir().join("versions").join(id);
    let json = dir.join(format!("{id}.json"));
    let installed = std::fs::read_to_string(&json).unwrap();
    // 玩家的 Mod 不能因为修复而丢。
    std::fs::create_dir_all(dir.join("mods")).unwrap();
    std::fs::write(dir.join("mods").join("sodium.jar"), b"jar").unwrap();

    for damage in [
        Box::new(|p: &std::path::Path| std::fs::remove_file(p).unwrap())
            as Box<dyn Fn(&std::path::Path)>,
        Box::new(|p: &std::path::Path| std::fs::write(p, "{ not json").unwrap()),
    ] {
        damage(&json);
        let (plan, marker) = petalfall.begin_repair(id).await.unwrap();
        assert_eq!(plan, RepairPlan::Reinstall(req.clone()));
        assert!(matches!(marker.kind, IncompleteKind::Install { .. }));
        let outcome = petalfall.repair_instance(id, &plan, None).await.unwrap();
        assert!(outcome.reinstalled);
        petalfall
            .settle_instance_marker(id, marker, MarkerSettlement::Succeeded)
            .await
            .unwrap();
        assert_eq!(std::fs::read_to_string(&json).unwrap(), installed);
    }
    assert!(dir.join("mods").join("sodium.jar").exists());
    assert!(!marker_path(&dir).exists());
}

/// 没指定版本时记下的是这次实际装上的，不是「推荐版」：日后修复不该换掉玩家的加载器版本。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn install_record_keeps_the_version_that_was_actually_installed() {
    let server = MockServer::start().await;
    mock_meta(&server).await;
    Mock::given(method("GET"))
            .and(path("/v2/versions/loader/1.21.1"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"[{"loader":{"separator":".","build":10,"maven":"m","version":"0.16.10","stable":true}}]"#,
            ))
            .mount(&server)
            .await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path())
        .with_manifest_url(format!("{}/manifest.json", server.uri()))
        .with_fabric_base(server.uri());
    let req = InstanceRequest {
        use_template: true,
        ..request("1.21.1", Some(LoaderChoice::Fabric), None)
    };
    petalfall.create_instance_dir("推荐版", &req).await.unwrap();
    petalfall
        .install_instance("推荐版", &req, None)
        .await
        .unwrap();
    let dir = petalfall.game_dir().join("versions").join("推荐版");
    assert_eq!(
        InstallRecordStore::for_version_dir(&dir)
            .load()
            .await
            .unwrap(),
        Some(InstallSpec {
            mc_version: "1.21.1".into(),
            loader: Some("fabric".into()),
            loader_version: Some("0.16.10".into()),
            use_template: false,
            optifine: None,
        })
    );
}

#[tokio::test]
async fn interrupted_modpack_import_is_not_repairable_and_keeps_its_marker() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let dir = write_version(petalfall.game_dir(), "整合包", &vanilla_json("1.21.1"));
    let store = MarkerStore::for_version_dir(&dir);
    let marker = IncompleteMarker::pending(
        IncompleteKind::Modpack {
            task_id: "mp#1".into(),
        },
        1_700_000_000_000,
    );
    store.save(&marker).await.unwrap();

    let err = petalfall.begin_repair("整合包").await.unwrap_err();
    match err {
        CoreError::NotRepairable { id, reason } => {
            assert_eq!(id, "整合包");
            assert!(reason.to_string().contains("重新导入"), "{reason}");
        }
        other => panic!("应报不可补全：{other:?}"),
    }
    assert_eq!(store.load().await.unwrap(), Some(marker));
}

#[tokio::test]
async fn broken_instance_without_install_record_is_not_repairable() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    std::fs::create_dir_all(petalfall.game_dir().join("versions").join("空的")).unwrap();
    let err = petalfall.begin_repair("空的").await.unwrap_err();
    assert!(
        matches!(err, CoreError::NotRepairable { .. }),
        "实际：{err:?}"
    );
}

/// 对一个实例发起补全的结论：修得好时是定下的方案，修不好时是报的原因。
async fn repair_verdict(
    petalfall: &Petalfall,
    id: &str,
) -> std::result::Result<RepairPlan, String> {
    match petalfall.begin_repair(id).await {
        Ok((plan, _)) => Ok(plan),
        Err(CoreError::NotRepairable { reason, .. }) => Err(reason.to_string()),
        Err(other) => panic!("{id} 应定出方案或报不可补全：{other:?}"),
    }
}

/// 实例列表说的修不好的原因就是补全报的那句：修不好的逐字相同，修得好的列表上为空、补全也不拒。
#[tokio::test]
async fn listed_unrepairable_reason_matches_what_repair_reports() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    let versions = game.join("versions");
    let fabric = request("1.21.1", Some(LoaderChoice::Fabric), Some("0.16.10"));
    // 装好之后版本 JSON 被删：只剩安装记录。
    InstallRecordStore::for_version_dir(&versions.join("有记录"))
        .save(&fabric.spec())
        .await
        .unwrap();
    // 新建在写出版本 JSON 之前失败：带安装标记。
    MarkerStore::for_version_dir(&versions.join("装到一半"))
        .save(&IncompleteMarker::pending(
            IncompleteKind::Install {
                spec: fabric.spec(),
            },
            1_700_000_000_000,
        ))
        .await
        .unwrap();
    // 整合包导入在写出版本 JSON 之前中断：带整合包标记。
    MarkerStore::for_version_dir(&versions.join("导到一半"))
        .save(&IncompleteMarker::pending(
            IncompleteKind::Modpack {
                task_id: "mp#1".into(),
            },
            1_700_000_000_000,
        ))
        .await
        .unwrap();
    write_version(&game, "完好", &vanilla_json("完好"));
    std::fs::create_dir_all(versions.join("空的")).unwrap();
    write_version(&game, "写坏了", "{ not json");
    // 安装记录里的加载器这一版认不出来：照它装不回去，与没有记录一样修不好。
    InstallRecordStore::for_version_dir(&versions.join("认不出加载器"))
        .save(&InstallSpec {
            loader: Some("rift".into()),
            ..fabric.spec()
        })
        .await
        .unwrap();
    // 安装标记里的加载器认不出来：原因点出的是未完成标记，不是安装记录。
    MarkerStore::for_version_dir(&versions.join("标记里认不出"))
        .save(&IncompleteMarker::pending(
            IncompleteKind::Install {
                spec: InstallSpec {
                    loader: Some("rift".into()),
                    ..fabric.spec()
                },
            },
            1_700_000_000_000,
        ))
        .await
        .unwrap();

    let list = petalfall.list_instances().await.unwrap();

    let expected = [
        ("有记录", Ok(RepairPlan::Reinstall(fabric.clone()))),
        ("装到一半", Ok(RepairPlan::Reinstall(fabric.clone()))),
        (
            "导到一半",
            Err(refusal(
                UnrepairableKind::Modpack,
                "整合包未导入完成，缺失的 Mod 与配置无法补全。请删除此实例后重新导入",
            )),
        ),
        ("完好", Ok(RepairPlan::Complete)),
        (
            "空的",
            Err(no_record("缺少版本 JSON，且未记录原先安装的内容")),
        ),
        (
            "写坏了",
            Err(no_record(
                "版本 JSON 损坏：key must be a string at line 1 column 3，且未记录原先安装的内容",
            )),
        ),
        (
            "认不出加载器",
            Err(unknown_loader(
                SpecSource::Record,
                "安装记录中的加载器 rift 无法识别",
            )),
        ),
        (
            "标记里认不出",
            Err(unknown_loader(
                SpecSource::Marker,
                "未完成标记中的加载器 rift 无法识别",
            )),
        ),
    ];
    assert_eq!(list.len(), expected.len());
    for (id, verdict) in expected {
        let listed = list.iter().find(|i| i.id == id).unwrap();
        assert_eq!(listed.unrepairable, verdict.clone().err(), "{id} 在列表上");
        assert_eq!(
            repair_verdict(&petalfall, id).await,
            verdict.map_err(|refusal| refusal.reason),
            "{id} 去补全"
        );
    }
}

fn refusal(kind: UnrepairableKind, reason: &str) -> Unrepairable {
    Unrepairable {
        kind,
        reason: reason.to_owned(),
    }
}

/// `source` 里写的加载器是 rift 的那一种。
fn unknown_loader(source: SpecSource, reason: &str) -> Unrepairable {
    let unknown = UnknownLoader {
        source,
        loader: "rift".to_owned(),
    };
    refusal(UnrepairableKind::UnknownLoader(unknown), reason)
}

/// 没有安装记录、原因里也不带改名提示的那一种。
fn no_record(reason: &str) -> Unrepairable {
    refusal(UnrepairableKind::NoRecord { rename_to: None }, reason)
}

/// 版本 JSON 读不出来（这里让 `<id>.json` 是个目录，读文件必报 IO 错）：有没有安装记录都修不好。列表上的原因与
/// 补全报的是同一句「版本 JSON 读不出来：」后接读盘错误与系统给的原因，不说「也没有记下当初装的是什么」；补全在
/// 写标记之前就拒绝，不会照安装记录去重装。
#[tokio::test]
async fn an_unreadable_version_json_is_not_repairable_with_or_without_an_install_record() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let versions = petalfall.game_dir().join("versions");
    let fabric = request("1.21.1", Some(LoaderChoice::Fabric), Some("0.16.10"));
    InstallRecordStore::for_version_dir(&versions.join("有记录"))
        .save(&fabric.spec())
        .await
        .unwrap();
    let ids = ["有记录", "没记录"];
    for id in ids {
        std::fs::create_dir_all(versions.join(id).join(format!("{id}.json"))).unwrap();
    }

    let list = petalfall.list_instances().await.unwrap();
    assert_eq!(list.len(), ids.len());
    for id in ids {
        let json = versions.join(id).join(format!("{id}.json"));
        let expected = format!(
            "无法读取版本 JSON：文件 IO 失败: {}：{}",
            json.display(),
            std::fs::read(&json).unwrap_err()
        );
        let listed = list.iter().find(|i| i.id == id).unwrap();
        assert!(
            matches!(
                &listed.version,
                crate::instances::InstanceVersion::Broken(BrokenReason::Unreadable(_))
            ),
            "{id}：{:?}",
            listed.version
        );
        assert_eq!(
            listed.unrepairable,
            Some(refusal(UnrepairableKind::Unreadable, &expected)),
            "{id} 在列表上"
        );
        assert_eq!(
            repair_verdict(&petalfall, id).await,
            Err(expected),
            "{id} 去补全"
        );
        assert!(
            !marker_path(&versions.join(id)).exists(),
            "{id} 补全在写标记之前就拒绝"
        );
    }
}

/// 版本 JSON 读不出来、未完成标记是 install（新建在写出版本 JSON 之后失败）：照标记重装最后也要把版本 JSON 写回
/// 那个位置，同样修不好。列表上的原因与补全、重装加载器报的都是读不出来那句，两者在写标记之前就拒绝，原来的标记
/// 原样留着。整合包没导入完的照旧是重新导入那句。
#[tokio::test]
async fn an_unreadable_version_json_is_not_repairable_from_an_install_marker_either() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let versions = petalfall.game_dir().join("versions");
    let fabric = request("1.21.1", Some(LoaderChoice::Fabric), Some("0.16.10"));
    let install = IncompleteMarker {
        error: Some(MarkerError {
            code: "network_failed".into(),
            message: "连不上".into(),
        }),
        outcome: IncompleteOutcome::Failed,
        ..IncompleteMarker::pending(
            IncompleteKind::Install {
                spec: fabric.spec(),
            },
            1_700_000_000_000,
        )
    };
    let modpack = IncompleteMarker::pending(
        IncompleteKind::Modpack {
            task_id: "mp#1".into(),
        },
        1_700_000_000_000,
    );
    for (id, marker) in [("装到一半", &install), ("导到一半", &modpack)] {
        std::fs::create_dir_all(versions.join(id).join(format!("{id}.json"))).unwrap();
        MarkerStore::for_version_dir(&versions.join(id))
            .save(marker)
            .await
            .unwrap();
    }
    let json = versions.join("装到一半").join("装到一半.json");
    let expected = [
        (
            "装到一半",
            &install,
            refusal(
                UnrepairableKind::Unreadable,
                &format!(
                    "无法读取版本 JSON：文件 IO 失败: {}：{}",
                    json.display(),
                    std::fs::read(&json).unwrap_err()
                ),
            ),
        ),
        (
            "导到一半",
            &modpack,
            refusal(
                UnrepairableKind::Modpack,
                "整合包未导入完成，缺失的 Mod 与配置无法补全。请删除此实例后重新导入",
            ),
        ),
    ];

    let list = petalfall.list_instances().await.unwrap();
    assert_eq!(list.len(), expected.len());
    for (id, marker, unrepairable) in expected {
        let listed = list.iter().find(|i| i.id == id).unwrap();
        assert!(
            matches!(
                &listed.version,
                crate::instances::InstanceVersion::Broken(BrokenReason::Unreadable(_))
            ),
            "{id}：{:?}",
            listed.version
        );
        assert_eq!(
            listed.unrepairable.as_ref(),
            Some(&unrepairable),
            "{id} 在列表上"
        );
        assert_eq!(
            repair_verdict(&petalfall, id).await,
            Err(unrepairable.reason.clone()),
            "{id} 去补全"
        );
        match petalfall.begin_loader_reinstall(id).await {
            Err(CoreError::NotRepairable { reason, .. }) => {
                assert_eq!(reason.to_string(), unrepairable.reason, "{id} 重装加载器");
            }
            other => panic!("{id} 重装加载器应报不可补全：{other:?}"),
        }
        assert_eq!(
            MarkerStore::for_version_dir(&versions.join(id))
                .load()
                .await
                .unwrap()
                .as_ref(),
            Some(marker),
            "{id} 在写标记之前就拒绝"
        );
    }
}

/// 别人打包时把实例目录改了名、里面的版本 JSON 还叫原来的名字：恰好一份时列表与补全都点出它的名字，没有或不止
/// 一份时不提。只看缺版本 JSON 的实例目录顶层：id 对不上自己文件名的、不是版本 JSON 的、子目录里的都不算。
#[tokio::test]
async fn a_misnamed_version_json_is_named_only_when_there_is_exactly_one() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    let versions = game.join("versions");
    let put = |dir: &std::path::Path, name: &str, contents: &str| {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(name), contents).unwrap();
    };
    let one = versions.join("atm10");
    put(
        &one,
        "All the Mods 10.json",
        &vanilla_json("All the Mods 10"),
    );
    put(&one, "改过 id.json", &vanilla_json("别的名字"));
    put(&one, "usercache.json", "[]");
    put(&one.join("config"), "config.json", &vanilla_json("config"));
    put(&versions.join("一份也没有"), "usercache.json", "[]");
    let two = versions.join("两份");
    put(&two, "甲.json", &vanilla_json("甲"));
    put(&two, "乙.json", &vanilla_json("乙"));
    // 版本 JSON 在、只是写坏了，不是名字对不上：旁边那份不提。
    let corrupt = write_version(&game, "写坏了", "{ not json");
    put(&corrupt, "丙.json", &vanilla_json("丙"));

    let missing = "缺少版本 JSON，且未记录原先安装的内容";
    let expected = [
        (
            "atm10",
            refusal(
                UnrepairableKind::NoRecord {
                    rename_to: Some("All the Mods 10".to_owned()),
                },
                &format!(
                    "{missing}。目录中有名为 All the Mods 10.json 的版本文件，将实例重命名为 All the Mods 10 后即可识别"
                ),
            ),
        ),
        ("一份也没有", no_record(missing)),
        ("两份", no_record(missing)),
        (
            "写坏了",
            no_record(
                "版本 JSON 损坏：key must be a string at line 1 column 3，且未记录原先安装的内容",
            ),
        ),
    ];
    let list = petalfall.list_instances().await.unwrap();
    assert_eq!(list.len(), expected.len());
    for (id, unrepairable) in expected {
        let listed = list.iter().find(|i| i.id == id).unwrap();
        assert_eq!(
            listed.unrepairable.as_ref(),
            Some(&unrepairable),
            "{id} 在列表上"
        );
        assert_eq!(
            repair_verdict(&petalfall, id).await,
            Err(unrepairable.reason),
            "{id} 去补全"
        );
    }
}

/// 名字对不上的那份版本 JSON，只有实例改得成它的名字时才点出来：改名的校验（命名规则加不分大小写查重）过不了的，
/// 照做只会被改名拒绝，首尾带空白的在界面提交时会被去掉，同样改不成，原因里都不提改名，与零份、多份时一样。
#[tokio::test]
async fn a_misnamed_version_json_is_named_only_when_the_instance_can_take_that_name() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let versions = petalfall.game_dir().join("versions");
    let put = |id: &str, name: &str| {
        let dir = versions.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{name}.json")), vanilla_json(name)).unwrap();
    };
    put("改得成", "All the Mods 10");
    put("太长", &"樱".repeat(33));
    put("段尾空格", "生存 ");
    put("段尾点", "生存.");
    put("点开头", ".atm");
    put("开头空格", " 生存");
    put("全角空格", "生存\u{3000}");
    put("撞名", "atm10");
    // 已有的实例，与撞名那份只差大小写：Windows 上是同一个文件夹。
    std::fs::create_dir_all(versions.join("ATM10")).unwrap();

    let missing = "缺少版本 JSON，且未记录原先安装的内容";
    let hinted = refusal(
        UnrepairableKind::NoRecord {
            rename_to: Some("All the Mods 10".to_owned()),
        },
        &format!(
            "{missing}。目录中有名为 All the Mods 10.json 的版本文件，将实例重命名为 All the Mods 10 后即可识别"
        ),
    );
    let expected = [
        ("改得成", hinted),
        ("太长", no_record(missing)),
        ("段尾空格", no_record(missing)),
        ("段尾点", no_record(missing)),
        ("点开头", no_record(missing)),
        ("开头空格", no_record(missing)),
        ("全角空格", no_record(missing)),
        ("撞名", no_record(missing)),
        ("ATM10", no_record(missing)),
    ];
    let list = petalfall.list_instances().await.unwrap();
    assert_eq!(list.len(), expected.len());
    for (id, unrepairable) in expected {
        let listed = list.iter().find(|i| i.id == id).unwrap();
        assert_eq!(
            listed.unrepairable.as_ref(),
            Some(&unrepairable),
            "{id} 在列表上"
        );
        assert_eq!(
            repair_verdict(&petalfall, id).await,
            Err(unrepairable.reason),
            "{id} 去补全"
        );
    }

    // 命名规则或查重过不了、所以没给提示的，照着名字去改名确实被拒：提示与改名两边的判断由这里绑在一起。
    for (id, name, violation) in [
        ("撞名", "atm10".to_owned(), NameViolation::Duplicate),
        ("太长", "樱".repeat(33), NameViolation::TooLong),
        (
            "段尾空格",
            "生存 ".to_owned(),
            NameViolation::ReservedByWindows,
        ),
        (
            "段尾点",
            "生存.".to_owned(),
            NameViolation::ReservedByWindows,
        ),
        ("点开头", ".atm".to_owned(), NameViolation::LeadingDot),
    ] {
        match petalfall.rename_instance_files(id, &name).await {
            Err(CoreError::Instance(InstanceError::InvalidName { violation: got, .. })) => {
                assert_eq!(got, violation, "{id}")
            }
            other => panic!("{id} 改名成 {name:?} 应被拒：{other:?}"),
        }
    }

    // 照提示真的改一次名：改完那份版本 JSON 原样认得出来，重新列表时实例完好，不再有修不好的判定。
    let original = std::fs::read(versions.join("改得成").join("All the Mods 10.json")).unwrap();
    petalfall
        .rename_instance_files("改得成", "All the Mods 10")
        .await
        .unwrap();
    let renamed = versions
        .join("All the Mods 10")
        .join("All the Mods 10.json");
    assert_eq!(std::fs::read(&renamed).unwrap(), original);
    match probe_version(petalfall.game_dir(), "All the Mods 10")
        .await
        .unwrap()
    {
        VersionProbe::Found(version) => {
            assert_eq!(version.json.id, "All the Mods 10");
            assert_eq!(version.json_path, renamed);
        }
        VersionProbe::Broken(broken) => panic!("改名后应认得出：{broken:?}"),
    }
    let list = petalfall.list_instances().await.unwrap();
    assert!(list.iter().all(|i| i.id != "改得成"));
    let fixed = list.iter().find(|i| i.id == "All the Mods 10").unwrap();
    assert!(
        matches!(fixed.version, crate::instances::InstanceVersion::Ready(_)),
        "{:?}",
        fixed.version
    );
    assert_eq!(fixed.unrepairable, None);
}

/// Windows 的文件名里放不下的名字（保留字符、控制字符、设备名）在盘上造不出那样的版本 JSON，直接拿名字核对：过不了
/// 改名校验的不交回，过得了的原样交回。
#[test]
fn only_a_name_the_instance_can_be_renamed_to_is_suggested() {
    let existing = ["atm10".to_owned(), "RLCraft".to_owned()];
    assert_eq!(
        renamable_to("atm10", "All the Mods 10".to_owned(), &existing).as_deref(),
        Some("All the Mods 10")
    );
    let too_long = "樱".repeat(33);
    for name in [
        "a:b",
        "a?b",
        "a\u{7}b",
        "CON",
        "nul.tar",
        too_long.as_str(),
        "生存 ",
        "生存.",
        ".atm",
        "rlcraft",
        // 命名规则放行、界面提交时却会被去掉的首尾空白：开头的半角空格，段尾的全角空格、不换行空格与 U+FEFF。
        " ATM10",
        "生存\u{3000}",
        "生存\u{a0}",
        "\u{feff}生存",
    ] {
        assert_eq!(
            renamable_to("atm10", name.to_owned(), &existing),
            None,
            "{name:?}"
        );
    }
    // 中间的空白不受影响。
    assert_eq!(
        renamable_to("atm10", "All\u{3000}the Mods".to_owned(), &existing).as_deref(),
        Some("All\u{3000}the Mods")
    );
}

/// 实例目录里的 Fabric 版本 JSON：`clientVersion` 记着原版版本号，改过名也认得出。
fn fabric_instance_json(id: &str, loader: &str) -> String {
    format!(
        r#"{{"id":"{id}","type":"release","clientVersion":"1.21.1",
                "mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient",
                "libraries":[{{"name":"net.fabricmc:fabric-loader:{loader}"}}]}}"#
    )
}

/// 重新安装加载器照原样把版本 JSON 与加载器装回：Mod、配置、存档一个字节不动，默认设置也不套，
/// 否则玩家的 options.txt 之外的文件会被模板补进来。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reinstalling_the_loader_rewrites_it_and_leaves_player_files_alone() {
    let server = MockServer::start().await;
    mock_meta(&server).await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path())
        .with_manifest_url(format!("{}/manifest.json", server.uri()))
        .with_fabric_base(server.uri());
    put_template(&petalfall, &[("servers.dat", b"template")]);
    let dir = write_version(
        petalfall.game_dir(),
        "周末生存",
        &fabric_instance_json("周末生存", "0.16.10"),
    );
    let world: Vec<u8> = (0..fastrand::usize(1..2048))
        .map(|_| fastrand::u8(..))
        .collect();
    let kept: [(&str, &[u8]); 4] = [
        ("mods/sodium.jar", b"mod-bytes"),
        ("config/sodium.toml", b"[sodium]\nfog = false\n"),
        ("saves/新世界/level.dat", &world),
        ("options.txt", b"fov:90"),
    ];
    for (path, bytes) in kept {
        let file = dir.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, bytes).unwrap();
    }

    let (plan, marker) = petalfall.begin_loader_reinstall("周末生存").await.unwrap();
    let expected = request("1.21.1", Some(LoaderChoice::Fabric), Some("0.16.10"));
    assert_eq!(plan, RepairPlan::Reinstall(expected.clone()));
    let on_disk = MarkerStore::for_version_dir(&dir)
        .load()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        on_disk.kind,
        IncompleteKind::Install {
            spec: expected.spec()
        },
        "中途失败时补全要照着这份内容接着重装"
    );
    assert_eq!(on_disk.outcome, IncompleteOutcome::Pending);

    let outcome = petalfall
        .repair_instance("周末生存", &plan, None)
        .await
        .unwrap();
    petalfall
        .settle_instance_marker("周末生存", marker, MarkerSettlement::Succeeded)
        .await
        .unwrap();

    assert_eq!(
        outcome,
        RepairOutcome {
            reinstalled: true,
            libraries: 1,
            assets: 0,
            missing_assets: 0,
            natives: 0
        }
    );
    assert!(!marker_path(&dir).exists(), "重装成功后标记清掉");
    let json: VersionJson =
        serde_json::from_slice(&std::fs::read(dir.join("周末生存.json")).unwrap()).unwrap();
    assert_eq!(json.client_version.as_deref(), Some("1.21.1"));
    assert_eq!(
        json.libraries
            .iter()
            .map(|l| l.name.as_str())
            .collect::<Vec<_>>(),
        vec!["net.example:loader:0.16.10"],
        "版本 JSON 换成了加载器服务给的那一份"
    );
    for (path, bytes) in kept {
        assert_eq!(std::fs::read(dir.join(path)).unwrap(), bytes, "{path}");
    }
    assert!(!dir.join("servers.dat").exists(), "重装不套默认设置");
}

/// 版本号照现有版本 JSON 读：改过名的基底只在 clientVersion 里记着版本号，1.20.1 的 NeoForge 探测时
/// 同时命中 Forge，都不能读错，否则重装的就是另一个游戏版本或另一个加载器。
#[tokio::test]
async fn the_loader_to_reinstall_is_read_from_the_version_json() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    write_version(
        &game,
        "我的原版",
        r#"{"id":"我的原版","type":"release","clientVersion":"1.20.1","mainClass":"M"}"#,
    );
    for (id, json, mc, loader, version) in [
        (
            "Forge",
            r#"{"id":"Forge","type":"release","clientVersion":"1.20.1","mainClass":"M",
                    "libraries":[{"name":"net.minecraftforge:forge:1.20.1-47.2.0:client"}]}"#,
            "1.20.1",
            LoaderChoice::Forge,
            "47.2.0",
        ),
        (
            "NeoForge",
            r#"{"id":"NeoForge","type":"release","clientVersion":"1.21.1","mainClass":"M",
                    "libraries":[{"name":"net.neoforged:neoforge:21.1.77-beta:universal"}]}"#,
            "1.21.1",
            LoaderChoice::NeoForge,
            "21.1.77-beta",
        ),
        (
            "NeoForge 旧版",
            r#"{"id":"NeoForge 旧版","type":"release","clientVersion":"1.20.1","mainClass":"M",
                    "arguments":{"game":["--fml.forgeVersion","47.1.106"],"jvm":[]},
                    "libraries":[{"name":"net.neoforged:forge:1.20.1-47.1.106:universal"}]}"#,
            "1.20.1",
            LoaderChoice::NeoForge,
            "47.1.106",
        ),
        (
            "Quilt",
            r#"{"id":"Quilt","type":"release","clientVersion":"1.20.1","mainClass":"M",
                    "libraries":[{"name":"org.quiltmc:quilt-loader:0.26.0-beta.1"}]}"#,
            "1.20.1",
            LoaderChoice::Quilt,
            "0.26.0-beta.1",
        ),
        (
            "传统布局",
            r#"{"id":"传统布局","inheritsFrom":"我的原版","type":"release","mainClass":"M",
                    "libraries":[{"name":"net.fabricmc:fabric-loader:0.15.11"}]}"#,
            "1.20.1",
            LoaderChoice::Fabric,
            "0.15.11",
        ),
        (
            "基底不在了",
            r#"{"id":"基底不在了","inheritsFrom":"1.19.4","type":"release","mainClass":"M",
                    "libraries":[{"name":"net.fabricmc:fabric-loader:0.15.11"}]}"#,
            "1.19.4",
            LoaderChoice::Fabric,
            "0.15.11",
        ),
    ] {
        write_version(&game, id, json);
        let (plan, _) = petalfall.begin_loader_reinstall(id).await.unwrap();
        assert_eq!(
            plan,
            RepairPlan::Reinstall(request(mc, Some(loader), Some(version))),
            "{id}"
        );
    }

    // 单独安装的 OptiFine：库坐标里的版本是「jar 里写的游戏版本_版本号」，1.8 的 jar 写的是 1.8。
    write_version(
        &game,
        "光影",
        r#"{"id":"光影","type":"release","clientVersion":"1.8","mainClass":"net.minecraft.launchwrapper.Launch",
                "minecraftArguments":"--tweakClass optifine.OptiFineTweaker",
                "libraries":[{"name":"optifine:OptiFine:1.8_HD_U_I7"},
                             {"name":"optifine:launchwrapper-of:2.2"}]}"#,
    );
    let (plan, _) = petalfall.begin_loader_reinstall("光影").await.unwrap();
    assert_eq!(
        plan,
        RepairPlan::Reinstall(InstanceRequest {
            optifine: Some("HD_U_I7".into()),
            ..request("1.8", None, None)
        })
    );
}

/// 定不出能原样装回的内容时报不可补全，动手之前就停下，原有的标记不被覆盖：实例不会因为点了一下就多出
/// 一份照着猜测内容写的安装标记。
#[tokio::test]
async fn loaders_that_cannot_be_put_back_as_they_were_are_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    for (id, json, reason) in [
        (
            "原版",
            r#"{"id":"原版","type":"release","clientVersion":"1.21.1","mainClass":"M"}"#,
            "未安装加载器",
        ),
        (
            "叠层",
            r#"{"id":"叠层","type":"release","clientVersion":"1.20.1","mainClass":"M",
                    "libraries":[{"name":"net.minecraftforge:forge:1.20.1-47.2.0"},
                                 {"name":"optifine:OptiFine:1.20.1_HD_U_I6"}]}"#,
            "OptiFine",
        ),
        // 只认得出 tweaker、读不出版本号的 OptiFine 不知道该装哪一版。
        (
            "光影无版本号",
            r#"{"id":"光影无版本号","type":"release","clientVersion":"1.12.2","mainClass":"M",
                    "minecraftArguments":"--tweakClass optifine.OptiFineTweaker"}"#,
            "OptiFine",
        ),
        // 预览版不在可安装的列表里，照它重装注定失败。
        (
            "光影预览版",
            r#"{"id":"光影预览版","type":"release","clientVersion":"1.20.1","mainClass":"M",
                    "libraries":[{"name":"optifine:OptiFine:1.20.1_HD_U_I7_pre1"}]}"#,
            "OptiFine",
        ),
        (
            "老旧",
            r#"{"id":"老旧","type":"release","clientVersion":"1.7.10","mainClass":"M",
                    "minecraftArguments":"--tweakClass com.mumfrey.liteloader.launch.LiteLoaderTweaker",
                    "libraries":[{"name":"com.mumfrey:liteloader:1.7.10"}]}"#,
            "LiteLoader",
        ),
        (
            "无版本号",
            r#"{"id":"无版本号","type":"release","clientVersion":"1.21.1",
                    "mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient"}"#,
            "无法读取 Fabric 的版本号",
        ),
        (
            "不知版本",
            r#"{"id":"不知版本","type":"release","mainClass":"M",
                    "libraries":[{"name":"net.fabricmc:fabric-loader:0.15.11"}]}"#,
            "无法读取游戏版本号",
        ),
        // 版本号是从目录名里抠出来的：猜错了就成了另一个游戏版本。
        (
            "魔改1.20",
            r#"{"id":"魔改1.20","type":"release","mainClass":"M",
                    "libraries":[{"name":"net.fabricmc:fabric-loader:0.15.11"}]}"#,
            "无法读取游戏版本号",
        ),
    ] {
        let dir = write_version(&game, id, json);
        let store = MarkerStore::for_version_dir(&dir);
        let earlier = IncompleteMarker {
            error: Some(MarkerError {
                code: "network_failed".into(),
                message: "连不上".into(),
            }),
            outcome: IncompleteOutcome::Failed,
            ..IncompleteMarker::pending(IncompleteKind::Repair, 1_700_000_000_000)
        };
        store.save(&earlier).await.unwrap();

        match petalfall.begin_loader_reinstall(id).await.unwrap_err() {
            CoreError::NotRepairable {
                id: got,
                reason: why,
            } => {
                assert_eq!(got, id);
                assert!(why.to_string().contains(reason), "{id}：{why}");
            }
            other => panic!("{id} 应报不可补全：{other:?}"),
        }
        assert_eq!(store.load().await.unwrap(), Some(earlier), "{id}");
    }
}

/// 版本号来自本地版本 JSON，同样会拼进安装器地址：不是单个安全路径段时在写下标记之前就拒掉。
#[tokio::test]
async fn an_unsafe_loader_version_in_the_version_json_is_refused_before_any_marker() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let dir = write_version(
        petalfall.game_dir(),
        "手改过",
        &fabric_instance_json("手改过", ".."),
    );
    let err = petalfall
        .begin_loader_reinstall("手改过")
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            CoreError::Install(petalfall_install::Error::UnsafePath { .. })
        ),
        "实际：{err:?}"
    );
    assert!(!marker_path(&dir).exists());
}

/// 安装没完成的实例照标记里记下的内容重装（标记里可能记着开局要套默认设置），不去读可能还没写出来的版本 JSON；
/// 整合包没导入完的缺的是整合包内容，重装加载器补不回来。
#[tokio::test]
async fn loader_reinstall_defers_to_what_the_marker_recorded() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let wanted = InstanceRequest {
        use_template: true,
        ..request("1.21.1", Some(LoaderChoice::Fabric), Some("0.16.10"))
    };
    petalfall
        .create_instance_dir("半成品", &wanted)
        .await
        .unwrap();
    let (plan, _) = petalfall.begin_loader_reinstall("半成品").await.unwrap();
    assert_eq!(plan, RepairPlan::Reinstall(wanted));

    let dir = write_version(
        petalfall.game_dir(),
        "整合包",
        &fabric_instance_json("整合包", "0.16.10"),
    );
    let store = MarkerStore::for_version_dir(&dir);
    let marker = IncompleteMarker::pending(
        IncompleteKind::Modpack {
            task_id: "mp#1".into(),
        },
        1_700_000_000_000,
    );
    store.save(&marker).await.unwrap();
    match petalfall
        .begin_loader_reinstall("整合包")
        .await
        .unwrap_err()
    {
        CoreError::NotRepairable { reason, .. } => {
            assert!(reason.to_string().contains("重新导入"), "{reason}");
        }
        other => panic!("应报不可补全：{other:?}"),
    }
    assert_eq!(store.load().await.unwrap(), Some(marker));
}

/// 上次补全败在加载器自带的库上时，普通补全直接换成重装：「修复并启动」「重试」「全部修复」都走这里，
/// 否则每一个都原样失败，玩家在实例库里点不出去。别的失败照旧按版本 JSON 补全。
#[tokio::test]
async fn repair_after_a_lost_loader_library_reinstalls_the_loader() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let dir = write_version(
        petalfall.game_dir(),
        "周末生存",
        &fabric_instance_json("周末生存", "0.16.10"),
    );
    let store = MarkerStore::for_version_dir(&dir);
    let failed_with = |code: &str| IncompleteMarker {
        error: Some(MarkerError {
            code: code.to_owned(),
            message: "原文".into(),
        }),
        outcome: IncompleteOutcome::Failed,
        ..IncompleteMarker::pending(IncompleteKind::Repair, 1_700_000_000_000)
    };

    store.save(&failed_with("network_failed")).await.unwrap();
    let (plan, _) = petalfall.begin_repair("周末生存").await.unwrap();
    assert_eq!(plan, RepairPlan::Complete);

    store
        .save(&failed_with("loader_library_missing"))
        .await
        .unwrap();
    let (plan, _) = petalfall.begin_repair("周末生存").await.unwrap();
    assert_eq!(
        plan,
        RepairPlan::Reinstall(request(
            "1.21.1",
            Some(LoaderChoice::Fabric),
            Some("0.16.10")
        ))
    );

    // 单独安装的 OptiFine 缺了补丁程序生成的库，同样重装：游戏版本照旧，OptiFine 装回同一版。
    let optifine = write_version(
        petalfall.game_dir(),
        "光影",
        r#"{"id":"光影","type":"release","clientVersion":"1.21.1","mainClass":"M",
                "libraries":[{"name":"optifine:OptiFine:1.21.1_HD_U_J1"}]}"#,
    );
    MarkerStore::for_version_dir(&optifine)
        .save(&failed_with("loader_library_missing"))
        .await
        .unwrap();
    let (plan, _) = petalfall.begin_repair("光影").await.unwrap();
    assert_eq!(
        plan,
        RepairPlan::Reinstall(InstanceRequest {
            optifine: Some("HD_U_J1".into()),
            ..request("1.21.1", None, None)
        })
    );

    // 装不回的加载器照旧补全：玩家把文件放回去之后，这是清掉标记的唯一办法。
    let layered = write_version(
        petalfall.game_dir(),
        "叠层",
        r#"{"id":"叠层","type":"release","clientVersion":"1.20.1","mainClass":"M",
                "libraries":[{"name":"net.minecraftforge:forge:1.20.1-47.2.0"},
                             {"name":"optifine:OptiFine:1.20.1_HD_U_I6"}]}"#,
    );
    MarkerStore::for_version_dir(&layered)
        .save(&failed_with("loader_library_missing"))
        .await
        .unwrap();
    let (plan, _) = petalfall.begin_repair("叠层").await.unwrap();
    assert_eq!(plan, RepairPlan::Complete);
}

/// 重装 Forge 途中被打断，盘上是只合并了原版的那份版本 JSON，未完成标记又读不出来（写坏了，或是这一版不认识的
/// 格式）：安装记录里记着 Forge、版本 JSON 里一个加载器都探不出，照安装记录重装，不照原版那份补全把实例补成原版。
/// 标记读不出来时版本 JSON 里探得出加载器（记录里那一种、玩家换上的 Fabric、只装着的 OptiFine）、没有记录、记录读不出
/// 或记录里的加载器认不出来，都照旧补全；没有标记时不看安装记录，记录与版本 JSON 对不上也照旧补全。
#[tokio::test]
async fn an_unreadable_marker_reinstalls_from_the_record_only_when_the_json_has_no_loader() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    let forge_version = format!("47.2.{}", fastrand::u16(..));
    let recorded = request(
        "1.20.1",
        Some(LoaderChoice::Forge),
        Some(forge_version.as_str()),
    );
    let vanilla_only = |id: &str| {
        format!(r#"{{"id":"{id}","type":"release","clientVersion":"1.20.1","mainClass":"M"}}"#)
    };
    let with_forge = |id: &str| {
        format!(
            r#"{{"id":"{id}","type":"release","clientVersion":"1.20.1","mainClass":"M",
                    "libraries":[{{"name":"net.minecraftforge:forge:1.20.1-{forge_version}:client"}}]}}"#
        )
    };
    let put_marker = |dir: &Path, bytes: &[u8]| {
        let path = marker_path(dir);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    };
    let unreadable: [&[u8]; 2] = [
        b"{ not json",
        br#"{"kind":"migrate","outcome":"pending","started_at":1700000000000,"error":null}"#,
    ];

    let dir = write_version(&game, "重装到一半", &vanilla_only("重装到一半"));
    InstallRecordStore::for_version_dir(&dir)
        .save(&recorded.spec())
        .await
        .unwrap();
    for bytes in unreadable {
        put_marker(&dir, bytes);
        let (plan, marker) = petalfall.begin_repair("重装到一半").await.unwrap();
        assert_eq!(plan, RepairPlan::Reinstall(recorded.clone()));
        assert_eq!(
            marker.kind,
            IncompleteKind::Install {
                spec: recorded.spec()
            }
        );
        assert_eq!(
            MarkerStore::for_version_dir(&dir).load().await.unwrap(),
            Some(marker)
        );
    }

    let forge_kept = write_version(&game, "Forge 还在", &with_forge("Forge 还在"));
    put_marker(&forge_kept, unreadable[0]);
    InstallRecordStore::for_version_dir(&forge_kept)
        .save(&recorded.spec())
        .await
        .unwrap();
    let fabric_swapped = write_version(
        &game,
        "换成了 Fabric",
        &fabric_instance_json("换成了 Fabric", "0.16.10"),
    );
    put_marker(&fabric_swapped, unreadable[0]);
    InstallRecordStore::for_version_dir(&fabric_swapped)
        .save(&recorded.spec())
        .await
        .unwrap();
    // 只装着 OptiFine 也算探出了加载器：被打断的现场探不出它，照记录重装会把玩家装的它盖掉。
    let optifine_only = write_version(
        &game,
        "只装着 OptiFine",
        r#"{"id":"只装着 OptiFine","type":"release","clientVersion":"1.20.1","mainClass":"M",
                "libraries":[{"name":"optifine:OptiFine:1.20.1_HD_U_I6"}]}"#,
    );
    put_marker(&optifine_only, unreadable[0]);
    InstallRecordStore::for_version_dir(&optifine_only)
        .save(&recorded.spec())
        .await
        .unwrap();
    let no_record = write_version(&game, "没有记录", &vanilla_only("没有记录"));
    put_marker(&no_record, unreadable[0]);
    let bad_record = write_version(&game, "记录写坏了", &vanilla_only("记录写坏了"));
    put_marker(&bad_record, unreadable[0]);
    std::fs::write(
        bad_record
            .join(PETALFALL_META_DIR)
            .join("install-record.json"),
        b"{ not json",
    )
    .unwrap();
    assert!(
        InstallRecordStore::for_version_dir(&bad_record)
            .load()
            .await
            .is_err(),
        "夹具里的安装记录要读不出来"
    );
    let unknown = write_version(&game, "记录认不出", &vanilla_only("记录认不出"));
    put_marker(&unknown, unreadable[0]);
    InstallRecordStore::for_version_dir(&unknown)
        .save(&InstallSpec {
            loader: Some("rift".into()),
            ..recorded.spec()
        })
        .await
        .unwrap();
    let no_marker = write_version(&game, "没有标记", &vanilla_only("没有标记"));
    InstallRecordStore::for_version_dir(&no_marker)
        .save(&recorded.spec())
        .await
        .unwrap();

    for (id, dir) in [
        ("Forge 还在", forge_kept),
        ("换成了 Fabric", fabric_swapped),
        ("只装着 OptiFine", optifine_only),
        ("没有记录", no_record),
        ("记录写坏了", bad_record),
        ("记录认不出", unknown),
        ("没有标记", no_marker),
    ] {
        let (plan, marker) = petalfall.begin_repair(id).await.unwrap();
        assert_eq!(plan, RepairPlan::Complete, "{id}");
        assert_eq!(marker.kind, IncompleteKind::Repair, "{id}");
        assert_eq!(
            MarkerStore::for_version_dir(&dir).load().await.unwrap(),
            Some(marker),
            "{id}"
        );
    }
}

/// 安装器在本机生成的文件（这里是 NeoForge 补丁后的客户端 jar）补全下不回来：缺了它补全就照加载器文件缺失
/// 停下，不报成功，也不进任何下载步骤，连测速探针都不发；文件放回去后同一个方案照常补全，这时才测速。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repair_stops_when_a_processor_output_of_the_loader_is_missing() {
    use crate::sources::tests::probe_count;
    // 测速的两个源钉到两台本地 mock 上，探针发没发出去看得见。
    let official = MockServer::start().await;
    let mirror = MockServer::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path()).with_source_routes(
        std::sync::Arc::new(crate::sources::tests::Routes {
            official: official.uri(),
            mirror: mirror.uri(),
        }),
        std::time::Duration::from_secs(600),
        std::time::Duration::from_secs(30),
    );
    write_version(
        petalfall.game_dir(),
        "整合包",
        r#"{"id":"整合包","type":"release","mainClass":"cpw.mods.bootstraplauncher.BootstrapLauncher",
                "arguments":{"jvm":[],"game":["--fml.neoForgeVersion","21.1.250","--fml.fmlVersion","4.0.44",
                "--fml.mcVersion","1.21.1","--fml.neoFormVersion","20240808.144430","--launchTarget","forgeclient"]}}"#,
    );
    let layout = petalfall.layout();
    let patched =
        layout.library_path("net/neoforged/neoforge/21.1.250/neoforge-21.1.250-client.jar");
    let srg = layout.library_path(
        "net/minecraft/client/1.21.1-20240808.144430/client-1.21.1-20240808.144430-srg.jar",
    );
    std::fs::create_dir_all(srg.parent().unwrap()).unwrap();
    std::fs::write(&srg, b"srg").unwrap();
    let (plan, _) = petalfall.begin_repair("整合包").await.unwrap();
    assert_eq!(plan, RepairPlan::Complete);

    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let err = petalfall
        .repair_instance("整合包", &plan, Some(&tx))
        .await
        .unwrap_err();
    drop(tx);
    assert!(
        matches!(
            &err,
            CoreError::Install(petalfall_install::Error::LoaderLibraryMissing { path })
                if *path == patched
        ),
        "{err:?}"
    );
    assert!(phases_of(&drain(rx)).is_empty(), "不该进到下载步骤");
    for server in [&official, &mirror] {
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            0,
            "核对没过时一个请求都不发"
        );
    }

    std::fs::create_dir_all(patched.parent().unwrap()).unwrap();
    std::fs::write(&patched, b"patched").unwrap();
    let outcome = petalfall
        .repair_instance("整合包", &plan, None)
        .await
        .unwrap();
    assert!(!outcome.reinstalled);
    // 核对过了才测速：两个源各收到一个探针，上面的 0 不是因为测速根本没接到这两台 mock 上。
    assert_eq!(
        (probe_count(&official).await, probe_count(&mirror).await),
        (1, 1)
    );
}

#[tokio::test]
async fn abandon_removes_the_directory_and_is_idempotent() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let dir = write_version(petalfall.game_dir(), "临时", &vanilla_json("1.21.1"));
    petalfall.abandon_instance("临时").await.unwrap();
    assert!(!dir.exists());
    petalfall.abandon_instance("临时").await.unwrap();
}

#[test]
fn unknown_loader_in_a_marker_is_not_repairable() {
    let spec = InstallSpec {
        mc_version: "1.21.1".into(),
        loader: Some("rift".into()),
        loader_version: None,
        use_template: false,
        optifine: None,
    };
    let err = InstanceRequest::from_spec("x", &spec).unwrap_err();
    assert!(
        matches!(
            &err,
            CoreError::NotRepairable { id, reason }
                if id == "x" && reason.to_string() == "未完成标记中的加载器 rift 无法识别"
        ),
        "{err:?}"
    );
}

/// 加载器认不出来时原因照 spec 读自哪份文件说：未完成标记里的说未完成标记，安装记录里的说安装记录，种类里带着是哪份
/// 文件与里面写的键。
#[test]
fn an_unknown_loader_is_blamed_on_the_file_it_was_read_from() {
    let key = format!("未来的加载器-{}", fastrand::u32(..));
    let spec = InstallSpec {
        mc_version: "1.21.1".into(),
        loader: Some(key.clone()),
        loader_version: Some("1.0".into()),
        use_template: fastrand::bool(),
        optifine: None,
    };
    for (source, file) in [
        (SpecSource::Marker, "未完成标记"),
        (SpecSource::Record, "安装记录"),
    ] {
        assert_eq!(
            recorded_request(&spec, source),
            Err(refusal(
                UnrepairableKind::UnknownLoader(UnknownLoader {
                    source,
                    loader: key.clone(),
                }),
                &format!("{file}中的加载器 {key} 无法识别"),
            ))
        );
    }
}

/// 加载器版本号来自远端版本列表，会拼进安装器地址、缓存文件名与版本 id：不是单个安全路径段时在动手之前
/// 报路径越界，不建目录、不发请求；正常的版本号（含预发布后缀）照常放行。
#[test]
fn loader_versions_that_are_not_a_single_path_segment_fail_validation() {
    for (choice, version, problem) in [
        (
            LoaderChoice::Forge,
            r"47.2.0\..\..\x",
            petalfall_version::UnsafePath::Backslash,
        ),
        (
            LoaderChoice::NeoForge,
            "21.1.42/../x",
            petalfall_version::UnsafePath::Separator,
        ),
        (
            LoaderChoice::Fabric,
            "..",
            petalfall_version::UnsafePath::DotSegment,
        ),
    ] {
        let request = InstanceRequest {
            mc_version: "1.20.1".into(),
            loader: Some(choice),
            loader_version: Some(version.into()),
            use_template: false,
            optifine: None,
        };
        match request.validate() {
            Err(CoreError::Install(petalfall_install::Error::UnsafePath {
                entry,
                path,
                problem: got,
            })) => {
                assert_eq!(entry, format!("{} 版本号", choice.display_name()));
                assert_eq!(path, version);
                assert_eq!(got, problem);
            }
            other => panic!("{version} 应报路径越界，实际：{other:?}"),
        }
    }
    for (choice, version) in [
        (LoaderChoice::Forge, "47.2.0"),
        (LoaderChoice::Quilt, "0.26.0-beta.1"),
    ] {
        InstanceRequest {
            mc_version: "1.20.1".into(),
            loader: Some(choice),
            loader_version: Some(version.into()),
            use_template: false,
            optifine: None,
        }
        .validate()
        .unwrap();
    }
}

// ---- 游戏目录的数据格式记号 ----

use crate::data_format::STAMP_FILE;
use crate::data_format::testing::{GuardFixture, with_fixture};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// 测试里当作这一版的数据格式号：号为 1 时一个记号都不写，看不出写没写。
const OWN: u32 = 2;
/// 比 [`OWN`] 新的记号。
const NEWER_STAMP: &str = r#"{"data_format":3,"written_by":"1.1.0-dev.57"}"#;

fn own() -> GuardFixture {
    GuardFixture {
        own: OWN,
        look: None,
    }
}

fn stamp_file(game_dir: &Path) -> PathBuf {
    game_dir.join(PETALFALL_META_DIR).join(STAMP_FILE)
}

fn put(path: &Path, contents: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

/// `root` 下的全部内容：目录记成 `None`，文件记成字节。
fn tree(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let rel = path.strip_prefix(root).unwrap().to_owned();
            if path.is_dir() {
                out.insert(rel, None);
                walk(root, &path, out);
            } else {
                out.insert(rel, Some(std::fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// 当前游戏目录被更新的落樱用过、或记号读不懂：新建在建任何东西之前就报错，数据目录与游戏目录一个文件都不多。
#[tokio::test]
async fn creating_in_a_refused_game_dir_writes_nothing() {
    let unreadable = r#"{"data_format":"3"}"#;
    for stamp in [NEWER_STAMP, unreadable] {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        write_version(petalfall.game_dir(), "旧实例", &vanilla_json("1.21.1"));
        put(&stamp_file(petalfall.game_dir()), stamp);
        let before = tree(tmp.path());

        let err = with_fixture(
            own(),
            petalfall.create_instance_dir("新实例", &request("1.21.1", None, None)),
        )
        .await
        .unwrap_err();

        match err {
            CoreError::GameDirDataTooNew {
                path,
                found,
                supported,
                written_by,
            } if stamp == NEWER_STAMP => {
                assert_eq!(path, petalfall.game_dir());
                assert_eq!((found, supported), (3, OWN));
                assert_eq!(written_by.as_deref(), Some("1.1.0-dev.57"));
            }
            CoreError::DataFormatUnreadable { path, .. } if stamp == unreadable => {
                assert_eq!(path, petalfall.game_dir());
            }
            other => panic!("记号 {stamp} 应拒绝新建，实际是 {other:?}"),
        }
        assert_eq!(tree(tmp.path()), before, "记号 {stamp}");
    }
}

/// 实例目录建好之后、安装开工之前，游戏目录被更新的落樱用过：安装报错，一个请求都不发，一个文件都不写。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installing_into_a_newer_game_dir_downloads_and_writes_nothing() {
    let server = MockServer::start().await;
    mock_meta(&server).await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path())
        .with_manifest_url(format!("{}/manifest.json", server.uri()))
        .with_fabric_base(server.uri());
    let req = request("1.21.1", Some(LoaderChoice::Fabric), Some("0.16.10"));
    petalfall
        .create_instance_dir("周末生存", &req)
        .await
        .unwrap();
    put(&stamp_file(petalfall.game_dir()), NEWER_STAMP);
    let before = tree(tmp.path());

    let err = with_fixture(own(), petalfall.install_instance("周末生存", &req, None))
        .await
        .unwrap_err();

    match err {
        CoreError::GameDirDataTooNew {
            path,
            found,
            supported,
            ..
        } => {
            assert_eq!(path, petalfall.game_dir());
            assert_eq!((found, supported), (3, OWN));
        }
        other => panic!("应拒绝安装，实际是 {other:?}"),
    }
    assert_eq!(server.received_requests().await.unwrap().len(), 0);
    assert_eq!(tree(tmp.path()), before);
}

/// 游戏目录原本不存在：新建把它建出来，在安装开工之前就补上记号，成功后记号是这一版的号。记号已经等于这一版
/// 时再新建，记号原样不动。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_game_dir_created_by_a_new_instance_gets_the_stamp() {
    let server = MockServer::start().await;
    mock_meta(&server).await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path())
        .with_manifest_url(format!("{}/manifest.json", server.uri()))
        .with_fabric_base(server.uri());
    let game_dir = petalfall.game_dir().to_owned();
    assert!(!game_dir.exists());
    let req = request("1.21.1", Some(LoaderChoice::Fabric), Some("0.16.10"));

    with_fixture(own(), async {
        petalfall
            .create_instance_dir("周末生存", &req)
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(stamp_file(&game_dir)).unwrap(),
            r#"{"data_format":2}"#,
            "建出游戏目录时就该补上记号"
        );
        petalfall
            .install_instance("周末生存", &req, None)
            .await
            .unwrap();
    })
    .await;

    assert_eq!(
        std::fs::read_to_string(stamp_file(&game_dir)).unwrap(),
        r#"{"data_format":2}"#
    );
    assert!(
        game_dir
            .join("versions")
            .join("周末生存")
            .join("周末生存.json")
            .is_file()
    );

    let equal = r#"{"data_format":2,"written_by":"1.0.0"}"#;
    put(&stamp_file(&game_dir), equal);
    with_fixture(
        own(),
        petalfall.create_instance_dir("第二个", &request("1.21.1", None, None)),
    )
    .await
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(stamp_file(&game_dir)).unwrap(),
        equal
    );
}

use crate::data_format::DirLook;
use crate::data_format::testing::LookFn;
use crate::error::GameDirProblem;
use petalfall_release::data_format::{StampFile, parse_stamp};
use std::sync::{Arc, Mutex};

/// 游戏目录原本不存在：开头的核对看到目录不存在，建好 `versions/` 之后的第二次核对被拒，一种是别处刚写下了更高的
/// 号，一种是这一刻够不着这个位置（网络盘断开）。新建报第二次核对的错误，实例目录没建、没有未完成标记、没写记号：
/// 盘上只多出空的 `versions/`。
#[tokio::test]
async fn a_refused_check_after_creating_the_game_dir_creates_no_instance() {
    for case in ["更高的号", "够不着"] {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let game_dir = petalfall.game_dir().to_owned();
        let instance = game_dir.join("versions").join("新实例");
        // 游戏目录建出来之后的每次核对都记下那时实例目录在不在。
        let seen: Arc<Mutex<Vec<bool>>> = Arc::default();
        let look: LookFn = {
            let (seen, instance) = (seen.clone(), instance.clone());
            Arc::new(move |dir: &Path| {
                let look = if !dir.exists() {
                    DirLook::Absent
                } else {
                    seen.lock().unwrap().push(instance.exists());
                    match case {
                        "更高的号" => {
                            DirLook::Stamp(parse_stamp(StampFile::Contents(NEWER_STAMP.as_bytes())))
                        }
                        _ => DirLook::Unreachable(std::io::Error::from_raw_os_error(53)),
                    }
                };
                Box::pin(async move { look })
            })
        };

        let err = with_fixture(
            GuardFixture {
                own: OWN,
                look: Some(look),
            },
            petalfall.create_instance_dir("新实例", &request("1.21.1", None, None)),
        )
        .await
        .unwrap_err();

        match (case, err) {
            (
                "更高的号",
                CoreError::GameDirDataTooNew {
                    path,
                    found,
                    supported,
                    written_by,
                },
            ) => {
                assert_eq!(path, game_dir);
                assert_eq!((found, supported), (3, OWN));
                assert_eq!(written_by.as_deref(), Some("1.1.0-dev.57"));
            }
            ("够不着", CoreError::InvalidGameDirectory { path, problem }) => {
                assert_eq!(path, game_dir);
                assert_eq!(problem, GameDirProblem::Unavailable);
            }
            (case, other) => panic!("{case}：应拒绝新建，实际是 {other:?}"),
        }
        assert_eq!(
            *seen.lock().unwrap(),
            [false],
            "{case}：建好目录之后只核对一次，那时实例目录还不在"
        );
        assert_eq!(
            tree(tmp.path()),
            BTreeMap::from([
                (PathBuf::from(".minecraft"), None),
                (PathBuf::from(".minecraft").join("versions"), None),
            ]),
            "{case}"
        );
    }
}

use crate::instances::tests::disk_state;

/// 补全、定方案、记结局、丢弃这几个入口在表里的名字；补全按两种方案各调一次。
const WRITERS: [&str; 6] = [
    "abandon_instance",
    "settle_instance_marker",
    "begin_repair",
    "begin_loader_reinstall",
    "repair_instance 补齐",
    "repair_instance 重装",
];

/// 等着补全的实例「待补全」：版本 JSON 只有一个从模拟端点下载的库，未完成标记记着当初的安装内容。各入口真走
/// 下去都会改盘或发请求：删目录、清标记、写新标记、下载库与版本清单。返回写下的标记。
async fn repairable_instance(petalfall: &Petalfall, base: &str) -> IncompleteMarker {
    let dir = write_version(
        petalfall.game_dir(),
        "待补全",
        &format!(
            r#"{{"id":"待补全","type":"release","mainClass":"m",
                    "libraries":[{{"name":"net.example:loader:0.16.10","url":"{base}/"}}]}}"#
        ),
    );
    let marker = IncompleteMarker::pending(
        IncompleteKind::Install {
            spec: request("1.21.1", None, None).spec(),
        },
        1_700_000_000_000,
    );
    MarkerStore::for_version_dir(&dir)
        .save(&marker)
        .await
        .unwrap();
    marker
}

async fn call_writer(petalfall: &Petalfall, entry: &str, marker: &IncompleteMarker) -> Result<()> {
    let id = "待补全";
    match entry {
        "abandon_instance" => petalfall.abandon_instance(id).await,
        "settle_instance_marker" => {
            petalfall
                .settle_instance_marker(id, marker.clone(), MarkerSettlement::Succeeded)
                .await
        }
        "begin_repair" => petalfall.begin_repair(id).await.map(drop),
        "begin_loader_reinstall" => petalfall.begin_loader_reinstall(id).await.map(drop),
        "repair_instance 补齐" => petalfall
            .repair_instance(id, &RepairPlan::Complete, None)
            .await
            .map(drop),
        "repair_instance 重装" => petalfall
            .repair_instance(
                id,
                &RepairPlan::Reinstall(request("1.21.1", None, None)),
                None,
            )
            .await
            .map(drop),
        other => panic!("表里没有这个入口：{other}"),
    }
}

fn repair_petalfall(root: &Path, server: &MockServer) -> Petalfall {
    petalfall_at(root)
        .with_manifest_url(format!("{}/manifest.json", server.uri()))
        .with_fabric_base(server.uri())
}

/// 任务中心重试补全、旧列表上点补全时，游戏目录已被更新的落樱用过：每个入口都报游戏目录太新，一个请求都不发，
/// 数据目录与游戏目录里的文件内容、修改时间都不变，没有多出文件。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repair_entries_refuse_a_newer_game_dir_and_touch_nothing() {
    for entry in WRITERS {
        let server = MockServer::start().await;
        mock_meta(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = repair_petalfall(tmp.path(), &server);
        let marker = repairable_instance(&petalfall, &server.uri()).await;
        put(&stamp_file(petalfall.game_dir()), NEWER_STAMP);
        let before = disk_state(tmp.path());

        let err = with_fixture(own(), call_writer(&petalfall, entry, &marker))
            .await
            .unwrap_err();

        match err {
            CoreError::GameDirDataTooNew {
                path,
                found,
                supported,
                written_by,
            } => {
                assert_eq!(path, petalfall.game_dir(), "{entry}");
                assert_eq!((found, supported), (3, OWN), "{entry}");
                assert_eq!(written_by.as_deref(), Some("1.1.0-dev.57"), "{entry}");
            }
            other => panic!("{entry} 应报游戏目录太新，实际是 {other:?}"),
        }
        assert_eq!(disk_state(tmp.path()), before, "{entry}");
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            0,
            "{entry}"
        );
    }
}

/// 不换本版号：记号读不懂与号是多少无关，生产的这条路同样在碰任何文件、发任何请求之前拦下。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repair_entries_refuse_an_unreadable_stamp_and_touch_nothing() {
    for entry in ["begin_repair", "repair_instance 补齐"] {
        let server = MockServer::start().await;
        mock_meta(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = repair_petalfall(tmp.path(), &server);
        let marker = repairable_instance(&petalfall, &server.uri()).await;
        put(&stamp_file(petalfall.game_dir()), r#"{"data_format":"3"}"#);
        let before = disk_state(tmp.path());

        let err = call_writer(&petalfall, entry, &marker).await.unwrap_err();

        assert!(
            matches!(&err, CoreError::DataFormatUnreadable { path, .. } if path == petalfall.game_dir()),
            "{entry}：{err:?}"
        );
        assert_eq!(disk_state(tmp.path()), before, "{entry}");
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            0,
            "{entry}"
        );
    }
}

/// 装 Forge 系加载器时处理器开跑前换上原版版本 JSON 的接线：假的 Forge 安装器加假 java 批处理，走真正的
/// create_instance_dir 与 install_instance。
///
/// 假处理器只有一个参数 `{MINECRAFT_JAR}`，按它找客户端 jar 旁边的版本 JSON（官方启动器布局里那个位置的原版
/// 版本 JSON），找不到就非零退出；找到了照抄一份到 java 旁边的 seen.json，用例据此看它读到的是哪一份。java 旁边
/// 放着 fail.flag 时抄完再非零退出，当作处理器失败。批处理里只写相对脚本所在目录的路径（%~dp0、%~dpn4），临时
/// 目录在中文用户名下时脚本文字不会读成乱码。
#[cfg(windows)]
mod processor_json {
    use super::*;
    use crate::config::PetalfallConfig;
    use crate::java::JavaEnv;
    use std::io::Write;
    use std::path::PathBuf;

    /// 这个版本的安装器内嵌的版本 JSON 继承原版，合并得成。
    const MERGEABLE: &str = "1.0";
    /// 这个版本的安装器内嵌的版本 JSON 继承的是别的游戏版本：处理器跑完之后合并失败。
    const UNMERGEABLE: &str = "2.0";
    const FORGE_MAIN: &str = "net.minecraftforge.bootstrap.ForgeBootstrap";

    struct Fixture {
        _tmp: tempfile::TempDir,
        _server: MockServer,
        petalfall: Petalfall,
        bin: PathBuf,
        vanilla: VersionJson,
    }

    impl Fixture {
        fn request(&self, forge: &str) -> InstanceRequest {
            request("test", Some(LoaderChoice::Forge), Some(forge))
        }

        fn json_path(&self, id: &str) -> PathBuf {
            self.petalfall
                .game_dir()
                .join("versions")
                .join(id)
                .join(format!("{id}.json"))
        }

        /// 实例 `id` 装加载器之前、只合并了原版的那份。
        fn base(&self, id: &str) -> VersionJson {
            merge_for_instance(id, &self.vanilla, None).unwrap()
        }

        fn fail_processors(&self, fail: bool) {
            let flag = self.bin.join("fail.flag");
            if fail {
                std::fs::write(flag, b"").unwrap();
            } else if flag.exists() {
                std::fs::remove_file(flag).unwrap();
            }
        }

        /// 跑一次安装，交回结果与处理器这一次读到的版本 JSON（没跑到处理器或读不到时为 `None`）。
        async fn install(
            &self,
            id: &str,
            forge: &str,
        ) -> (Result<InstanceInstallOutcome>, Option<VersionJson>) {
            let seen = self.bin.join("seen.json");
            if seen.exists() {
                std::fs::remove_file(&seen).unwrap();
            }
            let outcome = self
                .petalfall
                .install_instance(id, &self.request(forge), None)
                .await;
            let read = seen.exists().then(|| {
                VersionJson::from_json_str(&std::fs::read_to_string(&seen).unwrap()).unwrap()
            });
            (outcome, read)
        }
    }

    async fn fixture() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let game = root.join("game");
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);

        // 处理器 jar 只要 MANIFEST.MF 里有 Main-Class，真正执行的是假 java。
        let processor = game.join(r"libraries\test\proc\1\proc-1.jar");
        std::fs::create_dir_all(processor.parent().unwrap()).unwrap();
        let mut jar = zip::ZipWriter::new(std::fs::File::create(&processor).unwrap());
        jar.start_file("META-INF/MANIFEST.MF", stored).unwrap();
        jar.write_all(b"Manifest-Version: 1.0\r\nMain-Class: test.Processor\r\n\r\n")
            .unwrap();
        jar.finish().unwrap();

        let home = root.join("jdk-17");
        for file in [home.join("release"), home.join(r"lib\modules")] {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, b"stub").unwrap();
        }
        let bin = home.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let java = bin.join("java-17.cmd");
        // 参数依次是 -cp、classpath、Main-Class、处理器自己的参数，所以客户端 jar 是 %4。
        std::fs::write(
            &java,
            "@echo off\r\n\
                 if not exist \"%~dpn4.json\" exit /b 2\r\n\
                 copy /y \"%~dpn4.json\" \"%~dp0seen.json\" >nul\r\n\
                 if exist \"%~dp0fail.flag\" exit /b 1\r\n\
                 exit /b 0\r\n",
        )
        .unwrap();

        let libs = [
            format!("com.mojang:realms:1.{}", fastrand::u16(..)),
            format!("org.lwjgl:lwjgl:3.{}", fastrand::u16(..)),
        ];
        let vanilla = serde_json::json!({
            "id": "test", "type": "release", "mainClass": "net.minecraft.client.main.Main",
            "javaVersion": { "component": "java-runtime-gamma", "majorVersion": 17 },
            "libraries": libs.iter().map(|name| serde_json::json!({
                "name": name, "url": "https://libraries.minecraft.net/"
            })).collect::<Vec<_>>(),
        })
        .to_string();

        // 官方地址用解析不了的域名，经源计划落到 mock：接线断了也连不到真实网络。
        let server = MockServer::start().await;
        let base = "https://meta.invalid";
        let mut routes = vec![
            (
                "/manifest.json".to_owned(),
                format!(
                    r#"{{"latest":{{"release":"test","snapshot":"test"}},
                            "versions":[{{"id":"test","type":"release","url":"{base}/test.json",
                            "time":"t","releaseTime":"t"}}]}}"#
                )
                .into_bytes(),
            ),
            ("/test.json".to_owned(), vanilla.clone().into_bytes()),
        ];
        for name in &libs {
            let parts: Vec<&str> = name.split(':').collect();
            let [group, artifact, version] = parts[..] else {
                unreachable!("坐标是三段")
            };
            routes.push((
                format!(
                    "/{}/{artifact}/{version}/{artifact}-{version}.jar",
                    group.replace('.', "/")
                ),
                format!("{name} 的字节").into_bytes(),
            ));
        }
        for (forge, inherits) in [(MERGEABLE, "test"), (UNMERGEABLE, "其他版本")] {
            let profile = serde_json::json!({
                "version": format!("test-forge-{forge}"),
                "minecraft": "test",
                "json": "/version.json",
                "processors": [{ "jar": "test:proc:1", "args": ["{MINECRAFT_JAR}"] }],
            });
            let embedded = serde_json::json!({
                "id": format!("test-forge-{forge}"), "inheritsFrom": inherits,
                "mainClass": FORGE_MAIN, "libraries": []
            });
            let mut installer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            for (name, body) in [
                ("install_profile.json", profile),
                ("version.json", embedded),
            ] {
                installer.start_file(name, stored).unwrap();
                installer.write_all(body.to_string().as_bytes()).unwrap();
            }
            routes.push((
                format!("/net/minecraftforge/forge/test-{forge}/forge-test-{forge}-installer.jar"),
                installer.finish().unwrap().into_inner(),
            ));
        }
        for (route, body) in routes {
            Mock::given(method("GET"))
                .and(path(route))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
                .mount(&server)
                .await;
        }

        let config = PetalfallConfig {
            default_java: Some(java.clone()),
            extra_java_paths: vec![java],
            auto_download_java: false,
            ..PetalfallConfig::default()
        };
        let petalfall = Petalfall::for_test(config, root.clone(), game)
            .with_manifest_url(format!("{base}/manifest.json"))
            .with_source_routes(
                std::sync::Arc::new(crate::sources::tests::Routes {
                    official: server.uri(),
                    mirror: server.uri(),
                }),
                std::time::Duration::from_secs(600),
                std::time::Duration::from_secs(2),
            );
        // 识别结果预先记进识别缓存：安装取 Java 时命中缓存，不拉起假 java，也不扫测试机上真装着的 Java。
        let seeded = petalfall
                .detect_java_with(&JavaEnv::for_test(
                    |exe: &Path| {
                        let home = exe.parent().and_then(Path::parent).and_then(Path::file_name);
                        assert_eq!(home, Some(std::ffi::OsStr::new("jdk-17")), "夹具里没有 {}", exe.display());
                        Ok("openjdk version \"17.0.8\" 2023-07-18\nOpenJDK 64-Bit Server VM (build 17.0.8+7-LTS, mixed mode)\n".to_owned())
                    },
                    String::new(),
                ))
                .await
                .unwrap();
        assert_eq!(
            seeded
                .iter()
                .map(|java| (java.version.major, java.is_complete()))
                .collect::<Vec<_>>(),
            vec![(17, true)]
        );

        Fixture {
            _tmp: tmp,
            _server: server,
            petalfall,
            bin,
            vanilla: VersionJson::from_json_str(&vanilla).unwrap(),
        }
    }

    fn library_names(json: &VersionJson) -> Vec<&str> {
        json.libraries.iter().map(|lib| lib.name.as_str()).collect()
    }

    /// 新建：处理器从客户端 jar 旁边读到的是只合并了原版的那份（原版的库清单），装成后那里是合并结果。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_new_forge_instance_hands_processors_the_vanilla_json_and_keeps_the_merged_one() {
        let f = fixture().await;
        let id = "旧版铁砧";
        f.petalfall
            .create_instance_dir(id, &f.request(MERGEABLE))
            .await
            .unwrap();

        let (outcome, seen) = f.install(id, MERGEABLE).await;

        outcome.unwrap();
        let seen = seen.expect("处理器应读到客户端 jar 旁边的版本 JSON");
        assert_eq!(seen, f.base(id));
        assert_eq!(library_names(&seen), library_names(&f.vanilla));
        let installed =
            VersionJson::from_json_str(&std::fs::read_to_string(f.json_path(id)).unwrap()).unwrap();
        assert_eq!(installed.id, id);
        assert_eq!(installed.main_class.as_deref(), Some(FORGE_MAIN));
        assert_eq!(installed.inherits_from, None);
    }

    /// 新建没装成（处理器失败，或处理器跑完了合并不成）：实例目录里不留那份原版的版本 JSON。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_failed_new_forge_instance_leaves_no_version_json() {
        let f = fixture().await;

        let id = "处理器失败";
        f.petalfall
            .create_instance_dir(id, &f.request(MERGEABLE))
            .await
            .unwrap();
        f.fail_processors(true);
        let (outcome, seen) = f.install(id, MERGEABLE).await;
        let err = outcome.unwrap_err();
        assert!(
            matches!(
                &err,
                CoreError::Install(petalfall_install::Error::ProcessorFailed {
                    status: Some(1),
                    ..
                })
            ),
            "{err:?}"
        );
        assert_eq!(seen, Some(f.base(id)), "处理器跑的时候读得到原版那份");
        assert!(!f.json_path(id).exists());

        let id = "合并不成";
        f.petalfall
            .create_instance_dir(id, &f.request(UNMERGEABLE))
            .await
            .unwrap();
        f.fail_processors(false);
        let (outcome, seen) = f.install(id, UNMERGEABLE).await;
        let err = outcome.unwrap_err();
        assert!(
            matches!(
                &err,
                CoreError::Install(petalfall_install::Error::UnsupportedInstallProfile { .. })
            ),
            "{err:?}"
        );
        assert_eq!(seen, Some(f.base(id)), "处理器已经跑完");
        assert!(!f.json_path(id).exists());
    }

    /// 重新安装加载器、实例里是装好的合并结果（Forge 自己的库下载地址是空串，处理器读它会抛错）：处理器读到的是
    /// 原版那份；装不成时合并结果逐字节回来，再装一次装成了就换成新的合并结果。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn reinstalling_over_a_merged_json_hands_processors_the_vanilla_one() {
        let f = fixture().await;
        let id = "老整合包";
        f.petalfall
            .create_instance_dir(id, &f.request(MERGEABLE))
            .await
            .unwrap();
        let forge = VersionJson::from_json_str(&format!(
                r#"{{"id":"test-forge-{MERGEABLE}","inheritsFrom":"test","mainClass":"{FORGE_MAIN}",
                    "libraries":[{{"name":"net.minecraftforge:forge:test-{MERGEABLE}:client",
                    "downloads":{{"artifact":{{"path":"net/minecraftforge/forge/test-{MERGEABLE}/forge-test-{MERGEABLE}-client.jar",
                    "url":"","sha1":"{}","size":{}}}}}}}]}}"#,
                "0".repeat(40),
                fastrand::u32(1..),
            ))
            .unwrap();
        let merged = merge_for_instance(id, &f.vanilla, Some(&forge)).unwrap();
        let before = serde_json::to_vec_pretty(&merged).unwrap();
        assert!(
            String::from_utf8_lossy(&before).contains(r#""url": """#),
            "夹具要带着下载地址为空串的库"
        );
        std::fs::write(f.json_path(id), &before).unwrap();

        f.fail_processors(true);
        let (outcome, seen) = f.install(id, MERGEABLE).await;
        assert!(outcome.is_err());
        let seen = seen.expect("处理器应读到客户端 jar 旁边的版本 JSON");
        assert_eq!(seen, f.base(id), "读到的不是实例原来的合并结果");
        assert_eq!(library_names(&seen), library_names(&f.vanilla));
        assert_eq!(std::fs::read(f.json_path(id)).unwrap(), before);

        f.fail_processors(false);
        let (outcome, seen) = f.install(id, MERGEABLE).await;
        outcome.unwrap();
        assert_eq!(seen, Some(f.base(id)));
        let installed =
            VersionJson::from_json_str(&std::fs::read_to_string(f.json_path(id)).unwrap()).unwrap();
        assert_eq!(installed.main_class.as_deref(), Some(FORGE_MAIN));
        assert_eq!(library_names(&installed), library_names(&f.vanilla));
    }

    /// 实例的版本 JSON 写坏了、照记下的内容重装：处理器读到的是原版那份，装不成时写坏的原字节逐字节回来。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn reinstalling_over_a_corrupt_json_restores_its_bytes_on_failure() {
        let f = fixture().await;
        let id = "写坏了";
        f.petalfall
            .create_instance_dir(id, &f.request(MERGEABLE))
            .await
            .unwrap();
        let corrupt: Vec<u8> = (0..fastrand::usize(1..4096))
            .map(|_| fastrand::u8(..))
            .collect();
        std::fs::write(f.json_path(id), &corrupt).unwrap();

        f.fail_processors(true);
        let (outcome, seen) = f.install(id, MERGEABLE).await;

        assert!(outcome.is_err());
        assert_eq!(seen, Some(f.base(id)));
        assert_eq!(std::fs::read(f.json_path(id)).unwrap(), corrupt);
    }
}
