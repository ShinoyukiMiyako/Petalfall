//! 服务器整合包发布工具（目录与文件扫描预览、平台反查、清单写出、签名与自校验）。
//!
//! 复用 [`crate::export`] 的前置条件判定、Mod 列表、目录遍历与过滤规则（下载残留、符号链接/目录联接、
//! `.old` 备份、`session.lock` 与启动器补入的配置行）。
//!
//! 发布流程不依赖 `publisher_keys.rs`，只读写 [`super::publisher_store`] 中的发布状态与本机加密主私钥，
//! 并调用 [`petalfall_base::minisign`] 解开私钥签名（置于 `spawn_blocking`）与
//! [`petalfall_modpack::sync_manifest::write_sync_manifest`] 产出与订阅端逐字节兼容的公开格式。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use chrono::{DateTime, Days, Utc};
use petalfall_base::minisign::{EncryptedSecretKey, SignerKey, SigningError, unlock_secret_key};
use petalfall_download::CancellationToken;
use petalfall_install::GameLayout;
use petalfall_modpack::sync_manifest::{
    OfflinePolicy, ReleaseStamp, SIGNED_PLATFORM_HOSTS, SYNC_ROOT_DIRS, SYNC_ROOT_FILES,
    SyncCurseForgeRef, SyncFile, SyncGame, SyncGroup, SyncManifest, SyncManifestError, SyncPack,
    SyncPolicy, SyncRecommended, SyncRelease, SyncServer, open_signed_manifest,
    parse_sync_manifest, required_capabilities, trusted_comment_for, validate_pack_id,
    write_sync_manifest,
};
use petalfall_modpack::{PackLoader, SafeRelativePath};
use petalfall_modplatform::{CurseForgeClient, ModrinthVersion};
use petalfall_version::identify_mc_version;
use reqwest::Url;
use serde::Serialize;
use sha1::{Digest, Sha1};
use sha2::Sha256;

use crate::error::{CoreError, Result};
use crate::event::{CoreEvent, DownloadProgress, EventSink, InstallPhase, PublishStage, emit};
use crate::export::{
    CollectedExtra, EXPORT_PHASES, HASHES_BATCH, HashedJar, LocalJar, PlannedFile, exportable,
    find_file, leave_out_filled_lines, list_mods, walk,
};
use crate::facade::Petalfall;
use crate::failure::display_path;
use crate::game_lang::{FilledLines, filled_lines_path, read_filled_lines};
use crate::instance_install::PhaseAnnouncer;
use crate::modfs::{MODS_DIR, bounded_map, local_concurrency};
use crate::pack_landing::{fold_case, protected_landing};
use crate::pack_signed::SignedSyncError;
use crate::pack_signed::classify::{FileSource, check_signed_manifest};
use crate::pack_signed::link::subscription_link;
use crate::pack_signed::publish_curseforge::CurseForgeCandidate;
use crate::pack_signed::publish_notes::{
    GuideFacts, guide_file_name, link_file_name, upload_guide,
};
use crate::pack_signed::publisher_grant::PublishGrant;
use crate::pack_signed::publisher_store::{
    INSTANCE_PUBLISH_SCHEMA, InstancePublish, PublishOptions, PublisherState, lock_publisher,
    read_instance_publish, read_publisher, read_signer_secret, write_instance_publish,
    write_publisher,
};
use crate::pack_sync::policy::is_gun_pack_path;
use crate::servers::parse_server_address;

static COPY_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

const MODRINTH_CDN_HOST: &str = "cdn.modrinth.com";
const MAX_JS_SAFE_INT: u64 = 9_007_199_254_740_991;
const MAX_PACK_NAME_CHARS: usize = 64;
const MAX_PACK_SUMMARY_CHARS: usize = 500;
const MAX_VERSION_CHARS: usize = 64;
const MAX_NOTES_CHARS: usize = 4000;
const MAX_VALID_DAYS: u32 = 3650;
const MAX_MEMORY_MB: u32 = 262_144;
const MIN_JAVA_MAJOR: u32 = 8;
const MAX_JAVA_MAJOR: u32 = 64;
const MAX_GROUPS: usize = 32;
const MAX_GROUP_NAME_CHARS: usize = 32;
const MAX_GROUP_SUMMARY_CHARS: usize = 200;
const MAX_FILE_SIZE: u64 = 4_294_967_296;
const MAX_SERVERS: usize = 16;
const MAX_SERVER_NAME_CHARS: usize = 64;
const MAX_BACKUP_KEYS: usize = 4;
const HASH_CHUNK: usize = 64 * 1024;

/// 发布预览中可纳入的一个顶层目录或根目录文件统计。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishDirStat {
    pub entry: String,
    pub policy: SyncPolicy,
    pub allowed: Vec<SyncPolicy>,
    pub files: u64,
    pub bytes: u64,
    pub included: bool,
}

/// 发布预览中的单个待发布文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishFilePreview {
    pub path: String,
    pub size: u64,
    pub source: FileSource,
    pub group: Option<String>,
    /// 作者不允许第三方分发的 CurseForge 文件：订阅者下载它依赖「自动下载受限的 CurseForge 文件」。
    pub restricted: bool,
}

/// 打开发布弹窗时的预览结果。
#[derive(Debug)]
pub struct PublishPreview {
    pub instance_id: String,
    pub minecraft: String,
    pub loader: Option<PackLoader>,
    pub entries: Vec<PublishDirStat>,
    pub files: Vec<PublishFilePreview>,
    pub saved: Option<PublishOptions>,
    pub publisher: Option<PublisherState>,
    /// 此刻无法发布的原因，为 [`CoreError::ModpackExportUnsupported`]；可发布为 `None`。
    pub blocked: Option<CoreError>,
}

/// 一次发布完成后的产物统计。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishOutcome {
    pub destination: PathBuf,
    pub epoch: u64,
    pub serial: u64,
    pub link: String,
    pub new_files: u64,
    pub new_bytes: u64,
    pub platform_files: u64,
    pub owner_files: u64,
}

/// 服主填的文字字段里，弹窗只查了填没填、限了长度的几项。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PublishText {
    PackName,
    GroupName,
    ServerName,
}

impl PublishText {
    /// 在清单里的字段名。
    fn key(self) -> &'static str {
        match self {
            Self::PackName => "pack.name",
            Self::GroupName => "groups[].name",
            Self::ServerName => "servers[].name",
        }
    }
}

/// 发布弹窗拦不住、服主真能碰到的几种拒绝。其余的弹窗已经先拦下，或只有本机状态坏了才出现，照旧报
/// [`SyncManifestError::Invalid`]。`Display` 是简体中文的那一句；种类与参数平铺在命令错误的 `detail` 里，别的界面
/// 语言按它写句子（`app/src/copy/backend-errors.*.ts`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum PublishRefusal {
    /// 整合包名称默认取实例名，输入框的长度限制管不到它；组名与服务器名只能手填。
    #[error("{} 长度必须在 1 到 {max} 个字符之间", field.key())]
    TextLength { field: PublishText, max: usize },
    /// 从表格一类的地方粘贴时会带进制表符。
    #[error("{} 不能包含控制字符", field.key())]
    ControlChar { field: PublishText, text: String },
    /// 弹窗按同一个范围先拦。不设上限时，到期日能超出清单写得下的四位年份，再大连日期也算不出来。
    #[error("有效天数必须在 1 到 {max} 之间")]
    ValidDays { max: u32 },
    #[error("servers[].address 不能为空且不能包含控制字符")]
    #[serde(rename = "server_address")]
    ServerAddressText { address: String },
    #[error("服务器地址无效（{address}）：{problem}")]
    ServerAddress {
        address: String,
        #[serde(skip)]
        problem: String,
    },
    #[error("文件「{path}」的大小 {size} 超过上限 {max}")]
    FileTooLarge { path: String, size: u64, max: u64 },
    /// 算完哈希到写出之间文件被别的程序改过。
    #[error(
        "发布过程中文件「{}」内容发生变化（期望 {expected_size} 字节 / {expected_sha256}，实际 {actual_size} 字节 / {actual_sha256}），已中止发布",
        path.display()
    )]
    FileChanged {
        #[serde(serialize_with = "display_path")]
        path: PathBuf,
        #[serde(skip)]
        expected_size: u64,
        #[serde(skip)]
        expected_sha256: String,
        #[serde(skip)]
        actual_size: u64,
        #[serde(skip)]
        actual_sha256: String,
    },
}

