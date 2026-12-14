//! 从外面来的存档：在玩家给的压缩包或文件夹里找出存档、把压缩包里选中的几个解到暂存目录，以及落进 `saves`
//! 时用的名字。
//!
//! 存档就是 `level.dat` 所在的那一层文件夹。朋友发来的压缩包、网上下载的地图套几层的都有：直接压在根上、外面
//! 一层、外面几层，一个包里带几个存档，所以不看层级，只找 `level.dat`。存档里面再出现的 `level.dat`（Mod 自己
//! 的维度、存档内的备份）属于外层那个存档，不另算。
//!
//! 条目的路径校验与解压用恢复备份的那一套（[`crate::world_backup`]）。条目名的编码由调用方给解码函数：中文系统上
//! 的老打包工具写 GBK，认得它的是读整合包的那个 crate，而那个 crate 依赖这里。

use std::fs::{self, File};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};

use zip::ZipArchive;
use zip::result::ZipError;

use crate::content::footprint;
use crate::error::{Error, Result, WorldProblem};
use crate::level::{LevelSummary, MAX_DECOMPRESSED, parse_level_dat};
use crate::naming::{ILLEGAL_NAME_CHARS, is_safe_instance_id};
use crate::world_backup::{
    COPY_CHUNK, LEVEL_DAT, PackProgress, PlannedEntry, RESTORE_SUFFIX, SESSION_LOCK, WorldTree,
    check_entry_name, extract, is_reserved_name, walk, world_in_use,
};

/// 在所选的文件夹里往下找几层。`.minecraft/versions/<实例>/saves/<存档>` 是四层，再多一层余量；不封顶的话误选到
/// 盘根会把整个盘扫一遍。
const MAX_SEARCH_DEPTH: usize = 5;

/// 给不出像样的文件夹名时用它，与游戏自己的默认存档文件夹名相同。
const FALLBACK_FOLDER: &str = "World";

/// 条目名的解码：给出原始字节，认不出编码时为 `None`。
pub type NameDecoder = fn(&[u8]) -> Option<String>;

/// 在压缩包或文件夹里找到的一个存档。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundWorld {
    /// 存档在来源里的路径，以 `/` 连接；来源的根就是存档时为空串。
    pub path: String,
    /// 落进 `saves` 时用的文件夹名（还没看有没有重名），见 [`landing_name`]。
    pub folder: String,
    pub level: LevelSummary,
    pub size_bytes: u64,
}

/// 压缩包条目（以 `/` 分隔）是不是一个存档的 `level.dat`。不分大小写：解到 Windows 上之后游戏照样读得到
/// `Level.dat`，老打包工具改过大小写的地图包也要认成存档。
pub fn is_level_dat_entry(name: &str) -> bool {
    let last = name.rsplit_once('/').map_or(name, |(_, last)| last);
    last.eq_ignore_ascii_case(LEVEL_DAT)
}

