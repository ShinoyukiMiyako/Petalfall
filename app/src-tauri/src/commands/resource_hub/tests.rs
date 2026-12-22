use super::*;
use petalfall_core::{InstanceError, PetalfallConfig};
use serde_json::json;
use std::fs;
use std::path::Path;

fn setup(root: &Path) -> Petalfall {
    let game = root.join("game");
    for id in ["a", "b", "c"] {
        let dir = game.join("versions").join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(format!("{id}.json")),
            json!({"id":id,"type":"release","mainClass":"M"}).to_string(),
        )
        .unwrap();
    }
    let config = PetalfallConfig {
        game_directory: Some(game),
        ..PetalfallConfig::default()
    };
    Petalfall::open(config, root.to_owned(), root.join("config.json")).unwrap()
}

struct Remove;
impl Disposer for Remove {
    fn dispose(&self, path: &Path) -> Result<(), InstanceError> {
        fs::remove_file(path).map_err(|source| InstanceError::Io {
            path: path.to_owned(),
            source,
        })
    }
}

#[tokio::test]
async fn screenshot_batch_checks_all_names_and_locks_before_disposal() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = setup(tmp.path());
    let dir = pf.game_dir().join("screenshots");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("a.png"), b"x").unwrap();
    let locks = InstanceLocks::default();
    let mut items: Vec<GlobalScreenshotTargetDto> = serde_json::from_value(json!([
        {"instance_id":null,"file_name":"a.png"},
        {"instance_id":"b","file_name":"../a.png"}
    ]))
    .unwrap();
    assert_eq!(
        trash(&pf, &locks, &items, Remove).await.unwrap_err().code,
        code::INVALID_ARGUMENT
    );
    items[1].file_name = "a.png".into();
    let busy = locks
        .in_dir(pf.game_dir())
        .acquire("b", InstanceActivity::Moving)
        .unwrap();
    assert_eq!(
        trash(&pf, &locks, &items, Remove).await.unwrap_err().code,
        code::INSTANCE_BUSY
    );
    assert_eq!(
        shot_path(&pf, None, "a.png").await.unwrap(),
        dir.join("a.png")
    );
    drop(busy);
    assert_eq!(trash(&pf, &locks, &items, Remove).await.unwrap(), 1);
    let err = shot_path(&pf, Some("a"), "a.png").await.unwrap_err();
    assert_eq!(err.detail.unwrap()["reason"], "screenshot_missing");
}

#[tokio::test]
async fn running_shared_peer_blocks_promotion_and_busy_batch_writes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = setup(tmp.path());
    let dir = pf.game_dir().join("resourcepacks");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("p.zip"), b"content").unwrap();
    let locks = InstanceLocks::default();
    let kind = PackKind::ResourcePack;
    for activity in [InstanceActivity::Running, InstanceActivity::Renaming] {
        let _busy = locks.in_dir(pf.game_dir()).acquire("b", activity).unwrap();
        let plan = pf
            .promote_pack_to_shared(kind, "a", "p.zip", &[], &in_game(&pf, &locks))
            .await
            .unwrap();
        assert_eq!(
            apply(&pf, &locks, plan, Remove).await.unwrap_err().code,
            code::INSTANCE_BUSY
        );
        assert_eq!(
            pf.list_global_packs(kind, &pf.texture_service())
                .await
                .unwrap()
                .pooled_items,
            0
        );
    }
    let plan = pf
        .promote_pack_to_shared(kind, "a", "p.zip", &[], &[])
        .await
        .unwrap();
    apply(&pf, &locks, plan, Remove).await.unwrap();
    let catalog = serde_json::to_value(
        pf.list_global_packs(kind, &pf.texture_service())
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(catalog["pooled_items"], 1);
    assert_eq!(catalog["items"][0]["instances"][1]["linked_to_pool"], true);
    assert_eq!(catalog["items"][0]["instances"][1]["shared_workdir"], true);
}

