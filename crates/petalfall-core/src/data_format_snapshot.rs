//! 落盘类型的快照守卫：改了写进数据目录或游戏目录的类型，却忘了判断要不要加数据格式号时，这里的测试会挂。
//!
//! 覆盖本 crate 写下的二十二种文件，每种在 `testdata/data-format/current/` 下有一份样本：
//! - 数据目录：全局配置 `config.json`、游玩记录 `playtime.json`、运行中游戏的记录 `running-game.json`、
//!   模板元数据 `templates/default/template.json`、移动日志 `moves/<token>.json`（文件名随每次移动变，样本叫
//!   `move-journal.json`）、吊销列表拉取时刻 `revocations/fetched.json`（样本叫 `revocations-fetched.json`）、
//!   自托管签名整合包服主发布状态 `sync-publisher/<pack_id>/state.json`（样本叫 `sync-publisher-state.json`）。
//! - 游戏目录：依赖版本记录 `.petalfall/base-versions.json`；每个实例 `versions/<id>/.petalfall/` 下的最近一次
//!   崩溃报告 `last-crash.json`、整合包信息 `modpack.json`、来源卷宗 `ledger.json`、变更历史 `history.json`、
//!   最近一次升级游戏版本的记录 `upgrade.json`，整合包就地更新的订阅 `subscription.json`、归属账本
//!   `sync-state.json`、应用日志 `sync-journal.json`、更新记录 `sync-history.json`、备份记录
//!   `sync-backups/<备份 id>/backup.json`（样本叫 `sync-backup.json`），以及自托管签名整合包的订阅绑定
//!   `pack-sync-signed.json` 与实例发布选项 `publish.json`（样本叫 `instance-publish.json`）；工作目录
//!   `.petalfall/` 下补进模组默认设置的行的记账 `filled-options.json`、应用游戏设置之前留的备份记录
//!   `settings-backup/backup.json`（样本叫 `settings-backup.json`；隔离实例在实例目录下，不隔离的在游戏目录下）。
//!
//! 就地更新的五种文件各带自己的格式号、永远是 1，读到不认识的键与取值原样写回：样本里另放一份不认识的取值
//! （`future_value`）与不认识的键，读回再写出要与盘上逐字节相同。
//!
//! 离线账户文件 `offline_accounts.json` 的文件名由本 crate 定，落盘类型与序列化却在 petalfall-auth，样本登记在
//! 那边的快照守卫里，这里不重复。
//!
//! 样本把每个字段都填上非默认值（`Option` 都是 `Some`，集合不空，config.json 的保留区放一个不认识的键），每个
//! 持久化枚举的每个取值都出现：守的是落盘形状，不是业务规则。样本一律用结构体字面量写全字段，类型加了字段这里
//! 先编译不过。能走生产代码的写函数的就写进临时目录再读回比对，写盘方式一变快照也跟着变；整合包信息的写盘在
//! 导入流程中间够不着，按它的写法（pretty）直接序列化。
//!
//! 一份文件只装得下某个枚举的一个取值时（配置里的各个设置项、运行记录的账户类型、移动日志的阶段、整合包信息的
//! 格式与加载器、升级记录的阶段），样本是若干份完整内容组成的 JSON 数组：每份按生产代码写出后逐行缩进两格、以逗号隔开包进方括号，
//! 与把这些内容当作数组整体 pretty 序列化的结果逐字节相同。
//!
//! 挂了怎么办：
//! - 快照比对挂了：落盘形状变了，按失败信息里的规则判断要不要加数据格式号。
//! - 编译不过或取值数组的测试挂了：持久化枚举加了取值。补上 match 分支，把新取值按声明顺序加进旁边的数组，
//!   样本随之变化，再按上一条判断。
//! - 格式常量的测试挂了：自带格式版本的文件升了版本，旧版本会拒读，按同一份规则加号，再改登记值。
//! - 冻结目录的测试挂了：`testdata/data-format/` 下的号目录与数据格式号对不上。
//!
//! 新增一种落盘文件时这里抓不到，要自己在这里加上它的样本。

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use petalfall_auth::AccountType;
use petalfall_instance::{InstallSpec, IsolationPolicy, PETALFALL_META_DIR};
use petalfall_launch::{CrashCategory, ExitCodeKind, ExitCodeNote, ProcessIdentity};
use petalfall_modpack::sync_manifest::{ReleaseStamp, SyncPolicy};
use petalfall_modpack::{PackFormat, PackLoader, PackLoaderKind, SourceFormat};
use petalfall_modplatform::Platform;
use petalfall_release::data_format::DATA_FORMAT;
use serde::de::DeserializeOwned;
use serde_json::json;

use crate::appearance::{AccentColor, Appearance, AppearanceMode, CoverStyle, UiScale};
use crate::config::{
    AfterLaunch, CarriedOver, ConfigStore, DownloadSourcePolicy, MemorySettings, NamedDirectory,
    ParkedDirectory, PetalfallConfig, PinnedServer, ProxyMode, UiLanguage, WorldBackupSettings,
};
use crate::crashdiag::{
    CRASH_REPORT_FILE, CRASH_REPORT_FORMAT, CrashClue, CrashReport, CrashSource, CrashSuspect,
    ScannedFile, save_crash_report,
};
use crate::facade::Petalfall;
use crate::game_lang::{FilledLines, record_filled_lines};
use crate::game_settings::{BACKUP_DIR, BACKUP_RECORD, SettingsBackup, SettingsFile, write_backup};
use crate::history::{HistoryEvent, HistoryStore};
use crate::instances::record_base_versions_in;
use crate::launch::LaunchWarning;
use crate::ledger::{Ledger, LedgerEntry, LedgerStore, UpdateHold};
use crate::modpack::{InstanceModpack, MODPACK_INFO_SCHEMA};
use crate::move_journal::{MoveJournal, MoveStage};
use crate::pack_signed::publisher_store::{
    INSTANCE_PUBLISH_SCHEMA, InstancePublish, PUBLISHER_STATE_FILE, PUBLISHER_STATE_SCHEMA,
    PublishGroup, PublishOptions, PublishServer, PublisherState, publisher_dir,
    read_instance_publish, read_publisher, write_instance_publish, write_publisher,
};
use crate::pack_signed::{
    BINDING_FILE, BINDING_SCHEMA, INSTANCE_PUBLISH_FILE, SignedBinding, SignedMode, read_binding,
    write_binding,
};
use crate::pack_sync::hash::{Checksum, FileMark};
use crate::pack_sync::model::VersionRef;
use crate::pack_sync::policy::FilePolicy;
use crate::pack_sync::steps::INSTANCE_JSON_TARGET;
use crate::pack_sync::store::{
    ApplyJournal, AutoConsent, BACKUP_RECORD_FILE, BackupClass, BackupFile, BackupOrigin,
    BackupRecord, DelistKind, DelistSignal, Established, FileOrigin, FollowLevel, HashSource,
    HistoryEntry, HistoryKind, HistoryMod, JournalKind, JournalStep, LedgerFile, Lenient,
    ModifiedVersion, PackRecord, Pause, PauseReason, Provenance, SUBSCRIPTION_FILE,
    SUBSCRIPTION_FORMAT, SYNC_BACKUP_FORMAT, SYNC_BACKUPS_DIR, SYNC_HISTORY_FILE,
    SYNC_HISTORY_FORMAT, SYNC_JOURNAL_FILE, SYNC_JOURNAL_FORMAT, SYNC_STATE_FILE,
    SYNC_STATE_FORMAT, SourceKind, StoredLine, Subscription, SyncHistory, SyncState,
    append_history, list_backups, load_history, load_journal, load_state, load_subscription,
    save_backup_record, save_journal, save_state, update_subscription,
};
use crate::playtime::{
    DayRecord, DirectoryBook, InstanceRecord, PLAYTIME_FILE, PLAYTIME_FORMAT, PlayBook, PlayLibrary,
};
use crate::reattach::{RECORD_FORMAT, RecordAccount, RecordSlot, RunningRecord};
use crate::revocation::{REVOCATION_DIR, REVOCATION_FETCHED_FILE};
use crate::session::JavaUsed;
use crate::template::{TEMPLATE_META_FILE, TemplateMeta, fill_staging};
use crate::ui_shape::UiShape;
use crate::upgrade_record::{
    RecordedBackup, SnapshotItem, UPGRADE_RECORD_FILE, UPGRADE_RECORD_VERSION, UpgradeRecord,
    UpgradeStage, save_upgrade_record,
};
use crate::usage_notice::UsageNoticeAcceptance;

/// 自带格式版本的常量与登记值：常量一改就与登记值对不上，逼改动的人同步判断数据格式号。
const REGISTERED_FORMATS: [(&str, u32, u32); 13] = [
    ("PLAYTIME_FORMAT", PLAYTIME_FORMAT, 2),
    ("RECORD_FORMAT", RECORD_FORMAT, 1),
    ("CRASH_REPORT_FORMAT", CRASH_REPORT_FORMAT, 2),
    ("MODPACK_INFO_SCHEMA", MODPACK_INFO_SCHEMA, 1),
    ("UPGRADE_RECORD_VERSION", UPGRADE_RECORD_VERSION, 1),
    ("SUBSCRIPTION_FORMAT", SUBSCRIPTION_FORMAT, 1),
    ("SYNC_STATE_FORMAT", SYNC_STATE_FORMAT, 1),
    ("SYNC_JOURNAL_FORMAT", SYNC_JOURNAL_FORMAT, 1),
    ("SYNC_HISTORY_FORMAT", SYNC_HISTORY_FORMAT, 1),
    ("SYNC_BACKUP_FORMAT", SYNC_BACKUP_FORMAT, 1),
    ("BINDING_SCHEMA", BINDING_SCHEMA, 1),
    ("PUBLISHER_STATE_SCHEMA", PUBLISHER_STATE_SCHEMA, 1),
    ("INSTANCE_PUBLISH_SCHEMA", INSTANCE_PUBLISH_SCHEMA, 1),
];

/// 样本里的路径一律用正斜杠：反斜杠的 Windows 路径在不同平台上序列化出的样子不一样。
const GAME_DIR: &str = "D:/Games/.minecraft";
const INSTANCE_ID: &str = "1.21.1-Fabric";
const INSTANCE_DIR: &str = "D:/Games/.minecraft/versions/1.21.1-Fabric";
const JAVA_PATH: &str = "C:/Java/jdk-21/bin/javaw.exe";

fn data_format_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("testdata")
        .join("data-format")
}

/// 把写出的字节与 `current/<sample_file>` 比对；不一致时把判断规则与新内容整份打在信息里。
fn assert_matches_snapshot(disk_file: &str, sample_file: &str, written: &[u8]) {
    let path = data_format_dir().join("current").join(sample_file);
    let written = std::str::from_utf8(written)
        .unwrap_or_else(|err| panic!("{disk_file} 写出的内容不是 UTF-8：{err}"));
    let expected = format!("{written}\n");
    // 工作树开着 autocrlf，检出的样本是 CRLF 行尾。
    let snapshot = match std::fs::read_to_string(&path) {
        Ok(text) => Some(text.replace("\r\n", "\n")),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => panic!("读不了快照样本 {}：{err}", path.display()),
    };
    let difference = match &snapshot {
        Some(text) if *text == expected => return,
        Some(_) => format!("与样本 {} 不一致", path.display()),
        None => format!("样本 {} 不存在（落盘文件改了名也算）", path.display()),
    };
    panic!(
        "落盘文件 {disk_file} 的形状变了：{difference}。\n\
         数据格式号还是现在这个值的旧版本读到改动后写出的这个文件时，只要出现下面任一情况，就必须给数据格式号加一：\
         报错、拒绝，或把文件当作损坏改名留存、删除；读成别的意思并据此行事；写坏或丢掉用户找不回来的信息\
         （除 config.json 外，多数文件保存一次就丢掉不认识的字段）。持久化枚举新增取值、自带格式版本升版本都属于这一类，\
         只有 config.json 里登记了字段级容忍的枚举例外。\n\
         - 都不会（例如只加了带默认值、丢了也能再设一次的设置项）：把下面的新内容存进上面这个样本文件。\n\
         - 会：先给数据格式号加一，把 current/ 整个复制成以旧号命名的目录冻结，再更新 current/。\n\
         判断规则与步骤见 docs/architecture.md 的「数据格式号」。\n\
         ----- {sample_file} 新内容开始 -----\n\
         {expected}\
         ----- {sample_file} 新内容结束 -----"
    );
}

