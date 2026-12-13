//! 计划的确认理由、摘要哈希与给玩家看的摘要，以及做完后进更新记录的那一条。

use std::collections::HashSet;

use petalfall_modpack::PackLoader;
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::model::{
    Action, ConfirmReason, DiskSnapshot, ItemNote, LineChange, PackLine, Plan, PlanChoices,
    PlanItem, PlanMod, PlanSummary, StashClass, VersionKey, VersionRef,
};
use super::policy::{is_mod_path, is_script_path};
use super::store::{HistoryEntry, HistoryKind, HistoryMod, Lenient, ModifiedVersion, Provenance};

/// 要下载的远程文件超过这个字节数时先问。
pub const LARGE_DOWNLOAD_BYTES: u64 = 1 << 30;

/// 次序：逐个文件的内容理由（按落点比较键），再是删除过半、大下载、换线、降级、发布后被改过。
pub fn reasons(plan: &Plan, modified_versions: &[ModifiedVersion]) -> Vec<ConfirmReason> {
    let mut reasons: Vec<ConfirmReason> = plan
        .items
        .iter()
        .filter_map(|item| {
            item.notes.iter().find_map(|note| match note {
                ItemNote::Gate(rule) => Some(ConfirmReason::Content {
                    path: item.path.clone(),
                    rule: *rule,
                }),
                _ => None,
            })
        })
        .collect();

    let removed = plan
        .items
        .iter()
        .filter(|item| matches!(item.action, Action::Remove | Action::Unlink))
        .count();
    if plan.tracked_before > 0 && removed * 2 > plan.tracked_before {
        reasons.push(ConfirmReason::MassDelete {
            removed,
            tracked: plan.tracked_before,
        });
    }
    if plan.download_bytes > LARGE_DOWNLOAD_BYTES {
        reasons.push(ConfirmReason::LargeDownload {
            bytes: plan.download_bytes,
        });
    }
    if let LineChange::Line { from, to, .. } = &plan.line_change {
        reasons.push(ConfirmReason::LineChange {
            from: from.clone(),
            to: to.clone(),
        });
    }
    if is_downgrade(plan) {
        let older_mods = plan
            .items
            .iter()
            .filter(|item| is_older_mod(item))
            .map(|item| {
                item.title
                    .clone()
                    .unwrap_or_else(|| file_name(&item.path).to_owned())
            })
            .collect();
        reasons.push(ConfirmReason::Downgrade { older_mods });
    }
    if modified_versions
        .iter()
        .any(|modified| modified.version_id == plan.target.version_id)
    {
        reasons.push(ConfirmReason::ModifiedAfterPublish {
            version_id: plan.target.version_id.clone(),
        });
    }
    reasons
}

