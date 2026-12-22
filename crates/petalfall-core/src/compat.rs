//! 兼容性判定与实例匹配。
//!
//! 下载页的落位层要回答一个问题：「这个 Mod 该装进哪个实例」。答案由两部分组成——纯判定
//! （[`classify`]：某个版本对某组实例事实是否可用）与编排（把判定结果铺成全部已装实例的矩阵）。
//! 判定被刻意做成不带 `self` 的自由函数，边界情形（平台没给加载器、实例是原版、MC 版本对不上）
//! 才有可能被单元测试逐条钉死。
//!
//! 三态而非布尔是关键决策：平台元数据本来就不完整（CurseForge 早期文件常常既没标加载器也没标
//! MC 版本），把「不知道」压成「不兼容」会让一大批本可正常使用的 Mod 在 UI 上凭空消失。
//! 因此 [`Compatibility::Unknown`] 在界面上是软提示、仍然放行，只有确凿对不上才判
//! [`Compatibility::Mismatch`]；两者都附原因（[`CompatReason`]）——「装不了」与「拿不准」都必须
//! 同时说明「为什么」。
//!
//! 资源包、光影、数据包也走同一张矩阵，但只判 MC 版本一维（[`classify_game_version`]）：它们由游戏本体
//! （光影由 Iris / OptiFine）读取，与实例装的 Mod 加载器无关。

use std::borrow::Borrow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use petalfall_instance::{DiscoveredVersion, RESTORE_SUFFIX, discover_versions};
use petalfall_modplatform::{
    ForgeDescriptor, InstalledMod, ModLoader, ModVersionInfo, Platform, ResourceType,
    parse_loader_name,
};
use petalfall_version::identify_mc_version;
use serde::Serialize;

use crate::connector::{CONNECTOR_PROJECT, connector_supports, is_connector, native_loader};
use crate::data_format::GuardMode;
use crate::deps::project_gone;
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::instances::hide_base_versions;
use crate::modfs::{bounded_map, ledger_key, local_concurrency};
use crate::mods::scan_installed;
use crate::modversions::sort_by_published_desc;

/// 某版本对某实例的兼容判定。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Compatibility {
    /// MC 版本与加载器都对上。
    Match,
    /// 平台没给足够元数据或认不出实例版本，无法判断（不等于不兼容，UI 上作软提示放行）。
    Unknown { reason: CompatReason },
    /// 明确对不上。
    Mismatch { reason: CompatReason },
}

/// 拿不准或对不上的原因：哪一种情形加上它的参数，句子由界面按语言写（`app/src/copy/compat-reasons.ts`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CompatReason {
    /// 这个版本要 Mod 加载器，实例没装。
    NoModLoader,
    /// 这个版本只给 `needed` 这几种加载器用，实例装的是 `installed`。
    LoaderMismatch {
        needed: Vec<ModLoader>,
        installed: Vec<ModLoader>,
    },
    /// 不支持实例的 MC 版本。
    GameVersionMismatch { mc_version: String },
    /// 工程一个版本都没有。
    NoVersions,
    /// 平台没标这个版本支持的加载器。
    LoadersUnlisted,
    /// 平台没标这个版本支持的 MC 版本。
    GameVersionsUnlisted,
    /// 认不出实例基于哪个 MC 版本。
    InstanceVersionUnknown,
}

/// 落位层的四态结论：在兼容判定之上叠加「这个工程是否已经装在该实例里」。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchState {
    /// 兼容且未装。
    Compatible,
    /// 可能可行且未装（原因见 [`Compatibility::Unknown`]）。
    Maybe,
    /// 已装（启用或禁用态）。是否有可换的新版由 `best_version` 与已装版本比较得出。
    Installed,
    /// 不兼容且未装（原因见 [`Compatibility::Mismatch`]）。
    Incompatible,
}

/// 该工程已装在实例里的那份文件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstalledCopy {
    /// Mod 为启用态文件名（卷宗的 join 键；磁盘上可能多一个 `.disabled` 后缀）；资源包、光影、
    /// 数据包为盘上的文件名。
    pub file_name: String,
    /// 已装的平台版本标识。
    pub version_id: String,
    /// 已装的版本号；卷宗里没记为 `None`。
    pub version_number: Option<String>,
    /// 数据包装在哪个存档（存档目录名）；其余类型为 `None`。
    pub world: Option<String>,
}

impl InstalledCopy {
    fn of_version(version: &ModVersionInfo, world: Option<String>) -> Self {
        Self {
            file_name: version.file_name.clone(),
            version_id: version.version_id.clone(),
            version_number: Some(version.version_number.clone()),
            world,
        }
    }
}

/// 一个已装实例对某工程的匹配结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstanceMatch {
    /// 实例（已安装版本）id。
    pub version_id: String,
    /// 实例的 MC 版本号；版本 JSON 给不出任何线索时为 `None`。
    pub mc_version: Option<String>,
    /// 实例已装的加载器种类（小写名，OptiFine 这类也照实列出）。
    pub loaders: Vec<String>,
    /// 四态结论。
    pub state: MatchState,
    /// 该实例对本工程最佳版本（或调用方指定的版本）的兼容判定。
    pub compatibility: Compatibility,
    /// 该实例下最合适的版本（无可用版本时为 `None`）。
    pub best_version: Option<ModVersionInfo>,
    /// 该工程已装在此实例里时给出已装的那份（据卷宗与磁盘 join）。数据包是 `world_copies` 的第一份。
    pub installed: Option<InstalledCopy>,
    /// 只在数据包的矩阵里给出：各存档里认出的那一份，按存档文件夹名排序，哪个存档都没装时为空。数据包按存档生效，
    /// 装没装、要不要更新都要逐个存档看。其他资源类型为 `None`。
    pub world_copies: Option<Vec<InstalledCopy>>,
    /// 只在光影的矩阵里给出：实例能不能加载光影（版本带着 OptiFine，或启用着
    /// [`SHADER_LOADER_MOD_IDS`] 里的 Mod，或装着 Forge、NeoForge，mods 里启用着 OptiFine）；其他资源类型为 `None`。
    pub shader_loader: Option<bool>,
    /// 只在 Modrinth 上 Mod 的矩阵里给出：原生构建一份都用不上、实例能经 Sinytra Connector 跑这个工程的
    /// Fabric 构建时，经桥接要装的那一份（见 [`crate::connector`]）。判定（`state`、`compatibility`）仍按原生
    /// 给，开不开桥接由玩家在界面上选。
    pub bridge: Option<BridgeMatch>,
}

/// 经 Sinytra Connector 能装的 Fabric 构建。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BridgeMatch {
    /// 经桥接要装的版本：调用方指定了版本时就是它，否则是该实例下最合适的 Fabric 构建。
    pub version: ModVersionInfo,
    /// 实例里启用着 Connector：玩家已经在这个实例上用着桥接，界面不必再问。
    pub connector_installed: bool,
}

/// 能加载光影包的 Mod 的 mod_id：Iris（Fabric、Quilt，以及 NeoForge 上的官方版）、Oculus（Iris 的 Forge 移植）、
/// OptiFabric（让 Fabric 加载 OptiFine）。
pub const SHADER_LOADER_MOD_IDS: [&str; 3] = ["iris", "oculus", "optifabric"];

/// OptiFine 的 jar 里 mods.toml 写的 mod_id。
const OPTIFINE_MOD_ID: &str = "optifine";

/// mods 目录里的这个 jar 是不是 OptiFine 本身（与 Forge、NeoForge 一起安装的、手动放进去的）。按 jar 的内容认，改过文件名
/// 也认得出：1.20.1 这类新版带着 mod_id 为 `optifine` 的 mods.toml；1.12.2 这类老版没有描述文件，读 jar 里 OptiFine 自己写的版本号。
/// 打不开成 zip 的文件不是 OptiFine；读盘出错照常冒泡。
pub(crate) async fn is_optifine_jar(jar: &InstalledMod) -> Result<bool> {
    if let Some(meta) = &jar.metadata {
        return Ok(meta.mod_id == OPTIFINE_MOD_ID);
    }
    match petalfall_install::optifine::jar_version(&jar.path).await {
        Ok(found) => Ok(found.is_some()),
        Err(petalfall_install::Error::Zip { source, .. })
            if !matches!(*source, zip::result::ZipError::Io(_)) =>
        {
            Ok(false)
        }
        Err(err) => Err(err.into()),
    }
}

