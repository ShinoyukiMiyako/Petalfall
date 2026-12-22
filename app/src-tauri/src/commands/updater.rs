//! 启动器自更新：检查、下载、安装，以及「退出时安装」。
//!
//! 走 Rust 侧命令而不是让前端直接调插件：安装包要按「文件下载源」策略在清单列出的几个源之间排先后、
//! 一个源失败换下一个，插件的 JS 接口只会从清单的 `url` 下载；清单端点也按通道偏好决定，不写在 tauri.conf.json 里。
//!
//! 清单的平台条目除了插件认的 `url` 与 `signature`，另带 `x-sources`（候选源）与 `x-size`（包大小）两个扩展键，
//! 插件和旧客户端都不认、照常忽略，解析与换源的判定见 [`super::update_sources`]。换源只改下载地址，
//! 验签和签名版本校验仍由插件按清单的 `signature` 与 `version` 做，扩展键里的东西不参与校验。
//! 真去下载的地址都要过 https 与主机白名单：x-sources 每条和回退地址（插件选中的 `url`）都只比主机不比路径，
//! 白名单主机回的跳转照跟、但只跟到 https 地址（[`plugin_client`]），完整性靠插件验签。
//!
//! 插件只在配置了签名公钥、并要求签名带版本号（`requireSignedVersion: true`）的发行构建里注册
//! （[`detect_support`]）。没有公钥时插件初始化本身就会失败，而且没有公钥就无从校验更新包，宁可整体不支持。
//! 清单本身不签名，签名只盖住安装包：不要求签名带版本号，伪造的清单就能给旧版本的合法包配上更高的版本号，
//! 诱导降级（CVE-2026-95625），所以没打开这一项同样整体不支持。`allowDowngrades` 会把插件的版本比较从
//! 「比当前新」放宽成「与当前不同」，伪造的清单照实写上旧版本号、指向旧版本的合法包，签名版本也对得上，
//! 同样防不住降级，打开了也整体不支持。版本号的预发布标识认不出通道（[`Channel::of`]）时不知道该去哪取清单，
//! 也整体不支持。注入的公钥不是钥表里本包通道的那一把时同样整体不支持。不支持时各命令报 `updater_unsupported`。
//! 仓库里的配置两项都不带，dev、beta 分支的 CI 打包时才分别写入开发版公钥（`.github/dev-updater.pub`）、
//! 发布公钥（`.github/release-updater.pub`）并打开 `requireSignedVersion`，签名时用 `--app-version` 把版本号写进
//! 可信注释：本地和 fork 构建的包不会去认落樱的更新。
//!
//! 去哪取清单由生效的通道偏好决定：偏好通道与比它慢的通道同时问（[`fetch_conclusion`]）。偏好缺省时就是由版本号
//! 判出的本包通道（[`Channel`]），与前端从版本号推发布通道同源。每个检查器用钥表里它所问通道的公钥，清单头先核过
//! 形状与签名才算数（[`verify_head`]），验过的最高版本记进配置的见过的版本，回放的旧清单压不低它。

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::Poll;
use std::time::{Duration, Instant};

use petalfall_base::http::NetworkFailure;
use petalfall_base::proxy::ProxySetting;
use petalfall_core::data_format::DATA_FORMAT;
use petalfall_core::release::order::{compare_versions, Channel};
use petalfall_core::update_prefs::{
    LazyPreference, SeenUpdateEntries, SeenUpdateVersion, UpdateCheckRecord,
};
use petalfall_core::{
    CancellationToken, CoreEvent, DownloadGate, DownloadProgress, EventSink, PackageCandidate,
};
use semver::Version;
use serde::{Serialize, Serializer};
use serde_json::{json, Map, Value};
use tauri::{AppHandle, Manager, State, Url};
use tauri_plugin_updater::{RemoteRelease, Update, Updater, UpdaterBuilder, UpdaterExt};
use tokio::sync::Notify;

use crate::commands::error::{code, source_chain, CommandError};
use crate::commands::update_channels::{
    channel_outcome, channel_pubkey, channel_relation, conclude, effective_preference,
    endpoint_groups, followed_channels, head_outcome, must_save_preference, ChannelEndpoints,
    ChannelOutcome, ChannelReport, Conclusion, EndpointOutcome,
};
use crate::commands::update_head::{read_seen_entry, verify_head, VerifiedHead};
use crate::commands::update_package::vet_download;
use crate::commands::update_slot::{
    Candidate, CheckConclusion, Downloaded, Generation, ReleaseVersion, SlotError, UpdateSlot,
};
use crate::commands::update_sources::{
    judge, package_plan, sources_failed, AttemptError, PackagePlan, PackageSource, Verdict,
};
use crate::commands::update_stall::{StallGuard, STALL_MIN_BYTES, STALL_WINDOW};
use crate::commands::update_switch::{
    judge_switch, release_floors, FloorsError, ReleaseFloors, SwitchFacts,
};
use crate::events::CoreEventForwarder;
use crate::facade::Facade;
use crate::tasks::TaskRegistry;

/// 正式通道的清单地址，放在香港机上，是这个通道唯一的权威清单。
pub const PRIMARY_ENDPOINT: &str = concat!(
    "https://",
    petalfall_base::app_slug!(),
    ".org/updates/stable/latest.json"
);

/// 开发版通道的权威清单地址，放在香港机上。国内连 GitHub 常常不通，清单先从这里取；
/// CI 往这里和 [`dev_endpoint`] 发的是同一份文件，字节相同。
pub const DEV_ENDPOINT: &str = concat!(
    "https://",
    petalfall_base::app_slug!(),
    ".org/updates/dev/latest.json"
);

/// 测试版通道的清单地址，放在香港机上，是这个通道唯一的清单来源。不像开发版那样再排一份 GitHub 上的：
/// GitHub Release 能被 dev 的发布作业和 CLA 作业改写，不拿它当测试版的清单来源。
pub const BETA_ENDPOINT: &str = concat!(
    "https://",
    petalfall_base::app_slug!(),
    ".org/updates/beta/latest.json"
);

/// dev 分支每次构建都重建的滚动预发布，CI 里的 tag 必须与它一致。
const DEV_RELEASE_TAG: &str = "dev-build";

/// 开发版通道在 GitHub 滚动预发布上的那份清单。dev.35 及更早的客户端只认这一个地址，CI 照旧往这里发；
/// 新客户端把它排在 [`DEV_ENDPOINT`] 之后，香港机连不上时还能拿到清单。
pub fn dev_endpoint() -> String {
    format!(
        "{}/releases/download/{DEV_RELEASE_TAG}/latest.json",
        petalfall_base::brand::REPO_URL
    )
}

/// 这个通道的清单端点，按这个顺序逐个问（[`fetch_channel`]）：前一个没给出可用的清单头就问下一个。顺序固定、不探测：
/// 清单只有几百字节，测速省不下时间，反倒多一轮请求。
pub(crate) fn channel_endpoints(channel: Channel) -> Vec<String> {
    match channel {
        Channel::Dev => vec![DEV_ENDPOINT.to_owned(), dev_endpoint()],
        Channel::Beta => vec![BETA_ENDPOINT.to_owned()],
        Channel::Stable => vec![PRIMARY_ENDPOINT.to_owned()],
    }
}

/// 单个端点取清单的时限。清单是一次性的小请求，比下载源探测放宽，慢网下也要能拿到。
const CHECK_TIMEOUT: Duration = Duration::from_secs(10);

/// 清单不存在时更新源回的状态码：这个源上还没有发布。
const MANIFEST_MISSING_STATUS: u16 = 404;

/// 端点回了 2xx 却不带正文的状态码。插件见到它直接当没有更新，不读正文：没给出清单头，算这个端点失败。
const NO_CONTENT_STATUS: u16 = 204;

/// 下载进度推送的最小间隔，与下载池的采样间隔一致，前端进度条观感相同。
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// 多久问一次下载有没有卡住。判定因此最多晚一秒，相对卡死检测的窗口可以忽略。
const STALL_CHECK_INTERVAL: Duration = Duration::from_secs(1);

/// 当前环境为什么没有自更新能力。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UnsupportedReason {
    /// 开发构建：exe 不是安装程序装的，装更新会把正式版装到别处再退出当前开发会话。
    DebugBuild,
    /// tauri.conf.json 没有 `plugins.updater.pubkey`。
    MissingPubkey,
    /// tauri.conf.json 的 `plugins.updater` 没有把 `requireSignedVersion` 设为 true：签名不必带版本号，
    /// 伪造清单就能把旧版本的合法包配上更高的版本号，防不住降级。
    SignedVersionNotRequired,
    /// tauri.conf.json 的 `plugins.updater` 没有关掉 `allowDowngrades`：插件只要求清单版本与当前不同，
    /// 伪造清单指向旧版本的合法包也能装上。
    DowngradesAllowed,
    /// 版本号的预发布标识认不出是哪个通道（[`Channel::of`]），不知道该去哪里取清单。
    UnknownChannel,
    /// 注入的 `plugins.updater.pubkey` 不是钥表里本包通道的那一把（[`channel_pubkey`]）。检查器一律按钥表认
    /// 落樱的更新，不看注入的那一把：fork 换了自己的钥却没换仓库里的 `.pub` 文件时，它会去认落樱的包、
    /// 把自己换掉，所以两者对不上就整体不支持。
    PubkeyMismatch,
}

impl UnsupportedReason {
    /// 各命令报的 `updater_unsupported`，`detail.reason` 是这个原因。
    fn error(self) -> CommandError {
        CommandError::new(code::UPDATER_UNSUPPORTED, self.message())
            .with_detail(json!({ "reason": self }))
    }

    fn message(self) -> &'static str {
        match self {
            UnsupportedReason::DebugBuild => "开发构建不支持自更新",
            UnsupportedReason::MissingPubkey => "未配置更新签名公钥，无法校验更新包，自更新已停用",
            UnsupportedReason::SignedVersionNotRequired => {
                "未要求更新包的签名包含版本号，无法防止被诱导降级到旧版本，自更新已停用"
            }
            UnsupportedReason::DowngradesAllowed => {
                "更新配置允许安装不比当前新的版本，无法防止被诱导降级到旧版本，自更新已停用"
            }
            UnsupportedReason::UnknownChannel => {
                "此版本号不属于任何更新通道，无法确定检查更新的来源，自更新已停用"
            }
            UnsupportedReason::PubkeyMismatch => {
                "配置的更新签名公钥与此版本所属通道的公钥不一致，自更新已停用"
            }
        }
    }
}

/// 自更新是否可用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdaterSupport {
    Supported,
    Unsupported(UnsupportedReason),
}

/// 插件配置里 `requireSignedVersion` 认的两种键名：插件按 camelCase 反序列化，另设了 kebab-case 别名。
const REQUIRE_SIGNED_VERSION_KEYS: [&str; 2] = ["requireSignedVersion", "require-signed-version"];

/// 插件配置里 `allowDowngrades` 认的两种键名，规则与 [`REQUIRE_SIGNED_VERSION_KEYS`] 相同。
const ALLOW_DOWNGRADES_KEYS: [&str; 2] = ["allowDowngrades", "allow-downgrades"];

/// 配置里写了的那几种键名各自的值。
fn values_of<'a>(updater_config: Option<&'a Value>, keys: [&str; 2]) -> Vec<&'a Value> {
    keys.iter()
        .filter_map(|key| updater_config.and_then(|config| config.get(key)))
        .collect()
}

/// 由构建类型、版本号的预发布标识 `pre_release` 与 tauri.conf.json 的 `plugins.updater` 判定是否支持自更新，
/// 决定插件注册与否。
pub fn detect_support(
    updater_config: Option<&Value>,
    debug_build: bool,
    pre_release: &str,
) -> UpdaterSupport {
    if debug_build {
        return UpdaterSupport::Unsupported(UnsupportedReason::DebugBuild);
    }
    let Some(channel) = Channel::of(pre_release) else {
        return UpdaterSupport::Unsupported(UnsupportedReason::UnknownChannel);
    };
    // CI 注入前 trim 过，钥表给的也是去掉首尾空白的；这里同样去掉，只比内容。
    let pubkey = updater_config
        .and_then(|config| config.get("pubkey"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|key| !key.is_empty());
    let Some(pubkey) = pubkey else {
        return UpdaterSupport::Unsupported(UnsupportedReason::MissingPubkey);
    };
    if pubkey != channel_pubkey(channel) {
        return UpdaterSupport::Unsupported(UnsupportedReason::PubkeyMismatch);
    }
    // 两种键名同时出现、或值不是布尔，插件反序列化配置就会失败、整个应用起不来，也按没打开处理，不注册插件。
    let required = values_of(updater_config, REQUIRE_SIGNED_VERSION_KEYS);
    if !matches!(required.as_slice(), [flag] if flag.as_bool() == Some(true)) {
        return UpdaterSupport::Unsupported(UnsupportedReason::SignedVersionNotRequired);
    }
    // 插件的全局状态没设版本比较器，检查器自己也没设时，插件见到它打开就改用「与当前不同」比较。检查器都设了
    // 「严格新于」的比较器（[`check_checker`]），这一项仍必须关着，漏设比较器的检查器才不会退回去。两种键名
    // 同时出现或值不是布尔时，同样是插件拒收整份配置，不注册。
    let downgrades = values_of(updater_config, ALLOW_DOWNGRADES_KEYS);
    if matches!(downgrades.as_slice(), [] | [Value::Bool(false)]) {
        UpdaterSupport::Supported
    } else {
        UpdaterSupport::Unsupported(UnsupportedReason::DowngradesAllowed)
    }
}

/// 一个可用更新。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UpdateDto {
    pub version: String,
    pub current_version: String,
    /// 更新说明（清单里的 `notes`）。
    pub notes: Option<String>,
    /// 发布时间，Unix 毫秒；清单没写时为 `null`。
    pub date: Option<i64>,
    /// 这一版取自哪个通道的清单。
    pub channel: Channel,
    /// 是不是立即切换的目标：只有 prepare_channel_switch 的 candidate 与 download_channel_switch 的返回为 true，
    /// updater_info.available、check_update、download_update 的返回恒为 false。
    pub switch: bool,
}

