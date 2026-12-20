//! 玩家选的本机皮肤图与披风图：先查大小与文件头，再在边长限额内解码，从像素重新编码成只含像素的 RGBA8 PNG，
//! 作上传草稿。皮肤与披风走同一条管线，只是收的尺寸不同。

use std::fmt;
use std::io::{Cursor, Read};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder, ImageFormat, ImageReader, Limits, RgbaImage};
use petalfall_auth::SkinModel;

use super::image_rules;

/// 皮肤文件的大小上限，与下载远程皮肤的上限一致。
pub const MAX_SKIN_FILE_BYTES: u64 = 1024 * 1024;

/// 解码器的边长上限：头部尺寸已经查过，这一道让解码器自己也不会为更大的图分配缓冲。
const MAX_DECODE_SIDE: u32 = 64;
/// 解码时的分配上限：64 见方的 16 位 RGBA 只要 32 KiB，余下的给文本、色彩配置这类元数据块，
/// 与文件大小上限同档，压缩过的元数据块解压出来也越不过它。
const MAX_DECODE_BYTES: u64 = 1024 * 1024;

/// 64x64 皮肤里宽臂用到、细臂（3 像素宽）用不到的四块基础层像素，(x, y) 都含端点。
/// 由标准 UV 布局推出：右臂盒子从 (40, 16) 起、左臂从 (32, 48) 起，臂宽从 4 减到 3 后，
/// 顶底面那一行与侧面那一行各空出最右两列。
const WIDE_ONLY: [(RangeInclusive<u32>, RangeInclusive<u32>); 4] = [
    (50..=51, 16..=19),
    (54..=55, 20..=31),
    (42..=43, 48..=51),
    (46..=47, 52..=63),
];

/// 皮肤格式：64x64（1.8 起的新格式）或 64x32（旧格式，只有宽臂）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SkinFormat {
    Modern,
    Legacy,
}

impl SkinFormat {
    /// 按宽高认格式；不是 64x64 或 64x32 为 None。
    pub(crate) fn from_size(width: u32, height: u32) -> Option<Self> {
        match (width, height) {
            (64, 64) => Some(SkinFormat::Modern),
            (64, 32) => Some(SkinFormat::Legacy),
            _ => None,
        }
    }

    /// 这种格式的宽高。
    pub(crate) fn size(self) -> (u32, u32) {
        match self {
            SkinFormat::Modern => (64, 64),
            SkinFormat::Legacy => (64, 32),
        }
    }
}

/// 本机图片要做成哪一种材质的草稿：决定收哪几种尺寸，报错原文里写「皮肤」还是「披风」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftKind {
    /// 收 64x64 与 64x32。
    Skin,
    /// 只收 64x32：高清披风与 22x17 的旧披风既不画也不传。
    Cape,
}

impl DraftKind {
    /// 这种材质收不收这个尺寸；收的话按皮肤格式记下。64x32 的披风与旧格式皮肤同尺寸，两种草稿进同一张表、
    /// 不另打种类标签，上传披风时按记下的格式再核一次尺寸。
    fn format(self, width: u32, height: u32) -> Option<SkinFormat> {
        let format = SkinFormat::from_size(width, height)?;
        match self {
            DraftKind::Skin => Some(format),
            DraftKind::Cape => (format == SkinFormat::Legacy).then_some(format),
        }
    }

    /// 报尺寸不对时写的「只支持」那一段。
    fn sizes(self) -> &'static str {
        match self {
            DraftKind::Skin => "64x64 或 64x32",
            DraftKind::Cape => "64x32",
        }
    }
}

impl fmt::Display for DraftKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            DraftKind::Skin => "皮肤",
            DraftKind::Cape => "披风",
        })
    }
}