fn read_written(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_else(|err| panic!("读不回写出的 {}：{err}", path.display()))
}

/// 把若干份完整的落盘内容拼成 JSON 数组文本：每行缩进两格、份与份之间用逗号隔开。各份都是 pretty 写法时，
/// 结果与把它们当作数组整体 pretty 序列化逐字节相同。
fn json_array(documents: &[Vec<u8>]) -> Vec<u8> {
    let parts: Vec<String> = documents
        .iter()
        .map(|document| {
            std::str::from_utf8(document)
                .expect("serde_json 的输出必是 UTF-8")
                .lines()
                .map(|line| format!("  {line}"))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect();
    format!("[\n{}\n]", parts.join(",\n")).into_bytes()
}

/// 一份文件装不下全部取值时，第 i 份用每个枚举的第 i 个取值，不够就从头轮转。
fn pick<T: Copy>(values: &[T], i: usize) -> T {
    values[i % values.len()]
}

/// serde 为枚举声明的全部取值（落盘拼写，按声明顺序）。遇到不认识的取值时 serde 的报错会把全部取值列出来
/// （serde_core 的 `de::Error::unknown_variant`），借它拿到枚举自己的取值表，与手写的数组对照。
fn declared_variants<T: DeserializeOwned + std::fmt::Debug>(
    unknown: serde_json::Value,
) -> Vec<String> {
    let message = serde_json::from_value::<T>(unknown)
        .expect_err("空字符串不是任何取值")
        .to_string();
    let (_, listed) = message
        .split_once(", expected ")
        .unwrap_or_else(|| panic!("serde 的报错里没有取值表：{message}"));
    listed
        .split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

// ---- 持久化枚举的全部取值 ----
//
// 每个 match 都不带通配分支：枚举加了取值，这里先编译不过。补分支时把新取值按声明顺序加进旁边的数组，
// 样本就会带上它，快照比对随之提醒判断数据格式号。

const DOWNLOAD_SOURCE_POLICIES: [DownloadSourcePolicy; 3] = [
    DownloadSourcePolicy::Auto,
    DownloadSourcePolicy::OfficialFirst,
    DownloadSourcePolicy::MirrorFirst,
];

fn download_source_policy_spelling(value: DownloadSourcePolicy) -> &'static str {
    match value {
        DownloadSourcePolicy::Auto => "auto",
        DownloadSourcePolicy::OfficialFirst => "official_first",
        DownloadSourcePolicy::MirrorFirst => "mirror_first",
    }
}

const ISOLATION_POLICIES: [IsolationPolicy; 5] = [
    IsolationPolicy::Disabled,
    IsolationPolicy::ModLoadersOnly,
    IsolationPolicy::NonReleaseOnly,
    IsolationPolicy::ModLoadersAndNonRelease,
    IsolationPolicy::All,
];

fn isolation_policy_spelling(value: IsolationPolicy) -> &'static str {
    match value {
        IsolationPolicy::Disabled => "disabled",
        IsolationPolicy::ModLoadersOnly => "mod_loaders_only",
        IsolationPolicy::NonReleaseOnly => "non_release_only",
        IsolationPolicy::ModLoadersAndNonRelease => "mod_loaders_and_non_release",
        IsolationPolicy::All => "all",
    }
}

const APPEARANCE_MODES: [AppearanceMode; 3] = [
    AppearanceMode::Day,
    AppearanceMode::Night,
    AppearanceMode::System,
];

fn appearance_mode_spelling(value: AppearanceMode) -> &'static str {
    match value {
        AppearanceMode::Day => "day",
        AppearanceMode::Night => "night",
        AppearanceMode::System => "system",
    }
}

const ACCENT_COLORS: [AccentColor; 3] = [
    AccentColor::Sakura,
    AccentColor::Amethyst,
    AccentColor::Moss,
];

fn accent_color_spelling(value: AccentColor) -> &'static str {
    match value {
        AccentColor::Sakura => "sakura",
        AccentColor::Amethyst => "amethyst",
        AccentColor::Moss => "moss",
    }
}

const COVER_STYLES: [CoverStyle; 2] = [CoverStyle::Art, CoverStyle::Texture];

fn cover_style_spelling(value: CoverStyle) -> &'static str {
    match value {
        CoverStyle::Art => "art",
        CoverStyle::Texture => "texture",
    }
}

const UI_SCALES: [UiScale; 4] = [UiScale::P100, UiScale::P110, UiScale::P125, UiScale::P150];

fn ui_scale_spelling(value: UiScale) -> &'static str {
    match value {
        UiScale::P100 => "100",
        UiScale::P110 => "110",
        UiScale::P125 => "125",
        UiScale::P150 => "150",
    }
}

const AFTER_LAUNCHES: [AfterLaunch; 3] =
    [AfterLaunch::Keep, AfterLaunch::Minimize, AfterLaunch::Close];

fn after_launch_spelling(value: AfterLaunch) -> &'static str {
    match value {
        AfterLaunch::Keep => "keep",
        AfterLaunch::Minimize => "minimize",
        AfterLaunch::Close => "close",
    }
}

const UI_LANGUAGES: [UiLanguage; 3] = [UiLanguage::ZhCn, UiLanguage::EnUs, UiLanguage::ZhTw];

fn ui_language_spelling(value: UiLanguage) -> &'static str {
    match value {
        UiLanguage::ZhCn => "zh-CN",
        UiLanguage::EnUs => "en-US",
        UiLanguage::ZhTw => "zh-TW",
    }
}

const PROXY_MODES: [ProxyMode; 4] = [
    ProxyMode::System,
    ProxyMode::None,
    ProxyMode::Http,
    ProxyMode::Socks5,
];

fn proxy_mode_spelling(value: ProxyMode) -> &'static str {
    match value {
        ProxyMode::System => "system",
        ProxyMode::None => "none",
        ProxyMode::Http => "http",
        ProxyMode::Socks5 => "socks5",
    }
}

const ACCOUNT_TYPES: [AccountType; 3] = [
    AccountType::Microsoft,
    AccountType::Offline,
    AccountType::AuthlibInjector,
];

fn account_type_spelling(value: AccountType) -> &'static str {
    match value {
        AccountType::Microsoft => "microsoft",
        AccountType::Offline => "offline",
        AccountType::AuthlibInjector => "authlib_injector",
    }
}

const LAUNCH_WARNINGS: [LaunchWarning; 14] = [
    LaunchWarning::GamePath,
    LaunchWarning::InstanceName,
    LaunchWarning::OnedriveFolder,
    LaunchWarning::IcloudFolder,
    LaunchWarning::LongPlayerName,
    LaunchWarning::PlayerNameChars,
    LaunchWarning::JvmMemoryUnit,
    LaunchWarning::JvmMinOverMax,
    LaunchWarning::JvmMaxTooLow,
    LaunchWarning::AutoMemoryShort,
    LaunchWarning::ModMissingDependency,
    LaunchWarning::ModDependencyVersion,
    LaunchWarning::ModDuplicate,
    LaunchWarning::AssetsIncomplete,
];

fn launch_warning_spelling(value: LaunchWarning) -> &'static str {
    match value {
        LaunchWarning::GamePath => "game_path",
        LaunchWarning::InstanceName => "instance_name",
        LaunchWarning::OnedriveFolder => "onedrive_folder",
        LaunchWarning::IcloudFolder => "icloud_folder",
        LaunchWarning::LongPlayerName => "long_player_name",
        LaunchWarning::PlayerNameChars => "player_name_chars",
        LaunchWarning::JvmMemoryUnit => "jvm_memory_unit",
        LaunchWarning::JvmMinOverMax => "jvm_min_over_max",
        LaunchWarning::JvmMaxTooLow => "jvm_max_too_low",
        LaunchWarning::AutoMemoryShort => "auto_memory_short",
        LaunchWarning::ModMissingDependency => "mod_missing_dependency",
        LaunchWarning::ModDependencyVersion => "mod_dependency_version",
        LaunchWarning::ModDuplicate => "mod_duplicate",
        LaunchWarning::AssetsIncomplete => "assets_incomplete",
    }
}

const CRASH_CATEGORIES: [CrashCategory; 17] = [
    CrashCategory::ManualDebugCrash,
    CrashCategory::JavaVersionMismatch,
    CrashCategory::OutOfMemory,
    CrashCategory::JvmArgsInvalid,
    CrashCategory::MissingLanguageProvider,
    CrashCategory::GameVersionMismatch,
    CrashCategory::DependencyVersionMismatch,
    CrashCategory::MissingDependency,
    CrashCategory::OptifineIncompatible,
    CrashCategory::MixinFailure,
    CrashCategory::DuplicateMod,
    CrashCategory::NativeLibraryMissing,
    CrashCategory::IntelGraphicsDriver,
    CrashCategory::GraphicsDriver,
    CrashCategory::CorruptedJar,
    CrashCategory::LoopbackUnavailable,
    CrashCategory::NativeCrash,
];

fn crash_category_spelling(value: CrashCategory) -> &'static str {
    match value {
        CrashCategory::ManualDebugCrash => "manual_debug_crash",
        CrashCategory::JavaVersionMismatch => "java_version_mismatch",
        CrashCategory::OutOfMemory => "out_of_memory",
        CrashCategory::JvmArgsInvalid => "jvm_args_invalid",
        CrashCategory::MissingLanguageProvider => "missing_language_provider",
        CrashCategory::GameVersionMismatch => "game_version_mismatch",
        CrashCategory::DependencyVersionMismatch => "dependency_version_mismatch",
        CrashCategory::MissingDependency => "missing_dependency",
        CrashCategory::OptifineIncompatible => "optifine_incompatible",
        CrashCategory::MixinFailure => "mixin_failure",
        CrashCategory::DuplicateMod => "duplicate_mod",
        CrashCategory::NativeLibraryMissing => "native_library_missing",
        CrashCategory::IntelGraphicsDriver => "intel_graphics_driver",
        CrashCategory::GraphicsDriver => "graphics_driver",
        CrashCategory::CorruptedJar => "corrupted_jar",
        CrashCategory::LoopbackUnavailable => "loopback_unavailable",
        CrashCategory::NativeCrash => "native_crash",
    }
}

const CRASH_SOURCES: [CrashSource; 4] = [
    CrashSource::SessionLog,
    CrashSource::CrashReport,
    CrashSource::HsErr,
    CrashSource::ExitCode,
];

fn crash_source_spelling(value: CrashSource) -> &'static str {
    match value {
        CrashSource::SessionLog => "session_log",
        CrashSource::CrashReport => "crash_report",
        CrashSource::HsErr => "hs_err",
        CrashSource::ExitCode => "exit_code",
    }
}

const MOVE_STAGES: [MoveStage; 4] = [
    MoveStage::Copying,
    MoveStage::Committing,
    MoveStage::Committed,
    MoveStage::Settled,
];