/// 实例里一个已装 Mod 的平台来源。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstalledSource {
    pub platform: Platform,
    pub project_id: String,
}

/// 一个实例里已装 Mod 的平台来源；读不出卷宗或 mods 目录时为那个错误。
#[derive(Debug)]
pub struct InstanceSources {
    pub version_id: String,
    pub sources: Result<Vec<InstalledSource>>,
}

/// 实例借着自己装的加载器去跑的另一家：`own` 能加载为 `borrowed` 写的 Mod，反过来不行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BorrowedLoader {
    /// 实例自己装的加载器。
    pub(crate) own: ModLoader,
    /// 借来跑的那一家。
    pub(crate) borrowed: ModLoader,
}

const QUILT_RUNS_FABRIC: BorrowedLoader = BorrowedLoader {
    own: ModLoader::Quilt,
    borrowed: ModLoader::Fabric,
};

const NEOFORGE_RUNS_FORGE: BorrowedLoader = BorrowedLoader {
    own: ModLoader::NeoForge,
    borrowed: ModLoader::Forge,
};

/// NeoForge 还能加载 Forge Mod 的唯一一代 MC 版本。NeoForge 从 Forge 47.1 分出来，1.20.1 上与同版本的 Forge
/// 二进制兼容；从 20.2 起两边分道，之后的 NeoForge 不认 Forge 的 jar。
const NEOFORGE_RUNS_FORGE_ON: &str = "1.20.1";

/// NeoForge 仍读 `mods.toml` 的各代 MC 版本，从它的第一代 1.20.1 列起。1.20.5 起只读 `neoforge.mods.toml`。
const NEOFORGE_READS_MODS_TOML_ON: [&str; 4] = ["1.20.1", "1.20.2", "1.20.3", "1.20.4"];

impl BorrowedLoader {
    /// 版本号去掉这一对加载器字样后的各段。
    ///
    /// 同一发布分加载器各传一份时，版本号只差这个字样（`1.4.0-fabric` 与 `1.4.0-quilt`、`fabric-1.4.0` 与
    /// `quilt-1.4.0`、`1.4.0` 与 `1.4.0+quilt`、`1.4.0-forge` 与 `1.4.0-neoforge`），两份都不写字样的版本号
    /// 完全相同。按分隔符切开比删子串稳：字样前的分隔符各家不一，有的工程只有一份带字样。
    ///
    /// CurseForge 的版本号取的是文件名，字样写在末尾时最后一段连着扩展名（`2.1.0-forge.jar`），不先去掉就
    /// 认不出。只去 `.jar`：会成对比较的是 Quilt 与 Fabric、1.20.1 的 NeoForge 与 Forge 的 Mod 构建，文件都是 jar。
    ///
    /// 各段相同还不够认同一发布，剩下的段里要有一段像 Mod 自己的版本号（见 [`names_mod_version`]）：有的作者不在
    /// 文件名里写 Mod 版本号（`examplemod-1.20.1-neoforge.jar`），每个发布去掉字样后都是同样几段，两个发布会被认成
    /// 一个，真更新被当成「换过去什么都没更新」挡掉。认不出 Mod 版本号时不认同一发布，按发布时间照常比：最坏是
    /// 同一发布晚传的另一份被当成一次更新，好过把真更新挡掉。
    fn release_parts(self, version: &ModVersionInfo) -> Vec<String> {
        let names = [self.own.modrinth_facet(), self.borrowed.modrinth_facet()];
        let number = version.version_number.to_ascii_lowercase();
        number
            .strip_suffix(".jar")
            .unwrap_or(&number)
            .split(['-', '+', '_'])
            .filter(|part| !names.contains(part))
            .map(str::to_owned)
            .collect()
    }

    /// 这份构建在这一对里站哪一边：只标被借那一家的、标着实例那一家的，或两边都不是。
    fn side(self, version: &ModVersionInfo) -> Option<Side> {
        if version.loaders.contains(&self.own) {
            Some(Side::Own)
        } else if version.loaders.contains(&self.borrowed) {
            Some(Side::Borrowed)
        } else {
            None
        }
    }

    /// `other` 是不是 `own_build` 这份构建在同一发布里给被借那一家传的构建。
    fn is_twin(self, other: &ModVersionInfo, own_build: &ModVersionInfo) -> bool {
        if self.side(other) != Some(Side::Borrowed) || self.side(own_build) != Some(Side::Own) {
            return false;
        }
        let parts = self.release_parts(other);
        parts == self.release_parts(own_build) && same_release(&parts, other, own_build)
    }
}

/// 一份构建在一对借用关系里的哪一边，见 [`BorrowedLoader::side`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Own,
    Borrowed,
}

/// 去掉字样后各段同为 `parts` 的两份构建 `a`、`b` 能不能认成同一发布：两份要能跑在同一个 MC 版本上，各段里
/// 还要有 Mod 自己的版本号。
///
/// 版本号不带 MC 版本的工程，同一个 Mod 版本号在不同 MC 版本上各有构建（只支持 1.21.1 的 `2.0.0-neoforge`、回移到
/// 1.20.1 的 `2.0.0-forge`）。落位矩阵拿的是不分 MC 版本的整份列表，这两份配成同一发布的话，实例能用的那份的
/// 发布时间被拉到另一份的上传时间，更新的发布反排到旧发布后面。
fn same_release(parts: &[String], a: &ModVersionInfo, b: &ModVersionInfo) -> bool {
    share_a_game_version(a, b) && names_a_release(parts, a, b)
}

/// 两份构建声明的 MC 版本有没有交集。有一份没声明时不拿这个挡：平台没给的不当成对不上，与
/// [`classify_game_version`] 把缺失归到「不知道」同一口径。
fn share_a_game_version(a: &ModVersionInfo, b: &ModVersionInfo) -> bool {
    a.game_versions.is_empty()
        || b.game_versions.is_empty()
        || a.game_versions
            .iter()
            .any(|game| b.game_versions.contains(game))
}

/// 去掉字样后各段同为 `parts` 的两份构建 `a`、`b` 的版本号认不认得出同一发布：各段里要有 Mod 自己的版本号。
fn names_a_release(parts: &[String], a: &ModVersionInfo, b: &ModVersionInfo) -> bool {
    parts.iter().any(|part| names_mod_version(part, a, b))
}

/// 版本号里的这一段像不像 Mod 自己的版本号：以数字开头（前面可带一个 `v`）、含点号，且不是两份构建声明的
/// MC 版本，也不是哪个声明的 MC 版本按点号截出的前缀（`1.20`、`1.20.x` 之于 `1.20.1`）。文件名里的 MC 版本每个
/// 发布都一样，拿它当发布的标识会把不同发布认成一个。
fn names_mod_version(part: &str, a: &ModVersionInfo, b: &ModVersionInfo) -> bool {
    let number = part.strip_prefix('v').unwrap_or(part);
    number.starts_with(|c: char| c.is_ascii_digit())
        && number.contains('.')
        && !a
            .game_versions
            .iter()
            .chain(&b.game_versions)
            .any(|game| names_game_version(number, game))
}

/// `part` 说的是不是 MC 版本 `game`，或它按点号截出的前缀（可带 `.x`）。
fn names_game_version(part: &str, game: &str) -> bool {
    let stem = part.strip_suffix(".x").unwrap_or(part);
    stem.eq_ignore_ascii_case(game)
        || game
            .match_indices('.')
            .any(|(at, _)| stem.eq_ignore_ascii_case(&game[..at]))
}

/// 实例能跑哪些加载器的 Mod。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunnableLoaders {
    /// 自己装的在前、借来的在后，下推给平台过滤版本用（OptiFine 这类不是 Mod 加载器的不在其中）。
    pub(crate) all: Vec<ModLoader>,
    /// 其中借着自己装的加载器去跑的那几家。
    pub(crate) borrowed: Vec<BorrowedLoader>,
}

