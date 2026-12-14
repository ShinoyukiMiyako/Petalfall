//! 依赖图与安装计划。
//!
//! 安装一个 Mod 往往要连带装它的前置。这里把「要装哪些」先算成一份可检视的计划再落盘，而不是边下
//! 边解析：计划算完才知道总共几个文件、哪些其实已经装过、哪些依赖压根找不到匹配版本——这些都必须
//! 在玩家按下确认之前摆到他面前。
//!
//! 三条决策：
//!
//! 一、只自动收 Required 依赖。Optional 装了未必想要，列进 [`InstallPlan::optional`] 由玩家勾选，勾选了的
//! 与必需前置走同一条解析路径。Incompatible 装了必炸，Embedded 已经打包在主文件里再装一份会重复加载。
//! 这几类一律跳过，但跳过的事实要写进 [`InstallPlan::skipped`] 如实告知。
//!
//! 二、找不到匹配版本的依赖不中断整个计划。主 Mod 仍然可以装，代价（大概率启动即崩）由 UI 明说，
//! 决定权交还玩家——直接失败会把「我只是想试试」这种完全合理的诉求也一并堵死。
//!
//! 三、实例里已经装着的前置（任何版本）不动，计划项标成已满足。作者没钉版本就是「有就行」，
//! 启动器擅自把玩家现有的前置换成最新版，换来的可能是一个别的 Mod 不认的版本；要升级走更新检查。
//! 从别的平台装来的、整合包自带或手动放进来而没有来源记录的同样算：计划按文件名去对这个工程的版本列表
//! （见 [`Petalfall::adopt_installed_copy`]），对不上的由落位层按 jar 里的 Mod 标识认出来并保留原来那份。
//! 装着的那一版在平台上已经下架也一样算已满足，计划只按卷宗列出它（[`PlannedItem::delisted`]）。
//! 玩家给这个前置设了更新检查（忽略或锁定）时，作者钉了版本也不换，计划如实说明：更新不走确认计划，
//! 换了玩家都不知道，他的设置就成了摆设。

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

use petalfall_modplatform::{
    DependencyIssue, DependencyKind, InstalledMod, ModLoader, ModVersionInfo, Platform,
    ReleaseChannel,
};
use serde::Serialize;

use crate::compat::{
    Compatibility, RunnableLoaders, classify, instance_loaders, instance_mc_version,
    instance_mod_loaders, prefer_own_builds, runnable_loaders,
};
use crate::connector::{self, CONNECTOR_PROJECT, FFAPI_PROJECT};
use crate::data_format::GuardMode;
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::install::LoaderChoice;
use crate::ledger::{Ledger, LedgerEntry, UpdateHold};
use crate::modfs::{ledger_key, present};
use crate::mods::{InstanceDirs, scan_installed};
use crate::modversions::sort_by_published_desc;
use crate::starter::{FABRIC_API_PROJECT, QFAPI_PROJECT};

/// 计划里的一项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlannedItem {
    /// 待安装的版本。
    pub version: ModVersionInfo,
    /// 工程标题；平台没返回为 `None`。
    pub title: Option<String>,
    /// 工程图标地址；平台没给为 `None`。
    pub icon_url: Option<String>,
    /// 因谁被带进来（project_id）；用户主动装的为 `None`。
    pub required_by: Option<String>,
    /// 该实例里已装着这一项，本次跳过下载。主项指同工程同版本；前置指同工程的任意版本。
    pub already_satisfied: bool,
    /// 实例里装着的这一版在平台上已经找不到（下架或删除），只出现在已满足的前置上；为假时不序列化，
    /// 其余计划项的形状不变。
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub delisted: bool,
    /// 作者钉的版本比实例里那份新、落盘时要换掉的旧文件（启用态文件名）；没有要换的为 `None`，不序列化。
    /// 前置只有在这里写明了才换掉现有的文件，其余一律保留原来那份。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaces: Option<String>,
    /// 这一版是作者钉的：钉它的那个文件名。只在后端流转，落盘时没有照办要在说明里写出是谁钉的。
    #[serde(skip)]
    pub pinned_by: Option<String>,
}

/// 计划里某一项声明、实例里还没有的可选前置：装不装由玩家勾选。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OptionalDependency {
    /// 工程标识，取顶替之后的（桥接时 Fabric API 换成 FFAPI、Quilt 实例上换成 QFAPI）。
    pub project_id: String,
    /// 工程标题；平台没返回为 `None`。
    pub title: Option<String>,
    /// 声明它的计划项（project_id）。
    pub declared_by: String,
}

/// 一次安装的完整计划。
///
/// `items[0]` 恒为用户主动选的那个（`required_by` 为 `None`），其余为按依赖关系展开的前置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstallPlan {
    /// 待安装项，主 Mod 在前，依赖在后。
    pub items: Vec<PlannedItem>,
    /// 计划里各项声明的可选前置，按工程去重、先声明的在前。已在计划里或实例里已装的不列；玩家勾选了的
    /// 同时在 `items` 里，解析不出版本时说明在 `skipped` 里。
    pub optional: Vec<OptionalDependency>,
    /// 被跳过的依赖说明，供 UI 如实告知而不是假装没有。
    pub skipped: Vec<SkipNote>,
    /// `skipped` 里说必需前置的那几条：被保留、已下架、没有适配版本或无从解析。更新不走确认计划，这几条
    /// 要随结果带回去告诉玩家。可选、内嵌、工具类与不兼容声明不算：它们每次更新都在，混进来就成了噪声。
    /// 只在后端流转，确认计划的界面读完整的 `skipped`。
    #[serde(skip)]
    pub unmet: Vec<SkipNote>,
}

/// 补装时要重跑一次安装计划的要求方：它的当前版本已装，计划里只剩它缺的必需前置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RepairTarget {
    pub platform: Platform,
    pub project_id: String,
    /// 要求方当前装着的平台版本。
    pub version_id: String,
    /// 要求方在 mods 目录里的文件名。
    pub file_name: String,
    /// 工程标题；平台没返回为 `None`。
    pub title: Option<String>,
    /// 它要补的前置的下载总量；有一项平台没给大小时为 `None`。
    pub download_bytes: Option<u64>,
}

/// 缺的前置为什么不能自动补装。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UnresolvedReason {
    /// 要求方没有平台来源（卷宗里没有它）。
    LocalDependent,
    /// 要求方的平台版本没有给出可装的必需前置。
    NotDeclared,
    /// 要求方当前装着的版本在平台上已不存在。
    VersionGone,
    /// 要求方来自 CurseForge，当前构建没有 CurseForge API key。
    CurseforgeKeyMissing,
}

/// 一个不能自动补装的前置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnresolvedRequirement {
    /// 缺的 mod id。
    pub id: String,
    /// 需要它的已启用文件名，排序去重。
    pub required_by: Vec<String>,
    pub reason: UnresolvedReason,
}

/// 缺前置的补装计划。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DependencyRepairPlan {
    /// 要按当前版本重跑安装的要求方，按文件名排序。
    pub targets: Vec<RepairTarget>,
    /// 将要安装的前置，按（平台, 工程）去重；`required_by` 是带它进来的要求方工程。
    pub items: Vec<PlannedItem>,
    /// 各计划里没有照办的必需前置说明，去重。
    pub skipped: Vec<SkipNote>,
    /// 不能自动补装的前置，按（id, 原因）聚合，按 id 排序。
    pub unresolved: Vec<UnresolvedRequirement>,
}

/// 同一个平台版本的要求方（同一个 jar 的几份拷贝）只算一次计划。
struct RepairGroup<'a> {
    entry: &'a LedgerEntry,
    /// 这个版本在 mods 目录里的文件名，按文件名排序。
    files: Vec<String>,
    /// 这些文件缺的 mod id。
    ids: BTreeSet<String>,
}

/// 判定依赖版本所需的实例事实。
pub(crate) struct InstanceFacts {
    /// 实例的 MC 版本；版本 JSON 给不出任何线索时为 `None`。
    mc_version: Option<String>,
    /// 已装加载器的小写名。OptiFine 这类非 Mod 加载器也在其中，由 [`classify`] 自行忽略。
    loaders: Vec<String>,
    /// 能跑哪些加载器的 Mod：`all` 是下推给平台的过滤条件（认不出的名字已剔除），`borrowed` 给挑构建用。
    mod_loaders: RunnableLoaders,
    /// 这份计划的主项是经 Sinytra Connector 跑的 Fabric 构建：前置原生构建用不上时可以退到 Fabric 构建，
    /// Fabric API 由 FFAPI 顶替。
    bridged: bool,
}

impl InstanceFacts {
    /// 还没装上的目标（升级游戏版本时的目标版本与加载器）的事实；`loader` 为 `None` 是原版。
    pub(crate) fn for_target(mc_version: &str, loader: Option<LoaderChoice>) -> Self {
        let installed: Vec<ModLoader> = loader
            .map(|choice| match choice {
                LoaderChoice::Fabric => ModLoader::Fabric,
                LoaderChoice::Quilt => ModLoader::Quilt,
                LoaderChoice::Forge => ModLoader::Forge,
                LoaderChoice::NeoForge => ModLoader::NeoForge,
            })
            .into_iter()
            .collect();
        Self {
            mc_version: Some(mc_version.to_owned()),
            loaders: loader
                .map(|choice| choice.key().to_owned())
                .into_iter()
                .collect(),
            mod_loaders: runnable_loaders(&installed, Some(mc_version)),
            bridged: false,
        }
    }

    /// 下推给平台版本列表的加载器过滤条件。
    pub(crate) fn filter_loaders(&self) -> &[ModLoader] {
        &self.mod_loaders.all
    }
}

/// 一条跳过说明：哪一种情形加上它的参数，句子由界面按语言写（`app/src/copy/dep-notes.ts`）。
///
/// `project` 先记工程标识，等整份计划的标题批量取回后换成标题：依赖声明只带标识不带名字，逐条去问平台要名字就是
/// 逐条一次请求。取不到标题时留着标识，宁可显示一串 id，也不能因为名字取不到就把这条依赖从说明里抹掉。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SkipNote {
    /// `file_name` 的一条必需前置没有工程标识，无从解析。
    MissingProjectId { file_name: String },
    /// 指定的版本在平台上已不存在。
    PinnedGone { project: String, version_id: String },
    /// 没有适配这个实例的版本。
    NoCompatibleVersion { project: String },
    /// 工程在平台上已不存在。
    ProjectGone { project: String },
    /// 按更新设置保留着现有版本，没有换成 `file_name` 指定的版本。
    HeldBack { project: String, file_name: String },
    /// 现有的版本比 `file_name` 指定的新，没有换。
    PinOlderThanInstalled { project: String, file_name: String },
    /// 落盘前才按 Mod 标识认出实例里已有它，与 `file_name` 指定的版本比不出新旧，没有换。
    KeptExisting { project: String, file_name: String },
    /// `file_name` 指定的版本不适配这个实例，已改用适配的版本。
    PinIncompatible { project: String, file_name: String },
    /// 可选前置的声明没有工程标识：无从列给玩家勾选。有标识的进 [`InstallPlan::optional`]。
    Optional,
    /// `file_name` 声明与它不兼容。
    Incompatible {
        file_name: String,
        project: Option<String>,
    },
    /// 已打包在 `file_name` 内。
    Embedded {
        file_name: String,
        project: Option<String>,
    },
    /// 工具类关联，不自动安装。
    Tool { project: Option<String> },
    /// 补装前置时，`name` 在动手之前已更换版本或已移除，它缺的前置一个也没装。
    RequirerChanged { name: String },
}

impl SkipNote {
    /// 这条说的是必需前置没有照办，而不是一条本来就不要求装的声明。
    fn is_required(&self) -> bool {
        matches!(
            self,
            SkipNote::MissingProjectId { .. }
                | SkipNote::PinnedGone { .. }
                | SkipNote::NoCompatibleVersion { .. }
                | SkipNote::ProjectGone { .. }
                | SkipNote::HeldBack { .. }
                | SkipNote::KeptExisting { .. }
        )
    }

    /// 说明里提到的工程；没有工程标识的为 `None`。
    fn project_mut(&mut self) -> Option<&mut String> {
        match self {
            SkipNote::MissingProjectId { .. }
            | SkipNote::Optional
            | SkipNote::RequirerChanged { .. } => None,
            SkipNote::PinnedGone { project, .. }
            | SkipNote::NoCompatibleVersion { project }
            | SkipNote::ProjectGone { project }
            | SkipNote::HeldBack { project, .. }
            | SkipNote::PinOlderThanInstalled { project, .. }
            | SkipNote::KeptExisting { project, .. }
            | SkipNote::PinIncompatible { project, .. } => Some(project),
            SkipNote::Incompatible { project, .. }
            | SkipNote::Embedded { project, .. }
            | SkipNote::Tool { project } => project.as_mut(),
        }
    }
}

/// 作者钉的前置版本为什么没被采用。
enum PinRejection {
    OlderThanInstalled,
    Incompatible,
}

impl PinRejection {
    fn note(self, project: String, file_name: String) -> SkipNote {
        match self {
            PinRejection::OlderThanInstalled => {
                SkipNote::PinOlderThanInstalled { project, file_name }
            }
            PinRejection::Incompatible => SkipNote::PinIncompatible { project, file_name },
        }
    }
}

/// 一条必需依赖的解析结果。
enum Resolved {
    /// 选中的版本与它是否已装在实例里。
    Chosen(Box<ModVersionInfo>, bool),
    /// 实例里装着、平台上已找不到的那一版，只剩卷宗里的记录。
    Delisted(Box<LedgerEntry>),
    /// 没有可用版本，附跳过说明。
    Skipped(SkipNote),
}

impl Resolved {
    /// 交成 `required_by` 名下的计划项；没有可用版本时把说明记进 `notes`，不出计划项。
    fn into_child(self, required_by: &str, notes: &mut Vec<SkipNote>) -> Option<PlannedItem> {
        match self {
            Resolved::Chosen(chosen, installed) => Some(PlannedItem::from_platform(
                *chosen,
                Some(required_by.to_owned()),
                installed,
            )),
            Resolved::Delisted(entry) => {
                Some(PlannedItem::from_ledger(*entry, required_by.to_owned()))
            }
            Resolved::Skipped(note) => {
                notes.push(note);
                None
            }
        }
    }
}

impl PlannedItem {
    /// 平台上取到的版本进计划；标题与图标等整份计划算完后批量补。
    fn from_platform(
        version: ModVersionInfo,
        required_by: Option<String>,
        already_satisfied: bool,
    ) -> Self {
        Self {
            version,
            title: None,
            icon_url: None,
            required_by,
            already_satisfied,
            delisted: false,
            replaces: None,
            pinned_by: None,
        }
    }

    /// 已装、但平台上已找不到的前置：只按卷宗列出，不替玩家换版本，也不展开它的前置。
    ///
    /// 版本视图只填卷宗记着的事实（版本 id、工程、平台、文件名、sha1、版本号），发布通道、适配版本、
    /// 加载器、大小、直链、发布时间与依赖都只有平台知道：空着给出，发布通道按正式版给出。这一形态
    /// 恒为已满足，既不参与择优也不下载，这些字段没有读者。卷宗没记版本号时用版本 id 顶上，展示名
    /// 用文件名：玩家在 mods 目录里认得的就是它。标题与图标先取卷宗那份，平台上工程还在时再被
    /// 平台的覆盖。
    fn from_ledger(entry: LedgerEntry, required_by: String) -> Self {
        let version = ModVersionInfo {
            version_number: entry
                .version_number
                .unwrap_or_else(|| entry.version_id.clone()),
            version_id: entry.version_id,
            project_id: entry.project_id,
            platform: entry.platform,
            name: entry.file_name.clone(),
            release_channel: ReleaseChannel::Release,
            game_versions: Vec::new(),
            loaders: Vec::new(),
            kinds: Vec::new(),
            file_name: entry.file_name,
            file_size: None,
            sha1: entry.sha1,
            download_url: None,
            date_published: String::new(),
            dependencies: Vec::new(),
        };
        Self {
            version,
            title: entry.title,
            icon_url: entry.icon_url,
            required_by: Some(required_by),
            already_satisfied: true,
            delisted: true,
            replaces: None,
            pinned_by: None,
        }
    }
}

/// mods 目录的扫描结果，一份计划里第一次要看已装的 jar 时才扫，之后复用。
#[derive(Default)]
struct InstalledJars(Option<Vec<InstalledMod>>);

impl InstalledJars {
    async fn get(&mut self, dirs: &InstanceDirs) -> Result<&[InstalledMod]> {
        let jars = match self.0.take() {
            Some(jars) => jars,
            None => scan_installed(dirs).await?,
        };
        Ok(self.0.insert(jars))
    }
}