/// 确认时的计划指纹：sha256 十六进制。只取决定盘上结果的部分（目标、版本线变化、玩家的选择、每个落点的动作），
/// 不含提示与理由：内容核对从「下载前」挪到「下载后」，理由可能多一条，盘上结果不变，指纹也不变。
/// 条目与三组选择都先排序，指纹不随列出的次序变。
pub fn digest(plan: &Plan, choices: &PlanChoices) -> String {
    let mut items: Vec<DigestItem<'_>> = plan.items.iter().map(DigestItem::of).collect();
    items.sort_by(|a, b| a.key.cmp(b.key));
    let input = DigestInput {
        target: DigestTarget::of(&plan.target_key),
        line_change: DigestLine::of(&plan.line_change),
        restore_missing: sorted(&choices.restore_missing),
        keep_missing: sorted(&choices.keep_missing),
        adopt_pack: sorted(&choices.adopt_pack),
        items,
    };
    let bytes =
        serde_json::to_vec(&input).expect("指纹输入只有字符串、布尔、空值与数组，序列化不会失败");
    Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// reasons 里不在 confirmed 中的 key。
pub fn unconfirmed(reasons: &[ConfirmReason], confirmed: &[String]) -> Vec<String> {
    let confirmed: HashSet<&str> = confirmed.iter().map(String::as_str).collect();
    reasons
        .iter()
        .map(ConfirmReason::key)
        .filter(|key| !confirmed.contains(key.as_str()))
        .collect()
}

/// Mod 只数 `mods/` 顶层的 jar；整合包自带的 Mod 已在 Mod 清单里带着来历，脚本另有计数，
/// 两者都不再进 `bundled_changed`，免得同一个文件在摘要里出现两次。
pub fn summarize(plan: &Plan, disk: &DiskSnapshot, recently_delisted: bool) -> PlanSummary {
    let mut summary = PlanSummary {
        extra_mods: disk.extra_mods,
        recently_delisted,
        ..PlanSummary::default()
    };
    summary.counts.unchanged = plan.unchanged;

    // 同一工程的旧文件离开、新文件进来：作者换了文件名的更新。列新文件，旧文件不再算删除。
    let leaving = mod_projects(plan, |action| {
        matches!(action, Action::Remove | Action::Unlink)
    });
    let arriving = mod_projects(plan, |action| matches!(action, Action::Add));
    let paired = |item: &PlanItem| {
        item.project_id
            .as_deref()
            .is_some_and(|project| leaving.contains(project) && arriving.contains(project))
    };

    for item in &plan.items {
        let counts = &mut summary.counts;
        match item.action {
            Action::Add => counts.add += 1,
            Action::Replace { stash } => {
                counts.update += 1;
                if stash == StashClass::Player {
                    summary.player_replaced.push(item.path.clone());
                }
            }
            Action::Remove => counts.remove += 1,
            Action::Unlink => counts.unlink += 1,
            Action::Adopt => counts.adopt += 1,
            Action::Keep => counts.keep += 1,
            Action::Skip => {}
        }

        let is_mod = is_mod_path(&item.path);
        if is_mod {
            match item.action {
                Action::Replace { .. } => summary.updated.push(plan_mod(item)),
                Action::Add if paired(item) => summary.updated.push(plan_mod(item)),
                Action::Add => summary.added.push(plan_mod(item)),
                Action::Remove | Action::Unlink if !paired(item) => {
                    summary.removed.push(plan_mod(item))
                }
                _ => {}
            }
            if item.notes.contains(&ItemNote::Older) {
                summary.older.push(plan_mod(item));
            }
        }

        if matches!(item.action, Action::Add | Action::Replace { .. }) {
            if is_script_path(&item.path) {
                summary.scripts_changed += 1;
            } else if !is_mod && item.provenance != Provenance::Platform {
                summary.bundled_changed.push(item.path.clone());
            }
        }

        for note in &item.notes {
            match note {
                ItemNote::SoftKept => summary.soft_kept.push(item.path.clone()),
                ItemNote::NotPlaced(_) => summary.not_placed.push(item.path.clone()),
                ItemNote::DisabledKept => summary.disabled_kept += 1,
                ItemNote::DisabledMaybeReenabled => {
                    summary.disabled_maybe_reenabled.push(item.path.clone())
                }
                ItemNote::PlayerModified
                | ItemNote::Gate(_)
                | ItemNote::DisabledInherited
                | ItemNote::KeptAway
                | ItemNote::Missing
                | ItemNote::Older => {}
            }
        }
    }
    summary
}

/// `unlinked` 只在续做时才有，`backup_ids` 与 `update_notes` 由写应用日志时填上，这里都留空。
pub fn history_entry(
    id: &str,
    at: u64,
    kind: HistoryKind,
    plan: &Plan,
    summary: &PlanSummary,
) -> HistoryEntry {
    let ends = LineEnds::of(plan);
    HistoryEntry {
        id: id.to_owned(),
        at,
        kind: Lenient::Known(kind),
        from: plan.from.clone(),
        to: plan.target.clone(),
        minecraft_from: Some(ends.minecraft_from),
        minecraft_to: Some(ends.minecraft_to),
        loader_from: ends.loader_from,
        loader_to: ends.loader_to,
        added: history_mods(&summary.added),
        updated: history_mods(&summary.updated),
        removed: history_mods(&summary.removed),
        bundled_changed: summary.bundled_changed.clone(),
        scripts_changed: summary.scripts_changed,
        player_backed_up: summary.player_replaced.clone(),
        soft_kept: summary.soft_kept.clone(),
        not_placed: summary.not_placed.clone(),
        unlinked: Vec::new(),
        disabled_maybe_reenabled: summary.disabled_maybe_reenabled.clone(),
        backup_ids: Vec::new(),
        update_notes: None,
        extra: Default::default(),
    }
}

/// 发布时刻按字符串比：平台给的是同一种 UTC 写法，与检查新版本、版本下拉判「更新」同一口径，
/// 两处对同一对版本的先后结论不会相反。任一端不知道就不算降级。
pub(crate) fn is_downgrade_versions(from: Option<&VersionRef>, target: &VersionRef) -> bool {
    let current = from.and_then(|from| from.published_at.as_deref());
    match (target.published_at.as_deref(), current) {
        (Some(target), Some(current)) => target < current,
        _ => false,
    }
}

fn is_downgrade(plan: &Plan) -> bool {
    is_downgrade_versions(plan.from.as_ref(), &plan.target)
}

fn mod_projects(plan: &Plan, wanted: fn(Action) -> bool) -> HashSet<&str> {
    plan.items
        .iter()
        .filter(|item| is_mod_path(&item.path) && wanted(item.action))
        .filter_map(|item| item.project_id.as_deref())
        .collect()
}

fn is_older_mod(item: &PlanItem) -> bool {
    is_mod_path(&item.path) && item.notes.contains(&ItemNote::Older)
}

fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

fn plan_mod(item: &PlanItem) -> PlanMod {
    PlanMod {
        path: item.path.clone(),
        file_name: file_name(&item.path).to_owned(),
        project_id: item.project_id.clone(),
        title: item.title.clone(),
        provenance: item.provenance,
    }
}

fn history_mods(mods: &[PlanMod]) -> Vec<HistoryMod> {
    mods.iter()
        .map(|entry| HistoryMod {
            path: entry.path.clone(),
            project_id: entry.project_id.clone(),
            title: entry.title.clone(),
            provenance: Lenient::Known(entry.provenance),
            extra: Default::default(),
        })
        .collect()
}

/// 更新前后的游戏版本与加载器。目标一端取应用后的包记录；当前一端按版本线变化推回：同一条线与目标相同，
/// 只换加载器版本时种类不变、版本取变化前的，换线时取变化里记下的那一端。
struct LineEnds {
    minecraft_from: String,
    loader_from: Option<PackLoader>,
    minecraft_to: String,
    loader_to: Option<PackLoader>,
}

impl LineEnds {
    fn of(plan: &Plan) -> Self {
        let pack = &plan.ledger_after.pack;
        let (minecraft_from, loader_from) = match &plan.line_change {
            LineChange::Same => (pack.minecraft.clone(), pack.loader.clone()),
            LineChange::LoaderVersion { from, .. } => (
                pack.minecraft.clone(),
                pack.loader.as_ref().map(|loader| PackLoader {
                    kind: loader.kind,
                    version: from.clone(),
                }),
            ),
            LineChange::Line {
                from, loader_from, ..
            } => (
                from.minecraft.clone(),
                from.loader
                    .zip(loader_from.clone())
                    .map(|(kind, version)| PackLoader { kind, version }),
            ),
        };
        Self {
            minecraft_from,
            loader_from,
            minecraft_to: pack.minecraft.clone(),
            loader_to: pack.loader.clone(),
        }
    }
}

fn sorted(paths: &[String]) -> Vec<&str> {
    let mut paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    paths.sort_unstable();
    paths
}

// 指纹的输入。字段次序就是序列化次序，改动它们会让升级前后算出的指纹不同；指纹只在同一次
// 「计划、确认、更新」之间比，不落盘，所以这样的改动不需要兼容旧值。

#[derive(Serialize)]
struct DigestInput<'a> {
    target: DigestTarget<'a>,
    line_change: DigestLine<'a>,
    restore_missing: Vec<&'a str>,
    keep_missing: Vec<&'a str>,
    adopt_pack: Vec<&'a str>,
    items: Vec<DigestItem<'a>>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum DigestTarget<'a> {
    Platform {
        version_id: &'a str,
        pack_sha512: &'a str,
    },
    Signed {
        epoch: u64,
        serial: u64,
    },
}

impl<'a> DigestTarget<'a> {
    fn of(key: &'a VersionKey) -> Self {
        match key {
            VersionKey::Platform {
                version_id,
                pack_sha512,
            } => DigestTarget::Platform {
                version_id,
                pack_sha512,
            },
            VersionKey::Signed { epoch, serial } => DigestTarget::Signed {
                epoch: *epoch,
                serial: *serial,
            },
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "change", rename_all = "snake_case")]
enum DigestLine<'a> {
    Same,
    LoaderVersion {
        from: &'a str,
        to: &'a str,
    },
    Line {
        from: &'a PackLine,
        to: &'a PackLine,
        loader_from: Option<&'a str>,
        loader_to: Option<&'a str>,
    },
}

impl<'a> DigestLine<'a> {
    fn of(change: &'a LineChange) -> Self {
        match change {
            LineChange::Same => DigestLine::Same,
            LineChange::LoaderVersion { from, to } => DigestLine::LoaderVersion { from, to },
            LineChange::Line {
                from,
                to,
                loader_from,
                loader_to,
            } => DigestLine::Line {
                from,
                to,
                loader_from: loader_from.as_deref(),
                loader_to: loader_to.as_deref(),
            },
        }
    }
}

#[derive(Serialize)]
struct DigestItem<'a> {
    key: &'a str,
    action: &'static str,
    stash: Option<&'static str>,
    as_disabled: bool,
    expect: Option<&'a str>,
}

