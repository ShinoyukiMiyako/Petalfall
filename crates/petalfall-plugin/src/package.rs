//! 插件包：`.pfplugin`（zip）与开发者模式下未打包的文件夹。两者走同一套规则：
//!
//! | 项 | 规则 |
//! | --- | --- |
//! | 整包 | zip 文件本身与解开后的合计都不超过 8 MiB；条目不超过 256 项（目录也算一项） |
//! | 路径 | 每项过 `petalfall_modpack::validate_relative_path`；不分大小写不得重名，文件与目录也不得同名 |
//! | 符号链接、加密条目、非普通文件 | 整包拒收 |
//! | 可执行内容 | 扩展名或文件头属于可执行文件、压缩包或脚本的，整包拒收 |
//! | 必备文件 | 根目录的清单与 `LICENSE`；清单的 `main`、`icon` 指向的文件必须在 |
//! | `main` | 不超过 2 MiB，必须是 UTF-8 |
//! | 图片 | `assets/` 下只放 PNG；每张 PNG（含图标）不超过 256 KiB、256x256；`assets/` 合计不超过 4 MiB |
//! | 签名 | minisign 分离签名盖住 zip 的全部字节；可信注释要有 `id`、`version`、`api`，与清单逐项相等 |
//!
//! 包结构与可信注释的键在第一个带插件的测试版发出后只能加，不能改。
//! 图标解码后重新编码成只含像素的 PNG（[`reencode_png`]），原始字节不交给前端。

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder, ImageFormat, ImageReader, Limits};
use petalfall_base::sign::{self, SignError};
use sha2::{Digest, Sha256};

use crate::limits::MAIN_JS_MAX_BYTES;
use crate::manifest::{MANIFEST_FILE, Manifest, ManifestError, parse_manifest};
use crate::model::PluginError;

/// 插件包文件的扩展名（不带点）。
pub const PACKAGE_EXTENSION: &str = "pfplugin";
/// 分离签名文件 = 包文件名加这个后缀。
pub const SIGNATURE_SUFFIX: &str = ".minisig";
pub const PACKAGE_MAX_BYTES: u64 = 8 << 20;
pub const PACKAGE_MAX_ENTRIES: usize = 256;
pub const IMAGE_MAX_BYTES: usize = 256 << 10;
pub const IMAGE_MAX_SIDE: u32 = 256;
pub const ASSETS_MAX_BYTES: u64 = 4 << 20;
pub const LICENSE_FILE: &str = "LICENSE";
/// 可信注释里必须有、且与清单相等的键。签名时写成 `-t "id:<id> version:<版本> api:<级别>"`。
pub const TRUSTED_FIELDS: [&str; 3] = ["id", "version", "api"];

const ASSETS_PREFIX: &str = "assets/";
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
/// 解码图标时给解码器的分配上限：256x256 的 RGBA 只要 256 KiB，余量足够，又挡得住声明了巨大尺寸的畸形文件。
const ICON_DECODE_MAX_ALLOC: u64 = 16 << 20;

/// 可执行文件、能装可执行内容的压缩包与各类脚本。比对前转小写。
const BLOCKED_EXTENSIONS: &[&str] = &[
    "exe", "dll", "sys", "scr", "com", "cpl", "ocx", "msi", "msp", "msc", "so", "dylib", "jar",
    "class", "zip", "7z", "rar", "cab", "bat", "cmd", "ps1", "psm1", "psd1", "vbs", "vbe", "wsf",
    "wsh", "hta", "jse", "lnk", "reg", "sh", "py", "pyw",
];

/// 文件头：PE、zip（含 jar）、ELF、Mach-O 与 Java 字节码、7z、rar、cab、OLE 复合文档（msi）、带解释器行的脚本。
const BLOCKED_MAGIC: &[&[u8]] = &[
    b"MZ",
    b"PK\x03\x04",
    b"PK\x05\x06",
    b"PK\x07\x08",
    b"\x7fELF",
    b"\xca\xfe\xba\xbe",
    b"\xfe\xed\xfa\xce",
    b"\xfe\xed\xfa\xcf",
    b"\xce\xfa\xed\xfe",
    b"\xcf\xfa\xed\xfe",
    b"7z\xbc\xaf\x27\x1c",
    b"Rar!\x1a\x07",
    b"MSCF",
    b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1",
    b"#!",
];

