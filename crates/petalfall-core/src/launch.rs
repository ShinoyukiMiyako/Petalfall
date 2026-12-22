//! 启动编排：版本 -> 账户 -> Java -> 文件校验与补全 -> natives -> 启动参数 -> 进程。
//!
//! 一次启动按九个阶段推进（[`LaunchStage`]），每进入一个阶段推一条 [`LaunchEvent::Stage`]，下标单调
//! 递增；阶段 4 期间另推字节进度。内存、Java、JVM 参数、分辨率一律在这里按实例设置与全局设置解析，
//! 调用方只给版本、账户与取消令牌。
//!
//! 失败分两类：玩家能针对性处理的（找不到 Java、文件下载失败、磁盘满……）收敛为带失败码与插值参数的
//! [`LaunchFailure`]；其余照常作为 [`CoreError`] 冒泡。取消始终是 [`CoreError`]，由上层识别。
//!
//! 文件校验只看存在与大小、不算哈希：每次启动给几千个资源文件算 sha1 要几十秒。缺了或大小不对的
//! 才交给下载池，下载池对它们做完整校验。缺的只剩可以先放过的资源文件、下载又一直没有进展时不久等
//! （[`ASSET_PATIENCE`]），带着提醒照常启动。
//!
//! 直达存档或服务器（[`QuickPlay`]）在校验游戏文件阶段预检：版本不支持、存档不在、地址写错都在这里
//! 失败，不会先下载一堆文件再告诉玩家进不去。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use petalfall_auth::{Account, AccountCredentials, AccountStatus, unix_millis};
use petalfall_base::error_with_causes;
use petalfall_download::{BatchReport, DownloadTask};
use petalfall_install::{GameLayout, MissingAssets};
use petalfall_instance::{
    DiscoveredVersion, EnvVar, IsolationOverride, JavaSelection, LaunchHooksStore,
    ResolvedIsolation, VERSIONS_DIR, VersionSettings,
};
use petalfall_java::{DetectSource, JavaInstallation, select_for_major};
use petalfall_launch::logfile::{SessionOutcome, logs_dir};
use petalfall_launch::{
    AuthValues, AuthlibInjector, CommandBuilder, FEATURE_MULTIPLAYER, GamePaths, GameSession,
    HookEvent, HookProcess, HookVars, JvmMemoryIssue, LaunchCommand, LauncherLevel, LogBatchSink,
    LogMarker, LogSource, MemoryConfig, PathWarning, QuickPlayMode, QuickPlayTarget, SessionClock,
    SessionLog, SyncProvider, effective_max_heap_mb, estimate_memory, has_feature_block,
    jvm_memory_issue, long_player_name, non_ascii_path_at_risk, path_char_outside_code_page,
    path_warnings, player_name_chars_rejected, quick_play_support, required_java_major, spawn_hook,
    sync_folder, sync_roots_from_env,
};
use petalfall_modplatform::depcheck::{DependencyIssue, check_dependencies};
use petalfall_version::{
    AssetLayout, AssetObjectsIndex, LibraryReplacement, RuntimeContext, VersionJson,
    detect_loaders, replace_libraries, resolve,
};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::mpsc;

use crate::asset_effect::{AssetEffect, effects_of_missing, missing_assets_warning};
use crate::config::MemorySettings;
use crate::data_format::GuardMode;
use crate::error::{CoreError, OfflineFallbackRefusal};
use crate::event::{CoreEvent, DownloadProgress};
use crate::facade::Petalfall;
use crate::launch_cause::{LaunchCause, LaunchCauseKind};
use crate::memory::scan_loaded_mods;
use crate::servers::srv;
use crate::session::{GameRun, TrialRun};
use crate::workdir::{discovered, read_version_json};

mod account;
mod files;
mod orchestration;
mod runtime;
#[cfg(windows)]
mod screenshots;

#[allow(unused_imports)]
use self::account::*;
pub(crate) use self::files::read_asset_index;
#[allow(unused_imports)]
use self::files::*;
#[allow(unused_imports)]
use self::orchestration::*;
#[allow(unused_imports)]
use self::runtime::*;

