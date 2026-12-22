//! 打开整合包压缩包：读清单、列出覆盖文件、把覆盖文件解进实例目录。

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};

use zip::ZipArchive;
use zip::read::{ZipFile, read_zipfile_from_stream};
use zip::result::ZipError;

use crate::error::{Error, Result};
use crate::identify::{ArchiveKind, ManifestFormat, ManifestLayout};
use crate::manifest::{
    CURSEFORGE_DOCUMENT, HMCL_DOCUMENT, HMCL_VERSION_DOCUMENT, LeftOut, MCBBS_DOCUMENT,
    MODRINTH_DOCUMENT, PackManifest, component_bundled,
};
use crate::path::SafeRelativePath;

/// 清单正常只有几十到几百 KiB；设上限是为了让一个伪造的超大清单不能把内存吃满。
const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;

/// 单个条目解压途中隔多少字节看一次取消。整合包里可能有几百 MB 的存档或资源包：任务放弃之后解压线程
/// 还在跑，只在条目之间看取消的话，它会一直往调用方正在清理的目录里写。
const CANCEL_CHECK_BYTES: u64 = 1024 * 1024;

/// 一个要解到实例目录的覆盖文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverrideEntry {
    /// 压缩包内的条目序号。
    pub index: usize,
    /// 压缩包内的条目名（含覆盖层前缀，按 [`entry_name`] 的规则解码），解压时用来核对序号没有错位。
    pub entry_name: String,
    /// 相对实例目录的落点。
    pub path: SafeRelativePath,
    /// 解压后的字节数。
    pub size: u64,
    /// 中央目录里的 CRC32。
    pub crc32: u32,
}

/// 列覆盖文件要的条目元数据。本地读包与远端只读目录共用一套分层规则（[`overrides_from_entries`]），两边数出
/// 同样的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryMeta {
    /// 压缩包内的条目序号。
    pub index: usize,
    /// 条目名，按 [`entry_name`] 的规则解码。
    pub name: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    /// 解压后的字节数。
    pub size: u64,
    /// 中央目录里的 CRC32。
    pub crc32: u32,
}

/// 读出来的整合包。
#[derive(Debug, Clone)]
pub struct PackArchive {
    /// 清单。
    pub manifest: PackManifest,
    /// 覆盖文件：已按层叠好，同一落点只留最上层的那一份，按条目序号排列。
    pub overrides: Vec<OverrideEntry>,
    /// 覆盖文件解压后的总字节数。
    pub overrides_bytes: u64,
    /// 包里写着、导入时不采用的内容，见 [`LeftOut`]。
    pub left_out: Vec<LeftOut>,
}

/// 扩展名只用来挡掉明显不是整合包的文件（改了扩展名的 .mrpack 照样认）。
pub fn check_extension(path: &Path) -> Result<()> {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    if !matches!(extension.as_deref(), Some("mrpack" | "zip")) {
        return Err(Error::UnsupportedExtension {
            path: path.to_path_buf(),
        });
    }
    Ok(())
}

/// 打开整合包，读清单并列出覆盖文件。不解压任何覆盖文件。
///
/// 格式按包内容认（[`PackZip::identify`]），清单可以在根目录，也可以在下一层文件夹里。只读清单由本 crate 读得懂的
/// 几种：MultiMC 实例要借上层的实例解析，带启动器的压缩包要先把里层的包取出来，这两种与不是整合包一样报
/// [`Error::ManifestMissing`]，由上层先分流（见 [`PackZip`]）。
pub fn read_pack(path: &Path) -> Result<PackArchive> {
    check_extension(path)?;
    let mut zip = PackZip::open(path)?;
    match zip.identify()? {
        ArchiveKind::Pack(layout) => zip.read_pack(&layout),
        ArchiveKind::MultiMcInstance { .. }
        | ArchiveKind::Bundled { .. }
        | ArchiveKind::Unknown => Err(Error::ManifestMissing {
            path: path.to_path_buf(),
        }),
    }
}

/// 打开着的压缩包：条目表只读一遍，名字按 [`entry_name`] 解码。认格式、读清单、列覆盖文件、取出里层的包都从它
/// 出发，按解码后的名字找条目：中文系统上打的包外层文件夹名常是 GBK，按 zip 自己的 CP437 解码找不到。
pub struct PackZip {
    path: PathBuf,
    archive: ZipArchive<BufReader<File>>,
    entries: Vec<EntryMeta>,
    /// 解码后的文件条目名 -> 条目序号；同名的取第一个。
    files: HashMap<String, usize>,
}

