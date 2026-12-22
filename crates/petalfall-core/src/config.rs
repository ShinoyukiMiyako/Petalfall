//! 全局配置（config.json）与下载源三档策略。
//!
//! 门面持有一份可读写的全局配置：下载源与版本列表源各自的三档策略（对应功能矩阵「文件下载源 /
//! 版本列表源」两项独立三档设置）、下载并发与限速、默认内存、版本隔离档位、微软 client_id、可选自定义
//! 游戏/缓存目录，以及启动后窗口行为、默认 Java、主页固定的服务器、并存的游戏目录、首次启动
//! 是否完成、启动器更新的检查偏好、更新通道与各通道见过的版本、界面语言、前端首帧占位用的界面形状缓存，以及用户确认过的使用须知。
//! 凭据不进这里（归 petalfall-auth 的加密存储）。
//!
//! 配置以 JSON 落在数据目录（`%LOCALAPPDATA%\Petalfall\config.json`）。缺失时用全默认值；损坏时
//! [`ConfigStore::load`] 冒泡报错，而不是静默用默认覆盖（避免用户改坏的配置被无声吞掉）。桌面应用启动
//! 走 [`ConfigStore::load_or_preserve`]：坏文件改名留作现场、按默认配置启动，并交回经过供界面提示，
//! 不让一份写错的配置把启动器堵死在打不开的状态。
//!
//! 枚举字段按字段前向兼容：降级后遇到新版本写入的取值，只把那一项退回默认，其余设置照常读入，
//! 文件原样不动，之后落盘时没改过的那项写回原值（见 [`ConfigFieldReset`]）。整份当坏文件处理的
//! 只剩不是合法 JSON 与类型对不上。不认识的顶层设置原样留在 [`PetalfallConfig::unrecognized`] 里，
//! 外观、内存、存档备份段里不认识的键留在 [`PetalfallConfig::carried_over`] 里，落盘时都原样写回。

use std::path::{Path, PathBuf};

use chrono::{Datelike, Local, Timelike};
use petalfall_base::mirror::MirrorSource;
use petalfall_instance::{
    EnvVar, IsolationPolicy, LaunchHooks, Resolution, SettingsViolation, VersionSettings,
};
use petalfall_java::detect::normalize_separators;
pub use petalfall_release::ui_language::UiLanguage;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::appearance::Appearance;
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::ui_shape::UiShape;
use crate::usage_notice::UsageNoticeAcceptance;

/// 下载源三档策略。对应功能矩阵的「文件下载源 / 版本列表源」三档设置。
///
/// `OfficialFirst` 官方优先、镜像兜底；`MirrorFirst` 镜像优先、官方兜底。
/// `Auto` 在生成下载计划前测一次各源首字节时间，按快慢排序，结论进程内保留 10 分钟；测不出来时
/// 镜像优先；熔断中的主机由下载引擎沉底。具体顺序由门面的源计划给出，这里只定兜底顺序。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadSourcePolicy {
    /// 自动（默认）：按测速结果在官方源与镜像之间择优，测不出来时镜像优先。
    #[default]
    Auto,
    /// 尽量官方：官方优先，镜像兜底。
    OfficialFirst,
    /// 尽量镜像：BMCLAPI 镜像优先，官方兜底。
    MirrorFirst,
}

impl DownloadSourcePolicy {
    /// 没有测速结论时的兜底顺序。
    ///
    /// `Auto` 测不出来时镜像在前：两个源都探不通多半是网络整体不佳，这时国内玩家直连官方 CDN 的成功率
    /// 远不如 BMCLAPI，而镜像真不通时引擎换到官方也只多赔一轮重试。
    pub fn mirror_order(self) -> Vec<MirrorSource> {
        match self {
            DownloadSourcePolicy::OfficialFirst => {
                vec![MirrorSource::Official, MirrorSource::BmclApi]
            }
            DownloadSourcePolicy::Auto | DownloadSourcePolicy::MirrorFirst => {
                vec![MirrorSource::BmclApi, MirrorSource::Official]
            }
        }
    }
}

/// 联网代理的档位。指定代理的主机与端口另存在 [`PetalfallConfig::proxy_host`] 与
/// [`PetalfallConfig::proxy_port`]，切到别的档位时留着，切回来不必重填。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyMode {
    /// 跟随系统（默认）：环境变量优先，其次 Windows 的系统代理。
    #[default]
    System,
    /// 不用代理，一律直连。
    None,
    /// 指定的 HTTP 代理。
    Http,
    /// 指定的 SOCKS5 代理，域名交给代理解析。
    Socks5,
}

/// 内存分配设置。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MemorySettings {
    /// 最大堆 `-Xmx`（MB）。`auto` 为真时不参与启动，但原样保留：
    /// 关掉自动分配应回到用户上次亲手设的值，而不是被自动算出的数悄悄覆盖。
    pub max_mb: u32,
    /// 最小堆 `-Xms`（MB）；`None` 表示不显式设置。
    pub min_mb: Option<u32>,
    /// 是否按实例的配置（Mod 数、整合包推荐值、视距）估算最大堆，并以物理内存总量封顶。默认开：
    /// 新装的启动器不该要求玩家先懂「给游戏多少内存」才能玩。
    pub auto: bool,
}