impl Petalfall {
    /// 解析依赖并产出安装计划。
    ///
    /// 栈式深度优先展开，`visited` 按 project_id 去重：真实数据里存在 A 依赖 B、B 又反过来声明依赖 A
    /// 的环（两个 Mod 互相集成时很常见），不去重会直接死循环。同一工程被多个父项要求时也只进计划一次。
    ///
    /// 网络故障与平台报错照常冒泡：那是「查不到」而非「没有」，把它压成一条 skipped 说明会让玩家以为
    /// 依赖真的不存在。平台明确回了「没有这个工程」才算没有（见 [`project_gone`]）。
    ///
    /// `optional` 是玩家勾选的可选前置（工程标识）。可选声明与必需声明一样先做顶替，已在计划里或实例里
    /// 已装的不列，其余列进 [`InstallPlan::optional`]；勾选了的从去重开始与必需前置走同一段，`required_by`
    /// 是声明它的那一项。对不上任何一条可选声明的标识不起作用：玩家取消上一层勾选后，下一层的勾选还留在
    /// 集合里。没有勾选时只多一份清单，不多发请求。
    ///
    /// 认前置要扫 mods 目录，扫描会写元数据缓存，所以先以「使用」方式核对游戏目录的数据格式记号。
    pub async fn plan_install(
        &self,
        version_id: &str,
        platform: Platform,
        project_id: &str,
        mod_version_id: &str,
        optional: &[String],
    ) -> Result<InstallPlan> {
        self.guard_game_dir(GuardMode::Use).await?;
        // 先把本地事实拿全：实例不存在时在触网之前就短路。
        let instance = self.resolve_instance(version_id).await?;
        let mut facts = InstanceFacts {
            mc_version: instance_mc_version(&instance),
            loaders: instance_loaders(&instance),
            mod_loaders: instance_mod_loaders(&instance),
            bridged: false,
        };
        let dirs = self.instance_dirs(&instance).await?;
        // 这份拷贝只供本次计划用：认出来的前置记进它，不写回卷宗。
        let mut ledger = self.ledger_store(version_id).load().await?;
        let mut jars = InstalledJars::default();

        // 主项按版本 id 精确取（单版本端点），不做择优、也不带实例过滤：玩家在版本下拉里选了哪个就是
        // 哪个。带上过滤条件会把他刻意选的「不完全匹配但想试试」的版本筛没，然后报一句「版本不存在」。
        let root = self
            .get_mod_version(platform, project_id, mod_version_id)
            .await?;
        // 前端只在玩家选了桥接时才让原生跑不了的 Fabric 构建进到这里，主项本身就说明了要不要桥接：安装、
        // 更新与补装都经这里，不必另传参数。
        facts.bridged = root.platform == Platform::Modrinth
            && connector::native_loader(&facts.mod_loaders.all).is_some()
            && connector::needs_bridge(&root, &facts.mod_loaders.all);

        let mut items: Vec<PlannedItem> = Vec::new();
        let mut offered: Vec<OptionalDependency> = Vec::new();
        let mut notes: Vec<SkipNote> = Vec::new();
        // 去重键取平台返回的规范 project_id，而不是入参——入参可能是 slug，与依赖声明里的 id 对不上。
        let mut visited: HashSet<String> = HashSet::from([root.project_id.clone()]);
        let root_satisfied = installed_exact(&ledger, &dirs.mods_dir, &root).await?;
        // 主项的 Fabric 构建离了 Connector 跑不起来，Connector 却不在它的依赖声明里：作为它的第一条必需前置，
        // 先于它自己声明的前置解析。
        let mut bridge: Option<PlannedItem> = None;
        if facts.bridged && visited.insert(CONNECTOR_PROJECT.to_owned()) {
            bridge = self
                .resolve_connector(&facts, &ledger, &dirs)
                .await?
                .and_then(|resolved| resolved.into_child(&root.project_id, &mut notes));
        }
        let mut stack: Vec<PlannedItem> =
            vec![PlannedItem::from_platform(root, None, root_satisfied)];

        while let Some(item) = stack.pop() {
            let version = &item.version;
            // 主项最先出栈，Connector 只会落在它名下，排在第一位。
            let mut children: Vec<PlannedItem> = bridge.take().into_iter().collect();

            for dep in &version.dependencies {
                let dep_project = dep.project_id.clone();
                match dep.kind {
                    DependencyKind::Required | DependencyKind::Optional => {
                        let Some(dep_project) = dep_project else {
                            notes.push(match dep.kind {
                                DependencyKind::Optional => SkipNote::Optional,
                                _ => SkipNote::MissingProjectId {
                                    file_name: version.file_name.clone(),
                                },
                            });
                            continue;
                        };
                        // 换成 QFAPI 或 FFAPI 时作者钉的是 Fabric API 的版本，对顶替的工程没有意义，一并丢掉。
                        let stand_in = match bridge_stand_in(platform, &dep_project, &facts) {
                            Some(stand_in) => Some(stand_in),
                            None => {
                                quilt_stand_in(
                                    platform,
                                    &dep_project,
                                    &facts,
                                    &ledger,
                                    &dirs,
                                    &mut jars,
                                )
                                .await?
                            }
                        };
                        let mut author_pin = match stand_in {
                            Some(_) => None,
                            None => dep.version_id.as_deref(),
                        };
                        let dep_project = stand_in.map_or(dep_project, str::to_owned);
                        // 可选前置先列给玩家，勾选了才往下解析。已在计划里或实例里已装着的不必问他；
                        // 装没装着与必需前置沿用已装版本时是同一个判定。
                        if dep.kind == DependencyKind::Optional {
                            if visited.contains(&dep_project)
                                || installed_version(
                                    &ledger,
                                    &dirs.mods_dir,
                                    platform,
                                    &dep_project,
                                    None,
                                )
                                .await?
                                .is_some()
                            {
                                continue;
                            }
                            if !offered.iter().any(|known| known.project_id == dep_project) {
                                offered.push(OptionalDependency {
                                    project_id: dep_project.clone(),
                                    title: None,
                                    declared_by: version.project_id.clone(),
                                });
                            }
                            if !optional.contains(&dep_project) {
                                continue;
                            }
                        }
                        // 已展开过（含环）就不再进计划：它要么已在 items 里，要么已被判为不可用。
                        if !visited.insert(dep_project.clone()) {
                            continue;
                        }
                        self.adopt_installed_copy(
                            platform,
                            &dep_project,
                            &facts,
                            &dirs,
                            &mut jars,
                            &mut ledger,
                        )
                        .await?;
                        let existing = installed_version(
                            &ledger,
                            &dirs.mods_dir,
                            platform,
                            &dep_project,
                            None,
                        )
                        .await?
                        .map(|entry| entry.file_name.clone());
                        // 实例里已装着的可选前置本来就不列给玩家；这一份是他勾选之后才认出来的，同样不动。
                        if dep.kind == DependencyKind::Optional && existing.is_some() {
                            author_pin = None;
                        }
                        if let Some(wanted) = author_pin
                            && held_back(&ledger, &dirs.mods_dir, platform, &dep_project, wanted)
                                .await?
                        {
                            notes.push(SkipNote::HeldBack {
                                project: dep_project.clone(),
                                file_name: version.file_name.clone(),
                            });
                            author_pin = None;
                        }
                        let (resolved, rejected) = self
                            .resolve_required(
                                platform,
                                &dep_project,
                                author_pin,
                                &facts,
                                &ledger,
                                &dirs.mods_dir,
                            )
                            .await?;
                        notes.extend(rejected.map(|rejection| {
                            rejection.note(dep_project.clone(), version.file_name.clone())
                        }));
                        let Some(mut child) = resolved.into_child(&version.project_id, &mut notes)
                        else {
                            continue;
                        };
                        if !child.already_satisfied {
                            // 实例里已有却仍要装的，只有作者钉的版本更新这一种。
                            child.replaces = existing;
                            child.pinned_by = author_pin
                                .filter(|pin| *pin == child.version.version_id)
                                .map(|_| version.file_name.clone());
                        }
                        children.push(child);
                    }
                    DependencyKind::Incompatible => notes.push(SkipNote::Incompatible {
                        file_name: version.file_name.clone(),
                        project: dep_project,
                    }),
                    DependencyKind::Embedded => notes.push(SkipNote::Embedded {
                        file_name: version.file_name.clone(),
                        project: dep_project,
                    }),
                    DependencyKind::Tool => notes.push(SkipNote::Tool {
                        project: dep_project,
                    }),
                }
            }

            // 反序压栈，让出栈顺序与依赖声明顺序一致：计划是给人看的，顺序抖动会让人以为算错了。
            for child in children.into_iter().rev() {
                stack.push(child);
            }
            items.push(item);
        }

        // 没勾选、列出之后又被别的项的必需声明带进计划的，不再让玩家勾：勾不勾它都要装（或已判为不可用）。
        // 这样结果与两条声明谁先谁后无关。
        offered
            .retain(|dep| optional.contains(&dep.project_id) || !visited.contains(&dep.project_id));

        // 整份计划的标题一次取齐：计划项、可选前置与跳过说明里提到的工程合成一个批次。
        let mut wanted: Vec<String> = items
            .iter()
            .map(|item| item.version.project_id.clone())
            .chain(offered.iter().map(|dep| dep.project_id.clone()))
            .chain(
                notes
                    .iter_mut()
                    .filter_map(|note| note.project_mut().cloned()),
            )
            .collect();
        wanted.sort();
        wanted.dedup();
        let infos = self.project_infos(platform, &wanted).await?;
        for item in &mut items {
            if let Some(info) = infos.get(&item.version.project_id) {
                item.title = Some(info.title.clone());
                item.icon_url = info.icon_url.clone();
            }
        }
        for dep in &mut offered {
            dep.title = infos.get(&dep.project_id).map(|info| info.title.clone());
        }
        for project in notes.iter_mut().filter_map(SkipNote::project_mut) {
            if let Some(info) = infos.get(project.as_str()) {
                project.clone_from(&info.title);
            }
        }
        let unmet = notes
            .iter()
            .filter(|note| note.is_required())
            .cloned()
            .collect();
        Ok(InstallPlan {
            items,
            optional: offered,
            skipped: notes,
            unmet,
        })
    }

    /// 缺前置的补装计划：对每个缺前置的要求方，按它在卷宗里的平台身份与当前版本重跑一次
    /// [`Petalfall::plan_install`]。
    ///
    /// 要求方的当前版本已装，计划的主项恒为已满足，剩下没装的就是它在平台上声明、实例里没有的必需前置。
    /// 描述文件里的 mod id 与平台工程标识对不上，这样不用另建一张 mod id 到工程的映射。只收提供方全都不在
    /// 的缺前置：提供方只是停用了的，该做的是启用它，不是再装一份。
    ///
    /// 要求方没有平台身份、平台上已没有它当前的版本、没有 CurseForge key 时，它缺的前置进 `unresolved`；
    /// 其余错误（断网、限流、5xx）照常冒泡：那是「查不到」，不是「装不了」。计划里没有照办的必需前置
    /// 不论这个要求方能不能成为补装目标都进 `skipped`，玩家要知道是哪个前置卡住了。
    pub async fn plan_dependency_repair(&self, version_id: &str) -> Result<DependencyRepairPlan> {
        let report = self.mod_dependency_report(version_id).await?;
        // 要求方文件名到它缺的 id；按文件名有序，计划与说明的顺序不随扫描顺序抖动。
        let mut wanted: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for issue in &report.issues {
            if let DependencyIssue::Missing {
                id,
                required_by,
                disabled_providers,
            } = issue
                && disabled_providers.is_empty()
            {
                for file in required_by {
                    wanted.entry(file.clone()).or_default().insert(id.clone());
                }
            }
        }
        let mut repair = DependencyRepairPlan {
            targets: Vec::new(),
            items: Vec::new(),
            skipped: Vec::new(),
            unresolved: Vec::new(),
        };
        if wanted.is_empty() {
            return Ok(repair);
        }

        let ledger = self.ledger_store(version_id).load().await?;
        let mut groups: Vec<RepairGroup> = Vec::new();
        for (file, ids) in wanted {
            let Some(entry) = ledger.find(ledger_key(&file)) else {
                for id in &ids {
                    note_unresolved(
                        &mut repair.unresolved,
                        id,
                        UnresolvedReason::LocalDependent,
                        std::slice::from_ref(&file),
                    );
                }
                continue;
            };
            match groups.iter_mut().find(|group| {
                group.entry.platform == entry.platform
                    && group.entry.project_id == entry.project_id
                    && group.entry.version_id == entry.version_id
            }) {
                Some(group) => {
                    group.files.push(file);
                    group.ids.extend(ids);
                }
                None => groups.push(RepairGroup {
                    entry,
                    files: vec![file],
                    ids,
                }),
            }
        }

        for group in groups {
            let entry = group.entry;
            let installed = match self
                .plan_install(
                    version_id,
                    entry.platform,
                    &entry.project_id,
                    &entry.version_id,
                    &[],
                )
                .await
            {
                Ok(installed) => installed,
                Err(err) => {
                    let Some(reason) = unresolved_reason(&err) else {
                        return Err(err);
                    };
                    for id in &group.ids {
                        note_unresolved(&mut repair.unresolved, id, reason, &group.files);
                    }
                    continue;
                }
            };
            for note in installed.unmet {
                if !repair.skipped.contains(&note) {
                    repair.skipped.push(note);
                }
            }
            let title = installed.items.first().and_then(|root| root.title.clone());
            let pending: Vec<PlannedItem> = installed
                .items
                .into_iter()
                .filter(|item| !item.already_satisfied && item.required_by.is_some())
                .collect();
            if pending.is_empty() {
                for id in &group.ids {
                    note_unresolved(
                        &mut repair.unresolved,
                        id,
                        UnresolvedReason::NotDeclared,
                        &group.files,
                    );
                }
                continue;
            }
            repair.targets.push(RepairTarget {
                platform: entry.platform,
                project_id: entry.project_id.clone(),
                version_id: entry.version_id.clone(),
                file_name: group.files[0].clone(),
                title,
                download_bytes: pending.iter().map(|item| item.version.file_size).sum(),
            });
            for item in pending {
                let known = repair.items.iter().any(|known| {
                    known.version.platform == item.version.platform
                        && known.version.project_id == item.version.project_id
                });
                if !known {
                    repair.items.push(item);
                }
            }
        }

        for requirement in &mut repair.unresolved {
            requirement.required_by.sort();
            requirement.required_by.dedup();
        }
        repair.unresolved.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(repair)
    }

    /// 认出实例里已有、却没有 `platform` 来源记录的同一个前置（从别的平台装的、整合包自带的、手动放进来的），按它在
    /// `platform` 上的身份记进 `ledger`。之后的已装判定、更新设置与防降级都照同平台的记录走，不用各认一遍。
    ///
    /// 平台的版本信息里没有 Mod 标识，能对的只有文件：同一份发布传到两个平台时文件名相同，内容却常因平台改写而
    /// 不同，所以先比文件名，玩家改过名的再比卷宗记着的 SHA-1。对不上的留给落位层按 Mod 标识认。
    ///
    /// 没有这样的文件时不发请求。更新设置跟着这个 Mod 走，照旧保留。
    async fn adopt_installed_copy(
        &self,
        platform: Platform,
        dep_project: &str,
        facts: &InstanceFacts,
        dirs: &InstanceDirs,
        jars: &mut InstalledJars,
        ledger: &mut Ledger,
    ) -> Result<()> {
        if installed_version(ledger, &dirs.mods_dir, platform, dep_project, None)
            .await?
            .is_some()
        {
            return Ok(());
        }
        // 已记着本平台别的工程的 jar 身份是定的，不会是它。
        let unclaimed: Vec<&InstalledMod> = jars
            .get(dirs)
            .await?
            .iter()
            .filter(|jar| {
                ledger
                    .find(ledger_key(&jar.file_name))
                    .is_none_or(|entry| entry.platform != platform)
            })
            .collect();
        if unclaimed.is_empty() {
            return Ok(());
        }
        let Some(releases) = self
            .dependency_candidates(platform, dep_project, facts, &facts.mod_loaders.all)
            .await?
        else {
            return Ok(());
        };
        let found = unclaimed.into_iter().find_map(|jar| {
            let key = ledger_key(&jar.file_name);
            let known = ledger.find(key);
            let sha1 = known.and_then(|entry| entry.sha1.as_deref());
            let release = releases.iter().find(|release| {
                release.file_name.eq_ignore_ascii_case(key)
                    || (sha1.is_some() && release.sha1.as_deref() == sha1)
            })?;
            Some(LedgerEntry {
                file_name: key.to_owned(),
                platform,
                project_id: dep_project.to_owned(),
                version_id: release.version_id.clone(),
                version_number: Some(release.version_number.clone()),
                title: known.and_then(|entry| entry.title.clone()),
                icon_url: known.and_then(|entry| entry.icon_url.clone()),
                sha1: release.sha1.clone(),
                installed_at: known.map_or(jar.modified_ms / 1000, |entry| entry.installed_at),
                installed_as_dependency_of: known
                    .and_then(|entry| entry.installed_as_dependency_of.clone()),
                update_hold: known.and_then(|entry| entry.update_hold.clone()),
            })
        });
        if let Some(entry) = found {
            tracing::debug!(
                file = %entry.file_name,
                project_id = dep_project,
                version_id = %entry.version_id,
                "实例里已有这个前置，按文件认出"
            );
            ledger.upsert(entry);
        }
        Ok(())
    }

    /// 解析一条必需依赖，连同作者钉的版本没被采用的原因（有的话）一起交回。
    ///
    /// 依赖声明里带了精确版本号时优先采用，不再择优：实例里没有这个前置时，那是作者测过的搭配。但它
    /// 说的是「发版时用的这一版」，不是「只能用这一版」，所以有两种情况不照做，见 [`Petalfall::reject_pin`]；
    /// 桥接时另有一种，见 [`Petalfall::native_supersedes_pin`]。
    /// 没钉版本或钉的版本没被采用时，走 [`Petalfall::resolve_unpinned`]。
    async fn resolve_required(
        &self,
        platform: Platform,
        dep_project: &str,
        pinned: Option<&str>,
        facts: &InstanceFacts,
        ledger: &Ledger,
        mods_dir: &Path,
    ) -> Result<(Resolved, Option<PinRejection>)> {
        let mut rejected = None;
        if let Some(pinned) = pinned {
            match self.get_mod_version(platform, dep_project, pinned).await {
                Ok(version) => {
                    let installed = installed_exact(ledger, mods_dir, &version).await?;
                    let superseded =
                        !installed && self.native_supersedes_pin(&version, facts).await?;
                    if !installed && !superseded {
                        rejected = self.reject_pin(&version, facts, ledger, mods_dir).await?;
                    }
                    if !superseded && rejected.is_none() {
                        return Ok((Resolved::Chosen(Box::new(version), installed), None));
                    }
                }
                // 「作者钉的版本没了」与「这个实例用不上任何版本」是两回事，玩家该拿到哪一种，取决于他
                // 接下来是去找替代 Mod 还是去换实例。
                Err(CoreError::ModVersionNotFound { .. }) => {
                    let resolved = match installed_version(
                        ledger,
                        mods_dir,
                        platform,
                        dep_project,
                        Some(pinned),
                    )
                    .await?
                    {
                        Some(entry) => Resolved::Delisted(Box::new(entry.clone())),
                        None => Resolved::Skipped(SkipNote::PinnedGone {
                            project: dep_project.to_owned(),
                            version_id: pinned.to_owned(),
                        }),
                    };
                    return Ok((resolved, None));
                }
                Err(other) => return Err(other),
            }
        }
        let resolved = self
            .resolve_unpinned(platform, dep_project, facts, ledger, mods_dir)
            .await?;
        // 什么都没选上时，跳过说明已经说清了，再说「已改用适配的版本」就是假话。
        if matches!(resolved, Resolved::Skipped(_)) {
            rejected = None;
        }
        Ok((resolved, rejected))
    }

    /// 作者钉的版本不该照做时给出原因；实例里已经是这一版时不用问。
    ///
    /// 一是这一版明确不适配实例：Modrinth 的钉版本常常只是作者发版时的构建环境，旧版 AppleSkin 钉的
    /// Fabric API 0.83.0+1.20 只认 1.20，装进 1.20.1 实例后加载器直接拒绝启动。
    /// 二是实例里已有不比它旧的版本：前置是实例里所有 Mod 共用的，往回换会让别的 Mod 要求的版本不再
    /// 满足，玩家只是装一个 Mod，实例却再也起不来。已装的那一版在平台上找不到时比不出先后，同样不换。
    async fn reject_pin(
        &self,
        pin: &ModVersionInfo,
        facts: &InstanceFacts,
        ledger: &Ledger,
        mods_dir: &Path,
    ) -> Result<Option<PinRejection>> {
        if matches!(judge(pin, facts), Compatibility::Mismatch { .. }) {
            return Ok(Some(PinRejection::Incompatible));
        }
        let Some(entry) =
            installed_version(ledger, mods_dir, pin.platform, &pin.project_id, None).await?
        else {
            return Ok(None);
        };
        match self
            .get_mod_version(pin.platform, &pin.project_id, &entry.version_id)
            .await
        {
            Ok(current) if current.date_published < pin.date_published => Ok(None),
            Ok(_) | Err(CoreError::ModVersionNotFound { .. }) => {
                Ok(Some(PinRejection::OlderThanInstalled))
            }
            Err(other) => Err(other),
        }
    }

    /// 桥接时作者钉的是要经 Connector 才跑得起来的构建，而这个前置在实例的 MC 版本上有能用的原生构建：
    /// 原生构建一律优先（理由见 [`crate::connector`]），钉的不照做。
    async fn native_supersedes_pin(
        &self,
        pin: &ModVersionInfo,
        facts: &InstanceFacts,
    ) -> Result<bool> {
        if !facts.bridged || !connector::needs_bridge(pin, &facts.mod_loaders.all) {
            return Ok(false);
        }
        let native = self
            .dependency_candidates(pin.platform, &pin.project_id, facts, &facts.mod_loaders.all)
            .await?;
        Ok(native.is_some_and(|candidates| pick_latest_compatible(candidates, facts).is_some()))
    }

    /// 解析桥接要带上的 Connector。它在 Modrinth 上只发测试版，择优的通道底线在没有正式版时退到测试版，照样
    /// 取得到。
    ///
    /// mods 目录里已有 Connector、卷宗却没记它（手动放入或从别的平台装的）时为 `None`：再装一份只会重复加载，
    /// 它又没有平台身份可比版本。卷宗记着的照常按已装算已满足。
    async fn resolve_connector(
        &self,
        facts: &InstanceFacts,
        ledger: &Ledger,
        dirs: &InstanceDirs,
    ) -> Result<Option<Resolved>> {
        let recorded = installed_version(
            ledger,
            &dirs.mods_dir,
            Platform::Modrinth,
            CONNECTOR_PROJECT,
            None,
        )
        .await?
        .is_some();
        if !recorded
            && scan_installed(dirs)
                .await?
                .iter()
                .any(connector::is_connector)
        {
            return Ok(None);
        }
        self.resolve_unpinned(
            Platform::Modrinth,
            CONNECTOR_PROJECT,
            facts,
            ledger,
            &dirs.mods_dir,
        )
        .await
        .map(Some)
    }

    /// 解析一条没钉版本（或钉的版本没被采用）的必需依赖：实例里已有同工程的文件就沿用它，否则择优。
    ///
    /// 实例里装着的那一版在平台上已经找不到（下架或删除）时照样算已满足：文件就在 mods 目录里，能不能
    /// 用由玩家现有的整套 Mod 说了算；拿平台上另一版顶替是替他换版本，让整份计划失败则连主 Mod 也装
    /// 不上。只有「找不到这个版本」这样处理，网络与别的平台错误照常冒泡。
    async fn resolve_unpinned(
        &self,
        platform: Platform,
        dep_project: &str,
        facts: &InstanceFacts,
        ledger: &Ledger,
        mods_dir: &Path,
    ) -> Result<Resolved> {
        if let Some(entry) =
            installed_version(ledger, mods_dir, platform, dep_project, None).await?
        {
            return match self
                .get_mod_version(platform, dep_project, &entry.version_id)
                .await
            {
                Ok(version) => Ok(Resolved::Chosen(Box::new(version), true)),
                Err(CoreError::ModVersionNotFound { .. }) => {
                    Ok(Resolved::Delisted(Box::new(entry.clone())))
                }
                Err(other) => Err(other),
            };
        }

        let Some(candidates) = self
            .dependency_candidates(platform, dep_project, facts, &facts.mod_loaders.all)
            .await?
        else {
            return Ok(Resolved::Skipped(SkipNote::ProjectGone {
                project: dep_project.to_owned(),
            }));
        };
        if let Some(chosen) = pick_latest_compatible(candidates, facts) {
            return Ok(Resolved::Chosen(Box::new(chosen), false));
        }
        // 原生构建一份都用不上时才退到 Fabric 构建：经 Connector 跑没有保证（见 [`crate::connector`]）。
        if facts.bridged
            && let Some(candidates) = self
                .dependency_candidates(platform, dep_project, facts, &[ModLoader::Fabric])
                .await?
            && let Some(chosen) = pick_latest_compatible(candidates, facts)
        {
            return Ok(Resolved::Chosen(Box::new(chosen), false));
        }
        Ok(Resolved::Skipped(SkipNote::NoCompatibleVersion {
            project: dep_project.to_owned(),
        }))
    }