impl PackZip {
    /// 打开压缩包、读出条目表。
    pub fn open(path: &Path) -> Result<Self> {
        let mut archive = open(path)?;
        let entries = entry_metas(&mut archive, path)?;
        let mut files = HashMap::with_capacity(entries.len());
        for meta in entries.iter().filter(|meta| !meta.is_dir) {
            files.entry(meta.name.clone()).or_insert(meta.index);
        }
        Ok(Self {
            path: path.to_path_buf(),
            archive,
            entries,
            files,
        })
    }

    /// 压缩包的路径。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 全部条目，按序号排列。
    pub fn entries(&self) -> &[EntryMeta] {
        &self.entries
    }

    /// 有没有这个文件条目（解码后的完整条目名，区分大小写）。
    pub fn has_file(&self, name: &str) -> bool {
        self.files.contains_key(name)
    }

    /// 读一个清单一类的小文件。`name` 为完整条目名，`document` 是报错时说的文件名；超过 16 MiB 报清单无效，没有这个
    /// 文件报 [`Error::ManifestMissing`]。
    pub fn read_document(&mut self, name: &str, document: &'static str) -> Result<Vec<u8>> {
        let index = *self.files.get(name).ok_or_else(|| Error::ManifestMissing {
            path: self.path.clone(),
        })?;
        read_manifest(&mut self.archive, index, &self.path, document)
    }

    /// 读 [`PackZip::identify`] 认出的清单，列出覆盖文件。
    pub fn read_pack(&mut self, layout: &ManifestLayout) -> Result<PackArchive> {
        let root = layout.root.as_str();
        let (mut manifest, left_out) = match layout.format {
            ManifestFormat::Modrinth => {
                let bytes =
                    self.read_document(&format!("{root}{MODRINTH_DOCUMENT}"), MODRINTH_DOCUMENT)?;
                (PackManifest::parse_modrinth(&bytes)?, Vec::new())
            }
            ManifestFormat::CurseForge => {
                let bytes = self
                    .read_document(&format!("{root}{CURSEFORGE_DOCUMENT}"), CURSEFORGE_DOCUMENT)?;
                (PackManifest::parse_curseforge(&bytes)?, Vec::new())
            }
            ManifestFormat::Mcbbs => {
                // 两份都在时 mcbbs.packmeta 为准：HMCL 另写的 manifest.json 只是给只认 CurseForge 的启动器看的。
                let packmeta = format!("{root}{MCBBS_DOCUMENT}");
                let document = if self.has_file(&packmeta) {
                    MCBBS_DOCUMENT
                } else {
                    CURSEFORGE_DOCUMENT
                };
                let bytes = self.read_document(&format!("{root}{document}"), document)?;
                PackManifest::parse_mcbbs(&bytes, document)?
            }
            ManifestFormat::Hmcl => {
                let modpack =
                    self.read_document(&format!("{root}{HMCL_DOCUMENT}"), HMCL_DOCUMENT)?;
                let version_name = format!("{root}{HMCL_VERSION_DOCUMENT}");
                let version = if self.has_file(&version_name) {
                    Some(self.read_document(&version_name, HMCL_VERSION_DOCUMENT)?)
                } else {
                    None
                };
                PackManifest::parse_hmcl(&modpack, version.as_deref())?
            }
        };
        for layer in &mut manifest.override_layers {
            layer.insert_str(0, root);
        }
        // HMCL 的覆盖目录里放着实例的版本 JSON，它只用来认加载器，不落进实例（HMCL 自己装包时同样跳过它）。
        let skip: &[&str] = match layout.format {
            ManifestFormat::Hmcl => &["pack.json"],
            _ => &[],
        };
        let mut archive = self.archive_of(manifest, left_out, skip)?;
        // MCBBS 的 Fabric API 一类组件是当 Mod 装的，覆盖层 mods/ 里已带着它的 jar 时不缺，不列成装不了的组件。
        if layout.format == ManifestFormat::Mcbbs {
            let mod_jars: Vec<String> = archive
                .overrides
                .iter()
                .filter_map(|entry| {
                    let path = entry.path.as_str().to_ascii_lowercase();
                    let name = path.strip_prefix("mods/")?;
                    (!name.contains('/') && name.ends_with(".jar")).then(|| name.to_owned())
                })
                .collect();
            archive
                .left_out
                .retain(|item| !component_bundled(item, &mod_jars));
        }
        Ok(archive)
    }