/// 启动前补文件时，缺的只剩可以先放过的资源文件（[`petalfall_install::missing_assets`]）、又连续这么久没有任何下载
/// 进展，就不再等，照常启动。
///
/// 线路挂着不回应时，一个文件要把每个源上的建连超时与重试都耗完才算失败，一波约两分钟，缺得多时排好几波；这些文件
/// 下次启动前还会再补，不值得让玩家每次启动都等这么久。取得比单次建连超时（15 秒）长一点：首次连接慢的线路仍有机会。
pub(crate) const ASSET_PATIENCE: Duration = Duration::from_secs(20);

/// 启动的九个阶段，判别值即阶段下标。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchStage {
    /// 微软令牌过期时的续期、外置令牌的校验都在这里。令牌链是串行的几次 HTTPS 往返，网络慢时开局的
    /// 几秒都在等它，单列一段，界面上才看得出在等什么。
    VerifyAccount = 0,
    CheckJava = 1,
    VerifyFiles = 2,
    CompleteLibraries = 3,
    DownloadMissing = 4,
    ExtractNatives = 5,
    BuildArguments = 6,
    SpawnProcess = 7,
    Running = 8,
}

impl LaunchStage {
    pub fn index(self) -> u8 {
        self as u8
    }

    /// 阶段所属的会话阶段。
    pub fn phase(self) -> LaunchPhase {
        match self {
            LaunchStage::VerifyAccount
            | LaunchStage::CheckJava
            | LaunchStage::VerifyFiles
            | LaunchStage::CompleteLibraries => LaunchPhase::Preparing,
            LaunchStage::DownloadMissing => LaunchPhase::Downloading,
            LaunchStage::ExtractNatives
            | LaunchStage::BuildArguments
            | LaunchStage::SpawnProcess => LaunchPhase::Launching,
            LaunchStage::Running => LaunchPhase::Running,
        }
    }

    /// 写进会话日志的阶段名。
    fn label(self) -> &'static str {
        match self {
            LaunchStage::VerifyAccount => "验证账户",
            LaunchStage::CheckJava => "检查 Java",
            LaunchStage::VerifyFiles => "校验游戏文件",
            LaunchStage::CompleteLibraries => "补全库文件",
            LaunchStage::DownloadMissing => "下载缺失文件",
            LaunchStage::ExtractNatives => "解压本地库",
            LaunchStage::BuildArguments => "生成启动参数",
            LaunchStage::SpawnProcess => "启动游戏进程",
            LaunchStage::Running => "游戏运行中",
        }
    }
}

/// 加载阶段的分段。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchPhase {
    Preparing,
    Downloading,
    Launching,
    Running,
}

/// 启动过程中推给上层的事件，按发生顺序送达。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchEvent {
    /// 进入某阶段。
    Stage(LaunchStage),
    /// 阶段 4 的下载进度快照；没有要下载的文件时推一条全零快照，表示这一阶段直接完成。
    Download(DownloadProgress),
    /// 启动器日志行（同时写进会话日志），`at` 是写下它的 Unix 毫秒。
    Log {
        at: u64,
        level: LauncherLevel,
        text: String,
    },
}

/// 启动事件的发送端。
pub type LaunchEventSink = mpsc::UnboundedSender<LaunchEvent>;

/// 不阻断启动、但值得在崩溃诊断里引用的提醒。
///
/// 取值随崩溃记录与接回记录落盘。新增取值照 [`WithAddedWarnings`] 的约定另存，不进记录的 `warnings`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchWarning {
    /// 游戏目录含这个版本读不了的字符（见 [`non_ascii_path_at_risk`]）或 `!`。
    GamePath,
    /// 实例名含同样的字符，且这个名字落在了路径上。
    InstanceName,
    /// 工作目录在 OneDrive 同步的文件夹里。
    OnedriveFolder,
    /// 工作目录在 iCloud 同步的文件夹里。
    IcloudFolder,
    /// 角色名超过 16 个字符，而游戏版本是 1.20.3 或更新。
    LongPlayerName,
    /// 角色名含空格或非 ASCII 字符，而游戏版本是 1.20.2 或 1.20.3（见 [`player_name_chars_rejected`]）。
    PlayerNameChars,
    /// 自定义 JVM 参数里 `-Xmx` / `-Xms` 的写法 Java 不认。
    JvmMemoryUnit,
    /// 生效的最小堆大于最大堆。
    JvmMinOverMax,
    /// 生效的最大堆低于 512 MB。
    JvmMaxTooLow,
    /// 自动分配的内存可能不够：估计的需求被本机上限（物理内存总量或 32 位 Java）封顶，或启动时的空闲内存
    /// 少于这次分配的量（见 [`crate::memory::auto_memory_warnings`]）。
    AutoMemoryShort,
    /// 已启用的 Mod 缺必需前置，或前置已停用（见 [`petalfall_modplatform::depcheck`]）。
    ModMissingDependency,
    /// 前置的版本不满足要求方的约束。
    ModDependencyVersion,
    /// 同一个 mod id 有两个及以上已启用的文件。
    ModDuplicate,
    /// 有资源文件没下完，不超过总数的一成、先放过了（见 [`petalfall_install::missing_assets`]）。
    AssetsIncomplete,
}