/// 单项扫描结果，保留按路径排好序的文件与（若为 `mods`）对应的启用 jar 列表。
struct ScannedEntry {
    files: Vec<PlannedFile>,
    enabled_mods: Vec<LocalJar>,
}

/// 算完双哈希后的单个待发布文件。
struct HashedEntryFile {
    entry: String,
    file: PlannedFile,
    sha256: String,
    sha1: String,
    actual_size: u64,
}

/// 平台反查命中的结果：清单里这个文件只写 `url`，不由服主托管。
#[derive(Debug, Clone)]
pub(super) struct PlatformMatch {
    pub(super) url: Url,
    /// CurseForge 认出的文件带上出处，Modrinth 认出的为 `None`。
    pub(super) curseforge: Option<SyncCurseForgeRef>,
}

/// 准备写出到目标文件夹的一份去重自托管文件。
struct OwnerBlob {
    sha256: String,
    source: PathBuf,
    content: Option<Vec<u8>>,
    size: u64,
}

impl Petalfall {
    /// 发布前的预览：判定实例能否发布、扫描白名单目录与根文件、向 Modrinth 与 CurseForge 反查
    /// 启用的 jar 以及 `resourcepacks`/`shaderpacks`/`tacz` 中的 zip，并返回上次保存的配置与发布者状态。
    pub async fn preview_pack_publish(&self, id: &str) -> Result<PublishPreview> {
        self.preview_pack_publish_with(id, || self.curseforge_client())
            .await
    }

    async fn preview_pack_publish_with(
        &self,
        id: &str,
        curseforge: impl FnOnce() -> Result<CurseForgeClient>,
    ) -> Result<PublishPreview> {
        let version = self.resolve_instance(id).await?;
        let saved = read_instance_publish(&version.dir)
            .await?
            .map(|record| record.options);
        let publisher = match saved.as_ref() {
            Some(opts) => match validate_pack_id(&opts.pack_id) {
                Ok(()) => read_publisher(self.data_dir(), &opts.pack_id).await?,
                Err(_) => None,
            },
            None => None,
        };

        let (minecraft, loader) = match exportable(&version).await {
            Ok(pair) => pair,
            Err(err @ CoreError::ModpackExportUnsupported { .. }) => {
                let minecraft = identify_mc_version(&version.json).value.unwrap_or_default();
                let entries = all_publish_entries()
                    .into_iter()
                    .map(|entry| default_dir_stat(entry, 0, 0))
                    .collect();
                return Ok(PublishPreview {
                    instance_id: version.id,
                    minecraft,
                    loader: None,
                    entries,
                    files: Vec::new(),
                    saved,
                    publisher,
                    blocked: Some(err),
                });
            }
            Err(err) => return Err(err),
        };

        let dirs = self.instance_dirs(&version).await?;
        let all_entries: Vec<String> = all_publish_entries()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let scanned = self
            .scan_publish_entries(
                &version.id,
                &dirs.working_dir,
                &dirs.mods_dir,
                &all_entries,
                true,
            )
            .await?;

        let platform_hits = self
            .identify_publish_platform_files(id, &scanned, None, None, curseforge, None)
            .await?;

        let mut entries = Vec::with_capacity(all_entries.len());
        let mut files = Vec::new();
        let saved_groups = saved.as_ref().map(|opts| &opts.file_groups);

        for entry_name in &all_entries {
            let entry_scan = scanned.get(entry_name.as_str());
            let file_list = entry_scan.map(|s| s.files.as_slice()).unwrap_or(&[]);
            let count = file_list.len() as u64;
            let bytes: u64 = file_list.iter().map(|f| f.size).sum();
            entries.push(default_dir_stat(entry_name, count, bytes));

            for file in file_list {
                let rel = file.path.as_str().to_owned();
                let hit = platform_hits.get(&rel);
                let source = if hit.is_some() {
                    FileSource::Platform
                } else {
                    FileSource::Owner
                };
                let restricted = hit
                    .and_then(|hit| hit.curseforge)
                    .is_some_and(|curseforge| curseforge.restricted);
                let group = saved_groups.and_then(|map| map.get(&rel).cloned());
                files.push(PublishFilePreview {
                    path: rel,
                    size: file.size,
                    source,
                    group,
                    restricted,
                });
            }
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));

