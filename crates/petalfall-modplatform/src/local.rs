//! 本地已装模组管理：扫描 `mods/` 目录、读取 jar 内元数据、启用/禁用切换。
//!
//! 支持四种元数据格式：Fabric 的 `fabric.mod.json`（jar 根）、Quilt 的 `quilt.mod.json`（jar 根）、
//! Forge 的 `META-INF/mods.toml`、NeoForge 的 `META-INF/neoforge.mods.toml`。启禁状态以文件名
//! `.disabled` 后缀表达（[`DISABLED_SUFFIX`] 是这条约定的唯一出处，上层一律引用它）。jar 即 zip，
//! 读取走 spawn_blocking 避免阻塞异步 worker。
//!
//! 除主 Mod 外还读出 jar 额外提供的 id 与内嵌的 Mod（Fabric/Quilt 的 `jars`、Forge/NeoForge 的
//! Jar-in-Jar），依赖体检要靠它们判断前置是不是已经由别的 jar 带上了。外层没有描述文件、Mod 本体
//! 全在内嵌 jar 里的 Forge/NeoForge jar（Kotlin for Forge、Sinytra Connector 这类）以第一个内嵌 Mod
//! 作为自己的元数据。

use std::collections::{BTreeMap, HashSet};
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::model::ModLoader;

/// 元数据来源格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetadataFormat {
    /// Fabric 的 `fabric.mod.json`。
    Fabric,
    /// Quilt 的 `quilt.mod.json`。
    QuiltModJson,
    /// Forge 的 `META-INF/mods.toml`。
    ForgeToml,
    /// NeoForge 的 `META-INF/neoforge.mods.toml`。
    NeoForgeToml,
}

/// Forge 与 NeoForge 的加载器读哪一份描述文件。一个 jar 可以两份都带，两份写的依赖不一定相同，要看实例的加载器
/// 读的那一份；那一份没有或读不出时看另一份。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForgeDescriptor {
    /// `META-INF/mods.toml`：Forge，以及 1.20.4 及更早的 NeoForge。
    ModsToml,
    /// `META-INF/neoforge.mods.toml`：1.20.5 起的 NeoForge。实例装的不是这两家时也先看它。
    #[default]
    NeoForgeModsToml,
}

impl ForgeDescriptor {
    /// 先看自己，再看另一份。
    fn in_order(self) -> [Self; 2] {
        match self {
            Self::ModsToml => [self, Self::NeoForgeModsToml],
            Self::NeoForgeModsToml => [self, Self::ModsToml],
        }
    }

    /// 在 jar 里的条目名。
    fn entry_name(self) -> &'static str {
        match self {
            Self::ModsToml => FORGE_DESCRIPTOR,
            Self::NeoForgeModsToml => NEOFORGE_DESCRIPTOR,
        }
    }

    fn loader_and_format(self) -> (ModLoader, MetadataFormat) {
        match self {
            Self::ModsToml => (ModLoader::Forge, MetadataFormat::ForgeToml),
            Self::NeoForgeModsToml => (ModLoader::NeoForge, MetadataFormat::NeoForgeToml),
        }
    }
}

/// 从 jar 解析出的模组元数据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModMetadata {
    /// 模组 id。
    pub mod_id: String,
    /// 展示名。
    pub name: Option<String>,
    /// 版本号。Forge/NeoForge 写成 `${file.jarVersion}` 占位符时换成同一 jar 的 MANIFEST 里的
    /// `Implementation-Version`，读不到才原样保留。
    pub version: Option<String>,
    /// 描述。
    pub description: Option<String>,
    /// 作者列表。
    pub authors: Vec<String>,
    /// 声明的依赖 mod id 列表：Fabric 取 `depends` 的键，Forge/NeoForge 取
    /// `[[dependencies.<modid>]]` 中必需的项，Quilt 取 `quilt_loader.depends` 的非可选项。
    /// 含 `minecraft` / `fabricloader` / `java` 这类平台伪 mod——这里是依赖声明的原样索引，
    /// 要不要过滤由使用方按场景决定。
    #[serde(default)]
    pub depends: Vec<String>,
    /// 声明支持的 MC 版本约束原文（Fabric `depends.minecraft`、Forge/NeoForge 依赖里
    /// `minecraft` 的 `versionRange`、Quilt `minecraft` 依赖的 `versions`）；取不到为 `None`。
    #[serde(default)]
    pub minecraft_version: Option<String>,
    /// 描述文件声明的图标在 jar 内的条目路径（Fabric / Quilt 的 `icon`、Forge / NeoForge 的
    /// `logoFile`）；声明了多个尺寸时取最大的一张。没声明为 `None`。元数据取自内嵌 Mod 时也为 `None`：
    /// 图标在内嵌 jar 里，不是磁盘上这个 jar 的条目。
    #[serde(default)]
    pub icon: Option<String>,
    /// 所属加载器。
    pub loader: ModLoader,
    /// 元数据来源格式。
    pub format: MetadataFormat,
    /// 必需依赖与版本约束，口径同 `depends`（Forge/NeoForge 另外去掉 `side = "SERVER"` 的项，Quilt
    /// 另外去掉「任选其一」的嵌套组），声明顺序。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<ModRequirement>,
    /// 这个 jar 额外提供的 id：Fabric 的 `provides`、Quilt 的 `quilt_loader.provides`（字符串或 `{id, version}`
    /// 对象，取 id）、Forge/NeoForge 同一 mods.toml 里首个之外的 `[[mods]]` modId。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub provides: Vec<String>,
    /// Forge/NeoForge 主 Mod 用 `[[mods]]` 的 `provides` 声明的别名（Forgified Fabric API 写的 `fabric`、
    /// `fabric-api`）：经 Sinytra Connector 运行的 Fabric Mod 靠它找到前置。与 [`Self::provides`] 分开记，是因为
    /// Forge 与 NeoForge 自己不读这一项，两个文件写了同一个别名不算重复的 Mod。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    /// 内嵌的 Mod。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nested: Vec<NestedMod>,
    /// Forge/NeoForge 描述文件头 `modLoader` 声明的语言加载器，原样保留。加载器要先有它才加载这个 Mod，
    /// 不少 Kotlin Mod 只在这里写 `kotlinforforge`、依赖表里不再声明，依赖体检要靠它知道 Kotlin for Forge
    /// 还被用着。`javafml`、`lowcodefml`、`minecraft` 由加载器自带，记 `None`；Fabric、Quilt 恒为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language_loader: Option<String>,
}

/// 描述文件声明的一条必需依赖。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModRequirement {
    /// 依赖的 mod id。Quilt 的 `group:id` 已去掉 group 前缀。
    pub id: String,
    /// 版本约束原文：Fabric/Quilt 的数组按 ` || ` 连接（同 `json_version_constraint`），Forge/NeoForge 是
    /// `versionRange`。没写、空串或读不成一句话（Quilt 的 `{any:[…]}`）为 `None`。
    pub version: Option<String>,
}

/// jar 里内嵌的一个 Mod，已递归展开（最多 3 层）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NestedMod {
    /// jar 内条目路径，多层用 `!/` 连接，如 `META-INF/jars/a.jar!/META-INF/jars/b.jar`。
    pub path: String,
    pub mod_id: String,
    pub version: Option<String>,
    /// 它自己声明的 provides（Forge/NeoForge 为同一 mods.toml 里首个之外的 modId，加上声明的别名）。
    pub provides: Vec<String>,
}

/// 一个已装模组条目。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstalledMod {
    /// 磁盘路径。
    pub path: PathBuf,
    /// 磁盘上的文件名（可能带 `.disabled` 后缀）。
    pub file_name: String,
    /// 是否启用（无 `.disabled` 后缀）。
    pub enabled: bool,
    /// 文件字节数，取自目录枚举时顺带拿到的元数据，不额外 stat。
    pub size: u64,
    /// 文件修改时刻（UNIX 毫秒，早于纪元为负）。与 `size` 一起构成「这个文件变没变」的判据，
    /// 上层据此给 jar 内图标之类的派生资源做缓存失效。
    pub modified_ms: i64,
    /// 解析出的元数据；无可识别描述文件（外层与内嵌 jar 里都没有）或不是合法 jar 时为 `None`。
    pub metadata: Option<ModMetadata>,
}

