use super::*;

/// 取消后的清理按分块计划推出每个分片：已完成的分片（续传用）与临时文件一并删掉，
/// 计划之外的同目录文件不受影响。
#[tokio::test]
async fn discard_leftovers_removes_temp_and_every_planned_part() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("big.jar");
    let config = DownloadConfig {
        chunk: ChunkConfig {
            enabled: true,
            min_split_size: 10,
            chunk_size: 100,
            max_chunks: 4,
            chunk_concurrency: 2,
            split_below_requests: crate::chunk::SPLIT_BELOW_REQUESTS,
            excluded_hosts: Vec::new(),
        },
        ..DownloadConfig::default()
    };
    let downloader = Downloader::new(reqwest::Client::new(), config);
    let task = DownloadTask::new("http://127.0.0.1/big.jar", &dest).with_size(350);
    // 350 字节按 100 一块切成 4 块：part0..part3。
    tokio::fs::write(temp_path(&dest), b"partial")
        .await
        .unwrap();
    for index in [0usize, 1, 3] {
        tokio::fs::write(part_path(&dest, index), b"chunk")
            .await
            .unwrap();
    }
    let bystander = dir.path().join("other.jar");
    tokio::fs::write(&bystander, b"keep").await.unwrap();

    downloader.discard_leftovers(&task).await;

    assert!(!temp_path(&dest).exists());
    for index in 0..4 {
        assert!(!part_path(&dest, index).exists(), "part{index} 应被清理");
    }
    assert_eq!(tokio::fs::read(&bystander).await.unwrap(), b"keep");
}

/// 同一目标的下载一个接一个：排在后面的在前一个落位前一直等着，取消照样能让它马上放弃；
/// 前一个放手后它才拿得到。
#[tokio::test]
async fn downloads_of_the_same_destination_take_turns() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("shared.jar");
    let other = dir.path().join("other.jar");
    let held = lock_dest(&dest, None).await.unwrap();

    let token = CancellationToken::new();
    let waiter = {
        let (dest, token) = (dest.clone(), token.clone());
        tokio::spawn(async move { lock_dest(&dest, Some(&token)).await.map(|_| ()) })
    };
    // 别的目标不受影响。
    drop(lock_dest(&other, None).await.unwrap());
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(!waiter.is_finished(), "前一个还没放手时不该拿到");
    token.cancel();
    let err = waiter.await.unwrap().unwrap_err();
    assert!(err.is_cancelled(), "实际：{err:?}");

    let next = {
        let dest = dest.clone();
        tokio::spawn(async move { lock_dest(&dest, None).await.map(|_| ()) })
    };
    drop(held);
    next.await.unwrap().unwrap();
}

/// 已取消的令牌在文件开始前就挡住：不发请求、不建任何文件。
#[tokio::test]
async fn run_with_cancelled_token_touches_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("never.jar");
    let downloader = Downloader::with_defaults(reqwest::Client::new());
    let task = DownloadTask::new("http://127.0.0.1:9/never.jar", &dest);
    let token = CancellationToken::new();
    token.cancel();

    let err = downloader.run(&task, None, Some(&token)).await.unwrap_err();
    assert!(err.is_cancelled(), "实际：{err:?}");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

/// 完整性判定：大小不符直接判不完整（即便 sha1 对得上，说明没有走到哈希那一步），
/// 大小对上才看 sha1；只有大小时以大小为准，两者都没有则不认。
#[tokio::test]
async fn already_complete_rejects_size_mismatch_before_hashing() {
    const ABC_SHA1: &str = "a9993e364706816aba3e25717850c26c9cd0d89d";
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("abc.bin");
    tokio::fs::write(&dest, b"abc").await.unwrap();
    let downloader = Downloader::with_defaults(reqwest::Client::new());
    let task = |size: Option<u64>, sha1: Option<&str>| {
        let mut task = DownloadTask::new("http://127.0.0.1:9/abc.bin", &dest);
        task.size = size;
        task.sha1 = sha1.map(str::to_owned);
        task
    };
    let check = |task: DownloadTask| {
        let downloader = downloader.clone();
        async move { downloader.already_complete(&task).await.unwrap() }
    };

    assert_eq!(check(task(Some(5), Some(ABC_SHA1))).await, None);
    assert_eq!(check(task(Some(2), None)).await, None);
    assert_eq!(check(task(Some(3), Some(ABC_SHA1))).await, Some(3));
    assert_eq!(check(task(None, Some(ABC_SHA1))).await, Some(3));
    assert_eq!(check(task(Some(3), Some(&"0".repeat(40)))).await, None);
    assert_eq!(check(task(Some(3), None)).await, Some(3));
    assert_eq!(check(task(None, None)).await, None);

    let missing = DownloadTask::new("http://127.0.0.1:9/x", dir.path().join("missing.bin"))
        .with_size(3)
        .with_sha1(ABC_SHA1);
    assert_eq!(check(missing).await, None);
}