impl<'a> DigestItem<'a> {
    fn of(item: &'a PlanItem) -> Self {
        let (action, stash) = match item.action {
            Action::Add => ("add", None),
            Action::Replace { stash } => (
                "replace",
                Some(match stash {
                    StashClass::Pack => "pack",
                    StashClass::Player => "player",
                }),
            ),
            Action::Remove => ("remove", None),
            Action::Unlink => ("unlink", None),
            Action::Adopt => ("adopt", None),
            Action::Keep => ("keep", None),
            Action::Skip => ("skip", None),
        };
        Self {
            key: item.key.as_str(),
            action,
            stash,
            as_disabled: item.as_disabled,
            expect: item.expect.as_ref().map(|checksum| checksum.as_str()),
        }
    }
}

#[cfg(test)]
mod tests {
    use petalfall_modpack::PackLoaderKind;
    use petalfall_modplatform::Platform;

    use super::*;
    use crate::pack_sync::hash::Checksum;
    use crate::pack_sync::model::{PathKey, PlanCounts, VersionRef};
    use crate::pack_sync::policy::{GateRule, policy_for};
    use crate::pack_sync::store::{
        Established, FileOrigin, HashSource, PackRecord, SYNC_STATE_FORMAT, SyncState,
    };

    fn version(id: &str, published_at: Option<&str>) -> VersionRef {
        VersionRef {
            version_id: id.into(),
            version_number: Some(format!("{id}-number")),
            name: Some(format!("{id} name")),
            published_at: published_at.map(str::to_owned),
        }
    }