const FABRIC_DESCRIPTOR: &str = "fabric.mod.json";
const QUILT_DESCRIPTOR: &str = "quilt.mod.json";
const FORGE_DESCRIPTOR: &str = "META-INF/mods.toml";
const NEOFORGE_DESCRIPTOR: &str = "META-INF/neoforge.mods.toml";
/// Forge/NeoForge 的 Jar-in-Jar 清单，列出 jar 里内嵌的各个 jar。
const JARJAR_METADATA: &str = "META-INF/jarjar/metadata.json";
const MANIFEST: &str = "META-INF/MANIFEST.MF";
/// Sinytra Connector 的 1.20.1 版在 MANIFEST 里用这一项写明自己内嵌的 Mod 在哪个条目。
const CONNECTOR_EMBEDDED_MOD: &str = "Embedded-Dependencies-Mod";
/// Forge/NeoForge 构建时没展开的版本占位符，加载器运行时从 MANIFEST 的 `Implementation-Version` 取值。
const JAR_VERSION_PLACEHOLDER: &str = "${file.jarVersion}";
/// Forge/NeoForge 自带的语言加载器（`modLoader` 的取值），不需要另装 Mod 提供。
const BUILTIN_LANGUAGE_LOADERS: &[&str] = &["javafml", "lowcodefml", "minecraft"];
/// 内嵌 jar 解压后的字节上限。内嵌 jar 整个读进内存再当 zip 打开，超过的跳过：真实的 Mod 内嵌远小于它，
/// 这个量级只会是塞了大型资源的库，不值得为它吃掉这么多内存。
pub(crate) const NESTED_MAX_BYTES: u64 = 32 * 1024 * 1024;
/// 内嵌 jar 最多展开的层数。真实的嵌套很少超过两层，封顶防止构造出来的深层嵌套拖慢扫描。
pub(crate) const NESTED_MAX_DEPTH: usize = 3;
/// 禁用态模组的文件名后缀：启禁以给文件名追加 / 去掉它实现，卷宗与历史的 join 键都是去掉它之后的名字。
pub const DISABLED_SUFFIX: &str = ".disabled";
/// 各格式里表示「原版游戏本体」的依赖 id，用来抽出 MC 版本约束。
const MINECRAFT_DEPENDENCY_ID: &str = "minecraft";

/// 文件名是否是（启用或禁用态的）模组 jar。
fn is_mod_file(name: &str) -> bool {
    let base = name.strip_suffix(DISABLED_SUFFIX).unwrap_or(name);
    base.ends_with(".jar")
}

/// 文件名是否为禁用态（带 `.disabled` 后缀）。
pub fn is_disabled(name: &str) -> bool {
    name.ends_with(DISABLED_SUFFIX)
}

/// 同时解析的 jar 数上限。
///
/// 单个 jar 的成本是「开文件 + 读完整份 zip 中央目录 + 解压一个小条目」，IO 与 CPU 各占一半，
/// 所以既不能按核数拉满（机械盘上并发开文件只会让磁头来回甩），也不能只开一路（整合包动辄上百个
/// jar，串行就是上百次首尾相接的随机读）。取核数并夹到 [4, 16]：下界保证双核机器也能重叠掉 IO 等待，
/// 上界避免在高核工作站上把阻塞线程池和磁盘队列同时打满。
pub(crate) fn scan_concurrency() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        // 核数查不出来（受限容器）时按下界走：这只是并发度调优，不影响结果正确性。
        .unwrap_or(4)
        .clamp(4, 16)
}

/// 扫描 `mods/` 目录，返回所有模组条目（按文件名排序，结果稳定）。`descriptor` 是实例的加载器读的那份描述文件。
///
/// 单个 jar 元数据解析失败不会中断整轮扫描：记 `warn` 日志并把该条以「无元数据」列出——一个损坏
/// 模组不应让整份列表瞎掉。目录本身不可读才向上冒泡。
///
/// 不带缓存的版本，等价于 `scan_mods_dir_cached(dir, None, descriptor)`。能拿到缓存文件路径的调用方一律走
/// [`scan_mods_dir_cached`]：本函数每次都要把每个 jar 重开一遍。
pub async fn scan_mods_dir(
    dir: impl AsRef<Path>,
    descriptor: ForgeDescriptor,
) -> Result<Vec<InstalledMod>> {
    scan_mods_dir_cached(dir, None, descriptor).await
}

/// 扫描 `mods/` 目录，可选复用磁盘上的元数据缓存。
///
/// 缓存以「文件名 + 大小 + 修改时间」为判据，三者一致就直接复用上次的解析结果，不再开 zip；两份 Forge 系描述文件
/// 都带的 jar 还要求上次看的是同一份。
/// mods 目录的变更频率极低（装/删 Mod 才变），所以稳态下这一轮的 zip 解析次数是 0。
/// `cache_path` 为 `None` 时退化成全量解析。解析失败的结果里，描述文件损坏这类确定性的照样缓存，
/// 打不开文件这类读盘故障不缓存（见 [`is_transient_read_failure`]），下一轮重新解析。
pub async fn scan_mods_dir_cached(
    dir: impl AsRef<Path>,
    cache_path: Option<&Path>,
    descriptor: ForgeDescriptor,
) -> Result<Vec<InstalledMod>> {
    let dir = dir.as_ref().to_owned();

    // 目录枚举整个放进一次 spawn_blocking：Windows 上 std 的 DirEntry 会把 FindNextFileW 顺带返回的
    // 元数据缓存下来，file_type 与 metadata 都不再额外走一次系统调用。若改用 tokio::fs::read_dir，
    // 每个 entry 的 metadata() 都是一次独立的 spawn_blocking + stat，上百个 jar 就是上百次无谓往返。
    let candidates = {
        let dir = dir.clone();
        tokio::task::spawn_blocking(move || list_mod_candidates_blocking(&dir))
            .await
            .map_err(|source| Error::Base(petalfall_base::Error::HashTaskJoin(source)))??
    };

    let cache = match cache_path {
        Some(path) => load_metadata_cache(path).await,
        None => ModMetadataCache::default(),
    };

    // 先按缓存判据分流：命中的直接定案，未命中的才排队去开 zip。
    // 候选项与解析结果成对留到最后——重建缓存要的是判据，而判据只在候选项上，
    // 不能为此往过 IPC 的 InstalledMod 上加字段。
    let mut resolved: Vec<Option<(ModCandidate, CacheEntry)>> =
        Vec::with_capacity(candidates.len());
    let mut pending: Vec<(usize, ModCandidate)> = Vec::new();
    for (index, candidate) in candidates.into_iter().enumerate() {
        match cache.hit(&candidate, descriptor) {
            Some(entry) => resolved.push(Some((candidate, entry.clone()))),
            None => {
                resolved.push(None);
                pending.push((index, candidate));
            }
        }
    }

    let miss_count = pending.len();
    // 本轮读盘失败的文件：照常按无元数据列出，但不进缓存，下一轮重新解析。
    let mut transient: HashSet<String> = HashSet::new();
    let limit = scan_concurrency();
    let mut queue = pending.into_iter();
    let mut set: tokio::task::JoinSet<ParsedJar> = tokio::task::JoinSet::new();

    // 固定窗口的有界并发：先灌满 limit 个，之后每回收一个就补一个，全程在飞的任务数不超过 limit。
    for (index, candidate) in queue.by_ref().take(limit) {
        spawn_metadata_task(&mut set, index, candidate, descriptor);
    }
    while let Some(joined) = set.join_next().await {
        let ParsedJar {
            index,
            candidate,
            outcome,
            descriptor: read_for,
        } = joined.map_err(|source| Error::Base(petalfall_base::Error::HashTaskJoin(source)))?;
        let metadata = match outcome {
            Ok(metadata) => metadata,
            Err(error) => {
                let retry_next_scan = is_transient_read_failure(&error);
                tracing::warn!(
                    path = %candidate.path.display(),
                    error = %error,
                    retry_next_scan,
                    "解析模组元数据失败，按无元数据列出"
                );
                if retry_next_scan {
                    transient.insert(candidate.file_name.clone());
                }
                None
            }
        };
        let entry = CacheEntry {
            stamp: candidate.stamp,
            metadata,
            descriptor: read_for,
        };
        resolved[index] = Some((candidate, entry));
        if let Some((next_index, next_candidate)) = queue.next() {
            spawn_metadata_task(&mut set, next_index, next_candidate, descriptor);
        }
    }

    // 每个下标都在上面两条路径之一里被填过，这里 expect 是对该不变量的断言而非兜底。
    let mut entries: Vec<(ModCandidate, CacheEntry)> = resolved
        .into_iter()
        .map(|slot| slot.expect("每个候选项要么命中缓存要么被解析，不存在空洞"))
        .collect();
    entries.sort_by(|a, b| a.0.file_name.cmp(&b.0.file_name));

    if let Some(path) = cache_path {
        // 按本轮实际结果重建缓存，顺带把已删除 jar 的旧条目清掉。内容没变就不写盘，避免每次进页面
        // 都白白 fsync 一次。
        let next = ModMetadataCache::build(
            entries
                .iter()
                .filter(|(candidate, _)| !transient.contains(&candidate.file_name)),
        );
        if next != cache {
            save_metadata_cache(path, &next).await;
        }
    }

    tracing::debug!(
        dir = %dir.display(),
        total = entries.len(),
        parsed = miss_count,
        cached = entries.len().saturating_sub(miss_count),
        "mods 目录扫描完成"
    );
    Ok(entries
        .into_iter()
        .map(|(candidate, entry)| candidate.into_installed(entry.metadata))
        .collect())
}