/// 候选 `update` 的 DTO，`channel` 是它真实所属的通道（取自哪个通道的清单）。
pub(crate) fn update_dto(update: &Update, channel: Channel) -> UpdateDto {
    UpdateDto {
        version: update.version.clone(),
        current_version: update.current_version.clone(),
        notes: update.body.clone(),
        date: update_millis(update),
        channel,
        switch: false,
    }
}

/// 清单里的发布时间，Unix 毫秒；清单没写时为 `None`。
fn update_millis(update: &Update) -> Option<i64> {
    update
        .date
        .map(|date| unix_millis(date.unix_timestamp(), date.millisecond()))
}

/// 清单发布时间的整秒数 `seconds` 与秒内毫秒数 `millisecond` 合成 Unix 毫秒。插件把发布时间解析成 `time` 库的
/// 类型，本 crate 不直接依赖 `time`、写不出那个类型，所以由调用方拆成两段传进来。
fn unix_millis(seconds: i64, millisecond: u16) -> i64 {
    seconds * 1000 + i64::from(millisecond)
}

/// 生效的通道偏好与本包通道之间的关系。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelRelation {
    /// 偏好就是本包的通道。
    Same,
    /// 偏好比本包的通道慢：等那个通道追上本包的版本。
    Waiting,
    /// 偏好比本包的通道快，例如测试版用户跟随装上了正式版的包。
    Following,
}

/// 一个通道最近一次取清单的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelHeadState {
    /// 有端点给出了验过的清单头。
    Published,
    /// 所有端点都确认清单 404：这个通道还没有发布。
    NotPublished,
    /// 每个端点都给出了清单头，但全都旧于本机记下的这个通道的最高版本。
    Stale,
    /// 其余情况，含清单异常，以及有端点失败或 404、其余端点旧于本机记录的混合情形。
    Failed,
}

/// `channel_heads` 的一项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChannelHeadDto {
    pub channel: Channel,
    pub state: ChannelHeadState,
    /// 验过的清单头的版本，比当前版本新旧都有可能；没取到清单头时为 `null`。
    pub version: Option<String>,
    /// 清单里的发布时间（清单不签名，只作显示），Unix 毫秒；没有时为 `null`。
    pub date: Option<i64>,
}

/// 下载的用意。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateIntent {
    /// 普通更新：严格新于正在运行的版本。
    Update,
    /// 立即切换到更慢的通道：严格旧于正在运行的版本，只经 `install_update` 安装，退出时不装。
    Switch,
}

/// 一个版本在本次会话里为什么被拒。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RefusalReason {
    /// 包认得的数据格式比正在运行的这一版旧，装上读不了现有数据。两种用意都有。
    DataTooNew,
    /// 包的载荷头没有 `CAP_CHANNEL_SWITCH`（含 PFSETUP1 的旧包），不认得切换通道的安装。只随 `Switch`。
    TargetUnsupported,
    /// 跟随别的通道时没能把偏好写进配置。只随 `Update`。
    PreferenceUnsaved,
}

/// `refused` 的一项：本次会话里不再作为候选的版本。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RefusedUpdateDto {
    pub version: String,
    pub channel: Channel,
    pub reason: RefusalReason,
    pub intent: UpdateIntent,
}

/// 设置页「关于与更新」要的全部状态；前端重载后据此恢复「有更新 / 已下载待安装」。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UpdaterInfoDto {
    pub current_version: String,
    pub supported: bool,
    /// debug_build / missing_pubkey / signed_version_not_required / downgrades_allowed / unknown_channel /
    /// pubkey_mismatch；支持时为 `null`。
    pub unsupported_reason: Option<UnsupportedReason>,
    /// 本包的通道；版本号认不出通道时为 `null`。
    pub package_channel: Option<Channel>,
    /// 生效的通道偏好；`package_channel` 为 `null` 时也为 `null`。
    pub preference: Option<Channel>,
    /// `package_channel` 为 `null` 时也为 `null`。
    pub relation: Option<ChannelRelation>,
    /// 本次会话最近一次检查的结果；没检查过或已是最新时为 `null`。
    pub available: Option<UpdateDto>,
    /// 要看的每个通道最近一次取清单的结果；本次会话没取过清单时为空。
    pub channel_heads: Vec<ChannelHeadDto>,
    /// 本次会话里被拒的版本。
    pub refused: Vec<RefusedUpdateDto>,
    /// 已下载并通过签名校验、等待安装的版本。
    pub downloaded_version: Option<String>,
    /// 已下载的包所属的通道；没有时为 `null`。
    pub downloaded_channel: Option<Channel>,
    /// 已下载的包的用意；没有时为 `null`。
    pub downloaded_intent: Option<UpdateIntent>,
    pub install_on_exit: bool,
    /// 只在 relation 为 waiting 时给出，否则为 null。
    pub switch: Option<SwitchJudgmentDto>,
}

/// 立即切换的判定状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SwitchState {
    /// 本次会话还没取过清单（或改偏好之后还没取过）。
    Unknown,
    Ready,
    /// 目标通道的端点都回 404：还没有发布，或撤回期间。
    NotPublished,
    /// 目标版本低于出厂底线或本机见过的版本，或这个构建读不出出厂底线。
    BelowFloor,
    /// 目标已不比当前旧，或这次检查挑出了自动更新候选：走普通更新。
    CaughtUp,
    /// 本次会话已因读不了本机数据拒过这一版。
    DataTooNew,
    /// 本次会话已因载荷头没有切换能力拒过这一版。
    TargetUnsupported,
    /// 最近一次取目标通道的清单失败或全都旧于本机记录。
    CheckFailed,
}

/// updater_info.switch 与 prepare_channel_switch 返回里的判定。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SwitchJudgmentDto {
    /// 目标通道，就是生效的偏好 P。
    pub target_channel: Channel,
    pub state: SwitchState,
    /// P 的清单头版本；不知道时为 null。
    pub version: Option<String>,
    /// 清单里的发布时间（未签名，只作显示），Unix 毫秒；没有时为 null。
    pub date: Option<i64>,
}

/// prepare_channel_switch 的返回。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SwitchPreparationDto {
    pub judgment: SwitchJudgmentDto,
    /// 判定为 ready 时是要切换到的版本（switch 为 true，channel 为目标通道，notes 与 date 取自清单），否则为 null。
    pub candidate: Option<UpdateDto>,
}

/// 自更新的 managed state。
pub struct UpdaterState {
    support: UpdaterSupport,
    pub(crate) slot: Mutex<UpdateSlot<Update>>,
}

impl UpdaterState {
    pub fn new(support: UpdaterSupport) -> Self {
        Self {
            support,
            slot: Mutex::new(UpdateSlot::default()),
        }
    }

    pub(crate) fn slot(&self) -> MutexGuard<'_, UpdateSlot<Update>> {
        lock_slot(&self.slot)
    }

    pub(crate) fn require_supported(&self) -> Result<(), CommandError> {
        match self.support {
            UpdaterSupport::Supported => Ok(()),
            UpdaterSupport::Unsupported(reason) => Err(reason.error()),
        }
    }

    /// 正在运行 `current`、配置里存着的偏好是 `stored`、偏好通道见过的版本（重验过）是 `seen` 时的自更新状态，
    /// 见 [`info_of`]。出厂底线取这个包构建时写进去的那一份（[`release_floors`]）。
    fn info(
        &self,
        current: &Version,
        stored: Option<Channel>,
        seen: Option<&Version>,
    ) -> UpdaterInfoDto {
        info_of(
            self.support,
            &self.slot(),
            current,
            stored,
            release_floors,
            seen,
            update_dto,
        )
    }

    /// 拉起已下载更新包的安装程序，`current` 是正在运行的版本，`path` 是从哪条路来装的，先过安装前的关卡
    /// （[`installable`]）。Windows 上成功即退出进程，不会返回；拉不起来（`ShellExecuteW` 失败）时插件返回错误，但它在
    /// 拉起之前已经跑过退出前钩子（[`before_installer_launch`]，里面调 tauri 的 `cleanup_before_exit`），把所有窗口
    /// 都藏了起来，见 [`install_after_persisting`]。
    fn install_downloaded(&self, current: &Version, path: InstallPath) -> Result<(), CommandError> {
        let slot = self.slot();
        let ready = installable(&slot, current, path)?;
        tracing::info!(
            version = %ready.update.version,
            channel = ready.channel.as_str(),
            "开始安装更新"
        );
        // 拉起成功时插件当场结束进程，只能赶在之前记下；安装程序没起来的话，下次启动据它告诉用户（update_attempt）
        if let Err(err) = crate::update_attempt::record(current, &ready.update.version) {
            tracing::warn!(error = %err, "没能记下这次更新，安装程序要是没起来，下次启动不会提示");
        }
        ready.update.install(&ready.bytes).map_err(|err| {
            // 没拉起来的错误当场就报给用户了，记录留着的话下次启动会再报一遍
            if let Err(withdraw) = crate::update_attempt::withdraw() {
                tracing::warn!(error = %withdraw, "安装程序没拉起来，更新记录也没撤掉，下次启动会再提示一次");
            }
            updater_error(code::UPDATE_INSTALL_FAILED, "启动更新安装失败", None, err)
        })
    }
}

/// 已下载的包从哪条路去装。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InstallPath {
    /// 「立即安装」（[`install_update`]）。
    Now,
    /// 「退出时安装」（[`install_on_exit`]）。
    OnExit,
}

/// 切换包要走「退出时安装」时报的说法。切换装的是比当前旧的版本，只在用户看过后果、当场点了之后装；退出路径上
/// 既没有界面确认，也没有地方报错。
const SWITCH_INSTALLS_NOW_ONLY: &str = "切换通道的安装包只能立即安装";

/// 安装前的关卡，「立即安装」与「退出时安装」共用，按下载的用意分开：
///
/// - 普通更新包：两条路都放行，版本要严格新于正在运行的 `current`。
/// - 切换包：只走立即安装，版本要严格旧于 `current`，槽位里也不能有自动更新候选：已有比当前新的版本可装时，
///   再装旧版本没有意义。
///
/// 槽位里没有包、或过不了上面的条件时报 `update_not_ready`，不交给安装程序；挡下之后包照样留着。
///
/// 偏好、见过的版本与跟随规则已在下载前的重查里按同一个代号核过；改偏好会清掉槽位里的包、代号加一，下载开始之后
/// 才改的又落不进槽位，所以包还在就说明那些条件没变。关卡因此只读槽位，退出路径（同步、拿不到门面的锁）也能做。
fn installable<'s, U: ReleaseVersion>(
    slot: &'s UpdateSlot<U>,
    current: &Version,
    path: InstallPath,
) -> Result<&'s Downloaded<U>, CommandError> {
    let ready = slot.ready()?;
    let version = ready.update.release_version();
    let parsed = Version::parse(version).expect("槽位里包的版本由清单里解析出的 semver 转成");
    let refusal = match (ready.intent, path) {
        (UpdateIntent::Update, _) => (!compare_versions(&parsed, current).is_gt())
            .then(|| format!("已下载的更新包 {version} 不比正在运行的 {current} 新，无法安装")),
        (UpdateIntent::Switch, InstallPath::OnExit) => Some(SWITCH_INSTALLS_NOW_ONLY.to_owned()),
        (UpdateIntent::Switch, InstallPath::Now) => {
            if compare_versions(&parsed, current).is_lt() {
                slot.available.as_ref().map(|candidate| {
                    format!(
                        "已检查到可用更新 {}，不再切换到 {version}",
                        candidate.update.release_version()
                    )
                })
            } else {
                Some(format!(
                    "已下载的切换包 {version} 不比正在运行的 {current} 旧，无法切换"
                ))
            }
        }
    };
    let Some(message) = refusal else {
        return Ok(ready);
    };
    tracing::error!(
        version,
        channel = ready.channel.as_str(),
        intent = ?ready.intent,
        ?path,
        %current,
        reason = %message,
        "下好的包过不了安装前的关卡，不交给安装程序"
    );
    Err(CommandError::new(code::UPDATE_NOT_READY, message))
}

