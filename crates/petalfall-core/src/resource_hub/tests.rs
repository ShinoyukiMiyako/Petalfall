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

/// 目录联接不要管理员权限，玩家让几个实例共用资源包文件夹时常这样建。
fn link_dir(link: &Path, target: &Path) {
    fs::create_dir_all(target).unwrap();
    #[cfg(windows)]
    {
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
}

/// 隔离实例 a、b 的 resourcepacks 联接到同一个文件夹，c 用自己的；两边都启用了 p.zip，p.zip 已从库外导入并挂载。
async fn linked_folders(root: &Path) -> (Petalfall, PathBuf) {
    let pf = setup(root, true);
    write_version(pf.game_dir(), "c", &vanilla_json("c"));
    let common = root.join("packs");
    for id in ["a", "b"] {
        link_dir(&pf.version_dir(id).join("resourcepacks"), &common);
        put(
            &pf.version_dir(id).join("options.txt"),
            br#"resourcePacks:["vanilla","file/p.zip"]"#,
        );
    }
    let external = root.join("p.zip");
    put(&external, b"pack");
    let plan = pf
        .import_shared_packs(
            PACK,
            &[external.display().to_string()],
            &["a".into(), "b".into(), "c".into()],
        )
        .await
        .unwrap();
    plan.validate_locations(&pf).await.unwrap();
    plan.apply(Remove).await.unwrap();
    (pf, common.join("p.zip"))
}

fn enabled(pf: &Petalfall, id: &str) -> bool {
    fs::read_to_string(pf.version_dir(id).join("options.txt"))
        .unwrap()
        .contains("p.zip")
}

#[tokio::test]
async fn folders_linked_to_one_place_keep_the_pack_until_every_instance_is_unchecked() {
    let tmp = tempfile::tempdir().unwrap();
    let (pf, shared) = linked_folders(tmp.path()).await;
    let pool = catalog::pool_root(pf.game_dir()).join("resourcepacks/p.zip");
    assert_eq!(identify(&shared).unwrap().id, identify(&pool).unwrap().id);
    // 只有 a 停用了它：文件是同一份，启用与否仍各看各的设置。
    put(
        &pf.version_dir("a").join("options.txt"),
        br#"resourcePacks:["vanilla"]"#,
    );
    let list = pf
        .list_global_packs(PACK, &pf.texture_service())
        .await
        .unwrap();
    assert_eq!(list.shared_folders, [["a", "b"]]);
    assert_eq!(
        list.items[0]
            .instances
            .iter()
            .map(|m| (m.instance_id.as_str(), m.active, m.shared_workdir))
            .collect::<Vec<_>>(),
        [("a", false, true), ("b", true, true), ("c", false, false)]
    );

    let plan = pf
        .set_shared_pack_instances(PACK, "p.zip", &["a".into()])
        .await
        .unwrap();
    assert_eq!(plan.affected_instances().collect::<Vec<_>>(), ["c"]);
    plan.apply(Remove).await.unwrap();
    assert!(shared.is_file());
    assert!(enabled(&pf, "b"));
    assert!(!pack(&pf, "c", "p.zip").exists());

    let plan = pf
        .set_shared_pack_instances(PACK, "p.zip", &[])
        .await
        .unwrap();
    assert_eq!(plan.affected_instances().collect::<Vec<_>>(), ["a", "b"]);
    plan.apply(Remove).await.unwrap();
    assert!(!shared.exists());
    assert!(!enabled(&pf, "b"));
    assert!(pool.is_file());
}

#[tokio::test]
async fn removing_from_folders_linked_to_one_place_disposes_once_and_reaches_the_pool() {
    let tmp = tempfile::tempdir().unwrap();
    let (pf, shared) = linked_folders(tmp.path()).await;
    let targets = ["a", "b", "c"].map(|id| GlobalPackTarget {
        instance_id: id.into(),
        file_name: "p.zip".into(),
    });
    pf.remove_global_pack(PACK, Some("p.zip"), &targets, true)
        .await
        .unwrap()
        .apply(Remove)
        .await
        .unwrap();
    assert!(!shared.exists());
    assert!(!pack(&pf, "c", "p.zip").exists());
    assert!(!enabled(&pf, "a") && !enabled(&pf, "b"));
    assert!(
        !catalog::pool_root(pf.game_dir())
            .join("resourcepacks/p.zip")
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