/// 这次解析失败是不是换个时机就可能好的读盘故障。
///
/// 打不开文件（被杀毒软件或别的启动器独占、权限一时不对、扫描途中被移走）属于这一类：把它当成「没有
/// 元数据」缓存下来，这个 jar 在文件被改动之前会一直显示为无元数据。zip 读出的 io 错误里，数据本身
/// 坏掉的三种（校验和不对、压缩流损坏、文件被截断）对同一份字节每次都一样，与描述文件内容损坏一样
/// 是确定性的结果，可以缓存。
///
/// 打开失败与 zip 读出的 io 错误按同一条线分。
pub(crate) fn is_transient_read_failure(error: &Error) -> bool {
    let source = match error {
        Error::Base(petalfall_base::Error::Io { source, .. }) => source,
        Error::Zip { source, .. } => match source.as_ref() {
            zip::result::ZipError::Io(source) => source,
            _ => return false,
        },
        _ => return false,
    };
    !matches!(
        source.kind(),
        std::io::ErrorKind::InvalidData
            | std::io::ErrorKind::InvalidInput
            | std::io::ErrorKind::UnexpectedEof
    )
}

/// 一个待解析项的结果。候选项一并带回，省得再按下标回查。
struct ParsedJar {
    index: usize,
    candidate: ModCandidate,
    outcome: Result<Option<ModMetadata>>,
    /// 同 [`CacheEntry::descriptor`]。
    descriptor: Option<ForgeDescriptor>,
}

/// 把一个待解析项投进阻塞线程池。
fn spawn_metadata_task(
    set: &mut tokio::task::JoinSet<ParsedJar>,
    index: usize,
    candidate: ModCandidate,
    descriptor: ForgeDescriptor,
) {
    set.spawn_blocking(move || {
        let mut reading = Reading::new(descriptor);
        let outcome = extract_metadata_blocking(&candidate.path, &mut reading);
        ParsedJar {
            index,
            candidate,
            outcome,
            descriptor: reading.saw_both.then_some(descriptor),
        }
    });
}

/// 一个待解析的 jar。目录枚举阶段就把缓存判据一次取齐，后面不再回盘 stat。
#[derive(Debug, Clone)]
struct ModCandidate {
    path: PathBuf,
    file_name: String,
    enabled: bool,
    stamp: FileStamp,
}

impl ModCandidate {
    fn into_installed(self, metadata: Option<ModMetadata>) -> InstalledMod {
        InstalledMod {
            path: self.path,
            file_name: self.file_name,
            enabled: self.enabled,
            size: self.stamp.size,
            modified_ms: self.stamp.mtime_ms,
            metadata,
        }
    }
}

/// 缓存判据：文件大小与修改时间（UNIX 毫秒）。
///
/// 不用内容哈希：算哈希要把整个 jar 读一遍，而本缓存要省的恰恰就是读盘。大小加修改时间对
/// 「玩家换了个 Mod 版本」这种真实变更已经足够灵敏——同名、同字节数、同修改时间却内容不同的
/// jar，实际上只能靠人为构造。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct FileStamp {
    size: u64,
    mtime_ms: i64,
}

impl FileStamp {
    fn from_metadata(meta: &std::fs::Metadata) -> std::io::Result<Self> {
        Ok(Self {
            size: meta.len(),
            mtime_ms: unix_millis(meta.modified()?),
        })
    }
}

/// 把修改时刻换算成 UNIX 毫秒；早于纪元的坏时间戳记为负数。
///
/// 用有符号数如实表达而不是压成 0：压成 0 会让所有坏时间戳的文件共享同一个判据，替换文件后可能吃到
/// 别人的缓存。
fn unix_millis(time: std::time::SystemTime) -> i64 {
    match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_millis()).unwrap_or(i64::MAX),
        Err(before) => i64::try_from(before.duration().as_millis())
            .map(|ms| -ms)
            .unwrap_or(i64::MIN),
    }
}

/// Mod 元数据缓存：文件名 -> （判据 + 上次解析结果）。
///
/// 这是纯派生数据，丢了最多是重解析一轮，所以读写一律不让错误冒泡（见 [`load_metadata_cache`] /
/// [`save_metadata_cache`]）——为了一份可以随时重建的缓存把整个 Mod 列表打挂，是得不偿失的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct ModMetadataCache {
    /// 缓存格式版本。元数据结构加了字段时提升它：旧缓存里的条目没有新字段，若照常命中，新字段会
    /// 一直是空值直到文件被改动——版本对不上就整份作废、全量重解析一轮。解析规则放宽时同样要提升：
    /// 解析失败也会按「无元数据」缓存，旧结果不作废，新规则对没改动过的 jar 永远不生效。
    #[serde(default)]
    schema: u32,
    entries: BTreeMap<String, CacheEntry>,
}

/// 当前缓存格式版本，见 [`ModMetadataCache::schema`]。
const CACHE_SCHEMA: u32 = 6;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct CacheEntry {
    stamp: FileStamp,
    /// 上次的解析结果。`None`（这个 jar 没有可识别的描述文件）同样要缓存，
    /// 否则每次扫描都得为它重开一次 zip——而没有描述文件的 jar 恰恰要把整份中央目录翻到底才能确定。
    metadata: Option<ModMetadata>,
    /// jar（含内嵌）里同时带着两份 Forge 系描述文件时，结果是照哪一份读的。只有一份的 jar 为 `None`：换了
    /// 加载器结果也一样，不必重读。未隔离的几个实例共用一份缓存、装着不同的加载器，所以逐个文件记。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    descriptor: Option<ForgeDescriptor>,
}

impl ModMetadataCache {
    /// 文件没变、照同一份描述文件读的才算命中。
    fn hit(&self, candidate: &ModCandidate, descriptor: ForgeDescriptor) -> Option<&CacheEntry> {
        let entry = self.entries.get(&candidate.file_name)?;
        let same_descriptor = entry.descriptor.is_none_or(|read| read == descriptor);
        (entry.stamp == candidate.stamp && same_descriptor).then_some(entry)
    }

    /// 按本轮扫描结果重建。只收本轮真实存在的文件，已删除 jar 的旧条目因此自动消失。
    fn build<'a>(entries: impl IntoIterator<Item = &'a (ModCandidate, CacheEntry)>) -> Self {
        Self {
            schema: CACHE_SCHEMA,
            entries: entries
                .into_iter()
                .map(|(candidate, entry)| (candidate.file_name.clone(), entry.clone()))
                .collect(),
        }
    }
}

