//! 插件清单 `petalfall-plugin.json`：字段、约束与拒装规则。
//!
//! 清单规则（冻结）：
//!
//! | 字段 | 规则 |
//! | --- | --- |
//! | `manifest_version` | 必填，必须是整数 1，永不升 |
//! | `id` | 见 [`PluginId`] |
//! | `name` | 1 至 32 个字符；`description` 1 至 200 个字符；纯文本，不含控制字符（`description` 也不许换行）、不含双向文字控制符（U+202A 至 U+202E、U+2066 至 U+2069） |
//! | 禁用词 | `name` 与每个 `authors[].name` 里不得出现：产品的简体、繁体中文名与英文名（`petalfall_base::brand::APP_NAME`、`APP_NAME_ZH_TW`、`APP_NAME_EN`）、`官方`、`系统`、`系統`、`安全中心`、`客服`、`微软`、`微軟`、`Microsoft`、`Mojang`。比对前先把全角 ASCII（U+FF01 至 U+FF5E）换成半角、转小写、去掉非字母数字，再按子串找 |
//! | `version` | `semver::Version`，不许带构建元数据 |
//! | `api` | 正整数 |
//! | `experimental` | 可缺省；字符串数组，每项形如能力名（`^[a-z][a-z0-9_.]{0,63}$`）；是否可用由 [`check_compatible`] 判 |
//! | `main`、`icon` | 可缺省；[`PackagePath`]，`main` 以 `.js` 结尾，`icon` 以 `.png` 结尾 |
//! | `authors` | 可缺省；`[{name, url?}]`，至多 8 项，`url` 只收 https |
//! | `license` | 必填，SPDX 表达式的字面形状：1 至 64 字节，只含 `[A-Za-z0-9.+-]`、空格与括号（是否开源由索引审核，不在这里） |
//! | `repository` | 可缺省，只收 https |
//! | `contributes` | 可缺省；只认 `commands`、`instance_panels`、`settings` 三个键，别的键判 `UnknownContribution` |
//! | `commands` | 至多 32 项；`id` 唯一；`title` 1 至 40 字；`keywords` 至多 8 个、每个至多 16 字；带 `open_url` 的不跑代码，不带的要求有 `main` |
//! | `instance_panels` | 至多 4 项；`id` 唯一；`title` 1 至 16 字；`estimated_rows` 1 至 12（首帧占位用）；要求有 `main` |
//! | `settings` | 至多 32 项；`key` 唯一；`type` 只认 `toggle`、`choice`、`number`，别的判 `UnknownContribution`；`choice` 的 `options` 2 至 16 项、`value` 唯一、`default` 在其中；`number` 要 `min < max`、`step > 0`、`default` 在区间内；没有自由文本类型 |
//! | `permissions` | 见 [`crate::permission`] |
//! | 其他顶层字段 | 忽略，名字记进 `ignored_fields` |
//!
//! 先查 [`crate::limits::MANIFEST_MAX_BYTES`] 再解析。字段按上表的顺序校验，报第一处不合规。
//! 必填与可缺省都指键是否出现：出现了就必须是规定的类型，`null` 不算缺省。
//! 贡献项、作者等嵌套对象里不认识的键忽略；只有顶层的记进 `ignored_fields`。

use std::collections::BTreeSet;
use std::ops::RangeInclusive;

use petalfall_base::brand::{APP_NAME, APP_NAME_EN, APP_NAME_ZH_TW};
use serde_json::{Map, Value};

use crate::capability::{API_LEVEL, ApiSurface, CAPABILITIES, CapabilityStatus};
use crate::limits;
use crate::permission::{self, PermissionKind, UrlDenied};

pub const MANIFEST_FILE: &str = "petalfall-plugin.json";
pub const MANIFEST_VERSION: u64 = 1;

const PLUGIN_ID_MAX_BYTES: usize = 64;
const LOCAL_ID_MAX_BYTES: usize = 32;
const PACKAGE_PATH_MAX_BYTES: usize = 128;
const PACKAGE_PATH_MAX_SEGMENTS: usize = 4;
const CAPABILITY_NAME_MAX_BYTES: usize = 64;

const NAME_MAX_CHARS: usize = 32;
const DESCRIPTION_MAX_CHARS: usize = 200;
const AUTHORS_MAX: usize = 8;
/// 作者名与插件名显示在同一处，冒充的风险也一样，长度照插件名。
const AUTHOR_NAME_MAX_CHARS: usize = NAME_MAX_CHARS;
const LICENSE_MAX_BYTES: usize = 64;

const COMMANDS_MAX: usize = 32;
const COMMAND_TITLE_MAX_CHARS: usize = 40;
const KEYWORDS_MAX: usize = 8;
const KEYWORD_MAX_CHARS: usize = 16;
const PANELS_MAX: usize = 4;
const PANEL_TITLE_MAX_CHARS: usize = 16;
const ESTIMATED_ROWS: RangeInclusive<u64> = 1..=12;
const SETTINGS_MAX: usize = 32;
/// 设置项与选项的标题和命令标题一样占一行，上限照命令标题。
const SETTING_TITLE_MAX_CHARS: usize = COMMAND_TITLE_MAX_CHARS;
const CHOICE_OPTIONS: RangeInclusive<usize> = 2..=16;

