//! 盘上快照：账本与期望状态里的每个落点此刻在盘上是什么样，大小与修改时间都没变时直接信账本。
//!
//! 落点按盘上的实际写法找：逐级列目录，按 [`fold_case`] 不分大小写地配，先看原名再看 `<原名>.disabled`。
//! 每个目录只列一次。进一个目录之前先用 [`first_link_level`] 查到它为止的各级有没有联接或符号链接，文件本身是
//! 链接同样拦下：快照之后的计划要在这些位置上改名，穿过链接就改到实例以外去了。

use std::collections::btree_map::Entry as MapEntry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use petalfall_modpack::SafeRelativePath;
use tokio::task::JoinSet;

use super::error::SyncError;
use super::hash::{Checksum, ChecksumAlgo, checksum_bytes, checksum_file};
use super::model::{DesiredState, DiskFile, DiskSnapshot, PathKey};
use super::policy::{DISABLED_SUFFIX, is_mod_path, strip_disabled};
use super::store::{FileOrigin, LedgerFile, SYNC_STATE_FILE, SyncState, meta_dir};
use crate::error::{CoreError, Result};
use crate::game_lang::{MOD_DEFAULT_OPTIONS, read_filled_lines, without_lines};
use crate::link_guard::first_link_level;
use crate::pack_landing::fold_case;

/// 同时读盘算校验值的文件数。第一次补账要把整个整合包的文件都算一遍，逐个排队太慢。
const HASH_CONCURRENCY: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskRequest {
    pub key: PathKey,
    pub path: String,
    pub algo: ChecksumAlgo,
    pub want_sha1: bool,
}

/// 账本里的文件按 `written` 的算法看，期望状态里不在账本的按 `pack` 的算法看；覆盖文件里的 .jar、.zip 另要 sha1。
/// 同一落点只发一次，按比较键排序。
pub fn requests_for(desired: &DesiredState, ledger: Option<&SyncState>) -> Vec<DiskRequest> {
    let mut requests: BTreeMap<PathKey, DiskRequest> = BTreeMap::new();
    for file in ledger.into_iter().flat_map(|ledger| &ledger.files) {
        let request = ledger_request(file);
        requests.entry(request.key.clone()).or_insert(request);
    }
    for file in &desired.files {
        let want_sha1 = file.origin == FileOrigin::Override && is_archive(file.path.as_str());
        match requests.entry(file.key.clone()) {
            // 账本那一侧已经定了算法；新版把它改成了覆盖的压缩包时同样要 sha1。
            MapEntry::Occupied(mut held) => held.get_mut().want_sha1 |= want_sha1,
            MapEntry::Vacant(slot) => {
                slot.insert(DiskRequest {
                    key: file.key.clone(),
                    path: file.path.as_str().to_owned(),
                    algo: algo_of(&file.pack),
                    want_sha1,
                });
            }
        }
    }
    requests.into_values().collect()
}

/// 账本里一个文件怎么看。只拿账本对盘（不对照新版本）的调用方也用它，口径与 [`requests_for`] 一致。
pub fn ledger_request(file: &LedgerFile) -> DiskRequest {
    DiskRequest {
        key: PathKey::of(&file.path),
        path: file.path.clone(),
        algo: algo_of(&file.written),
        want_sha1: file.origin.known() == Some(&FileOrigin::Override) && is_archive(&file.path),
    }
}

/// 账本记 `mtime_ms` 的口径：自 1970 年起的毫秒数，取不到或早于 1970 年为 None。记账一方与快照用同一口径，
/// 快路径才对得上。
pub fn mtime_ms(meta: &std::fs::Metadata) -> Option<i64> {
    let since = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(since.as_millis()).ok()
}

/// 盘上没有的落点（原名与停用名都不在）不进快照。`requests` 里的落点连同账本里的落点算作已知，
/// `extra_mods` 只数这之外的；`requests` 取自 [`requests_for`] 时，已知的就是账本加期望状态。
pub async fn snapshot(
    version_dir: &Path,
    requests: &[DiskRequest],
    ledger: Option<&SyncState>,
) -> Result<DiskSnapshot> {
    snapshot_with(version_dir, requests, ledger, LinkPolicy::Reject).await
}

/// 同 [`snapshot`]，但遇到目录联接或符号链接时不报错而是跳过：供只读状态展示统计受管 Mod，
/// 不因 `mods/` 或其中个别条目是链接而让整条状态查询失败。
pub(crate) async fn snapshot_skipping_links(
    version_dir: &Path,
    requests: &[DiskRequest],
    ledger: Option<&SyncState>,
) -> Result<DiskSnapshot> {
    snapshot_with(version_dir, requests, ledger, LinkPolicy::Skip).await
}