/// 包被拒收的原因。文字是「插件包无效：」后面的那半句。
#[derive(Debug, thiserror::Error)]
pub enum PackageError {
    #[error("不是有效的 zip：{0}")]
    NotZip(String),
    #[error("超过 {} MiB", PACKAGE_MAX_BYTES >> 20)]
    TooLarge,
    #[error("超过 {PACKAGE_MAX_ENTRIES} 项")]
    TooManyEntries,
    #[error("含有符号链接 {path}")]
    Symlink { path: String },
    #[error("{path} 不是普通文件或目录")]
    NotRegularFile { path: String },
    #[error("含有加密的条目 {path}")]
    Encrypted { path: String },
    #[error("路径 {path} 不合规：{reason}")]
    InvalidPath { path: String, reason: String },
    #[error("路径 {path} 与另一项只差大小写或与目录同名")]
    DuplicatePath { path: String },
    #[error("含有可执行内容 {path}")]
    Executable { path: String },
    #[error("缺少清单 {MANIFEST_FILE}")]
    MissingManifest,
    #[error("清单无效：{0}")]
    Manifest(ManifestError),
    #[error("缺少 {LICENSE_FILE}")]
    MissingLicense,
    #[error("清单指向的 {path} 不在包内")]
    MissingFile { path: String },
    #[error("{path} 超过 {} MiB", MAIN_JS_MAX_BYTES >> 20)]
    MainTooLarge { path: String },
    #[error("{path} 不是 UTF-8 文本")]
    MainNotUtf8 { path: String },
    #[error("assets/ 下只能放 PNG，{path} 不是")]
    NotPng { path: String },
    #[error("图片 {path} 超过 {} KiB", IMAGE_MAX_BYTES >> 10)]
    ImageTooLarge { path: String },
    #[error("图片 {path} 的尺寸 {width}x{height} 超过 {IMAGE_MAX_SIDE}x{IMAGE_MAX_SIDE}")]
    ImageTooBig {
        path: String,
        width: u32,
        height: u32,
    },
    #[error("图片 {path} 无法解码：{reason}")]
    ImageInvalid { path: String, reason: String },
    #[error("assets/ 合计超过 {} MiB", ASSETS_MAX_BYTES >> 20)]
    AssetsTooLarge,
    #[error("签名无效：{0}")]
    Signature(SignError),
    #[error("签名的可信注释里 {field} 为 {signed}，与清单的 {manifest} 不一致")]
    TrustedCommentMismatch {
        field: &'static str,
        signed: String,
        manifest: String,
    },
    #[error("读取 {path} 失败：{source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl From<PackageError> for PluginError {
    fn from(err: PackageError) -> Self {
        match err {
            PackageError::Manifest(manifest) if manifest.needs_newer_launcher() => {
                Self::NeedsNewerLauncher {
                    reason: manifest.to_string(),
                }
            }
            PackageError::Signature(sign) => Self::SignatureInvalid(sign),
            PackageError::Io { path, source } => Self::Io { path, source },
            other => Self::PackageInvalid {
                reason: other.to_string(),
            },
        }
    }
}

/// 包里的一个文件。路径用正斜杠，相对包根。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageFile {
    pub path: String,
    pub bytes: Vec<u8>,
}

/// 校验过的包内容。目录不单列，落盘时按文件路径建。
#[derive(Debug, Clone, PartialEq)]
pub struct Package {
    pub manifest: Manifest,
    pub files: Vec<PackageFile>,
    /// zip 全部字节的 sha256，十六进制小写；文件夹为 None。
    pub sha256: Option<String>,
    /// 清单 `icon` 解码后重新编码的 PNG；没声明图标为 None。
    pub icon_png: Option<Vec<u8>>,
}