/// 装着这些加载器、基于这个 MC 版本的实例能跑哪些加载器的 Mod。
///
/// 平台上大量 Mod 只标写它时针对的那一家：Quilt 能加载 Fabric Mod，大量 Fabric Mod 从不标 quilt；1.20.1 的
/// NeoForge 能加载 Forge Mod，大量 1.20.1 的 Mod 只标 forge。只认标签会判成不兼容，再退到还标着实例那一家的
/// 旧版上。判定与下推过滤共用这一处，否则落位矩阵放行的版本会被版本列表先筛掉。实例真装着被借的那一家时
/// 不算借，照它自己装的判。MC 版本认不出时不放行 Forge 的 Mod：不是 1.20.1 的 NeoForge 加载不了它们。
pub(crate) fn runnable_loaders(
    installed: &[ModLoader],
    mc_version: Option<&str>,
) -> RunnableLoaders {
    let mut borrowed = Vec::new();
    if installed.contains(&ModLoader::Quilt) && !installed.contains(&ModLoader::Fabric) {
        borrowed.push(QUILT_RUNS_FABRIC);
    }
    if installed.contains(&ModLoader::NeoForge)
        && !installed.contains(&ModLoader::Forge)
        && mc_version == Some(NEOFORGE_RUNS_FORGE_ON)
    {
        borrowed.push(NEOFORGE_RUNS_FORGE);
    }
    let all = installed
        .iter()
        .copied()
        .chain(borrowed.iter().map(|pair| pair.borrowed))
        .collect();
    RunnableLoaders { all, borrowed }
}

/// `other` 是不是 `own_build` 在同一发布里给被借那一家传的构建（Quilt 构建的 Fabric 构建、NeoForge 构建的
/// Forge 构建）。
pub(crate) fn is_borrowed_twin(other: &ModVersionInfo, own_build: &ModVersionInfo) -> bool {
    [QUILT_RUNS_FABRIC, NEOFORGE_RUNS_FORGE]
        .into_iter()
        .any(|pair| pair.is_twin(other, own_build))
}

/// 一份构建所属发布的时间，见 [`release_times`]。
struct ReleaseTime<'v> {
    /// 这个发布最早传上来的时间；构建自己与孪生都没有发布时间时为空串。
    published: &'v str,
    /// 这份是给被借那一家传的、列表里有它同一发布的自家构建。
    borrowed_twin: bool,
}

/// 列表里每份构建所属发布的时间，与 `versions` 同序，按 `pairs` 这几对借用关系配孪生。
///
/// 平台只给每份构建的发布时间，没有可比的版本号。作者先发了新版、回头给旧发布补传另一家的构建时，补传那份的
/// 时间说的不是它的发布有多新：按它比，补传的旧发布会排到更新的发布前面，更新检查把它报成更新（实为降级），
/// 挑版本时更新的发布被挤下去。所以一个发布的时间取它最早传上来的那份：构建自己与它在列表里的孪生里最早的发布
/// 时间，没有孪生的就是它自己的时间。没有发布时间的构建不参与取最早。
///
/// 孪生是一份被借构建与一份自家构建：各段相同、认得成同一发布（[`same_release`]），且两边在列表里都只有对方这一份
/// 能配。版本号跨发布不变（每个发布都叫 `1.0-forge` / `1.0-neoforge`），或作者用同一个版本号重传了修正构建时，
/// 一份构建能配上另一家的好几份，版本号认不出哪两份是同一发布；全配上的话各发布的时间都塌到最早那份上，彼此比
/// 不出先后，真更新报不出来，所以这几份都不配，按各自的上传时间比。数的只是能配的：别的 MC 版本上的同号构建配
/// 不上，不算在内，不分 MC 版本的落位矩阵与按 MC 版本筛过的更新检查才配得一样。[`BorrowedLoader::is_twin`] 只看
/// 两份构建、看不到列表里还有几份能配，所以仍只按各段与 [`same_release`] 判。
///
/// 列表可能有几百项：每份构建的各段只切一次，按各段分组后只在组内配对。
fn release_times<'v, V: Borrow<ModVersionInfo>>(
    versions: &'v [V],
    pairs: &[BorrowedLoader],
) -> Vec<ReleaseTime<'v>> {
    let mut times: Vec<ReleaseTime<'v>> = versions
        .iter()
        .map(|version| ReleaseTime {
            published: version.borrow().date_published.as_str(),
            borrowed_twin: false,
        })
        .collect();
    for pair in pairs {
        // 各段 -> (只标被借那一家的构建, 标着实例那一家的构建)，存下标。
        let mut by_parts: HashMap<Vec<String>, (Vec<usize>, Vec<usize>)> = HashMap::new();
        for (at, version) in versions.iter().enumerate() {
            let version = version.borrow();
            let Some(side) = pair.side(version) else {
                continue;
            };
            let builds = by_parts.entry(pair.release_parts(version)).or_default();
            match side {
                Side::Borrowed => builds.0.push(at),
                Side::Own => builds.1.push(at),
            }
        }
        // 先数清每份构建能配上几份另一家的构建：不止一份的不配，见上。
        let mut partners = vec![0_usize; versions.len()];
        let mut links = Vec::new();
        for (parts, (borrowed, own)) in &by_parts {
            for &b in borrowed {
                for &o in own {
                    if same_release(parts, versions[b].borrow(), versions[o].borrow()) {
                        partners[b] += 1;
                        partners[o] += 1;
                        links.push((b, o));
                    }
                }
            }
        }
        for (b, o) in links {
            if partners[b] != 1 || partners[o] != 1 {
                continue;
            }
            let (other, own_build) = (versions[b].borrow(), versions[o].borrow());
            times[b].borrowed_twin = true;
            times[b].published = earliest(times[b].published, &own_build.date_published);
            times[o].published = earliest(times[o].published, &other.date_published);
        }
    }
    times
}

/// 两个发布时间里早的那个；空串不算一个时间。
fn earliest<'v>(a: &'v str, b: &'v str) -> &'v str {
    if b.is_empty() || (!a.is_empty() && a <= b) {
        a
    } else {
        b
    }
}

/// 列表里每份构建所属发布的时间（这个发布最早传上来的时间，口径见 [`release_times`]），与 `versions` 同序。
///
/// 两对借用关系都试，与 [`is_borrowed_twin`] 同一口径：给不知道实例借了哪家的调用方（更新检查在版本列表上挑更新）
/// 用。没有孪生的构建就是它自己的发布时间。
pub(crate) fn release_dates(versions: &[ModVersionInfo]) -> Vec<&str> {
    release_times(versions, &[QUILT_RUNS_FABRIC, NEOFORGE_RUNS_FORGE])
        .into_iter()
        .map(|time| time.published)
        .collect()
}

/// 借着别家跑的实例上，按发布排好版本列表：发布的时间（这个发布最早传上来的时间，见 [`release_times`]）新的在前，
/// 同一发布里给实例那一家传的构建排在被借那一家的构建前面，其余保持传入的先后；没借的实例不动。`versions` 按
/// 发布时间倒序传入。
///
/// 补传的那份排回它的自家孪生后面，而不是把自家孪生提到补传那份的位置上：作者先发了新版、回头给旧发布补传
/// 另一家的构建时，提上来的是旧发布，更新的发布反被挤到后面。
///
/// 只在同一发布内让自家构建优先，不是带实例那一家标的一律优先：不少 Mod 后来不再标 quilt，AppleSkin 的 quilt 标停在
/// 2023 年的 2.5.0，一律优先就是把 Quilt 玩家钉在那个旧版上；1.20.1 上后来只标 forge 的 Mod 同理。
pub(crate) fn prefer_own_builds<V: Borrow<ModVersionInfo>>(
    versions: &mut [V],
    borrowed: &[BorrowedLoader],
) {
    if borrowed.is_empty() {
        return;
    }
    let times = release_times(versions, borrowed);
    let mut order: Vec<usize> = (0..versions.len()).collect();
    // 与 sort_by_published_desc 同一口径：没有时间的沉底。排序是稳定的：同一时间里除了被借那一家的孪生排到后面，
    // 先后不变。
    order.sort_by(|&a, &b| {
        let (a, b) = (&times[a], &times[b]);
        a.published
            .is_empty()
            .cmp(&b.published.is_empty())
            .then_with(|| b.published.cmp(a.published))
            .then_with(|| a.borrowed_twin.cmp(&b.borrowed_twin))
    });
    permute(versions, &order);
}