/// 做好的草稿：要发出去的字节与给界面的提示。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkinDraft {
    /// 从像素重新编码的 RGBA8 PNG，只含 IHDR、IDAT、IEND。
    pub png: Vec<u8>,
    pub format: SkinFormat,
    /// 体型建议：64x32 恒为宽臂。
    pub suggested_model: SkinModel,
    /// 头像要不要叠帽子层，规则同远程皮肤。
    pub hat: bool,
}

/// 做草稿失败的原因。[`SkinFileError::code`] 是给前端分支用的稳定码。
#[derive(Debug, thiserror::Error)]
pub enum SkinFileError {
    /// 文件打不开或读不完（不存在、没有权限、被占用）。
    #[error("无法读取图片：{}", path.display())]
    Unreadable {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// 文件超过 [`MAX_SKIN_FILE_BYTES`]。`size` 是看到的大小（至少比上限多一个字节）。
    #[error("图片超过 1 MB 的上限（{size} 字节）：{}", path.display())]
    TooLarge { path: PathBuf, size: u64 },
    /// 文件头不是 PNG（扩展名不算数）。
    #[error("{kind}只支持 PNG 图片：{}", path.display())]
    UnsupportedFormat { path: PathBuf, kind: DraftKind },
    /// 尺寸不是这种材质收的（皮肤 64x64 或 64x32，披风 64x32）。头部声明的尺寸就不对时没有解码。
    #[error("{kind}尺寸为 {width}x{height}，只支持 {}：{}", kind.sizes(), path.display())]
    BadSize {
        path: PathBuf,
        kind: DraftKind,
        width: u32,
        height: u32,
    },
    /// 文件头对得上但解不开：内容损坏，或超出解码限额。
    #[error("无法解码图片，可能已损坏：{}", path.display())]
    Decode {
        path: PathBuf,
        #[source]
        source: image::ImageError,
    },
    /// 重新编码失败。
    #[error("{kind}图片重新编码失败")]
    Encode {
        kind: DraftKind,
        #[source]
        source: image::ImageError,
    },
}

impl SkinFileError {
    /// unreadable、too_large、unsupported_format、bad_size、decode_failed、encode_failed。
    pub fn code(&self) -> &'static str {
        match self {
            SkinFileError::Unreadable { .. } => "unreadable",
            SkinFileError::TooLarge { .. } => "too_large",
            SkinFileError::UnsupportedFormat { .. } => "unsupported_format",
            SkinFileError::BadSize { .. } => "bad_size",
            SkinFileError::Decode { .. } => "decode_failed",
            SkinFileError::Encode { .. } => "encode_failed",
        }
    }
}

/// 读入、校验、重新编码。同步且吃 CPU，异步调用方放进 spawn_blocking。
pub fn prepare_skin_file(path: &Path) -> Result<SkinDraft, SkinFileError> {
    let prepared = prepare_file(path, DraftKind::Skin)?;
    Ok(SkinDraft {
        suggested_model: suggested_model(&prepared.image, prepared.format),
        hat: image_rules::hat_is_meaningful(&prepared.image),
        png: prepared.png,
        format: prepared.format,
    })
}

/// 本机披风图：同皮肤的管线，只收 64x32，返回重新编码后的字节。同步且吃 CPU，异步调用方放进 spawn_blocking。
pub(crate) fn prepare_cape_png(path: &Path) -> Result<Vec<u8>, SkinFileError> {
    prepare_file(path, DraftKind::Cape).map(|prepared| prepared.png)
}

/// 管线做完的一张图：像素（皮肤还要据此给体型与帽子层建议）、尺寸对应的格式与重新编码后的字节。
struct Prepared {
    image: RgbaImage,
    format: SkinFormat,
    png: Vec<u8>,
}