/// 槽位里的进度连同通道偏好拼成 `updater_info`。`stored` 是配置里存着的偏好（缺省或认不出时为 `None`），生效的
/// 偏好与关系由它和本包的通道定（[`effective_preference`]、[`channel_relation`]）；版本号认不出通道时三项都为
/// `null`。`dto_of` 把候选转成 [`UpdateDto`]，生产传 [`update_dto`]；抽出来是为了单测能用假的更新。
///
/// 关系为等待时另给立即切换的判定（[`judge_switch`]），其余关系为 `null`。`floors` 按本包的通道交出出厂底线，生产
/// 传 [`release_floors`]，只在等待时才调：别的关系用不到底线，本机构建也就不会为读不出底线记 error。`seen` 是偏好
/// 通道见过的版本，已重验过（[`switch_seen_version`]）。
fn info_of<'f, U: ReleaseVersion>(
    support: UpdaterSupport,
    slot: &UpdateSlot<U>,
    current: &Version,
    stored: Option<Channel>,
    floors: impl FnOnce(Channel) -> Result<&'f ReleaseFloors, &'f FloorsError>,
    seen: Option<&Version>,
    dto_of: impl Fn(&U, Channel) -> UpdateDto,
) -> UpdaterInfoDto {
    let (supported, unsupported_reason) = match support {
        UpdaterSupport::Supported => (true, None),
        UpdaterSupport::Unsupported(reason) => (false, Some(reason)),
    };
    let package_channel = Channel::of_version(current);
    let preference = package_channel.map(|package| effective_preference(stored, package));
    let relation = package_channel
        .zip(preference)
        .map(|(package, preference)| channel_relation(preference, package));
    let switch = match (package_channel, preference, relation) {
        (Some(package), Some(preference), Some(ChannelRelation::Waiting)) => {
            judge_switch(&SwitchFacts {
                current,
                package,
                preference,
                heads: slot.channel_heads(),
                auto_candidate: slot.available.is_some(),
                floors: floors(package),
                seen,
                refused: slot.refused(),
            })
        }
        _ => None,
    };
    let downloaded = slot.ready().ok();
    UpdaterInfoDto {
        current_version: current.to_string(),
        supported,
        unsupported_reason,
        package_channel,
        preference,
        relation,
        available: slot
            .available
            .as_ref()
            .map(|candidate| dto_of(&candidate.update, candidate.channel)),
        channel_heads: slot.channel_heads().to_vec(),
        refused: slot.refused().to_vec(),
        downloaded_version: slot.downloaded_version(),
        downloaded_channel: downloaded.map(|ready| ready.channel),
        downloaded_intent: downloaded.map(|ready| ready.intent),
        install_on_exit: slot.install_on_exit,
        switch,
    }
}

/// 拿槽位的锁。临界区里只有字段赋值与同步的安装调用，真中毒说明程序已处于未知状态，直接崩。
pub(crate) fn lock_slot<U>(slot: &Mutex<UpdateSlot<U>>) -> MutexGuard<'_, UpdateSlot<U>> {
    slot.lock().expect("更新状态的锁已中毒")
}

/// 槽位只说为什么拒绝，错误码与说法在这里定。
impl From<SlotError> for CommandError {
    fn from(err: SlotError) -> Self {
        match err {
            SlotError::Busy => {
                CommandError::new(code::UPDATE_BUSY, "已有更新包正在下载或安装，请等待完成")
            }
            SlotError::Superseded => CommandError::new(
                code::UPDATE_SUPERSEDED,
                "此期间更新通道已更改，本次结果已作废",
            ),
            SlotError::NoCandidate => {
                CommandError::new(code::UPDATE_NOT_AVAILABLE, "重新检查后已无可用更新")
            }
            SlotError::Outdated {
                downloading,
                latest,
            } => {
                let message = match latest {
                    Some(latest) => format!(
                        "下载期间检查到更高版本 {latest}，本次下载的 {downloading} 已作废，请重新下载"
                    ),
                    None => format!(
                        "下载期间再次检查时已无可用更新，本次下载的 {downloading} 已作废"
                    ),
                };
                CommandError::new(code::UPDATE_NOT_AVAILABLE, message)
            }
            SlotError::NotReady => CommandError::new(code::UPDATE_NOT_READY, "更新包尚未下载完成"),
        }
    }
}

/// 自更新状态。不支持时也能调，前端据 `supported` 决定是否显示更新入口。通道偏好读自配置（[`info_now`]）。
#[tauri::command]
pub async fn updater_info(
    app: AppHandle,
    facade: State<'_, Facade>,
    updater: State<'_, UpdaterState>,
) -> Result<UpdaterInfoDto, CommandError> {
    Ok(info_now(&facade, &updater, &app.package_info().version).await)
}

/// 上次拉起安装程序去更新到的那一版，安装程序却没有起来（多半被安全软件拦下了）时为它的版本号，否则为 `null`。
/// 启动时读一次更新记录得出（[`crate::update_attempt`]），整个会话不变。
#[tauri::command]
pub async fn update_installer_missed(
    missed: State<'_, crate::update_attempt::MissedInstall>,
) -> Result<Option<String>, CommandError> {
    Ok(missed.version().map(str::to_owned))
}

/// 设置更新通道偏好，返回设置之后的 `updater_info`。`channel` 不是 `dev`、`beta`、`stable` 之一时报
/// `invalid_argument`；不支持自更新报 `updater_unsupported`；有下载或安装正在进行报 `update_busy`。偏好照写进配置，
/// 生效值变了才清掉本次会话的更新进度（[`apply_update_channel`]）。
#[tauri::command]
pub async fn set_update_channel(
    channel: String,
    app: AppHandle,
    facade: State<'_, Facade>,
    updater: State<'_, UpdaterState>,
) -> Result<UpdaterInfoDto, CommandError> {
    let channel = channel_named(&channel)?;
    updater.require_supported()?;
    let current = &app.package_info().version;
    apply_update_channel(&facade, &updater.slot, current, channel).await?;
    Ok(info_now(&facade, &updater, current).await)
}

/// 前端传来的通道名认成 [`Channel`]：只认 `dev`、`beta`、`stable` 这三个小写名（[`Channel::from_name`]），别的报
/// `invalid_argument`。
fn channel_named(name: &str) -> Result<Channel, CommandError> {
    Channel::from_name(name).ok_or_else(|| {
        CommandError::invalid_argument(format!("更新通道「{name}」不是 dev、beta、stable 之一"))
    })
}

/// 把通道偏好写成 `channel`，`current` 是正在运行的版本，由它判出本包的通道（[`package_channel_of`]）。
///
/// 有下载或安装正在进行时报 `update_busy`、什么都不写：偏好一改，下到一半的包就得作废，交给安装程序的包则已经
/// 收不回来。先写配置，再看生效值（[`effective_preference`]）变没变：变了才清掉槽位里按旧偏好得来的进度、代号加一
/// （[`UpdateSlot::reset_for_new_preference`]），没变时只写盘，候选、下好的包与各通道的结果照旧。写不进配置时报错，
/// 槽位不动。
///
/// 从开始到清完槽位一直占着忙碌标记：只看一眼空不空闲的话，写配置要等的那段时间里「立即安装」能占到标记，赶在清
/// 槽位之前装上旧偏好下下好的包。这期间开始的下载、安装与退出时安装都按有下载或安装在进行处理。
async fn apply_update_channel<U: ReleaseVersion>(
    facade: &Facade,
    slot: &Mutex<UpdateSlot<U>>,
    current: &Version,
    channel: Channel,
) -> Result<(), CommandError> {
    let package = package_channel_of(current)?;
    let _busy = lock_slot(slot).try_begin_busy()?;
    let mut before = None;
    facade
        .update_if_changed(|petalfall| {
            before = Some(effective_preference(
                petalfall.update_channel_preference(),
                package,
            ));
            petalfall.set_update_channel_preference(channel)
        })
        .await?;
    let before = before.expect("update_if_changed 总会调用改动闭包");
    tracing::info!(
        before = before.as_str(),
        after = channel.as_str(),
        "设置了更新通道偏好"
    );
    if before != channel {
        lock_slot(slot).reset_for_new_preference();
    }
    Ok(())
}

/// 槽位里的进度连同配置里存着的偏好与见过的版本，拼成此刻的 `updater_info`。读锁里只读这两项的原样值，重验签名
/// 放到锁外做（[`switch_seen_version`]）。
pub(crate) async fn info_now(
    facade: &Facade,
    updater: &UpdaterState,
    current: &Version,
) -> UpdaterInfoDto {
    let (stored, entries) = {
        let petalfall = facade.read().await;
        (
            petalfall.update_channel_preference(),
            petalfall.seen_update_entries(),
        )
    };
    let seen = switch_seen_version(current, stored, &entries, channel_pubkey);
    updater.info(current, stored, seen.as_ref())
}

/// 立即切换的判定要比的见过的版本：偏好比本包的通道慢（等待）时，偏好通道那一项按检查时同样的规则用 `key_of`
/// 给的公钥重验（[`read_seen_entry`]），重验不过的记 error、当作没有记录，下次取到清单时覆盖。不在等待、没有记录、
/// 或本包的通道认不出时为 `None`。`key_of` 同 [`CheckPlan::new`]。
fn switch_seen_version(
    current: &Version,
    stored: Option<Channel>,
    entries: &SeenUpdateEntries,
    key_of: fn(Channel) -> &'static str,
) -> Option<Version> {
    let package = Channel::of_version(current)?;
    let preference = effective_preference(stored, package);
    if channel_relation(preference, package) != ChannelRelation::Waiting {
        return None;
    }
    let raw = entries.get(preference)?;
    match read_seen_entry(preference, raw, key_of(preference)) {
        Ok(head) => Some(head.version),
        Err(err) => {
            tracing::error!(
                channel = preference.as_str(),
                error = %err,
                "配置里偏好通道见过的更新版本作废，立即切换的判定当作没有记录"
            );
            None
        }
    }
}

/// 检查更新。按生效的通道偏好，同时问偏好通道与所有比它慢的通道（[`fetch_conclusion`]）；每个通道的端点见
/// [`channel_endpoints`]：开发版先问 [`DEV_ENDPOINT`] 再问 [`dev_endpoint`]，测试版只问 [`BETA_ENDPOINT`]，
/// 正式版只问 [`PRIMARY_ENDPOINT`]，前一个没给出可用的清单头就问下一个。各通道的结果记进槽位（`channel_heads`），
/// 验过的清单头记进见过的版本（[`conclude_fetched`]）。
///
/// 已是最新返回 `null`；偏好通道的端点都确认 404（还没有发布）不算失败，本次会话已知的候选照旧
/// （[`UpdateSlot::settle_check`]）。偏好通道取不到可信的清单报 `update_check_failed`，给出的清单头全都旧于本机
/// 记录报 `update_source_stale`，都不拿更慢通道的结果顶上；检查期间改了通道偏好报 `update_superseded`。
/// 不看 `check_updates` 设置：那一项只管启动时要不要自动查，由前端决定。
#[tauri::command]
pub async fn check_update(
    app: AppHandle,
    facade: State<'_, Facade>,
    updater: State<'_, UpdaterState>,
) -> Result<Option<UpdateDto>, CommandError> {
    updater.require_supported()?;
    // 先取号再读偏好：读完偏好之后才改的，号对不上，这次的结果落不进来。
    let ticket = updater.slot().generation();
    let plan = read_check_plan(&facade, &app.package_info().version, channel_pubkey).await?;
    let fetched = fetch_conclusion(&app, &plan).await?;
    let (heads, conclusion) =
        conclude_fetched(&facade, &updater.slot, &plan, ticket, fetched).await?;
    let dto = updater
        .slot()
        .settle_check(ticket, heads, conclusion)?
        .map(|candidate| update_dto(&candidate.update, candidate.channel));
    Ok(dto)
}

/// 一次取清单要用的本机状态，取清单之前从配置里读出。
pub(crate) struct CheckPlan {
    /// 正在运行的版本。
    pub(crate) current: Version,
    /// 本包的通道，由 `current` 判出。
    pub(crate) package: Channel,
    /// 配置里存着的偏好；缺省或认不出时为 `None`。
    pub(crate) stored: Option<Channel>,
    /// 生效的偏好。
    pub(crate) preference: Channel,
    /// 要问的各通道见过的最高版本，逐项重验过；作废的项不在这里。
    seen: HashMap<Channel, VerifiedHead>,
    /// 重验见过的版本用的公钥，落盘前在写锁里再比一次时（[`supersedes_stored`]）还要用。
    key_of: fn(Channel) -> &'static str,
    /// 再问状态码的请求走的代理，与插件检查清单走同一份（[`channel_builder`]）。[`CheckPlan::new`] 给直连，
    /// 生产经 [`CheckPlan::with_proxy`] 换成门面当前的设置。
    proxy: ProxySetting,
}

impl CheckPlan {
    /// 由正在运行的版本 `current`、存着的偏好 `stored` 与见过的版本的原始各项 `entries` 定下这次要问什么。
    /// `key_of` 给出重验见过的版本用的公钥，生产传钥表（[`channel_pubkey`]）。
    ///
    /// 见过的版本只重验要问的那几个通道（[`followed_channels`]）：某一项重验不过只废这一项、记 error，下次取到
    /// 这个通道的清单时覆盖；整张表不是对象时整张作废，同样记 error。本包的通道认不出时报 `updater_unsupported`
    /// （[`package_channel_of`]）。
    fn new(
        current: Version,
        stored: Option<Channel>,
        entries: &SeenUpdateEntries,
        key_of: fn(Channel) -> &'static str,
    ) -> Result<Self, CommandError> {
        let package = package_channel_of(&current)?;
        let preference = effective_preference(stored, package);
        if let Some(table) = entries.malformed_table() {
            tracing::error!(
                %table,
                "配置里见过的更新版本不是对象，整张当作没有记录，下次记录时换掉"
            );
        }
        let mut seen = HashMap::new();
        for &channel in followed_channels(preference) {
            let Some(raw) = entries.get(channel) else {
                continue;
            };
            match read_seen_entry(channel, raw, key_of(channel)) {
                Ok(head) => {
                    seen.insert(channel, head);
                }
                Err(err) => tracing::error!(
                    channel = channel.as_str(),
                    error = %err,
                    "配置里这个通道见过的更新版本作废，当作没有记录，下次取到清单时覆盖"
                ),
            }
        }
        Ok(Self {
            current,
            package,
            stored,
            preference,
            seen,
            key_of,
            proxy: ProxySetting::Direct,
        })
    }

    fn with_proxy(self, proxy: ProxySetting) -> Self {
        Self { proxy, ..self }
    }

