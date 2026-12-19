//! 立即切换到更慢的通道：偏好比本包的通道慢（关系为等待）时，不等偏好的通道追上来，直接装上它清单上此刻的版本。
//!
//! 目标永远是偏好通道清单上此刻的那一版，不能挑任意旧版本；它严格旧于正在运行的版本，所以自动更新那条路
//! （只认严格更新的版本）碰不到它，要另走一条：判定、下载、收包、安装各有自己的关卡。
//!
//! - 判定只读槽位与配置，不发请求：目标通道最近一次取清单的结果、有没有自动更新候选、出厂底线、见过的版本与本次会话
//!   被拒的版本，按固定的先后得出一个状态（[`judge_switch`]）。
//! - 出厂底线是构建时写进包里的、比本包慢的各通道当时验过签的最高版本；装上这个包之后、第一次检查之前，见过的版本
//!   可能还是空的，底线补上这一段（[`release_floors`]）。
//! - 三条命令：[`prepare_channel_switch`] 照检查取一次清单再判定；[`download_channel_switch`] 重查、重判之后另用
//!   [`switch_checker`] 取到目标版本，下载、核载荷头、收进槽位；[`cancel_channel_switch`] 丢掉已下载的切换包。
//!   安装仍走 `install_update`。

use std::fmt;
use std::sync::{Arc, OnceLock};

use petalfall_core::data_format::DATA_FORMAT;
use petalfall_core::release::order::{compare_versions, Channel};
use semver::Version;
use serde_json::{json, Value};
use tauri::{AppHandle, State};
use tauri_plugin_updater::{RemoteRelease, Update, Updater};

use crate::commands::error::{code, CommandError};
use crate::commands::update_channels::{channel_pubkey, channel_relation};
use crate::commands::update_package::vet_switch_download;
use crate::commands::update_slot::{Generation, SlotError};
use crate::commands::updater::{
    channel_builder, channel_endpoints, conclude_fetched, download_plan, download_with_progress,
    fetch_conclusion, info_now, read_check_plan, unless_cancelled, update_dto, updater_error,
    ChannelFetch, ChannelHeadDto, ChannelHeadState, ChannelRelation, CheckPlan, RefusalReason,
    RefusedUpdateDto, ReleaseRecord, SwitchJudgmentDto, SwitchPreparationDto, SwitchState,
    UpdateDto, UpdaterInfoDto, UpdaterState,
};
use crate::events::CoreEventForwarder;
use crate::facade::Facade;
use crate::tasks::TaskRegistry;

/// 构建时由流水线写入的出厂底线：一行 JSON，键恰好是比本包通道慢的那几个通道，值为该通道当时验过签的最高版本或 null。
/// 外壳非测试代码里只此一处读它（release-heads.test.mjs 钉住）。
const RELEASE_FLOORS: Option<&str> = option_env!("PETALFALL_RELEASE_FLOORS");

// 官方构建缺了出厂底线，发出去的包立即切换一律判为低于底线、整项功能不可用：在编译期就失败。本机与 fork 构建不设
// PETALFALL_OFFICIAL_BUILD，不受影响，它们的立即切换同样判为低于底线。
const _: () = assert!(
    option_env!("PETALFALL_OFFICIAL_BUILD").is_none()
        || matches!(RELEASE_FLOORS, Some(floors) if !floors.trim_ascii().is_empty()),
    "设了 PETALFALL_OFFICIAL_BUILD 的官方构建必须同时设置 PETALFALL_RELEASE_FLOORS"
);

/// 解析过的出厂底线：比本包慢的每个通道一项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReleaseFloors {
    /// 按 [`slower_channels`] 的先后，每个更慢的通道一项：`Some(版本)`，或 `None`（构建时还没有发布）。
    floors: Vec<(Channel, Option<Version>)>,
}

impl ReleaseFloors {
    /// 通道 `channel` 的底线：外层 None 表示它不比本包慢、不在底线里；内层 None 表示当时还没发布，这一份不设下限。
    pub(crate) fn of(&self, channel: Channel) -> Option<Option<&Version>> {
        self.floors
            .iter()
            .find(|(floor_channel, _)| *floor_channel == channel)
            .map(|(_, floor)| floor.as_ref())
    }
}

/// 出厂底线读不出的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FloorsError {
    /// 这个构建没有出厂底线（本机与 fork 构建）。
    Missing,
    NotJson(String),
    /// 键集合不是恰好比本包慢的那几个通道。
    WrongKeys {
        expected: Vec<Channel>,
        found: Vec<String>,
    },
    /// 值不是 null，也不是属于这个键所指通道的合法版本号。
    BadVersion {
        channel: Channel,
        value: String,
    },
}

impl fmt::Display for FloorsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FloorsError::Missing => f.write_str("此构建未写入出厂底线"),
            FloorsError::NotJson(reason) => write!(f, "出厂底线不是 JSON 对象：{reason}"),
            FloorsError::WrongKeys { expected, found } => {
                let expected: Vec<&str> = expected.iter().map(|channel| channel.as_str()).collect();
                write!(f, "出厂底线的键应为 {expected:?}，实际为 {found:?}")
            }
            FloorsError::BadVersion { channel, value } => write!(
                f,
                "出厂底线中 {} 的值 {value} 不是该通道的版本号",
                channel.as_str()
            ),
        }
    }
}

/// 比 `package` 慢的通道，从近到远。出厂底线的键恰好是这几个。
fn slower_channels(package: Channel) -> &'static [Channel] {
    match package {
        Channel::Dev => &[Channel::Beta, Channel::Stable],
        Channel::Beta => &[Channel::Stable],
        Channel::Stable => &[],
    }
}

/// 解析出厂底线：`raw` 为 None 报 Missing；键集合必须恰好是比 `package` 慢的通道（顺序不论）；值为 null 或
/// `Channel::of_version` 判出的通道等于键的版本号。
pub(crate) fn parse_floors(
    raw: Option<&str>,
    package: Channel,
) -> Result<ReleaseFloors, FloorsError> {
    let raw = raw.ok_or(FloorsError::Missing)?;
    let value: Value =
        serde_json::from_str(raw).map_err(|err| FloorsError::NotJson(err.to_string()))?;
    let Value::Object(map) = value else {
        return Err(FloorsError::NotJson(format!("顶层是 {value}，不是对象")));
    };
    let expected = slower_channels(package);
    let keys_match = map.len() == expected.len()
        && map
            .keys()
            .all(|key| Channel::from_name(key).is_some_and(|channel| expected.contains(&channel)));
    if !keys_match {
        let mut found: Vec<String> = map.keys().cloned().collect();
        found.sort();
        return Err(FloorsError::WrongKeys {
            expected: expected.to_vec(),
            found,
        });
    }
    let floors = expected
        .iter()
        .map(|&channel| {
            let value = &map[channel.as_str()];
            let floor = match value {
                Value::Null => None,
                Value::String(text) => match Version::parse(text) {
                    Ok(version) if Channel::of_version(&version) == Some(channel) => Some(version),
                    _ => {
                        return Err(FloorsError::BadVersion {
                            channel,
                            value: value.to_string(),
                        })
                    }
                },
                other => {
                    return Err(FloorsError::BadVersion {
                        channel,
                        value: other.to_string(),
                    })
                }
            };
            Ok((channel, floor))
        })
        .collect::<Result<_, _>>()?;
    Ok(ReleaseFloors { floors })
}