/// 读缓存。文件缺失、损坏、读不出一律当空缓存——代价只是这一轮全量重解析，而不是整个列表报错。
async fn load_metadata_cache(path: &Path) -> ModMetadataCache {
    let bytes = match tokio::fs::read(path).await {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return ModMetadataCache::default();
        }
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "读取 Mod 元数据缓存失败，本轮全量重解析");
            return ModMetadataCache::default();
        }
    };
    match serde_json::from_slice::<ModMetadataCache>(&bytes) {
        Ok(cache) if cache.schema == CACHE_SCHEMA => cache,
        Ok(stale) => {
            tracing::info!(
                path = %path.display(),
                found = stale.schema,
                expected = CACHE_SCHEMA,
                "Mod 元数据缓存格式已过期，本轮全量重解析"
            );
            ModMetadataCache::default()
        }
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "Mod 元数据缓存已损坏，本轮全量重解析");
            ModMetadataCache::default()
        }
    }
}

/// 写缓存。写失败只记日志：列表本身已经算好了，没必要因为存不下一份加速索引就让调用方拿到错误。
async fn save_metadata_cache(path: &Path, cache: &ModMetadataCache) {
    let bytes = match serde_json::to_vec(cache) {
        Ok(bytes) => bytes,
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "序列化 Mod 元数据缓存失败");
            return;
        }
    };
    if let Err(error) = petalfall_base::fs::atomic_write(path, &bytes).await {
        tracing::warn!(path = %path.display(), %error, "写入 Mod 元数据缓存失败，下次扫描将全量重解析");
    }
}

/// 一次性枚举 mods 目录里的所有 jar（含禁用态），顺带取出缓存判据。
///
/// 同步实现：调用方已把它整个放进 spawn_blocking，这里再用 tokio::fs 只会多套一层无谓的异步。
fn list_mod_candidates_blocking(dir: &Path) -> Result<Vec<ModCandidate>> {
    let read_dir = std::fs::read_dir(dir).map_err(|source| {
        Error::Base(petalfall_base::Error::Io {
            path: dir.to_owned(),
            source,
        })
    })?;

    let mut out = Vec::new();
    for entry in read_dir {
        let entry = entry.map_err(|source| {
            Error::Base(petalfall_base::Error::Io {
                path: dir.to_owned(),
                source,
            })
        })?;
        let file_type = entry.file_type().map_err(|source| {
            Error::Base(petalfall_base::Error::Io {
                path: entry.path(),
                source,
            })
        })?;
        if !file_type.is_file() {
            continue;
        }
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if !is_mod_file(&file_name) {
            continue;
        }
        // 目录项读得出、元数据却读不出，属于目录级的 IO 故障，与上面 file_type 同等对待向上冒泡；
        // 不在这里降级成「不走缓存」，那会把真实故障压成一次永远慢的扫描。
        let meta = entry.metadata().map_err(|source| {
            Error::Base(petalfall_base::Error::Io {
                path: entry.path(),
                source,
            })
        })?;
        let stamp = FileStamp::from_metadata(&meta).map_err(|source| {
            Error::Base(petalfall_base::Error::Io {
                path: entry.path(),
                source,
            })
        })?;
        out.push(ModCandidate {
            enabled: !is_disabled(&file_name),
            path: entry.path(),
            file_name,
            stamp,
        });
    }
    Ok(out)
}

/// 读出 jar 内一个条目的全部字节（例如元数据里声明的图标）；jar 不是合法 zip 或条目不存在返回
/// `Ok(None)`，其余读取故障冒泡。
///
/// 每次调用打开、读完即关闭，不长期持有 jar 句柄：Windows 上被打开的文件不能改名或删除，常驻句柄会
/// 让启停、更新与移除失败。
pub async fn read_jar_entry(
    jar: impl AsRef<Path>,
    entry: impl Into<String>,
) -> Result<Option<Vec<u8>>> {
    let jar = jar.as_ref().to_owned();
    let entry = entry.into();
    tokio::task::spawn_blocking(move || {
        let file = std::fs::File::open(&jar).map_err(|source| {
            Error::Base(petalfall_base::Error::Io {
                path: jar.clone(),
                source,
            })
        })?;
        let mut archive = match zip::ZipArchive::new(file) {
            Ok(archive) => archive,
            Err(zip::result::ZipError::InvalidArchive(_)) => return Ok(None),
            Err(source) => {
                return Err(Error::Zip {
                    path: jar,
                    source: Box::new(source),
                });
            }
        };
        read_entry(&mut archive, &entry, &jar)
    })
    .await
    .map_err(|source| Error::Base(petalfall_base::Error::HashTaskJoin(source)))?
}
/// 解析单个 jar 的模组元数据。无可识别描述文件（外层与内嵌 jar 里都没有）或非合法 zip 返回
/// `Ok(None)`；描述文件存在但内容损坏返回 `Err`（不掩盖）。两份 Forge 系描述文件都带时看 NeoForge 那份：
/// 这里不知道 jar 要进哪个实例，调用方也只用它认 mod id。
pub async fn parse_mod_metadata(path: impl AsRef<Path>) -> Result<Option<ModMetadata>> {
    let path = path.as_ref().to_owned();
    tokio::task::spawn_blocking(move || {
        extract_metadata_blocking(&path, &mut Reading::new(ForgeDescriptor::default()))
    })
    .await
    .map_err(|source| Error::Base(petalfall_base::Error::HashTaskJoin(source)))?
}

/// 解析一个 jar 时它与各层内嵌共用的设定，以及途中见到的情形。
struct Reading {
    descriptor: ForgeDescriptor,
    /// 单个内嵌 jar 解压后的上限。
    max_nested_bytes: u64,
    /// 碰到了两份 Forge 系描述文件都带的 jar。
    saw_both: bool,
}

impl Reading {
    fn new(descriptor: ForgeDescriptor) -> Self {
        Self {
            descriptor,
            max_nested_bytes: NESTED_MAX_BYTES,
            saw_both: false,
        }
    }
}

fn extract_metadata_blocking(path: &Path, reading: &mut Reading) -> Result<Option<ModMetadata>> {
    let file = std::fs::File::open(path).map_err(|source| {
        Error::Base(petalfall_base::Error::Io {
            path: path.to_owned(),
            source,
        })
    })?;
    let mut archive = match zip::ZipArchive::new(file) {
        Ok(archive) => archive,
        // 不是合法 zip/jar（例如占位文件）：按「无元数据」处理，而非报错。
        Err(zip::result::ZipError::InvalidArchive(_)) => return Ok(None),
        Err(source) => {
            return Err(Error::Zip {
                path: path.to_owned(),
                source: Box::new(source),
            });
        }
    };
    if let Some(metadata) = read_archive_metadata(&mut archive, path, 0, reading)? {
        return Ok(Some(metadata));
    }
    read_shell(&mut archive, path, reading)
}

/// 外层没有描述文件的 jar：Forge/NeoForge 照样按它的 Jar-in-Jar 清单加载里面的 Mod（Kotlin for Forge
/// 外层是 `FMLModType: LIBRARY` 的壳，modId 只写在内嵌的 kffmod 里），不认的话依赖体检会把这些 Mod 报成
/// 没装。清单里第一个读得出描述文件的内嵌 Mod 当作这个 jar 的元数据，Mod 列表与查重都以它为准；其余的与它
/// 自己的内嵌照旧记为内嵌，路径仍相对磁盘上的这个 jar。一个都读不出时仍不算 Mod。
///
/// Sinytra Connector 的 1.20.1 版连清单也没有：它自己是 Mod 定位器，启动时照 MANIFEST 里的
/// [`CONNECTOR_EMBEDDED_MOD`] 把内嵌的 Mod 交给加载器。NeoForge 各版有清单或外层的描述文件。
///
/// 只看磁盘上这一层：这种壳是作为独立文件分发的，内嵌层里没有描述文件的 jar 照旧按纯库跳过。
fn read_shell<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    path: &Path,
    reading: &mut Reading,
) -> Result<Option<ModMetadata>> {
    let mut jars = jarjar_paths(archive, path)?;
    jars.extend(
        manifest_value(archive, path, CONNECTOR_EMBEDDED_MOD)?
            .as_deref()
            .and_then(normalize_icon_entry),
    );
    let mut mods = read_nested_mods(archive, &jars, path, 1, reading)?.into_iter();
    let Some((entry, mut metadata)) = mods.next() else {
        return Ok(None);
    };
    metadata.icon = None;
    let own_nested = std::mem::take(&mut metadata.nested);
    metadata.nested = nested_under(&entry, own_nested)
        .chain(flatten_nested(mods))
        .collect();
    Ok(Some(metadata))
}