impl LaunchWarning {
    /// 数据格式号为 1 的版本认得的取值，记录的 `warnings` 里只放这些。
    ///
    /// 那些版本按封闭的枚举读 `warnings`，碰上别的取值就把整份记录当作读不懂：崩溃页打不开，接回记录被改名留存。
    /// 之后新增的取值一律答 false，另存进 `added_warnings`，不必为一条提醒给数据格式号加一。
    pub(crate) fn known_to_format_1(self) -> bool {
        match self {
            LaunchWarning::GamePath
            | LaunchWarning::InstanceName
            | LaunchWarning::OnedriveFolder
            | LaunchWarning::IcloudFolder
            | LaunchWarning::LongPlayerName
            | LaunchWarning::JvmMemoryUnit
            | LaunchWarning::JvmMinOverMax
            | LaunchWarning::JvmMaxTooLow => true,
            LaunchWarning::PlayerNameChars
            | LaunchWarning::AutoMemoryShort
            | LaunchWarning::ModMissingDependency
            | LaunchWarning::ModDependencyVersion
            | LaunchWarning::ModDuplicate
            | LaunchWarning::AssetsIncomplete => false,
        }
    }

    /// 查出这条提醒的启动阶段。另存的取值读回时按它归位：崩溃页按启动阶段的先后列提醒，并回时不能一律排到最后。
    fn stage(self) -> LaunchStage {
        match self {
            LaunchWarning::LongPlayerName | LaunchWarning::PlayerNameChars => {
                LaunchStage::VerifyAccount
            }
            LaunchWarning::GamePath
            | LaunchWarning::InstanceName
            | LaunchWarning::OnedriveFolder
            | LaunchWarning::IcloudFolder
            | LaunchWarning::ModMissingDependency
            | LaunchWarning::ModDependencyVersion
            | LaunchWarning::ModDuplicate => LaunchStage::VerifyFiles,
            LaunchWarning::AssetsIncomplete => LaunchStage::DownloadMissing,
            LaunchWarning::JvmMemoryUnit
            | LaunchWarning::JvmMinOverMax
            | LaunchWarning::JvmMaxTooLow
            | LaunchWarning::AutoMemoryShort => LaunchStage::BuildArguments,
        }
    }
}

/// 带启动提醒的落盘记录：崩溃记录与接回记录。
pub(crate) trait RecordsLaunchWarnings {
    fn launch_warnings(&mut self) -> &mut Vec<LaunchWarning>;
}

/// 带启动提醒的记录在盘上的样子：记录本身，加上另存的新增提醒。
///
/// 数据格式号为 1 的版本认得的取值（[`LaunchWarning::known_to_format_1`]）留在记录的 `warnings` 里，之后新增的
/// 取值按落盘拼写写进同一层的 `added_warnings`，没有就不写出。那些版本不认得这个键，照常读整份记录，只是不显示
/// 这几条。读的时候并回 `warnings`，按查出它的启动阶段归位；这一版也认不得的取值（更新的版本写的）跳过，只记日志。
#[derive(Serialize, serde::Deserialize)]
pub(crate) struct WithAddedWarnings<T> {
    #[serde(flatten)]
    record: T,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    added_warnings: Vec<AddedWarning>,
}