        Ok(PublishPreview {
            instance_id: version.id,
            minecraft,
            loader,
            entries,
            files,
            saved,
            publisher,
            blocked: None,
        })
    }

    /// 将实例发布为自托管签名整合包产物目录：
    /// 1. 核对发布者备份已导出、目标目录不存在或为空、发布选项合规；
    /// 2. 扫描纳入的目录与根文件并计算每个文件的 SHA-256 与 SHA-1；
    /// 3. 对启用 jar 与 `resourcepacks`/`shaderpacks`/`tacz` 中的 zip 反查 Modrinth 与 CurseForge，查到的只写平台地址；
    /// 4. 组装并自校验清单、在阻塞线程用口令解开本机主私钥签出预哈希签名、写出新增自托管文件与说明；
    /// 5. 从盘读回清单与签名经 `open_signed_manifest` 复核，通过后更新 `state.json` 与实例 `publish.json`。
    pub async fn publish_pack(
        &self,
        id: &str,
        options: &PublishOptions,
        passphrase: &str,
        destination: &Path,
        events: Option<&EventSink>,
    ) -> Result<PublishOutcome> {
        self.publish_pack_with_hook(
            id,
            options,
            PublishAuth::Passphrase(passphrase.to_owned()),
            destination,
            events,
            || self.curseforge_client(),
            || Ok(()),
        )
        .await
    }

    /// 同 [`Self::publish_pack`]，用服主事先给的免密授权签名，不要口令。
    pub async fn publish_pack_with_grant(
        &self,
        id: &str,
        options: &PublishOptions,
        grant: PublishGrant,
        destination: &Path,
        events: Option<&EventSink>,
    ) -> Result<PublishOutcome> {
        self.publish_pack_with_hook(
            id,
            options,
            PublishAuth::Grant(grant),
            destination,
            events,
            || self.curseforge_client(),
            || Ok(()),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn publish_pack_with_hook<F>(
        &self,
        id: &str,
        options: &PublishOptions,
        auth: PublishAuth,
        destination: &Path,
        events: Option<&EventSink>,
        curseforge: impl FnOnce() -> Result<CurseForgeClient>,
        before_write: F,
    ) -> Result<PublishOutcome>
    where
        F: FnOnce() -> Result<()>,
    {
        self.ensure_not_cancelled()?;

        // 前置校验：在进入任何步骤或创建任何目录前完成。
        validate_pack_id(&options.pack_id).map_err(SignedSyncError::from)?;
        let version = self.resolve_instance(id).await?;
        let (minecraft, loader) = exportable(&version).await?;

        // 串行化同一 (data_dir, pack_id) 的发布与密钥变更，防止并发读写覆盖 state.json。
        let _pub_lock = self
            .cancellable(lock_publisher(self.data_dir(), &options.pack_id))
            .await??;

        let (mut state, secret) = read_local_signer(self.data_dir(), &options.pack_id).await?;
        let initial_epoch = state.epoch;
        let initial_serial = state.serial;
        let initial_signer = state.signer.clone();

        let signer_key = local_signer_key(&state)?;
        let backup_keys = parse_backup_keys(&state.backup_keys)?;

        ensure_destination_empty(destination).await?;
        let validated = validate_publish_options(options, &state)?;

        let dirs = self.instance_dirs(&version).await?;
        let phases = Arc::new(PhaseAnnouncer::new(events, EXPORT_PHASES.to_vec()));

        // 第 1 步：扫描并算双哈希（sha256 + sha1）及实际读取字节数。
        phases.enter(InstallPhase::ExportHash);
        let scanned = self
            .scan_publish_entries(
                &version.id,
                &dirs.working_dir,
                &dirs.mods_dir,
                &validated.include,
                false,
            )
            .await?;

        let mut all_planned: Vec<(String, PlannedFile)> = Vec::new();
        for entry_name in &validated.include {
            if let Some(entry_scan) = scanned.get(entry_name.as_str()) {
                for file in &entry_scan.files {
                    all_planned.push((entry_name.clone(), file.clone()));
                }
            }
        }
        emit(
            events,
            CoreEvent::Publish(PublishStage::Hash {
                count: all_planned.len(),
            }),
        );

        let cancel = self.cancel_token().cloned();
        let hashed_files = bounded_map(
            all_planned,
            local_concurrency(),
            move |(entry, file): (String, PlannedFile)| {
                let cancel = cancel.clone();
                async move {
                    if cancel.as_ref().is_some_and(|t| t.is_cancelled()) {
                        return Err(petalfall_modpack::Error::Cancelled.into());
                    }
                    let (sha256, sha1, actual_size) = hash_planned_file(&file).await?;
                    Ok(HashedEntryFile {
                        entry,
                        file,
                        sha256,
                        sha1,
                        actual_size,
                    })
                }
            },
        )
        .await?;

        let mut sha1_by_path: HashMap<String, String> = HashMap::with_capacity(hashed_files.len());
        let mut size_by_path: HashMap<String, u64> = HashMap::with_capacity(hashed_files.len());
        for h in &hashed_files {
            let rel = h.file.path.as_str().to_owned();
            sha1_by_path.insert(rel.clone(), h.sha1.clone());
            size_by_path.insert(rel, h.actual_size);
        }

        // 第 2 步：向 Modrinth 与 CurseForge 认平台文件（启用 jar + resourcepacks/shaderpacks/tacz zip）。
        // 服主选了全部自己托管时不认，所有文件都输出到 files/：平台下载地址在玩家那里可能连不上，
        // 而签名档的下载不做镜像改写。
        phases.enter(InstallPhase::ExportIdentify);
        let platform_hits = if options.self_host_all {
            HashMap::new()
        } else {
            self.identify_publish_platform_files(
                id,
                &scanned,
                Some(&sha1_by_path),
                Some(&size_by_path),
                curseforge,
                events,
            )
            .await?
        };

        // 组装 SyncFile 列表并区分平台文件与服主自托管文件，统一以实际读取字节数为准。
        let mut sync_files = Vec::with_capacity(hashed_files.len());
        let mut owner_blobs: Vec<OwnerBlob> = Vec::new();
        let mut queued_hashes: BTreeSet<String> = BTreeSet::new();
        let mut platform_count = 0u64;
        let mut owner_count = 0u64;

        let mut sorted_hashed = hashed_files;
        sorted_hashed.sort_by(|a, b| a.file.path.cmp(&b.file.path));

        for item in sorted_hashed {
            if item.actual_size > MAX_FILE_SIZE {
                return Err(refused(PublishRefusal::FileTooLarge {
                    path: item.file.path.as_str().to_owned(),
                    size: item.actual_size,
                    max: MAX_FILE_SIZE,
                }));
            }
            let rel = item.file.path.as_str().to_owned();
            let policy = validated
                .policies
                .get(&item.entry)
                .copied()
                .unwrap_or_else(|| default_policy_for(&item.entry));
            let group = options.file_groups.get(&rel).cloned();
            if let Some(ref gid) = group
                && !validated.group_ids.contains(gid)
            {
                return Err(
                    SignedSyncError::Manifest(SyncManifestError::Invalid(format!(
                        "文件「{rel}」引用了不存在的可选组「{gid}」"
                    )))
                    .into(),
                );
            }

            let (downloads, curseforge) = match platform_hits.get(&rel) {
                Some(hit) => {
                    platform_count += 1;
                    (vec![hit.url.clone()], hit.curseforge)
                }
                None => {
                    owner_count += 1;
                    if !state.published_files.contains(&item.sha256)
                        && queued_hashes.insert(item.sha256.clone())
                    {
                        owner_blobs.push(OwnerBlob {
                            sha256: item.sha256.clone(),
                            source: item.file.source.clone(),
                            content: item.file.content.clone(),
                            size: item.actual_size,
                        });
                    }
                    (Vec::new(), None)
                }
            };

            sync_files.push(SyncFile {
                path: item.file.path,
                sha256: item.sha256,
                sha1: Some(item.sha1),
                size: item.actual_size,
                downloads,
                policy,
                group,
                curseforge,
            });
        }

        // 解析或推导 files_base，并仅在 files_base 主机不同于清单主机时写入 hosts（moved_to 不写进 hosts）。
        let files_base = match validated.files_base {
            Some(url) => Some(url),
            None if owner_count > 0 => Some(default_files_base(&validated.manifest_url)?),
            None => None,
        };
        let hosts = compute_manifest_hosts(&validated.manifest_url, files_base.as_ref())?;

        let now = truncate_to_seconds(Utc::now());
        let valid_until = validated
            .valid_days
            .map(|days| {
                now.checked_add_days(Days::new(u64::from(days)))
                    .ok_or_else(|| {
                        refused(PublishRefusal::ValidDays {
                            max: MAX_VALID_DAYS,
                        })
                    })
            })
            .transpose()?;

        let manifest = SyncManifest {
            // 按实际写进清单的文件算：纳入了 tacz 却没有可发布的枪包时不声明 tacz@1，更早的版本照常能读。
            requires: required_capabilities(sync_files.iter().map(|file| &file.path)),
            pack: SyncPack {
                id: options.pack_id.clone(),
                name: validated.name.clone(),
                summary: validated.summary.clone(),
                homepage: validated.homepage.clone(),
            },
            release: SyncRelease {
                stamp: ReleaseStamp {
                    epoch: state.epoch,
                    serial: validated.next_serial,
                },
                version: validated.version.clone(),
                published_at: Some(now),
                valid_until,
                notes: validated.notes.clone(),
            },
            game: SyncGame { minecraft, loader },
            recommended: SyncRecommended {
                memory_mb: options.memory_mb,
                java_major: options.java_major,
            },
            hosts,
            files_base: files_base.clone(),
            groups: validated.groups.clone(),
            files: sync_files,
            servers: validated.servers.clone(),
            backup_keys,
            next_key: None,
            retired: options.retired,
            moved_to: validated.moved_to.clone(),
            offline: OfflinePolicy::Launch,
        };

        // 写盘前完成清单校验、序列化与内存签名，避免口令错误或参数不合规时弄脏目标目录。
        check_signed_manifest(&manifest, &version.id)?;
        let manifest_bytes = write_sync_manifest(&manifest);
        parse_sync_manifest(&manifest_bytes, &validated.manifest_url)
            .map_err(SignedSyncError::from)?;

        self.ensure_not_cancelled()?;
        let comment = trusted_comment_for(&manifest);
        let signature_text =
            sign_manifest_bytes(secret, auth, manifest_bytes.clone(), comment).await?;
        open_signed_manifest(
            &manifest_bytes,
            &signature_text,
            &signer_key,
            &validated.manifest_url,
        )
        .map_err(|err| match err {
            SyncManifestError::Signature(petalfall_base::minisign::SignatureError::KeyMismatch) => {
                CoreError::SignedSync(SignedSyncError::KeyMismatch)
            }
            other => CoreError::SignedSync(SignedSyncError::Manifest(other)),
        })?;

        before_write()?;

        // 第 3 步：写出新增自托管文件、清单、签名、订阅链接与上传说明。
        phases.enter(InstallPhase::ExportPack);
        let new_files = owner_blobs.len() as u64;
        let new_bytes: u64 = owner_blobs.iter().map(|b| b.size).sum();
        emit(
            events,
            CoreEvent::Publish(PublishStage::Write { count: new_files }),
        );

        let link = subscription_link(&validated.manifest_url, &signer_key);
        let lang = self.ui_language();
        let guide = upload_guide(
            lang,
            GuideFacts {
                name: &manifest.pack.name,
                id: &manifest.pack.id,
                epoch: manifest.release.stamp.epoch,
                serial: manifest.release.stamp.serial,
                version: manifest.release.version.as_deref(),
                link: &link,
                new_files,
                files_base: files_base.as_ref(),
            },
        );
        let notes = [
            (link_file_name(lang), format!("{link}\n")),
            (guide_file_name(lang), guide),
        ];

        self.write_publish_directory(
            destination,
            &owner_blobs,
            &manifest_bytes,
            &signature_text,
            &notes,
            events,
        )
        .await?;

        // 第 4 步：从盘读回清单与签名，经 open_signed_manifest 完整自校验。
        phases.enter(InstallPhase::ExportVerify);
        emit(events, CoreEvent::Publish(PublishStage::Verify));

        let disk_manifest = tokio::fs::read(destination.join("manifest.json"))
            .await
            .map_err(|source| petalfall_base::Error::Io {
                path: destination.join("manifest.json"),
                source,
            })?;
        let disk_sig = tokio::fs::read_to_string(destination.join("manifest.json.minisig"))
            .await
            .map_err(|source| petalfall_base::Error::Io {
                path: destination.join("manifest.json.minisig"),
                source,
            })?;
        open_signed_manifest(
            &disk_manifest,
            &disk_sig,
            &signer_key,
            &validated.manifest_url,
        )
        .map_err(SignedSyncError::from)?;

        phases.check()?;

        // 写回 state.json 前再次从盘核对纪元、序号与签名公钥未被外部修改，避免覆盖换钥或其他进程写入的状态。
        let disk_state = read_publisher(self.data_dir(), &options.pack_id)
            .await?
            .ok_or_else(|| {
                manifest_invalid("发布期间本机发布者状态已被移除，已中止更新 state.json")
            })?;
        if disk_state.epoch != initial_epoch
            || disk_state.serial != initial_serial
            || disk_state.signer != initial_signer
        {
            return Err(manifest_invalid(
                "发布期间本机发布者状态已变化（纪元、序号或签名公钥不一致），已中止覆盖 state.json",
            ));
        }

        // 校验全部通过后再更新本机状态与实例上次发布选项。
        state.serial = validated.next_serial;
        state.manifest_url = Some(validated.manifest_url.as_str().to_owned());
        state.files_base = files_base.as_ref().map(|u| u.as_str().to_owned());
        for blob in &owner_blobs {
            state.published_files.insert(blob.sha256.clone());
        }
        write_publisher(self.data_dir(), &state).await?;
        write_instance_publish(
            &version.dir,
            &InstancePublish {
                schema: INSTANCE_PUBLISH_SCHEMA,
                options: options.clone(),
            },
        )
        .await?;

        emit(
            events,
            CoreEvent::Publish(PublishStage::Published {
                path: destination.to_path_buf(),
            }),
        );

        Ok(PublishOutcome {
            destination: destination.to_path_buf(),
            epoch: state.epoch,
            serial: state.serial,
            link,
            new_files,
            new_bytes,
            platform_files: platform_count,
            owner_files: owner_count,
        })
    }

    /// 扫描指定的白名单顶层目录与根目录文件，复用 `export.rs` 的过滤规则；`tacz` 另见 [`is_published_tacz_file`]，
    /// `mods` 除启用的 jar 外还收 MCEF 的运行库，见 [`collect_mcef_libraries`]。
    async fn scan_publish_entries(
        &self,
        instance_id: &str,
        working_dir: &Path,
        mods_dir: &Path,
        entries: &[String],
        previewing: bool,
    ) -> Result<BTreeMap<String, ScannedEntry>> {
        let mut out: BTreeMap<String, ScannedEntry> = BTreeMap::new();
        let wanted: BTreeSet<&str> = entries.iter().map(String::as_str).collect();

        if wanted.contains("mods") {
            let listing = list_mods(mods_dir).await?;
            let mut files: Vec<PlannedFile> =
                listing.enabled.iter().map(|jar| jar.file.clone()).collect();
            let mods_root = mods_dir.to_path_buf();
            files.extend(
                tokio::task::spawn_blocking(move || collect_mcef_libraries(&mods_root)).await??,
            );
            out.insert(
                "mods".to_owned(),
                ScannedEntry {
                    files,
                    enabled_mods: listing.enabled,
                },
            );
        }

        let filled = if !wanted.contains("config") {
            FilledLines::default()
        } else if previewing {
            match read_filled_lines(working_dir).await {
                Ok(filled) => filled,
                Err(err) => {
                    tracing::warn!(
                        path = %filled_lines_path(working_dir).display(),
                        error = %err,
                        "补行记账读不出来，发布预览按没有记账统计配置"
                    );
                    FilledLines::default()
                }
            }
        } else {
            read_filled_lines(working_dir).await?
        };

        let remaining: Vec<String> = entries
            .iter()
            .filter(|name| name.as_str() != "mods")
            .cloned()
            .collect();
        let working = working_dir.to_path_buf();
        let instance_name = instance_id.to_owned();

        let walked = tokio::task::spawn_blocking(move || {
            let excluded: HashSet<String> = HashSet::new();
            let layout = GameLayout::new("game");
            let mut map: BTreeMap<String, ScannedEntry> = BTreeMap::new();
            let mut seen_folded: HashSet<String> = HashSet::new();

            for entry_name in remaining {
                let mut collected = CollectedExtra::default();
                let root = working.join(&entry_name);
                if SYNC_ROOT_FILES.contains(&entry_name.as_str()) {
                    match std::fs::symlink_metadata(&root) {
                        Ok(meta) if meta.file_type().is_file() => {
                            if let Ok(safe) = SafeRelativePath::new(entry_name.clone()) {
                                collected.files.push(PlannedFile {
                                    path: safe,
                                    source: root,
                                    size: meta.len(),
                                    content: None,
                                });
                            }
                        }
                        Ok(_) => {}
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                        Err(source) => {
                            return Err(petalfall_base::Error::Io { path: root, source });
                        }
                    }
                } else if SYNC_ROOT_DIRS.contains(&entry_name.as_str()) {
                    match std::fs::symlink_metadata(&root) {
                        Ok(meta) if meta.file_type().is_dir() => {
                            walk(&root, &entry_name, &excluded, &mut collected)?;
                            if entry_name == "config" {
                                for file in &mut collected.files {
                                    leave_out_filled_lines(file, &filled)?;
                                }
                            }
                            if entry_name == "tacz" {
                                collected
                                    .files
                                    .retain(|file| is_published_tacz_file(&file.path));
                            }
                        }
                        Ok(_) => {}
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                        Err(source) => {
                            return Err(petalfall_base::Error::Io { path: root, source });
                        }
                    }
                }
                collected.files.sort_by(|a, b| a.path.cmp(&b.path));
                collected.files.retain(|file| {
                    protected_landing(&layout, &instance_name, &file.path).is_none()
                        && seen_folded.insert(fold_case(file.path.as_str()))
                });
                map.insert(
                    entry_name,
                    ScannedEntry {
                        files: collected.files,
                        enabled_mods: Vec::new(),
                    },
                );
            }
            Ok(map)
        })
        .await??;

        out.extend(walked);
        Ok(out)
    }

    /// 识别平台上可下载的文件：
    /// - 启用的 `mods/*.jar` 复用 `export::identify_on_modrinth_with_status`；
    /// - `resourcepacks/`、`shaderpacks/` 与 `tacz/` 中的 `*.zip` 按 SHA-1 向 Modrinth 批量反查；
    /// - 两者里 Modrinth 认不出的再向 CurseForge 认，见 [`super::publish_curseforge`]。
    ///
    /// Modrinth 仅接受版本状态严格为 `listed` 且下载地址落在 `https://cdn.modrinth.com` 的文件（fail-closed）。
    /// 若 Modrinth 不可达或返回错误（非取消），保留此前已命中的结果，其余项降级为服主自托管。
    async fn identify_publish_platform_files(
        &self,
        id: &str,
        scanned: &BTreeMap<String, ScannedEntry>,
        precomputed_sha1: Option<&HashMap<String, String>>,
        precomputed_sizes: Option<&HashMap<String, u64>>,
        curseforge: impl FnOnce() -> Result<CurseForgeClient>,
        events: Option<&EventSink>,
    ) -> Result<HashMap<String, PlatformMatch>> {
        let mut hits: HashMap<String, PlatformMatch> = HashMap::new();
        let mut curseforge_candidates: Vec<CurseForgeCandidate> = Vec::new();

        // 1. 启用的 mods/*.jar 复用 export.rs 的卷宗 + 哈希反查，并严格校对 version.status == "listed"。
        if let Some(mods_entry) = scanned.get("mods")
            && !mods_entry.enabled_mods.is_empty()
        {
            let mut enabled_mods = mods_entry.enabled_mods.clone();
            if let Some(sizes) = precomputed_sizes {
                for jar in &mut enabled_mods {
                    if let Some(&actual_size) = sizes.get(jar.file.path.as_str()) {
                        jar.file.size = actual_size;
                    }
                }
            }
            let hashed_mods = self.hash_local_jars(enabled_mods, precomputed_sha1).await?;
            curseforge_candidates.extend(hashed_mods.iter().map(|hashed| CurseForgeCandidate {
                path: hashed.jar.file.path.as_str().to_owned(),
                source: hashed.jar.file.source.clone(),
                sha1: hashed.sha1.clone(),
                size: hashed.jar.file.size,
            }));
            emit(
                events,
                CoreEvent::Publish(PublishStage::QueryModrinth {
                    count: hashed_mods.len(),
                }),
            );
            // 阶段上一句已经报过；那边报的是导出整合包用的文字事件，发布弹窗按种类取句子。
            match self
                .identify_on_modrinth_with_status(id, hashed_mods, None)
                .await
            {
                Ok((indexed, _bundled)) => {
                    for (_, index_file, status) in indexed {
                        if status.as_deref() == Some("listed")
                            && let Some(raw_url) = index_file.downloads.first()
                            && let Ok(url) = Url::parse(raw_url)
                            && is_modrinth_cdn(&url)
                        {
                            hits.insert(
                                index_file.path.as_str().to_owned(),
                                PlatformMatch {
                                    url,
                                    curseforge: None,
                                },
                            );
                        }
                    }
                }
                Err(err) if is_cancelled_error(&err) => return Err(err),
                Err(err) => {
                    tracing::warn!(
                        error = %err,
                        "发布时向 Modrinth 反查 Mod 失败，已按服主自托管处理"
                    );
                }
            }
        }

        // 2. resourcepacks/、shaderpacks/ 与 tacz/ 下的 zip 按 SHA-1 批量向 Modrinth 反查。
        let mut pack_zips: Vec<PlannedFile> = Vec::new();
        for dir_name in ["resourcepacks", "shaderpacks", "tacz"] {
            if let Some(entry) = scanned.get(dir_name) {
                for file in &entry.files {
                    if file.path.as_str().to_ascii_lowercase().ends_with(".zip") {
                        let mut planned = file.clone();
                        if let Some(&actual_size) =
                            precomputed_sizes.and_then(|map| map.get(planned.path.as_str()))
                        {
                            planned.size = actual_size;
                        }
                        pack_zips.push(planned);
                    }
                }
            }
        }

        if !pack_zips.is_empty() {
            let hashed_zips = self.hash_planned_sha1(pack_zips, precomputed_sha1).await?;
            let mut unique_hashes: Vec<String> =
                hashed_zips.iter().map(|(_, sha1)| sha1.clone()).collect();
            unique_hashes.sort();
            unique_hashes.dedup();

            let modrinth = self.modrinth_client();
            let mut found: HashMap<String, ModrinthVersion> = HashMap::new();
            for batch in unique_hashes.chunks(HASHES_BATCH) {
                match self.cancellable(modrinth.versions_by_hashes(batch)).await {
                    Ok(Ok(batch_found)) => {
                        found.extend(
                            batch_found
                                .into_iter()
                                .map(|(h, v)| (h.to_ascii_lowercase(), v)),
                        );
                    }
                    Ok(Err(err)) => {
                        tracing::warn!(
                            error = %err,
                            "发布时向 Modrinth 反查资源包、光影或枪包失败，剩余项按服主自托管处理"
                        );
                        break;
                    }
                    Err(err) => return Err(err),
                }
            }
            for (file, sha1) in &hashed_zips {
                if let Some(version) = found.get(sha1)
                    && version.status.as_deref() == Some("listed")
                    && let Some(platform_file) = find_file(version, sha1)
                    && platform_file.size == file.size
                    && let Ok(url) = Url::parse(&platform_file.url)
                    && is_modrinth_cdn(&url)
                {
                    hits.insert(
                        file.path.as_str().to_owned(),
                        PlatformMatch {
                            url,
                            curseforge: None,
                        },
                    );
                }
            }
            curseforge_candidates.extend(hashed_zips.into_iter().map(|(file, sha1)| {
                CurseForgeCandidate {
                    path: file.path.as_str().to_owned(),
                    source: file.source,
                    sha1,
                    size: file.size,
                }
            }));
        }

        // 3. Modrinth 认不出的向 CurseForge 认：只对这些文件算指纹，Modrinth 认出的不再多问一次。
        curseforge_candidates.retain(|candidate| !hits.contains_key(&candidate.path));
        hits.extend(
            self.identify_publish_on_curseforge(curseforge_candidates, curseforge, events)
                .await?,
        );

        Ok(hits)
    }

    async fn hash_local_jars(
        &self,
        jars: Vec<LocalJar>,
        precomputed: Option<&HashMap<String, String>>,
    ) -> Result<Vec<HashedJar>> {
        if let Some(map) = precomputed {
            let mut out = Vec::with_capacity(jars.len());
            for jar in jars {
                self.ensure_not_cancelled()?;
                let sha1 = match map.get(jar.file.path.as_str()) {
                    Some(h) => h.clone(),
                    None => petalfall_base::fs::sha1_hex(&jar.file.source).await?,
                };
                out.push(HashedJar { jar, sha1 });
            }
            return Ok(out);
        }
        let cancel = self.cancel_token().cloned();
        bounded_map(jars, local_concurrency(), move |jar: LocalJar| {
            let cancel = cancel.clone();
            async move {
                if cancel.as_ref().is_some_and(|t| t.is_cancelled()) {
                    return Err(petalfall_modpack::Error::Cancelled.into());
                }
                let sha1 = petalfall_base::fs::sha1_hex(&jar.file.source).await?;
                Ok(HashedJar { jar, sha1 })
            }
        })
        .await
    }

    async fn hash_planned_sha1(
        &self,
        files: Vec<PlannedFile>,
        precomputed: Option<&HashMap<String, String>>,
    ) -> Result<Vec<(PlannedFile, String)>> {
        if let Some(map) = precomputed {
            let mut out = Vec::with_capacity(files.len());
            for file in files {
                self.ensure_not_cancelled()?;
                let sha1 = match map.get(file.path.as_str()) {
                    Some(h) => h.clone(),
                    None => petalfall_base::fs::sha1_hex(&file.source).await?,
                };
                out.push((file, sha1));
            }
            return Ok(out);
        }
        let cancel = self.cancel_token().cloned();
        bounded_map(files, local_concurrency(), move |file: PlannedFile| {
            let cancel = cancel.clone();
            async move {
                if cancel.as_ref().is_some_and(|t| t.is_cancelled()) {
                    return Err(petalfall_modpack::Error::Cancelled.into());
                }
                let sha1 = petalfall_base::fs::sha1_hex(&file.source).await?;
                Ok((file, sha1))
            }
        })
        .await
    }

    /// `notes` 是给服主看的文本，逐份写在清单旁边：文件名与内容。
    async fn write_publish_directory(
        &self,
        destination: &Path,
        owner_blobs: &[OwnerBlob],
        manifest_bytes: &[u8],
        signature_text: &str,
        notes: &[(&str, String)],
        events: Option<&EventSink>,
    ) -> Result<()> {
        // 写盘前再次复核目标路径（消除哈希与签名期间的窗口期，并拒绝符号链接）。
        ensure_destination_empty(destination).await?;

        tokio::fs::create_dir_all(destination)
            .await
            .map_err(|source| petalfall_base::Error::Io {
                path: destination.to_path_buf(),
                source,
            })?;

        let total_files = owner_blobs.len() as u64;
        let total_bytes: u64 = owner_blobs.iter().map(|b| b.size).sum();
        let started = Instant::now();
        let mut done_bytes = 0u64;

        emit(
            events,
            CoreEvent::Download(DownloadProgress {
                total: total_files,
                finished: 0,
                bytes: 0,
                total_bytes: Some(total_bytes),
                transferred: 0,
                speed: 0,
            }),
        );

        let files_root = destination.join("files");
        for (idx, blob) in owner_blobs.iter().enumerate() {
            self.ensure_not_cancelled()?;
            let prefix = &blob.sha256[..2];
            let target_dir = files_root.join(prefix);
            tokio::fs::create_dir_all(&target_dir)
                .await
                .map_err(|source| petalfall_base::Error::Io {
                    path: target_dir.clone(),
                    source,
                })?;
            let target_path = target_dir.join(&blob.sha256);
            match &blob.content {
                Some(bytes) => {
                    let actual_size = bytes.len() as u64;
                    let actual_sha256 = lower_hex(&Sha256::digest(bytes));
                    if actual_size != blob.size || actual_sha256 != blob.sha256 {
                        return Err(refused(PublishRefusal::FileChanged {
                            path: blob.source.clone(),
                            expected_size: blob.size,
                            expected_sha256: blob.sha256.clone(),
                            actual_size,
                            actual_sha256,
                        }));
                    }
                    petalfall_base::fs::atomic_write(&target_path, bytes).await?;
                }
                None => {
                    copy_and_verify_blob(
                        &blob.source,
                        &target_path,
                        &blob.sha256,
                        blob.size,
                        self.cancel_token().cloned(),
                    )
                    .await?;
                }
            }
            done_bytes += blob.size;
            let secs = started.elapsed().as_secs_f64();
            let speed = if secs > 0.0 {
                (done_bytes as f64 / secs) as u64
            } else {
                0
            };
            emit(
                events,
                CoreEvent::Download(DownloadProgress {
                    total: total_files,
                    finished: (idx + 1) as u64,
                    bytes: done_bytes,
                    total_bytes: Some(total_bytes),
                    transferred: 0,
                    speed,
                }),
            );
        }

        self.ensure_not_cancelled()?;
        petalfall_base::fs::atomic_write(destination.join("manifest.json"), manifest_bytes).await?;
        petalfall_base::fs::atomic_write(
            destination.join("manifest.json.minisig"),
            signature_text.as_bytes(),
        )
        .await?;
        for (name, text) in notes {
            petalfall_base::fs::atomic_write(destination.join(name), text.as_bytes()).await?;
        }
        Ok(())
    }
}

fn all_publish_entries() -> Vec<&'static str> {
    SYNC_ROOT_DIRS
        .iter()
        .chain(SYNC_ROOT_FILES.iter())
        .copied()
        .collect()
}