/// 本包的出厂底线：第一次用到时按 RELEASE_FLOORS 解析一次（OnceLock），之后复用；读不出时第一次记 error 日志，之后
/// 每次交回同一个错误。
///
/// 本包的通道由正在运行的版本判出，整个进程不变，所以只按第一次传进来的 `package` 解析。
pub(crate) fn release_floors(
    package: Channel,
) -> Result<&'static ReleaseFloors, &'static FloorsError> {
    static FLOORS: OnceLock<Result<ReleaseFloors, FloorsError>> = OnceLock::new();
    FLOORS
        .get_or_init(|| {
            let parsed = parse_floors(RELEASE_FLOORS, package);
            if let Err(err) = &parsed {
                tracing::error!(
                    error = %err,
                    raw = ?RELEASE_FLOORS,
                    package = package.as_str(),
                    "读不出出厂底线，立即切换一律判为低于底线"
                );
            }
            parsed
        })
        .as_ref()
}

/// 判定的输入，都取自槽位与配置，不发请求、不读时钟。
pub(crate) struct SwitchFacts<'a> {
    pub(crate) current: &'a Version,
    pub(crate) package: Channel,
    pub(crate) preference: Channel,
    /// 最近一次取清单的各通道结果（槽位的 channel_heads）。
    pub(crate) heads: &'a [ChannelHeadDto],
    /// 槽位里有没有自动更新候选（slot.available.is_some()）。
    pub(crate) auto_candidate: bool,
    pub(crate) floors: Result<&'a ReleaseFloors, &'a FloorsError>,
    /// P 见过的最高版本（重验过）；没有时为 None。
    pub(crate) seen: Option<&'a Version>,
    pub(crate) refused: &'a [RefusedUpdateDto],
}

/// 关系不是 waiting 时为 None。目标通道就是偏好 P，按下面的先后判，命中即停：
///
/// 1. 槽位里没有 P 的结果（本次会话还没取过清单，或改偏好之后还没取过）：`Unknown`。
/// 2. P 取清单失败，或给出的全都旧于本机记录：`CheckFailed`。
/// 3. P 的端点都回 404：`NotPublished`。
/// 4. P 已发布，清单头为 h：h 不严格旧于当前，或这次检查挑出了自动更新候选，`CaughtUp`；出厂底线读不出、h 低于
///    P 的底线或 P 见过的版本，`BelowFloor`；本次会话因读不了本机数据或没有切换能力拒过 (h, P)，`DataTooNew` 或
///    `TargetUnsupported`；其余 `Ready`。
///
/// 版本一律按 semver 优先级比（[`compare_versions`]），只差构建元数据的算同一版。
pub(crate) fn judge_switch(facts: &SwitchFacts<'_>) -> Option<SwitchJudgmentDto> {
    if channel_relation(facts.preference, facts.package) != ChannelRelation::Waiting {
        return None;
    }
    let target = facts.preference;
    let judged = |state: SwitchState, head: Option<&ChannelHeadDto>| SwitchJudgmentDto {
        target_channel: target,
        state,
        version: head.and_then(|head| head.version.clone()),
        date: head.and_then(|head| head.date),
    };
    let Some(head) = facts.heads.iter().find(|head| head.channel == target) else {
        return Some(judged(SwitchState::Unknown, None));
    };
    let published = match head.state {
        ChannelHeadState::Failed | ChannelHeadState::Stale => {
            return Some(judged(SwitchState::CheckFailed, Some(head)))
        }
        ChannelHeadState::NotPublished => {
            return Some(judged(SwitchState::NotPublished, Some(head)))
        }
        ChannelHeadState::Published => head
            .version
            .as_deref()
            .expect("已发布的通道必带验过的清单头版本"),
    };
    let h = Version::parse(published).expect("清单头的版本由验过的 semver 版本转成");
    let state = if !compare_versions(&h, facts.current).is_lt() || facts.auto_candidate {
        SwitchState::CaughtUp
    } else if below_floor(&h, target, facts) {
        SwitchState::BelowFloor
    } else if refused_for(&h, target, RefusalReason::DataTooNew, facts.refused) {
        SwitchState::DataTooNew
    } else if refused_for(&h, target, RefusalReason::TargetUnsupported, facts.refused) {
        SwitchState::TargetUnsupported
    } else {
        SwitchState::Ready
    };
    Some(judged(state, Some(head)))
}

/// h 是否低于目标通道 `target` 的出厂底线或见过的版本；出厂底线读不出时一律算低于（日志由 [`release_floors`] 记）。
fn below_floor(h: &Version, target: Channel, facts: &SwitchFacts<'_>) -> bool {
    let Ok(floors) = facts.floors else {
        return true;
    };
    let floor = floors
        .of(target)
        .expect("出厂底线按本包的通道解析，键恰好是更慢的通道，等待中的偏好必在其中");
    let under =
        |bound: Option<&Version>| bound.is_some_and(|bound| compare_versions(h, bound).is_lt());
    under(floor) || under(facts.seen)
}

/// 本次会话是否因 `reason` 拒过 (h, `target`)。
fn refused_for(
    h: &Version,
    target: Channel,
    reason: RefusalReason,
    refused: &[RefusedUpdateDto],
) -> bool {
    refused.iter().any(|entry| {
        entry.channel == target
            && entry.reason == reason
            && compare_versions(
                &Version::parse(&entry.version).expect("被拒的版本记的是 semver 版本原文"),
                h,
            )
            .is_eq()
    })
}

/// 下载开头的判定不是 ready 时要报的错；ready 时为 None。
pub(crate) fn switch_download_error(judgment: &SwitchJudgmentDto) -> Option<CommandError> {
    let channel = judgment.target_channel;
    let version = || {
        judgment
            .version
            .as_deref()
            .expect("已发布的目标通道得出的判定必带清单头版本")
    };
    let error = match judgment.state {
        SwitchState::Ready => return None,
        SwitchState::NotPublished => CommandError::new(
            code::UPDATE_NOT_AVAILABLE,
            format!("{} 通道的清单不存在，暂无可切换的版本", channel.as_str()),
        ),
        SwitchState::CaughtUp => CommandError::new(
            code::UPDATE_NOT_AVAILABLE,
            format!(
                "{} 通道的 {} 已不比当前版本旧，或已检查到可用更新，无需切换",
                channel.as_str(),
                version()
            ),
        ),
        SwitchState::BelowFloor => CommandError::new(
            code::UPDATE_BELOW_FLOOR,
            format!(
                "{} 通道清单中的 {} 低于此构建的出厂底线或此电脑已记录的版本，更新源尚未同步",
                channel.as_str(),
                version()
            ),
        ),
        SwitchState::DataTooNew => CommandError::new(
            code::UPDATE_DATA_TOO_NEW,
            format!(
                "{} 无法读取此电脑上的数据，本次会话不再切换到此版本",
                version()
            ),
        )
        .with_detail(json!({ "version": version(), "channel": channel })),
        SwitchState::TargetUnsupported => CommandError::new(
            code::UPDATE_SWITCH_TARGET_UNSUPPORTED,
            format!("{} 不支持直接切换通道，本次会话不再切换到此版本", version()),
        )
        .with_detail(json!({ "version": version(), "channel": channel })),
        SwitchState::Unknown | SwitchState::CheckFailed => {
            tracing::error!(
                state = ?judgment.state,
                channel = channel.as_str(),
                "下载切换包前刚取过清单，判定却是未知或检查失败：调用方没有先按检查报错"
            );
            CommandError::new(
                code::UPDATE_NOT_AVAILABLE,
                format!("{} 通道的清单尚无结论，无法切换", channel.as_str()),
            )
        }
    };
    Some(error)
}

