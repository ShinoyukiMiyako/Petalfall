//! 计划：逐个落点合并期望状态、账本与盘上快照，按策略定下每个文件的动作与要在摘要里提的事。
//!
//! 三方按落点比较键（[`PathKey`]）对齐：期望 D（目标版本里的文件）、账本 L（当前版本里属于整合包的文件）、
//! 盘上 K。比较只用三种口径：
//! - 「K 等于 D」：K 与 D 落地后应有的样子比校验值与大小（改写集合里取改写之后的）；
//! - 「K 改过」：K 与 L 的 `written`、`size` 比；
//! - 「D 变了」：D 与 L 的 `pack`、`pack_size` 比。
//!
//! 这三样加上按目录的策略定下每个落点落在哪一格（[`Cell`]）。平台归属与内容核对在这之后才起作用：决定要不要
//! 先问玩家、其余路径里的可执行类文件放不放、新文件沿不沿用旧文件的停用名，不改变一个文件换不换。

use std::collections::{HashMap, HashSet};

use petalfall_install::GameLayout;

use super::error::SyncError;
use super::hash::Checksum;
use super::loader::line_change;
use super::model::{
    Action, Attribution, AttributionRequest, AttributionSide, Attributions, BackfillReport,
    DesiredFile, DesiredState, DiskFile, DiskSnapshot, FileFetch, ItemNote, LineChange, PathKey,
    Plan, PlanChoices, PlanItem, Rewrite, StashClass, VersionRef,
};
use super::policy::{self, FilePolicy, GateRule};
use super::store::{
    FileOrigin, HashSource, LedgerFile, Lenient, PackRecord, Provenance, SYNC_STATE_FORMAT,
    SyncState,
};
use crate::error::Result;

/// Modrinth 分发平台文件的主机。
const PLATFORM_CDN_HOST: &str = "cdn.modrinth.com";

pub struct PlanInput<'a> {
    pub instance_name: &'a str,
    pub layout: &'a GameLayout,
    pub desired: &'a DesiredState,
    pub from: Option<&'a VersionRef>,
    pub ledger: &'a SyncState,
    pub disk: &'a DiskSnapshot,
    pub attributions: &'a Attributions,
    /// probe 判出的规则 2、3 命中。
    pub content_gates: &'a HashMap<PathKey, GateRule>,
    pub choices: &'a PlanChoices,
    pub backfill: Option<BackfillReport>,
}

/// 要向平台反查归属的文件：可能放入或换掉的远程 D（定门槛与降级要看），以及可能换掉、删掉或移出账本的 L
/// （降级比较、同一个 Mod 换了文件名时的配对与停用延续要看）。
///
/// 这时还不知道玩家的选择，按放得最宽的算：玩家改过、整合包也有新版的 soft 文件一并列上，玩家选「改用整合包的」
/// 时它要换。多列几个只是同一次批量请求里多几个哈希。
pub fn attribution_requests(
    desired: &DesiredState,
    ledger: &SyncState,
    disk: &DiskSnapshot,
) -> Vec<AttributionRequest> {
    let index = ledger.index();
    let mut requests = Vec::new();
    for file in &desired.files {
        let tracked = index.get(&file.key).copied();
        let cell = widest_cell(file, tracked, disk.files.get(&file.key));
        if !cell.places() {
            continue;
        }
        if let (FileFetch::Remote { .. }, Some(sha512)) = (&file.fetch, &file.sha512) {
            requests.push(AttributionRequest {
                key: file.key.clone(),
                side: AttributionSide::Desired,
                sha512: sha512.clone(),
                on_platform_cdn: on_platform_cdn(file),
            });
        }
        if let (Some(tracked), Cell::PlayerReplace | Cell::PackReplace) = (tracked, cell) {
            requests.extend(ledger_request(&file.key, tracked));
        }
    }
    for (key, tracked, _) in retired_files(desired, &index, disk) {
        requests.extend(ledger_request(&key, tracked));
    }
    requests
}

/// CurseForge 侧待补全平台归属的文件：期望侧来自清单中的平台文件，账本侧来自将被替换或移出的已记录工程与文件号。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct CurseForgeAttributionTargets {
    pub desired: Vec<(PathKey, u32, u32)>,
    pub ledger: Vec<(PathKey, u32, u32)>,
}

/// 收集 CurseForge 计划阶段需要补全工程标题与发布时刻的期望文件与账本文件。
pub fn curseforge_attribution_targets(
    desired: &DesiredState,
    ledger: &SyncState,
    disk: &DiskSnapshot,
) -> CurseForgeAttributionTargets {
    let index = ledger.index();
    let mut targets = CurseForgeAttributionTargets::default();
    for file in &desired.files {
        let tracked = index.get(&file.key).copied();
        let cell = widest_cell(file, tracked, disk.files.get(&file.key));
        if !cell.places() {
            continue;
        }
        if let FileFetch::CurseForge {
            project_id,
            file_id,
            ..
        } = &file.fetch
        {
            targets
                .desired
                .push((file.key.clone(), *project_id, *file_id));
        }
        if let (Some(tracked), Cell::PlayerReplace | Cell::PackReplace) = (tracked, cell)
            && let Some((project_id, file_id)) = curseforge_ledger_ids(tracked)
        {
            targets.ledger.push((file.key.clone(), project_id, file_id));
        }
    }
    for (key, tracked, _) in retired_files(desired, &index, disk) {
        if let Some((project_id, file_id)) = curseforge_ledger_ids(tracked) {
            targets.ledger.push((key, project_id, file_id));
        }
    }
    targets
}

fn curseforge_ledger_ids(tracked: &LedgerFile) -> Option<(u32, u32)> {
    if tracked.provenance == Lenient::Known(Provenance::Bundled) {
        return None;
    }
    let project_id = tracked.project_id.as_deref()?.parse().ok()?;
    let file_id = tracked.version_id.as_deref()?.parse().ok()?;
    Some((project_id, file_id))
}

/// 要读内容判规则 2、3 的文件：可能放入或换掉、又不是平台文件的 D 里，只看路径判不出（`path_gate` 没命中）、
/// 要读文件头或资源包目录的。与 [`attribution_requests`] 一样按放得最宽的算，按比较键排序。
pub fn content_fact_requests(
    desired: &DesiredState,
    ledger: &SyncState,
    disk: &DiskSnapshot,
    attributions: &Attributions,
) -> Vec<PathKey> {
    let index = ledger.index();
    desired
        .files
        .iter()
        .filter(|file| {
            let path = file.path.as_str();
            !matches!(file.fetch, FileFetch::Guarded { .. })
                && widest_cell(
                    file,
                    index.get(&file.key).copied(),
                    disk.files.get(&file.key),
                )
                .places()
                && platform_attribution(file, attributions).is_none()
                && policy::path_gate(path).is_none()
                && (policy::needs_header(path) || policy::needs_nested(path))
        })
        .map(|file| file.key.clone())
        .collect()
}

/// 版本线的变化按账本的包记录（当前对齐到的那一版，补账得出的也是）与目标比。
pub fn plan(input: PlanInput<'_>) -> Result<Plan> {
    let change = line_change(&input.ledger.pack, input.desired);
    merge(input, change)
}

/// 一个落点按 D、L、K 与策略落在哪一格。归属与内容核对之前就定下，之后只会把其余路径里的放入改成不放。
#[derive(Debug, Clone, Copy)]
enum Cell<'a> {
    /// 盘上没有，放入。`missing` 为真时账本里本来有，是玩家删掉的。
    Add { missing: bool },
    /// 不在账本、盘上同名同内容：只记账。
    Adopt { on_disk: &'a DiskFile },
    /// 其余路径里盘上已有的文件：不动，不入账。
    KeepUntracked,
    /// 受管文件被玩家改过（或账本外的同名文件与整合包不同）：玩家的进玩家备份，换回整合包的。
    PlayerReplace,
    /// 账本外、盘上已有与整合包不同的文件：留着，以整合包的样子作基线入账。`soft` 为真时提「整合包有新版」。
    Baseline { soft: bool },
    /// 补账时选了保持不要：不补回。
    KeptAway { tracked: &'a LedgerFile },
    /// 没改过，整合包换了新的：旧的进整合包备份。
    PackReplace,
    /// 不动；账本里整合包那一侧的值换成目标版本的。
    Carry {
        tracked: &'a LedgerFile,
        on_disk: &'a DiskFile,
    },
    /// 玩家改过的 soft 文件，整合包有新版：留着玩家的，提一句。
    SoftKept {
        tracked: &'a LedgerFile,
        on_disk: &'a DiskFile,
    },
    /// 改写之后不该有的文件（去掉默认语言后空了的 options.txt）：不放、不入账。
    Withhold,
}

impl Cell<'_> {
    /// 这一格会把整合包的文件放进实例（放入或换掉）。
    fn places(self) -> bool {
        matches!(
            self,
            Cell::Add { .. } | Cell::PlayerReplace | Cell::PackReplace
        )
    }
}