/// sha256 完整性判定：单 sha256、size + sha256、sha1 + sha256 双校验，以及仅设 size_limit 不算完整。
#[tokio::test]
async fn already_complete_verifies_sha256_and_both_hashes() {
    const ABC_SHA1: &str = "a9993e364706816aba3e25717850c26c9cd0d89d";
    const ABC_SHA256: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("abc.bin");
    tokio::fs::write(&dest, b"abc").await.unwrap();
    let downloader = Downloader::with_defaults(reqwest::Client::new());

    let only_sha256 =
        DownloadTask::new("http://127.0.0.1:9/abc.bin", &dest).with_sha256(ABC_SHA256);
    assert_eq!(
        downloader.already_complete(&only_sha256).await.unwrap(),
        Some(3)
    );

    let wrong_sha256 =
        DownloadTask::new("http://127.0.0.1:9/abc.bin", &dest).with_sha256("0".repeat(64));
    assert_eq!(
        downloader.already_complete(&wrong_sha256).await.unwrap(),
        None
    );

    let size_mismatch = DownloadTask::new("http://127.0.0.1:9/abc.bin", &dest)
        .with_size(5)
        .with_sha256(ABC_SHA256);
    assert_eq!(
        downloader.already_complete(&size_mismatch).await.unwrap(),
        None
    );

    let both_ok = DownloadTask::new("http://127.0.0.1:9/abc.bin", &dest)
        .with_sha1(ABC_SHA1)
        .with_sha256(ABC_SHA256);
    assert_eq!(
        downloader.already_complete(&both_ok).await.unwrap(),
        Some(3)
    );

    let sha1_bad = DownloadTask::new("http://127.0.0.1:9/abc.bin", &dest)
        .with_sha1("0".repeat(40))
        .with_sha256(ABC_SHA256);
    assert_eq!(downloader.already_complete(&sha1_bad).await.unwrap(), None);

    let sha256_bad = DownloadTask::new("http://127.0.0.1:9/abc.bin", &dest)
        .with_sha1(ABC_SHA1)
        .with_sha256("f".repeat(64));
    assert_eq!(
        downloader.already_complete(&sha256_bad).await.unwrap(),
        None
    );

    // MD5("abc")
    let only_md5 = DownloadTask::new("http://127.0.0.1:9/abc.bin", &dest)
        .with_md5("900150983cd24fb0d6963f7d28e17f72");
    assert_eq!(
        downloader.already_complete(&only_md5).await.unwrap(),
        Some(3)
    );
    let md5_bad = DownloadTask::new("http://127.0.0.1:9/abc.bin", &dest).with_md5("0".repeat(32));
    assert_eq!(downloader.already_complete(&md5_bad).await.unwrap(), None);

    let only_limit = DownloadTask::new("http://127.0.0.1:9/abc.bin", &dest).with_size_limit(10);
    assert_eq!(
        downloader.already_complete(&only_limit).await.unwrap(),
        None
    );
}

#[test]
fn landing_verifies_sha1_and_sha256_together() {
    const ABC_SHA1: &str = "a9993e364706816aba3e25717850c26c9cd0d89d";
    const ABC_SHA256: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    let plain = DownloadTask::new("http://127.0.0.1/a", "a");
    assert!(Landing::for_task(&plain).durable());

    let with_sha256 = DownloadTask::new("http://127.0.0.1/a", "a").with_sha256(ABC_SHA256);
    let mut landing = Landing::for_task(&with_sha256);
    assert!(!landing.durable());
    landing.update(b"a");
    landing.update(b"bc");
    landing.verify().unwrap();

    let both = DownloadTask::new("http://127.0.0.1/a", "a")
        .with_sha1(ABC_SHA1)
        .with_sha256("0".repeat(64));
    let mut landing = Landing::for_task(&both);
    landing.update(b"abc");
    match landing.verify() {
        Err(petalfall_base::Error::HashMismatch { algorithm, .. }) => {
            assert_eq!(algorithm, "SHA-256");
        }
        other => panic!("sha1 通过但 sha256 不符时应报 SHA-256 校验失败：{other:?}"),
    }

    let with_md5 = DownloadTask::new("http://127.0.0.1/a", "a").with_md5("0".repeat(32));
    let mut landing = Landing::for_task(&with_md5);
    assert!(!landing.durable());
    landing.update(b"abc");
    match landing.verify() {
        Err(petalfall_base::Error::HashMismatch { algorithm, .. }) => {
            assert_eq!(algorithm, "MD5");
        }
        other => panic!("md5 不符时应报 MD5 校验失败：{other:?}"),
    }
}

fn split_config() -> ChunkConfig {
    ChunkConfig {
        enabled: true,
        min_split_size: 1024,
        ..ChunkConfig::default()
    }
}

#[test]
fn chunking_requires_known_size_at_or_above_threshold() {
    let config = split_config();
    let url = "https://edge.forgecdn.net/files/1/2/big.jar";
    assert_eq!(transfer_for(&config, url, None), Transfer::Whole);
    // 差 1 字节到阈值不切；恰好达到阈值就切。
    assert_eq!(transfer_for(&config, url, Some(1023)), Transfer::Whole);
    assert_eq!(
        transfer_for(&config, url, Some(1024)),
        Transfer::Chunked { total: 1024 }
    );
}

