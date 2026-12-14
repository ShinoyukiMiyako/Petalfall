//! 就地更新的落盘：订阅绑定、归属账本、应用日志、更新记录、备份记录。全是新文件，旧版本不读，不加数据格式号。
//! 时刻字段（`at`、`created_at`、`seen_at`、`established_at`）一律 Unix 毫秒，取 `instance_install::now_millis()`。
//! 每份都带自己的格式号，永远是 1、以后不升：要做不兼容的改动就换文件名。顶层与逐条记录都原样保留不认识的键；
//! 引擎自己的枚举存成字符串，不认识的取值原样写回（Lenient）。读不懂照实报 json_file_invalid。

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use petalfall_instance::PETALFALL_META_DIR;
use petalfall_modpack::{PackLoader, PackLoaderKind};
use petalfall_modplatform::Platform;
use serde::de::{DeserializeOwned, IntoDeserializer};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

use super::hash::{Checksum, FileMark};
use super::model::{OwnerSnapshot, PathKey, VersionRef};
use super::policy::{FilePolicy, policy_for};
use crate::error::{CoreError, Result};
use crate::modpack::InstanceModpack;

pub const SUBSCRIPTION_FORMAT: u32 = 1;
pub const SYNC_STATE_FORMAT: u32 = 1;
pub const SYNC_JOURNAL_FORMAT: u32 = 1;
pub const SYNC_HISTORY_FORMAT: u32 = 1;
pub const SYNC_BACKUP_FORMAT: u32 = 1;

pub const SUBSCRIPTION_FILE: &str = "subscription.json";
pub const SYNC_STATE_FILE: &str = "sync-state.json";
pub const SYNC_JOURNAL_FILE: &str = "sync-journal.json";
pub const SYNC_HISTORY_FILE: &str = "sync-history.json";
pub const SYNC_BACKUPS_DIR: &str = "sync-backups";
pub const SYNC_STAGING_DIR: &str = "sync-staging";
pub const BACKUP_RECORD_FILE: &str = "backup.json";
pub const HISTORY_KEEP: usize = 50;

type Extra = BTreeMap<String, serde_json::Value>;

/// 落盘的枚举：认得的读成 Known，不认得的（更新的版本加的）原样留着写回。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lenient<T> {
    Known(T),
    Unknown(String),
}

impl<T> Lenient<T> {
    pub fn known(&self) -> Option<&T> {
        match self {
            Lenient::Known(value) => Some(value),
            Lenient::Unknown(_) => None,
        }
    }
}

