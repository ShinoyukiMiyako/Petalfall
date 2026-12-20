//! 升级记录：最近一次升级游戏版本从哪里升到哪里、走到了哪一步、动了哪些 Mod，以及升级前版本 JSON、客户端 jar
//! 与安装记录的快照。落在实例元数据目录下的 `upgrade.json` 与 `upgrade/`，升级失败时照它退回，玩家要「回滚升级」
//! 时也照它退回。只留最近一次：下一次升级开工时删掉旧的。
//!
//! 有记录就一定有它指着的快照：开工时快照全部落盘才写记录，收尾时先删记录再删快照。中途断电最多留下一份没有
//! 记录指着的快照，下一次开工照样删掉。

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use petalfall_instance::{InstallRecordStore, InstallSpec, PETALFALL_META_DIR};
use petalfall_modplatform::DISABLED_SUFFIX;
use serde::{Deserialize, Serialize};

use crate::data_format::GuardMode;
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::history::{History, HistoryEvent, reverted_event_ids};
use crate::instance_install::{STAGED_VANILLA_JSON, now_millis};
use crate::modfs::{ledger_key, try_exists};
use crate::mods::Unlink;

/// 实例元数据目录下的升级记录文件与快照目录。
pub(crate) const UPGRADE_RECORD_FILE: &str = "upgrade.json";
pub(crate) const UPGRADE_SNAPSHOT_DIR: &str = "upgrade";
/// 记录格式；读到别的值按读不懂处理。
pub(crate) const UPGRADE_RECORD_VERSION: u32 = 1;

/// 记录读不懂时给出的原因。
const UNREADABLE_REASON: &str = "升级记录无法读取";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpgradeStage {
    /// 正在安装目标版本（或在这一步中断）：Mod 还没动。
    Installing,
    /// 目标版本已装好，正在更新、停用 Mod（或在这一步中断）。
    Migrating,
    Done,
}

/// 快照里存的一样东西。快照文件名固定，不带实例 id：实例改名后记录照样对得上。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotItem {
    /// `<id>.json`，快照里叫 `version.json`。
    VersionJson,
    /// `<id>.jar`，快照里叫 `client.jar`。
    ClientJar,
    /// `.petalfall/install-record.json`，快照里叫 `install-record.json`。
    InstallRecord,
}

impl SnapshotItem {
    const ALL: [Self; 3] = [Self::VersionJson, Self::ClientJar, Self::InstallRecord];