    /// 按实例的 MC 版本与 `loaders` 列出前置的版本；工程在平台上已经没有了为 `None`。
    async fn dependency_candidates(
        &self,
        platform: Platform,
        dep_project: &str,
        facts: &InstanceFacts,
        loaders: &[ModLoader],
    ) -> Result<Option<Vec<ModVersionInfo>>> {
        // 把实例事实作为过滤条件带下去。这不是为了省流量：CurseForge 的文件列表最多翻 10 页（500 个文件），
        // 文件更多的前置不带条件查会被截断，截掉的部分可能正好有唯一适配本实例的文件，结果是「明明有版本
        // 却报没有适配版本」；带上条件，平台先筛过再分页。缓存里有完整的不过滤列表时由它本地代答。
        let game_versions: Vec<String> = facts.mc_version.clone().into_iter().collect();
        match self
            .list_mod_versions(platform, dep_project, &game_versions, loaders)
            .await
        {
            Ok(candidates) => Ok(Some(candidates)),
            Err(err) if project_gone(&err) => Ok(None),
            Err(err) => Err(err),
        }
    }
}

/// 桥接时顶替 Fabric API 这条前置的工程；不用顶替时为 `None`。
///
/// Forge / NeoForge 上 Fabric API 的位置由 FFAPI 占着，Fabric API 本体在那里本来就不该装，所以实例里装没装
/// 原版 Fabric API 都换。工程 id 只记了 Modrinth 的。
fn bridge_stand_in(
    platform: Platform,
    dep_project: &str,
    facts: &InstanceFacts,
) -> Option<&'static str> {
    (facts.bridged && platform == Platform::Modrinth && dep_project == FABRIC_API_PROJECT)
        .then_some(FFAPI_PROJECT)
}

/// Quilt 实例上顶替 Fabric API 这条前置的工程；不用顶替时为 `None`。
///
/// Fabric Mod 写的前置是 Fabric API，而 Quilt 上这个位置由 QFAPI 占着：它声明自己提供 fabric-api。
/// Quilt 实例放行只标 fabric 的版本，按原样解析会把 Fabric API 本体装进来，所以在解析之前换掉。实例里
/// 已经装着 Fabric API 时不换，再添一份 QFAPI 只会重复加载；卷宗里没有本平台记录的按 Mod 标识认，QFAPI 与它
/// 标识不同，落位层认不出这种重复。工程 id 只记了 Modrinth 的。
async fn quilt_stand_in(
    platform: Platform,
    dep_project: &str,
    facts: &InstanceFacts,
    ledger: &Ledger,
    dirs: &InstanceDirs,
    jars: &mut InstalledJars,
) -> Result<Option<&'static str>> {
    if platform != Platform::Modrinth
        || dep_project != FABRIC_API_PROJECT
        || !facts.mod_loaders.all.contains(&ModLoader::Quilt)
    {
        return Ok(None);
    }
    let has_fabric_api = installed_version(ledger, &dirs.mods_dir, platform, dep_project, None)
        .await?
        .is_some()
        || jars.get(dirs).await?.iter().any(is_fabric_api);
    Ok((!has_fabric_api).then_some(QFAPI_PROJECT))
}

/// 这个已装文件是不是 Fabric API 本体。它的 Mod 标识早年是 `fabric`，后来改成 `fabric-api`。
fn is_fabric_api(installed: &InstalledMod) -> bool {
    installed
        .metadata
        .as_ref()
        .is_some_and(|meta| matches!(meta.mod_id.as_str(), "fabric-api" | "fabric"))
}

/// 这个错误说的是不是工程在平台上已经没有了。
///
/// 版本列表端点对没有的工程回 404，id 不成形的 CurseForge 工程在触网前就判为未找到。断网、限流、5xx
/// 是「查不到」而不是「没有」，不算在内。
pub(crate) fn project_gone(err: &CoreError) -> bool {
    matches!(
        err,
        CoreError::ModPlatform(petalfall_modplatform::Error::Status { status: 404, .. })
            | CoreError::ModVersionNotFound { .. }
    )
}

/// 补装计划里重跑要求方的安装计划失败时，哪些失败说的是「这个要求方装不了」：当前版本在平台上没了、
/// 没有 CurseForge key。其余失败交回调用方冒泡。
fn unresolved_reason(err: &CoreError) -> Option<UnresolvedReason> {
    match err {
        CoreError::ModVersionNotFound { .. } => Some(UnresolvedReason::VersionGone),
        CoreError::ModPlatform(petalfall_modplatform::Error::CurseForgeKeyMissing) => {
            Some(UnresolvedReason::CurseforgeKeyMissing)
        }
        _ => None,
    }
}

/// 记一个不能自动补装的前置，同一个（id, 原因）合成一条。
fn note_unresolved(
    list: &mut Vec<UnresolvedRequirement>,
    id: &str,
    reason: UnresolvedReason,
    files: &[String],
) {
    match list
        .iter_mut()
        .find(|known| known.id == id && known.reason == reason)
    {
        Some(known) => known.required_by.extend_from_slice(files),
        None => list.push(UnresolvedRequirement {
            id: id.to_owned(),
            required_by: files.to_vec(),
            reason,
        }),
    }
}

/// 从候选里挑该实例可用的最新版本。
///
/// 显式再排一次而不是依赖上游返回顺序：择优的全部意义就是「最新」，这条前提不该跨模块靠约定维持。
/// 判定不为 Mismatch 即可用——[`Compatibility::Unknown`]（平台没给元数据）按放行处理，与落位层的
/// 软提示口径一致。通道从最稳定的挑起，与更新检查、开局 Mod 同一条底线：玩家没选过测试版，不能因为
/// 它是某个 Mod 的前置就带进来。
pub(crate) fn pick_latest_compatible(
    mut candidates: Vec<ModVersionInfo>,
    facts: &InstanceFacts,
) -> Option<ModVersionInfo> {
    sort_by_published_desc(&mut candidates);
    candidates.retain(|version| !matches!(judge(version, facts), Compatibility::Mismatch { .. }));
    prefer_own_builds(&mut candidates, &facts.mod_loaders.borrowed);
    let best = ReleaseChannel::Alpha
        .admitted()
        .iter()
        .find_map(|channel| {
            candidates
                .iter()
                .position(|version| version.release_channel == *channel)
        })?;
    Some(candidates.swap_remove(best))
}

/// 按实例事实判定某版本是否可用。MC 版本识别不出时交 `None` 给 [`classify`]：只判加载器，落在
/// [`Compatibility::Unknown`]——因为我们不知道而把候选判成「不支持 MC」是惩罚玩家。
///
/// 桥接时原生判不兼容的 Fabric 构建再按 Fabric 实例判一次：经 Connector 跑的正是它，只看原生会把能桥接的
/// 前置与作者钉的 Fabric 构建一并判掉。
fn judge(version: &ModVersionInfo, facts: &InstanceFacts) -> Compatibility {
    let native = classify(version, facts.mc_version.as_deref(), &facts.loaders);
    if facts.bridged
        && matches!(native, Compatibility::Mismatch { .. })
        && version.loaders.contains(&ModLoader::Fabric)
    {
        let bridged = classify(version, facts.mc_version.as_deref(), &["fabric".to_owned()]);
        if !matches!(bridged, Compatibility::Mismatch { .. }) {
            return bridged;
        }
    }
    native
}

/// 同工程同版本是否已装在此实例（卷宗有记录，且其文件确实在磁盘上，禁用态也算）。
async fn installed_exact(
    ledger: &Ledger,
    mods_dir: &Path,
    version: &ModVersionInfo,
) -> Result<bool> {
    for entry in &ledger.entries {
        if entry.platform == version.platform
            && entry.project_id == version.project_id
            && entry.version_id == version.version_id
            && present(mods_dir, &entry.file_name).await?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 该工程的某一版（`version_id` 为 `None` 时任意版本）是否已装在此实例；装着就返回那条卷宗记录。
/// 磁盘是权威：卷宗有而文件不在不算。
async fn installed_version<'a>(
    ledger: &'a Ledger,
    mods_dir: &Path,
    platform: Platform,
    project_id: &str,
    version_id: Option<&str>,
) -> Result<Option<&'a LedgerEntry>> {
    for entry in &ledger.entries {
        if entry.platform == platform
            && entry.project_id == project_id
            && version_id.is_none_or(|wanted| entry.version_id == wanted)
            && present(mods_dir, &entry.file_name).await?
        {
            return Ok(Some(entry));
        }
    }
    Ok(None)
}