/// `tacz/` 只发布直接放在目录下、以 `.zip` 结尾的枪包文件。
///
/// TaCZ 自己也往这个目录写东西：默认枪包文件夹（附属 Mod 还能释放别的文件夹）在启动或 Mod 升级时整个重写，
/// `.export-state.json`、`tacz-pre.toml` 也是它写的。文件夹里分不清哪些是它生成、每次启动会重写的，解开的
/// 文件夹形式枪包也就一并不收：发布出去，订阅端照清单写回的与它重写的会来回覆盖。判法与平台整合包就地更新认枪包
/// 共用 [`is_gun_pack_path`]，两边认的是同一批文件。
fn is_published_tacz_file(path: &SafeRelativePath) -> bool {
    is_gun_pack_path(path.as_str())
}

/// MCEF 放 Chromium 运行库的目录，在 `mods/` 下。
const MCEF_LIBRARIES_DIR: &str = "mcef-libraries";

/// MCEF 的 Chromium 运行库（约 270 MB）不在 jar 里：游戏启动后它才从自己的下载地址取，而且先落校验和、再下压缩包，
/// 一次没下完，以后每次启动都当已经下好，不再重试。运行库随 Mod 一起发布，玩家装整合包时就由启动器下好。
/// 下载途中留下的压缩包与临时校验和不收；同在 `mods/` 下的浏览器缓存 `mcef-cache` 是玩家自己的数据，也不收。阻塞 IO。
fn collect_mcef_libraries(
    mods_dir: &Path,
) -> std::result::Result<Vec<PlannedFile>, petalfall_base::Error> {
    let root = mods_dir.join(MCEF_LIBRARIES_DIR);
    match std::fs::symlink_metadata(&root) {
        Ok(meta) if meta.file_type().is_dir() => {}
        Ok(_) => return Ok(Vec::new()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(petalfall_base::Error::Io { path: root, source }),
    }
    let mut collected = CollectedExtra::default();
    walk(
        &root,
        &format!("{MODS_DIR}/{MCEF_LIBRARIES_DIR}"),
        &HashSet::new(),
        &mut collected,
    )?;
    collected.files.retain(|file| {
        let name = file.path.as_str().to_ascii_lowercase();
        !name.ends_with(".tar.gz") && !name.ends_with(".temp")
    });
    collected.files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(collected.files)
}

fn default_policy_for(entry: &str) -> SyncPolicy {
    match entry {
        // 服务端只下发枪械数据，模型、贴图与音效要客户端本地有同一份枪包，所以枪包跟着整合包更新走。
        "mods" | "kubejs" | "scripts" | "tacz" => SyncPolicy::Managed,
        "config" | "defaultconfigs" | "resourcepacks" | "shaderpacks" => SyncPolicy::Soft,
        _ => SyncPolicy::Seed,
    }
}

fn allowed_policies_for(entry: &str) -> Vec<SyncPolicy> {
    if SYNC_ROOT_FILES.contains(&entry) {
        vec![SyncPolicy::Soft, SyncPolicy::Seed]
    } else {
        vec![SyncPolicy::Managed, SyncPolicy::Soft, SyncPolicy::Seed]
    }
}

fn default_dir_stat(entry: &str, files: u64, bytes: u64) -> PublishDirStat {
    PublishDirStat {
        entry: entry.to_owned(),
        policy: default_policy_for(entry),
        allowed: allowed_policies_for(entry),
        files,
        bytes,
        // servers.dat 默认不纳入，其余项只要存在文件就默认纳入。
        included: entry != "servers.dat" && files > 0,
    }
}

fn is_modrinth_cdn(url: &Url) -> bool {
    url.scheme().eq_ignore_ascii_case("https")
        && url
            .host_str()
            .is_some_and(|host| host.eq_ignore_ascii_case(MODRINTH_CDN_HOST))
}

pub(super) fn is_cancelled_error(err: &CoreError) -> bool {
    matches!(
        err,
        CoreError::Modpack(petalfall_modpack::Error::Cancelled)
            | CoreError::Download(petalfall_download::Error::Cancelled)
    )
}

async fn ensure_destination_empty(destination: &Path) -> Result<()> {
    let meta = match tokio::fs::symlink_metadata(destination).await {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(petalfall_base::Error::Io {
                path: destination.to_path_buf(),
                source,
            }
            .into());
        }
    };
    if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
        return Err(SignedSyncError::DestinationNotEmpty(destination.to_path_buf()).into());
    }
    let mut entries =
        tokio::fs::read_dir(destination)
            .await
            .map_err(|source| petalfall_base::Error::Io {
                path: destination.to_path_buf(),
                source,
            })?;
    if entries
        .next_entry()
        .await
        .map_err(|source| petalfall_base::Error::Io {
            path: destination.to_path_buf(),
            source,
        })?
        .is_some()
    {
        return Err(SignedSyncError::DestinationNotEmpty(destination.to_path_buf()).into());
    }
    Ok(())
}