    fn fabric(version: &str) -> PackLoader {
        PackLoader {
            kind: PackLoaderKind::Fabric,
            version: version.into(),
        }
    }

    fn item(path: &str, action: Action) -> PlanItem {
        let places = matches!(action, Action::Add | Action::Replace { .. } | Action::Adopt);
        PlanItem {
            key: PathKey::of(path),
            path: path.into(),
            action,
            policy: policy_for(path),
            origin: FileOrigin::Remote,
            provenance: Provenance::Platform,
            project_id: None,
            title: None,
            as_disabled: false,
            expect: places.then(|| Checksum::sha1(&"1".repeat(40))),
            size: 10,
            notes: Vec::new(),
        }
    }

    fn with_project(mut item: PlanItem, project: &str) -> PlanItem {
        item.project_id = Some(project.into());
        item
    }

    fn with_note(mut item: PlanItem, note: ItemNote) -> PlanItem {
        item.notes.push(note);
        item
    }

    fn bundled(mut item: PlanItem) -> PlanItem {
        item.provenance = Provenance::Bundled;
        item.origin = FileOrigin::Override;
        item
    }

    fn plan(items: Vec<PlanItem>) -> Plan {
        let target = version("v2", Some("2026-02-01T00:00:00.000Z"));
        Plan {
            from: Some(version("v1", Some("2026-01-01T00:00:00.000Z"))),
            target: target.clone(),
            target_key: VersionKey::Platform {
                version_id: "v2".into(),
                pack_sha512: "ab".repeat(64),
            },
            line_change: LineChange::Same,
            items,
            unchanged: 7,
            tracked_before: 10,
            download_bytes: 0,
            ledger_after: SyncState {
                format: SYNC_STATE_FORMAT,
                established: Lenient::Known(Established::Import),
                established_at: 1,
                pack: PackRecord {
                    platform: Some(Platform::Modrinth),
                    project_id: Some("pack".into()),
                    version: Some(target),
                    sha512: Some("ab".repeat(64)),
                    size: Some(100),
                    hash_source: Lenient::Known(HashSource::Computed),
                    minecraft: "1.21.1".into(),
                    loader: Some(fabric("0.16.0")),
                    extra: Default::default(),
                },
                files: Vec::new(),
                extra: Default::default(),
            },
            backfill: None,
        }
    }

    fn modified(version_id: &str) -> ModifiedVersion {
        ModifiedVersion {
            version_id: version_id.into(),
            recorded_sha512: "aa".repeat(64),
            seen_sha512: "bb".repeat(64),
            seen_at: 5,
            extra: Default::default(),
        }
    }

    fn removals(count: usize) -> Vec<PlanItem> {
        (0..count)
            .map(|n| {
                let action = if n % 2 == 0 {
                    Action::Remove
                } else {
                    Action::Unlink
                };
                item(&format!("config/gone-{n}.json"), action)
            })
            .collect()
    }

    fn keys(reasons: &[ConfirmReason]) -> Vec<String> {
        reasons.iter().map(ConfirmReason::key).collect()
    }

    #[test]
    fn mass_delete_needs_more_than_half_of_the_tracked_files() {
        let mut half = plan(removals(2));
        half.tracked_before = 4;
        assert_eq!(reasons(&half, &[]), vec![]);

        // 删除与移出账本一起算。
        let mut over = plan(removals(3));
        over.tracked_before = 4;
        assert_eq!(
            reasons(&over, &[]),
            vec![ConfirmReason::MassDelete {
                removed: 3,
                tracked: 4
            }]
        );

        let mut nothing_tracked = plan(removals(1));
        nothing_tracked.tracked_before = 0;
        assert_eq!(reasons(&nothing_tracked, &[]), vec![]);
    }

    #[test]
    fn large_download_is_strictly_above_one_gibibyte() {
        let mut at = plan(Vec::new());
        at.download_bytes = LARGE_DOWNLOAD_BYTES;
        assert_eq!(reasons(&at, &[]), vec![]);

        let mut above = plan(Vec::new());
        above.download_bytes = LARGE_DOWNLOAD_BYTES + 1;
        assert_eq!(
            reasons(&above, &[]),
            vec![ConfirmReason::LargeDownload {
                bytes: (1 << 30) + 1
            }]
        );
    }