const KNOWN_FIELDS: &[&str] = &[
    "manifest_version",
    "id",
    "name",
    "description",
    "version",
    "api",
    "experimental",
    "main",
    "icon",
    "authors",
    "license",
    "repository",
    "contributes",
    "permissions",
];

const CONTRIBUTION_KINDS: &[&str] = &["commands", "instance_panels", "settings"];

/// 名称里不得出现的词：冒充产品本身、官方或系统角色的名字，简体、繁体写法不同的各列一份。比对前两边都经
/// [`fold_for_name_check`] 归一，它不做简繁转换。
const FORBIDDEN_NAME_WORDS: &[&str] = &[
    APP_NAME,
    APP_NAME_ZH_TW,
    APP_NAME_EN,
    "官方",
    "系统",
    "系統",
    "安全中心",
    "客服",
    "微软",
    "微軟",
    "Microsoft",
    "Mojang",
];

/// 反域名小写的插件 id：`^[a-z0-9]+(-[a-z0-9]+)*(\.[a-z0-9]+(-[a-z0-9]+)*)+$`，不超过 64 字节。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PluginId(String);

impl PluginId {
    pub fn parse(s: &str) -> Result<Self, ManifestError> {
        if s.len() > PLUGIN_ID_MAX_BYTES {
            return Err(ManifestError::InvalidId);
        }
        // 至少两段；每段是以单个连字符隔开的非空 [a-z0-9] 串，所以连字符既不在段首段尾、也不连写。
        let mut labels = 0usize;
        for label in s.split('.') {
            labels += 1;
            let label_ok = label.split('-').all(|part| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            });
            if !label_ok {
                return Err(ManifestError::InvalidId);
            }
        }
        if labels < 2 {
            return Err(ManifestError::InvalidId);
        }
        Ok(Self(s.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 清单里命令、面板、设置项的局部 id：`^[a-z0-9][a-z0-9_-]{0,31}$`。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LocalId(String);

impl LocalId {
    /// 不合规时返回原因，由调用方套进所在贡献项的 [`ManifestError::InvalidContribution`]。
    pub fn parse(s: &str) -> Result<Self, String> {
        let bytes = s.as_bytes();
        let first_ok = bytes
            .first()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
        let rest_ok = bytes
            .iter()
            .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
        if first_ok && rest_ok && bytes.len() <= LOCAL_ID_MAX_BYTES {
            Ok(Self(s.to_owned()))
        } else {
            // 不回显原文：它可能很长，且贡献项的位置已经在外层的提示里。
            Err(format!(
                "需要以小写字母或数字开头，只能包含小写字母、数字、下划线与连字符，长度不超过 {LOCAL_ID_MAX_BYTES} 字节"
            ))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 包内相对路径（`main`、`icon`）：正斜杠分隔，组件只用 `[a-z0-9_-]`，只有最后一段带一个扩展名，
/// 至多 4 段、总长不超过 128 字节，组件不得是 Windows 保留设备名（con、prn、aux、nul、com1 至 com9、lpt1 至 lpt9）。
/// 只用小写 ASCII 是有意的：大小写折叠、8.3 短名、尾随点与空格这些 Windows 别名全都无从出现。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackagePath(String);

impl PackagePath {
    /// 不合规时返回原因，由调用方套进 [`ManifestError::InvalidPath`]。
    pub fn parse(s: &str) -> Result<Self, String> {
        if s.is_empty() || s.len() > PACKAGE_PATH_MAX_BYTES {
            return Err(format!("长度需要在 1 至 {PACKAGE_PATH_MAX_BYTES} 字节之间"));
        }
        let segments: Vec<&str> = s.split('/').collect();
        if segments.len() > PACKAGE_PATH_MAX_SEGMENTS {
            return Err(format!("至多 {PACKAGE_PATH_MAX_SEGMENTS} 段"));
        }
        let (file, dirs) = segments.split_last().expect("split 至少产出一段");
        for dir in dirs {
            path_component(dir)?;
            reject_device_name(dir)?;
        }
        let Some((stem, extension)) = file.split_once('.') else {
            return Err("最后一段需要带扩展名".to_owned());
        };
        if extension.contains('.') {
            return Err("只能带一个扩展名".to_owned());
        }
        path_component(stem)?;
        // Windows 只看第一个点之前的主干认设备名（`con.js` 也是设备），扩展名不用查。
        reject_device_name(stem)?;
        path_component(extension)?;
        Ok(Self(s.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 路径里的一段（目录名、文件名主干或扩展名）。
fn path_component(component: &str) -> Result<(), String> {
    if component.is_empty() {
        return Err("含有空段".to_owned());
    }
    if !component
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    {
        return Err("每段只能包含小写字母、数字、下划线与连字符".to_owned());
    }
    Ok(())
}

fn reject_device_name(component: &str) -> Result<(), String> {
    if is_reserved_device_name(component) {
        return Err(format!("{component} 是 Windows 保留设备名"));
    }
    Ok(())
}

fn is_reserved_device_name(component: &str) -> bool {
    if matches!(component, "con" | "prn" | "aux" | "nul") {
        return true;
    }
    let numbered = component
        .strip_prefix("com")
        .or_else(|| component.strip_prefix("lpt"));
    matches!(numbered, Some(digit) if digit.len() == 1 && matches!(digit.as_bytes()[0], b'1'..=b'9'))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Manifest {
    pub id: PluginId,
    pub name: String,
    pub description: String,
    pub version: semver::Version,
    pub api: u32,
    pub experimental: Vec<String>,
    pub main: Option<PackagePath>,
    pub icon: Option<PackagePath>,
    pub authors: Vec<Author>,
    pub license: String,
    pub repository: Option<url::Url>,
    pub contributes: Contributes,
    pub permissions: Vec<crate::permission::PermissionDecl>,
    /// 忽略了的不认识的顶层字段名，调用方记日志。
    pub ignored_fields: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Author {
    pub name: String,
    pub url: Option<url::Url>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Contributes {
    pub commands: Vec<CommandContrib>,
    pub instance_panels: Vec<PanelContrib>,
    pub settings: Vec<SettingContrib>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CommandContrib {
    pub id: LocalId,
    pub title: String,
    pub keywords: Vec<String>,
    /// 有它的命令不跑代码：宿主弹确认框后打开这个网址。主机必须在 open_url 权限的范围内。
    pub open_url: Option<url::Url>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PanelContrib {
    pub id: LocalId,
    pub title: String,
    pub estimated_rows: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SettingContrib {
    Toggle {
        key: LocalId,
        title: String,
        default: bool,
    },
    Choice {
        key: LocalId,
        title: String,
        options: Vec<ChoiceOption>,
        default: String,
    },
    Number {
        key: LocalId,
        title: String,
        min: f64,
        max: f64,
        step: f64,
        default: f64,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChoiceOption {
    pub value: String,
    pub title: String,
}

/// 带位置的字段名（如 `authors[0].name`）里的下标从 0 数起，照 JSON 的写法；
/// [`ManifestError::InvalidContribution`] 的 `index` 从 1 数起，与提示里的「第几项」一致。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ManifestError {
    #[error("清单超过 {max} 字节", max = crate::limits::MANIFEST_MAX_BYTES)]
    TooLarge,
    #[error("清单不是合法的 JSON：{reason}")]
    NotJson { reason: String },
    #[error("清单顶层不是对象")]
    NotObject,
    #[error("清单缺少字段 {field}")]
    MissingField { field: &'static str },
    #[error("清单字段 {field} 的类型无效")]
    WrongType { field: String },
    #[error("清单格式版本 {found} 不受支持")]
    UnsupportedManifestVersion { found: String },
    #[error("插件 id 不合规")]
    InvalidId,
    #[error("字段 {field} 的文字不合规：{reason}")]
    InvalidText { field: String, reason: String },
    #[error("字段 {field} 含有不允许的名称「{word}」")]
    ForbiddenName { field: String, word: String },
    #[error("版本号不合规")]
    InvalidVersion,
    #[error("接口级别不合规")]
    InvalidApiLevel,
    #[error("字段 {field} 的包内路径不合规：{reason}")]
    InvalidPath { field: &'static str, reason: String },
    #[error("许可标识不合规")]
    InvalidLicense,
    #[error("字段 {field} 不是合规的 https 地址")]
    InvalidUrl { field: String },
    #[error("无法识别贡献种类 {kind}，需要更新的{app}", app = APP_NAME)]
    UnknownContribution { kind: String },
    #[error("{kind} 第 {index} 项不合规：{reason}")]
    InvalidContribution {
        kind: &'static str,
        index: usize,
        reason: String,
    },
    #[error("{kind} 的 id {id} 重复")]
    DuplicateId { kind: &'static str, id: String },
    #[error("已声明 {kind}，但缺少 main 脚本")]
    MissingMain { kind: &'static str },
    #[error("无法识别权限 {kind}，需要更新的{app}", app = APP_NAME)]
    UnknownPermission { kind: String },
    #[error("{app}不向插件提供权限 {kind}", app = APP_NAME)]
    NeverGranted { kind: String },
    #[error("权限 {kind} 含有无法识别的范围键 {key}，需要更新的{app}", app = APP_NAME)]
    UnknownPermissionKey { kind: String, key: String },
    #[error("权限 {kind} 不合规：{reason}")]
    InvalidPermission { kind: String, reason: String },
    #[error("权限 {kind} 重复声明")]
    DuplicatePermission { kind: String },
    #[error("命令 {command} 打开的网址不在 open_url 权限的范围内")]
    UndeclaredOpenUrlHost { command: String },
}

impl ManifestError {
    /// 稳定的错误码（snake_case，等于变体名），由外壳映射成界面文案。
    pub fn code(&self) -> &'static str {
        match self {
            Self::TooLarge => "too_large",
            Self::NotJson { .. } => "not_json",
            Self::NotObject => "not_object",
            Self::MissingField { .. } => "missing_field",
            Self::WrongType { .. } => "wrong_type",
            Self::UnsupportedManifestVersion { .. } => "unsupported_manifest_version",
            Self::InvalidId => "invalid_id",
            Self::InvalidText { .. } => "invalid_text",
            Self::ForbiddenName { .. } => "forbidden_name",
            Self::InvalidVersion => "invalid_version",
            Self::InvalidApiLevel => "invalid_api_level",
            Self::InvalidPath { .. } => "invalid_path",
            Self::InvalidLicense => "invalid_license",
            Self::InvalidUrl { .. } => "invalid_url",
            Self::UnknownContribution { .. } => "unknown_contribution",
            Self::InvalidContribution { .. } => "invalid_contribution",
            Self::DuplicateId { .. } => "duplicate_id",
            Self::MissingMain { .. } => "missing_main",
            Self::UnknownPermission { .. } => "unknown_permission",
            Self::NeverGranted { .. } => "never_granted",
            Self::UnknownPermissionKey { .. } => "unknown_permission_key",
            Self::InvalidPermission { .. } => "invalid_permission",
            Self::DuplicatePermission { .. } => "duplicate_permission",
            Self::UndeclaredOpenUrlHost { .. } => "undeclared_open_url_host",
        }
    }

    /// 是否属于「需要更新的落樱」一类（UnknownContribution、UnknownPermission、UnknownPermissionKey）。
    pub fn needs_newer_launcher(&self) -> bool {
        matches!(
            self,
            Self::UnknownContribution { .. }
                | Self::UnknownPermission { .. }
                | Self::UnknownPermissionKey { .. }
        )
    }
}

/// 清单本身合规、但这一版落樱装不了。换慢通道时插件标成「需要更新的落樱」并停用，不删。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Incompatibility {
    ApiTooNew { required: u32, provided: u32 },
    ExperimentalUnavailable { names: Vec<String> },
}

/// 解析并校验清单，不涉及这一版提供什么（那是 check_compatible）。
pub fn parse_manifest(bytes: &[u8]) -> Result<Manifest, ManifestError> {
    if bytes.len() > limits::MANIFEST_MAX_BYTES {
        return Err(ManifestError::TooLarge);
    }
    let value: Value = serde_json::from_slice(bytes).map_err(|err| ManifestError::NotJson {
        reason: err.to_string(),
    })?;
    let Value::Object(obj) = value else {
        return Err(ManifestError::NotObject);
    };

    let manifest_version = required(&obj, "manifest_version")?;
    if manifest_version.as_u64() != Some(MANIFEST_VERSION) {
        return Err(ManifestError::UnsupportedManifestVersion {
            found: manifest_version.to_string(),
        });
    }
    let id = PluginId::parse(required_str(&obj, "id")?)?;
    let name = required_str(&obj, "name")?;
    plain_text("name", name, NAME_MAX_CHARS)?;
    forbidden_name("name", name)?;
    let description = required_str(&obj, "description")?;
    plain_text("description", description, DESCRIPTION_MAX_CHARS)?;
    let version = parse_version(required_str(&obj, "version")?)?;
    let api = parse_api(required(&obj, "api")?)?;
    let experimental = parse_experimental(&obj)?;
    let main = package_path(&obj, "main", ".js")?;
    let icon = package_path(&obj, "icon", ".png")?;
    let authors = parse_authors(&obj)?;
    let license = parse_license(required_str(&obj, "license")?)?;
    let repository = optional_str(&obj, "repository")?
        .map(|raw| https_url("repository".to_owned(), raw))
        .transpose()?;
    let contributes = parse_contributes(&obj)?;
    let permissions = permission::parse_decls(obj.get("permissions"))?;

    check_code_has_main(&contributes, main.is_some())?;
    check_open_url_hosts(&contributes, &permissions)?;

    let ignored_fields = obj
        .keys()
        .filter(|key| !KNOWN_FIELDS.contains(&key.as_str()))
        .cloned()
        .collect();

    Ok(Manifest {
        id,
        name: name.to_owned(),
        description: description.to_owned(),
        version,
        api,
        experimental,
        main,
        icon,
        authors,
        license,
        repository,
        contributes,
        permissions,
        ignored_fields,
    })
}

/// `api > API_LEVEL` 判 `ApiTooNew`；`experimental` 非空时，`surface == Stable` 一律判
/// `ExperimentalUnavailable`（列全部名字），`WithExperimental` 下列出表里没有或不是 `Experimental` 状态的名字。
pub fn check_compatible(manifest: &Manifest, surface: ApiSurface) -> Result<(), Incompatibility> {
    if manifest.api > API_LEVEL {
        return Err(Incompatibility::ApiTooNew {
            required: manifest.api,
            provided: API_LEVEL,
        });
    }
    let unavailable: Vec<String> = match surface {
        ApiSurface::Stable => manifest.experimental.clone(),
        ApiSurface::WithExperimental => manifest
            .experimental
            .iter()
            .filter(|name| !is_experimental_capability(name))
            .cloned()
            .collect(),
    };
    if unavailable.is_empty() {
        Ok(())
    } else {
        Err(Incompatibility::ExperimentalUnavailable { names: unavailable })
    }
}

fn is_experimental_capability(name: &str) -> bool {
    CAPABILITIES
        .iter()
        .any(|cap| cap.name == name && cap.status == CapabilityStatus::Experimental)
}

fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// 给作者看的纯文本（名称、标题、理由）不合规时的原因；合规返回 `None`。各处套进自己的错误变体。
pub(crate) fn text_problem(value: &str, max_chars: usize) -> Option<String> {
    let chars = value.chars().count();
    if chars == 0 || chars > max_chars {
        return Some(format!("长度需要在 1 至 {max_chars} 个字符之间"));
    }
    if value.chars().any(char::is_control) {
        return Some("含有控制字符".to_owned());
    }
    if value.chars().any(is_bidi_control) {
        return Some("含有双向文字控制符".to_owned());
    }
    if value.trim().is_empty() {
        return Some("不能只包含空白字符".to_owned());
    }
    None
}

fn plain_text(field: &str, value: &str, max_chars: usize) -> Result<(), ManifestError> {
    match text_problem(value, max_chars) {
        Some(reason) => Err(ManifestError::InvalidText {
            field: field.to_owned(),
            reason,
        }),
        None => Ok(()),
    }
}

/// 全角 ASCII 换成半角、转小写、只留字母数字。用空格、标点、全角字母拼出禁用词都会被还原。
fn fold_for_name_check(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\u{FF01}'..='\u{FF5E}' => {
                char::from_u32(c as u32 - 0xFEE0).expect("全角 ASCII 减去偏移后落在可打印 ASCII")
            }
            other => other,
        })
        .flat_map(char::to_lowercase)
        .filter(|c| c.is_alphanumeric())
        .collect()
}

fn forbidden_name(field: &str, value: &str) -> Result<(), ManifestError> {
    let folded = fold_for_name_check(value);
    match FORBIDDEN_NAME_WORDS
        .iter()
        .find(|word| folded.contains(&fold_for_name_check(word)))
    {
        Some(word) => Err(ManifestError::ForbiddenName {
            field: field.to_owned(),
            word: (*word).to_owned(),
        }),
        None => Ok(()),
    }
}

fn wrong_type(field: impl Into<String>) -> ManifestError {
    ManifestError::WrongType {
        field: field.into(),
    }
}

fn required<'a>(
    obj: &'a Map<String, Value>,
    field: &'static str,
) -> Result<&'a Value, ManifestError> {
    obj.get(field).ok_or(ManifestError::MissingField { field })
}

fn required_str<'a>(
    obj: &'a Map<String, Value>,
    field: &'static str,
) -> Result<&'a str, ManifestError> {
    required(obj, field)?
        .as_str()
        .ok_or_else(|| wrong_type(field))
}

fn optional_str<'a>(
    obj: &'a Map<String, Value>,
    field: &str,
) -> Result<Option<&'a str>, ManifestError> {
    match obj.get(field) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(wrong_type(field)),
    }
}

fn optional_array<'a>(
    obj: &'a Map<String, Value>,
    field: &str,
) -> Result<&'a [Value], ManifestError> {
    match obj.get(field) {
        None => Ok(&[]),
        Some(Value::Array(items)) => Ok(items),
        Some(_) => Err(wrong_type(field)),
    }
}

fn https_url(field: String, raw: &str) -> Result<url::Url, ManifestError> {
    match url::Url::parse(raw) {
        Ok(url) if url.scheme() == "https" => Ok(url),
        _ => Err(ManifestError::InvalidUrl { field }),
    }
}

fn parse_version(raw: &str) -> Result<semver::Version, ManifestError> {
    match semver::Version::parse(raw) {
        // 构建元数据不参与版本比较，带着它两个不同的包会被当成同一版本。
        Ok(version) if version.build.is_empty() => Ok(version),
        _ => Err(ManifestError::InvalidVersion),
    }
}

fn parse_api(value: &Value) -> Result<u32, ManifestError> {
    if !value.is_number() {
        return Err(wrong_type("api"));
    }
    value
        .as_u64()
        .filter(|&level| level >= 1)
        .and_then(|level| u32::try_from(level).ok())
        .ok_or(ManifestError::InvalidApiLevel)
}

fn is_capability_name(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.first().is_some_and(u8::is_ascii_lowercase)
        && bytes.len() <= CAPABILITY_NAME_MAX_BYTES
        && bytes
            .iter()
            .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.')
}

fn parse_experimental(obj: &Map<String, Value>) -> Result<Vec<String>, ManifestError> {
    optional_array(obj, "experimental")?
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let field = format!("experimental[{index}]");
            let Some(name) = item.as_str() else {
                return Err(wrong_type(field));
            };
            if !is_capability_name(name) {
                return Err(ManifestError::InvalidText {
                    field,
                    reason: "需要是能力名的写法".to_owned(),
                });
            }
            Ok(name.to_owned())
        })
        .collect()
}

fn package_path(
    obj: &Map<String, Value>,
    field: &'static str,
    extension: &str,
) -> Result<Option<PackagePath>, ManifestError> {
    let Some(raw) = optional_str(obj, field)? else {
        return Ok(None);
    };
    let path =
        PackagePath::parse(raw).map_err(|reason| ManifestError::InvalidPath { field, reason })?;
    if !raw.ends_with(extension) {
        return Err(ManifestError::InvalidPath {
            field,
            reason: format!("需要以 {extension} 结尾"),
        });
    }
    Ok(Some(path))
}

fn parse_authors(obj: &Map<String, Value>) -> Result<Vec<Author>, ManifestError> {
    let items = optional_array(obj, "authors")?;
    if items.len() > AUTHORS_MAX {
        return Err(ManifestError::InvalidText {
            field: "authors".to_owned(),
            reason: format!("至多 {AUTHORS_MAX} 位作者"),
        });
    }
    items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let field = format!("authors[{index}]");
            let author = item.as_object().ok_or_else(|| wrong_type(field.clone()))?;
            let name_field = format!("{field}.name");
            let name = author
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| wrong_type(name_field.clone()))?;
            plain_text(&name_field, name, AUTHOR_NAME_MAX_CHARS)?;
            forbidden_name(&name_field, name)?;
            let url_field = format!("{field}.url");
            let url = match author.get("url") {
                None => None,
                Some(Value::String(raw)) => Some(https_url(url_field, raw)?),
                Some(_) => return Err(wrong_type(url_field)),
            };
            Ok(Author {
                name: name.to_owned(),
                url,
            })
        })
        .collect()
}

fn parse_license(raw: &str) -> Result<String, ManifestError> {
    let shape_ok = (1..=LICENSE_MAX_BYTES).contains(&raw.len())
        && raw.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-' | b' ' | b'(' | b')')
        });
    if shape_ok {
        Ok(raw.to_owned())
    } else {
        Err(ManifestError::InvalidLicense)
    }
}