struct ValidatedOptions {
    name: String,
    summary: Option<String>,
    homepage: Option<Url>,
    manifest_url: Url,
    files_base: Option<Url>,
    include: Vec<String>,
    policies: BTreeMap<String, SyncPolicy>,
    groups: Vec<SyncGroup>,
    group_ids: HashSet<String>,
    servers: Vec<SyncServer>,
    version: Option<String>,
    notes: Option<String>,
    valid_days: Option<u32>,
    moved_to: Option<Url>,
    next_serial: u64,
}

fn manifest_invalid(msg: impl Into<String>) -> CoreError {
    SignedSyncError::Manifest(SyncManifestError::Invalid(msg.into())).into()
}

fn refused(refusal: PublishRefusal) -> CoreError {
    SignedSyncError::Publish(refusal).into()
}

fn validate_publish_options(
    options: &PublishOptions,
    state: &PublisherState,
) -> Result<ValidatedOptions> {
    if !(1..=MAX_JS_SAFE_INT).contains(&state.epoch) {
        return Err(manifest_invalid(format!(
            "发布纪元 {} 超出允许范围",
            state.epoch
        )));
    }
    let next_serial = state
        .serial
        .checked_add(1)
        .filter(|&s| (1..=MAX_JS_SAFE_INT).contains(&s))
        .ok_or_else(|| manifest_invalid("发布序号已达上限"))?;

    let name = options.name.trim().to_owned();
    check_text_len_no_control(PublishText::PackName, &name, MAX_PACK_NAME_CHARS)?;

    let summary = normalize_opt_text(options.summary.as_deref());
    if let Some(ref s) = summary
        && s.chars().count() > MAX_PACK_SUMMARY_CHARS
    {
        return Err(manifest_invalid(format!(
            "pack.summary 超过上限 {MAX_PACK_SUMMARY_CHARS} 个字符"
        )));
    }

    let homepage = normalize_opt_text(options.homepage.as_deref())
        .map(|raw| parse_http_url("pack.homepage", &raw))
        .transpose()?;

    let manifest_url = parse_manifest_url(&options.manifest_url)?;

    let files_base = normalize_opt_text(options.files_base.as_deref())
        .map(|raw| parse_files_base_url(&raw))
        .transpose()?;
    // 订阅端只按清单的协议决定允不允许 http，HTTPS 清单配 http 基址能发出去，玩家却一个自托管文件也下不了。
    if let Some(ref base) = files_base
        && manifest_url.scheme() == "https"
        && base.scheme() != "https"
    {
        return Err(manifest_invalid(
            "清单地址使用 HTTPS 时，自托管文件基址也须使用 HTTPS",
        ));
    }

    let moved_to = normalize_opt_text(options.moved_to.as_deref())
        .map(|raw| parse_moved_to_url(&raw))
        .transpose()?;

    if let Some(mem) = options.memory_mb
        && !(1..=MAX_MEMORY_MB).contains(&mem)
    {
        return Err(manifest_invalid(format!(
            "recommended.memory_mb 必须在 1 到 {MAX_MEMORY_MB} 之间"
        )));
    }
    if let Some(java) = options.java_major
        && !(MIN_JAVA_MAJOR..=MAX_JAVA_MAJOR).contains(&java)
    {
        return Err(manifest_invalid(format!(
            "recommended.java_major 必须在 {MIN_JAVA_MAJOR} 到 {MAX_JAVA_MAJOR} 之间"
        )));
    }

    let version = normalize_opt_text(options.version.as_deref());
    if let Some(ref v) = version
        && v.chars().count() > MAX_VERSION_CHARS
    {
        return Err(manifest_invalid(format!(
            "release.version 超过上限 {MAX_VERSION_CHARS} 个字符"
        )));
    }

    let notes = normalize_opt_text(options.notes.as_deref());
    if let Some(ref n) = notes
        && n.chars().count() > MAX_NOTES_CHARS
    {
        return Err(manifest_invalid(format!(
            "release.notes 超过上限 {MAX_NOTES_CHARS} 个字符"
        )));
    }

    if let Some(days) = options.valid_days
        && !(1..=MAX_VALID_DAYS).contains(&days)
    {
        return Err(refused(PublishRefusal::ValidDays {
            max: MAX_VALID_DAYS,
        }));
    }

    // 校验并去重 include 与 policies。
    let mut include = Vec::with_capacity(options.include.len());
    let mut seen_inc = HashSet::new();
    let mut policies = BTreeMap::new();
    for entry in &options.include {
        let is_dir = SYNC_ROOT_DIRS.contains(&entry.as_str());
        let is_root = SYNC_ROOT_FILES.contains(&entry.as_str());
        if !is_dir && !is_root {
            return Err(manifest_invalid(format!(
                "纳入项「{entry}」不在允许白名单内"
            )));
        }
        if !seen_inc.insert(entry.clone()) {
            continue;
        }
        let policy = options
            .policies
            .get(entry)
            .copied()
            .unwrap_or_else(|| default_policy_for(entry));
        if is_root && policy == SyncPolicy::Managed {
            return Err(manifest_invalid(format!(
                "根目录文件「{entry}」不能使用 managed 策略，必须使用 soft 或 seed"
            )));
        }
        include.push(entry.clone());
        policies.insert(entry.clone(), policy);
    }

    // 校验可选组。
    if options.groups.len() > MAX_GROUPS {
        return Err(manifest_invalid(format!(
            "groups 数量超过上限 {MAX_GROUPS}"
        )));
    }
    let mut groups = Vec::with_capacity(options.groups.len());
    let mut group_ids = HashSet::with_capacity(options.groups.len());
    for g in &options.groups {
        validate_group_id(&g.id)?;
        if !group_ids.insert(g.id.clone()) {
            return Err(manifest_invalid(format!("存在重复的可选组 id「{}」", g.id)));
        }
        let gname = g.name.trim().to_owned();
        check_text_len_no_control(PublishText::GroupName, &gname, MAX_GROUP_NAME_CHARS)?;
        let gsummary = normalize_opt_text(g.summary.as_deref());
        if let Some(ref s) = gsummary
            && s.chars().count() > MAX_GROUP_SUMMARY_CHARS
        {
            return Err(manifest_invalid(format!(
                "groups[].summary 超过上限 {MAX_GROUP_SUMMARY_CHARS} 个字符"
            )));
        }
        groups.push(SyncGroup {
            id: g.id.clone(),
            name: gname,
            summary: gsummary,
            default: g.default,
        });
    }

    // 校验固定服务器。
    if options.servers.len() > MAX_SERVERS {
        return Err(manifest_invalid(format!(
            "servers 数量超过上限 {MAX_SERVERS}"
        )));
    }
    let mut servers = Vec::with_capacity(options.servers.len());
    for s in &options.servers {
        let sname = s.name.trim().to_owned();
        check_text_len_no_control(PublishText::ServerName, &sname, MAX_SERVER_NAME_CHARS)?;
        let addr = s.address.trim().to_owned();
        if addr.is_empty() || addr.chars().any(char::is_control) {
            return Err(refused(PublishRefusal::ServerAddressText { address: addr }));
        }
        parse_server_address(&addr).map_err(|err| {
            refused(PublishRefusal::ServerAddress {
                address: addr.clone(),
                problem: err.to_string(),
            })
        })?;
        servers.push(SyncServer {
            name: sname,
            address: addr,
        });
    }

    Ok(ValidatedOptions {
        name,
        summary,
        homepage,
        manifest_url,
        files_base,
        include,
        policies,
        groups,
        group_ids,
        servers,
        version,
        notes,
        valid_days: options.valid_days,
        moved_to,
        next_serial,
    })
}