    /// 按 `manifest` 的覆盖层从这个压缩包列出覆盖文件，拼成 [`PackArchive`]。清单由上层读出来的格式（MultiMC 实例）
    /// 用它，与本 crate 读的格式走同一套分层与校验。
    pub fn pack_with(
        &mut self,
        manifest: PackManifest,
        left_out: Vec<LeftOut>,
    ) -> Result<PackArchive> {
        self.archive_of(manifest, left_out, &[])
    }

    /// `skip` 是不落进实例的覆盖文件，按去掉覆盖层前缀之后的落点比。
    fn archive_of(
        &mut self,
        manifest: PackManifest,
        left_out: Vec<LeftOut>,
        skip: &[&str],
    ) -> Result<PackArchive> {
        let mut overrides = list_overrides(
            &mut self.archive,
            &self.path,
            &self.entries,
            &manifest.override_layers,
        )?;
        overrides.retain(|entry| !skip.contains(&entry.path.as_str()));
        let overrides_bytes = overrides.iter().map(|e| e.size).sum();
        Ok(PackArchive {
            manifest,
            overrides,
            overrides_bytes,
            left_out,
        })
    }

    /// 把条目 `name`（解码后的完整条目名）解成文件 `dest`，读法、大小上限与取消检查同 [`extract_overrides`]。
    /// `dest` 已存在即报 [`Error::Io`]：调用方给的是新建的临时目录。带启动器的压缩包取出里层的包用它。
    pub fn extract_entry(
        &mut self,
        name: &str,
        dest: &Path,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<()> {
        let index = *self.files.get(name).ok_or_else(|| Error::ManifestMissing {
            path: self.path.clone(),
        })?;
        let size = self.entries[index].size;
        let mut file = self
            .archive
            .by_index(index)
            .map_err(|source| zip_error(&self.path, name, source))?;
        let mut out = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dest)
            .map_err(|source| Error::Io {
                path: dest.to_path_buf(),
                source,
            })?;
        copy_entry(
            &mut file,
            &self.path,
            name,
            size,
            &mut out,
            dest,
            is_cancelled,
        )
    }
}

/// 把 [`read_pack`] 列出的覆盖文件解到 `dest_root` 下，已有同名文件直接覆盖。返回写出的文件数。
///
/// 每个条目前检查一次 `is_cancelled`，大文件解压途中每隔 [`CANCEL_CHECK_BYTES`] 再查一次，返回真即以
/// [`Error::Cancelled`] 中止；已写出的文件不回收，由调用方连同整个目标目录一起处理。
pub fn extract_overrides(
    pack_path: &Path,
    entries: &[OverrideEntry],
    dest_root: &Path,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<usize> {
    let mut archive = open(pack_path)?;
    // 1000 个条目落在几十个目录里，逐个 create_dir_all 会把同一串目录反复 stat 上千次。
    let mut created: HashSet<PathBuf> = HashSet::new();
    for entry in entries {
        if is_cancelled() {
            return Err(Error::Cancelled);
        }
        let mut file = open_entry(&mut archive, pack_path, entry)?;
        let target = entry.path.resolve_under(dest_root);
        ensure_parent(&target, &mut created)?;
        let mut out = File::create(&target).map_err(|source| Error::Io {
            path: target.clone(),
            source,
        })?;
        copy_entry(
            &mut file,
            pack_path,
            &entry.entry_name,
            entry.size,
            &mut out,
            &target,
            is_cancelled,
        )?;
    }
    Ok(entries.len())
}

/// 把条目解到调用方各自给定的位置，不要求镜像实例目录的树（暂存区按扁平的名字放）。读法、大小上限与取消检查
/// 同 [`extract_overrides`]；目标已存在即报 [`Error::Io`]：暂存区是新建的，那里已有文件说明调用方排错了位置，
/// 截断它会毁掉别的东西。返回写出的文件数。
pub fn extract_entries_to(
    pack_path: &Path,
    entries: &[(OverrideEntry, PathBuf)],
    is_cancelled: &dyn Fn() -> bool,
) -> Result<usize> {
    let mut archive = open(pack_path)?;
    let mut created: HashSet<PathBuf> = HashSet::new();
    for (entry, target) in entries {
        if is_cancelled() {
            return Err(Error::Cancelled);
        }
        let mut file = open_entry(&mut archive, pack_path, entry)?;
        ensure_parent(target, &mut created)?;
        let mut out = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(target)
            .map_err(|source| Error::Io {
                path: target.clone(),
                source,
            })?;
        copy_entry(
            &mut file,
            pack_path,
            &entry.entry_name,
            entry.size,
            &mut out,
            target,
            is_cancelled,
        )?;
    }
    Ok(entries.len())
}

/// 按序号打开条目，核对它仍是列表时的那一个：同一个包被换掉时序号会错位。
fn open_entry<'a>(
    archive: &'a mut ZipArchive<BufReader<File>>,
    pack_path: &Path,
    entry: &OverrideEntry,
) -> Result<ZipFile<'a, BufReader<File>>> {
    let file = archive
        .by_index(entry.index)
        .map_err(|source| zip_error(pack_path, &entry.entry_name, source))?;
    let name = entry_name(&file).map_err(|source| corrupt(pack_path, source))?;
    if name != entry.entry_name {
        return Err(corrupt(
            pack_path,
            ZipError::InvalidArchive(
                format!("第 {} 个条目已不是 {}", entry.index, entry.entry_name).into(),
            ),
        ));
    }
    Ok(file)
}