/// 一个贡献项的位置，用来把项内的问题报成 [`ManifestError::InvalidContribution`]。
#[derive(Clone, Copy)]
struct Item {
    kind: &'static str,
    /// 从 0 数起的下标。
    index: usize,
}

impl Item {
    fn invalid(self, reason: impl Into<String>) -> ManifestError {
        ManifestError::InvalidContribution {
            kind: self.kind,
            index: self.index + 1,
            reason: reason.into(),
        }
    }

    fn object(self, value: &Value) -> Result<&Map<String, Value>, ManifestError> {
        value.as_object().ok_or_else(|| self.invalid("需要是对象"))
    }

    fn string<'a>(self, obj: &'a Map<String, Value>, key: &str) -> Result<&'a str, ManifestError> {
        obj.get(key)
            .and_then(Value::as_str)
            .ok_or_else(|| self.invalid(format!("{key} 需要是字符串")))
    }

    fn text(
        self,
        obj: &Map<String, Value>,
        key: &str,
        max_chars: usize,
    ) -> Result<String, ManifestError> {
        let value = self.string(obj, key)?;
        match text_problem(value, max_chars) {
            Some(reason) => Err(self.invalid(format!("{key} {reason}"))),
            None => Ok(value.to_owned()),
        }
    }

    fn local_id(self, obj: &Map<String, Value>, key: &str) -> Result<LocalId, ManifestError> {
        LocalId::parse(self.string(obj, key)?)
            .map_err(|reason| self.invalid(format!("{key} {reason}")))
    }

    fn number(self, obj: &Map<String, Value>, key: &str) -> Result<f64, ManifestError> {
        obj.get(key)
            .and_then(Value::as_f64)
            .ok_or_else(|| self.invalid(format!("{key} 需要是数值")))
    }
}

