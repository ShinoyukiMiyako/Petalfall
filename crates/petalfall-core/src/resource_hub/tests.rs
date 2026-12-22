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

#[cfg(windows)]
fn junction(link: &Path, target: &Path) {
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());
}

/// 时间轴里每张图的文件名、归属实例与共用标记，按文件名排。
#[cfg(windows)]
fn owners(shots: &[GlobalScreenshot]) -> Vec<(&str, Vec<&str>, bool)> {
    let mut owners: Vec<_> = shots
        .iter()
        .map(|s| {
            let ids = s.instance_ids.iter().map(String::as_str).collect();
            (s.file_name.as_str(), ids, s.shared)
        })
        .collect();
    owners.sort();
    owners
}

/// 截图目录联接到游戏目录之外：与没联接的一起列出，取图、定位、移至回收站都作用在联接指向的那份文件上。
#[cfg(windows)]
#[tokio::test]
async fn screenshot_dirs_linked_outside_the_game_dir_work_like_any_other() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = setup(tmp.path(), true);
    let pictures = tmp.path().join("pictures");
    let common = tmp.path().join("common");
    // 取图按文件头认格式，内容要有 JPEG 的开头
    let image = b"\xff\xd8\xff\xe0a".as_slice();
    put(&pictures.join("a.png"), image);
    put(&pictures.join("keep.png"), b"keep");
    put(&common.join("root.png"), b"root");
    put(&pf.version_dir("b").join("screenshots/b.png"), b"b");
    junction(&pf.version_dir("a").join("screenshots"), &pictures);
    junction(&pf.game_dir().join("screenshots"), &common);

    let textures = pf.texture_service();
    let shots = pf.list_all_screenshots_with(&textures).await.unwrap();
    assert_eq!(
        owners(&shots.items),
        [
            ("a.png", vec!["a"], false),
            ("b.png", vec!["b"], false),
            ("keep.png", vec!["a"], false),
            ("root.png", vec![], true),
        ]
    );
    let linked = shots.items.iter().find(|s| s.file_name == "a.png").unwrap();
    assert!(matches!(
        textures
            .respond(&format!("/shot/{}", linked.key), None)
            .await,
        crate::TexResponse::Found { body, .. } if body.as_slice() == image
    ));

    for (id, name, bytes) in [
        (Some("a"), "a.png", image),
        (None, "root.png", b"root".as_slice()),
    ] {
        let path = pf.global_screenshot_path(id, name).await.unwrap().unwrap();
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
    assert!(matches!(
        pf.global_screenshot_path(Some("a"), "..\\pictures\\a.png")
            .await,
        Err(CoreError::InvalidResourceTarget(_))
    ));

    let items =
        [(Some("a"), "a.png"), (None, "root.png")].map(|(id, name)| GlobalScreenshotTarget {
            instance_id: id.map(Into::into),
            file_name: name.into(),
        });
    assert_eq!(
        pf.trash_global_screenshots(&items, Remove).await.unwrap(),
        2
    );
    assert!(!pictures.join("a.png").exists());
    assert!(!common.join("root.png").exists());
    assert!(pictures.join("keep.png").is_file());
}