/// 按 `order` 重排：重排后第 k 位是原来的第 `order[k]` 项。逐个环交换，元素不必能克隆。
fn permute<V>(items: &mut [V], order: &[usize]) {
    let mut placed = vec![false; items.len()];
    for start in 0..items.len() {
        let mut at = start;
        while !placed[at] {
            placed[at] = true;
            let from = order[at];
            if from == start {
                break;
            }
            items.swap(at, from);
            at = from;
        }
    }
}

/// 纯函数：判定某个版本能否用于给定的实例事实。
///
/// `instance_loaders` 取实例已装的加载器名（大小写不敏感，非 Mod 加载器如 OptiFine 会被忽略）。
/// Quilt 实例同时接受 Fabric 的版本，1.20.1 的 NeoForge 实例同时接受 Forge 的版本，放行范围见
/// [`runnable_loaders`]。
/// 判定顺序按「越确凿越先判」排：先看加载器（对不上一定装不了），再看 MC 版本，最后才把
/// 元数据缺失归到 [`Compatibility::Unknown`]。
/// `instance_mc_version` 传 `None` 表示「认不出这个实例基于哪个 MC 版本」。此时只判加载器，
/// 版本维度一律归入 [`Compatibility::Unknown`]——拿一个没把握的版本号去比对，得到的
/// 「不支持 MC X」是凭空捏造的结论，比说不知道更糟。
pub fn classify(
    version: &ModVersionInfo,
    instance_mc_version: Option<&str>,
    instance_loaders: &[String],
) -> Compatibility {
    // 实例侧加载器归一后再比对：两个平台与本地探测对同一加载器的写法并不统一。认不出的名字
    // （OptiFine 这类不是 Mod 加载器的东西）不参与交集——把它算作加载器会让原版+OptiFine 的实例
    // 被误判成「装了加载器」，进而给出一条毫无帮助的「需要 Forge，该实例装的是 OptiFine」。
    let instance_kinds: Vec<ModLoader> = instance_loaders
        .iter()
        .filter_map(|name| parse_loader_name(name))
        .collect();

    if !version.loaders.is_empty() {
        if instance_kinds.is_empty() {
            return Compatibility::Mismatch {
                reason: CompatReason::NoModLoader,
            };
        }
        let runnable = runnable_loaders(&instance_kinds, instance_mc_version).all;
        let intersects = version
            .loaders
            .iter()
            .any(|needed| runnable.contains(needed));
        if !intersects {
            return Compatibility::Mismatch {
                reason: CompatReason::LoaderMismatch {
                    needed: version.loaders.clone(),
                    installed: instance_kinds,
                },
            };
        }
    }

    // 加载器这一关已经过了，剩下的 MC 版本一维与资源同一口径。版本维度对得上也不够：加载器一维
    // 平台压根没给时，同样没有资格声称匹配。
    match classify_game_version(version, instance_mc_version) {
        Compatibility::Match if version.loaders.is_empty() => Compatibility::Unknown {
            reason: CompatReason::LoadersUnlisted,
        },
        other => other,
    }
}

/// 纯函数：只按 MC 版本判定（资源包、光影、数据包；Mod 判定的版本维度也由它给出）。
///
/// 平台给这几类资源标的「加载器」是 `minecraft`、`iris` 之类的取值，并不是 Mod 加载器；按 Mod 口径判，
/// 认不出的取值成了空列表，每个资源包都会落到「平台没有标注加载器」的可能可行，CurseForge 上偶尔标了
/// Forge 的资源包文件更会在原版实例上被判成不兼容。
pub fn classify_game_version(
    version: &ModVersionInfo,
    instance_mc_version: Option<&str>,
) -> Compatibility {
    // 认不出实例的 MC 版本：版本对不对无从判断，交给用户自行决定。
    let Some(instance_mc_version) = instance_mc_version else {
        return Compatibility::Unknown {
            reason: CompatReason::InstanceVersionUnknown,
        };
    };
    // 平台没给 MC 版本：不知道就不能声称匹配。
    if version.game_versions.is_empty() {
        return Compatibility::Unknown {
            reason: CompatReason::GameVersionsUnlisted,
        };
    }
    if !version
        .game_versions
        .iter()
        .any(|v| v == instance_mc_version)
    {
        return Compatibility::Mismatch {
            reason: CompatReason::GameVersionMismatch {
                mc_version: instance_mc_version.to_owned(),
            },
        };
    }
    Compatibility::Match
}

/// 按资源类型选判定口径：只有 Mod 要看加载器。整合包与插件在 [`Petalfall::match_instances`] 入口就被拒掉。
fn judge(
    resource_type: ResourceType,
    version: &ModVersionInfo,
    instance_mc_version: Option<&str>,
    instance_loaders: &[String],
) -> Compatibility {
    match resource_type {
        ResourceType::Mod => classify(version, instance_mc_version, instance_loaders),
        _ => classify_game_version(version, instance_mc_version),
    }
}

/// 排序档位：兼容 0 > 可能可行 1 > 已安装 2 > 不兼容 3。
///
/// 落位层默认选中第一项，所以档位序即「替玩家做的那个决定」：能确定装得上的排最前，拿不准的次之，
/// 已经装了的不必再装，确凿装不上的沉底但仍然列出（玩家有权知道它为什么不在候选里）。
fn tier(state: MatchState) -> u8 {
    match state {
        MatchState::Compatible => 0,
        MatchState::Maybe => 1,
        MatchState::Installed => 2,
        MatchState::Incompatible => 3,
    }
}

/// 从版本列表里为一组实例事实挑最合适的版本，并给出该实例的整体判定。
///
/// `versions` 必须已按发布时间倒序：本函数取「第一个能用的」即认作最新可用版本，顺序错了择优就错了。
/// 一旦命中确定匹配立刻返回，不再往下翻旧版本。
///
/// 全部版本都对不上时取「最新那个版本的原因」作为该实例的说明：玩家最可能去试的就是最新版，
/// 拿一个陈年旧版的失败原因去解释当前状况只会误导。
///
/// 平台标明是别种资源的版本不算候选：同一工程下常有几种并存（数据包工程另发 Mod 版本，资源包与数据包各发一份），
/// 资源包、光影、数据包只判 MC 版本，不先分开就会挑中另一种资源的文件。
fn pick_best(
    resource_type: ResourceType,
    versions: &[ModVersionInfo],
    instance_mc_version: Option<&str>,
    instance_loaders: &[String],
) -> (Compatibility, Option<ModVersionInfo>) {
    let mut newest_unknown: Option<(&ModVersionInfo, CompatReason)> = None;
    let mut newest_reason: Option<CompatReason> = None;

    let kinds: Vec<ModLoader> = instance_loaders
        .iter()
        .filter_map(|name| parse_loader_name(name))
        .collect();
    let candidates: Vec<&ModVersionInfo> = versions
        .iter()
        .filter(|version| version.fits_kind(resource_type))
        .collect();
    let mut ordered = candidates.clone();
    prefer_own_builds(
        &mut ordered,
        &runnable_loaders(&kinds, instance_mc_version).borrowed,
    );

    for version in ordered {
        match judge(
            resource_type,
            version,
            instance_mc_version,
            instance_loaders,
        ) {
            Compatibility::Match => return (Compatibility::Match, Some(version.clone())),
            Compatibility::Unknown { reason } => {
                if newest_unknown.is_none() {
                    newest_unknown = Some((version, reason));
                }
            }
            Compatibility::Mismatch { reason } => {
                if newest_reason.is_none() {
                    newest_reason = Some(reason);
                }
            }
        }
    }

    if let Some((version, reason)) = newest_unknown {
        return (Compatibility::Unknown { reason }, Some(version.clone()));
    }
    match newest_reason {
        Some(reason) => {
            // 每个版本的原因只说它自己。工程在这个 MC 版本上一个文件都没有时，最新版的「需要某加载器」
            // 是误导：换了加载器也没得装。
            let reason = match instance_mc_version {
                Some(mc) if !covers_game_version(&candidates, mc) => {
                    CompatReason::GameVersionMismatch {
                        mc_version: mc.to_owned(),
                    }
                }
                _ => reason,
            };
            (Compatibility::Mismatch { reason }, None)
        }
        // 工程一个版本都没有：没东西可装是确凿事实，如实说明，不含糊成「无法判断」。
        None => (
            Compatibility::Mismatch {
                reason: CompatReason::NoVersions,
            },
            None,
        ),
    }
}