fn contribution_items<'a>(
    contributes: &'a Map<String, Value>,
    kind: &'static str,
    max: usize,
) -> Result<impl Iterator<Item = (Item, &'a Value)>, ManifestError> {
    let items: &[Value] = match contributes.get(kind) {
        None => &[],
        Some(Value::Array(items)) => items,
        Some(_) => return Err(wrong_type(format!("contributes.{kind}"))),
    };
    if items.len() > max {
        return Err(Item { kind, index: max }.invalid(format!("至多 {max} 项")));
    }
    Ok(items
        .iter()
        .enumerate()
        .map(move |(index, value)| (Item { kind, index }, value)))
}

fn reject_duplicate_ids<'a>(
    kind: &'static str,
    ids: impl Iterator<Item = &'a LocalId>,
) -> Result<(), ManifestError> {
    let mut seen = BTreeSet::new();
    for id in ids {
        if !seen.insert(id) {
            return Err(ManifestError::DuplicateId {
                kind,
                id: id.as_str().to_owned(),
            });
        }
    }
    Ok(())
}

fn parse_contributes(obj: &Map<String, Value>) -> Result<Contributes, ManifestError> {
    let Some(value) = obj.get("contributes") else {
        return Ok(Contributes::default());
    };
    let contributes = value.as_object().ok_or_else(|| wrong_type("contributes"))?;
    if let Some(kind) = contributes
        .keys()
        .find(|key| !CONTRIBUTION_KINDS.contains(&key.as_str()))
    {
        return Err(ManifestError::UnknownContribution { kind: kind.clone() });
    }

    let commands = contribution_items(contributes, "commands", COMMANDS_MAX)?
        .map(|(at, value)| parse_command(at, value))
        .collect::<Result<Vec<_>, _>>()?;
    reject_duplicate_ids("commands", commands.iter().map(|c| &c.id))?;

    let instance_panels = contribution_items(contributes, "instance_panels", PANELS_MAX)?
        .map(|(at, value)| parse_panel(at, value))
        .collect::<Result<Vec<_>, _>>()?;
    reject_duplicate_ids("instance_panels", instance_panels.iter().map(|p| &p.id))?;

    let settings = contribution_items(contributes, "settings", SETTINGS_MAX)?
        .map(|(at, value)| parse_setting(at, value))
        .collect::<Result<Vec<_>, _>>()?;
    reject_duplicate_ids("settings", settings.iter().map(setting_key))?;

    Ok(Contributes {
        commands,
        instance_panels,
        settings,
    })
}