    /// 通道 `channel` 见过的最高版本；没有有效记录时为 `None`。
    pub(crate) fn seen_version(&self, channel: Channel) -> Option<&Version> {
        self.seen.get(&channel).map(|head| &head.version)
    }
}

/// 读出这次检查要用的偏好与见过的版本。读锁里只克隆原始的项，重验签名放到锁外做。`key_of` 同 [`CheckPlan::new`]。
pub(crate) async fn read_check_plan(
    facade: &Facade,
    current: &Version,
    key_of: fn(Channel) -> &'static str,
) -> Result<CheckPlan, CommandError> {
    let (stored, entries) = {
        let petalfall = facade.read().await;
        (
            petalfall.update_channel_preference(),
            petalfall.seen_update_entries(),
        )
    };
    Ok(CheckPlan::new(current.clone(), stored, &entries, key_of)?
        .with_proxy(facade.proxy_setting()))
}

/// 本包的通道。认不出时报 `updater_unsupported`：[`detect_support`] 已把这种版本判为不支持、各命令先过
/// `require_supported`，走到这里说明两处判定对不上了，宁可报错也不拿哪个通道的端点顶上。
pub(crate) fn package_channel_of(current: &Version) -> Result<Channel, CommandError> {
    Channel::of_version(current).ok_or_else(|| UnsupportedReason::UnknownChannel.error())
}

/// 按偏好问一次清单：偏好通道与所有更慢的通道同时问，通道内按先后逐个问（[`fetch_channels`]）。要问的通道与
/// 端点只经 [`endpoint_groups`] 按 [`followed_channels`] 取得，每组带着它所问通道的公钥。检查和下载前的重查共用。
///
/// 每个端点各建一个只问它的检查器（[`check_checker`]），不把端点一次性交给插件：插件遇到 2xx 而正文读不出
/// （不是 JSON、读到一半断开或撞上总时限）、或清单里没有本平台的条目时直接返回，不再问下一个端点；非 2xx 时只记一行
/// 不带地址与状态码的日志、不记成错误。一起交给插件的话，香港机的清单一坏，GitHub 上字节相同的那份就问不到，
/// 香港机回的状态码也进不了 detail。
pub(crate) async fn fetch_conclusion(
    app: &AppHandle,
    plan: &CheckPlan,
) -> Result<Vec<ChannelFetch<Update>>, CommandError> {
    let groups = endpoint_groups(plan.preference, channel_endpoints);
    fetch_channels(&groups, plan, |channel, endpoint| {
        ask_endpoint(app, channel, endpoint)
    })
    .await
}

/// 比较器记下的清单头，每个检查器一份。
pub(crate) type ReleaseRecord = Arc<Mutex<Option<RemoteRelease>>>;

/// 用 [`check_checker`] 问通道 `channel` 的端点 `endpoint`，连同比较器记下的清单头一起认成 [`EndpointAnswer`]。
async fn ask_endpoint(app: &AppHandle, channel: Channel, endpoint: &str) -> EndpointAnswer<Update> {
    let record = ReleaseRecord::default();
    let checked = match check_checker(app, channel, endpoint, Arc::clone(&record)) {
        Ok(checker) => checker.check().await,
        Err(err) => Err(err),
    };
    let recorded = record.lock().expect("记清单头的锁已中毒").take();
    endpoint_answer(checked, recorded)
}

/// 把插件对一个端点的检查结果 `checked` 与比较器记下的清单头 `recorded` 认成 [`EndpointAnswer`]。
fn endpoint_answer(
    checked: tauri_plugin_updater::Result<Option<Update>>,
    recorded: Option<RemoteRelease>,
) -> EndpointAnswer<Update> {
    match (checked, recorded) {
        (Ok(Some(update)), _) => EndpointAnswer::Head(ManifestHead {
            version: Version::parse(&update.version)
                .expect("插件交回的版本由清单里解析出的 semver 转成"),
            signature: update.signature.clone(),
            date: update_millis(&update),
            notes: update.body.clone(),
            update: Some(update),
        }),
        // 比较器判为不新于当前，插件不造更新，清单头只能从记下的那份里取。
        (Ok(None), Some(release)) => match manifest_signature(&release) {
            Ok(signature) => EndpointAnswer::Head(ManifestHead {
                date: release
                    .pub_date
                    .map(|date| unix_millis(date.unix_timestamp(), date.millisecond())),
                notes: release.notes.clone(),
                version: release.version,
                signature,
                update: None,
            }),
            Err(err) => EndpointAnswer::Failed(err),
        },
        // 端点回了 204：插件不读正文，也不调比较器。
        (Ok(None), None) => EndpointAnswer::NoContent,
        (Err(tauri_plugin_updater::Error::ReleaseNotFound), _) => EndpointAnswer::Unsuccessful,
        // 比较器记下了也作废：例如清单里没有本平台的条目时，插件在比较之后才报错。
        (Err(err), _) => EndpointAnswer::Failed(err),
    }
}

/// 清单头 `release` 里本平台条目的签名串。插件只在造出更新时交回签名串，比较器判为不新于当前时只能照插件挑条目的
/// 顺序自己找：先 `<系统>-<架构>-<安装类型>`，再 `<系统>-<架构>`。插件在比较之后也按这个顺序找过，找不到时它已经
/// 报了错，走不到这里；这里找不到说明两边的顺序错开了，照插件的错误报成这个端点失败。
fn manifest_signature(release: &RemoteRelease) -> tauri_plugin_updater::Result<String> {
    let base = tauri_plugin_updater::target().ok_or(tauri_plugin_updater::Error::UnsupportedOs)?;
    let mut targets = Vec::with_capacity(2);
    if let Some(installer) = installer_name(tauri::utils::platform::bundle_type()) {
        targets.push(format!("{base}-{installer}"));
    }
    targets.push(base);
    let found = targets
        .iter()
        .find_map(|target| release.signature(target).ok().cloned());
    match found {
        Some(signature) => Ok(signature),
        None => Err(tauri_plugin_updater::Error::TargetsNotFound(targets)),
    }
}

/// 插件给安装类型起的名字，照插件自己的对照表：dmg 与 pacman 没有名字，只按 `<系统>-<架构>` 找。
fn installer_name(bundle: Option<tauri::utils::config::BundleType>) -> Option<&'static str> {
    use tauri::utils::config::BundleType;
    match bundle? {
        BundleType::Deb => Some("deb"),
        BundleType::Rpm => Some("rpm"),
        BundleType::AppImage => Some("appimage"),
        BundleType::Msi => Some("msi"),
        BundleType::Nsis => Some("nsis"),
        BundleType::App => Some("app"),
        BundleType::Dmg | BundleType::Pacman => None,
    }
}

/// 只问通道 `channel` 的 `endpoint` 这一个端点的检查器构建器，这个 crate 构造检查器只从这里起步。
///
/// 显式用钥表里这个通道的公钥（[`channel_pubkey`]）：插件把它存进检查器的上下文，随 `Update` 带到下载后验签，
/// 不调的话沿用插件配置里注入的那一把，那一把只属于本包的通道。换源下载只改地址，不换钥。
pub(crate) fn channel_builder(
    app: &AppHandle,
    channel: Channel,
    endpoint: &str,
) -> tauri_plugin_updater::Result<UpdaterBuilder> {
    let http = petalfall_base::http::HttpConfig::default();
    let (connect, read) = (http.connect_timeout, http.read_timeout);
    let proxy = app.state::<Facade>().proxy_setting();
    Ok(app
        .updater_builder()
        .pubkey(channel_pubkey(channel))
        // 插件把这个回调放进上下文、随检查结果带进 Update，下载更新包也用它建客户端。插件自己的客户端一个超时
        // 都不设，终点不再送数据时下载会一直挂着；这里只补连接与读取超时，不设总时限：慢网下二十多兆的包要
        // 下好几分钟，总时限会把正常下载掐断。检查的总时限另由 CHECK_TIMEOUT 设。代理跟门面当前的设置走。
        .configure_client(move |client| plugin_client(client, connect, read, &proxy))
        // 同样随检查结果带进 Update，「立即安装」与「退出时安装」装的都是它。
        .on_before_exit(before_installer_launch(app.clone()))
        .endpoints(endpoint_urls(&[endpoint.to_owned()]))?
        .timeout(CHECK_TIMEOUT))
}

/// 插件拉起安装程序之前调的钩子，替掉插件自带的那个（只调 tauri 的 `cleanup_before_exit`），所以这里照样调它。
/// 插件 2.12.0 在 Windows 上安装时先把包解到临时目录，解成了才调钩子，随后 `ShellExecuteW` 拉起安装程序、
/// `std::process::exit(0)`；解包失败时不调钩子，直接返回错误。拉起之后插件不再回调，这里是离真要退出最近的一处。
///
/// 在这里放走等这个进程退出的后来者（见 `single_instance.rs`）：不放走的话，它们会赶在安装程序之前接手，安装
/// 程序替换文件时就挡在那里，安装完由安装程序重新打开落樱。不在调安装之前放：解包失败、过不了安装前的关卡时
/// 「退出时安装」不拉起安装程序，进程照常退出，后来者要照常接手，否则那次重开落樱什么都打不开。`ShellExecuteW`
/// 本身失败时后来者已经被放走，两步之间插件没有回调，补不上。「立即安装」也经过这里，那时窗口还在，后来者本来
/// 就由监听线程应答。放走排在 `cleanup_before_exit` 之前：tauri 要求它之后不再用 tauri 的接口，取 state 也算。
fn before_installer_launch(app: AppHandle) -> impl Fn() + Send + Sync + 'static {
    move || {
        #[cfg(windows)]
        if let Some(answer) = app.try_state::<crate::single_instance::Answer>() {
            answer.release_waiting();
        }
        app.cleanup_before_exit();
    }
}

/// 自动检查与下载前重查用的检查器：只为严格新于当前版本的清单造出更新，比较之前把清单头记进 `record`
/// （[`strictly_newer`]）。requireSignedVersion 由插件配置带上。
fn check_checker(
    app: &AppHandle,
    channel: Channel,
    endpoint: &str,
    record: ReleaseRecord,
) -> tauri_plugin_updater::Result<Updater> {
    channel_builder(app, channel, endpoint)?
        .version_comparator(strictly_newer(record))
        .build()
}

/// 自动检查的比较器：清单给的版本严格新于正在运行的版本才造出更新，按 semver 优先级比，与挑候选时判「比当前新」
/// 用的是同一个比较（[`compare_versions`]），只差构建元数据的两个版本算同一版。插件只为比较器判真的版本造出
/// 更新，自动更新这条路因此碰不到比当前旧的版本。
///
/// 判之前把插件交来的清单头存进 `record`：不比当前新的清单头插件不交回来，见过的版本与各通道的结果却都要用它。
fn strictly_newer(record: ReleaseRecord) -> impl Fn(Version, RemoteRelease) -> bool + Send + Sync {
    move |current, release| {
        let newer = compare_versions(&release.version, &current).is_gt();
        *record.lock().expect("记清单头的锁已中毒") = Some(release);
        newer
    }
}

/// 插件 `configure_client` 回调收发的 reqwest 构建器。这一层不直接依赖 reqwest，从插件公开的回调类型里取出
/// 参数类型：版本永远是插件实际用的那一份，不会和插件错位。
type ClientBuilder =
    <<tauri_plugin_updater::OnBeforeRequest as std::ops::Deref>::Target as CallbackArg>::Arg;

/// 取出 `Fn(A) -> A` 回调的参数类型 `A`，只为 [`ClientBuilder`]。
trait CallbackArg {
    type Arg;
}

impl<A> CallbackArg for dyn Fn(A) -> A + Send + Sync {
    type Arg = A;
}

/// 给插件建的客户端套上连接与读取超时。读取超时在正文阶段是两次读到数据之间的最长静默，不限总时长；
/// 在响应头阶段（含跳转）同一个值却是从发请求起算、中途不重置的总期限，建连、TLS、跳转和等首字节都算在里面。
/// 时长由调用方给：线上用共享客户端的默认值，单测用短的读取超时验证卡住的下载会失败。
fn with_transfer_timeouts(
    client: ClientBuilder,
    connect: Duration,
    read: Duration,
) -> ClientBuilder {
    client.connect_timeout(connect).read_timeout(read)
}

/// 插件检查清单与下载更新包共用的客户端：传输超时见 [`with_transfer_timeouts`]，代理与共享客户端同一份，另外只走 https。插件的客户端
/// 沿用 reqwest 默认的跳转策略，清单端点或白名单下载源回一个指向 http 的跳转，后面的请求就成了明文：链路上的人
/// 看得到在下哪个版本，能替换包的字节，清单端点被跳过去时还能直接改写清单。`https_only` 让请求地址和跟的每一跳
/// 都必须是 https，不是的报错。不放进 [`with_transfer_timeouts`]：卡住下载的那条单测要连本地的 http 服务。
fn plugin_client(
    client: ClientBuilder,
    connect: Duration,
    read: Duration,
    proxy: &ProxySetting,
) -> ClientBuilder {
    petalfall_base::proxy::apply(with_transfer_timeouts(client, connect, read), proxy)
        .https_only(true)
}

/// 一个端点问下来、核验清单头之前的样子。
enum EndpointAnswer<U> {
    /// 给出了清单头。
    Head(ManifestHead<U>),
    /// 回了 204，没给出清单。
    NoContent,
    /// 回了非 2xx。插件只报 `ReleaseNotFound`，不报状态码，要再问一次才知道是不是 404（[`fetch_channel`]）。
    Unsuccessful,
    /// 其余失败：连不上、超时、正文读不出或不成形、没有本平台的条目、检查器建不起来。
    Failed(tauri_plugin_updater::Error),
}

