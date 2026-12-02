//! 对齐引擎在内存里用的类型：期望状态、盘上快照、平台归属、计划、确认理由与摘要。落盘的类型在 store.rs。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use petalfall_modpack::{OverrideEntry, PackLoader, PackLoaderKind, SafeRelativePath};
use petalfall_modplatform::Platform;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

use super::hash::{Checksum, FileMark};
use super::policy::{FilePolicy, GateRule};
use super::store::{
    DelistSignal, Established, FileOrigin, FollowLevel, JournalKind, Lenient, PauseReason,
    Provenance, SYNC_STAGING_DIR, SyncState, meta_dir,
};
use crate::modpack_follow::ModpackVersionBrief;
use crate::pack_landing::fold_case;

/// 落点的比较键：`pack_landing::fold_case`。账本的键、「在不在账本里」、计划里的增删配对都按它比。
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub struct PathKey(String);

impl PathKey {
    pub fn of(path: &str) -> Self {
        Self(fold_case(path))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 实例跟随的平台工程，取自 modpack.json 的 platform 与 project_id。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub platform: Platform,
    pub project_id: String,
}

/// 一个整合包版本怎么称呼。也进账本、日志与更新记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionRef {
    pub version_id: String,
    #[serde(default)]
    pub version_number: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    /// 平台给的发布时刻原文（RFC 3339）；导入时不知道为 None。
    #[serde(default)]
    pub published_at: Option<String>,
}

/// 版本的标识：默认档是平台版本 id 加包文件的 sha512。进阶档以后另加一种。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionKey {
    Platform {
        version_id: String,
        pack_sha512: String,
    },
}

/// 版本线：游戏版本加加载器种类，不含加载器版本。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackLine {
    pub minecraft: String,
    pub loader: Option<PackLoaderKind>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineChange {
    Same,
    /// 同一条线，只是加载器版本变了：随更新任务自动完成，不单独确认。
    LoaderVersion {
        from: String,
        to: String,
    },
    /// 换了游戏版本或加载器种类：要确认。`loader_from`、`loader_to` 是当前与目标的加载器版本（没有加载器为 None），
    /// 由 `line_change` 从账本的包记录与目标状态里取，命令层填 `PlanLineDto.loader_from / loader_to` 时用；
    /// `Same` 与 `LoaderVersion` 两种情况命令层从 `LoaderVersion` 的两端或应用后的包记录取。
    Line {
        from: PackLine,
        to: PackLine,
        loader_from: Option<String>,
        loader_to: Option<String>,
    },
}

/// 包文件本身。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackFile {
    pub url: String,
    pub file_name: String,
    pub sha1: Option<String>,
    pub sha512: String,
    pub size: u64,
}

/// 一个文件从哪取。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileFetch {
    /// 清单里的远程文件，按顺序换地址。
    Remote { urls: Vec<String> },
    /// 包里的覆盖文件（序号、条目名、落点、大小、CRC32，取自本地或远端读到的目录）。
    PackEntry(OverrideEntry),
}

