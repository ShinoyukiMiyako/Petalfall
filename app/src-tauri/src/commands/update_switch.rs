//! 立即切换到更慢的通道：偏好比本包的通道慢（关系为等待）时，不等偏好的通道追上来，直接装上它清单上此刻的版本。
//!
//! 目标永远是偏好通道清单上此刻的那一版，不能挑任意旧版本；它严格旧于正在运行的版本，所以自动更新那条路
//! （只认严格更新的版本）碰不到它，要另走一条：判定、下载、收包、安装各有自己的关卡。
//!
//! - 判定只读槽位与配置，不发请求：目标通道最近一次取清单的结果、有没有自动更新候选、出厂底线、见过的版本与本次会话
//!   被拒的版本，按固定的先后得出一个状态（[`judge_switch`]）。
//! - 出厂底线是构建时写进包里的、比本包慢的各通道当时验过签的最高版本；装上这个包之后、第一次检查之前，见过的版本
//!   可能还是空的，底线补上这一段（[`release_floors`]）。

use std::fmt;
use std::sync::OnceLock;

use petalfall_core::release::order::{compare_versions, Channel};
use semver::Version;
use serde_json::{json, Value};
use tauri::{AppHandle, State};

use crate::commands::error::{code, CommandError};
use crate::commands::update_channels::channel_relation;
use crate::commands::updater::{
    ChannelHeadDto, ChannelHeadState, ChannelRelation, RefusalReason, RefusedUpdateDto,
    SwitchJudgmentDto, SwitchPreparationDto, SwitchState, UpdateDto, UpdaterInfoDto, UpdaterState,
};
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

/// 三条切换命令还没接上时统一报的错：调用方拿到的是明确的失败，不会被当成某种判定。
fn not_wired(command: &str) -> CommandError {
    CommandError::new(
        code::UPDATE_NOT_AVAILABLE,
        format!("{command} 尚未接入，立即切换暂不可用"),
    )
}

/// 立即切换前的检查与判定：与 check_update 同样取一次清单并落进槽位，再按 [`judge_switch`] 判定，ready 时给出候选。
#[tauri::command]
pub async fn prepare_channel_switch(
    app: AppHandle,
    facade: State<'_, Facade>,
    updater: State<'_, UpdaterState>,
) -> Result<SwitchPreparationDto, CommandError> {
    let _ = (app, facade, updater);
    Err(not_wired("prepare_channel_switch"))
}

/// 重查、重判之后下载 `expected_version` 的切换包并核对载荷头，收进槽位。
#[tauri::command]
pub async fn download_channel_switch(
    task_id: String,
    expected_version: String,
    app: AppHandle,
    facade: State<'_, Facade>,
    updater: State<'_, UpdaterState>,
    tasks: State<'_, TaskRegistry>,
) -> Result<UpdateDto, CommandError> {
    let _ = (task_id, expected_version, app, facade, updater, tasks);
    Err(not_wired("download_channel_switch"))
}

/// 丢掉已下载、还没安装的切换包，返回之后的更新信息。
#[tauri::command]
pub async fn cancel_channel_switch(
    app: AppHandle,
    facade: State<'_, Facade>,
    updater: State<'_, UpdaterState>,
) -> Result<UpdaterInfoDto, CommandError> {
    let _ = (app, facade, updater);
    Err(not_wired("cancel_channel_switch"))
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
}