fn move_stage_spelling(value: MoveStage) -> &'static str {
    match value {
        MoveStage::Copying => "copying",
        MoveStage::Committing => "committing",
        MoveStage::Committed => "committed",
        MoveStage::Settled => "settled",
    }
}

const UPGRADE_STAGES: [UpgradeStage; 3] = [
    UpgradeStage::Installing,
    UpgradeStage::Migrating,
    UpgradeStage::Done,
];

fn upgrade_stage_spelling(value: UpgradeStage) -> &'static str {
    match value {
        UpgradeStage::Installing => "installing",
        UpgradeStage::Migrating => "migrating",
        UpgradeStage::Done => "done",
    }
}

const SETTINGS_FILES: [SettingsFile; 2] = [SettingsFile::Options, SettingsFile::Servers];

fn settings_file_spelling(value: SettingsFile) -> &'static str {
    match value {
        SettingsFile::Options => "options",
        SettingsFile::Servers => "servers",
    }
}

const SNAPSHOT_ITEMS: [SnapshotItem; 3] = [
    SnapshotItem::VersionJson,
    SnapshotItem::ClientJar,
    SnapshotItem::InstallRecord,
];

fn snapshot_item_spelling(value: SnapshotItem) -> &'static str {
    match value {
        SnapshotItem::VersionJson => "version_json",
        SnapshotItem::ClientJar => "client_jar",
        SnapshotItem::InstallRecord => "install_record",
    }
}

const PACK_FORMATS: [PackFormat; 2] = [PackFormat::Modrinth, PackFormat::CurseForge];

fn pack_format_spelling(value: PackFormat) -> &'static str {
    match value {
        PackFormat::Modrinth => "modrinth",
        PackFormat::CurseForge => "curseforge",
    }
}

const SOURCE_FORMATS: [SourceFormat; 3] = [
    SourceFormat::Mcbbs,
    SourceFormat::Hmcl,
    SourceFormat::MultiMc,
];

fn source_format_spelling(value: SourceFormat) -> &'static str {
    match value {
        SourceFormat::Mcbbs => "mcbbs",
        SourceFormat::Hmcl => "hmcl",
        SourceFormat::MultiMc => "multimc",
    }
}

/// 卷宗与整合包信息里的来源平台。卷宗对未知平台没有容忍，旧版本读到新取值整份失败。
const PLATFORMS: [Platform; 2] = [Platform::Modrinth, Platform::CurseForge];

fn platform_spelling(value: Platform) -> &'static str {
    match value {
        Platform::Modrinth => "modrinth",
        Platform::CurseForge => "curseforge",
    }
}

const PACK_LOADER_KINDS: [PackLoaderKind; 4] = [
    PackLoaderKind::Fabric,
    PackLoaderKind::Quilt,
    PackLoaderKind::Forge,
    PackLoaderKind::NeoForge,
];

fn pack_loader_kind_spelling(value: PackLoaderKind) -> &'static str {
    match value {
        PackLoaderKind::Fabric => "fabric",
        PackLoaderKind::Quilt => "quilt",
        PackLoaderKind::Forge => "forge",
        PackLoaderKind::NeoForge => "neoforge",
    }
}

fn update_holds() -> [UpdateHold; 2] {
    [
        UpdateHold::Ignored,
        UpdateHold::Pinned {
            version_id: "mc1.21.1-0.6.0".into(),
        },
    ]
}

fn update_hold_spelling(value: &UpdateHold) -> &'static str {
    match value {
        UpdateHold::Ignored => "ignored",
        UpdateHold::Pinned { .. } => "pinned",
    }
}

fn history_events() -> [HistoryEvent; 4] {
    [
        HistoryEvent::Install {
            id: "1767225600-001".into(),
            at: 1_767_225_600,
            files: vec![
                "sodium-fabric-0.5.13.jar".into(),
                "fabric-api-0.110.0.jar".into(),
            ],
        },
        HistoryEvent::Update {
            id: "1767229200-001".into(),
            at: 1_767_229_200,
            file_name: "sodium-fabric-0.6.0.jar".into(),
            old_file: "sodium-fabric-0.5.13.jar".into(),
            backup_file: Some("sodium-fabric-0.5.13.jar.1.old".into()),
            from_version: "mc1.21.1-0.5.13".into(),
            to_version: "mc1.21.1-0.6.0".into(),
            title: Some("Sodium".into()),
            from_version_number: Some("0.5.13".into()),
            to_version_number: Some("0.6.0".into()),
        },
        HistoryEvent::Rollback {
            id: "1767232800-001".into(),
            at: 1_767_232_800,
            reverted_event: "1767229200-001".into(),
        },
        HistoryEvent::Remove {
            id: "1767236400-001".into(),
            at: 1_767_236_400,
            files: vec!["fabric-api-0.110.0.jar.disabled".into()],
        },
    ]
}

fn history_event_spelling(value: &HistoryEvent) -> &'static str {
    match value {
        HistoryEvent::Install { .. } => "install",
        HistoryEvent::Update { .. } => "update",
        HistoryEvent::Rollback { .. } => "rollback",
        HistoryEvent::Remove { .. } => "remove",
    }
}

// 整合包就地更新的枚举落盘时都包在 Lenient 里：旧版本读到新取值不报错、原样写回。取值数组照样要齐，样本里每个
// 取值都出现一次，另加一个 UNKNOWN_SPELLING。

const UNKNOWN_SPELLING: &str = "future_value";

const FOLLOW_LEVELS: [FollowLevel; 3] = [FollowLevel::None, FollowLevel::Prompt, FollowLevel::Auto];

fn follow_level_spelling(value: FollowLevel) -> &'static str {
    match value {
        FollowLevel::None => "none",
        FollowLevel::Prompt => "prompt",
        FollowLevel::Auto => "auto",
    }
}

const SOURCE_KINDS: [SourceKind; 2] = [SourceKind::Platform, SourceKind::Signed];

fn source_kind_spelling(value: SourceKind) -> &'static str {
    match value {
        SourceKind::Platform => "platform",
        SourceKind::Signed => "signed",
    }
}

const PAUSE_REASONS: [PauseReason; 4] = [
    PauseReason::Rollback,
    PauseReason::Downgrade,
    PauseReason::Delisted,
    PauseReason::TeamChanged,
];

fn pause_reason_spelling(value: PauseReason) -> &'static str {
    match value {
        PauseReason::Rollback => "rollback",
        PauseReason::Downgrade => "downgrade",
        PauseReason::Delisted => "delisted",
        PauseReason::TeamChanged => "team_changed",
    }
}

const DELIST_KINDS: [DelistKind; 2] = [DelistKind::Version, DelistKind::Project];

fn delist_kind_spelling(value: DelistKind) -> &'static str {
    match value {
        DelistKind::Version => "version",
        DelistKind::Project => "project",
    }
}

const ESTABLISHED: [Established; 2] = [Established::Import, Established::Backfill];

fn established_spelling(value: Established) -> &'static str {
    match value {
        Established::Import => "import",
        Established::Backfill => "backfill",
    }
}

const HASH_SOURCES: [HashSource; 2] = [HashSource::Computed, HashSource::PlatformNow];

fn hash_source_spelling(value: HashSource) -> &'static str {
    match value {
        HashSource::Computed => "computed",
        HashSource::PlatformNow => "platform_now",
    }
}

const FILE_ORIGINS: [FileOrigin; 2] = [FileOrigin::Remote, FileOrigin::Override];

fn file_origin_spelling(value: FileOrigin) -> &'static str {
    match value {
        FileOrigin::Remote => "remote",
        FileOrigin::Override => "override",
    }
}

const FILE_POLICIES: [FilePolicy; 4] = [
    FilePolicy::Managed,
    FilePolicy::Soft,
    FilePolicy::Seed,
    FilePolicy::Other,
];

fn file_policy_spelling(value: FilePolicy) -> &'static str {
    match value {
        FilePolicy::Managed => "managed",
        FilePolicy::Soft => "soft",
        FilePolicy::Seed => "seed",
        FilePolicy::Other => "other",
    }
}

const PROVENANCES: [Provenance; 3] = [
    Provenance::Platform,
    Provenance::Bundled,
    Provenance::Unknown,
];

fn provenance_spelling(value: Provenance) -> &'static str {
    match value {
        Provenance::Platform => "platform",
        Provenance::Bundled => "bundled",
        Provenance::Unknown => "unknown",
    }
}

const JOURNAL_KINDS: [JournalKind; 3] = [
    JournalKind::Update,
    JournalKind::Rollback,
    JournalKind::Adopt,
];

fn journal_kind_spelling(value: JournalKind) -> &'static str {
    match value {
        JournalKind::Update => "update",
        JournalKind::Rollback => "rollback",
        JournalKind::Adopt => "adopt",
    }
}

const BACKUP_CLASSES: [BackupClass; 2] = [BackupClass::Pack, BackupClass::Player];

fn backup_class_spelling(value: BackupClass) -> &'static str {
    match value {
        BackupClass::Pack => "pack",
        BackupClass::Player => "player",
    }
}

const BACKUP_ORIGINS: [BackupOrigin; 3] = [
    BackupOrigin::Update,
    BackupOrigin::Rollback,
    BackupOrigin::Adopt,
];

fn backup_origin_spelling(value: BackupOrigin) -> &'static str {
    match value {
        BackupOrigin::Update => "update",
        BackupOrigin::Rollback => "rollback",
        BackupOrigin::Adopt => "adopt",
    }
}

const HISTORY_KINDS: [HistoryKind; 5] = [
    HistoryKind::Update,
    HistoryKind::Rollback,
    HistoryKind::Finish,
    HistoryKind::Revert,
    HistoryKind::Adopt,
];

fn history_kind_spelling(value: HistoryKind) -> &'static str {
    match value {
        HistoryKind::Update => "update",
        HistoryKind::Rollback => "rollback",
        HistoryKind::Finish => "finish",
        HistoryKind::Revert => "revert",
        HistoryKind::Adopt => "adopt",
    }
}

const SIGNED_MODES: [SignedMode; 2] = [SignedMode::Auto, SignedMode::Ask];

fn signed_mode_spelling(value: SignedMode) -> &'static str {
    match value {
        SignedMode::Auto => "auto",
        SignedMode::Ask => "ask",
    }
}

const SYNC_POLICIES: [SyncPolicy; 3] = [SyncPolicy::Managed, SyncPolicy::Soft, SyncPolicy::Seed];

fn sync_policy_spelling(value: SyncPolicy) -> &'static str {
    match value {
        SyncPolicy::Managed => "managed",
        SyncPolicy::Soft => "soft",
        SyncPolicy::Seed => "seed",
    }
}

// ---- 样本 ----