fn prepare_file(path: &Path, kind: DraftKind) -> Result<Prepared, SkinFileError> {
    let bytes = read_file(path)?;
    // 只认文件头：改了扩展名的 JPEG、WebP 在这里拦下，image 的这两种解码器在本 crate 里是开着的。
    if image::guess_format(&bytes).ok() != Some(ImageFormat::Png) {
        return Err(SkinFileError::UnsupportedFormat {
            path: path.to_owned(),
            kind,
        });
    }
    let bad_size = |width, height| SkinFileError::BadSize {
        path: path.to_owned(),
        kind,
        width,
        height,
    };
    if let Some((width, height)) = ihdr_dimensions(&bytes)
        && kind.format(width, height).is_none()
    {
        return Err(bad_size(width, height));
    }
    let image = decode(path, &bytes)?;
    let format = kind
        .format(image.width(), image.height())
        .ok_or_else(|| bad_size(image.width(), image.height()))?;
    Ok(Prepared {
        png: encode(&image, kind)?,
        image,
        format,
    })
}

fn read_file(path: &Path) -> Result<Vec<u8>, SkinFileError> {
    let unreadable = |source| SkinFileError::Unreadable {
        path: path.to_owned(),
        source,
    };
    let too_large = |size| SkinFileError::TooLarge {
        path: path.to_owned(),
        size,
    };
    let file = std::fs::File::open(path).map_err(unreadable)?;
    let size = file.metadata().map_err(unreadable)?.len();
    if size > MAX_SKIN_FILE_BYTES {
        return Err(too_large(size));
    }
    // 元数据与读取之间文件可能还在被写大：多读一个字节，读到了就按超限拒，不信先前的大小。
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(MAX_SKIN_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(unreadable)?;
    if bytes.len() as u64 > MAX_SKIN_FILE_BYTES {
        return Err(too_large(bytes.len() as u64));
    }
    Ok(bytes)
}

/// IHDR 声明的宽高。规范要求 IHDR 紧跟签名、是第一个块；对不上就返回 None，交给解码器报损坏。
///
/// 不用 `ImageReader::into_dimensions`：它经 png 解码器的 read_info 一路读到第一个 IDAT，并不只看头部，
/// 只有头部、还没有像素数据的文件在那里就报错了，拿不到要写进提示的尺寸。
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

fn decode(path: &Path, bytes: &[u8]) -> Result<RgbaImage, SkinFileError> {
    // Limits 是 non_exhaustive，只能从默认值改字段。
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DECODE_SIDE);
    limits.max_image_height = Some(MAX_DECODE_SIDE);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png);
    reader.limits(limits);
    let image = reader.decode().map_err(|source| SkinFileError::Decode {
        path: path.to_owned(),
        source,
    })?;
    Ok(image.into_rgba8())
}

/// 只写像素：不带 ICC、EXIF、文本块，原图里的作者、软件、位置这类附加信息都不会随皮肤或披风发出去。
fn encode(image: &RgbaImage, kind: DraftKind) -> Result<Vec<u8>, SkinFileError> {
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(
            image.as_raw(),
            image.width(),
            image.height(),
            ExtendedColorType::Rgba8,
        )
        .map_err(|source| SkinFileError::Encode { kind, source })?;
    Ok(png)
}

/// 64x32 只有宽臂。64x64 看 [`WIDE_ONLY`] 那四块：细臂皮肤用不到它们，编辑器要么留透明、要么涂成纯黑，
/// 所以任一像素不完全不透明、或四块全是纯黑，就建议细臂。
fn suggested_model(image: &RgbaImage, format: SkinFormat) -> SkinModel {
    if format == SkinFormat::Legacy {
        return SkinModel::Wide;
    }
    let pixels = || {
        WIDE_ONLY.iter().flat_map(|(xs, ys)| {
            ys.clone()
                .flat_map(move |y| xs.clone().map(move |x| image.get_pixel(x, y).0))
        })
    };
    let translucent = pixels().any(|[_, _, _, alpha]| alpha < u8::MAX);
    let black = pixels().all(|[r, g, b, _]| [r, g, b] == [0, 0, 0]);
    if translucent || black {
        SkinModel::Slim
    } else {
        SkinModel::Wide
    }
}

