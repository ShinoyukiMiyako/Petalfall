//! 字节码引用索引：每个 jar 定义了哪些包、class 常量池里引用了哪些包。
//!
//! 依赖体检只看描述文件里声明的依赖，可不少 Mod 不声明就直接调用前置的类（Tide 的 `Tide.init()` 不加判断就调
//! Cloth Config 的 `AutoConfig.register`），删掉这个前置游戏就起不来。孤儿前置的判定靠这份索引补上这类用法，
//! 判定见 [`code_users`]。
//!
//! 只读 class 文件的常量池：类常量的类名，加上所有 Utf8 常量里的类型描述符（`L…;`，方法描述符、泛型签名、注解里的
//! 类型都在这里）。按字符串反射取的类（`Class.forName("a.b.C")`）读不出，这类调用一般带着「装了才用」的判断；脚本
//! （KubeJS 之类）与数据包里的引用不在 jar 里，同样看不到。粒度是包而不是类：包名足以区分一个库，缓存也小。
//!
//! 内嵌 jar 按目录约定找：`META-INF/jarjar/` 与 `META-INF/jars/` 下的 `.jar`（Forge/NeoForge 的 Jar-in-Jar、
//! Fabric/Quilt 的 `jars`），与元数据扫描一样最多展开 3 层、单个解压后 32 MiB 封顶，算作外层 jar 自己的类。

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::local::{
    InstalledMod, NESTED_MAX_BYTES, NESTED_MAX_DEPTH, is_transient_read_failure, read_nested_jar,
    scan_concurrency,
};

/// 一个 jar（连同它的内嵌 jar）的字节码索引。包名是 class 文件里的内部形式，以 `/` 分隔。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassIndex {
    /// 它的 class 所在的包。多版本 jar 里 `META-INF/versions/<n>/` 下的 class 按去掉这段前缀之后的包算。
    pub defines: BTreeSet<String>,
    /// 常量池里引用到、又不由它自己定义的包。
    pub references: BTreeSet<String>,
}

/// 候选里哪些仍被别的文件的代码用到，返回「候选下标 -> 用到它的文件下标（升序）」，没有文件用到的不在表里。
///
/// 用到的意思是：别的文件（启用与停用都算，与依赖关系图的 `required_by` 同一口径）引用了候选定义的某个包，而这个
/// 包没有由候选之外的已启用文件另外提供。别的 Mod 自带了同一份库时，删掉候选这个包也还在；两个候选定义同一个包
/// 时（同一个库装了两份）互相都不算另外提供，两份都留下，免得一起删掉。
///
/// `installed` 与 `indexes` 同序。
pub fn code_users(
    installed: &[InstalledMod],
    indexes: &[ClassIndex],
    candidates: &[usize],
) -> BTreeMap<usize, Vec<usize>> {
    assert_eq!(
        installed.len(),
        indexes.len(),
        "字节码索引要与已装文件一一对应"
    );
    let candidate_set: HashSet<usize> = candidates.iter().copied().collect();
    let provided_elsewhere: HashSet<&str> = indexes
        .iter()
        .enumerate()
        .filter(|(i, _)| installed[*i].enabled && !candidate_set.contains(i))
        .flat_map(|(_, index)| index.defines.iter().map(String::as_str))
        .collect();

    let mut out = BTreeMap::new();
    for &candidate in candidates {
        let owned: HashSet<&str> = indexes[candidate]
            .defines
            .iter()
            .map(String::as_str)
            .filter(|package| !provided_elsewhere.contains(package))
            .collect();
        if owned.is_empty() {
            continue;
        }
        let users: Vec<usize> = indexes
            .iter()
            .enumerate()
            .filter(|(i, index)| {
                *i != candidate
                    && index
                        .references
                        .iter()
                        .any(|package| owned.contains(package.as_str()))
            })
            .map(|(i, _)| i)
            .collect();
        if !users.is_empty() {
            out.insert(candidate, users);
        }
    }
    out
}