/// 整个 versions 联接到另一块盘时，每个隔离实例的截图目录都落在游戏目录之外。
#[cfg(windows)]
#[tokio::test]
async fn screenshots_are_listed_when_the_versions_dir_is_linked_elsewhere() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = setup(tmp.path(), true);
    put(&pf.version_dir("a").join("screenshots/a.png"), b"a");
    put(&pf.version_dir("b").join("screenshots/b.png"), b"b");
    let versions = pf.game_dir().join("versions");
    let moved = tmp.path().join("other-drive");
    fs::rename(&versions, &moved).unwrap();
    junction(&versions, &moved);

    let shots = pf.list_all_screenshots().await.unwrap();
    assert_eq!(
        owners(&shots.items),
        [("a.png", vec!["a"], false), ("b.png", vec!["b"], false)]
    );
    let item = GlobalScreenshotTarget {
        instance_id: Some("b".into()),
        file_name: "b.png".into(),
    };
    assert_eq!(
        pf.trash_global_screenshots(&[item], Remove).await.unwrap(),
        1
    );
    assert!(!moved.join("b/screenshots/b.png").exists());
    assert!(moved.join("a/screenshots/a.png").is_file());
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
    pf.promote_pack_to_shared(PACK, "a", "pack.zip", &["b".into()], &[])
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
    pf.set_shared_pack_instances(PACK, "pack.zip", &["a".into()], &[])
        .await
        .unwrap()
        .apply(Remove)
        .await
        .unwrap();
    assert!(!b.exists());
    assert!(a.is_file() && pool.is_file());
    let after = fs::read_to_string(&options).unwrap();
    assert!(after.contains("vanilla") && !after.contains("alias.zip"));
    pf.set_shared_pack_instances(PACK, "pack.zip", &["b".into()], &[])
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
        pf.promote_pack_to_shared(PACK, "b", "folder", &[], &[])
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
    pf.import_shared_packs(shader, &paths, &["a".into()], &[])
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
    assert!(
        pf.import_shared_packs(shader, &paths, &[], &[])
            .await
            .is_err()
    );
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
    pf.set_shared_pack_instances(shader, "s.zip", &["b".into()], &[])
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
            &[],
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
        .set_shared_pack_instances(PACK, "p.zip", &["a".into()], &[])
        .await
        .unwrap();
    assert_eq!(plan.affected_instances().collect::<Vec<_>>(), ["c"]);
    plan.apply(Remove).await.unwrap();
    assert!(shared.is_file());
    assert!(enabled(&pf, "b"));
    assert!(!pack(&pf, "c", "p.zip").exists());

    let plan = pf
        .set_shared_pack_instances(PACK, "p.zip", &[], &[])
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

/// 实例 a 的包文件夹直接联接到共享池；共享池里有 p.zip，另挂载给了隔离实例 b，两边都启用了它。
async fn folder_linked_to_the_pool(root: &Path, kind: PackKind) -> (Petalfall, PathBuf) {
    let pf = setup(root, true);
    let folder = crate::pack_folder(kind);
    let pool = catalog::pool_root(pf.game_dir()).join(folder);
    link_dir(&pf.version_dir("a").join(folder), &pool);
    for id in ["a", "b"] {
        let work = pf.version_dir(id);
        match kind {
            PackKind::ResourcePack => put(
                &work.join("options.txt"),
                br#"resourcePacks:["vanilla","file/p.zip"]"#,
            ),
            PackKind::Shader => put(&work.join("config/iris.properties"), b"shaderPack=p.zip"),
        }
    }
    let external = root.join("p.zip");
    put(&external, b"pack");
    let plan = pf
        .import_shared_packs(
            kind,
            &[external.display().to_string()],
            &["a".into(), "b".into()],
            &[],
        )
        .await
        .unwrap();
    assert_eq!(plan.affected_instances().collect::<Vec<_>>(), ["b"]);
    plan.apply(Remove).await.unwrap();
    (pf, pool.join("p.zip"))
}

fn instance_target(id: &str, name: &str) -> GlobalPackTarget {
    GlobalPackTarget {
        instance_id: id.into(),
        file_name: name.into(),
    }
}