/// 工程是否可能有这个 MC 版本的文件。平台没标 MC 版本的算可能：不知道不等于没有。
fn covers_game_version(versions: &[&ModVersionInfo], mc: &str) -> bool {
    versions
        .iter()
        .any(|v| v.game_versions.is_empty() || v.game_versions.iter().any(|g| g == mc))
}

/// 只判调用方指定的那一个版本（落位层的版本下拉选了具体版本时）。
fn judge_pinned(
    resource_type: ResourceType,
    version: &ModVersionInfo,
    instance_mc_version: Option<&str>,
    instance_loaders: &[String],
) -> (Compatibility, Option<ModVersionInfo>) {
    let compatibility = judge(
        resource_type,
        version,
        instance_mc_version,
        instance_loaders,
    );
    let best = match compatibility {
        Compatibility::Mismatch { .. } => None,
        _ => Some(version.clone()),
    };
    (compatibility, best)
}

/// 实例能经 Connector 桥接时，它的原生加载器（Forge 或 NeoForge）与 MC 版本；不能时为 `None`。
///
/// 装着 OptiFine 的实例不桥接：Connector 官方说明与 OptiFine 不兼容。认不出 MC 版本时也不桥接：要拿 MC 版本去对
/// Connector 的发布与 Fabric 构建。
fn bridge_target<'m>(
    instance_loaders: &[String],
    mc_version: Option<&'m str>,
) -> Option<(ModLoader, &'m str)> {
    if instance_loaders.iter().any(|name| name == "optifine") {
        return None;
    }
    let kinds: Vec<ModLoader> = instance_loaders
        .iter()
        .filter_map(|name| parse_loader_name(name))
        .collect();
    Some((native_loader(&kinds)?, mc_version?))
}

/// 纯函数：实例经 Connector 能装的 Fabric 构建；不该桥接时为 `None`。
///
/// 桥接只是兜底：`known`（工程的整份版本列表）里有一份原生判定不是 Mismatch 的版本，就是原生构建用得上，不桥接，
/// 调用方指定了 Fabric 构建也一样。Connector 没有这个 MC 版本与加载器的发布时同样不桥接。候选取 `versions`
/// （未指定版本时是整份列表，按发布时间倒序；指定了就是那一个）里标着 Fabric 的，按 Fabric 判：先取第一个确定
/// 匹配的，没有再取第一个拿不准的，与 [`pick_best`] 同一口径。
fn bridge_candidate(
    versions: &[ModVersionInfo],
    known: &[ModVersionInfo],
    mc_version: Option<&str>,
    instance_loaders: &[String],
    connector: &[ModVersionInfo],
) -> Option<ModVersionInfo> {
    let (native, mc) = bridge_target(instance_loaders, mc_version)?;
    if !connector_supports(connector, mc, native) {
        return None;
    }
    let runs_natively = known.iter().any(|version| {
        !matches!(
            classify(version, Some(mc), instance_loaders),
            Compatibility::Mismatch { .. }
        )
    });
    if runs_natively {
        return None;
    }
    let fabric = ["fabric".to_owned()];
    let mut newest_unknown = None;
    for version in versions
        .iter()
        .filter(|version| version.loaders.contains(&ModLoader::Fabric))
    {
        match classify(version, Some(mc), &fabric) {
            Compatibility::Match => return Some(version.clone()),
            Compatibility::Unknown { .. } if newest_unknown.is_none() => {
                newest_unknown = Some(version);
            }
            _ => {}
        }
    }
    newest_unknown.cloned()
}

/// 实例基于哪个 MC 版本；认不出返回 `None`。
///
/// 走 petalfall-version 的完整识别链（inheritsFrom -> clientVersion -> 严格 id -> --fml.mcVersion
/// -> 库坐标 -> id 内嵌子串），与更新检查、依赖计划同一口径。
///
/// 只看 `inheritsFrom`、取不到就回落实例 id 的代价很实际：有些启动器会把加载器 JSON 与原版
/// JSON 合并成一份自包含文件，没有 `inheritsFrom`，于是实例名（`1.20.1-Forge_47.4.20(方块日志)`）
/// 被当成 MC 版本号拿去和 Mod 的 game_versions 求交，永远交不上——整个落位矩阵全判「不兼容」。
pub(crate) fn instance_mc_version(version: &DiscoveredVersion) -> Option<String> {
    identify_mc_version(&version.json)
        .value
        .filter(|v| !v.is_empty())
}

/// 实例已装加载器的小写技术名。OptiFine / LiteLoader 这类也照实列出，由 [`classify`] 自行取舍——
/// 这里的职责是陈述实例事实，不是替判定做筛选。
pub(crate) fn instance_loaders(version: &DiscoveredVersion) -> Vec<String> {
    version
        .loaders
        .iter()
        .map(|loader| loader.kind.as_str().to_ascii_lowercase())
        .collect()
}

/// 实例能跑哪些加载器的 Mod：`all` 下推给平台过滤版本用（认不出的名字，即 OptiFine 这类非 Mod 加载器，
/// 已剔除），`borrowed` 给同一发布里挑哪份构建用。MC 版本与 [`classify`] 同一口径取自 [`instance_mc_version`]。
pub(crate) fn instance_mod_loaders(version: &DiscoveredVersion) -> RunnableLoaders {
    let installed: Vec<ModLoader> = version
        .loaders
        .iter()
        .filter_map(|info| parse_loader_name(info.kind.as_str()))
        .collect();
    runnable_loaders(&installed, instance_mc_version(version).as_deref())
}

/// 装着这些加载器、基于这个 MC 版本的实例读 jar 里的哪一份 Forge 系描述文件。
pub(crate) fn forge_descriptor(loaders: &[String], mc_version: Option<&str>) -> ForgeDescriptor {
    let installed = |kind| {
        loaders
            .iter()
            .any(|name| parse_loader_name(name) == Some(kind))
    };
    let neoforge_reads_mods_toml =
        mc_version.is_some_and(|mc| NEOFORGE_READS_MODS_TOML_ON.contains(&mc));
    if installed(ModLoader::Forge) || installed(ModLoader::NeoForge) && neoforge_reads_mods_toml {
        ForgeDescriptor::ModsToml
    } else {
        ForgeDescriptor::NeoForgeModsToml
    }
}

/// [`forge_descriptor`] 对一个已装版本的结论。
pub(crate) fn instance_forge_descriptor(version: &DiscoveredVersion) -> ForgeDescriptor {
    forge_descriptor(
        &instance_loaders(version),
        instance_mc_version(version).as_deref(),
    )
}

/// 按 MC 版本补拉 CurseForge 文件页时同时在途的请求数：实例用到的 MC 版本可能有十来种，
/// 一起发会撞上平台限流，逐个发又让玩家多等好几个网络来回。
const CURSEFORGE_PAGE_FETCHES: usize = 4;