fn parse_backup_keys(raw_keys: &[String]) -> Result<Vec<SignerKey>> {
    if raw_keys.len() > MAX_BACKUP_KEYS {
        return Err(
            SignedSyncError::Manifest(SyncManifestError::Invalid(format!(
                "backup_keys 数量超过上限 {MAX_BACKUP_KEYS}"
            )))
            .into(),
        );
    }
    let mut out = Vec::with_capacity(raw_keys.len());
    for raw in raw_keys {
        let key = SignerKey::from_base64(raw).map_err(|err| {
            SignedSyncError::Manifest(SyncManifestError::Invalid(format!(
                "backup_keys 公钥无效：{err}"
            )))
        })?;
        out.push(key);
    }
    Ok(out)
}

fn normalize_opt_text(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// `text` 已去掉首尾空白。
fn check_text_len_no_control(field: PublishText, text: &str, max: usize) -> Result<()> {
    if !(1..=max).contains(&text.chars().count()) {
        return Err(refused(PublishRefusal::TextLength { field, max }));
    }
    if text.chars().any(char::is_control) {
        return Err(refused(PublishRefusal::ControlChar {
            field,
            text: text.to_owned(),
        }));
    }
    Ok(())
}

fn validate_group_id(id: &str) -> Result<()> {
    let bytes = id.as_bytes();
    if bytes.is_empty()
        || bytes.len() > 32
        || !bytes
            .iter()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'))
    {
        return Err(
            SignedSyncError::Manifest(SyncManifestError::Invalid(format!(
                "可选组 id「{id}」须由 1 到 32 个小写字母、数字或连字符组成"
            )))
            .into(),
        );
    }
    Ok(())
}

fn parse_http_url(field: &str, raw: &str) -> Result<Url> {
    let invalid = |msg: String| -> CoreError {
        SignedSyncError::Manifest(SyncManifestError::Invalid(msg)).into()
    };
    let url = Url::parse(raw).map_err(|err| invalid(format!("{field} 不是合法地址：{err}")))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(invalid(format!("{field} 只允许 http 或 https 协议")));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(invalid(format!("{field} 不能带有用户信息")));
    }
    if url.host().is_none() {
        return Err(invalid(format!("{field} 缺少主机名")));
    }
    Ok(url)
}