/// 另存的一条提醒。按字符串收下：认不得的取值不能让整份记录读失败，这道容忍正是另存的用意。
#[derive(Serialize, serde::Deserialize)]
#[serde(untagged)]
enum AddedWarning {
    Known(LaunchWarning),
    Unknown(String),
}

impl<T: RecordsLaunchWarnings> WithAddedWarnings<T> {
    /// 按落盘约定拆开记录里的提醒。
    pub(crate) fn store(mut record: T) -> Self {
        let warnings = record.launch_warnings();
        let added_warnings = warnings
            .iter()
            .filter(|warning| !warning.known_to_format_1())
            .map(|&warning| AddedWarning::Known(warning))
            .collect();
        warnings.retain(|warning| warning.known_to_format_1());
        Self {
            record,
            added_warnings,
        }
    }

    /// 把另存的提醒并回记录。
    pub(crate) fn restore(self) -> T {
        let Self {
            mut record,
            added_warnings,
        } = self;
        let warnings = record.launch_warnings();
        for added in added_warnings {
            match added {
                AddedWarning::Known(warning) => {
                    match warnings
                        .iter()
                        .position(|kept| kept.stage() > warning.stage())
                    {
                        Some(at) => warnings.insert(at, warning),
                        None => warnings.push(warning),
                    }
                }
                AddedWarning::Unknown(code) => {
                    tracing::info!(code = %code, "记录里有这一版认不得的启动提醒，不显示");
                }
            }
        }
        record
    }
}

/// 用哪个账户启动。
#[derive(Debug, Clone)]
pub enum LaunchAccount {
    /// 临时离线账户：只校验名字，不落库。
    Offline { name: String },
    /// 账户库里的账户（含令牌）。
    Stored(Box<Account>),
}

/// 启动后直接去哪儿。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuickPlay {
    /// 进入存档：`saves/` 下的世界文件夹名（不是存档里写的显示名）。
    Singleplayer { world_dir_name: String },
    /// 加入服务器：玩家写的地址原文。
    Multiplayer { address: String },
}

impl QuickPlay {
    pub fn mode(&self) -> QuickPlayMode {
        match self {
            QuickPlay::Singleplayer { .. } => QuickPlayMode::Singleplayer,
            QuickPlay::Multiplayer { .. } => QuickPlayMode::Multiplayer,
        }
    }
}

/// 一次启动的输入。
pub struct LaunchRequest {
    pub version_id: String,
    pub account: LaunchAccount,
    /// 写进 `${launcher_version}` 的应用版本号。
    pub launcher_version: String,
    /// 游戏输出的批量转发端；`None` 时只写会话日志。
    pub game_log: Option<LogBatchSink>,
    /// 启动后直接进入存档或加入服务器；`None` 为停在标题画面。
    pub quick_play: Option<QuickPlay>,
    /// 调用方占住实例之后解析好的工作目录与隔离结果。给出时校验游戏文件阶段照用、不再解析：加载期间实例设置
    /// 可以改（改动与启动兼容），两处各解析一次会对不上，工作目录互斥按的是调用方这一份。`None` 时自己解析。
    pub resolved_isolation: Option<ResolvedIsolation>,
    /// 此刻在跑的别的局：内存合计提醒、natives 是否被占、文件被占用的说明要用。没有别的局时为默认值。
    pub others: OtherSessions,
    /// 这一次不执行实例的启动前命令：它失败时玩家选「这次跳过」再启动一次。
    pub skip_pre_launch: bool,
}

/// 这次启动之外、此刻在跑的各局，按开局先后。core 不认识会话表，由调用方取出交进来。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OtherSessions {
    pub running: Vec<OtherSession>,
}

/// 在跑的另一局。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtherSession {
    pub version_id: String,
    /// 这一局生效的最大堆，MB。
    pub max_heap_mb: u32,
    /// 这一局在用的 natives 目录（继承链根的）；接回时读不出继承链为 `None`。
    pub natives_dir: Option<PathBuf>,
}

impl OtherSessions {
    /// 各局最大堆之和，MB。
    pub fn heap_mb(&self) -> u64 {
        self.running.iter().map(|s| u64::from(s.max_heap_mb)).sum()
    }