impl Petalfall {
    /// 为某工程算出全部已装实例的匹配矩阵，按「兼容 > 可能可行 > 已安装 > 不兼容」排序，
    /// 同档内按实例 id 字典序，保证顺序稳定（UI 默认选中第一项）。
    ///
    /// `mod_version_id` 给出时整个矩阵只按这一个版本判定（落位层的版本下拉选了具体版本）；
    /// 为 `None` 时每个实例各自挑最合适的版本。
    ///
    /// `resource_type` 决定判定口径：Mod 看加载器与 MC 版本，资源包、光影、数据包、地图只看 MC 版本。
    /// 整合包与插件不装进已有实例，传入即报 [`CoreError::InvalidResourceTarget`]。
    ///
    /// 工程版本列表整场只拉一次（CurseForge 的列表截断时另按 MC 版本补拉，见 `match_candidates`），之后每个实例都在本地
    /// 判定；逐实例的「装没装」要读卷宗与扫 mods 目录，
    /// 有界并发执行。逐实例发请求会让装了十来个实例的玩家在点开安装弹层时等上十几个网络来回，还会
    /// 撞上平台限流把后半截请求打成失败。
    ///
    /// 判 Mod 装没装要扫 mods 目录，会把 jar 元数据缓存写进各实例的工作目录，所以先以「使用」方式核对
    /// 游戏目录的数据格式记号，再扫版本、发请求。
    pub async fn match_instances(
        &self,
        platform: Platform,
        project_id: &str,
        resource_type: ResourceType,
        mod_version_id: Option<&str>,
    ) -> Result<Vec<InstanceMatch>> {
        self.guard_game_dir(GuardMode::Use).await?;
        if matches!(resource_type, ResourceType::Modpack | ResourceType::Plugin) {
            return Err(CoreError::InvalidResourceTarget(format!(
                "{resource_type:?} 不安装到已有实例，没有落位矩阵"
            )));
        }
        // 先扫本地：一个实例都没有时连网络都不必打。矩阵本来就要覆盖全部实例，这里的全量扫描是
        // 必需而不是浪费。
        let mut scan = discover_versions(self.game_dir()).await?;
        hide_base_versions(self.game_dir(), &mut scan).await;
        if scan.versions.is_empty() {
            return Ok(Vec::new());
        }
        let mc_versions: BTreeSet<String> = scan
            .versions
            .iter()
            .filter_map(instance_mc_version)
            .collect();

        let (versions, pinned) = match mod_version_id {
            Some(id) => (
                vec![self.get_mod_version(platform, project_id, id).await?],
                true,
            ),
            None => (
                self.match_candidates(platform, project_id, &mc_versions)
                    .await?,
                false,
            ),
        };
        let versions = Arc::new(versions);
        // 有实例可能经 Connector 跑 Fabric 构建时才去取 Connector 的版本列表：哪些 MC 版本与加载器能桥接按它判。
        let bridging = resource_type == ResourceType::Mod
            && platform == Platform::Modrinth
            && scan.versions.iter().any(|discovered| {
                bridge_target(
                    &instance_loaders(discovered),
                    instance_mc_version(discovered).as_deref(),
                )
                .is_some()
            });
        let connector = Arc::new(if bridging {
            match self
                .mod_version_list(Platform::Modrinth, CONNECTOR_PROJECT, &[], &[])
                .await
            {
                Ok(listing) => listing.versions,
                // 平台说 Connector 没有了，就是没有能桥接的发布；断网、限流这类「查不到」照常冒泡。
                Err(err) if project_gone(&err) => Vec::new(),
                Err(err) => return Err(err),
            }
        } else {
            Vec::new()
        });
        // 资源包、光影、数据包没有卷宗，只能拿盘上的文件去对平台的版本文件，认出装的是哪个版本。
        // 指定了版本时也要整份列表：盘上装的若是别的版本，前端要据此判「可更新」而不是「未安装」。
        // 桥接同样要整份列表：指定的 Fabric 构建只在工程没有能用的原生构建时才经桥接装。
        // 版本下拉刚拉过这份列表，这里多半命中版本列表缓存。
        let known = if pinned && (resource_type != ResourceType::Mod || bridging) {
            Arc::new(
                self.match_candidates(platform, project_id, &mc_versions)
                    .await?,
            )
        } else {
            versions.clone()
        };
        // 平台标明是别种资源的版本，与挑版本同一口径排除：不拿来认盘上的文件，也不算作能用的原生构建。
        let known: Arc<Vec<ModVersionInfo>> = Arc::new(
            known
                .iter()
                .filter(|version| version.fits_kind(resource_type))
                .cloned()
                .collect(),
        );
        let petalfall = self.clone();
        let project = project_id.to_owned();

        let mut matches = bounded_map(scan.versions, local_concurrency(), move |discovered| {
            let petalfall = petalfall.clone();
            let versions = versions.clone();
            let known = known.clone();
            let connector = connector.clone();
            let project = project.clone();
            async move {
                let mc_version = instance_mc_version(&discovered);
                let loaders = instance_loaders(&discovered);
                let (compatibility, best_version) = if pinned {
                    judge_pinned(resource_type, &versions[0], mc_version.as_deref(), &loaders)
                } else {
                    pick_best(resource_type, &versions, mc_version.as_deref(), &loaders)
                };
                let bridge_version = match compatibility {
                    Compatibility::Mismatch { .. } if bridging => bridge_candidate(
                        &versions,
                        &known,
                        mc_version.as_deref(),
                        &loaders,
                        &connector,
                    ),
                    _ => None,
                };
                let bridge = match bridge_version {
                    Some(version) => Some(BridgeMatch {
                        version,
                        connector_installed: petalfall.has_connector_enabled(&discovered).await?,
                    }),
                    None => None,
                };
                let id = discovered.id.clone();
                let shader_loader = if resource_type == ResourceType::Shader {
                    Some(petalfall.has_shader_loader(&discovered, &loaders).await?)
                } else {
                    None
                };
                let (installed, world_copies) = petalfall
                    .installed_copy_of(discovered, platform, &project, resource_type, &known)
                    .await?;
                let state = match (&installed, &compatibility) {
                    (Some(_), _) => MatchState::Installed,
                    (None, Compatibility::Match) => MatchState::Compatible,
                    (None, Compatibility::Unknown { .. }) => MatchState::Maybe,
                    (None, Compatibility::Mismatch { .. }) => MatchState::Incompatible,
                };
                Ok(InstanceMatch {
                    version_id: id,
                    mc_version,
                    loaders,
                    state,
                    compatibility,
                    best_version,
                    installed,
                    world_copies,
                    shader_loader,
                    bridge,
                })
            }
        })
        .await?;

        matches.sort_by(|a, b| {
            tier(a.state)
                .cmp(&tier(b.state))
                .then_with(|| a.version_id.cmp(&b.version_id))
        });
        Ok(matches)
    }

    /// 换掉实例 `version_id` 里的旧资源包、光影、数据包之前要知道的：工程的版本列表，与共用工作目录 `working_dir` 的别的
    /// 实例。
    pub(crate) async fn pack_surroundings(
        &self,
        platform: Platform,
        project_id: &str,
        version_id: &str,
        working_dir: &Path,
    ) -> Result<PackSurroundings> {
        let mut scan = discover_versions(self.game_dir()).await?;
        hide_base_versions(self.game_dir(), &mut scan).await;
        let mut mc_versions = BTreeSet::new();
        let mut sharing = BTreeSet::new();
        for discovered in &scan.versions {
            let Some(mc_version) = instance_mc_version(discovered) else {
                continue;
            };
            if !discovered.id.eq_ignore_ascii_case(version_id)
                && self.instance_dirs(discovered).await?.working_dir == working_dir
            {
                sharing.insert(mc_version.clone());
            }
            mc_versions.insert(mc_version);
        }
        Ok(PackSurroundings {
            versions: self
                .match_candidates(platform, project_id, &mc_versions)
                .await?,
            sharing,
        })
    }

    /// 实例下某工程最合适的版本，与不指定版本时落位矩阵对这个实例的结论同一口径。第一项是挑选时用的版本列表，发布时间
    /// 倒序。
    pub(crate) async fn best_for_instance(
        &self,
        discovered: &DiscoveredVersion,
        platform: Platform,
        project_id: &str,
        resource_type: ResourceType,
    ) -> Result<(Vec<ModVersionInfo>, Compatibility, Option<ModVersionInfo>)> {
        let mc_version = instance_mc_version(discovered);
        let versions = self
            .match_candidates(platform, project_id, &mc_version.iter().cloned().collect())
            .await?;
        let (compatibility, best) = pick_best(
            resource_type,
            &versions,
            mc_version.as_deref(),
            &instance_loaders(discovered),
        );
        Ok((versions, compatibility, best))
    }

