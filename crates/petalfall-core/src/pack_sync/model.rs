//! 对齐引擎在内存里用的类型：期望状态、盘上快照、平台归属、计划、确认理由与摘要。落盘的类型在 store.rs。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use petalfall_base::net_guard::HostPolicy;
use petalfall_modpack::sync_manifest::ReleaseStamp;
use petalfall_modpack::{
    OverrideEntry, PackLoader, PackLoaderKind, SafeRelativePath, SourceFormat,
};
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

/// 版本的标识：默认档是平台版本 id 加包文件的校验标识（优先 sha512，无 sha512 时退回 `sha1:<值>` 或空串）；
/// 签名档是单调纪元与序号。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionKey {
    Platform {
        version_id: String,
        pack_sha512: String,
    },
    Signed {
        epoch: u64,
        serial: u64,
    },
}

/// 开启「自动」时记下的工程归属快照，供来源信号核对归属是否变化。
/// 落盘时复用 [`super::store::AutoConsent`] 中的对应字段。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerSnapshot {
    /// Modrinth 团队 id。
    #[serde(default)]
    pub team_id: Option<String>,
    /// Modrinth 组织 id。
    #[serde(default)]
    pub organization_id: Option<String>,
    /// CurseForge 工程的作者 id 列表（升序）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub author_ids: Vec<u32>,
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
    /// 平台给出的包文件 SHA-512（小写十六进制）；CurseForge 平台不提供，为 `None`。
    pub sha512: Option<String>,
    pub size: u64,
    /// 下载包本体时是否允许挂载 CurseForge CDN 凭据；仅官方文件对象或 `/download-url` 地址为真，推导地址为假。
    pub send_cdn_credential: bool,
}

impl PackFile {
    /// 用于暂存目录名与版本标识的校验令牌：优先 sha512，缺失时退回 sha1。
    pub fn hash_token(&self) -> Option<&str> {
        self.sha512
            .as_deref()
            .filter(|hash| !hash.is_empty())
            .or_else(|| self.sha1.as_deref().filter(|hash| !hash.is_empty()))
    }
}

/// 一个文件从哪取。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileFetch {
    /// 清单里的远程文件，按顺序换地址。
    Remote { urls: Vec<String> },
    /// 自托管签名整合包文件：经受控路由按主机策略、SHA-256 与声明大小硬截断下载。
    Guarded {
        urls: Vec<String>,
        sha256: String,
        sha1: Option<String>,
        host_policy: Arc<HostPolicy>,
        /// 是否经 Modrinth 按 SHA-1 反查核实为平台文件；为假时归属记为整合包自带。
        platform_verified: bool,
    },
    /// CurseForge 清单里的远程文件：地址可能为空，下载阶段走平台兜底与认领副本。
    CurseForge {
        project_id: u32,
        file_id: u32,
        file_name: String,
        sub: &'static str,
        download_url: Option<String>,
    },
    /// 包里的覆盖文件（序号、条目名、落点、大小、CRC32，取自本地或远端读到的目录）。
    PackEntry(OverrideEntry),
}

/// 自托管签名整合包期望状态附带的绑定收尾元数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedDesired {
    pub pack_id: String,
    pub stamp: ReleaseStamp,
    pub manifest_url: String,
    /// 若清单声明了迁址且与当前地址不同，应用成功后将绑定迁至该新地址。
    pub moved_to: Option<String>,
    /// 本次确认通过后需并入 `confirmed_hosts` 的非平台主机。
    pub confirmed_hosts_add: Vec<String>,
    pub java_major: Option<u32>,
    /// 本次清单包含的全部可选组 id，应用成功后并入 `known_groups`。
    pub new_known_groups: Vec<String>,
    /// 本次生效的已选可选组 id，应用成功后写回 `groups`。
    pub new_selected_groups: Vec<String>,
    /// 换到新版本时这一版的更新说明（已过滤），写进更新记录。
    pub update_notes: Option<String>,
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
    /// 平台来源绑定；自托管签名档为 `None`。
    pub binding: Option<Binding>,
    /// 自托管签名档元数据；平台整合包为 `None`。
    pub signed: Option<SignedDesired>,
    pub version: VersionRef,
    pub pack: PackFile,
    /// 清单里的整合包名。
    pub name: String,
    pub minecraft: String,
    pub loader: Option<PackLoader>,
    pub recommended_ram_mb: Option<u32>,
    /// 新版本的包本身是哪种启动器的格式（见 [`SourceFormat`]），平台格式与自托管签名档为 `None`。就地更新照它
    /// 改写 modpack.json：作者换了打包方式时，诊断包里的格式说法跟着换。
    pub source_format: Option<SourceFormat>,
    /// 按 key 去重：覆盖文件压过同落点的远程文件，叠起来的覆盖层只留最上层。按 key 排序。
    pub files: Vec<DesiredFile>,
    /// 写回 modpack.json 的两个计数。
    pub remote_files: usize,
    pub override_files: usize,
}

impl DesiredState {
    pub fn is_signed(&self) -> bool {
        self.signed.is_some()
    }

    pub fn line(&self) -> PackLine {
        PackLine {
            minecraft: self.minecraft.clone(),
            loader: self.loader.as_ref().map(|loader| loader.kind),
        }
    }

