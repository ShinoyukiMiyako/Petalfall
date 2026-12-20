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
        Error::Zip {
            source: zip::result::ZipError::Io(source),
            ..
        } => source,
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
            Err(source) => return Err(Error::Zip { path: jar, source }),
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
                source,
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
                    source,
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
                source,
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
            source: zip::result::ZipError::Io(source),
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
                source: zip::result::ZipError::Io(source),
            })?;
            Ok(Some(buf))
        }
        Err(zip::result::ZipError::FileNotFound) => Ok(None),
        Err(source) => Err(Error::Zip {
            path: path.to_owned(),
            source,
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
mod tests {
    use super::*;
    use std::io::Write;

    // 大多数用例与实例的加载器无关：以下两个遮住同名的正式函数，按默认的描述文件读。
    async fn scan_mods_dir(dir: impl AsRef<Path>) -> Result<Vec<InstalledMod>> {
        scan_mods_dir_cached(dir, None).await
    }

    async fn scan_mods_dir_cached(
        dir: impl AsRef<Path>,
        cache_path: Option<&Path>,
    ) -> Result<Vec<InstalledMod>> {
        super::scan_mods_dir_cached(dir, cache_path, ForgeDescriptor::default()).await
    }

    /// 用给定条目写一个（deflate 压缩的）jar，读时会走真正的解压路径。
    fn build_jar(path: &Path, entries: &[(&str, &[u8])]) {
        let file = std::fs::File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }

    #[tokio::test]
    async fn parses_fabric_mod_json() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("sodium.jar");
        // 原始 str + as_bytes：byte-string 字面量不允许非 ASCII，这里描述含中文。
        let descriptor = r#"{
            "schemaVersion": 1,
            "id": "sodium",
            "version": "0.5.3",
            "name": "Sodium",
            "description": "渲染优化",
            "authors": ["jellysquid3", {"name": "IMS"}],
            "depends": {
                "fabricloader": ">=0.14.0",
                "minecraft": "~1.20.1",
                "java": ">=17"
            }
        }"#
        .as_bytes();
        build_jar(&jar, &[("fabric.mod.json", descriptor)]);

        let meta = parse_mod_metadata(&jar).await.unwrap().expect("应有元数据");
        assert_eq!(meta.mod_id, "sodium");
        assert_eq!(meta.name.as_deref(), Some("Sodium"));
        assert_eq!(meta.version.as_deref(), Some("0.5.3"));
        assert_eq!(meta.authors, vec!["jellysquid3", "IMS"]);
        assert_eq!(meta.loader, ModLoader::Fabric);
        assert_eq!(meta.format, MetadataFormat::Fabric);
        // BTreeMap 保证字典序，扫描结果稳定。
        assert_eq!(meta.depends, vec!["fabricloader", "java", "minecraft"]);
        assert_eq!(meta.minecraft_version.as_deref(), Some("~1.20.1"));
    }

    #[tokio::test]
    async fn fabric_minecraft_constraint_array_joins_as_or() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("multi.jar");
        let descriptor = br#"{
            "id": "multi",
            "depends": {"minecraft": ["1.20.1", "1.20.2"]}
        }"#;
        build_jar(&jar, &[("fabric.mod.json", descriptor)]);

        let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
        assert_eq!(meta.minecraft_version.as_deref(), Some("1.20.1 || 1.20.2"));
        assert_eq!(meta.depends, vec!["minecraft"]);
    }

    #[tokio::test]
    async fn fabric_without_depends_yields_empty_declarations() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("bare.jar");
        build_jar(&jar, &[("fabric.mod.json", br#"{"id":"bare"}"#)]);

        let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
        assert!(meta.depends.is_empty());
        assert_eq!(meta.minecraft_version, None);
    }

    #[tokio::test]
    async fn parses_forge_mods_toml() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("jei.jar");
        let descriptor = r#"modLoader="javafml"
loaderVersion="[47,)"
license="MIT"

[[mods]]
modId="jei"
version="15.2.0.27"
displayName="Just Enough Items"
authors="mezz"
description="物品查看"

[[dependencies.jei]]
modId="forge"
mandatory=true
versionRange="[47,)"
ordering="NONE"
side="BOTH"

[[dependencies.jei]]
modId="minecraft"
mandatory=true
versionRange="[1.20.1,1.20.2)"

[[dependencies.jei]]
modId="patchouli"
mandatory=false
versionRange="[1.4,)"
"#
        .as_bytes();
        build_jar(&jar, &[("META-INF/mods.toml", descriptor)]);

        let meta = parse_mod_metadata(&jar).await.unwrap().expect("应有元数据");
        assert_eq!(meta.mod_id, "jei");
        assert_eq!(meta.name.as_deref(), Some("Just Enough Items"));
        assert_eq!(meta.version.as_deref(), Some("15.2.0.27"));
        assert_eq!(meta.authors, vec!["mezz"]);
        assert_eq!(meta.loader, ModLoader::Forge);
        assert_eq!(meta.format, MetadataFormat::ForgeToml);
        // mandatory=false 的 patchouli 不进依赖列表，声明顺序保持原样。
        assert_eq!(meta.depends, vec!["forge", "minecraft"]);
        assert_eq!(meta.minecraft_version.as_deref(), Some("[1.20.1,1.20.2)"));
    }

    #[tokio::test]
    async fn neoforge_dependency_type_supersedes_mandatory() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("modern.jar");
        let descriptor = br#"modLoader="javafml"
loaderVersion="[1,)"
license="MIT"

[[mods]]
modId="modern"
version="1.0.0"

[[dependencies.modern]]
modId="neoforge"
type="required"
versionRange="[21.1.0,)"

[[dependencies.modern]]
modId="minecraft"
type="required"
versionRange="[1.21.1,1.22)"

[[dependencies.modern]]
modId="jade"
type="optional"

[[dependencies.modern]]
modId="optifine"
type="incompatible"

[[dependencies.modern]]
modId="fallbackdep"
versionRange="[1,)"
"#;
        build_jar(&jar, &[("META-INF/neoforge.mods.toml", descriptor)]);

        let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
        assert_eq!(meta.loader, ModLoader::NeoForge);
        // type=optional / incompatible 都不算必需；两者都没写时按 NeoForge 默认值 required 收下。
        assert_eq!(meta.depends, vec!["neoforge", "minecraft", "fallbackdep"]);
        assert_eq!(meta.minecraft_version.as_deref(), Some("[1.21.1,1.22)"));
    }

    /// DragonRise: Reforge 的 Forge 版 jar 就是这样：mods.toml 完好，另带一份没展开占位符的 NeoForge 模板。
    #[tokio::test]
    async fn unexpanded_neoforge_template_falls_back_to_mods_toml() {
        let template = br#"modLoader = "javafml"
loaderVersion = "[4,)"
license = "${mod_license}"

[[mods]]
modId = "${mod_id}"
version = "${mod_version}"

[[dependencies.${mod_id}]]
modId = "neoforge"
mandatory = true
versionRange = "${neo_version_range}"
"#;
        let forge = br#"modLoader = "javafml"
loaderVersion = "[47,)"
license = "MIT"

[[mods]]
modId = "dragonrise_reforge"
version = "1.5.1-20261113"
displayName = "DragonRise:Reforge"

[[dependencies."dragonrise_reforge"]]
modId = "superbwarfare"
mandatory = true
versionRange = "[0.8.9,)"
"#;
        let dir = tempfile::tempdir().unwrap();
        let both = dir.path().join("both.jar");
        build_jar(
            &both,
            &[
                (NEOFORGE_DESCRIPTOR, template as &[u8]),
                (FORGE_DESCRIPTOR, forge),
            ],
        );

        let meta = parse_mod_metadata(&both).await.unwrap().unwrap();
        assert_eq!(meta.mod_id, "dragonrise_reforge");
        assert_eq!(meta.name.as_deref(), Some("DragonRise:Reforge"));
        assert_eq!(meta.version.as_deref(), Some("1.5.1-20261113"));
        assert_eq!(meta.loader, ModLoader::Forge);
        assert_eq!(meta.format, MetadataFormat::ForgeToml);
        assert_eq!(meta.depends, vec!["superbwarfare"]);

        // 没有 mods.toml 可读时仍按描述文件损坏报出来。
        let alone = dir.path().join("alone.jar");
        build_jar(&alone, &[(NEOFORGE_DESCRIPTOR, template as &[u8])]);
        let error = parse_mod_metadata(&alone).await.unwrap_err();
        assert!(matches!(error, Error::Toml { .. }), "{error:?}");
    }

    /// 两份描述文件都带的 jar 按实例的加载器取，内嵌的也一样；要看的那份是空文件时取另一份。
    #[tokio::test]
    async fn the_descriptor_of_the_instance_loader_is_preferred() {
        let toml = |id: &str, requires: &str| {
            format!(
                "modLoader=\"javafml\"\nloaderVersion=\"*\"\n[[mods]]\nmodId=\"{id}\"\n[[dependencies.{id}]]\nmodId=\"{requires}\"\n"
            )
        };
        let inner = jar_bytes(&[
            (
                FORGE_DESCRIPTOR,
                toml("inner_forge", "minecraft").as_bytes(),
            ),
            (
                NEOFORGE_DESCRIPTOR,
                toml("inner_neo", "minecraft").as_bytes(),
            ),
        ]);
        let dir = tempfile::tempdir().unwrap();
        build_jar(
            &dir.path().join("both.jar"),
            &[
                (FORGE_DESCRIPTOR, toml("both", "curios").as_bytes()),
                (NEOFORGE_DESCRIPTOR, toml("both", "accessories").as_bytes()),
                (JARJAR_METADATA, br#"{"jars":[{"path":"inner.jar"}]}"#),
                ("inner.jar", &inner),
            ],
        );
        build_jar(
            &dir.path().join("stub.jar"),
            &[
                (FORGE_DESCRIPTOR, b""),
                (NEOFORGE_DESCRIPTOR, toml("stub", "minecraft").as_bytes()),
            ],
        );

        for (descriptor, loader, requires, inner) in [
            (
                ForgeDescriptor::ModsToml,
                ModLoader::Forge,
                "curios",
                "inner_forge",
            ),
            (
                ForgeDescriptor::NeoForgeModsToml,
                ModLoader::NeoForge,
                "accessories",
                "inner_neo",
            ),
        ] {
            let mods = super::scan_mods_dir(dir.path(), descriptor).await.unwrap();
            let both = mods[0].metadata.as_ref().unwrap();
            assert_eq!(both.loader, loader);
            assert_eq!(both.requires, vec![requirement(requires, None)]);
            assert_eq!(both.nested[0].mod_id, inner);
            assert_eq!(mods[1].metadata.as_ref().unwrap().mod_id, "stub");
        }
    }

    /// 缓存按描述文件区分：两份都带的 jar 换了加载器要重读，只有一份的照常命中。
    #[tokio::test]
    async fn cache_reparses_only_jars_with_both_descriptors_for_another_loader() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache.json");
        build_jar(
            &dir.path().join("both.jar"),
            &[
                (FORGE_DESCRIPTOR, b"[[mods]]\nmodId=\"from_forge\"\n"),
                (NEOFORGE_DESCRIPTOR, b"[[mods]]\nmodId=\"from_neoforge\"\n"),
            ],
        );
        build_jar(
            &dir.path().join("single.jar"),
            &[(FORGE_DESCRIPTOR, b"[[mods]]\nmodId=\"single\"\n")],
        );
        let ids = async |descriptor| -> Vec<String> {
            super::scan_mods_dir_cached(dir.path(), Some(&cache), descriptor)
                .await
                .unwrap()
                .into_iter()
                .map(|item| item.metadata.unwrap().mod_id)
                .collect()
        };
        assert_eq!(
            ids(ForgeDescriptor::ModsToml).await,
            ["from_forge", "single"]
        );

        // 在缓存里给 single.jar 改个名：之后读到这个名字，说明它没有重读。
        let text = std::fs::read_to_string(&cache).unwrap();
        std::fs::write(&cache, text.replace("\"single\"", "\"cached\"")).unwrap();
        assert_eq!(
            ids(ForgeDescriptor::NeoForgeModsToml).await,
            ["from_neoforge", "cached"]
        );
    }

    #[tokio::test]
    async fn toml_empty_version_range_is_not_reported_as_constraint() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("anyver.jar");
        let descriptor = br#"modLoader="javafml"