async fn snapshot_with(
    version_dir: &Path,
    requests: &[DiskRequest],
    ledger: Option<&SyncState>,
    links: LinkPolicy,
) -> Result<DiskSnapshot> {
    let recorded = ledger.map(SyncState::index).unwrap_or_default();
    // 本次请求或账本里已经把 <name>.disabled 当作独立落点时，原名找不到不能再退到它，
    // 否则两个比较键会指向盘上同一个物理文件，计划会排出互相冲突的步骤。
    let claimed: HashSet<PathKey> = requests
        .iter()
        .map(|request| request.key.clone())
        .chain(recorded.keys().cloned())
        .collect();
    let mut tree = DirTree::new(version_dir, links);
    let mut files = HashMap::new();
    let mut jobs = Vec::new();
    let mut seen = HashSet::new();
    for request in requests {
        if !seen.insert(&request.key) {
            continue;
        }
        // 期望状态的落点已过校验，过不了的只能来自账本。
        let relative = SafeRelativePath::new(request.path.as_str()).map_err(|err| {
            invalid_ledger(
                version_dir,
                &format!("落点 {} 不是安全的相对路径：{err}", request.path),
            )
        })?;
        let disabled_key = PathKey::of(&format!("{}{DISABLED_SUFFIX}", request.path));
        let allow_disabled = !claimed.contains(&disabled_key);
        let Some(found) = tree.locate(&relative, allow_disabled).await? else {
            continue;
        };
        let trusted = recorded
            .get(&request.key)
            .copied()
            .filter(|file| unchanged_since_written(file, &found, request.algo));
        match trusted {
            Some(file) => {
                let sha1 = request
                    .want_sha1
                    .then(|| sha1_of(&file.written).or_else(|| file.sha1.clone()))
                    .flatten();
                if request.want_sha1 && sha1.is_none() {
                    jobs.push(Job::new(request, found, Some(file.written.clone())));
                } else {
                    files.insert(
                        request.key.clone(),
                        found.into_disk_file(file.written.clone(), sha1),
                    );
                }
            }
            None => jobs.push(Job::new(request, found, None)),
        }
    }

    if jobs.iter().any(Job::strips_filled_lines) {
        // 读不懂照实报错：当成没补过，补进去的行就被算成玩家改的。
        let filled = read_filled_lines(version_dir).await?;
        for job in jobs.iter_mut().filter(|job| job.known.is_none()) {
            job.filled = filled
                .lines_for(&job.found.relative)
                .map(<[String]>::to_vec);
        }
    }
    let mut pending = jobs.into_iter();
    let mut running = JoinSet::new();
    loop {
        while running.len() < HASH_CONCURRENCY {
            let Some(job) = pending.next() else { break };
            running.spawn(measure(job));
        }
        let Some(done) = running.join_next().await else {
            break;
        };
        let (key, file) = done??;
        files.insert(key, file);
    }

    let known: HashSet<PathKey> = seen
        .into_iter()
        .cloned()
        .chain(recorded.into_keys())
        .collect();
    let extra_mods = count_extra_mods(&mut tree, &known).await?;
    Ok(DiskSnapshot { files, extra_mods })
}

/// 前缀认不出（更新的版本写的）时按 sha1 算：算出来与账本对不上，文件按改过处理，宁可多备份一份也不当成没改。
/// 大小与修改时间都对上时仍直接取账本值，不受影响。
fn algo_of(checksum: &Checksum) -> ChecksumAlgo {
    checksum.algo().unwrap_or(ChecksumAlgo::Sha1)
}

/// 要另记 sha1 的压缩包：.jar 与 .zip，停用名同样算。记账一方与快照用同一口径，快路径才取得到账本里的 sha1。
pub(crate) fn is_archive(path: &str) -> bool {
    let folded = fold_case(strip_disabled(path));
    folded.ends_with(".jar") || folded.ends_with(".zip")
}

fn sha1_of(checksum: &Checksum) -> Option<String> {
    checksum.as_str().strip_prefix("sha1:").map(str::to_owned)
}

/// 停用改名不动大小与修改时间，所以停用着的文件同样走快路径。
fn unchanged_since_written(file: &LedgerFile, found: &Found, algo: ChecksumAlgo) -> bool {
    algo_of(&file.written) == algo
        && file.size == found.size
        && file.mtime_ms.is_some()
        && file.mtime_ms == found.mtime_ms
}

/// 盘上找到的一个落点。
struct Found {
    /// 盘上的实际写法，不含 .disabled。
    relative: String,
    /// 盘上的实际位置，停用的带着 .disabled。
    absolute: PathBuf,
    disabled: bool,
    size: u64,
    mtime_ms: Option<i64>,
}

impl Found {
    fn into_disk_file(self, checksum: Checksum, sha1: Option<String>) -> DiskFile {
        DiskFile {
            path: self.relative,
            disabled: self.disabled,
            size: self.size,
            mtime_ms: self.mtime_ms,
            checksum,
            sha1,
        }
    }
}

/// 快路径走不通、要读文件的一项。
struct Job {
    key: PathKey,
    found: Found,
    algo: ChecksumAlgo,
    want_sha1: bool,
    /// 快路径已取到账本的 written，只差 sha1。
    known: Option<Checksum>,
    /// 启动时补进这份模组默认设置的行，算之前先去掉。
    filled: Option<Vec<String>>,
}

impl Job {
    fn new(request: &DiskRequest, found: Found, known: Option<Checksum>) -> Self {
        Self {
            key: request.key.clone(),
            found,
            algo: request.algo,
            want_sha1: request.want_sha1,
            known,
            filled: None,
        }
    }

    fn strips_filled_lines(&self) -> bool {
        self.known.is_none()
            && MOD_DEFAULT_OPTIONS
                .iter()
                .any(|path| path.eq_ignore_ascii_case(&self.found.relative))
    }
}