    /// 落位矩阵的候选版本，发布时间倒序。
    ///
    /// CurseForge 的文件列表按页给，不带过滤的列表最多翻到页数上限：文件多的工程（上千个文件）翻到
    /// 上限也没完，老 MC 版本的文件全在页外，那些实例会被误判为不兼容，装着的旧版资源包也认不出。所以
    /// 列表截断时另外按实例用到的每个 MC 版本各拉一份（平台按 gameVersion 过滤，结果同样进版本列表
    /// 缓存），按版本 id 去重合并；请求数随 MC 版本的种数而不是实例数增长。列表没截断时它已是全量，
    /// 不再补拉。Modrinth 的版本列表不分页，一次即全量。
    async fn match_candidates(
        &self,
        platform: Platform,
        project_id: &str,
        mc_versions: &BTreeSet<String>,
    ) -> Result<Vec<ModVersionInfo>> {
        let listing = self
            .mod_version_list(platform, project_id, &[], &[])
            .await?;
        let mut versions = listing.versions;
        if listing.truncated && !mc_versions.is_empty() {
            let petalfall = self.clone();
            let project = project_id.to_owned();
            let pages = bounded_map(
                mc_versions.iter().cloned().collect(),
                CURSEFORGE_PAGE_FETCHES,
                move |mc| {
                    let petalfall = petalfall.clone();
                    let project = project.clone();
                    async move {
                        petalfall
                            .list_mod_versions(platform, &project, &[mc], &[])
                            .await
                    }
                },
            )
            .await?;
            let mut seen: HashSet<String> = versions.iter().map(|v| v.version_id.clone()).collect();
            for version in pages.into_iter().flatten() {
                if seen.insert(version.version_id.clone()) {
                    versions.push(version);
                }
            }
        }
        // 择优依赖倒序，就地保证一次，不把本函数的正确性押在上游的排序承诺上。
        sort_by_published_desc(&mut versions);
        Ok(versions)
    }

    /// 实例里是否启用着 Connector：按 mod_id 认，从哪个平台装的、手动放进来的都算。
    async fn has_connector_enabled(&self, discovered: &DiscoveredVersion) -> Result<bool> {
        let dirs = self.instance_dirs(discovered).await?;
        Ok(scan_installed(&dirs)
            .await?
            .iter()
            .any(|installed| installed.enabled && is_connector(installed)))
    }

    /// 实例能不能加载光影：版本 JSON 带着 OptiFine，或 mods 目录里启用着能加载光影的 Mod。按 mod_id 认、不按平台
    /// 项目认，从 CurseForge 装的、手动放进来的、整合包自带的都算；Forge 上装的是 Oculus 而不是 Iris。
    ///
    /// Forge 与 NeoForge 实例的 mods 里还可能放着 OptiFine 本身（一起安装的、手动放进去的），加载器会加载它。1.20.1 这类
    /// 新版的 jar 带着 mod_id 为 `optifine` 的 mods.toml；1.12.2 这类老版没有描述文件，只能读 jar 里 OptiFine 自己写的
    /// 版本号认。Fabric 实例读同一个 jar 也会读出这个 mod_id，但 Fabric 不加载它，所以它不进 [`SHADER_LOADER_MOD_IDS`]，
    /// 只在 Forge 与 NeoForge 上算。
    async fn has_shader_loader(
        &self,
        discovered: &DiscoveredVersion,
        loaders: &[String],
    ) -> Result<bool> {
        if loaders.iter().any(|loader| loader == "optifine") {
            return Ok(true);
        }
        let dirs = self.instance_dirs(discovered).await?;
        let installed = scan_installed(&dirs).await?;
        if installed.iter().any(|installed| {
            installed.enabled
                && installed
                    .metadata
                    .as_ref()
                    .is_some_and(|meta| SHADER_LOADER_MOD_IDS.contains(&meta.mod_id.as_str()))
        }) {
            return Ok(true);
        }
        if !loaders
            .iter()
            .any(|loader| loader == "forge" || loader == "neoforge")
        {
            return Ok(false);
        }
        for jar in installed.iter().filter(|installed| installed.enabled) {
            if is_optifine_jar(jar).await? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// 该工程是否已装在这个实例里，按资源类型去游戏读取它的位置找：Mod 在卷宗与 mods 目录，
    /// 资源包在 `resourcepacks/`，光影在 `shaderpacks/`，数据包在各个存档的 `datapacks/`。
    /// `known` 是该工程的版本列表（发布时间倒序），资源包这类没有卷宗的靠它认出盘上的文件。
    /// 两项依次是 [`InstanceMatch::installed`] 与 [`InstanceMatch::world_copies`]。
    async fn installed_copy_of(
        &self,
        discovered: DiscoveredVersion,
        platform: Platform,
        project_id: &str,
        resource_type: ResourceType,
        known: &[ModVersionInfo],
    ) -> Result<(Option<InstalledCopy>, Option<Vec<InstalledCopy>>)> {
        let sub = match resource_type {
            ResourceType::Mod => {
                let installed = self
                    .installed_mod_of(discovered, platform, project_id)
                    .await?;
                return Ok((installed, None));
            }
            ResourceType::ResourcePack => "resourcepacks",
            ResourceType::Shader => "shaderpacks",
            ResourceType::DataPack => {
                let working = self.instance_dirs(&discovered).await?.working_dir;
                let copies = find_data_packs(&working.join("saves"), known).await?;
                return Ok((copies.first().cloned(), Some(copies)));
            }
            // 地图导入后就是普通存档，文件夹名与内容都会变，存档里也不记来自哪个工程，认不出装没装。
            ResourceType::World => return Ok((None, None)),
            ResourceType::Modpack | ResourceType::Plugin => {
                return Err(CoreError::InvalidResourceTarget(format!(
                    "{resource_type:?} 不安装到已有实例，没有已安装的文件"
                )));
            }
        };
        let working = self.instance_dirs(&discovered).await?.working_dir;
        let installed = find_pack_in(&working.join(sub), known)
            .await?
            .map(|version| InstalledCopy::of_version(version, None));
        Ok((installed, None))
    }

    /// Mod 是否已装在这个实例里：卷宗给身份，磁盘给存在性，两者都成立才算装了。
    ///
    /// 卷宗有而磁盘没有一律当没装——玩家手动删 jar 是完全合法的操作，拿一条陈旧记录告诉他「已安装」
    /// 会让他找不到那个根本不存在的文件。卷宗里一条都对不上时直接短路，不去扫盘。
    async fn installed_mod_of(
        &self,
        discovered: DiscoveredVersion,
        platform: Platform,
        project_id: &str,
    ) -> Result<Option<InstalledCopy>> {
        let ledger = self.ledger_store(&discovered.id).load().await?;
        // project_id 的命名空间是按平台分的（Modrinth 是字符串 id，CurseForge 是数字 modId），
        // 只比 project_id 会让两个平台的 id 有机会撞车，故平台也一起比。
        let candidates: Vec<InstalledCopy> = ledger
            .entries
            .iter()
            .filter(|entry| entry.platform == platform && entry.project_id == project_id)
            .map(|entry| InstalledCopy {
                file_name: entry.file_name.clone(),
                version_id: entry.version_id.clone(),
                version_number: entry.version_number.clone(),
                world: None,
            })
            .collect();
        if candidates.is_empty() {
            return Ok(None);
        }

        let on_disk = scan_installed(&self.instance_dirs(&discovered).await?).await?;
        let present: HashSet<&str> = on_disk
            .iter()
            .map(|installed| ledger_key(&installed.file_name))
            .collect();
        Ok(candidates
            .into_iter()
            .find(|copy| present.contains(copy.file_name.as_str())))
    }

    /// 全部实例各装了哪些平台工程的 Mod（卷宗与 mods 目录 join，禁用态也算），按实例 id 排序。
    ///
    /// 发现页的结果卡要标「已装入 n 个实例」：逐实例调 `list_mods` 是 N 次调用，每次还要打开全部 jar
    /// 读元数据；这里只读卷宗和 mods 目录的文件名，一次给齐，不联网。某个实例读不出卷宗或目录时只让
    /// 它那一项带上错误，其余实例照常给出，一个坏实例不该让整页的标记都没有。
    pub async fn installed_mod_sources(&self) -> Result<Vec<InstanceSources>> {
        let scan = discover_versions(self.game_dir()).await?;
        let petalfall = self.clone();
        let mut all = bounded_map(scan.versions, local_concurrency(), move |discovered| {
            let petalfall = petalfall.clone();
            async move {
                let version_id = discovered.id.clone();
                let sources = petalfall.mod_sources_of(discovered).await;
                Ok(InstanceSources {
                    version_id,
                    sources,
                })
            }
        })
        .await?;
        all.sort_by(|a, b| a.version_id.cmp(&b.version_id));
        Ok(all)
    }

    async fn mod_sources_of(&self, discovered: DiscoveredVersion) -> Result<Vec<InstalledSource>> {
        let ledger = self.ledger_store(&discovered.id).load().await?;
        if ledger.entries.is_empty() {
            return Ok(Vec::new());
        }
        let dirs = self.instance_dirs(&discovered).await?;
        let on_disk = mod_file_keys(&dirs.mods_dir).await?;
        let mut sources: Vec<InstalledSource> = Vec::new();
        for entry in &ledger.entries {
            let duplicate = sources
                .iter()
                .any(|s| s.platform == entry.platform && s.project_id == entry.project_id);
            if !duplicate && on_disk.contains(entry.file_name.as_str()) {
                sources.push(InstalledSource {
                    platform: entry.platform,
                    project_id: entry.project_id.clone(),
                });
            }
        }
        Ok(sources)
    }
}

/// mods 目录里各文件的卷宗键（启用态文件名）。只读目录项、不打开 jar；目录不存在即为空。
async fn mod_file_keys(mods_dir: &Path) -> Result<HashSet<String>> {
    let io = |source| -> CoreError {
        petalfall_base::Error::Io {
            path: mods_dir.to_owned(),
            source,
        }
        .into()
    };
    let mut entries = match tokio::fs::read_dir(mods_dir).await {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(HashSet::new()),
        Err(source) => return Err(io(source)),
    };
    let mut keys = HashSet::new();
    while let Some(entry) = entries.next_entry().await.map_err(io)? {
        if !entry.file_type().await.map_err(io)?.is_file() {
            continue;
        }
        // 卷宗里的文件名都是 UTF-8，转不过来的一定对不上。
        if let Ok(name) = entry.file_name().into_string() {
            keys.insert(ledger_key(&name).to_owned());
        }
    }
    Ok(keys)
}

/// 在一个资源目录里认出该工程的哪个版本装着；目录不存在即没装。
///
/// 没有卷宗，只能拿平台给的文件名比对：同名且大小对得上才算（同名的别家文件、解压开的同名目录都不是它）。
/// 几个版本共用同一个文件名与大小时再算 sha1 分辨，都对不上就不认。玩家改过名的文件认不出来，按没装处理。
/// 几个版本同时在目录里的，认 `known` 里排在最前（发布最新）的那个：目录项的先后随文件系统而变，拿它决定会把
/// 装着最新版的实例报成旧版。
async fn find_pack_in<'v>(
    dir: &Path,
    known: &'v [ModVersionInfo],
) -> Result<Option<&'v ModVersionInfo>> {
    Ok(recognize_packs(dir, known).await?.into_iter().next())
}