/// 一份分离签名与用来验它的公钥。
#[derive(Debug, Clone, Copy)]
pub struct Signature<'a> {
    /// minisign 公钥的 base64 那一行。
    pub public_key: &'a str,
    /// `.minisig` 全文。
    pub minisig: &'a str,
}

/// 读 `.pfplugin` 的全部字节并校验结构与清单。不验签：要先读出清单才知道该用哪把钥，签名另由 [`verify_signature`] 验。
pub fn read_package(bytes: &[u8]) -> Result<Package, PackageError> {
    if bytes.len() as u64 > PACKAGE_MAX_BYTES {
        return Err(PackageError::TooLarge);
    }
    let not_zip = |err: zip::result::ZipError| PackageError::NotZip(err.to_string());
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(not_zip)?;
    if archive.len() > PACKAGE_MAX_ENTRIES {
        return Err(PackageError::TooManyEntries);
    }
    let mut tree = Tree::default();
    let mut total = 0u64;
    for index in 0..archive.len() {
        // 先只读元数据：符号链接与加密条目不建解压器就拒。
        let (name, is_dir, is_symlink, encrypted) = {
            let entry = archive.by_index_raw(index).map_err(not_zip)?;
            (
                entry.name().map_err(not_zip)?.into_owned(),
                entry.is_dir(),
                entry.is_symlink(),
                entry.encrypted(),
            )
        };
        let path = if is_dir {
            name.strip_suffix('/').unwrap_or(&name)
        } else {
            name.as_str()
        };
        if is_symlink {
            return Err(PackageError::Symlink {
                path: path.to_owned(),
            });
        }
        if encrypted {
            return Err(PackageError::Encrypted {
                path: path.to_owned(),
            });
        }
        check_path(path)?;
        if is_dir {
            tree.add_dir(path);
            continue;
        }
        // 声明的大小不可信：按剩余额度多读一个字节，读到了就是超限。
        let mut data = Vec::new();
        archive
            .by_index(index)
            .map_err(not_zip)?
            .take(PACKAGE_MAX_BYTES - total + 1)
            .read_to_end(&mut data)
            .map_err(|err| PackageError::NotZip(format!("{path}：{err}")))?;
        total += data.len() as u64;
        if total > PACKAGE_MAX_BYTES {
            return Err(PackageError::TooLarge);
        }
        tree.add_file(path, data)?;
    }
    tree.finish(Some(hex(&Sha256::digest(bytes))))
}

/// 读开发者模式下的未打包文件夹，规则与包相同，只是不验签。同步读盘，调用方放进阻塞线程池。
pub fn read_folder(root: &Path) -> Result<Package, PackageError> {
    let io = |path: &Path| {
        let path = path.to_owned();
        move |source| PackageError::Io { path, source }
    };
    let mut tree = Tree::default();
    let mut total = 0u64;
    let mut entries = 0usize;
    let mut pending = vec![(root.to_owned(), String::new())];
    while let Some((dir, prefix)) = pending.pop() {
        let mut items = std::fs::read_dir(&dir)
            .map_err(io(&dir))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(io(&dir))?;
        // 报第一处不合规时每次报同一处。
        items.sort_by_key(std::fs::DirEntry::file_name);
        for item in items {
            entries += 1;
            if entries > PACKAGE_MAX_ENTRIES {
                return Err(PackageError::TooManyEntries);
            }
            let item_path = item.path();
            let name = item
                .file_name()
                .into_string()
                .map_err(|raw| PackageError::InvalidPath {
                    path: format!("{prefix}{}", raw.to_string_lossy()),
                    reason: "文件名不是有效的 Unicode".to_owned(),
                })?;
            let rel = format!("{prefix}{name}");
            // DirEntry::file_type 不跟随链接；Windows 上目录联接也算链接。
            let file_type = item.file_type().map_err(io(&item_path))?;
            if file_type.is_symlink() {
                return Err(PackageError::Symlink { path: rel });
            }
            check_path(&rel)?;
            if file_type.is_dir() {
                tree.add_dir(&rel);
                pending.push((item_path, format!("{rel}/")));
                continue;
            }
            if !file_type.is_file() {
                return Err(PackageError::NotRegularFile { path: rel });
            }
            let mut data = Vec::new();
            std::fs::File::open(&item_path)
                .map_err(io(&item_path))?
                .take(PACKAGE_MAX_BYTES - total + 1)
                .read_to_end(&mut data)
                .map_err(io(&item_path))?;
            total += data.len() as u64;
            if total > PACKAGE_MAX_BYTES {
                return Err(PackageError::TooLarge);
            }
            tree.add_file(&rel, data)?;
        }
    }
    tree.finish(None)
}