fn config_samples() -> Vec<PetalfallConfig> {
    let count = [
        DOWNLOAD_SOURCE_POLICIES.len(),
        ISOLATION_POLICIES.len(),
        APPEARANCE_MODES.len(),
        ACCENT_COLORS.len(),
        COVER_STYLES.len(),
        UI_SCALES.len(),
        AFTER_LAUNCHES.len(),
        UI_LANGUAGES.len(),
        PROXY_MODES.len(),
    ]
    .into_iter()
    .max()
    .expect("取值数组不空");
    let mut unrecognized = serde_json::Map::new();
    unrecognized.insert(
        "future_setting".into(),
        json!({ "enabled": true, "level": 3 }),
    );
    (0..count)
        .map(|i| PetalfallConfig {
            download_source: pick(&DOWNLOAD_SOURCE_POLICIES, i),
            version_list_source: pick(&DOWNLOAD_SOURCE_POLICIES, i + 1),
            download_concurrency: 32,
            limit_download_speed: true,
            download_speed_limit: 2 * 1024 * 1024,
            memory: MemorySettings {
                max_mb: 6144,
                min_mb: Some(1024),
                auto: false,
            },
            isolation_policy: pick(&ISOLATION_POLICIES, i),
            msa_client_id: Some("11111111-2222-3333-4444-555555555555".into()),
            game_directory: Some(PathBuf::from(GAME_DIR)),
            selected_version: Some(INSTANCE_ID.into()),
            cache_directory: Some(PathBuf::from("D:/PetalfallCache")),
            auto_download_java: false,
            appearance: Appearance {
                mode: pick(&APPEARANCE_MODES, i),
                accent: pick(&ACCENT_COLORS, i),
                petals: false,
                panorama: true,
                reduce_motion: true,
                cover_background: pick(&COVER_STYLES, i),
                performance_mode: true,
                ui_scale: pick(&UI_SCALES, i),
                log_wrap: true,
            },
            sidebar_pins: vec![INSTANCE_ID.into(), "樱花生存".into()],
            after_launch: pick(&AFTER_LAUNCHES, i),
            check_updates: false,
            default_java: Some(PathBuf::from(JAVA_PATH)),
            default_resolution: Some(petalfall_instance::Resolution {
                width: 1920,
                height: 1080,
            }),
            default_fullscreen: true,
            global_jvm_args: vec!["-Dfile.encoding=UTF-8".into()],
            global_env_vars: vec![petalfall_instance::EnvVar {
                name: "GAME_PROFILE".into(),
                value: "survival".into(),
            }],
            shared_screenshots: true,
            pinned_servers: vec![PinnedServer {
                name: "樱花服务器".into(),
                address: "mc.example.invalid:25565".into(),
                instance: Some(INSTANCE_ID.into()),
            }],
            extra_game_directories: vec![NamedDirectory {
                name: "PCL2".into(),
                path: PathBuf::from("E:/PCL2/.minecraft"),
            }],
            parked_directories: vec![ParkedDirectory {
                path: PathBuf::from("F:/Old/.minecraft"),
                sidebar_pins: vec!["1.20.1-Forge".into()],
                selected_version: Some("1.20.1-Forge".into()),
            }],
            first_run_completed: true,
            skipped_update_version: Some("1.0.0-beta.3".into()),
            notified_update_version: Some("1.0.0-beta.4".into()),
            update_channel: Some(json!("beta")),
            seen_update_versions: Some(json!({
                "beta": {
                    "signature": "dW50cnVzdGVkIGNvbW1lbnQ6IGJldGE=",
                    "version": "1.0.0-beta.4"
                },
                "dev": {
                    "signature": "dW50cnVzdGVkIGNvbW1lbnQ6IGRldg==",
                    "version": "1.0.0-dev.41"
                }
            })),
            language: Some(pick(&UI_LANGUAGES, i)),
            extra_java_paths: vec![PathBuf::from("C:/Java/jdk-17/bin/java.exe")],
            prefer_dedicated_gpu: true,
            skip_accessibility_onboarding: false,
            new_instance_template: false,
            world_backup: WorldBackupSettings {
                auto: false,
                keep_per_world: 8,
                max_total_gb: 50,
            },
            ui_shape: UiShape {
                recent_cards: 4,
                repair_banner: true,
            },
            usage_notice: Some(UsageNoticeAcceptance {
                version: NonZeroU32::new(2).expect("样本的须知版本号不是 0"),
                accepted_at: 1_763_200_000_000,
            }),
            download_restricted_curseforge_files: true,
            watch_downloads_for_curseforge_files: true,
            follow_system_game_language: false,
            proxy_mode: pick(&PROXY_MODES, i),
            proxy_host: Some("127.0.0.1".into()),
            proxy_port: Some(7890),
            unrecognized: unrecognized.clone(),
            // 不参与序列化：只由 ConfigStore 读入时收下各段不认识的键、落盘时写回，填不进样本。
            carried_over: CarriedOver::default(),
        })
        .collect()
}

fn playtime_sample() -> PlayLibrary {
    PlayLibrary {
        directories: vec![DirectoryBook {
            game_dir: PathBuf::from(GAME_DIR),
            book: PlayBook {
                instances: BTreeMap::from([(
                    INSTANCE_ID.to_owned(),
                    InstanceRecord {
                        total_ms: 7_200_000,
                        last_played_at: 1_767_229_200_000,
                    },
                )]),
                days: BTreeMap::from([(
                    "2026-01-01".to_owned(),
                    DayRecord {
                        instances: BTreeMap::from([(INSTANCE_ID.to_owned(), 3_600_000)]),
                    },
                )]),
            },
        }],
    }
}

fn java_used_sample() -> JavaUsed {
    JavaUsed {
        major: 21,
        path: JAVA_PATH.into(),
        is_64bit: true,
    }
}

fn running_record_samples() -> Vec<RunningRecord> {
    ACCOUNT_TYPES
        .iter()
        .map(|&account_type| RunningRecord {
            format: RECORD_FORMAT,
            process: ProcessIdentity {
                pid: 4242,
                created: 133_000_000_000_000_000,
                exe: PathBuf::from(JAVA_PATH),
            },
            instance_id: INSTANCE_ID.into(),
            game_dir: PathBuf::from(GAME_DIR),
            version_dir: PathBuf::from(INSTANCE_DIR),
            working_dir: PathBuf::from(INSTANCE_DIR),
            session_started_at: 1_767_225_600_000,
            running_since: 1_767_225_601_000,
            backup_since: 1_767_225_600_500,
            session_log: Some(PathBuf::from(
                "D:/Games/.minecraft/versions/1.21.1-Fabric/.petalfall/logs/latest.log",
            )),
            java: java_used_sample(),
            max_memory_mb: 6144,
            warnings: LAUNCH_WARNINGS.to_vec(),
            offline: true,
            account: RecordAccount {
                uuid: "0123456789abcdef0123456789abcdef".into(),
                name: "Steve".into(),
                account_type,
            },
        })
        .collect()
}

fn crash_report_sample() -> CrashReport {
    CrashReport {
        at: Some(1_767_229_200_000),
        exit_code: Some(1),
        session_started_at: Some(1_767_225_600_000),
        // 存盘时清掉：读报告时现找。填上值，存盘不再清它时快照就看得见。
        log_path: Some(
            "D:/Games/.minecraft/versions/1.21.1-Fabric/.petalfall/logs/latest.log".into(),
        ),
        diagnoses: CRASH_CATEGORIES
            .iter()
            .enumerate()
            .map(|(i, &category)| CrashClue {
                category,
                summary: "樱花林里的线索".into(),
                advice: "先停用最近装的 Mod 再试".into(),
                detail: Some("sodium".into()),
                matched: format!("[main/ERROR]: {}", crash_category_spelling(category)),
                line: 100 + i as u64,
                context: vec!["[main/INFO]: 前两行".into(), "[main/INFO]: 前一行".into()],
                source: pick(&CRASH_SOURCES, i),
            })
            .collect(),
        suspects: vec![CrashSuspect {
            mod_id: "sodium".into(),
            file_name: Some("sodium-fabric-0.6.0.jar".into()),
        }],
        java: Some(java_used_sample()),
        max_memory_mb: Some(6144),
        warnings: LAUNCH_WARNINGS.to_vec(),
        // 存盘时清掉：读报告时按退出码现算。
        exit_code_note: Some(ExitCodeNote {
            code: 1,
            hex: "0x00000001".into(),
            kind: ExitCodeKind::GenericFailure,
            summary: "进程报错退出".into(),
        }),
        // 会话日志一项存盘时去掉；另两项写成相对实例目录的路径，存盘时原样保留。
        scanned_files: vec![
            ScannedFile {
                kind: CrashSource::SessionLog,
                path: "D:/Games/.minecraft/versions/1.21.1-Fabric/.petalfall/logs/latest.log"
                    .into(),
            },
            ScannedFile {
                kind: CrashSource::CrashReport,
                path: "crash-reports/crash-2026-01-01_10.00.00-client.txt".into(),
            },
            ScannedFile {
                kind: CrashSource::HsErr,
                path: "hs_err_pid4242.log".into(),
            },
        ],
    }
}

/// 两份文件各在一栏：应用之前就在的 options.txt 存进了备份，servers.dat 是应用时新建的。
fn settings_backup_sample() -> SettingsBackup {
    SettingsBackup {
        applied_at: 1_767_225_600_000,
        source: INSTANCE_ID.into(),
        saved: vec![SettingsFile::Options],
        absent: vec![SettingsFile::Servers],
    }
}

fn template_meta_sample() -> TemplateMeta {
    TemplateMeta {
        source_instance: Some(INSTANCE_ID.into()),
        saved_at: Some(1_767_225_600_000),
    }
}

const MOVE_TOKEN: &str = "1767225600000-0";

fn move_journal_samples() -> Vec<MoveJournal> {
    MOVE_STAGES
        .iter()
        .map(|&stage| MoveJournal {
            token: MOVE_TOKEN.into(),
            id: INSTANCE_ID.into(),
            source_game_dir: PathBuf::from(GAME_DIR),
            target_game_dir: PathBuf::from("E:/Games/.minecraft"),
            same_volume: false,
            stage,
            staging_dir: Some(PathBuf::from(
                "E:/Games/.minecraft/.petalfall/moving/1767225600000-0",
            )),
            old_dir: PathBuf::from("D:/Games/.minecraft/.petalfall/moving/1767225600000-0"),
            backups_staged: true,
            bases: vec!["1.21.1".into(), "fabric-loader-0.16.10-1.21.1".into()],
            records_moved: true,
            config_done: true,
            started_at: 1_767_225_600_000,
        })
        .collect()
}

/// 每份一个阶段；快照与 `absent` 互补，`absent` 每份轮一样，几份合起来两边都出现全部取值。
fn upgrade_record_samples() -> Vec<UpgradeRecord> {
    UPGRADE_STAGES
        .iter()
        .enumerate()
        .map(|(i, &stage)| {
            let absent = pick(&SNAPSHOT_ITEMS, i);
            UpgradeRecord {
                version: UPGRADE_RECORD_VERSION,
                started_at: 1_767_225_600_000,
                from: InstallSpec {
                    mc_version: "1.20.1".into(),
                    loader: Some("fabric".into()),
                    loader_version: Some("0.16.9".into()),
                    use_template: true,
                    optifine: None,
                },
                to: InstallSpec {
                    mc_version: "1.21.1".into(),
                    loader: Some("neoforge".into()),
                    loader_version: Some("21.1.77".into()),
                    use_template: true,
                    optifine: None,
                },
                stage,
                history_mark: 12,
                events: vec!["1767229200-001".into(), "1767229200-002".into()],
                migrated: vec!["sodium-fabric-0.6.0.jar".into()],
                disabled: vec!["iris-1.7.0.jar.disabled".into()],
                snapshot: SNAPSHOT_ITEMS
                    .into_iter()
                    .filter(|&item| item != absent)
                    .collect(),
                absent: vec![absent],
                world_backups: vec![RecordedBackup {
                    world: "樱花生存".into(),
                    file: "1767225000000-manual.zip".into(),
                }],
            }
        })
        .collect()
}

fn base_version_ids() -> Vec<String> {
    vec!["1.21.1".into(), "fabric-loader-0.16.10-1.21.1".into()]
}

fn modpack_samples() -> Vec<InstanceModpack> {
    let count = PACK_FORMATS
        .len()
        .max(PLATFORMS.len())
        .max(PACK_LOADER_KINDS.len())
        .max(SOURCE_FORMATS.len());
    (0..count)
        .map(|i| InstanceModpack {
            schema: MODPACK_INFO_SCHEMA,
            format: pick(&PACK_FORMATS, i),
            platform: Some(pick(&PLATFORMS, i)),
            project_id: Some("Sakura01".into()),
            version_id: Some("Ver12345".into()),
            name: "樱花整合包".into(),
            version: Some("1.2.0".into()),
            minecraft: "1.21.1".into(),
            loader: Some(PackLoader {
                kind: pick(&PACK_LOADER_KINDS, i),
                version: "0.16.10".into(),
            }),
            remote_files: 120,
            override_files: 35,
            installed_at: 1_767_225_600,
            recommended_ram_mb: Some(6144),
            source_format: Some(pick(&SOURCE_FORMATS, i)),
        })
        .collect()
}