/// 实例里装着这个工程，玩家设了更新检查，而作者要的 `wanted` 不在他允许的范围内。
///
/// 锁定的上限要比发布时间才知道谁先谁后，这里为此多问一次平台不值：只放行锁定的那一版。
async fn held_back(
    ledger: &Ledger,
    mods_dir: &Path,
    platform: Platform,
    project_id: &str,
    wanted: &str,
) -> Result<bool> {
    let Some(entry) = installed_version(ledger, mods_dir, platform, project_id, None).await? else {
        return Ok(false);
    };
    Ok(entry.version_id != wanted
        && match &entry.update_hold {
            None => false,
            Some(UpdateHold::Ignored) => true,
            Some(UpdateHold::Pinned { version_id }) => version_id != wanted,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::{CompatReason, runnable_loaders};
    use crate::config::PetalfallConfig;
    use petalfall_modplatform::ReleaseChannel;
    use wiremock::matchers::{method, path, query_param, query_param_is_missing};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn version(project_id: &str, version_id: &str) -> ModVersionInfo {
        ModVersionInfo {
            version_id: version_id.to_owned(),
            project_id: project_id.to_owned(),
            platform: Platform::Modrinth,
            name: "Sodium 0.5.3".to_owned(),
            version_number: "mc1.20.1-0.5.3".to_owned(),
            release_channel: ReleaseChannel::Release,
            game_versions: vec!["1.20.1".to_owned()],
            loaders: Vec::new(),
            kinds: Vec::new(),
            file_name: format!("{project_id}.jar"),
            file_size: None,
            sha1: None,
            download_url: None,
            date_published: "2026-01-02T03:04:05Z".to_owned(),
            dependencies: Vec::new(),
        }
    }

    /// 一条 Modrinth 版本 JSON。`deps` 直接拼进 `dependencies` 数组（可为空串）。
    fn modrinth_version(
        id: &str,
        project: &str,
        date: &str,
        game_versions: &[&str],
        loaders: &[&str],
        deps: &str,
    ) -> String {
        let game_versions = serde_json::to_string(game_versions).unwrap();
        let loaders = serde_json::to_string(loaders).unwrap();
        format!(
            r#"{{"id":"{id}","project_id":"{project}","name":"{project} {id}",
                "version_number":"{id}","version_type":"release","date_published":"{date}",
                "game_versions":{game_versions},"loaders":{loaders},"dependencies":[{deps}],
                "files":[{{"hashes":{{"sha1":"aabbcc"}},"url":"https://example.invalid/{id}.jar",
                    "filename":"{project}-{id}.jar","primary":true,"size":1024}}]}}"#
        )
    }

    /// 挂载某工程的版本列表端点，以及其中每个版本的单版本端点；顺带挂一个兜底的工程摘要端点
    /// （优先级最低，测试自己挂的摘要端点优先命中）。
    async fn mount_versions(server: &MockServer, project: &str, versions: &[String]) {
        let body = format!("[{}]", versions.join(","));
        Mock::given(method("GET"))
            .and(path(format!("/project/{project}/version")))
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .mount(server)
            .await;
        for raw in versions {
            let value: serde_json::Value = serde_json::from_str(raw).unwrap();
            let id = value["id"].as_str().unwrap().to_owned();
            Mock::given(method("GET"))
                .and(path(format!("/version/{id}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(value))
                .mount(server)
                .await;
        }
        Mock::given(method("GET"))
            .and(path("/projects"))
            .respond_with(ResponseTemplate::new(200).set_body_string("[]"))
            .with_priority(200)
            .mount(server)
            .await;
    }

    /// 落一个 Fabric 实例：inheritsFrom 给出 MC 1.20.1，库坐标让加载器探测命中 Fabric。
    async fn put_fabric_instance(mc: &Path, id: &str) {
        let dir = mc.join("versions").join(id);
        tokio::fs::create_dir_all(&dir).await.unwrap();
        tokio::fs::write(
            dir.join(format!("{id}.json")),
            format!(
                r#"{{"id":"{id}","inheritsFrom":"1.20.1","type":"release",
                    "mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient",
                    "libraries":[{{"name":"net.fabricmc:fabric-loader:0.15.11"}}]}}"#
            ),
        )
        .await
        .unwrap();
    }

    /// 落一个 Quilt 实例：与 Fabric 实例同形，库坐标让加载器探测命中 Quilt。
    async fn put_quilt_instance(mc: &Path, id: &str) {
        let dir = mc.join("versions").join(id);
        tokio::fs::create_dir_all(&dir).await.unwrap();
        tokio::fs::write(
            dir.join(format!("{id}.json")),
            format!(
                r#"{{"id":"{id}","inheritsFrom":"1.20.1","type":"release",
                    "mainClass":"org.quiltmc.loader.impl.launch.knot.KnotClient",
                    "libraries":[{{"name":"org.quiltmc:quilt-loader:0.30.2"}}]}}"#
            ),
        )
        .await
        .unwrap();
    }

    fn petalfall_at(mc: &Path, modrinth_base: String) -> Petalfall {
        let mut petalfall = Petalfall::for_test(
            PetalfallConfig::default(),
            mc.to_path_buf(),
            mc.to_path_buf(),
        );
        petalfall.set_isolation_policy(petalfall_instance::IsolationPolicy::All);
        petalfall.with_modrinth_base(modrinth_base)
    }

    fn entry(file_name: &str, project_id: &str, version_id: &str) -> LedgerEntry {
        LedgerEntry {
            file_name: file_name.to_owned(),
            platform: Platform::Modrinth,
            project_id: project_id.to_owned(),
            version_id: version_id.to_owned(),
            version_number: None,
            title: None,
            icon_url: None,
            sha1: None,
            installed_at: 1_754_000_000,
            installed_as_dependency_of: None,
            update_hold: None,
        }
    }

    #[test]
    fn plan_serializes_with_ipc_field_names() {
        let plan = InstallPlan {
            items: vec![
                PlannedItem {
                    version: version("AANobbMI", "IZskiJmZ"),
                    title: Some("Sodium".to_owned()),
                    icon_url: Some("https://cdn.example.invalid/s.png".to_owned()),
                    required_by: None,
                    already_satisfied: false,
                    delisted: false,
                    replaces: None,
                    pinned_by: None,
                },
                PlannedItem {
                    version: version("P7dR8mSH", "QwErTyUi"),
                    title: None,
                    icon_url: None,
                    required_by: Some("AANobbMI".to_owned()),
                    already_satisfied: true,
                    delisted: false,
                    replaces: None,
                    pinned_by: None,
                },
            ],
            optional: vec![OptionalDependency {
                project_id: "mOAxBpKr".to_owned(),
                title: Some("Mod Menu".to_owned()),
                declared_by: "AANobbMI".to_owned(),
            }],
            skipped: vec![SkipNote::Incompatible {
                file_name: "sodium.jar".to_owned(),
                project: Some("OptiFabric".to_owned()),
            }],
            unmet: vec![no_compatible("Lib")],
        };

        let json = serde_json::to_value(&plan).unwrap();
        // 确认计划的界面读完整的 skipped，这份子集不下发。
        assert!(json.get("unmet").is_none());
        assert_eq!(json["items"][0]["required_by"], serde_json::Value::Null);
        assert_eq!(json["items"][0]["already_satisfied"], false);
        assert_eq!(json["items"][0]["title"], "Sodium");
        assert_eq!(
            json["items"][0]["icon_url"],
            "https://cdn.example.invalid/s.png"
        );
        assert_eq!(json["items"][0]["version"]["version_id"], "IZskiJmZ");
        assert_eq!(json["items"][1]["required_by"], "AANobbMI");
        assert_eq!(json["items"][1]["already_satisfied"], true);
        assert_eq!(json["items"][1]["title"], serde_json::Value::Null);
        // 没有要换的旧文件时整个键不出现，前端据此判断。
        assert!(json["items"][0].get("replaces").is_none());
        assert_eq!(
            json["optional"],
            serde_json::json!([
                {"project_id": "mOAxBpKr", "title": "Mod Menu", "declared_by": "AANobbMI"}
            ])
        );
        assert_eq!(
            json["skipped"],
            serde_json::json!([
                {"kind": "incompatible", "file_name": "sodium.jar", "project": "OptiFabric"}
            ])
        );
    }

    #[test]
    fn empty_plan_keeps_its_arrays_present() {
        // UI 直接读 items/optional/skipped 的长度，字段不能因为空而消失。
        let json = serde_json::to_value(InstallPlan {
            items: Vec::new(),
            optional: Vec::new(),
            skipped: Vec::new(),
            unmet: Vec::new(),
        })
        .unwrap();
        assert_eq!(json["items"], serde_json::json!([]));
        assert_eq!(json["optional"], serde_json::json!([]));
        assert_eq!(json["skipped"], serde_json::json!([]));
    }

    /// 界面按 `kind` 选句子：种类与参数名是协议，改名前端就认不出。
    #[test]
    fn skip_notes_serialize_as_kind_plus_parameters() {
        let file_name = "a.jar".to_owned();
        let project = "Mod Menu".to_owned();
        let notes = vec![
            SkipNote::MissingProjectId {
                file_name: file_name.clone(),
            },
            SkipNote::PinnedGone {
                project: project.clone(),
                version_id: "v9".to_owned(),
            },
            no_compatible("Mod Menu"),
            SkipNote::ProjectGone {
                project: project.clone(),
            },
            SkipNote::HeldBack {
                project: project.clone(),
                file_name: file_name.clone(),
            },
            SkipNote::PinOlderThanInstalled {
                project: project.clone(),
                file_name: file_name.clone(),
            },
            SkipNote::PinIncompatible {
                project: project.clone(),
                file_name: file_name.clone(),
            },
            SkipNote::Optional,
            SkipNote::Incompatible {
                file_name: file_name.clone(),
                project: Some(project.clone()),
            },
            SkipNote::Embedded {
                file_name,
                project: None,
            },
            SkipNote::Tool {
                project: Some(project),
            },
            SkipNote::RequirerChanged {
                name: "Sodium".to_owned(),
            },
        ];
        assert_eq!(
            serde_json::to_value(notes).unwrap(),
            serde_json::json!([
                {"kind": "missing_project_id", "file_name": "a.jar"},
                {"kind": "pinned_gone", "project": "Mod Menu", "version_id": "v9"},
                {"kind": "no_compatible_version", "project": "Mod Menu"},
                {"kind": "project_gone", "project": "Mod Menu"},
                {"kind": "held_back", "project": "Mod Menu", "file_name": "a.jar"},
                {"kind": "pin_older_than_installed", "project": "Mod Menu", "file_name": "a.jar"},
                {"kind": "pin_incompatible", "project": "Mod Menu", "file_name": "a.jar"},
                {"kind": "optional"},
                {"kind": "incompatible", "file_name": "a.jar", "project": "Mod Menu"},
                {"kind": "embedded", "file_name": "a.jar", "project": null},
                {"kind": "tool", "project": "Mod Menu"},
                {"kind": "requirer_changed", "name": "Sodium"},
            ])
        );
    }

    fn no_compatible(project: &str) -> SkipNote {
        SkipNote::NoCompatibleVersion {
            project: project.to_owned(),
        }
    }

    fn pinned_gone(project: &str, version_id: &str) -> SkipNote {
        SkipNote::PinnedGone {
            project: project.to_owned(),
            version_id: version_id.to_owned(),
        }
    }

    /// 无依赖的工程：计划里只有玩家选的那一项，标题图标来自工程摘要。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn plan_without_dependencies_contains_only_the_chosen_version() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/projects"))
            .and(query_param("ids", r#"["sodium"]"#))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"[{"id":"sodium","title":"Sodium","description":"d","project_type":"mod",
                     "downloads":1,"icon_url":"https://cdn.example.invalid/sodium.png"}]"#,
            ))
            .expect(1)
            .mount(&server)
            .await;
        mount_versions(
            &server,
            "sodium",
            &[modrinth_version(
                "v1",
                "sodium",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                "",
            )],
        )
        .await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());

        let plan = petalfall
            .plan_install("1.20.1-fabric", Platform::Modrinth, "sodium", "v1", &[])
            .await
            .unwrap();

        assert_eq!(plan.items.len(), 1);
        assert_eq!(plan.items[0].version.version_id, "v1");
        assert_eq!(plan.items[0].version.file_name, "sodium-v1.jar");
        assert_eq!(plan.items[0].title.as_deref(), Some("Sodium"));
        assert_eq!(
            plan.items[0].icon_url.as_deref(),
            Some("https://cdn.example.invalid/sodium.png")
        );
        assert_eq!(plan.items[0].required_by, None);
        assert!(!plan.items[0].already_satisfied);
        assert!(plan.skipped.is_empty());
    }

    /// 必需依赖被收进计划，且取的是「适配本实例的最新版本」而非全局最新。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn required_dependency_resolves_to_newest_compatible_version() {
        let server = MockServer::start().await;
        mount_versions(
            &server,
            "sodium",
            &[modrinth_version(
                "v1",
                "sodium",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                r#"{"project_id":"fabric-api","dependency_type":"required"}"#,
            )],
        )
        .await;
        mount_versions(
            &server,
            "fabric-api",
            &[
                // 全局最新，但只支持 1.21：不能被选中。
                modrinth_version(
                    "for-1-21",
                    "fabric-api",
                    "2026-06-01T00:00:00Z",
                    &["1.21"],
                    &["fabric"],
                    "",
                ),
                modrinth_version(
                    "for-1-20-1-new",
                    "fabric-api",
                    "2026-02-01T00:00:00Z",
                    &["1.20.1"],
                    &["fabric"],
                    "",
                ),
                modrinth_version(
                    "for-1-20-1-old",
                    "fabric-api",
                    "2025-02-01T00:00:00Z",
                    &["1.20.1"],
                    &["fabric"],
                    "",
                ),
            ],
        )
        .await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());

        let plan = petalfall
            .plan_install("1.20.1-fabric", Platform::Modrinth, "sodium", "v1", &[])
            .await
            .unwrap();

        assert_eq!(plan.items.len(), 2);
        assert_eq!(plan.items[0].version.version_id, "v1");
        assert_eq!(plan.items[1].version.project_id, "fabric-api");
        assert_eq!(plan.items[1].version.version_id, "for-1-20-1-new");
        assert_eq!(plan.items[1].required_by, Some("sodium".to_owned()));
        assert!(!plan.items[1].already_satisfied);
        assert!(plan.skipped.is_empty());
    }

    /// A 依赖 B、B 反过来依赖 A：必须收敛成两项，且不重复展开。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cyclic_dependencies_do_not_loop_forever() {
        let server = MockServer::start().await;
        mount_versions(
            &server,
            "alpha",
            &[modrinth_version(
                "a1",
                "alpha",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                r#"{"project_id":"beta","dependency_type":"required"}"#,
            )],
        )
        .await;
        mount_versions(
            &server,
            "beta",
            &[modrinth_version(
                "b1",
                "beta",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                r#"{"project_id":"alpha","dependency_type":"required"}"#,
            )],
        )
        .await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());

        let plan = petalfall
            .plan_install("1.20.1-fabric", Platform::Modrinth, "alpha", "a1", &[])
            .await
            .unwrap();

        let planned: Vec<&str> = plan
            .items
            .iter()
            .map(|item| item.version.project_id.as_str())
            .collect();
        assert_eq!(planned, vec!["alpha", "beta"]);
        assert!(plan.skipped.is_empty());
    }

    /// 非必需依赖一律不自动安装：可选前置列给玩家勾选，其余每一条都要在 skipped 里说清楚，能取到标题
    /// 就用标题。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn non_required_dependencies_are_skipped_with_reasons() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/projects"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"[{"id":"modmenu","title":"Mod Menu","description":"d","project_type":"mod","downloads":1}]"#,
            ))
            .mount(&server)
            .await;
        mount_versions(
            &server,
            "sodium",
            &[modrinth_version(
                "v1",
                "sodium",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                concat!(
                    r#"{"project_id":"modmenu","dependency_type":"optional"},"#,
                    r#"{"project_id":"optifabric","dependency_type":"incompatible"},"#,
                    r#"{"project_id":"cloth-config","dependency_type":"embedded"}"#
                ),
            )],
        )
        .await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());

        let plan = petalfall
            .plan_install("1.20.1-fabric", Platform::Modrinth, "sodium", "v1", &[])
            .await
            .unwrap();

        assert_eq!(plan.items.len(), 1);
        assert_eq!(
            plan.optional,
            vec![OptionalDependency {
                project_id: "modmenu".to_owned(),
                title: Some("Mod Menu".to_owned()),
                declared_by: "sodium".to_owned(),
            }]
        );
        assert_eq!(
            plan.skipped,
            vec![
                SkipNote::Incompatible {
                    file_name: "sodium-v1.jar".to_owned(),
                    project: Some("optifabric".to_owned()),
                },
                SkipNote::Embedded {
                    file_name: "sodium-v1.jar".to_owned(),
                    project: Some("cloth-config".to_owned()),
                },
            ]
        );
        assert_eq!(plan.unmet, Vec::<SkipNote>::new());
    }

    /// 1.20.1 Fabric 实例，主项 `sodium` 声明 `root_deps`；平台上另有声明 `menu_deps` 的 `modmenu`、没有前置的
    /// `cloth` 与 `fabric-api`，以及一个版本都没有的 `nofit`。工程摘要给出四个前置的标题。
    async fn optional_case(
        root_deps: &str,
        menu_deps: &str,
    ) -> (MockServer, tempfile::TempDir, Petalfall) {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/projects"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"[{"id":"modmenu","title":"Mod Menu","description":"d","project_type":"mod","downloads":1},
                    {"id":"cloth","title":"Cloth Config","description":"d","project_type":"mod","downloads":1},
                    {"id":"fabric-api","title":"Fabric API","description":"d","project_type":"mod","downloads":1},
                    {"id":"nofit","title":"No Fit","description":"d","project_type":"mod","downloads":1}]"#,
            ))
            .mount(&server)
            .await;
        for (project, id, deps) in [
            ("sodium", "v1", root_deps),
            ("modmenu", "menu1", menu_deps),
            ("cloth", "cloth1", ""),
            ("fabric-api", "fapi1", ""),
        ] {
            mount_versions(
                &server,
                project,
                &[modrinth_version(
                    id,
                    project,
                    "2026-01-01T00:00:00Z",
                    &["1.20.1"],
                    &["fabric"],
                    deps,
                )],
            )
            .await;
        }
        mount_versions(&server, "nofit", &[]).await;
        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());
        (server, tmp, petalfall)
    }

    /// 勾选 `checked` 算 `sodium` v1 的计划。
    async fn plan_checked(petalfall: &Petalfall, checked: &[&str]) -> InstallPlan {
        let checked: Vec<String> = checked.iter().map(|id| (*id).to_owned()).collect();
        petalfall
            .plan_install(
                "1.20.1-fabric",
                Platform::Modrinth,
                "sodium",
                "v1",
                &checked,
            )
            .await
            .unwrap()
    }

    fn offered(project_id: &str, title: &str, declared_by: &str) -> OptionalDependency {
        OptionalDependency {
            project_id: project_id.to_owned(),
            title: Some(title.to_owned()),
            declared_by: declared_by.to_owned(),
        }
    }

    /// 没勾选的可选前置只列给玩家：计划项照旧，不进 skipped，也不为它多问平台一次。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unchecked_optional_dependency_is_offered_without_extra_requests() {
        let (server, _tmp, petalfall) = optional_case(
            concat!(
                r#"{"project_id":"fabric-api","dependency_type":"required"},"#,
                r#"{"project_id":"modmenu","dependency_type":"optional"}"#
            ),
            r#"{"project_id":"cloth","dependency_type":"required"}"#,
        )
        .await;

        let plan = plan_checked(&petalfall, &[]).await;

        assert_eq!(
            planned(&plan),
            vec![("sodium", "v1"), ("fabric-api", "fapi1")]
        );
        assert_eq!(
            plan.optional,
            vec![offered("modmenu", "Mod Menu", "sodium")]
        );
        assert_eq!(plan.skipped, Vec::<SkipNote>::new());
        assert_eq!(plan.unmet, Vec::<SkipNote>::new());
        let requests = server.received_requests().await.unwrap();
        let paths: Vec<&str> = requests.iter().map(|r| r.url.path()).collect();
        assert_eq!(
            paths,
            vec!["/version/v1", "/project/fabric-api/version", "/projects"]
        );
    }

    /// 勾选的可选前置与必需前置走同一条路：进计划，`required_by` 是声明它的那一项，它自己的必需前置照常带出。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn checked_optional_dependency_is_planned_with_its_own_requirements() {
        let (_server, _tmp, petalfall) = optional_case(
            concat!(
                r#"{"project_id":"fabric-api","dependency_type":"required"},"#,
                r#"{"project_id":"modmenu","dependency_type":"optional"}"#
            ),
            r#"{"project_id":"cloth","dependency_type":"required"}"#,
        )
        .await;

        let plan = plan_checked(&petalfall, &["modmenu"]).await;

        assert_eq!(
            planned(&plan),
            vec![
                ("sodium", "v1"),
                ("fabric-api", "fapi1"),
                ("modmenu", "menu1"),
                ("cloth", "cloth1"),
            ]
        );
        assert_eq!(plan.items[2].required_by.as_deref(), Some("sodium"));
        assert!(!plan.items[2].already_satisfied);
        assert_eq!(plan.items[2].title.as_deref(), Some("Mod Menu"));
        assert_eq!(plan.items[3].required_by.as_deref(), Some("modmenu"));
        assert_eq!(
            plan.optional,
            vec![offered("modmenu", "Mod Menu", "sodium")]
        );
        assert_eq!(plan.skipped, Vec::<SkipNote>::new());
    }

    /// 实例里已经装着的可选前置不再列给玩家，也不记说明。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn installed_optional_dependency_is_not_offered() {
        let (_server, _tmp, petalfall) = optional_case(
            r#"{"project_id":"modmenu","dependency_type":"optional"}"#,
            "",
        )
        .await;
        let mut ledger = Ledger::default();
        ledger.upsert(entry("modmenu.jar", "modmenu", "menu0"));
        petalfall
            .ledger_store("1.20.1-fabric")
            .save(&ledger)
            .await
            .unwrap();
        let mods_dir = petalfall.resolve_mods_dir("1.20.1-fabric").await.unwrap();
        tokio::fs::create_dir_all(&mods_dir).await.unwrap();
        tokio::fs::write(mods_dir.join("modmenu.jar"), b"jar")
            .await
            .unwrap();

        let plan = plan_checked(&petalfall, &[]).await;

        assert_eq!(planned(&plan), vec![("sodium", "v1")]);
        assert_eq!(plan.optional, Vec::<OptionalDependency>::new());
        assert_eq!(plan.skipped, Vec::<SkipNote>::new());
    }

    /// 同一个工程在别处是必需前置：不论两条声明谁先谁后，都只按必需前置进计划，不列给玩家勾选。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn optional_dependency_required_elsewhere_is_not_offered() {
        // 可选声明在先：主项可选 cloth，它的必需前置 modmenu 又必需 cloth。
        let (_server, _tmp, petalfall) = optional_case(
            concat!(
                r#"{"project_id":"cloth","dependency_type":"optional"},"#,
                r#"{"project_id":"modmenu","dependency_type":"required"}"#
            ),
            r#"{"project_id":"cloth","dependency_type":"required"}"#,
        )
        .await;
        let plan = plan_checked(&petalfall, &[]).await;
        assert_eq!(
            planned(&plan),
            vec![("sodium", "v1"), ("modmenu", "menu1"), ("cloth", "cloth1")]
        );
        assert_eq!(plan.items[2].required_by.as_deref(), Some("modmenu"));
        assert_eq!(plan.optional, Vec::<OptionalDependency>::new());
        assert_eq!(plan.skipped, Vec::<SkipNote>::new());

        // 必需声明在先：主项必需 cloth 与 modmenu，modmenu 可选 cloth。
        let (_server, _tmp, petalfall) = optional_case(
            concat!(
                r#"{"project_id":"cloth","dependency_type":"required"},"#,
                r#"{"project_id":"modmenu","dependency_type":"required"}"#
            ),
            r#"{"project_id":"cloth","dependency_type":"optional"}"#,
        )
        .await;
        let plan = plan_checked(&petalfall, &[]).await;
        assert_eq!(
            planned(&plan),
            vec![("sodium", "v1"), ("cloth", "cloth1"), ("modmenu", "menu1")]
        );
        assert_eq!(plan.items[1].required_by.as_deref(), Some("sodium"));
        assert_eq!(plan.optional, Vec::<OptionalDependency>::new());
        assert_eq!(plan.skipped, Vec::<SkipNote>::new());
    }

    /// 勾选了却没有适配版本：说明照必需前置的写法进 skipped，它仍列在可选前置里。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn checked_optional_dependency_without_a_compatible_version_is_noted() {
        let (_server, _tmp, petalfall) =
            optional_case(r#"{"project_id":"nofit","dependency_type":"optional"}"#, "").await;

        let plan = plan_checked(&petalfall, &["nofit"]).await;

        assert_eq!(planned(&plan), vec![("sodium", "v1")]);
        assert_eq!(plan.optional, vec![offered("nofit", "No Fit", "sodium")]);
        assert_eq!(plan.skipped, vec![no_compatible("No Fit")]);
    }

    /// 没有工程标识的可选声明无从列给玩家，照旧只记一句说明。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn optional_dependency_without_project_id_keeps_its_note() {
        let (_server, _tmp, petalfall) = optional_case(
            r#"{"file_name":"menu.jar","dependency_type":"optional"}"#,
            "",
        )
        .await;

        let plan = plan_checked(&petalfall, &[]).await;

        assert_eq!(planned(&plan), vec![("sodium", "v1")]);
        assert_eq!(plan.optional, Vec::<OptionalDependency>::new());
        assert_eq!(plan.skipped, vec![SkipNote::Optional]);
    }

    /// 勾选集合里对不上任何一条可选声明的标识不起作用：上一层取消勾选后，下一层（modmenu 的可选 cloth）的
    /// 勾选还留在集合里。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn checked_ids_without_a_matching_declaration_change_nothing() {
        let (_server, _tmp, petalfall) = optional_case(
            concat!(
                r#"{"project_id":"fabric-api","dependency_type":"required"},"#,
                r#"{"project_id":"modmenu","dependency_type":"optional"}"#
            ),
            r#"{"project_id":"cloth","dependency_type":"optional"}"#,
        )
        .await;

        let plain = plan_checked(&petalfall, &[]).await;
        let stale = plan_checked(&petalfall, &["cloth", "ghost"]).await;

        assert_eq!(stale, plain);
        assert_eq!(
            plain.optional,
            vec![offered("modmenu", "Mod Menu", "sodium")]
        );
    }

    /// 依赖没有适配本实例的版本：进 skipped 说明，主 Mod 仍留在计划里。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn dependency_without_compatible_version_is_skipped_but_main_stays() {
        let server = MockServer::start().await;
        mount_versions(
            &server,
            "sodium",
            &[modrinth_version(
                "v1",
                "sodium",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                r#"{"project_id":"fabric-api","dependency_type":"required"}"#,
            )],
        )
        .await;
        mount_versions(
            &server,
            "fabric-api",
            &[
                modrinth_version(
                    "old",
                    "fabric-api",
                    "2024-01-01T00:00:00Z",
                    &["1.19.2"],
                    &["fabric"],
                    "",
                ),
                modrinth_version(
                    "forge-only",
                    "fabric-api",
                    "2026-05-01T00:00:00Z",
                    &["1.20.1"],
                    &["forge"],
                    "",
                ),
            ],
        )
        .await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());

        let plan = petalfall
            .plan_install("1.20.1-fabric", Platform::Modrinth, "sodium", "v1", &[])
            .await
            .unwrap();

        assert_eq!(plan.items.len(), 1);
        assert_eq!(plan.items[0].version.version_id, "v1");
        assert_eq!(plan.skipped, vec![no_compatible("fabric-api")]);
        assert_eq!(plan.unmet, plan.skipped);
    }

    /// 依赖钉死了精确版本：原样采用（走单版本端点），不因为有更新的版本就改口。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pinned_dependency_version_is_taken_verbatim() {
        let server = MockServer::start().await;
        mount_versions(
            &server,
            "sodium",
            &[modrinth_version(
                "v1",
                "sodium",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                r#"{"project_id":"fabric-api","version_id":"pinned","dependency_type":"required"}"#,
            )],
        )
        .await;
        mount_versions(
            &server,
            "fabric-api",
            &[
                modrinth_version(
                    "newer",
                    "fabric-api",
                    "2026-06-01T00:00:00Z",
                    &["1.20.1"],
                    &["fabric"],
                    "",
                ),
                modrinth_version(
                    "pinned",
                    "fabric-api",
                    "2025-01-01T00:00:00Z",
                    &["1.20.1"],
                    &["fabric"],
                    "",
                ),
            ],
        )
        .await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());

        let plan = petalfall
            .plan_install("1.20.1-fabric", Platform::Modrinth, "sodium", "v1", &[])
            .await
            .unwrap();

        assert_eq!(plan.items.len(), 2);
        assert_eq!(plan.items[1].version.version_id, "pinned");
        assert!(plan.skipped.is_empty());
    }

    /// 一个标了 Fabric 与 Quilt、把 Fabric API 钉在旧版的 Mod，加上平台上的 Fabric API 与 QFAPI。
    /// 真实数据：AppleSkin 2.5.0+mc1.20 钉的 Fabric API 只标 fabric，Quilt 实例上永远不适配。
    async fn mount_quilt_dependency_case(server: &MockServer) {
        let dep = format!(
            r#"{{"project_id":"{FABRIC_API_PROJECT}","version_id":"fapi-pinned","dependency_type":"required"}}"#
        );
        mount_versions(
            server,
            "appleskin",
            &[modrinth_version(
                "v1",
                "appleskin",
                "2026-01-01T00:00:00Z",
                &["1.20", "1.20.1"],
                &["fabric", "quilt"],
                &dep,
            )],
        )
        .await;
        mount_versions(
            server,
            FABRIC_API_PROJECT,
            &[modrinth_version(
                "fapi-pinned",
                FABRIC_API_PROJECT,
                "2025-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                "",
            )],
        )
        .await;
        mount_versions(
            server,
            QFAPI_PROJECT,
            &[
                modrinth_version(
                    "qfapi-old",
                    QFAPI_PROJECT,
                    "2025-06-01T00:00:00Z",
                    &["1.20.1"],
                    &["quilt"],
                    "",
                ),
                modrinth_version(
                    "qfapi-new",
                    QFAPI_PROJECT,
                    "2026-02-01T00:00:00Z",
                    &["1.20.1"],
                    &["quilt"],
                    "",
                ),
            ],
        )
        .await;
    }

    /// 只标 fabric 的前置在 Quilt 实例上能用：过滤要带着 fabric 下推，否则平台先把它筛掉，落成一句假的
    /// 「没有适配版本」。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn quilt_instance_resolves_a_fabric_only_dependency() {
        let server = MockServer::start().await;
        mount_versions(
            &server,
            "needs-lib",
            &[modrinth_version(
                "v1",
                "needs-lib",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric", "quilt"],
                r#"{"project_id":"fabric-lib","dependency_type":"required"}"#,
            )],
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/project/fabric-lib/version"))
            .and(query_param("game_versions", r#"["1.20.1"]"#))
            .and(query_param("loaders", r#"["quilt","fabric"]"#))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                "[{}]",
                modrinth_version(
                    "lib1",
                    "fabric-lib",
                    "2026-01-01T00:00:00Z",
                    &["1.20.1"],
                    &["fabric"],
                    "",
                )
            )))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/project/fabric-lib/version"))
            .respond_with(ResponseTemplate::new(200).set_body_string("[]"))
            .with_priority(200)
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        put_quilt_instance(tmp.path(), "1.20.1-quilt").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());

        let plan = petalfall
            .plan_install("1.20.1-quilt", Platform::Modrinth, "needs-lib", "v1", &[])
            .await
            .unwrap();

        assert_eq!(plan.items.len(), 2);
        assert_eq!(plan.items[1].version.version_id, "lib1");
        assert_eq!(plan.items[1].required_by, Some("needs-lib".to_owned()));
        assert_eq!(plan.skipped, Vec::<SkipNote>::new());
    }

    /// 1.20.1 的 NeoForge 实例上，只标 forge 的前置能用：过滤带着 neoforge、forge 两家下推，NeoForge 在前。
    /// 实例的版本 JSON 是 NeoForge 47.1.106 安装器实际写出的样子，MC 版本只在 `--fml.mcVersion` 里。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn neoforge_1_20_1_instance_resolves_a_forge_only_dependency() {
        let server = MockServer::start().await;
        mount_versions(
            &server,
            "needs-lib",
            &[modrinth_version(
                "v1",
                "needs-lib",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["forge"],
                r#"{"project_id":"forge-lib","dependency_type":"required"}"#,
            )],
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/project/forge-lib/version"))
            .and(query_param("game_versions", r#"["1.20.1"]"#))
            .and(query_param("loaders", r#"["neoforge","forge"]"#))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                "[{}]",
                modrinth_version(
                    "lib1",
                    "forge-lib",
                    "2026-01-01T00:00:00Z",
                    &["1.20.1"],
                    &["forge"],
                    "",
                )
            )))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/project/forge-lib/version"))
            .respond_with(ResponseTemplate::new(200).set_body_string("[]"))
            .with_priority(200)
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let id = "my-pack";
        let dir = tmp.path().join("versions").join(id);
        tokio::fs::create_dir_all(&dir).await.unwrap();
        tokio::fs::write(
            dir.join(format!("{id}.json")),
            format!(
                r#"{{"id":"{id}","mainClass":"cpw.mods.bootstraplauncher.BootstrapLauncher",
                    "arguments":{{"game":["--launchTarget","forgeclient","--fml.forgeVersion","47.1.106",
                                          "--fml.fmlVersion","47.2.2","--fml.mcVersion","1.20.1",
                                          "--fml.mcpVersion","20230612.114412"],"jvm":[]}},
                    "libraries":[{{"name":"net.neoforged.fancymodloader:loader:47.2.2"}},
                                 {{"name":"net.minecraftforge:accesstransformers:8.0.4"}}]}}"#
            ),
        )
        .await
        .unwrap();
        let petalfall = petalfall_at(tmp.path(), server.uri());

        let plan = petalfall
            .plan_install(id, Platform::Modrinth, "needs-lib", "v1", &[])
            .await
            .unwrap();

        assert_eq!(plan.items.len(), 2);
        assert_eq!(plan.items[1].version.version_id, "lib1");
        assert_eq!(plan.items[1].required_by, Some("needs-lib".to_owned()));
        assert_eq!(plan.skipped, Vec::<SkipNote>::new());
    }

    /// Quilt 实例里的 QFAPI 就是 Fabric API 那个前置：算已满足，不报「没有适配版本」，版本也不动。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn quilt_instance_with_qfapi_counts_as_having_fabric_api() {
        let server = MockServer::start().await;
        mount_quilt_dependency_case(&server).await;

        let tmp = tempfile::tempdir().unwrap();
        put_quilt_instance(tmp.path(), "1.20.1-quilt").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());
        let mut ledger = Ledger::default();
        ledger.upsert(entry("qfapi.jar", QFAPI_PROJECT, "qfapi-old"));
        petalfall
            .ledger_store("1.20.1-quilt")
            .save(&ledger)
            .await
            .unwrap();
        let mods_dir = petalfall.resolve_mods_dir("1.20.1-quilt").await.unwrap();
        tokio::fs::create_dir_all(&mods_dir).await.unwrap();
        tokio::fs::write(mods_dir.join("qfapi.jar"), b"jar")
            .await
            .unwrap();

        let plan = petalfall
            .plan_install("1.20.1-quilt", Platform::Modrinth, "appleskin", "v1", &[])
            .await
            .unwrap();

        assert_eq!(plan.items.len(), 2);
        assert_eq!(plan.items[1].version.project_id, QFAPI_PROJECT);
        assert_eq!(plan.items[1].version.version_id, "qfapi-old");
        assert_eq!(plan.items[1].required_by, Some("appleskin".to_owned()));
        assert!(plan.items[1].already_satisfied);
        assert_eq!(plan.skipped, Vec::<SkipNote>::new());
        assert_eq!(plan.unmet, Vec::<SkipNote>::new());
    }

    /// 没装 QFAPI 的 Quilt 实例：前置落到适配实例的最新 QFAPI 上，作者钉的 Fabric API 版本与它无关。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn quilt_instance_without_qfapi_gets_it_for_a_fabric_api_dependency() {
        let server = MockServer::start().await;
        mount_quilt_dependency_case(&server).await;

        let tmp = tempfile::tempdir().unwrap();
        put_quilt_instance(tmp.path(), "1.20.1-quilt").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());

        let plan = petalfall
            .plan_install("1.20.1-quilt", Platform::Modrinth, "appleskin", "v1", &[])
            .await
            .unwrap();

        assert_eq!(plan.items.len(), 2);
        assert_eq!(plan.items[1].version.project_id, QFAPI_PROJECT);
        assert_eq!(plan.items[1].version.version_id, "qfapi-new");
        assert!(!plan.items[1].already_satisfied);
        assert_eq!(plan.skipped, Vec::<SkipNote>::new());
    }

    /// Quilt 实例里已经装着 Fabric API（从别处搬来的老实例）：沿用它，不再添一份 QFAPI。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn quilt_instance_that_already_has_fabric_api_keeps_it() {
        let server = MockServer::start().await;
        mount_quilt_dependency_case(&server).await;

        let tmp = tempfile::tempdir().unwrap();
        put_quilt_instance(tmp.path(), "1.20.1-quilt").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());
        let mut ledger = Ledger::default();
        ledger.upsert(entry("fapi.jar", FABRIC_API_PROJECT, "fapi-pinned"));
        petalfall
            .ledger_store("1.20.1-quilt")
            .save(&ledger)
            .await
            .unwrap();
        let mods_dir = petalfall.resolve_mods_dir("1.20.1-quilt").await.unwrap();
        tokio::fs::create_dir_all(&mods_dir).await.unwrap();
        tokio::fs::write(mods_dir.join("fapi.jar"), b"jar")
            .await
            .unwrap();

        let plan = petalfall
            .plan_install("1.20.1-quilt", Platform::Modrinth, "appleskin", "v1", &[])
            .await
            .unwrap();

        assert_eq!(plan.items.len(), 2);
        assert_eq!(plan.items[1].version.project_id, FABRIC_API_PROJECT);
        assert!(plan.items[1].already_satisfied);
    }

    /// Quilt 实例里的 Fabric API 没有来源记录、文件名也对不上平台：照样不换成 QFAPI。两者标识不同，落盘时认不出
    /// 重复，换了就是两份一起加载。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn quilt_instance_recognizes_an_unrecorded_fabric_api_by_its_mod_id() {
        use std::io::Write;

        let server = MockServer::start().await;
        mount_quilt_dependency_case(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        put_quilt_instance(tmp.path(), "1.20.1-quilt").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());
        let mods_dir = petalfall.resolve_mods_dir("1.20.1-quilt").await.unwrap();
        tokio::fs::create_dir_all(&mods_dir).await.unwrap();
        let mut zip =
            zip::ZipWriter::new(std::fs::File::create(mods_dir.join("from-a-pack.jar")).unwrap());
        zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(br#"{"schemaVersion":1,"id":"fabric-api","version":"0.92.2"}"#)
            .unwrap();
        zip.finish().unwrap();

        let plan = petalfall
            .plan_install("1.20.1-quilt", Platform::Modrinth, "appleskin", "v1", &[])
            .await
            .unwrap();

        assert_eq!(plan.items.len(), 2);
        assert_eq!(plan.items[1].version.project_id, FABRIC_API_PROJECT);
    }

    /// Fabric 实例照旧：前置就是 Fabric API，不会被换成 QFAPI。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn fabric_instance_never_swaps_fabric_api_for_qfapi() {
        let server = MockServer::start().await;
        mount_quilt_dependency_case(&server).await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());

        let plan = petalfall
            .plan_install("1.20.1-fabric", Platform::Modrinth, "appleskin", "v1", &[])
            .await
            .unwrap();

        assert_eq!(plan.items[1].version.project_id, FABRIC_API_PROJECT);
    }

    const FORGE_INSTANCE: &str = "1.20.1-forge";

    /// 落一个 Forge 1.20.1 实例：与 Fabric 实例同形，库坐标让加载器探测命中 Forge。
    async fn put_forge_instance(mc: &Path, id: &str) {
        let dir = mc.join("versions").join(id);
        tokio::fs::create_dir_all(&dir).await.unwrap();
        tokio::fs::write(
            dir.join(format!("{id}.json")),
            format!(
                r#"{{"id":"{id}","inheritsFrom":"1.20.1","type":"release",
                    "mainClass":"cpw.mods.bootstraplauncher.BootstrapLauncher",
                    "libraries":[{{"name":"net.minecraftforge:forge:1.20.1-47.2.0"}}]}}"#
            ),
        )
        .await
        .unwrap();
    }

    /// 计划项的（工程, 版本），按计划顺序。
    fn planned(plan: &InstallPlan) -> Vec<(&str, &str)> {
        plan.items
            .iter()
            .map(|item| {
                (
                    item.version.project_id.as_str(),
                    item.version.version_id.as_str(),
                )
            })
            .collect()
    }

    /// 只有 Fabric 构建的 `fabric-only`：必需 Fabric API 且钉在 fapi1，`extra_deps`（以逗号开头）拼在其后。
    /// 平台上另有 Fabric API、Connector（同真实数据只发测试版，必需 FFAPI）、FFAPI，以及两个前置：
    /// `lib-both` 有较旧的 forge 构建与较新的 fabric 构建，`lib-fabric` 只有 fabric 构建。
    async fn mount_bridge_case(server: &MockServer, extra_deps: &str) {
        let deps = format!(
            r#"{{"project_id":"{FABRIC_API_PROJECT}","version_id":"fapi1","dependency_type":"required"}}{extra_deps}"#
        );
        mount_versions(
            server,
            "fabric-only",
            &[modrinth_version(
                "v1",
                "fabric-only",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                &deps,
            )],
        )
        .await;
        mount_versions(
            server,
            FABRIC_API_PROJECT,
            &[modrinth_version(
                "fapi1",
                FABRIC_API_PROJECT,
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                "",
            )],
        )
        .await;
        let needs_ffapi =
            format!(r#"{{"project_id":"{FFAPI_PROJECT}","dependency_type":"required"}}"#);
        let beta =
            |raw: String| raw.replace(r#""version_type":"release""#, r#""version_type":"beta""#);
        mount_versions(
            server,
            CONNECTOR_PROJECT,
            &[
                beta(modrinth_version(
                    "conn-old",
                    CONNECTOR_PROJECT,
                    "2025-06-01T00:00:00Z",
                    &["1.20.1"],
                    &["forge"],
                    &needs_ffapi,
                )),
                beta(modrinth_version(
                    "conn-new",
                    CONNECTOR_PROJECT,
                    "2026-02-01T00:00:00Z",
                    &["1.20.1"],
                    &["forge"],
                    &needs_ffapi,
                )),
                beta(modrinth_version(
                    "conn-neo",
                    CONNECTOR_PROJECT,
                    "2026-03-01T00:00:00Z",
                    &["1.21.1"],
                    &["neoforge"],
                    &needs_ffapi,
                )),
            ],
        )
        .await;
        mount_versions(
            server,
            FFAPI_PROJECT,
            &[modrinth_version(
                "ffapi1",
                FFAPI_PROJECT,
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["forge"],
                "",
            )],
        )
        .await;
        mount_versions(
            server,
            "lib-both",
            &[
                modrinth_version(
                    "both-forge",
                    "lib-both",
                    "2026-01-01T00:00:00Z",
                    &["1.20.1"],
                    &["forge"],
                    "",
                ),
                modrinth_version(
                    "both-fabric",
                    "lib-both",
                    "2026-06-01T00:00:00Z",
                    &["1.20.1"],
                    &["fabric"],
                    "",
                ),
            ],
        )
        .await;
        mount_versions(
            server,
            "lib-fabric",
            &[
                modrinth_version(
                    "fabric-old",
                    "lib-fabric",
                    "2025-01-01T00:00:00Z",
                    &["1.20.1"],
                    &["fabric"],
                    "",
                ),
                modrinth_version(
                    "fabric-new",
                    "lib-fabric",
                    "2026-01-01T00:00:00Z",
                    &["1.20.1"],
                    &["fabric"],
                    "",
                ),
                modrinth_version(
                    "fabric-1-21",
                    "lib-fabric",
                    "2026-06-01T00:00:00Z",
                    &["1.21.1"],
                    &["fabric"],
                    "",
                ),
            ],
        )
        .await;
    }

    /// Forge 实例经桥接装只有 Fabric 构建的 Mod：Connector 作为主项的第一条前置进计划（只发测试版也取得到
    /// 最新的那份），Fabric API 换成 FFAPI，作者钉的 Fabric API 版本一并丢掉；主项与 Connector 都要 FFAPI，
    /// 只进一次。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn forge_instance_bridging_a_fabric_mod_plans_connector_and_ffapi() {
        let server = MockServer::start().await;
        mount_bridge_case(&server, "").await;
        let tmp = tempfile::tempdir().unwrap();
        put_forge_instance(tmp.path(), FORGE_INSTANCE).await;
        let petalfall = petalfall_at(tmp.path(), server.uri());

        let plan = petalfall
            .plan_install(FORGE_INSTANCE, Platform::Modrinth, "fabric-only", "v1", &[])
            .await
            .unwrap();

        assert_eq!(
            planned(&plan),
            vec![
                ("fabric-only", "v1"),
                (CONNECTOR_PROJECT, "conn-new"),
                (FFAPI_PROJECT, "ffapi1"),
            ]
        );
        assert_eq!(plan.items[1].required_by.as_deref(), Some("fabric-only"));
        assert!(!plan.items[1].already_satisfied);
        assert_eq!(plan.skipped, Vec::<SkipNote>::new());
    }

    /// 卷宗记着的 Connector 走「已装即已满足」，不另挑版本。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn connector_recorded_in_the_ledger_is_already_satisfied() {
        let server = MockServer::start().await;
        mount_bridge_case(&server, "").await;
        let tmp = tempfile::tempdir().unwrap();
        put_forge_instance(tmp.path(), FORGE_INSTANCE).await;
        let petalfall = petalfall_at(tmp.path(), server.uri());
        let mut ledger = Ledger::default();
        ledger.upsert(entry("connector.jar", CONNECTOR_PROJECT, "conn-old"));
        petalfall
            .ledger_store(FORGE_INSTANCE)
            .save(&ledger)
            .await
            .unwrap();
        let mods_dir = petalfall.resolve_mods_dir(FORGE_INSTANCE).await.unwrap();
        tokio::fs::create_dir_all(&mods_dir).await.unwrap();
        tokio::fs::write(mods_dir.join("connector.jar"), b"jar")
            .await
            .unwrap();

        let plan = petalfall
            .plan_install(FORGE_INSTANCE, Platform::Modrinth, "fabric-only", "v1", &[])
            .await
            .unwrap();

        assert_eq!(
            planned(&plan),
            vec![
                ("fabric-only", "v1"),
                (CONNECTOR_PROJECT, "conn-old"),
                (FFAPI_PROJECT, "ffapi1"),
            ]
        );
        assert!(plan.items[1].already_satisfied);
        assert_eq!(plan.skipped, Vec::<SkipNote>::new());
    }

    /// mods 目录里有卷宗没记的 Connector（手动放入，停用着）：计划里不再出现 Connector，也没有说明。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn connector_on_disk_without_a_ledger_entry_is_left_out() {
        use std::io::Write;

        let server = MockServer::start().await;
        mount_bridge_case(&server, "").await;
        let tmp = tempfile::tempdir().unwrap();
        put_forge_instance(tmp.path(), FORGE_INSTANCE).await;
        let petalfall = petalfall_at(tmp.path(), server.uri());
        let mods_dir = petalfall.resolve_mods_dir(FORGE_INSTANCE).await.unwrap();
        tokio::fs::create_dir_all(&mods_dir).await.unwrap();
        let mut zip = zip::ZipWriter::new(
            std::fs::File::create(mods_dir.join("Connector-1.0.0.jar.disabled")).unwrap(),
        );
        zip.start_file(
            "META-INF/mods.toml",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(
            b"modLoader=\"javafml\"\nloaderVersion=\"[47,)\"\nlicense=\"MIT\"\n[[mods]]\nmodId=\"connectormod\"\nversion=\"1.0.0\"\n",
        )
        .unwrap();
        zip.finish().unwrap();

        let plan = petalfall
            .plan_install(FORGE_INSTANCE, Platform::Modrinth, "fabric-only", "v1", &[])
            .await
            .unwrap();

        assert_eq!(
            planned(&plan),
            vec![("fabric-only", "v1"), (FFAPI_PROJECT, "ffapi1")]
        );
        assert_eq!(plan.skipped, Vec::<SkipNote>::new());
    }

    /// 桥接时前置原生优先：同时有 forge 与更新的 fabric 构建的取 forge 的；只有 fabric 构建的取适配 MC 版本
    /// 的最新 fabric 构建。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn bridged_dependencies_prefer_native_builds_and_fall_back_to_fabric() {
        let server = MockServer::start().await;
        mount_bridge_case(
            &server,
            concat!(
                r#",{"project_id":"lib-both","dependency_type":"required"}"#,
                r#",{"project_id":"lib-fabric","dependency_type":"required"}"#
            ),
        )
        .await;
        let tmp = tempfile::tempdir().unwrap();
        put_forge_instance(tmp.path(), FORGE_INSTANCE).await;
        let petalfall = petalfall_at(tmp.path(), server.uri());

        let plan = petalfall
            .plan_install(FORGE_INSTANCE, Platform::Modrinth, "fabric-only", "v1", &[])
            .await
            .unwrap();

        assert_eq!(
            planned(&plan),
            vec![
                ("fabric-only", "v1"),
                (CONNECTOR_PROJECT, "conn-new"),
                (FFAPI_PROJECT, "ffapi1"),
                ("lib-both", "both-forge"),
                ("lib-fabric", "fabric-new"),
            ]
        );
        assert_eq!(plan.skipped, Vec::<SkipNote>::new());
    }

    /// 桥接时作者钉了前置的 fabric 构建：有原生构建就改用它、不写说明；没有原生构建就照钉的装。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn bridged_pin_on_a_fabric_build_yields_only_to_a_native_build() {
        let server = MockServer::start().await;
        mount_bridge_case(
            &server,
            concat!(
                r#",{"project_id":"lib-both","version_id":"both-fabric","dependency_type":"required"}"#,
                r#",{"project_id":"lib-fabric","version_id":"fabric-old","dependency_type":"required"}"#
            ),
        )
        .await;
        let tmp = tempfile::tempdir().unwrap();
        put_forge_instance(tmp.path(), FORGE_INSTANCE).await;
        let petalfall = petalfall_at(tmp.path(), server.uri());

        let plan = petalfall
            .plan_install(FORGE_INSTANCE, Platform::Modrinth, "fabric-only", "v1", &[])
            .await
            .unwrap();

        assert_eq!(
            planned(&plan),
            vec![
                ("fabric-only", "v1"),
                (CONNECTOR_PROJECT, "conn-new"),
                (FFAPI_PROJECT, "ffapi1"),
                ("lib-both", "both-forge"),
                ("lib-fabric", "fabric-old"),
            ]
        );
        assert_eq!(plan.skipped, Vec::<SkipNote>::new());
    }

    /// 不桥接的计划里没有 Connector：Fabric 实例装 Fabric Mod 照旧要 Fabric API，Forge 实例装原生 Mod 照旧
    /// 取原生前置。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn plans_without_a_bridge_never_bring_connector() {
        let server = MockServer::start().await;
        mount_bridge_case(&server, "").await;
        mount_versions(
            &server,
            "forge-mod",
            &[modrinth_version(
                "f1",
                "forge-mod",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["forge"],
                r#"{"project_id":"lib-both","dependency_type":"required"}"#,
            )],
        )
        .await;
        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        put_forge_instance(tmp.path(), FORGE_INSTANCE).await;
        let petalfall = petalfall_at(tmp.path(), server.uri());

        let fabric = petalfall
            .plan_install(
                "1.20.1-fabric",
                Platform::Modrinth,
                "fabric-only",
                "v1",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(
            planned(&fabric),
            vec![("fabric-only", "v1"), (FABRIC_API_PROJECT, "fapi1")]
        );

        let forge = petalfall
            .plan_install(FORGE_INSTANCE, Platform::Modrinth, "forge-mod", "f1", &[])
            .await
            .unwrap();
        assert_eq!(
            planned(&forge),
            vec![("forge-mod", "f1"), ("lib-both", "both-forge")]
        );
    }

    /// 钉死的版本在平台上已被删除：说明具体是哪个版本没了，而不是笼统说「找不到」。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pinned_dependency_version_gone_reports_which_version() {
        let server = MockServer::start().await;
        mount_versions(
            &server,
            "sodium",
            &[modrinth_version(
                "v1",
                "sodium",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                r#"{"project_id":"fabric-api","version_id":"gone","dependency_type":"required"}"#,
            )],
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/version/gone"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());

        let plan = petalfall
            .plan_install("1.20.1-fabric", Platform::Modrinth, "sodium", "v1", &[])
            .await
            .unwrap();

        assert_eq!(plan.items.len(), 1);
        assert_eq!(plan.skipped, vec![pinned_gone("fabric-api", "gone")]);
    }

    /// 必需依赖没给工程标识：无从解析，如实记一条而不是当没看见。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn required_dependency_without_project_id_is_reported() {
        let server = MockServer::start().await;
        mount_versions(
            &server,
            "sodium",
            &[modrinth_version(
                "v1",
                "sodium",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                r#"{"file_name":"some-lib.jar","dependency_type":"required"}"#,
            )],
        )
        .await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());

        let plan = petalfall
            .plan_install("1.20.1-fabric", Platform::Modrinth, "sodium", "v1", &[])
            .await
            .unwrap();

        assert_eq!(plan.items.len(), 1);
        assert_eq!(
            plan.skipped,
            vec![SkipNote::MissingProjectId {
                file_name: "sodium-v1.jar".to_owned(),
            }]
        );
    }

    /// already_satisfied 以磁盘为准：卷宗有记录但文件不在就是没装；禁用态文件仍然算装了。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn already_satisfied_follows_disk_not_ledger() {
        let server = MockServer::start().await;
        mount_versions(
            &server,
            "sodium",
            &[modrinth_version(
                "v1",
                "sodium",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                r#"{"project_id":"fabric-api","dependency_type":"required"}"#,
            )],
        )
        .await;
        mount_versions(
            &server,
            "fabric-api",
            &[modrinth_version(
                "ok1",
                "fabric-api",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                "",
            )],
        )
        .await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());

        // 卷宗声称两个都装过。
        let mut ledger = Ledger::default();
        ledger.upsert(entry("sodium-v1.jar", "sodium", "v1"));
        ledger.upsert(entry("fabric-api-ok1.jar", "fabric-api", "ok1"));
        petalfall
            .ledger_store("1.20.1-fabric")
            .save(&ledger)
            .await
            .unwrap();

        // 磁盘上只有主 Mod，且是禁用态。
        let mods_dir = petalfall.resolve_mods_dir("1.20.1-fabric").await.unwrap();
        tokio::fs::create_dir_all(&mods_dir).await.unwrap();
        tokio::fs::write(mods_dir.join("sodium-v1.jar.disabled"), b"jar")
            .await
            .unwrap();

        let plan = petalfall
            .plan_install("1.20.1-fabric", Platform::Modrinth, "sodium", "v1", &[])
            .await
            .unwrap();
        assert_eq!(plan.items.len(), 2);
        assert!(plan.items[0].already_satisfied);
        // 卷宗有、磁盘没有：必须判为未装，否则这个依赖永远补不回来。
        assert!(!plan.items[1].already_satisfied);

        tokio::fs::write(mods_dir.join("fabric-api-ok1.jar"), b"jar")
            .await
            .unwrap();
        let plan = petalfall
            .plan_install("1.20.1-fabric", Platform::Modrinth, "sodium", "v1", &[])
            .await
            .unwrap();
        assert!(plan.items[1].already_satisfied);
    }

    /// 前置已装着一个旧版本：沿用玩家现有的那份（标为已满足），不擅自换成平台最新版。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn installed_dependency_of_any_version_is_kept() {
        let server = MockServer::start().await;
        mount_versions(
            &server,
            "sodium",
            &[modrinth_version(
                "v1",
                "sodium",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                r#"{"project_id":"fabric-api","dependency_type":"required"}"#,
            )],
        )
        .await;
        mount_versions(
            &server,
            "fabric-api",
            &[
                modrinth_version(
                    "newest",
                    "fabric-api",
                    "2026-06-01T00:00:00Z",
                    &["1.20.1"],
                    &["fabric"],
                    "",
                ),
                modrinth_version(
                    "old",
                    "fabric-api",
                    "2025-01-01T00:00:00Z",
                    &["1.20.1"],
                    &["fabric"],
                    "",
                ),
            ],
        )
        .await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());
        let mut ledger = Ledger::default();
        ledger.upsert(entry("fabric-api-old.jar", "fabric-api", "old"));
        petalfall
            .ledger_store("1.20.1-fabric")
            .save(&ledger)
            .await
            .unwrap();
        let mods_dir = petalfall.resolve_mods_dir("1.20.1-fabric").await.unwrap();
        tokio::fs::create_dir_all(&mods_dir).await.unwrap();
        tokio::fs::write(mods_dir.join("fabric-api-old.jar"), b"jar")
            .await
            .unwrap();

        let plan = petalfall
            .plan_install("1.20.1-fabric", Platform::Modrinth, "sodium", "v1", &[])
            .await
            .unwrap();
        assert_eq!(plan.items.len(), 2);
        assert_eq!(plan.items[1].version.version_id, "old");
        assert!(plan.items[1].already_satisfied);
    }

    /// 必需前置的工程在平台上没了、实例里也没装：记一条说明，主 Mod 照常进计划。这与「没有适配版本」
    /// 同属决策二，让整份计划失败等于连主 Mod 的更新也做不了。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn required_dependency_whose_project_is_gone_is_skipped() {
        let server = MockServer::start().await;
        mount_versions(
            &server,
            "sodium",
            &[modrinth_version(
                "v1",
                "sodium",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                r#"{"project_id":"gone-lib","dependency_type":"required"}"#,
            )],
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/project/gone-lib/version"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());

        let plan = petalfall
            .plan_install("1.20.1-fabric", Platform::Modrinth, "sodium", "v1", &[])
            .await
            .unwrap();

        assert_eq!(plan.items.len(), 1);
        assert_eq!(plan.items[0].version.version_id, "v1");
        assert_eq!(
            plan.skipped,
            vec![SkipNote::ProjectGone {
                project: "gone-lib".to_owned(),
            }]
        );
    }

    /// 前置版本列表的别的失败是「查不到」：照常冒泡，不说成工程没了。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn dependency_listing_failure_other_than_404_bubbles() {
        let server = MockServer::start().await;
        mount_versions(
            &server,
            "sodium",
            &[modrinth_version(
                "v1",
                "sodium",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                r#"{"project_id":"flaky-lib","dependency_type":"required"}"#,
            )],
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/project/flaky-lib/version"))
            .respond_with(ResponseTemplate::new(403))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());

        let err = petalfall
            .plan_install("1.20.1-fabric", Platform::Modrinth, "sodium", "v1", &[])
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                CoreError::ModPlatform(petalfall_modplatform::Error::Status { status: 403, .. })
            ),
            "实得 {err:?}"
        );
    }

    /// 作者钉了 `fabric-api` 的版本 pinned，而实例里装着 current 且设了 `hold`：落一份这样的实例，
    /// 返回算出的计划。
    async fn plan_with_held_dependency(hold: UpdateHold) -> InstallPlan {
        let server = MockServer::start().await;
        mount_versions(
            &server,
            "sodium",
            &[modrinth_version(
                "v1",
                "sodium",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                r#"{"project_id":"fabric-api","version_id":"pinned","dependency_type":"required"}"#,
            )],
        )
        .await;
        mount_versions(
            &server,
            "fabric-api",
            &[
                modrinth_version(
                    "pinned",
                    "fabric-api",
                    "2026-06-01T00:00:00Z",
                    &["1.20.1"],
                    &["fabric"],
                    "",
                ),
                modrinth_version(
                    "current",
                    "fabric-api",
                    "2026-01-01T00:00:00Z",
                    &["1.20.1"],
                    &["fabric"],
                    "",
                ),
            ],
        )
        .await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());
        let mut kept = entry("fabric-api-current.jar", "fabric-api", "current");
        kept.update_hold = Some(hold);
        let mut ledger = Ledger::default();
        ledger.upsert(kept);
        petalfall
            .ledger_store("1.20.1-fabric")
            .save(&ledger)
            .await
            .unwrap();
        let mods_dir = petalfall.resolve_mods_dir("1.20.1-fabric").await.unwrap();
        tokio::fs::create_dir_all(&mods_dir).await.unwrap();
        tokio::fs::write(mods_dir.join("fabric-api-current.jar"), b"jar")
            .await
            .unwrap();

        petalfall
            .plan_install("1.20.1-fabric", Platform::Modrinth, "sodium", "v1", &[])
            .await
            .unwrap()
    }

    /// 玩家忽略了这个前置的更新：作者钉的版本不替他换，保留现有版本并说明。更新不走确认计划，换了
    /// 他都不知道。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ignored_dependency_keeps_its_version_against_an_author_pin() {
        let plan = plan_with_held_dependency(UpdateHold::Ignored).await;

        assert_eq!(plan.items.len(), 2);
        let dep = &plan.items[1];
        assert_eq!(dep.version.version_id, "current");
        assert!(dep.already_satisfied);
        assert!(!dep.delisted);
        assert_eq!(
            plan.skipped,
            vec![SkipNote::HeldBack {
                project: "fabric-api".to_owned(),
                file_name: "sodium-v1.jar".to_owned(),
            }]
        );
    }

    /// 玩家锁定的上限不是作者钉的那一版：同样不替他换。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn locked_dependency_keeps_its_version_unless_the_pin_matches() {
        let plan = plan_with_held_dependency(UpdateHold::Pinned {
            version_id: "current".to_owned(),
        })
        .await;
        assert_eq!(plan.items[1].version.version_id, "current");
        assert!(plan.items[1].already_satisfied);
        assert_eq!(plan.skipped.len(), 1);

        // 锁定的正是作者要的版本：这次替换在玩家允许的范围内，照常进计划。
        let plan = plan_with_held_dependency(UpdateHold::Pinned {
            version_id: "pinned".to_owned(),
        })
        .await;
        assert_eq!(plan.items[1].version.version_id, "pinned");
        assert!(!plan.items[1].already_satisfied);
        assert!(plan.skipped.is_empty());
    }

    /// 主 Mod 钉了 `fabric-api` 的 pinned，平台上另有一个 2025 年发布的 current，实例里按 `installed`
    /// 装着（卷宗记的版本 id）。返回算出的计划。
    async fn plan_with_author_pin(
        pin_date: &str,
        pin_games: &[&str],
        installed: Option<&str>,
    ) -> InstallPlan {
        let server = MockServer::start().await;
        mount_versions(
            &server,
            "appleskin",
            &[modrinth_version(
                "v1",
                "appleskin",
                "2023-06-08T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                r#"{"project_id":"fabric-api","version_id":"pinned","dependency_type":"required"}"#,
            )],
        )
        .await;
        mount_versions(
            &server,
            "fabric-api",
            &[
                modrinth_version(
                    "current",
                    "fabric-api",
                    "2025-01-01T00:00:00Z",
                    &["1.20.1"],
                    &["fabric"],
                    "",
                ),
                modrinth_version("pinned", "fabric-api", pin_date, pin_games, &["fabric"], ""),
            ],
        )
        .await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());
        if let Some(version_id) = installed {
            let mut ledger = Ledger::default();
            ledger.upsert(entry("fabric-api.jar", "fabric-api", version_id));
            petalfall
                .ledger_store("1.20.1-fabric")
                .save(&ledger)
                .await
                .unwrap();
            let mods_dir = petalfall.resolve_mods_dir("1.20.1-fabric").await.unwrap();
            tokio::fs::create_dir_all(&mods_dir).await.unwrap();
            tokio::fs::write(mods_dir.join("fabric-api.jar"), b"jar")
                .await
                .unwrap();
        }

        petalfall
            .plan_install("1.20.1-fabric", Platform::Modrinth, "appleskin", "v1", &[])
            .await
            .unwrap()
    }

    /// 作者钉的是发版时用的版本，不是「只能用这一版」：实例里已有更新的前置时不往回换。真实数据里
    /// 旧版 AppleSkin 钉了 Fabric API 0.83，照做就把别的 Mod 依赖的 0.92 换掉了，实例再也起不来。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn author_pin_never_downgrades_an_installed_dependency() {
        let plan = plan_with_author_pin("2023-06-08T00:00:00Z", &["1.20.1"], Some("current")).await;

        let dep = &plan.items[1];
        assert_eq!(dep.version.version_id, "current");
        assert!(dep.already_satisfied);
        assert_eq!(
            plan.skipped,
            vec![SkipNote::PinOlderThanInstalled {
                project: "fabric-api".to_owned(),
                file_name: "appleskin-v1.jar".to_owned(),
            }]
        );
    }

    /// 作者要的比实例里的新：这是真需要，照常换上去。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn author_pin_newer_than_the_installed_dependency_is_taken() {
        let plan = plan_with_author_pin("2026-06-01T00:00:00Z", &["1.20.1"], Some("current")).await;

        let dep = &plan.items[1];
        assert_eq!(dep.version.version_id, "pinned");
        assert!(!dep.already_satisfied);
        // 落盘时只换计划写明的这一份。
        assert_eq!(dep.replaces.as_deref(), Some("fabric-api.jar"));
        assert_eq!(dep.pinned_by.as_deref(), Some("appleskin-v1.jar"));
        assert!(plan.skipped.is_empty());
    }

    /// 主 Mod 要 geckolib，依赖声明是 `dep`；平台上有 2025 年的 `current` 与 2026 年的 `latest` 两版。实例里放着
    /// `file_name`，卷宗记录是 `record`（`None` 是没有来源记录）。返回算出的计划，以及算完后盘上的卷宗。
    async fn plan_over_a_foreign_geckolib(
        dep: &str,
        file_name: &str,
        record: Option<LedgerEntry>,
        optional: &[String],
    ) -> (InstallPlan, Ledger) {
        let server = MockServer::start().await;
        mount_versions(
            &server,
            "addon",
            &[modrinth_version(
                "v1",
                "addon",
                "2026-03-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                dep,
            )],
        )
        .await;
        let release = |id: &str, date: &str| {
            modrinth_version(id, "geckolib", date, &["1.20.1"], &["fabric"], "")
        };
        mount_versions(
            &server,
            "geckolib",
            &[
                release("current", "2025-01-01T00:00:00Z"),
                release("latest", "2026-01-01T00:00:00Z"),
            ],
        )
        .await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());
        let store = petalfall.ledger_store("1.20.1-fabric");
        store
            .save(&Ledger {
                entries: record.into_iter().collect(),
            })
            .await
            .unwrap();
        let mods_dir = petalfall.resolve_mods_dir("1.20.1-fabric").await.unwrap();
        tokio::fs::create_dir_all(&mods_dir).await.unwrap();
        tokio::fs::write(mods_dir.join(file_name), b"jar")
            .await
            .unwrap();

        let plan = petalfall
            .plan_install("1.20.1-fabric", Platform::Modrinth, "addon", "v1", optional)
            .await
            .unwrap();
        (plan, store.load().await.unwrap())
    }

    /// 记着 CurseForge 来源的 geckolib。
    fn curseforge_geckolib(file_name: &str) -> LedgerEntry {
        LedgerEntry {
            platform: Platform::CurseForge,
            ..entry(file_name, "388172", "4407429")
        }
    }

    /// 实例里的前置是从另一个平台装的、整合包自带而没有来源记录的、停用着的，或改过名但卷宗记着 SHA-1 的：都认得
    /// 出是同一个前置，算已满足，不换成平台上的最新版。盘上的卷宗不因此改写。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn dependency_from_another_source_is_already_satisfied() {
        let required = r#"{"project_id":"geckolib","dependency_type":"required"}"#;
        let renamed = LedgerEntry {
            sha1: Some("aabbcc".to_owned()),
            ..curseforge_geckolib("前置-gecko.jar")
        };
        for (file_name, record, installed) in [
            (
                "geckolib-current.jar",
                Some(curseforge_geckolib("geckolib-current.jar")),
                Some("current"),
            ),
            ("geckolib-current.jar", None, Some("current")),
            ("geckolib-current.jar.disabled", None, Some("current")),
            // 夹具里两版的 SHA-1 相同，只看得出是这个工程。
            ("前置-gecko.jar", Some(renamed), None),
        ] {
            let before: Vec<LedgerEntry> = record.clone().into_iter().collect();
            let (plan, ledger) =
                plan_over_a_foreign_geckolib(required, file_name, record, &[]).await;

            assert_eq!(plan.items.len(), 2, "{file_name}");
            let dep = &plan.items[1];
            assert_eq!(dep.version.project_id, "geckolib", "{file_name}");
            assert!(dep.already_satisfied, "{file_name}");
            assert_eq!(dep.replaces, None, "{file_name}");
            if let Some(installed) = installed {
                assert_eq!(dep.version.version_id, installed, "{file_name}");
            }
            assert!(plan.skipped.is_empty(), "{file_name}: {:?}", plan.skipped);
            assert_eq!(ledger.entries, before, "{file_name}");
        }
    }

    /// 文件名对不上平台上的任何一版：计划认不出，照常列成要装，也不说要换掉谁，由落位层按 Mod 标识认。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unrecognized_copy_leaves_the_dependency_pending_without_a_replacement() {
        let (plan, _) = plan_over_a_foreign_geckolib(
            r#"{"project_id":"geckolib","version_id":"latest","dependency_type":"required"}"#,
            "gecko-custom-build.jar",
            Some(curseforge_geckolib("gecko-custom-build.jar")),
            &[],
        )
        .await;

        let dep = &plan.items[1];
        assert_eq!(dep.version.version_id, "latest");
        assert!(!dep.already_satisfied);
        assert_eq!(dep.replaces, None);
        assert_eq!(dep.pinned_by.as_deref(), Some("addon-v1.jar"));
    }

    /// 作者钉了版本时，防降级、更新设置与「钉的更新就换」对别的平台装来的那份同样成立。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn author_pin_is_judged_against_a_copy_from_another_platform() {
        let pin = |id: &str| {
            format!(
                r#"{{"project_id":"geckolib","version_id":"{id}","dependency_type":"required"}}"#
            )
        };
        let newer = "geckolib-latest.jar";
        let (plan, _) = plan_over_a_foreign_geckolib(
            &pin("current"),
            newer,
            Some(curseforge_geckolib(newer)),
            &[],
        )
        .await;
        assert_eq!(plan.items[1].version.version_id, "latest");
        assert!(plan.items[1].already_satisfied);
        assert_eq!(
            plan.skipped,
            vec![SkipNote::PinOlderThanInstalled {
                project: "geckolib".to_owned(),
                file_name: "addon-v1.jar".to_owned(),
            }]
        );

        let older = "geckolib-current.jar";
        let (plan, _) = plan_over_a_foreign_geckolib(
            &pin("latest"),
            older,
            Some(curseforge_geckolib(older)),
            &[],
        )
        .await;
        assert_eq!(plan.items[1].version.version_id, "latest");
        assert!(!plan.items[1].already_satisfied);
        assert_eq!(plan.items[1].replaces.as_deref(), Some(older));

        let held = LedgerEntry {
            update_hold: Some(UpdateHold::Ignored),
            ..curseforge_geckolib(older)
        };
        let (plan, _) = plan_over_a_foreign_geckolib(&pin("latest"), older, Some(held), &[]).await;
        assert_eq!(plan.items[1].version.version_id, "current");
        assert!(plan.items[1].already_satisfied);
        assert_eq!(
            plan.skipped,
            vec![SkipNote::HeldBack {
                project: "geckolib".to_owned(),
                file_name: "addon-v1.jar".to_owned(),
            }]
        );
    }

    /// 勾选的可选前置其实已从别的平台装着：作者钉了更新的版本也不换，它本来就不该问玩家。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ticked_optional_dependency_from_another_platform_is_left_alone() {
        let file = "geckolib-current.jar";
        let (plan, _) = plan_over_a_foreign_geckolib(
            r#"{"project_id":"geckolib","version_id":"latest","dependency_type":"optional"}"#,
            file,
            Some(curseforge_geckolib(file)),
            &["geckolib".to_owned()],
        )
        .await;

        assert_eq!(plan.items[1].version.version_id, "current");
        assert!(plan.items[1].already_satisfied);
        assert!(plan.skipped.is_empty());
    }

    /// 作者钉的版本明确不支持这个实例的游戏版本（AppleSkin 2.5.0 钉的 Fabric API 0.83.0+1.20 只认
    /// 1.20）：装上去游戏起不来，改走没钉版本时的择优。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn author_pin_for_another_game_version_falls_back_to_a_compatible_one() {
        let plan = plan_with_author_pin("2023-06-08T00:00:00Z", &["1.20"], None).await;

        let dep = &plan.items[1];
        assert_eq!(dep.version.version_id, "current");
        assert!(!dep.already_satisfied);
        assert_eq!(
            plan.skipped,
            vec![SkipNote::PinIncompatible {
                project: "fabric-api".to_owned(),
                file_name: "appleskin-v1.jar".to_owned(),
            }]
        );
    }

    /// 钉的版本不适配，平台上也没有别的版本适配：只说没有可用的版本，不能再说「已改用」。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn author_pin_with_nothing_compatible_reports_only_that() {
        let server = MockServer::start().await;
        mount_versions(
            &server,
            "appleskin",
            &[modrinth_version(
                "v1",
                "appleskin",
                "2023-06-08T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                r#"{"project_id":"fabric-api","version_id":"pinned","dependency_type":"required"}"#,
            )],
        )
        .await;
        mount_versions(
            &server,
            "fabric-api",
            &[modrinth_version(
                "pinned",
                "fabric-api",
                "2023-05-30T00:00:00Z",
                &["1.20"],
                &["fabric"],
                "",
            )],
        )
        .await;
        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());

        let plan = petalfall
            .plan_install("1.20.1-fabric", Platform::Modrinth, "appleskin", "v1", &[])
            .await
            .unwrap();

        assert_eq!(plan.items.len(), 1);
        assert_eq!(plan.skipped, vec![no_compatible("fabric-api")]);
    }

    /// 不适配的钉版本遇上实例里已有的前置：同样不换。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn author_pin_for_another_game_version_keeps_the_installed_dependency() {
        let plan = plan_with_author_pin("2026-06-01T00:00:00Z", &["1.20"], Some("current")).await;

        let dep = &plan.items[1];
        assert_eq!(dep.version.version_id, "current");
        assert!(dep.already_satisfied);
        assert_eq!(plan.skipped.len(), 1);
    }

    /// 实例里已经是作者钉的那一版：什么说明都不用。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn author_pin_already_installed_needs_no_note() {
        let plan = plan_with_author_pin("2023-06-08T00:00:00Z", &["1.20"], Some("pinned")).await;

        let dep = &plan.items[1];
        assert_eq!(dep.version.version_id, "pinned");
        assert!(dep.already_satisfied);
        assert!(plan.skipped.is_empty());
    }

    /// 实例里那一版已从平台下架，比不出谁新：不替玩家换，照常按卷宗列出。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn author_pin_leaves_a_delisted_installed_dependency_alone() {
        let plan =
            plan_with_author_pin("2023-06-08T00:00:00Z", &["1.20.1"], Some("delisted")).await;

        let dep = &plan.items[1];
        assert_eq!(dep.version.version_id, "delisted");
        assert!(dep.delisted && dep.already_satisfied);
        assert_eq!(plan.skipped.len(), 1);
    }

    /// 前置已装着的那一版在平台上已下架（单版本端点 404）：照常算已满足，计划只按卷宗列出它，不去
    /// 平台上另挑一个版本，也不让整份计划失败。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn installed_dependency_delisted_from_platform_stays_satisfied() {
        let server = MockServer::start().await;
        mount_versions(
            &server,
            "sodium",
            &[modrinth_version(
                "v1",
                "sodium",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                r#"{"project_id":"fabric-api","dependency_type":"required"}"#,
            )],
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/version/delisted"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;
        // 平台上另有可用版本：不能拿它顶替玩家装着的那份。
        Mock::given(method("GET"))
            .and(path("/project/fabric-api/version"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                "[{}]",
                modrinth_version(
                    "replacement",
                    "fabric-api",
                    "2026-06-01T00:00:00Z",
                    &["1.20.1"],
                    &["fabric"],
                    "",
                )
            )))
            .expect(0)
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());
        let mut kept = entry("fabric-api-0.92.0.jar", "fabric-api", "delisted");
        kept.version_number = Some("0.92.0+1.20.1".to_owned());
        kept.title = Some("Fabric API".to_owned());
        kept.icon_url = Some("https://cdn.example.invalid/fabric.png".to_owned());
        kept.sha1 = Some("0123456789abcdef0123456789abcdef01234567".to_owned());
        let mut ledger = Ledger::default();
        ledger.upsert(kept);
        petalfall
            .ledger_store("1.20.1-fabric")
            .save(&ledger)
            .await
            .unwrap();
        let mods_dir = petalfall.resolve_mods_dir("1.20.1-fabric").await.unwrap();
        tokio::fs::create_dir_all(&mods_dir).await.unwrap();
        // 禁用态也算装着。
        tokio::fs::write(mods_dir.join("fabric-api-0.92.0.jar.disabled"), b"jar")
            .await
            .unwrap();

        let plan = petalfall
            .plan_install("1.20.1-fabric", Platform::Modrinth, "sodium", "v1", &[])
            .await
            .unwrap();

        assert_eq!(plan.items.len(), 2);
        assert!(!plan.items[0].delisted);
        let dep = &plan.items[1];
        assert!(dep.already_satisfied);
        assert!(dep.delisted);
        assert_eq!(dep.required_by.as_deref(), Some("sodium"));
        assert_eq!(dep.version.platform, Platform::Modrinth);
        assert_eq!(dep.version.project_id, "fabric-api");
        assert_eq!(dep.version.version_id, "delisted");
        assert_eq!(dep.version.version_number, "0.92.0+1.20.1");
        assert_eq!(dep.version.file_name, "fabric-api-0.92.0.jar");
        assert_eq!(
            dep.version.sha1.as_deref(),
            Some("0123456789abcdef0123456789abcdef01234567")
        );
        assert!(dep.version.dependencies.is_empty());
        assert_eq!(dep.version.download_url, None);
        // 平台上连工程摘要都取不到时，名字与图标取卷宗记下的那份。
        assert_eq!(dep.title.as_deref(), Some("Fabric API"));
        assert_eq!(
            dep.icon_url.as_deref(),
            Some("https://cdn.example.invalid/fabric.png")
        );
        assert!(plan.skipped.is_empty());

        let json = serde_json::to_value(&plan).unwrap();
        assert_eq!(json["items"][1]["delisted"], true);
        // 只在这一形态上出现，其余计划项的形状不变。
        assert!(json["items"][0].get("delisted").is_none());
    }

    /// 卷宗没记版本号的已下架前置：版本号退到版本 id；平台上工程还在时名字以平台为准。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn delisted_dependency_without_version_number_uses_version_id_and_platform_title() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/projects"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"[{"id":"fabric-api","title":"Fabric API","description":"d","project_type":"mod",
                     "downloads":1,"icon_url":"https://cdn.example.invalid/now.png"}]"#,
            ))
            .mount(&server)
            .await;
        mount_versions(
            &server,
            "sodium",
            &[modrinth_version(
                "v1",
                "sodium",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                r#"{"project_id":"fabric-api","dependency_type":"required"}"#,
            )],
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/version/gone1"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());
        let mut kept = entry("fabric-api.jar", "fabric-api", "gone1");
        kept.title = Some("旧标题".to_owned());
        let mut ledger = Ledger::default();
        ledger.upsert(kept);
        petalfall
            .ledger_store("1.20.1-fabric")
            .save(&ledger)
            .await
            .unwrap();
        let mods_dir = petalfall.resolve_mods_dir("1.20.1-fabric").await.unwrap();
        tokio::fs::create_dir_all(&mods_dir).await.unwrap();
        tokio::fs::write(mods_dir.join("fabric-api.jar"), b"jar")
            .await
            .unwrap();

        let plan = petalfall
            .plan_install("1.20.1-fabric", Platform::Modrinth, "sodium", "v1", &[])
            .await
            .unwrap();
        let dep = &plan.items[1];
        assert!(dep.delisted && dep.already_satisfied);
        assert_eq!(dep.version.version_number, "gone1");
        assert_eq!(dep.title.as_deref(), Some("Fabric API"));
        assert_eq!(
            dep.icon_url.as_deref(),
            Some("https://cdn.example.invalid/now.png")
        );
    }

    /// 作者钉的版本已下架，而实例里装的恰好就是这一版：同样算已满足，不报「指定的版本已不存在」。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pinned_dependency_delisted_but_installed_stays_satisfied() {
        let server = MockServer::start().await;
        mount_versions(
            &server,
            "sodium",
            &[modrinth_version(
                "v1",
                "sodium",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                r#"{"project_id":"fabric-api","version_id":"pinned","dependency_type":"required"}"#,
            )],
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/version/pinned"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());
        let mut ledger = Ledger::default();
        ledger.upsert(entry("fabric-api-pinned.jar", "fabric-api", "pinned"));
        petalfall
            .ledger_store("1.20.1-fabric")
            .save(&ledger)
            .await
            .unwrap();
        let mods_dir = petalfall.resolve_mods_dir("1.20.1-fabric").await.unwrap();
        tokio::fs::create_dir_all(&mods_dir).await.unwrap();
        tokio::fs::write(mods_dir.join("fabric-api-pinned.jar"), b"jar")
            .await
            .unwrap();

        let plan = petalfall
            .plan_install("1.20.1-fabric", Platform::Modrinth, "sodium", "v1", &[])
            .await
            .unwrap();
        assert_eq!(plan.items.len(), 2);
        assert!(plan.items[1].delisted && plan.items[1].already_satisfied);
        assert_eq!(plan.items[1].version.version_id, "pinned");
        assert!(plan.skipped.is_empty());

        // 装着的是同工程的另一版时，钉的那一版仍是「已不存在」，照旧如实说明。
        let mut ledger = Ledger::default();
        ledger.upsert(entry("fabric-api-other.jar", "fabric-api", "other"));
        petalfall
            .ledger_store("1.20.1-fabric")
            .save(&ledger)
            .await
            .unwrap();
        tokio::fs::write(mods_dir.join("fabric-api-other.jar"), b"jar")
            .await
            .unwrap();
        let plan = petalfall
            .plan_install("1.20.1-fabric", Platform::Modrinth, "sodium", "v1", &[])
            .await
            .unwrap();
        assert_eq!(plan.items.len(), 1);
        assert_eq!(plan.skipped, vec![pinned_gone("fabric-api", "pinned")]);
    }

    /// 已装前置的版本查询不是 404 而是别的平台错误：那是「查不到」，照常冒泡，不当成已下架。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn installed_dependency_lookup_failure_other_than_not_found_still_errors() {
        let server = MockServer::start().await;
        mount_versions(
            &server,
            "sodium",
            &[modrinth_version(
                "v1",
                "sodium",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                r#"{"project_id":"fabric-api","dependency_type":"required"}"#,
            )],
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/version/kept"))
            .respond_with(ResponseTemplate::new(403))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());
        let mut ledger = Ledger::default();
        ledger.upsert(entry("fabric-api.jar", "fabric-api", "kept"));
        petalfall
            .ledger_store("1.20.1-fabric")
            .save(&ledger)
            .await
            .unwrap();
        let mods_dir = petalfall.resolve_mods_dir("1.20.1-fabric").await.unwrap();
        tokio::fs::create_dir_all(&mods_dir).await.unwrap();
        tokio::fs::write(mods_dir.join("fabric-api.jar"), b"jar")
            .await
            .unwrap();

        let err = petalfall
            .plan_install("1.20.1-fabric", Platform::Modrinth, "sodium", "v1", &[])
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                CoreError::ModPlatform(petalfall_modplatform::Error::Status { status: 403, .. })
            ),
            "实得 {err:?}"
        );
    }

    /// 端到端：前置已下架时装 Mod 照常完成，只下载主项，装着的前置原样不动。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn install_mod_proceeds_when_installed_dependency_is_delisted() {
        use sha1::Digest;

        let server = MockServer::start().await;
        let payload = b"sodium-jar-bytes".to_vec();
        let sha1: String = sha1::Sha1::digest(&payload)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let root = format!(
            r#"{{"id":"v1","project_id":"sodium","name":"Sodium v1","version_number":"v1",
                "version_type":"release","date_published":"2026-01-01T00:00:00Z",
                "game_versions":["1.20.1"],"loaders":["fabric"],
                "dependencies":[{{"project_id":"fabric-api","dependency_type":"required"}}],
                "files":[{{"hashes":{{"sha1":"{sha1}"}},"url":"{}/files/sodium-v1.jar",
                    "filename":"sodium-v1.jar","primary":true,"size":{}}}]}}"#,
            server.uri(),
            payload.len()
        );
        Mock::given(method("GET"))
            .and(path("/version/v1"))
            .respond_with(ResponseTemplate::new(200).set_body_string(root))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/version/delisted"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/files/sodium-v1.jar"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(payload.clone()))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/projects"))
            .respond_with(ResponseTemplate::new(200).set_body_string("[]"))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());
        let mut ledger = Ledger::default();
        ledger.upsert(entry("fabric-api-old.jar", "fabric-api", "delisted"));
        petalfall
            .ledger_store("1.20.1-fabric")
            .save(&ledger)
            .await
            .unwrap();
        let mods_dir = petalfall.resolve_mods_dir("1.20.1-fabric").await.unwrap();
        tokio::fs::create_dir_all(&mods_dir).await.unwrap();
        tokio::fs::write(mods_dir.join("fabric-api-old.jar"), b"kept-dependency")
            .await
            .unwrap();

        let outcome = petalfall
            .install_mod("1.20.1-fabric", Platform::Modrinth, "sodium", "v1", None)
            .await
            .unwrap();
        assert_eq!(outcome.file_name, "sodium-v1.jar");
        assert_eq!(
            tokio::fs::read(mods_dir.join("sodium-v1.jar"))
                .await
                .unwrap(),
            payload
        );
        assert_eq!(
            tokio::fs::read(mods_dir.join("fabric-api-old.jar"))
                .await
                .unwrap(),
            b"kept-dependency"
        );
        let ledger = petalfall
            .ledger_store("1.20.1-fabric")
            .load()
            .await
            .unwrap();
        assert_eq!(
            ledger.find("sodium-v1.jar").map(|e| e.version_id.as_str()),
            Some("v1")
        );
        let kept = ledger
            .find("fabric-api-old.jar")
            .expect("前置的卷宗记录原样保留");
        assert_eq!(kept.version_id, "delisted");
    }

    /// 卷宗里同工程但版本号不同：主项不算已满足（要装的是另一个版本，即一次更新）。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn different_version_of_same_project_is_not_satisfied() {
        let server = MockServer::start().await;
        mount_versions(
            &server,
            "sodium",
            &[modrinth_version(
                "v2",
                "sodium",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                "",
            )],
        )
        .await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());
        let mut ledger = Ledger::default();
        ledger.upsert(entry("sodium-v1.jar", "sodium", "v1"));
        petalfall
            .ledger_store("1.20.1-fabric")
            .save(&ledger)
            .await
            .unwrap();
        let mods_dir = petalfall.resolve_mods_dir("1.20.1-fabric").await.unwrap();
        tokio::fs::create_dir_all(&mods_dir).await.unwrap();
        tokio::fs::write(mods_dir.join("sodium-v1.jar"), b"jar")
            .await
            .unwrap();

        let plan = petalfall
            .plan_install("1.20.1-fabric", Platform::Modrinth, "sodium", "v2", &[])
            .await
            .unwrap();
        assert_eq!(plan.items.len(), 1);
        assert!(!plan.items[0].already_satisfied);
    }

    /// 原版实例（无加载器）：要加载器的依赖判为不兼容，进 skipped。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn vanilla_instance_finds_no_loader_dependent_version() {
        let server = MockServer::start().await;
        mount_versions(
            &server,
            "sodium",
            &[modrinth_version(
                "v1",
                "sodium",
                "2026-01-01T00:00:00Z",
                &[],
                &[],
                r#"{"project_id":"fabric-api","dependency_type":"required"}"#,
            )],
        )
        .await;
        mount_versions(
            &server,
            "fabric-api",
            &[modrinth_version(
                "ok1",
                "fabric-api",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                "",
            )],
        )
        .await;

        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("versions").join("1.20.1");
        tokio::fs::create_dir_all(&dir).await.unwrap();
        tokio::fs::write(
            dir.join("1.20.1.json"),
            r#"{"id":"1.20.1","type":"release","mainClass":"net.minecraft.client.main.Main"}"#,
        )
        .await
        .unwrap();
        let petalfall = petalfall_at(tmp.path(), server.uri());

        let plan = petalfall
            .plan_install("1.20.1", Platform::Modrinth, "sodium", "v1", &[])
            .await
            .unwrap();

        assert_eq!(plan.items.len(), 1);
        assert_eq!(plan.skipped, vec![no_compatible("fabric-api")]);
    }

    /// 平台上没有请求的主版本：冒泡 ModVersionNotFound，不产出一份空计划。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unknown_mod_version_errors() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/version/nope"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());

        match petalfall
            .plan_install("1.20.1-fabric", Platform::Modrinth, "sodium", "nope", &[])
            .await
            .unwrap_err()
        {
            CoreError::ModVersionNotFound {
                project_id,
                version_id,
                ..
            } => {
                assert_eq!(project_id, "sodium");
                assert_eq!(version_id, "nope");
            }
            other => panic!("期望 ModVersionNotFound，得到 {other:?}"),
        }
    }

    /// 实例本地未安装：在触网之前就短路。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn uninstalled_instance_errors_before_network() {
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path(), server.uri());

        let err = petalfall
            .plan_install("ghost", Platform::Modrinth, "sodium", "v1", &[])
            .await
            .unwrap_err();
        assert!(matches!(err, CoreError::VersionNotInstalled { id } if id == "ghost"));
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    /// 依赖查询必须把实例的 MC 版本与加载器下推给平台；主项走单版本端点，不经过任何列表过滤。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn instance_filters_are_pushed_down_for_dependencies_only() {
        let server = MockServer::start().await;
        let root = modrinth_version(
            "v1",
            "sodium",
            "2026-01-01T00:00:00Z",
            &["1.20.1"],
            &["fabric"],
            r#"{"project_id":"fabric-api","dependency_type":"required"}"#,
        );
        Mock::given(method("GET"))
            .and(path("/version/v1"))
            .respond_with(ResponseTemplate::new(200).set_body_string(root))
            .expect(1)
            .mount(&server)
            .await;
        // 主项的列表端点一次都不该被问到。
        Mock::given(method("GET"))
            .and(path("/project/sodium/version"))
            .respond_with(ResponseTemplate::new(200).set_body_string("[]"))
            .expect(0)
            .mount(&server)
            .await;
        // 依赖端点只接受带上本实例事实的请求。
        Mock::given(method("GET"))
            .and(path("/project/fabric-api/version"))
            .and(query_param("game_versions", r#"["1.20.1"]"#))
            .and(query_param("loaders", r#"["fabric"]"#))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                "[{}]",
                modrinth_version(
                    "ok1",
                    "fabric-api",
                    "2026-01-01T00:00:00Z",
                    &["1.20.1"],
                    &["fabric"],
                    "",
                )
            )))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/project/fabric-api/version"))
            .and(query_param_is_missing("game_versions"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/projects"))
            .respond_with(ResponseTemplate::new(200).set_body_string("[]"))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), "1.20.1-fabric").await;
        let petalfall = petalfall_at(tmp.path(), server.uri());

        let plan = petalfall
            .plan_install("1.20.1-fabric", Platform::Modrinth, "sodium", "v1", &[])
            .await
            .unwrap();
        assert_eq!(plan.items.len(), 2);
        assert_eq!(plan.items[1].version.version_id, "ok1");
    }

    #[test]
    fn judge_ignores_mc_dimension_when_instance_version_is_unidentifiable() {
        let unknown_mc = InstanceFacts {
            mc_version: None,
            loaders: vec!["fabric".to_owned()],
            mod_loaders: runnable_loaders(&[ModLoader::Fabric], None),
            bridged: false,
        };
        let mut fabric_1_21 = version("fabric-api", "x");
        fabric_1_21.game_versions = vec!["1.21".to_owned()];
        fabric_1_21.loaders = vec![ModLoader::Fabric];
        assert!(matches!(
            judge(&fabric_1_21, &unknown_mc),
            Compatibility::Unknown { .. }
        ));

        let mut forge_only = fabric_1_21.clone();
        forge_only.loaders = vec![ModLoader::Forge];
        assert_eq!(
            judge(&forge_only, &unknown_mc),
            Compatibility::Mismatch {
                reason: CompatReason::LoaderMismatch {
                    needed: vec![ModLoader::Forge],
                    installed: vec![ModLoader::Fabric],
                }
            }
        );

        let known_mc = InstanceFacts {
            mc_version: Some("1.20.1".to_owned()),
            loaders: vec!["fabric".to_owned()],
            mod_loaders: runnable_loaders(&[ModLoader::Fabric], Some("1.20.1")),
            bridged: false,
        };
        assert_eq!(
            judge(&fabric_1_21, &known_mc),
            Compatibility::Mismatch {
                reason: CompatReason::GameVersionMismatch {
                    mc_version: "1.20.1".to_owned(),
                }
            }
        );
    }

    #[test]
    fn pick_latest_compatible_orders_by_date_not_input_order() {
        let facts = InstanceFacts {
            mc_version: Some("1.20.1".to_owned()),
            loaders: vec!["fabric".to_owned()],
            mod_loaders: runnable_loaders(&[ModLoader::Fabric], Some("1.20.1")),
            bridged: false,
        };
        let mut older = version("fabric-api", "older");
        older.loaders = vec![ModLoader::Fabric];
        older.date_published = "2025-01-01T00:00:00Z".to_owned();
        let mut newer = version("fabric-api", "newer");
        newer.loaders = vec![ModLoader::Fabric];
        newer.date_published = "2026-01-01T00:00:00Z".to_owned();
        let mut incompatible = version("fabric-api", "incompatible");
        incompatible.loaders = vec![ModLoader::Forge];
        incompatible.date_published = "2026-12-01T00:00:00Z".to_owned();

        let picked = pick_latest_compatible(
            vec![older.clone(), incompatible.clone(), newer.clone()],
            &facts,
        )
        .expect("应选出兼容版本");
        assert_eq!(picked.version_id, "newer");

        assert!(pick_latest_compatible(vec![incompatible], &facts).is_none());
        assert!(pick_latest_compatible(Vec::new(), &facts).is_none());
    }

    /// Quilt 实例的前置同样优先同一发布的 quilt 构建，但通道底线在前：不为了 quilt 标带进测试版。
    #[test]
    fn pick_latest_compatible_takes_the_quilt_build_of_the_same_release() {
        let facts = InstanceFacts {
            mc_version: Some("1.20.1".to_owned()),
            loaders: vec!["quilt".to_owned()],
            mod_loaders: runnable_loaders(&[ModLoader::Quilt], Some("1.20.1")),
            bridged: false,
        };
        let build =
            |id: &str, number: &str, loader: ModLoader, channel: ReleaseChannel, date: &str| {
                let mut item = version("some-lib", id);
                item.version_number = number.to_owned();
                item.loaders = vec![loader];
                item.release_channel = channel;
                item.date_published = date.to_owned();
                item
            };
        let fabric = build(
            "fabric",
            "1.4.0+fabric",
            ModLoader::Fabric,
            ReleaseChannel::Release,
            "2026-02-01T00:00:00Z",
        );
        let quilt = build(
            "quilt",
            "1.4.0+quilt",
            ModLoader::Quilt,
            ReleaseChannel::Release,
            "2026-01-01T00:00:00Z",
        );
        let quilt_beta = build(
            "quilt-beta",
            "1.4.0+quilt",
            ModLoader::Quilt,
            ReleaseChannel::Beta,
            "2026-01-01T00:00:00Z",
        );

        let id = |list: Vec<ModVersionInfo>| {
            pick_latest_compatible(list, &facts).map(|picked| picked.version_id)
        };
        assert_eq!(id(vec![fabric.clone(), quilt]).as_deref(), Some("quilt"));
        assert_eq!(id(vec![fabric, quilt_beta]).as_deref(), Some("fabric"));
    }

    /// 1.20.1 的 NeoForge 实例的前置：只有 forge 构建时用它，同一发布有 neoforge 构建时用 neoforge 那份。
    #[test]
    fn pick_latest_compatible_on_neoforge_1_20_1_takes_forge_builds_and_prefers_neoforge_twins() {
        let facts = InstanceFacts {
            mc_version: Some("1.20.1".to_owned()),
            loaders: vec!["neoforge".to_owned()],
            mod_loaders: runnable_loaders(&[ModLoader::NeoForge], Some("1.20.1")),
            bridged: false,
        };
        let build = |id: &str, number: &str, loader: ModLoader, date: &str| {
            let mut item = version("some-lib", id);
            item.version_number = number.to_owned();
            item.loaders = vec![loader];
            item.date_published = date.to_owned();
            item
        };
        let forge = build(
            "forge",
            "1.4.0-forge",
            ModLoader::Forge,
            "2026-02-01T00:00:00Z",
        );
        let neoforge = build(
            "neoforge",
            "1.4.0-neoforge",
            ModLoader::NeoForge,
            "2026-01-01T00:00:00Z",
        );
        let fabric = build(
            "fabric",
            "1.4.0-fabric",
            ModLoader::Fabric,
            "2026-03-01T00:00:00Z",
        );

        let id = |list: Vec<ModVersionInfo>| {
            pick_latest_compatible(list, &facts).map(|picked| picked.version_id)
        };
        assert_eq!(id(vec![forge.clone()]).as_deref(), Some("forge"));
        assert_eq!(
            id(vec![fabric.clone(), forge, neoforge]).as_deref(),
            Some("neoforge")
        );
        assert_eq!(id(vec![fabric]), None);

        // CurseForge 的版本号是文件名，字样在末尾时连着扩展名，照样认得出是同一发布。
        let curseforge_forge = build(
            "cf-forge",
            "examplemod-2.1.0-forge.jar",
            ModLoader::Forge,
            "2026-02-01T00:05:00Z",
        );
        let curseforge_neoforge = build(
            "cf-neoforge",
            "examplemod-2.1.0-neoforge.jar",
            ModLoader::NeoForge,
            "2026-02-01T00:00:00Z",
        );
        assert_eq!(
            id(vec![curseforge_forge, curseforge_neoforge]).as_deref(),
            Some("cf-neoforge")
        );
    }

    /// 作者先发了 1.6.0、回头给 1.5.0 补传 forge 构建：补传那份传得最晚，也不把 1.5.0 提到更新的 1.6.0 前面。
    #[test]
    fn pick_latest_compatible_is_not_pulled_back_by_a_late_twin_of_an_older_release() {
        let facts = InstanceFacts {
            mc_version: Some("1.20.1".to_owned()),
            loaders: vec!["neoforge".to_owned()],
            mod_loaders: runnable_loaders(&[ModLoader::NeoForge], Some("1.20.1")),
            bridged: false,
        };
        let build = |number: &str, loader: ModLoader, date: &str| {
            let mut item = version("some-lib", number);
            item.version_number = number.to_owned();
            item.loaders = vec![loader];
            item.date_published = date.to_owned();
            item
        };
        let picked = pick_latest_compatible(
            vec![
                build("1.5.0-forge", ModLoader::Forge, "2026-04-01T00:00:00Z"),
                build(
                    "1.6.0-neoforge",
                    ModLoader::NeoForge,
                    "2026-03-01T00:00:00Z",
                ),
                build(
                    "1.5.0-neoforge",
                    ModLoader::NeoForge,
                    "2026-02-01T00:00:00Z",
                ),
            ],
            &facts,
        );
        assert_eq!(
            picked.map(|picked| picked.version_id).as_deref(),
            Some("1.6.0-neoforge")
        );
    }

    /// 1.20.1 以后的 NeoForge 实例照旧不收 Forge 的前置。
    #[test]
    fn pick_latest_compatible_on_later_neoforge_rejects_forge_builds() {
        let facts = InstanceFacts {
            mc_version: Some("1.21.1".to_owned()),
            loaders: vec!["neoforge".to_owned()],
            mod_loaders: runnable_loaders(&[ModLoader::NeoForge], Some("1.21.1")),
            bridged: false,
        };
        let mut forge = version("some-lib", "forge");
        forge.game_versions = vec!["1.21.1".to_owned()];
        forge.loaders = vec![ModLoader::Forge];
        assert_eq!(facts.mod_loaders.all, vec![ModLoader::NeoForge]);
        assert!(pick_latest_compatible(vec![forge], &facts).is_none());
    }

    /// 升级目标的事实与装着这一家的实例一样借加载器：1.20.1 的 NeoForge 也收 Forge 的版本，Quilt 也收 Fabric 的；
    /// 原版没有加载器，过滤条件为空。
    #[test]
    fn facts_for_a_target_borrow_loaders_like_an_installed_instance() {
        let neoforge = InstanceFacts::for_target("1.20.1", Some(LoaderChoice::NeoForge));
        assert_eq!(neoforge.mc_version.as_deref(), Some("1.20.1"));
        assert_eq!(neoforge.loaders, vec!["neoforge".to_owned()]);
        assert_eq!(
            neoforge.filter_loaders(),
            [ModLoader::NeoForge, ModLoader::Forge]
        );

        let later = InstanceFacts::for_target("1.21.1", Some(LoaderChoice::NeoForge));
        assert_eq!(later.filter_loaders(), [ModLoader::NeoForge]);

        let quilt = InstanceFacts::for_target("1.21.1", Some(LoaderChoice::Quilt));
        assert_eq!(quilt.loaders, vec!["quilt".to_owned()]);
        assert_eq!(
            quilt.filter_loaders(),
            [ModLoader::Quilt, ModLoader::Fabric]
        );

        let vanilla = InstanceFacts::for_target("1.21.1", None);
        assert_eq!(vanilla.mc_version.as_deref(), Some("1.21.1"));
        assert!(vanilla.loaders.is_empty());
        assert!(vanilla.filter_loaders().is_empty());
    }

    /// 新装的前置与更新检查同一条底线：有正式版就不把测试版带进来，没有才退到测试版、内测版。
    #[test]
    fn pick_latest_compatible_prefers_the_most_stable_channel() {
        let facts = InstanceFacts {
            mc_version: Some("1.20.1".to_owned()),
            loaders: vec!["fabric".to_owned()],
            mod_loaders: runnable_loaders(&[ModLoader::Fabric], Some("1.20.1")),
            bridged: false,
        };
        let build = |id: &str, channel: ReleaseChannel, date: &str| {
            let mut item = version("fabric-api", id);
            item.loaders = vec![ModLoader::Fabric];
            item.release_channel = channel;
            item.date_published = date.to_owned();
            item
        };
        let alpha = build("alpha", ReleaseChannel::Alpha, "2026-09-01T00:00:00Z");
        let beta = build("beta", ReleaseChannel::Beta, "2026-06-01T00:00:00Z");
        let old_release = build("r1", ReleaseChannel::Release, "2025-01-01T00:00:00Z");
        let new_release = build("r2", ReleaseChannel::Release, "2026-01-01T00:00:00Z");

        let id = |list: Vec<ModVersionInfo>| {
            pick_latest_compatible(list, &facts).map(|picked| picked.version_id)
        };
        assert_eq!(
            id(vec![
                alpha.clone(),
                old_release,
                beta.clone(),
                new_release.clone()
            ])
            .as_deref(),
            Some("r2")
        );
        assert_eq!(
            id(vec![alpha.clone(), beta]).as_deref(),
            Some("beta"),
            "没有正式版时取测试版，不取更新的内测版"
        );
        assert_eq!(id(vec![alpha]).as_deref(), Some("alpha"));

        // 正式版不适配这个实例时不算数，退到适配的测试版。
        let mut wrong_loader = new_release;
        wrong_loader.loaders = vec![ModLoader::Forge];
        let beta = build("beta", ReleaseChannel::Beta, "2026-06-01T00:00:00Z");
        assert_eq!(id(vec![wrong_loader, beta]).as_deref(), Some("beta"));
    }

    const REPAIR_INSTANCE: &str = "1.20.1-fabric";

    /// 在补装用的实例里写一个只带 fabric.mod.json 的 jar，`depends` 是它声明的必需前置。
    async fn put_fabric_jar(
        petalfall: &Petalfall,
        file_name: &str,
        mod_id: &str,
        depends: &[&str],
    ) {
        use std::io::Write;
        let mods_dir = petalfall.resolve_mods_dir(REPAIR_INSTANCE).await.unwrap();
        tokio::fs::create_dir_all(&mods_dir).await.unwrap();
        let depends: serde_json::Map<String, serde_json::Value> = depends
            .iter()
            .map(|id| ((*id).to_owned(), serde_json::Value::from("*")))
            .collect();
        let descriptor = serde_json::json!({
            "schemaVersion": 1, "id": mod_id, "version": "1.0.0", "depends": depends
        });
        let mut zip = zip::ZipWriter::new(std::fs::File::create(mods_dir.join(file_name)).unwrap());
        zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(descriptor.to_string().as_bytes()).unwrap();
        zip.finish().unwrap();
    }

    async fn save_repair_ledger(petalfall: &Petalfall, entries: Vec<LedgerEntry>) {
        petalfall
            .ledger_store(REPAIR_INSTANCE)
            .save(&Ledger { entries })
            .await
            .unwrap();
    }

    /// 补装计划只列要求方缺的前置：要求方自己（主项）与它已装着的另一个前置都不进 items。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn repair_plan_lists_only_the_missing_dependency_of_an_identified_mod() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/projects"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"[{"id":"rei","title":"Roughly Enough Items","description":"d","project_type":"mod","downloads":1},
                    {"id":"cloth-config","title":"Cloth Config API","description":"d","project_type":"mod","downloads":1}]"#,
            ))
            .mount(&server)
            .await;
        mount_versions(
            &server,
            "rei",
            &[modrinth_version(
                "r1",
                "rei",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                concat!(
                    r#"{"project_id":"cloth-config","dependency_type":"required"},"#,
                    r#"{"project_id":"architectury","dependency_type":"required"}"#
                ),
            )],
        )
        .await;
        mount_versions(
            &server,
            "cloth-config",
            &[modrinth_version(
                "c1",
                "cloth-config",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                "",
            )],
        )
        .await;
        mount_versions(
            &server,
            "architectury",
            &[modrinth_version(
                "a1",
                "architectury",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                "",
            )],
        )
        .await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), REPAIR_INSTANCE).await;
        let petalfall = petalfall_at(tmp.path(), server.uri());
        put_fabric_jar(
            &petalfall,
            "rei.jar",
            "roughlyenoughitems",
            &["fabricloader", "cloth-config", "architectury"],
        )
        .await;
        put_fabric_jar(&petalfall, "architectury.jar", "architectury", &[]).await;
        save_repair_ledger(
            &petalfall,
            vec![
                entry("rei.jar", "rei", "r1"),
                entry("architectury.jar", "architectury", "a1"),
            ],
        )
        .await;

        let plan = petalfall
            .plan_dependency_repair(REPAIR_INSTANCE)
            .await
            .unwrap();

        assert_eq!(
            plan.targets,
            vec![RepairTarget {
                platform: Platform::Modrinth,
                project_id: "rei".to_owned(),
                version_id: "r1".to_owned(),
                file_name: "rei.jar".to_owned(),
                title: Some("Roughly Enough Items".to_owned()),
                download_bytes: Some(1024),
            }]
        );
        let items: Vec<(&str, &str, Option<&str>)> = plan
            .items
            .iter()
            .map(|item| {
                (
                    item.version.project_id.as_str(),
                    item.version.version_id.as_str(),
                    item.required_by.as_deref(),
                )
            })
            .collect();
        assert_eq!(items, vec![("cloth-config", "c1", Some("rei"))]);
        assert_eq!(plan.items[0].title.as_deref(), Some("Cloth Config API"));
        assert!(plan.skipped.is_empty());
        assert!(plan.unresolved.is_empty());
    }

    /// 没有平台来源的要求方进 local_dependent，同一个 id 的要求方合成一条；提供方只是停用了的不进计划。
    /// 全程不联网。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn repair_plan_reports_local_dependents_without_any_request() {
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), REPAIR_INSTANCE).await;
        let petalfall = petalfall_at(tmp.path(), server.uri());
        put_fabric_jar(
            &petalfall,
            "handmade.jar",
            "handmade",
            &["cloth-config", "architectury"],
        )
        .await;
        put_fabric_jar(&petalfall, "zz-local.jar", "zzlocal", &["cloth-config"]).await;
        put_fabric_jar(&petalfall, "architectury.jar.disabled", "architectury", &[]).await;

        let plan = petalfall
            .plan_dependency_repair(REPAIR_INSTANCE)
            .await
            .unwrap();

        assert!(plan.targets.is_empty());
        assert!(plan.items.is_empty());
        assert_eq!(
            plan.unresolved,
            vec![UnresolvedRequirement {
                id: "cloth-config".to_owned(),
                required_by: vec!["handmade.jar".to_owned(), "zz-local.jar".to_owned()],
                reason: UnresolvedReason::LocalDependent,
            }]
        );
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    /// 要求方装不了的两种：当前版本在平台上已下架进 version_gone，平台版本没声明这个前置进 not_declared；
    /// 同一个 id、原因不同的不合并。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn repair_plan_reports_delisted_and_undeclared_requirers() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/version/gone"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        mount_versions(
            &server,
            "beta",
            &[modrinth_version(
                "b1",
                "beta",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                "",
            )],
        )
        .await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), REPAIR_INSTANCE).await;
        let petalfall = petalfall_at(tmp.path(), server.uri());
        put_fabric_jar(&petalfall, "a.jar", "alpha", &["cloth-config"]).await;
        put_fabric_jar(&petalfall, "b.jar", "beta", &["cloth-config"]).await;
        save_repair_ledger(
            &petalfall,
            vec![
                entry("a.jar", "alpha", "gone"),
                entry("b.jar", "beta", "b1"),
            ],
        )
        .await;

        let plan = petalfall
            .plan_dependency_repair(REPAIR_INSTANCE)
            .await
            .unwrap();

        assert!(plan.targets.is_empty());
        assert!(plan.items.is_empty());
        assert_eq!(
            plan.unresolved,
            vec![
                UnresolvedRequirement {
                    id: "cloth-config".to_owned(),
                    required_by: vec!["a.jar".to_owned()],
                    reason: UnresolvedReason::VersionGone,
                },
                UnresolvedRequirement {
                    id: "cloth-config".to_owned(),
                    required_by: vec!["b.jar".to_owned()],
                    reason: UnresolvedReason::NotDeclared,
                },
            ]
        );
    }

    /// 两个要求方缺同一个前置：两个都是补装目标，前置只列一次，记在先算的那个要求方名下。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn repair_plan_lists_a_shared_missing_dependency_once() {
        let server = MockServer::start().await;
        for project in ["alpha", "beta"] {
            mount_versions(
                &server,
                project,
                &[modrinth_version(
                    &format!("{project}-1"),
                    project,
                    "2026-01-01T00:00:00Z",
                    &["1.20.1"],
                    &["fabric"],
                    r#"{"project_id":"cloth-config","dependency_type":"required"}"#,
                )],
            )
            .await;
        }
        mount_versions(
            &server,
            "cloth-config",
            &[modrinth_version(
                "c1",
                "cloth-config",
                "2026-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
                "",
            )],
        )
        .await;

        let tmp = tempfile::tempdir().unwrap();
        put_fabric_instance(tmp.path(), REPAIR_INSTANCE).await;
        let petalfall = petalfall_at(tmp.path(), server.uri());
        put_fabric_jar(&petalfall, "a.jar", "alpha", &["cloth-config"]).await;
        put_fabric_jar(&petalfall, "b.jar", "beta", &["cloth-config"]).await;
        save_repair_ledger(
            &petalfall,
            vec![
                entry("a.jar", "alpha", "alpha-1"),
                entry("b.jar", "beta", "beta-1"),
            ],
        )
        .await;

        let plan = petalfall
            .plan_dependency_repair(REPAIR_INSTANCE)
            .await
            .unwrap();

        let targets: Vec<(&str, &str, Option<u64>)> = plan
            .targets
            .iter()
            .map(|t| {
                (
                    t.project_id.as_str(),
                    t.file_name.as_str(),
                    t.download_bytes,
                )
            })
            .collect();
        assert_eq!(
            targets,
            vec![
                ("alpha", "a.jar", Some(1024)),
                ("beta", "b.jar", Some(1024))
            ]
        );
        assert_eq!(plan.items.len(), 1);
        assert_eq!(plan.items[0].version.project_id, "cloth-config");
        assert_eq!(plan.items[0].required_by.as_deref(), Some("alpha"));
        assert!(plan.unresolved.is_empty());
    }

    /// 补装计划只把「版本没了」与「没有 CurseForge key」当成装不了，其余失败交回去冒泡。
    #[test]
    fn only_a_gone_version_and_a_missing_key_count_as_unresolvable() {
        assert_eq!(
            unresolved_reason(&CoreError::ModVersionNotFound {
                platform: "Modrinth",
                project_id: "rei".to_owned(),
                version_id: "gone".to_owned(),
            }),
            Some(UnresolvedReason::VersionGone)
        );
        assert_eq!(
            unresolved_reason(&CoreError::ModPlatform(
                petalfall_modplatform::Error::CurseForgeKeyMissing
            )),
            Some(UnresolvedReason::CurseforgeKeyMissing)
        );
        assert_eq!(
            unresolved_reason(&CoreError::ModPlatform(
                petalfall_modplatform::Error::Status {
                    status: 503,
                    url: "https://example.invalid".to_owned(),
                }
            )),
            None
        );
    }

    #[test]
    fn repair_plan_serializes_with_ipc_field_names() {
        let json = serde_json::to_value(DependencyRepairPlan {
            targets: vec![RepairTarget {
                platform: Platform::CurseForge,
                project_id: "238222".to_owned(),
                version_id: "100".to_owned(),
                file_name: "jei.jar".to_owned(),
                title: None,
                download_bytes: None,
            }],
            items: Vec::new(),
            skipped: Vec::new(),
            unresolved: vec![UnresolvedRequirement {
                id: "cloth-config".to_owned(),
                required_by: vec!["jei.jar".to_owned()],
                reason: UnresolvedReason::CurseforgeKeyMissing,
            }],
        })
        .unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "targets": [{
                    "platform": "curseforge", "project_id": "238222", "version_id": "100",
                    "file_name": "jei.jar", "title": null, "download_bytes": null
                }],
                "items": [],
                "skipped": [],
                "unresolved": [{
                    "id": "cloth-config", "required_by": ["jei.jar"],
                    "reason": "curseforge_key_missing"
                }]
            })
        );
    }
}