/// 期望状态里有的落点落在哪一格。
fn desired_cell<'a>(
    file: &DesiredFile,
    tracked: Option<&'a LedgerFile>,
    on_disk: Option<&'a DiskFile>,
    adopt_pack: bool,
    kept_away: bool,
) -> Cell<'a> {
    use FilePolicy::{Managed, Other, Seed, Soft};
    if matches!(file.rewrite, Some(Rewrite::Removed)) {
        return Cell::Withhold;
    }
    match (tracked, on_disk) {
        (None, None) => Cell::Add { missing: false },
        (None, Some(on_disk)) => {
            let (checksum, size) = landing(file);
            let same = on_disk.checksum == *checksum && on_disk.size == size;
            match file.policy {
                Other => Cell::KeepUntracked,
                _ if same => Cell::Adopt { on_disk },
                Managed => Cell::PlayerReplace,
                Soft if adopt_pack => Cell::PlayerReplace,
                Soft => Cell::Baseline { soft: true },
                Seed => Cell::Baseline { soft: false },
            }
        }
        (Some(tracked), None) if kept_away => Cell::KeptAway { tracked },
        (Some(_), None) => Cell::Add { missing: true },
        (Some(tracked), Some(on_disk)) => {
            let modified = player_modified(tracked, on_disk);
            let changed = file.pack != tracked.pack || file.size != tracked.pack_size;
            match (file.policy, modified, changed) {
                (Managed | Soft, false, true) => Cell::PackReplace,
                (Managed, true, _) => Cell::PlayerReplace,
                (Soft, true, true) if adopt_pack => Cell::PlayerReplace,
                (Soft, true, true) => Cell::SoftKept { tracked, on_disk },
                _ => Cell::Carry { tracked, on_disk },
            }
        }
    }
}

/// 不知道玩家选择时放得最宽的那一格：soft 文件按选了「改用整合包的」算；「保持不要」只会让文件少放，不算。
fn widest_cell<'a>(
    file: &DesiredFile,
    tracked: Option<&'a LedgerFile>,
    on_disk: Option<&'a DiskFile>,
) -> Cell<'a> {
    let kept_away = tracked.is_some_and(|tracked| tracked.kept_away);
    desired_cell(file, tracked, on_disk, true, kept_away)
}

/// D 落地后应有的校验值与大小：改写集合里改过的取改写之后的，其余取整合包声明的。
pub(super) fn landing(file: &DesiredFile) -> (&Checksum, u64) {
    match &file.rewrite {
        Some(Rewrite::Changed { checksum, size }) => (checksum, *size),
        _ => (&file.pack, file.size),
    }
}

fn player_modified(tracked: &LedgerFile, on_disk: &DiskFile) -> bool {
    on_disk.checksum != tracked.written || on_disk.size != tracked.size
}

/// 账本文件判定时用的策略，见 [`LedgerFile::effective_policy`]：旧版本记成其余路径、现行规则已收进受管的文件，
/// 整合包删掉它时照受管删。
fn tracked_policy(tracked: &LedgerFile) -> FilePolicy {
    tracked.effective_policy()
}

/// 清单里给的下载地址全在平台主机上。下载时按顺序换地址，清单作者把任何一个指到别处，就算按哈希反查得到，
/// 也按整合包自带的文件看待。CurseForge 清单里的远程文件直接由平台工程号与文件号解析而来，不包含第三方任意地址。
fn on_platform_cdn(file: &DesiredFile) -> bool {
    match &file.fetch {
        FileFetch::Remote { urls } => {
            !urls.is_empty()
                && urls.iter().all(|url| {
                    reqwest::Url::parse(url).is_ok_and(|url| {
                        url.scheme() == "https" && url.host_str() == Some(PLATFORM_CDN_HOST)
                    })
                })
        }
        FileFetch::CurseForge { .. } => true,
        FileFetch::Guarded {
            platform_verified, ..
        } => *platform_verified,
        FileFetch::PackEntry(_) => false,
    }
}

/// 平台文件的归属：地址在平台主机上，且反查得到。
fn platform_attribution<'a>(
    file: &DesiredFile,
    attributions: &'a Attributions,
) -> Option<&'a Attribution> {
    attributions
        .desired
        .get(&file.key)
        .filter(|_| on_platform_cdn(file))
}

/// 账本一侧的反查。账本不记下载地址；已经判过是整合包自带的不再当平台文件问。
fn ledger_request(key: &PathKey, tracked: &LedgerFile) -> Option<AttributionRequest> {
    tracked.sha512.as_ref().map(|sha512| AttributionRequest {
        key: key.clone(),
        side: AttributionSide::Ledger,
        sha512: sha512.clone(),
        on_platform_cdn: tracked.provenance != Lenient::Known(Provenance::Bundled),
    })
}

/// 新版没有、盘上还在的账本文件（要删或移出账本的），按比较键排序。新版没有、盘上也没有的直接移出账本，不列。
fn retired_files<'a>(
    desired: &DesiredState,
    index: &HashMap<PathKey, &'a LedgerFile>,
    disk: &'a DiskSnapshot,
) -> Vec<(PathKey, &'a LedgerFile, &'a DiskFile)> {
    let wanted: HashSet<&PathKey> = desired.files.iter().map(|file| &file.key).collect();
    let mut retired: Vec<_> = index
        .iter()
        .filter(|(key, _)| !wanted.contains(key))
        .filter_map(|(key, tracked)| {
            disk.files
                .get(key)
                .map(|on_disk| (key.clone(), *tracked, on_disk))
        })
        .collect();
    retired.sort_by(|a, b| a.0.cmp(&b.0));
    retired
}

fn merge(input: PlanInput<'_>, line_change: LineChange) -> Result<Plan> {
    let PlanInput {
        instance_name,
        layout,
        desired,
        from,
        ledger,
        disk,
        attributions,
        content_gates,
        choices,
        backfill,
    } = input;
    // 整次拒收而不是跳过：作者往这些位置放文件，这一版本身就不该就地装。
    if let Some(file) = desired
        .files
        .iter()
        .find(|file| policy::protected(layout, instance_name, &file.path))
    {
        return Err(SyncError::ProtectedPath {
            path: file.path.as_str().to_owned(),
        }
        .into());
    }
    let index = ledger.index();
    let keep_missing = keys_of(&choices.keep_missing);
    let adopt_pack = keys_of(&choices.adopt_pack);
    let facts = Facts {
        attributions,
        content_gates,
        target: &desired.version.version_id,
    };

    let retired: Vec<PlanItem> = retired_files(desired, &index, disk)
        .into_iter()
        .map(|(key, tracked, on_disk)| retired_item(key, tracked, on_disk, attributions))
        .collect();

    let mut items = Vec::new();
    let mut files = Vec::new();
    let mut unchanged = 0;
    let mut download_bytes = 0;
    for file in &desired.files {
        let tracked = index.get(&file.key).copied();
        let on_disk = disk.files.get(&file.key);
        let kept_away =
            tracked.is_some_and(|tracked| tracked.kept_away) || keep_missing.contains(&file.key);
        let cell = desired_cell(
            file,
            tracked,
            on_disk,
            adopt_pack.contains(&file.key),
            kept_away,
        );
        let settled = settle(file, tracked, on_disk, cell, &facts);
        download_bytes += settled.download;
        match settled.item {
            Some(item) => items.push(item),
            None => unchanged += 1,
        }
        files.extend(settled.record);
    }

    carry_disabled(&mut items, &retired);
    mark_older(&mut items, &retired, attributions);
    items.extend(retired);
    items.sort_by(|a, b| a.key.cmp(&b.key));
    files.sort_by_cached_key(|file| PathKey::of(&file.path));

    let pack = PackRecord {
        platform: desired.binding.as_ref().map(|binding| binding.platform),
        project_id: desired
            .binding
            .as_ref()
            .map(|binding| binding.project_id.clone()),
        version: Some(desired.version.clone()),
        sha512: desired.pack.sha512.clone(),
        size: Some(desired.pack.size),
        // 落地之前暂存会把下下来的包与平台给的 sha512 核一遍，对不上就不更新：账本写下时这份值是自己算过的。
        hash_source: Lenient::Known(HashSource::Computed),
        minecraft: desired.minecraft.clone(),
        loader: desired.loader.clone(),
        extra: ledger.pack.extra.clone(),
    };
    Ok(Plan {
        from: from.cloned(),
        target: desired.version.clone(),
        target_key: desired.key(),
        line_change,
        items,
        unchanged,
        tracked_before: ledger.files.iter().filter(|file| !file.kept_away).count(),
        download_bytes,
        ledger_after: SyncState {
            format: SYNC_STATE_FORMAT,
            established: ledger.established.clone(),
            established_at: ledger.established_at,
            pack,
            files,
            extra: ledger.extra.clone(),
        },
        backfill,
    })
}

fn keys_of(paths: &[String]) -> HashSet<PathKey> {
    paths.iter().map(|path| PathKey::of(path)).collect()
}

struct Facts<'a> {
    attributions: &'a Attributions,
    content_gates: &'a HashMap<PathKey, GateRule>,
    target: &'a str,
}

/// 期望状态里一个落点的结果：列进计划的条目（不动的为 None）、应用后的账本记录（不入账的为 None）、要下载的字节。
struct Settled {
    item: Option<PlanItem>,
    record: Option<LedgerFile>,
    download: u64,
}