#[tokio::test]
async fn dedup_skips_running_instance_and_later_merges_remaining_copy() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = setup(tmp.path());
    for id in ["a", "b", "c"] {
        let dir = pf.version_dir(id);
        fs::create_dir_all(dir.join("mods")).unwrap();
        fs::write(dir.join("mods/m.jar"), b"x").unwrap();
        fs::create_dir_all(dir.join("shaderpacks")).unwrap();
        fs::write(dir.join("shaderpacks/s.zip"), b"shader").unwrap();
    }
    let locks = InstanceLocks::default();
    let guard = locks
        .in_dir(pf.game_dir())
        .acquire("a", InstanceActivity::Running)
        .unwrap();
    let kind = PackKind::Shader;
    let result = deduplicate(&pf, &locks, kind).await.unwrap();
    assert_eq!(
        serde_json::to_value(result).unwrap(),
        json!({"merged_packs":1,"replaced_copies":1,"reclaimed_bytes":6})
    );
    let list = pf
        .list_global_packs(kind, &pf.texture_service())
        .await
        .unwrap();
    assert_eq!(list.total_reclaimable_bytes, 6);
    assert!(list.items[0]
        .instances
        .iter()
        .any(|m| m.instance_id == "a" && !m.linked_to_pool));
    drop(guard);
    assert_eq!(
        deduplicate(&pf, &locks, kind)
            .await
            .unwrap()
            .reclaimed_bytes,
        6
    );
    assert_eq!(
        pf.list_global_packs(kind, &pf.texture_service())
            .await
            .unwrap()
            .total_reclaimable_bytes,
        0
    );
}

#[tokio::test]
async fn running_instance_with_own_copy_does_not_block_mounting_elsewhere() {
    let tmp = tempfile::tempdir().unwrap();
    let pf = setup(tmp.path());
    for id in ["a", "b", "c"] {
        let dir = pf.version_dir(id);
        fs::create_dir_all(dir.join("mods")).unwrap();
        fs::write(dir.join("mods/m.jar"), b"x").unwrap();
    }
    let shader = |id: &str| pf.version_dir(id).join("shaderpacks/s.zip");
    for id in ["a", "c"] {
        fs::create_dir_all(shader(id).parent().unwrap()).unwrap();
        fs::write(shader(id), b"shader").unwrap();
    }
    let locks = InstanceLocks::default();
    let kind = PackKind::Shader;
    let plan = pf
        .promote_pack_to_shared(kind, "c", "s.zip", &[], &[])
        .await
        .unwrap();
    apply(&pf, &locks, plan, Remove).await.unwrap();

    let game = locks
        .in_dir(pf.game_dir())
        .acquire("a", InstanceActivity::Running)
        .unwrap();
    let ids = |list: &[&str]| list.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
    set_instances(&pf, &locks, kind, "s.zip", &ids(&["a", "b", "c"]), Remove)
        .await
        .unwrap();
    assert_eq!(fs::read(shader("b")).unwrap(), b"shader");

    let err = set_instances(&pf, &locks, kind, "s.zip", &ids(&["b"]), Remove)
        .await
        .unwrap_err();
    assert_eq!(err.code, code::INSTANCE_BUSY);
    assert!(shader("a").is_file() && shader("c").is_file());

    drop(game);
    set_instances(&pf, &locks, kind, "s.zip", &ids(&["b"]), Remove)
        .await
        .unwrap();
    assert!(!shader("a").exists() && !shader("c").exists());
    assert!(shader("b").is_file());
}

#[test]
fn pack_ipc_accepts_existing_kind_names_and_nested_target_fields() {
    for (raw, kind) in [
        ("resource_pack", PackKind::ResourcePack),
        ("shader", PackKind::Shader),
    ] {
        let parsed: PackKindDto = serde_json::from_value(json!(raw)).unwrap();
        assert_eq!(PackKind::from(parsed), kind);
    }
    let target: GlobalPackTargetDto =
        serde_json::from_value(json!({"instance_id":"a","file_name":"p.zip"})).unwrap();
    assert_eq!(target.instance_id, "a");
    assert_eq!(target.file_name, "p.zip");
}