/// 取这些已装文件的字节码索引，与入参同序。
///
/// 缓存判据同 Mod 元数据缓存（文件名 + 大小 + 修改时间），命中的不再开 jar。这一轮读盘失败（打不开文件这类，
/// 换个时机可能就好）的文件为 `None`，记 warn、不进缓存，下一轮重读；数据本身坏掉的 class 或内嵌 jar 跳过，
/// 游戏同样加载不了它们。`cache_path` 为 `None` 时全部现读。
pub async fn class_indexes(
    installed: &[InstalledMod],
    cache_path: Option<&Path>,
) -> Result<Vec<Option<ClassIndex>>> {
    let cache = match cache_path {
        Some(path) => load_cache(path).await,
        None => ClassIndexCache::default(),
    };
    let mut out: Vec<Option<ClassIndex>> = vec![None; installed.len()];
    let mut pending: Vec<(usize, PathBuf)> = Vec::new();
    for (i, file) in installed.iter().enumerate() {
        match cache.hit(file) {
            Some(index) => out[i] = Some(index.clone()),
            None => pending.push((i, file.path.clone())),
        }
    }

    let parsed = pending.len();
    let mut queue = pending.into_iter();
    let mut set: tokio::task::JoinSet<(usize, PathBuf, Result<ClassIndex>)> =
        tokio::task::JoinSet::new();
    for (i, path) in queue.by_ref().take(scan_concurrency()) {
        spawn_index_task(&mut set, i, path);
    }
    while let Some(joined) = set.join_next().await {
        let (i, path, outcome) =
            joined.map_err(|source| Error::Base(petalfall_base::Error::HashTaskJoin(source)))?;
        match outcome {
            Ok(index) => out[i] = Some(index),
            Err(error) => {
                tracing::warn!(
                    path = %path.display(),
                    %error,
                    "读取 jar 的字节码索引失败，下一轮重读"
                );
            }
        }
        if let Some((next, next_path)) = queue.next() {
            spawn_index_task(&mut set, next, next_path);
        }
    }

    if let Some(path) = cache_path {
        let next = ClassIndexCache::build(installed, &out);
        if next != cache {
            save_cache(path, &next).await;
        }
    }
    tracing::debug!(
        total = installed.len(),
        parsed,
        cached = installed.len().saturating_sub(parsed),
        "字节码索引就绪"
    );
    Ok(out)
}

fn spawn_index_task(
    set: &mut tokio::task::JoinSet<(usize, PathBuf, Result<ClassIndex>)>,
    i: usize,
    path: PathBuf,
) {
    set.spawn_blocking(move || {
        let outcome = index_jar_blocking(&path);
        (i, path, outcome)
    });
}

/// 读一个磁盘上的 jar。只有换个时机可能就好的读盘故障报 `Err`；不是合法 zip、中央目录坏掉的 jar 游戏也加载
/// 不了，记成空索引。
fn index_jar_blocking(path: &Path) -> Result<ClassIndex> {
    let file = std::fs::File::open(path).map_err(|source| {
        Error::Base(petalfall_base::Error::Io {
            path: path.to_owned(),
            source,
        })
    })?;
    let mut archive = match zip::ZipArchive::new(file) {
        Ok(archive) => archive,
        Err(source) => {
            let error = Error::Zip {
                path: path.to_owned(),
                source: Box::new(source),
            };
            if is_transient_read_failure(&error) {
                return Err(error);
            }
            tracing::warn!(path = %path.display(), %error, "jar 读不出，按没有 class 处理");
            return Ok(ClassIndex::default());
        }
    };
    let mut index = ClassIndex::default();
    index_archive(&mut archive, path, 0, &mut index)?;
    let ClassIndex {
        defines,
        references,
    } = index;
    let references = references
        .into_iter()
        .filter(|package| !defines.contains(package))
        .collect();
    Ok(ClassIndex {
        defines,
        references,
    })
}