/// 验 `bytes` 的分离签名，并核对可信注释的 `id`、`version`、`api` 与清单相等。
pub fn verify_signature(
    bytes: &[u8],
    manifest: &Manifest,
    signature: Signature<'_>,
) -> Result<(), PackageError> {
    let comment = sign::verify(signature.public_key, signature.minisig, bytes)
        .map_err(PackageError::Signature)?;
    let fields =
        sign::trusted_fields(&comment, &TRUSTED_FIELDS).map_err(PackageError::Signature)?;
    let expected = [
        ("id", manifest.id.as_str().to_owned()),
        ("version", manifest.version.to_string()),
        ("api", manifest.api.to_string()),
    ];
    for (field, wanted) in expected {
        let signed = fields[field];
        if signed != wanted {
            return Err(PackageError::TrustedCommentMismatch {
                field,
                signed: signed.to_owned(),
                manifest: wanted,
            });
        }
    }
    Ok(())
}

/// 校验一张 PNG 的大小与尺寸后解码，只把像素重新编码成 PNG：不带 ICC、EXIF、文本块，解码器的漏洞也碰不到前端。
pub fn reencode_png(path: &str, bytes: &[u8]) -> Result<Vec<u8>, PackageError> {
    check_png(path, bytes)?;
    let invalid = |err: image::ImageError| PackageError::ImageInvalid {
        path: path.to_owned(),
        reason: err.to_string(),
    };
    // Limits 是 non_exhaustive，只能从默认值改字段。
    let mut limits = Limits::default();
    limits.max_image_width = Some(IMAGE_MAX_SIDE);
    limits.max_image_height = Some(IMAGE_MAX_SIDE);
    limits.max_alloc = Some(ICON_DECODE_MAX_ALLOC);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png);
    reader.limits(limits);
    let image = reader.decode().map_err(invalid)?.into_rgba8();
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(
            image.as_raw(),
            image.width(),
            image.height(),
            ExtendedColorType::Rgba8,
        )
        .map_err(invalid)?;
    Ok(png)
}

/// sha256 等摘要的十六进制小写写法。
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, byte| {
            write!(out, "{byte:02x}").expect("写进 String 不会失败");
            out
        })
}

fn check_path(path: &str) -> Result<(), PackageError> {
    petalfall_modpack::validate_relative_path(path).map_err(|err| PackageError::InvalidPath {
        path: path.to_owned(),
        reason: err.to_string(),
    })
}

fn check_executable(path: &str, bytes: &[u8]) -> Result<(), PackageError> {
    let file_name = path.rsplit('/').next().unwrap_or(path);
    let blocked_extension = file_name.rsplit_once('.').is_some_and(|(_, extension)| {
        BLOCKED_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str())
    });
    if blocked_extension || BLOCKED_MAGIC.iter().any(|magic| bytes.starts_with(magic)) {
        return Err(PackageError::Executable {
            path: path.to_owned(),
        });
    }
    Ok(())
}