/// 立即切换取包用的检查器：只为严格旧于当前版本的清单造出更新，比较之前把清单头记进 `record`（[`strictly_older`]）。
///
/// 另关掉插件的装完重开、追加两个安装参数，插件拼成 `/P /UPDATE /R /CHANNELSWITCH` 交给引导程序：`/CHANNELSWITCH`
/// 让引导程序按切换通道的判定表放行装回较早的版本，重开改由引导程序按 `/R` 做。插件重开时会把参数接在启动器参数
/// 之后，引导程序不再当开关认，所以两项必须一起配。插件把它们带进造出的每一个 Update，外壳只在这里这样配，也只经
/// [`download_channel_switch`] 用：判定与重查都用自动检查的检查器。
fn switch_checker(
    app: &AppHandle,
    channel: Channel,
    endpoint: &str,
    record: ReleaseRecord,
) -> tauri_plugin_updater::Result<Updater> {
    channel_builder(app, channel, endpoint)?
        .version_comparator(strictly_older(record))
        .restart_after_install(false)
        .installer_args(["/R", "/CHANNELSWITCH"])
        .build()
}

/// 立即切换的比较器，与自动检查的比较器对称：清单给的版本严格旧于正在运行的版本才造出更新，按 semver 优先级比
/// （[`compare_versions`]），只差构建元数据的两个版本算同一版。判之前把插件交来的清单头存进 `record`，造不出更新时
/// 日志据它说清单此刻给的是哪一版。
fn strictly_older(record: ReleaseRecord) -> impl Fn(Version, RemoteRelease) -> bool + Send + Sync {
    move |current, release| {
        let older = compare_versions(&release.version, &current).is_lt();
        *record.lock().expect("记清单头的锁已中毒") = Some(release);
        older
    }
}

/// 偏好通道这次取到的可用清单头里，判定为可以切换时拼候选要用的几项。清单不签名，发布时间与更新说明只作显示。
#[derive(Debug, Clone, PartialEq, Eq)]
struct TargetHead {
    version: String,
    date: Option<i64>,
    notes: Option<String>,
}

/// 读出这次取清单要用的偏好与见过的版本（`read_check_plan`），并核对偏好比本包的通道慢：不慢时没有可以切换的目标，
/// 报 `update_not_available`。
async fn waiting_plan(facade: &Facade, current: &Version) -> Result<CheckPlan, CommandError> {
    let plan = read_check_plan(facade, current, channel_pubkey).await?;
    if channel_relation(plan.preference, plan.package) != ChannelRelation::Waiting {
        return Err(CommandError::new(
            code::UPDATE_NOT_AVAILABLE,
            format!(
                "更新通道 {} 不比当前版本所属的 {} 通道慢，没有可切换的版本",
                plan.preference.as_str(),
                plan.package.as_str()
            ),
        ));
    }
    Ok(plan)
}

/// 把这次取到的清单照 check_update 落进槽位（结论、各通道的结果与见过的版本，见 `conclude_fetched`），再按槽位此刻
/// 的内容判定（[`judge_switch`]）。偏好通道整次失败、或期间改了偏好时照检查报错（`update_check_failed`、
/// `update_source_stale`、`update_superseded`）。返回判定，以及偏好通道这次取到的可用清单头（没有时为 None）。
///
/// 清单头要在 `conclude_fetched` 之前取出：它收走各通道的结果，只交回槽位要的几项，比当前旧的清单头的更新说明不在其中。
/// 落槽位与判定在同一次加锁里做，判定读到的正是这次落下的结果。
async fn settle_and_judge(
    facade: &Facade,
    updater: &UpdaterState,
    plan: &CheckPlan,
    ticket: Generation,
    fetched: Vec<ChannelFetch<Update>>,
) -> Result<(SwitchJudgmentDto, Option<TargetHead>), CommandError> {
    let head = fetched
        .iter()
        .find(|fetch| fetch.channel == plan.preference)
        .and_then(|fetch| fetch.found.as_ref())
        .map(|found| TargetHead {
            version: found.head.version.to_string(),
            date: found.date,
            notes: found.notes.clone(),
        });
    let (heads, conclusion) =
        conclude_fetched(facade, &updater.slot, plan, ticket, fetched).await?;
    let mut slot = updater.slot();
    slot.settle_check(ticket, heads, conclusion)?;
    let judgment = judge_switch(&SwitchFacts {
        current: &plan.current,
        package: plan.package,
        preference: plan.preference,
        heads: slot.channel_heads(),
        auto_candidate: slot.available.is_some(),
        floors: release_floors(plan.package),
        seen: plan.seen_version(plan.preference),
        refused: slot.refused(),
    })
    .expect("偏好已核过比本包的通道慢，必有判定");
    Ok((judgment, head))
}

/// prepare_channel_switch 给出的候选：判定为可以切换时是偏好通道清单上的那一版（switch 为真，通道是目标通道，
/// 发布时间与更新说明取自清单头），否则为 None。`current` 是正在运行的版本。
fn switch_candidate(
    judgment: &SwitchJudgmentDto,
    head: Option<TargetHead>,
    current: &Version,
) -> Option<UpdateDto> {
    if judgment.state != SwitchState::Ready {
        return None;
    }
    let head = head.expect("判定为可以切换，说明偏好通道这次取到了可用的清单头");
    Some(UpdateDto {
        version: head.version,
        current_version: current.to_string(),
        notes: head.notes,
        date: head.date,
        channel: judgment.target_channel,
        switch: true,
    })
}

/// 立即切换前的检查与判定：与 check_update 同样取一次清单并落进槽位（结果照常记进更新信息），再按 [`judge_switch`]
/// 判定，可以切换时给出候选。判定结果不当错误报。
///
/// 不支持自更新报 `updater_unsupported`；有下载或安装进行中报 `update_busy`（检查本身不占忙碌标记，同 check_update，
/// 只是这时判出可以切换也下载不了）；偏好不比本包的通道慢报 `update_not_available`；检查本身的失败照 check_update 报。
#[tauri::command]
pub async fn prepare_channel_switch(
    app: AppHandle,
    facade: State<'_, Facade>,
    updater: State<'_, UpdaterState>,
) -> Result<SwitchPreparationDto, CommandError> {
    updater.require_supported()?;
    if updater.slot().is_busy() {
        return Err(SlotError::Busy.into());
    }
    // 先取号再读偏好，同 check_update：读完偏好之后才改的，号对不上，这次的结果落不进来。
    let ticket = updater.slot().generation();
    let plan = waiting_plan(&facade, &app.package_info().version).await?;
    let fetched = fetch_conclusion(&app, &plan).await?;
    let (judgment, head) = settle_and_judge(&facade, &updater, &plan, ticket, fetched).await?;
    tracing::info!(
        channel = judgment.target_channel.as_str(),
        state = ?judgment.state,
        version = ?judgment.version,
        "立即切换的判定"
    );
    let candidate = switch_candidate(&judgment, head, &plan.current);
    Ok(SwitchPreparationDto {
        judgment,
        candidate,
    })
}