/// 建好 `target` 的父目录；`created` 记着这一轮建过的，不重复建。
fn ensure_parent(target: &Path, created: &mut HashSet<PathBuf>) -> Result<()> {
    if let Some(parent) = target.parent()
        && !created.contains(parent)
    {
        std::fs::create_dir_all(parent).map_err(|source| Error::Io {
            path: parent.to_path_buf(),
            source,
        })?;
        created.insert(parent.to_path_buf());
    }
    Ok(())
}

/// 把打开的条目写进 `out`：大文件解压途中每隔 [`CANCEL_CHECK_BYTES`] 看一次取消，解出的字节超过声明大小 `size`
/// 即报包损坏。读到结尾时 zip 顺带核对 CRC。`name` 是条目名，报错用。
fn copy_entry(
    file: &mut ZipFile<'_, BufReader<File>>,
    pack_path: &Path,
    name: &str,
    size: u64,
    out: &mut File,
    target: &Path,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<()> {
    // 读侧（解压、CRC 校验）和写侧的错误分开报：前者是包坏了，后者是磁盘的问题。
    let mut buffer = [0u8; 64 * 1024];
    let mut written = 0u64;
    let mut next_check = CANCEL_CHECK_BYTES;
    loop {
        let n = file
            .read(&mut buffer)
            .map_err(|source| read_error(pack_path, name, source))?;
        if n == 0 {
            return Ok(());
        }
        written += n as u64;
        if written >= next_check {
            if is_cancelled() {
                return Err(Error::Cancelled);
            }
            next_check = written + CANCEL_CHECK_BYTES;
        }
        if written > size {
            return Err(corrupt(
                pack_path,
                ZipError::InvalidArchive(format!("{name} 解压后超过声明的大小").into()),
            ));
        }
        io::Write::write_all(out, &buffer[..n]).map_err(|source| Error::Io {
            path: target.to_path_buf(),
            source,
        })?;
    }
}

fn open(path: &Path) -> Result<ZipArchive<BufReader<File>>> {
    let file = File::open(path).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })?;
    ZipArchive::new(BufReader::new(file)).map_err(|source| corrupt(path, source))
}

fn corrupt(path: &Path, source: ZipError) -> Error {
    Error::Corrupt {
        path: path.to_path_buf(),
        source: Box::new(source),
    }
}

/// 打开条目失败的归类。压缩方式不支持单独报：包没坏，重新下载同一个文件没用，要换作者发布的原始文件。
fn zip_error(path: &Path, entry: &str, source: ZipError) -> Error {
    match source {
        ZipError::CompressionMethodNotSupported(method) => unsupported(path, entry, method),
        source => corrupt(path, source),
    }
}

/// 读条目内容失败的归类。zip 把解压阶段的 [`ZipError`] 包进 `io::Error` 往外抛，先拆出来再按
/// [`zip_error`] 的口径分。
fn read_error(path: &Path, entry: &str, source: io::Error) -> Error {
    if let Some(ZipError::CompressionMethodNotSupported(method)) = source
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<ZipError>())
    {
        return unsupported(path, entry, *method);
    }
    corrupt(path, ZipError::Io(source))
}

fn unsupported(path: &Path, entry: &str, method: u16) -> Error {
    Error::UnsupportedCompression {
        path: path.to_path_buf(),
        entry: entry.to_owned(),
        method,
    }
}