/// 把一个已打开的 jar 的 class 并进 `index`，再展开它的内嵌 jar。`layer` 是这个 jar 所在的嵌套层数，磁盘上的
/// jar 为 0。读盘故障冒泡；单个 class 或内嵌 jar 的数据坏掉只跳过它。
fn index_archive<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    path: &Path,
    layer: usize,
    index: &mut ClassIndex,
) -> Result<()> {
    let mut nested = Vec::new();
    let mut skipped = 0usize;
    let mut buf = Vec::new();
    for i in 0..archive.len() {
        let read = archive.by_index(i).and_then(|mut entry| {
            if entry.is_dir() {
                return Ok(None);
            }
            let name = entry.name()?.into_owned();
            if let Some(class) = name.strip_suffix(".class") {
                buf.clear();
                entry
                    .read_to_end(&mut buf)
                    .map_err(zip::result::ZipError::Io)?;
                insert_package(strip_version_prefix(class).as_bytes(), &mut index.defines);
                collect_references(&buf, &mut index.references);
                Ok(None)
            } else {
                Ok(Some(name))
            }
        });
        match read {
            Ok(Some(name)) if layer < NESTED_MAX_DEPTH && is_nested_jar(&name) => nested.push(name),
            Ok(_) => {}
            Err(source) => {
                let error = Error::Zip {
                    path: path.to_owned(),
                    source: Box::new(source),
                };
                if is_transient_read_failure(&error) {
                    return Err(error);
                }
                skipped += 1;
            }
        }
    }
    if skipped > 0 {
        tracing::warn!(path = %path.display(), skipped, "有条目读不出，跳过");
    }

    for entry in nested {
        let nested_path = PathBuf::from(format!("{}!/{entry}", path.display()));
        let bytes = match read_nested_jar(archive, &entry, path, NESTED_MAX_BYTES) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => continue,
            Err(error) if is_transient_read_failure(&error) => return Err(error),
            Err(error) => {
                tracing::warn!(path = %nested_path.display(), %error, "内嵌 jar 读不出，跳过");
                continue;
            }
        };
        let mut inner = match zip::ZipArchive::new(std::io::Cursor::new(bytes)) {
            Ok(inner) => inner,
            Err(error) => {
                tracing::warn!(path = %nested_path.display(), %error, "内嵌 jar 不是合法 zip，跳过");
                continue;
            }
        };
        index_archive(&mut inner, &nested_path, layer + 1, index)?;
    }
    Ok(())
}

fn is_nested_jar(name: &str) -> bool {
    name.ends_with(".jar")
        && (name.starts_with("META-INF/jarjar/") || name.starts_with("META-INF/jars/"))
}

/// 多版本 jar 里 `META-INF/versions/<n>/a/b/C` 按 `a/b/C` 算：哪个 Java 版本加载哪份，包名都一样。
fn strip_version_prefix(class: &str) -> &str {
    class
        .strip_prefix("META-INF/versions/")
        .and_then(|rest| rest.split_once('/'))
        .map_or(class, |(_, rest)| rest)
}

/// 把内部形式类名 `a/b/C` 所在的包 `a/b` 并进 `out`；默认包里的类没有包。
fn insert_package(internal_name: &[u8], out: &mut BTreeSet<String>) {
    let Some(slash) = internal_name.iter().rposition(|&b| b == b'/') else {
        return;
    };
    if slash == 0 {
        return;
    }
    let package = &internal_name[..slash];
    // 同一个包在一个 jar 里被引用成千上万次，先查后插，免得每次都分配一个字符串。
    match std::str::from_utf8(package) {
        Ok(text) if out.contains(text) => {}
        Ok(text) => {
            out.insert(text.to_owned());
        }
        Err(_) => {
            out.insert(String::from_utf8_lossy(package).into_owned());
        }
    }
}

/// 常量池的标签：Utf8 与类常量要读出内容，其余只按长度跳过。
const CONSTANT_UTF8: u8 = 1;
const CONSTANT_CLASS: u8 = 7;