fn ledger_sample() -> Ledger {
    let holds = update_holds();
    let count = PLATFORMS.len().max(holds.len());
    Ledger {
        entries: (0..count)
            .map(|i| LedgerEntry {
                file_name: format!("mod-{i}.jar"),
                platform: pick(&PLATFORMS, i),
                project_id: format!("project-{i}"),
                version_id: format!("version-{i}"),
                version_number: Some("0.6.0".into()),
                title: Some("Sodium".into()),
                icon_url: Some("https://cdn.example.invalid/icon.png".into()),
                sha1: Some("da39a3ee5e6b4b0d3255bfef95601890afd80709".into()),
                installed_at: 1_767_225_600,
                installed_as_dependency_of: Some("parent-project".into()),
                update_hold: Some(holds[i % holds.len()].clone()),
            })
            .collect(),
    }
}

/// 两份模组默认设置各记一种补法：开着跳过引导时补的语言与引导行；关着跳过引导、往空文件里补语言时，语言前面
/// 先声明的数据版本。
fn filled_lines_sample() -> FilledLines {
    FilledLines {
        files: BTreeMap::from([
            (
                "config/defaultoptions/options.txt".to_owned(),
                vec!["version:3319".into(), "lang:zh_cn".into()],
            ),
            (
                "config/yosbr/options.txt".to_owned(),
                vec!["lang:zh_cn".into(), "onboardAccessibility:false".into()],
            ),
        ]),
    }
}

// 就地更新的五种文件：一份文件装不下某个枚举的全部取值时同样拼成数组，前几份按 pick 轮转出全部认得的取值，
// 最后一份的取值全是 UNKNOWN_SPELLING。每个记录都带一个不认识的键。

const PACK_SHA1: &str = "da39a3ee5e6b4b0d3255bfef95601890afd80709";
const PACK_SHA512: &str = "cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce\
                           47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e";

/// 一个不认识的键：更新的版本加的字段。
fn future_keys() -> BTreeMap<String, serde_json::Value> {
    BTreeMap::from([(
        "future_field".to_owned(),
        json!({ "enabled": true, "level": 3 }),
    )])
}

/// 第 i 份文件里这个枚举取什么：最后一份（`last`）是不认识的取值，其余按 pick 轮转。
fn lenient<T: Copy>(values: &[T], i: usize, last: bool) -> Lenient<T> {
    if last {
        Lenient::Unknown(UNKNOWN_SPELLING.into())
    } else {
        Lenient::Known(pick(values, i))
    }
}

/// 认得的取值要几份才轮转得完，再加一份装不认识的取值。
fn lenient_document_count(lengths: &[usize]) -> usize {
    lengths.iter().copied().max().expect("取值数组不空") + 1
}

fn version_ref(version_id: &str, number: &str) -> VersionRef {
    VersionRef {
        version_id: version_id.into(),
        version_number: Some(number.into()),
        name: Some(format!("樱花整合包 {number}")),
        published_at: Some("2026-01-01T10:00:00.000000Z".into()),
    }
}

fn subscription_samples() -> Vec<Subscription> {
    let count = lenient_document_count(&[
        SOURCE_KINDS.len(),
        FOLLOW_LEVELS.len(),
        PAUSE_REASONS.len(),
        DELIST_KINDS.len(),
        PACK_LOADER_KINDS.len(),
    ]);
    (0..count)
        .map(|i| {
            let last = i + 1 == count;
            Subscription {
                format: SUBSCRIPTION_FORMAT,
                source: lenient(&SOURCE_KINDS, i, last),
                level: lenient(&FOLLOW_LEVELS, i, last),
                line: Some(StoredLine {
                    minecraft: "1.21.1".into(),
                    loader: Some(lenient(&PACK_LOADER_KINDS, i, last)),
                }),
                latest_seen_published_at: Some("2026-01-02T10:00:00.000000Z".into()),
                paused: Some(Pause {
                    reason: lenient(&PAUSE_REASONS, i, last),
                    at: 1_767_229_200_000,
                    extra: future_keys(),
                }),
                delisted: Some(DelistSignal {
                    kind: lenient(&DELIST_KINDS, i, last),
                    version_id: "Ver12345".into(),
                    seen_at: 1_767_232_800_000,
                    extra: future_keys(),
                }),
                modified_versions: vec![ModifiedVersion {
                    version_id: "Ver12345".into(),
                    recorded_sha512: PACK_SHA512.into(),
                    seen_sha512: PACK_SHA512.replace('c', "d"),
                    seen_at: 1_767_236_400_000,
                    extra: future_keys(),
                }],
                auto_consent: Some(AutoConsent {
                    at: 1_767_240_000_000,
                    team_id: Some("Team0001".into()),
                    organization_id: Some("Org00001".into()),
                    members: vec!["User0001".into(), "User0002".into()],
                    author_ids: vec![1001, 2002],
                    extra: future_keys(),
                }),
                delay_24h: true,
                takedown_ack_until_ms: Some(1_767_844_800_000),
                takedown_ack_version_id: Some("Ver12345".into()),
                launched_version_id: Some("Ver12345".into()),
                platform_malware_version_id: Some("Ver99999".into()),
                extra: future_keys(),
            }
        })
        .collect()
}

fn pack_record(i: usize, last: bool) -> PackRecord {
    PackRecord {
        platform: Some(pick(&PLATFORMS, i)),
        project_id: Some("Sakura01".into()),
        version: Some(version_ref("Ver12345", "1.2.0")),
        sha512: Some(PACK_SHA512.into()),
        size: Some(52_428_800),
        hash_source: lenient(&HASH_SOURCES, i, last),
        minecraft: "1.21.1".into(),
        loader: Some(PackLoader {
            kind: pick(&PACK_LOADER_KINDS, i),
            version: "0.16.10".into(),
        }),
        extra: future_keys(),
    }
}

/// 认得的几份每份四个文件，轮转出来源、策略与归属的全部取值；装不认识取值的那份只放一个文件。
fn ledger_files(last: bool) -> Vec<LedgerFile> {
    let count = if last {
        1
    } else {
        [FILE_ORIGINS.len(), FILE_POLICIES.len(), PROVENANCES.len()]
            .into_iter()
            .max()
            .expect("取值数组不空")
    };
    (0..count)
        .map(|j| LedgerFile {
            path: format!("mods/mod-{j}.jar"),
            origin: lenient(&FILE_ORIGINS, j, last),
            policy: lenient(&FILE_POLICIES, j, last),
            pack: Checksum::sha1(PACK_SHA1),
            pack_size: 1_048_576,
            written: Checksum::crc32(0x1234_abcd),
            size: 1_048_577,
            mtime_ms: Some(1_767_225_600_123),
            sha512: Some(PACK_SHA512.into()),
            sha1: Some(PACK_SHA1.into()),
            provenance: lenient(&PROVENANCES, j, last),
            project_id: Some(format!("project-{j}")),
            version_id: Some(format!("version-{j}")),
            from_version: Some("Ver12345".into()),
            kept_away: true,
            extra: future_keys(),
        })
        .collect()
}

fn sync_state(i: usize, last: bool) -> SyncState {
    SyncState {
        format: SYNC_STATE_FORMAT,
        established: lenient(&ESTABLISHED, i, last),
        established_at: 1_767_225_600_000,
        pack: pack_record(i, last),
        files: ledger_files(last),
        extra: future_keys(),
    }
}

fn sync_state_samples() -> Vec<SyncState> {
    let count = lenient_document_count(&[
        ESTABLISHED.len(),
        HASH_SOURCES.len(),
        PLATFORMS.len(),
        PACK_LOADER_KINDS.len(),
    ]);
    (0..count).map(|i| sync_state(i, i + 1 == count)).collect()
}

fn history_mods(last: bool) -> Vec<HistoryMod> {
    let count = if last { 1 } else { PROVENANCES.len() };
    (0..count)
        .map(|j| HistoryMod {
            path: format!("mods/mod-{j}.jar"),
            project_id: Some(format!("project-{j}")),
            title: Some("Sodium".into()),
            provenance: lenient(&PROVENANCES, j, last),
            extra: future_keys(),
        })
        .collect()
}

fn history_entry(i: usize, last: bool) -> HistoryEntry {
    HistoryEntry {
        id: format!("1767229200000-{i}"),
        at: 1_767_229_200_000,
        kind: lenient(&HISTORY_KINDS, i, last),
        from: Some(version_ref("Ver12345", "1.2.0")),
        to: version_ref("Ver67890", "1.3.0"),
        minecraft_from: Some("1.21.1".into()),
        minecraft_to: Some("1.21.4".into()),
        loader_from: Some(PackLoader {
            kind: PackLoaderKind::Fabric,
            version: "0.16.10".into(),
        }),
        loader_to: Some(PackLoader {
            kind: PackLoaderKind::NeoForge,
            version: "21.4.100".into(),
        }),
        added: history_mods(last),
        updated: history_mods(last),
        removed: history_mods(last),
        bundled_changed: vec!["config/pack-menu.json".into()],
        scripts_changed: 2,
        player_backed_up: vec!["mods/sodium.jar".into()],
        soft_kept: vec!["config/sodium-options.json".into()],
        not_placed: vec!["tools/setup.exe".into()],
        unlinked: vec!["config/old.json".into()],
        disabled_maybe_reenabled: vec!["mods/iris.jar".into()],
        backup_ids: vec!["1767229200000-pack".into(), "1767229200000-player".into()],
        update_notes: Some("修复若干问题".into()),
        extra: future_keys(),
    }
}

/// 一份记录装得下全部取值：认得的每种一条，最后一条是不认识的取值。顶层不认识的键另写，见测试。
fn sync_history_entries() -> Vec<HistoryEntry> {
    let count = lenient_document_count(&[HISTORY_KINDS.len()]);
    (0..count)
        .map(|i| history_entry(i, i + 1 == count))
        .collect()
}

fn file_mark(sha1: &str, size: u64) -> FileMark {
    FileMark {
        sha1: sha1.into(),
        size,
    }
}

fn journal_steps() -> Vec<JournalStep> {
    vec![
        JournalStep {
            target: "mods/sodium.jar".into(),
            before: Some(file_mark(PACK_SHA1, 1_048_576)),
            after: Some(file_mark(
                "a9993e364706816aba3e25717850c26c9cd0d89d",
                1_048_600,
            )),
            stash: Some("sync-backups/1767229200000-pack/blobs/0.bak".into()),
            staged: Some("sync-staging/Ver67890-cf83e135/files/0123456789abcdef.bin".into()),
            extra: future_keys(),
        },
        JournalStep {
            target: INSTANCE_JSON_TARGET.into(),
            before: Some(file_mark(PACK_SHA1, 2_048)),
            after: Some(file_mark("a9993e364706816aba3e25717850c26c9cd0d89d", 2_100)),
            stash: Some("sync-backups/1767229200000-pack/blobs/1.bak".into()),
            staged: Some("sync-staging/Ver67890-cf83e135/instance.json".into()),
            extra: future_keys(),
        },
    ]
}