/// 端点给出的清单头。
struct ManifestHead<U> {
    version: Version,
    /// 清单里本平台条目原样的签名串。
    signature: String,
    /// 清单里的发布时间，Unix 毫秒；清单不签名，只作显示。
    date: Option<i64>,
    /// 清单里的更新说明，不论比当前新旧都带着；清单不签名，只作显示。
    notes: Option<String>,
    /// 插件造出的更新：只有严格新于当前版本时才有（[`strictly_newer`]）。
    update: Option<U>,
}

/// 同时问 `groups` 里的各通道（[`fetch_channel`]），按 `groups` 的先后交回各通道的结果。`ask(c, e)` 问通道 c 的
/// 端点 e，生产里是 [`ask_endpoint`]。
async fn fetch_channels<'g, U, Fut>(
    groups: &'g [ChannelEndpoints],
    plan: &CheckPlan,
    ask: impl Fn(Channel, &'g str) -> Fut,
) -> Result<Vec<ChannelFetch<U>>, CommandError>
where
    Fut: Future<Output = EndpointAnswer<U>>,
{
    let app_version = plan.current.to_string();
    let channels = groups
        .iter()
        .map(|group| {
            fetch_channel(
                group,
                plan.seen_version(group.channel),
                &app_version,
                &plan.proxy,
                &ask,
            )
        })
        .collect();
    all_of(channels).await.into_iter().collect()
}

/// 同时跑 `steps`，全部结束后按原来的先后交回结果。几个通道的清单同时问：慢的那条不拖着别的，整次检查的时长取最慢
/// 的那条而不是相加。都在当前任务里轮询、不另开任务，取消时丢掉这个 future，各通道的请求随之一起丢下。
async fn all_of<F: Future>(steps: Vec<F>) -> Vec<F::Output> {
    let mut steps: Vec<_> = steps.into_iter().map(Box::pin).collect();
    let mut outputs: Vec<Option<F::Output>> =
        std::iter::repeat_with(|| None).take(steps.len()).collect();
    std::future::poll_fn(|cx| {
        let mut pending = false;
        for (step, output) in steps.iter_mut().zip(outputs.iter_mut()) {
            if output.is_some() {
                continue;
            }
            match step.as_mut().poll(cx) {
                Poll::Ready(value) => *output = Some(value),
                Poll::Pending => pending = true,
            }
        }
        if pending {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    })
    .await;
    outputs
        .into_iter()
        .map(|output| output.expect("全部结束之后每一步都有结果"))
        .collect()
}

/// 按先后逐个问一个通道的端点，问到第一个签名与形状都验过（[`verify_head`]，用这一组的公钥）、又不旧于本机记录
/// `seen` 的清单头为止（[`head_outcome`]）。清单头没通过核验（清单异常）、旧于本机记录、回了 204 或别的失败，都记下
/// 原因、接着问下一个。一个可用的清单头都没问到时，回了非 2xx 的端点逐个再 GET 一次问出状态码：插件把 503、403
/// 这类服务器故障也报成 `ReleaseNotFound`，不再问一次的话，服务器出故障时界面会显示还没有发布。各端点的结果合成
/// 这个通道的结果见 [`channel_outcome`]：都答 404 才算还没有发布。
async fn fetch_channel<'g, U, Fut>(
    group: &'g ChannelEndpoints,
    seen: Option<&Version>,
    app_version: &str,
    proxy: &ProxySetting,
    ask: &impl Fn(Channel, &'g str) -> Fut,
) -> Result<ChannelFetch<U>, CommandError>
where
    Fut: Future<Output = EndpointAnswer<U>>,
{
    let channel = group.channel;
    let mut asked = Vec::with_capacity(group.endpoints.len());
    let mut found = None;
    let mut stale_shown = None;
    for endpoint in &group.endpoints {
        let head = match ask(channel, endpoint).await {
            EndpointAnswer::Head(head) => head,
            EndpointAnswer::NoContent => {
                tracing::warn!(
                    endpoint,
                    channel = channel.as_str(),
                    "清单端点回了 204，没给出清单"
                );
                asked.push(Asked::Failed(EndpointFailure::status(
                    endpoint,
                    NO_CONTENT_STATUS,
                )));
                continue;
            }
            EndpointAnswer::Unsuccessful => {
                // 这时还分不清是 404 还是服务器故障，日志放到下面：问出了状态码的按它定级，没再问的记 warn。
                asked.push(Asked::Unsuccessful);
                continue;
            }
            EndpointAnswer::Failed(err) => {
                tracing::warn!(endpoint, channel = channel.as_str(), error = %err, "清单端点没有给出清单");
                asked.push(Asked::Failed(EndpointFailure::plugin(endpoint, &err)));
                continue;
            }
        };
        let verified = match verify_head(channel, &head.version, &head.signature, group.pubkey) {
            Ok(verified) => verified,
            Err(err) => {
                tracing::error!(
                    endpoint,
                    channel = channel.as_str(),
                    version = %head.version,
                    error = %err,
                    "清单头没通过核验，按清单异常处理，问下一个端点"
                );
                asked.push(Asked::Failed(EndpointFailure::rejected(
                    endpoint,
                    format!("清单头未通过核验：{err}"),
                )));
                continue;
            }
        };
        match head_outcome(head.version.clone(), seen) {
            EndpointOutcome::Verified(version) => {
                tracing::info!(
                    endpoint,
                    channel = channel.as_str(),
                    %version,
                    newer = head.update.is_some(),
                    "取到验过的清单头"
                );
                found = Some(FoundHead {
                    head: verified,
                    date: head.date,
                    notes: head.notes,
                    update: head.update,
                });
                asked.push(Asked::Verified(version));
                break;
            }
            EndpointOutcome::Stale(version) => {
                tracing::warn!(
                    endpoint,
                    channel = channel.as_str(),
                    %version,
                    seen = ?seen.map(Version::to_string),
                    "清单给出的版本旧于本机记下的这个通道见过的最高版本，问下一个端点"
                );
                stale_shown.get_or_insert((version.clone(), head.date));
                asked.push(Asked::Stale(version));
            }
            EndpointOutcome::Missing | EndpointOutcome::Failed => {
                unreachable!("head_outcome 只判可用或旧于本机记录")
            }
        }
    }

    // 有端点给出了可用的清单头，这个通道已有结论，前面回了非 2xx 的端点不必再问状态码。再问时跳转只跟到 https：
    // 源站这时跳到 http 的话，中间人能在明文那一跳答 404，把检查失败说成还没有发布。
    let probe = (found.is_none() && asked.iter().any(|one| matches!(one, Asked::Unsuccessful)))
        .then(|| {
            petalfall_base::http::build_https_redirect_client_with(
                &petalfall_base::http::HttpConfig {
                    proxy: proxy.clone(),
                    ..petalfall_base::http::HttpConfig::for_app_version(app_version)
                },
            )
        })
        .transpose()?;
    let mut outcomes = Vec::with_capacity(asked.len());
    let mut failures = Vec::new();
    for (endpoint, one) in group.endpoints.iter().zip(asked) {
        let (outcome, failure) = match one {
            Asked::Verified(version) => (EndpointOutcome::Verified(version), None),
            Asked::Stale(version) => {
                let seen = seen.expect("旧于本机记录的清单头必然有记录可比");
                let failure = EndpointFailure::rejected(
                    endpoint,
                    format!("清单中的版本 {version} 旧于此电脑已记录的 {seen}"),
                );
                (EndpointOutcome::Stale(version), Some(failure))
            }
            Asked::Failed(failure) => (EndpointOutcome::Failed, Some(failure)),
            Asked::Unsuccessful => match &probe {
                None => {
                    tracing::warn!(
                        endpoint,
                        channel = channel.as_str(),
                        "清单端点回了非 2xx，另一个端点已给出清单，没再问状态码"
                    );
                    (EndpointOutcome::Failed, None)
                }
                Some(client) => {
                    let probed = client
                        .get(endpoint)
                        .header("accept", "application/json")
                        .timeout(CHECK_TIMEOUT)
                        .send()
                        .await;
                    // 再问一次也连不上时，记成网络层失败。
                    let failure = match probed {
                        Ok(response) => {
                            EndpointFailure::status(endpoint, response.status().as_u16())
                        }
                        Err(err) => EndpointFailure::plugin(
                            endpoint,
                            &tauri_plugin_updater::Error::Reqwest(err),
                        ),
                    };
                    let outcome = match failure.status {
                        // 通道还没有发布时每次检查都会走到这里（正式版发出之前问 stable 就是），记 warn 会每次都刷。
                        Some(MANIFEST_MISSING_STATUS) => {
                            tracing::info!(
                                endpoint,
                                channel = channel.as_str(),
                                "清单端点回了 404"
                            );
                            EndpointOutcome::Missing
                        }
                        Some(status) => {
                            tracing::warn!(
                                endpoint,
                                channel = channel.as_str(),
                                status,
                                "清单端点回了非 2xx"
                            );
                            EndpointOutcome::Failed
                        }
                        None => {
                            tracing::warn!(
                                endpoint,
                                channel = channel.as_str(),
                                error = %failure.message,
                                "清单端点回了非 2xx，再问状态码时没问到"
                            );
                            EndpointOutcome::Failed
                        }
                    };
                    (outcome, Some(failure))
                }
            },
        };
        outcomes.push(outcome);
        failures.extend(failure);
    }
    let outcome = channel_outcome(outcomes);
    if outcome == ChannelOutcome::NotPublished {
        // 界面上不算失败，日志要留痕；还没有发布是常态，记 info 不记 warn。
        tracing::info!(
            channel = channel.as_str(),
            endpoints = ?group.endpoints,
            "更新源上没有这个通道的清单（404），按还没有发布处理"
        );
    }
    if found.is_some() {
        failures.clear();
    }
    Ok(ChannelFetch {
        channel,
        endpoints: group.endpoints.clone(),
        outcome,
        found,
        stale_shown,
        failures,
    })
}

/// 一个端点问到哪一步。
enum Asked {
    /// 给出了可用的清单头。
    Verified(Version),
    /// 给出了验过的清单头，但旧于本机记录。
    Stale(Version),
    /// 回了非 2xx，状态码还没问。
    Unsuccessful,
    Failed(EndpointFailure),
}

/// 给出可用清单头的那个端点交回的东西。
pub(crate) struct FoundHead<U> {
    pub(crate) head: VerifiedHead,
    pub(crate) date: Option<i64>,
    /// 清单里的更新说明，见 [`ManifestHead::notes`]。
    pub(crate) notes: Option<String>,
    /// 插件造出的更新，见 [`ManifestHead::update`]。
    pub(crate) update: Option<U>,
}

/// 一个通道这次问下来的结果。
pub(crate) struct ChannelFetch<U> {
    pub(crate) channel: Channel,
    /// 这个通道的端点，按问的先后。
    endpoints: Vec<String>,
    outcome: ChannelOutcome,
    /// 给出可用清单头的端点交回的东西；没有端点给出时为 `None`。
    pub(crate) found: Option<FoundHead<U>>,
    /// 没取到可用清单头时界面显示的那一份：第一个旧于本机记录的清单头与它的发布时间。
    stale_shown: Option<(Version, Option<i64>)>,
    /// 各端点为什么没给出可用的清单头，按问的先后；偏好通道整次失败时进 detail。有端点给出可用清单头时为空。
    failures: Vec<EndpointFailure>,
}

impl<U> ChannelFetch<U> {
    /// 记进槽位、供界面显示的这个通道的结果。`version` 是验过的清单头，比当前版本新旧都有可能：取到可用的就是它，
    /// 否则是第一个旧于本机记录的那一份；一个验过的都没有时为 `null`。
    fn head_dto(&self) -> ChannelHeadDto {
        let shown = match &self.found {
            Some(found) => Some((&found.head.version, found.date)),
            None => self
                .stale_shown
                .as_ref()
                .map(|(version, date)| (version, *date)),
        };
        ChannelHeadDto {
            channel: self.channel,
            state: self.outcome.head_state(),
            version: shown.map(|(version, _)| version.to_string()),
            date: shown.and_then(|(_, date)| date),
        }
    }

    /// 偏好通道没取到可用的清单头、整次检查失败时报的错：给出的清单头全都旧于本机记录 `seen` 时报
    /// `update_source_stale`，其余报 `update_check_failed`。
    fn into_failure(self, seen: Option<&Version>) -> CommandError {
        match self.outcome {
            ChannelOutcome::Stale { offered } => source_stale(
                self.channel,
                &self.endpoints,
                &offered,
                seen.expect("旧于本机记录必然有记录可比"),
            ),
            ChannelOutcome::Failed => {
                endpoints_failed(self.channel, &self.endpoints, self.failures)
            }
            ChannelOutcome::Published { .. } | ChannelOutcome::NotPublished => {
                unreachable!("通道有清单或还没有发布都不算整次失败")
            }
        }
    }
}

/// 一个清单端点没给出清单的结果，按问的先后进 detail.attempts。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct EndpointFailure {
    endpoint: String,
    /// 回了非 2xx 时，再 GET 一次得到的状态码。
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<u16>,
    /// 败在网络层时的种类，取值与 detail.network 相同。
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "network_code"
    )]
    network: Option<NetworkFailure>,
    message: String,
    /// 错误 source 链上的各层原文，没有就不写这个键。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    causes: Vec<String>,
}

fn network_code<S: Serializer>(
    network: &Option<NetworkFailure>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    network.map(NetworkFailure::code).serialize(serializer)
}