async fn measure(job: Job) -> Result<(PathKey, DiskFile)> {
    let Job {
        key,
        found,
        algo,
        want_sha1,
        known,
        filled,
    } = job;
    let file = match (known, filled) {
        (Some(known), _) => {
            let sha1 = petalfall_base::fs::sha1_hex(&found.absolute).await?;
            found.into_disk_file(known, Some(sha1))
        }
        (None, Some(lines)) => {
            let bytes = tokio::fs::read(&found.absolute)
                .await
                .map_err(|source| io_error(&found.absolute, source))?;
            let content = without_lines(&bytes, &lines).unwrap_or(bytes);
            let sha1 = want_sha1
                .then(|| sha1_of(&checksum_bytes(&content, ChecksumAlgo::Sha1)))
                .flatten();
            let checksum = checksum_bytes(&content, algo);
            // 大小与校验值同一口径，都是去掉补行之后的：账本记的是落樱写下时的样子。
            let size = content.len() as u64;
            DiskFile {
                size,
                ..found.into_disk_file(checksum, sha1)
            }
        }
        (None, None) => {
            let checksum = checksum_file(&found.absolute, algo).await?;
            let sha1 = match (want_sha1, sha1_of(&checksum)) {
                (false, _) => None,
                (true, Some(sha1)) => Some(sha1),
                (true, None) => Some(petalfall_base::fs::sha1_hex(&found.absolute).await?),
            };
            found.into_disk_file(checksum, sha1)
        }
    };
    Ok((key, file))
}

/// mods/ 下一层的 .jar 与 .jar.disabled 里，不在 `known` 里的个数。
async fn count_extra_mods(tree: &mut DirTree<'_>, known: &HashSet<PathKey>) -> Result<usize> {
    let Some(root) = tree.listing("").await? else {
        return Ok(0);
    };
    let Some(mods) = pick(root, "mods", |kind| kind != Kind::File) else {
        return Ok(0);
    };
    let Some(listing) = tree.listing(&mods.name).await? else {
        return Ok(0);
    };
    Ok(listing
        .values()
        .flatten()
        .filter(|entry| entry.kind != Kind::Dir)
        .map(|entry| format!("{}/{}", mods.name, entry.name))
        .filter(|path| {
            is_mod_path(path)
                && !known.contains(&PathKey::of(path))
                && !known.contains(&PathKey::of(strip_disabled(path)))
        })
        .count())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinkPolicy {
    Reject,
    Skip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Dir,
    /// 符号链接或目录联接（Windows 上两者都算）。
    Link,
    File,
}

#[derive(Debug, Clone)]
struct Entry {
    name: String,
    kind: Kind,
}

/// 一个目录的条目，按 [`fold_case`] 折叠后的名字分组。
type Listing = HashMap<String, Vec<Entry>>;

/// 实例目录下按需列出的目录。
struct DirTree<'a> {
    root: &'a Path,
    links: LinkPolicy,
    /// 实际写法的相对目录（实例目录本身为空串）到它的条目；不在为 None。
    listings: HashMap<String, Option<Listing>>,
}

impl<'a> DirTree<'a> {
    fn new(root: &'a Path, links: LinkPolicy) -> Self {
        Self {
            root,
            links,
            listings: HashMap::new(),
        }
    }

    async fn listing(&mut self, dir: &str) -> Result<Option<&Listing>> {
        if !self.listings.contains_key(dir) {
            let listing = self.read(dir).await?;
            self.listings.insert(dir.to_owned(), listing);
        }
        Ok(self.listings.get(dir).and_then(Option::as_ref))
    }

    async fn read(&self, dir: &str) -> Result<Option<Listing>> {
        let path = native(self.root, dir);
        if !dir.is_empty() {
            let relative = SafeRelativePath::new(dir).map_err(|err| {
                io_error(
                    &path,
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!("盘上的目录名不是安全的相对路径：{err}"),
                    ),
                )
            })?;
            if let Some(level) = first_link_level(self.root, &relative).await? {
                return match self.links {
                    LinkPolicy::Reject => Err(alias(self.root, &level)),
                    LinkPolicy::Skip => Ok(None),
                };
            }
        }
        let mut reader = match tokio::fs::read_dir(&path).await {
            Ok(reader) => reader,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(io_error(&path, source)),
        };
        let mut listing = Listing::new();
        while let Some(entry) = reader
            .next_entry()
            .await
            .map_err(|source| io_error(&path, source))?
        {
            // 账本与整合包里的落点都是 UTF-8。转不成 UTF-8 的名字（Windows 上只有带孤立代理项的）配不上任何落点，
            // 也不算进多出来的 Mod。
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            // 列目录给的类型不跟随链接：Windows 上符号链接与目录联接的 is_symlink 都为真。
            let file_type = entry
                .file_type()
                .await
                .map_err(|source| io_error(&entry.path(), source))?;
            let kind = if file_type.is_symlink() {
                Kind::Link
            } else if file_type.is_dir() {
                Kind::Dir
            } else {
                Kind::File
            };
            listing
                .entry(fold_case(&name))
                .or_default()
                .push(Entry { name, kind });
        }
        Ok(Some(listing))
    }

    async fn locate(
        &mut self,
        relative: &SafeRelativePath,
        allow_disabled: bool,
    ) -> Result<Option<Found>> {
        let (dirs, name) = relative
            .as_str()
            .rsplit_once('/')
            .unwrap_or(("", relative.as_str()));
        let mut dir = String::new();
        for segment in dirs.split('/').filter(|segment| !segment.is_empty()) {
            let Some(listing) = self.listing(&dir).await? else {
                return Ok(None);
            };
            // 联接也往下走：列它之前的 first_link_level 会把它拦下。
            let Some(next) = pick(listing, segment, |kind| kind != Kind::File) else {
                return Ok(None);
            };
            dir = join(&dir, &next.name);
        }
        let Some(listing) = self.listing(&dir).await? else {
            return Ok(None);
        };
        let (entry, disabled) = match pick(listing, name, |_| true) {
            Some(entry) => (entry, false),
            None if allow_disabled => {
                match pick(listing, &format!("{name}{DISABLED_SUFFIX}"), |_| true) {
                    Some(entry) => (entry, true),
                    None => return Ok(None),
                }
            }
            None => return Ok(None),
        };
        let on_disk = join(&dir, &entry.name);
        let absolute = native(self.root, &on_disk);
        if entry.kind == Kind::Link {
            return match self.links {
                LinkPolicy::Reject => Err(alias(self.root, &on_disk)),
                LinkPolicy::Skip => Ok(None),
            };
        }
        let meta = match tokio::fs::symlink_metadata(&absolute).await {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(io_error(&absolute, source)),
        };
        if meta.file_type().is_symlink() {
            return match self.links {
                LinkPolicy::Reject => Err(alias(self.root, &on_disk)),
                LinkPolicy::Skip => Ok(None),
            };
        }
        if meta.is_dir() {
            return Err(io_error(
                &absolute,
                std::io::Error::new(std::io::ErrorKind::IsADirectory, "此处是目录，不是文件"),
            ));
        }
        let relative = if disabled {
            strip_disabled(&on_disk).to_owned()
        } else {
            on_disk
        };
        Ok(Some(Found {
            relative,
            absolute,
            disabled,
            size: meta.len(),
            mtime_ms: mtime_ms(&meta),
        }))
    }
}