fn journal_samples() -> Vec<ApplyJournal> {
    let count = lenient_document_count(&[JOURNAL_KINDS.len()]);
    let modpacks = modpack_samples();
    (0..count)
        .map(|i| {
            let last = i + 1 == count;
            ApplyJournal {
                format: SYNC_JOURNAL_FORMAT,
                update_id: "1767229200000".into(),
                task_id: "task-1767229200000".into(),
                kind: lenient(&JOURNAL_KINDS, i, last),
                created_at: 1_767_229_200_000,
                from_version: Some(version_ref("Ver12345", "1.2.0")),
                to_version: version_ref("Ver67890", "1.3.0"),
                steps: journal_steps(),
                ledger_before: Some(sync_state(0, false)),
                ledger_after: sync_state(1, last),
                modpack_before: modpacks[0].clone(),
                modpack_after: modpacks[1].clone(),
                history: history_entry(i, last),
                backup_ids: vec!["1767229200000-pack".into()],
                refreshed_mod_defaults: vec!["config/yosbr/options.txt".into()],
                restored_mod_defaults: BTreeMap::from([(
                    "config/yosbr/options.txt".into(),
                    vec!["lang:zh_cn".into()],
                )]),
                extra: future_keys(),
            }
        })
        .collect()
}

fn backup_samples() -> Vec<BackupRecord> {
    let count = lenient_document_count(&[BACKUP_CLASSES.len(), BACKUP_ORIGINS.len()]);
    let modpacks = modpack_samples();
    (0..count)
        .map(|i| {
            let last = i + 1 == count;
            BackupRecord {
                format: SYNC_BACKUP_FORMAT,
                backup_id: "1767229200000-pack".into(),
                update_id: "1767229200000".into(),
                class: lenient(&BACKUP_CLASSES, i, last),
                origin: lenient(&BACKUP_ORIGINS, i, last),
                created_at: 1_767_229_200_000,
                version: Some(version_ref("Ver12345", "1.2.0")),
                replaced_by: Some("Ver67890".into()),
                files: vec![BackupFile {
                    path: "mods/sodium.jar".into(),
                    blob: "blobs/0.bak".into(),
                    mark: file_mark(PACK_SHA1, 1_048_576),
                    disabled: true,
                    extra: future_keys(),
                }],
                added: vec!["mods/iris.jar".into()],
                ledger_before: Some(sync_state(0, false)),
                modpack_before: Some(modpacks[0].clone()),
                instance_json_blob: Some("blobs/1.bak".into()),
                filled_lines_before: BTreeMap::from([(
                    "config/yosbr/options.txt".into(),
                    vec!["lang:zh_cn".into()],
                )]),
                extra: future_keys(),
            }
        })
        .collect()
}

/// 读回再按 pretty 写一遍，与盘上的字节逐字节相同，读回的结构也与样本相同：不认识的键与取值原样保留。
fn assert_round_trips<T>(disk_file: &str, written: &[u8], sample: &T)
where
    T: DeserializeOwned + serde::Serialize + PartialEq + std::fmt::Debug,
{
    let read: T = serde_json::from_slice(written)
        .unwrap_or_else(|err| panic!("读不回刚写的 {disk_file}：{err}"));
    assert_eq!(&read, sample, "{disk_file} 读回的内容与样本不同");
    let rewritten = serde_json::to_vec_pretty(&read).expect("读回的内容能序列化");
    assert_eq!(
        String::from_utf8_lossy(&rewritten),
        String::from_utf8_lossy(written),
        "{disk_file} 读回再写出与原文不同：不认识的键或取值没有原样留下"
    );
}

fn signed_binding_samples() -> Vec<SignedBinding> {
    SIGNED_MODES
        .iter()
        .copied()
        .map(|mode| SignedBinding {
            schema: BINDING_SCHEMA,
            manifest_url: "https://pack.lotus.example.org/manifest.json".into(),
            signer: "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3".into(),
            epoch: 2,
            next_key: Some("RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3".into()),
            backup_keys: vec!["RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3".into()],
            mode,
            groups: vec!["shaders".into()],
            known_groups: vec!["shaders".into(), "minimap".into()],
            confirmed_hosts: vec!["files.lotus.example.org".into()],
            allow_lan: true,
            paused: true,
            applied: Some(ReleaseStamp {
                epoch: 2,
                serial: 5,
            }),
            recommended_memory_mb: Some(6144),
            java_major: Some(21),
            subscribed_at: 1_767_225_600,
            checked_at_ms: Some(1_767_229_200_000),
        })
        .collect()
}

fn publisher_state_sample() -> PublisherState {
    PublisherState {
        schema: PUBLISHER_STATE_SCHEMA,
        pack_id: "lotus-survival".into(),
        signer: "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3".into(),
        backup_keys: vec!["RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3".into()],
        epoch: 2,
        serial: 5,
        manifest_url: Some("https://pack.lotus.example.org/manifest.json".into()),
        files_base: Some("https://files.lotus.example.org/files/".into()),
        published_files: BTreeSet::from([
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".into(),
            "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210".into(),
        ]),
        backup_exported_at: 1_767_225_600,
    }
}

fn instance_publish_sample() -> InstancePublish {
    let policies = BTreeMap::from([
        ("config".into(), SYNC_POLICIES[1]),
        ("mods".into(), SYNC_POLICIES[0]),
        ("options.txt".into(), SYNC_POLICIES[2]),
    ]);
    InstancePublish {
        schema: INSTANCE_PUBLISH_SCHEMA,
        options: PublishOptions {
            pack_id: "lotus-survival".into(),
            name: "莲华生存".into(),
            summary: Some("面向好友的轻量化生存包".into()),
            homepage: Some("https://pack.lotus.example.org".into()),
            manifest_url: "https://pack.lotus.example.org/manifest.json".into(),
            files_base: Some("https://files.lotus.example.org/files/".into()),
            include: vec!["mods".into(), "config".into(), "options.txt".into()],
            policies,
            groups: vec![PublishGroup {
                id: "shaders".into(),
                name: "推荐光影".into(),
                summary: Some("按显卡性能自行勾选".into()),
                default: true,
            }],
            file_groups: BTreeMap::from([(
                "shaderpacks/complementary.zip".into(),
                "shaders".into(),
            )]),
            servers: vec![PublishServer {
                name: "莲华主服".into(),
                address: "mc.lotus.example.org:25565".into(),
            }],
            version: Some("1.4.0".into()),
            notes: Some("更新性能优化模组".into()),
            valid_days: Some(90),
            retired: true,
            moved_to: Some("https://new.lotus.example.org/manifest.json".into()),
            memory_mb: Some(6144),
            java_major: Some(21),
            self_host_all: true,
        },
    }
}

// ---- 测试 ----

#[tokio::test]
async fn config_json_matches_snapshot() {
    let dir = tempfile::tempdir().expect("建临时目录");
    let store = ConfigStore::at(dir.path().join("config.json"));
    let mut documents = Vec::new();
    for config in config_samples() {
        store.save(&config).await.expect("写配置");
        documents.push(read_written(store.path()));
    }
    assert_matches_snapshot("config.json", "config.json", &json_array(&documents));
}

#[tokio::test]
async fn playtime_json_matches_snapshot() {
    let dir = tempfile::tempdir().expect("建临时目录");
    let path = dir.path().join(PLAYTIME_FILE);
    crate::playtime::save(&path, playtime_sample())
        .await
        .expect("写游玩记录");
    assert_matches_snapshot(PLAYTIME_FILE, PLAYTIME_FILE, &read_written(&path));
}

#[tokio::test]
async fn running_game_json_matches_snapshot() {
    let dir = tempfile::tempdir().expect("建临时目录");
    let petalfall = Petalfall::for_test(
        PetalfallConfig::default(),
        dir.path().to_path_buf(),
        dir.path().to_path_buf(),
    );
    let mut documents = Vec::new();
    for record in running_record_samples() {
        petalfall
            .save_running_record(RecordSlot::Legacy, &record)
            .await
            .expect("写运行记录");
        documents.push(read_written(&petalfall.running_record_path()));
    }
    assert_matches_snapshot(
        "running-game.json",
        "running-game.json",
        &json_array(&documents),
    );
}

#[tokio::test]
async fn last_crash_json_matches_snapshot() {
    let dir = tempfile::tempdir().expect("建临时目录");
    save_crash_report(dir.path(), &crash_report_sample())
        .await
        .expect("写崩溃报告");
    let written = read_written(&dir.path().join(PETALFALL_META_DIR).join(CRASH_REPORT_FILE));
    assert_matches_snapshot(CRASH_REPORT_FILE, CRASH_REPORT_FILE, &written);
}

// ---- 数据格式号为 1 的版本读现在写的记录 ----
//
// 崩溃记录与接回记录里新增的提醒取值另存在 `added_warnings`，不加数据格式号（见 `WithAddedWarnings`）。下面照已发出的、
// 号为 1 的版本的结构反序列化现在写出的样本：提醒是封闭的八个取值，没有 `added_warnings`，其余字段与现在相同。
// 这里读失败，那些版本就会把这两份记录当作读不懂。

#[derive(Debug, PartialEq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum Format1Warning {
    GamePath,
    InstanceName,
    OnedriveFolder,
    IcloudFolder,
    LongPlayerName,
    JvmMemoryUnit,
    JvmMinOverMax,
    JvmMaxTooLow,
}

const FORMAT_1_WARNINGS: [Format1Warning; 8] = [
    Format1Warning::GamePath,
    Format1Warning::InstanceName,
    Format1Warning::OnedriveFolder,
    Format1Warning::IcloudFolder,
    Format1Warning::LongPlayerName,
    Format1Warning::JvmMemoryUnit,
    Format1Warning::JvmMinOverMax,
    Format1Warning::JvmMaxTooLow,
];

#[derive(Debug, PartialEq, serde::Deserialize)]
struct Format1CrashFile {
    format: u32,
    report: Format1CrashReport,
}

#[derive(Debug, PartialEq, serde::Deserialize)]
struct Format1CrashReport {
    at: Option<u64>,
    exit_code: Option<i32>,
    session_started_at: Option<u64>,
    log_path: Option<String>,
    diagnoses: Vec<CrashClue>,
    suspects: Vec<CrashSuspect>,
    java: Option<JavaUsed>,
    max_memory_mb: Option<u32>,
    warnings: Vec<Format1Warning>,
    #[serde(default)]
    exit_code_note: Option<ExitCodeNote>,
    #[serde(default)]
    scanned_files: Vec<ScannedFile>,
}

#[derive(Debug, PartialEq, serde::Deserialize)]
struct Format1RunningRecord {
    format: u32,
    #[serde(flatten)]
    process: ProcessIdentity,
    instance_id: String,
    game_dir: PathBuf,
    version_dir: PathBuf,
    working_dir: PathBuf,
    session_started_at: u64,
    running_since: u64,
    backup_since: u64,
    session_log: Option<PathBuf>,
    java: JavaUsed,
    max_memory_mb: u32,
    warnings: Vec<Format1Warning>,
    offline: bool,
    account: RecordAccount,
}

#[tokio::test]
async fn format_1_versions_read_the_crash_record_written_now() {
    let dir = tempfile::tempdir().expect("建临时目录");
    let sample = crash_report_sample();
    assert!(sample.warnings.contains(&LaunchWarning::PlayerNameChars));
    save_crash_report(dir.path(), &sample)
        .await
        .expect("写崩溃报告");
    let written = read_written(&dir.path().join(PETALFALL_META_DIR).join(CRASH_REPORT_FILE));
    let read: Format1CrashFile = serde_json::from_slice(&written)
        .unwrap_or_else(|err| panic!("号为 1 的版本读不了现在写的崩溃记录：{err}"));
    assert_eq!(
        read,
        Format1CrashFile {
            format: CRASH_REPORT_FORMAT,
            report: Format1CrashReport {
                at: sample.at,
                exit_code: sample.exit_code,
                session_started_at: sample.session_started_at,
                log_path: None,
                diagnoses: sample.diagnoses,
                suspects: sample.suspects,
                java: sample.java,
                max_memory_mb: sample.max_memory_mb,
                warnings: FORMAT_1_WARNINGS.into(),
                exit_code_note: None,
                scanned_files: sample
                    .scanned_files
                    .into_iter()
                    .filter(|file| file.kind != CrashSource::SessionLog)
                    .collect(),
            },
        }
    );
}