fn parse_command(at: Item, value: &Value) -> Result<CommandContrib, ManifestError> {
    let obj = at.object(value)?;
    let id = at.local_id(obj, "id")?;
    let title = at.text(obj, "title", COMMAND_TITLE_MAX_CHARS)?;
    let keywords = match obj.get("keywords") {
        None => Vec::new(),
        Some(Value::Array(words)) => {
            if words.len() > KEYWORDS_MAX {
                return Err(at.invalid(format!("keywords 至多 {KEYWORDS_MAX} 个")));
            }
            words
                .iter()
                .enumerate()
                .map(|(n, word)| {
                    let word = word
                        .as_str()
                        .ok_or_else(|| at.invalid("keywords 需要是字符串数组"))?;
                    match text_problem(word, KEYWORD_MAX_CHARS) {
                        Some(reason) => {
                            Err(at.invalid(format!("keywords 第 {} 个{reason}", n + 1)))
                        }
                        None => Ok(word.to_owned()),
                    }
                })
                .collect::<Result<Vec<_>, _>>()?
        }
        Some(_) => return Err(at.invalid("keywords 需要是字符串数组")),
    };
    let open_url = match obj.get("open_url") {
        None => None,
        Some(Value::String(raw)) => Some(https_url(
            format!("contributes.commands[{}].open_url", at.index),
            raw,
        )?),
        Some(_) => return Err(at.invalid("open_url 需要是字符串")),
    };
    Ok(CommandContrib {
        id,
        title,
        keywords,
        open_url,
    })
}