loaderVersion="[1,)"
license="MIT"

[[mods]]
modId="anyver"

[[dependencies.anyver]]
modId="minecraft"
type="required"
versionRange=""
"#;
        build_jar(&jar, &[("META-INF/neoforge.mods.toml", descriptor)]);

        let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
        assert_eq!(meta.depends, vec!["minecraft"]);
        // 空区间等于「任意版本」，不能当成一条真实约束报出去。
        assert_eq!(meta.minecraft_version, None);
    }

    #[tokio::test]
    async fn toml_dependencies_of_other_mods_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("twin.jar");
        // 一个 jar 里两个 mod：只有主 mod（首个 [[mods]]）的依赖组算数。
        // 含中文，用原始 str + as_bytes（byte-string 字面量不允许非 ASCII）。
        let descriptor = r#"modLoader="javafml"
loaderVersion="[1,)"
license="MIT"

[[mods]]
modId="primary"

[[mods]]
modId="secondary"

[[dependencies.primary]]
modId="forge"
mandatory=true
versionRange="[47,)"

[[dependencies.secondary]]
modId="不该被收进来"
mandatory=true
"#
        .as_bytes();
        build_jar(&jar, &[("META-INF/mods.toml", descriptor)]);

        let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
        assert_eq!(meta.mod_id, "primary");
        assert_eq!(meta.depends, vec!["forge"]);
        // 首个之外的 [[mods]] 由同一个 jar 提供。
        assert_eq!(meta.provides, vec!["secondary"]);
    }

    /// Ars Énergistique 的写法：依赖直接写成 `[[dependencies]]`，不带 Mod id。
    #[tokio::test]
    async fn toml_dependencies_without_an_owner_belong_to_the_main_mod() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("arseng.jar");
        build_jar(
            &jar,
            &[(
                NEOFORGE_DESCRIPTOR,
                b"modLoader=\"javafml\"\nloaderVersion=\"[1,)\"\n[[mods]]\nmodId=\"arseng\"\nversion=\"2.1.1-beta\"\n[[dependencies]]\nmodId=\"ae2\"\nversionRange=\"[19,)\"\n[[dependencies]]\nmodId=\"ars_nouveau\"\nversionRange=\"[5.2,)\"\n",
            )],
        );

        let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
        assert_eq!(meta.mod_id, "arseng");
        assert_eq!(meta.version.as_deref(), Some("2.1.1-beta"));
        assert_eq!(
            meta.requires,
            vec![
                requirement("ae2", Some("[19,)")),
                requirement("ars_nouveau", Some("[5.2,)")),
            ]
        );
    }

    #[tokio::test]
    async fn toml_mod_loader_is_kept_unless_the_loader_ships_it() {
        let dir = tempfile::tempdir().unwrap();
        // Inventory Profiles Next 的写法：只在文件头写语言加载器，依赖表里没有 kotlinforforge。
        let kotlin = dir.path().join("inventoryprofilesnext.jar");
        build_jar(
            &kotlin,
            &[(
                "META-INF/mods.toml",
                b"modLoader=\"kotlinforforge\"\nloaderVersion=\"[4,)\"\n[[mods]]\nmodId=\"inventoryprofilesnext\"\n",
            )],
        );
        let java = dir.path().join("plain.jar");
        build_jar(
            &java,
            &[(
                "META-INF/neoforge.mods.toml",
                b"modLoader=\"javafml\"\nloaderVersion=\"[1,)\"\n[[mods]]\nmodId=\"plain\"\n",
            )],
        );

        let meta = parse_mod_metadata(&kotlin).await.unwrap().unwrap();
        assert_eq!(meta.language_loader.as_deref(), Some("kotlinforforge"));
        assert!(meta.requires.is_empty());
        let meta = parse_mod_metadata(&java).await.unwrap().unwrap();
        assert_eq!(meta.language_loader, None);
    }

    /// authors 写成 TOML 数组的 Forge 模组（architectury 打包出来的都是这样，
    /// 整合包里的 DistantHorizons 就是真实样本）。
    ///
    /// 断言刻意不止看 authors：这个字段类型对不上时 serde 会让整份文件反序列化失败，
    /// 于是 modId / 版本 / 描述 / 依赖全部一起丢，模组在列表里只剩一个裸文件名。
    /// 把整份元数据都钉住，才是这条回归真正要守的东西。
    #[tokio::test]
    async fn parses_forge_mods_toml_with_array_authors() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("distanthorizons.jar");
        let descriptor = r#"modLoader = "javafml"
loaderVersion = "*"
license = "LGPL"

[[mods]]
    modId = "distanthorizons"
    version = "2.4.5-b"
    displayName = "Distant Horizons"
    authors = ["James Seibel", " Leonardo Amato ", "", "coolGi"]
    description = "远景渲染"

[[dependencies.distanthorizons]]
    modId = "forge"
    mandatory = true
    versionRange = "[0,)"

[[dependencies.distanthorizons]]
    modId = "minecraft"
    mandatory = true
    versionRange = "[1.20, 1.20.1,)"

[[dependencies.distanthorizons]]
    modId = "oculus"
    mandatory = false
    versionRange = "[1.8.0,)"
"#
        .as_bytes();
        build_jar(&jar, &[("META-INF/mods.toml", descriptor)]);

        let meta = parse_mod_metadata(&jar).await.unwrap().expect("应有元数据");
        assert_eq!(meta.mod_id, "distanthorizons");
        assert_eq!(meta.name.as_deref(), Some("Distant Horizons"));
        assert_eq!(meta.version.as_deref(), Some("2.4.5-b"));
        assert_eq!(meta.description.as_deref(), Some("远景渲染"));
        // 首尾空白剪掉、空串丢掉；已经分好的条目不再按逗号二次切分。
        assert_eq!(
            meta.authors,
            vec!["James Seibel", "Leonardo Amato", "coolGi"]
        );
        assert_eq!(meta.minecraft_version.as_deref(), Some("[1.20, 1.20.1,)"));
        // oculus 是 mandatory=false，不该进必需依赖。
        assert_eq!(meta.depends, vec!["forge", "minecraft"]);
        assert_eq!(meta.loader, ModLoader::Forge);
        assert_eq!(meta.format, MetadataFormat::ForgeToml);
    }

    /// 数组元素自带逗号时按一个人算，不再切开——与字符串形态的逗号语义刻意不同。
    #[tokio::test]
    async fn array_authors_keep_commas_inside_one_entry() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("comma.jar");
        let descriptor = br#"modLoader="javafml"
loaderVersion="*"

[[mods]]
modId="comma"
authors=["Doe, John", "Ada"]
"#;
        build_jar(&jar, &[("META-INF/mods.toml", descriptor)]);

        let meta = parse_mod_metadata(&jar).await.unwrap().expect("应有元数据");
        assert_eq!(meta.authors, vec!["Doe, John", "Ada"]);
    }

    #[tokio::test]
    async fn parses_neoforge_mods_toml_with_multiple_authors() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("jade.jar");
        let descriptor = br#"modLoader="javafml"
loaderVersion="[1,)"
license="MIT"