/// 读一个 class 文件的常量池，把引用到的包并进 `out`。不是 class 文件就什么都不做；常量池中途读不下去（截断、
/// 认不出的常量类型）时保留已经读出的部分：这样的 class 加载不了，多算几个引用只会让候选更难被判成孤儿。
fn collect_references(class: &[u8], out: &mut BTreeSet<String>) {
    const MAGIC: [u8; 4] = [0xCA, 0xFE, 0xBA, 0xBE];
    if class.len() < 10 || class[..4] != MAGIC {
        return;
    }
    let count = usize::from(u16::from_be_bytes([class[8], class[9]]));
    let mut utf8: Vec<Option<&[u8]>> = vec![None; count];
    let mut class_names: Vec<usize> = Vec::new();
    let mut pos = 10usize;
    let mut slot = 1usize;
    let u16_at = |at: usize| -> Option<usize> {
        class
            .get(at..at + 2)
            .map(|b| usize::from(u16::from_be_bytes([b[0], b[1]])))
    };
    while slot < count {
        let Some(&tag) = class.get(pos) else { break };
        pos += 1;
        let width = match tag {
            CONSTANT_UTF8 => {
                let Some(len) = u16_at(pos) else { break };
                let Some(bytes) = class.get(pos + 2..pos + 2 + len) else {
                    break;
                };
                utf8[slot] = Some(bytes);
                2 + len
            }
            CONSTANT_CLASS => {
                let Some(name) = u16_at(pos) else { break };
                class_names.push(name);
                2
            }
            // Integer、Float
            3 | 4 => 4,
            // Long、Double 占两个槽位
            5 | 6 => {
                slot += 1;
                8
            }
            // String、MethodType、Module、Package
            8 | 16 | 19 | 20 => 2,
            // Fieldref、Methodref、InterfaceMethodref、NameAndType、Dynamic、InvokeDynamic
            9 | 10 | 11 | 12 | 17 | 18 => 4,
            // MethodHandle
            15 => 3,
            _ => break,
        };
        pos += width;
        slot += 1;
    }

    for name in class_names {
        let Some(Some(name)) = utf8.get(name) else {
            continue;
        };
        // 数组类型的类常量写成描述符：`[Lfoo/Bar;`，基本类型数组 `[I` 没有包。
        let dims = name.iter().take_while(|&&b| b == b'[').count();
        let element = if dims == 0 {
            *name
        } else {
            name[dims..]
                .strip_prefix(b"L")
                .and_then(|rest| rest.strip_suffix(b";"))
                .unwrap_or_default()
        };
        insert_package(element, out);
    }
    for text in utf8.into_iter().flatten() {
        scan_descriptors(text, out);
    }
}

/// 从一段 Utf8 常量里找出类型描述符 `L<内部类名>;`（泛型签名里是 `L<内部类名><…>`），把类名所在的包并进 `out`。
/// `L` 前面必须是描述符里能出现在类型之前的字符，免得把类名中间的大写 L 当成新的开头。
fn scan_descriptors(text: &[u8], out: &mut BTreeSet<String>) {
    let mut i = 0;
    while i < text.len() {
        let starts_type = text[i] == b'L'
            && (i == 0
                || matches!(
                    text[i - 1],
                    b'(' | b')' | b';' | b'[' | b'<' | b'+' | b'-' | b':' | b'^'
                ));
        if starts_type {
            let start = i + 1;
            let end = text[start..]
                .iter()
                .position(|b| matches!(b, b';' | b'<' | b'.' | b'[' | b'(' | b')' | b'>' | b' '))
                .map(|offset| start + offset);
            if let Some(end) = end
                && matches!(text[end], b';' | b'<')
            {
                insert_package(&text[start..end], out);
                i = end;
                continue;
            }
        }
        i += 1;
    }
}

/// 字节码索引缓存：文件名 ->（判据 + 索引）。与 Mod 元数据缓存一样是纯派生数据，读写失败只记日志、按空缓存
/// 处理，丢了最多是重读一轮。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct ClassIndexCache {
    /// 缓存格式版本。索引的结构或读法变了就提升它：旧条目照常命中的话，新读法对没改动过的 jar 永远不生效。
    #[serde(default)]
    schema: u32,
    entries: BTreeMap<String, CachedIndex>,
}

/// 当前缓存格式版本，见 [`ClassIndexCache::schema`]。
const CACHE_SCHEMA: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct CachedIndex {
    size: u64,
    modified_ms: i64,
    index: ClassIndex,
}

impl ClassIndexCache {
    fn hit(&self, file: &InstalledMod) -> Option<&ClassIndex> {
        let entry = self.entries.get(&file.file_name)?;
        (entry.size == file.size && entry.modified_ms == file.modified_ms).then_some(&entry.index)
    }