fn parse_panel(at: Item, value: &Value) -> Result<PanelContrib, ManifestError> {
    let obj = at.object(value)?;
    let id = at.local_id(obj, "id")?;
    let title = at.text(obj, "title", PANEL_TITLE_MAX_CHARS)?;
    let estimated_rows = obj
        .get("estimated_rows")
        .and_then(Value::as_u64)
        .filter(|rows| ESTIMATED_ROWS.contains(rows))
        .and_then(|rows| u8::try_from(rows).ok())
        .ok_or_else(|| {
            at.invalid(format!(
                "estimated_rows 需要是 {} 至 {} 的整数",
                ESTIMATED_ROWS.start(),
                ESTIMATED_ROWS.end()
            ))
        })?;
    Ok(PanelContrib {
        id,
        title,
        estimated_rows,
    })
}

fn parse_setting(at: Item, value: &Value) -> Result<SettingContrib, ManifestError> {
    let obj = at.object(value)?;
    // 先认类型：不认识的类型说明需要更新的落樱，这比报它缺了哪个字段更有用。
    let ty = at.string(obj, "type")?;
    if !matches!(ty, "toggle" | "choice" | "number") {
        return Err(ManifestError::UnknownContribution {
            kind: format!("setting.{ty}"),
        });
    }
    let key = at.local_id(obj, "key")?;
    let title = at.text(obj, "title", SETTING_TITLE_MAX_CHARS)?;
    match ty {
        "toggle" => {
            let default = obj
                .get("default")
                .and_then(Value::as_bool)
                .ok_or_else(|| at.invalid("default 需要是布尔值"))?;
            Ok(SettingContrib::Toggle {
                key,
                title,
                default,
            })
        }
        "choice" => {
            let options = parse_choice_options(at, obj)?;
            let default = at.string(obj, "default")?;
            if !options.iter().any(|option| option.value == default) {
                return Err(at.invalid("default 需要是 options 中的一个 value"));
            }
            Ok(SettingContrib::Choice {
                key,
                title,
                options,
                default: default.to_owned(),
            })
        }
        _ => {
            let min = at.number(obj, "min")?;
            let max = at.number(obj, "max")?;
            let step = at.number(obj, "step")?;
            let default = at.number(obj, "default")?;
            if min >= max {
                return Err(at.invalid("min 需要小于 max"));
            }
            if step <= 0.0 {
                return Err(at.invalid("step 需要大于 0"));
            }
            if !(min..=max).contains(&default) {
                return Err(at.invalid("default 需要在 min 与 max 之间"));
            }
            Ok(SettingContrib::Number {
                key,
                title,
                min,
                max,
                step,
                default,
            })
        }
    }
}