[[mods]]
modId="jade"
version="11.6.0"
displayName="Jade"
authors="Snownee, TrainGuys"
"#;
        build_jar(&jar, &[("META-INF/neoforge.mods.toml", descriptor)]);

        let meta = parse_mod_metadata(&jar).await.unwrap().expect("应有元数据");
        assert_eq!(meta.mod_id, "jade");
        assert_eq!(meta.name.as_deref(), Some("Jade"));
        assert_eq!(meta.version.as_deref(), Some("11.6.0"));
        assert_eq!(meta.authors, vec!["Snownee", "TrainGuys"]);
        assert_eq!(meta.loader, ModLoader::NeoForge);
        assert_eq!(meta.format, MetadataFormat::NeoForgeToml);
    }

    #[tokio::test]
    async fn parses_quilt_mod_json() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("quiltmod.jar");
        let descriptor = r#"{
            "schema_version": 1,
            "quilt_loader": {
                "group": "com.example",
                "id": "example_mod",
                "version": "1.2.3",
                "metadata": {
                    "name": "Example Mod",
                    "description": "示例模组",
                    "contributors": {"Alice": "Owner", "Bob": ["Author"]}
                },
                "depends": [
                    "quilt_base",
                    {"id": "quilt_loader", "versions": ">=0.17.0"},
                    {"id": "minecraft", "versions": ">=1.20.1"},
                    {"id": "jade", "versions": "*", "optional": true}
                ]
            }
        }"#
        .as_bytes();
        build_jar(&jar, &[("quilt.mod.json", descriptor)]);

        let meta = parse_mod_metadata(&jar).await.unwrap().expect("应有元数据");
        assert_eq!(meta.mod_id, "example_mod");
        assert_eq!(meta.name.as_deref(), Some("Example Mod"));
        assert_eq!(meta.version.as_deref(), Some("1.2.3"));
        assert_eq!(meta.description.as_deref(), Some("示例模组"));
        assert_eq!(meta.authors, vec!["Alice", "Bob"]);
        assert_eq!(meta.loader, ModLoader::Quilt);
        assert_eq!(meta.format, MetadataFormat::QuiltModJson);
        // optional 的 jade 被跳过，裸串与详细对象都收下。
        assert_eq!(
            meta.depends,
            vec!["quilt_base", "quilt_loader", "minecraft"]
        );
        assert_eq!(meta.minecraft_version.as_deref(), Some(">=1.20.1"));
    }

    #[tokio::test]
    async fn quilt_handles_group_prefixed_ids_and_nested_alternatives() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("nested.jar");
        let descriptor = br#"{
            "quilt_loader": {
                "group": "com.example",
                "id": "nested",
                "version": "0.1.0",
                "depends": [
                    [{"id": "org.quiltmc:quilt_base"}, "fabric"],
                    {"id": "com.mojang:minecraft", "versions": {"any": [">=1.20", "<1.21"]}}
                ]
            }
        }"#;
        build_jar(&jar, &[("quilt.mod.json", descriptor)]);

        let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
        // 嵌套「任选其一」组被拉平，id 原样保留（含 maven group 前缀）。
        assert_eq!(
            meta.depends,
            vec!["org.quiltmc:quilt_base", "fabric", "com.mojang:minecraft"]
        );
        // 带 group 前缀也能认出是 minecraft，但 {any:[...]} 对象压不成一句话，不编。
        assert_eq!(meta.minecraft_version, None);
        assert_eq!(meta.name, None);
        assert!(meta.authors.is_empty());
        // 必需依赖去掉 group 前缀；「任选其一」的组装了哪个都行，不逐个当成必需。
        assert_eq!(
            meta.requires,
            vec![ModRequirement {
                id: "minecraft".to_owned(),
                version: None,
            }]
        );
    }

    #[tokio::test]
    async fn quilt_descriptor_wins_over_fabric_compat_shim() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("dual.jar");
        build_jar(
            &jar,
            &[
                (
                    "fabric.mod.json",
                    br#"{"id":"dual_fabric","name":"Dual"}"# as &[u8],
                ),
                (
                    "quilt.mod.json",
                    br#"{"quilt_loader":{"group":"com.example","id":"dual","version":"1.0.0"}}"#,
                ),
            ],
        );

        let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
        assert_eq!(meta.mod_id, "dual");
        assert_eq!(meta.loader, ModLoader::Quilt);
        assert_eq!(meta.format, MetadataFormat::QuiltModJson);
    }

    #[test]
    fn old_metadata_json_without_new_fields_still_loads() {
        // 卷宗/缓存里可能躺着新增字段之前写下的数据，serde default 必须兜住。
        let legacy = serde_json::json!({
            "mod_id": "sodium",
            "name": "Sodium",
            "version": "0.5.3",
            "description": null,
            "authors": ["jellysquid3"],
            "loader": "fabric",
            "format": "fabric"
        });
        let meta: ModMetadata = serde_json::from_value(legacy).unwrap();
        assert_eq!(meta.mod_id, "sodium");
        assert!(meta.depends.is_empty());
        assert_eq!(meta.minecraft_version, None);
        assert_eq!(meta.icon, None);
        assert_eq!(meta.format, MetadataFormat::Fabric);
    }

    #[tokio::test]
    async fn fabric_icon_path_and_sized_map_are_both_read() {
        let dir = tempfile::tempdir().unwrap();
        let single = dir.path().join("single.jar");
        build_jar(
            &single,
            &[(
                "fabric.mod.json",
                br#"{"id":"single","icon":"assets/single/icon.png"}"#,
            )],
        );
        let meta = parse_mod_metadata(&single).await.unwrap().unwrap();
        assert_eq!(meta.icon.as_deref(), Some("assets/single/icon.png"));

        // 映射形态取数字尺寸最大的那张；数字比较而不是字典序（"128" 在字典序里小于 "64"）。
        let sized = dir.path().join("sized.jar");
        build_jar(
            &sized,
            &[(
                "fabric.mod.json",
                br#"{"id":"sized","icon":{"64":"a/64.png","128":"/a/128.png","16":"a/16.png"}}"#,
            )],
        );
        let meta = parse_mod_metadata(&sized).await.unwrap().unwrap();
        assert_eq!(meta.icon.as_deref(), Some("a/128.png"));

        let blank = dir.path().join("blank.jar");
        build_jar(
            &blank,
            &[("fabric.mod.json", br#"{"id":"blank","icon":"  "}"#)],
        );
        assert_eq!(
            parse_mod_metadata(&blank).await.unwrap().unwrap().icon,
            None
        );
    }

    #[tokio::test]
    async fn quilt_and_toml_icons_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let quilt = dir.path().join("q.jar");
        build_jar(
            &quilt,
            &[(
                "quilt.mod.json",
                br#"{"quilt_loader":{"id":"q","metadata":{"icon":"./assets/q/icon.png"}}}"#,
            )],
        );
        assert_eq!(
            parse_mod_metadata(&quilt)
                .await
                .unwrap()
                .unwrap()
                .icon
                .as_deref(),
            Some("assets/q/icon.png")
        );

        let forge = dir.path().join("f.jar");
        build_jar(
            &forge,
            &[(
                "META-INF/mods.toml",
                b"modLoader=\"javafml\"\nloaderVersion=\"*\"\n[[mods]]\nmodId=\"f\"\nlogoFile=\"f_logo.png\"\n",
            )],
        );
        assert_eq!(
            parse_mod_metadata(&forge)
                .await
                .unwrap()
                .unwrap()
                .icon
                .as_deref(),
            Some("f_logo.png")
        );
    }

    #[tokio::test]
    async fn read_jar_entry_returns_bytes_none_for_missing_and_non_zip() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("icon.jar");
        build_jar(&jar, &[("assets/x/icon.png", b"\x89PNGfake")]);
        assert_eq!(
            read_jar_entry(&jar, "assets/x/icon.png").await.unwrap(),
            Some(b"\x89PNGfake".to_vec())
        );
        assert_eq!(
            read_jar_entry(&jar, "assets/x/none.png").await.unwrap(),
            None
        );

        let not_zip = dir.path().join("plain.jar");
        std::fs::write(&not_zip, b"plain").unwrap();
        assert_eq!(read_jar_entry(&not_zip, "a.png").await.unwrap(), None);

        // jar 本身不存在是真实 IO 故障，不能伪装成「没有图标」。
        let missing = dir.path().join("ghost.jar");
        assert!(matches!(
            read_jar_entry(&missing, "a.png").await.unwrap_err(),
            Error::Base(petalfall_base::Error::Io { .. })
        ));
    }

    #[test]
    fn unix_millis_keeps_sign_for_times_before_epoch() {
        let epoch = std::time::UNIX_EPOCH;
        assert_eq!(unix_millis(epoch), 0);
        assert_eq!(
            unix_millis(epoch + std::time::Duration::from_millis(1_500)),
            1_500
        );
        assert_eq!(
            unix_millis(epoch - std::time::Duration::from_millis(1_500)),
            -1_500
        );
    }

    #[tokio::test]
    async fn jar_without_descriptor_yields_none() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("nolib.jar");
        build_jar(&jar, &[("com/example/Lib.class", b"not-metadata")]);
        assert!(parse_mod_metadata(&jar).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn non_zip_file_yields_none() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("garbage.jar");
        tokio::fs::write(&jar, b"this is not a zip").await.unwrap();
        assert!(parse_mod_metadata(&jar).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn malformed_fabric_descriptor_errors() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("broken.jar");
        build_jar(&jar, &[("fabric.mod.json", b"{ this is not json ")]);
        let err = parse_mod_metadata(&jar).await.unwrap_err();
        assert!(matches!(err, Error::Json { .. }));
    }

    /// 三段 description 取自真实 Mod：源码或 gradle.properties 里写的是合法的 `\n`，构建时展开成了
    /// 真换行，jar 里的 fabric.mod.json 因此带裸换行，Fabric Loader 照常加载。
    #[tokio::test]
    async fn scan_reads_real_descriptors_with_raw_newlines() {
        let dir = tempfile::tempdir().unwrap();
        let cases = [
            (
                "BetterGrassify.jar",
                "bettergrass",
                "Gamers can finally touch grass!?\nOptiFine's Fancy and Fast better grass for \
                 Fabric!",
            ),
            (
                "entity_model_features.jar",
                "entity_model_features",
                "This is an expansion of the ETF mod, it adds support for OptiFine format Custom \
                 Entity Model (CEM) resource packs.\nWhile still allowing you to disable this to \
                 use a different model mod :)",
            ),
            (
                "entity_texture_features.jar",
                "entity_texture_features",
                "Adds support for resource-pack driven features for entity textures including \
                 some OptiFine features\nSupports OptiFine:\n - Random & Custom textures\n - \
                 Emissive textures\nWith more features such as:\n - Blinking textures\n - Player \
                 Skin support",
            ),
        ];
        for (file_name, id, description) in cases {
            // description 不做 JSON 转义：字符串里的换行写进文件就是裸字节，与 jar 里的形态一致。
            let descriptor = format!(
                r#"{{
  "schemaVersion": 1,
  "id": "{id}",
  "version": "1.0.0",
  "description": "{description}",
  "authors": [{{"name": "Traben", "contact": {{"homepage": "https://example.invalid"}}}}],
  "depends": {{"minecraft": ">=1.21"}}
}}"#
            );
            build_jar(
                &dir.path().join(file_name),
                &[("fabric.mod.json", descriptor.as_bytes())],
            );
        }

        let mods = scan_mods_dir(dir.path()).await.unwrap();

        assert_eq!(mods.len(), cases.len());
        for ((file_name, id, description), listed) in cases.iter().zip(&mods) {
            assert_eq!(listed.file_name, *file_name);
            let meta = listed
                .metadata
                .as_ref()
                .expect("Loader 能加载就不该无元数据");
            assert_eq!(meta.mod_id, *id);
            assert_eq!(meta.description.as_deref(), Some(*description));
            // description 之后的字段也读到了，说明裸换行没有打乱后面的解析。
            assert_eq!(meta.authors, vec!["Traben"]);
            assert_eq!(meta.minecraft_version.as_deref(), Some(">=1.21"));
        }
    }

    #[tokio::test]
    async fn quilt_description_with_raw_newline_parses() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("multiline.jar");
        let descriptor = r#"{
            "quilt_loader": {
                "id": "multiline",
                "version": "1.0.0",
                "metadata": {
                    "name": "Multiline",
                    "description": "第一行
第二行"
                },
                "depends": [{"id": "minecraft", "versions": ">=1.21"}]
            }
        }"#
        .as_bytes();
        build_jar(&jar, &[("quilt.mod.json", descriptor)]);

        let meta = parse_mod_metadata(&jar).await.unwrap().expect("应有元数据");
        assert_eq!(meta.mod_id, "multiline");
        assert_eq!(meta.description.as_deref(), Some("第一行\n第二行"));
        assert_eq!(meta.minecraft_version.as_deref(), Some(">=1.21"));
    }

    /// 解析一份描述文件，`literal` 是 description 两个引号之间的原始内容，返回解析出的值。
    fn description_of_literal(literal: &str) -> Option<String> {
        let descriptor = format!(r#"{{"id":"probe","description":"{literal}","name":"after"}}"#);
        let meta = parse_fabric_metadata(descriptor.as_bytes(), Path::new("probe.jar"))
            .unwrap_or_else(|error| panic!("{literal:?} 应当能解析: {error}"))
            .expect("应有元数据")
            .metadata;
        // 字符串之后的字段还读得到，才说明字符串的边界没有判错。
        assert_eq!(meta.name.as_deref(), Some("after"));
        meta.description
    }

    #[test]
    fn string_lexing_matches_loader_tolerance() {
        let cases = [
            ("回车换行", "a\r\nb", "a\r\nb"),
            ("制表符", "a\tb", "a\tb"),
            ("多字节字符紧贴裸换行", "落樱\n花瓣", "落樱\n花瓣"),
            ("单引号转义", r"It\'s", "It's"),
            ("反斜杠接换行", "a\\\nb", "a\nb"),
            ("转义的反斜杠后是裸换行", "a\\\\\nb", "a\\\nb"),
            (
                "转义的引号后是裸换行",
                "say \\\"hi\\\"\ndone",
                "say \"hi\"\ndone",
            ),
            ("合法转义原样解读", "a\\nb\\tc\\u00e9\\/", "a\nb\tcé/"),
        ];
        for (label, literal, expected) in cases {
            assert_eq!(
                description_of_literal(literal).as_deref(),
                Some(expected),
                "{label}"
            );
        }
    }

    #[test]
    fn every_control_character_survives_as_its_own_value() {
        for code in 0x00..=0x1F_u8 {
            let control = char::from(code);
            let expected = format!("a{control}b");
            assert_eq!(
                description_of_literal(&expected).as_deref(),
                Some(expected.as_str()),
                "控制字符 U+{code:04X}"
            );
        }
    }

    /// 随机拼出带各种裸字节与转义的字符串，解析结果必须逐字等于拼接时记下的值。种子固定，失败可复现。
    #[test]
    fn randomized_string_literals_round_trip() {
        let fragments = [
            ("\n", "\n"),
            ("\r\n", "\r\n"),
            ("\t", "\t"),
            ("\u{1}", "\u{1}"),
            ("\\\\", "\\"),
            ("\\\"", "\""),
            ("\\'", "'"),
            ("\\\n", "\n"),
            ("\\n", "\n"),
            ("\\u0041", "A"),
            ("落", "落"),
            ("a", "a"),
            ("{", "{"),
            ("//", "//"),
        ];
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = move |bound: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            usize::try_from(state % u64::try_from(bound).unwrap()).unwrap()
        };
        for _ in 0..500 {
            let mut literal = String::new();
            let mut expected = String::new();
            for _ in 0..next(40) {
                let (raw, value) = fragments[next(fragments.len())];
                literal.push_str(raw);
                expected.push_str(value);
            }
            assert_eq!(
                description_of_literal(&literal).as_deref(),
                Some(expected.as_str()),
                "{literal:?}"
            );
        }
    }

    #[test]
    fn leading_bom_is_skipped_once_like_the_loader() {
        let meta = parse_fabric_metadata(b"\xEF\xBB\xBF{\"id\":\"bom\"}", Path::new("bom.jar"))
            .unwrap()
            .expect("应有元数据")
            .metadata;
        assert_eq!(meta.mod_id, "bom");
    }

    /// 容忍只放到 Loader 也放行的那几处：这些写法 Loader 同样拒绝，字段也照旧严格，一律是 JSON 错误。
    #[test]
    fn everything_else_stays_strict() {
        let cases: [(&str, &[u8]); 16] = [
            ("尾逗号", br#"{"id":"x",}"#),
            ("块注释", b"{\"id\":\"x\" /* c */}"),
            ("行注释", b"{\"id\":\"x\" // c\n}"),
            ("单引号串", br"{'id':'x'}"),
            ("无引号键", br#"{id:"x"}"#),
            ("字符串外的控制字符", b"{\"id\":\"x\"\x01}"),
            ("未闭合的字符串", b"{\"id\":\"x"),
            ("反斜杠收尾", b"{\"id\":\"x\\"),
            ("未知转义", br#"{"id":"\q"}"#),
            ("反斜杠接制表符", b"{\"id\":\"a\\\tb\"}"),
            ("反斜杠接回车", b"{\"id\":\"a\\\rb\"}"),
            ("残缺的 unicode 转义", br#"{"id":"\u12"}"#),
            ("两个 BOM", b"\xEF\xBB\xBF\xEF\xBB\xBF{\"id\":\"x\"}"),
            ("缺 id", b"{\"description\":\"a\nb\"}"),
            ("id 类型不对", br#"{"id":1}"#),
            (
                "description 类型不对",
                b"{\"id\":\"x\",\"description\":[\"a\nb\"]}",
            ),
        ];
        for (label, descriptor) in cases {
            let outcome = parse_fabric_metadata(descriptor, Path::new("strict.jar"));
            assert!(
                matches!(outcome, Err(Error::Json { .. })),
                "{label}: {outcome:?}"
            );
        }
    }

    #[tokio::test]
    async fn scan_detects_enabled_and_disabled_and_skips_non_jar() {
        let dir = tempfile::tempdir().unwrap();
        let mods = dir.path();
        build_jar(
            &mods.join("sodium.jar"),
            &[("fabric.mod.json", br#"{"id":"sodium","name":"Sodium"}"#)],
        );
        build_jar(
            &mods.join("lithium.jar.disabled"),
            &[("fabric.mod.json", br#"{"id":"lithium","name":"Lithium"}"#)],
        );
        tokio::fs::write(mods.join("readme.txt"), b"hi")
            .await
            .unwrap();

        let scanned = scan_mods_dir(mods).await.unwrap();
        assert_eq!(scanned.len(), 2);
        // 大小随目录枚举一并带出，与磁盘上的真实字节数一致。
        assert_eq!(
            scanned[1].size,
            std::fs::metadata(mods.join("sodium.jar")).unwrap().len()
        );
        assert!(scanned[1].size > 0);
        // 按文件名排序：lithium.jar.disabled 在 sodium.jar 前。
        assert_eq!(scanned[0].file_name, "lithium.jar.disabled");
        assert!(!scanned[0].enabled);
        assert_eq!(scanned[0].metadata.as_ref().unwrap().mod_id, "lithium");
        assert_eq!(scanned[1].file_name, "sodium.jar");
        assert!(scanned[1].enabled);
    }

    #[tokio::test]
    async fn disable_then_enable_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("sodium.jar");
        build_jar(&jar, &[("fabric.mod.json", br#"{"id":"sodium"}"#)]);

        let disabled = disable_mod(&jar).await.unwrap();
        assert_eq!(disabled.file_name().unwrap(), "sodium.jar.disabled");
        assert!(!tokio::fs::try_exists(&jar).await.unwrap());
        assert!(tokio::fs::try_exists(&disabled).await.unwrap());

        let enabled = enable_mod(&disabled).await.unwrap();
        assert_eq!(enabled, jar);
        assert!(tokio::fs::try_exists(&jar).await.unwrap());
    }

    #[tokio::test]
    async fn enabling_already_enabled_is_noop() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("sodium.jar");
        build_jar(&jar, &[("fabric.mod.json", br#"{"id":"sodium"}"#)]);
        let same = enable_mod(&jar).await.unwrap();
        assert_eq!(same, jar);
    }

    #[tokio::test]
    async fn disable_conflict_when_target_exists() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("sodium.jar");
        let disabled = dir.path().join("sodium.jar.disabled");
        build_jar(&jar, &[("fabric.mod.json", br#"{"id":"sodium"}"#)]);
        build_jar(&disabled, &[("fabric.mod.json", br#"{"id":"sodium"}"#)]);

        let err = disable_mod(&jar).await.unwrap_err();
        match err {
            Error::ModStateConflict { path } => {
                assert_eq!(path.file_name().unwrap(), "sodium.jar.disabled")
            }
            other => panic!("期望 ModStateConflict，得到 {other:?}"),
        }
        // 原文件仍在（未被覆盖）。
        assert!(tokio::fs::try_exists(&jar).await.unwrap());
    }

    // ===== 元数据缓存 =====

    /// 把 jar 的内容换成另一个 mod id，并强制改掉修改时间，模拟「玩家换了个版本」。
    ///
    /// 直接写 mtime 而不是 sleep：判据是毫秒级的，靠等待既慢又会在快盘上偶发同毫秒。
    fn rewrite_jar_with_mtime(path: &Path, mod_id: &str, mtime: std::time::SystemTime) {
        build_jar(
            path,
            &[(
                "fabric.mod.json",
                format!(r#"{{"id":"{mod_id}"}}"#).as_bytes(),
            )],
        );
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(mtime).unwrap();
    }

    fn epoch_plus(secs: u64) -> std::time::SystemTime {
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs)
    }

    #[tokio::test]
    async fn cache_file_is_written_and_reused_without_reopening_jars() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache.json");
        let jar = dir.path().join("sodium.jar");
        rewrite_jar_with_mtime(&jar, "sodium", epoch_plus(1_000));

        let first = scan_mods_dir_cached(dir.path(), Some(&cache))
            .await
            .unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].metadata.as_ref().unwrap().mod_id, "sodium");
        assert!(cache.exists(), "首轮扫描必须落下缓存文件");

        // 把 jar 替换成一个根本打不开的空文件，但保持大小与 mtime 不变——判据没变就该吃缓存。
        // 若缓存失效，这里只会得到 metadata: None，断言立刻挂掉。
        let stamp = std::fs::metadata(&jar).unwrap();
        let (size, mtime) = (stamp.len(), stamp.modified().unwrap());
        std::fs::write(&jar, vec![0_u8; size as usize]).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&jar)
            .unwrap()
            .set_modified(mtime)
            .unwrap();

        let second = scan_mods_dir_cached(dir.path(), Some(&cache))
            .await
            .unwrap();
        assert_eq!(
            second[0].metadata.as_ref().unwrap().mod_id,
            "sodium",
            "判据未变时必须复用缓存，而不是重开 zip"
        );
    }

    #[tokio::test]
    async fn cache_misses_when_mtime_changes() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache.json");
        let jar = dir.path().join("mod.jar");

        rewrite_jar_with_mtime(&jar, "before", epoch_plus(1_000));
        let first = scan_mods_dir_cached(dir.path(), Some(&cache))
            .await
            .unwrap();
        assert_eq!(first[0].metadata.as_ref().unwrap().mod_id, "before");

        // 同一个文件名，换内容也换修改时间：必须重新解析，读出新的 mod id。
        rewrite_jar_with_mtime(&jar, "after", epoch_plus(2_000));
        let second = scan_mods_dir_cached(dir.path(), Some(&cache))
            .await
            .unwrap();
        assert_eq!(
            second[0].metadata.as_ref().unwrap().mod_id,
            "after",
            "修改时间变了就必须重新解析，不能吃旧缓存"
        );
    }

    #[tokio::test]
    async fn cache_drops_entries_for_deleted_jars() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache.json");
        let keep = dir.path().join("keep.jar");
        let gone = dir.path().join("gone.jar");
        rewrite_jar_with_mtime(&keep, "keep", epoch_plus(1_000));
        rewrite_jar_with_mtime(&gone, "gone", epoch_plus(1_000));

        scan_mods_dir_cached(dir.path(), Some(&cache))
            .await
            .unwrap();
        std::fs::remove_file(&gone).unwrap();
        let after = scan_mods_dir_cached(dir.path(), Some(&cache))
            .await
            .unwrap();
        assert_eq!(after.len(), 1);

        let persisted: ModMetadataCache =
            serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
        assert!(
            persisted.entries.contains_key("keep.jar"),
            "还在的 jar 必须留在缓存里"
        );
        assert!(
            !persisted.entries.contains_key("gone.jar"),
            "已删除的 jar 不该继续占着缓存"
        );
    }

    #[tokio::test]
    async fn corrupt_cache_falls_back_to_full_parse() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache.json");
        std::fs::write(&cache, b"{ this is not json").unwrap();
        let jar = dir.path().join("mod.jar");
        rewrite_jar_with_mtime(&jar, "sodium", epoch_plus(1_000));

        let mods = scan_mods_dir_cached(dir.path(), Some(&cache))
            .await
            .unwrap();
        assert_eq!(
            mods[0].metadata.as_ref().unwrap().mod_id,
            "sodium",
            "缓存损坏只该退化成全量重解析，不该让整份列表报错"
        );
        // 坏缓存已被本轮结果覆盖。
        let rebuilt: ModMetadataCache =
            serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
        assert!(rebuilt.entries.contains_key("mod.jar"));
        assert_eq!(rebuilt.schema, CACHE_SCHEMA);
    }

    #[tokio::test]
    async fn cache_with_stale_schema_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache.json");
        let jar = dir.path().join("mod.jar");
        rewrite_jar_with_mtime(&jar, "fresh", epoch_plus(1_000));
        let meta = std::fs::metadata(&jar).unwrap();
        // 判据与磁盘完全一致、但格式版本过期的缓存：内容必须被无视，否则会读出缓存里的旧 mod id。
        let stale = serde_json::json!({
            "schema": 0,
            "entries": {
                "mod.jar": {
                    "stamp": {"size": meta.len(), "mtime_ms": 1_000_000},
                    "metadata": {
                        "mod_id": "stale", "name": null, "version": null, "description": null,
                        "authors": [], "loader": "fabric", "format": "fabric"
                    }
                }
            }
        });
        std::fs::write(&cache, serde_json::to_vec(&stale).unwrap()).unwrap();

        let mods = scan_mods_dir_cached(dir.path(), Some(&cache))
            .await
            .unwrap();
        assert_eq!(mods[0].metadata.as_ref().unwrap().mod_id, "fresh");
    }

    /// 严格解析时代把带裸换行的 jar 判成无元数据缓存了下来。jar 没变，判据就一直命中，
    /// 放宽解析后已有用户的这些 Mod 只能靠缓存版本作废才读得出来。
    #[tokio::test]
    async fn parse_failure_cached_before_tolerance_is_reparsed() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache.json");
        let jar = dir.path().join("emf.jar");
        build_jar(
            &jar,
            &[(
                "fabric.mod.json",
                b"{\"id\":\"entity_model_features\",\"description\":\"a\nb\"}",
            )],
        );
        std::fs::File::options()
            .write(true)
            .open(&jar)
            .unwrap()
            .set_modified(epoch_plus(1_000))
            .unwrap();
        // schema 写死成放宽之前的 1，不引用常量：这个用例保护的就是这次版本提升。
        let legacy = serde_json::json!({
            "schema": 1,
            "entries": {
                "emf.jar": {
                    "stamp": {"size": std::fs::metadata(&jar).unwrap().len(), "mtime_ms": 1_000_000},
                    "metadata": null
                }
            }
        });
        std::fs::write(&cache, serde_json::to_vec(&legacy).unwrap()).unwrap();

        let mods = scan_mods_dir_cached(dir.path(), Some(&cache))
            .await
            .unwrap();

        let meta = mods[0]
            .metadata
            .as_ref()
            .expect("旧缓存里的失败结果不能再命中");
        assert_eq!(meta.mod_id, "entity_model_features");
        assert_eq!(meta.description.as_deref(), Some("a\nb"));
        let persisted: ModMetadataCache =
            serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
        assert_eq!(persisted.schema, CACHE_SCHEMA);
        assert!(persisted.entries["emf.jar"].metadata.is_some());
    }

    /// 文件一时打不开（被别的程序独占）：本轮按无元数据列出，但不写进缓存，下一轮重新解析。
    #[cfg(windows)]
    #[tokio::test]
    async fn transient_open_failure_is_not_cached_and_retried_next_scan() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache.json");
        rewrite_jar_with_mtime(&dir.path().join("ok.jar"), "ok", epoch_plus(1_000));
        let locked = dir.path().join("locked.jar");
        rewrite_jar_with_mtime(&locked, "locked", epoch_plus(1_000));

        // 不放行任何共享：扫描时的打开以共享冲突失败，正是杀毒或别的启动器占着文件时的样子。
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&locked)
            .unwrap();
        let first = scan_mods_dir_cached(dir.path(), Some(&cache))
            .await
            .unwrap();
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].file_name, "locked.jar");
        assert!(first[0].metadata.is_none(), "打不开的这一轮按无元数据列出");
        assert_eq!(first[1].metadata.as_ref().unwrap().mod_id, "ok");
        let persisted: ModMetadataCache =
            serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
        assert!(persisted.entries.contains_key("ok.jar"));
        assert!(
            !persisted.entries.contains_key("locked.jar"),
            "瞬时的读盘失败不能当成「没有元数据」缓存下来"
        );

        drop(held);
        let second = scan_mods_dir_cached(dir.path(), Some(&cache))
            .await
            .unwrap();
        assert_eq!(
            second[0].metadata.as_ref().unwrap().mod_id,
            "locked",
            "文件能打开之后的下一轮必须重新解析"
        );
        let persisted: ModMetadataCache =
            serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
        assert_eq!(
            persisted.entries["locked.jar"]
                .metadata
                .as_ref()
                .map(|m| m.mod_id.as_str()),
            Some("locked")
        );
    }

    /// 描述文件本身坏了（同一份字节每次都解析失败）：照旧缓存成「无元数据」，不每轮都重开 zip。
    #[tokio::test]
    async fn deterministic_descriptor_corruption_is_still_cached() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache.json");
        let broken = dir.path().join("broken.jar");
        build_jar(&broken, &[("fabric.mod.json", b"{ this is not json ")]);
        std::fs::File::options()
            .write(true)
            .open(&broken)
            .unwrap()
            .set_modified(epoch_plus(1_000))
            .unwrap();

        let mods = scan_mods_dir_cached(dir.path(), Some(&cache))
            .await
            .unwrap();
        assert!(mods[0].metadata.is_none());
        let persisted: ModMetadataCache =
            serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
        let entry = persisted
            .entries
            .get("broken.jar")
            .expect("描述文件损坏是确定性的结果，应当缓存");
        assert_eq!(entry.metadata, None);
        assert_eq!(entry.stamp.size, std::fs::metadata(&broken).unwrap().len());
        assert_eq!(entry.stamp.mtime_ms, 1_000_000);
    }

    /// 描述文件里夹着不是 UTF-8 的字节（GBK 写的简介）：坏字节换成替换字符，其余照常读出。
    #[tokio::test]
    async fn descriptors_with_undecodable_bytes_are_still_read() {
        let dir = tempfile::tempdir().unwrap();
        let toml = dir.path().join("catburger.jar");
        build_jar(
            &toml,
            &[(
                FORGE_DESCRIPTOR,
                b"modLoader=\"javafml\"\n[[mods]]\nmodId=\"catburger\"\nversion=\"1.0.6\"\ndescription=\"a \xd6\xd0\"\n[[dependencies.catburger]]\nmodId=\"geckolib\"\nmandatory=true\n",
            )],
        );
        let meta = parse_mod_metadata(&toml).await.unwrap().unwrap();
        assert_eq!(meta.mod_id, "catburger");
        assert_eq!(meta.version.as_deref(), Some("1.0.6"));
        assert_eq!(meta.description.as_deref(), Some("a \u{FFFD}\u{FFFD}"));
        assert_eq!(meta.requires, vec![requirement("geckolib", None)]);

        let json = dir.path().join("fabric.jar");
        build_jar(
            &json,
            &[(
                FABRIC_DESCRIPTOR,
                b"{\"id\":\"burger\",\"description\":\"a \xd6\xd0\"}",
            )],
        );
        let meta = parse_mod_metadata(&json).await.unwrap().unwrap();
        assert_eq!(meta.mod_id, "burger");
        assert_eq!(meta.description.as_deref(), Some("a \u{FFFD}\u{FFFD}"));
    }

    #[test]
    fn only_os_level_read_failures_count_as_transient() {
        let io = |kind: std::io::ErrorKind| std::io::Error::new(kind, "x");
        let open = |kind| {
            Error::Base(petalfall_base::Error::Io {
                path: PathBuf::from("a.jar"),
                source: io(kind),
            })
        };
        let zip_io = |kind| Error::Zip {
            path: PathBuf::from("a.jar"),
            source: zip::result::ZipError::Io(io(kind)),
        };
        // 打不开、读到一半被拒：换个时机可能就好。
        assert!(is_transient_read_failure(&open(
            std::io::ErrorKind::PermissionDenied
        )));
        assert!(is_transient_read_failure(&open(
            std::io::ErrorKind::NotFound
        )));
        assert!(is_transient_read_failure(&zip_io(
            std::io::ErrorKind::PermissionDenied
        )));
        assert!(is_transient_read_failure(&zip_io(
            std::io::ErrorKind::Other
        )));
        // 校验和不对、压缩流损坏、文件被截断：同一份字节每次都一样。
        assert!(!is_transient_read_failure(&zip_io(
            std::io::ErrorKind::InvalidData
        )));
        assert!(!is_transient_read_failure(&zip_io(
            std::io::ErrorKind::InvalidInput
        )));
        assert!(!is_transient_read_failure(&zip_io(
            std::io::ErrorKind::UnexpectedEof
        )));
        assert!(!is_transient_read_failure(&Error::Zip {
            path: PathBuf::from("a.jar"),
            source: zip::result::ZipError::UnsupportedArchive("x"),
        }));
        let json = serde_json::from_str::<serde_json::Value>("{").unwrap_err();
        assert!(!is_transient_read_failure(&Error::Json {
            context: "a.jar".to_owned(),
            source: json,
        }));
    }

    #[tokio::test]
    async fn concurrent_scan_keeps_order_and_isolates_broken_jars() {
        let dir = tempfile::tempdir().unwrap();
        // 数量刻意超过并发窗口上限，逼出「回收一个补一个」那条补位路径。
        for index in 0..40 {
            let path = dir.path().join(format!("mod{index:02}.jar"));
            build_jar(
                &path,
                &[(
                    "fabric.mod.json",
                    format!(r#"{{"id":"mod{index:02}"}}"#).as_bytes(),
                )],
            );
        }
        // 一个根本不是 zip 的文件：它该被列出来且 metadata 为 None，而不是让整轮扫描失败。
        std::fs::write(dir.path().join("broken.jar"), b"not a zip at all").unwrap();

        let mods = scan_mods_dir_cached(dir.path(), None).await.unwrap();
        assert_eq!(mods.len(), 41);

        let names: Vec<&str> = mods.iter().map(|m| m.file_name.as_str()).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(names, sorted, "并发解析后顺序仍必须按文件名稳定排列");

        let broken = mods.iter().find(|m| m.file_name == "broken.jar").unwrap();
        assert!(broken.metadata.is_none(), "坏 jar 按无元数据列出");
        assert_eq!(
            mods.iter().filter(|m| m.metadata.is_some()).count(),
            40,
            "其余 40 个必须都解析成功，不能被那个坏文件带偏"
        );
        // 逐条核对身份，确保并发回收时没有把结果串到别的下标上。
        for index in 0..40 {
            let name = format!("mod{index:02}.jar");
            let item = mods.iter().find(|m| m.file_name == name).unwrap();
            assert_eq!(
                item.metadata.as_ref().unwrap().mod_id,
                format!("mod{index:02}"),
                "{name} 的元数据被串到了别的 jar 上"
            );
        }
    }

    // ===== 依赖声明、provides 与内嵌 jar =====

    /// 在内存里写一个 jar，返回它的字节，用来放进外层 jar 当内嵌 jar。
    fn jar_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn fabric_jar(id: &str, version: &str, jars: &[&str]) -> Vec<u8> {
        let jars: Vec<serde_json::Value> = jars
            .iter()
            .map(|file| serde_json::json!({ "file": file }))
            .collect();
        let descriptor = serde_json::json!({ "id": id, "version": version, "jars": jars });
        jar_bytes(&[(
            "fabric.mod.json",
            serde_json::to_vec(&descriptor).unwrap().as_slice(),
        )])
    }

    fn requirement(id: &str, version: Option<&str>) -> ModRequirement {
        ModRequirement {
            id: id.to_owned(),
            version: version.map(str::to_owned),
        }
    }

    fn nested(path: &str, mod_id: &str, version: Option<&str>, provides: &[&str]) -> NestedMod {
        NestedMod {
            path: path.to_owned(),
            mod_id: mod_id.to_owned(),
            version: version.map(str::to_owned),
            provides: provides.iter().map(|id| (*id).to_owned()).collect(),
        }
    }

    #[tokio::test]
    async fn fabric_reads_requires_provides_and_nested_jars() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("fabric-api.jar");
        let base = fabric_jar("fabric-api-base", "0.4.31", &[]);
        let networking = jar_bytes(&[(
            "fabric.mod.json",
            br#"{"id":"fabric-networking-api-v1","version":"1.3.11","provides":["fabric-networking-v0"]}"#,
        )]);
        let descriptor = br#"{
            "id": "fabric-api",
            "version": "0.92.2+1.20.1",
            "provides": ["fabric"],
            "depends": {"fabricloader": ">=0.14.22", "minecraft": ["1.20.1", "1.20.2"]},
            "jars": [
                {"file": "META-INF/jars/fabric-api-base.jar"},
                {"file": "/META-INF/jars/fabric-networking-api-v1.jar"}
            ]
        }"#;
        build_jar(
            &jar,
            &[
                ("fabric.mod.json", descriptor),
                ("META-INF/jars/fabric-api-base.jar", &base),
                ("META-INF/jars/fabric-networking-api-v1.jar", &networking),
            ],
        );

        let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
        assert_eq!(meta.provides, vec!["fabric"]);
        assert_eq!(
            meta.requires,
            vec![
                requirement("fabricloader", Some(">=0.14.22")),
                requirement("minecraft", Some("1.20.1 || 1.20.2")),
            ]
        );
        assert_eq!(
            meta.nested,
            vec![
                nested(
                    "META-INF/jars/fabric-api-base.jar",
                    "fabric-api-base",
                    Some("0.4.31"),
                    &[]
                ),
                nested(
                    "META-INF/jars/fabric-networking-api-v1.jar",
                    "fabric-networking-api-v1",
                    Some("1.3.11"),
                    &["fabric-networking-v0"]
                ),
            ]
        );
    }

    #[tokio::test]
    async fn quilt_reads_both_provides_forms_and_nested_jars() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("qsl.jar");
        let inner = jar_bytes(&[(
            "quilt.mod.json",
            br#"{"quilt_loader":{"id":"qsl_base","version":"6.1.0","provides":["qsl_core"]}}"#,
        )]);
        let descriptor = br#"{
            "quilt_loader": {
                "group": "org.quiltmc",
                "id": "qsl",
                "version": "6.1.0",
                "provides": ["org.quiltmc:quilted_fabric_api", {"id": "fabric", "version": "0.92.0"}],
                "depends": [
                    "quilt_loader",
                    {"id": "com.mojang:minecraft", "versions": [">=1.20", "<1.21"]},
                    {"id": "jade", "optional": true}
                ],
                "jars": ["META-INF/jars/qsl_base.jar"]
            }
        }"#;
        build_jar(
            &jar,
            &[
                ("quilt.mod.json", descriptor),
                ("META-INF/jars/qsl_base.jar", &inner),
            ],
        );

        let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
        assert_eq!(meta.provides, vec!["quilted_fabric_api", "fabric"]);
        assert_eq!(
            meta.requires,
            vec![
                requirement("quilt_loader", None),
                requirement("minecraft", Some(">=1.20 || <1.21")),
            ]
        );
        assert_eq!(
            meta.nested,
            vec![nested(
                "META-INF/jars/qsl_base.jar",
                "qsl_base",
                Some("6.1.0"),
                &["qsl_core"]
            )]
        );
    }

    /// Forgified Fabric API 的写法：主 Mod 与内嵌的各个模块都用 `provides` 声明自己顶替的 Fabric id。
    #[tokio::test]
    async fn toml_provides_are_kept_as_aliases_and_folded_into_nested_provides() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("ffapi.jar");
        let module = jar_bytes(&[(
            "META-INF/mods.toml",
            b"modLoader=\"javafml\"\nloaderVersion=\"[47,)\"\n[[mods]]\nmodId=\"fabric_api_base\"\nversion=\"0.4.32\"\nprovides=[\"fabric-api-base\"]\n",
        )]);
        build_jar(
            &jar,
            &[
                (
                    "META-INF/mods.toml",
                    b"modLoader=\"javafml\"\nloaderVersion=\"[47,)\"\n[[mods]]\nmodId=\"fabric_api\"\nversion=\"0.92.6\"\nprovides=[\"fabric\", \"fabric-api\"]\n[[mods]]\nmodId=\"second\"\n",
                ),
                (
                    JARJAR_METADATA,
                    br#"{"jars":[{"path":"META-INF/jarjar/base.jar"}]}"#,
                ),
                ("META-INF/jarjar/base.jar", &module),
            ],
        );

        let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
        assert_eq!(meta.aliases, vec!["fabric", "fabric-api"]);
        assert_eq!(meta.provides, vec!["second"]);
        assert_eq!(
            meta.nested,
            vec![nested(
                "META-INF/jarjar/base.jar",
                "fabric_api_base",
                Some("0.4.32"),
                &["fabric-api-base"]
            )]
        );
    }

    #[tokio::test]
    async fn forge_jar_in_jar_keeps_mods_and_skips_plain_libraries() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("create.jar");
        let flywheel = jar_bytes(&[(
            "META-INF/mods.toml",
            b"modLoader=\"javafml\"\nloaderVersion=\"[47,)\"\n[[mods]]\nmodId=\"flywheel\"\nversion=\"0.6.10-7\"\n",
        )]);
        let library = jar_bytes(&[("com/example/Lib.class", b"class")]);
        let jarjar = br#"{"jars":[
            {"identifier":{"group":"com.jozufozu.flywheel","artifact":"flywheel-forge-1.20.1"},
             "version":{"range":"[0.6.10-7,0.6.11)","artifactVersion":"0.6.10-7"},
             "path":"META-INF/jarjar/flywheel.jar","isObfuscated":false},
            {"identifier":{"group":"com.example","artifact":"lib"},
             "version":{"range":"[1,)","artifactVersion":"1.0"},
             "path":"META-INF/jarjar/lib.jar","isObfuscated":false}
        ]}"#;
        build_jar(
            &jar,
            &[
                (
                    "META-INF/mods.toml",
                    b"modLoader=\"javafml\"\nloaderVersion=\"[47,)\"\n[[mods]]\nmodId=\"create\"\nversion=\"0.5.1.f\"\n[[dependencies.create]]\nmodId=\"flywheel\"\nmandatory=true\nversionRange=\"[0.6.10,0.6.11)\"\n",
                ),
                (JARJAR_METADATA, jarjar),
                ("META-INF/jarjar/flywheel.jar", &flywheel),
                ("META-INF/jarjar/lib.jar", &library),
            ],
        );

        let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
        assert_eq!(meta.mod_id, "create");
        assert_eq!(
            meta.requires,
            vec![requirement("flywheel", Some("[0.6.10,0.6.11)"))]
        );
        assert_eq!(
            meta.nested,
            vec![nested(
                "META-INF/jarjar/flywheel.jar",
                "flywheel",
                Some("0.6.10-7"),
                &[]
            )]
        );
    }

    #[tokio::test]
    async fn server_side_dependencies_stay_in_depends_but_not_requires() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("sided.jar");
        let descriptor = br#"modLoader="javafml"