    #[test]
    fn each_gated_item_asks_once_and_unplaced_files_do_not_ask() {
        let p = plan(vec![
            with_note(
                bundled(item("Mods/Extra.jar", Action::Add)),
                ItemNote::Gate(GateRule::ModsDir),
            ),
            with_note(
                bundled(item(
                    "config/blob.dat",
                    Action::Replace {
                        stash: StashClass::Pack,
                    },
                )),
                ItemNote::Gate(GateRule::BinaryHeader),
            ),
            with_note(
                bundled(item("tools/run.exe", Action::Skip)),
                ItemNote::NotPlaced(GateRule::ExecutableExt),
            ),
            item("mods/plain.jar", Action::Add),
        ]);
        let found = reasons(&p, &[]);
        assert_eq!(
            found,
            vec![
                ConfirmReason::Content {
                    path: "Mods/Extra.jar".into(),
                    rule: GateRule::ModsDir,
                },
                ConfirmReason::Content {
                    path: "config/blob.dat".into(),
                    rule: GateRule::BinaryHeader,
                },
            ]
        );
        assert_eq!(
            keys(&found),
            vec!["content:mods/extra.jar", "content:config/blob.dat"]
        );
    }

    #[test]
    fn only_a_new_line_asks_about_the_line() {
        let from = PackLine {
            minecraft: "1.20.1".into(),
            loader: Some(PackLoaderKind::Forge),
        };
        let to = PackLine {
            minecraft: "1.21.1".into(),
            loader: Some(PackLoaderKind::Fabric),
        };

        let mut loader_only = plan(Vec::new());
        loader_only.line_change = LineChange::LoaderVersion {
            from: "0.15.11".into(),
            to: "0.16.0".into(),
        };
        assert_eq!(reasons(&loader_only, &[]), vec![]);

        let mut switched = plan(Vec::new());
        switched.line_change = LineChange::Line {
            from: from.clone(),
            to: to.clone(),
            loader_from: Some("47.2.0".into()),
            loader_to: Some("0.16.0".into()),
        };
        assert_eq!(
            reasons(&switched, &[]),
            vec![ConfirmReason::LineChange { from, to }]
        );
    }

    #[test]
    fn downgrade_needs_both_publish_times_and_an_earlier_target() {
        let items = vec![
            with_note(
                with_project(
                    item(
                        "mods/sodium.jar",
                        Action::Replace {
                            stash: StashClass::Pack,
                        },
                    ),
                    "AANobbMI",
                ),
                ItemNote::Older,
            ),
            {
                let mut titled = with_note(
                    item(
                        "mods/lithium.jar",
                        Action::Replace {
                            stash: StashClass::Pack,
                        },
                    ),
                    ItemNote::Older,
                );
                titled.title = Some("Lithium".into());
                titled
            },
            // 资源包变旧不算 Mod 变旧。
            with_note(
                item(
                    "resourcepacks/pack.zip",
                    Action::Replace {
                        stash: StashClass::Pack,
                    },
                ),
                ItemNote::Older,
            ),
            item(
                "mods/newer.jar",
                Action::Replace {
                    stash: StashClass::Pack,
                },
            ),
        ];

        let mut earlier = plan(items.clone());
        earlier.target.published_at = Some("2025-12-31T23:59:59.000Z".into());
        assert_eq!(
            reasons(&earlier, &[]),
            vec![ConfirmReason::Downgrade {
                older_mods: vec!["sodium.jar".into(), "Lithium".into()],
            }]
        );

        let mut same_time = plan(items.clone());
        same_time.target.published_at = Some("2026-01-01T00:00:00.000Z".into());
        assert_eq!(reasons(&same_time, &[]), vec![]);

        let mut unknown_current = plan(items.clone());
        unknown_current.target.published_at = Some("2025-01-01T00:00:00.000Z".into());
        unknown_current.from = Some(version("v1", None));
        assert_eq!(reasons(&unknown_current, &[]), vec![]);

        let mut no_current = plan(items.clone());
        no_current.target.published_at = Some("2025-01-01T00:00:00.000Z".into());
        no_current.from = None;
        assert_eq!(reasons(&no_current, &[]), vec![]);

        let mut unknown_target = plan(items);
        unknown_target.target.published_at = None;
        assert_eq!(reasons(&unknown_target, &[]), vec![]);
    }

    #[test]
    fn modified_after_publish_matches_only_the_target_version() {
        let p = plan(Vec::new());
        assert_eq!(reasons(&p, &[modified("v1"), modified("v3")]), vec![]);
        assert_eq!(
            reasons(&p, &[modified("v1"), modified("v2")]),
            vec![ConfirmReason::ModifiedAfterPublish {
                version_id: "v2".into()
            }]
        );
    }

    #[test]
    fn reasons_come_in_a_fixed_order() {
        let mut items = removals(6);
        items.push(with_note(
            item("mods/x.jar", Action::Add),
            ItemNote::Gate(GateRule::ModsDir),
        ));
        let mut p = plan(items);
        p.download_bytes = LARGE_DOWNLOAD_BYTES * 2;
        p.line_change = LineChange::Line {
            from: PackLine {
                minecraft: "1.20.1".into(),
                loader: None,
            },
            to: PackLine {
                minecraft: "1.21.1".into(),
                loader: None,
            },
            loader_from: None,
            loader_to: None,
        };
        p.target.published_at = Some("2025-01-01T00:00:00.000Z".into());
        assert_eq!(
            keys(&reasons(&p, &[modified("v2")])),
            vec![
                "content:mods/x.jar",
                "mass_delete",
                "large_download",
                "line_change",
                "downgrade",
                "modified_after_publish",
            ]
        );
    }