impl Default for MemorySettings {
    fn default() -> Self {
        // 现代原版/轻 Mod 的稳妥默认；用户可在 config.json 或启动参数覆盖。
        Self {
            max_mb: 4096,
            min_mb: None,
            auto: true,
        }
    }
}

/// 存档备份设置。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorldBackupSettings {
    /// 游戏退出后是否自动备份这次玩过的存档。默认开：备份的价值在零操作兜底，等玩家想起来手动备份
    /// 往往已经晚了。
    pub auto: bool,
    /// 每个存档保留的自动备份份数；手动备份不受它限制。
    pub keep_per_world: u32,
    /// 全部备份的总量上限（GB，按 1024^3 字节计），超过后先删最旧的自动备份。
    pub max_total_gb: u32,
}

impl Default for WorldBackupSettings {
    fn default() -> Self {
        Self {
            auto: true,
            keep_per_world: 5,
            max_total_gb: 20,
        }
    }
}

/// 游戏启动后启动器窗口的去留。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AfterLaunch {
    /// 留在原处，方便看日志。
    Keep,
    /// 游戏进程起来后缩到任务栏，游戏结束再弹回来（默认）。
    #[default]
    Minimize,
    /// 退出启动器；有下载任务进行中时由前端降级为最小化。
    Close,
}

/// 主页固定的一台服务器。地址就是身份：同一地址只固定一次。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedServer {
    /// 显示名。
    pub name: String,
    /// `host` 或 `host:port`（IPv6 写成 `[addr]:port`）。
    pub address: String,
    /// 「加入」时默认用的实例 id；没记住为 None。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
}

/// 一条带名字的目录。名字是给人看的（「PCL2」「官方启动器」），路径才是身份。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamedDirectory {
    pub name: String,
    pub path: PathBuf,
}

/// 切走的游戏目录留下的实例引用，切回去时放回。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParkedDirectory {
    pub path: PathBuf,
    #[serde(default)]
    pub sidebar_pins: Vec<String>,
    #[serde(default)]
    pub selected_version: Option<String>,
}