fn settle(
    file: &DesiredFile,
    tracked: Option<&LedgerFile>,
    on_disk: Option<&DiskFile>,
    cell: Cell<'_>,
    facts: &Facts<'_>,
) -> Settled {
    let (mut action, mut notes) = match cell {
        Cell::Add { missing } => (
            Some(Action::Add),
            if missing {
                vec![ItemNote::Missing]
            } else {
                Vec::new()
            },
        ),
        Cell::Adopt { .. } => (Some(Action::Adopt), Vec::new()),
        Cell::KeepUntracked => (Some(Action::Keep), Vec::new()),
        Cell::PlayerReplace => (
            Some(Action::Replace {
                stash: StashClass::Player,
            }),
            vec![ItemNote::PlayerModified],
        ),
        Cell::Baseline { soft } => (
            Some(Action::Keep),
            if soft {
                vec![ItemNote::SoftKept]
            } else {
                Vec::new()
            },
        ),
        Cell::KeptAway { .. } => (Some(Action::Keep), vec![ItemNote::KeptAway]),
        Cell::PackReplace => (
            Some(Action::Replace {
                stash: StashClass::Pack,
            }),
            Vec::new(),
        ),
        // 受管文件以停用名存在、整合包也没变：不动，但在摘要里数一下保持停用的。
        Cell::Carry { on_disk, .. } if file.policy == FilePolicy::Managed && on_disk.disabled => {
            (Some(Action::Keep), vec![ItemNote::DisabledKept])
        }
        Cell::Carry { .. } => (None, Vec::new()),
        Cell::SoftKept { .. } => (Some(Action::Keep), vec![ItemNote::SoftKept]),
        Cell::Withhold => (Some(Action::Skip), Vec::new()),
    };

    let attribution = platform_attribution(file, facts.attributions);
    let is_guarded = matches!(file.fetch, FileFetch::Guarded { .. });
    let mut placed = cell.places();
    if !is_guarded && placed && attribution.is_none() {
        let rule = policy::path_gate(file.path.as_str())
            .or_else(|| facts.content_gates.get(&file.key).copied());
        if let Some(rule) = rule {
            // 其余路径只补普通文件：可执行类与带压缩包、可执行文件头的不放，也就不必问；别的目录照放，先问玩家。
            if file.policy == FilePolicy::Other
                && matches!(rule, GateRule::BinaryHeader | GateRule::ExecutableExt)
            {
                action = Some(Action::Skip);
                notes.push(ItemNote::NotPlaced(rule));
                placed = false;
            } else {
                notes.push(ItemNote::Gate(rule));
            }
        }
    }

    let (provenance, project_id, version_id) = match &file.fetch {
        FileFetch::Guarded {
            platform_verified, ..
        } => (
            Lenient::Known(if *platform_verified {
                Provenance::Platform
            } else {
                Provenance::Bundled
            }),
            None,
            None,
        ),
        _ => match attribution {
            Some(found) => (
                Lenient::Known(Provenance::Platform),
                Some(found.project_id.clone()),
                Some(found.version_id.clone()),
            ),
            // CurseForge 清单里的远程文件自带平台工程号与文件号，即使本次未重新放入也已知来源为平台。
            None if !cell.places() && matches!(file.fetch, FileFetch::CurseForge { .. }) => {
                match &file.fetch {
                    FileFetch::CurseForge {
                        project_id,
                        file_id,
                        ..
                    } => (
                        Lenient::Known(Provenance::Platform),
                        Some(project_id.to_string()),
                        Some(file_id.to_string()),
                    ),
                    _ => unreachable!(),
                }
            }
            // 问过平台而不是平台文件的，与覆盖文件一样是整合包自带的。
            None if cell.places() || file.origin == FileOrigin::Override => {
                (Lenient::Known(Provenance::Bundled), None, None)
            }
            // 没问过的（不动的文件）：内容没变就沿用账本记的归属。
            None => match tracked.filter(|tracked| tracked.pack == file.pack) {
                Some(tracked) => (
                    tracked.provenance.clone(),
                    tracked.project_id.clone(),
                    tracked.version_id.clone(),
                ),
                None => (Lenient::Known(Provenance::Unknown), None, None),
            },
        },
    };

    let path = on_disk
        .map(|on_disk| on_disk.path.clone())
        .or_else(|| tracked.map(|tracked| tracked.path.clone()))
        .unwrap_or_else(|| file.path.as_str().to_owned());
    let (expected, expected_size) = landing(file);
    let base = LedgerFile {
        path: path.clone(),
        origin: Lenient::Known(file.origin),
        policy: Lenient::Known(file.policy),
        pack: file.pack.clone(),
        pack_size: file.size,
        written: expected.clone(),
        size: expected_size,
        mtime_ms: None,
        sha512: file.sha512.clone(),
        sha1: match &file.fetch {
            FileFetch::Guarded { sha1, .. } => sha1.clone(),
            _ => None,
        },
        provenance: provenance.clone(),
        project_id: project_id.clone(),
        version_id,
        from_version: None,
        kept_away: false,
        extra: tracked
            .map(|tracked| tracked.extra.clone())
            .unwrap_or_default(),
    };
    let target = Some(facts.target.to_owned());
    let record = match cell {
        // 落地后才知道的 written、size、mtime、sha1 由应用按盘补齐；这里先记应有的样子。
        _ if placed => Some(LedgerFile {
            from_version: target,
            ..base
        }),
        Cell::Adopt { on_disk } => Some(LedgerFile {
            written: on_disk.checksum.clone(),
            size: on_disk.size,
            mtime_ms: on_disk.mtime_ms,
            sha1: on_disk.sha1.clone(),
            from_version: target,
            ..base
        }),
        // 盘上的是玩家的文件，不是从哪一版来的。
        Cell::Baseline { .. } => Some(base),
        Cell::KeptAway { tracked } => Some(LedgerFile {
            kept_away: true,
            from_version: tracked.from_version.clone(),
            ..base
        }),
        // 文件不动：written 仍是落樱当初写下的样子。没改过的顺手刷新修改时间与 sha1，下次对盘走快路径。
        Cell::Carry { tracked, on_disk } | Cell::SoftKept { tracked, on_disk } => {
            let fresh = !player_modified(tracked, on_disk);
            Some(LedgerFile {
                written: tracked.written.clone(),
                size: tracked.size,
                mtime_ms: if fresh {
                    on_disk.mtime_ms
                } else {
                    tracked.mtime_ms
                },
                sha1: if fresh {
                    on_disk.sha1.clone().or_else(|| tracked.sha1.clone())
                } else {
                    tracked.sha1.clone()
                },
                from_version: tracked.from_version.clone(),
                ..base
            })
        }
        // 放入与换掉的走到这里只会是被门槛拦下不放的。
        Cell::Add { .. }
        | Cell::PlayerReplace
        | Cell::PackReplace
        | Cell::KeepUntracked
        | Cell::Withhold => None,
    };

    let download = if placed && file.origin == FileOrigin::Remote {
        file.size
    } else {
        0
    };
    let item = action.map(|action| PlanItem {
        key: file.key.clone(),
        path,
        action,
        policy: file.policy,
        origin: file.origin,
        provenance: provenance.known().copied().unwrap_or(Provenance::Unknown),
        project_id,
        title: attribution.and_then(|found| found.title.clone()),
        as_disabled: on_disk.is_some_and(|on_disk| on_disk.disabled),
        expect: matches!(action, Action::Add | Action::Replace { .. } | Action::Adopt)
            .then(|| expected.clone()),
        size: expected_size,
        notes,
    });
    Settled {
        item,
        record,
        download,
    }
}

/// 新版没有、盘上还在的账本文件：没改过的受管与 soft 文件删掉（进整合包备份），其余留在原处、移出账本。
fn retired_item(
    key: PathKey,
    tracked: &LedgerFile,
    on_disk: &DiskFile,
    attributions: &Attributions,
) -> PlanItem {
    let policy = tracked_policy(tracked);
    let modified = player_modified(tracked, on_disk);
    let action = if !modified && matches!(policy, FilePolicy::Managed | FilePolicy::Soft) {
        Action::Remove
    } else {
        Action::Unlink
    };
    let notes = if modified && policy == FilePolicy::Managed {
        vec![ItemNote::PlayerModified]
    } else {
        Vec::new()
    };
    let attribution = attributions.ledger.get(&key);
    PlanItem {
        key,
        path: on_disk.path.clone(),
        action,
        policy,
        // 认不出的来源按覆盖文件算：不声称它是从平台下来的。
        origin: tracked
            .origin
            .known()
            .copied()
            .unwrap_or(FileOrigin::Override),
        provenance: match attribution {
            Some(_) => Provenance::Platform,
            None => tracked
                .provenance
                .known()
                .copied()
                .unwrap_or(Provenance::Unknown),
        },
        project_id: attribution
            .map(|found| found.project_id.clone())
            .or_else(|| tracked.project_id.clone()),
        title: attribution.and_then(|found| found.title.clone()),
        as_disabled: on_disk.disabled,
        expect: None,
        size: on_disk.size,
        notes,
    }
}