/// 描述文件解析结果：元数据，加上它声明的内嵌 jar 条目路径（待展开）。
#[derive(Debug)]
struct ParsedDescriptor {
    metadata: ModMetadata,
    jars: Vec<String>,
}

/// 读出一个已打开的 jar 的元数据，并展开它的内嵌 jar。`layer` 是这个 jar 所在的嵌套层数，
/// 磁盘上的 jar 为 0。
fn read_archive_metadata<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    path: &Path,
    layer: usize,
    reading: &mut Reading,
) -> Result<Option<ModMetadata>> {
    let Some(ParsedDescriptor { mut metadata, jars }) = read_descriptor(archive, path, reading)?
    else {
        return Ok(None);
    };
    if layer < NESTED_MAX_DEPTH {
        metadata.nested =
            flatten_nested(read_nested_mods(archive, &jars, path, layer + 1, reading)?);
    }
    Ok(Some(metadata))
}

/// 按优先级找描述文件并解析。
fn read_descriptor<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    path: &Path,
    reading: &mut Reading,
) -> Result<Option<ParsedDescriptor>> {
    // 优先级：实例的加载器读的那份 mods.toml -> 另一份 -> quilt.mod.json -> fabric.mod.json。
    // quilt 排在 fabric 前是因为 Quilt 模组普遍额外附带一份 fabric.mod.json 兼容垫片（Quilt 加载器
    // 也能直接读 Fabric 描述文件），显式声明的 quilt.mod.json 才是这个 jar 的真实身份。
    let [preferred, other] = reading.descriptor.in_order();
    let has_other = archive.index_for_name(other.entry_name()).is_some();
    if let Some(bytes) = read_entry(archive, preferred.entry_name(), path)? {
        reading.saw_both |= has_other;
        // 只发 Forge 版的工程可能把没展开占位符的 NeoForge 模板一起打进 jar（`[[dependencies.${mod_id}]]`
        // 不是合法 TOML），反过来也一样；还有的只放一份空文件。这一份用不上就看另一份。
        match read_toml_descriptor(archive, &bytes, preferred, path) {
            Err(Error::Toml { source, .. }) if has_other => {
                tracing::info!(
                    path = %path.display(),
                    broken = preferred.entry_name(),
                    error = %source,
                    "描述文件解析失败，改读另一份"
                );
            }
            Ok(None) if has_other => {}
            parsed => return parsed,
        }
    }
    if let Some(bytes) = read_entry(archive, other.entry_name(), path)? {
        return read_toml_descriptor(archive, &bytes, other, path);
    }
    if let Some(bytes) = read_entry(archive, QUILT_DESCRIPTOR, path)? {
        return parse_quilt_metadata(&bytes, path);
    }
    if let Some(bytes) = read_entry(archive, FABRIC_DESCRIPTOR, path)? {
        return parse_fabric_metadata(&bytes, path);
    }
    Ok(None)
}

/// Forge/NeoForge 的描述文件之外还要看同一 jar 的两份文件：版本是占位符时读 MANIFEST 换成真实版本，
/// 内嵌的 jar 由 Jar-in-Jar 清单列出。
fn read_toml_descriptor<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    bytes: &[u8],
    descriptor: ForgeDescriptor,
    path: &Path,
) -> Result<Option<ParsedDescriptor>> {
    let (loader, format) = descriptor.loader_and_format();
    let Some(mut metadata) = parse_toml_metadata(bytes, loader, format, path)? else {
        return Ok(None);
    };
    if metadata.version.as_deref() == Some(JAR_VERSION_PLACEHOLDER)
        && let Some(version) = manifest_value(archive, path, "Implementation-Version")?
    {
        metadata.version = Some(version);
    }
    let jars = jarjar_paths(archive, path)?;
    Ok(Some(ParsedDescriptor { metadata, jars }))
}

/// 读 MANIFEST 主段的 `attribute`；没有 MANIFEST 或没有这一项为 `None`。
fn manifest_value<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    path: &Path,
    attribute: &str,
) -> Result<Option<String>> {
    let Some(bytes) = read_entry(archive, MANIFEST, path)? else {
        return Ok(None);
    };
    Ok(main_attribute(&String::from_utf8_lossy(&bytes), attribute))
}

/// 从 MANIFEST 文本里取主段的 `attribute`。属性名不分大小写；按 jar 规范，超过 72 字节的值会折行，
/// 续行以一个空格开头。主段到第一个空行为止，之后的是逐条目的段，加载器不从那里取值。
fn main_attribute(manifest: &str, attribute: &str) -> Option<String> {
    let mut lines = manifest.lines();
    while let Some(line) = lines.next() {
        if line.is_empty() {
            return None;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if !name.eq_ignore_ascii_case(attribute) {
            continue;
        }
        let mut value = value.to_owned();
        for next in lines.by_ref() {
            match next.strip_prefix(' ') {
                Some(rest) => value.push_str(rest),
                None => break,
            }
        }
        let trimmed = value.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_owned());
    }
    None
}

/// Jar-in-Jar 清单（`META-INF/jarjar/metadata.json`），只用到每项的 `path`。
#[derive(Debug, Deserialize)]
struct JarJarMetadata {
    #[serde(default)]
    jars: Vec<JarJarEntry>,
}

#[derive(Debug, Deserialize)]
struct JarJarEntry {
    path: String,
}

/// 列出 Jar-in-Jar 清单里的内嵌 jar。清单损坏只记日志、按没有内嵌处理：它只影响依赖体检能不能认出
/// 内嵌的前置，不该让主 Mod 的元数据跟着作废。
fn jarjar_paths<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    path: &Path,
) -> Result<Vec<String>> {
    let Some(bytes) = read_entry(archive, JARJAR_METADATA, path)? else {
        return Ok(Vec::new());
    };
    match serde_json::from_slice::<JarJarMetadata>(&bytes) {
        Ok(parsed) => Ok(parsed
            .jars
            .iter()
            .filter_map(|jar| normalize_icon_entry(&jar.path))
            .collect()),
        Err(error) => {
            tracing::warn!(
                path = %path.display(),
                %error,
                "Jar-in-Jar 清单损坏，按没有内嵌处理"
            );
            Ok(Vec::new())
        }
    }
}

/// 逐个打开内嵌 jar 读元数据，按清单顺序返回（条目路径, 元数据）。`layer` 是这些内嵌 jar 所在的层数。
///
/// 单个内嵌 jar 读不出（不是合法 zip、描述文件损坏、超过大小上限）只记日志跳过，不让外层元数据失败。
/// 读外层 jar 时遇到的读盘故障例外，照常冒泡：这类故障换个时机可能就好，吞掉的话缺了内嵌的结果会被
/// 缓存下来（见 [`is_transient_read_failure`]）。没有描述文件的内嵌 jar 是纯库，不收。
fn read_nested_mods<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    jars: &[String],
    path: &Path,
    layer: usize,
    reading: &mut Reading,
) -> Result<Vec<(String, ModMetadata)>> {
    let mut out = Vec::new();
    for entry in jars {
        let nested_path = PathBuf::from(format!("{}!/{entry}", path.display()));
        let bytes = read_nested_jar(archive, entry, path, reading.max_nested_bytes);
        let parsed = bytes.and_then(|bytes| {
            let Some(bytes) = bytes else {
                return Ok(None);
            };
            let mut inner =
                zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|source| Error::Zip {
                    path: nested_path.clone(),
                    source: Box::new(source),
                })?;
            read_archive_metadata(&mut inner, &nested_path, layer, reading)
        });
        let metadata = match parsed {
            Ok(Some(metadata)) => metadata,
            Ok(None) => continue,
            Err(error) if is_transient_read_failure(&error) => return Err(error),
            Err(error) => {
                tracing::warn!(
                    path = %nested_path.display(),
                    %error,
                    "读取内嵌 jar 的元数据失败，跳过"
                );
                continue;
            }
        };
        out.push((entry.clone(), metadata));
    }
    Ok(out)
}

/// 把读出的内嵌 Mod 连同它们自己的内嵌拍平。
fn flatten_nested(mods: impl IntoIterator<Item = (String, ModMetadata)>) -> Vec<NestedMod> {
    let mut out = Vec::new();
    for (entry, metadata) in mods {
        let ModMetadata {
            mod_id,
            version,
            mut provides,
            aliases,
            nested,
            ..
        } = metadata;
        provides.extend(aliases);
        out.push(NestedMod {
            path: entry.clone(),
            mod_id,
            version,
            provides,
        });
        out.extend(nested_under(&entry, nested));
    }
    out
}