/// 全局配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PetalfallConfig {
    /// 文件下载源策略（库/资源/客户端 jar 等大文件）。
    pub download_source: DownloadSourcePolicy,
    /// 版本列表源策略（版本清单抓取）。
    pub version_list_source: DownloadSourcePolicy,
    /// 批量下载的文件级并发上限（对应功能矩阵「最大下载线程数」，默认 64）。
    pub download_concurrency: usize,
    /// 是否限制下载速度。默认关；旧配置没有这一项时按关着读入。
    pub limit_download_speed: bool,
    /// 限速开着时全部下载共用的速度上限，字节/秒。关着时也留着，再开时沿用；旧配置没有这一项时取 4 MiB/s。
    pub download_speed_limit: u64,
    /// 内存分配设置。
    pub memory: MemorySettings,
    /// 全局版本隔离档位。
    pub isolation_policy: IsolationPolicy,
    /// 微软登录 client_id 的用户覆盖；缺省时依次回落到运行期环境变量 `PETALFALL_MSA_CLIENT_ID` 与构建时内嵌的值。
    /// 发行版内嵌了落樱的 client_id，正版登录不依赖这一项；fork 与自行构建没有内嵌时要填这里。
    pub msa_client_id: Option<String>,
    /// 自定义游戏目录（`.minecraft`）；缺省时用数据目录下的 `.minecraft`。
    pub game_directory: Option<PathBuf>,
    /// 当前游戏目录里选中的启动版本 id（版本页设定，主页据此启动）；缺省或指向已卸载版本时主页回落到
    /// 扫描首项。
    pub selected_version: Option<String>,
    /// 自定义缓存目录（对应功能矩阵「自定义缓存文件夹路径」）；缺省用系统默认。
    pub cache_directory: Option<PathBuf>,
    /// 找不到匹配 Java 时是否自动下载 Mojang 运行时。
    pub auto_download_java: bool,
    /// 外观偏好（明暗、强调色、花瓣、全景、减少动画）。
    pub appearance: Appearance,
    /// 当前游戏目录里侧栏固定的实例 id，按显示顺序；最多 5 个，实例删除或改名时同步。
    pub sidebar_pins: Vec<String>,
    /// 游戏启动后启动器窗口的去留。
    pub after_launch: AfterLaunch,
    /// 是否在打开启动器时与运行期间定时检查启动器更新。
    pub check_updates: bool,
    /// 全局默认 Java：`None` 为按版本自动选择，否则固定用这个 java 可执行文件。
    pub default_java: Option<PathBuf>,
    /// 实例的窗口跟随全局时的尺寸；未设置时用 [`Resolution::default`]。
    #[serde(default)]
    pub default_resolution: Option<Resolution>,
    /// 实例的窗口跟随全局时是否全屏启动。
    #[serde(default)]
    pub default_fullscreen: bool,
    /// 已分好的 JVM 参数，排在实例追加的参数之前。
    #[serde(default)]
    pub global_jvm_args: Vec<String>,
    /// 实例可以按变量名覆盖的游戏进程环境变量。
    #[serde(default)]
    pub global_env_vars: Vec<EnvVar>,
    /// 隔离实例也把截图写到游戏目录下。
    #[serde(default)]
    pub shared_screenshots: bool,
    /// 主页固定的服务器，按固定的先后排列。
    pub pinned_servers: Vec<PinnedServer>,
    /// 与当前游戏目录并存的其它游戏目录（不含当前目录）。
    ///
    /// 首次启动扫到别的启动器的 `.minecraft` 时不改当前目录，而是记在这里，让玩家随时切过去——
    /// 他在别处攒的存档不该因为换了个启动器就得搬家。
    pub extra_game_directories: Vec<NamedDirectory>,
    /// 非当前游戏目录的固定与当前选中。它们是实例名，只在所在目录里有意义。
    pub parked_directories: Vec<ParkedDirectory>,
    /// 首次启动向导的第一步是否已提交。之后中途关掉窗口，下次打开也不再进向导。
    pub first_run_completed: bool,
    /// 用户选择跳过的启动器版本；自动检查不再为它提示，出现更高版本时自然失效。
    pub skipped_update_version: Option<String>,
    /// 自动检查已经弹过提示的启动器版本，同一版本只提示一次。
    pub notified_update_version: Option<String>,
    /// 用户选的启动器更新通道（`dev`、`beta`、`stable`）；键不存在表示按安装包自带的通道。
    ///
    /// 按文件里原样的 JSON 值收下，由读它的更新代码自己解析：整份配置是按类型严格解析的，声明成有类型的
    /// 字段的话，值写成数字、对象这类对不上的类型（手改坏了，或更新的版本换了写法），整份 config.json
    /// 就会被改名重置，游戏目录登记和首次启动状态跟着丢。同样的原因不登记进 `ENUM_FIELDS`：那张表只救得回
    /// 认不出的字符串。认不出的值留在这里，随整份配置原样写回。写成 `null` 与键不存在同义，读进来是 `None`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update_channel: Option<Value>,
    /// 各更新通道见过的最高版本，形如 `{通道: {version, signature}}`，没见过的通道不写。
    ///
    /// 与 [`PetalfallConfig::update_channel`] 同理按原样的值收下：读它的代码逐项解析、重验，某一项坏了
    /// 只废那一项，不连累整份配置；不认识的通道键随整份配置原样写回。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seen_update_versions: Option<Value>,
    /// 用户选过的界面语言。`None` 表示没选过，跟随系统显示语言（见 [`Petalfall::ui_language`]），没选过时不写进文件。
    /// 早先的版本每次落盘都写出这一项，所以用过那些版本的用户读进来都是 `Some`，语言不变。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<UiLanguage>,
    /// 手动添加的 java 可执行文件，一律存成规范化后的 java.exe 路径：启动链路拉起的是 java.exe，
    /// 同一个 Java 也不会因为选过 javaw.exe 记成两条。
    pub extra_java_paths: Vec<PathBuf>,
    /// 启动前是否把这次用的 java 可执行文件设为 Windows 图形设置里的「高性能」。
    pub prefer_dedicated_gpu: bool,
    /// 启动前是否在缺这一项的 options.txt 里写上 `onboardAccessibility:false`，跳过游戏的首次无障碍引导。
    /// 关掉时不写，也不改已有的值。旧配置没有这一项时按开着处理。
    pub skip_accessibility_onboarding: bool,
    /// 新实例是否沿用默认设置（数据目录里的模板）。关掉时新建与整合包导入一律不套模板；
    /// 旧配置没有这一项时按开着处理：没有模板时套用本来就什么也不做。
    pub new_instance_template: bool,
    /// 存档备份。旧配置没有这一项时取默认值。
    pub world_backup: WorldBackupSettings,
    /// 界面形状缓存：几处由异步数据决定的版面上次落定时的样子，前端首帧按它占位。旧配置没有这一项时取默认值；
    /// 读不懂时只有这一段按默认读，不算配置损坏（见 [`crate::ui_shape`]）。
    #[serde(deserialize_with = "crate::ui_shape::read_lenient")]
    pub ui_shape: UiShape,
    /// 用户确认过的使用须知（第几版、什么时候），没确认过为 `None`、不写出。旧配置没有这一项时按没确认过读入；
    /// 读不懂时同样按没确认过，不算配置损坏（见 [`crate::usage_notice`]）。
    #[serde(
        deserialize_with = "crate::usage_notice::read_lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub usage_notice: Option<UsageNoticeAcceptance>,
    /// 作者关掉了第三方分发的 CurseForge 文件，download-url 端点也给不出地址时，是否按文件编号与文件名拼出 CDN
    /// 地址直接下载。默认关：作者没有允许经第三方取这个文件，要不要这样取由用户自己决定；关着时照旧请用户到网页
    /// 手动下载。旧配置没有这一项时按关着读入。
    pub download_restricted_curseforge_files: bool,
    /// 手动下载清单打开期间，是否定期检查系统的下载文件夹、自动认领清单上的文件（只认文件名与哈希）。
    /// 默认关：要读用户的下载文件夹，由用户自己决定。旧配置没有这一项时按关着读入。
    pub watch_downloads_for_curseforge_files: bool,
    /// 游戏语言是否跟随系统显示语言：启动前给还没有 `lang:` 的 options.txt 补上语言，导入整合包时去掉包里写着
    /// 游戏默认语言的那一行。关掉后两处都不做，已经写进文件的语言不跟着改。旧配置没有这一项时按开着读入：
    /// 加这个开关之前启动前就一直在补语言。
    pub follow_system_game_language: bool,
    /// 联网走不走代理。旧配置没有这一项时按跟随系统读入：加这个设置之前一直是只认环境变量，跟随系统是它的超集。
    pub proxy_mode: ProxyMode,
    /// 指定代理的主机名或 IP，IPv6 不带方括号；没填为 `None`。
    pub proxy_host: Option<String>,
    /// 指定代理的端口；没填为 `None`。
    pub proxy_port: Option<u16>,
    /// 这个版本不认识的顶层设置（多半是更新的版本写的），原样留着、落盘时原样写回。
    ///
    /// 配置整份按内存里的值落盘：不留着的话，降级之后随便改一项设置，新版本的设置就从文件里消失了，
    /// 升回去只能重设一遍。
    #[serde(flatten)]
    pub unrecognized: serde_json::Map<String, Value>,
    /// 文件里有、内存里的设置表示不了的内容，只经 [`ConfigStore`] 进出文件，见 [`CarriedOver`]。
    #[serde(skip)]
    pub carried_over: CarriedOver,
}