#[tokio::test]
async fn format_1_versions_read_the_running_record_written_now() {
    let dir = tempfile::tempdir().expect("建临时目录");
    let petalfall = Petalfall::for_test(
        PetalfallConfig::default(),
        dir.path().to_path_buf(),
        dir.path().to_path_buf(),
    );
    for sample in running_record_samples() {
        assert!(sample.warnings.contains(&LaunchWarning::PlayerNameChars));
        petalfall
            .save_running_record(RecordSlot::Legacy, &sample)
            .await
            .expect("写运行记录");
        let written = read_written(&petalfall.running_record_path());
        let read: Format1RunningRecord = serde_json::from_slice(&written)
            .unwrap_or_else(|err| panic!("号为 1 的版本读不了现在写的接回记录：{err}"));
        assert_eq!(
            read,
            Format1RunningRecord {
                format: sample.format,
                process: sample.process,
                instance_id: sample.instance_id,
                game_dir: sample.game_dir,
                version_dir: sample.version_dir,
                working_dir: sample.working_dir,
                session_started_at: sample.session_started_at,
                running_since: sample.running_since,
                backup_since: sample.backup_since,
                session_log: sample.session_log,
                java: sample.java,
                max_memory_mb: sample.max_memory_mb,
                warnings: FORMAT_1_WARNINGS.into(),
                offline: sample.offline,
                account: sample.account,
            }
        );
    }
}

#[tokio::test]
async fn template_json_matches_snapshot() {
    let dir = tempfile::tempdir().expect("建临时目录");
    let staging = dir.path().join("staging");
    // 白名单文件一个都不给，暂存目录里只写元数据。
    fill_staging(
        dir.path(),
        &staging,
        dir.path(),
        &[],
        &template_meta_sample(),
    )
    .await
    .expect("写模板元数据");
    let written = read_written(&staging.join(TEMPLATE_META_FILE));
    assert_matches_snapshot(TEMPLATE_META_FILE, TEMPLATE_META_FILE, &written);
}

#[tokio::test]
async fn settings_backup_json_matches_snapshot() {
    let dir = tempfile::tempdir().expect("建临时目录");
    // 交给应用游戏设置时写备份的同一个函数，只写记录、不拷文件。记录的位置也是落盘形状的一部分：恢复按这个位置找它。
    write_backup(dir.path(), &settings_backup_sample(), &[])
        .await
        .expect("写游戏设置备份");
    let written = read_written(
        &dir.path()
            .join(PETALFALL_META_DIR)
            .join(BACKUP_DIR)
            .join(BACKUP_RECORD),
    );
    assert_matches_snapshot(
        "settings-backup/backup.json",
        "settings-backup.json",
        &written,
    );
}

#[tokio::test]
async fn move_journal_matches_snapshot() {
    let dir = tempfile::tempdir().expect("建临时目录");
    // 日志的位置也是落盘形状的一部分：挪了位置旧版本就找不到它，这里读不回来同样会挂。
    let path = dir.path().join("moves").join(format!("{MOVE_TOKEN}.json"));
    let mut documents = Vec::new();
    for journal in move_journal_samples() {
        crate::move_journal::write(dir.path(), &journal)
            .await
            .expect("写移动日志");
        documents.push(read_written(&path));
    }
    assert_matches_snapshot(
        "moves/<token>.json",
        "move-journal.json",
        &json_array(&documents),
    );
}

#[tokio::test]
async fn upgrade_json_matches_snapshot() {
    let dir = tempfile::tempdir().expect("建临时目录");
    // 记录的位置也是落盘形状的一部分：回滚按这个位置找它。
    let path = dir
        .path()
        .join(PETALFALL_META_DIR)
        .join(UPGRADE_RECORD_FILE);
    let mut documents = Vec::new();
    for record in upgrade_record_samples() {
        save_upgrade_record(dir.path(), &record)
            .await
            .expect("写升级记录");
        documents.push(read_written(&path));
    }
    assert_matches_snapshot(
        UPGRADE_RECORD_FILE,
        UPGRADE_RECORD_FILE,
        &json_array(&documents),
    );
}

#[tokio::test]
async fn base_versions_json_matches_snapshot() {
    let dir = tempfile::tempdir().expect("建临时目录");
    record_base_versions_in(dir.path(), &base_version_ids())
        .await
        .expect("写依赖版本记录");
    let written = read_written(
        &dir.path()
            .join(PETALFALL_META_DIR)
            .join("base-versions.json"),
    );
    assert_matches_snapshot("base-versions.json", "base-versions.json", &written);
}

#[test]
fn modpack_json_matches_snapshot() {
    let documents: Vec<Vec<u8>> = modpack_samples()
        .iter()
        .map(|info| serde_json::to_vec_pretty(info).expect("样本能序列化"))
        .collect();
    assert_matches_snapshot("modpack.json", "modpack.json", &json_array(&documents));
}

#[tokio::test]
async fn ledger_json_matches_snapshot() {
    let dir = tempfile::tempdir().expect("建临时目录");
    let store = LedgerStore::for_version_dir(dir.path());
    store.save(&ledger_sample()).await.expect("写卷宗");
    assert_matches_snapshot("ledger.json", "ledger.json", &read_written(store.path()));
}

#[tokio::test]
async fn history_json_matches_snapshot() {
    let dir = tempfile::tempdir().expect("建临时目录");
    let store = HistoryStore::for_version_dir(dir.path());
    for event in history_events() {
        store.append(event).await.expect("追加历史事件");
    }
    assert_matches_snapshot("history.json", "history.json", &read_written(store.path()));
}

#[tokio::test]
async fn filled_options_json_matches_snapshot() {
    let dir = tempfile::tempdir().expect("建临时目录");
    // 交给启动前补全写记账的同一个函数，按文件把样本里的行当成这次补上的：写法一变，快照跟着变。写函数收的是
    // 增量，不收整份记账，所以这里穷举解构、不写 `..`：记账一加字段，这里先编译不过，逼人决定新字段怎么经写函数
    // 落到盘上。
    let sample = filled_lines_sample();
    let FilledLines { files } = &sample;
    let filled: Vec<(&str, Vec<String>)> = files
        .iter()
        .map(|(relative, lines)| (relative.as_str(), lines.clone()))
        .collect();
    record_filled_lines(dir.path(), &filled)
        .await
        .expect("写补行记账");
    // 按元数据目录下的文件名读回：记账挪了位置或改了名，旧版本就找不到它，这里读不回来同样会挂。
    let written = read_written(
        &dir.path()
            .join(PETALFALL_META_DIR)
            .join("filled-options.json"),
    );
    // 样本本身不经写函数序列化：读回的整份与样本比对，样本里填的字段没写到盘上（或写了读不回来）就挂，不靠快照
    // 碰巧与旧样本相同。
    let read: FilledLines = serde_json::from_slice(&written).expect("读回补行记账");
    assert_eq!(
        serde_json::to_value(&read).expect("读回的记账能序列化"),
        serde_json::to_value(&sample).expect("样本能序列化"),
        "盘上的补行记账与样本对不上：样本里的字段没有全部经写函数落到盘上"
    );
    assert_matches_snapshot("filled-options.json", "filled-options.json", &written);
}

#[tokio::test]
async fn subscription_json_matches_snapshot() {
    let dir = tempfile::tempdir().expect("建临时目录");
    let path = dir.path().join(PETALFALL_META_DIR).join(SUBSCRIPTION_FILE);
    let mut documents = Vec::new();
    for sample in subscription_samples() {
        let replacement = sample.clone();
        update_subscription(dir.path(), move |stored| *stored = replacement)
            .await
            .expect("写订阅");
        let written = read_written(&path);
        assert_round_trips(SUBSCRIPTION_FILE, &written, &sample);
        assert_eq!(
            load_subscription(dir.path()).await.expect("读订阅"),
            Some(sample)
        );
        documents.push(written);
    }
    assert_matches_snapshot(
        SUBSCRIPTION_FILE,
        "subscription.json",
        &json_array(&documents),
    );
}

#[tokio::test]
async fn sync_state_json_matches_snapshot() {
    let dir = tempfile::tempdir().expect("建临时目录");
    let path = dir.path().join(PETALFALL_META_DIR).join(SYNC_STATE_FILE);
    let mut documents = Vec::new();
    for sample in sync_state_samples() {
        save_state(dir.path(), &sample).await.expect("写账本");
        let written = read_written(&path);
        assert_round_trips(SYNC_STATE_FILE, &written, &sample);
        assert_eq!(load_state(dir.path()).await.expect("读账本"), Some(sample));
        documents.push(written);
    }
    assert_matches_snapshot(SYNC_STATE_FILE, "sync-state.json", &json_array(&documents));
}

#[tokio::test]
async fn sync_journal_json_matches_snapshot() {
    let dir = tempfile::tempdir().expect("建临时目录");
    let path = dir.path().join(PETALFALL_META_DIR).join(SYNC_JOURNAL_FILE);
    let mut documents = Vec::new();
    for sample in journal_samples() {
        save_journal(dir.path(), &sample).await.expect("写应用日志");
        let written = read_written(&path);
        assert_round_trips(SYNC_JOURNAL_FILE, &written, &sample);
        assert_eq!(
            load_journal(dir.path()).await.expect("读应用日志"),
            Some(sample)
        );
        documents.push(written);
    }
    assert_matches_snapshot(
        SYNC_JOURNAL_FILE,
        "sync-journal.json",
        &json_array(&documents),
    );
}

#[tokio::test]
async fn sync_history_json_matches_snapshot() {
    let dir = tempfile::tempdir().expect("建临时目录");
    let path = dir.path().join(PETALFALL_META_DIR).join(SYNC_HISTORY_FILE);
    // 先放一份只有不认识的顶层键的记录（更新的版本写的），再经追加函数写入各条：顶层的键要原样留下。
    let seeded = SyncHistory {
        format: SYNC_HISTORY_FORMAT,
        entries: Vec::new(),
        extra: future_keys(),
    };
    std::fs::create_dir_all(path.parent().expect("记录文件有上级目录")).expect("建元数据目录");
    std::fs::write(
        &path,
        serde_json::to_vec_pretty(&seeded).expect("样本能序列化"),
    )
    .expect("放下旧记录");
    let entries = sync_history_entries();
    for entry in entries.clone() {
        append_history(dir.path(), entry)
            .await
            .expect("追加更新记录");
    }
    let sample = SyncHistory { entries, ..seeded };
    let written = read_written(&path);
    assert_round_trips(SYNC_HISTORY_FILE, &written, &sample);
    assert_eq!(load_history(dir.path()).await.expect("读更新记录"), sample);
    assert_matches_snapshot(SYNC_HISTORY_FILE, "sync-history.json", &written);
}

#[tokio::test]
async fn sync_backup_json_matches_snapshot() {
    let dir = tempfile::tempdir().expect("建临时目录");
    let mut documents = Vec::new();
    for sample in backup_samples() {
        save_backup_record(dir.path(), &sample)
            .await
            .expect("写备份记录");
        let written = read_written(
            &dir.path()
                .join(PETALFALL_META_DIR)
                .join(SYNC_BACKUPS_DIR)
                .join(&sample.backup_id)
                .join(BACKUP_RECORD_FILE),
        );
        assert_round_trips(BACKUP_RECORD_FILE, &written, &sample);
        assert_eq!(
            list_backups(dir.path()).await.expect("列备份记录"),
            vec![sample]
        );
        documents.push(written);
    }
    assert_matches_snapshot(
        "sync-backups/<备份 id>/backup.json",
        "sync-backup.json",
        &json_array(&documents),
    );
}