impl EndpointFailure {
    fn plugin(endpoint: &str, err: &tauri_plugin_updater::Error) -> Self {
        EndpointFailure {
            endpoint: endpoint.to_owned(),
            status: None,
            network: plugin_network_failure(err),
            message: err.to_string(),
            causes: source_chain(err),
        }
    }

    fn status(endpoint: &str, status: u16) -> Self {
        let message = if status == MANIFEST_MISSING_STATUS {
            "更新服务器上未找到此清单"
        } else {
            "更新服务器返回了异常状态"
        };
        EndpointFailure {
            endpoint: endpoint.to_owned(),
            status: Some(status),
            network: None,
            message: message.to_owned(),
            causes: Vec::new(),
        }
    }

    /// 端点给出了清单头却不能用：没通过核验，或旧于本机记录。`message` 写明是哪一种。
    fn rejected(endpoint: &str, message: String) -> Self {
        EndpointFailure {
            endpoint: endpoint.to_owned(),
            status: None,
            network: None,
            message,
            causes: Vec::new(),
        }
    }

    /// 多个端点时 message 里的一行。状态码写法与前端给单个端点的 detail.status 补上的一样。
    fn line(&self) -> String {
        match self.status {
            Some(status) => format!("{}：{}（{status}）", self.endpoint, self.message),
            None => format!("{}：{}", self.endpoint, self.message),
        }
    }
}

/// 偏好通道 `channel` 的端点都没给出可用的清单头、又不全是 404 时的检查失败，`detail.channel` 是这个通道。
/// 只问了一个端点时：message 是那个端点的原文，状态码在 detail.status，原因链在 detail.causes；多个端点时 message
/// 逐行写成「端点：原文」，状态码与原因链各自留在 detail.attempts 里，顶层不放 status：前端会把它补在整段 message
/// 的末尾，分不清是哪个端点的。全都败在网络层时标 detail.network，规则同下载源的汇总：全是超时为 timeout，
/// 混着连不上为 connect。
fn endpoints_failed(
    channel: Channel,
    endpoints: &[String],
    failures: Vec<EndpointFailure>,
) -> CommandError {
    let message = match failures.as_slice() {
        [only] => only.message.clone(),
        many => many
            .iter()
            .map(EndpointFailure::line)
            .collect::<Vec<_>>()
            .join("\n"),
    };
    let mut detail = Map::new();
    detail.insert("channel".to_owned(), json!(channel));
    detail.insert("endpoints".to_owned(), json!(endpoints));
    if let Some(network) = network_layer(&failures) {
        detail.insert("network".to_owned(), json!(network.code()));
    }
    if let [only] = failures.as_slice() {
        if let Some(status) = only.status {
            detail.insert("status".to_owned(), json!(status));
        }
        if !only.causes.is_empty() {
            detail.insert("causes".to_owned(), json!(only.causes));
        }
    }
    tracing::warn!(
        code = code::UPDATE_CHECK_FAILED,
        channel = channel.as_str(),
        %message,
        attempts = ?failures,
        "偏好通道没有一个清单端点给出可用的清单，检查更新失败"
    );
    detail.insert("attempts".to_owned(), json!(failures));
    CommandError {
        code: code::UPDATE_CHECK_FAILED,
        message,
        detail: Some(Value::Object(detail)),
    }
}

/// 全部端点都败在网络层时是哪一种。
fn network_layer(failures: &[EndpointFailure]) -> Option<NetworkFailure> {
    let kinds = failures
        .iter()
        .map(|failure| failure.network)
        .collect::<Option<Vec<_>>>()?;
    Some(
        if kinds.iter().all(|kind| *kind == NetworkFailure::Timeout) {
            NetworkFailure::Timeout
        } else {
            NetworkFailure::Connect
        },
    )
}

/// 偏好通道 `channel` 的每个端点都给出了验过的清单头、却全都旧于本机记下的 `seen` 时的整次失败：多半是更新源在
/// 回放旧清单，或者还没跟上。`detail` 是 `{channel, offered: [{endpoint, version}], seen}`，`offered` 按端点先后，
/// 与 `endpoints` 一一对应。
fn source_stale(
    channel: Channel,
    endpoints: &[String],
    offered: &[Version],
    seen: &Version,
) -> CommandError {
    let offered: Vec<Value> = endpoints
        .iter()
        .zip(offered)
        .map(|(endpoint, version)| json!({ "endpoint": endpoint, "version": version.to_string() }))
        .collect();
    let message = format!(
        "{} 通道的更新源返回的版本均旧于此电脑已记录的 {seen}，更新源尚未同步",
        channel.as_str()
    );
    tracing::warn!(
        code = code::UPDATE_SOURCE_STALE,
        %message,
        ?offered,
        "偏好通道的清单都旧于本机记录，检查更新失败"
    );
    CommandError::new(code::UPDATE_SOURCE_STALE, message).with_detail(json!({
        "channel": channel,
        "offered": offered,
        "seen": seen.to_string(),
    }))
}

/// 把一次取清单的结果落成结论，检查和下载前的重查共用。交回各通道的结果与给槽位的结论，由调用方落进槽位。
///
/// - 各通道的结果按 [`conclude`] 合成，挑候选时排除本次会话被拒的版本。
/// - 验过、又高于本机记录的清单头并进见过的版本（[`newly_seen`]）；挑中别的通道的候选、偏好又是缺省时，同一次把
///   偏好写成本包的通道（[`must_save_preference`]），两者合成一次落盘（[`save_check_record`]）。偏好写不进去时，
///   跨通道的候选逐个记入被拒的版本（`preference_unsaved`）再挑，直到挑出本包通道的候选或没有候选；见过的版本
///   写不进去只记 error，这次照样用内存里验过的清单头判定。
/// - `ticket` 是取清单之前取的号。号变了说明这期间改了偏好：不写偏好、不落槽位，报 `update_superseded`；见过的
///   版本照样记，验过的清单头与偏好无关。
/// - 偏好通道整次失败（清单取不到或异常、清单头全都旧于本机记录）时只把各通道的结果记进槽位，候选与下好的包
///   不动，报错，不拿更慢通道的结果顶上。
pub(crate) async fn conclude_fetched<U: ReleaseVersion>(
    facade: &Facade,
    slot: &Mutex<UpdateSlot<U>>,
    plan: &CheckPlan,
    ticket: Generation,
    fetched: Vec<ChannelFetch<U>>,
) -> Result<(Vec<ChannelHeadDto>, CheckConclusion<U>), CommandError> {
    let heads: Vec<ChannelHeadDto> = fetched.iter().map(ChannelFetch::head_dto).collect();
    let reports: Vec<ChannelReport> = fetched
        .iter()
        .map(|fetch| ChannelReport {
            channel: fetch.channel,
            seen: plan.seen_version(fetch.channel).cloned(),
            outcome: fetch.outcome.clone(),
        })
        .collect();
    let (mut refused, current_ticket) = {
        let slot = lock_slot(slot);
        let refused: Vec<(Channel, Version)> = slot
            .refused()
            .iter()
            .map(|entry| {
                let version = Version::parse(&entry.version)
                    .expect("被拒的版本记的是候选的版本原文，由 semver 版本转成");
                (entry.channel, version)
            })
            .collect();
        (refused, slot.generation() == ticket)
    };
    let mut conclusion = conclude(
        &plan.current,
        plan.package,
        plan.preference,
        &reports,
        &refused,
    );

    let lazy_preference = match &conclusion {
        Conclusion::Available(candidate)
            if current_ticket
                && must_save_preference(candidate.channel, plan.package, plan.stored) =>
        {
            Some(plan.package)
        }
        _ => None,
    };
    let record = UpdateCheckRecord {
        lazy_preference,
        seen: fetched
            .iter()
            .filter_map(|fetch| newly_seen(fetch, plan))
            .collect(),
    };
    if save_check_record(facade, &record, plan.key_of).await {
        while let Conclusion::Available(candidate) = &conclusion {
            if candidate.channel == plan.package {
                break;
            }
            let (channel, version) = (candidate.channel, candidate.version.clone());
            tracing::warn!(
                channel = channel.as_str(),
                %version,
                "跟随别的通道之前没能写下偏好，本次会话不再把这一版当作候选"
            );
            lock_slot(slot).refuse_update(
                ticket,
                version.to_string(),
                channel,
                RefusalReason::PreferenceUnsaved,
            )?;
            refused.push((channel, version));
            conclusion = conclude(
                &plan.current,
                plan.package,
                plan.preference,
                &reports,
                &refused,
            );
        }
    }

    let mut fetched = fetched.into_iter();
    let failed = match conclusion {
        Conclusion::CheckFailed | Conclusion::SourceStale => {
            let preferred = fetched.next().expect("要问的通道至少有偏好通道自己");
            preferred.into_failure(plan.seen_version(plan.preference))
        }
        Conclusion::Available(candidate) => {
            let update = fetched
                .find(|fetch| fetch.channel == candidate.channel)
                .and_then(|fetch| fetch.found)
                .and_then(|found| found.update)
                .expect("候选严格新于当前版本，检查器的比较器同样判它为新，插件已为它造出更新");
            return Ok((
                heads,
                CheckConclusion::Found(Candidate {
                    update,
                    channel: candidate.channel,
                }),
            ));
        }
        Conclusion::UpToDate => return Ok((heads, CheckConclusion::UpToDate)),
        Conclusion::NotPublished => return Ok((heads, CheckConclusion::NotPublished)),
    };
    lock_slot(slot).settle_failed_check(ticket, heads)?;
    Err(failed)
}

/// 通道这次取到的可用清单头高于本机记录（或没有有效记录）时，要并进见过的版本的那一项。记录只往上走：等于记录的
/// 不必重写，旧于记录的清单头根本不算这个通道的结果。这里比的是检查开始时读到的记录，落盘前还要跟那一刻存着的
/// 再比一次（[`supersedes_stored`]）。
fn newly_seen<U>(
    fetch: &ChannelFetch<U>,
    plan: &CheckPlan,
) -> Option<(Channel, SeenUpdateVersion)> {
    let head = &fetch.found.as_ref()?.head;
    let higher = plan
        .seen_version(fetch.channel)
        .is_none_or(|seen| compare_versions(&head.version, seen).is_gt());
    higher.then(|| {
        (
            fetch.channel,
            SeenUpdateVersion {
                version: head.version.to_string(),
                signature: head.signature.clone(),
            },
        )
    })
}

/// 把一次检查要记的惰性偏好与见过的版本合成一次落盘（`Petalfall::merge_update_check`），返回惰性偏好是不是该写
/// 却没写进去。落盘失败只记 error：见过的版本下次取到清单时再记。检查期间用户选过通道时偏好不写，按用户选的算。
/// 见过的版本每一项都在写锁里跟此刻存着的那一项再比一次（[`supersedes_stored`]），存着的用 `key_of` 给的公钥重验。
async fn save_check_record(
    facade: &Facade,
    record: &UpdateCheckRecord,
    key_of: fn(Channel) -> &'static str,
) -> bool {
    if *record == UpdateCheckRecord::default() {
        return false;
    }
    let mut merged = None;
    let saved = facade
        .update_if_changed(|petalfall| {
            let merge = petalfall.merge_update_check(record, |channel, stored, seen| {
                supersedes_stored(channel, stored, seen, key_of(channel))
            });
            merged = Some(merge);
            merge.changed
        })
        .await;
    let merged = merged.expect("update_if_changed 总会调用改动闭包");
    if let LazyPreference::AlreadyChosen(chosen) = merged.preference {
        tracing::info!(
            chosen = chosen.as_str(),
            "检查期间选过更新通道，不按这次检查写偏好"
        );
    }
    match saved {
        Ok(_) => {
            if merged.preference == LazyPreference::Written {
                tracing::info!(
                    preference = ?record.lazy_preference,
                    "跟随别的通道之前写下了偏好：之后仍按原来那条线收更新"
                );
            }
            false
        }
        Err(err) => {
            tracing::error!(
                error = %err,
                causes = ?source_chain(&err),
                lazy_preference = ?record.lazy_preference,
                seen = record.seen.len(),
                "检查结果没能写进配置：见过的版本下次取到清单时再记，没写下的偏好按没写处理"
            );
            merged.preference == LazyPreference::Written
        }
    }
}

/// 在门面写锁里判断要记的 `seen` 该不该盖掉通道 `channel` 此刻存着的那一项 `stored`（配置里原样的值）。
///
/// 自动检查、手动检查与下载前的重查可以同时跑，各自拿开始时读的记录判断「比记录高」；只按那份记录写的话，后落盘的
/// 那次会把先落盘的更高版本盖回去，回放的旧清单就又能骗过「旧于记录」那层判断。所以落盘前按此刻的记录再比一次：
/// 存着的那一项照读的时候一样用 `public_key` 重验（[`read_seen_entry`]），没有、坏的、验不过的都当作没有记录，
/// 可以覆盖；验得过的只在 `seen` 严格更高时覆盖，只差构建元数据的算同一版（[`compare_versions`]）。
fn supersedes_stored(
    channel: Channel,
    stored: Option<&Value>,
    seen: &SeenUpdateVersion,
    public_key: &str,
) -> bool {
    let Some(stored) = stored else {
        return true;
    };
    let stored = match read_seen_entry(channel, stored, public_key) {
        Ok(head) => head.version,
        Err(err) => {
            tracing::error!(
                channel = channel.as_str(),
                error = %err,
                offered = %seen.version,
                "配置里这个通道见过的更新版本作废，由这次检查验过的版本覆盖"
            );
            return true;
        }
    };
    let offered =
        Version::parse(&seen.version).expect("要记的版本由验过的清单头的 semver 版本转成");
    let higher = compare_versions(&offered, &stored).is_gt();
    if !higher {
        tracing::info!(
            channel = channel.as_str(),
            %stored,
            %offered,
            "同时进行的另一次检查已记下不低于这一版的版本，不覆盖"
        );
    }
    higher
}