impl<T: Serialize> Serialize for Lenient<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Lenient::Known(value) => value.serialize(serializer),
            Lenient::Unknown(raw) => serializer.serialize_str(raw),
        }
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Lenient<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        let spelled: serde::de::value::StrDeserializer<'_, serde::de::value::Error> =
            raw.as_str().into_deserializer();
        Ok(match T::deserialize(spelled) {
            Ok(value) => Lenient::Known(value),
            Err(_) => Lenient::Unknown(raw),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FollowLevel {
    None,
    Prompt,
    Auto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Platform,
    Signed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseReason {
    Rollback,
    Downgrade,
    Delisted,
    TeamChanged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DelistKind {
    Version,
    Project,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Established {
    Import,
    Backfill,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HashSource {
    Computed,
    PlatformNow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileOrigin {
    Remote,
    Override,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    Platform,
    Bundled,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JournalKind {
    Update,
    Rollback,
    /// 把更新时保留下来的配置换成整合包当前版本里的内容，版本不变。
    Adopt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupClass {
    Pack,
    Player,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupOrigin {
    Update,
    Rollback,
    /// 只有 player 类；`replaced_by` 是当时的版本，回到上一版时与换成这一版的那次更新一起放回。
    Adopt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryKind {
    Update,
    Rollback,
    Finish,
    Revert,
    Adopt,
}

/// subscription.json。没有这个文件的平台实例按「提示」，本地文件导入的按「不跟随」。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subscription {
    pub format: u32,
    pub source: Lenient<SourceKind>,
    pub level: Lenient<FollowLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<StoredLine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_seen_published_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<Pause>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delisted: Option<DelistSignal>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modified_versions: Vec<ModifiedVersion>,
    /// 开启「自动」时写。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_consent: Option<AutoConsent>,
    /// 「新版本发布满 24 小时再自动应用」。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub delay_24h: bool,
    /// 下架卡上选了「仍然按现有文件启动」，到这个时刻（Unix 毫秒）之前不再问。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub takedown_ack_until_ms: Option<u64>,
    /// 与 `takedown_ack_until_ms` 绑定的下架版本 id；换版本或清除下架信号后不再沿用。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub takedown_ack_version_id: Option<String>,
    /// 最近一次放行启动时实例所在的版本 id（判断「用这一版启动过没有」）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launched_version_id: Option<String>,
    /// 平台把该版本标记为恶意软件时记下的版本 id。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform_malware_version_id: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Subscription {
    /// 平台来源、「提示」级别，其余为空。
    pub fn platform_default() -> Self {
        Self {
            format: SUBSCRIPTION_FORMAT,
            source: Lenient::Known(SourceKind::Platform),
            level: Lenient::Known(FollowLevel::Prompt),
            line: None,
            latest_seen_published_at: None,
            paused: None,
            delisted: None,
            modified_versions: Vec::new(),
            auto_consent: None,
            delay_24h: false,
            takedown_ack_until_ms: None,
            takedown_ack_version_id: None,
            launched_version_id: None,
            platform_malware_version_id: None,
            extra: Extra::new(),
        }
    }

    /// 清空下架 7 天确认期及其绑定的版本 id，防止跨版本静默跳过下架告警。
    pub fn clear_takedown_ack(&mut self) {
        self.takedown_ack_until_ms = None;
        self.takedown_ack_version_id = None;
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredLine {
    pub minecraft: String,
    #[serde(default)]
    pub loader: Option<Lenient<PackLoaderKind>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pause {
    pub reason: Lenient<PauseReason>,
    pub at: u64,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DelistSignal {
    pub kind: Lenient<DelistKind>,
    pub version_id: String,
    pub seen_at: u64,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModifiedVersion {
    pub version_id: String,
    pub recorded_sha512: String,
    pub seen_sha512: String,
    pub seen_at: u64,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoConsent {
    pub at: u64,
    #[serde(default)]
    pub team_id: Option<String>,
    #[serde(default)]
    pub organization_id: Option<String>,
    #[serde(default)]
    pub members: Vec<String>,
    /// CurseForge 工程的作者 id 列表（升序）；Modrinth 为空。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub author_ids: Vec<u32>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl AutoConsent {
    /// 取出用于来源信号核对的工程归属快照视图。
    pub fn owner_snapshot(&self) -> OwnerSnapshot {
        OwnerSnapshot {
            team_id: self.team_id.clone(),
            organization_id: self.organization_id.clone(),
            author_ids: self.author_ids.clone(),
        }
    }
}

/// sync-state.json：归属账本。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncState {
    pub format: u32,
    pub established: Lenient<Established>,
    pub established_at: u64,
    pub pack: PackRecord,
    pub files: Vec<LedgerFile>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl SyncState {
    /// 按落点比较键索引。
    pub fn index(&self) -> HashMap<PathKey, &LedgerFile> {
        self.files
            .iter()
            .map(|file| (PathKey::of(&file.path), file))
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackRecord {
    pub platform: Option<Platform>,
    pub project_id: Option<String>,
    /// 当前对齐到的版本；认不出来源的本地文件为 None。
    pub version: Option<VersionRef>,
    /// 包文件的 sha512 与大小。
    pub sha512: Option<String>,
    pub size: Option<u64>,
    /// 导入时自己算的，还是补账时信的平台此刻给的。
    pub hash_source: Lenient<HashSource>,
    pub minecraft: String,
    pub loader: Option<PackLoader>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// 包记录 `extra` 里的键：值为真表示平台答复过没有这个包文件，打开整合包卡时不再问。
const PACK_UNMATCHED_KEY: &str = "unmatched";

impl PackRecord {
    /// 平台是否答复过没有这个包文件。
    pub(crate) fn is_unmatched(&self) -> bool {
        self.extra
            .get(PACK_UNMATCHED_KEY)
            .and_then(serde_json::Value::as_bool)
            == Some(true)
    }

    pub(crate) fn mark_unmatched(&mut self) {
        self.extra
            .insert(PACK_UNMATCHED_KEY.to_owned(), true.into());
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerFile {
    /// 盘上的写法（正斜杠，相对实例目录，不含 .disabled）。
    pub path: String,
    pub origin: Lenient<FileOrigin>,
    pub policy: Lenient<FilePolicy>,
    /// 整合包声明的校验值与大小：远程文件 sha1，覆盖文件 crc32。
    pub pack: Checksum,
    pub pack_size: u64,
    /// 落樱写下时（含自己改写之后）的校验值与大小，算法同 pack。判「玩家改没改过」用它。
    pub written: Checksum,
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtime_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha512: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha1: Option<String>,
    pub provenance: Lenient<Provenance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_id: Option<String>,
    /// 来自哪个整合包版本 id；认不出来源的本地文件为 None。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_version: Option<String>,
    /// 补账时玩家选了「保持不要」。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub kept_away: bool,
    #[serde(flatten)]
    pub extra: Extra,
}

impl LedgerFile {
    /// 判定时用的策略：记的是其余路径时按现行目录规则再判一次，记的是别的已知策略照用。目录规则后来把某个位置
    /// 收进受管时，旧版本写下的账本还记着其余路径，照它判的话整合包删掉的旧文件会留在盘上并移出账本，缺了也不在
    /// 启动前补回。认不出的（更新的版本写下的）不重判，按其余路径算：不覆盖、不删除，最不会伤到玩家的文件。
    pub fn effective_policy(&self) -> FilePolicy {
        match self.policy.known() {
            Some(FilePolicy::Other) => policy_for(&self.path),
            Some(policy) => *policy,
            None => FilePolicy::Other,
        }
    }
}

/// sync-journal.json：应用日志。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyJournal {
    pub format: u32,
    pub update_id: String,
    pub task_id: String,
    pub kind: Lenient<JournalKind>,
    pub created_at: u64,
    pub from_version: Option<VersionRef>,
    pub to_version: VersionRef,
    pub steps: Vec<JournalStep>,
    /// 应用前的账本（老实例补账得出的也在这里）；撤回时写回它。
    pub ledger_before: Option<SyncState>,
    pub ledger_after: SyncState,
    pub modpack_before: InstanceModpack,
    pub modpack_after: InstanceModpack,
    /// 做完后追加的那条记录。
    pub history: HistoryEntry,
    /// 这次写的备份 id；撤回时删掉。
    pub backup_ids: Vec<String>,
    /// 这次换掉的三份模组默认设置：完成后从 filled-options.json 里去掉它们的记录。
    #[serde(default)]
    pub refreshed_mod_defaults: Vec<String>,
    /// 回到上一版放回的模组默认设置原本在 filled-options.json 里的补行记账：完成后随文件一起写回。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub restored_mod_defaults: BTreeMap<String, Vec<String>>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// 应用日志 `extra` 中标记本次操作属于自托管签名整合包的键名（不写出 `modpack.json`）。
pub(crate) const JOURNAL_SIGNED_KEY: &str = "signed";
/// 应用日志 `extra` 中保存签名档更新结算元数据的键名，供中断后 `finish_modpack_update(Complete)` 完整结算。
pub(crate) const JOURNAL_SIGNED_SETTLE_KEY: &str = "signed_settle";

/// 持久化到 `ApplyJournal.extra["signed_settle"]` 的签名档更新结算元数据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SignedSettlePayload {
    pub stamp: petalfall_modpack::sync_manifest::ReleaseStamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_to: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub confirmed_hosts_add: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_memory_mb: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub java_major: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub new_known_groups: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub new_selected_groups: Vec<String>,
}

impl ApplyJournal {
    /// 是否属于自托管签名整合包的更新或回滚（不写入 `modpack.json`）。
    pub(crate) fn is_signed(&self) -> bool {
        self.extra
            .get(JOURNAL_SIGNED_KEY)
            .and_then(serde_json::Value::as_bool)
            == Some(true)
    }

    /// 取出日志中携带的签名档更新结算元数据（若存在且格式有效）。
    pub(crate) fn signed_settle(&self) -> Option<SignedSettlePayload> {
        let value = self.extra.get(JOURNAL_SIGNED_SETTLE_KEY)?;
        serde_json::from_value(value.clone()).ok()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalStep {
    /// 相对实例目录的正斜杠路径，或 steps::INSTANCE_JSON_TARGET。
    pub target: String,
    /// 应用前盘上的样子；None 表示原本没有。
    pub before: Option<FileMark>,
    /// 应用后应有的样子；None 表示应当不在。
    pub after: Option<FileMark>,
    /// before 改名去的位置，相对 .petalfall（sync-backups/<id>/blobs/<n>.bak）。
    #[serde(default)]
    pub stash: Option<String>,
    /// after 从哪改名过来，相对 .petalfall（暂存区或备份区）。
    #[serde(default)]
    pub staged: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// sync-backups/<备份 id>/backup.json。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupRecord {
    pub format: u32,
    pub backup_id: String,
    pub update_id: String,
    pub class: Lenient<BackupClass>,
    pub origin: Lenient<BackupOrigin>,
    pub created_at: u64,
    /// 换下来的这些文件属于哪个整合包版本（pack 类）。
    pub version: Option<VersionRef>,
    /// 换成了哪个版本。
    pub replaced_by: Option<String>,
    pub files: Vec<BackupFile>,
    /// 那次更新新放进实例、原本没有的落点：回到上一版时移走。按账本写法记（停用着落地的也不带 `.disabled`）。
    #[serde(default)]
    pub added: Vec<String>,
    /// pack 类才有：那次更新之前的账本、modpack.json 与版本 JSON。
    #[serde(default)]
    pub ledger_before: Option<SyncState>,
    #[serde(default)]
    pub modpack_before: Option<InstanceModpack>,
    #[serde(default)]
    pub instance_json_blob: Option<String>,
    /// 换下或删掉之前 filled-options.json 里与这些模组默认设置相关的补行记账，记在更新的 pack 类与改用配置的
    /// player 类上；回到上一版放回旧文件时一并恢复，免得启动器当初补的行被当成玩家改过。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub filled_lines_before: BTreeMap<String, Vec<String>>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupFile {
    pub path: String,
    pub blob: String,
    pub mark: FileMark,
    #[serde(default)]
    pub disabled: bool,
    #[serde(flatten)]
    pub extra: Extra,
}

/// sync-history.json。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncHistory {
    pub format: u32,
    pub entries: Vec<HistoryEntry>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: String,
    pub at: u64,
    pub kind: Lenient<HistoryKind>,
    pub from: Option<VersionRef>,
    pub to: VersionRef,
    #[serde(default)]
    pub minecraft_from: Option<String>,
    #[serde(default)]
    pub minecraft_to: Option<String>,
    #[serde(default)]
    pub loader_from: Option<PackLoader>,
    #[serde(default)]
    pub loader_to: Option<PackLoader>,
    #[serde(default)]
    pub added: Vec<HistoryMod>,
    #[serde(default)]
    pub updated: Vec<HistoryMod>,
    #[serde(default)]
    pub removed: Vec<HistoryMod>,
    #[serde(default)]
    pub bundled_changed: Vec<String>,
    #[serde(default)]
    pub scripts_changed: usize,
    #[serde(default)]
    pub player_backed_up: Vec<String>,
    #[serde(default)]
    pub soft_kept: Vec<String>,
    #[serde(default)]
    pub not_placed: Vec<String>,
    #[serde(default)]
    pub unlinked: Vec<String>,
    #[serde(default)]
    pub disabled_maybe_reenabled: Vec<String>,
    #[serde(default)]
    pub backup_ids: Vec<String>,
    /// 服主为 `to` 这一版写的更新说明（已过滤）；只有自托管签名整合包的更新才有。
    #[serde(default)]
    pub update_notes: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryMod {
    pub path: String,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    pub provenance: Lenient<Provenance>,
    #[serde(flatten)]
    pub extra: Extra,
}

// ---- 读写（全部 atomic_write；读不懂报 CoreError::JsonFileInvalid） ----

/// 实例的元数据目录 `<实例目录>/.petalfall`。
pub fn meta_dir(version_dir: &Path) -> PathBuf {
    version_dir.join(PETALFALL_META_DIR)
}

pub fn backup_dir(version_dir: &Path, backup_id: &str) -> PathBuf {
    meta_dir(version_dir).join(SYNC_BACKUPS_DIR).join(backup_id)
}

pub async fn load_subscription(version_dir: &Path) -> Result<Option<Subscription>> {
    read_json(&meta_dir(version_dir).join(SUBSCRIPTION_FILE)).await
}

/// 进程内按文件路径排队：实例页的新版本检查不占实例，可能与更新任务同时改这一份。没有文件时从
/// [`Subscription::platform_default`] 起，改完写回。
pub async fn update_subscription<R>(
    version_dir: &Path,
    f: impl FnOnce(&mut Subscription) -> R,
) -> Result<R> {
    let path = meta_dir(version_dir).join(SUBSCRIPTION_FILE);
    let _turn = lock_file(&path).await;
    let mut subscription = read_json(&path)
        .await?
        .unwrap_or_else(Subscription::platform_default);
    let result = f(&mut subscription);
    write_json(&path, &subscription).await?;
    Ok(result)
}

pub async fn load_state(version_dir: &Path) -> Result<Option<SyncState>> {
    read_json(&meta_dir(version_dir).join(SYNC_STATE_FILE)).await
}

pub async fn save_state(version_dir: &Path, state: &SyncState) -> Result<()> {
    write_json(&meta_dir(version_dir).join(SYNC_STATE_FILE), state).await
}

pub async fn load_journal(version_dir: &Path) -> Result<Option<ApplyJournal>> {
    read_json(&meta_dir(version_dir).join(SYNC_JOURNAL_FILE)).await
}

pub async fn save_journal(version_dir: &Path, journal: &ApplyJournal) -> Result<()> {
    write_json(&meta_dir(version_dir).join(SYNC_JOURNAL_FILE), journal).await
}

/// 日志已经不在也算删掉了：收尾可能在删完之后中断，重来时再删一次。
pub async fn remove_journal(version_dir: &Path) -> Result<()> {
    let path = meta_dir(version_dir).join(SYNC_JOURNAL_FILE);
    match tokio::fs::remove_file(&path).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(petalfall_base::Error::Io { path, source }.into()),
    }
}

/// 没有记录文件时是一份空记录。
pub async fn load_history(version_dir: &Path) -> Result<SyncHistory> {
    Ok(read_json(&meta_dir(version_dir).join(SYNC_HISTORY_FILE))
        .await?
        .unwrap_or_else(|| SyncHistory {
            format: SYNC_HISTORY_FORMAT,
            entries: Vec::new(),
            extra: Extra::new(),
        }))
}

/// 追加到末尾（旧的在前），只留最近 [`HISTORY_KEEP`] 条。
pub async fn append_history(version_dir: &Path, entry: HistoryEntry) -> Result<()> {
    let history = load_history(version_dir).await?;
    push_history(version_dir, history, entry).await
}

/// 同 [`append_history`]，已有同一 id 的记录时不再追加：应用日志的收尾在追加之后、删日志之前断掉，重来时不重复记。
pub async fn append_history_once(version_dir: &Path, entry: HistoryEntry) -> Result<()> {
    let history = load_history(version_dir).await?;
    if history
        .entries
        .iter()
        .any(|recorded| recorded.id == entry.id)
    {
        return Ok(());
    }
    push_history(version_dir, history, entry).await
}

async fn push_history(
    version_dir: &Path,
    mut history: SyncHistory,
    entry: HistoryEntry,
) -> Result<()> {
    history.entries.push(entry);
    let overflow = history.entries.len().saturating_sub(HISTORY_KEEP);
    history.entries.drain(..overflow);
    write_json(&meta_dir(version_dir).join(SYNC_HISTORY_FILE), &history).await
}

/// 全部备份记录，按创建时刻从旧到新。读不懂的那份照实报错；没有 backup.json 的目录不是一份备份（记录还没写下时
/// 中断留下的），跳过。
pub async fn list_backups(version_dir: &Path) -> Result<Vec<BackupRecord>> {
    let root = meta_dir(version_dir).join(SYNC_BACKUPS_DIR);
    let mut entries = match tokio::fs::read_dir(&root).await {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(petalfall_base::Error::Io { path: root, source }.into()),
    };
    let mut records = Vec::new();
    loop {
        let entry = match entries.next_entry().await {
            Ok(Some(entry)) => entry,
            Ok(None) => break,
            Err(source) => {
                return Err(petalfall_base::Error::Io { path: root, source }.into());
            }
        };
        let file_type = entry
            .file_type()
            .await
            .map_err(|source| petalfall_base::Error::Io {
                path: entry.path(),
                source,
            })?;
        if !file_type.is_dir() {
            continue;
        }
        if let Some(record) =
            read_json::<BackupRecord>(&entry.path().join(BACKUP_RECORD_FILE)).await?
        {
            records.push(record);
        }
    }
    records.sort_by(|a, b| {
        a.created_at
            .cmp(&b.created_at)
            .then_with(|| a.backup_id.cmp(&b.backup_id))
    });
    Ok(records)
}

pub async fn save_backup_record(version_dir: &Path, record: &BackupRecord) -> Result<()> {
    write_json(
        &backup_dir(version_dir, &record.backup_id).join(BACKUP_RECORD_FILE),
        record,
    )
    .await
}

/// 连同 blob 整个目录删掉；已经不在也算删掉了。
pub async fn remove_backup(version_dir: &Path, backup_id: &str) -> Result<()> {
    let dir = backup_dir(version_dir, backup_id);
    match tokio::fs::remove_dir_all(&dir).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(petalfall_base::Error::Io { path: dir, source }.into()),
    }
}

async fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    let bytes = match tokio::fs::read(path).await {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(petalfall_base::Error::Io {
                path: path.to_owned(),
                source,
            }
            .into());
        }
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|source| CoreError::JsonFileInvalid {
            path: path.to_owned(),
            source,
        })
}

async fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(CoreError::JsonSerialize)?;
    petalfall_base::fs::atomic_write(path, &bytes).await?;
    Ok(())
}

/// 进程内的文件锁表，写法同模板目录锁。键是文件路径：同一实例的订阅文件只有这一个位置。
static FILE_LOCKS: LazyLock<Mutex<HashMap<PathBuf, Arc<AsyncMutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

async fn lock_file(path: &Path) -> OwnedMutexGuard<()> {
    let entry = {
        let mut table = FILE_LOCKS
            .lock()
            .expect("锁表只在本函数里短暂持有，不会在持有时 panic");
        table
            .entry(path.to_owned())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    };
    entry.lock_owned().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lenient_enums_keep_unknown_spellings() {
        let known: Lenient<FollowLevel> = serde_json::from_str("\"prompt\"").unwrap();
        assert_eq!(known, Lenient::Known(FollowLevel::Prompt));
        assert_eq!(known.known(), Some(&FollowLevel::Prompt));
        let unknown: Lenient<FollowLevel> = serde_json::from_str("\"weekly\"").unwrap();
        assert_eq!(unknown, Lenient::Unknown("weekly".into()));
        assert_eq!(unknown.known(), None);
        assert_eq!(serde_json::to_string(&unknown).unwrap(), "\"weekly\"");
        assert_eq!(
            serde_json::to_string(&Lenient::Known(PauseReason::TeamChanged)).unwrap(),
            "\"team_changed\""
        );
        // 不是字符串就是读不懂，不当成未知取值。
        assert!(serde_json::from_str::<Lenient<FollowLevel>>("3").is_err());
    }

    #[tokio::test]
    async fn missing_files_read_as_absent_or_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load_subscription(dir.path()).await.unwrap(), None);
        assert_eq!(load_state(dir.path()).await.unwrap(), None);
        assert_eq!(load_journal(dir.path()).await.unwrap(), None);
        assert!(load_history(dir.path()).await.unwrap().entries.is_empty());
        assert!(list_backups(dir.path()).await.unwrap().is_empty());
        remove_journal(dir.path()).await.unwrap();
        remove_backup(dir.path(), "x-pack").await.unwrap();
    }

    #[tokio::test]
    async fn unreadable_files_are_reported_with_their_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = meta_dir(dir.path()).join(SYNC_STATE_FILE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"{ not json").unwrap();
        assert!(matches!(
            load_state(dir.path()).await,
            Err(CoreError::JsonFileInvalid { path: reported, .. }) if reported == path
        ));
    }

    #[tokio::test]
    async fn update_subscription_starts_from_the_platform_default() {
        let dir = tempfile::tempdir().unwrap();
        let level = update_subscription(dir.path(), |s| {
            s.delay_24h = true;
            s.level.clone()
        })
        .await
        .unwrap();
        assert_eq!(level, Lenient::Known(FollowLevel::Prompt));
        let stored = load_subscription(dir.path()).await.unwrap().unwrap();
        assert_eq!(
            stored,
            Subscription {
                delay_24h: true,
                ..Subscription::platform_default()
            }
        );
    }

    fn entry(id: &str) -> HistoryEntry {
        HistoryEntry {
            id: id.into(),
            at: 1,
            kind: Lenient::Known(HistoryKind::Update),
            from: None,
            to: VersionRef {
                version_id: "v".into(),
                version_number: None,
                name: None,
                published_at: None,
            },
            minecraft_from: None,
            minecraft_to: None,
            loader_from: None,
            loader_to: None,
            added: Vec::new(),
            updated: Vec::new(),
            removed: Vec::new(),
            bundled_changed: Vec::new(),
            scripts_changed: 0,
            player_backed_up: Vec::new(),
            soft_kept: Vec::new(),
            not_placed: Vec::new(),
            unlinked: Vec::new(),
            disabled_maybe_reenabled: Vec::new(),
            backup_ids: Vec::new(),
            update_notes: None,
            extra: Extra::new(),
        }
    }

    #[tokio::test]
    async fn history_keeps_the_latest_entries() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..HISTORY_KEEP + 2 {
            append_history(dir.path(), entry(&i.to_string()))
                .await
                .unwrap();
        }
        let ids: Vec<String> = load_history(dir.path())
            .await
            .unwrap()
            .entries
            .into_iter()
            .map(|e| e.id)
            .collect();
        let expected: Vec<String> = (2..HISTORY_KEEP + 2).map(|i| i.to_string()).collect();
        assert_eq!(ids, expected);
    }

    #[test]
    fn subscription_new_optional_fields_default_and_skip_when_empty() {
        let legacy = serde_json::json!({
            "format": 1,
            "source": "platform",
            "level": "auto",
            "auto_consent": {
                "at": 1_767_240_000_000u64,
                "team_id": "Team0001",
                "organization_id": "Org00001",
                "members": ["User0001"]
            },
            "delay_24h": false
        });
        let sub: Subscription = serde_json::from_value(legacy).unwrap();
        assert_eq!(sub.takedown_ack_until_ms, None);
        assert_eq!(sub.takedown_ack_version_id, None);
        assert_eq!(sub.launched_version_id, None);
        assert_eq!(sub.platform_malware_version_id, None);
        let consent = sub.auto_consent.as_ref().unwrap();
        assert!(consent.author_ids.is_empty());
        assert_eq!(
            consent.owner_snapshot(),
            OwnerSnapshot {
                team_id: Some("Team0001".into()),
                organization_id: Some("Org00001".into()),
                author_ids: Vec::new(),
            }
        );
        let serialized = serde_json::to_value(&sub).unwrap();
        let obj = serialized.as_object().unwrap();
        assert!(!obj.contains_key("takedown_ack_until_ms"));
        assert!(!obj.contains_key("takedown_ack_version_id"));
        assert!(!obj.contains_key("launched_version_id"));
        assert!(!obj.contains_key("platform_malware_version_id"));
        assert!(
            !obj["auto_consent"]
                .as_object()
                .unwrap()
                .contains_key("author_ids")
        );
    }
}