impl Default for PetalfallConfig {
    fn default() -> Self {
        Self {
            download_source: DownloadSourcePolicy::default(),
            version_list_source: DownloadSourcePolicy::default(),
            download_concurrency: 64,
            limit_download_speed: false,
            download_speed_limit: DEFAULT_DOWNLOAD_SPEED_LIMIT,
            memory: MemorySettings::default(),
            isolation_policy: IsolationPolicy::default(),
            msa_client_id: None,
            game_directory: None,
            selected_version: None,
            cache_directory: None,
            auto_download_java: true,
            appearance: Appearance::default(),
            sidebar_pins: Vec::new(),
            after_launch: AfterLaunch::default(),
            check_updates: true,
            default_java: None,
            default_resolution: None,
            default_fullscreen: false,
            global_jvm_args: Vec::new(),
            global_env_vars: Vec::new(),
            shared_screenshots: false,
            pinned_servers: Vec::new(),
            extra_game_directories: Vec::new(),
            parked_directories: Vec::new(),
            first_run_completed: false,
            skipped_update_version: None,
            notified_update_version: None,
            update_channel: None,
            seen_update_versions: None,
            language: None,
            extra_java_paths: Vec::new(),
            prefer_dedicated_gpu: false,
            skip_accessibility_onboarding: true,
            new_instance_template: true,
            world_backup: WorldBackupSettings::default(),
            ui_shape: UiShape::default(),
            usage_notice: None,
            download_restricted_curseforge_files: false,
            watch_downloads_for_curseforge_files: false,
            follow_system_game_language: true,
            proxy_mode: ProxyMode::default(),
            proxy_host: None,
            proxy_port: None,
            unrecognized: serde_json::Map::new(),
            carried_over: CarriedOver::default(),
        }
    }
}

/// 命令补丁与磁盘配置共用实例的尺寸、环境变量校验，报错时指向全局配置的字段名。
pub fn validate_launch_defaults(
    resolution: Option<Resolution>,
    jvm_args: &[String],
    env: &[EnvVar],
) -> std::result::Result<(), SettingsViolation> {
    if let Some(resolution) = resolution {
        VersionSettings {
            resolution,
            ..Default::default()
        }
        .validate()
        .map_err(|e| SettingsViolation {
            field: "default_resolution",
            reason: e.reason,
        })?;
    }
    if let Some(index) = jvm_args
        .iter()
        .position(|arg| arg.contains(char::is_control))
    {
        return Err(SettingsViolation {
            field: "global_jvm_args",
            reason: format!("第 {} 个 JVM 参数含有控制字符", index + 1),
        });
    }
    LaunchHooks {
        env: env.to_vec(),
        ..Default::default()
    }
    .validate()
    .map_err(|e| SettingsViolation {
        field: "global_env_vars",
        reason: e.reason,
    })
}

impl PetalfallConfig {
    fn check_launch_defaults(&self) -> serde_json::Result<()> {
        validate_launch_defaults(
            self.default_resolution,
            &self.global_jvm_args,
            &self.global_env_vars,
        )
        .map_err(|e| serde::de::Error::custom(format!("{}：{}", e.field, e.reason)))
    }

    /// 共享客户端该装的代理设置。
    ///
    /// 指定代理却没填全、或主机拼不成代理地址，只会出现在手改的配置里（设置页与命令层不放行）：这时按跟随系统联网并
    /// 记一条警告。门面构造时就要用它，报错的话启动器整个打不开；也不在用户没说的时候一律直连。
    pub fn proxy_setting(&self) -> petalfall_base::proxy::ProxySetting {
        use petalfall_base::proxy::ProxySetting;

        match self.manual_proxy() {
            None => match self.proxy_mode {
                ProxyMode::None => ProxySetting::Direct,
                ProxyMode::System | ProxyMode::Http | ProxyMode::Socks5 => ProxySetting::System,
            },
            Some(Ok(manual)) => ProxySetting::Manual(manual),
            Some(Err(err)) => {
                tracing::warn!(
                    mode = ?self.proxy_mode,
                    host = ?self.proxy_host,
                    port = ?self.proxy_port,
                    error = %err,
                    "配置里指定的代理用不了，按跟随系统联网"
                );
                ProxySetting::System
            }
        }
    }