    pub fn key(&self) -> VersionKey {
        if let Some(signed) = &self.signed {
            return VersionKey::Signed {
                epoch: signed.stamp.epoch,
                serial: signed.stamp.serial,
            };
        }
        let pack_sha512 = match (&self.pack.sha512, &self.pack.sha1) {
            (Some(sha512), _) if !sha512.is_empty() => sha512.clone(),
            (_, Some(sha1)) if !sha1.is_empty() => format!("sha1:{sha1}"),
            _ => String::new(),
        };
        VersionKey::Platform {
            version_id: self.version.version_id.clone(),
            pack_sha512,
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
    Content {
        path: String,
        rule: GateRule,
    },
    MassDelete {
        removed: usize,
        tracked: usize,
    },
    LargeDownload {
        bytes: u64,
    },
    LineChange {
        from: PackLine,
        to: PackLine,
    },
    Downgrade {
        older_mods: Vec<String>,
    },
    ModifiedAfterPublish {
        version_id: String,
    },
    NewDependency {
        platform: Platform,
        project_id: String,
        title: String,
        created_at: Option<String>,
        downloads: u64,
    },
    NewUploader {
        uploader_id: String,
    },
}

impl ConfirmReason {
    /// "content:<落点比较键>"、"mass_delete"、"large_download"、"line_change"、"downgrade"、
    /// "modified_after_publish"、"new_dependency:<平台>:<工程 id>"、"new_uploader:<上传者 id>"。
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
            ConfirmReason::NewDependency {
                platform,
                project_id,
                ..
            } => {
                let plat = match platform {
                    Platform::Modrinth => "modrinth",
                    Platform::CurseForge => "curseforge",
                };
                format!("new_dependency:{plat}:{project_id}")
            }
            ConfirmReason::NewUploader { uploader_id } => format!("new_uploader:{uploader_id}"),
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

/// 一次更新的暂存目录（sync-staging/<版本 id>-<包校验前 8 位>；无校验值时为 <版本 id>）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagingDir {
    pub root: PathBuf,
}

impl StagingDir {
    pub fn for_target(version_dir: &Path, desired: &DesiredState) -> Self {
        let dir_name = match desired.pack.hash_token() {
            Some(hash) => {
                let prefix: String = hash.chars().take(8).collect();
                format!("{}-{prefix}", desired.version.version_id)
            }
            None => desired.version.version_id.clone(),
        };
        Self {
            root: meta_dir(version_dir).join(SYNC_STAGING_DIR).join(dir_name),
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
    /// 没下完、先放过的资源文件数，启动前会再补。
    pub missing_assets: usize,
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
    /// 更新之后改用整合包的配置时换下的玩家文件，从旧到新。
    pub adopted_backups: Vec<String>,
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
    pub delay_24h: bool,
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
    /// 换游戏版本或加载器时没下完、先放过的资源文件数，启动前会再补；不换、续做与撤回都为 0。
    pub missing_assets: usize,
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
            (
                ConfirmReason::NewDependency {
                    platform: Platform::CurseForge,
                    project_id: "925200".into(),
                    title: "Example Mod".into(),
                    created_at: Some("2026-01-01T00:00:00Z".into()),
                    downloads: 120,
                },
                "new_dependency:curseforge:925200",
            ),
            (
                ConfirmReason::NewUploader {
                    uploader_id: "User99".into(),
                },
                "new_uploader:User99",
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
        let new_dep = ConfirmReason::NewDependency {
            platform: Platform::Modrinth,
            project_id: "AANobbMI".into(),
            title: "Sodium".into(),
            created_at: None,
            downloads: 50,
        };
        assert_eq!(
            serde_json::to_value(&new_dep).unwrap(),
            serde_json::json!({
                "kind": "new_dependency",
                "platform": "modrinth",
                "project_id": "AANobbMI",
                "title": "Sodium",
                "created_at": null,
                "downloads": 50,
            })
        );
        let new_uploader = ConfirmReason::NewUploader {
            uploader_id: "U1".into(),
        };
        assert_eq!(
            serde_json::to_value(&new_uploader).unwrap(),
            serde_json::json!({
                "kind": "new_uploader",
                "uploader_id": "U1",
            })
        );
    }

    #[test]
    fn staging_dir_and_version_key_tolerate_missing_sha512() {
        let version_dir = Path::new("D:/mc/versions/Pack");
        let make = |sha1: Option<&str>, sha512: Option<&str>| DesiredState {
            binding: Some(Binding {
                platform: Platform::CurseForge,
                project_id: "123".into(),
            }),
            signed: None,
            version: VersionRef {
                version_id: "456".into(),
                version_number: None,
                name: None,
                published_at: None,
            },
            pack: PackFile {
                url: String::new(),
                file_name: "pack.zip".into(),
                sha1: sha1.map(str::to_owned),
                sha512: sha512.map(str::to_owned),
                size: 10,
                send_cdn_credential: false,
            },
            name: "Pack".into(),
            minecraft: "1.21.1".into(),
            loader: None,
            recommended_ram_mb: None,
            source_format: None,
            files: Vec::new(),
            remote_files: 0,
            override_files: 0,
        };
        let with_sha1 = make(Some("0123456789abcdef"), None);
        assert_eq!(
            with_sha1.key(),
            VersionKey::Platform {
                version_id: "456".into(),
                pack_sha512: "sha1:0123456789abcdef".into(),
            }
        );
        assert_eq!(
            StagingDir::for_target(version_dir, &with_sha1).root,
            meta_dir(version_dir)
                .join(SYNC_STAGING_DIR)
                .join("456-01234567")
        );
        let no_hash = make(None, None);
        assert_eq!(
            no_hash.key(),
            VersionKey::Platform {
                version_id: "456".into(),
                pack_sha512: String::new(),
            }
        );
        assert_eq!(
            StagingDir::for_target(version_dir, &no_hash).root,
            meta_dir(version_dir).join(SYNC_STAGING_DIR).join("456")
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