/// 条目名依次按 UTF-8、GBK、CP437 解码。
///
/// zip 只看通用标志位里的 UTF-8 标志：没有标志就按 CP437 解。中文系统上的老打包工具（资源管理器的
/// 「发送到压缩文件夹」、旧版 WinRAR）不设标志，写的是本地代码页 GBK，按 CP437 解出来是乱码，落点与
/// 路径校验都会错。带 UTF-8 标志或带 Unicode Path 扩展字段的条目，原始字节本来就是 UTF-8，第一步就命中；
/// 不设标志却直接写 UTF-8 的打包器也在这一步。前两步都解不了的，才用 zip 按 CP437 解出的名字。
pub fn entry_name<R: Read + ?Sized>(
    file: &ZipFile<'_, R>,
) -> std::result::Result<String, ZipError> {
    match decode_entry_name(file.name_raw()) {
        Some(name) => Ok(name),
        None => file.name().map(Cow::into_owned),
    }
}

/// [`entry_name`] 的前两步：原始字节先按 UTF-8、再按 GBK 解，都解不了为 `None`。自己读中央目录的调用方
/// （平台整合包摘要只按范围取包尾）用它，与本地读包解出同一个名字，数出来的 Mod 与覆盖文件才一致。
pub fn decode_entry_name(raw: &[u8]) -> Option<String> {
    if let Ok(name) = std::str::from_utf8(raw) {
        return Some(name.to_owned());
    }
    encoding_rs::GBK
        .decode_without_bom_handling_and_without_replacement(raw)
        .map(|name| name.into_owned())
}

/// 解开一段按范围取回来的条目数据。平台整合包摘要不下载整包，只取清单那一段；走这里才与读包是同一套解压
/// 实现，同一个包不会在发现页读不出来、导入时却能装。解压后超过 `limit` 字节或 CRC 对不上都报错。
///
/// 除 `data` 外的参数取自中央目录。流式读取要从本地头开始：按这些字段拼一个最小的头，省得再向服务器要一次
/// 文件名与扩展字段；大小已经写在头里，数据描述符标志要清掉。
pub fn decompress_entry(
    method: u16,
    flags: u16,
    crc32: u32,
    data: &[u8],
    uncompressed: u64,
    limit: u64,
) -> std::result::Result<Vec<u8>, ZipError> {
    let header = minimal_local_header(method, flags, crc32, data.len(), uncompressed)?;
    let mut stream = header.as_slice().chain(data);
    let file = read_zipfile_from_stream(&mut stream)?
        .ok_or_else(|| ZipError::InvalidArchive("拼接出的本地头无法识别".into()))?;
    let mut out = Vec::new();
    file.take(limit + 1).read_to_end(&mut out)?;
    if out.len() as u64 > limit {
        return Err(ZipError::InvalidArchive(
            format!("解压后超过 {limit} 字节").into(),
        ));
    }
    Ok(out)
}

/// 解压一段只有开头的条目数据，返回解压后的前 `n` 字节（条目比 `n` 短就是整个条目）。远端读文件头用：只按范围取了
/// 条目数据的开头。存储方式直接切；其余方式与 [`decompress_entry`] 同一套解压实现，读够就停。
///
/// 不校验 CRC：没读到条目结尾，无从核对。zip 只在读到结尾时比 CRC，这里读满要的字节数就停手，不会走到那一步，
/// 所以拼头时 CRC 填 0。给的数据不够解出这么多字节、或数据本身解不开时报 [`ZipError::InvalidArchive`]。
pub fn decompress_entry_head(
    method: u16,
    flags: u16,
    data_prefix: &[u8],
    uncompressed: u64,
    n: usize,
) -> std::result::Result<Vec<u8>, ZipError> {
    const STORED: u16 = 0;
    const ENCRYPTED: u16 = 1;
    let want = usize::try_from(uncompressed).map_or(n, |size| size.min(n));
    let short = |reason: String| {
        ZipError::InvalidArchive(
            format!(
                "{} 字节的条目数据解不出开头的 {want} 字节：{reason}",
                data_prefix.len()
            )
            .into(),
        )
    };
    if method == STORED {
        // 加密条目的原始字节不是明文；与经解压器读的方式同样拒收。
        if flags & ENCRYPTED != 0 {
            return Err(ZipError::UnsupportedArchive(
                "Encrypted files are not supported",
            ));
        }
        return data_prefix
            .get(..want)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| short("数据不够".to_owned()));
    }
    let header = minimal_local_header(method, flags, 0, data_prefix.len(), uncompressed)?;
    let mut stream = header.as_slice().chain(data_prefix);
    let file = read_zipfile_from_stream(&mut stream)?
        .ok_or_else(|| ZipError::InvalidArchive("拼接出的本地头无法识别".into()))?;
    let mut out = Vec::with_capacity(want);
    // 数据用完时 zip 会去比 CRC 并报校验和不符：那其实是数据不够，统一报成上面那句。
    match file.take(want as u64).read_to_end(&mut out) {
        Ok(_) if out.len() == want => Ok(out),
        Ok(_) => Err(short("数据不够".to_owned())),
        Err(err) => Err(short(err.to_string())),
    }
}

