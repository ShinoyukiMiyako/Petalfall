use std::fs;
use std::time::{Duration, UNIX_EPOCH};

use super::storage::identify;
use super::*;
use crate::instances::tests::{petalfall_at, vanilla_json, write_version};
use petalfall_instance::{IsolationPolicy, PackKind};

const PACK: PackKind = PackKind::ResourcePack;

#[tokio::test]
async fn unreadable_stamp_blocks_both_catalogs() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = setup(tmp.path(), false);
    crate::instances::tests::write_stamp(pf.game_dir(), "{");
    assert!(matches!(
        pf.list_all_screenshots().await,
        Err(CoreError::DataFormatUnreadable { .. })
    ));
    assert!(matches!(
        pf.list_global_packs(PACK, &pf.texture_service()).await,
        Err(CoreError::DataFormatUnreadable { .. })
    ));
}

#[tokio::test]
async fn changed_bytes_after_scan_are_never_overwritten() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = setup(tmp.path(), true);
    let a = pack(&pf, "a", "p.zip");
    let b = pack(&pf, "b", "p.zip");
    put(&a, b"old");
    put(&b, b"old");
    let plan = pf.deduplicate_packs_to_shared(PACK, &[]).await.unwrap();
    put(&b, b"new");
    assert!(matches!(
        plan.apply(Remove).await,
        Err(CoreError::InvalidResourceTarget(_))
    ));
    assert_eq!(fs::read(&a).unwrap(), b"old");
    assert_eq!(fs::read(&b).unwrap(), b"new");
}

struct Remove;

impl Disposer for Remove {
    fn dispose(&self, path: &Path) -> petalfall_instance::Result<()> {
        fs::remove_file(path).map_err(|source| petalfall_instance::Error::Io {
            path: path.to_owned(),
            source,
        })
    }
}

fn setup(root: &Path, isolated: bool) -> Petalfall {
    let mut pf = petalfall_at(root);
    if isolated {
        pf.set_isolation_policy(IsolationPolicy::All);
    }
    for id in ["a", "b"] {
        write_version(pf.game_dir(), id, &vanilla_json(id));
    }
    pf
}

fn put(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn pack(pf: &Petalfall, id: &str, name: &str) -> PathBuf {
    pf.version_dir(id).join("resourcepacks").join(name)
}

#[tokio::test]
async fn timeline_groups_common_shots_and_orders_ties_by_name() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = setup(tmp.path(), false);
    let isolated = write_version(pf.game_dir(), "c", &vanilla_json("c"));
    fs::create_dir_all(isolated.join("mods")).unwrap();
    put(&isolated.join("mods/example.jar"), b"x");
    let root = pf.game_dir().join("screenshots");
    for (path, seconds) in [
        (root.join("z.png"), 20),
        (root.join("a.png"), 20),
        (isolated.join("screenshots/x.png"), 30),
    ] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        image::RgbImage::new(7, 4).save(&path).unwrap();
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(seconds))
            .unwrap();
    }
    let textures = pf.texture_service();
    let shots = pf.list_all_screenshots_with(&textures).await.unwrap();
    assert_eq!(
        shots
            .iter()
            .map(|s| s.file_name.as_str())
            .collect::<Vec<_>>(),
        ["x.png", "a.png", "z.png"]
    );
    assert_eq!(shots[0].instance_ids, ["c"]);
    assert!(!shots[0].shared);
    assert_eq!(
        (shots[0].modified_ms, shots[0].width, shots[0].height),
        (30000, Some(7), Some(4))
    );
    assert!(shots[1].shared);
    assert_eq!(shots[1].instance_ids, ["a", "b"]);
    assert!(matches!(
        textures
            .respond(&format!("/shot/{}", shots[1].key), None)
            .await,
        crate::TexResponse::Found { .. }
    ));
    let items =
        [None, Some("a".into()), Some("b".into())].map(|instance_id| GlobalScreenshotTarget {
            instance_id,
            file_name: "a.png".into(),
        });
    assert_eq!(
        pf.trash_global_screenshots(&items, Remove).await.unwrap(),
        1
    );
    assert!(root.join("z.png").is_file());
}