/// 同一个 Mod 换了文件名时沿用旧文件的停用：新放入的文件归属到工程 P，而这次删掉或移出账本的某个停用着的旧文件
/// 也属于 P，新文件就以停用名落地。旧文件的工程查不到时无从配对，同一目录下新放入的文件可能正是它的新版、落地后
/// 是启用的，记下来在摘要里提一句；能与这次删掉的启用文件按工程配上的不算，它替的是那一个。
fn carry_disabled(items: &mut [PlanItem], retired: &[PlanItem]) {
    let disabled_projects: HashSet<&str> = retired
        .iter()
        .filter(|old| old.as_disabled)
        .filter_map(|old| old.project_id.as_deref())
        .collect();
    let enabled_projects: HashSet<&str> = retired
        .iter()
        .filter(|old| !old.as_disabled)
        .filter_map(|old| old.project_id.as_deref())
        .collect();
    let unknown_dirs: HashSet<&str> = retired
        .iter()
        .filter(|old| old.as_disabled && old.project_id.is_none())
        .map(|old| parent_dir(&old.key))
        .collect();
    for item in items.iter_mut().filter(|item| item.action == Action::Add) {
        match item.project_id.as_deref() {
            Some(project) if disabled_projects.contains(project) => {
                item.as_disabled = true;
                item.notes.push(ItemNote::DisabledInherited);
            }
            project => {
                // 补回玩家删掉的文件不是谁的新版。
                let fresh = !item.notes.contains(&ItemNote::Missing);
                let paired = project.is_some_and(|project| enabled_projects.contains(project));
                if fresh && !paired && unknown_dirs.contains(parent_dir(&item.key)) {
                    item.notes.push(ItemNote::DisabledMaybeReenabled);
                }
            }
        }
    }
}

/// 降级：放入或换掉的文件与它替下的那个都查得到归属、属于同一工程，而它发布得更早。替下的是同一落点的旧文件，
/// 或这次删掉、移出账本的同工程文件（Mod 换版本时文件名多半跟着变）。
fn mark_older(items: &mut [PlanItem], retired: &[PlanItem], attributions: &Attributions) {
    for item in items.iter_mut() {
        if !matches!(item.action, Action::Add | Action::Replace { .. })
            || item.provenance != Provenance::Platform
        {
            continue;
        }
        let Some(newcomer) = attributions.desired.get(&item.key) else {
            continue;
        };
        if newcomer.published_at.is_empty() {
            continue;
        }
        let same_spot = attributions.ledger.get(&item.key);
        let renamed = retired
            .iter()
            .filter_map(|old| attributions.ledger.get(&old.key));
        // 发布时刻是平台给的同一种写法，按字符串比先后，与新版本检查的口径一致。
        let older = same_spot.into_iter().chain(renamed).any(|previous| {
            previous.project_id == newcomer.project_id
                && previous.published_at > newcomer.published_at
        });
        if older {
            item.notes.push(ItemNote::Older);
        }
    }
}