fn parse_manifest_url(raw: &str) -> Result<Url> {
    let url = parse_http_url("manifest_url", raw.trim())?;
    if url.fragment().is_some() {
        return Err(SignedSyncError::Manifest(SyncManifestError::Invalid(
            "清单地址不能带有片段".into(),
        ))
        .into());
    }
    if url.path().ends_with('/') {
        return Err(SignedSyncError::Manifest(SyncManifestError::Invalid(
            "清单地址路径不能以 / 结尾".into(),
        ))
        .into());
    }
    Ok(url)
}

fn parse_files_base_url(raw: &str) -> Result<Url> {
    let url = parse_http_url("files_base", raw)?;
    if url.query().is_some() || url.fragment().is_some() || !url.path().ends_with('/') {
        return Err(SignedSyncError::Manifest(SyncManifestError::Invalid(
            "files_base 不能带查询串或片段，且路径必须以 / 结尾".into(),
        ))
        .into());
    }
    Ok(url)
}

fn parse_moved_to_url(raw: &str) -> Result<Url> {
    let url = parse_http_url("moved_to", raw)?;
    if url.fragment().is_some() {
        return Err(SignedSyncError::Manifest(SyncManifestError::Invalid(
            "moved_to 不能带有片段".into(),
        ))
        .into());
    }
    Ok(url)
}

fn default_files_base(manifest_url: &Url) -> Result<Url> {
    let mut base = manifest_url.clone();
    base.set_query(None);
    base.set_fragment(None);
    base.join("files/").map_err(|err| {
        SignedSyncError::Manifest(SyncManifestError::Invalid(format!(
            "无法由清单地址推导默认 files_base：{err}"
        )))
        .into()
    })
}