/// 见 [`Petalfall::pack_surroundings`]。
pub(crate) struct PackSurroundings {
    /// 认盘上的文件是哪个版本用的版本列表，发布时间倒序；与落位矩阵取的是同一份，多半命中版本列表缓存。
    pub versions: Vec<ModVersionInfo>,
    /// 共用工作目录的别的实例的 MC 版本；认不出的不列。
    pub sharing: BTreeSet<String>,
}

impl PackSurroundings {
    /// 共用目录的别的实例还要用 `old`：它支持那个实例的 MC 版本，而要装的 `new_version_id` 不支持（不在列表里时当作不
    /// 支持）。原版实例默认共用一个目录，不少工程按 MC 版本分文件，这时几份并排放着各用各的，不是旧版本。
    pub fn needed_elsewhere(&self, old: &ModVersionInfo, new_version_id: &str) -> bool {
        let new = self
            .versions
            .iter()
            .find(|version| version.version_id == new_version_id);
        let supports = |version: &ModVersionInfo, mc_version: &str| {
            classify_game_version(version, Some(mc_version)) == Compatibility::Match
        };
        self.sharing.iter().any(|mc_version| {
            supports(old, mc_version) && !new.is_some_and(|new| supports(new, mc_version))
        })
    }
}

/// 一个资源目录里认得出的该工程的全部版本，按 `known` 的先后；认法见 [`find_pack_in`]。盘上的文件名就是版本的
/// `file_name`。更新时换掉哪个旧文件也靠它认。
pub(crate) async fn recognize_packs<'v>(
    dir: &Path,
    known: &'v [ModVersionInfo],
) -> Result<Vec<&'v ModVersionInfo>> {
    let io = |source| -> CoreError {
        petalfall_base::Error::Io {
            path: dir.to_owned(),
            source,
        }
        .into()
    };
    let mut entries = match tokio::fs::read_dir(dir).await {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(io(source)),
    };
    let mut recognized = Vec::new();
    while let Some(entry) = entries.next_entry().await.map_err(io)? {
        let name = entry.file_name();
        // 平台给的文件名都是 UTF-8，转不过来的一定不是它。
        let Some(name) = name.to_str() else { continue };
        let named: Vec<usize> = (0..known.len())
            .filter(|&i| known[i].file_name == name)
            .collect();
        if named.is_empty() {
            continue;
        }
        let meta = entry.metadata().await.map_err(io)?;
        if !meta.is_file() {
            continue;
        }
        let sized: Vec<usize> = named
            .into_iter()
            .filter(|&i| known[i].file_size.is_none_or(|size| size == meta.len()))
            .collect();
        let hit = match sized.as_slice() {
            [] => None,
            [only] => Some(*only),
            several => {
                let actual = petalfall_base::fs::sha1_hex(entry.path()).await?;
                several.iter().copied().find(|&i| {
                    known[i]
                        .sha1
                        .as_deref()
                        .is_some_and(|sha1| sha1.eq_ignore_ascii_case(&actual))
                })
            }
        };
        recognized.extend(hit);
    }
    recognized.sort_unstable();
    Ok(recognized.into_iter().map(|i| &known[i]).collect())
}

/// 数据包按存档生效：逐个存档认 `datapacks/` 里装着哪个版本，每个装着的存档一份，按存档目录名排序，同一份盘面每次给出
/// 同一个答案。恢复备份、导入存档时解出的暂存目录（以 [`RESTORE_SUFFIX`] 结尾）不是存档，与存档列表同一口径跳过：
/// 安装面板只能往存档列表里的存档装，认出这里的一份会让实例判成已装、却说不出装在哪个存档。
async fn find_data_packs(saves: &Path, known: &[ModVersionInfo]) -> Result<Vec<InstalledCopy>> {
    let io = |source| -> CoreError {
        petalfall_base::Error::Io {
            path: saves.to_owned(),
            source,
        }
        .into()
    };
    let mut entries = match tokio::fs::read_dir(saves).await {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(io(source)),
    };
    let mut worlds = Vec::new();
    while let Some(entry) = entries.next_entry().await.map_err(io)? {
        // 结果要把存档名交给前端，装数据包也要传存档名：转不成 UTF-8 的存档名两头都用不了。
        let Ok(world) = entry.file_name().into_string() else {
            continue;
        };
        if world.ends_with(RESTORE_SUFFIX) {
            continue;
        }
        if entry.metadata().await.map_err(io)?.is_dir() {
            worlds.push(world);
        }
    }
    worlds.sort();
    let mut copies = Vec::new();
    for world in worlds {
        let datapacks = saves.join(&world).join("datapacks");
        if let Some(version) = find_pack_in(&datapacks, known).await? {
            copies.push(InstalledCopy::of_version(version, Some(world)));
        }
    }
    Ok(copies)
}

#[cfg(test)]
mod tests;