/// 测试夹具：逐块读写 PNG，不加依赖。
#[cfg(test)]
pub(crate) mod testing {
    pub const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n'];

    /// PNG 块用的 CRC-32（反射多项式 0xEDB88320），逐位算。
    pub fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = u32::MAX;
        for &byte in bytes {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    /// 一个完整的块：长度、类型、数据、CRC。
    pub fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut typed = kind.to_vec();
        typed.extend_from_slice(data);
        let mut out = (data.len() as u32).to_be_bytes().to_vec();
        out.extend_from_slice(&typed);
        out.extend_from_slice(&crc32(&typed).to_be_bytes());
        out
    }

    /// 逐块走一遍，返回（类型，数据）；顺带核对每块的 CRC，也就核对了 [`crc32`] 本身。
    pub fn chunks(png: &[u8]) -> Vec<([u8; 4], Vec<u8>)> {
        assert_eq!(png[..8], SIGNATURE, "不是 PNG 签名");
        let mut rest = &png[8..];
        let mut out = Vec::new();
        while !rest.is_empty() {
            let len = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
            let kind: [u8; 4] = rest[4..8].try_into().unwrap();
            assert_eq!(
                rest[8 + len..12 + len],
                crc32(&rest[4..8 + len]).to_be_bytes(),
                "{} 块的 CRC 不对",
                String::from_utf8_lossy(&kind)
            );
            out.push((kind, rest[8..8 + len].to_vec()));
            rest = &rest[12 + len..];
        }
        out
    }

    /// 在 IEND 前插一个 tEXt 块（作者名这类附加信息）。
    pub fn with_text(png: &[u8]) -> Vec<u8> {
        let (body, iend) = png.split_at(png.len() - 12);
        assert_eq!(&iend[4..8], b"IEND");
        let mut out = body.to_vec();
        out.extend(chunk(b"tEXt", b"Author\0Someone"));
        out.extend_from_slice(iend);
        out
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use image::{ColorType, DynamicImage, ImageBuffer, Luma, Rgb, Rgba};

    use super::super::image_rules::testing::png;
    use super::testing::{SIGNATURE, chunk, chunks, with_text};
    use super::*;

    const SKIN: [u8; 4] = [90, 140, 200, 255];
    const CLEAR: [u8; 4] = [0, 0, 0, 0];
    const BLACK: [u8; 4] = [0, 0, 0, 255];

    fn prepare(bytes: &[u8]) -> Result<SkinDraft, SkinFileError> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("skin.png");
        std::fs::write(&path, bytes).unwrap();
        prepare_skin_file(&path)
    }

    fn encoded(image: DynamicImage, format: ImageFormat) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        image.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    fn in_wide_only(x: u32, y: u32) -> bool {
        WIDE_ONLY
            .iter()
            .any(|(xs, ys)| xs.contains(&x) && ys.contains(&y))
    }

    /// 只有 (x, y) 一个像素是 `color`，其余是普通皮肤色。
    fn one_pixel(at: (u32, u32), color: [u8; 4]) -> Vec<u8> {
        png(64, 64, move |x, y| if (x, y) == at { color } else { SKIN })
    }

    #[test]
    fn only_64x64_and_64x32_are_accepted_and_bad_sizes_carry_the_size() {
        let modern = prepare(&png(64, 64, |_, _| SKIN)).unwrap();
        assert_eq!(modern.format, SkinFormat::Modern);
        assert!(!modern.hat, "帽子层纯色不透明");
        let legacy = prepare(&png(
            64,
            32,
            |x, y| {
                if (x, y) == (41, 9) { CLEAR } else { SKIN }
            },
        ))
        .unwrap();
        assert_eq!(legacy.format, SkinFormat::Legacy);
        assert!(legacy.hat, "帽子层有透明像素");

        for (w, h) in [(128, 128), (65, 64), (64, 48)] {
            let err = prepare(&png(w, h, |_, _| SKIN)).unwrap_err();
            assert_eq!(err.code(), "bad_size");
            assert!(
                matches!(err, SkinFileError::BadSize { width, height, .. } if (width, height) == (w, h)),
                "{err:?}"
            );
        }
    }