/// 大小、文件头与 IHDR 声明的尺寸；不解码。只有图标会真的解码（[`reencode_png`]）。
fn check_png(path: &str, bytes: &[u8]) -> Result<(), PackageError> {
    if bytes.len() > IMAGE_MAX_BYTES {
        return Err(PackageError::ImageTooLarge {
            path: path.to_owned(),
        });
    }
    if !bytes.starts_with(PNG_SIGNATURE) {
        return Err(PackageError::NotPng {
            path: path.to_owned(),
        });
    }
    let (width, height) = ihdr_dimensions(bytes).ok_or_else(|| PackageError::ImageInvalid {
        path: path.to_owned(),
        reason: "缺少 IHDR".to_owned(),
    })?;
    if width > IMAGE_MAX_SIDE || height > IMAGE_MAX_SIDE {
        return Err(PackageError::ImageTooBig {
            path: path.to_owned(),
            width,
            height,
        });
    }
    Ok(())
}

/// IHDR 声明的宽高。规范要求 IHDR 紧跟签名、是第一个块。
fn ihdr_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let header = bytes.get(8..24)?;
    if header[..4] != 13u32.to_be_bytes() || &header[4..8] != b"IHDR" {
        return None;
    }
    let side = |at: usize| {
        u32::from_be_bytes([header[at], header[at + 1], header[at + 2], header[at + 3]])
    };
    Some((side(8), side(12)))
}

/// 读包或文件夹时攒下的文件与目录。重名按小写比，Windows 上只差大小写的两项会落到同一个文件。
#[derive(Default)]
struct Tree {
    files: Vec<PackageFile>,
    file_keys: BTreeSet<String>,
    dir_keys: BTreeSet<String>,
}

impl Tree {
    fn add_dir(&mut self, path: &str) {
        self.dir_keys.insert(path.to_lowercase());
    }

    fn add_file(&mut self, path: &str, bytes: Vec<u8>) -> Result<(), PackageError> {
        check_executable(path, &bytes)?;
        if !self.file_keys.insert(path.to_lowercase()) {
            return Err(PackageError::DuplicatePath {
                path: path.to_owned(),
            });
        }
        let mut parent = path;
        while let Some((dir, _)) = parent.rsplit_once('/') {
            self.dir_keys.insert(dir.to_lowercase());
            parent = dir;
        }
        self.files.push(PackageFile {
            path: path.to_owned(),
            bytes,
        });
        Ok(())
    }

