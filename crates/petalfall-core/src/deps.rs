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
mod tests;