    /// 正在用 `dir` 这个 natives 目录的那一局（最早开的）。
    pub fn natives_holder(&self, dir: &Path) -> Option<&str> {
        self.running
            .iter()
            .find(|s| {
                s.natives_dir
                    .as_deref()
                    .is_some_and(|d| crate::folders::same_path(d, dir))
            })
            .map(|s| s.version_id.as_str())
    }
}

/// 崩溃排查一轮试跑的输入。版本链、实例设置与 Java 取原实例的，工作目录与会话日志目录换成副本里的；身份固定为
/// 离线角色 [`crate::bisect::TRIAL_PLAYER_NAME`]，调用方给不了账户；没有直达存档或服务器。
pub(crate) struct TrialLaunch<'a> {
    pub version_id: &'a str,
    pub working_dir: &'a Path,
    pub logs_dir: &'a Path,
    pub game_log: LogBatchSink,
    /// 测试绕开本机 Java 探测；生产为 `None`。
    pub java_override: Option<JavaChoice>,
}

/// 各账户最近一次账户类启动失败，键为账户 uuid。只在内存里：降级放行要的是「刚才亲眼看到验证失败」，
/// 重开启动器后就不再作数。门面的快照克隆共享同一个句柄。
pub(crate) type AccountFailures = Arc<Mutex<HashMap<String, FailureCode>>>;

/// 玩家能针对性处理的启动失败码。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureCode {
    JavaMissing,
    JavaPinnedMissing,
    JavaTooOld,
    AccountRelogin,
    AccountRefreshNetwork,
    /// 登录服务一侧故障（微软或外置验证服务器回 5xx、429 或故障页），重试过仍不行；不是这个账户的问题。
    AccountServiceDown,
    /// Minecraft 服务拒绝了启动器所用的微软应用，换一个已获批准的 client_id 才能解决。
    AccountAppNotApproved,
    /// 这个版本没有可用的微软登录 client_id（构建时没内嵌，环境变量和设置里也没有），续期发不出去；
    /// 填上 client_id 才能解决。
    AccountClientIdMissing,
    FilesOffline,
    FilesFailed,
    DiskFull,
    VersionBroken,
    /// 加载器安装器自带的库缺失或已损坏：没有地址可下，只能重新安装加载器。
    LoaderLibraryMissing,
    /// 路径里有系统代码页表示不了的字符，Java 收不到这个路径。
    PathUnsupported,
    SpawnFailed,
    /// 这次启动要重新解压 natives，而同一个 natives 目录正被运行中的另一局用着（游戏映射着其中的动态库，覆盖会
    /// 写到一半失败）。动文件之前就报，目录原样不动。参数：`instance`（在用的那一局）、`dir`。
    NativesInUse,
    /// 实例的启动前命令没能执行，或等它执行完时它以非 0 退出，这次启动就此停下。参数：`exit_code`（拉不起来或
    /// 拿不到退出码时为 null）。
    PreLaunchFailed,
}

impl FailureCode {
    pub fn as_str(self) -> &'static str {
        match self {
            FailureCode::JavaMissing => "java_missing",
            FailureCode::JavaPinnedMissing => "java_pinned_missing",
            FailureCode::JavaTooOld => "java_too_old",
            FailureCode::AccountRelogin => "account_relogin",
            FailureCode::AccountRefreshNetwork => "account_refresh_network",
            FailureCode::AccountServiceDown => "account_service_down",
            FailureCode::AccountAppNotApproved => "account_app_not_approved",
            FailureCode::AccountClientIdMissing => "account_client_id_missing",
            FailureCode::FilesOffline => "files_offline",
            FailureCode::FilesFailed => "files_failed",
            FailureCode::DiskFull => "disk_full",
            FailureCode::VersionBroken => "version_broken",
            FailureCode::LoaderLibraryMissing => "loader_library_missing",
            FailureCode::PathUnsupported => "path_unsupported",
            FailureCode::SpawnFailed => "spawn_failed",
            FailureCode::NativesInUse => "natives_in_use",
            FailureCode::PreLaunchFailed => "pre_launch_failed",
        }
    }
}