fn parse_choice_options(
    at: Item,
    obj: &Map<String, Value>,
) -> Result<Vec<ChoiceOption>, ManifestError> {
    let Some(Value::Array(raw)) = obj.get("options") else {
        return Err(at.invalid("options 需要是数组"));
    };
    if !CHOICE_OPTIONS.contains(&raw.len()) {
        return Err(at.invalid(format!(
            "options 需要有 {} 至 {} 项",
            CHOICE_OPTIONS.start(),
            CHOICE_OPTIONS.end()
        )));
    }
    let mut options: Vec<ChoiceOption> = Vec::with_capacity(raw.len());
    for (n, option) in raw.iter().enumerate() {
        let position = n + 1;
        let option = option
            .as_object()
            .ok_or_else(|| at.invalid(format!("options 第 {position} 项需要是对象")))?;
        let value = option
            .get("value")
            .and_then(Value::as_str)
            .ok_or_else(|| at.invalid(format!("options 第 {position} 项的 value 需要是字符串")))?;
        let title = option
            .get("title")
            .and_then(Value::as_str)
            .ok_or_else(|| at.invalid(format!("options 第 {position} 项的 title 需要是字符串")))?;
        if let Some(reason) = text_problem(title, SETTING_TITLE_MAX_CHARS) {
            return Err(at.invalid(format!("options 第 {position} 项的 title {reason}")));
        }
        if options.iter().any(|seen| seen.value == value) {
            return Err(at.invalid(format!("options 第 {position} 项的 value 与前面的重复")));
        }
        options.push(ChoiceOption {
            value: value.to_owned(),
            title: title.to_owned(),
        });
    }
    Ok(options)
}