fn parent_dir(key: &PathKey) -> &str {
    key.as_str().rsplit_once('/').map_or("", |(dir, _)| dir)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use petalfall_modpack::{OverrideEntry, PackLoader, PackLoaderKind, SafeRelativePath};
    use petalfall_modplatform::Platform;

    use super::*;
    use crate::error::CoreError;
    use crate::pack_sync::model::{Binding, PackFile};
    use crate::pack_sync::store::Established;

    const OLD: &str = "0d";
    const NEW: &str = "2e";
    const PLAYER: &str = "9a";

    fn version(id: &str) -> VersionRef {
        VersionRef {
            version_id: id.into(),
            version_number: Some(format!("{id}.0")),
            name: None,
            published_at: Some("2026-02-01T00:00:00Z".into()),
        }
    }

    fn cdn(path: &str) -> String {
        format!("https://cdn.modrinth.com/data/x/versions/y/{path}")
    }

    /// 一个远程文件：内容用 `sum` 区分，大小随内容变，sha512 随落点与内容变。
    fn remote(path: &str, sum: &str) -> DesiredFile {
        DesiredFile {
            key: PathKey::of(path),
            path: SafeRelativePath::new(path).unwrap(),
            origin: FileOrigin::Remote,
            policy: policy::policy_for(path),
            pack: Checksum::sha1(sum),
            size: size_of(sum),
            sha512: Some(format!("{sum}-{}", PathKey::of(path).as_str())),
            fetch: FileFetch::Remote {
                urls: vec![cdn(path)],
            },
            optional: false,
            rewrite: None,
        }
    }

    fn bundled(path: &str, crc: u32, size: u64) -> DesiredFile {
        let path_ref = SafeRelativePath::new(path).unwrap();
        DesiredFile {
            key: PathKey::of(path),
            path: path_ref.clone(),
            origin: FileOrigin::Override,
            policy: policy::policy_for(path),
            pack: Checksum::crc32(crc),
            size,
            sha512: None,
            fetch: FileFetch::PackEntry(OverrideEntry {
                index: 0,
                entry_name: format!("overrides/{path}"),
                path: path_ref,
                size,
                crc32: crc,
            }),
            optional: false,
            rewrite: None,
        }
    }

    fn size_of(sum: &str) -> u64 {
        match sum {
            OLD => 10,
            NEW => 20,
            PLAYER => 30,
            _ => 40,
        }
    }

    /// 账本里落樱照 `file` 写下、玩家没动过的记录。
    fn tracked(file: &DesiredFile) -> LedgerFile {
        LedgerFile {
            path: file.path.as_str().to_owned(),
            origin: Lenient::Known(file.origin),
            policy: Lenient::Known(file.policy),
            pack: file.pack.clone(),
            pack_size: file.size,
            written: file.pack.clone(),
            size: file.size,
            mtime_ms: Some(1),
            sha512: file.sha512.clone(),
            sha1: None,
            provenance: Lenient::Known(Provenance::Unknown),
            project_id: None,
            version_id: None,
            from_version: Some("v1".into()),
            kept_away: false,
            extra: BTreeMap::new(),
        }
    }

    fn on_disk(path: &str, sum: &str) -> DiskFile {
        DiskFile {
            path: path.into(),
            disabled: false,
            size: size_of(sum),
            mtime_ms: Some(2),
            checksum: Checksum::sha1(sum),
            sha1: None,
        }
    }

    fn disabled(mut file: DiskFile) -> DiskFile {
        file.disabled = true;
        file
    }

    fn found(project: &str, published_at: &str) -> Attribution {
        Attribution {
            project_id: project.into(),
            version_id: format!("{project}-{published_at}"),
            title: Some(format!("{project} 标题")),
            published_at: published_at.into(),
        }
    }

    #[derive(Default)]
    struct World {
        desired: Vec<DesiredFile>,
        ledger: Vec<LedgerFile>,
        disk: Vec<DiskFile>,
        attributions: Attributions,
        gates: HashMap<PathKey, GateRule>,
        choices: PlanChoices,
        established: Option<Established>,
        backfill: Option<BackfillReport>,
    }

    impl World {
        fn desired_state(&self) -> DesiredState {
            let mut files = self.desired.clone();
            files.sort_by(|a, b| a.key.cmp(&b.key));
            DesiredState {
                binding: Some(Binding {
                    platform: Platform::Modrinth,
                    project_id: "PACK".into(),
                }),
                signed: None,
                version: version("v2"),
                pack: PackFile {
                    url: cdn("pack.mrpack"),
                    file_name: "pack.mrpack".into(),
                    sha1: None,
                    sha512: Some("ab".repeat(64)),
                    size: 4096,
                    send_cdn_credential: false,
                },
                name: "测试包".into(),
                minecraft: "1.21.1".into(),
                loader: Some(PackLoader {
                    kind: PackLoaderKind::Fabric,
                    version: "0.16.0".into(),
                }),
                recommended_ram_mb: None,
                source_format: None,
                remote_files: 0,
                override_files: 0,
                files,
            }
        }

        fn ledger_state(&self) -> SyncState {
            SyncState {
                format: SYNC_STATE_FORMAT,
                established: Lenient::Known(self.established.unwrap_or(Established::Import)),
                established_at: 7,
                pack: PackRecord {
                    platform: Some(Platform::Modrinth),
                    project_id: Some("PACK".into()),
                    version: Some(version("v1")),
                    sha512: Some("cd".repeat(64)),
                    size: Some(2048),
                    hash_source: Lenient::Known(HashSource::PlatformNow),
                    minecraft: "1.21.1".into(),
                    loader: Some(PackLoader {
                        kind: PackLoaderKind::Fabric,
                        version: "0.15.0".into(),
                    }),
                    extra: BTreeMap::from([("kept".to_owned(), serde_json::json!(1))]),
                },
                files: self.ledger.clone(),
                extra: BTreeMap::new(),
            }
        }

        fn snapshot(&self) -> DiskSnapshot {
            DiskSnapshot {
                files: self
                    .disk
                    .iter()
                    .map(|file| (PathKey::of(&file.path), file.clone()))
                    .collect(),
                extra_mods: 0,
            }
        }

        fn try_plan(&self) -> Result<Plan> {
            let layout = GameLayout::new("D:/mc");
            let desired = self.desired_state();
            let ledger = self.ledger_state();
            let disk = self.snapshot();
            let from = version("v1");
            merge(
                PlanInput {
                    instance_name: "Pack",
                    layout: &layout,
                    desired: &desired,
                    from: Some(&from),
                    ledger: &ledger,
                    disk: &disk,
                    attributions: &self.attributions,
                    content_gates: &self.gates,
                    choices: &self.choices,
                    backfill: self.backfill.clone(),
                },
                LineChange::Same,
            )
        }

        fn plan(&self) -> Plan {
            self.try_plan().unwrap()
        }

        fn attribution_requests(&self) -> Vec<AttributionRequest> {
            attribution_requests(
                &self.desired_state(),
                &self.ledger_state(),
                &self.snapshot(),
            )
        }

        fn content_fact_requests(&self) -> Vec<PathKey> {
            content_fact_requests(
                &self.desired_state(),
                &self.ledger_state(),
                &self.snapshot(),
                &self.attributions,
            )
        }
    }

    fn item<'a>(plan: &'a Plan, path: &str) -> Option<&'a PlanItem> {
        plan.items.iter().find(|item| item.key == PathKey::of(path))
    }

    fn record<'a>(plan: &'a Plan, path: &str) -> Option<&'a LedgerFile> {
        plan.ledger_after
            .files
            .iter()
            .find(|file| PathKey::of(&file.path) == PathKey::of(path))
    }

    /// 表里的一行：D、L、K 各是什么样。
    #[derive(Debug, Clone, Copy)]
    enum Row {
        /// D 有，L 无，K 无。
        New,
        /// D 有，L 无，K 有且等于 D。
        NewOnDiskSame,
        /// D 有，L 无，K 有且不同。
        NewOnDiskDiffers,
        /// 同上，玩家选了改用整合包的。
        NewOnDiskAdopt,
        /// D 有，L 有，K 无。
        Missing,
        /// 同上，补账时选了保持不要。
        MissingKeptAway,
        /// D 有，L 有，K 未改，D 变了。
        PackChanged,
        /// D 有，L 有，K 未改，D 没变。
        Unchanged,
        /// 同上，以停用名存在。
        UnchangedDisabled,
        /// D 有，L 有，K 改过，D 变了。
        ModifiedPackChanged,
        /// D 有，L 有，K 改过，D 没变。
        ModifiedPackSame,
        /// 同「K 改过，D 变了」，玩家选了改用整合包的。
        ModifiedAdopt,
        /// D 无，L 有，K 无。
        GoneEverywhere,
        /// D 无，L 有，K 未改。
        Retired,
        /// D 无，L 有，K 改过。
        RetiredModified,
    }

    fn world_for(row: Row, path: &str) -> World {
        let old = remote(path, OLD);
        let new = remote(path, NEW);
        let mut world = World::default();
        match row {
            Row::New => world.desired.push(new),
            Row::NewOnDiskSame => {
                world.desired.push(new);
                world.disk.push(on_disk(path, NEW));
            }
            Row::NewOnDiskDiffers | Row::NewOnDiskAdopt => {
                world.desired.push(new);
                world.disk.push(on_disk(path, PLAYER));
                if matches!(row, Row::NewOnDiskAdopt) {
                    world.choices.adopt_pack.push(path.to_owned());
                }
            }
            Row::Missing => {
                world.ledger.push(tracked(&old));
                world.desired.push(new);
            }
            Row::MissingKeptAway => {
                let mut kept = tracked(&old);
                kept.kept_away = true;
                world.ledger.push(kept);
                world.desired.push(new);
            }
            Row::PackChanged => {
                world.ledger.push(tracked(&old));
                world.desired.push(new);
                world.disk.push(on_disk(path, OLD));
            }
            Row::Unchanged => {
                world.ledger.push(tracked(&old));
                world.desired.push(old);
                world.disk.push(on_disk(path, OLD));
            }
            Row::UnchangedDisabled => {
                world.ledger.push(tracked(&old));
                world.desired.push(old);
                world.disk.push(disabled(on_disk(path, OLD)));
            }
            Row::ModifiedPackChanged | Row::ModifiedAdopt => {
                world.ledger.push(tracked(&old));
                world.desired.push(new);
                world.disk.push(on_disk(path, PLAYER));
                if matches!(row, Row::ModifiedAdopt) {
                    world.choices.adopt_pack.push(path.to_owned());
                }
            }
            Row::ModifiedPackSame => {
                world.ledger.push(tracked(&old));
                world.desired.push(old);
                world.disk.push(on_disk(path, PLAYER));
            }
            Row::GoneEverywhere => world.ledger.push(tracked(&old)),
            Row::Retired => {
                world.ledger.push(tracked(&old));
                world.disk.push(on_disk(path, OLD));
            }
            Row::RetiredModified => {
                world.ledger.push(tracked(&old));
                world.disk.push(on_disk(path, PLAYER));
            }
        }
        world
    }

    /// 应用后账本里这个落点的样子：不在，或整合包一侧与 written 各取哪一份内容。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum After {
        Absent,
        Tracked {
            pack: &'static str,
            written: &'static str,
        },
        KeptAway,
    }

    type Expect = (Option<Action>, Vec<ItemNote>, After);

    fn none(after: After) -> Expect {
        (None, Vec::new(), after)
    }

    fn act(action: Action, notes: Vec<ItemNote>, after: After) -> Expect {
        (Some(action), notes, after)
    }

    const PACK: Action = Action::Replace {
        stash: StashClass::Pack,
    };
    const PLAYER_STASH: Action = Action::Replace {
        stash: StashClass::Player,
    };

    fn tracked_as(pack: &'static str, written: &'static str) -> After {
        After::Tracked { pack, written }
    }

    /// 三档策略表：每一行按 Managed、Soft、Seed、Other 的次序给出动作、提示与应用后的账本。路径都选不触发
    /// 「需要先问」的，门槛另有用例。
    #[test]
    fn every_cell_of_the_policy_table() {
        use ItemNote::{DisabledKept, KeptAway, Missing, PlayerModified, SoftKept};
        let paths = [
            "kubejs/startup.js",
            "config/a.toml",
            "servers.dat",
            "notes/readme.txt",
        ];
        let fresh = tracked_as(NEW, NEW);
        let table: Vec<(Row, [Expect; 4])> = vec![
            (
                Row::New,
                [
                    act(Action::Add, vec![], fresh),
                    act(Action::Add, vec![], fresh),
                    act(Action::Add, vec![], fresh),
                    act(Action::Add, vec![], fresh),
                ],
            ),
            (
                Row::NewOnDiskSame,
                [
                    act(Action::Adopt, vec![], fresh),
                    act(Action::Adopt, vec![], fresh),
                    act(Action::Adopt, vec![], fresh),
                    act(Action::Keep, vec![], After::Absent),
                ],
            ),
            (
                Row::NewOnDiskDiffers,
                [
                    act(PLAYER_STASH, vec![PlayerModified], fresh),
                    act(Action::Keep, vec![SoftKept], fresh),
                    act(Action::Keep, vec![], fresh),
                    act(Action::Keep, vec![], After::Absent),
                ],
            ),
            (
                Row::NewOnDiskAdopt,
                [
                    act(PLAYER_STASH, vec![PlayerModified], fresh),
                    act(PLAYER_STASH, vec![PlayerModified], fresh),
                    act(Action::Keep, vec![], fresh),
                    act(Action::Keep, vec![], After::Absent),
                ],
            ),
            (
                Row::Missing,
                [
                    act(Action::Add, vec![Missing], fresh),
                    act(Action::Add, vec![Missing], fresh),
                    act(Action::Add, vec![Missing], fresh),
                    act(Action::Add, vec![Missing], fresh),
                ],
            ),
            (
                Row::MissingKeptAway,
                [
                    act(Action::Keep, vec![KeptAway], After::KeptAway),
                    act(Action::Keep, vec![KeptAway], After::KeptAway),
                    act(Action::Keep, vec![KeptAway], After::KeptAway),
                    act(Action::Keep, vec![KeptAway], After::KeptAway),
                ],
            ),
            (
                Row::PackChanged,
                [
                    act(PACK, vec![], fresh),
                    act(PACK, vec![], fresh),
                    none(tracked_as(NEW, OLD)),
                    none(tracked_as(NEW, OLD)),
                ],
            ),
            (
                Row::Unchanged,
                [
                    none(tracked_as(OLD, OLD)),
                    none(tracked_as(OLD, OLD)),
                    none(tracked_as(OLD, OLD)),
                    none(tracked_as(OLD, OLD)),
                ],
            ),
            (
                Row::UnchangedDisabled,
                [
                    act(Action::Keep, vec![DisabledKept], tracked_as(OLD, OLD)),
                    none(tracked_as(OLD, OLD)),
                    none(tracked_as(OLD, OLD)),
                    none(tracked_as(OLD, OLD)),
                ],
            ),
            (
                Row::ModifiedPackChanged,
                [
                    act(PLAYER_STASH, vec![PlayerModified], fresh),
                    act(Action::Keep, vec![SoftKept], tracked_as(NEW, OLD)),
                    none(tracked_as(NEW, OLD)),
                    none(tracked_as(NEW, OLD)),
                ],
            ),
            (
                Row::ModifiedPackSame,
                [
                    act(PLAYER_STASH, vec![PlayerModified], tracked_as(OLD, OLD)),
                    none(tracked_as(OLD, OLD)),
                    none(tracked_as(OLD, OLD)),
                    none(tracked_as(OLD, OLD)),
                ],
            ),
            (
                Row::ModifiedAdopt,
                [
                    act(PLAYER_STASH, vec![PlayerModified], fresh),
                    act(PLAYER_STASH, vec![PlayerModified], fresh),
                    none(tracked_as(NEW, OLD)),
                    none(tracked_as(NEW, OLD)),
                ],
            ),
            (
                Row::GoneEverywhere,
                [
                    none(After::Absent),
                    none(After::Absent),
                    none(After::Absent),
                    none(After::Absent),
                ],
            ),
            (
                Row::Retired,
                [
                    act(Action::Remove, vec![], After::Absent),
                    act(Action::Remove, vec![], After::Absent),
                    act(Action::Unlink, vec![], After::Absent),
                    act(Action::Unlink, vec![], After::Absent),
                ],
            ),
            (
                Row::RetiredModified,
                [
                    act(Action::Unlink, vec![PlayerModified], After::Absent),
                    act(Action::Unlink, vec![], After::Absent),
                    act(Action::Unlink, vec![], After::Absent),
                    act(Action::Unlink, vec![], After::Absent),
                ],
            ),
        ];
        for (row, expects) in table {
            for (path, (action, notes, after)) in paths.iter().zip(expects) {
                let plan = world_for(row, path).plan();
                let listed = item(&plan, path);
                assert_eq!(listed.map(|item| item.action), action, "{row:?} {path}");
                assert_eq!(
                    listed.map(|item| item.notes.clone()).unwrap_or_default(),
                    notes,
                    "{row:?} {path}"
                );
                let stored = record(&plan, path);
                let seen = match stored {
                    None => After::Absent,
                    Some(stored) if stored.kept_away => After::KeptAway,
                    Some(stored) => {
                        let name = |sum: &Checksum| {
                            [OLD, NEW, PLAYER]
                                .into_iter()
                                .find(|known| Checksum::sha1(known) == *sum)
                                .expect("账本里只会出现三种内容之一")
                        };
                        After::Tracked {
                            pack: name(&stored.pack),
                            written: name(&stored.written),
                        }
                    }
                };
                assert_eq!(seen, after, "{row:?} {path}");
                if let Some(stored) = stored {
                    let pack = match seen {
                        After::Tracked { pack, .. } => pack,
                        _ => NEW,
                    };
                    assert_eq!(stored.pack_size, size_of(pack), "{row:?} {path}");
                }
                // 没被动到也没有提示的落点数进「不变」。
                let expected_unchanged = usize::from(listed.is_none() && stored.is_some());
                assert_eq!(plan.unchanged, expected_unchanged, "{row:?} {path}");
            }
        }
    }

    fn attributed(world: &mut World, path: &str, project: &str, published_at: &str) {
        world
            .attributions
            .desired
            .insert(PathKey::of(path), found(project, published_at));
    }

    fn attributed_old(world: &mut World, path: &str, project: &str, published_at: &str) {
        world
            .attributions
            .ledger
            .insert(PathKey::of(path), found(project, published_at));
    }

    #[test]
    fn spellings_that_differ_only_in_case_are_the_same_file() {
        let mut world = World::default();
        world.ledger.push(tracked(&remote("Mods/Sodium.jar", OLD)));
        world.disk.push(on_disk("mods/sodium.jar", OLD));
        world.desired.push(remote("MODS/SODIUM.JAR", OLD));
        let plan = world.plan();
        assert!(plan.items.is_empty(), "{:?}", plan.items);
        assert_eq!(plan.unchanged, 1);
        assert_eq!(plan.ledger_after.files.len(), 1);
        assert_eq!(plan.ledger_after.files[0].path, "mods/sodium.jar");

        world.desired = vec![remote("MODS/SODIUM.JAR", NEW)];
        attributed(
            &mut world,
            "mods/sodium.jar",
            "sodium",
            "2026-03-01T00:00:00Z",
        );
        let plan = world.plan();
        assert_eq!(plan.items.len(), 1);
        let replaced = &plan.items[0];
        assert_eq!(replaced.action, PACK);
        assert_eq!(replaced.path, "mods/sodium.jar");
        assert_eq!(replaced.expect, Some(Checksum::sha1(NEW)));
        assert_eq!(replaced.provenance, Provenance::Platform);
        assert_eq!(replaced.project_id.as_deref(), Some("sodium"));
        assert_eq!(replaced.title.as_deref(), Some("sodium 标题"));
        let stored = &plan.ledger_after.files[0];
        assert_eq!(stored.path, "mods/sodium.jar");
        assert_eq!(stored.provenance, Lenient::Known(Provenance::Platform));
        assert_eq!(stored.project_id.as_deref(), Some("sodium"));
        assert_eq!(stored.from_version.as_deref(), Some("v2"));
        assert_eq!(stored.mtime_ms, None);
    }

    #[test]
    fn a_renamed_mod_keeps_the_old_files_disabled_state() {
        for known_in_ledger in [false, true] {
            let mut world = World::default();
            let mut old = tracked(&remote("mods/a-1.jar", OLD));
            if known_in_ledger {
                old.project_id = Some("A".into());
            }
            world.ledger.push(old);
            world.disk.push(disabled(on_disk("mods/a-1.jar", OLD)));
            world.desired.push(remote("mods/a-2.jar", NEW));
            attributed(&mut world, "mods/a-2.jar", "A", "2026-03-01T00:00:00Z");
            if !known_in_ledger {
                attributed_old(&mut world, "mods/a-1.jar", "A", "2026-01-01T00:00:00Z");
            }
            let plan = world.plan();
            let gone = item(&plan, "mods/a-1.jar").unwrap();
            assert_eq!(gone.action, Action::Remove);
            assert!(gone.as_disabled);
            assert_eq!(gone.project_id.as_deref(), Some("A"));
            let added = item(&plan, "mods/a-2.jar").unwrap();
            assert_eq!(added.action, Action::Add);
            assert!(added.as_disabled, "known_in_ledger = {known_in_ledger}");
            assert_eq!(added.notes, vec![ItemNote::DisabledInherited]);
            assert!(record(&plan, "mods/a-1.jar").is_none());
            assert!(record(&plan, "mods/a-2.jar").is_some());
        }
    }

    #[test]
    fn an_unknown_disabled_predecessor_flags_new_files_beside_it() {
        let mut world = World::default();
        world.ledger.push(tracked(&remote("mods/old.jar", OLD)));
        world.disk.push(disabled(on_disk("mods/old.jar", OLD)));
        world.ledger.push(tracked(&remote("mods/b-1.jar", OLD)));
        world.disk.push(on_disk("mods/b-1.jar", OLD));
        attributed_old(&mut world, "mods/b-1.jar", "B", "2026-01-01T00:00:00Z");
        world.desired.push(remote("mods/new.jar", NEW));
        attributed(&mut world, "mods/new.jar", "N", "2026-03-01T00:00:00Z");
        world.desired.push(remote("mods/b-2.jar", NEW));
        attributed(&mut world, "mods/b-2.jar", "B", "2026-03-01T00:00:00Z");
        world.desired.push(remote("kubejs/new.js", NEW));
        let plan = world.plan();
        let fresh = item(&plan, "mods/new.jar").unwrap();
        assert_eq!(fresh.notes, vec![ItemNote::DisabledMaybeReenabled]);
        assert!(!fresh.as_disabled);
        // 与删掉的启用文件按工程配上了，替的是那一个。
        assert!(item(&plan, "mods/b-2.jar").unwrap().notes.is_empty());
        // 别的目录里的新文件不是它的新版。
        assert!(item(&plan, "kubejs/new.js").unwrap().notes.is_empty());
    }

    #[test]
    fn files_that_are_not_platform_files_need_confirming_or_are_not_placed() {
        let mut world = World::default();
        world.desired.push(remote("mods/platform.jar", NEW));
        attributed(&mut world, "mods/platform.jar", "P", "2026-03-01T00:00:00Z");
        let mut github = remote("mods/github.jar", NEW);
        github.fetch = FileFetch::Remote {
            urls: vec![
                cdn("mods/github.jar"),
                "https://github.com/a/b/releases/download/1/github.jar".into(),
            ],
        };
        world.desired.push(github);
        attributed(&mut world, "mods/github.jar", "G", "2026-03-01T00:00:00Z");
        world.desired.push(bundled("mods/bundled.jar", 1, 5));
        world.desired.push(remote("tools/run.exe", NEW));
        world.desired.push(remote("notes/blob.dat", NEW));
        world.desired.push(remote("config/blob.dat", NEW));
        world.desired.push(remote("resourcepacks/x.zip", NEW));
        world.desired.push(remote("kubejs/server.js", NEW));
        world.desired.push(remote("config/helper.jar", NEW));
        world
            .gates
            .insert(PathKey::of("notes/blob.dat"), GateRule::BinaryHeader);
        world
            .gates
            .insert(PathKey::of("config/blob.dat"), GateRule::BinaryHeader);
        world
            .gates
            .insert(PathKey::of("resourcepacks/x.zip"), GateRule::CodeInPack);
        let plan = world.plan();
        let summary: Vec<(&str, Action, Vec<ItemNote>, Provenance)> = plan
            .items
            .iter()
            .map(|item| {
                (
                    item.path.as_str(),
                    item.action,
                    item.notes.clone(),
                    item.provenance,
                )
            })
            .collect();
        use GateRule::{BinaryHeader, CodeInPack, ExecutableExt, ModsDir};
        use ItemNote::{Gate, NotPlaced};
        use Provenance::{Bundled, Platform};
        assert_eq!(
            summary,
            vec![
                (
                    "config/blob.dat",
                    Action::Add,
                    vec![Gate(BinaryHeader)],
                    Bundled
                ),
                (
                    "config/helper.jar",
                    Action::Add,
                    vec![Gate(ExecutableExt)],
                    Bundled
                ),
                ("kubejs/server.js", Action::Add, vec![], Bundled),
                (
                    "mods/bundled.jar",
                    Action::Add,
                    vec![Gate(ModsDir)],
                    Bundled
                ),
                ("mods/github.jar", Action::Add, vec![Gate(ModsDir)], Bundled),
                ("mods/platform.jar", Action::Add, vec![], Platform),
                (
                    "notes/blob.dat",
                    Action::Skip,
                    vec![NotPlaced(BinaryHeader)],
                    Bundled
                ),
                (
                    "resourcepacks/x.zip",
                    Action::Add,
                    vec![Gate(CodeInPack)],
                    Bundled
                ),
                (
                    "tools/run.exe",
                    Action::Skip,
                    vec![NotPlaced(ExecutableExt)],
                    Bundled
                ),
            ]
        );
        // 指到别处的文件反查得到也不算平台文件。
        assert_eq!(item(&plan, "mods/github.jar").unwrap().project_id, None);
        // 不放的不入账、不下载，也没有应有的样子。
        for path in ["notes/blob.dat", "tools/run.exe"] {
            assert!(record(&plan, path).is_none(), "{path}");
            assert_eq!(item(&plan, path).unwrap().expect, None, "{path}");
        }
        assert_eq!(plan.download_bytes, 6 * size_of(NEW));
    }

    /// tacz/ 下直接放着的枪包受管：开头是压缩包的照放、先问玩家，不像其余路径那样不放。
    #[test]
    fn a_gun_pack_with_a_zip_header_is_placed_after_confirming() {
        let mut world = World::default();
        world.desired.push(remote("tacz/x.zip", NEW));
        assert_eq!(world.content_fact_requests(), [PathKey::of("tacz/x.zip")]);
        world
            .gates
            .insert(PathKey::of("tacz/x.zip"), GateRule::BinaryHeader);
        let plan = world.plan();
        let gun = item(&plan, "tacz/x.zip").unwrap();
        assert_eq!(gun.action, Action::Add);
        assert_eq!(gun.notes, vec![ItemNote::Gate(GateRule::BinaryHeader)]);
        assert_eq!(
            record(&plan, "tacz/x.zip").unwrap().policy,
            Lenient::Known(FilePolicy::Managed)
        );
    }

    /// 旧版本导入时把枪包记成了其余路径：整合包不再带它时照现行规则按受管判，没改过的删掉，改过的移出账本并提一句；
    /// TaCZ 自己写的文件现行规则也是其余路径，照旧只移出账本。
    #[test]
    fn retired_gun_packs_recorded_as_other_follow_the_current_rule() {
        let as_other = |path: &str| LedgerFile {
            policy: Lenient::Known(FilePolicy::Other),
            ..tracked(&remote(path, OLD))
        };
        let mut world = World::default();
        world.ledger.push(as_other("tacz/old.zip"));
        world.disk.push(on_disk("tacz/old.zip", OLD));
        world.ledger.push(as_other("tacz/tacz-pre.toml"));
        world.disk.push(on_disk("tacz/tacz-pre.toml", OLD));

        let plan = world.plan();
        let gun = item(&plan, "tacz/old.zip").unwrap();
        assert_eq!(
            (gun.action, gun.policy, gun.notes.clone()),
            (Action::Remove, FilePolicy::Managed, vec![])
        );
        let pre = item(&plan, "tacz/tacz-pre.toml").unwrap();
        assert_eq!(
            (pre.action, pre.policy, pre.notes.clone()),
            (Action::Unlink, FilePolicy::Other, vec![])
        );

        world.disk[0] = on_disk("tacz/old.zip", PLAYER);
        let plan = world.plan();
        let gun = item(&plan, "tacz/old.zip").unwrap();
        assert_eq!(
            (gun.action, gun.notes.clone()),
            (Action::Unlink, vec![ItemNote::PlayerModified])
        );
        for path in ["tacz/old.zip", "tacz/tacz-pre.toml"] {
            assert!(record(&plan, path).is_none(), "{path}");
        }
    }

    #[test]
    fn content_checks_cover_unattributed_files_whose_path_says_nothing() {
        let mut world = World::default();
        for path in [
            "config/new.dat",
            "resourcepacks/x.zip",
            "notes/blob.dat",
            "mods/a.jar",
            "tools/run.exe",
            "config/platform.dat",
        ] {
            world.desired.push(remote(path, NEW));
        }
        attributed(
            &mut world,
            "config/platform.dat",
            "P",
            "2026-03-01T00:00:00Z",
        );
        // 不动的、玩家改过而整合包有新版的（可能被选成改用整合包的）、保持不要的。
        let same = remote("config/same.toml", OLD);
        world.ledger.push(tracked(&same));
        world.desired.push(same);
        world.disk.push(on_disk("config/same.toml", OLD));
        world
            .ledger
            .push(tracked(&remote("config/edited.toml", OLD)));
        world.desired.push(remote("config/edited.toml", NEW));
        world.disk.push(on_disk("config/edited.toml", PLAYER));
        let mut kept = tracked(&remote("config/kept.toml", OLD));
        kept.kept_away = true;
        world.ledger.push(kept);
        world.desired.push(remote("config/kept.toml", NEW));
        assert_eq!(
            world.content_fact_requests(),
            [
                "config/edited.toml",
                "config/new.dat",
                "notes/blob.dat",
                "resourcepacks/x.zip"
            ]
            .map(PathKey::of)
        );
    }

    #[test]
    fn attribution_requests_cover_what_may_be_placed_or_retired() {
        let mut world = World::default();
        world.desired.push(remote("mods/new.jar", NEW));
        let mut github = remote("mods/gh.jar", NEW);
        github.fetch = FileFetch::Remote {
            urls: vec!["https://github.com/a/b/releases/download/1/gh.jar".into()],
        };
        world.desired.push(github);
        world.ledger.push(tracked(&remote("mods/changed.jar", OLD)));
        world.desired.push(remote("mods/changed.jar", NEW));
        world.disk.push(on_disk("mods/changed.jar", OLD));
        let same = remote("mods/same.jar", OLD);
        world.ledger.push(tracked(&same));
        world.desired.push(same);
        world.disk.push(on_disk("mods/same.jar", OLD));
        world.desired.push(remote("mods/adopt.jar", NEW));
        world.disk.push(on_disk("mods/adopt.jar", NEW));
        world.desired.push(bundled("config/bundled.toml", 1, 5));
        world
            .ledger
            .push(tracked(&remote("config/edited.toml", OLD)));
        world.desired.push(remote("config/edited.toml", NEW));
        world.disk.push(on_disk("config/edited.toml", PLAYER));
        world.ledger.push(tracked(&remote("mods/gone.jar", OLD)));
        world.disk.push(on_disk("mods/gone.jar", OLD));
        let mut gone_bundled = tracked(&remote("mods/gone-bundled.jar", OLD));
        gone_bundled.provenance = Lenient::Known(Provenance::Bundled);
        world.ledger.push(gone_bundled);
        world.disk.push(on_disk("mods/gone-bundled.jar", OLD));
        world
            .ledger
            .push(tracked(&remote("mods/vanished.jar", OLD)));

        let requests = world.attribution_requests();
        let seen: Vec<(&str, AttributionSide, bool)> = requests
            .iter()
            .map(|request| (request.key.as_str(), request.side, request.on_platform_cdn))
            .collect();
        use AttributionSide::{Desired, Ledger};
        assert_eq!(
            seen,
            vec![
                ("config/edited.toml", Desired, true),
                ("config/edited.toml", Ledger, true),
                ("mods/changed.jar", Desired, true),
                ("mods/changed.jar", Ledger, true),
                ("mods/gh.jar", Desired, false),
                ("mods/new.jar", Desired, true),
                ("mods/gone-bundled.jar", Ledger, false),
                ("mods/gone.jar", Ledger, true),
            ]
        );
        let gone = requests
            .iter()
            .find(|request| request.key == PathKey::of("mods/gone.jar"))
            .unwrap();
        assert_eq!(
            Some(&gone.sha512),
            remote("mods/gone.jar", OLD).sha512.as_ref()
        );
    }

    #[test]
    fn protected_landings_refuse_the_whole_plan() {
        for path in ["saves/world/level.dat", "Pack.json", "logs/latest.log"] {
            let mut world = World::default();
            world.desired.push(remote("config/a.toml", NEW));
            world.desired.push(bundled(path, 1, 5));
            match world.try_plan() {
                Err(CoreError::PackSync(SyncError::ProtectedPath { path: reported })) => {
                    assert_eq!(reported, path);
                }
                other => panic!("{path}: {other:?}"),
            }
        }
    }

    #[test]
    fn rewritten_files_are_compared_and_recorded_as_rewritten() {
        let rewritten = Checksum::crc32(0xfeed);
        let options = || {
            let mut file = bundled("options.txt", 0xbeef, 50);
            file.rewrite = Some(Rewrite::Changed {
                checksum: rewritten.clone(),
                size: 30,
            });
            file
        };
        let disk_file = |checksum: Checksum, size: u64| DiskFile {
            path: "options.txt".into(),
            disabled: false,
            size,
            mtime_ms: Some(9),
            checksum,
            sha1: None,
        };

        // 盘上已是改写之后的样子：收编，按盘上的记账。
        let mut world = World::default();
        world.desired.push(options());
        world.disk.push(disk_file(rewritten.clone(), 30));
        let plan = world.plan();
        let adopted = item(&plan, "options.txt").unwrap();
        assert_eq!(adopted.action, Action::Adopt);
        assert_eq!(adopted.expect, Some(rewritten.clone()));
        let stored = record(&plan, "options.txt").unwrap();
        assert_eq!(stored.pack, Checksum::crc32(0xbeef));
        assert_eq!(stored.pack_size, 50);
        assert_eq!(stored.written, rewritten);
        assert_eq!(stored.size, 30);
        assert_eq!(stored.mtime_ms, Some(9));

        // 盘上没有：放入，应有的样子是改写之后的。
        let mut world = World::default();
        world.desired.push(options());
        let plan = world.plan();
        let added = item(&plan, "options.txt").unwrap();
        assert_eq!(added.action, Action::Add);
        assert_eq!(added.expect, Some(rewritten.clone()));
        assert_eq!(added.size, 30);
        let stored = record(&plan, "options.txt").unwrap();
        assert_eq!(
            (stored.written.clone(), stored.size),
            (rewritten.clone(), 30)
        );
        assert_eq!(plan.download_bytes, 0);

        // 改写之后空了：不放、不入账，盘上那份不动。
        let mut world = World::default();
        let mut removed = options();
        removed.rewrite = Some(Rewrite::Removed);
        world.desired.push(removed);
        let mut old = tracked(&bundled("options.txt", 0xbeef, 50));
        old.written = rewritten.clone();
        old.size = 30;
        world.ledger.push(old);
        world.disk.push(disk_file(rewritten, 30));
        let plan = world.plan();
        assert_eq!(item(&plan, "options.txt").unwrap().action, Action::Skip);
        assert!(record(&plan, "options.txt").is_none());
        assert_eq!(plan.unchanged, 0);
    }

    #[test]
    fn downgraded_mods_are_marked_older_than_what_they_replace() {
        let mut world = World::default();
        world.ledger.push(tracked(&remote("mods/same.jar", OLD)));
        world.disk.push(on_disk("mods/same.jar", OLD));
        world.desired.push(remote("mods/same.jar", NEW));
        attributed(&mut world, "mods/same.jar", "S", "2026-01-01T00:00:00Z");
        attributed_old(&mut world, "mods/same.jar", "S", "2026-03-01T00:00:00Z");

        world.ledger.push(tracked(&remote("mods/a-2.jar", OLD)));
        world.disk.push(on_disk("mods/a-2.jar", OLD));
        attributed_old(&mut world, "mods/a-2.jar", "A", "2026-03-01T00:00:00Z");
        world.desired.push(remote("mods/a-1.jar", NEW));
        attributed(&mut world, "mods/a-1.jar", "A", "2026-01-01T00:00:00Z");

        world.ledger.push(tracked(&remote("mods/b-1.jar", OLD)));
        world.disk.push(on_disk("mods/b-1.jar", OLD));
        attributed_old(&mut world, "mods/b-1.jar", "B", "2026-03-01T00:00:00Z");
        world.desired.push(remote("mods/b-2.jar", NEW));
        attributed(&mut world, "mods/b-2.jar", "B", "2026-04-01T00:00:00Z");

        // 另一个工程的旧文件更晚发布，不说明这个变旧了。
        world.desired.push(remote("mods/c.jar", NEW));
        attributed(&mut world, "mods/c.jar", "C", "2026-01-01T00:00:00Z");

        let plan = world.plan();
        let notes = |path: &str| item(&plan, path).unwrap().notes.clone();
        assert_eq!(notes("mods/same.jar"), vec![ItemNote::Older]);
        assert_eq!(notes("mods/a-1.jar"), vec![ItemNote::Older]);
        assert!(notes("mods/b-2.jar").is_empty());
        assert!(notes("mods/c.jar").is_empty());
    }

    #[test]
    fn download_bytes_count_remote_additions_and_replacements_only() {
        let mut world = World::default();
        world.desired.push(remote("kubejs/a.js", NEW));
        world.ledger.push(tracked(&remote("kubejs/b.js", OLD)));
        world.desired.push(remote("kubejs/b.js", NEW));
        world.disk.push(on_disk("kubejs/b.js", OLD));
        world.desired.push(bundled("config/c.toml", 3, 7));
        world.desired.push(remote("kubejs/d.js", NEW));
        world.disk.push(on_disk("kubejs/d.js", NEW));
        world.desired.push(remote("tools/run.exe", NEW));
        world.ledger.push(tracked(&remote("kubejs/e.js", NEW)));
        world.desired.push(remote("kubejs/e.js", NEW));
        let plan = world.plan();
        assert_eq!(item(&plan, "kubejs/d.js").unwrap().action, Action::Adopt);
        assert_eq!(item(&plan, "tools/run.exe").unwrap().action, Action::Skip);
        assert_eq!(plan.download_bytes, 3 * size_of(NEW));
    }

    #[test]
    fn a_backfilled_ledger_is_carried_into_the_plan() {
        let report = BackfillReport {
            version: version("v1"),
            unmodified: 1,
            modified: vec![],
            missing: vec!["config/kept.toml".into(), "Config/Chosen.toml".into()],
        };
        let mut world = World {
            established: Some(Established::Backfill),
            backfill: Some(report.clone()),
            ..World::default()
        };
        let mut kept = tracked(&remote("config/kept.toml", OLD));
        kept.kept_away = true;
        world.ledger.push(kept);
        world.desired.push(remote("config/kept.toml", OLD));
        world
            .ledger
            .push(tracked(&remote("config/chosen.toml", OLD)));
        world.desired.push(remote("config/chosen.toml", OLD));
        let same = remote("config/same.toml", OLD);
        world.ledger.push(tracked(&same));
        world.desired.push(same);
        world.disk.push(on_disk("config/same.toml", OLD));
        // 玩家这次在计划里选了保持不要，写法与报告里的大小写不同也认。
        world.choices.keep_missing.push("config/CHOSEN.toml".into());

        let plan = world.plan();
        assert_eq!(plan.backfill, Some(report));
        assert_eq!(plan.tracked_before, 2);
        for path in ["config/kept.toml", "config/chosen.toml"] {
            let listed = item(&plan, path).unwrap();
            assert_eq!(listed.action, Action::Keep, "{path}");
            assert_eq!(listed.notes, vec![ItemNote::KeptAway], "{path}");
            assert!(record(&plan, path).unwrap().kept_away, "{path}");
        }
        let after = &plan.ledger_after;
        assert_eq!(after.established, Lenient::Known(Established::Backfill));
        assert_eq!(after.established_at, 7);
        assert_eq!(
            after
                .files
                .iter()
                .map(|file| file.path.as_str())
                .collect::<Vec<_>>(),
            ["config/chosen.toml", "config/kept.toml", "config/same.toml"]
        );
        let unchanged = record(&plan, "config/same.toml").unwrap();
        assert_eq!(unchanged.from_version.as_deref(), Some("v1"));
        assert_eq!(unchanged.mtime_ms, Some(2));
        assert_eq!(plan.unchanged, 1);
    }

    #[test]
    fn the_ledger_after_points_at_the_target_version() {
        let mut world = World::default();
        world.desired.push(remote("config/a.toml", NEW));
        let plan = world.plan();
        let pack = &plan.ledger_after.pack;
        assert_eq!(pack.platform, Some(Platform::Modrinth));
        assert_eq!(pack.project_id.as_deref(), Some("PACK"));
        assert_eq!(pack.version, Some(version("v2")));
        assert_eq!(pack.sha512, Some("ab".repeat(64)));
        assert_eq!(pack.size, Some(4096));
        assert_eq!(pack.hash_source, Lenient::Known(HashSource::Computed));
        assert_eq!(
            pack.loader,
            Some(PackLoader {
                kind: PackLoaderKind::Fabric,
                version: "0.16.0".into(),
            })
        );
        assert_eq!(pack.extra.get("kept"), Some(&serde_json::json!(1)));
        assert_eq!(plan.from, Some(version("v1")));
        assert_eq!(plan.target, version("v2"));
        assert_eq!(
            plan.target_key,
            crate::pack_sync::model::VersionKey::Platform {
                version_id: "v2".into(),
                pack_sha512: "ab".repeat(64),
            }
        );
        assert_eq!(plan.line_change, LineChange::Same);
    }
}