/// 带失败码与插值参数的启动失败。`message` 是给日志与排查看的完整说明，界面文案由前端按失败码生成。
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct LaunchFailure {
    pub code: FailureCode,
    pub message: String,
    /// 插值参数：数字或字符串；文件没备齐与进程起不来的原因是对象，带中文原文 `message` 与种类、参数。
    pub params: BTreeMap<String, Value>,
    /// 底层原因。
    #[source]
    pub source: Option<CoreError>,
}

impl LaunchFailure {
    fn new(code: FailureCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            params: BTreeMap::new(),
            source: None,
        }
    }

    fn param(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.params.insert(key.to_owned(), value.into());
        self
    }

    fn caused_by(mut self, source: impl Into<CoreError>) -> Self {
        self.source = Some(source.into());
        self
    }
}

/// 启动失败：可针对性处理的失败，或其余门面错误（含取消）。可处理的失败装箱：它带着参数表与原因，
/// 直接放在枚举里会让每个返回它的函数都背上一个大号的 `Err`。
#[derive(Debug, thiserror::Error)]
pub enum LaunchFailed {
    #[error(transparent)]
    Failure(Box<LaunchFailure>),
    #[error(transparent)]
    Core(#[from] CoreError),
}

impl From<LaunchFailure> for LaunchFailed {
    fn from(failure: LaunchFailure) -> Self {
        LaunchFailed::Failure(Box::new(failure))
    }
}

impl LaunchFailed {
    pub fn is_cancelled(&self) -> bool {
        matches!(self, LaunchFailed::Core(err) if err.is_cancelled())
    }
}

/// 下层错误先并入门面错误，保证同一种失败无论从哪层来都得到同一个错误码。
macro_rules! via_core_error {
    ($($source:ty),+ $(,)?) => {
        $(
            impl From<$source> for LaunchFailed {
                fn from(err: $source) -> Self {
                    LaunchFailed::Core(CoreError::from(err))
                }
            }
        )+
    };
}

via_core_error!(
    petalfall_base::Error,
    petalfall_auth::AuthError,
    petalfall_download::Error,
    petalfall_install::Error,
    petalfall_instance::Error,
    petalfall_java::Error,
    petalfall_launch::LaunchError,
    tokio::task::JoinError,
);

/// 启动所需的实例级覆盖；`None` / 空即跟随全局。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InstanceLaunchSettings {
    pub isolation: IsolationOverride,
    pub memory_mb: Option<u32>,
    pub java: JavaChoice,
    pub jvm_args: Vec<String>,
    pub resolution: Option<(u32, u32)>,
    pub fullscreen: bool,
}

/// 实例选用的 Java。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum JavaChoice {
    /// 按版本要求自动挑选，本机没有时按全局设置自动下载。
    #[default]
    Auto,
    /// 固定用某个 java 可执行文件。
    Path(PathBuf),
}

impl InstanceLaunchSettings {
    /// 从版本设置里取出影响启动的部分。逐字段解构：实例设置新增字段时这里编译不过，逼着决定它是否
    /// 影响启动，而不是新字段存了却悄悄不生效。
    pub fn from_settings(settings: VersionSettings) -> Self {
        let VersionSettings {
            description: _,
            cover: _,
            cover_image: _,
            cover_image_hue: _,
            background: _,
            background_image: _,
            isolation,
            memory_mb,
            java,
            jvm_args,
            resolution,
            fullscreen,
            // 跟随全局与否在 effective_settings 里已经换算成上面两项
            window_follows_global: _,
        } = settings;
        Self {
            isolation,
            memory_mb,
            java: match java {
                JavaSelection::Auto => JavaChoice::Auto,
                JavaSelection::Path(path) => JavaChoice::Path(path),
            },
            // 设置里原样保存玩家输入的整行参数。按引号切分而不是按空白：带空格的路径（Program Files
            // 下的 -javaagent）与带空格的属性值要写成引号括起来的一个参数，引号本身不交给 JVM。
            jvm_args: petalfall_launch::split_args(&jvm_args),
            // 全屏时窗口尺寸参数没有意义，不传，免得部分版本先按尺寸开窗再切全屏。
            resolution: (!fullscreen).then_some((resolution.width, resolution.height)),
            fullscreen,
        }
    }
}

