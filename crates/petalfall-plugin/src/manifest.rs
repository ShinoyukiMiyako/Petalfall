//! 插件清单 `petalfall-plugin.json`：字段、约束与拒装规则。
//!
//! 清单规则（冻结）：
//!
//! | 字段 | 规则 |
//! | --- | --- |
//! | `manifest_version` | 必填，必须是整数 1，永不升 |
//! | `id` | 见 [`PluginId`] |
//! | `name` | 1 至 32 个字符；`description` 1 至 200 个字符；纯文本，不含控制字符（`description` 也不许换行）、不含双向文字控制符（U+202A 至 U+202E、U+2066 至 U+2069） |
//! | 禁用词 | `name` 与每个 `authors[].name` 里不得出现：产品的中英文名（`petalfall_base::brand::APP_NAME`、`APP_NAME_EN`）、`官方`、`系统`、`安全中心`、`客服`、`微软`、`Microsoft`、`Mojang`。比对前先把全角 ASCII（U+FF01 至 U+FF5E）换成半角、转小写、去掉非字母数字，再按子串找 |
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
//! 先查 [`crate::limits::MANIFEST_MAX_BYTES`] 再解析。

use petalfall_base::brand::APP_NAME;

pub const MANIFEST_FILE: &str = "petalfall-plugin.json";
pub const MANIFEST_VERSION: u64 = 1;

const PLUGIN_ID_MAX_BYTES: usize = 64;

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
        // 占位：校验尚未实现，一律拒绝。
        let _ = s;
        Err("局部 id 的校验尚未实现".to_owned())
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
        // 占位：校验尚未实现，一律拒绝。
        let _ = s;
        Err("包内路径的校验尚未实现".to_owned())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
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
        // 占位：错误码表尚未实现，返回一个不属于任何变体的码。
        "unimplemented"
    }

    /// 是否属于「需要更新的落樱」一类（UnknownContribution、UnknownPermission、UnknownPermissionKey）。
    pub fn needs_newer_launcher(&self) -> bool {
        // 占位：尚未实现，一律不归入这一类。
        false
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
    // 占位：解析尚未实现，任何输入都拒装。
    let _ = bytes;
    Err(ManifestError::NotJson {
        reason: "清单解析尚未实现".to_owned(),
    })
}

/// `api > API_LEVEL` 判 `ApiTooNew`；`experimental` 非空时，`surface == Stable` 一律判
/// `ExperimentalUnavailable`（列全部名字），`WithExperimental` 下列出表里没有或不是 `Experimental` 状态的名字。
pub fn check_compatible(
    manifest: &Manifest,
    surface: crate::ApiSurface,
) -> Result<(), Incompatibility> {
    // 占位：兼容检查尚未实现，按「这一版什么级别都不提供」一律判不兼容。
    let _ = surface;
    Err(Incompatibility::ApiTooNew {
        required: manifest.api,
        provided: 0,
    })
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
}