    /// 头部声明 100000 见方、后面没有任何像素数据：真进了解码只会报解码失败，报出尺寸说明停在了头部。
    #[test]
    fn a_huge_declared_size_is_refused_from_the_header_alone() {
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&100_000u32.to_be_bytes());
        ihdr.extend_from_slice(&100_000u32.to_be_bytes());
        // 位深 8、RGBA、压缩 0、滤波 0、不隔行。
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        let mut bytes = SIGNATURE.to_vec();
        bytes.extend(chunk(b"IHDR", &ihdr));
        bytes.extend(chunk(b"IEND", &[]));
        assert!(
            image::load_from_memory_with_format(&bytes, ImageFormat::Png).is_err(),
            "夹具本身解不开"
        );

        let err = prepare(&bytes).unwrap_err();
        assert!(
            matches!(
                err,
                SkinFileError::BadSize {
                    width: 100_000,
                    height: 100_000,
                    ..
                }
            ),
            "{err:?}"
        );
    }

    #[test]
    fn files_over_the_limit_are_refused_by_size() {
        // PNG 解码会忽略 IEND 之后的字节：补到正好上限的仍可用，多一个字节就拒。
        let mut padded = png(64, 64, |_, _| SKIN);
        padded.resize(MAX_SKIN_FILE_BYTES as usize, 0);
        assert!(prepare(&padded).is_ok());
        padded.push(0);
        let err = prepare(&padded).unwrap_err();
        assert_eq!(err.code(), "too_large");
        assert!(
            matches!(err, SkinFileError::TooLarge { size, .. } if size == MAX_SKIN_FILE_BYTES + 1),
            "{err:?}"
        );
    }

    #[test]
    fn renamed_jpeg_and_webp_are_unsupported_and_missing_files_unreadable() {
        let jpeg = encoded(
            DynamicImage::ImageRgb8(ImageBuffer::from_pixel(64, 64, Rgb([90, 140, 200]))),
            ImageFormat::Jpeg,
        );
        let webp = encoded(
            DynamicImage::ImageRgba8(ImageBuffer::from_pixel(64, 64, Rgba(SKIN))),
            ImageFormat::WebP,
        );
        for bytes in [jpeg, webp, b"not an image at all".to_vec()] {
            assert_eq!(prepare(&bytes).unwrap_err().code(), "unsupported_format");
        }

        let dir = tempfile::tempdir().unwrap();
        let err = prepare_skin_file(&dir.path().join("missing.png")).unwrap_err();
        assert_eq!(err.code(), "unreadable");
    }

    #[test]
    fn corrupt_pixel_data_is_a_decode_failure() {
        // 头部完好、IDAT 里不是 zlib 数据。
        let source = png(64, 64, |_, _| SKIN);
        let mut bytes = SIGNATURE.to_vec();
        for (kind, data) in chunks(&source) {
            let data = if &kind == b"IDAT" {
                vec![0xFF; data.len()]
            } else {
                data
            };
            bytes.extend(chunk(&kind, &data));
        }
        assert_eq!(prepare(&bytes).unwrap_err().code(), "decode_failed");
    }

    #[test]
    fn grayscale_and_16_bit_pngs_come_out_as_rgba8() {
        let gray = encoded(
            DynamicImage::ImageLuma8(ImageBuffer::from_fn(64, 64, |x, _| Luma([x as u8 * 4]))),
            ImageFormat::Png,
        );
        let deep = encoded(
            DynamicImage::ImageRgba16(ImageBuffer::from_fn(64, 32, |x, y| {
                Rgba([x as u16 * 1000, y as u16 * 2000, u16::MAX, u16::MAX])
            })),
            ImageFormat::Png,
        );
        for bytes in [&gray, &deep] {
            let draft = prepare(bytes).unwrap();
            let ihdr = &chunks(&draft.png)[0];
            assert_eq!(&ihdr.0, b"IHDR");
            assert_eq!((ihdr.1[8], ihdr.1[9]), (8, 6), "位深 8、颜色类型 RGBA");
            assert_eq!(
                image::load_from_memory(&draft.png).unwrap().color(),
                ColorType::Rgba8
            );
        }
        let gray_draft = image::load_from_memory(&prepare(&gray).unwrap().png)
            .unwrap()
            .into_rgba8();
        assert_eq!(gray_draft.get_pixel(10, 0).0, [40, 40, 40, 255]);
    }

    #[test]
    fn rgba8_pixels_are_kept_exactly() {
        let original = RgbaImage::from_fn(64, 64, |x, y| {
            Rgba([
                (x * 4) as u8,
                (y * 4) as u8,
                (x + y) as u8,
                ((x * y) % 256) as u8,
            ])
        });
        let draft = prepare(&encoded(
            DynamicImage::ImageRgba8(original.clone()),
            ImageFormat::Png,
        ))
        .unwrap();
        let decoded = image::load_from_memory(&draft.png).unwrap().into_rgba8();
        assert_eq!(decoded, original);
    }

    #[test]
    fn only_ihdr_idat_and_iend_survive_reencoding() {
        let source = with_text(&png(64, 64, |_, _| SKIN));
        assert!(chunks(&source).iter().any(|(kind, _)| kind == b"tEXt"));

        let draft = prepare(&source).unwrap();
        let kinds: Vec<[u8; 4]> = chunks(&draft.png)
            .into_iter()
            .map(|(kind, _)| kind)
            .collect();
        assert_eq!(kinds.first(), Some(b"IHDR"));
        assert_eq!(kinds.last(), Some(b"IEND"));
        assert!(
            kinds
                .iter()
                .all(|kind| matches!(kind, b"IHDR" | b"IDAT" | b"IEND")),
            "{:?}",
            kinds
                .iter()
                .map(|kind| String::from_utf8_lossy(kind).into_owned())
                .collect::<Vec<_>>()
        );
        let ihdr = &chunks(&draft.png)[0].1;
        assert_eq!((ihdr[8], ihdr[9]), (8, 6));
    }

    #[test]
    fn arm_width_is_suggested_from_the_wide_only_pixels() {
        let model = |bytes: Vec<u8>| prepare(&bytes).unwrap().suggested_model;

        let transparent = png(64, 64, |x, y| if in_wide_only(x, y) { CLEAR } else { SKIN });
        assert_eq!(model(transparent), SkinModel::Slim);
        let blacked = png(64, 64, |x, y| if in_wide_only(x, y) { BLACK } else { SKIN });
        assert_eq!(model(blacked), SkinModel::Slim);
        assert_eq!(model(png(64, 64, |_, _| SKIN)), SkinModel::Wide);

        // 四块各自的最远一角单独透明就够；紧挨着、细臂也要用的像素透明不算。
        for corner in [(51, 19), (55, 31), (43, 51), (47, 63)] {
            assert_eq!(
                model(one_pixel(corner, CLEAR)),
                SkinModel::Slim,
                "{corner:?}"
            );
        }
        for neighbour in [(49, 16), (53, 20), (41, 48), (45, 52)] {
            assert_eq!(
                model(one_pixel(neighbour, CLEAR)),
                SkinModel::Wide,
                "{neighbour:?}"
            );
        }
        // 只有一部分是黑的：宽臂皮肤上常见的深色，不算。
        assert_eq!(model(one_pixel((50, 16), BLACK)), SkinModel::Wide);

        // 64x32 恒为宽臂，那几块透明也一样。
        let legacy = png(64, 32, |x, y| if in_wide_only(x, y) { CLEAR } else { SKIN });
        assert_eq!(model(legacy), SkinModel::Wide);
    }
}