    /// 按这一轮的结果重建：只收这一轮读出的文件，已删除 jar 与这一轮读不出的都不留。
    fn build(installed: &[InstalledMod], indexes: &[Option<ClassIndex>]) -> Self {
        Self {
            schema: CACHE_SCHEMA,
            entries: installed
                .iter()
                .zip(indexes)
                .filter_map(|(file, index)| {
                    let index = index.as_ref()?;
                    Some((
                        file.file_name.clone(),
                        CachedIndex {
                            size: file.size,
                            modified_ms: file.modified_ms,
                            index: index.clone(),
                        },
                    ))
                })
                .collect(),
        }
    }
}

async fn load_cache(path: &Path) -> ClassIndexCache {
    let bytes = match tokio::fs::read(path).await {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return ClassIndexCache::default();
        }
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "读取字节码索引缓存失败，本轮全部重读");
            return ClassIndexCache::default();
        }
    };
    match serde_json::from_slice::<ClassIndexCache>(&bytes) {
        Ok(cache) if cache.schema == CACHE_SCHEMA => cache,
        Ok(stale) => {
            tracing::info!(
                path = %path.display(),
                found = stale.schema,
                expected = CACHE_SCHEMA,
                "字节码索引缓存格式已过期，本轮全部重读"
            );
            ClassIndexCache::default()
        }
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "字节码索引缓存已损坏，本轮全部重读");
            ClassIndexCache::default()
        }
    }
}