#[tokio::test]
async fn promote_keeps_alias_and_selection_then_unmount_updates_options() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = setup(tmp.path(), true);
    let a = pack(&pf, "a", "pack.zip");
    let b = pack(&pf, "b", "alias.zip");
    put(&a, b"same");
    put(&b, b"same");
    let options = pf.version_dir("b").join("options.txt");
    put(&options, br#"resourcePacks:["vanilla","file/alias.zip"]"#);
    pf.promote_pack_to_shared(PACK, "a", "pack.zip", &["b".into()])
        .await
        .unwrap()
        .apply(Remove)
        .await
        .unwrap();
    let pool = catalog::pool_root(pf.game_dir()).join("resourcepacks/pack.zip");
    assert_eq!(identify(&a).unwrap().id, identify(&pool).unwrap().id);
    assert_eq!(identify(&b).unwrap().id, identify(&pool).unwrap().id);
    let list = pf
        .list_global_packs(PACK, &pf.texture_service())
        .await
        .unwrap();
    assert_eq!(
        (
            list.total_items,
            list.pooled_items,
            list.total_reclaimable_bytes
        ),
        (1, 1, 0)
    );
    assert!(list.items[0].instances.iter().all(|m| m.linked_to_pool));
    assert!(
        list.items[0]
            .instances
            .iter()
            .any(|m| m.active && m.file_name == "alias.zip")
    );
    pf.set_shared_pack_instances(PACK, "pack.zip", &["a".into()])
        .await
        .unwrap()
        .apply(Remove)
        .await
        .unwrap();
    assert!(!b.exists());
    assert!(a.is_file() && pool.is_file());
    let after = fs::read_to_string(&options).unwrap();
    assert!(after.contains("vanilla") && !after.contains("alias.zip"));
    pf.set_shared_pack_instances(PACK, "pack.zip", &["b".into()])
        .await
        .unwrap()
        .apply(Remove)
        .await
        .unwrap();
    assert!(!a.exists());
    assert_eq!(
        identify(&pack(&pf, "b", "pack.zip")).unwrap().id,
        identify(&pool).unwrap().id
    );
}

#[tokio::test]
async fn dedup_counts_physical_copies_only_and_skips_directories() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = setup(tmp.path(), true);
    for id in ["a", "b"] {
        put(&pack(&pf, id, "p.zip"), b"abc");
        put(&pack(&pf, id, "folder/pack.mcmeta"), b"{}");
    }
    let list = pf
        .list_global_packs(PACK, &pf.texture_service())
        .await
        .unwrap();
    assert_eq!((list.total_items, list.total_reclaimable_bytes), (3, 3));
    assert_eq!(list.items.iter().filter(|i| i.is_dir).count(), 2);
    let zip_key = |list: &GlobalPackCatalog| {
        let zips: Vec<_> = list.items.iter().filter(|i| !i.is_dir).collect();
        assert_eq!((zips.len(), zips[0].instances.len()), (1, 2));
        zips[0].key.clone()
    };
    let before = zip_key(&list);
    let first = pf
        .deduplicate_packs_to_shared(PACK, &[])
        .await
        .unwrap()
        .apply(Remove)
        .await
        .unwrap();
    assert_eq!(
        (
            first.merged_packs,
            first.replaced_copies,
            first.reclaimed_bytes
        ),
        (1, 1, 3)
    );
    assert_eq!(
        identify(&pack(&pf, "a", "p.zip")).unwrap().id,
        identify(&pack(&pf, "b", "p.zip")).unwrap().id
    );
    let pooled = pf
        .list_global_packs(PACK, &pf.texture_service())
        .await
        .unwrap();
    assert_eq!(pooled.pooled_items, 1);
    assert_eq!(zip_key(&pooled), before);
    let again = pf
        .deduplicate_packs_to_shared(PACK, &[])
        .await
        .unwrap()
        .apply(Remove)
        .await
        .unwrap();
    assert_eq!(
        (
            again.merged_packs,
            again.replaced_copies,
            again.reclaimed_bytes
        ),
        (0, 0, 0)
    );
    assert!(
        !catalog::pool_root(pf.game_dir())
            .join("resourcepacks/folder")
            .exists()
    );
    assert!(
        pf.promote_pack_to_shared(PACK, "b", "folder", &[])
            .await
            .is_err()
    );
}

#[tokio::test]
async fn external_import_copies_and_common_workdir_mount_is_indivisible() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = setup(tmp.path(), false);
    let external = tmp.path().join("s.zip");
    put(&external, b"shader");
    let paths = [external.display().to_string()];
    let shader = PackKind::Shader;
    pf.import_shared_packs(shader, &paths, &["a".into()])
        .await
        .unwrap()
        .apply(Remove)
        .await
        .unwrap();
    let target = pf.game_dir().join("shaderpacks/s.zip");
    assert_ne!(
        identify(&external).unwrap().id,
        identify(&target).unwrap().id
    );
    put(&external, b"changed");
    assert!(pf.import_shared_packs(shader, &paths, &[]).await.is_err());
    assert_eq!(fs::read(&target).unwrap(), b"shader");
    let list = pf
        .list_global_packs(shader, &pf.texture_service())
        .await
        .unwrap();
    assert_eq!(list.total_reclaimable_bytes, 0);
    assert_eq!(list.items[0].instances.len(), 2);
    assert!(
        list.items[0]
            .instances
            .iter()
            .all(|m| m.shared_workdir && m.linked_to_pool)
    );
    pf.set_shared_pack_instances(shader, "s.zip", &["b".into()])
        .await
        .unwrap()
        .apply(Remove)
        .await
        .unwrap();
    assert!(target.is_file());
    put(
        &pf.game_dir().join("optionsshaders.txt"),
        b"shaderPack=s.zip\n",
    );
    let targets = ["a", "b"].map(|id| GlobalPackTarget {
        instance_id: id.into(),
        file_name: "s.zip".into(),
    });
    pf.remove_global_pack(shader, Some("s.zip"), &targets, true)
        .await
        .unwrap()
        .apply(Remove)
        .await
        .unwrap();
    assert!(!target.exists());
    assert!(
        fs::read_to_string(pf.game_dir().join("optionsshaders.txt"))
            .unwrap()
            .contains("shaderPack=OFF")
    );
    assert!(
        !catalog::pool_root(pf.game_dir())
            .join("shaderpacks/s.zip")
            .exists()
    );
}