#[tokio::test]
async fn unmounting_from_a_folder_linked_to_the_pool_is_refused_and_keeps_every_copy() {
    for kind in [PackKind::ResourcePack, PackKind::Shader] {
        let tmp = tempfile::tempdir().unwrap();
        let (pf, pool) = folder_linked_to_the_pool(tmp.path(), kind).await;
        let own = pf
            .version_dir("b")
            .join(crate::pack_folder(kind))
            .join("p.zip");

        let both = [instance_target("b", "p.zip"), instance_target("a", "p.zip")];
        for refused in [
            pf.set_shared_pack_instances(kind, "p.zip", &[], &[]).await,
            pf.remove_global_pack(kind, Some("p.zip"), &both, false)
                .await,
        ] {
            let Err(CoreError::PackFolderIsPool {
                instances,
                kind: named,
            }) = refused
            else {
                panic!("取消挂载没有被拒绝");
            };
            assert_eq!((instances, named), (vec!["a".to_owned()], kind));
        }
        assert_eq!(fs::read(&pool).unwrap(), b"pack");
        assert_eq!(identify(&own).unwrap().id, identify(&pool).unwrap().id);

        // 保留它，只取消另一个实例。
        let plan = pf
            .set_shared_pack_instances(kind, "p.zip", &["a".into()], &[])
            .await
            .unwrap();
        assert_eq!(plan.affected_instances().collect::<Vec<_>>(), ["b"]);
        plan.apply(Remove).await.unwrap();
        assert!(!own.exists());
        assert_eq!(fs::read(&pool).unwrap(), b"pack");
    }
}

/// 实例页上的移除走的是另一条路，同样不能碰池里的主文件；只挂载了这个包的实例照常移除自己的那一份。
#[tokio::test]
async fn removing_on_the_instance_page_keeps_the_pool_file() {
    for kind in [PackKind::ResourcePack, PackKind::Shader] {
        let tmp = tempfile::tempdir().unwrap();
        let (pf, pool) = folder_linked_to_the_pool(tmp.path(), kind).await;
        let Err(CoreError::PackFolderIsPool { instances, .. }) =
            pf.remove_pack("a", kind, "p.zip", Remove).await
        else {
            panic!("没有拒绝移除池里的主文件");
        };
        assert_eq!(instances, ["a"]);
        assert_eq!(fs::read(&pool).unwrap(), b"pack");

        pf.remove_pack("b", kind, "p.zip", Remove).await.unwrap();
        let own = pf
            .version_dir("b")
            .join(crate::pack_folder(kind))
            .join("p.zip");
        assert!(!own.exists());
        assert_eq!(fs::read(&pool).unwrap(), b"pack");
    }
}

/// 点名了实例还是只从共享池移除，文件都只有一份，移走后实例里也不再有，启用项一起清理。
#[tokio::test]
async fn removing_from_the_pool_reaches_the_folder_linked_to_it() {
    for kind in [PackKind::ResourcePack, PackKind::Shader] {
        for targets in [
            &[instance_target("a", "p.zip"), instance_target("b", "p.zip")][..],
            &[],
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let (pf, pool) = folder_linked_to_the_pool(tmp.path(), kind).await;
            let active = |id: &str| {
                let work = pf.version_dir(id);
                async move {
                    petalfall_instance::is_pack_active(&work, kind, "p.zip")
                        .await
                        .unwrap()
                }
            };
            assert!(active("a").await && active("b").await);

            let plan = pf
                .remove_global_pack(kind, Some("p.zip"), targets, true)
                .await
                .unwrap();
            assert!(plan.affected_instances().any(|id| id == "a"));
            plan.apply(Remove).await.unwrap();
            assert!(!pool.exists());
            assert!(!active("a").await);
            let own = pf
                .version_dir("b")
                .join(crate::pack_folder(kind))
                .join("p.zip");
            assert_eq!(own.exists(), targets.is_empty());
            assert_eq!(active("b").await, targets.is_empty());
        }
    }
}

