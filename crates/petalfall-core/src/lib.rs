// Copyright (C) 2026 Shinoyuki_Miyako
// SPDX-License-Identifier: AGPL-3.0-only
// 本程序代码按 AGPL-3.0-only 授权，另附 AGPL 第 7 条的附加条款；两者见源代码根目录的 LICENSE 与 LICENSE-ADDITIONAL-TERMS.md。
// Licensed under AGPL-3.0-only with additional terms under section 7 of the AGPL; see LICENSE and LICENSE-ADDITIONAL-TERMS.md at the root of the source code.

//! petalfall-core（L4 门面）
//!
//! 组合下层各 crate，向 Tauri 外壳与 CLI 暴露一套粗粒度异步 API：版本清单/发现、版本安装（原版 +
//! Fabric/Quilt）、微软/离线账户、离线启动、资源聚合搜索，并持有全局配置（config.json）与统一的
//! 进度/事件通道。目标是让上层只依赖本 crate 即可完成端到端流程。
//!
//! 结构：
//! - [`config`]：全局配置与下载源三档策略。
//! - [`error`]：门面统一错误 [`CoreError`]，各下层错误 `#[from]` 冒泡。
//! - [`event`]：进度/事件模型（[`CoreEvent`] / [`EventSink`] / [`DownloadProgress`]）。
//! - [`facade`]：门面结构 [`Petalfall`] 与共享装配；各操作分散在 `versions`/`install`/`auth`/`launch`/`search`。
//! - 系统设置相关：[`folders`]（游戏目录并存与首次启动）、[`memory`]（内存建议）、[`servers`]（固定服务器与
//!   状态查询）、[`network`]（连通性探测）、[`news`]（官方资讯与启动器资讯）、[`updates`]（Mod 更新检查与存量身份反查）、
//!   [`launcher_update`]（启动器自更新包的下载源排序）、[`java`]（Java 取用与运行时下载）。
//!
//! ```no_run
//! # async fn demo() -> petalfall_core::Result<()> {
//! use petalfall_core::Petalfall;
//! let petalfall = Petalfall::load().await?;
//! let manifest = petalfall.list_manifest().await?;
//! println!("最新正式版：{}", manifest.latest.release);
//! # Ok(())
//! # }
//! ```

pub mod appearance;
pub mod art;
mod asset_effect;
pub mod auth;
mod authlib;
pub mod base_versions;
pub mod bisect;
pub mod blocked;
pub mod compat;
pub mod config;
mod connector;
pub mod cover_image;
pub mod crashdiag;
pub mod data_format;
#[cfg(test)]
mod data_format_snapshot;
pub mod data_packs;
pub mod deps;
pub mod diag_bundle;
pub mod disk_usage;
mod download_stage;
pub mod error;
pub mod event;
pub mod export;
pub mod facade;
mod failure;
pub mod folders;
pub mod foreign;
mod game_lang;
mod game_settings;
mod gpu;
pub mod history;
pub mod install;
mod instance_clone;
pub mod instance_install;
pub mod instance_move;
mod instance_upgrade;
pub mod instances;
mod isolation_switch;
pub mod java;
pub mod launch;
mod launch_cause;
pub mod launcher_update;
pub mod ledger;
pub mod link_guard;
pub mod loaders;
pub mod local_file;
pub mod memory;
pub mod mod_health;
mod mod_migration;
mod modfs;
pub mod modpack;
pub mod modpack_follow;
mod modpack_open;
pub mod modpack_summary;
pub mod mods;
pub mod modversions;
mod move_copy;
mod move_deps;
mod move_journal;
pub mod network;
pub mod news;
mod pack_desired_curseforge;
pub mod pack_detach;
mod pack_fetch_curseforge;
pub mod pack_follow;
pub mod pack_gate;
pub mod pack_identify;
pub mod pack_landing;
pub mod pack_link;
mod pack_retry;
pub mod pack_signals;
pub mod pack_signed;
mod pack_source_curseforge;
pub mod pack_sync;
pub mod packs;
pub mod playtime;
pub mod plugin_revocation;
pub mod plugins;
pub mod reattach;
pub mod redact;
pub mod resource_hub;
pub mod resources;
pub mod revocation;
pub mod screenshots;
pub mod search;
pub mod servers;
pub mod session;
mod sources;
pub mod starter;
pub mod template;
pub mod ui_shape;
pub mod update_prefs;
pub mod updates;
mod upgrade_carry;
mod upgrade_record;
pub mod usage_notice;
mod version_files;
pub mod versions;
mod workdir;
pub mod world_backup;
pub mod worlds;