    fn digest_items() -> Vec<PlanItem> {
        vec![
            item(
                "config/a.json",
                Action::Replace {
                    stash: StashClass::Pack,
                },
            ),
            item("mods/a.jar", Action::Add),
            item("mods/b.jar", Action::Remove),
            item("options.txt", Action::Adopt),
        ]
    }

    fn choices(restore: &[&str], keep: &[&str], adopt: &[&str]) -> PlanChoices {
        let own = |paths: &[&str]| paths.iter().map(|path| (*path).to_owned()).collect();
        PlanChoices {
            restore_missing: own(restore),
            keep_missing: own(keep),
            adopt_pack: own(adopt),
        }
    }

    #[test]
    fn digest_is_lowercase_sha256_hex() {
        let value = digest(&plan(digest_items()), &PlanChoices::default());
        assert_eq!(value.len(), 64);
        assert!(
            value
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
            "{value}"
        );
    }

    #[test]
    fn digest_ignores_the_order_of_items_and_of_choices() {
        let ordered = plan(digest_items());
        let mut shuffled_items = digest_items();
        shuffled_items.reverse();
        shuffled_items.swap(0, 2);
        let shuffled = plan(shuffled_items);
        let choice = choices(
            &["mods/c.jar", "mods/a.jar"],
            &["config/z.json", "config/b.json"],
            &[],
        );
        let reordered = choices(
            &["mods/a.jar", "mods/c.jar"],
            &["config/b.json", "config/z.json"],
            &[],
        );
        assert_eq!(digest(&ordered, &choice), digest(&shuffled, &reordered));
    }

    #[test]
    fn digest_ignores_notes() {
        let plain = plan(digest_items());
        let mut noted_items = digest_items();
        noted_items[1].notes.push(ItemNote::Gate(GateRule::ModsDir));
        noted_items[2].notes.push(ItemNote::PlayerModified);
        noted_items[1].title = Some("A".into());
        let noted = plan(noted_items);
        let none = PlanChoices::default();
        assert_eq!(digest(&plain, &none), digest(&noted, &none));
    }

    #[test]
    fn digest_changes_with_any_choice() {
        let p = plan(digest_items());
        let base = choices(&["mods/c.jar"], &["mods/d.jar"], &[]);
        let base_digest = digest(&p, &base);
        for changed in [
            choices(&["mods/c.jar", "mods/e.jar"], &["mods/d.jar"], &[]),
            choices(&["mods/c.jar"], &[], &[]),
            // 同一路径从「补回」挪到「保持不要」。
            choices(&[], &["mods/d.jar", "mods/c.jar"], &[]),
            choices(&["mods/c.jar"], &["mods/d.jar"], &["config/a.json"]),
        ] {
            assert_ne!(digest(&p, &changed), base_digest, "{changed:?}");
        }
    }

    #[test]
    fn digest_changes_with_what_lands_on_disk() {
        let none = PlanChoices::default();
        let base = digest(&plan(digest_items()), &none);

        let edits: [fn(&mut Plan); 8] = [
            |p| {
                p.items[0].action = Action::Replace {
                    stash: StashClass::Player,
                }
            },
            |p| p.items[1].action = Action::Skip,
            |p| p.items[1].as_disabled = true,
            |p| p.items[1].expect = Some(Checksum::sha1(&"2".repeat(40))),
            |p| p.items.push(item("mods/c.jar", Action::Add)),
            |p| {
                p.target_key = VersionKey::Platform {
                    version_id: "v2".into(),
                    pack_sha512: "cd".repeat(64),
                }
            },
            |p| {
                p.target_key = VersionKey::Platform {
                    version_id: "v3".into(),
                    pack_sha512: "ab".repeat(64),
                }
            },
            |p| {
                p.line_change = LineChange::LoaderVersion {
                    from: "0.15.11".into(),
                    to: "0.16.0".into(),
                }
            },
        ];
        for (n, edit) in edits.iter().enumerate() {
            let mut changed = plan(digest_items());
            edit(&mut changed);
            assert_ne!(digest(&changed, &none), base, "edit {n}");
        }
    }

    #[test]
    fn unconfirmed_lists_the_reason_keys_missing_from_the_confirmation() {
        let found = vec![
            ConfirmReason::Content {
                path: "Mods/X.jar".into(),
                rule: GateRule::ModsDir,
            },
            ConfirmReason::MassDelete {
                removed: 3,
                tracked: 4,
            },
            ConfirmReason::ModifiedAfterPublish {
                version_id: "v2".into(),
            },
        ];
        let all: Vec<String> = keys(&found);
        assert_eq!(unconfirmed(&found, &all), Vec::<String>::new());
        // 多确认了不存在的理由不碍事。
        let mut superset = all.clone();
        superset.push("line_change".into());
        assert_eq!(unconfirmed(&found, &superset), Vec::<String>::new());
        assert_eq!(
            unconfirmed(&found, &["mass_delete".into()]),
            vec!["content:mods/x.jar", "modified_after_publish"]
        );
        assert_eq!(unconfirmed(&found, &[]), all);
        assert_eq!(unconfirmed(&[], &[]), Vec::<String>::new());
    }