/// 内嵌 jar `entry` 自己的内嵌，路径换成从外层 jar 起算、用 `!/` 连接的形式。
fn nested_under(entry: &str, nested: Vec<NestedMod>) -> impl Iterator<Item = NestedMod> {
    nested.into_iter().map(move |child| NestedMod {
        path: format!("{entry}!/{}", child.path),
        ..child
    })
}

/// 读出一个内嵌 jar 的全部字节。条目不存在，或解压后超过 `max_bytes`（中央目录的声明与实际读出的
/// 都算，声明可能不实）时记日志返回 `None`。
pub(crate) fn read_nested_jar<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    entry: &str,
    path: &Path,
    max_bytes: u64,
) -> Result<Option<Vec<u8>>> {
    let mut file = match archive.by_name(entry) {
        Ok(file) => file,
        Err(zip::result::ZipError::FileNotFound) => {
            tracing::warn!(path = %path.display(), entry, "声明的内嵌 jar 不存在，跳过");
            return Ok(None);
        }
        Err(source) => {
            return Err(Error::Zip {
                path: path.to_owned(),
                source: Box::new(source),
            });
        }
    };
    let declared = file.size();
    if declared > max_bytes {
        tracing::warn!(
            path = %path.display(),
            entry,
            declared,
            limit = max_bytes,
            "内嵌 jar 超过大小上限，跳过"
        );
        return Ok(None);
    }
    let mut buf = Vec::new();
    file.by_ref()
        .take(max_bytes + 1)
        .read_to_end(&mut buf)
        .map_err(|source| Error::Zip {
            path: path.to_owned(),
            source: Box::new(zip::result::ZipError::Io(source)),
        })?;
    if buf.len() as u64 > max_bytes {
        tracing::warn!(
            path = %path.display(),
            entry,
            declared,
            limit = max_bytes,
            "内嵌 jar 实际解压超过大小上限，跳过"
        );
        return Ok(None);
    }
    Ok(Some(buf))
}

/// 把 JSON 里的版本约束渲染成一句原文：字符串原样取；字符串数组按「或」语义用 ` || ` 连接
/// （Fabric 与 Quilt 的数组形态都是这个语义）。其余形态（Quilt 的 `{any:[...]}` 嵌套对象）
/// 无法压成一句话，返回 `None`——约束原文只用于展示，取不到就不展示，不编。
fn json_version_constraint(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Array(items) => {
            let parts: Option<Vec<&str>> = items.iter().map(|item| item.as_str()).collect();
            let parts = parts?;
            if parts.is_empty() {
                None
            } else {
                Some(parts.join(" || "))
            }
        }
        _ => None,
    }
}

/// 从 zip 里读取指定条目的全部字节；条目不存在返回 `Ok(None)`。
fn read_entry<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    name: &str,
    path: &Path,
) -> Result<Option<Vec<u8>>> {
    match archive.by_name(name) {
        Ok(mut entry) => {
            let mut buf = Vec::new();
            entry.read_to_end(&mut buf).map_err(|source| Error::Zip {
                path: path.to_owned(),
                source: Box::new(zip::result::ZipError::Io(source)),
            })?;
            Ok(Some(buf))
        }
        Err(zip::result::ZipError::FileNotFound) => Ok(None),
        Err(source) => Err(Error::Zip {
            path: path.to_owned(),
            source: Box::new(source),
        }),
    }
}

/// 描述文件里图标的两种写法：单个路径，或「尺寸 -> 路径」的映射（Fabric 与 Quilt 规范一致）。
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum JsonIcon {
    Path(String),
    Sized(BTreeMap<String, String>),
}

impl JsonIcon {
    /// 取一张图：映射形态取尺寸最大的那张——列表行只显示几十像素，但缩放大图比放大小图好看。
    /// 尺寸键不是数字的条目排在数字键之后再比字典序，不丢弃：它们仍是作者声明的合法图标。
    fn pick(self) -> Option<String> {
        let chosen = match self {
            JsonIcon::Path(path) => path,
            JsonIcon::Sized(map) => {
                map.into_iter()
                    .max_by(
                        |(a, _), (b, _)| match (a.parse::<u32>(), b.parse::<u32>()) {
                            (Ok(x), Ok(y)) => x.cmp(&y),
                            (Ok(_), Err(_)) => std::cmp::Ordering::Greater,
                            (Err(_), Ok(_)) => std::cmp::Ordering::Less,
                            (Err(_), Err(_)) => a.cmp(b),
                        },
                    )?
                    .1
            }
        };
        normalize_icon_entry(&chosen)
    }
}