/// 长任务：重查、重判之后下载 `expected_version` 的切换包并校验签名，进度与换源事件同 download_update（同一 task_id
/// 的 core-event），可经 `cancel_task(taskId)` 取消。
///
/// 分两步取包。先照 check_update 整套重查（只用自动检查的检查器）、落进槽位，按 [`judge_switch`] 重判：不是可以切换
/// 时按 [`switch_download_error`] 报；偏好通道此刻的版本不是 `expected_version`（界面上的候选已过时）报
/// `update_not_available`。再用 [`switch_checker`] 按 `channel_endpoints` 的先后单独问偏好通道，拿到版本等于
/// `expected_version` 的更新为止：自动检查的检查器只为比当前新的版本造出更新，重查时插件不会为这一版造出来。都没拿到时，
/// 有端点答了清单（期间清单变了）报 `update_not_available`，全都出错报 `update_check_failed`。
///
/// 换源之前问槽位（`ensure_switch_current`）；验过签的包先过载荷头关（[`vet_switch_download`]：没有切换能力位报
/// `update_switch_target_unsupported`，读不了本机数据报 `update_data_too_new`，两者都丢弃并记进被拒的版本），再收进
/// 槽位（`store_switch_download`）。重查、取包与取下载计划都看取消。有下载或安装进行中报 `update_busy`。
#[tauri::command]
pub async fn download_channel_switch(
    task_id: String,
    expected_version: String,
    app: AppHandle,
    facade: State<'_, Facade>,
    updater: State<'_, UpdaterState>,
    tasks: State<'_, TaskRegistry>,
) -> Result<UpdateDto, CommandError> {
    updater.require_supported()?;
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = async {
        // 同 download_update：同一时间只有一次下载或安装，改通道也要等它结束；守卫随这个块结束放掉。
        let _busy = updater.slot().try_begin_busy()?;
        let task = tasks.register(&task_id)?;
        let token = task.token();
        let ticket = updater.slot().generation();
        let plan = waiting_plan(&facade, &app.package_info().version).await?;
        let fetched = unless_cancelled(token, fetch_conclusion(&app, &plan)).await?;
        let (judgment, _) = settle_and_judge(&facade, &updater, &plan, ticket, fetched).await?;
        if let Some(err) = switch_download_error(&judgment) {
            return Err(err);
        }
        let target = judgment.target_channel;
        let head = judgment
            .version
            .as_deref()
            .expect("可以切换的判定必带清单头版本");
        if head != expected_version {
            return Err(CommandError::new(
                code::UPDATE_NOT_AVAILABLE,
                format!(
                    "{} 通道当前的版本是 {head}，不是要切换的 {expected_version}",
                    target.as_str()
                ),
            ));
        }

        let endpoints = channel_endpoints(target);
        let update = unless_cancelled(token, async {
            let mut answered = false;
            let mut failure = None;
            for endpoint in &endpoints {
                let record = ReleaseRecord::default();
                let checked = match switch_checker(&app, target, endpoint, Arc::clone(&record)) {
                    Ok(checker) => checker.check().await,
                    Err(err) => Err(err),
                };
                let offered = record
                    .lock()
                    .expect("记清单头的锁已中毒")
                    .take()
                    .map(|release| release.version.to_string());
                match checked {
                    Ok(Some(update)) if update.version == expected_version => return Ok(update),
                    Ok(_) => {
                        answered = true;
                        tracing::warn!(
                            endpoint,
                            channel = target.as_str(),
                            expected = %expected_version,
                            ?offered,
                            "重判之后再取清单，给出的已不是要切换的版本"
                        );
                    }
                    Err(err) => {
                        tracing::warn!(
                            endpoint,
                            channel = target.as_str(),
                            error = %err,
                            "取切换包的清单失败"
                        );
                        failure = Some(err);
                    }
                }
            }
            Err(match failure {
                Some(err) if !answered => updater_error(
                    code::UPDATE_CHECK_FAILED,
                    "取切换包的清单",
                    Some(endpoints.as_slice()),
                    err,
                ),
                _ => CommandError::new(
                    code::UPDATE_NOT_AVAILABLE,
                    format!(
                        "{} 通道的清单已不再提供 {expected_version}",
                        target.as_str()
                    ),
                ),
            })
        })
        .await?;

        let package = unless_cancelled(token, download_plan(&facade, &update)).await?;
        let gate = facade.read().await.download_gate().clone();
        let (bytes, source) = task
            .run(download_with_progress(
                &update,
                &package.sources,
                package.size,
                &gate,
                events.sink(),
                token,
                || {
                    updater
                        .slot()
                        .ensure_switch_current(ticket, &update.version)
                        .map_err(CommandError::from)
                },
            ))
            .await?;
        // 交给安装程序之前看载荷头：包不对、没有切换能力或读不了本机数据时在这里挡下，不进槽位。
        let bytes = vet_switch_download(
            &mut updater.slot(),
            ticket,
            &update.version,
            target,
            bytes,
            DATA_FORMAT,
        )?;
        let dto = UpdateDto {
            switch: true,
            ..update_dto(&update, target)
        };
        tracing::info!(
            version = %update.version,
            channel = target.as_str(),
            source = %source.name,
            size = bytes.len(),
            "切换包下载并校验完成"
        );
        updater
            .slot()
            .store_switch_download(ticket, update, target, bytes)?;
        Ok(dto)
    }
    .await;
    events.finish().await;
    outcome
}