#[test]
fn chunking_respects_switch_and_host_exclusion() {
    let disabled = ChunkConfig {
        enabled: false,
        ..split_config()
    };
    assert_eq!(
        transfer_for(&disabled, "https://cdn.modrinth.com/a.jar", Some(1 << 20)),
        Transfer::Whole
    );

    let excluded = ChunkConfig {
        excluded_hosts: vec!["edge.forgecdn.net".into()],
        ..split_config()
    };
    assert_eq!(
        transfer_for(&excluded, "https://edge.forgecdn.net/b.jar", Some(1 << 20)),
        Transfer::Whole
    );
    assert_eq!(
        transfer_for(&excluded, "https://cdn.modrinth.com/a.jar", Some(1 << 20)),
        Transfer::Chunked { total: 1 << 20 }
    );
}

#[test]
fn same_node_compares_scheme_host_and_port_only() {
    let node = "https://bmclapi1.sakura.sld.tw/maven/a.jar?s=first&e=100";
    assert!(
        same_node(
            node,
            "https://bmclapi1.sakura.sld.tw/maven/a.jar?s=second&e=200"
        ),
        "重签的地址仍是同一个节点"
    );
    assert!(
        same_node(node, "https://bmclapi1.sakura.sld.tw:443/other/b.jar"),
        "默认端口写不写都一样，路径不同也是同一个节点"
    );
    assert!(!same_node(
        node,
        "https://bmclapi3.hurtmc.com/maven/a.jar?s=first&e=100"
    ));
    assert!(!same_node(
        node,
        "https://bmclapi1.sakura.sld.tw:4000/maven/a.jar"
    ));
    assert!(!same_node(
        node,
        "http://bmclapi1.sakura.sld.tw/maven/a.jar"
    ));
    assert!(same_node("not a url", "not a url"), "解析不了时逐字比");
    assert!(!same_node("not a url", "not a url?s=2"));
}

#[test]
fn part_and_temp_paths_are_siblings_of_dest() {
    let dest = Path::new("C:/data/lib.jar");
    assert_eq!(
        temp_path(dest),
        PathBuf::from("C:/data/lib.jar.petalfall-tmp")
    );
    assert_eq!(
        part_path(dest, 3),
        PathBuf::from("C:/data/lib.jar.petalfall-part3")
    );
}

/// 磁盘写满的那次失败不被后面连不上的源盖掉；别的失败照旧报最近的一个。
#[test]
fn a_full_disk_is_not_hidden_by_the_sources_tried_after_it() {
    let io = |kind: std::io::ErrorKind| io_error(Path::new("C:/mc/a.ogg"), kind.into());
    let refused = || Error::Status {
        url: "https://resources.download.minecraft.net/00/0".to_owned(),
        status: 503,
    };

    let kept = telling_failure(Some(io(std::io::ErrorKind::StorageFull)), refused());
    assert!(kept.is_storage_full(), "实际：{kept:?}");
    let while_chunking = Error::ChunkedFallbackFailed {
        url: "https://bmclapi2.bangbang93.com/assets/00/0".to_owned(),
        chunked: Box::new(io(std::io::ErrorKind::StorageFull)),
        fallback: Box::new(refused()),
    };
    assert!(!while_chunking.is_source_fault());
    assert!(telling_failure(Some(while_chunking), refused()).is_storage_full());

    for previous in [None, Some(io(std::io::ErrorKind::PermissionDenied))] {
        let latest = telling_failure(previous, refused());
        assert_eq!(latest.http_status(), Some(503));
        assert!(latest.is_source_fault());
    }
}

/// 上层（导出整合包）靠它认出引擎留在目标旁边的中间文件：命名函数写出的名字都要认，
/// 正常文件和只是长得像的名字都不能认，否则导出会漏掉用户自己的文件。
#[test]
fn download_scratch_matches_exactly_the_names_the_engine_writes() {
    let dest = Path::new("C:/data/Foo.zip");
    let name = |path: PathBuf| path.file_name().unwrap().to_str().unwrap().to_owned();
    assert!(is_download_scratch(&name(temp_path(dest))));
    for index in [0usize, 1, 37, usize::MAX] {
        assert!(
            is_download_scratch(&name(part_path(dest, index))),
            "part{index}"
        );
    }
    for kept in [
        "Foo.zip".to_owned(),
        format!("Foo.zip{SCRATCH_PART_SUFFIX}x"),
        format!("Foo.zip{SCRATCH_PART_SUFFIX}"),
        format!("Foo.zip{SCRATCH_PART_SUFFIX}1x"),
        format!("Foo.zip{SCRATCH_TEMP_SUFFIX}.zip"),
    ] {
        assert!(!is_download_scratch(&kept), "{kept}");
    }
}