/// 存档落进 `saves` 时用的文件夹名：换掉文件夹名里不能用的字符，换完仍不合用的改叫 `World`。
pub fn landing_name(raw: &str) -> String {
    let replaced: String = raw
        .chars()
        .map(|c| {
            if c.is_control() || ILLEGAL_NAME_CHARS.contains(&c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let name = replaced.trim().trim_end_matches(['.', ' ']);
    let usable = is_safe_instance_id(name)
        && !is_reserved_name(name)
        // 以它结尾的是恢复用的临时目录，列表里看不到。
        && !name.to_lowercase().ends_with(RESTORE_SUFFIX);
    if usable { name } else { FALLBACK_FOLDER }.to_owned()
}

/// 不与 `taken` 重名的名字：`name`、`name (1)`、`name (2)`……与游戏自己给重名存档起文件夹名同一规则，`name` 本来
/// 就带着序号时从它往后数，不叠成 `name (1) (1)`。
pub fn unique_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_owned();
    }
    let (base, number) = split_number(name);
    (number.saturating_add(1)..)
        .map(|n| format!("{base} ({n})"))
        .find(|candidate| !taken(candidate))
        .expect("序号用不完")
}

fn split_number(name: &str) -> (&str, u32) {
    name.strip_suffix(')')
        .and_then(|rest| rest.rsplit_once(" ("))
        .and_then(|(base, digits)| Some((base, digits.parse().ok()?)))
        .unwrap_or((name, 0))
}

/// `path` 的最后一段作文件夹名；来源的根就是存档时用来源自己的名字。
fn folder_for(path: &str, source_name: &str) -> String {
    let last = path.rsplit('/').next().unwrap_or(path);
    landing_name(if matches!(last, "" | ".") {
        source_name
    } else {
        last
    })
}

fn unusable(path: &Path, problem: WorldProblem) -> Error {
    Error::WorldUnusable {
        path: path.to_path_buf(),
        problem,
    }
}

/// 一个都没有时报错：有 `level.dat` 却都读不懂的报第一个的原因，否则报找不到存档。
fn require_some(
    source: &Path,
    found: Vec<FoundWorld>,
    unreadable: Option<WorldProblem>,
) -> Result<Vec<FoundWorld>> {
    if found.is_empty() {
        return Err(unusable(
            source,
            unreadable.unwrap_or(WorldProblem::NoWorld),
        ));
    }
    Ok(found)
}

// ---- 文件夹 ----

/// 在文件夹 `source` 里找存档，它自己就是存档时只有它一个。按路径排序；一个都没有时报
/// [`Error::WorldUnusable`]。不跟随符号链接与目录联接。
pub fn find_worlds_in_dir(source: &Path) -> Result<Vec<FoundWorld>> {
    let source_name = dir_source_name(source);
    let mut found = Vec::new();
    let mut unreadable = None;
    let mut pending = vec![(source.to_path_buf(), String::new(), 0)];
    while let Some((dir, path, depth)) = pending.pop() {
        let folder = folder_for(&path, &source_name);
        match fs::read(dir.join(LEVEL_DAT)) {
            Ok(bytes) => {
                match parse_level_dat(&bytes) {
                    Ok(level) => found.push(FoundWorld {
                        size_bytes: footprint(&dir)?.0,
                        path,
                        folder,
                        level,
                    }),
                    Err(err) => {
                        unreadable.get_or_insert(WorldProblem::Level {
                            world: folder,
                            cause: err.0,
                        });
                    }
                }
                continue;
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(Error::Io {
                    path: dir.join(LEVEL_DAT),
                    source,
                });
            }
        }
        if depth == MAX_SEARCH_DEPTH {
            continue;
        }
        let entries = match subdirs(&dir) {
            Ok(entries) => entries,
            // 选到盘根这类位置时会碰上没有权限的系统目录，跳过它们；玩家选的那一层读不了才算错。
            Err(source) if depth > 0 => {
                tracing::warn!(dir = %dir.display(), error = %source, "找存档时跳过读不了的文件夹");
                continue;
            }
            Err(source) => return Err(Error::Io { path: dir, source }),
        };
        for name in entries {
            let child = if path.is_empty() {
                name.clone()
            } else {
                format!("{path}/{name}")
            };
            pending.push((dir.join(&name), child, depth + 1));
        }
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    require_some(source, found, unreadable)
}

/// `path` 相对存档文件夹 `world` 的条目名，以 `/` 连接；不是合法 Unicode 的名字换上替换字符，界面上照样认得出是哪一项。
fn relative_entry(world: &Path, path: &Path) -> String {
    path.strip_prefix(world)
        .unwrap_or(path)
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn dir_source_name(source: &Path) -> String {
    source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// 把文件夹 `source` 里的 `worlds`（[`FoundWorld::path`]，以 `/` 连接）复制到 `staged` 下，第 i 个落在
/// `<staged>/<i>`；进度按它们的总量算。`staged` 必须已经存在。先把全部存档列一遍再写第一个字节：选中的文件夹
/// 已经不在报 [`WorldProblem::Gone`]，正被游戏打开报 [`Error::WorldInUse`]，里面有符号链接、目录联接或名字不是合法
/// Unicode 的项报 [`WorldProblem::Entry`]。任何层级的 `session.lock` 都不复制。失败与取消时不清理 `staged`，由调用方整个删掉。
///
/// 不要求有 `level.dat`：存档列表里照样列出没有它的文件夹（存盘中途崩溃时只剩 `level.dat_old`，游戏能从它读回），
/// 备份与导出都能做，复制也得能做。
pub fn stage_folder_worlds(
    source: &Path,
    worlds: &[String],
    staged: &Path,
    is_cancelled: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(PackProgress),
) -> Result<()> {
    let mut jobs = Vec::with_capacity(worlds.len());
    for (slot, world) in worlds.iter().enumerate() {
        // 路径由前端传回，只认找存档时给出的那种：逐段是普通的文件夹名，走不出 `source`。
        let segments_ok = world.is_empty()
            || world
                .split('/')
                .all(|part| !matches!(part, "" | "." | "..") && !part.contains(['\\', ':', '\0']));
        let dir = world
            .split('/')
            .filter(|part| !part.is_empty())
            .fold(source.to_path_buf(), |dir, part| dir.join(part));
        if !segments_ok || !dir.is_dir() {
            return Err(unusable(source, WorldProblem::Gone(world.clone())));
        }
        if world_in_use(&dir)? {
            return Err(Error::WorldInUse { path: dir });
        }
        let tree = walk(&dir).map_err(|err| match err {
            Error::BackupEntryUnsafe { entry, reason, .. } => unusable(
                &dir,
                WorldProblem::Entry {
                    entry,
                    rule: reason,
                },
            ),
            // 列存档内容时报这一种只因为文件名不是合法的 Unicode：是来源里的一项复制不了，不是备份坏了。
            Error::BackupArchive { path, .. } => unusable(
                &dir,
                WorldProblem::Entry {
                    entry: relative_entry(&dir, &path),
                    rule: "not_unicode",
                },
            ),
            other => other,
        })?;
        jobs.push((staged.join(slot.to_string()), tree));
    }
    copy_trees(&jobs, is_cancelled, progress)
}

/// 按 [`walk`] 列出的内容逐个复制，每 64 KiB 查一次取消。
fn copy_trees(
    jobs: &[(PathBuf, WorldTree)],
    is_cancelled: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(PackProgress),
) -> Result<()> {
    let files = jobs.iter().flat_map(|(_, tree)| &tree.files);
    let mut state = PackProgress {
        files_total: files.clone().count() as u64,
        files_done: 0,
        bytes_total: files.map(|(_, _, size)| size).sum(),
        bytes_done: 0,
    };
    progress(state);
    let mut buffer = vec![0u8; COPY_CHUNK];
    let under = |root: &Path, rel: &str| rel.split('/').fold(root.to_path_buf(), |p, s| p.join(s));
    for (dest, tree) in jobs {
        let dirs =
            std::iter::once(dest.clone()).chain(tree.dirs.iter().map(|rel| under(dest, rel)));
        for dir in dirs {
            fs::create_dir_all(&dir).map_err(|source| Error::Io { path: dir, source })?;
        }
        for (from, rel, _) in &tree.files {
            if is_cancelled() {
                return Err(Error::Cancelled);
            }
            let to = under(dest, rel);
            let read_io = |source| Error::Io {
                path: from.clone(),
                source,
            };
            let write_io = |source| Error::Io {
                path: to.clone(),
                source,
            };
            let mut input = File::open(from).map_err(read_io)?;
            let mut output = File::create(&to).map_err(write_io)?;
            loop {
                if is_cancelled() {
                    return Err(Error::Cancelled);
                }
                let n = input.read(&mut buffer).map_err(read_io)?;
                if n == 0 {
                    break;
                }
                output.write_all(&buffer[..n]).map_err(write_io)?;
                state.bytes_done += n as u64;
                progress(state);
            }
            state.files_done += 1;
            progress(state);
        }
    }
    Ok(())
}

/// 把 `staged` 下解好或复制好的存档逐个改名放进 `saves`：第 i 个用 `folders[i]`，重名时按 [`unique_name`] 加序号，
/// 不覆盖已有的任何东西。返回实际用的文件夹名。中途失败时已经放好的留在 `saves` 里（它们是完整的），报原错误。
pub fn place_staged(staged: &Path, folders: &[String], saves: &Path) -> Result<Vec<String>> {
    fs::create_dir_all(saves).map_err(|source| Error::Io {
        path: saves.to_path_buf(),
        source,
    })?;
    let mut placed = Vec::with_capacity(folders.len());
    for (slot, folder) in folders.iter().enumerate() {
        // 名字在盘上已经有了才算占用：Windows 不分大小写、8.3 短名也指得到别的文件夹，问文件系统比自己比可靠。
        // 查不了的也当占用，宁可多加一个序号，不往说不清的名字上放。
        let name = unique_name(
            folder,
            |candidate| !matches!(fs::symlink_metadata(saves.join(candidate)), Err(err) if err.kind() == std::io::ErrorKind::NotFound),
        );
        let from = staged.join(slot.to_string());
        let to = saves.join(&name);
        fs::rename(&from, &to).map_err(|source| Error::Io { path: to, source })?;
        placed.push(name);
    }
    Ok(placed)
}

/// `dir` 下的子文件夹名，不含链接、恢复用的临时目录与名字不是合法 Unicode 的。
fn subdirs(dir: &Path) -> std::io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        if let Ok(name) = entry.file_name().into_string()
            && !name.ends_with(RESTORE_SUFFIX)
        {
            names.push(name);
        }
    }
    Ok(names)
}

// ---- 压缩包 ----

/// 打开着的存档压缩包。
pub struct WorldArchive {
    path: PathBuf,
    archive: ZipArchive<BufReader<File>>,
    /// 与条目下标对应的条目名，已解码、路径分隔统一成 `/`。
    names: Vec<String>,
}

impl WorldArchive {
    pub fn open(path: &Path, decode: NameDecoder) -> Result<Self> {
        let file = File::open(path).map_err(|source| Error::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let mut archive =
            ZipArchive::new(BufReader::new(file)).map_err(|err| archive_error(path, err))?;
        let mut names = Vec::with_capacity(archive.len());
        for index in 0..archive.len() {
            // 只读条目头：加密的、压缩方式不支持的条目也要先列得出名字。
            let file = archive
                .by_index_raw(index)
                .map_err(|err| archive_error(path, err))?;
            let name = decode(file.name_raw()).unwrap_or_else(|| file.name().to_owned());
            // 老的 .NET 打包工具用反斜杠分隔。文件名里本来就不能有反斜杠，换掉不会有歧义，后面照常逐段校验。
            names.push(name.replace('\\', "/"));
        }
        Ok(Self {
            path: path.to_path_buf(),
            archive,
            names,
        })
    }

    /// 包里的存档，按路径排序；一个都没有时报 [`Error::WorldUnusable`]。
    pub fn worlds(&mut self) -> Result<Vec<FoundWorld>> {
        let source_name = self.source_name();
        let mut found = Vec::new();
        let mut unreadable = None;
        for (path, index) in self.roots() {
            let folder = folder_for(&path, &source_name);
            let bytes = self.read_entry(index)?;
            match parse_level_dat(&bytes) {
                Ok(level) => found.push(FoundWorld {
                    size_bytes: self.size_under(&path)?,
                    path,
                    folder,
                    level,
                }),
                Err(err) => {
                    unreadable.get_or_insert(WorldProblem::Level {
                        world: folder,
                        cause: err.0,
                    });
                }
            }
        }
        require_some(&self.path, found, unreadable)
    }

    /// 把 `worlds`（[`FoundWorld::path`]）解到 `staged` 下，第 i 个落在 `<staged>/<i>`；进度按它们的总量算。
    /// `staged` 必须已经存在。存档里的条目先全部过恢复备份的那套校验，再写第一个字节；`session.lock` 不解出。
    /// 失败与取消时不清理 `staged`，由调用方整个删掉。
    pub fn extract(
        &mut self,
        worlds: &[String],
        staged: &Path,
        is_cancelled: &dyn Fn() -> bool,
        progress: &mut dyn FnMut(PackProgress),
    ) -> Result<()> {
        let roots = self.roots();
        let mut plan = Vec::new();
        for (slot, world) in worlds.iter().enumerate() {
            if !roots.iter().any(|(path, _)| path == world) {
                return Err(unusable(&self.path, WorldProblem::Gone(world.clone())));
            }
            self.plan_world(world, slot, &mut plan)?;
        }
        extract(
            &mut self.archive,
            &self.path,
            &plan,
            staged,
            is_cancelled,
            progress,
        )
        .map_err(|err| match err {
            Error::BackupArchive { path, reason } => unusable(&path, WorldProblem::Archive(reason)),
            other => other,
        })
    }

    /// 压缩包去掉扩展名的文件名：根上就是存档时用它作文件夹名。
    fn source_name(&self) -> String {
        self.path
            .file_stem()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// 各存档的根与它 `level.dat` 的条目下标；在别的存档里面的不算。按路径排序。
    fn roots(&self) -> Vec<(String, usize)> {
        let mut candidates: Vec<(String, usize)> = self
            .names
            .iter()
            .enumerate()
            .filter(|(_, name)| is_level_dat_entry(name))
            .map(|(index, name)| {
                let parent = name.rsplit_once('/').map_or("", |(parent, _)| parent);
                (parent.to_owned(), index)
            })
            .collect();
        candidates.sort();
        let mut roots: Vec<(String, usize)> = Vec::new();
        for (path, index) in candidates {
            if !roots
                .iter()
                .any(|(root, _)| *root == path || relative_to(root, &path).is_some())
            {
                roots.push((path, index));
            }
        }
        roots
    }

    fn plan_world(&mut self, world: &str, slot: usize, plan: &mut Vec<PlannedEntry>) -> Result<()> {
        for (index, name) in self.names.iter().enumerate() {
            let Some(rel) = relative_to(world, name).filter(|rel| !rel.is_empty()) else {
                continue;
            };
            let refuse = |rule: &'static str| {
                unusable(
                    &self.path,
                    WorldProblem::Entry {
                        entry: name.clone(),
                        rule,
                    },
                )
            };
            let file = self
                .archive
                .by_index_raw(index)
                .map_err(|err| archive_error(&self.path, err))?;
            if file.is_symlink() {
                return Err(refuse("symlink"));
            }
            let parts = check_entry_name(rel).map_err(refuse)?;
            if parts
                .last()
                .is_some_and(|last| last.eq_ignore_ascii_case(SESSION_LOCK))
            {
                continue;
            }
            plan.push(PlannedEntry {
                index,
                rel: std::iter::once(slot.to_string())
                    .chain(parts.into_iter().map(str::to_owned))
                    .collect(),
                is_dir: name.ends_with('/'),
                size: file.size(),
                name: name.clone(),
            });
        }
        Ok(())
    }

    fn read_entry(&mut self, index: usize) -> Result<Vec<u8>> {
        let file = self
            .archive
            .by_index(index)
            .map_err(|err| archive_error(&self.path, err))?;
        let mut bytes = Vec::new();
        file.take(MAX_DECOMPRESSED)
            .read_to_end(&mut bytes)
            .map_err(|err| archive_error(&self.path, ZipError::Io(err)))?;
        Ok(bytes)
    }

    fn size_under(&mut self, world: &str) -> Result<u64> {
        let mut total = 0u64;
        for (index, name) in self.names.iter().enumerate() {
            if relative_to(world, name).is_some() {
                let file = self
                    .archive
                    .by_index_raw(index)
                    .map_err(|err| archive_error(&self.path, err))?;
                total = total.saturating_add(file.size());
            }
        }
        Ok(total)
    }
}

/// `name` 在 `root` 里面时相对它的路径；`root` 为空串时就是 `name` 自己。
fn relative_to<'a>(root: &str, name: &'a str) -> Option<&'a str> {
    if root.is_empty() {
        return Some(name);
    }
    name.strip_prefix(root)?.strip_prefix('/')
}

fn archive_error(path: &Path, err: ZipError) -> Error {
    unusable(path, WorldProblem::Archive(err.to_string()))
}

// ---- 统一入口 ----

/// 玩家选的来源：文件夹按文件夹找，其余都当 zip 打开。
pub enum WorldSource {
    Folder(PathBuf),
    Archive(WorldArchive),
}

impl WorldSource {
    pub fn open(path: &Path, decode: NameDecoder) -> Result<Self> {
        let meta = fs::metadata(path).map_err(|source| Error::Io {
            path: path.to_path_buf(),
            source,
        })?;
        if meta.is_dir() {
            Ok(Self::Folder(path.to_path_buf()))
        } else {
            WorldArchive::open(path, decode).map(Self::Archive)
        }
    }

    /// 来源里的存档，见 [`find_worlds_in_dir`] 与 [`WorldArchive::worlds`]。
    pub fn worlds(&mut self) -> Result<Vec<FoundWorld>> {
        match self {
            Self::Folder(dir) => find_worlds_in_dir(dir),
            Self::Archive(archive) => archive.worlds(),
        }
    }

    /// `world`（[`FoundWorld::path`]）落进 `saves` 时用的文件夹名，与 [`FoundWorld::folder`] 相同。
    pub fn folder_of(&self, world: &str) -> String {
        match self {
            Self::Folder(dir) => folder_for(world, &dir_source_name(dir)),
            Self::Archive(archive) => folder_for(world, &archive.source_name()),
        }
    }

    /// 把选中的存档解出或复制到 `staged` 下的序号目录，见 [`WorldArchive::extract`] 与 [`stage_folder_worlds`]。
    pub fn stage(
        &mut self,
        worlds: &[String],
        staged: &Path,
        is_cancelled: &dyn Fn() -> bool,
        progress: &mut dyn FnMut(PackProgress),
    ) -> Result<()> {
        match self {
            Self::Folder(dir) => stage_folder_worlds(dir, worlds, staged, is_cancelled, progress),
            Self::Archive(archive) => archive.extract(worlds, staged, is_cancelled, progress),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::level::tests::level_dat;
    use std::io::Write;
    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    fn utf8(raw: &[u8]) -> Option<String> {
        std::str::from_utf8(raw).ok().map(str::to_owned)
    }

    /// `(条目名, 内容)` 写成 zip；以 `/` 结尾的写目录条目。
    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let mut zip = ZipWriter::new(File::create(path).unwrap());
        let options = SimpleFileOptions::default();
        for (name, body) in entries {
            if name.ends_with('/') {
                zip.add_directory(*name, options).unwrap();
            } else {
                zip.start_file(*name, options).unwrap();
                zip.write_all(body).unwrap();
            }
        }
        zip.finish().unwrap();
    }

    fn found(path: &Path) -> Vec<(String, String)> {
        WorldArchive::open(path, utf8)
            .unwrap()
            .worlds()
            .unwrap()
            .into_iter()
            .map(|world| (world.path, world.folder))
            .collect()
    }

    fn pair(path: &str, folder: &str) -> (String, String) {
        (path.to_owned(), folder.to_owned())
    }

    fn extract_all(path: &Path, worlds: &[&str], staged: &Path) -> Result<Vec<PackProgress>> {
        fs::create_dir_all(staged).unwrap();
        let worlds: Vec<String> = worlds.iter().map(|w| (*w).to_owned()).collect();
        let mut seen = Vec::new();
        WorldArchive::open(path, utf8)?
            .extract(&worlds, staged, &|| false, &mut |p| seen.push(p))?;
        Ok(seen)
    }

    /// 根上就是存档、外面一层、外面几层都认得出，level.dat 的大小写不论；根上的用压缩包的名字作文件夹名。
    #[test]
    fn worlds_are_found_at_any_depth() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("空岛 v1.2.zip");
        let level = level_dat("空岛", 1, false, 5);
        write_zip(
            &zip,
            &[("level.dat", &level), ("region/r.0.0.mca", b"12345")],
        );
        assert_eq!(found(&zip), vec![pair("", "空岛 v1.2")]);

        write_zip(&zip, &[("Sky/", b""), ("Sky/level.dat", &level)]);
        assert_eq!(found(&zip), vec![pair("Sky", "Sky")]);

        write_zip(&zip, &[("Sky/Level.DAT", &level)]);
        assert_eq!(found(&zip), vec![pair("Sky", "Sky")]);

        write_zip(
            &zip,
            &[
                ("readme.txt", b"hi"),
                ("pack/saves/Sky/level.dat", &level),
                ("pack/saves/Sky/data/x.dat", b"123"),
            ],
        );
        let worlds = WorldArchive::open(&zip, utf8).unwrap().worlds().unwrap();
        assert_eq!(worlds.len(), 1);
        assert_eq!(worlds[0].path, "pack/saves/Sky");
        assert_eq!(worlds[0].folder, "Sky");
        assert_eq!(worlds[0].level.name.as_deref(), Some("空岛"));
        assert_eq!(worlds[0].size_bytes, level.len() as u64 + 3);
    }

    /// 一个包里几个存档各算一个；存档里面的 level.dat 属于外层那个，名字只是前缀相同的不受影响。
    #[test]
    fn several_worlds_are_listed_and_nested_level_files_are_not() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("all.zip");
        let level = level_dat("w", 0, false, 1);
        write_zip(
            &zip,
            &[
                ("saves/b/level.dat", &level),
                ("saves/a/backup/level.dat", &level),
                ("saves/a/level.dat", &level),
                ("saves/a2/level.dat", &level),
                ("__MACOSX/saves/a/._level.dat", b"x"),
            ],
        );
        assert_eq!(
            found(&zip),
            vec![
                pair("saves/a", "a"),
                pair("saves/a2", "a2"),
                pair("saves/b", "b")
            ]
        );
    }

    /// 只解选中的，各进各的序号目录；session.lock 不解出，进度按选中的总量算。
    #[test]
    fn extract_stages_only_the_selected_worlds() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("all.zip");
        let level = level_dat("w", 0, false, 1);
        write_zip(
            &zip,
            &[
                ("saves/a/level.dat", &level),
                ("saves/b/level.dat", &level),
                ("saves/b/session.lock", b"lock"),
                ("saves/b/region/r.0.0.mca", b"bbbb"),
                ("saves/c/datapacks/", b""),
                ("saves/c/level.dat", &level),
            ],
        );
        let staged = tmp.path().join("staged");
        let seen = extract_all(&zip, &["saves/c", "saves/b"], &staged).unwrap();
        assert!(staged.join("0").join("datapacks").is_dir());
        assert_eq!(fs::read(staged.join("0").join("level.dat")).unwrap(), level);
        assert_eq!(
            fs::read(staged.join("1").join("region").join("r.0.0.mca")).unwrap(),
            b"bbbb"
        );
        assert!(!staged.join("1").join("session.lock").exists());
        assert!(!staged.join("2").exists());
        let last = seen.last().unwrap();
        assert_eq!((last.files_done, last.files_total), (3, 3));
        assert_eq!(last.bytes_total, 2 * level.len() as u64 + 4);
    }

    /// 路径校验沿用恢复备份的规则，只看选中的存档；越界的条目一个字节都不写出来。
    #[test]
    fn unsafe_entries_inside_a_world_are_refused_before_writing() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("evil.zip");
        let level = level_dat("w", 0, false, 1);
        write_zip(
            &zip,
            &[
                ("good/level.dat", &level),
                ("bad/level.dat", &level),
                ("bad/../../evil.txt", b"x"),
            ],
        );
        let staged = tmp.path().join("staged");
        let err = extract_all(&zip, &["bad"], &staged).unwrap_err();
        assert!(
            matches!(
                &err,
                Error::WorldUnusable {
                    problem: WorldProblem::Entry {
                        entry,
                        rule: "parent_traversal"
                    },
                    ..
                } if entry == "bad/../../evil.txt"
            ),
            "{err:?}"
        );
        assert_eq!(fs::read_dir(&staged).unwrap().count(), 0);
        assert!(!tmp.path().join("evil.txt").exists());
        extract_all(&zip, &["good"], &staged).unwrap();

        let gone = extract_all(&zip, &["missing"], &staged).unwrap_err();
        assert!(matches!(
            gone,
            Error::WorldUnusable {
                problem: WorldProblem::Gone(_),
                ..
            }
        ));
    }

    /// 反斜杠分隔的老包照样认得出存档并按层解开。
    #[test]
    fn backslash_separated_archives_are_understood() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("old.zip");
        let level = level_dat("w", 0, false, 1);
        write_zip(
            &zip,
            &[("Old\\level.dat", &level), ("Old\\region\\r.mca", b"r")],
        );
        assert_eq!(found(&zip), vec![pair("Old", "Old")]);
        let staged = tmp.path().join("staged");
        extract_all(&zip, &["Old"], &staged).unwrap();
        assert!(staged.join("0").join("region").join("r.mca").is_file());
    }

    #[test]
    fn archives_without_a_readable_world_say_why() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("x.zip");
        let problem = |zip: &Path| match WorldArchive::open(zip, utf8)
            .and_then(|mut archive| archive.worlds())
            .unwrap_err()
        {
            Error::WorldUnusable { problem, .. } => problem,
            other => panic!("{other:?}"),
        };
        write_zip(&zip, &[("modrinth.index.json", b"{}")]);
        assert_eq!(problem(&zip), WorldProblem::NoWorld);
        write_zip(&zip, &[("w/level.dat", b"bedrock")]);
        assert!(matches!(
            problem(&zip),
            WorldProblem::Level { world, .. } if world == "w"
        ));
        fs::write(&zip, b"not a zip").unwrap();
        assert!(matches!(problem(&zip), WorldProblem::Archive(_)));
    }

    #[test]
    fn folders_are_searched_like_archives() {
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join("mc");
        let world = |rel: &str| {
            let dir = rel
                .split('/')
                .fold(game.clone(), |dir, part| dir.join(part));
            fs::create_dir_all(dir.join("region")).unwrap();
            fs::write(dir.join("level.dat"), level_dat(rel, 0, false, 1)).unwrap();
            fs::write(dir.join("region").join("r.mca"), b"1234").unwrap();
            dir
        };
        let direct = world("saves/a");
        world("versions/p/saves/b");
        world("saves/a/nested");
        fs::create_dir_all(game.join("saves").join("a.petalfall-restore")).unwrap();

        let paths: Vec<String> = find_worlds_in_dir(&game)
            .unwrap()
            .into_iter()
            .map(|found| found.path)
            .collect();
        assert_eq!(paths, vec!["saves/a", "versions/p/saves/b"]);

        let own = find_worlds_in_dir(&direct).unwrap();
        assert_eq!(own.len(), 1);
        assert_eq!((own[0].path.as_str(), own[0].folder.as_str()), ("", "a"));

        let empty = tmp.path().join("empty");
        fs::create_dir_all(&empty).unwrap();
        assert!(matches!(
            find_worlds_in_dir(&empty).unwrap_err(),
            Error::WorldUnusable {
                problem: WorldProblem::NoWorld,
                ..
            }
        ));
    }

    /// 文件夹里的存档复制到序号目录，session.lock 不带；放进 saves 时重名加序号，原有的一个字节都不动。
    #[test]
    fn folder_worlds_are_copied_and_placed_beside_existing_ones() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("from");
        let world = source.join("a");
        let level = level_dat("a", 0, false, 1);
        fs::create_dir_all(world.join("region")).unwrap();
        fs::create_dir_all(world.join("data")).unwrap();
        fs::write(world.join("level.dat"), &level).unwrap();
        fs::write(world.join("region").join("r.0.0.mca"), b"region").unwrap();
        fs::write(world.join("session.lock"), b"lock").unwrap();

        let saves = tmp.path().join("saves");
        fs::create_dir_all(saves.join("A")).unwrap();
        fs::write(saves.join("A").join("level.dat"), b"existing").unwrap();
        let staged = saves.join(format!("import{RESTORE_SUFFIX}"));
        fs::create_dir_all(&staged).unwrap();
        let twice = vec!["a".to_owned(), "a".to_owned()];
        let mut seen = Vec::new();
        stage_folder_worlds(&source, &twice, &staged, &|| false, &mut |p| seen.push(p)).unwrap();
        let last = seen.last().unwrap();
        assert_eq!((last.files_done, last.files_total), (4, 4));
        assert_eq!(last.bytes_done, 2 * (level.len() as u64 + 6));

        let placed = place_staged(&staged, &twice, &saves).unwrap();
        // Windows 上 A 与 a 是同一个名字。
        let first = if cfg!(windows) { "a (1)" } else { "a" };
        assert_eq!(placed[0], first);
        assert_eq!(
            fs::read(saves.join("A").join("level.dat")).unwrap(),
            b"existing"
        );
        let copy = saves.join(first);
        assert_eq!(fs::read(copy.join("level.dat")).unwrap(), level);
        assert_eq!(
            fs::read(copy.join("region").join("r.0.0.mca")).unwrap(),
            b"region"
        );
        assert!(copy.join("data").is_dir());
        assert!(!copy.join("session.lock").exists());
        assert!(saves.join(&placed[1]).join("level.dat").is_file());
        assert_ne!(placed[0], placed[1]);

        let gone = stage_folder_worlds(&source, &["b".to_owned()], &staged, &|| false, &mut |_| {});
        assert!(matches!(
            gone.unwrap_err(),
            Error::WorldUnusable {
                problem: WorldProblem::Gone(world),
                ..
            } if world == "b"
        ));
        let cancelled = stage_folder_worlds(&source, &twice, &staged, &|| true, &mut |_| {});
        assert!(matches!(cancelled.unwrap_err(), Error::Cancelled));

        // 存盘中途崩溃、只剩 level.dat_old 的存档照样复制。
        let crashed = source.join("crashed");
        fs::create_dir_all(&crashed).unwrap();
        fs::write(crashed.join("level.dat_old"), &level).unwrap();
        let slot = tmp.path().join("staged-crashed");
        fs::create_dir_all(&slot).unwrap();
        let only = ["crashed".to_owned()];
        stage_folder_worlds(&source, &only, &slot, &|| false, &mut |_| {}).unwrap();
        assert_eq!(
            fs::read(slot.join("0").join("level.dat_old")).unwrap(),
            level
        );
    }

    /// 存档里有名字不是合法 Unicode 的文件（落单的代理项）时按条目不安全拒绝，带出能认的条目名，不当成备份坏了。
    #[cfg(windows)]
    #[test]
    fn folder_worlds_with_a_non_unicode_name_are_refused_as_an_entry() {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;

        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("from");
        let world = source.join("a");
        fs::create_dir_all(world.join("data")).unwrap();
        fs::write(world.join("level.dat"), level_dat("a", 0, false, 1)).unwrap();
        let odd = OsString::from_wide(&[u16::from(b'x'), 0xD800, u16::from(b'y')]);
        fs::write(world.join("data").join(&odd), b"x").unwrap();
        let staged = tmp.path().join("staged");
        fs::create_dir_all(&staged).unwrap();

        let err = stage_folder_worlds(&source, &["a".to_owned()], &staged, &|| false, &mut |_| {})
            .unwrap_err();
        assert!(
            matches!(
                &err,
                Error::WorldUnusable {
                    path,
                    problem: WorldProblem::Entry {
                        entry,
                        rule: "not_unicode"
                    },
                } if *path == world && entry == "data/x\u{FFFD}y"
            ),
            "{err:?}"
        );
        assert_eq!(fs::read_dir(&staged).unwrap().count(), 0);
    }

    #[test]
    fn landing_names_are_usable_folder_names() {
        assert_eq!(landing_name("空岛 v1.2"), "空岛 v1.2");
        assert_eq!(landing_name("a:b?c. "), "a_b_c");
        assert_eq!(landing_name(".."), "World");
        assert_eq!(landing_name(".hidden"), "World");
        assert_eq!(landing_name(""), "World");
        assert_eq!(landing_name("x.petalfall-restore"), "World");
    }

    #[test]
    fn unique_names_count_up_from_an_existing_number() {
        let taken = |names: &'static [&'static str]| move |name: &str| names.contains(&name);
        assert_eq!(unique_name("a", taken(&[])), "a");
        assert_eq!(unique_name("a", taken(&["a"])), "a (1)");
        assert_eq!(unique_name("a", taken(&["a", "a (1)"])), "a (2)");
        assert_eq!(unique_name("a (1)", taken(&["a (1)"])), "a (2)");
        assert_eq!(unique_name("a (b)", taken(&["a (b)"])), "a (b) (1)");
    }
}