/// 丢掉已下载、还没安装的切换包，返回之后的更新信息；没有切换包时什么都不做，普通更新包不动。有下载或安装进行中报
/// `update_busy`：正在安装的包不能从底下抽走。
#[tauri::command]
pub async fn cancel_channel_switch(
    app: AppHandle,
    facade: State<'_, Facade>,
    updater: State<'_, UpdaterState>,
) -> Result<UpdaterInfoDto, CommandError> {
    updater.require_supported()?;
    {
        let _busy = updater.slot().try_begin_busy()?;
        updater.slot().discard_switch_download();
    }
    Ok(info_now(&facade, &updater, &app.package_info().version).await)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::updater::UpdateIntent;

    const DATE: i64 = 1_762_761_600_000;

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    fn head(
        channel: Channel,
        state: ChannelHeadState,
        version: Option<&str>,
        date: Option<i64>,
    ) -> ChannelHeadDto {
        ChannelHeadDto {
            channel,
            state,
            version: version.map(str::to_owned),
            date,
        }
    }

    fn refusal(version: &str, channel: Channel, reason: RefusalReason) -> RefusedUpdateDto {
        RefusedUpdateDto {
            version: version.to_owned(),
            channel,
            reason,
            intent: UpdateIntent::Switch,
        }
    }

    fn floors(package: Channel, raw: &str) -> ReleaseFloors {
        parse_floors(Some(raw), package).unwrap()
    }

    /// 判定的一组输入，字段同 [`SwitchFacts`]，各自持有数据。
    #[derive(Clone)]
    struct Case {
        current: Version,
        package: Channel,
        preference: Channel,
        heads: Vec<ChannelHeadDto>,
        auto_candidate: bool,
        floors: Result<ReleaseFloors, FloorsError>,
        seen: Option<Version>,
        refused: Vec<RefusedUpdateDto>,
    }

    impl Case {
        /// 预览版 1.0.0-dev.60 等测试版：测试版清单是 beta.4，正式版还没有发布；出厂底线是 beta.3、正式版为 null。
        fn waiting_for_beta() -> Self {
            Case {
                current: v("1.0.0-dev.60"),
                package: Channel::Dev,
                preference: Channel::Beta,
                heads: vec![
                    head(
                        Channel::Beta,
                        ChannelHeadState::Published,
                        Some("1.0.0-beta.4"),
                        Some(DATE),
                    ),
                    head(Channel::Stable, ChannelHeadState::NotPublished, None, None),
                ],
                auto_candidate: false,
                floors: Ok(floors(
                    Channel::Dev,
                    r#"{"beta":"1.0.0-beta.3","stable":null}"#,
                )),
                seen: None,
                refused: Vec::new(),
            }
        }

        fn facts(&self) -> SwitchFacts<'_> {
            SwitchFacts {
                current: &self.current,
                package: self.package,
                preference: self.preference,
                heads: &self.heads,
                auto_candidate: self.auto_candidate,
                floors: self.floors.as_ref(),
                seen: self.seen.as_ref(),
                refused: &self.refused,
            }
        }

        fn judge(&self) -> Option<SwitchJudgmentDto> {
            judge_switch(&self.facts())
        }

        /// 判定的状态与版本；关系不是等待时为 None。
        fn verdict(&self) -> Option<(SwitchState, Option<String>)> {
            self.judge()
                .map(|judgment| (judgment.state, judgment.version))
        }

        fn with_beta_head(mut self, state: ChannelHeadState, version: Option<&str>) -> Self {
            self.heads[0] = head(Channel::Beta, state, version, Some(DATE));
            self
        }
    }

    fn state_of(case: &Case) -> SwitchState {
        case.judge().expect("等待中必有判定").state
    }

    /// 偏好就是本包的通道、或比本包快时不给判定，不论槽位里有什么。
    #[test]
    fn only_a_waiting_preference_is_judged() {
        for (current, package, preference) in [
            ("1.0.0-dev.60", Channel::Dev, Channel::Dev),
            ("1.0.0-beta.4", Channel::Beta, Channel::Beta),
            ("1.0.0", Channel::Stable, Channel::Stable),
            ("1.0.0-beta.4", Channel::Beta, Channel::Dev),
            ("1.0.0", Channel::Stable, Channel::Beta),
            ("1.0.0", Channel::Stable, Channel::Dev),
        ] {
            let case = Case {
                current: v(current),
                package,
                preference,
                ..Case::waiting_for_beta()
            };
            assert_eq!(case.judge(), None, "{current} 偏好 {preference:?}");
        }
        let waiting = Case::waiting_for_beta().judge().unwrap();
        assert_eq!(
            waiting,
            SwitchJudgmentDto {
                target_channel: Channel::Beta,
                state: SwitchState::Ready,
                version: Some("1.0.0-beta.4".to_owned()),
                date: Some(DATE),
            }
        );
    }

    /// 没取过偏好通道的清单、取失败、全都旧于本机记录、还没有发布：各自的状态，版本与日期照抄那一项。
    #[test]
    fn the_preferred_channel_result_decides_before_any_version_rule() {
        let none_yet = Case {
            heads: Vec::new(),
            ..Case::waiting_for_beta()
        };
        assert_eq!(
            none_yet.judge(),
            Some(SwitchJudgmentDto {
                target_channel: Channel::Beta,
                state: SwitchState::Unknown,
                version: None,
                date: None,
            })
        );
        let only_stable = Case {
            heads: vec![head(
                Channel::Stable,
                ChannelHeadState::NotPublished,
                None,
                None,
            )],
            ..Case::waiting_for_beta()
        };
        assert_eq!(only_stable.verdict(), Some((SwitchState::Unknown, None)));

        let failed = Case::waiting_for_beta().with_beta_head(ChannelHeadState::Failed, None);
        assert_eq!(failed.verdict(), Some((SwitchState::CheckFailed, None)));
        let stale =
            Case::waiting_for_beta().with_beta_head(ChannelHeadState::Stale, Some("1.0.0-beta.2"));
        assert_eq!(
            stale.judge(),
            Some(SwitchJudgmentDto {
                target_channel: Channel::Beta,
                state: SwitchState::CheckFailed,
                version: Some("1.0.0-beta.2".to_owned()),
                date: Some(DATE),
            })
        );
        let missing = Case::waiting_for_beta().with_beta_head(ChannelHeadState::NotPublished, None);
        assert_eq!(missing.verdict(), Some((SwitchState::NotPublished, None)));
    }

    /// 已发布时逐条：不严格旧于当前或有自动更新候选为已追上；底线读不出、低于底线或见过的版本为低于底线；
    /// 本次会话拒过的按原因；其余可以切换。等于底线、等于见过的版本都不算低于。
    #[test]
    fn a_published_target_is_judged_rule_by_rule() {
        let base = Case::waiting_for_beta;
        let beta4 = Some("1.0.0-beta.4".to_owned());
        let cases: Vec<(&str, Case, SwitchState)> = vec![
            ("基准", base(), SwitchState::Ready),
            (
                "测试版已发出比当前新的版本",
                base().with_beta_head(ChannelHeadState::Published, Some("1.0.1-beta.1")),
                SwitchState::CaughtUp,
            ),
            (
                "这次检查挑出了自动更新候选",
                Case {
                    auto_candidate: true,
                    ..base()
                },
                SwitchState::CaughtUp,
            ),
            (
                "没有出厂底线",
                Case {
                    floors: Err(FloorsError::Missing),
                    ..base()
                },
                SwitchState::BelowFloor,
            ),
            (
                "出厂底线不成形",
                Case {
                    floors: Err(FloorsError::NotJson("EOF".to_owned())),
                    ..base()
                },
                SwitchState::BelowFloor,
            ),
            (
                "低于出厂底线",
                Case {
                    floors: Ok(floors(
                        Channel::Dev,
                        r#"{"beta":"1.0.0-beta.5","stable":null}"#,
                    )),
                    ..base()
                },
                SwitchState::BelowFloor,
            ),
            (
                "等于出厂底线",
                Case {
                    floors: Ok(floors(
                        Channel::Dev,
                        r#"{"beta":"1.0.0-beta.4","stable":null}"#,
                    )),
                    ..base()
                },
                SwitchState::Ready,
            ),
            (
                "出厂底线为 null",
                Case {
                    floors: Ok(floors(Channel::Dev, r#"{"beta":null,"stable":null}"#)),
                    ..base()
                },
                SwitchState::Ready,
            ),
            (
                "低于见过的版本",
                Case {
                    seen: Some(v("1.0.0-beta.5")),
                    ..base()
                },
                SwitchState::BelowFloor,
            ),
            (
                "等于见过的版本",
                Case {
                    seen: Some(v("1.0.0-beta.4")),
                    ..base()
                },
                SwitchState::Ready,
            ),
            (
                "拒过：读不了本机数据",
                Case {
                    refused: vec![refusal(
                        "1.0.0-beta.4",
                        Channel::Beta,
                        RefusalReason::DataTooNew,
                    )],
                    ..base()
                },
                SwitchState::DataTooNew,
            ),
            (
                "拒过：没有切换能力",
                Case {
                    refused: vec![refusal(
                        "1.0.0-beta.4",
                        Channel::Beta,
                        RefusalReason::TargetUnsupported,
                    )],
                    ..base()
                },
                SwitchState::TargetUnsupported,
            ),
            (
                "拒过的版本只差构建元数据，算同一版",
                Case {
                    refused: vec![refusal(
                        "1.0.0-beta.4+ci.7",
                        Channel::Beta,
                        RefusalReason::DataTooNew,
                    )],
                    ..base()
                },
                SwitchState::DataTooNew,
            ),
            (
                "拒过的是别的版本、别的通道或没能保存偏好",
                Case {
                    refused: vec![
                        refusal("1.0.0-beta.3", Channel::Beta, RefusalReason::DataTooNew),
                        refusal("1.0.0", Channel::Stable, RefusalReason::TargetUnsupported),
                        refusal(
                            "1.0.0-beta.4",
                            Channel::Beta,
                            RefusalReason::PreferenceUnsaved,
                        ),
                    ],
                    ..base()
                },
                SwitchState::Ready,
            ),
        ];
        for (name, case, expected) in cases {
            let shown = case.heads[0].version.clone();
            assert_eq!(case.verdict(), Some((expected, shown)), "{name}");
        }
        assert_eq!(base().heads[0].version, beta4);
    }

    /// 命中即停的先后：已追上先于底线，底线先于被拒，读不了数据先于没有切换能力；取清单失败时有自动更新候选也是
    /// 检查失败。
    #[test]
    fn the_rules_apply_in_order() {
        let below_and_refused = Case {
            seen: Some(v("1.0.0-beta.9")),
            refused: vec![refusal(
                "1.0.0-beta.4",
                Channel::Beta,
                RefusalReason::DataTooNew,
            )],
            ..Case::waiting_for_beta()
        };
        assert_eq!(state_of(&below_and_refused), SwitchState::BelowFloor);
        let no_floors_and_refused = Case {
            floors: Err(FloorsError::Missing),
            ..below_and_refused.clone()
        };
        assert_eq!(state_of(&no_floors_and_refused), SwitchState::BelowFloor);
        let caught_up_and_below = Case {
            auto_candidate: true,
            ..below_and_refused.clone()
        };
        assert_eq!(state_of(&caught_up_and_below), SwitchState::CaughtUp);
        let refused_twice = Case {
            refused: vec![
                refusal(
                    "1.0.0-beta.4",
                    Channel::Beta,
                    RefusalReason::TargetUnsupported,
                ),
                refusal("1.0.0-beta.4", Channel::Beta, RefusalReason::DataTooNew),
            ],
            ..Case::waiting_for_beta()
        };
        assert_eq!(state_of(&refused_twice), SwitchState::DataTooNew);
        let failed_with_candidate = Case {
            auto_candidate: true,
            ..Case::waiting_for_beta().with_beta_head(ChannelHeadState::Failed, None)
        };
        assert_eq!(state_of(&failed_with_candidate), SwitchState::CheckFailed);
    }

    /// 例子：预览版 dev.60 等测试版时目标是 beta.4；测试版 beta.4 等正式版、正式版还没发布时为还没有发布；
    /// 预览版 1.1.0-dev.61 等正式版时目标是 1.0.0。
    #[test]
    fn worked_examples() {
        let dev60 = Case::waiting_for_beta();
        assert_eq!(
            dev60.verdict(),
            Some((SwitchState::Ready, Some("1.0.0-beta.4".to_owned())))
        );

        let beta4 = Case {
            current: v("1.0.0-beta.4"),
            package: Channel::Beta,
            preference: Channel::Stable,
            heads: vec![head(
                Channel::Stable,
                ChannelHeadState::NotPublished,
                None,
                None,
            )],
            floors: Ok(floors(Channel::Beta, r#"{"stable":null}"#)),
            ..Case::waiting_for_beta()
        };
        assert_eq!(beta4.verdict(), Some((SwitchState::NotPublished, None)));

        let dev61 = Case {
            current: v("1.1.0-dev.61"),
            package: Channel::Dev,
            preference: Channel::Stable,
            heads: vec![head(
                Channel::Stable,
                ChannelHeadState::Published,
                Some("1.0.0"),
                Some(DATE),
            )],
            floors: Ok(floors(
                Channel::Dev,
                r#"{"beta":"1.0.0-beta.4","stable":null}"#,
            )),
            ..Case::waiting_for_beta()
        };
        assert_eq!(
            dev61.judge(),
            Some(SwitchJudgmentDto {
                target_channel: Channel::Stable,
                state: SwitchState::Ready,
                version: Some("1.0.0".to_owned()),
                date: Some(DATE),
            })
        );
        // 正式版 1.1.0 发布之后它比 1.1.0-dev.61 新：已追上，走普通更新。
        let released = Case {
            heads: vec![head(
                Channel::Stable,
                ChannelHeadState::Published,
                Some("1.1.0"),
                Some(DATE),
            )],
            ..dev61
        };
        assert_eq!(state_of(&released), SwitchState::CaughtUp);
    }

    /// 逐条读规则写成的对照：每条规则是一个布尔与它的状态，取第一个为真的；比较直接用 semver 的优先级比较。
    fn reference(facts: &SwitchFacts<'_>) -> Option<SwitchJudgmentDto> {
        let target = facts.preference;
        if !target.is_slower_than(facts.package) {
            return None;
        }
        let found = facts.heads.iter().find(|head| head.channel == target);
        let out = |state| {
            Some(SwitchJudgmentDto {
                target_channel: target,
                state,
                version: found.and_then(|head| head.version.clone()),
                date: found.and_then(|head| head.date),
            })
        };
        let Some(found) = found else {
            return out(SwitchState::Unknown);
        };
        match found.state {
            ChannelHeadState::Failed | ChannelHeadState::Stale => {
                return out(SwitchState::CheckFailed)
            }
            ChannelHeadState::NotPublished => return out(SwitchState::NotPublished),
            ChannelHeadState::Published => {}
        }
        let h = v(found.version.as_deref().unwrap());
        let older = |a: &Version, b: &Version| a.cmp_precedence(b) == std::cmp::Ordering::Less;
        let same = |text: &str| v(text).cmp_precedence(&h) == std::cmp::Ordering::Equal;
        let floor = match facts.floors {
            Ok(floors) => floors.of(target).unwrap(),
            Err(_) => None,
        };
        let rules = [
            (
                !older(&h, facts.current) || facts.auto_candidate,
                SwitchState::CaughtUp,
            ),
            (facts.floors.is_err(), SwitchState::BelowFloor),
            (
                floor.is_some_and(|floor| older(&h, floor)),
                SwitchState::BelowFloor,
            ),
            (
                facts.seen.is_some_and(|seen| older(&h, seen)),
                SwitchState::BelowFloor,
            ),
            (
                facts.refused.iter().any(|entry| {
                    entry.channel == target
                        && entry.reason == RefusalReason::DataTooNew
                        && same(&entry.version)
                }),
                SwitchState::DataTooNew,
            ),
            (
                facts.refused.iter().any(|entry| {
                    entry.channel == target
                        && entry.reason == RefusalReason::TargetUnsupported
                        && same(&entry.version)
                }),
                SwitchState::TargetUnsupported,
            ),
        ];
        out(rules
            .into_iter()
            .find(|(hit, _)| *hit)
            .map_or(SwitchState::Ready, |(_, state)| state))
    }

    const CHANNELS: [Channel; 3] = [Channel::Dev, Channel::Beta, Channel::Stable];
    /// 序号与补丁号：含 0、1 与超出双精度整数范围的 2^53+1。
    const NUMBERS: [u64; 5] = [0, 1, 2, 7, (1 << 53) + 1];

    /// `channel` 形状的随机版本，核心号只在少数几个里取，好让不同通道的版本常常同号、先后交错。
    fn random_version(rng: &mut fastrand::Rng, channel: Channel) -> String {
        let (major, minor) = [(1, 0), (1, 1), (2, 0)][rng.usize(..3)];
        let number = NUMBERS[rng.usize(..NUMBERS.len())];
        let core = match channel {
            Channel::Stable => format!("{major}.{minor}.{number}"),
            _ => format!("{major}.{minor}.0"),
        };
        let text = match channel {
            Channel::Dev => format!("{core}-dev.{number}"),
            Channel::Beta => format!("{core}-beta.{number}"),
            Channel::Stable => core,
        };
        if rng.u8(..8) == 0 {
            format!("{text}+ci.{}", rng.u8(..3))
        } else {
            text
        }
    }

    fn random_case(rng: &mut fastrand::Rng) -> Case {
        let package = CHANNELS[rng.usize(..3)];
        let preference = CHANNELS[rng.usize(..3)];
        let mut heads = Vec::new();
        for channel in CHANNELS {
            if rng.u8(..5) == 0 {
                continue;
            }
            let state = [
                ChannelHeadState::Published,
                ChannelHeadState::Published,
                ChannelHeadState::NotPublished,
                ChannelHeadState::Stale,
                ChannelHeadState::Failed,
            ][rng.usize(..5)];
            let version = match state {
                ChannelHeadState::Published | ChannelHeadState::Stale => {
                    Some(random_version(rng, channel))
                }
                ChannelHeadState::Failed if rng.bool() => Some(random_version(rng, channel)),
                _ => None,
            };
            heads.push(ChannelHeadDto {
                channel,
                state,
                version,
                date: rng.bool().then(|| rng.i64(0..DATE)),
            });
        }
        let floors = match rng.u8(..6) {
            0 => Err(FloorsError::Missing),
            1 => Err(FloorsError::NotJson("EOF".to_owned())),
            _ => Ok(ReleaseFloors {
                floors: slower_channels(package)
                    .iter()
                    .map(|&channel| {
                        let floor = rng.bool().then(|| v(&random_version(rng, channel)));
                        (channel, floor)
                    })
                    .collect(),
            }),
        };
        let target_head = heads
            .iter()
            .find(|head| head.channel == preference)
            .and_then(|head| head.version.clone());
        let refused = (0..rng.usize(..4))
            .map(|_| {
                let channel = if rng.bool() {
                    preference
                } else {
                    CHANNELS[rng.usize(..3)]
                };
                let version = match &target_head {
                    Some(version) if channel == preference && rng.bool() => version.clone(),
                    _ => random_version(rng, channel),
                };
                RefusedUpdateDto {
                    version,
                    channel,
                    reason: [
                        RefusalReason::DataTooNew,
                        RefusalReason::TargetUnsupported,
                        RefusalReason::PreferenceUnsaved,
                    ][rng.usize(..3)],
                    intent: if rng.bool() {
                        UpdateIntent::Switch
                    } else {
                        UpdateIntent::Update
                    },
                }
            })
            .collect();
        Case {
            current: v(&random_version(rng, package)),
            package,
            preference,
            heads,
            auto_candidate: rng.u8(..4) == 0,
            floors,
            seen: rng.bool().then(|| v(&random_version(rng, preference))),
            refused,
        }
    }

    /// 固定种子随机生成三条线的版本与槽位状态，判定与逐条读规则的对照逐条相同；每种状态都真的走到过。
    #[test]
    fn random_cases_match_the_rules_read_one_by_one() {
        let mut rng = fastrand::Rng::with_seed(0x5717_c0de);
        let mut reached = std::collections::HashMap::new();
        for step in 0..20_000 {
            let case = random_case(&mut rng);
            let judged = case.judge();
            assert_eq!(judged, reference(&case.facts()), "第 {step} 组");
            let key = judged.map(|judgment| format!("{:?}", judgment.state));
            *reached.entry(key).or_insert(0) += 1;
        }
        for state in [
            "Unknown",
            "Ready",
            "NotPublished",
            "BelowFloor",
            "CaughtUp",
            "DataTooNew",
            "TargetUnsupported",
            "CheckFailed",
        ] {
            let count = reached.get(&Some(state.to_owned())).copied().unwrap_or(0);
            assert!(count >= 20, "{state} 只出现 {count} 次");
        }
        assert!(reached.get(&None).copied().unwrap_or(0) >= 20);
    }

    /// 每种本包通道认的键集合，顺序不论；值为 null 或属于这个键所指通道的版本。
    #[test]
    fn floors_take_exactly_the_slower_channels() {
        let dev = floors(Channel::Dev, r#"{"beta":"1.0.0-beta.3","stable":null}"#);
        assert_eq!(dev.of(Channel::Beta), Some(Some(&v("1.0.0-beta.3"))));
        assert_eq!(dev.of(Channel::Stable), Some(None));
        assert_eq!(dev.of(Channel::Dev), None);
        let reordered = floors(Channel::Dev, r#"{ "stable": "1.0.0", "beta": null }"#);
        assert_eq!(reordered.of(Channel::Beta), Some(None));
        assert_eq!(reordered.of(Channel::Stable), Some(Some(&v("1.0.0"))));

        let beta = floors(Channel::Beta, r#"{"stable":"1.0.0"}"#);
        assert_eq!(beta.of(Channel::Stable), Some(Some(&v("1.0.0"))));
        assert_eq!(beta.of(Channel::Beta), None);
        assert_eq!(beta.of(Channel::Dev), None);
        assert_eq!(
            floors(Channel::Beta, r#"{"stable":null}"#).of(Channel::Stable),
            Some(None)
        );

        let stable = floors(Channel::Stable, "{}");
        for channel in CHANNELS {
            assert_eq!(stable.of(channel), None);
        }
    }

    #[test]
    fn floors_with_the_wrong_keys_are_refused() {
        let wrong = |package, raw, expected: &[Channel], found: &[&str]| {
            assert_eq!(
                parse_floors(Some(raw), package),
                Err(FloorsError::WrongKeys {
                    expected: expected.to_vec(),
                    found: found.iter().map(|key| (*key).to_owned()).collect(),
                }),
                "{raw}"
            );
        };
        let dev = [Channel::Beta, Channel::Stable];
        wrong(
            Channel::Dev,
            r#"{"beta":null,"stable":null,"dev":null}"#,
            &dev,
            &["beta", "dev", "stable"],
        );
        wrong(Channel::Dev, r#"{"beta":null}"#, &dev, &["beta"]);
        wrong(Channel::Dev, "{}", &dev, &[]);
        wrong(
            Channel::Dev,
            r#"{"beta":null,"Stable":null}"#,
            &dev,
            &["Stable", "beta"],
        );
        wrong(
            Channel::Beta,
            r#"{"stable":null,"beta":null}"#,
            &[Channel::Stable],
            &["beta", "stable"],
        );
        wrong(Channel::Beta, "{}", &[Channel::Stable], &[]);
        wrong(Channel::Stable, r#"{"stable":null}"#, &[], &["stable"]);
    }

    #[test]
    fn floors_with_a_value_of_another_shape_are_refused() {
        for (package, raw, channel, value) in [
            (
                Channel::Dev,
                r#"{"beta":"1.0.0","stable":null}"#,
                Channel::Beta,
                r#""1.0.0""#,
            ),
            (
                Channel::Dev,
                r#"{"beta":"1.0.0-dev.3","stable":null}"#,
                Channel::Beta,
                r#""1.0.0-dev.3""#,
            ),
            (
                Channel::Dev,
                r#"{"beta":null,"stable":"1.0.0-beta.3"}"#,
                Channel::Stable,
                r#""1.0.0-beta.3""#,
            ),
            (
                Channel::Beta,
                r#"{"stable":"1.0.0-rc.1"}"#,
                Channel::Stable,
                r#""1.0.0-rc.1""#,
            ),
            (
                Channel::Beta,
                r#"{"stable":"beta.3"}"#,
                Channel::Stable,
                r#""beta.3""#,
            ),
            (Channel::Beta, r#"{"stable":3}"#, Channel::Stable, "3"),
            (Channel::Beta, r#"{"stable":""}"#, Channel::Stable, r#""""#),
        ] {
            assert_eq!(
                parse_floors(Some(raw), package),
                Err(FloorsError::BadVersion {
                    channel,
                    value: value.to_owned()
                }),
                "{raw}"
            );
        }
    }

    #[test]
    fn floors_that_are_not_a_json_object_are_refused() {
        for raw in [
            "",
            "  ",
            "{beta:null}",
            r#"{"stable":null"#,
            "null",
            "[]",
            r#""{}""#,
        ] {
            assert!(
                matches!(
                    parse_floors(Some(raw), Channel::Beta),
                    Err(FloorsError::NotJson(_))
                ),
                "{raw:?}"
            );
        }
        assert_eq!(parse_floors(None, Channel::Dev), Err(FloorsError::Missing));
        assert_eq!(
            parse_floors(None, Channel::Stable),
            Err(FloorsError::Missing)
        );
    }

    /// 只解析一次：之后每次交回的是同一份结果。
    #[test]
    fn release_floors_are_parsed_once() {
        let first = release_floors(Channel::Dev);
        let again = release_floors(Channel::Dev);
        match (first, again) {
            (Ok(a), Ok(b)) => assert!(std::ptr::eq(a, b)),
            (Err(a), Err(b)) => assert!(std::ptr::eq(a, b)),
            _ => panic!("两次结果不同"),
        }
    }

    /// 下载开头的判定逐个映射到错误码；被拒的两种带 `{version, channel}`。
    #[test]
    fn download_errors_follow_the_judgment() {
        let judgment = |state, version: Option<&str>| SwitchJudgmentDto {
            target_channel: Channel::Beta,
            state,
            version: version.map(str::to_owned),
            date: None,
        };
        assert!(
            switch_download_error(&judgment(SwitchState::Ready, Some("1.0.0-beta.4"))).is_none()
        );
        let detail = json!({ "version": "1.0.0-beta.4", "channel": "beta" });
        for (state, version, code, detail) in [
            (
                SwitchState::NotPublished,
                None,
                code::UPDATE_NOT_AVAILABLE,
                None,
            ),
            (
                SwitchState::CaughtUp,
                Some("1.0.1-beta.1"),
                code::UPDATE_NOT_AVAILABLE,
                None,
            ),
            (
                SwitchState::BelowFloor,
                Some("1.0.0-beta.4"),
                code::UPDATE_BELOW_FLOOR,
                None,
            ),
            (
                SwitchState::DataTooNew,
                Some("1.0.0-beta.4"),
                code::UPDATE_DATA_TOO_NEW,
                Some(detail.clone()),
            ),
            (
                SwitchState::TargetUnsupported,
                Some("1.0.0-beta.4"),
                code::UPDATE_SWITCH_TARGET_UNSUPPORTED,
                Some(detail.clone()),
            ),
            (SwitchState::Unknown, None, code::UPDATE_NOT_AVAILABLE, None),
            (
                SwitchState::CheckFailed,
                Some("1.0.0-beta.2"),
                code::UPDATE_NOT_AVAILABLE,
                None,
            ),
        ] {
            let err = switch_download_error(&judgment(state, version))
                .unwrap_or_else(|| panic!("{state:?} 应报错"));
            assert_eq!((err.code, err.detail), (code, detail), "{state:?}");
        }
    }

    /// 立即切换的比较器只认严格旧于当前版本的清单，按 semver 优先级比：相等、更新、只差构建元数据的都不造更新。
    /// 不管认不认，交来的清单头都记下。
    #[test]
    fn the_switch_comparator_takes_only_strictly_older_versions() {
        let release = |version: &str| RemoteRelease {
            version: v(version),
            notes: None,
            pub_date: None,
            data: tauri_plugin_updater::RemoteReleaseInner::Dynamic(
                tauri_plugin_updater::ReleaseManifestPlatform {
                    url: tauri::Url::parse("https://petalfall.org/updates/beta/installer.exe")
                        .unwrap(),
                    signature: "sig".to_owned(),
                },
            ),
        };
        let current = v("1.0.0-dev.12");
        for (offered, older) in [
            ("1.0.0-beta.4", true),
            ("1.0.0-dev.11", true),
            ("1.0.0-dev.11+ci.3", true),
            ("0.9.9", true),
            ("1.0.0-dev.12", false),
            ("1.0.0-dev.12+ci.7", false),
            ("1.0.0-dev.13", false),
            ("1.0.0", false),
            ("1.1.0-beta.1", false),
        ] {
            let record = ReleaseRecord::default();
            let comparator = strictly_older(Arc::clone(&record));
            assert_eq!(
                comparator(current.clone(), release(offered)),
                older,
                "{offered}"
            );
            let recorded = record.lock().unwrap().take().expect("比较器没记下清单头");
            assert_eq!(recorded.version, v(offered), "{offered}");
        }
    }

    /// `source` 里签名行以 `signature` 开头的顶层函数，从签名行到收尾那一行 `}`。
    fn top_level_fn(source: &str, signature: &str) -> String {
        let mut body = Vec::new();
        for line in source
            .lines()
            .skip_while(|line| !line.starts_with(signature))
        {
            body.push(line);
            if line.trim_end() == "}" {
                break;
            }
        }
        assert!(!body.is_empty(), "找不到 {signature}");
        body.join("\n")
    }

    /// 换通道的安装参数与「装完不由插件重开」只配在切换检查器上：插件把它们带进造出的每一个 Update，配到别的检查器
    /// 上，普通更新也会按切换通道去装。切换检查器从带通道公钥的构建器起步，只经下载切换包的命令用，判定与重查都用
    /// 自动检查的检查器。要 AppHandle，单测里造不出来，钉住源码。
    #[test]
    fn only_the_switch_download_uses_the_switch_checker() {
        let (source, _) = include_str!("update_switch.rs")
            .split_once("#[cfg(test)]")
            .unwrap();
        let code = source
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");

        let checker = top_level_fn(&code, "fn switch_checker(");
        for needle in [
            "channel_builder(app, channel, endpoint)?",
            ".version_comparator(strictly_older(record))",
            ".restart_after_install(false)",
            r#".installer_args(["/R", "/CHANNELSWITCH"])"#,
        ] {
            assert!(checker.contains(needle), "{needle}\n{checker}");
        }

        let download = top_level_fn(&code, "pub async fn download_channel_switch(");
        assert_eq!(download.matches("switch_checker(").count(), 1, "{download}");
        assert_eq!(
            code.matches("switch_checker(").count(),
            2,
            "定义一处，下载切换包的命令里调用一处"
        );
        // 重查与取下载计划要看取消，否则取消要等清单端点各自超时。
        for step in [
            "unless_cancelled(token, fetch_conclusion(&app, &plan)).await?",
            "unless_cancelled(token, download_plan(&facade, &update)).await?",
        ] {
            assert!(download.contains(step), "{step}\n{download}");
        }
    }

    /// 只有可以切换的判定带候选：偏好通道清单上的那一版，switch 为真、通道为目标通道，发布时间与更新说明取自清单头。
    #[test]
    fn only_a_ready_judgment_comes_with_a_candidate() {
        let current = v("1.0.0-dev.60");
        let head = || {
            Some(TargetHead {
                version: "1.0.0-beta.4".to_owned(),
                date: Some(DATE),
                notes: Some("修复若干问题".to_owned()),
            })
        };
        let judgment = |state| SwitchJudgmentDto {
            target_channel: Channel::Beta,
            state,
            version: Some("1.0.0-beta.4".to_owned()),
            date: Some(DATE),
        };
        assert_eq!(
            switch_candidate(&judgment(SwitchState::Ready), head(), &current),
            Some(UpdateDto {
                version: "1.0.0-beta.4".to_owned(),
                current_version: "1.0.0-dev.60".to_owned(),
                notes: Some("修复若干问题".to_owned()),
                date: Some(DATE),
                channel: Channel::Beta,
                switch: true,
            })
        );
        for state in [
            SwitchState::Unknown,
            SwitchState::NotPublished,
            SwitchState::BelowFloor,
            SwitchState::CaughtUp,
            SwitchState::DataTooNew,
            SwitchState::TargetUnsupported,
            SwitchState::CheckFailed,
        ] {
            assert_eq!(
                switch_candidate(&judgment(state), head(), &current),
                None,
                "{state:?}"
            );
        }
    }
}