fn setting_key(setting: &SettingContrib) -> &LocalId {
    match setting {
        SettingContrib::Toggle { key, .. }
        | SettingContrib::Choice { key, .. }
        | SettingContrib::Number { key, .. } => key,
    }
}

/// 面板和不带网址的命令都要跑脚本；只有网址命令与设置项的插件可以没有 main。
fn check_code_has_main(contributes: &Contributes, has_main: bool) -> Result<(), ManifestError> {
    if has_main {
        return Ok(());
    }
    if contributes
        .commands
        .iter()
        .any(|command| command.open_url.is_none())
    {
        return Err(ManifestError::MissingMain { kind: "commands" });
    }
    if !contributes.instance_panels.is_empty() {
        return Err(ManifestError::MissingMain {
            kind: "instance_panels",
        });
    }
    Ok(())
}

/// 网址命令由宿主直接打开，不经运行时的权限判定，所以在装的时候就按 open_url 声明的主机核对。
fn check_open_url_hosts(
    contributes: &Contributes,
    permissions: &[permission::PermissionDecl],
) -> Result<(), ManifestError> {
    // 没声明 open_url 就是一个主机也不许。
    let hosts = permissions
        .iter()
        .find(|decl| decl.kind == PermissionKind::OpenUrl)
        .map_or(&[][..], |decl| decl.hosts.as_slice());
    for (index, command) in contributes.commands.iter().enumerate() {
        let Some(url) = &command.open_url else {
            continue;
        };
        match permission::check_url(url, hosts) {
            Ok(()) => {}
            Err(UrlDenied::HostNotAllowed { .. }) => {
                return Err(ManifestError::UndeclaredOpenUrlHost {
                    command: command.id.as_str().to_owned(),
                });
            }
            Err(_) => {
                return Err(ManifestError::InvalidUrl {
                    field: format!("contributes.commands[{index}].open_url"),
                });
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_id_accepts_lowercase_reverse_domain_names() {
        for id in [
            "org.example.board",
            "io.github.some-user.notice-board",
            "a.b",
            "x1.y2-z3",
        ] {
            assert_eq!(
                PluginId::parse(id).map(|p| p.as_str().to_owned()),
                Ok(id.to_owned())
            );
        }
        let longest = format!("{}.b", "a".repeat(PLUGIN_ID_MAX_BYTES - 2));
        assert!(PluginId::parse(&longest).is_ok());
    }

    #[test]
    fn plugin_id_rejects_everything_else() {
        let too_long = format!("{}.b", "a".repeat(PLUGIN_ID_MAX_BYTES - 1));
        for id in [
            "",
            "board",
            "Org.example",
            "org..example",
            ".org.example",
            "org.example.",
            "org.-example",
            "org.example-",
            "org.ex--ample",
            "org.ex_ample",
            "org.exämple",
            "org.example board",
            too_long.as_str(),
        ] {
            assert_eq!(
                PluginId::parse(id),
                Err(ManifestError::InvalidId),
                "{id:?} 不该通过"
            );
        }
    }

    #[test]
    fn folding_undoes_fullwidth_case_and_separators() {
        assert_eq!(fold_for_name_check("Ｐｅｔａｌ ｆａｌｌ"), "petalfall");
        assert_eq!(fold_for_name_check("M-i.c_r o\u{3000}soft!"), "microsoft");
        assert_eq!(fold_for_name_check("落 樱·官方"), "落樱官方");
    }

    #[test]
    fn whitespace_only_text_is_rejected() {
        for blank in [" ", "   ", "\u{3000}"] {
            assert!(
                text_problem(blank, 64).is_some(),
                "纯空白文本 {blank:?} 应被拒绝"
            );
            let manifest = format!(
                r#"{{
                    "manifest_version": 1,
                    "id": "org.example.blank-title",
                    "name": "示例插件",
                    "description": "测试纯空白标题。",
                    "version": "1.0.0",
                    "api": 1,
                    "license": "MIT",
                    "contributes": {{
                        "settings": [
                            {{"key": "limit", "type": "number", "title": "{blank}", "min": 1, "max": 10, "step": 1, "default": 5}}
                        ]
                    }}
                }}"#
            );
            let err = parse_manifest(manifest.as_bytes()).unwrap_err();
            assert!(
                matches!(
                    err,
                    ManifestError::InvalidContribution {
                        kind: "settings",
                        index: 1,
                        ..
                    }
                ),
                "纯空白设置标题 {blank:?} 应报设置项无效，实际：{err:?}"
            );
        }
        assert!(text_problem(" 有效标题 ", 64).is_none());
    }
}