async fn save_cache(path: &Path, cache: &ClassIndexCache) {
    let bytes = match serde_json::to_vec(cache) {
        Ok(bytes) => bytes,
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "序列化字节码索引缓存失败");
            return;
        }
    };
    if let Err(error) = petalfall_base::fs::atomic_write(path, &bytes).await {
        tracing::warn!(path = %path.display(), %error, "写入字节码索引缓存失败，下一轮全部重读");
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    /// 拼一个最小的 class 文件：常量池里先放一个占两个槽位的 Long，再放这个类、父类 `java/lang/Object`、`classes`
    /// 里的类常量与 `texts` 里的 Utf8 常量（描述符、签名之类），没有字段与方法。
    fn class_file(this: &str, classes: &[&str], texts: &[&str]) -> Vec<u8> {
        let mut pool = Vec::new();
        let mut slots = 1u16;
        pool.push(5u8);
        pool.extend(7i64.to_be_bytes());
        slots += 2;
        let utf8 = |pool: &mut Vec<u8>, slots: &mut u16, text: &str| {
            pool.push(1);
            pool.extend(u16::try_from(text.len()).unwrap().to_be_bytes());
            pool.extend(text.as_bytes());
            *slots += 1;
            *slots - 1
        };
        let class = |pool: &mut Vec<u8>, slots: &mut u16, name: &str| {
            let name = utf8(pool, slots, name);
            pool.push(7);
            pool.extend(name.to_be_bytes());
            *slots += 1;
            *slots - 1
        };
        let this = class(&mut pool, &mut slots, this);
        let parent = class(&mut pool, &mut slots, "java/lang/Object");
        for name in classes {
            class(&mut pool, &mut slots, name);
        }
        for text in texts {
            utf8(&mut pool, &mut slots, text);
        }
        let mut out = vec![0xCA, 0xFE, 0xBA, 0xBE, 0, 0, 0, 61];
        out.extend(slots.to_be_bytes());
        out.extend(pool);
        out.extend(0x21u16.to_be_bytes());
        out.extend(this.to_be_bytes());
        out.extend(parent.to_be_bytes());
        // 接口、字段、方法、属性都是 0 个。
        out.extend([0u8; 8]);
        out
    }

    fn jar_bytes(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    /// 写进 `dir` 并按磁盘上的大小与修改时间填好判据，元数据不影响索引，留空。
    fn installed(dir: &Path, file_name: &str, bytes: &[u8]) -> InstalledMod {
        let path = dir.join(file_name);
        std::fs::write(&path, bytes).unwrap();
        let meta = std::fs::metadata(&path).unwrap();
        let modified_ms = meta
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis();
        InstalledMod {
            path,
            file_name: file_name.to_owned(),
            enabled: !file_name.ends_with(crate::DISABLED_SUFFIX),
            size: meta.len(),
            modified_ms: i64::try_from(modified_ms).unwrap(),
            metadata: None,
        }
    }

    fn set(packages: &[&str]) -> BTreeSet<String> {
        packages.iter().map(|p| (*p).to_owned()).collect()
    }

    #[tokio::test]
    async fn references_come_from_class_constants_and_type_descriptors() {
        let dir = tempfile::tempdir().unwrap();
        let tide = installed(
            dir.path(),
            "tide.jar",
            &jar_bytes(&[
                (
                    "com/li64/tide/Tide.class",
                    class_file(
                        "com/li64/tide/Tide",
                        &[
                            "me/shedaniel/autoconfig/AutoConfig",
                            "[[Lcom/example/arr/Elem;",
                            "[I",
                            "com/li64/tide/TideConfig",
                        ],
                        &[
                            "(Lme/shedaniel/clothconfig2/api/ConfigBuilder;I)V",
                            "Ljava/util/List<Lcom/example/generic/Thing;>;",
                            // 类名里的大写 L 不是新的类型开头。
                            "Lcom/example/Lower/Name;",
                            "Lorem ipsum",
                        ],
                    ),
                ),
                (
                    "com/li64/tide/TideConfig.class",
                    class_file("com/li64/tide/TideConfig", &[], &[]),
                ),
                ("assets/tide/lang/en_us.json", b"{}".to_vec()),
            ]),
        );

        let indexes = class_indexes(&[tide], None).await.unwrap();

        let index = indexes[0].as_ref().unwrap();
        assert_eq!(index.defines, set(&["com/li64/tide"]));
        assert_eq!(
            index.references,
            set(&[
                "com/example/Lower",
                "com/example/arr",
                "com/example/generic",
                "java/lang",
                "java/util",
                "me/shedaniel/autoconfig",
                "me/shedaniel/clothconfig2/api",
            ])
        );
    }

    #[tokio::test]
    async fn nested_jars_and_versioned_classes_count_as_the_outer_jar() {
        let dir = tempfile::tempdir().unwrap();
        let library = jar_bytes(&[(
            "dev/lib/inner/Api.class",
            class_file("dev/lib/inner/Api", &["dev/other/Thing"], &[]),
        )]);
        let deeper = jar_bytes(&[("META-INF/jarjar/library.jar", library)]);
        let outer = installed(
            dir.path(),
            "outer.jar",
            &jar_bytes(&[
                ("META-INF/jarjar/deeper.jar", deeper),
                (
                    "META-INF/versions/17/dev/mr/Only.class",
                    class_file("dev/mr/Only", &[], &[]),
                ),
                // 不在约定目录下的 jar 不是内嵌 jar。
                (
                    "data/bundled.jar",
                    jar_bytes(&[("dev/ignored/X.class", class_file("dev/ignored/X", &[], &[]))]),
                ),
            ]),
        );

        let indexes = class_indexes(&[outer], None).await.unwrap();

        let index = indexes[0].as_ref().unwrap();
        assert_eq!(index.defines, set(&["dev/lib/inner", "dev/mr"]));
        assert_eq!(index.references, set(&["dev/other", "java/lang"]));
    }

    #[tokio::test]
    async fn a_cache_hit_does_not_reopen_the_jar_and_a_changed_stamp_does() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache.json");
        let lib = installed(
            dir.path(),
            "lib.jar",
            &jar_bytes(&[("a/b/C.class", class_file("a/b/C", &[], &[]))]),
        );
        let first = class_indexes(std::slice::from_ref(&lib), Some(&cache))
            .await
            .unwrap();
        assert_eq!(first[0].as_ref().unwrap().defines, set(&["a/b"]));

        // 文件没了，判据还是上一轮的：命中缓存就不用开 jar。
        std::fs::remove_file(&lib.path).unwrap();
        let second = class_indexes(std::slice::from_ref(&lib), Some(&cache))
            .await
            .unwrap();
        assert_eq!(second, first);

        // 判据变了要重读，读不出的这一轮为 None，也不再留在缓存里。
        let changed = InstalledMod {
            size: lib.size + 1,
            ..lib
        };
        let third = class_indexes(std::slice::from_ref(&changed), Some(&cache))
            .await
            .unwrap();
        assert_eq!(third, [None]);
        let persisted: ClassIndexCache =
            serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
        assert_eq!(persisted.schema, CACHE_SCHEMA);
        assert!(persisted.entries.is_empty());
    }

    #[tokio::test]
    async fn a_file_that_is_not_a_zip_has_an_empty_index() {
        let dir = tempfile::tempdir().unwrap();
        let junk = installed(dir.path(), "junk.jar", b"not a zip");

        let indexes = class_indexes(&[junk], None).await.unwrap();

        assert_eq!(indexes, [Some(ClassIndex::default())]);
    }

    fn file(name: &str) -> InstalledMod {
        InstalledMod {
            path: PathBuf::from("mods").join(name),
            file_name: name.to_owned(),
            enabled: !name.ends_with(crate::DISABLED_SUFFIX),
            size: 1,
            modified_ms: 0,
            metadata: None,
        }
    }

    fn index(defines: &[&str], references: &[&str]) -> ClassIndex {
        ClassIndex {
            defines: set(defines),
            references: set(references),
        }
    }

    #[test]
    fn a_candidate_is_used_when_another_file_references_a_package_only_it_defines() {
        let installed = [
            file("cloth-config.jar"),
            file("tide.jar"),
            file("imblocker.jar.disabled"),
            file("sodium.jar"),
        ];
        let indexes = [
            index(&["me/shedaniel/autoconfig", "me/shedaniel/math"], &[]),
            index(&["com/li64/tide"], &["me/shedaniel/autoconfig"]),
            index(
                &["io/github/reserveword/imblocker"],
                &["me/shedaniel/autoconfig"],
            ),
            index(&["me/jellysquid/sodium"], &["java/lang"]),
        ];

        let users = code_users(&installed, &indexes, &[0, 3]);

        assert_eq!(users, BTreeMap::from([(0, vec![1, 2])]));
    }

    #[test]
    fn a_package_another_enabled_file_also_provides_does_not_keep_a_candidate() {
        let installed = [
            file("old-lib.jar"),
            file("bundles-lib.jar"),
            file("disabled-copy.jar.disabled"),
            file("user.jar"),
            file("other-user.jar"),
        ];
        let indexes = [
            index(&["dev/lib/shared", "dev/lib/own"], &[]),
            // 启用的 Mod 自带了同一个包：删掉候选这个包也还在。
            index(&["dev/lib/shared", "dev/bundler"], &[]),
            // 停用的文件不加载，它带的那份不算。
            index(&["dev/lib/own"], &[]),
            index(&["dev/user"], &["dev/lib/shared"]),
            index(&["dev/other"], &["dev/lib/own"]),
        ];

        assert_eq!(
            code_users(&installed, &indexes, &[0]),
            BTreeMap::from([(0, vec![4])])
        );

        let indexes = [
            index(&["dev/lib/shared", "dev/lib/own"], &[]),
            index(&["dev/lib/shared", "dev/bundler"], &[]),
            index(&["dev/lib/own"], &[]),
            index(&["dev/user"], &["dev/lib/shared"]),
            index(&["dev/other"], &[]),
        ];
        assert_eq!(code_users(&installed, &indexes, &[0]), BTreeMap::new());
    }

    #[test]
    fn two_candidates_defining_the_same_package_are_both_kept() {
        let installed = [
            file("toadlib-1.jar"),
            file("toadlib-2.jar"),
            file("user.jar"),
        ];
        let indexes = [
            index(&["net/toad/lib"], &[]),
            index(&["net/toad/lib"], &[]),
            index(&["net/user"], &["net/toad/lib"]),
        ];

        assert_eq!(
            code_users(&installed, &indexes, &[0, 1]),
            BTreeMap::from([(0, vec![2]), (1, vec![2])])
        );
    }
}