/// 按中央目录的字段拼出 [`decompress_entry`] 所说的最小本地头。
fn minimal_local_header(
    method: u16,
    flags: u16,
    crc32: u32,
    compressed: usize,
    uncompressed: u64,
) -> std::result::Result<Vec<u8>, ZipError> {
    const LOCAL_SIGNATURE: u32 = 0x0403_4b50;
    const VERSION_NEEDED: u16 = 20;
    const USES_DATA_DESCRIPTOR: u16 = 1 << 3;
    let too_large = || ZipError::InvalidArchive("条目超过 4 GiB".into());
    let compressed = u32::try_from(compressed).map_err(|_| too_large())?;
    let size = u32::try_from(uncompressed).map_err(|_| too_large())?;

    let mut header = Vec::with_capacity(31);
    header.extend(LOCAL_SIGNATURE.to_le_bytes());
    header.extend(VERSION_NEEDED.to_le_bytes());
    header.extend((flags & !USES_DATA_DESCRIPTOR).to_le_bytes());
    header.extend(method.to_le_bytes());
    header.extend([0u8; 4]); // 修改时间与日期
    header.extend(crc32.to_le_bytes());
    header.extend(compressed.to_le_bytes());
    header.extend(size.to_le_bytes());
    header.extend(1u16.to_le_bytes()); // 文件名长度
    header.extend(0u16.to_le_bytes()); // 扩展字段长度
    header.push(b'x');
    Ok(header)
}

fn read_manifest(
    archive: &mut ZipArchive<BufReader<File>>,
    index: usize,
    path: &Path,
    document: &'static str,
) -> Result<Vec<u8>> {
    let file = archive
        .by_index(index)
        .map_err(|source| zip_error(path, document, source))?;
    let mut bytes = Vec::new();
    file.take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| read_error(path, document, source))?;
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(Error::invalid(document, "清单超过 16 MiB"));
    }
    Ok(bytes)
}

/// 读出全部条目的元数据。用 by_index_raw 读，不建解压器：不在覆盖层里的条目（modlist.html 之类）用了什么压缩方式
/// 都与安装无关，不该因为它们拒收整个包。
fn entry_metas(archive: &mut ZipArchive<BufReader<File>>, path: &Path) -> Result<Vec<EntryMeta>> {
    let mut metas = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let file = archive
            .by_index_raw(index)
            .map_err(|source| corrupt(path, source))?;
        metas.push(EntryMeta {
            index,
            name: entry_name(&file).map_err(|source| corrupt(path, source))?,
            is_dir: file.is_dir(),
            is_symlink: file.is_symlink(),
            size: file.size(),
            crc32: file.crc32(),
        });
    }
    Ok(metas)
}

fn list_overrides(
    archive: &mut ZipArchive<BufReader<File>>,
    path: &Path,
    metas: &[EntryMeta],
    layers: &[String],
) -> Result<Vec<OverrideEntry>> {
    let entries = overrides_from_entries(metas, layers)?;

    // 真正要解的条目先按解压方式打开一次：压缩方式不支持、加密这类问题在读包时就报，不拖到装到一半。
    for entry in &entries {
        archive
            .by_index(entry.index)
            .map_err(|source| zip_error(path, &entry.entry_name, source))?;
    }
    Ok(entries)
}