// ---- 门面自身的公开类型 ----
pub use appearance::{
    AccentColor, Appearance, AppearanceMode, AppearancePatch, CoverStyle, UiScale,
};
pub use asset_effect::AssetEffect;
pub use base_versions::HiddenVersion;
pub use bisect::{
    BisectConclusion, BisectEvent, BisectEventSink, BisectReport, BisectUnsupportedReason,
    TrialKind, TrialRecord, TrialVerdict,
};
pub use blocked::{BlockedFile, ClaimReport, ClaimedFile};
pub use compat::{
    CompatReason, Compatibility, InstalledCopy, InstalledSource, InstanceMatch, InstanceSources,
    MatchState,
};
pub use config::{
    AfterLaunch, ConfigFieldReset, ConfigRecovery, ConfigStore, DownloadSourcePolicy,
    MemorySettings, NamedDirectory, ParkedDirectory, PetalfallConfig, PinnedServer, ProxyMode,
    WorldBackupSettings,
};
pub use cover_image::CoverImageError;
pub use crashdiag::{CrashClue, CrashReport, CrashSource, CrashSuspect, LaunchLog, ScannedFile};
pub use data_packs::DataPackUpdate;
pub use deps::{InstallPlan, OptionalDependency, PlannedItem, SkipNote};
pub use diag_bundle::{DiagnosticBundleOutcome, DiagnosticBundleRequest, HostFacts};
pub use disk_usage::{
    CleanupOutcome, DiskUsage, InstanceUsage, UnresolvedKind, UnresolvedReason, UnresolvedVersion,
    UnusedFiles,
};
pub use error::{
    CoreError, GameDirProblem, JavaPathProblem, OfflineFallbackRefusal, Result, SkinChangeRefusal,
};
pub use event::{CoreEvent, DownloadProgress, EventSink, InstallPhase, PublishStage};
pub use export::{
    BundleReason, ExportBlock, ExportBundledMod, ExportExtra, ExportExtraStat, ExportIndexedMod,
    ExportMatch, ModpackExportOptions, ModpackExportOutcome, ModpackExportPreview,
    ModpackExportTarget, discard_export_leftovers,
};
pub use facade::Petalfall;
pub use failure::{FailureReason, RecordKind, UnknownRecordFormat};
pub use folders::{GameDirectoryEntry, GameDirectoryInspection};
pub use foreign::{
    ExpectedType, ForeignBroken, ForeignImportOutcome, ForeignImportPreview, ForeignInstance,
    ForeignInstanceRef, ForeignInvalidReason, ForeignLaunchSettings, ForeignLauncher,
    ForeignSource, ForeignUnsupportedReason, IgnoredReason, IgnoredSetting, JsonFault, JsonProblem,
    LauncherProfile, LauncherSettingsBroken, LauncherSettingsEntry, LauncherSettingsPreview,
    MappedSettings, PreparedForeignImport, ProfileKind, ProfileLabel, ProfilesFile, SettingField,
    SettingsSource, UnsupportedComponent,
};
pub use game_settings::{
    GraphicsBackend, KeysFit, SettingsApplied, SettingsBackupInfo, SettingsPart, SettingsSharePlan,
    SettingsTarget,
};
pub use history::{History, HistoryEvent, HistoryStore, RollbackBlock, RollbackCheck};
pub use install::{InstallOutcome, LoaderChoice};
pub use instance_clone::{CloneBlocker, CloneOutcome, ClonePreview, NotReadyReason};
pub use instance_move::{
    MoveBlocker, MoveFollowUp, MoveFollowUpReason, MoveOutcome, MovePreview, MoveRecovery,
    MoveRequest,
};
pub use instance_upgrade::{
    CurrentUnknownReason, MigrationChoice, ModFailure, UpgradeBlocker, UpgradeOutcome,
    UpgradePreview, UpgradeRequest,
};
pub use isolation_switch::IsolationMove;
pub use java::{JavaUpdate, JavaUpdateOutcome, RemovedJavaPath};
pub use launch::{
    FailureCode, InstanceLaunchSettings, JavaChoice, LaunchAccount, LaunchEvent, LaunchEventSink,
    LaunchFailed, LaunchFailure, LaunchPhase, LaunchRequest, LaunchStage, LaunchWarning,
    OtherSession, OtherSessions, QuickPlay, resolve_memory,
};
pub use launcher_update::{PackageCandidate, SourceRegion, order_package_sources};
pub use ledger::{Ledger, LedgerEntry, LedgerStore, UpdateHold};
pub use local_file::{LocalFile, LocalFileKind, identify_local_file};
pub use mod_migration::{LookupFailure, ModMigration, ModMigrationItem, UpgradeTarget};
pub use modfs::is_mod_file_busy;
pub use modpack::{
    DiscardedImport, ImportSelection, InstanceDirCreated, InstanceModpack, ModpackInstallOutcome,
    ModpackPreview, ModpackSource, PackFileAvailability, PackFileOrigin, PackModEntry,
    PreparedModpack, read_instance_modpack, validate_instance_name,
};
pub use modpack_follow::{
    LatestOutcome, ModpackUpdateCheck, ModpackVersionBrief, UnreachableReason,
};
pub use modpack_summary::ModpackSummary;
pub use mods::{
    InstanceMod, LocalModOutcome, LocalModRefusal, ModInstallOutcome, ModSource, ModToggleOutcome,
};
pub use modversions::ProjectInfo;
pub use news::{LauncherChannel, NewsFeed, NewsItem, NewsTag};
pub use pack_detach::DetachOutcome;
pub use pack_follow::AutoFollowPreview;
pub use pack_gate::{
    BlockCause, GateInputs, GateMode, GateResult, PackGateNotice, PackGateVerdict,
    VersionChoice as PackGateVersionChoice,
};
pub use pack_identify::OriginLookup;
pub use pack_link::{
    PackLink, PackLinkError, PackLinkPreview, VersionLink, pack_hash_prefix, parse_pack_link,
};
pub use pack_signals::{ProjectRef, SignalOutcome};
pub use pack_sync::model::OwnerSnapshot;
pub use pack_sync::{
    BackupClear, BackupUsage, FinishMode, FollowLevel, HistoryEntry, ManagedMod, PendingApply,
    PlanChoices, PlannedUpdate, SyncError, SyncOutcome, SyncStatus, UpdateRequest, UpdateTarget,
    VersionChoice,
};
pub use packs::{LocalPackOutcome, LocalPackRefusal, PackOrigin, PackUpdates, pack_folder};
pub use playtime::{InstanceMinutes, PlayDay, PlayRange, PlayStats, PlaySummary};
pub use reattach::{RecordAccount, RecordFile, RecordSlot, RunningRecord, ScannedRecord};
pub use resources::is_safe_file_name;
pub use resources::{Replacing, ResourceInstallOutcome, ResourceTarget, SavedFile};
pub use revocation::{
    InstancePackFacts, KillSwitch as RevocationKillSwitch, LedgerFileHash, RevocationHit,
    RevocationList, RevocationParseError, RevocationStatus, RevokedHash, RevokedProject,
    RevokedVersion, StoredRevocations, SwitchLevel, SwitchState, parse_revocation_list,
};
pub use screenshots::InstanceScreenshots;
pub use servers::{KnownServer, ServerMonitor, ServerStatus};
pub use session::{
    BusyReason, DuplicateSession, Finished, GameExit, GameRun, GameSessions, JavaUsed, Occupant,
    ReserveRefused, RunningSnapshot, SessionBusy, SessionReservation, SessionTicket,
};
pub use starter::{
    StarterEntry, StarterGroup, StarterMissing, StarterMissingReason, StarterMod, StarterMods,
    starter_table,
};
pub use template::{TEMPLATE_FILES, TemplateFile, TemplateInfo, TemplateOutcome, TemplateSkip};
pub use ui_shape::{MAX_RECENT_CARDS, UiShape, UiShapePatch};
pub use updates::{ModChangelog, ModUpdates, UpdateCandidate};
pub use upgrade_record::{
    RecordedBackup, RevertOutcome, SnapshotItem, UpgradeRecord, UpgradeStage,
};
pub use usage_notice::UsageNoticeAcceptance;
pub use world_backup::{
    AutoBackupOutcome, BackupOutcome, ExportOutcome, RecoverableWorld, RecoverableWorlds,
    RestoreOutcome, WorldBackup, WorldBackupList,
};