    fn paths(list: &[PlanMod]) -> Vec<&str> {
        list.iter().map(|entry| entry.path.as_str()).collect()
    }

    fn summary_plan() -> Plan {
        let replace_pack = Action::Replace {
            stash: StashClass::Pack,
        };
        let replace_player = Action::Replace {
            stash: StashClass::Player,
        };
        let mut items = vec![
            with_project(item("mods/new.jar", Action::Add), "P-new"),
            // 作者把 a-1 换成 a-2：配成一条更新。
            with_project(item("mods/a-1.jar", Action::Remove), "P-a"),
            with_project(item("mods/a-2.jar", Action::Add), "P-a"),
            // 旧文件被玩家改过、移出账本，同样与新文件配对。
            with_project(
                with_note(
                    item("mods/x-1.jar", Action::Unlink),
                    ItemNote::PlayerModified,
                ),
                "P-x",
            ),
            with_project(item("mods/x-2.jar", Action::Add), "P-x"),
            with_project(item("mods/b.jar", replace_pack), "P-b"),
            with_note(item("mods/c.jar", replace_player), ItemNote::PlayerModified),
            with_project(item("mods/gone.jar", Action::Remove), "P-gone"),
            with_project(
                with_note(
                    item("mods/kept.jar", Action::Unlink),
                    ItemNote::PlayerModified,
                ),
                "P-kept",
            ),
            with_note(item("mods/old.jar", replace_pack), ItemNote::Older),
            bundled(item("mods/bundled.jar", Action::Add)),
            bundled(item("mods/sub/lib.jar", Action::Add)),
            with_note(item("mods/dis.jar", Action::Keep), ItemNote::DisabledKept),
            with_note(
                item("mods/ren.jar", Action::Add),
                ItemNote::DisabledMaybeReenabled,
            ),
            bundled(item("config/a.json", replace_pack)),
            bundled(with_note(
                item("config/mine.json", replace_player),
                ItemNote::PlayerModified,
            )),
            bundled(with_note(
                item("config/soft.json", Action::Keep),
                ItemNote::SoftKept,
            )),
            bundled(item("config/removed.json", Action::Remove)),
            bundled(item("kubejs/server_scripts/a.js", Action::Add)),
            bundled(item("kubejs/startup_scripts/b.js", replace_pack)),
            bundled(item("kubejs/old.js", Action::Remove)),
            item("resourcepacks/rp.zip", Action::Add),
            bundled(with_note(
                item("tools/run.exe", Action::Skip),
                ItemNote::NotPlaced(GateRule::ExecutableExt),
            )),
            bundled(item("options.txt", Action::Adopt)),
        ];
        items.sort_by(|a, b| a.key.cmp(&b.key));
        plan(items)
    }

    #[test]
    fn summary_counts_every_action_and_lists_mods_by_kind() {
        let disk = DiskSnapshot {
            files: Default::default(),
            extra_mods: 3,
        };
        let summary = summarize(&summary_plan(), &disk, true);

        assert_eq!(
            summary.counts,
            PlanCounts {
                add: 8,
                update: 6,
                remove: 4,
                unlink: 2,
                adopt: 1,
                keep: 2,
                unchanged: 7,
            }
        );
        assert_eq!(
            paths(&summary.added),
            vec!["mods/bundled.jar", "mods/new.jar", "mods/ren.jar"]
        );
        assert_eq!(
            paths(&summary.updated),
            vec![
                "mods/a-2.jar",
                "mods/b.jar",
                "mods/c.jar",
                "mods/old.jar",
                "mods/x-2.jar"
            ]
        );
        assert_eq!(
            paths(&summary.removed),
            vec!["mods/gone.jar", "mods/kept.jar"]
        );
        assert_eq!(paths(&summary.older), vec!["mods/old.jar"]);
        assert_eq!(
            summary.added[0],
            PlanMod {
                path: "mods/bundled.jar".into(),
                file_name: "bundled.jar".into(),
                project_id: None,
                title: None,
                provenance: Provenance::Bundled,
            }
        );
        assert_eq!(summary.removed[0].project_id.as_deref(), Some("P-gone"));
    }

    #[test]
    fn summary_lists_bundled_files_scripts_and_kept_files_separately() {
        let summary = summarize(&summary_plan(), &DiskSnapshot::default(), false);

        // 平台上的资源包、整合包自带的 Mod 与脚本都不在这里；mods/ 下更深一层的 jar 不是 Mod，在这里。
        assert_eq!(
            summary.bundled_changed,
            vec!["config/a.json", "config/mine.json", "mods/sub/lib.jar"]
        );
        assert_eq!(summary.scripts_changed, 2);
        assert_eq!(
            summary.player_replaced,
            vec!["config/mine.json", "mods/c.jar"]
        );
        assert_eq!(summary.soft_kept, vec!["config/soft.json"]);
        assert_eq!(summary.not_placed, vec!["tools/run.exe"]);
        assert_eq!(summary.disabled_kept, 1);
        assert_eq!(summary.disabled_maybe_reenabled, vec!["mods/ren.jar"]);
        assert_eq!(summary.extra_mods, 0);
        assert!(!summary.recently_delisted);
    }