    /// 档位是指定代理时按主机与端口造出的代理；档位不是指定代理时为 `None`。没填全报 [`CoreError::ProxyIncomplete`]。
    pub(crate) fn manual_proxy(&self) -> Option<Result<petalfall_base::proxy::ManualProxy>> {
        use petalfall_base::proxy::{ManualProxy, ProxyProtocol};

        let protocol = match self.proxy_mode {
            ProxyMode::System | ProxyMode::None => return None,
            ProxyMode::Http => ProxyProtocol::Http,
            ProxyMode::Socks5 => ProxyProtocol::Socks5,
        };
        Some(match (self.proxy_host.as_deref(), self.proxy_port) {
            (Some(host), Some(port)) if !host.is_empty() => {
                ManualProxy::new(protocol, host, port).map_err(CoreError::from)
            }
            _ => Err(CoreError::ProxyIncomplete),
        })
    }

    /// 全部下载共用的速度上限，字节/秒；不限速时为 `None`。
    ///
    /// 开着限速、上限却是 0，只会出现在手改的配置里（设置页与命令层不放行）：按不限速下载，当成 0 字节每秒的话
    /// 下载会一直停着。警告由 [`ConfigStore`] 读入配置时记一次，这里每改一次设置都会被调到，不记。
    pub fn download_speed_cap(&self) -> Option<std::num::NonZeroU64> {
        if !self.limit_download_speed {
            return None;
        }
        std::num::NonZeroU64::new(self.download_speed_limit)
    }
}

/// 限速第一次打开时的上限，字节/秒（4 MiB/s）。
pub const DEFAULT_DOWNLOAD_SPEED_LIMIT: u64 = 4 * 1024 * 1024;

/// 从 config.json 读进来、内存里的设置表示不了、落盘时要原样带回去的内容（多半是更新的版本写的）：
/// 外观段、内存段、存档备份段里这个版本不认识的键，以及取值不认识、暂用默认值启动的枚举字段的原值。
///
/// 不放进 [`Appearance`]、[`MemorySettings`] 与 [`WorldBackupSettings`] 自己身上：这几个值原样进 IPC
/// 出参，内存与存档备份设置还会被设置页整份替换，放在段里要么漏给前端，要么被一次替换冲掉。它也不参与
/// 配置的序列化，只由 [`ConfigStore`] 读入时收下、落盘时写回。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CarriedOver {
    appearance: serde_json::Map<String, Value>,
    memory: serde_json::Map<String, Value>,
    world_backup: serde_json::Map<String, Value>,
    enum_originals: Vec<EnumOriginal>,
}

/// 一个取值不认识、暂用默认值的枚举字段。
///
/// 只要内存里还是载入时补上的默认值，就算没人改过，落盘时写回原值：后台写入（如记下已提示的更新版本）
/// 与改别的设置都会整份落盘，写进默认值的话，降级之后再升回去，新版本写的值就没了。改成别的取值并
/// 落过盘之后这条记录作废（见 [`ConfigStore::save_settling`]）。重新选一次当前显示的默认值不算改过：
/// 取值没变，界面上也分不出来。
#[derive(Debug, Clone, PartialEq, Eq)]
struct EnumOriginal {
    /// 同 [`ConfigFieldReset::field`]。
    field: &'static str,
    /// 文件里写的原值。
    original: String,
    /// 载入时补上的默认值序列化后的样子；默认是不写出这个键的（界面语言没选过）为 `None`。
    fallback: Option<Value>,
}

impl CarriedOver {
    /// 从读进来的 JSON 树上收下各段不认识的键。
    fn collect(tree: &Value) -> serde_json::Result<Self> {
        Ok(Self {
            appearance: unrecognized_keys::<Appearance>(tree.get("appearance"))?,
            memory: unrecognized_keys::<MemorySettings>(tree.get("memory"))?,
            world_backup: unrecognized_keys::<WorldBackupSettings>(tree.get("world_backup"))?,
            enum_originals: Vec::new(),
        })
    }

    /// 记下退回默认的枚举字段的原值，连同载入后实际补上的取值。
    fn note_fallbacks(
        &mut self,
        config: &PetalfallConfig,
        resets: &[ConfigFieldReset],
    ) -> serde_json::Result<()> {
        if resets.is_empty() {
            return Ok(());
        }
        let written = serde_json::to_value(config)?;
        for reset in resets {
            self.enum_originals.push(EnumOriginal {
                field: reset.field,
                original: reset.value.clone(),
                fallback: written.pointer(&json_pointer(reset.field)).cloned(),
            });
        }
        Ok(())
    }