/// 文件夹形式的包也只有一份：列成一项，算作在共享池里。
#[tokio::test]
async fn folder_packs_in_a_folder_linked_to_the_pool_are_listed_once() {
    let tmp = tempfile::tempdir().unwrap();
    let (pf, pool) = folder_linked_to_the_pool(tmp.path(), PACK).await;
    put(&pool.with_file_name("dir").join("pack.mcmeta"), b"{}");
    put(&pack(&pf, "b", "dir").join("pack.mcmeta"), b"{}");

    let list = pf
        .list_global_packs(PACK, &pf.texture_service())
        .await
        .unwrap();
    assert_eq!(
        list.items
            .iter()
            .map(|i| {
                let mounts: Vec<_> = i
                    .instances
                    .iter()
                    .map(|m| (m.instance_id.as_str(), m.linked_to_pool))
                    .collect();
                (i.file_name.as_str(), i.pool_file_name.as_deref(), mounts)
            })
            .collect::<Vec<_>>(),
        [
            ("dir", Some("dir"), vec![("a", true)]),
            ("dir", None, vec![("b", false)]),
            ("p.zip", Some("p.zip"), vec![("a", true), ("b", true)]),
        ]
    );
    assert!(matches!(
        pf.remove_global_pack(PACK, Some("dir"), &[instance_target("a", "dir")], false)
            .await,
        Err(CoreError::PackFolderIsPool { .. })
    ));
}

#[tokio::test]
async fn already_mounted_instances_are_not_affected_by_mounting_elsewhere() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = setup(tmp.path(), true);
    let external = tmp.path().join("p.zip");
    put(&external, b"pack");
    let paths = [external.display().to_string()];
    let plan = pf
        .import_shared_packs(PACK, &paths, &["a".into()], &[])
        .await
        .unwrap();
    assert_eq!(plan.affected_instances().collect::<Vec<_>>(), ["a"]);
    plan.apply(Remove).await.unwrap();

    let plan = pf
        .set_shared_pack_instances(PACK, "p.zip", &["a".into(), "b".into()], &[])
        .await
        .unwrap();
    assert_eq!(plan.affected_instances().collect::<Vec<_>>(), ["b"]);
    plan.apply(Remove).await.unwrap();

    let plan = pf
        .set_shared_pack_instances(PACK, "p.zip", &["a".into()], &[])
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
    pf.set_shared_pack_instances(PACK, "p.zip", &["a".into()], &[])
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
        .set_shared_pack_instances(PACK, "p.zip", &["a".into(), "c".into()], &[])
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

    pf.promote_pack_to_shared(PACK, "a", "p.zip", &["c".into()], &[])
        .await
        .unwrap()
        .apply(Remove)
        .await
        .unwrap();
    let plan = pf
        .set_shared_pack_instances(PACK, "p.zip", &["a".into()], &[])
        .await
        .unwrap();
    assert_eq!(plan.affected_instances().collect::<Vec<_>>(), ["c"]);
    drop(plan);
    let refused = pf
        .set_shared_pack_instances(PACK, "p.zip", &["a".into(), "b".into()], &[])
        .await;
    assert!(matches!(
        refused.map(|_| ()),
        Err(CoreError::Instance(petalfall_instance::Error::Json { path, .. })) if path == options
    ));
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
        pf.import_shared_packs(PACK, paths, &["a".into()], &[])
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

#[tokio::test]
async fn running_copy_is_left_alone_until_it_must_change() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = setup(tmp.path(), true);
    let external = tmp.path().join("p.zip");
    put(&external, b"pack");
    pf.import_shared_packs(PACK, &[external.display().to_string()], &[], &[])
        .await
        .unwrap()
        .apply(Remove)
        .await
        .unwrap();
    let pool = catalog::pool_root(pf.game_dir()).join("resourcepacks/p.zip");
    let copy = pack(&pf, "a", "p.zip");
    put(&copy, b"pack");
    let before = identify(&copy).unwrap().id;

    let ids = ["a".to_owned(), "b".to_owned()];
    let plan = pf
        .set_shared_pack_instances(PACK, "p.zip", &ids, &["A".into()])
        .await
        .unwrap();
    assert_eq!(plan.affected_instances().collect::<Vec<_>>(), ["b"]);
    plan.apply(Remove).await.unwrap();
    assert_eq!(identify(&copy).unwrap().id, before);
    assert_eq!(
        identify(&pack(&pf, "b", "p.zip")).unwrap().id,
        identify(&pool).unwrap().id
    );

    let plan = pf
        .set_shared_pack_instances(PACK, "p.zip", &["b".into()], &["a".into()])
        .await
        .unwrap();
    assert_eq!(plan.affected_instances().collect::<Vec<_>>(), ["a"]);
    drop(plan);

    let plan = pf
        .set_shared_pack_instances(PACK, "p.zip", &ids, &[])
        .await
        .unwrap();
    assert_eq!(plan.affected_instances().collect::<Vec<_>>(), ["a"]);
    plan.apply(Remove).await.unwrap();
    assert_eq!(identify(&copy).unwrap().id, identify(&pool).unwrap().id);
}