#[tokio::test]
async fn already_mounted_instances_are_not_affected_by_mounting_elsewhere() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = setup(tmp.path(), true);
    let external = tmp.path().join("p.zip");
    put(&external, b"pack");
    let paths = [external.display().to_string()];
    let plan = pf
        .import_shared_packs(PACK, &paths, &["a".into()])
        .await
        .unwrap();
    assert_eq!(plan.affected_instances().collect::<Vec<_>>(), ["a"]);
    plan.apply(Remove).await.unwrap();

    let plan = pf
        .set_shared_pack_instances(PACK, "p.zip", &["a".into(), "b".into()])
        .await
        .unwrap();
    assert_eq!(plan.affected_instances().collect::<Vec<_>>(), ["b"]);
    plan.apply(Remove).await.unwrap();

    let plan = pf
        .set_shared_pack_instances(PACK, "p.zip", &["a".into()])
        .await
        .unwrap();
    assert_eq!(plan.affected_instances().collect::<Vec<_>>(), ["b"]);
}

/// 就地改写内容，再把修改时间拨回 `modified`。
fn rewrite(path: &Path, bytes: &[u8], modified: std::time::SystemTime) {
    fs::write(path, bytes).unwrap();
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
}

#[tokio::test]
async fn only_packs_of_equal_length_are_digested() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = setup(tmp.path(), true);
    put(&pack(&pf, "a", "one.zip"), b"1");
    put(&pack(&pf, "a", "two.zip"), b"22");
    put(&pack(&pf, "b", "three.zip"), b"333");
    let list = pf
        .list_global_packs(PACK, &pf.texture_service())
        .await
        .unwrap();
    assert_eq!(list.total_items, 3);
    assert_eq!(pf.pack_digests.0.lock().unwrap().len(), 0);
    let before: Vec<_> = list.items.into_iter().map(|i| i.key).collect();

    put(&pack(&pf, "b", "other.zip"), b"xx");
    let list = pf
        .list_global_packs(PACK, &pf.texture_service())
        .await
        .unwrap();
    assert_eq!((list.total_items, list.total_reclaimable_bytes), (4, 0));
    assert_eq!(pf.pack_digests.0.lock().unwrap().len(), 2);
    let after: Vec<_> = list
        .items
        .into_iter()
        .filter(|i| i.file_name != "other.zip")
        .map(|i| i.key)
        .collect();
    assert_eq!(after, before);
}

#[tokio::test]
async fn digests_are_reused_until_the_modified_time_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = setup(tmp.path(), true);
    let a = pack(&pf, "a", "p.zip");
    let b = pack(&pf, "b", "p.zip");
    put(&a, b"old");
    put(&b, b"old");
    let list = pf
        .list_global_packs(PACK, &pf.texture_service())
        .await
        .unwrap();
    assert_eq!(list.total_items, 1);

    // 修改时间没变就看不出内容换过：写操作照用列表算过的摘要归组，替换前的比对拦下它。
    let modified = fs::metadata(&b).unwrap().modified().unwrap();
    rewrite(&b, b"new", modified);
    let plan = pf.deduplicate_packs_to_shared(PACK, &[]).await.unwrap();
    assert_eq!(plan.affected_instances().collect::<Vec<_>>(), ["a", "b"]);
    assert!(matches!(
        plan.apply(Remove).await,
        Err(CoreError::InvalidResourceTarget(_))
    ));
    assert_eq!(fs::read(&b).unwrap(), b"new");

    rewrite(&b, b"new", modified + Duration::from_secs(1));
    let list = pf
        .list_global_packs(PACK, &pf.texture_service())
        .await
        .unwrap();
    assert_eq!((list.total_items, list.total_reclaimable_bytes), (2, 0));
}

#[tokio::test]
async fn import_joins_the_pooled_pack_with_the_same_content() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = setup(tmp.path(), true);
    let file = |name: &str, bytes: &[u8]| {
        let path = tmp.path().join(name);
        put(&path, bytes);
        path.display().to_string()
    };
    let import = async |paths: &[String]| {
        pf.import_shared_packs(PACK, paths, &["a".into()])
            .await
            .unwrap()
            .apply(Remove)
            .await
            .unwrap();
    };
    import(&[file("p.zip", b"same")]).await;
    import(&[
        file("renamed.zip", b"same"),
        file("other.zip", b"else"),
        file("twin.zip", b"else"),
        file("long.zip", b"longer"),
    ])
    .await;
    let list = pf
        .list_global_packs(PACK, &pf.texture_service())
        .await
        .unwrap();
    assert_eq!(
        list.items
            .iter()
            .map(|i| (i.pool_file_name.as_deref(), i.instances.len()))
            .collect::<Vec<_>>(),
        [
            (Some("long.zip"), 1),
            (Some("other.zip"), 1),
            (Some("p.zip"), 1)
        ]
    );
}