    /// 把收下的内容写回要落盘的 JSON 树：不认识的键与同段认识的键并排，没人改过的枚举字段换回原值。
    /// 交回这次换回了原值的字段。
    fn restore_into(&self, tree: &mut Value) -> serde_json::Result<Vec<&'static str>> {
        for (section, keys) in [
            ("appearance", &self.appearance),
            ("memory", &self.memory),
            ("world_backup", &self.world_backup),
        ] {
            if keys.is_empty() {
                continue;
            }
            let object = tree
                .get_mut(section)
                .and_then(Value::as_object_mut)
                .ok_or_else(|| {
                    <serde_json::Error as serde::ser::Error>::custom(format!(
                        "配置的 {section} 段未序列化为对象，无法带回未识别的键"
                    ))
                })?;
            for (key, value) in keys {
                // 收下时已经排除了认识的键，不会重名；万一重名，以内存里的设置为准。
                object.entry(key.clone()).or_insert_with(|| value.clone());
            }
        }
        let mut restored = Vec::new();
        for entry in &self.enum_originals {
            if tree.pointer(&json_pointer(entry.field)) != entry.fallback.as_ref() {
                continue;
            }
            let (section, key) = section_and_key(entry.field);
            tree.pointer_mut(&section)
                .and_then(Value::as_object_mut)
                .ok_or_else(|| missing_section(entry.field))?
                .insert(key.to_owned(), Value::String(entry.original.clone()));
            restored.push(entry.field);
        }
        Ok(restored)
    }
}

/// 点号连接的字段位置换成 JSON Pointer，如 `appearance.mode` 换成 `/appearance/mode`。
fn json_pointer(field: &str) -> String {
    format!("/{}", field.replace('.', "/"))
}

/// 点号连接的字段位置拆成所在段的 JSON Pointer 与键名，如 `appearance.mode` 拆成 `/appearance` 与 `mode`；
/// 顶层字段的段是空串，指向整份配置。
fn section_and_key(field: &str) -> (String, &str) {
    match field.rsplit_once('.') {
        Some((section, key)) => (json_pointer(section), key),
        None => (String::new(), field),
    }
}

fn missing_section(field: &str) -> serde_json::Error {
    <serde_json::Error as serde::ser::Error>::custom(format!(
        "配置序列化后未找到登记的枚举字段 {field} 所在的段"
    ))
}

/// 一段设置里这个版本不认识的键。认不认识交给段自己的反序列化：flatten 进来的结构先领走自己的字段，
/// 剩下的才归保留区，与整份配置的解析是同一套规则。段缺省、或写成 serde 也接受的数组形式（没有键名）时
/// 没有要收的键。
fn unrecognized_keys<S: DeserializeOwned>(
    section: Option<&Value>,
) -> serde_json::Result<serde_json::Map<String, Value>> {
    #[derive(Deserialize)]
    struct Split<S> {
        #[serde(flatten)]
        _known: S,
        #[serde(flatten)]
        rest: serde_json::Map<String, Value>,
    }
    match section {
        Some(object @ Value::Object(_)) => Ok(Split::<S>::deserialize(object)?.rest),
        _ => Ok(serde_json::Map::new()),
    }
}

/// 系统显示语言对应的界面语言，不看用户选过什么。给读配置之前就要显示文字的场合用：数据目录的关卡拦下启动时，
/// `config.json` 还不能读。读过配置之后一律用 [`Petalfall::ui_language`]。
pub fn system_ui_language() -> UiLanguage {
    UiLanguage::from_system_tag(sys_locale::get_locale().as_deref())
}

impl Petalfall {
    /// 修改全局窗口尺寸，传入 None 恢复默认尺寸。
    pub fn set_default_resolution(&mut self, resolution: Option<Resolution>) {
        self.config_mut().default_resolution = resolution;
    }

    /// 设置默认全屏启动。
    pub fn set_default_fullscreen(&mut self, enabled: bool) {
        self.config_mut().default_fullscreen = enabled;
    }

    /// 替换全局追加的 JVM 参数。
    pub fn set_global_jvm_args(&mut self, args: Vec<String>) {
        self.config_mut().global_jvm_args = args;
    }

    /// 替换传给游戏进程的全局环境变量。
    pub fn set_global_env_vars(&mut self, env: Vec<EnvVar>) {
        self.config_mut().global_env_vars = env;
    }

    /// 设置隔离实例是否共用截图目录。
    pub fn set_shared_screenshots(&mut self, enabled: bool) {
        self.config_mut().shared_screenshots = enabled;
    }

    /// 本次生效的界面语言：选过的照用，没选过按系统显示语言推出。
    pub fn ui_language(&self) -> UiLanguage {
        match self.config().language {
            Some(language) => language,
            None => UiLanguage::from_system_tag(self.system_language().as_deref()),
        }
    }

    /// 设置界面语言，之后不再跟随系统；落盘仍需调用 [`Petalfall::save_config`]。
    pub fn set_language(&mut self, language: UiLanguage) {
        self.config_mut().language = Some(language);
    }
}

/// 配置文件没能原样读进来时做的处置，供界面提示。两种处置不会同时出现。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigRecovery {
    /// 整份读不出来（不是合法 JSON、类型对不上）：坏文件改名留存，按全默认配置继续。
    Reset {
        /// 坏文件改名后的路径，原样保留着用户的内容。
        preserved: PathBuf,
        /// 解析失败的原因。通常含行列；不认识的取值退回后结构仍对不上时，报的是退回之后的错误，不含行列。
        error: String,
    },
    /// 只有枚举字段的取值不认识：这几项按默认值，其余设置照常读入，文件原样不动。
    FieldsReset(Vec<ConfigFieldReset>),
}