/// 落樱在导入时会改写的文件（options.txt 与三份模组默认设置）改写之后是什么样。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rewrite {
    Same,
    Changed { checksum: Checksum, size: u64 },
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesiredFile {
    pub key: PathKey,
    pub path: SafeRelativePath,
    pub origin: FileOrigin,
    pub policy: FilePolicy,
    /// 整合包声明的校验值：远程文件为 sha1，覆盖文件为 crc32。
    pub pack: Checksum,
    pub size: u64,
    /// 远程文件清单里的 sha512；覆盖文件为 None。
    pub sha512: Option<String>,
    pub fetch: FileFetch,
    /// 清单里 env.client 为 optional。
    pub optional: bool,
    /// 只有改写集合里的文件有值，由适配读那几个条目的字节算出。
    pub rewrite: Option<Rewrite>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesiredState {
    pub binding: Binding,
    pub version: VersionRef,
    pub pack: PackFile,
    /// 清单里的整合包名。
    pub name: String,
    pub minecraft: String,
    pub loader: Option<PackLoader>,
    pub recommended_ram_mb: Option<u32>,
    /// 按 key 去重：覆盖文件压过同落点的远程文件，叠起来的覆盖层只留最上层。按 key 排序。
    pub files: Vec<DesiredFile>,
    /// 写回 modpack.json 的两个计数。
    pub remote_files: usize,
    pub override_files: usize,
}

impl DesiredState {
    pub fn line(&self) -> PackLine {
        PackLine {
            minecraft: self.minecraft.clone(),
            loader: self.loader.as_ref().map(|loader| loader.kind),
        }
    }

    pub fn key(&self) -> VersionKey {
        VersionKey::Platform {
            version_id: self.version.version_id.clone(),
            pack_sha512: self.pack.sha512.clone(),
        }
    }
}

/// 盘上一个文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskFile {
    /// 盘上的实际写法（正斜杠，相对实例目录，不含 .disabled）。
    pub path: String,
    /// 以 `<path>.disabled` 存在。
    pub disabled: bool,
    pub size: u64,
    pub mtime_ms: Option<i64>,
    /// 按请求的算法算出（三份模组默认设置先去掉 filled-options.json 记着的行）；大小与修改时间都与账本一致时直接取账本的 written。
    pub checksum: Checksum,
    /// 请求了才算。
    pub sha1: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiskSnapshot {
    pub files: HashMap<PathKey, DiskFile>,
    /// mods/ 下一层既不在账本、也不在期望状态里的 .jar 与 .jar.disabled 个数。
    pub extra_mods: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AttributionSide {
    Desired,
    Ledger,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttributionRequest {
    pub key: PathKey,
    pub side: AttributionSide,
    pub sha512: String,
    /// 下载地址在 cdn.modrinth.com 上（只看主机不够，还要反查得到）。
    pub on_platform_cdn: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attribution {
    pub project_id: String,
    pub version_id: String,
    pub title: Option<String>,
    pub published_at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Attributions {
    pub desired: HashMap<PathKey, Attribution>,
    pub ledger: HashMap<PathKey, Attribution>,
}

/// 计划前玩家的选择。路径取计划或补账报告里给出的写法。
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct PlanChoices {
    /// 补账时盘上没有的文件：补回。
    #[serde(default)]
    pub restore_missing: Vec<String>,
    /// 补账时盘上没有的文件：保持不要（账本里记 kept_away）。
    #[serde(default)]
    pub keep_missing: Vec<String>,
    /// 玩家改过的 soft 文件：改用整合包的（玩家的进玩家备份）。
    #[serde(default)]
    pub adopt_pack: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StashClass {
    Pack,
    Player,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// 盘上没有，放入。
    Add,
    /// 盘上有，旧的进备份，放入新的。
    Replace { stash: StashClass },
    /// 账本里有、新版没有、没被改过：进整合包备份。
    Remove,
    /// 账本里有、新版没有，但玩家改过或属于不删的策略：留在原处，移出账本。
    Unlink,
    /// 不在账本、盘上同名同内容：只记账。
    Adopt,
    /// 不动，但要在摘要里提一句。
    Keep,
    /// 不放：其余路径里的可执行类文件、改写后为空的 options.txt、玩家选了保持不要的。
    Skip,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemNote {
    PlayerModified,
    SoftKept,
    NotPlaced(GateRule),
    Gate(GateRule),
    DisabledKept,
    DisabledInherited,
    DisabledMaybeReenabled,
    KeptAway,
    Missing,
    Older,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanItem {
    pub key: PathKey,
    /// 落盘写法：盘上已有的用盘上写法，新增的用期望写法（不含 .disabled）。
    pub path: String,
    pub action: Action,
    pub policy: FilePolicy,
    pub origin: FileOrigin,
    pub provenance: Provenance,
    pub project_id: Option<String>,
    pub title: Option<String>,
    /// 以停用名落地或存在。
    pub as_disabled: bool,
    /// 落地后应有的整合包校验值（Add、Replace、Adopt）；其余为 None。
    pub expect: Option<Checksum>,
    pub size: u64,
    pub notes: Vec<ItemNote>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackfillReport {
    pub version: VersionRef,
    pub unmodified: usize,
    pub modified: Vec<String>,
    /// 盘上没有、要玩家选「补回」或「保持不要」的。
    pub missing: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub from: Option<VersionRef>,
    pub target: VersionRef,
    pub target_key: VersionKey,
    pub line_change: LineChange,
    /// 只列有动作或有提示的文件，按 key 排序。
    pub items: Vec<PlanItem>,
    pub unchanged: usize,
    /// 应用前账本里的文件数（kept_away 的不算），「一次删除超过一半」的分母。
    pub tracked_before: usize,
    /// 要下载的远程文件字节（Add、Replace 里来源为远程的）。
    pub download_bytes: u64,
    /// 应用成功后的账本；written、size、mtime 等落地后才知道的由 apply 补齐。
    pub ledger_after: SyncState,
    pub backfill: Option<BackfillReport>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ConfirmReason {
    Content { path: String, rule: GateRule },
    MassDelete { removed: usize, tracked: usize },
    LargeDownload { bytes: u64 },
    LineChange { from: PackLine, to: PackLine },
    Downgrade { older_mods: Vec<String> },
    ModifiedAfterPublish { version_id: String },
}

impl ConfirmReason {
    /// "content:<落点比较键>"、"mass_delete"、"large_download"、"line_change"、"downgrade"、"modified_after_publish"。
    pub fn key(&self) -> String {
        match self {
            ConfirmReason::Content { path, .. } => {
                format!("content:{}", PathKey::of(path).as_str())
            }
            ConfirmReason::MassDelete { .. } => "mass_delete".to_owned(),
            ConfirmReason::LargeDownload { .. } => "large_download".to_owned(),
            ConfirmReason::LineChange { .. } => "line_change".to_owned(),
            ConfirmReason::Downgrade { .. } => "downgrade".to_owned(),
            ConfirmReason::ModifiedAfterPublish { .. } => "modified_after_publish".to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlanMod {
    pub path: String,
    pub file_name: String,
    pub project_id: Option<String>,
    pub title: Option<String>,
    pub provenance: Provenance,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PlanCounts {
    pub add: usize,
    pub update: usize,
    pub remove: usize,
    pub unlink: usize,
    pub adopt: usize,
    pub keep: usize,
    pub unchanged: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PlanSummary {
    pub counts: PlanCounts,
    pub added: Vec<PlanMod>,
    pub updated: Vec<PlanMod>,
    pub removed: Vec<PlanMod>,
    /// 降级时会变旧的 Mod。
    pub older: Vec<PlanMod>,
    /// 整合包自己带的文件（新增或变更），逐个列名。
    pub bundled_changed: Vec<String>,
    pub scripts_changed: usize,
    /// 玩家改过、这次进玩家备份后换回的受管文件。
    pub player_replaced: Vec<String>,
    /// 玩家改过的 soft 文件：保留玩家的，整合包有新版。
    pub soft_kept: Vec<String>,
    /// 其余路径里落樱没有放的可执行类文件。
    pub not_placed: Vec<String>,
    pub disabled_kept: usize,
    pub disabled_maybe_reenabled: Vec<String>,
    pub extra_mods: usize,
    /// 这个工程最近有版本被撤下（subscription.json 里有下架信号）。
    pub recently_delisted: bool,
}

/// 一次更新的暂存目录（sync-staging/<版本 id>-<包 sha512 前 8 位>）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagingDir {
    pub root: PathBuf,
}

impl StagingDir {
    pub fn for_target(version_dir: &Path, desired: &DesiredState) -> Self {
        let sha_prefix: String = desired.pack.sha512.chars().take(8).collect();
        Self {
            root: meta_dir(version_dir)
                .join(SYNC_STAGING_DIR)
                .join(format!("{}-{sha_prefix}", desired.version.version_id)),
        }
    }

    /// root/pack.mrpack
    pub fn pack_path(&self) -> PathBuf {
        self.root.join("pack.mrpack")
    }

    /// root/files/<sha1(key) 前 16 位>.bin。按比较键的哈希扁平命名：路径短，也不会被加载器或资源包扫描读到。
    pub fn blob_path(&self, key: &PathKey) -> PathBuf {
        let digest: String = Sha1::digest(key.as_str().as_bytes())
            .iter()
            .take(8)
            .map(|b| format!("{b:02x}"))
            .collect();
        self.root.join("files").join(format!("{digest}.bin"))
    }

    /// 相对 .petalfall 的写法，进应用日志。
    pub fn meta_relative(&self, path: &Path) -> String {
        let meta = self
            .root
            .parent()
            .and_then(Path::parent)
            .expect("暂存目录总在 .petalfall/sync-staging/ 之下");
        path.strip_prefix(meta)
            .expect("只为本暂存目录里的文件求相对写法")
            .components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedFile {
    pub blob: PathBuf,
    /// 暂存区里这份的样子（改写之后）。
    pub mark: FileMark,
    /// 记进账本 written 的校验值，算法同 DesiredFile.pack（改写过的按改写后的字节算）。
    pub written: Checksum,
    /// 远程文件同清单；覆盖文件里的 .jar、.zip 另算；其余为 None。
    pub sha1: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StagedSet {
    pub files: HashMap<PathKey, StagedFile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoaderPrep {
    /// 要占住的自然版本目录（原版与加载器）。
    pub natural_versions: Vec<String>,
    /// 按导入同一套规则生成的实例版本 JSON，已写进暂存区。
    pub staged_instance_json: PathBuf,
    pub mark: FileMark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinishMode {
    Complete,
    Revert,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingApply {
    pub kind: Lenient<JournalKind>,
    pub from: Option<VersionRef>,
    pub to: VersionRef,
    pub created_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackBackupInfo {
    pub backup_id: String,
    pub version: VersionRef,
    pub bytes: u64,
    pub created_at: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BackupUsage {
    pub pack: Vec<PackBackupInfo>,
    pub player_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollbackTarget {
    pub pack_backup: String,
    /// 同一次更新的玩家备份；那次没换下玩家的文件、或已被清掉时为 None。
    pub player_backup: Option<String>,
    pub version: VersionRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupClear {
    Pack,
    Player,
    All,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionChoice {
    pub brief: ModpackVersionBrief,
    /// 平台标签与当前版本线相符（只作预筛，开工时以清单复核）。
    pub same_line: bool,
    pub current: bool,
    /// 发布时刻晚于当前版本。
    pub newer: bool,
    pub modified_after_publish: bool,
}

/// 账本里、落在 mods/ 顶层的 Mod。path 与 file_name 都是启用态写法（不含 .disabled）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedMod {
    pub path: String,
    pub file_name: String,
    pub disabled: bool,
    pub modified: bool,
    pub project_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncStatus {
    pub established: Option<Lenient<Established>>,
    pub binding: Option<Binding>,
    pub current: Option<VersionRef>,
    pub loader: Option<PackLoader>,
    pub minecraft: Option<String>,
    pub pack_sha512_known: bool,
    pub level: FollowLevel,
    pub paused: Option<Lenient<PauseReason>>,
    pub delisted: Option<DelistSignal>,
    pub modified_versions: Vec<String>,
    pub pending: Option<PendingApply>,
    pub backups: BackupUsage,
    pub rollback_target: Option<RollbackTarget>,
    pub managed_mods: Vec<ManagedMod>,
}

/// 更新任务开工前取好的目标：占用基底要先知道自然版本目录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateTarget {
    pub desired: DesiredState,
    pub natural_versions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateRequest {
    pub digest: String,
    pub confirmed: Vec<String>,
    pub choices: PlanChoices,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedUpdate {
    pub plan: Plan,
    pub summary: PlanSummary,
    pub reasons: Vec<ConfirmReason>,
    pub digest: String,
    pub pack_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncOutcome {
    pub version: VersionRef,
    pub history_id: String,
    pub loader_changed: bool,
    pub backup_ids: Vec<String>,
    /// 续做或撤回时两次核对都对不上、移出账本的文件。
    pub unlinked: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CurrentVisibility {
    Listed,
    HiddenByAuthor,
    VersionGone,
    ProjectGone,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_keys_fold_case() {
        assert_eq!(
            PathKey::of("Mods/Sodium.JAR"),
            PathKey::of("mods/sodium.jar")
        );
        assert_eq!(PathKey::of("mods/a.jar").as_str(), "mods/a.jar");
    }

    #[test]
    fn confirm_reason_keys() {
        let line = PackLine {
            minecraft: "1.21.1".into(),
            loader: Some(PackLoaderKind::Fabric),
        };
        for (reason, key) in [
            (
                ConfirmReason::Content {
                    path: "Config/Run.EXE".into(),
                    rule: GateRule::ExecutableExt,
                },
                "content:config/run.exe",
            ),
            (
                ConfirmReason::MassDelete {
                    removed: 3,
                    tracked: 4,
                },
                "mass_delete",
            ),
            (ConfirmReason::LargeDownload { bytes: 1 }, "large_download"),
            (
                ConfirmReason::LineChange {
                    from: line.clone(),
                    to: line,
                },
                "line_change",
            ),
            (ConfirmReason::Downgrade { older_mods: vec![] }, "downgrade"),
            (
                ConfirmReason::ModifiedAfterPublish {
                    version_id: "abc".into(),
                },
                "modified_after_publish",
            ),
        ] {
            assert_eq!(reason.key(), key);
        }
    }

    #[test]
    fn confirm_reasons_serialize_with_their_kind() {
        let reason = ConfirmReason::Content {
            path: "config/a.exe".into(),
            rule: GateRule::ExecutableExt,
        };
        assert_eq!(
            serde_json::to_value(&reason).unwrap(),
            serde_json::json!({ "kind": "content", "path": "config/a.exe", "rule": "executable_ext" })
        );
    }

    #[test]
    fn staging_paths_are_flat_and_relative_to_the_meta_dir() {
        let version_dir = Path::new("D:/mc/versions/Pack");
        let staging = StagingDir {
            root: meta_dir(version_dir)
                .join(SYNC_STAGING_DIR)
                .join("AbCd1234-0123abcd"),
        };
        assert_eq!(
            staging.meta_relative(&staging.pack_path()),
            "sync-staging/AbCd1234-0123abcd/pack.mrpack"
        );
        let blob = staging.blob_path(&PathKey::of("mods/a.jar"));
        let relative = staging.meta_relative(&blob);
        let name = relative
            .strip_prefix("sync-staging/AbCd1234-0123abcd/files/")
            .unwrap();
        assert_eq!(name.len(), "0123456789abcdef.bin".len());
        assert!(name.ends_with(".bin"));
        // 大小写不同的同一落点进同一份暂存。
        assert_eq!(blob, staging.blob_path(&PathKey::of("MODS/A.jar")));
    }
}