#[tokio::test]
async fn revocations_fetched_json_matches_snapshot() {
    let dir = tempfile::tempdir().expect("建临时目录");
    let petalfall = Petalfall::for_test(
        PetalfallConfig::default(),
        dir.path().to_path_buf(),
        dir.path().to_path_buf(),
    );
    petalfall
        .touch_revocations(1_767_225_600_000)
        .await
        .expect("写吊销列表拉取时刻");
    let written = read_written(
        &dir.path()
            .join(REVOCATION_DIR)
            .join(REVOCATION_FETCHED_FILE),
    );
    assert_matches_snapshot(
        "revocations/fetched.json",
        "revocations-fetched.json",
        &written,
    );
}

#[tokio::test]
async fn pack_sync_signed_json_matches_snapshot() {
    let dir = tempfile::tempdir().expect("建临时目录");
    let path = dir.path().join(PETALFALL_META_DIR).join(BINDING_FILE);
    let mut documents = Vec::new();
    for sample in signed_binding_samples() {
        write_binding(dir.path(), &sample)
            .await
            .expect("写签名整合包绑定");
        let written = read_written(&path);
        assert_eq!(
            read_binding(dir.path()).await.expect("读签名整合包绑定"),
            Some(sample)
        );
        documents.push(written);
    }
    assert_matches_snapshot(
        BINDING_FILE,
        "pack-sync-signed.json",
        &json_array(&documents),
    );
}

#[tokio::test]
async fn sync_publisher_state_json_matches_snapshot() {
    let dir = tempfile::tempdir().expect("建临时目录");
    let sample = publisher_state_sample();
    write_publisher(dir.path(), &sample)
        .await
        .expect("写服主发布状态");
    let path = publisher_dir(dir.path(), &sample.pack_id).join(PUBLISHER_STATE_FILE);
    let written = read_written(&path);
    assert_eq!(
        read_publisher(dir.path(), &sample.pack_id)
            .await
            .expect("读服主发布状态"),
        Some(sample)
    );
    assert_matches_snapshot(
        "sync-publisher/<pack_id>/state.json",
        "sync-publisher-state.json",
        &written,
    );
}

#[tokio::test]
async fn instance_publish_json_matches_snapshot() {
    let dir = tempfile::tempdir().expect("建临时目录");
    let sample = instance_publish_sample();
    write_instance_publish(dir.path(), &sample)
        .await
        .expect("写实例发布选项");
    let path = dir
        .path()
        .join(PETALFALL_META_DIR)
        .join(INSTANCE_PUBLISH_FILE);
    let written = read_written(&path);
    assert_eq!(
        read_instance_publish(dir.path())
            .await
            .expect("读实例发布选项"),
        Some(sample)
    );
    assert_matches_snapshot(INSTANCE_PUBLISH_FILE, "instance-publish.json", &written);
}

#[test]
fn persisted_enum_arrays_cover_every_variant() {
    fn check(enum_name: &str, listed: Vec<&str>, declared: Vec<String>) {
        assert_eq!(
            listed, declared,
            "{enum_name} 的取值数组与枚举声明的取值对不上：加了取值就补上 match 分支、按声明顺序加进数组，\
             样本随之变化，再按快照比对的提示判断数据格式号"
        );
    }
    check(
        "DownloadSourcePolicy",
        DOWNLOAD_SOURCE_POLICIES
            .map(download_source_policy_spelling)
            .to_vec(),
        declared_variants::<DownloadSourcePolicy>(json!("")),
    );
    check(
        "IsolationPolicy",
        ISOLATION_POLICIES.map(isolation_policy_spelling).to_vec(),
        declared_variants::<IsolationPolicy>(json!("")),
    );
    check(
        "AppearanceMode",
        APPEARANCE_MODES.map(appearance_mode_spelling).to_vec(),
        declared_variants::<AppearanceMode>(json!("")),
    );
    check(
        "AccentColor",
        ACCENT_COLORS.map(accent_color_spelling).to_vec(),
        declared_variants::<AccentColor>(json!("")),
    );
    check(
        "CoverStyle",
        COVER_STYLES.map(cover_style_spelling).to_vec(),
        declared_variants::<CoverStyle>(json!("")),
    );
    check(
        "UiScale",
        UI_SCALES.map(ui_scale_spelling).to_vec(),
        declared_variants::<UiScale>(json!("")),
    );
    check(
        "AfterLaunch",
        AFTER_LAUNCHES.map(after_launch_spelling).to_vec(),
        declared_variants::<AfterLaunch>(json!("")),
    );
    check(
        "UiLanguage",
        UI_LANGUAGES.map(ui_language_spelling).to_vec(),
        declared_variants::<UiLanguage>(json!("")),
    );
    check(
        "ProxyMode",
        PROXY_MODES.map(proxy_mode_spelling).to_vec(),
        declared_variants::<ProxyMode>(json!("")),
    );
    check(
        "AccountType",
        ACCOUNT_TYPES.map(account_type_spelling).to_vec(),
        declared_variants::<AccountType>(json!("")),
    );
    check(
        "LaunchWarning",
        LAUNCH_WARNINGS.map(launch_warning_spelling).to_vec(),
        declared_variants::<LaunchWarning>(json!("")),
    );
    check(
        "CrashCategory",
        CRASH_CATEGORIES.map(crash_category_spelling).to_vec(),
        declared_variants::<CrashCategory>(json!("")),
    );
    check(
        "CrashSource",
        CRASH_SOURCES.map(crash_source_spelling).to_vec(),
        declared_variants::<CrashSource>(json!("")),
    );
    check(
        "MoveStage",
        MOVE_STAGES.map(move_stage_spelling).to_vec(),
        declared_variants::<MoveStage>(json!("")),
    );
    check(
        "UpgradeStage",
        UPGRADE_STAGES.map(upgrade_stage_spelling).to_vec(),
        declared_variants::<UpgradeStage>(json!("")),
    );
    check(
        "SnapshotItem",
        SNAPSHOT_ITEMS.map(snapshot_item_spelling).to_vec(),
        declared_variants::<SnapshotItem>(json!("")),
    );
    check(
        "SettingsFile",
        SETTINGS_FILES.map(settings_file_spelling).to_vec(),
        declared_variants::<SettingsFile>(json!("")),
    );
    check(
        "PackFormat",
        PACK_FORMATS.map(pack_format_spelling).to_vec(),
        declared_variants::<PackFormat>(json!("")),
    );
    check(
        "SourceFormat",
        SOURCE_FORMATS.map(source_format_spelling).to_vec(),
        declared_variants::<SourceFormat>(json!("")),
    );
    check(
        "Platform",
        PLATFORMS.map(platform_spelling).to_vec(),
        declared_variants::<Platform>(json!("")),
    );
    check(
        "PackLoaderKind",
        PACK_LOADER_KINDS.map(pack_loader_kind_spelling).to_vec(),
        declared_variants::<PackLoaderKind>(json!("")),
    );
    check(
        "UpdateHold",
        update_holds().iter().map(update_hold_spelling).collect(),
        declared_variants::<UpdateHold>(json!({ "kind": "" })),
    );
    check(
        "HistoryEvent",
        history_events()
            .iter()
            .map(history_event_spelling)
            .collect(),
        declared_variants::<HistoryEvent>(json!({ "kind": "" })),
    );
    check(
        "FollowLevel",
        FOLLOW_LEVELS.map(follow_level_spelling).to_vec(),
        declared_variants::<FollowLevel>(json!("")),
    );
    check(
        "SourceKind",
        SOURCE_KINDS.map(source_kind_spelling).to_vec(),
        declared_variants::<SourceKind>(json!("")),
    );
    check(
        "PauseReason",
        PAUSE_REASONS.map(pause_reason_spelling).to_vec(),
        declared_variants::<PauseReason>(json!("")),
    );
    check(
        "DelistKind",
        DELIST_KINDS.map(delist_kind_spelling).to_vec(),
        declared_variants::<DelistKind>(json!("")),
    );
    check(
        "Established",
        ESTABLISHED.map(established_spelling).to_vec(),
        declared_variants::<Established>(json!("")),
    );
    check(
        "HashSource",
        HASH_SOURCES.map(hash_source_spelling).to_vec(),
        declared_variants::<HashSource>(json!("")),
    );
    check(
        "FileOrigin",
        FILE_ORIGINS.map(file_origin_spelling).to_vec(),
        declared_variants::<FileOrigin>(json!("")),
    );
    check(
        "FilePolicy",
        FILE_POLICIES.map(file_policy_spelling).to_vec(),
        declared_variants::<FilePolicy>(json!("")),
    );
    check(
        "Provenance",
        PROVENANCES.map(provenance_spelling).to_vec(),
        declared_variants::<Provenance>(json!("")),
    );
    check(
        "JournalKind",
        JOURNAL_KINDS.map(journal_kind_spelling).to_vec(),
        declared_variants::<JournalKind>(json!("")),
    );
    check(
        "BackupClass",
        BACKUP_CLASSES.map(backup_class_spelling).to_vec(),
        declared_variants::<BackupClass>(json!("")),
    );
    check(
        "BackupOrigin",
        BACKUP_ORIGINS.map(backup_origin_spelling).to_vec(),
        declared_variants::<BackupOrigin>(json!("")),
    );
    check(
        "HistoryKind",
        HISTORY_KINDS.map(history_kind_spelling).to_vec(),
        declared_variants::<HistoryKind>(json!("")),
    );
    check(
        "SignedMode",
        SIGNED_MODES.map(signed_mode_spelling).to_vec(),
        declared_variants::<SignedMode>(json!("")),
    );
    check(
        "SyncPolicy",
        SYNC_POLICIES.map(sync_policy_spelling).to_vec(),
        declared_variants::<SyncPolicy>(json!("")),
    );
}

#[test]
fn format_constants_match_registered_values() {
    for (name, actual, registered) in REGISTERED_FORMATS {
        assert_eq!(
            actual, registered,
            "{name} 变了：自带格式版本的文件升版本，旧版本会拒读或改名留存，按 docs/architecture.md 的\
             「数据格式号」给数据格式号加一、冻结快照，处理完再把这里的登记值改成新值"
        );
    }
}

#[test]
fn frozen_snapshot_dirs_match_data_format() {
    let root = data_format_dir();
    let mut frozen = BTreeSet::new();
    for entry in std::fs::read_dir(&root)
        .unwrap_or_else(|err| panic!("读不了快照目录 {}：{err}", root.display()))
    {
        let entry = entry.unwrap_or_else(|err| panic!("读不了快照目录 {}：{err}", root.display()));
        let is_dir = entry
            .file_type()
            .unwrap_or_else(|err| panic!("读不了 {} 的类型：{err}", entry.path().display()))
            .is_dir();
        if !is_dir {
            continue;
        }
        let name = entry
            .file_name()
            .into_string()
            .unwrap_or_else(|raw| panic!("快照目录名不是合法的 Unicode：{raw:?}"));
        if name != "current" {
            frozen.insert(name);
        }
    }
    let expected: BTreeSet<String> = (1..DATA_FORMAT).map(|n| n.to_string()).collect();
    assert_eq!(
        frozen,
        expected,
        "{} 下除 current 之外的冻结快照目录应恰好是 1 到 DATA_FORMAT - 1（DATA_FORMAT = {DATA_FORMAT}）：\
         加号时把 current/ 复制成旧号目录，号不能跳也不能少",
        root.display()
    );
}