    /// 快照目录里的文件名。
    fn snapshot_name(self) -> &'static str {
        match self {
            Self::VersionJson => "version.json",
            Self::ClientJar => "client.jar",
            Self::InstallRecord => "install-record.json",
        }
    }

    /// 它在实例里的位置，按当前的实例 id 拼：实例改名后照样放回对的地方。
    fn live_path(self, instance_dir: &Path, id: &str) -> PathBuf {
        match self {
            Self::VersionJson => instance_dir.join(format!("{id}.json")),
            Self::ClientJar => instance_dir.join(format!("{id}.jar")),
            Self::InstallRecord => InstallRecordStore::for_version_dir(instance_dir)
                .path()
                .to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedBackup {
    /// 存档文件夹名。
    pub world: String,
    /// 备份文件名（`world_backup` 写下的那个）。
    pub file: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpgradeRecord {
    pub version: u32,
    /// 开工时刻，unix 毫秒（`instance_install::now_millis`）。
    pub started_at: u64,
    pub from: InstallSpec,
    pub to: InstallSpec,
    pub stage: UpgradeStage,
    /// 开工前历史里的事件条数：之后追加的才是这次升级的。
    pub history_mark: usize,
    /// 这次升级写进历史的事件 id（更新，以及随更新装进来的依赖）。
    pub events: Vec<String>,
    /// 更新成了的 Mod，新文件名。
    pub migrated: Vec<String>,
    /// 这次停用的 Mod，停用后的磁盘文件名。
    pub disabled: Vec<String>,
    /// 开工前存在、已存进快照的几样。
    pub snapshot: Vec<SnapshotItem>,
    /// 开工前不存在的几样：回滚时删掉。
    pub absent: Vec<SnapshotItem>,
    pub world_backups: Vec<RecordedBackup>,
}

/// 一次「回滚升级」的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevertOutcome {
    pub id: String,
    /// 回滚了的更新事件条数。
    pub rolled_back: usize,
    /// 删掉的、随更新装进来的依赖文件。
    pub removed: Vec<String>,
    /// 重新启用的 Mod（启用后的文件名）。
    pub enabled: Vec<String>,
}

impl Petalfall {
    /// 实例最近一次升级的记录；没有为 None。读不懂报
    /// [`CoreError::UpgradeNotRevertible`](crate::CoreError::UpgradeNotRevertible)。
    pub async fn upgrade_record(&self, id: &str) -> Result<Option<UpgradeRecord>> {
        // 不要求实例目录已在：实例页对每个实例都来问，还没落盘的实例同样只是没有记录。
        load_upgrade_record(&self.instance_dir(id)?, id).await
    }

    /// 整次回滚最近一次升级：退回游戏版本、加载器与这次动过的 Mod，存档不动。前提不满足报
    /// [`CoreError::UpgradeNotRevertible`](crate::CoreError::UpgradeNotRevertible)。
    pub async fn revert_instance_upgrade(&self, id: &str) -> Result<RevertOutcome> {
        self.guard_game_dir(GuardMode::Use).await?;
        let dir = self.existing_instance_dir(id).await?;
        let record = load_upgrade_record(&dir, id)
            .await?
            .ok_or_else(|| not_revertible(id, "此实例没有可回滚的升级"))?;
        if record.stage == UpgradeStage::Done {
            let current = InstallRecordStore::for_version_dir(&dir).load().await?;
            // 当前等于 from 只会是上一次回滚放回了快照、还没删掉记录就中断了，照记录再走一遍能接着做完。升级前没有
            // 安装记录（早于安装记录的实例、导入的实例）时，那次回滚放回的就是「没有」：同样是退回到一半，不是改动过。
            let untouched = match current {
                Some(spec) => same_install(&spec, &record.to) || same_install(&spec, &record.from),
                None => record.absent.contains(&SnapshotItem::InstallRecord),
            };
            if !untouched {
                return Err(not_revertible(
                    id,
                    "升级之后游戏版本或加载器已改动，无法回滚",
                ));
            }
        }
        self.ensure_updates_revertible(id, &record).await?;
        self.revert_with_record(id, &record).await
    }

    /// 按记录把实例退回升级前，幂等：任一步中断后再调一次能接着做完。成功后删记录与快照。
    pub(crate) async fn revert_with_record(
        &self,
        id: &str,
        record: &UpgradeRecord,
    ) -> Result<RevertOutcome> {
        let dir = self.instance_dir(id)?;
        let mut outcome = RevertOutcome {
            id: id.to_owned(),
            rolled_back: 0,
            removed: Vec::new(),
            enabled: Vec::new(),
        };
        // 没动过 Mod 的记录（在安装那一步失败）不碰 mods：这时版本 JSON 可能正写到一半，连 mods 目录都解析不出来。
        if !record.events.is_empty() || !record.disabled.is_empty() {
            let mods_dir = self.resolved_dirs(id).await?.mods_dir;
            self.revert_mod_events(id, &mods_dir, record, &mut outcome)
                .await?;
            self.reenable_mods(id, &mods_dir, record, &mut outcome)
                .await?;
        }
        restore_upgrade_snapshot(&dir, id, record).await?;
        remove_file_if_present(&record_path(&dir)).await?;
        if let Err(err) = remove_dir_if_present(&snapshot_dir(&dir)).await {
            // 回滚已经做完、记录也删了：快照不再有记录指着，下一次升级开工时会一并删掉，不为它报回滚失败。
            tracing::warn!(instance = id, error = %err, "回滚升级后没能删掉升级快照");
        }
        Ok(outcome)
    }

    /// 这次升级的更新事件里还没回滚的，每一条都要能单条回滚。之后又更新过、备份被清掉的，整次回滚会停在半路，
    /// 所以动手之前一并查完。
    async fn ensure_updates_revertible(&self, id: &str, record: &UpgradeRecord) -> Result<()> {
        if record.events.is_empty() {
            return Ok(());
        }
        let history = self.history_store(id).load().await?;
        let reverted = reverted_event_ids(&history);
        let pending: Vec<(&str, &str)> = recorded_events(id, &history, record)?
            .into_iter()
            .filter_map(|event| match event {
                HistoryEvent::Update {
                    id: event_id,
                    file_name,
                    title,
                    ..
                } if !reverted.contains(event_id.as_str()) => Some((
                    event_id.as_str(),
                    title.as_deref().unwrap_or(file_name.as_str()),
                )),
                _ => None,
            })
            .collect();
        if pending.is_empty() {
            return Ok(());
        }
        let revertible: HashMap<String, bool> = self
            .rollback_checks(id)
            .await?
            .into_iter()
            .map(|check| (check.event_id, check.can_rollback))
            .collect();
        for (event_id, label) in pending {
            if revertible.get(event_id) != Some(&true) {
                return Err(not_revertible(
                    id,
                    format!("「{label}」在升级后又有改动，无法回滚"),
                ));
            }
        }
        Ok(())
    }

    /// 倒序撤掉这次升级写进历史的事件：没回滚过的更新逐条回滚，随更新装进来、仍在盘上的依赖移除。
    async fn revert_mod_events(
        &self,
        id: &str,
        mods_dir: &Path,
        record: &UpgradeRecord,
        outcome: &mut RevertOutcome,
    ) -> Result<()> {
        if record.events.is_empty() {
            return Ok(());
        }
        let history = self.history_store(id).load().await?;
        let reverted = reverted_event_ids(&history);
        // 后发生的先撤：同一个文件在这次升级里被更新过两次时（先随别的 Mod 带进新版，后来又轮到它自己），
        // 历史只允许从最近的那次往回滚。
        for event in recorded_events(id, &history, record)?.into_iter().rev() {
            match event {
                HistoryEvent::Update { id: event_id, .. } => {
                    if !reverted.contains(event_id.as_str()) {
                        self.rollback(id, event_id).await?;
                        outcome.rolled_back += 1;
                    }
                }
                HistoryEvent::Install { files, .. } => {
                    for file in files {
                        // 依赖装上后可能被玩家停用过，两种名字都看。
                        for disk_name in [file.clone(), format!("{file}{DISABLED_SUFFIX}")] {
                            if try_exists(&mods_dir.join(&disk_name)).await? {
                                self.remove_mod(id, &disk_name, Unlink).await?;
                                outcome.removed.push(disk_name);
                            }
                        }
                    }
                }
                HistoryEvent::Rollback { .. } | HistoryEvent::Remove { .. } => {}
            }
        }
        Ok(())
    }

    /// 重新启用这次停用、仍以停用名留在盘上的 Mod；玩家之后自己启用或移除了的不再管。
    async fn reenable_mods(
        &self,
        id: &str,
        mods_dir: &Path,
        record: &UpgradeRecord,
        outcome: &mut RevertOutcome,
    ) -> Result<()> {
        let mut still_disabled = Vec::new();
        for name in &record.disabled {
            if try_exists(&mods_dir.join(name)).await? {
                still_disabled.push(name.clone());
            }
        }
        if still_disabled.is_empty() {
            return Ok(());
        }
        for toggled in self.set_mods_enabled(id, &still_disabled, true).await? {
            toggled.result?;
            outcome
                .enabled
                .push(ledger_key(&toggled.file_name).to_owned());
        }
        Ok(())
    }
}

/// 开工：删掉上一次的记录与快照，把三样存进快照，写记录（stage = Installing）。
pub(crate) async fn begin_upgrade_record(
    instance_dir: &Path,
    id: &str,
    from: &InstallSpec,
    to: &InstallSpec,
    history_mark: usize,
    world_backups: Vec<RecordedBackup>,
) -> Result<UpgradeRecord> {
    remove_file_if_present(&record_path(instance_dir)).await?;
    let saved = snapshot_dir(instance_dir);
    remove_dir_if_present(&saved).await?;
    tokio::fs::create_dir_all(&saved)
        .await
        .map_err(|source| io_error(&saved, source))?;
    let mut snapshot = Vec::new();
    let mut absent = Vec::new();
    for item in SnapshotItem::ALL {
        let live = item.live_path(instance_dir, id);
        if try_exists(&live).await? {
            copy_replacing(&live, &saved.join(item.snapshot_name())).await?;
            snapshot.push(item);
        } else {
            absent.push(item);
        }
    }
    let record = UpgradeRecord {
        version: UPGRADE_RECORD_VERSION,
        started_at: now_millis(),
        from: from.clone(),
        to: to.clone(),
        stage: UpgradeStage::Installing,
        history_mark,
        events: Vec::new(),
        migrated: Vec::new(),
        disabled: Vec::new(),
        snapshot,
        absent,
        world_backups,
    };
    save_upgrade_record(instance_dir, &record).await?;
    Ok(record)
}

/// 原子写记录（先写临时文件再改名，与卷宗的写法一致）。
pub(crate) async fn save_upgrade_record(instance_dir: &Path, record: &UpgradeRecord) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(record).map_err(CoreError::ConfigSerialize)?;
    petalfall_base::fs::atomic_write(record_path(instance_dir), &bytes).await?;
    Ok(())
}

/// 把快照里的几样放回原位、删掉 `absent` 里的几样、删掉暂存的 `.petalfall/vanilla.json`。
///
/// 放回是复制，快照留到记录删掉为止，所以重复调用结果相同；要删的本来就不在也不算错。
pub(crate) async fn restore_upgrade_snapshot(
    instance_dir: &Path,
    id: &str,
    record: &UpgradeRecord,
) -> Result<()> {
    let saved = snapshot_dir(instance_dir);
    for item in &record.snapshot {
        copy_replacing(
            &saved.join(item.snapshot_name()),
            &item.live_path(instance_dir, id),
        )
        .await?;
    }
    for item in &record.absent {
        remove_file_if_present(&item.live_path(instance_dir, id)).await?;
    }
    remove_file_if_present(
        &instance_dir
            .join(PETALFALL_META_DIR)
            .join(STAGED_VANILLA_JSON),
    )
    .await
}

fn record_path(instance_dir: &Path) -> PathBuf {
    instance_dir
        .join(PETALFALL_META_DIR)
        .join(UPGRADE_RECORD_FILE)
}

fn snapshot_dir(instance_dir: &Path) -> PathBuf {
    instance_dir
        .join(PETALFALL_META_DIR)
        .join(UPGRADE_SNAPSHOT_DIR)
}

/// 读记录；没有为 None。格式号不对或解析不了一律按读不懂报，具体原因记进日志。
async fn load_upgrade_record(instance_dir: &Path, id: &str) -> Result<Option<UpgradeRecord>> {
    let path = record_path(instance_dir);
    let bytes = match tokio::fs::read(&path).await {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(io_error(&path, source)),
    };
    match serde_json::from_slice::<UpgradeRecord>(&bytes) {
        Ok(record) if record.version == UPGRADE_RECORD_VERSION => Ok(Some(record)),
        Ok(record) => {
            tracing::warn!(path = %path.display(), version = record.version, "升级记录的格式号不是这一版认得的");
            Err(not_revertible(id, UNREADABLE_REASON))
        }
        Err(err) => {
            tracing::warn!(path = %path.display(), error = %err, "升级记录解析失败");
            Err(not_revertible(id, UNREADABLE_REASON))
        }
    }
}

fn not_revertible(id: &str, reason: impl Into<String>) -> CoreError {
    CoreError::UpgradeNotRevertible {
        id: id.to_owned(),
        reason: reason.into(),
    }
}

/// 游戏版本、加载器与加载器版本都相同（是否沿用默认设置不算）。
fn same_install(a: &InstallSpec, b: &InstallSpec) -> bool {
    a.mc_version == b.mc_version && a.loader == b.loader && a.loader_version == b.loader_version
}

/// 记录里的事件在历史里对应的那几条，次序同记录。找不到说明历史被改过，照残缺的历史退回会漏掉 Mod。
fn recorded_events<'a>(
    id: &str,
    history: &'a History,
    record: &UpgradeRecord,
) -> Result<Vec<&'a HistoryEvent>> {
    let by_id: HashMap<&str, &HistoryEvent> = history
        .events
        .iter()
        .map(|event| (event.id(), event))
        .collect();
    record
        .events
        .iter()
        .map(|event_id| {
            by_id.get(event_id.as_str()).copied().ok_or_else(|| {
                not_revertible(id, format!("Mod 历史中找不到这次升级的事件 {event_id}"))
            })
        })
        .collect()
}