fn normalized_url_host(url: &Url) -> Result<String> {
    let raw = url
        .host_str()
        .ok_or_else(|| manifest_invalid("地址缺少主机名"))?;
    let unwrapped = raw
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(raw);
    if let Ok(ip) = unwrapped.parse::<std::net::IpAddr>() {
        Ok(ip.to_string())
    } else {
        Ok(raw.to_ascii_lowercase())
    }
}

/// 生成清单的 `hosts` 列表：`files_base` 主机与清单自身主机不同且非平台主机时写入；
/// `moved_to` 的主机绝不写进 `hosts`。
fn compute_manifest_hosts(manifest_url: &Url, files_base: Option<&Url>) -> Result<Vec<String>> {
    let manifest_host = normalized_url_host(manifest_url)?;
    let mut hosts = Vec::new();
    if let Some(fb) = files_base {
        let fb_host = normalized_url_host(fb)?;
        if fb_host != manifest_host && !SIGNED_PLATFORM_HOSTS.contains(&fb_host.as_str()) {
            hosts.push(fb_host);
        }
    }
    Ok(hosts)
}

fn truncate_to_seconds(dt: DateTime<Utc>) -> DateTime<Utc> {
    DateTime::from_timestamp(dt.timestamp(), 0).unwrap_or(dt)
}

/// 单遍读取文件（或已剥离补行的内存内容），同时算出小写十六进制 SHA-256、SHA-1 与实际读取字节数。
async fn hash_planned_file(file: &PlannedFile) -> Result<(String, String, u64)> {
    if let Some(bytes) = &file.content {
        let sha256 = lower_hex(&Sha256::digest(bytes));
        let sha1 = lower_hex(&Sha1::digest(bytes));
        return Ok((sha256, sha1, bytes.len() as u64));
    }
    let path = file.source.clone();
    tokio::task::spawn_blocking(move || {
        let mut handle =
            std::fs::File::open(&path).map_err(|source| petalfall_base::Error::Io {
                path: path.clone(),
                source,
            })?;
        let mut h256 = Sha256::new();
        let mut h1 = Sha1::new();
        let mut total_read = 0u64;
        let mut buf = [0u8; HASH_CHUNK];
        loop {
            let read = handle
                .read(&mut buf)
                .map_err(|source| petalfall_base::Error::Io {
                    path: path.clone(),
                    source,
                })?;
            if read == 0 {
                break;
            }
            h256.update(&buf[..read]);
            h1.update(&buf[..read]);
            total_read += read as u64;
        }
        Ok::<_, petalfall_base::Error>((
            lower_hex(&h256.finalize()),
            lower_hex(&h1.finalize()),
            total_read,
        ))
    })
    .await?
    .map_err(Into::into)
}

/// 边流式复制边计算 SHA-256 与字节数写到同目录临时文件，核对与清单完全一致后再原子改名就位；
/// 若中途源文件被修改、IO 失败或被取消，立即清理临时文件并报错中止。
async fn copy_and_verify_blob(
    source: &Path,
    target_path: &Path,
    expected_sha256: &str,
    expected_size: u64,
    cancel: Option<CancellationToken>,
) -> Result<()> {
    let source = source.to_path_buf();
    let target_path = target_path.to_path_buf();
    let expected_sha256 = expected_sha256.to_owned();
    tokio::task::spawn_blocking(move || {
        let parent = target_path
            .parent()
            .ok_or_else(|| petalfall_base::Error::Io {
                path: target_path.clone(),
                source: std::io::Error::new(std::io::ErrorKind::InvalidInput, "目标路径缺少父目录"),
            })?;
        let seq = COPY_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = parent.join(format!(
            ".{}.{}.{seq}.tmp",
            expected_sha256,
            std::process::id()
        ));

        let copy_result = (|| -> Result<(String, u64)> {
            let mut reader =
                std::fs::File::open(&source).map_err(|err| petalfall_base::Error::Io {
                    path: source.clone(),
                    source: err,
                })?;
            let mut writer = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)
                .map_err(|err| petalfall_base::Error::Io {
                    path: tmp_path.clone(),
                    source: err,
                })?;

            let mut hasher = Sha256::new();
            let mut copied = 0u64;
            let mut buf = [0u8; HASH_CHUNK];
            loop {
                if cancel.as_ref().is_some_and(|t| t.is_cancelled()) {
                    return Err(petalfall_modpack::Error::Cancelled.into());
                }
                let read = reader
                    .read(&mut buf)
                    .map_err(|err| petalfall_base::Error::Io {
                        path: source.clone(),
                        source: err,
                    })?;
                if read == 0 {
                    break;
                }
                writer
                    .write_all(&buf[..read])
                    .map_err(|err| petalfall_base::Error::Io {
                        path: tmp_path.clone(),
                        source: err,
                    })?;
                hasher.update(&buf[..read]);
                copied += read as u64;
            }
            writer.flush().map_err(|err| petalfall_base::Error::Io {
                path: tmp_path.clone(),
                source: err,
            })?;
            writer.sync_all().map_err(|err| petalfall_base::Error::Io {
                path: tmp_path.clone(),
                source: err,
            })?;
            Ok((lower_hex(&hasher.finalize()), copied))
        })();

        let (actual_sha256, copied_bytes) = match copy_result {
            Ok(pair) => pair,
            Err(err) => {
                let _ = std::fs::remove_file(&tmp_path);
                return Err(err);
            }
        };

        if copied_bytes != expected_size || actual_sha256 != expected_sha256 {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(refused(PublishRefusal::FileChanged {
                path: source,
                expected_size,
                expected_sha256,
                actual_size: copied_bytes,
                actual_sha256,
            }));
        }

        if let Err(err) = std::fs::rename(&tmp_path, &target_path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(petalfall_base::Error::Io {
                path: target_path,
                source: err,
            }
            .into());
        }
        Ok(())
    })
    .await?
}

fn lower_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// 发布时凭什么用主私钥签名。
enum PublishAuth {
    Passphrase(String),
    Grant(PublishGrant),
}

/// 读本机的发布状态与加密主私钥；没建过钥匙、没导出过备份或私钥不在都报 `BackupRequired`。
pub(super) async fn read_local_signer(
    data_dir: &Path,
    pack_id: &str,
) -> Result<(PublisherState, EncryptedSecretKey)> {
    let state = read_publisher(data_dir, pack_id)
        .await?
        .filter(|state| state.backup_exported_at != 0)
        .ok_or(SignedSyncError::BackupRequired)?;
    match read_signer_secret(data_dir, pack_id).await {
        Ok(secret) => Ok((state, secret)),
        Err(CoreError::Base(petalfall_base::Error::Io { source, .. }))
            if source.kind() == std::io::ErrorKind::NotFound =>
        {
            Err(SignedSyncError::BackupRequired.into())
        }
        Err(err) => Err(err),
    }
}

pub(super) fn local_signer_key(state: &PublisherState) -> Result<SignerKey> {
    SignerKey::from_base64(&state.signer)
        .map_err(|err| manifest_invalid(format!("本机保存的签名公钥格式不对：{err}")))
}

/// 在阻塞线程池取得主私钥并签出预哈希签名；口令错只报 `PassphraseWrong`，绝不记录或回显口令。
async fn sign_manifest_bytes(
    secret: EncryptedSecretKey,
    auth: PublishAuth,
    manifest_bytes: Vec<u8>,
    trusted_comment: String,
) -> Result<String> {
    tokio::task::spawn_blocking(move || {
        let key = match auth {
            PublishAuth::Passphrase(passphrase) => unlock_secret_key(&secret, &passphrase)?,
            PublishAuth::Grant(PublishGrant(key)) => key,
        };
        key.sign(&manifest_bytes, &trusted_comment)
    })
    .await?
    .map_err(map_local_signing_error)
}

/// 本机主私钥解开或签名失败时报什么。
pub(super) fn map_local_signing_error(err: SigningError) -> CoreError {
    match err {
        SigningError::WrongPassphrase => CoreError::SignedSync(SignedSyncError::PassphraseWrong),
        // 签名用的是本机 signer.key，不是备份文件：它解析不了说明本机这份坏了
        SigningError::Malformed(msg) => CoreError::SignedSync(SignedSyncError::SignerCorrupt(msg)),
        // 归成清单无效的话，服主看到的会是给订阅方的那句「请联系服主修正」
        SigningError::Failed(msg) => {
            CoreError::SignedSync(SignedSyncError::KeyOperationFailed(msg))
        }
    }
}

#[cfg(test)]
mod tests;