/// 把描述文件里的条目路径（图标、内嵌 jar）归一成 zip 条目名：去掉开头的 `/` 与 `./`，空串视为没声明。
fn normalize_icon_entry(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches("./").trim_start_matches('/');
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// 把 JSON 描述文件整理成 serde_json 能读的严格 JSON，放行范围与 Fabric / Quilt 加载器对齐。
///
/// 两个加载器都用 Gson 派生的 JsonReader 读描述文件，它的字符串词法比 JSON 规范宽：字符串里的裸控制
/// 字符原样收下，`\'` 与「反斜杠 + 换行」算合法转义，文件开头的一个 BOM 跳过；不是 UTF-8 的字节解码成
/// 替换字符。真实 Mod 确实依赖这份宽容：Gradle 展开模板时会把源码里的 `\n` 变成真换行，判成损坏的话，
/// 游戏能加载的 Mod 在列表里就成了无元数据。
///
/// 只改写这几处，其余字节原样交给 serde_json，注释、尾逗号、单引号串这些加载器同样拒绝的写法继续报错。
/// 按字节走不会切开字符：UTF-8 多字节序列里不会出现 ASCII 字节。
fn loader_tolerant_json(bytes: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(bytes);
    let body = text.strip_prefix('\u{FEFF}').unwrap_or(&text).as_bytes();
    let mut out = Vec::with_capacity(body.len());
    let mut in_string = false;
    let mut rest = body.iter().copied();
    while let Some(byte) = rest.next() {
        match byte {
            b'"' => {
                in_string = !in_string;
                out.push(byte);
            }
            // 反斜杠连带下一个字节一起处理：`\"` 不结束字符串，`\\` 后面的换行才是裸换行。
            b'\\' if in_string => match rest.next() {
                Some(b'\'') => out.push(b'\''),
                Some(b'\n') => out.extend_from_slice(br"\n"),
                Some(escaped) => out.extend_from_slice(&[b'\\', escaped]),
                None => out.push(byte),
            },
            0x00..=0x1F if in_string => {
                out.extend_from_slice(format!("\\u{byte:04x}").as_bytes());
            }
            _ => out.push(byte),
        }
    }
    out
}

/// `fabric.mod.json` 里作者可为字符串或 `{ "name": ... }` 对象。
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum FabricAuthor {
    Name(String),
    Detailed { name: String },
}

#[derive(Debug, Deserialize)]
struct FabricModJson {
    id: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    authors: Vec<FabricAuthor>,
    /// mod id -> 版本约束（字符串或字符串数组）。用 BTreeMap 而非 HashMap，让依赖列表按字典序
    /// 稳定输出，避免同一个 jar 每次扫描得到不同顺序。
    #[serde(default)]
    depends: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    icon: Option<JsonIcon>,
    #[serde(default)]
    provides: Vec<String>,
    #[serde(default)]
    jars: Vec<FabricJar>,
}

/// `fabric.mod.json` 的 `jars` 项：内嵌 jar 在外层 jar 里的条目路径。
#[derive(Debug, Deserialize)]
struct FabricJar {
    file: String,
}

fn parse_fabric_metadata(bytes: &[u8], path: &Path) -> Result<Option<ParsedDescriptor>> {
    let tolerant = loader_tolerant_json(bytes);
    let raw: FabricModJson = serde_json::from_slice(&tolerant).map_err(|source| Error::Json {
        context: format!("fabric.mod.json in {}", path.display()),
        source,
    })?;
    let authors = raw
        .authors
        .into_iter()
        .map(|author| match author {
            FabricAuthor::Name(name) => name,
            FabricAuthor::Detailed { name } => name,
        })
        .collect();
    let minecraft_version = raw
        .depends
        .get(MINECRAFT_DEPENDENCY_ID)
        .and_then(json_version_constraint);
    // Fabric 的 depends 全是硬依赖，可选项走独立的 recommends/suggests 字段，这里不收。
    let requires = raw
        .depends
        .iter()
        .map(|(id, constraint)| ModRequirement {
            id: id.clone(),
            version: json_version_constraint(constraint),
        })
        .collect();
    let depends = raw.depends.into_keys().collect();
    let jars = raw
        .jars
        .iter()
        .filter_map(|jar| normalize_icon_entry(&jar.file))
        .collect();
    Ok(Some(ParsedDescriptor {
        metadata: ModMetadata {
            mod_id: raw.id,
            name: raw.name,
            version: raw.version,
            description: raw.description,
            authors,
            depends,
            minecraft_version,
            icon: raw.icon.and_then(JsonIcon::pick),
            loader: ModLoader::Fabric,
            format: MetadataFormat::Fabric,
            requires,
            provides: raw.provides,
            aliases: Vec::new(),
            nested: Vec::new(),
            language_loader: None,
        },
        jars,
    }))
}

#[derive(Debug, Deserialize)]
struct QuiltModJson {
    quilt_loader: QuiltLoader,
}

#[derive(Debug, Deserialize)]
struct QuiltLoader {
    id: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    metadata: Option<QuiltMetadata>,
    #[serde(default)]
    depends: Vec<QuiltDependency>,
    #[serde(default)]
    provides: Vec<QuiltProvide>,
    /// 内嵌 jar 在外层 jar 里的条目路径。
    #[serde(default)]
    jars: Vec<String>,
}

/// `quilt_loader.provides` 的两种写法：裸 id 串，或带版本的对象。
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum QuiltProvide {
    Id(String),
    Detailed { id: String },
}

impl QuiltProvide {
    /// 提供的 id，去掉 maven group 前缀，与依赖 id 的比对口径一致。
    fn id(&self) -> &str {
        match self {
            QuiltProvide::Id(id) | QuiltProvide::Detailed { id } => quilt_dependency_tail(id),
        }
    }
}

#[derive(Debug, Deserialize)]
struct QuiltMetadata {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    /// 键是贡献者名，值是角色（字符串或字符串数组）。作者名只取键。
    #[serde(default)]
    contributors: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    icon: Option<JsonIcon>,
}

/// `quilt_loader.depends` 条目的三种合法形态：裸 id 串、详细对象、以及「任选其一」的嵌套数组。
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum QuiltDependency {
    Id(String),
    Detailed {
        id: String,
        #[serde(default)]
        versions: Option<serde_json::Value>,
        #[serde(default)]
        optional: bool,
    },
    Alternatives(Vec<QuiltDependency>),
}

impl QuiltDependency {
    /// 展平成 `(id, 版本约束)` 追加到 `out`。
    ///
    /// 「任选其一」的嵌套组同样被拉平收下：本字段是依赖声明的索引而非安装计划，列全比漏列有用。
    /// `optional: true` 的项跳过，与 Forge 只收必需依赖保持一致。
    fn collect_required(&self, out: &mut Vec<(String, Option<String>)>) {
        match self {
            QuiltDependency::Id(id) => out.push((id.clone(), None)),
            QuiltDependency::Detailed {
                id,
                versions,
                optional,
            } => {
                if !*optional {
                    out.push((
                        id.clone(),
                        versions.as_ref().and_then(json_version_constraint),
                    ));
                }
            }
            QuiltDependency::Alternatives(items) => {
                for item in items {
                    item.collect_required(out);
                }
            }
        }
    }

    /// 作为必需依赖收进 `requires`：裸 id 与非可选的详细对象，id 去掉 group 前缀。「任选其一」的
    /// 嵌套组不收：装了其中任何一个就满足，逐个当成必需会把没装的那几个误报成缺前置。
    fn requirement(&self) -> Option<ModRequirement> {
        match self {
            QuiltDependency::Id(id) => Some(ModRequirement {
                id: quilt_dependency_tail(id).to_owned(),
                version: None,
            }),
            QuiltDependency::Detailed {
                id,
                versions,
                optional: false,
            } => Some(ModRequirement {
                id: quilt_dependency_tail(id).to_owned(),
                version: versions.as_ref().and_then(json_version_constraint),
            }),
            QuiltDependency::Detailed { optional: true, .. } | QuiltDependency::Alternatives(_) => {
                None
            }
        }
    }
}

/// Quilt 的依赖 id 允许带 maven group 前缀（`group:id`），比对时只看末段。
fn quilt_dependency_tail(declared: &str) -> &str {
    match declared.rsplit_once(':') {
        Some((_, tail)) => tail,
        None => declared,
    }
}

fn parse_quilt_metadata(bytes: &[u8], path: &Path) -> Result<Option<ParsedDescriptor>> {
    let tolerant = loader_tolerant_json(bytes);
    let raw: QuiltModJson = serde_json::from_slice(&tolerant).map_err(|source| Error::Json {
        context: format!("quilt.mod.json in {}", path.display()),
        source,
    })?;
    let loader = raw.quilt_loader;

    let requires = loader
        .depends
        .iter()
        .filter_map(QuiltDependency::requirement)
        .collect();
    let provides = loader
        .provides
        .iter()
        .map(|provide| provide.id().to_owned())
        .collect();
    let jars = loader
        .jars
        .iter()
        .filter_map(|jar| normalize_icon_entry(jar))
        .collect();
    let mut declared: Vec<(String, Option<String>)> = Vec::new();
    for dependency in &loader.depends {
        dependency.collect_required(&mut declared);
    }
    let minecraft_version = declared
        .iter()
        .find(|(id, _)| quilt_dependency_tail(id) == MINECRAFT_DEPENDENCY_ID)
        .and_then(|(_, constraint)| constraint.clone());
    let depends = declared.into_iter().map(|(id, _)| id).collect();

    let (name, description, authors, icon) = match loader.metadata {
        Some(metadata) => (
            metadata.name,
            metadata.description,
            metadata.contributors.into_keys().collect(),
            metadata.icon.and_then(JsonIcon::pick),
        ),
        None => (None, None, Vec::new(), None),
    };

    Ok(Some(ParsedDescriptor {
        metadata: ModMetadata {
            mod_id: loader.id,
            name,
            version: loader.version,
            description,
            authors,
            depends,
            minecraft_version,
            icon,
            loader: ModLoader::Quilt,
            format: MetadataFormat::QuiltModJson,
            requires,
            provides,
            aliases: Vec::new(),
            nested: Vec::new(),
            language_loader: None,
        },
        jars,
    }))
}

/// `mods.toml` 里 `authors` 的两种合法写法。
///
/// Forge 文档给的是逗号分隔的单字符串，但经 architectury 打包的模组会写成 TOML 数组
/// （DistantHorizons 的文件里甚至留了一句注释说明这是被 architectury 逼的），Forge 自己照读不误。
/// 这里必须两种都认：`toml::from_str` 是整份文件一起反序列化，单单一个 authors 字段类型对不上，
/// 整份 mods.toml 连同 modId / 版本 / 描述一起作废，模组在列表里会变成一条没名字的裸文件名。
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum TomlAuthors {
    One(String),
    Many(Vec<String>),
}

#[derive(Debug, Deserialize)]
struct ModsToml {
    /// 文件头的语言加载器。
    #[serde(default, rename = "modLoader")]
    mod_loader: Option<String>,
    #[serde(default)]
    mods: Vec<ModsTomlEntry>,
    /// 顶层作者（部分模组把 authors 写在顶层而非 `[[mods]]` 内）。
    #[serde(default)]
    authors: Option<TomlAuthors>,
    #[serde(default)]
    dependencies: TomlDependencies,
}

/// `mods.toml` 里依赖表的两种写法。两种都认的理由同 [`TomlAuthors`]：认不出的话，整份文件连同 modId 一起作废。
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum TomlDependencies {
    /// `[[dependencies.<modid>]]`：键是「声明这些依赖的那个 mod 的 id」，值是它的依赖数组。
    /// 一个 jar 里塞多个 mod 时会有多组。
    ByMod(BTreeMap<String, Vec<ModsTomlDependency>>),
    /// `[[dependencies]]`：没写是谁的，算主 Mod 的。加载器不认这种写法、启动时不核对，缺了前置要到运行中才报错，
    /// 所以更该由依赖检查指出来。
    Flat(Vec<ModsTomlDependency>),
}

impl Default for TomlDependencies {
    fn default() -> Self {
        Self::ByMod(BTreeMap::new())
    }
}

#[derive(Debug, Deserialize)]
struct ModsTomlDependency {
    #[serde(rename = "modId")]
    mod_id: String,
    /// Forge 老写法。
    #[serde(default)]
    mandatory: Option<bool>,
    /// NeoForge 新写法：`required` / `optional` / `incompatible` / `discouraged`。
    #[serde(default, rename = "type")]
    kind: Option<String>,
    /// Maven 版本区间；NeoForge 侧默认空串表示「任意版本」。
    #[serde(default, rename = "versionRange")]
    version_range: Option<String>,
    /// 生效的一侧：`CLIENT` / `SERVER` / `BOTH`。
    #[serde(default)]
    side: Option<String>,
}

impl ModsTomlDependency {
    /// 只在专用服务端生效的依赖：客户端不加载它，不算客户端必需。
    fn is_server_only(&self) -> bool {
        self.side
            .as_deref()
            .is_some_and(|side| side.eq_ignore_ascii_case("SERVER"))
    }

    /// 是否必需依赖。
    ///
    /// NeoForge 的 `type` 优先（新写法，取值 required/optional/incompatible/discouraged），
    /// 回落到 Forge 的 `mandatory` 布尔；两者都没写时按 NeoForge 文档的默认值 `required` 处理——
    /// 该字段本就非必填，默认即必需。
    fn is_required(&self) -> bool {
        match self.kind.as_deref() {
            Some(kind) => kind.eq_ignore_ascii_case("required"),
            None => self.mandatory.unwrap_or(true),
        }
    }
}

#[derive(Debug, Deserialize)]
struct ModsTomlEntry {
    #[serde(rename = "modId")]
    mod_id: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(default, rename = "displayName")]
    display_name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    authors: Option<TomlAuthors>,
    /// 模组列表界面用的图标文件名，规范要求放在 jar 根目录。
    #[serde(default, rename = "logoFile")]
    logo_file: Option<String>,
    #[serde(default)]
    provides: Vec<String>,
}