    #[test]
    fn a_leaving_mod_without_a_project_is_not_paired() {
        let p = plan(vec![
            item("mods/a-1.jar", Action::Remove),
            item("mods/a-2.jar", Action::Add),
            with_project(item("mods/b-1.jar", Action::Remove), "P-b"),
            with_project(item("mods/c-2.jar", Action::Add), "P-c"),
        ]);
        let summary = summarize(&p, &DiskSnapshot::default(), false);
        assert_eq!(paths(&summary.added), vec!["mods/a-2.jar", "mods/c-2.jar"]);
        assert_eq!(
            paths(&summary.removed),
            vec!["mods/a-1.jar", "mods/b-1.jar"]
        );
        assert!(summary.updated.is_empty());
    }

    #[test]
    fn history_entry_carries_the_summary_and_both_ends_of_a_loader_bump() {
        let mut p = summary_plan();
        p.line_change = LineChange::LoaderVersion {
            from: "0.15.11".into(),
            to: "0.16.0".into(),
        };
        let summary = summarize(&p, &DiskSnapshot::default(), false);
        let entry = history_entry("h-1", 42, HistoryKind::Update, &p, &summary);

        assert_eq!(entry.id, "h-1");
        assert_eq!(entry.at, 42);
        assert_eq!(entry.kind, Lenient::Known(HistoryKind::Update));
        assert_eq!(
            entry.from,
            Some(version("v1", Some("2026-01-01T00:00:00.000Z")))
        );
        assert_eq!(entry.to, version("v2", Some("2026-02-01T00:00:00.000Z")));
        assert_eq!(entry.minecraft_from.as_deref(), Some("1.21.1"));
        assert_eq!(entry.minecraft_to.as_deref(), Some("1.21.1"));
        assert_eq!(entry.loader_from, Some(fabric("0.15.11")));
        assert_eq!(entry.loader_to, Some(fabric("0.16.0")));
        assert_eq!(
            entry
                .added
                .iter()
                .map(|m| m.path.as_str())
                .collect::<Vec<_>>(),
            paths(&summary.added)
        );
        assert_eq!(
            entry
                .updated
                .iter()
                .map(|m| m.path.as_str())
                .collect::<Vec<_>>(),
            paths(&summary.updated)
        );
        assert_eq!(
            entry.removed[0],
            HistoryMod {
                path: "mods/gone.jar".into(),
                project_id: Some("P-gone".into()),
                title: None,
                provenance: Lenient::Known(Provenance::Platform),
                extra: Default::default(),
            }
        );
        assert_eq!(entry.bundled_changed, summary.bundled_changed);
        assert_eq!(entry.scripts_changed, 2);
        assert_eq!(
            entry.player_backed_up,
            vec!["config/mine.json", "mods/c.jar"]
        );
        assert_eq!(entry.soft_kept, vec!["config/soft.json"]);
        assert_eq!(entry.not_placed, vec!["tools/run.exe"]);
        assert_eq!(entry.disabled_maybe_reenabled, vec!["mods/ren.jar"]);
        assert!(entry.unlinked.is_empty());
        assert!(entry.backup_ids.is_empty());
        assert!(entry.extra.is_empty());
    }

    #[test]
    fn history_entry_records_both_lines_when_switching() {
        let mut p = plan(Vec::new());
        p.line_change = LineChange::Line {
            from: PackLine {
                minecraft: "1.20.1".into(),
                loader: Some(PackLoaderKind::Forge),
            },
            to: PackLine {
                minecraft: "1.21.1".into(),
                loader: Some(PackLoaderKind::Fabric),
            },
            loader_from: Some("47.2.0".into()),
            loader_to: Some("0.16.0".into()),
        };
        let summary = summarize(&p, &DiskSnapshot::default(), false);
        let entry = history_entry("h-2", 1, HistoryKind::Update, &p, &summary);
        assert_eq!(entry.minecraft_from.as_deref(), Some("1.20.1"));
        assert_eq!(entry.minecraft_to.as_deref(), Some("1.21.1"));
        assert_eq!(
            entry.loader_from,
            Some(PackLoader {
                kind: PackLoaderKind::Forge,
                version: "47.2.0".into(),
            })
        );
        assert_eq!(entry.loader_to, Some(fabric("0.16.0")));

        // 同一条线：两端相同。
        let same = plan(Vec::new());
        let entry = history_entry("h-3", 1, HistoryKind::Update, &same, &summary);
        assert_eq!(entry.minecraft_from, entry.minecraft_to);
        assert_eq!(entry.loader_from, Some(fabric("0.16.0")));
        assert_eq!(entry.loader_to, Some(fabric("0.16.0")));
    }
}