/// 把 `src` 的内容写到 `dst`：先写同目录的临时文件并落盘，再改名盖过去。中途断电时 `dst` 要么是原样、要么是
/// 完整的新内容。
async fn copy_replacing(src: &Path, dst: &Path) -> Result<()> {
    let temp = temp_beside(dst);
    let (from, to) = (src.to_owned(), temp.clone());
    if let Err(err) = tokio::task::spawn_blocking(move || copy_durably(&from, &to)).await? {
        discard_temp(&temp).await;
        return Err(err);
    }
    if let Err(source) = tokio::fs::rename(&temp, dst).await {
        discard_temp(&temp).await;
        return Err(io_error(dst, source));
    }
    Ok(())
}

/// 逐字节复制到新建的 `dst` 并 fsync。不用 `std::fs::copy`：它会连只读属性一起带过来，之后既开不了写句柄落盘，
/// 放回时也盖不过去。
fn copy_durably(src: &Path, dst: &Path) -> Result<()> {
    let mut input = std::fs::File::open(src).map_err(|source| io_error(src, source))?;
    let mut output = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dst)
        .map_err(|source| io_error(dst, source))?;
    std::io::copy(&mut input, &mut output).map_err(|source| io_error(dst, source))?;
    output.sync_all().map_err(|source| io_error(dst, source))
}