    fn finish(self, sha256: Option<String>) -> Result<Package, PackageError> {
        if let Some(file) = self
            .files
            .iter()
            .find(|file| self.dir_keys.contains(&file.path.to_lowercase()))
        {
            return Err(PackageError::DuplicatePath {
                path: file.path.clone(),
            });
        }
        let files = self.files;
        let find = |path: &str| files.iter().find(|file| file.path == path);

        let manifest_file = find(MANIFEST_FILE).ok_or(PackageError::MissingManifest)?;
        let manifest = parse_manifest(&manifest_file.bytes).map_err(PackageError::Manifest)?;
        if find(LICENSE_FILE).is_none() {
            return Err(PackageError::MissingLicense);
        }
        if let Some(main) = &manifest.main {
            let file = find(main.as_str()).ok_or_else(|| PackageError::MissingFile {
                path: main.as_str().to_owned(),
            })?;
            if file.bytes.len() > MAIN_JS_MAX_BYTES {
                return Err(PackageError::MainTooLarge {
                    path: file.path.clone(),
                });
            }
            if std::str::from_utf8(&file.bytes).is_err() {
                return Err(PackageError::MainNotUtf8 {
                    path: file.path.clone(),
                });
            }
        }
        let mut assets_total = 0u64;
        for file in &files {
            let lower = file.path.to_lowercase();
            let in_assets = lower.starts_with(ASSETS_PREFIX);
            if in_assets {
                assets_total += file.bytes.len() as u64;
            }
            if in_assets || lower.ends_with(".png") {
                check_png(&file.path, &file.bytes)?;
            }
        }
        if assets_total > ASSETS_MAX_BYTES {
            return Err(PackageError::AssetsTooLarge);
        }
        let icon_png = match &manifest.icon {
            Some(icon) => {
                let file = find(icon.as_str()).ok_or_else(|| PackageError::MissingFile {
                    path: icon.as_str().to_owned(),
                })?;
                Some(reencode_png(&file.path, &file.bytes)?)
            }
            None => None,
        };
        Ok(Package {
            manifest,
            files,
            sha256,
            icon_png,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::Write;

    use image::RgbaImage;
    use zip::write::SimpleFileOptions;

    use super::*;

    /// 与 petalfall-base 的 sign 测试同一对钥（种子 0..32 与 32..64），fixtures 里的签名由 make-fixtures.mjs 生成。
    pub(crate) const KEY_A: &str = "RWQBAgMEBQYHCAOhB7/zzhC+HXDdGOdLwJln5NYwm6UNXx3chmQSVTG4";
    pub(crate) const KEY_B: &str = "RWQREhMUFRYXGCmsuuFBvMrwsi4alNNNC8c2HlJtC/4SyJeUvJMilm3X";
    pub(crate) const FIXTURE: &[u8] =
        include_bytes!("../tests/fixtures/notice-board-1.4.0.pfplugin");
    pub(crate) const FIXTURE_SIG_A: &str =
        include_str!("../tests/fixtures/notice-board-1.4.0.pfplugin.minisig");
    const FIXTURE_SIG_B: &str = include_str!("../tests/fixtures/notice-board-1.4.0.key-b.minisig");
    const FIXTURE_SIG_WRONG_VERSION: &str =
        include_str!("../tests/fixtures/notice-board-1.4.0.wrong-version.minisig");
    const FIXTURE_SHA256: &str = "e428528894ecb45e01806f0f8d2e4c0a2835d5c361f1a427fdca25b943af17f9";

    pub(crate) fn manifest_json(id: &str, version: &str, extra: &str) -> String {
        format!(
            r#"{{"manifest_version": 1, "id": "{id}", "name": "公告板", "description": "显示公告。",
                "version": "{version}", "api": 1, "main": "main.js", "license": "MIT",
                "contributes": {{"instance_panels": [{{"id": "board", "title": "公告", "estimated_rows": 2}}]}}{extra}}}"#
        )
    }

    pub(crate) fn png(side: u32) -> Vec<u8> {
        let mut out = Vec::new();
        RgbaImage::new(side, side)
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        out
    }

    /// 只存储不压缩的 zip。`entries` 里路径以 `/` 结尾的是目录。
    pub(crate) fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, bytes) in entries {
            if name.ends_with('/') {
                writer.add_directory(*name, options).unwrap();
            } else {
                writer.start_file(*name, options).unwrap();
                writer.write_all(bytes).unwrap();
            }
        }
        writer.finish().unwrap().into_inner()
    }

    /// 合规的最小包加上 `extra` 里的文件。
    pub(crate) fn package_with(manifest: &str, extra: &[(&str, &[u8])]) -> Vec<u8> {
        let mut entries: Vec<(&str, &[u8])> = vec![
            (MANIFEST_FILE, manifest.as_bytes()),
            ("main.js", &b"export function activate() {}"[..]),
            (LICENSE_FILE, &b"MIT"[..]),
        ];
        entries.extend_from_slice(extra);
        zip_of(&entries)
    }

    fn minimal() -> String {
        manifest_json("org.example.board", "1.0.0", "")
    }

    #[test]
    fn fixture_is_read_and_its_icon_reencoded() {
        let package = read_package(FIXTURE).unwrap();

        assert_eq!(package.manifest.id.as_str(), "org.example.notice-board");
        assert_eq!(package.sha256.as_deref(), Some(FIXTURE_SHA256));
        let paths: Vec<&str> = package.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                MANIFEST_FILE,
                "main.js",
                "assets/icon.png",
                "LICENSE",
                "README.md"
            ]
        );
        let original = &package.files[2].bytes;
        let icon = package.icon_png.unwrap();
        assert_ne!(&icon, original, "原图带文本块，重编码后应只剩像素");
        let decoded = image::load_from_memory_with_format(&icon, ImageFormat::Png).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (16, 16));
        assert_eq!(
            decoded.to_rgba8().get_pixel(3, 0).0,
            [0xcf, 0x30 + 3 * 8, 0x80, 0xff]
        );
    }

    #[test]
    fn fixture_signature_verifies_only_with_the_signing_key() {
        let package = read_package(FIXTURE).unwrap();
        let with = |public_key, minisig| {
            verify_signature(
                FIXTURE,
                &package.manifest,
                Signature {
                    public_key,
                    minisig,
                },
            )
        };

        with(KEY_A, FIXTURE_SIG_A).unwrap();
        with(KEY_B, FIXTURE_SIG_B).unwrap();
        assert!(matches!(
            with(KEY_B, FIXTURE_SIG_A),
            Err(PackageError::Signature(SignError::Mismatch))
        ));
        // CRLF 换行的签名文件（Windows 上检出时）照样验得过。
        with(
            KEY_A,
            &FIXTURE_SIG_A.replace("\r\n", "\n").replace('\n', "\r\n"),
        )
        .unwrap();
    }

    #[test]
    fn trusted_comment_must_match_the_manifest() {
        let package = read_package(FIXTURE).unwrap();
        let err = verify_signature(
            FIXTURE,
            &package.manifest,
            Signature {
                public_key: KEY_A,
                minisig: FIXTURE_SIG_WRONG_VERSION,
            },
        )
        .unwrap_err();
        assert!(
            matches!(&err, PackageError::TrustedCommentMismatch { field: "version", signed, manifest }
                if signed == "1.4.1" && manifest == "1.4.0"),
            "{err}"
        );
        assert!(matches!(
            PluginError::from(err),
            PluginError::PackageInvalid { .. }
        ));
    }

    #[test]
    fn oversized_package_is_rejected() {
        // 压缩后很小、解开超过 8 MiB：按解开的字节数拒。
        let manifest = minimal();
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let stored =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, bytes) in [
            (MANIFEST_FILE, manifest.as_bytes()),
            ("main.js", &b"export function activate() {}"[..]),
            (LICENSE_FILE, &b"MIT"[..]),
        ] {
            writer.start_file(name, stored).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer
            .start_file(
                "filler.txt",
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
            )
            .unwrap();
        writer
            .write_all(&vec![b'a'; PACKAGE_MAX_BYTES as usize])
            .unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        assert!((bytes.len() as u64) < PACKAGE_MAX_BYTES / 8);
        assert!(matches!(read_package(&bytes), Err(PackageError::TooLarge)));
        // zip 文件本身超限时不解压。
        assert!(matches!(
            read_package(&vec![0; PACKAGE_MAX_BYTES as usize + 1]),
            Err(PackageError::TooLarge)
        ));
    }

    #[test]
    fn package_with_257_entries_is_rejected() {
        let names: Vec<String> = (0..PACKAGE_MAX_ENTRIES - 2)
            .map(|n| format!("data/{n}.txt"))
            .collect();
        let extra: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b"x"[..])).collect();
        // 清单、main.js、LICENSE 三项加上 254 项，共 257 项。
        let bytes = package_with(&minimal(), &extra);
        assert!(matches!(
            read_package(&bytes),
            Err(PackageError::TooManyEntries)
        ));
        // 256 项正好放行。
        let bytes = package_with(&minimal(), &extra[1..]);
        read_package(&bytes).unwrap();
    }

    #[test]
    fn symlink_entries_are_rejected() {
        let manifest = minimal();
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default();
        for (name, bytes) in [
            (MANIFEST_FILE, manifest.as_bytes()),
            ("main.js", &b"export function activate() {}"[..]),
            (LICENSE_FILE, &b"MIT"[..]),
        ] {
            writer.start_file(name, options).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer
            .add_symlink("link", "../../secrets", options)
            .unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        assert!(matches!(
            read_package(&bytes),
            Err(PackageError::Symlink { path }) if path == "link"
        ));
    }

    #[test]
    fn parent_traversal_is_rejected() {
        let bytes = package_with(&minimal(), &[("../evil.txt", b"x")]);
        let err = read_package(&bytes).unwrap_err();
        assert!(
            matches!(&err, PackageError::InvalidPath { path, .. } if path == "../evil.txt"),
            "{err}"
        );
    }

    #[test]
    fn executable_content_is_rejected_by_extension_or_header() {
        for (name, bytes) in [
            ("lib/helper.dll", &b"anything"[..]),
            ("tools/run.PS1", &b"Write-Host hi"[..]),
            ("data/blob.bin", &b"MZ\x90\x00"[..]),
            ("data/nested.dat", &b"PK\x03\x04rest"[..]),
            ("bin/tool", &b"#!/bin/sh\necho hi"[..]),
        ] {
            let package = package_with(&minimal(), &[(name, bytes)]);
            let err = read_package(&package).unwrap_err();
            assert!(
                matches!(&err, PackageError::Executable { path } if path == name),
                "{name}: {err}"
            );
        }
    }

    #[test]
    fn missing_license_is_rejected() {
        let manifest = minimal();
        let bytes = zip_of(&[
            (MANIFEST_FILE, manifest.as_bytes()),
            ("main.js", &b"export function activate() {}"[..]),
        ]);
        assert!(matches!(
            read_package(&bytes),
            Err(PackageError::MissingLicense)
        ));
    }

    #[test]
    fn oversized_or_non_png_assets_are_rejected() {
        let big = png(IMAGE_MAX_SIDE + 1);
        let err = read_package(&package_with(&minimal(), &[("assets/big.png", &big)])).unwrap_err();
        assert!(
            matches!(
                &err,
                PackageError::ImageTooBig {
                    width: 257,
                    height: 257,
                    ..
                }
            ),
            "{err}"
        );
        read_package(&package_with(
            &minimal(),
            &[("assets/ok.png", &png(IMAGE_MAX_SIDE))],
        ))
        .unwrap();
        let err =
            read_package(&package_with(&minimal(), &[("assets/notes.txt", b"hi")])).unwrap_err();
        assert!(matches!(&err, PackageError::NotPng { .. }), "{err}");
    }

    #[test]
    fn names_differing_only_in_case_are_rejected() {
        let err = read_package(&package_with(
            &minimal(),
            &[("data/a.txt", b"1"), ("Data/A.txt", b"2")],
        ))
        .unwrap_err();
        assert!(matches!(&err, PackageError::DuplicatePath { .. }), "{err}");
        let err = read_package(&package_with(
            &minimal(),
            &[("data", b"1"), ("data/a.txt", b"2")],
        ))
        .unwrap_err();
        assert!(matches!(&err, PackageError::DuplicatePath { .. }), "{err}");
    }

    #[test]
    fn manifest_needing_a_newer_launcher_maps_to_that_error() {
        let manifest = manifest_json(
            "org.example.board",
            "1.0.0",
            r#", "permissions": [{"kind": "clipboard.read", "reason": "x"}]"#,
        );
        let err = read_package(&package_with(&manifest, &[])).unwrap_err();
        assert!(matches!(
            PluginError::from(err),
            PluginError::NeedsNewerLauncher { .. }
        ));
    }

    #[test]
    fn folder_follows_the_same_rules() {
        let dir = tempfile::tempdir().unwrap();
        let write = |rel: &str, bytes: &[u8]| {
            let path = dir.path().join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        write(MANIFEST_FILE, minimal().as_bytes());
        write("main.js", b"export function activate() {}");
        let err = read_folder(dir.path()).unwrap_err();
        assert!(matches!(err, PackageError::MissingLicense), "{err}");

        write(LICENSE_FILE, b"MIT");
        write("assets/icon.png", &png(8));
        let package = read_folder(dir.path()).unwrap();
        assert_eq!(package.sha256, None);
        assert_eq!(package.files.len(), 4);

        write("tools/setup.bat", b"echo hi");
        let err = read_folder(dir.path()).unwrap_err();
        assert!(
            matches!(&err, PackageError::Executable { path } if path == "tools/setup.bat"),
            "{err}"
        );
    }

    #[test]
    fn hex_is_lowercase() {
        assert_eq!(hex(&[0x00, 0xab, 0x7f]), "00ab7f");
    }
}