#[tokio::test]
async fn promotion_skips_other_running_copy_but_not_the_source() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = setup(tmp.path(), true);
    for id in ["a", "b"] {
        put(&pack(&pf, id, "p.zip"), b"pack");
    }
    let plan = pf
        .promote_pack_to_shared(PACK, "a", "p.zip", &["b".into()], &["a".into()])
        .await
        .unwrap();
    assert_eq!(plan.affected_instances().collect::<Vec<_>>(), ["a", "b"]);
    drop(plan);

    let before = identify(&pack(&pf, "b", "p.zip")).unwrap().id;
    let plan = pf
        .promote_pack_to_shared(PACK, "a", "p.zip", &["b".into()], &["b".into()])
        .await
        .unwrap();
    assert_eq!(plan.affected_instances().collect::<Vec<_>>(), ["a"]);
    plan.apply(Remove).await.unwrap();
    let pool = catalog::pool_root(pf.game_dir()).join("resourcepacks/p.zip");
    assert_eq!(
        identify(&pack(&pf, "a", "p.zip")).unwrap().id,
        identify(&pool).unwrap().id
    );
    assert_eq!(identify(&pack(&pf, "b", "p.zip")).unwrap().id, before);
}

#[tokio::test]
async fn unchecking_removes_independent_copy_and_its_selection() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = setup(tmp.path(), true);
    let external = tmp.path().join("p.zip");
    put(&external, b"pack");
    pf.import_shared_packs(PACK, &[external.display().to_string()], &["a".into()], &[])
        .await
        .unwrap()
        .apply(Remove)
        .await
        .unwrap();
    let copies = ["p.zip", "renamed.zip"].map(|name| pack(&pf, "b", name));
    for copy in &copies {
        put(copy, b"pack");
    }
    let options = pf.version_dir("b").join("options.txt");
    put(
        &options,
        br#"resourcePacks:["vanilla","file/p.zip","file/renamed.zip"]"#,
    );

    pf.set_shared_pack_instances(PACK, "p.zip", &["a".into()], &[])
        .await
        .unwrap()
        .apply(Remove)
        .await
        .unwrap();
    assert!(copies.iter().all(|copy| !copy.exists()));
    let after = fs::read_to_string(&options).unwrap();
    assert!(after.contains("vanilla"));
    assert!(!after.contains("p.zip") && !after.contains("renamed.zip"));
    let list = pf
        .list_global_packs(PACK, &pf.texture_service())
        .await
        .unwrap();
    assert_eq!(list.items[0].pool_file_name.as_deref(), Some("p.zip"));
    assert_eq!(
        list.items[0]
            .instances
            .iter()
            .map(|m| m.instance_id.as_str())
            .collect::<Vec<_>>(),
        ["a"]
    );
}

/// 目录里已有的文件与池不同盘或无从链接时，去重必须一个字节都不写。
async fn assert_nothing_to_merge(pf: &Petalfall) {
    let list = pf
        .list_global_packs(PACK, &pf.texture_service())
        .await
        .unwrap();
    assert_eq!(list.total_reclaimable_bytes, 0);
    let plan = pf.deduplicate_packs_to_shared(PACK, &[]).await.unwrap();
    assert_eq!(plan.affected_instances().count(), 0);
    let done = plan.apply(Remove).await.unwrap();
    assert_eq!(
        (
            done.merged_packs,
            done.replaced_copies,
            done.reclaimed_bytes
        ),
        (0, 0, 0)
    );
}