/// 一个因取值不认识而退回默认的枚举字段。
///
/// 文件不因此改写。之后整份落盘（改别的设置、后台记下已提示的更新版本）时，这一项只要还是暂用的
/// 默认值就写回原值，降级后再升回去，新版本写的值还在；用户把它改成别的取值，才按新值写。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigFieldReset {
    /// 字段在 config.json 里的位置，嵌套用点号连接，如 `language`、`appearance.mode`。
    pub field: &'static str,
    /// 文件里写的原值。
    pub value: String,
}

/// config.json 里取值是枚举的字段。只有登记在这里的字段享有字段级的前向兼容；新增枚举字段漏登记时，
/// 测试按默认配置里的字符串取值核对出来。
const ENUM_FIELDS: &[EnumField] = &[
    EnumField::of::<DownloadSourcePolicy>("download_source"),
    EnumField::of::<DownloadSourcePolicy>("version_list_source"),
    EnumField::of::<IsolationPolicy>("isolation_policy"),
    EnumField::of::<crate::appearance::AppearanceMode>("appearance.mode"),
    EnumField::of::<crate::appearance::AccentColor>("appearance.accent"),
    EnumField::of::<crate::appearance::CoverStyle>("appearance.cover_background"),
    EnumField::of::<crate::appearance::UiScale>("appearance.ui_scale"),
    EnumField::of::<AfterLaunch>("after_launch"),
    EnumField::of::<UiLanguage>("language"),
    EnumField::of::<ProxyMode>("proxy_mode"),
];

struct EnumField {
    path: &'static str,
    known: fn(&str) -> bool,
}

impl EnumField {
    const fn of<E: DeserializeOwned>(path: &'static str) -> Self {
        Self {
            path,
            known: is_variant::<E>,
        }
    }
}

/// 按枚举自己的 serde 名判定，与整份配置的解析共用同一套名字（含大小写）。
fn is_variant<E: DeserializeOwned>(value: &str) -> bool {
    serde_json::from_value::<E>(Value::String(value.to_owned())).is_ok()
}

/// 把登记字段里不认识的字符串取值从 JSON 树上摘掉，交给 `#[serde(default)]` 补默认值。
/// 只认字符串：取值是数字、null、对象，或上层不是对象，都属于类型对不上，留给反序列化报错。
fn take_unknown_enum_values(root: &mut Value) -> Vec<ConfigFieldReset> {
    let mut resets = Vec::new();
    for field in ENUM_FIELDS {
        let (parent, leaf) = section_and_key(field.path);
        let Some(object) = root.pointer_mut(&parent).and_then(Value::as_object_mut) else {
            continue;
        };
        if let Some(Value::String(raw)) = object.get(leaf)
            && !(field.known)(raw)
        {
            resets.push(ConfigFieldReset {
                field: field.path,
                value: raw.clone(),
            });
            object.remove(leaf);
        }
    }
    resets
}

/// 配置里的 Java 路径换成规整后的分隔符。探测报出的路径都是规整过的，界面比对、移除时匹配都按文本：
/// 文件里留着旧的混合写法的话，明明还在的 Java 会被说成已失效，移除时也对不上。
fn settle_java_paths(config: &mut PetalfallConfig) {
    if let Some(path) = &mut config.default_java {
        *path = normalize_separators(path);
    }
    for path in &mut config.extra_java_paths {
        *path = normalize_separators(path);
    }
}

/// 坏配置文件改名用的后缀前缀，后面接本地时间 `YYYYMMDD-HHMMSS`。
const BROKEN_SUFFIX: &str = ".broken-";

/// 配置文件的读写存储。默认位置 `<数据目录>/config.json`，可注入路径供测试。
pub struct ConfigStore {
    path: PathBuf,
}

impl ConfigStore {
    /// 指定配置文件路径构造。
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// 配置文件路径。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 载入配置。文件不存在返回全默认；存在但内容损坏冒泡 [`CoreError::ConfigParse`]。
    /// 枚举字段的取值不认识不算损坏：那几项退回默认、记进日志，其余照常读入。
    pub async fn load(&self) -> Result<PetalfallConfig> {
        Ok(self.load_reporting().await?.0)
    }