/// 按覆盖层叠出覆盖文件，按条目序号排列：上层盖下层（落点按 [`SafeRelativePath::comparison_key`] 比），同一层里
/// 撞车报 [`Error::DuplicatePath`]，链接报 [`Error::SymlinkEntry`]，落点过不了路径校验报 [`Error::UnsafePath`]。
/// 本地读包与远端只读目录都走这里，两边叠出同样的结果。
pub fn overrides_from_entries(
    entries: &[EntryMeta],
    layers: &[String],
) -> Result<Vec<OverrideEntry>> {
    // 落点比较键 -> 条目。上层覆盖下层，同一层里撞车说明包本身有问题。
    let mut merged: HashMap<String, OverrideEntry> = HashMap::new();
    for layer in layers {
        let mut in_layer: HashSet<String> = HashSet::new();
        for meta in entries {
            let Some(relative) = meta.name.strip_prefix(layer.as_str()) else {
                continue;
            };
            if relative.is_empty() || meta.is_dir {
                continue;
            }
            if meta.is_symlink {
                return Err(Error::SymlinkEntry {
                    path: meta.name.clone(),
                });
            }
            let safe = SafeRelativePath::new(relative).map_err(|source| Error::UnsafePath {
                path: meta.name.clone(),
                source,
            })?;
            let key = safe.comparison_key();
            // 解码后才比：同一个名字一条按 UTF-8、一条按 GBK 写进包里，解出来是同一个文件。
            if !in_layer.insert(key.clone()) {
                return Err(Error::DuplicatePath {
                    path: meta.name.clone(),
                });
            }
            merged.insert(
                key,
                OverrideEntry {
                    index: meta.index,
                    entry_name: meta.name.clone(),
                    path: safe,
                    size: meta.size,
                    crc32: meta.crc32,
                },
            );
        }
    }
    let mut overrides: Vec<OverrideEntry> = merged.into_values().collect();
    overrides.sort_by_key(|e| e.index);
    Ok(overrides)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_entry_names_decode_as_utf8_then_gbk_and_give_up_on_neither() {
        assert_eq!(
            decode_entry_name("mods/汉化.jar".as_bytes()).as_deref(),
            Some("mods/汉化.jar")
        );
        assert_eq!(
            decode_entry_name(b"mods/\xba\xba\xbb\xaf.jar").as_deref(),
            Some("mods/汉化.jar")
        );
        assert_eq!(decode_entry_name(b"").as_deref(), Some(""));
        // 0xFF 既不能起头 UTF-8 也不能起头 GBK：交回调用方用各自的兜底。
        assert_eq!(decode_entry_name(b"mods/\xff.jar"), None);
    }

    /// 中央目录的字段直接交给 decompress_entry：数据描述符标志不影响解压，超过上限与不认识的方式都报错。
    #[test]
    fn range_read_entries_decompress_within_the_limit() {
        let body = vec![b'x'; 10_000];
        let mut writer = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        writer.start_file("a", options).unwrap();
        io::Write::write_all(&mut writer, &body).unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        let mut archive = ZipArchive::new(io::Cursor::new(&bytes)).unwrap();
        let file = archive.by_index_raw(0).unwrap();
        let start = usize::try_from(file.data_start().unwrap()).unwrap();
        let len = usize::try_from(file.compressed_size()).unwrap();
        let crc = file.crc32();
        let data = &bytes[start..start + len];
        const DEFLATED: u16 = 8;
        const DATA_DESCRIPTOR: u16 = 1 << 3;

        assert_eq!(
            decompress_entry(DEFLATED, DATA_DESCRIPTOR, crc, data, 10_000, 10_000).unwrap(),
            body
        );
        assert!(matches!(
            decompress_entry(DEFLATED, 0, crc, data, 10_000, 9_999),
            Err(ZipError::InvalidArchive(_))
        ));
        assert!(matches!(
            decompress_entry(93, 0, crc, data, 10_000, 10_000),
            Err(ZipError::CompressionMethodNotSupported(93))
        ));
    }

    /// 一个条目压缩后的数据与解压后的字节数，取自中央目录。
    fn raw_entry(body: &[u8], method: zip::CompressionMethod) -> (Vec<u8>, u64) {
        let mut writer = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default().compression_method(method);
        writer.start_file("a", options).unwrap();
        io::Write::write_all(&mut writer, body).unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        let mut archive = ZipArchive::new(io::Cursor::new(&bytes)).unwrap();
        let file = archive.by_index_raw(0).unwrap();
        let start = usize::try_from(file.data_start().unwrap()).unwrap();
        let len = usize::try_from(file.compressed_size()).unwrap();
        (bytes[start..start + len].to_vec(), file.size())
    }

    /// 只给条目数据的开头也解得出前几个字节；条目比要的短就给整个条目；给的数据不够时报错，不拿半截充数。
    #[test]
    fn entry_heads_decompress_from_a_data_prefix() {
        const STORED: u16 = 0;
        const DEFLATED: u16 = 8;
        const ENCRYPTED: u16 = 1;
        // 前 8 字节是 zip 头，后面 64 KiB 压不太动的字母，压缩后仍远比给的开头长。
        let mut body = b"PK\x03\x04head".to_vec();
        let mut state = 0x2545_f491_u32;
        body.extend((0..64 * 1024).map(|_| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            b'a' + (state >> 16) as u8 % 26
        }));
        let (data, size) = raw_entry(&body, zip::CompressionMethod::Deflated);
        assert!(data.len() > 16 * 1024, "压缩后 {} 字节", data.len());

        assert_eq!(
            decompress_entry_head(DEFLATED, 0, &data[..1024], size, 8).unwrap(),
            b"PK\x03\x04head"
        );
        assert_eq!(
            decompress_entry_head(DEFLATED, 0, &data, size, 1 << 20).unwrap(),
            body,
            "要的比条目长：给整个条目"
        );
        assert!(matches!(
            decompress_entry_head(DEFLATED, 0, &[], size, 8),
            Err(ZipError::InvalidArchive(_))
        ));

        let (stored, stored_size) = raw_entry(b"MZ\x90\x00rest", zip::CompressionMethod::Stored);
        assert_eq!(
            decompress_entry_head(STORED, 0, &stored[..4], stored_size, 4).unwrap(),
            b"MZ\x90\x00"
        );
        assert_eq!(
            decompress_entry_head(STORED, 0, &stored, stored_size, 64).unwrap(),
            b"MZ\x90\x00rest"
        );
        assert!(matches!(
            decompress_entry_head(STORED, 0, &stored[..2], stored_size, 4),
            Err(ZipError::InvalidArchive(_))
        ));
        assert!(matches!(
            decompress_entry_head(STORED, ENCRYPTED, &stored, stored_size, 4),
            Err(ZipError::UnsupportedArchive(_))
        ));
        assert!(matches!(
            decompress_entry_head(93, 0, &data, size, 8),
            Err(ZipError::CompressionMethodNotSupported(93))
        ));
    }

    fn meta(index: usize, name: &str, size: u64) -> EntryMeta {
        EntryMeta {
            index,
            name: name.to_owned(),
            is_dir: name.ends_with('/'),
            is_symlink: false,
            size,
            crc32: 0x1000 + index as u32,
        }
    }

    /// 序号与 CRC32 取自条目元数据本身（远端目录的序号不靠位置推）；上层盖下层，结果按序号排。
    #[test]
    fn overrides_are_layered_from_entry_metadata() {
        let layers = ["overrides/".to_owned(), "client-overrides/".to_owned()];
        let entries = [
            meta(7, "client-overrides/config/A.json", 3),
            meta(2, "overrides/", 0),
            meta(3, "overrides/config/a.json", 5),
            meta(4, "overrides/options.txt", 9),
            meta(5, "modlist.html", 1),
        ];
        let layered = overrides_from_entries(&entries, &layers).unwrap();
        let landed: Vec<_> = layered
            .iter()
            .map(|e| {
                (
                    e.index,
                    e.entry_name.as_str(),
                    e.path.as_str(),
                    e.size,
                    e.crc32,
                )
            })
            .collect();
        assert_eq!(
            landed,
            vec![
                (4, "overrides/options.txt", "options.txt", 9, 0x1004),
                (
                    7,
                    "client-overrides/config/A.json",
                    "config/A.json",
                    3,
                    0x1007
                ),
            ]
        );

        let mut linked = meta(9, "overrides/mods/link.jar", 0);
        linked.is_symlink = true;
        assert!(matches!(
            overrides_from_entries(&[linked], &layers),
            Err(Error::SymlinkEntry { path }) if path == "overrides/mods/link.jar"
        ));
        assert!(matches!(
            overrides_from_entries(
                &[meta(0, "overrides/A.txt", 1), meta(1, "overrides/a.txt", 1)],
                &layers
            ),
            Err(Error::DuplicatePath { path }) if path == "overrides/a.txt"
        ));
    }

    #[test]
    fn read_errors_wrapping_an_unsupported_method_map_to_unsupported_compression() {
        let pack = Path::new("pack.zip");
        let wrapped = io::Error::from(ZipError::CompressionMethodNotSupported(93));
        assert!(matches!(
            read_error(pack, "overrides/a.txt", wrapped),
            Error::UnsupportedCompression { path, entry, method: 93 }
                if path == pack && entry == "overrides/a.txt"
        ));

        // 别的解压错误（CRC 不对、数据截断）仍然算包损坏。
        let crc = io::Error::new(io::ErrorKind::InvalidData, "Invalid checksum");
        assert!(matches!(
            read_error(pack, "overrides/a.txt", crc),
            Error::Corrupt { .. }
        ));
        let invalid = io::Error::from(ZipError::InvalidArchive("bad".into()));
        assert!(matches!(
            read_error(pack, "overrides/a.txt", invalid),
            Error::Corrupt { .. }
        ));
        assert!(matches!(
            zip_error(pack, "x", ZipError::CompressionMethodNotSupported(12)),
            Error::UnsupportedCompression { method: 12, .. }
        ));
        assert!(matches!(
            zip_error(pack, "x", ZipError::FileNotFound),
            Error::Corrupt { .. }
        ));
    }
}