loaderVersion="[47,)"

[[mods]]
modId="sided"

[[dependencies.sided]]
modId="forge"
mandatory=true
versionRange="[47,)"
side="BOTH"

[[dependencies.sided]]
modId="servercore"
mandatory=true
side="SERVER"

[[dependencies.sided]]
modId="serverutils"
type="required"
side="server"

[[dependencies.sided]]
modId="clientlib"
mandatory=true
versionRange=" "
side="CLIENT"
"#;
        build_jar(&jar, &[("META-INF/mods.toml", descriptor)]);

        let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
        assert_eq!(
            meta.depends,
            vec!["forge", "servercore", "serverutils", "clientlib"]
        );
        // 只在服务端生效的不算客户端必需；空白区间等于没写约束。
        assert_eq!(
            meta.requires,
            vec![
                requirement("forge", Some("[47,)")),
                requirement("clientlib", None),
            ]
        );
    }

    #[tokio::test]
    async fn jar_version_placeholder_takes_manifest_version() {
        let dir = tempfile::tempdir().unwrap();
        let placeholder_toml = |id: &str| {
            format!(
                "modLoader=\"javafml\"\nloaderVersion=\"*\"\n[[mods]]\nmodId=\"{id}\"\nversion=\"${{file.jarVersion}}\"\n"
            )
        };
        let inner_toml = placeholder_toml("inner");
        let inner = jar_bytes(&[
            ("META-INF/mods.toml", inner_toml.as_bytes()),
            (
                MANIFEST,
                b"Manifest-Version: 1.0\nImplementation-Version: 2.0.1\n",
            ),
        ]);
        let outer_toml = placeholder_toml("outer");
        let jar = dir.path().join("outer.jar");
        build_jar(
            &jar,
            &[
                ("META-INF/mods.toml", outer_toml.as_bytes()),
                (
                    MANIFEST,
                    b"Manifest-Version: 1.0\r\nImplementation-Version:  1.20.1-0.5.1 \r\n\r\nName: a/b\r\nImplementation-Version: 9.9.9\r\n",
                ),
                (
                    JARJAR_METADATA,
                    br#"{"jars":[{"path":"META-INF/jarjar/inner.jar"}]}"#,
                ),
                ("META-INF/jarjar/inner.jar", &inner),
            ],
        );

        let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
        assert_eq!(meta.version.as_deref(), Some("1.20.1-0.5.1"));
        assert_eq!(meta.nested[0].version.as_deref(), Some("2.0.1"));

        // 没有 MANIFEST 时占位符原样保留。
        let bare = dir.path().join("bare.jar");
        build_jar(
            &bare,
            &[("META-INF/mods.toml", placeholder_toml("bare").as_bytes())],
        );
        let meta = parse_mod_metadata(&bare).await.unwrap().unwrap();
        assert_eq!(meta.version.as_deref(), Some(JAR_VERSION_PLACEHOLDER));
    }

    #[test]
    fn manifest_attributes_are_read_only_from_the_main_section() {
        let version = |manifest: &str| main_attribute(manifest, "Implementation-Version");
        assert_eq!(
            version("Manifest-Version: 1.0\nimplementation-version: 3.1\n").as_deref(),
            Some("3.1")
        );
        // 超过 72 字节的值按规范折行，续行以一个空格开头。
        assert_eq!(
            version(
                "Manifest-Version: 1.0\r\nImplementation-Version: 1.20.1-0.5.1.f-build\r\n .1234\r\nBuilt-By: ci\r\n"
            )
            .as_deref(),
            Some("1.20.1-0.5.1.f-build.1234")
        );
        // 逐条目段里的同名属性不是 jar 的版本。
        assert_eq!(
            version("Manifest-Version: 1.0\n\nName: a/b\nImplementation-Version: 9\n"),
            None
        );
        assert_eq!(
            version("Manifest-Version: 1.0\nImplementation-Version:   \n"),
            None
        );
    }

    #[test]
    fn oversized_nested_jar_is_skipped() {
        let small = fabric_jar("small", "1.0.0", &[]);
        // 压缩不掉的填充，让 big 的字节数确实大过 small。
        let filler: Vec<u8> = (0..4096_u32)
            .map(|i| i.wrapping_mul(2_654_435_761).to_be_bytes()[0])
            .collect();
        let big = jar_bytes(&[
            ("fabric.mod.json", br#"{"id":"big"}"#),
            ("filler.bin", &filler),
        ]);
        assert!(big.len() > small.len());
        let outer = jar_bytes(&[
            (
                "fabric.mod.json",
                br#"{"id":"outer","jars":[{"file":"small.jar"},{"file":"big.jar"}]}"#,
            ),
            ("small.jar", &small),
            ("big.jar", &big),
        ]);
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(outer)).unwrap();
        let limit = u64::try_from(small.len()).unwrap();

        let mut reading = Reading {
            max_nested_bytes: limit,
            ..Reading::new(ForgeDescriptor::default())
        };
        let meta = read_archive_metadata(&mut archive, Path::new("outer.jar"), 0, &mut reading)
            .unwrap()
            .unwrap();
        assert_eq!(
            meta.nested,
            vec![nested("small.jar", "small", Some("1.0.0"), &[])]
        );
    }

    #[tokio::test]
    async fn nesting_stops_after_three_layers() {
        let dir = tempfile::tempdir().unwrap();
        let l4 = fabric_jar("l4", "4", &[]);
        let l3 = jar_bytes(&[
            (
                "fabric.mod.json",
                br#"{"id":"l3","version":"3","jars":[{"file":"j/l4.jar"}]}"#,
            ),
            ("j/l4.jar", &l4),
        ]);
        let l2 = jar_bytes(&[
            (
                "fabric.mod.json",
                br#"{"id":"l2","version":"2","jars":[{"file":"j/l3.jar"}]}"#,
            ),
            ("j/l3.jar", &l3),
        ]);
        let l1 = jar_bytes(&[
            (
                "fabric.mod.json",
                br#"{"id":"l1","version":"1","jars":[{"file":"j/l2.jar"}]}"#,
            ),
            ("j/l2.jar", &l2),
        ]);
        let jar = dir.path().join("outer.jar");
        build_jar(
            &jar,
            &[
                (
                    "fabric.mod.json",
                    br#"{"id":"outer","jars":[{"file":"j/l1.jar"}]}"#,
                ),
                ("j/l1.jar", &l1),
            ],
        );

        let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
        assert_eq!(
            meta.nested,
            vec![
                nested("j/l1.jar", "l1", Some("1"), &[]),
                nested("j/l1.jar!/j/l2.jar", "l2", Some("2"), &[]),
                nested("j/l1.jar!/j/l2.jar!/j/l3.jar", "l3", Some("3"), &[]),
            ]
        );
    }

    #[tokio::test]
    async fn broken_nested_jars_are_skipped_without_failing_the_outer_jar() {
        let dir = tempfile::tempdir().unwrap();
        let good = fabric_jar("good", "1.0.0", &[]);
        let corrupt = jar_bytes(&[("fabric.mod.json", b"{ not json")]);
        let jar = dir.path().join("outer.jar");
        build_jar(
            &jar,
            &[
                (
                    "fabric.mod.json",
                    br#"{"id":"outer","jars":[{"file":"a.jar"},{"file":"b.jar"},{"file":"missing.jar"},{"file":"c.jar"}]}"#,
                ),
                ("a.jar", b"not a zip"),
                ("b.jar", &corrupt),
                ("c.jar", &good),
            ],
        );

        let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
        assert_eq!(meta.mod_id, "outer");
        assert_eq!(
            meta.nested,
            vec![nested("c.jar", "good", Some("1.0.0"), &[])]
        );

        // Jar-in-Jar 清单本身坏了：按没有内嵌处理，主 Mod 照常读出。
        let forge = dir.path().join("forge.jar");
        build_jar(
            &forge,
            &[
                (
                    "META-INF/mods.toml",
                    b"modLoader=\"javafml\"\nloaderVersion=\"*\"\n[[mods]]\nmodId=\"forgeouter\"\n",
                ),
                (JARJAR_METADATA, b"{ broken"),
            ],
        );
        let meta = parse_mod_metadata(&forge).await.unwrap().unwrap();
        assert_eq!(meta.mod_id, "forgeouter");
        assert!(meta.nested.is_empty());
    }

    // ===== 外层没有描述文件、Mod 全在 Jar-in-Jar 里的壳 =====

    /// 按 Kotlin for Forge 4.11.0 的真实结构写一个壳：外层只有 MANIFEST（`FMLModType: LIBRARY`）与
    /// Jar-in-Jar 清单，kfflang 与 kfflib 没有描述文件，modId 只写在 kffmod 的 mods.toml 里。
    /// `with_kffmod` 为假时清单里只剩那两个库。
    fn write_kotlinforforge_shell(path: &Path, version: &str, with_kffmod: bool) {
        let lang = format!("META-INF/jarjar/kfflang-{version}.jar");
        let lib = format!("META-INF/jarjar/kfflib-{version}.jar");
        let module = format!("META-INF/jarjar/kffmod-{version}.jar");
        let kfflang = jar_bytes(&[(
            MANIFEST,
            b"Manifest-Version: 1.0\nFMLModType: LANGPROVIDER\n",
        )]);
        let kfflib = jar_bytes(&[(
            MANIFEST,
            b"Manifest-Version: 1.0\nFMLModType: GAMELIBRARY\n",
        )]);
        let kffmod_toml = format!(
            r#"modLoader="kotlinforforge"
loaderVersion="[4,)"
license='LGPL'

[[mods]]
modId="kotlinforforge"
version="{version}"
displayName="Kotlin For Forge"
logoFile="kotlinforforge_icon.png"
authors="thedarkcolour"

[[dependencies.kotlinforforge]]
modId="minecraft"
mandatory=true
versionRange="[1.19.3,1.21)"
side="BOTH"
"#
        );
        let kffmod = jar_bytes(&[
            ("META-INF/mods.toml", kffmod_toml.as_bytes()),
            ("kotlinforforge_icon.png", b"png"),
        ]);

        let mut listed = vec![lang.as_str(), lib.as_str()];
        if with_kffmod {
            listed.push(module.as_str());
        }
        let jarjar = serde_json::to_vec(&serde_json::json!({
            "jars": listed.iter().map(|jar| serde_json::json!({ "path": jar })).collect::<Vec<_>>()
        }))
        .unwrap();
        let mut entries: Vec<(&str, &[u8])> = vec![
            (MANIFEST, b"Manifest-Version: 1.0\nFMLModType: LIBRARY\n"),
            (JARJAR_METADATA, &jarjar),
            (&lang, &kfflang),
            (&lib, &kfflib),
        ];
        if with_kffmod {
            entries.push((&module, &kffmod));
        }
        build_jar(path, &entries);
    }

    #[tokio::test]
    async fn jarjar_shell_takes_its_nested_mod_as_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("kotlinforforge-4.11.0-all.jar");
        write_kotlinforforge_shell(&jar, "4.11.0", true);

        let meta = parse_mod_metadata(&jar).await.unwrap().expect("应认成 Mod");
        assert_eq!(meta.mod_id, "kotlinforforge");
        assert_eq!(meta.version.as_deref(), Some("4.11.0"));
        assert_eq!(meta.name.as_deref(), Some("Kotlin For Forge"));
        assert_eq!(meta.authors, vec!["thedarkcolour"]);
        assert_eq!(meta.format, MetadataFormat::ForgeToml);
        assert_eq!(meta.minecraft_version.as_deref(), Some("[1.19.3,1.21)"));
        // 图标在 kffmod 里，按磁盘上这个 jar 的条目读不到。
        assert_eq!(meta.icon, None);
        // 被提升的那个不再重复记为内嵌，两个库没有描述文件。
        assert!(meta.nested.is_empty());

        // 清单里只剩库：仍不是 Mod。
        let libs_only = dir.path().join("libs-only.jar");
        write_kotlinforforge_shell(&libs_only, "4.11.0", false);
        assert!(parse_mod_metadata(&libs_only).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn jarjar_shell_keeps_the_other_nested_mods_relative_to_the_disk_jar() {
        let dir = tempfile::tempdir().unwrap();
        let toml = |id: &str, version: &str| {
            format!(
                "modLoader=\"javafml\"\nloaderVersion=\"[1,)\"\n[[mods]]\nmodId=\"{id}\"\nversion=\"{version}\"\n"
            )
        };
        let deep = jar_bytes(&[("META-INF/neoforge.mods.toml", toml("deep", "3").as_bytes())]);
        let first = jar_bytes(&[
            ("META-INF/neoforge.mods.toml", toml("first", "1").as_bytes()),
            (
                JARJAR_METADATA,
                br#"{"jars":[{"path":"META-INF/jarjar/deep.jar"}]}"#,
            ),
            ("META-INF/jarjar/deep.jar", &deep),
        ]);
        let second = jar_bytes(&[(
            "META-INF/neoforge.mods.toml",
            toml("second", "2").as_bytes(),
        )]);
        let library = jar_bytes(&[("com/example/Lib.class", b"class")]);
        let jar = dir.path().join("shell.jar");
        build_jar(
            &jar,
            &[
                (
                    JARJAR_METADATA,
                    br#"{"jars":[
                        {"path":"META-INF/jarjar/lib.jar"},
                        {"path":"META-INF/jarjar/first.jar"},
                        {"path":"META-INF/jarjar/second.jar"}
                    ]}"#,
                ),
                ("META-INF/jarjar/lib.jar", &library),
                ("META-INF/jarjar/first.jar", &first),
                ("META-INF/jarjar/second.jar", &second),
            ],
        );

        let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
        assert_eq!(meta.mod_id, "first");
        assert_eq!(meta.loader, ModLoader::NeoForge);
        assert_eq!(meta.format, MetadataFormat::NeoForgeToml);
        assert_eq!(
            meta.nested,
            vec![
                nested(
                    "META-INF/jarjar/first.jar!/META-INF/jarjar/deep.jar",
                    "deep",
                    Some("3"),
                    &[]
                ),
                nested("META-INF/jarjar/second.jar", "second", Some("2"), &[]),
            ]
        );
    }

    /// 按 Sinytra Connector 1.0.0-beta.49+1.20.1 的真实结构写一个壳：外层没有描述文件也没有 Jar-in-Jar 清单，
    /// 内嵌的 Mod 只写在 MANIFEST 里，路径超过 72 字节折成两行；内嵌 jar 的版本是占位符。
    fn write_connector_shell(path: &Path) {
        let module = jar_bytes(&[
            (
                MANIFEST,
                b"Manifest-Version: 1.0\r\nImplementation-Version: 1.0.0-beta.49+1.20.1\r\n",
            ),
            (
                "META-INF/mods.toml",
                b"modLoader=\"javafml\"\nloaderVersion=\"[47,)\"\n[[mods]]\nmodId=\"connectormod\"\nversion=\"${file.jarVersion}\"\n",
            ),
        ]);
        build_jar(
            path,
            &[
                (
                    MANIFEST,
                    b"Manifest-Version: 1.0\r\nEmbedded-Dependencies-Mod: META-INF/jarjar/Connector-1.0.0-beta.49+1.20.\r\n 1-mod.jar\r\nImplementation-Version: outer\r\n",
                ),
                ("fabric-mixin.jar", &jar_bytes(&[("a.class", b"class")])),
                (
                    "META-INF/jarjar/Connector-1.0.0-beta.49+1.20.1-mod.jar",
                    &module,
                ),
            ],
        );
    }

    #[tokio::test]
    async fn connector_shell_takes_the_mod_named_in_its_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("Connector-1.0.0-beta.49+1.20.1.jar");
        write_connector_shell(&jar);

        let meta = parse_mod_metadata(&jar).await.unwrap().expect("应认成 Mod");
        assert_eq!(meta.mod_id, "connectormod");
        assert_eq!(meta.version.as_deref(), Some("1.0.0-beta.49+1.20.1"));
        assert_eq!(meta.loader, ModLoader::Forge);
        assert!(meta.nested.is_empty());
    }

    #[tokio::test]
    async fn dependency_check_sees_the_mod_inside_a_jarjar_shell() {
        use crate::depcheck::{DependencyIssue, check_dependencies};

        let fzzy_config = br#"modLoader="kotlinforforge"
loaderVersion="[4.11,)"

[[mods]]
modId="fzzy_config"
version="0.5.9+1.20.1"

[[dependencies.fzzy_config]]
modId="kotlinforforge"
mandatory=true
versionRange="[4.11.0,4.99.0]"
side="BOTH"
"#;
        let dir = tempfile::tempdir().unwrap();
        build_jar(
            &dir.path().join("fzzy_config.jar"),
            &[("META-INF/mods.toml", fzzy_config)],
        );
        write_kotlinforforge_shell(
            &dir.path().join("kotlinforforge-4.11.0-all.jar"),
            "4.11.0",
            true,
        );
        let check = check_dependencies(&scan_mods_dir(dir.path()).await.unwrap());
        assert_eq!(check.issues, Vec::new());

        // 版本取自内嵌的 kffmod：低于约束时照样报出来。
        let old = tempfile::tempdir().unwrap();
        build_jar(
            &old.path().join("fzzy_config.jar"),
            &[("META-INF/mods.toml", fzzy_config)],
        );
        write_kotlinforforge_shell(
            &old.path().join("kotlinforforge-4.10.0-all.jar"),
            "4.10.0",
            true,
        );
        let check = check_dependencies(&scan_mods_dir(old.path()).await.unwrap());
        assert_eq!(
            check.issues,
            vec![DependencyIssue::VersionUnsatisfied {
                id: "kotlinforforge".to_owned(),
                version: "[4.11.0,4.99.0]".to_owned(),
                found: "4.10.0".to_owned(),
                provider: "kotlinforforge-4.10.0-all.jar".to_owned(),
                required_by: "fzzy_config.jar".to_owned(),
            }]
        );

        // 两个不同的壳都提供 kotlinforforge：是重复。
        write_kotlinforforge_shell(
            &dir.path().join("kotlinforforge-4.12.0-all.jar"),
            "4.12.0",
            true,
        );
        let check = check_dependencies(&scan_mods_dir(dir.path()).await.unwrap());
        assert_eq!(
            check.issues,
            vec![DependencyIssue::Duplicate {
                id: "kotlinforforge".to_owned(),
                files: vec![
                    "kotlinforforge-4.11.0-all.jar".to_owned(),
                    "kotlinforforge-4.12.0-all.jar".to_owned(),
                ],
            }]
        );
    }

    /// 格式号 2 的缓存里没有 provides 与内嵌：jar 没变、判据一直命中的话，新字段永远是空的。
    #[tokio::test]
    async fn cache_from_schema_2_is_discarded() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache.json");
        let jar = dir.path().join("fabric-api.jar");
        build_jar(
            &jar,
            &[(
                "fabric.mod.json",
                br#"{"id":"fabric-api","provides":["fabric"]}"#,
            )],
        );
        std::fs::File::options()
            .write(true)
            .open(&jar)
            .unwrap()
            .set_modified(epoch_plus(1_000))
            .unwrap();
        // schema 写死成 2，不引用常量：这个用例保护的就是这次版本提升。
        let legacy = serde_json::json!({
            "schema": 2,
            "entries": {
                "fabric-api.jar": {
                    "stamp": {"size": std::fs::metadata(&jar).unwrap().len(), "mtime_ms": 1_000_000},
                    "metadata": {
                        "mod_id": "fabric-api", "name": null, "version": null, "description": null,
                        "authors": [], "depends": [], "loader": "fabric", "format": "fabric"
                    }
                }
            }
        });
        std::fs::write(&cache, serde_json::to_vec(&legacy).unwrap()).unwrap();

        let mods = scan_mods_dir_cached(dir.path(), Some(&cache))
            .await
            .unwrap();

        assert_eq!(mods[0].metadata.as_ref().unwrap().provides, vec!["fabric"]);
        let persisted: ModMetadataCache =
            serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
        assert_eq!(persisted.schema, CACHE_SCHEMA);
        assert_eq!(
            persisted.entries["fabric-api.jar"]
                .metadata
                .as_ref()
                .map(|meta| meta.provides.clone()),
            Some(vec!["fabric".to_owned()])
        );
    }

    /// 格式号 3 的时候外层没有描述文件的壳一律记成无元数据：jar 没变、判据一直命中的话，已有实例上的
    /// 「缺少前置」误报永远消不掉。
    #[tokio::test]
    async fn cache_from_schema_3_is_discarded() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache.json");
        let jar = dir.path().join("kotlinforforge-4.11.0-all.jar");
        write_kotlinforforge_shell(&jar, "4.11.0", true);
        std::fs::File::options()
            .write(true)
            .open(&jar)
            .unwrap()
            .set_modified(epoch_plus(1_000))
            .unwrap();
        // schema 写死成 3，不引用常量：这个用例保护的就是这次版本提升。
        let legacy = serde_json::json!({
            "schema": 3,
            "entries": {
                "kotlinforforge-4.11.0-all.jar": {
                    "stamp": {"size": std::fs::metadata(&jar).unwrap().len(), "mtime_ms": 1_000_000},
                    "metadata": null
                }
            }
        });
        std::fs::write(&cache, serde_json::to_vec(&legacy).unwrap()).unwrap();

        let mods = scan_mods_dir_cached(dir.path(), Some(&cache))
            .await
            .unwrap();

        let meta = mods[0]
            .metadata
            .as_ref()
            .expect("旧缓存里的无元数据不能再命中");
        assert_eq!(meta.mod_id, "kotlinforforge");
        let persisted: ModMetadataCache =
            serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
        assert_eq!(persisted.schema, CACHE_SCHEMA);
        assert_eq!(
            persisted.entries["kotlinforforge-4.11.0-all.jar"]
                .metadata
                .as_ref()
                .map(|meta| meta.mod_id.as_str()),
            Some("kotlinforforge")
        );
    }

    /// 格式号 5 的时候 Connector 的 1.20.1 版记成无元数据：jar 没变、判据一直命中的话，装着它的实例还是认不出。
    #[tokio::test]
    async fn cache_from_schema_5_is_discarded() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache.json");
        let jar = dir.path().join("connector.jar");
        write_connector_shell(&jar);
        std::fs::File::options()
            .write(true)
            .open(&jar)
            .unwrap()
            .set_modified(epoch_plus(1_000))
            .unwrap();
        // schema 写死成 5，不引用常量：这个用例保护的就是这次版本提升。
        let legacy = serde_json::json!({
            "schema": 5,
            "entries": {
                "connector.jar": {
                    "stamp": {"size": std::fs::metadata(&jar).unwrap().len(), "mtime_ms": 1_000_000},
                    "metadata": null
                }
            }
        });
        std::fs::write(&cache, serde_json::to_vec(&legacy).unwrap()).unwrap();

        let mods = scan_mods_dir_cached(dir.path(), Some(&cache))
            .await
            .unwrap();

        let meta = mods[0]
            .metadata
            .as_ref()
            .expect("旧缓存里的无元数据不能再命中");
        assert_eq!(meta.mod_id, "connectormod");
    }
}