    /// 载入配置，连同取值不认识、退回默认的枚举字段。
    async fn load_reporting(&self) -> Result<(PetalfallConfig, Vec<ConfigFieldReset>)> {
        match tokio::fs::read(&self.path).await {
            Ok(bytes) => self.parse(&bytes),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                Ok((PetalfallConfig::default(), Vec::new()))
            }
            Err(source) => Err(CoreError::ConfigIo {
                path: self.path.clone(),
                source,
            }),
        }
    }

    fn parse(&self, bytes: &[u8]) -> Result<(PetalfallConfig, Vec<ConfigFieldReset>)> {
        let parse_error = |source| CoreError::ConfigParse {
            path: self.path.clone(),
            source,
        };
        // 先整份严格解析：读得出来的文件不必摘取值，结构损坏时也报这里带行列的原错误。
        let strict = serde_json::from_slice::<PetalfallConfig>(bytes);
        let mut tree: Value = serde_json::from_slice(bytes).map_err(parse_error)?;
        let (mut config, resets) = match strict {
            Ok(config) => (config, Vec::new()),
            Err(strict) => {
                let resets = take_unknown_enum_values(&mut tree);
                if resets.is_empty() {
                    return Err(parse_error(strict));
                }
                // 退回之后仍对不上就是结构损坏。报退回之后的错误：严格解析的那个多半指向刚退回的取值，不是原因。
                let config = PetalfallConfig::deserialize(&tree).map_err(parse_error)?;
                (config, resets)
            }
        };
        config.check_launch_defaults().map_err(parse_error)?;
        let mut carried_over = CarriedOver::collect(&tree).map_err(parse_error)?;
        carried_over
            .note_fallbacks(&config, &resets)
            .map_err(CoreError::ConfigSerialize)?;
        config.carried_over = carried_over;
        settle_java_paths(&mut config);
        if config.limit_download_speed && config.download_speed_limit == 0 {
            tracing::warn!(
                path = %self.path.display(),
                "配置里开着限速，上限却是 0，按不限速下载"
            );
        }
        for reset in &resets {
            tracing::warn!(
                path = %self.path.display(),
                field = reset.field,
                value = %reset.value,
                "配置项的取值这个版本不认识，本次按默认值启动，文件未改写"
            );
        }
        Ok((config, resets))
    }

    /// 载入配置；内容损坏（不是合法 JSON、类型对不上）时把坏文件改名为
    /// `config.json.broken-<本地时间>` 留作现场，按全默认配置继续，并交回这次处置的经过。
    /// 只是枚举取值不认识（降级后遇到新版本写的值）时不动文件，只把那几项退回默认并交回。
    ///
    /// 读文件本身失败、改名失败仍然报错：这时继续的话，下一次保存会把用户的文件覆盖掉。
    pub async fn load_or_preserve(&self) -> Result<(PetalfallConfig, Option<ConfigRecovery>)> {
        let parse_error = match self.load_reporting().await {
            Ok((config, resets)) if resets.is_empty() => return Ok((config, None)),
            Ok((config, resets)) => return Ok((config, Some(ConfigRecovery::FieldsReset(resets)))),
            Err(CoreError::ConfigParse { source, .. }) => source,
            Err(other) => return Err(other),
        };
        let preserved = self.preserve_broken().await?;
        tracing::error!(
            path = %self.path.display(),
            preserved = %preserved.display(),
            error = %parse_error,
            "配置文件读不出来，已改名留存，按默认配置启动"
        );
        Ok((
            PetalfallConfig::default(),
            Some(ConfigRecovery::Reset {
                preserved,
                error: parse_error.to_string(),
            }),
        ))
    }

    /// 把坏配置文件改名到同目录下一个还没被占用的留存名，返回新路径。
    async fn preserve_broken(&self) -> Result<PathBuf> {
        let now = Local::now();
        let stamp = format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}",
            now.year(),
            now.month(),
            now.day(),
            now.hour(),
            now.minute(),
            now.second()
        );
        let base = format!("{}{BROKEN_SUFFIX}{stamp}", self.path.display());
        let mut candidate = PathBuf::from(&base);
        let mut attempt = 1u32;
        // 同一秒里再坏一次（极少见）也不能覆盖上一份留存。
        while tokio::fs::try_exists(&candidate)
            .await
            .map_err(|source| CoreError::ConfigIo {
                path: candidate.clone(),
                source,
            })?
        {
            attempt += 1;
            candidate = PathBuf::from(format!("{base}-{attempt}"));
        }
        tokio::fs::rename(&self.path, &candidate)
            .await
            .map_err(|source| CoreError::ConfigIo {
                path: self.path.clone(),
                source,
            })?;
        Ok(candidate)
    }

    /// 持久化配置（原子写入，带父目录创建）。读入时收下的各段不认识的键一并写回；取值不认识、内存里
    /// 仍是暂用默认值的枚举字段写回原值。
    ///
    /// 只写不记：同一份配置改成别的取值落过盘、再改回默认时，这里仍会写回原值。门面落盘走
    /// [`Petalfall::save_config`]，会把作废的原值一并去掉。
    pub async fn save(&self, config: &PetalfallConfig) -> Result<()> {
        self.write(config).await.map(drop)
    }

    /// 同 [`ConfigStore::save`]，写成功后把已被新值顶掉的原值从内存里去掉：文件里已经是新值了，
    /// 之后用户再改回默认，也该按默认写，而不是把早先的原值翻出来。
    pub(crate) async fn save_settling(&self, config: &mut PetalfallConfig) -> Result<()> {
        let restored = self.write(config).await?;
        config
            .carried_over
            .enum_originals
            .retain(|entry| restored.contains(&entry.field));
        Ok(())
    }

    /// 落盘，交回这次换回了原值的枚举字段。
    async fn write(&self, config: &PetalfallConfig) -> Result<Vec<&'static str>> {
        config
            .check_launch_defaults()
            .map_err(CoreError::ConfigSerialize)?;
        let mut tree = serde_json::to_value(config).map_err(CoreError::ConfigSerialize)?;
        let restored = config
            .carried_over
            .restore_into(&mut tree)
            .map_err(CoreError::ConfigSerialize)?;
        let bytes = serde_json::to_vec_pretty(&tree).map_err(CoreError::ConfigSerialize)?;
        petalfall_base::fs::atomic_write(&self.path, &bytes).await?;
        Ok(restored)
    }
}

#[cfg(test)]
mod tests;