/// 套上全局设置之后实际用来启动的设置。窗口跟随全局时，实例里存着的尺寸与全屏不生效；全局没有指定尺寸的用默认尺寸。
fn effective_settings(
    mut instance: VersionSettings,
    config: &crate::PetalfallConfig,
) -> InstanceLaunchSettings {
    if instance.follows_global_window() {
        instance.fullscreen = config.default_fullscreen;
        instance.resolution = config.default_resolution.unwrap_or_default();
    }
    let mut settings = InstanceLaunchSettings::from_settings(instance);
    // 在内存提醒与生成命令行之前合并，两处都按同一顺序处理重复的 -Xmx。
    settings
        .jvm_args
        .splice(..0, config.global_jvm_args.iter().cloned());
    settings
}

fn merged_env(global: &[EnvVar], instance: Vec<EnvVar>) -> Vec<EnvVar> {
    if global.is_empty() {
        return instance;
    }
    let mut env: Vec<_> = global
        .iter()
        .filter(|var| {
            !instance
                .iter()
                .any(|other| other.name.eq_ignore_ascii_case(&var.name))
        })
        .cloned()
        .collect();
    env.extend(instance);
    env
}

/// 解析实际使用的内存：实例单独设置了就用实例的；否则全局开着自动分配时用 `auto_mb`（此刻的推荐值），
/// 关着时用全局最大堆。`auto_mb` 只在实例没设、全局开着自动分配时由调用方算出，其余情况传 `None`。
/// 最小堆超过最大堆时 JVM 拒绝启动，所以只在不超过最大堆时才带上。逐字段解构全局设置，理由同
/// [`InstanceLaunchSettings::from_settings`]。
pub fn resolve_memory(
    instance_mb: Option<u32>,
    global: MemorySettings,
    auto_mb: Option<u32>,
) -> MemoryConfig {
    let MemorySettings {
        max_mb,
        min_mb,
        auto: _,
    } = global;
    let max = instance_mb.or(auto_mb).unwrap_or(max_mb);
    let config = MemoryConfig::fixed(max);
    match min_mb {
        Some(min) if min <= max => config.with_min(min),
        _ => config,
    }
}

/// 启动过程的事件与日志出口。会话日志打不开时照常启动，只是这一次不留日志。
struct Reporter<'a> {
    events: &'a LaunchEventSink,
    clock: SessionClock,
    log: Option<SessionLog>,
    /// 此刻在跑的别的局数。阶段 4 的几处下载（游戏文件、托管 Java、authlib-injector）都经同一处归类失败，
    /// 文件被别的进程占着时要据此说明可能是同时运行的游戏，随出口一起带过去，不必每层多传一个参数。
    other_games: usize,
}

impl Reporter<'_> {
    /// 进入阶段。阶段名同时作为一行启动器日志推出：实时日志与事后读回的会话日志应是同一份内容。
    async fn stage(&mut self, stage: LaunchStage) {
        let _ = self.events.send(LaunchEvent::Stage(stage));
        self.info(stage.label()).await;
    }

    fn download(&self, progress: DownloadProgress) {
        let _ = self.events.send(LaunchEvent::Download(progress));
    }

    async fn info(&mut self, text: impl Into<String>) {
        self.emit(LauncherLevel::Info, text.into()).await;
    }

    async fn warn(&mut self, text: impl Into<String>) {
        self.emit(LauncherLevel::Warn, text.into()).await;
    }

    async fn emit(&mut self, level: LauncherLevel, text: String) {
        let at = self.clock.now();
        self.write(at, level, &text).await;
        let _ = self.events.send(LaunchEvent::Log { at, level, text });
    }

    /// 只写日志文件。写失败（磁盘满等）就停写，留一条诊断日志，不打断启动。
    async fn write(&mut self, at: u64, level: LauncherLevel, text: &str) {
        if let Some(log) = self.log.as_mut()
            && let Err(err) = log.write(at, LogSource::Launcher, Some(level), text).await
        {
            tracing::warn!(error = %err, "会话日志写入失败，本次启动停止写日志");
            self.log = None;
        }
    }
}

#[cfg(all(test, windows))]
mod tests;