/// 先按最新清单重查一次，再按「文件下载源」策略把清单列出的源排好（[`ordered_sources`]），逐个下载并校验签名，
/// 返回实际下载的版本（可能比界面上记着的新）。
/// 长任务：每个源开始前推一条 core-event `kind: "source"`，之后推下载进度（`kind: "download"`，`total` 恒为 1），
/// 都带 `task_id`；可经 `cancel_task(taskId)` 取消。一个源失败就换下一个，哪些失败换源、哪些立即停见
/// [`judge`]；全部失败时按 [`sources_failed`] 汇总，`detail.sources` 逐个列出已试的源。清单没给出可用候选、
/// 退回的插件选中地址又没过白名单时，一个源都不试，报 `update_download_failed`（见 [`package_plan`]）。下载期间
/// 再次检查换了版本或已无更新时报 `update_not_available`，包同样丢弃。正文开始后长时间没有进展（见 [`StallWatch`]）
/// 记为超时，下载的字节超过清单声明的大小记为 `too_large`，都换下一个源。
/// 重查、解析候选源与排序（自动档要探测）也都看取消：令牌一置位就丢下手头这一步，报 `cancelled`。
/// 已有下载或安装在进行时一开始就报 `update_busy`。验过签的包先看载荷头再收进槽位（[`vet_download`]）：包不对报
/// `update_signature_invalid`；认不得这台电脑上的数据时报 `update_data_too_new`，本次会话不再把这一版当作候选。
///
/// 只下普通更新：要下的是槽位里的自动更新候选，它由只认严格更新版本的检查器造出（[`check_checker`]），所以恒为
/// 普通更新，收进槽位时用意是 `update`，返回的 `switch` 恒为 false。切换到更慢通道的包另走
/// `download_channel_switch`，这里不碰。
#[tauri::command]
pub async fn download_update(
    task_id: String,
    app: AppHandle,
    facade: State<'_, Facade>,
    updater: State<'_, UpdaterState>,
    tasks: State<'_, TaskRegistry>,
) -> Result<UpdateDto, CommandError> {
    updater.require_supported()?;
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = async {
        // 同一时间只有一次下载或安装；改通道也要等它结束。守卫随这个块结束（成功、失败、取消）放掉。
        let _busy = updater.slot().try_begin_busy()?;
        let task = tasks.register(&task_id)?;
        let token = task.token();
        let ticket = updater.slot().generation();
        // 开发版的滚动预发布每次构建都删掉上一版安装包，检查时记下的地址过一阵就 404，重试也一样。重查按整套规则
        // 走一遍（偏好、见过的版本、跟随规则、被拒的版本），结论与各通道的结果照检查落进槽位。
        let check = read_check_plan(&facade, &app.package_info().version, channel_pubkey).await?;
        let fetched = unless_cancelled(token, fetch_conclusion(&app, &check)).await?;
        let (heads, conclusion) =
            conclude_fetched(&facade, &updater.slot, &check, ticket, fetched).await?;
        let candidate = updater
            .slot()
            .update_to_download(ticket, heads, conclusion)?;
        let update = &candidate.update;
        let plan = unless_cancelled(token, download_plan(&facade, update)).await?;
        let gate = facade.read().await.download_gate().clone();
        let (bytes, source) = task
            .run(download_with_progress(
                update,
                &plan.sources,
                plan.size,
                &gate,
                events.sink(),
                token,
                || {
                    updater
                        .slot()
                        .ensure_current(&candidate)
                        .map_err(CommandError::from)
                },
            ))
            .await?;
        // 交给安装程序之前看载荷头：包不对、或认不得这台电脑上的数据时在这里挡下，不进槽位。
        let bytes = vet_download(&mut updater.slot(), ticket, &candidate, bytes, DATA_FORMAT)?;
        let dto = update_dto(update, candidate.channel);
        tracing::info!(
            version = %update.version,
            source = %source.name,
            size = bytes.len(),
            "更新包下载并校验完成"
        );
        // 槽位里存的是清单原样的那份：安装只用字节，换源改过的下载地址留着没有用处。
        updater.slot().store_download(ticket, candidate, bytes)?;
        Ok(dto)
    }
    .await;
    events.finish().await;
    outcome
}

/// 跑下载前的一步。令牌已经置位就不开始；跑到一半置位就丢下它，报 `cancelled`。这几步都在 [`TaskHandle::run`]
/// 之外，不包这一层的话，取消要等它们自己结束：两个清单端点各等满 [`CHECK_TIMEOUT`]、再各问一次状态码，
/// 加上自动档的探测，用户点了取消，界面要停在下载中好几十秒。
///
/// [`TaskHandle::run`]: crate::tasks::TaskHandle::run
pub(crate) async fn unless_cancelled<T>(
    token: &CancellationToken,
    step: impl Future<Output = Result<T, CommandError>>,
) -> Result<T, CommandError> {
    match token.run_until_cancelled(step).await {
        Some(outcome) => outcome,
        None => Err(CommandError::cancelled()),
    }
}

/// 清单给出的候选源与大小上限（[`package_plan`]），候选源按「文件下载源」策略排好先后（[`ordered_sources`]）。
pub(crate) async fn download_plan(
    facade: &Facade,
    update: &Update,
) -> Result<PackagePlan, CommandError> {
    let plan = package_plan(&update.raw_json, &update.download_url, &update.signature)?;
    Ok(PackagePlan {
        sources: ordered_sources(facade, plan.sources).await,
        size: plan.size,
    })
}

/// 按「文件下载源」策略给清单列出的源排先后。排序在门面里做（自动档要探测），这里只在两边的类型之间来回转换。
async fn ordered_sources(facade: &Facade, sources: Vec<PackageSource>) -> Vec<PackageSource> {
    let candidates = sources
        .iter()
        .map(|source| PackageCandidate {
            name: source.name.clone(),
            url: source.url.to_string(),
            region: source.region,
        })
        .collect();
    let ordered = facade.snapshot().await.package_sources(candidates).await;
    let mut unordered = sources;
    ordered
        .into_iter()
        .map(|candidate| {
            // 源名在解析清单时已去过重，排序只换先后、不增删，按名字认得回原来那一条。
            let at = unordered
                .iter()
                .position(|source| source.name == candidate.name)
                .expect("门面排序只换先后，不会多出清单里没有的源");
            unordered.swap_remove(at)
        })
        .collect()
}

/// 立即安装已下载的更新。Windows 上拉起安装程序后进程退出，前端收不到返回；拉不起来时先把主窗口重新显示
/// 出来再报错。其它平台替换完文件后由这里重启。已有下载或安装在进行时报 `update_busy`；下好的包过不了安装前的
/// 关卡（[`installable`]）时报 `update_not_ready`。
#[tauri::command]
pub async fn install_update(
    app: AppHandle,
    updater: State<'_, UpdaterState>,
    facade: State<'_, Facade>,
) -> Result<(), CommandError> {
    updater.require_supported()?;
    // 安装进行中不许改通道、不许再开下载：落盘那一步要等，期间清掉槽位的话就装不成了。
    let _busy = updater.slot().try_begin_busy()?;
    install_after_persisting(
        &facade,
        || updater.install_downloaded(&app.package_info().version, InstallPath::Now),
        reshow_after_failed_install(&app),
    )
    .await?;
    app.restart()
}

async fn reshow_after_failed_install(app: &AppHandle) {
    // 安装的错误才是要交给前端的那个，窗口没能显示只能记下来；此时用户多半看不到落樱，日志是唯一的线索。
    if let Err(err) = crate::window::reshow_main_window(app).await {
        tracing::error!(error = %err, "更新安装程序没拉起来，主窗口也没能重新显示");
    }
}

/// 先做退出收尾里的落盘（[`crate::exit::persist_before_exit`]：关闸并等进行中的外置令牌轮换、补写游玩记录）
/// 再安装：Windows 上更新插件拉起安装程序后直接结束进程，不经过 `RunEvent::Exit`，退出收尾赶不上。等不到或
/// 补写失败都只记日志、照样安装，与正常退出时一致。安装程序没拉起来时进程接着跑，只撤销这里关的那一次闸：
/// 别处没关过闸时外置令牌照常刷新，正常退出已经关上的闸仍关着。
///
/// 插件拉起安装程序之前已经把窗口藏了，没拉起来时不重新显示，用户就看不到报错、以为落樱自己退出了。
/// 所以失败时先等 `reshow` 跑完再返回错误；`reshow` 只在失败时才被 await，拉起成功时进程随即退出，不必显示。
pub(crate) async fn install_after_persisting(
    facade: &Facade,
    install: impl FnOnce() -> Result<(), CommandError>,
    reshow: impl Future<Output = ()>,
) -> Result<(), CommandError> {
    crate::exit::persist_before_exit(facade).await;
    let installed = install();
    if installed.is_err() {
        facade.rotation_gate().resume();
        reshow.await;
    }
    installed
}

/// 开关「退出时安装」，规则见 [`choose_install_on_exit`]。
#[tauri::command]
pub async fn set_install_on_exit(
    enabled: bool,
    updater: State<'_, UpdaterState>,
) -> Result<(), CommandError> {
    updater.require_supported()?;
    choose_install_on_exit(&mut updater.slot(), enabled)
}

/// 把槽位的「退出时安装」设成 `enabled`。打开前更新包必须已下载好，否则报 `update_not_ready`；已下载的是切换包时同样
/// 报 `update_not_ready`，切换包只能立即安装（[`SWITCH_INSTALLS_NOW_ONLY`]）。关掉总能成。
fn choose_install_on_exit<U: ReleaseVersion>(
    slot: &mut UpdateSlot<U>,
    enabled: bool,
) -> Result<(), CommandError> {
    if enabled
        && slot
            .ready()
            .is_ok_and(|ready| ready.intent == UpdateIntent::Switch)
    {
        return Err(CommandError::new(
            code::UPDATE_NOT_READY,
            SWITCH_INSTALLS_NOW_ONLY,
        ));
    }
    slot.set_install_on_exit(enabled)
        .map_err(CommandError::from)
}

/// 在 `RunEvent::Exit` 里调用：选了「退出时安装」就在进程退出前拉起安装程序，同样先过安装前的关卡（[`installable`]）。
/// 切换包不走这条路：关卡按退出时安装的路径挡下它、记 error，不拉起安装程序。
/// 等这个进程退出的后来者由插件的退出前钩子放走（[`before_installer_launch`]），没拉起安装程序时照常接手。
pub fn install_on_exit(app: &AppHandle) {
    let updater = app.state::<UpdaterState>();
    if !updater.slot().install_on_exit {
        return;
    }
    // 「立即安装」正在落盘时退出的话，它会自己拉起安装程序，这里再拉一个就重复了；正在下载的同一版也收不进槽位了。
    let _busy = match updater.slot().try_begin_busy() {
        Ok(guard) => guard,
        Err(err) => {
            tracing::warn!(?err, "有下载或安装正在进行，退出时不再安装更新");
            return;
        }
    };
    // 退出路径上没有前端可以报错，只能记日志；下次启动检查更新时会再次提示。插件藏起的窗口也不重新显示：
    // 进程本来就在退出。
    if let Err(err) = updater.install_downloaded(&app.package_info().version, InstallPath::OnExit) {
        tracing::error!(code = err.code, message = %err.message, "退出时安装更新失败");
    }
}

fn endpoint_urls(endpoints: &[String]) -> Vec<Url> {
    endpoints
        .iter()
        .map(|endpoint| Url::parse(endpoint).expect("更新端点来自编译期常量，必定是合法 URL"))
        .collect()
}

/// 下载并校验更新包的那一步。抽成 trait 是为了单测能换上假的下载、按暂停的时钟喂逐块回调，钉住进度、
/// 卡死检测与换源接在回调上的那几处；插件的 `Update` 字段私有，单测造不出来。
pub(crate) trait PackageDownload: Sized {
    /// 同一个更新换一个下载地址。只换地址：版本、签名和客户端配置原样，验签与签名版本校验照旧按清单的标准字段做。
    fn with_download_url(&self, url: &Url) -> Self;

    fn download_package<C, D>(
        &self,
        on_chunk: C,
        on_download_finish: D,
    ) -> impl Future<Output = tauri_plugin_updater::Result<Vec<u8>>> + Send
    where
        C: FnMut(usize, Option<u64>) + Send,
        D: FnOnce() + Send;
}

impl PackageDownload for Update {
    fn with_download_url(&self, url: &Url) -> Self {
        let mut update = self.clone();
        update.download_url = url.clone();
        update
    }

    fn download_package<C, D>(
        &self,
        on_chunk: C,
        on_download_finish: D,
    ) -> impl Future<Output = tauri_plugin_updater::Result<Vec<u8>>> + Send
    where
        C: FnMut(usize, Option<u64>) + Send,
        D: FnOnce() + Send,
    {
        self.download(on_chunk, on_download_finish)
    }
}