/// 名字折叠后与 `name` 相同、类型合 `accept` 的条目。区分大小写的盘上可能有几个只差大小写的：与要找的写法完全
/// 相同的优先，其余取名字排在最前的，结果不随列目录的顺序变。
fn pick(listing: &Listing, name: &str, accept: impl Fn(Kind) -> bool) -> Option<Entry> {
    listing
        .get(&fold_case(name))?
        .iter()
        .filter(|entry| accept(entry.kind))
        .min_by(|a, b| (a.name != name, &a.name).cmp(&(b.name != name, &b.name)))
        .cloned()
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

/// 正斜杠相对路径按段拼到实例目录下，报错时带出的路径与盘上看到的一致。
fn native(root: &Path, relative: &str) -> PathBuf {
    relative
        .split('/')
        .filter(|segment| !segment.is_empty())
        .fold(root.to_path_buf(), |path, segment| path.join(segment))
}

fn alias(root: &Path, level: &str) -> CoreError {
    SyncError::AliasInPath {
        path: native(root, level),
    }
    .into()
}

fn io_error(path: &Path, source: std::io::Error) -> CoreError {
    petalfall_base::Error::Io {
        path: path.to_owned(),
        source,
    }
    .into()
}

fn invalid_ledger(version_dir: &Path, reason: &str) -> CoreError {
    CoreError::JsonFileInvalid {
        path: meta_dir(version_dir).join(SYNC_STATE_FILE),
        source: <serde_json::Error as serde::de::Error>::custom(reason),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    use petalfall_modpack::OverrideEntry;
    use petalfall_modplatform::Platform;

    use crate::game_lang::{filled_lines_path, record_filled_lines};
    use crate::pack_sync::model::{Binding, DesiredFile, FileFetch, PackFile, VersionRef};
    use crate::pack_sync::policy::policy_for;
    use crate::pack_sync::store::{
        Established, HashSource, Lenient, PackRecord, Provenance, SYNC_STATE_FORMAT,
    };

    struct Scene {
        _temp: tempfile::TempDir,
        dir: PathBuf,
    }

    impl Scene {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let dir = temp.path().join("versions").join("Pack");
            std::fs::create_dir_all(&dir).unwrap();
            Self { _temp: temp, dir }
        }

        fn write(&self, relative: &str, bytes: &[u8]) -> PathBuf {
            let path = native(&self.dir, relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, bytes).unwrap();
            path
        }
    }

    fn sha1(bytes: &[u8]) -> Checksum {
        checksum_bytes(bytes, ChecksumAlgo::Sha1)
    }

    fn crc32(bytes: &[u8]) -> Checksum {
        checksum_bytes(bytes, ChecksumAlgo::Crc32)
    }

    fn hex(checksum: &Checksum) -> String {
        sha1_of(checksum).unwrap()
    }

    fn recorded(
        path: &str,
        origin: FileOrigin,
        written: Checksum,
        size: u64,
        mtime_ms: Option<i64>,
    ) -> LedgerFile {
        LedgerFile {
            path: path.into(),
            origin: Lenient::Known(origin),
            policy: Lenient::Known(policy_for(path)),
            pack: written.clone(),
            pack_size: size,
            written,
            size,
            mtime_ms,
            sha512: None,
            sha1: None,
            provenance: Lenient::Known(Provenance::Unknown),
            project_id: None,
            version_id: None,
            from_version: Some("v1".into()),
            kept_away: false,
            extra: BTreeMap::new(),
        }
    }

    /// 盘上这份文件此刻的大小与修改时间记进账本，written 取给定的值。
    fn recorded_as_on_disk(
        scene: &Scene,
        path: &str,
        origin: FileOrigin,
        written: Checksum,
    ) -> LedgerFile {
        let meta = std::fs::metadata(native(&scene.dir, path)).unwrap();
        recorded(path, origin, written, meta.len(), mtime_ms(&meta))
    }

    fn ledger(files: Vec<LedgerFile>) -> SyncState {
        SyncState {
            format: SYNC_STATE_FORMAT,
            established: Lenient::Known(Established::Import),
            established_at: 1,
            pack: PackRecord {
                platform: Some(Platform::Modrinth),
                project_id: Some("proj".into()),
                version: None,
                sha512: None,
                size: None,
                hash_source: Lenient::Known(HashSource::Computed),
                minecraft: "1.21.1".into(),
                loader: None,
                extra: BTreeMap::new(),
            },
            files,
            extra: BTreeMap::new(),
        }
    }

    fn remote(path: &str, bytes: &[u8]) -> DesiredFile {
        DesiredFile {
            key: PathKey::of(path),
            path: SafeRelativePath::new(path).unwrap(),
            origin: FileOrigin::Remote,
            policy: policy_for(path),
            pack: sha1(bytes),
            size: bytes.len() as u64,
            sha512: None,
            fetch: FileFetch::Remote {
                urls: vec![format!("https://cdn.modrinth.com/{path}")],
            },
            optional: false,
            rewrite: None,
        }
    }

    fn bundled(path: &str, bytes: &[u8]) -> DesiredFile {
        let path_safe = SafeRelativePath::new(path).unwrap();
        DesiredFile {
            key: PathKey::of(path),
            path: path_safe.clone(),
            origin: FileOrigin::Override,
            policy: policy_for(path),
            pack: crc32(bytes),
            size: bytes.len() as u64,
            sha512: None,
            fetch: FileFetch::PackEntry(OverrideEntry {
                index: 0,
                entry_name: format!("overrides/{path}"),
                path: path_safe,
                size: bytes.len() as u64,
                crc32: crc32fast::hash(bytes),
            }),
            optional: false,
            rewrite: None,
        }
    }

    fn desired(files: Vec<DesiredFile>) -> DesiredState {
        DesiredState {
            binding: Some(Binding {
                platform: Platform::Modrinth,
                project_id: "proj".into(),
            }),
            signed: None,
            version: VersionRef {
                version_id: "v2".into(),
                version_number: None,
                name: None,
                published_at: None,
            },
            pack: PackFile {
                url: "https://cdn.modrinth.com/pack.mrpack".into(),
                file_name: "pack.mrpack".into(),
                sha1: None,
                sha512: Some("ab".repeat(64)),
                size: 1,
                send_cdn_credential: false,
            },
            name: "Pack".into(),
            minecraft: "1.21.1".into(),
            loader: None,
            recommended_ram_mb: None,
            source_format: None,
            remote_files: files
                .iter()
                .filter(|file| file.origin == FileOrigin::Remote)
                .count(),
            override_files: files
                .iter()
                .filter(|file| file.origin == FileOrigin::Override)
                .count(),
            files,
        }
    }

    fn request(path: &str, algo: ChecksumAlgo) -> DiskRequest {
        DiskRequest {
            key: PathKey::of(path),
            path: path.into(),
            algo,
            want_sha1: false,
        }
    }

    fn set_mtime(path: &Path, at: std::time::SystemTime) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(at)
            .unwrap();
    }

    #[test]
    fn requests_cover_the_ledger_and_the_new_files_once_each() {
        let mut kept_away = recorded(
            "config/gone.json",
            FileOrigin::Override,
            crc32(b"g"),
            1,
            None,
        );
        kept_away.kept_away = true;
        let mut future = recorded("kubejs/a.js", FileOrigin::Remote, sha1(b"k"), 1, None);
        future.written = serde_json::from_str("\"blake3:00ff\"").unwrap();
        let state = ledger(vec![
            recorded("Mods/A.jar", FileOrigin::Remote, sha1(b"a1"), 2, None),
            recorded("mods/c.jar", FileOrigin::Remote, sha1(b"c1"), 2, None),
            recorded(
                "resourcepacks/Old.zip",
                FileOrigin::Override,
                crc32(b"o"),
                1,
                None,
            ),
            kept_away,
            future,
        ]);
        let pack = desired(vec![
            remote("mods/a.jar", b"a2"),
            remote("mods/b.jar", b"b"),
            bundled("mods/c.jar", b"c2"),
            bundled("config/new.json", b"n"),
            bundled("resourcepacks/New.ZIP", b"z"),
        ]);

        let requests = requests_for(&pack, Some(&state));
        let shape: Vec<(&str, &str, ChecksumAlgo, bool)> = requests
            .iter()
            .map(|r| (r.key.as_str(), r.path.as_str(), r.algo, r.want_sha1))
            .collect();
        assert_eq!(
            shape,
            vec![
                (
                    "config/gone.json",
                    "config/gone.json",
                    ChecksumAlgo::Crc32,
                    false
                ),
                (
                    "config/new.json",
                    "config/new.json",
                    ChecksumAlgo::Crc32,
                    false
                ),
                // 认不出的算法按 sha1 看。
                ("kubejs/a.js", "kubejs/a.js", ChecksumAlgo::Sha1, false),
                // 账本里有的取账本的写法与算法。
                ("mods/a.jar", "Mods/A.jar", ChecksumAlgo::Sha1, false),
                ("mods/b.jar", "mods/b.jar", ChecksumAlgo::Sha1, false),
                // 账本里是远程文件，新版改成了覆盖的 jar：算法仍按账本，另要 sha1。
                ("mods/c.jar", "mods/c.jar", ChecksumAlgo::Sha1, true),
                (
                    "resourcepacks/new.zip",
                    "resourcepacks/New.ZIP",
                    ChecksumAlgo::Crc32,
                    true
                ),
                (
                    "resourcepacks/old.zip",
                    "resourcepacks/Old.zip",
                    ChecksumAlgo::Crc32,
                    true
                ),
            ]
        );
        assert_eq!(requests_for(&pack, None).len(), 5);
    }

    #[tokio::test]
    async fn the_fast_path_trusts_the_ledger_without_reading_the_file() {
        let scene = Scene::new();
        let path = scene.write("config/a.json", b"aaaa");
        let written_at = std::fs::metadata(&path).unwrap().modified().unwrap();
        let state = ledger(vec![recorded_as_on_disk(
            &scene,
            "config/a.json",
            FileOrigin::Override,
            crc32(b"aaaa"),
        )]);
        // 同样大小、同样修改时间的别的内容：快路径不读文件，仍取账本值。
        std::fs::write(&path, b"bbbb").unwrap();
        set_mtime(&path, written_at);
        let requests = [ledger_request(&state.files[0])];

        let snap = snapshot(&scene.dir, &requests, Some(&state)).await.unwrap();
        let file = &snap.files[&PathKey::of("config/a.json")];
        assert_eq!(file.checksum, crc32(b"aaaa"));
        assert_eq!(file.size, 4);
        assert_eq!(file.mtime_ms, state.files[0].mtime_ms);

        // 修改时间变了就读文件算。
        set_mtime(&path, written_at + Duration::from_secs(2));
        let snap = snapshot(&scene.dir, &requests, Some(&state)).await.unwrap();
        assert_eq!(
            snap.files[&PathKey::of("config/a.json")].checksum,
            crc32(b"bbbb")
        );

        // 账本没记修改时间时也读文件算。
        let mut untimed = state.clone();
        untimed.files[0].mtime_ms = None;
        set_mtime(&path, written_at);
        let snap = snapshot(&scene.dir, &requests, Some(&untimed))
            .await
            .unwrap();
        assert_eq!(
            snap.files[&PathKey::of("config/a.json")].checksum,
            crc32(b"bbbb")
        );
    }

    #[tokio::test]
    async fn filled_lines_are_removed_before_comparing_mod_default_options() {
        let scene = Scene::new();
        const WRITTEN: &[u8] = b"fov:0.5\n";
        scene.write("config/yosbr/options.txt", b"fov:0.5\nlang:zh_cn\n");
        record_filled_lines(
            &scene.dir,
            &[("config/yosbr/options.txt", vec!["lang:zh_cn".into()])],
        )
        .await
        .unwrap();
        // 根目录的 options.txt 不在记账范围：同样的行照算。
        scene.write("options.txt", b"fov:0.5\nlang:zh_cn\n");
        let state = ledger(vec![
            recorded(
                "config/yosbr/options.txt",
                FileOrigin::Override,
                crc32(WRITTEN),
                8,
                None,
            ),
            recorded("options.txt", FileOrigin::Override, crc32(WRITTEN), 8, None),
        ]);
        let requests: Vec<_> = state.files.iter().map(ledger_request).collect();

        let snap = snapshot(&scene.dir, &requests, Some(&state)).await.unwrap();
        let yosbr = &snap.files[&PathKey::of("config/yosbr/options.txt")];
        assert_eq!(yosbr.checksum, state.files[0].written);
        assert_eq!(yosbr.size, state.files[0].size);
        let options = &snap.files[&PathKey::of("options.txt")];
        assert_eq!(options.checksum, crc32(b"fov:0.5\nlang:zh_cn\n"));
        assert_eq!(options.size, 19);
    }

    #[tokio::test]
    async fn an_unreadable_filled_lines_record_is_an_error() {
        let scene = Scene::new();
        scene.write("config/defaultoptions/options.txt", b"fov:0.5\n");
        let record = filled_lines_path(&scene.dir);
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        std::fs::write(&record, b"{ not json").unwrap();
        let requests = [request(
            "config/defaultoptions/options.txt",
            ChecksumAlgo::Crc32,
        )];

        let err = snapshot(&scene.dir, &requests, None).await.unwrap_err();
        assert!(
            matches!(&err, CoreError::JsonFileInvalid { path, .. } if *path == record),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn disabled_names_and_other_spellings_are_found() {
        let scene = Scene::new();
        scene.write("mods/Sodium.JAR.Disabled", b"sodium");
        scene.write("Config/Foo.json", b"foo");
        scene.write("mods/both.jar", b"on");
        scene.write("mods/both.jar.disabled", b"off");
        let requests = [
            request("mods/sodium.jar", ChecksumAlgo::Sha1),
            request("config/foo.json", ChecksumAlgo::Crc32),
            request("mods/both.jar", ChecksumAlgo::Sha1),
        ];

        let snap = snapshot(&scene.dir, &requests, None).await.unwrap();
        assert_eq!(
            snap.files[&PathKey::of("mods/sodium.jar")],
            DiskFile {
                path: "mods/Sodium.JAR".into(),
                disabled: true,
                size: 6,
                mtime_ms: snap.files[&PathKey::of("mods/sodium.jar")].mtime_ms,
                checksum: sha1(b"sodium"),
                sha1: None,
            }
        );
        assert!(
            snap.files[&PathKey::of("mods/sodium.jar")]
                .mtime_ms
                .is_some()
        );
        let foo = &snap.files[&PathKey::of("config/foo.json")];
        assert_eq!(
            (foo.path.as_str(), foo.disabled),
            ("Config/Foo.json", false)
        );
        assert_eq!(foo.checksum, crc32(b"foo"));
        // 原名与停用名都在时取原名。
        let both = &snap.files[&PathKey::of("mods/both.jar")];
        assert_eq!((both.disabled, &both.checksum), (false, &sha1(b"on")));
    }

    #[tokio::test]
    async fn missing_files_are_absent_from_the_snapshot() {
        let scene = Scene::new();
        scene.write("config/a.json", b"a");
        let requests = [
            request("config/missing.json", ChecksumAlgo::Crc32),
            request("kubejs/none/a.js", ChecksumAlgo::Sha1),
            // 上一级是文件不是目录。
            request("config/a.json/b.json", ChecksumAlgo::Crc32),
        ];
        let snap = snapshot(&scene.dir, &requests, None).await.unwrap();
        assert_eq!(snap, DiskSnapshot::default());

        let gone = scene.dir.join("no-such-instance");
        let snap = snapshot(&gone, &requests, None).await.unwrap();
        assert_eq!(snap, DiskSnapshot::default());
    }

    #[tokio::test]
    async fn override_archives_get_a_sha1() {
        let scene = Scene::new();
        scene.write("resourcepacks/Known.zip", b"known");
        scene.write("resourcepacks/Old.zip", b"old");
        scene.write("resourcepacks/New.zip", b"new");
        let mut known = recorded_as_on_disk(
            &scene,
            "resourcepacks/Known.zip",
            FileOrigin::Override,
            crc32(b"known"),
        );
        // 账本记着的 sha1 直接用，不读文件。
        known.sha1 = Some("00".repeat(20));
        let old = recorded_as_on_disk(
            &scene,
            "resourcepacks/Old.zip",
            FileOrigin::Override,
            crc32(b"old"),
        );
        let state = ledger(vec![known, old]);
        let pack = desired(vec![bundled("resourcepacks/New.zip", b"new")]);
        let requests = requests_for(&pack, Some(&state));

        let snap = snapshot(&scene.dir, &requests, Some(&state)).await.unwrap();
        let known = &snap.files[&PathKey::of("resourcepacks/known.zip")];
        assert_eq!(
            (&known.checksum, known.sha1.as_deref()),
            (&crc32(b"known"), Some("00".repeat(20).as_str()))
        );
        // 快路径取到 written，账本缺 sha1 时只为它读文件。
        let old = &snap.files[&PathKey::of("resourcepacks/old.zip")];
        assert_eq!(
            (&old.checksum, old.sha1.clone()),
            (&crc32(b"old"), Some(hex(&sha1(b"old"))))
        );
        let new = &snap.files[&PathKey::of("resourcepacks/new.zip")];
        assert_eq!(
            (&new.checksum, new.sha1.clone()),
            (&crc32(b"new"), Some(hex(&sha1(b"new"))))
        );
    }

    #[tokio::test]
    async fn extra_mods_count_only_unknown_jars_directly_under_mods() {
        let scene = Scene::new();
        for (path, bytes) in [
            ("mods/ledger.jar", &b"l"[..]),
            ("mods/off.jar.disabled", b"o"),
            ("mods/present.jar", b"p"),
            ("mods/Player.JAR", b"x"),
            ("mods/old.jar.Disabled", b"y"),
            ("mods/notes.txt", b"n"),
            ("mods/pack.zip", b"z"),
            ("mods/sub/deep.jar", b"d"),
        ] {
            scene.write(path, bytes);
        }
        let state = ledger(vec![
            recorded("mods/ledger.jar", FileOrigin::Remote, sha1(b"l"), 1, None),
            recorded("mods/off.jar", FileOrigin::Remote, sha1(b"o"), 1, None),
        ]);
        let pack = desired(vec![
            remote("mods/present.jar", b"p"),
            remote("mods/desired.jar", b"d"),
        ]);
        let requests = requests_for(&pack, Some(&state));

        let snap = snapshot(&scene.dir, &requests, Some(&state)).await.unwrap();
        assert_eq!(snap.extra_mods, 2);
        assert!(snap.files[&PathKey::of("mods/off.jar")].disabled);
        assert!(!snap.files.contains_key(&PathKey::of("mods/desired.jar")));
    }

    #[tokio::test]
    async fn a_ledger_path_outside_the_instance_is_an_invalid_ledger() {
        let scene = Scene::new();
        let requests = [request("../other/options.txt", ChecksumAlgo::Crc32)];
        let err = snapshot(&scene.dir, &requests, None).await.unwrap_err();
        assert!(
            matches!(&err, CoreError::JsonFileInvalid { path, .. } if *path == meta_dir(&scene.dir).join(SYNC_STATE_FILE)),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn a_directory_where_a_file_belongs_is_an_error() {
        let scene = Scene::new();
        std::fs::create_dir_all(scene.dir.join("config").join("a.json")).unwrap();
        let requests = [request("config/a.json", ChecksumAlgo::Crc32)];
        let err = snapshot(&scene.dir, &requests, None).await.unwrap_err();
        assert!(
            matches!(
                &err,
                CoreError::Base(petalfall_base::Error::Io { path, source })
                    if *path == scene.dir.join("config").join("a.json")
                        && source.kind() == std::io::ErrorKind::IsADirectory
            ),
            "{err:?}"
        );
    }

    /// 目录联接不要管理员权限，玩家让几个实例共用配置时常这样建。
    #[cfg(windows)]
    fn junction(link: &Path, target: &Path) {
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::fs::create_dir_all(target).unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn junctions_on_the_way_or_at_the_file_are_refused() {
        let scene = Scene::new();
        let shared = scene._temp.path().join("shared-config");
        junction(&scene.dir.join("config"), &shared);
        std::fs::write(shared.join("a.json"), b"a").unwrap();
        let err = snapshot(
            &scene.dir,
            &[request("config/a.json", ChecksumAlgo::Crc32)],
            None,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(&err, CoreError::PackSync(SyncError::AliasInPath { path }) if *path == scene.dir.join("config")),
            "{err:?}"
        );

        junction(
            &scene.dir.join("resourcepacks").join("Shared.zip"),
            &scene._temp.path().join("shared-pack"),
        );
        let err = snapshot(
            &scene.dir,
            &[request("resourcepacks/shared.zip", ChecksumAlgo::Crc32)],
            None,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(
                &err,
                CoreError::PackSync(SyncError::AliasInPath { path })
                    if *path == scene.dir.join("resourcepacks").join("Shared.zip")
            ),
            "{err:?}"
        );

        // 只为数多出来的 Mod 列 mods/ 时同样拦下。
        junction(
            &scene.dir.join("mods"),
            &scene._temp.path().join("shared-mods"),
        );
        let err = snapshot(&scene.dir, &[], None).await.unwrap_err();
        assert!(
            matches!(&err, CoreError::PackSync(SyncError::AliasInPath { path }) if *path == scene.dir.join("mods")),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn disabled_fallback_does_not_alias_a_file_claimed_by_its_own_disabled_key() {
        use petalfall_install::GameLayout;

        use crate::pack_sync::model::{Action, Attributions, PlanChoices, StashClass};
        use crate::pack_sync::planner::{PlanInput, plan};

        // 方向一：v1 账本自带 mods/x.jar.disabled，v2 改成启用名 mods/x.jar（同字节与异字节都不冲突）。
        for v2_bytes in [&b"v1-mod"[..], &b"v2-mod"[..]] {
            let scene = Scene::new();
            scene.write("mods/x.jar.disabled", b"v1-mod");
            let state = ledger(vec![recorded_as_on_disk(
                &scene,
                "mods/x.jar.disabled",
                FileOrigin::Remote,
                sha1(b"v1-mod"),
            )]);
            let target = desired(vec![remote("mods/x.jar", v2_bytes)]);
            let requests = requests_for(&target, Some(&state));
            let snap = snapshot(&scene.dir, &requests, Some(&state)).await.unwrap();

            assert!(!snap.files.contains_key(&PathKey::of("mods/x.jar")));
            let disabled_entry = &snap.files[&PathKey::of("mods/x.jar.disabled")];
            assert!(!disabled_entry.disabled);
            assert_eq!(snap.extra_mods, 0);

            let planned = plan(PlanInput {
                instance_name: "Pack",
                layout: &GameLayout::new(scene._temp.path()),
                desired: &target,
                from: None,
                ledger: &state,
                disk: &snap,
                attributions: &Attributions::default(),
                content_gates: &HashMap::new(),
                choices: &PlanChoices::default(),
                backfill: None,
            })
            .unwrap();
            let actions: Vec<(&str, Action, bool)> = planned
                .items
                .iter()
                .map(|item| (item.path.as_str(), item.action, item.as_disabled))
                .collect();
            assert_eq!(
                actions,
                vec![
                    ("mods/x.jar", Action::Add, false),
                    ("mods/x.jar.disabled", Action::Remove, false),
                ]
            );
        }

        // 方向二：v1 账本是 mods/x.jar，玩家把它停用成 mods/x.jar.disabled；v2 改为自带 mods/x.jar.disabled。
        let scene = Scene::new();
        scene.write("mods/x.jar.disabled", b"v1-mod");
        let meta = std::fs::metadata(native(&scene.dir, "mods/x.jar.disabled")).unwrap();
        let state = ledger(vec![recorded(
            "mods/x.jar",
            FileOrigin::Remote,
            sha1(b"v1-mod"),
            meta.len(),
            mtime_ms(&meta),
        )]);
        let target = desired(vec![remote("mods/x.jar.disabled", b"v2-mod")]);
        let requests = requests_for(&target, Some(&state));
        let snap = snapshot(&scene.dir, &requests, Some(&state)).await.unwrap();

        assert!(!snap.files.contains_key(&PathKey::of("mods/x.jar")));
        let disabled_entry = &snap.files[&PathKey::of("mods/x.jar.disabled")];
        assert!(!disabled_entry.disabled);

        let planned = plan(PlanInput {
            instance_name: "Pack",
            layout: &GameLayout::new(scene._temp.path()),
            desired: &target,
            from: None,
            ledger: &state,
            disk: &snap,
            attributions: &Attributions::default(),
            content_gates: &HashMap::new(),
            choices: &PlanChoices::default(),
            backfill: None,
        })
        .unwrap();
        let actions: Vec<(&str, Action, bool)> = planned
            .items
            .iter()
            .map(|item| (item.path.as_str(), item.action, item.as_disabled))
            .collect();
        assert_eq!(
            actions,
            vec![(
                "mods/x.jar.disabled",
                Action::Replace {
                    stash: StashClass::Player,
                },
                false,
            )]
        );
    }
}