fn parse_toml_metadata(
    bytes: &[u8],
    loader: ModLoader,
    format: MetadataFormat,
    path: &Path,
) -> Result<Option<ModMetadata>> {
    // 简介里夹着坏编码的 Mod 照样能玩：1.20.1 的加载器读这份文件时，不是 UTF-8 的字节也是换成替换字符。
    let text = String::from_utf8_lossy(bytes);
    let parsed: ModsToml = toml::from_str(&text).map_err(|source| Error::Toml {
        context: format!("mods.toml in {}", path.display()),
        source,
    })?;

    // 取首个 [[mods]] 作为主模组，其余的 modId 算这个 jar 额外提供的 id。没有条目视为无可用元数据。
    let language_loader = parsed.mod_loader.filter(|declared| {
        !BUILTIN_LANGUAGE_LOADERS
            .iter()
            .any(|builtin| declared.eq_ignore_ascii_case(builtin))
    });
    let top_authors = parsed.authors;
    let dependencies = parsed.dependencies;
    let mut entries = parsed.mods.into_iter();
    let Some(entry) = entries.next() else {
        return Ok(None);
    };
    let provides = entries.map(|other| other.mod_id).collect();
    let authors = split_authors(entry.authors.or(top_authors));

    // 依赖表以「声明方 mod id」为键。个别模组这里的大小写与 [[mods]] 的 modId 对不上（Forge 自身
    // 是精确匹配，这类文件在游戏里其实也不生效），我们放宽成大小写不敏感，尽量把依赖读出来。
    let declared: &[ModsTomlDependency] = match &dependencies {
        TomlDependencies::ByMod(groups) => groups
            .iter()
            .find(|(owner, _)| owner.eq_ignore_ascii_case(&entry.mod_id))
            .map_or(&[], |(_, deps)| deps),
        TomlDependencies::Flat(deps) => deps,
    };
    let minecraft_version = declared
        .iter()
        .find(|dep| dep.mod_id.eq_ignore_ascii_case(MINECRAFT_DEPENDENCY_ID))
        .and_then(|dep| dep.version_range.clone())
        // 空区间等于「任意版本」，等于没说，不如不给。
        .filter(|range| !range.trim().is_empty());
    let depends = declared
        .iter()
        .filter(|dep| dep.is_required())
        .map(|dep| dep.mod_id.clone())
        .collect();
    let requires = declared
        .iter()
        .filter(|dep| dep.is_required() && !dep.is_server_only())
        .map(|dep| ModRequirement {
            id: dep.mod_id.clone(),
            version: dep
                .version_range
                .clone()
                .filter(|range| !range.trim().is_empty()),
        })
        .collect();

    Ok(Some(ModMetadata {
        mod_id: entry.mod_id,
        name: entry.display_name,
        version: entry.version,
        description: entry.description,
        authors,
        depends,
        minecraft_version,
        icon: entry.logo_file.as_deref().and_then(normalize_icon_entry),
        loader,
        format,
        requires,
        provides,
        aliases: entry.provides,
        nested: Vec::new(),
        language_loader,
    }))
}

/// 把 `"作者甲, 作者乙"` 或 `["作者甲", "作者乙"]` 归一成去空白、去空项的作者列表。
fn split_authors(raw: Option<TomlAuthors>) -> Vec<String> {
    let cleaned = |author: &str| -> Option<String> {
        let trimmed = author.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    };
    match raw {
        None => Vec::new(),
        // 字符串形态只能靠逗号猜分隔，作者名里真有逗号也就只能认了——这是这种写法自带的歧义。
        Some(TomlAuthors::One(value)) => value.split(',').filter_map(cleaned).collect(),
        // 数组形态作者已经自己分好了，不再二次切分：再切一刀会把 "Doe, John" 拆成两个人。
        Some(TomlAuthors::Many(list)) => list.iter().filter_map(|a| cleaned(a)).collect(),
    }
}

/// 切换模组启用/禁用状态，返回切换后的新路径。
///
/// 启用即去掉 `.disabled` 后缀，禁用即追加。若已处于目标状态则无操作返回原路径；若目标文件名已存在
/// （同名启用与禁用副本冲突）返回 [`Error::ModStateConflict`]，避免覆盖。
pub async fn set_mod_enabled(path: impl AsRef<Path>, enabled: bool) -> Result<PathBuf> {
    let path = path.as_ref();
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            Error::Base(petalfall_base::Error::Io {
                path: path.to_owned(),
                source: std::io::Error::new(std::io::ErrorKind::InvalidInput, "路径缺少文件名"),
            })
        })?;

    let target_name = if enabled {
        name.strip_suffix(DISABLED_SUFFIX)
            .unwrap_or(name)
            .to_string()
    } else if is_disabled(name) {
        name.to_string()
    } else {
        format!("{name}{DISABLED_SUFFIX}")
    };

    // 已是目标状态：不动，返回原路径。
    if target_name == name {
        return Ok(path.to_owned());
    }

    let target_path = path.with_file_name(&target_name);
    let exists = tokio::fs::try_exists(&target_path)
        .await
        .map_err(|source| {
            Error::Base(petalfall_base::Error::Io {
                path: target_path.clone(),
                source,
            })
        })?;
    if exists {
        return Err(Error::ModStateConflict { path: target_path });
    }

    tokio::fs::rename(path, &target_path)
        .await
        .map_err(|source| {
            Error::Base(petalfall_base::Error::Io {
                path: target_path.clone(),
                source,
            })
        })?;
    Ok(target_path)
}

/// 启用模组（去掉 `.disabled` 后缀）。
pub async fn enable_mod(path: impl AsRef<Path>) -> Result<PathBuf> {
    set_mod_enabled(path, true).await
}

/// 禁用模组（追加 `.disabled` 后缀）。
pub async fn disable_mod(path: impl AsRef<Path>) -> Result<PathBuf> {
    set_mod_enabled(path, false).await
}

#[cfg(test)]
mod tests;