pub use auth::{MSA_CLIENT_ID_ENV, perform_microsoft_login};

pub use art::{ArtDownloadProgress, ArtDownloadStage};
pub use art::{
    ArtStatus, DefaultSkin, DefaultSkinSet, DownloadedClient, SkinInfo, TexResponse,
    TextureService, ThumbError, default_skin,
};
pub use art::{
    CapeDraft, CapeDraftError, CapeInfo, DraftKind, DraftSkin, MAX_SKIN_FILE_BYTES, SkinDraft,
    SkinFileError, SkinFormat, prepare_skin_file,
};
pub use art::{ClipboardImage, RegisteredShot, clipboard_image};
pub use auth::{
    AheadOutcome, AuthServerInfo, AuthlibLogin, AuthlibPending, RENEW_AHEAD_CHECK_EVERY,
    RENEW_AHEAD_WITHIN, RotationGate, SettledRotations, VerifyTiming,
};
pub use auth::{SkinChange, SkinChangeOutcome};

// ---- 透传下层类型，让上层只依赖本 crate ----
pub use petalfall_auth::UploadableTextures;
pub use petalfall_auth::{Account, AccountType, DeviceCodeResponse, GameProfile};
pub use petalfall_auth::{
    AccountCredentials, AccountStatus, CapeRef, MicrosoftCredentials, MinecraftProfile, OwnedCape,
    ProfileTextures, SkinModel, SkinRef, YggdrasilCredentials,
};
pub use petalfall_install::{LoaderFit, LoaderSummary, OptiFineBuild, VanillaSummary};
pub use petalfall_instance::{
    BackupKind, BrokenReason, BrokenVersion, DiscoveredVersion, FileFault, IsolationPolicy,
    VersionScan, WorldScope,
};
pub use petalfall_java::{DetectSource, InstalledRuntime, JavaInstallation, JavaVersion};
pub use petalfall_launch::{
    CrashCategory, CrashDiagnosis, ExitCodeKind, ExitCodeNote, ExitReport, KillSwitch,
    LauncherLevel, LimitReason, LoaderClass, LogBatchSink, LogEntry, LogLine, LogMarker, LogSource,
    LogStream, MemoryAdvice, MemoryEstimate, MemoryLimit, NeedFactor, QuickPlayMode,
    QuickPlaySupport, QuickPlayTarget, SessionEnded, SessionOutcome, SessionSummary, SystemMemory,
    analyze, command_line_charset, detect_crash, game_line_level, probe_system_memory,
};
pub use petalfall_modplatform::{
    AggregateResult, DependencyKind, InstalledMod, MetadataFormat, ModDependency, ModLoader,
    ModMetadata, ModVersionInfo, Platform, PlatformError, ReleaseChannel, ResourceType, SearchHit,
    SearchQuery, SortField,
};
// 发现页：聚合搜索的合并结果与翻页游标、工程详情。
pub use petalfall_modplatform::{
    BodyFormat, DependencyProject, HitSource, PlatformCursor, ProjectDetail, SearchCursor,
    SearchEntry, SkipReason, SkippedPlatform,
};
// 发现页的中文名：查询改写的选择与结果、挂在结果与详情上的中文名。
pub use petalfall_modplatform::{ZhCandidate, ZhKind, ZhMode, ZhName, ZhOutcome, ZhQuery};
pub use petalfall_version::{LoaderInfo, LoaderKind, ManifestVersion, VersionManifest};
pub use search::SearchPage;
// 版本先后、发布通道、数据格式号这些发布规则只有 petalfall-release 一份实现；整个模块转出，
// 外壳与 CLI 经这里用，不直接依赖它。
pub use petalfall_release as release;