#[tokio::test]
async fn disk_without_hard_links_mounts_by_copy_and_can_unmount() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = setup(tmp.path(), true);
    storage::testing::pretend(pf.game_dir(), None);
    let external = tmp.path().join("p.zip");
    put(&external, b"pack");
    let (a, b) = (pack(&pf, "a", "p.zip"), pack(&pf, "b", "p.zip"));
    put(&b, b"pack");

    // b 里已有同内容的一份，换不成链接，不必动它。
    let plan = pf
        .import_shared_packs(
            PACK,
            &[external.display().to_string()],
            &["a".into(), "b".into()],
            &[],
        )
        .await
        .unwrap();
    assert_eq!(plan.affected_instances().collect::<Vec<_>>(), ["a"]);
    plan.apply(Remove).await.unwrap();
    let pool = catalog::pool_root(pf.game_dir()).join("resourcepacks");
    let shared = pool.join("p.zip");
    assert_eq!(fs::read(&shared).unwrap(), b"pack");
    assert_eq!(fs::read(&a).unwrap(), b"pack");
    assert_ne!(identify(&a).unwrap().id, identify(&shared).unwrap().id);
    assert_nothing_to_merge(&pf).await;

    let plan = pf
        .set_shared_pack_instances(PACK, "p.zip", &["b".into()], &[])
        .await
        .unwrap();
    assert_eq!(plan.affected_instances().collect::<Vec<_>>(), ["a"]);
    plan.apply(Remove).await.unwrap();
    assert!(!a.exists());
    assert!(b.is_file() && shared.is_file());

    let own = pack(&pf, "a", "own.zip");
    put(&own, b"own");
    let plan = pf
        .promote_pack_to_shared(PACK, "a", "own.zip", &["b".into()], &[])
        .await
        .unwrap();
    assert_eq!(plan.affected_instances().collect::<Vec<_>>(), ["a", "b"]);
    plan.apply(Remove).await.unwrap();
    for path in [own, pool.join("own.zip"), pack(&pf, "b", "own.zip")] {
        assert_eq!(fs::read(path).unwrap(), b"own");
    }
}

#[tokio::test]
async fn dedup_leaves_copies_alone_when_the_pool_is_on_another_disk() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = setup(tmp.path(), true);
    let copies = ["a", "b"].map(|id| pack(&pf, id, "p.zip"));
    for path in &copies {
        put(path, b"abc");
    }
    let disk = identify(&copies[0]).unwrap().id.0;
    storage::testing::pretend(pf.game_dir(), Some(disk + 1));
    assert_nothing_to_merge(&pf).await;
    assert!(!catalog::pool_root(pf.game_dir()).exists());
    assert_ne!(
        identify(&copies[0]).unwrap().id,
        identify(&copies[1]).unwrap().id
    );
}

#[test]
fn only_copies_on_the_pool_disk_count_as_reclaimable() {
    let copy = |id: &str, disk, index| catalog::Entry {
        work: id.into(),
        users: vec![(
            catalog::WorkDir {
                work: id.into(),
                ids: vec![id.into()],
                pooled: false,
            },
            false,
        )],
        name: "p.zip".into(),
        file: Some(storage::Identity {
            id: storage::FileId(disk, index),
            links: 1,
            len: 3,
            modified: std::time::UNIX_EPOCH,
        }),
        info: petalfall_instance::PackInfo::default(),
    };
    // 首个副本在别的盘上，不能拿它当来源。
    let mut group = vec![copy("a", 2, 1), copy("b", 1, 1)];
    assert_eq!(catalog::reclaimable(&group, 3, Some(1)), 0);
    group.push(copy("c", 1, 2));
    assert_eq!(catalog::reclaimable(&group, 3, Some(1)), 3);
    assert_eq!(catalog::reclaimable(&group, 3, None), 0);
    let merged: Vec<_> = catalog::mergeable(&group, Some(1))
        .iter()
        .map(|e| e.ids().next().unwrap().as_str())
        .collect();
    assert_eq!(merged, ["b", "c"]);
}