fn temp_beside(path: &Path) -> PathBuf {
    let mut name = OsString::from(".");
    name.push(path.file_name().expect("快照与原位的路径都以文件名结尾"));
    name.push(format!(".{:016x}.tmp", fastrand::u64(..)));
    path.with_file_name(name)
}

/// 复制失败后删掉临时文件。删不掉只记日志：要报的是让复制失败的那个错误。
async fn discard_temp(temp: &Path) {
    if let Err(err) = tokio::fs::remove_file(temp).await
        && err.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(temp = %temp.display(), error = %err, "复制失败后临时文件没删掉");
    }
}

async fn remove_file_if_present(path: &Path) -> Result<()> {
    match tokio::fs::remove_file(path).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(io_error(path, source)),
    }
}

async fn remove_dir_if_present(path: &Path) -> Result<()> {
    match tokio::fs::remove_dir_all(path).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(io_error(path, source)),
    }
}

fn io_error(path: &Path, source: std::io::Error) -> CoreError {
    petalfall_base::Error::Io {
        path: path.to_owned(),
        source,
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::PetalfallConfig;
    use crate::instances::tests::disk_state;
    use crate::ledger::LedgerEntry;
    use petalfall_instance::IsolationPolicy;
    use petalfall_modplatform::Platform;

    const ID: &str = "Pack";
    const FROM_JSON: &[u8] = br#"{"id":"Pack","type":"release","mainClass":"from.Main"}"#;
    const TO_JSON: &[u8] = br#"{"id":"Pack","type":"release","mainClass":"to.Main"}"#;
    const FROM_JAR: &[u8] = b"client 1.20.1";
    const TO_JAR: &[u8] = b"client 1.21.1, a longer one";
    const OLD_SODIUM: &[u8] = b"sodium 0.5.3";
    const NEW_SODIUM: &[u8] = b"sodium 0.6.0 payload";

    fn spec(mc_version: &str, loader_version: &str) -> InstallSpec {
        InstallSpec {
            mc_version: mc_version.to_owned(),
            loader: Some("fabric".to_owned()),
            loader_version: Some(loader_version.to_owned()),
            use_template: false,
            optifine: None,
        }
    }

    fn from() -> InstallSpec {
        spec("1.20.1", "0.16.9")
    }

    fn to() -> InstallSpec {
        spec("1.21.1", "0.16.10")
    }

    fn backups() -> Vec<RecordedBackup> {
        vec![RecordedBackup {
            world: "樱花生存".to_owned(),
            file: "1767225000000-manual.zip".to_owned(),
        }]
    }

    async fn put(path: &Path, bytes: &[u8]) {
        tokio::fs::create_dir_all(path.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(path, bytes).await.unwrap();
    }

    async fn read(path: &Path) -> Vec<u8> {
        tokio::fs::read(path).await.unwrap()
    }

    async fn exists(path: &Path) -> bool {
        tokio::fs::try_exists(path).await.unwrap()
    }

    async fn dir_names(dir: &Path) -> Vec<String> {
        let mut reader = tokio::fs::read_dir(dir).await.unwrap();
        let mut names = Vec::new();
        while let Some(entry) = reader.next_entry().await.unwrap() {
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
        names.sort();
        names
    }

    fn install_record_path(dir: &Path) -> PathBuf {
        InstallRecordStore::for_version_dir(dir).path().to_owned()
    }

    fn staged_vanilla(dir: &Path) -> PathBuf {
        dir.join(PETALFALL_META_DIR).join(STAGED_VANILLA_JSON)
    }

    fn ledger_entry(
        file_name: &str,
        project_id: &str,
        version_id: &str,
        title: &str,
    ) -> LedgerEntry {
        LedgerEntry {
            file_name: file_name.to_owned(),
            platform: Platform::Modrinth,
            project_id: project_id.to_owned(),
            version_id: version_id.to_owned(),
            version_number: None,
            title: Some(title.to_owned()),
            icon_url: None,
            sha1: None,
            installed_at: 1_700_000_000,
            installed_as_dependency_of: None,
            update_hold: None,
        }
    }

    fn update_event(id: &str, at: i64, file_name: &str, old_file: &str) -> HistoryEvent {
        HistoryEvent::Update {
            id: id.to_owned(),
            at,
            file_name: file_name.to_owned(),
            old_file: old_file.to_owned(),
            backup_file: None,
            from_version: "OLD-VER".to_owned(),
            to_version: "NEW-VER".to_owned(),
            title: Some("Sodium".to_owned()),
            from_version_number: None,
            to_version_number: None,
        }
    }

    fn assert_not_revertible(err: CoreError, expected: &str) {
        match err {
            CoreError::UpgradeNotRevertible { id, reason } => {
                assert_eq!(id, ID);
                assert_eq!(reason, expected);
            }
            other => panic!("应报无法回滚升级，实际是 {other:?}"),
        }
    }

    struct Instance {
        petalfall: Petalfall,
        dir: PathBuf,
        mods_dir: PathBuf,
    }

    /// 升级前的实例：Fabric 1.20.1，全量隔离；装着有来源的 Sodium 与 Iris，历史里一条安装事件。
    async fn instance(root: &Path) -> Instance {
        let dir = root.join("versions").join(ID);
        put(&dir.join("Pack.json"), FROM_JSON).await;
        put(&dir.join("Pack.jar"), FROM_JAR).await;
        InstallRecordStore::for_version_dir(&dir)
            .save(&from())
            .await
            .unwrap();
        let mut petalfall = Petalfall::for_test(
            PetalfallConfig::default(),
            root.to_path_buf(),
            root.to_path_buf(),
        );
        petalfall.set_isolation_policy(IsolationPolicy::All);
        let mods_dir = petalfall.resolved_dirs(ID).await.unwrap().mods_dir;
        assert_eq!(mods_dir, dir.join("mods"));
        put(&mods_dir.join("sodium-0.5.3.jar"), OLD_SODIUM).await;
        put(&mods_dir.join("iris-1.6.jar"), b"iris").await;
        let ledger_store = petalfall.ledger_store(ID);
        let mut ledger = ledger_store.load().await.unwrap();
        ledger.upsert(ledger_entry(
            "sodium-0.5.3.jar",
            "AANobbMI",
            "OLD-VER",
            "Sodium",
        ));
        ledger_store.save(&ledger).await.unwrap();
        petalfall
            .history_store(ID)
            .append(HistoryEvent::Install {
                id: "100-001".to_owned(),
                at: 100,
                files: vec!["sodium-0.5.3.jar".to_owned(), "iris-1.6.jar".to_owned()],
            })
            .await
            .unwrap();
        Instance {
            petalfall,
            dir,
            mods_dir,
        }
    }

    /// 照升级执行的步骤走一遍：开工记录、装上 1.21.1、把 Sodium 更新到 0.6.0（连带装进 Fabric API）、停用
    /// Iris，记录写到 done。
    async fn upgrade(inst: &Instance) -> UpgradeRecord {
        let mut record = begin_upgrade_record(&inst.dir, ID, &from(), &to(), 1, backups())
            .await
            .unwrap();

        put(&inst.dir.join("Pack.json"), TO_JSON).await;
        put(&inst.dir.join("Pack.jar"), TO_JAR).await;
        InstallRecordStore::for_version_dir(&inst.dir)
            .save(&to())
            .await
            .unwrap();

        let mods = &inst.mods_dir;
        tokio::fs::rename(
            mods.join("sodium-0.5.3.jar"),
            mods.join("sodium-0.5.3.jar.old"),
        )
        .await
        .unwrap();
        put(&mods.join("sodium-0.6.0.jar"), NEW_SODIUM).await;
        put(&mods.join("fabric-api-0.92.jar"), b"fabric api").await;
        let ledger_store = inst.petalfall.ledger_store(ID);
        let mut ledger = ledger_store.load().await.unwrap();
        ledger.remove("sodium-0.5.3.jar");
        ledger.upsert(ledger_entry(
            "sodium-0.6.0.jar",
            "AANobbMI",
            "NEW-VER",
            "Sodium",
        ));
        ledger.upsert(ledger_entry(
            "fabric-api-0.92.jar",
            "P7dR8mSH",
            "API-VER",
            "Fabric API",
        ));
        ledger_store.save(&ledger).await.unwrap();
        let history = inst.petalfall.history_store(ID);
        history
            .append(HistoryEvent::Install {
                id: "200-001".to_owned(),
                at: 200,
                files: vec!["fabric-api-0.92.jar".to_owned()],
            })
            .await
            .unwrap();
        history
            .append(update_event(
                "200-002",
                200,
                "sodium-0.6.0.jar",
                "sodium-0.5.3.jar",
            ))
            .await
            .unwrap();

        for toggled in inst
            .petalfall
            .set_mods_enabled(ID, &["iris-1.6.jar".to_owned()], false)
            .await
            .unwrap()
        {
            toggled.result.unwrap();
        }

        record.stage = UpgradeStage::Done;
        record.events = vec!["200-001".to_owned(), "200-002".to_owned()];
        record.migrated = vec!["sodium-0.6.0.jar".to_owned()];
        record.disabled = vec!["iris-1.6.jar.disabled".to_owned()];
        save_upgrade_record(&inst.dir, &record).await.unwrap();
        record
    }

    /// 版本 JSON、客户端 jar、安装记录与 mods 目录都回到升级前，记录与快照都已删掉。
    async fn assert_back_to_before(inst: &Instance, install_record: &[u8]) {
        assert_eq!(read(&inst.dir.join("Pack.json")).await, FROM_JSON);
        assert_eq!(read(&inst.dir.join("Pack.jar")).await, FROM_JAR);
        assert_eq!(read(&install_record_path(&inst.dir)).await, install_record);
        assert_eq!(
            dir_names(&inst.mods_dir).await,
            ["iris-1.6.jar", "sodium-0.5.3.jar"]
        );
        assert_eq!(
            read(&inst.mods_dir.join("sodium-0.5.3.jar")).await,
            OLD_SODIUM
        );
        let ledger = inst.petalfall.ledger_store(ID).load().await.unwrap();
        assert_eq!(
            ledger
                .find("sodium-0.5.3.jar")
                .map(|entry| entry.version_id.as_str()),
            Some("OLD-VER")
        );
        assert!(ledger.find("sodium-0.6.0.jar").is_none());
        assert!(ledger.find("fabric-api-0.92.jar").is_none());
        assert!(!exists(&record_path(&inst.dir)).await);
        assert!(!exists(&snapshot_dir(&inst.dir)).await);
        assert_eq!(inst.petalfall.upgrade_record(ID).await.unwrap(), None);
    }

    #[tokio::test]
    async fn begin_snapshots_what_exists_and_lists_the_rest_as_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("versions").join(ID);
        put(&dir.join("Pack.json"), FROM_JSON).await;
        InstallRecordStore::for_version_dir(&dir)
            .save(&from())
            .await
            .unwrap();
        // 上一次升级留下的记录与快照。
        put(&record_path(&dir), b"{}").await;
        put(&snapshot_dir(&dir).join("client.jar"), b"stale client").await;

        let record = begin_upgrade_record(&dir, ID, &from(), &to(), 7, backups())
            .await
            .unwrap();

        assert_eq!(record.version, UPGRADE_RECORD_VERSION);
        assert_eq!((&record.from, &record.to), (&from(), &to()));
        assert_eq!(record.stage, UpgradeStage::Installing);
        assert_eq!(record.history_mark, 7);
        assert!(record.events.is_empty());
        assert!(record.migrated.is_empty());
        assert!(record.disabled.is_empty());
        assert_eq!(
            record.snapshot,
            [SnapshotItem::VersionJson, SnapshotItem::InstallRecord]
        );
        assert_eq!(record.absent, [SnapshotItem::ClientJar]);
        assert_eq!(record.world_backups, backups());
        let saved = snapshot_dir(&dir);
        assert_eq!(
            dir_names(&saved).await,
            ["install-record.json", "version.json"]
        );
        assert_eq!(read(&saved.join("version.json")).await, FROM_JSON);
        assert_eq!(
            read(&saved.join("install-record.json")).await,
            read(&install_record_path(&dir)).await
        );
        assert_eq!(load_upgrade_record(&dir, ID).await.unwrap(), Some(record));
    }

    #[tokio::test]
    async fn restore_puts_the_snapshot_back_and_removes_what_was_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("versions").join(ID);
        put(&dir.join("Pack.json"), FROM_JSON).await;
        put(&dir.join("Pack.jar"), FROM_JAR).await;
        let record = begin_upgrade_record(&dir, ID, &from(), &to(), 0, Vec::new())
            .await
            .unwrap();
        assert_eq!(record.absent, [SnapshotItem::InstallRecord]);
        // 安装目标版本到一半：三样都换了，暂存的原版 JSON 还在。
        put(&dir.join("Pack.json"), TO_JSON).await;
        put(&dir.join("Pack.jar"), TO_JAR).await;
        InstallRecordStore::for_version_dir(&dir)
            .save(&to())
            .await
            .unwrap();
        put(&staged_vanilla(&dir), b"{}").await;

        // 放两遍，结果一样。
        for _ in 0..2 {
            restore_upgrade_snapshot(&dir, ID, &record).await.unwrap();
            assert_eq!(read(&dir.join("Pack.json")).await, FROM_JSON);
            assert_eq!(read(&dir.join("Pack.jar")).await, FROM_JAR);
            assert!(!exists(&install_record_path(&dir)).await);
            assert!(!exists(&staged_vanilla(&dir)).await);
        }
        // 没有留下临时文件；快照留到记录删掉为止。
        assert_eq!(
            dir_names(&dir).await,
            [PETALFALL_META_DIR, "Pack.jar", "Pack.json"]
        );
        assert_eq!(
            dir_names(&dir.join(PETALFALL_META_DIR)).await,
            [UPGRADE_SNAPSHOT_DIR, UPGRADE_RECORD_FILE]
        );
        assert_eq!(
            dir_names(&snapshot_dir(&dir)).await,
            ["client.jar", "version.json"]
        );
    }

    #[tokio::test]
    async fn revert_restores_game_version_and_every_mod() {
        let tmp = tempfile::tempdir().unwrap();
        let inst = instance(tmp.path()).await;
        let install_record = read(&install_record_path(&inst.dir)).await;
        let record = upgrade(&inst).await;
        assert_eq!(
            inst.petalfall.upgrade_record(ID).await.unwrap(),
            Some(record)
        );

        let outcome = inst.petalfall.revert_instance_upgrade(ID).await.unwrap();

        assert_eq!(
            outcome,
            RevertOutcome {
                id: ID.to_owned(),
                rolled_back: 1,
                removed: vec!["fabric-api-0.92.jar".to_owned()],
                enabled: vec!["iris-1.6.jar".to_owned()],
            }
        );
        assert_back_to_before(&inst, &install_record).await;
        // 历史只追加：先回滚 Sodium 的更新，再移除随它装进来的 Fabric API。
        let history = inst.petalfall.history(ID).await.unwrap();
        assert_eq!(history.events.len(), 5);
        match &history.events[3] {
            HistoryEvent::Rollback { reverted_event, .. } => assert_eq!(reverted_event, "200-002"),
            other => panic!("第四条应为回滚事件，实际是 {other:?}"),
        }
        match &history.events[4] {
            HistoryEvent::Remove { files, .. } => assert_eq!(files, &["fabric-api-0.92.jar"]),
            other => panic!("第五条应为移除事件，实际是 {other:?}"),
        }
    }

    /// 升级在安装那一步失败：版本 JSON 已删、jar 写了一半，Mod 一个没动。退回只放回快照，不碰 mods。
    #[tokio::test]
    async fn revert_of_a_failed_install_restores_files_without_touching_mods() {
        let tmp = tempfile::tempdir().unwrap();
        let inst = instance(tmp.path()).await;
        let install_record = read(&install_record_path(&inst.dir)).await;
        let mods_before = disk_state(&inst.mods_dir);
        let record = begin_upgrade_record(&inst.dir, ID, &from(), &to(), 1, Vec::new())
            .await
            .unwrap();
        tokio::fs::remove_file(inst.dir.join("Pack.json"))
            .await
            .unwrap();
        put(&inst.dir.join("Pack.jar"), b"half").await;
        put(&staged_vanilla(&inst.dir), b"{}").await;

        let outcome = inst
            .petalfall
            .revert_with_record(ID, &record)
            .await
            .unwrap();

        assert_eq!(
            outcome,
            RevertOutcome {
                id: ID.to_owned(),
                rolled_back: 0,
                removed: Vec::new(),
                enabled: Vec::new(),
            }
        );
        assert_eq!(read(&inst.dir.join("Pack.json")).await, FROM_JSON);
        assert_eq!(read(&inst.dir.join("Pack.jar")).await, FROM_JAR);
        assert_eq!(read(&install_record_path(&inst.dir)).await, install_record);
        assert!(!exists(&staged_vanilla(&inst.dir)).await);
        assert_eq!(disk_state(&inst.mods_dir), mods_before);
        assert!(!exists(&record_path(&inst.dir)).await);
        assert!(!exists(&snapshot_dir(&inst.dir)).await);
    }

    /// 玩家在升级后单条回滚过 Sodium 的更新：整次回滚跳过它，不再滚第二次。
    #[tokio::test]
    async fn revert_skips_updates_already_rolled_back_one_by_one() {
        let tmp = tempfile::tempdir().unwrap();
        let inst = instance(tmp.path()).await;
        let install_record = read(&install_record_path(&inst.dir)).await;
        upgrade(&inst).await;
        inst.petalfall.rollback(ID, "200-002").await.unwrap();

        let outcome = inst.petalfall.revert_instance_upgrade(ID).await.unwrap();

        assert_eq!(outcome.rolled_back, 0);
        assert_eq!(outcome.removed, ["fabric-api-0.92.jar"]);
        assert_eq!(outcome.enabled, ["iris-1.6.jar"]);
        assert_back_to_before(&inst, &install_record).await;
        let history = inst.petalfall.history(ID).await.unwrap();
        let rollbacks: Vec<&str> = history
            .events
            .iter()
            .filter_map(|event| match event {
                HistoryEvent::Rollback { reverted_event, .. } => Some(reverted_event.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(rollbacks, ["200-002"]);
    }

    /// 上一次回滚撤了 Sodium 与 Fabric API、放回了快照，没来得及启用 Iris、删记录就中断了：再回滚一次接着做完。
    #[tokio::test]
    async fn revert_resumes_after_an_interrupted_run() {
        let tmp = tempfile::tempdir().unwrap();
        let inst = instance(tmp.path()).await;
        let install_record = read(&install_record_path(&inst.dir)).await;
        let record = upgrade(&inst).await;
        inst.petalfall.rollback(ID, "200-002").await.unwrap();
        inst.petalfall
            .remove_mod(ID, "fabric-api-0.92.jar", Unlink)
            .await
            .unwrap();
        restore_upgrade_snapshot(&inst.dir, ID, &record)
            .await
            .unwrap();

        let outcome = inst.petalfall.revert_instance_upgrade(ID).await.unwrap();

        assert_eq!(
            outcome,
            RevertOutcome {
                id: ID.to_owned(),
                rolled_back: 0,
                removed: Vec::new(),
                enabled: vec!["iris-1.6.jar".to_owned()],
            }
        );
        assert_back_to_before(&inst, &install_record).await;
    }

    /// 升级前没有安装记录：上一次回滚放回快照时按 absent 删掉了它，没来得及删升级记录就中断了。再回滚一次照样接着
    /// 做完，不当成升级之后改动过而拒绝。
    #[tokio::test]
    async fn revert_resumes_when_there_was_no_install_record_before() {
        let tmp = tempfile::tempdir().unwrap();
        let inst = instance(tmp.path()).await;
        tokio::fs::remove_file(install_record_path(&inst.dir))
            .await
            .unwrap();
        let record = upgrade(&inst).await;
        assert_eq!(record.absent, [SnapshotItem::InstallRecord]);
        inst.petalfall.rollback(ID, "200-002").await.unwrap();
        inst.petalfall
            .remove_mod(ID, "fabric-api-0.92.jar", Unlink)
            .await
            .unwrap();
        restore_upgrade_snapshot(&inst.dir, ID, &record)
            .await
            .unwrap();
        assert!(!exists(&install_record_path(&inst.dir)).await);

        let outcome = inst.petalfall.revert_instance_upgrade(ID).await.unwrap();

        assert_eq!(outcome.enabled, ["iris-1.6.jar"]);
        assert_eq!(read(&inst.dir.join("Pack.json")).await, FROM_JSON);
        assert_eq!(read(&inst.dir.join("Pack.jar")).await, FROM_JAR);
        assert!(!exists(&install_record_path(&inst.dir)).await);
        assert_eq!(
            dir_names(&inst.mods_dir).await,
            ["iris-1.6.jar", "sodium-0.5.3.jar"]
        );
        assert!(!exists(&record_path(&inst.dir)).await);
        assert_eq!(inst.petalfall.upgrade_record(ID).await.unwrap(), None);
    }

    #[tokio::test]
    async fn revert_refuses_without_a_record() {
        let tmp = tempfile::tempdir().unwrap();
        let inst = instance(tmp.path()).await;
        assert_eq!(inst.petalfall.upgrade_record(ID).await.unwrap(), None);
        assert_eq!(
            inst.petalfall.upgrade_record("Missing").await.unwrap(),
            None
        );
        let before = disk_state(&inst.dir);

        let err = inst
            .petalfall
            .revert_instance_upgrade(ID)
            .await
            .unwrap_err();

        assert_not_revertible(err, "此实例没有可回滚的升级");
        assert_eq!(disk_state(&inst.dir), before);
    }

    /// 升级做完之后又换过加载器版本：拒绝，什么都不动。升级没走完（进程中途被杀）时不比对当前版本，照记录退回。
    #[tokio::test]
    async fn revert_refuses_when_the_install_changed_after_the_upgrade() {
        let tmp = tempfile::tempdir().unwrap();
        let inst = instance(tmp.path()).await;
        let install_record = read(&install_record_path(&inst.dir)).await;
        let mut record = upgrade(&inst).await;
        InstallRecordStore::for_version_dir(&inst.dir)
            .save(&spec("1.21.1", "0.17.0"))
            .await
            .unwrap();
        let before = disk_state(&inst.dir);

        let err = inst
            .petalfall
            .revert_instance_upgrade(ID)
            .await
            .unwrap_err();

        assert_not_revertible(err, "升级之后游戏版本或加载器已改动，无法回滚");
        assert_eq!(disk_state(&inst.dir), before);

        record.stage = UpgradeStage::Migrating;
        save_upgrade_record(&inst.dir, &record).await.unwrap();
        inst.petalfall.revert_instance_upgrade(ID).await.unwrap();
        assert_back_to_before(&inst, &install_record).await;
    }

    /// Sodium 在升级后又更新了一次，升级那次的更新被盖过、不能单条回滚：整次回滚拒绝，什么都不动。
    #[tokio::test]
    async fn revert_refuses_when_an_upgraded_mod_changed_afterwards() {
        let tmp = tempfile::tempdir().unwrap();
        let inst = instance(tmp.path()).await;
        upgrade(&inst).await;
        let mods = &inst.mods_dir;
        tokio::fs::rename(
            mods.join("sodium-0.6.0.jar"),
            mods.join("sodium-0.6.0.jar.old"),
        )
        .await
        .unwrap();
        put(&mods.join("sodium-0.7.0.jar"), b"sodium 0.7.0").await;
        inst.petalfall
            .history_store(ID)
            .append(update_event(
                "300-001",
                300,
                "sodium-0.7.0.jar",
                "sodium-0.6.0.jar",
            ))
            .await
            .unwrap();
        let before = disk_state(&inst.dir);

        let err = inst
            .petalfall
            .revert_instance_upgrade(ID)
            .await
            .unwrap_err();

        assert_not_revertible(err, "「Sodium」在升级后又有改动，无法回滚");
        assert_eq!(disk_state(&inst.dir), before);
    }

    /// 记录写坏了，或是格式号不认得：读记录与回滚都报读不懂，什么都不动。
    #[tokio::test]
    async fn unreadable_record_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let inst = instance(tmp.path()).await;
        let record = upgrade(&inst).await;
        let newer = serde_json::to_vec_pretty(&UpgradeRecord {
            version: UPGRADE_RECORD_VERSION + 1,
            ..record
        })
        .unwrap();

        for bytes in [b"{ not json".to_vec(), newer] {
            put(&record_path(&inst.dir), &bytes).await;
            let before = disk_state(&inst.dir);

            let read_err = inst.petalfall.upgrade_record(ID).await.unwrap_err();
            let revert_err = inst
                .petalfall
                .revert_instance_upgrade(ID)
                .await
                .unwrap_err();

            assert_not_revertible(read_err, "升级记录无法读取");
            assert_not_revertible(revert_err, "升级记录无法读取");
            assert_eq!(disk_state(&inst.dir), before);
        }
    }
}