// 插件系统：外壳经这里取用，不直接依赖 petalfall-plugin。
pub use petalfall_plugin as plugin;

// 微软登录端点表（集成测试经 [`Petalfall::with_msa_endpoints`] 注入本地 mock）与取消令牌
// （长任务快照经 [`Petalfall::with_cancel`] 挂上，命令层用同一类型登记与触发取消）。
pub use petalfall_auth::MsaEndpoints;
pub use petalfall_download::CancellationToken;
// 下载密钥被拒时命令层按平台给出码与提示。
pub use petalfall_download::CredentialRealm;
// 全部下载共用的闸：外壳下载自更新包时经门面取它限速。
pub use petalfall_download::{DownloadGate, GateTicket};
// 任务的暂停开关：命令层随任务登记一个，经 [`Petalfall::with_pause`] 挂到快照上。
pub use petalfall_download::PauseSwitch;

// 实例管理：列表、设置、内容、删除、改名、侧栏固定；按实例名新建与补全；加载器版本与版本清单概览。
pub use instance_install::{
    InstalledLoader, InstanceInstallOutcome, InstanceRequest, MarkerSettlement, RepairOutcome,
    RepairPlan,
};
pub use instances::{
    DeletionPreview, InstanceSummary, InstanceVersion, LEGACY_JAVA_MAJOR, MAX_SIDEBAR_PINS,
    Readable, ReadyVersion, broken_reason_text,
};
pub use loaders::{LoaderEndpoints, LoaderVersionInfo, ManifestOverview, VersionRequirements};
pub use petalfall_instance::{
    BackupArgumentProblem, CoverBackground, CoverImageSlot, DataPackEntry, Disposer, EnvVar,
    FoundWorld, GameMode, IncompleteKind, IncompleteMarker, IncompleteOutcome, InstallSpec,
    InstanceContent, InstancePacks, IsolationOverride, JavaSelection, LaunchHooks, LevelInfo,
    LevelSummary, ListedResourcePack, ListedShaderPack, MarkerError, MarkerStore, NameViolation,
    PackEntry, PackInfo, PackKind, PackMeta, PinsViolation, RecycleBin, Resolution,
    ResolvedIsolation, ResourcePackEntry, SettingsViolation, ShaderPackEntry, VersionSettings,
    WorldDataPacks, WorldEntry, WorldProblem, cover_image_dir, is_safe_instance_id,
};

pub use petalfall_instance::{ScreenshotFile, is_screenshot_file_name};

// 各下层 crate 的错误类型：上层（命令边界）要把每一种都映射成稳定的错误码，故全部透传。
pub use petalfall_auth::AuthError;
pub use petalfall_base::Error as BaseError;
pub use petalfall_download::Error as DownloadError;
pub use petalfall_install::Error as InstallError;
pub use petalfall_instance::Error as InstanceError;
pub use petalfall_java::Error as JavaError;
pub use petalfall_launch::LaunchError;
pub use petalfall_modpack::Error as ModpackError;
pub use petalfall_modpack::{LeftOut, PackFormat, PackLoader, PackLoaderKind, PathValidationError};
pub use petalfall_modplatform::Error as ModPlatformError;
pub use petalfall_version::Error as VersionError;