/// 按 `sources` 的先后逐个源下载，返回第一个下好并通过校验的包与它的源。
///
/// 每个源开始前推一条 [`CoreEvent::Source`]；失败由 [`judge`] 判定换不换下一个，同一个源不重试。换下一个源之前
/// 先问 `still_current`：下载期间又检查过、换了版本或已无更新时，再从下一个源下好也会被槽位拒收，白下一遍。
/// 用户取消立即返回，后面的源一个都不再试。下载经 `gate` 限速，与其他下载共用一个总量。
pub(crate) async fn download_with_progress<'s>(
    package: &impl PackageDownload,
    sources: &'s [PackageSource],
    size: Option<u64>,
    gate: &Arc<DownloadGate>,
    sink: &EventSink,
    cancel: &CancellationToken,
    still_current: impl Fn() -> Result<(), CommandError>,
) -> Result<(Vec<u8>, &'s PackageSource), CommandError> {
    let count = sources.len();
    let mut failures = Vec::new();
    for (index, source) in sources.iter().enumerate() {
        // 换源事件之前先看令牌：取消先于下载到达时 TaskHandle::run 照样在宽限期里跑这里一次，取消落在一个源刚失败
        // 的那一刻时也会接着走到下一个源；不先看就会推一条换源事件，界面上像是换了个源，紧接着才报取消。
        if cancel.is_cancelled() {
            return Err(CommandError::cancelled());
        }
        if index > 0 {
            still_current()?;
        }
        send(
            sink,
            CoreEvent::Source {
                index,
                count,
                name: source.name.clone(),
            },
        );
        let attempt = package.with_download_url(&source.url);
        let outcome = cancel
            .run_until_cancelled(attempt_download(&attempt, size, gate, sink))
            .await
            .ok_or_else(CommandError::cancelled)?;
        let err = match outcome {
            Ok(bytes) => return Ok((bytes, source)),
            Err(err) => err,
        };
        let failure = judge(source, err);
        let stop = failure.verdict == Verdict::Stop;
        failures.push(failure);
        if stop {
            break;
        }
    }
    Err(sources_failed(failures))
}

/// 从一个源下载并校验更新包。进度计量与卡死检测每个源各建一份：换源后从零重下，进度与窗口都要从头算，
/// 沿用上一个源的卡死检测会把新源还没开始的那几秒算成没有进展。
///
/// 插件自己读响应体，接不进下载引擎；这里给它一张闸上的票：读到一块就记账，每次推进下载之前先过闸。
async fn attempt_download(
    package: &impl PackageDownload,
    size: Option<u64>,
    gate: &Arc<DownloadGate>,
    sink: &EventSink,
) -> Result<Vec<u8>, AttemptError> {
    let mut meter = DownloadMeter::new(Instant::now(), PROGRESS_INTERVAL);
    let stall = StallWatch::new(STALL_WINDOW, STALL_MIN_BYTES, gate.clone());
    let limit = SizeLimit::new(size);
    let ticket = gate.ticket();
    let verify_sink = sink.clone();
    let download = package.download_package(
        |len, content_length| {
            ticket.charge(len as u64);
            stall.record(len as u64, stall_clock());
            limit.record(len as u64);
            if let Some(progress) = meter.chunk(len, content_length, Instant::now()) {
                send(sink, CoreEvent::Download(progress));
            }
        },
        move || {
            send(
                &verify_sink,
                CoreEvent::stage("更新包下载完成，正在校验签名"),
            )
        },
    );
    let Some(within_limit) = unless_stalled(
        limit.cut_off(ticket.pace(download)),
        &stall,
        STALL_CHECK_INTERVAL,
    )
    .await
    else {
        tracing::warn!(
            window_secs = STALL_WINDOW.as_secs(),
            min_bytes = STALL_MIN_BYTES,
            "更新包下载长时间没有进展，中止"
        );
        return Err(AttemptError::Stalled);
    };
    let bytes = within_limit?.map_err(AttemptError::Plugin)?;
    send(sink, CoreEvent::Download(meter.finish(Instant::now())));
    Ok(bytes)
}

/// 更新包的大小上限，取 [`package_plan`] 给的大小：清单的 `x-size`，缺失、不合法或超过硬上限时按硬上限，所以总有值。
/// 插件把整个包读进内存、读到连接结束为止，一个不停吐数据的源能把内存吃满；逐块回调里累计字节，一超过上限就让
/// 外层丢掉下载 future，连接随之关闭。`limit` 为 None 时不设限，只有绕开 package_plan 的测试会这样传。
struct SizeLimit {
    limit: Option<u64>,
    received: AtomicU64,
    exceeded: Notify,
}

impl SizeLimit {
    fn new(limit: Option<u64>) -> Self {
        Self {
            limit,
            received: AtomicU64::new(0),
            exceeded: Notify::new(),
        }
    }

    fn record(&self, bytes: u64) {
        // 逐块回调与外层的 select 在同一个任务里轮流跑，从不并发；用原子量只因命令的 future 要能跨线程，Relaxed 就够。
        let received = self.received.fetch_add(bytes, Ordering::Relaxed) + bytes;
        if self.limit.is_some_and(|limit| received > limit) {
            self.exceeded.notify_one();
        }
    }

    fn exceeded(&self) -> bool {
        self.limit
            .is_some_and(|limit| self.received.load(Ordering::Relaxed) > limit)
    }

    /// 跑 `download`，累计字节一超过上限就丢掉它，报 [`AttemptError::TooLarge`]。
    async fn cut_off<T>(&self, download: impl Future<Output = T>) -> Result<T, AttemptError> {
        let Some(limit) = self.limit else {
            return Ok(download.await);
        };
        tokio::select! {
            biased;
            () = self.exceeded.notified() => Err(AttemptError::TooLarge { limit }),
            // 插件逐块读、手头有数据就不让出，越过上限的那一块和下载结束可能落在同一次轮询里：结束时再看一眼，
            // 超过就是超过，不因为恰好读完了就收下。
            outcome = download => if self.exceeded() {
                Err(AttemptError::TooLarge { limit })
            } else {
                Ok(outcome)
            },
        }
    }
}

/// 卡死检测的时钟。走 tokio 的时钟：线上与系统时钟一致，单测暂停时钟就能按定时器推进。
fn stall_clock() -> Instant {
    tokio::time::Instant::now().into_std()
}

/// 更新包下载的卡死检测，窗口从收到第一块正文起才开始算。
///
/// 第一块之前是建连、TLS、跳转（dev 通道的包要从 github.com 302 到资源 CDN，握手两次）和等首字节。
/// 这一段算进窗口的话，慢线路上它就能用掉二十多秒，窗口剩下的几秒里收不够下限，稳定速率是阈值好几倍的下载
/// 也会被判卡死，重试还是一样。这一段交给套上的读取超时：响应头阶段它是从发请求起算的总期限；
/// 回了响应头、正文却一个字节都不来时，它又是读间隔的上限。
///
/// 最近一个窗口里有读取在下载闸前等过也不算卡住：慢在落樱自己的限速上，不是连接没有进展。
struct StallWatch {
    window: Duration,
    min_bytes: u64,
    gate: Arc<DownloadGate>,
    state: Mutex<StallState>,
}

struct StallState {
    guard: Option<StallGuard>,
    /// 上次检查时闸前累计等过的时长。
    held: Duration,
    /// 最近一次发现闸前又等过的时刻。
    held_at: Option<Instant>,
}

impl StallWatch {
    fn new(window: Duration, min_bytes: u64, gate: Arc<DownloadGate>) -> Self {
        Self {
            window,
            min_bytes,
            state: Mutex::new(StallState {
                guard: None,
                held: gate.held(),
                held_at: None,
            }),
            gate,
        }
    }

    /// 在 `now` 收到 `bytes` 字节；第一次记的时刻就是窗口的起点。
    fn record(&self, bytes: u64, now: Instant) {
        self.lock()
            .guard
            .get_or_insert_with(|| StallGuard::new(self.window, self.min_bytes, now))
            .record(bytes, now);
    }

    /// 正文还没开始时一律不算卡住。
    fn stalled(&self, now: Instant) -> bool {
        let held = self.gate.held();
        let mut state = self.lock();
        if held > state.held {
            state.held = held;
            state.held_at = Some(now);
        }
        if state
            .held_at
            .is_some_and(|at| now.saturating_duration_since(at) < self.window)
        {
            return false;
        }
        state.guard.as_ref().is_some_and(|guard| guard.stalled(now))
    }

    fn lock(&self) -> MutexGuard<'_, StallState> {
        // 逐块回调与定时检查在同一个任务里轮流跑，从不争锁；用 Mutex 只因命令的 future 要能跨线程。
        // 临界区里只有纯计算，真中毒说明程序已处于未知状态，直接崩。
        self.state.lock().expect("卡死检测的锁已中毒")
    }
}

/// 跑 `download`，每隔 `every` 问一次 `stall` 有没有卡住。卡住时丢掉下载 future（连接随之关闭），返回 `None`。
/// 判定要靠定时器来问：卡死的连接恰恰不再触发逐块回调。
async fn unless_stalled<T>(
    download: impl Future<Output = T>,
    stall: &StallWatch,
    every: Duration,
) -> Option<T> {
    let mut download = std::pin::pin!(download);
    let mut checks = tokio::time::interval(every);
    loop {
        tokio::select! {
            // 下载先问：同一轮里下载已出结果、检查也到点时，不能把下好的包当成卡住丢掉。
            biased;
            outcome = &mut download => return Some(outcome),
            _ = checks.tick() => {
                if stall.stalled(stall_clock()) {
                    return None;
                }
            }
        }
    }
}

fn send(sink: &EventSink, event: CoreEvent) {
    // 接收端在命令结束前一直活着，发不出去只可能是转发任务已异常退出，它自己会留错误日志。
    if sink.send(event).is_err() {
        tracing::warn!("更新进度事件通道已关闭");
    }
}

/// 把插件逐块回调的字节数节流成下载进度快照。单文件下载，`total` 恒为 1。
struct DownloadMeter {
    started: Instant,
    last_at: Instant,
    last_bytes: u64,
    bytes: u64,
    total_bytes: Option<u64>,
    interval: Duration,
}

impl DownloadMeter {
    fn new(now: Instant, interval: Duration) -> Self {
        Self {
            started: now,
            last_at: now,
            last_bytes: 0,
            bytes: 0,
            total_bytes: None,
            interval,
        }
    }

    /// 记一块；距上次推送不足间隔时不出快照。速度取两次推送之间的平均。
    fn chunk(
        &mut self,
        len: usize,
        content_length: Option<u64>,
        now: Instant,
    ) -> Option<DownloadProgress> {
        self.bytes += len as u64;
        self.total_bytes = content_length;
        let since = now.duration_since(self.last_at);
        if since < self.interval {
            return None;
        }
        let speed = per_second(self.bytes - self.last_bytes, since);
        self.last_at = now;
        self.last_bytes = self.bytes;
        Some(self.snapshot(0, speed))
    }

    /// 收尾快照：`finished = 1`，速度取全程平均。
    fn finish(&self, now: Instant) -> DownloadProgress {
        self.snapshot(1, per_second(self.bytes, now.duration_since(self.started)))
    }

    fn snapshot(&self, finished: u64, speed: u64) -> DownloadProgress {
        DownloadProgress {
            total: 1,
            finished,
            bytes: self.bytes,
            total_bytes: self.total_bytes,
            transferred: self.bytes,
            speed,
        }
    }
}

fn per_second(bytes: u64, elapsed: Duration) -> u64 {
    (u128::from(bytes) * 1000 / elapsed.as_millis().max(1)) as u64
}

/// 插件错误转命令错误。签名相关的失败无论出现在哪一步都单独成码：前端要明确告诉用户包被拒了。
/// `message` 只放原因：是哪个动作失败由界面的主句或通知标题说，这里再带上就重复了；`action` 只进日志。
pub(crate) fn updater_error(
    fallback: &'static str,
    action: &str,
    endpoints: Option<&[String]>,
    err: tauri_plugin_updater::Error,
) -> CommandError {
    use tauri_plugin_updater::Error as UpdaterError;
    let code = match err {
        // 签名版本与清单版本对不上、或签名没带版本号，是清单被篡改或包签错了，同样是包被拒。
        UpdaterError::Minisign(_)
        | UpdaterError::Base64(_)
        | UpdaterError::SignatureUtf8(_)
        | UpdaterError::SignedVersionMismatch { .. }
        | UpdaterError::MissingSignedVersion => code::UPDATE_SIGNATURE_INVALID,
        _ => fallback,
    };
    let message = err.to_string();
    let causes = source_chain(&err);
    let mut detail = Map::new();
    if let Some(endpoints) = endpoints {
        detail.insert("endpoints".to_owned(), json!(endpoints));
    }
    if let Some(failure) = plugin_network_failure(&err) {
        detail.insert("network".to_owned(), json!(failure.code()));
    }
    if !causes.is_empty() {
        detail.insert("causes".to_owned(), json!(causes));
    }
    tracing::warn!(code, action, %message, ?causes, "更新命令失败");
    CommandError {
        code,
        message,
        detail: (!detail.is_empty()).then_some(Value::Object(detail)),
    }
}

/// 插件错误是不是败在网络层、是哪一种。插件的 Reqwest 变体是 transparent：它的 source() 直接给出 reqwest 错误的
/// 下一层，从插件错误顺着原因链找不到 reqwest 错误本身，只能在这里取出来判断。
fn plugin_network_failure(err: &tauri_plugin_updater::Error) -> Option<NetworkFailure> {
    match err {
        tauri_plugin_updater::Error::Reqwest(http) => petalfall_base::http::network_failure(http),
        other => petalfall_base::http::network_failure(other),
    }
}

// beta-release-contract.test.mjs 直接在本文件文本中核对 BETA_ENDPOINT 的固定断言，保留在此处与流水线契约互锁
#[cfg(test)]
mod contract_pin {
    use super::BETA_ENDPOINT;

    #[test]
    fn beta_endpoint_is_pinned() {
        assert_eq!(
            BETA_ENDPOINT,
            "https://petalfall.org/updates/beta/latest.json"
        );
    }
}

#[cfg(test)]
mod tests;
