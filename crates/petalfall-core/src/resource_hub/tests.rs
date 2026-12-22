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
    let list = pf.list_all_screenshots_with(&textures).await.unwrap();
    assert!(list.unreadable.is_empty());
    let shots = list.items;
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
    assert!(
        list.items
            .iter()
            .any(|i| i.key == "sha1:a9993e364706816aba3e25717850c26c9cd0d89d")
    );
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

/// 三个隔离实例 a、b、c 各有一份相同的 p.zip，外加各自的一张截图。
fn three_isolated(root: &Path) -> Petalfall {
    let pf = setup(root, true);
    write_version(pf.game_dir(), "c", &vanilla_json("c"));
    for id in ["a", "b", "c"] {
        put(&pack(&pf, id, "p.zip"), b"abc");
        let shot = pf
            .version_dir(id)
            .join("screenshots")
            .join(format!("{id}.png"));
        fs::create_dir_all(shot.parent().unwrap()).unwrap();
        image::RgbImage::new(2, 2).save(&shot).unwrap();
    }
    pf
}

fn mounted(list: &GlobalPackCatalog) -> Vec<&str> {
    list.items[0]
        .instances
        .iter()
        .map(|m| m.instance_id.as_str())
        .collect()
}

#[tokio::test]
async fn corrupt_settings_hide_only_that_instance_and_block_only_its_own_edits() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = three_isolated(tmp.path());
    let settings = pf.version_dir("c").join(".petalfall/settings.json");
    put(&settings, b"{ broken");
    let hidden = |list: &[UnreadableInstance]| {
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].instance_id, "c");
        assert!(matches!(
            &list[0].reason,
            FailureReason::InstanceSettings { path, .. } if *path == settings
        ));
    };

    let shots = pf.list_all_screenshots().await.unwrap();
    let mut names: Vec<_> = shots.items.iter().map(|s| s.file_name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["a.png", "b.png"]);
    hidden(&shots.unreadable);

    let list = pf
        .list_global_packs(PACK, &pf.texture_service())
        .await
        .unwrap();
    assert_eq!(mounted(&list), ["a", "b"]);
    hidden(&list.unreadable);

    let merged = pf
        .deduplicate_packs_to_shared(PACK, &[])
        .await
        .unwrap()
        .apply(Remove)
        .await
        .unwrap();
    assert_eq!((merged.merged_packs, merged.replaced_copies), (1, 1));
    pf.set_shared_pack_instances(PACK, "p.zip", &["a".into()])
        .await
        .unwrap()
        .apply(Remove)
        .await
        .unwrap();
    assert!(pack(&pf, "a", "p.zip").is_file());
    assert!(!pack(&pf, "b", "p.zip").exists());
    let own = pack(&pf, "c", "p.zip");
    let pool = catalog::pool_root(pf.game_dir()).join("resourcepacks/p.zip");
    assert_ne!(identify(&own).unwrap().id, identify(&pool).unwrap().id);

    let refused = pf
        .set_shared_pack_instances(PACK, "p.zip", &["a".into(), "c".into()])
        .await;
    assert!(matches!(
        refused.map(|_| ()),
        Err(CoreError::Instance(petalfall_instance::Error::Json { path, .. })) if path == settings
    ));
}

#[tokio::test]
async fn corrupt_options_hide_only_that_instance_from_packs() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = three_isolated(tmp.path());
    let options = pf.version_dir("b").join("options.txt");
    put(&options, b"resourcePacks:[\"file/p.zip\"");
    assert_eq!(pf.list_all_screenshots().await.unwrap().items.len(), 3);

    let list = pf
        .list_global_packs(PACK, &pf.texture_service())
        .await
        .unwrap();
    assert_eq!(mounted(&list), ["a", "c"]);
    assert_eq!(list.unreadable.len(), 1);
    assert_eq!(list.unreadable[0].instance_id, "b");

    pf.promote_pack_to_shared(PACK, "a", "p.zip", &["c".into()])
        .await
        .unwrap()
        .apply(Remove)
        .await
        .unwrap();
    let plan = pf
        .set_shared_pack_instances(PACK, "p.zip", &["a".into()])
        .await
        .unwrap();
    assert_eq!(plan.affected_instances().collect::<Vec<_>>(), ["c"]);
    drop(plan);
    let refused = pf
        .set_shared_pack_instances(PACK, "p.zip", &["a".into(), "b".into()])
        .await;
    assert!(matches!(
        refused.map(|_| ()),
        Err(CoreError::Instance(petalfall_instance::Error::Json { path, .. })) if path == options
    ));
}
