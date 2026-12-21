//! 截图：给实例截图登记取图键、读尺寸、出缩略图。
//!
//! 键是 `sha1(路径、大小、修改时刻)`：协议响应按不可变缓存，文件换了内容键就跟着换。`/shot/<键>` 给原文件，
//! `/shot-thumb/<键>` 给缩小的 JPEG，落在 `<缓存目录>/shots/<键>.jpg`；没登记过的键一律 404，路径不经过前端。

use std::fs::File;
use std::io::{BufReader, Cursor};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use image::codecs::jpeg::JpegEncoder;
use image::{ExtendedColorType, ImageEncoder, ImageFormat, ImageReader, Rgb, RgbImage};
use jpeg_decoder::{CodingProcess, PixelFormat};
use petalfall_instance::ScreenshotFile;

use super::{TexResponse, TextureService, image_rules, lock, remote};
use crate::cover_image::{CoverImageError, axis_coverage, decode_limits, fit_long_side};
use crate::error::CoreError;

/// 缩略图的长边（像素）：截图窗口里一格约 214 宽，界面缩放与显示缩放合计 2.25 倍时仍是一比一。
const THUMB_SIDE: u32 = 480;
const THUMB_QUALITY: u8 = 82;
/// 第一次列出时同时读几个文件头。
const HEADER_READERS: usize = 8;
/// 缩略图缓存命中时，距离上次刷新超过这么久才在后台改写一次修改时间，避免滚动浏览时每次读图都阻塞写磁盘元数据。
const SHOT_THUMB_TOUCH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(3600);

/// 登记表里的一张截图。
#[derive(Debug, Clone)]
pub(super) struct Shot {
    path: PathBuf,
    /// 宽与高；文件头读不懂（坏文件，或游戏还没写完）时为 None。
    dimensions: Option<(u32, u32)>,
}

/// 登记好的一张截图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisteredShot {
    pub file: ScreenshotFile,
    pub path: PathBuf,
    /// 协议 `/shot/` 与 `/shot-thumb/` 路径用的键。
    pub key: String,
    /// 宽与高；文件头读不懂时为 None。
    pub dimensions: Option<(u32, u32)>,
}

/// 同时出几张缩略图。一张 4K 截图要解八百多万个像素，全部核心一起上会让界面与正在跑的游戏都变慢。
pub(super) fn thumb_jobs() -> usize {
    std::thread::available_parallelism().map_or(1, |cores| (cores.get() / 2).clamp(1, 4))
}

impl TextureService {
    fn shot_thumbs_dir(&self) -> PathBuf {
        self.inner.cache_root.join("shots")
    }

    /// 登记 `dir` 下的截图，结果与入参一一对应。尺寸只读文件头，这次运行里登记过的不再读。
    pub async fn register_shots(
        &self,
        dir: &Path,
        files: Vec<ScreenshotFile>,
    ) -> Result<Vec<RegisteredShot>, CoreError> {
        let mut shots: Vec<RegisteredShot> = Vec::with_capacity(files.len());
        let mut unread = Vec::new();
        {
            let state = lock(&self.inner.state);
            for file in files {
                let path = dir.join(&file.file_name);
                let key = shot_key(&path, &file);
                let known = state.shots.get(&key);
                if known.is_none() {
                    unread.push((shots.len(), path.clone()));
                }
                shots.push(RegisteredShot {
                    dimensions: known.and_then(|shot| shot.dimensions),
                    file,
                    path,
                    key,
                });
            }
        }
        if unread.is_empty() {
            return Ok(shots);
        }
        let read = tokio::task::spawn_blocking(move || read_dimensions(&unread)).await?;
        let mut state = lock(&self.inner.state);
        for (index, dimensions) in read {
            let shot = &mut shots[index];
            shot.dimensions = dimensions;
            state.shots.insert(
                shot.key.clone(),
                Shot {
                    path: shot.path.clone(),
                    dimensions,
                },
            );
        }
        Ok(shots)
    }

    fn shot_path(&self, key: &str) -> Option<PathBuf> {
        lock(&self.inner.state)
            .shots
            .get(key)
            .map(|shot| shot.path.clone())
    }

    /// 原图，原样给出文件内容。
    pub(super) async fn respond_shot(&self, key: &str) -> TexResponse {
        let Some(path) = self.shot_path(key) else {
            return TexResponse::NotFound(format!("截图 {key} 没有登记过"));
        };
        match tokio::fs::read(&path).await {
            Ok(bytes) => match image_rules::cover_image_mime(&bytes) {
                Some(content_type) => TexResponse::Found {
                    content_type,
                    body: Arc::new(bytes),
                },
                None => TexResponse::Failed(format!("{} 不是 PNG 或 JPEG", path.display())),
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                TexResponse::NotFound(format!("截图 {} 不见了", path.display()))
            }
            Err(err) => TexResponse::Failed(format!("读取 {} 失败：{err}", path.display())),
        }
    }

    /// 缩略图：缓存里有就直接给，没有就现做一张存下。写不进缓存不影响这一次显示。
    pub(super) async fn respond_shot_thumb(&self, key: &str) -> TexResponse {
        let Some(path) = self.shot_path(key) else {
            return TexResponse::NotFound(format!("截图 {key} 没有登记过"));
        };
        let cached = self.shot_thumbs_dir().join(format!("{key}.jpg"));
        match tokio::fs::read(&cached).await {
            Ok(bytes) => {
                let touched = cached;
                tokio::task::spawn_blocking(move || {
                    let fresh = std::fs::metadata(&touched)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| std::time::SystemTime::now().duration_since(t).ok())
                        .is_some_and(|age| age < SHOT_THUMB_TOUCH_INTERVAL);
                    if !fresh && let Err(err) = remote::touch(&touched) {
                        tracing::warn!(path = %touched.display(), error = %err, "刷新截图缩略图的使用时间失败");
                    }
                });
                return jpeg(bytes);
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                tracing::warn!(path = %cached.display(), error = %err, "读取截图缩略图缓存失败，改为重新生成")
            }
        }
        let made = {
            let _slot = self
                .inner
                .shot_jobs
                .acquire()
                .await
                .expect("缩略图的名额从不关闭");
            let source = path.clone();
            tokio::task::spawn_blocking(move || thumbnail(&source)).await
        };
        let bytes = match made {
            Ok(Ok(bytes)) => bytes,
            Ok(Err(reason)) => {
                return TexResponse::Failed(format!(
                    "生成 {} 的缩略图失败：{reason}",
                    path.display()
                ));
            }
            Err(err) => {
                return TexResponse::Failed(format!("生成截图缩略图的后台任务异常结束：{err}"));
            }
        };
        if let Err(err) = petalfall_base::fs::atomic_write(&cached, &bytes).await {
            tracing::warn!(path = %cached.display(), error = %err, "写入截图缩略图缓存失败");
        }
        jpeg(bytes)
    }

    /// 启动时清理截图缩略图缓存，规则与上限同远程缩略图。
    pub async fn prune_shot_thumbs(&self) {
        let dir = self.shot_thumbs_dir();
        let evicted = tokio::task::spawn_blocking(move || {
            remote::evict(
                &dir,
                remote::THUMB_CACHE_MAX_BYTES,
                Some(remote::THUMB_MAX_IDLE),
                std::time::SystemTime::now(),
            )
        })
        .await;
        match evicted {
            Ok(Ok(removed)) if !removed.is_empty() => {
                tracing::info!(count = removed.len(), "已清理截图缩略图缓存")
            }
            Ok(Ok(_)) => {}
            Ok(Err(err)) => tracing::warn!(error = %err, "清理截图缩略图缓存失败"),
            Err(err) => tracing::warn!(error = %err, "清理截图缩略图缓存的后台任务异常结束"),
        }
    }
}

fn shot_key(path: &Path, file: &ScreenshotFile) -> String {
    let identity = format!(
        "{}|{}|{}",
        path.to_string_lossy(),
        file.size_bytes,
        file.modified_at
    );
    remote::sha1_hex(identity.as_bytes())
}

/// 并行读文件头：只读开头几 KB，开销在打开文件上，几千张截图第一次列出时一张张读要等很久。
fn read_dimensions(unread: &[(usize, PathBuf)]) -> Vec<(usize, Option<(u32, u32)>)> {
    let chunk = unread.len().div_ceil(HEADER_READERS).max(1);
    std::thread::scope(|scope| {
        let workers: Vec<_> = unread
            .chunks(chunk)
            .map(|part| {
                scope.spawn(move || {
                    part.iter()
                        .map(|(index, path)| (*index, dimensions(path)))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| {
                worker
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    })
}

fn dimensions(path: &Path) -> Option<(u32, u32)> {
    let read = ImageReader::open(path)
        .and_then(ImageReader::with_guessed_format)
        .map_err(|err| err.to_string())
        .and_then(|reader| reader.into_dimensions().map_err(|err| err.to_string()));
    match read {
        Ok(dimensions) => Some(dimensions),
        Err(reason) => {
            tracing::warn!(path = %path.display(), %reason, "读不出截图的尺寸");
            None
        }
    }
}

/// 等比缩到长边 [`THUMB_SIDE`] 以内存成 JPEG，本来就小的不放大。透明度直接丢掉：有的光影会把它写进截图，
/// 游戏画面本身不透明。
///
/// PNG 逐行解、边解边缩，不受卡面图片的解码上限：按窗口几倍分辨率拍的大截图边长常过 8192（2560 × 1440 下
/// OptiFine 的 4 倍截图是 10240 × 5760），整幅解码要两百多 MB。JPEG 解码时就按比例缩小，见 [`jpeg_shrink`]；
/// 那样解不了的（文件截断或缺结尾标记，jpeg-decoder 读到末尾即报错；估出的内存超过上限）退回整幅解码，image 的
/// 解码器能补齐截断的部分。隔行扫描的 PNG 取不到逐行的整行像素，仍整幅解码，上限同卡面图片。
fn thumbnail(path: &Path) -> Result<Vec<u8>, String> {
    let small = match png_rows(path)? {
        Some(mut rows) => {
            let (width, height) = rows.info().size();
            let channels = rows.output_color_type().0.samples();
            let mut shrink = AreaShrink::new(width, height);
            while let Some(row) = rows.next_row().map_err(|err| err.to_string())? {
                shrink.push_row(row.data(), channels);
            }
            shrink.finish()
        }
        None => {
            let reader = open_image(path)?;
            if reader.format() == Some(ImageFormat::Jpeg) {
                jpeg_shrink(reader.into_inner()).or_else(|scaled| {
                    tracing::info!(path = %path.display(), reason = %scaled, "JPEG 截图按比例缩小解码不了，改为整幅解码");
                    whole_shrink(open_image(path)?).map_err(|whole| {
                        format!("按比例缩小解码失败：{scaled}；整幅解码也失败：{whole}")
                    })
                })?
            } else {
                whole_shrink(reader)?
            }
        }
    };
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, THUMB_QUALITY)
        .write_image(
            small.as_raw(),
            small.width(),
            small.height(),
            ExtendedColorType::Rgb8,
        )
        .map_err(|err| err.to_string())?;
    Ok(bytes)
}

fn open_image(path: &Path) -> Result<ImageReader<BufReader<File>>, String> {
    ImageReader::open(path)
        .and_then(ImageReader::with_guessed_format)
        .map_err(|err| err.to_string())
}

/// 整幅解码再按面积平均缩小，限额同卡面图片的导入。
fn whole_shrink(mut reader: ImageReader<BufReader<File>>) -> Result<RgbImage, String> {
    reader.limits(decode_limits());
    let image = reader.decode().map_err(|err| err.to_string())?.into_rgb8();
    let mut shrink = AreaShrink::new(image.width(), image.height());
    for row in image.as_raw().chunks_exact(image.width() as usize * 3) {
        shrink.push_row(row, 3);
    }
    Ok(shrink.finish())
}

/// 不隔行的 PNG 交出读到第一行像素之前的解码器，输出统一成每通道 8 位；别的格式与隔行扫描的 PNG 交出 None。
fn png_rows(path: &Path) -> Result<Option<png::Reader<BufReader<File>>>, String> {
    let reader = ImageReader::open(path)
        .and_then(ImageReader::with_guessed_format)
        .map_err(|err| err.to_string())?;
    if reader.format() != Some(ImageFormat::Png) {
        return Ok(None);
    }
    let mut decoder = png::Decoder::new(reader.into_inner());
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    // 隔行扫描逐「行」交出的是七遍里某一遍隔开取样的像素，落不回整行
    if decoder
        .read_header_info()
        .map_err(|err| err.to_string())?
        .interlaced
    {
        return Ok(None);
    }
    decoder.read_info().map(Some).map_err(|err| err.to_string())
}

/// JPEG 解码时就按 1/2、1/4、1/8 缩小：每个 8 × 8 块只算低频部分，1/8 时只取直流分量，正是块内的平均。取长边仍不短于
/// [`THUMB_SIDE`] 的最小一档，余下交给面积平均。解码器的各分量平面与输出都按缩小后的尺寸分配，边长过 8192 的也解得了；
/// 渐进式的另要按原尺寸存下全部系数。这几样合计按 [`jpeg_decode_bytes`] 估，超过卡面图片的解码内存上限就不解。
/// 无损 JPEG 不支持，同 image 的解码器。
fn jpeg_shrink(source: BufReader<File>) -> Result<RgbImage, String> {
    let mut decoder = jpeg_decoder::Decoder::new(source);
    decoder.read_info().map_err(|err| err.to_string())?;
    let info = decoder.info().expect("读完文件头就有图片信息");
    if info.coding_process == CodingProcess::Lossless {
        return Err("不支持无损 JPEG".to_owned());
    }
    let side = u16::try_from(THUMB_SIDE).expect("缩略图的长边放得进 u16");
    let (width, height) = decoder.scale(side, side).map_err(|err| err.to_string())?;
    let channels = match info.pixel_format {
        PixelFormat::L8 => 1,
        PixelFormat::RGB24 => 3,
        PixelFormat::CMYK32 => 4,
        PixelFormat::L16 => unreachable!("16 位样本只出现在无损 JPEG"),
    };
    let needed = jpeg_decode_bytes(
        (info.width, info.height),
        (width, height),
        channels,
        info.coding_process == CodingProcess::DctProgressive,
    );
    let limit = decode_limits()
        .max_alloc
        .expect("卡面图片的解码上限含内存上限");
    if needed > limit {
        return Err(format!(
            "{} × {} 的 JPEG 解码约需 {needed} 字节，超过 {limit} 字节的上限",
            info.width, info.height
        ));
    }
    let pixels = decoder.decode().map_err(|err| err.to_string())?;
    let mut shrink = AreaShrink::new(u32::from(width), u32::from(height));
    let mut rgb = Vec::with_capacity(usize::from(width) * 3);
    for row in pixels.chunks_exact(usize::from(width) * channels as usize) {
        if channels == 4 {
            rgb.clear();
            rgb.extend(row.as_chunks::<4>().0.iter().flat_map(cmyk_to_rgb));
            shrink.push_row(&rgb, 3);
        } else {
            shrink.push_row(row, channels as usize);
        }
    }
    Ok(shrink.finish())
}

/// [`jpeg_shrink`] 解码一张 JPEG 要分配的字节数上界，各分量都按全分辨率算（色度减采样的只会更少）。分量按整个 MCU
/// 分配，MCU 至多 32 像素见方，所以每个分量的平面不超过缩小后的宽高各加 32；交错后的输出每像素 `channels` 字节；
/// 渐进式另按原尺寸给每个分量存系数，每像素两字节。
fn jpeg_decode_bytes(
    full: (u16, u16),
    scaled: (u16, u16),
    channels: u64,
    progressive: bool,
) -> u64 {
    let area = |(width, height): (u16, u16), pad: u64| {
        (u64::from(width) + pad) * (u64::from(height) + pad)
    };
    let coefficients = if progressive { area(full, 32) * 2 } else { 0 };
    channels * (area(scaled, 32) + area(scaled, 0) + coefficients)
}

/// 四通道的 JPEG 转成 RGB，与 image 的解码器同一换算。jpeg-decoder 交出的四个通道取反之后，CMYK 是文件里的存放值，
/// YCCK 是按 libjpeg 的办法换回的 CMYK；Adobe 写的这两种都取反存放，各通道的存放值乘上黑版的存放值就是 RGB。
fn cmyk_to_rgb(pixel: &[u8; 4]) -> [u8; 3] {
    let [c, m, y, k] = pixel.map(|channel| 255 - u16::from(channel));
    [c, m, y].map(|stored| ((stored * k + 127) / 255) as u8)
}

/// 把逐行送来的源图按面积平均缩到 [`THUMB_SIDE`] 以内，算法同卡面图片的面积平均：每个输出像素取它覆盖的源区域的
/// 平均，边上只盖住一部分的源像素按覆盖面积计权。只留输出大小的累加，不留源图。不看透明度，见 [`thumbnail`]。
struct AreaShrink {
    width: u32,
    height: u32,
    out_width: u32,
    out_height: u32,
    /// 横向每个输出格覆盖到的源列与权重，见 [`axis_coverage`]。
    columns: Vec<Vec<(u32, u64)>>,
    /// 每个输出像素三个通道的加权和，权重是横竖两条轴覆盖长度的乘积。
    sums: Vec<[u64; 3]>,
    /// 当前源行按横向覆盖累加出的一行，再按纵向权重摊进 `sums`。
    line: Vec<[u64; 3]>,
    /// 下一行源像素的行号。
    y: u32,
}

impl AreaShrink {
    fn new(width: u32, height: u32) -> Self {
        let (out_width, out_height) = fit_long_side(width, height, THUMB_SIDE);
        Self {
            width,
            height,
            out_width,
            out_height,
            columns: axis_coverage(width, out_width),
            sums: vec![[0; 3]; out_width as usize * out_height as usize],
            line: vec![[0; 3]; out_width as usize],
            y: 0,
        }
    }

    /// 送入下一行源像素，`channels` 个字节一个像素：一或两个通道是灰度（另一个是透明度），三或四个通道取前三个
    /// 作 RGB。
    fn push_row(&mut self, row: &[u8], channels: usize) {
        for (cell, cover) in self.line.iter_mut().zip(&self.columns) {
            *cell = [0; 3];
            for &(sx, wx) in cover {
                let pixel = &row[sx as usize * channels..];
                let rgb = if channels < 3 {
                    [pixel[0]; 3]
                } else {
                    [pixel[0], pixel[1], pixel[2]]
                };
                for (sum, channel) in cell.iter_mut().zip(rgb) {
                    *sum += u64::from(channel) * wx;
                }
            }
        }
        // 纵向与 axis_coverage 同一套坐标：源行 y 占 [y·out, (y+1)·out)，输出行 i 占 [i·src, (i+1)·src)
        let (src, out, y) = (
            u64::from(self.height),
            u64::from(self.out_height),
            u64::from(self.y),
        );
        let (lo, hi) = (y * out, (y + 1) * out);
        let width = self.out_width as usize;
        for oy in lo / src..=(hi - 1) / src {
            let wy = hi.min((oy + 1) * src) - lo.max(oy * src);
            let start = oy as usize * width;
            for (sum, cell) in self.sums[start..start + width].iter_mut().zip(&self.line) {
                for (total, part) in sum.iter_mut().zip(cell) {
                    *total += part * wy;
                }
            }
        }
        self.y += 1;
    }

    /// 每格两条轴的权重和分别是源宽、源高，除以两者之积就是平均。
    fn finish(self) -> RgbImage {
        let area = u64::from(self.width) * u64::from(self.height);
        RgbImage::from_fn(self.out_width, self.out_height, |x, y| {
            let sum = self.sums[(y * self.out_width + x) as usize];
            Rgb(sum.map(|total| ((total + area / 2) / area) as u8))
        })
    }
}

/// 放进系统剪贴板的一张截图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardImage {
    /// `CF_DIB` 的内容：40 字节的 BITMAPINFOHEADER 加自下而上逐行的 32 位 BGRA 像素。多数程序只认这一种格式。
    pub dib: Vec<u8>,
    /// 原文件是 PNG 时的原样字节，给认「PNG」剪贴板格式的程序，像素不经转换；JPEG 原文件没有这一份。
    pub png: Option<Vec<u8>>,
}

const DIB_HEADER_BYTES: usize = 40;

/// 读入截图，备好剪贴板要的格式。透明度同缩略图一样丢掉。全程同步且吃 CPU，异步调用方放进 `spawn_blocking`。
pub fn clipboard_image(path: &Path) -> Result<ClipboardImage, CoverImageError> {
    let unreadable = |source| CoverImageError::Unreadable {
        path: path.to_owned(),
        source,
    };
    let bytes = std::fs::read(path).map_err(unreadable)?;
    let mut reader = ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .map_err(unreadable)?;
    let format = reader.format();
    reader.limits(decode_limits());
    let image = reader
        .decode()
        .map_err(|source| CoverImageError::Decode {
            path: path.to_owned(),
            source,
        })?
        .into_rgb8();
    let dib = dib(&image);
    Ok(ClipboardImage {
        dib,
        png: (format == Some(ImageFormat::Png)).then_some(bytes),
    })
}

fn dib(image: &RgbImage) -> Vec<u8> {
    let (width, height) = image.dimensions();
    let pixel_bytes = width as usize * height as usize * 4;
    let mut dib = Vec::with_capacity(DIB_HEADER_BYTES + pixel_bytes);
    dib.extend_from_slice(&(DIB_HEADER_BYTES as u32).to_le_bytes());
    // 边长受解码上限所限，放得进 i32；高为正数表示像素自下而上排
    dib.extend_from_slice(&(width as i32).to_le_bytes());
    dib.extend_from_slice(&(height as i32).to_le_bytes());
    dib.extend_from_slice(&1u16.to_le_bytes());
    dib.extend_from_slice(&32u16.to_le_bytes());
    // BI_RGB，不压缩
    dib.extend_from_slice(&0u32.to_le_bytes());
    dib.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
    // 分辨率与调色板四项都填 0
    dib.extend_from_slice(&[0; 16]);
    for row in image.rows().rev() {
        for pixel in row {
            let [r, g, b] = pixel.0;
            dib.extend_from_slice(&[b, g, r, u8::MAX]);
        }
    }
    dib
}

fn jpeg(bytes: Vec<u8>) -> TexResponse {
    TexResponse::Found {
        content_type: "image/jpeg",
        body: Arc::new(bytes),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::image_rules::testing::png;

    struct Fixture {
        root: tempfile::TempDir,
        service: TextureService,
    }

    impl Fixture {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let service = TextureService::new(
                root.path().join("cache"),
                petalfall_base::http::build_client().unwrap(),
            );
            Self { root, service }
        }

        fn put(&self, name: &str, bytes: &[u8]) -> ScreenshotFile {
            std::fs::write(self.root.path().join(name), bytes).unwrap();
            ScreenshotFile {
                file_name: name.to_owned(),
                size_bytes: bytes.len() as u64,
                modified_at: 1_000,
            }
        }

        async fn register(&self, files: Vec<ScreenshotFile>) -> Vec<RegisteredShot> {
            self.service
                .register_shots(self.root.path(), files)
                .await
                .unwrap()
        }

        fn cached(&self, key: &str) -> PathBuf {
            self.root.path().join(format!("cache/shots/{key}.jpg"))
        }
    }

    fn found(response: TexResponse) -> (&'static str, Arc<Vec<u8>>) {
        match response {
            TexResponse::Found { content_type, body } => (content_type, body),
            other => panic!("应取到图，得到 {other:?}"),
        }
    }

    fn size_of(bytes: &[u8]) -> (u32, u32) {
        let image = image::load_from_memory(bytes).unwrap();
        (image.width(), image.height())
    }

    /// 登记给出尺寸与键；原图原样给，缩略图缩到长边以内、落进缓存，之后原图没了也照样从缓存给。
    #[tokio::test]
    async fn registered_shots_are_served_with_a_cached_thumbnail() {
        let fx = Fixture::new();
        let wide = png(960, 540, |x, _| [(x % 256) as u8, 90, 140, 255]);
        let small = png(64, 32, |_, _| [10, 200, 30, 120]);
        let files = vec![
            fx.put("wide.png", &wide),
            fx.put("small.png", &small),
            fx.put("broken.png", b"not an image"),
        ];
        let shots = fx.register(files).await;
        assert_eq!(
            shots.iter().map(|shot| shot.dimensions).collect::<Vec<_>>(),
            [Some((960, 540)), Some((64, 32)), None]
        );
        assert_eq!(shots[0].path, fx.root.path().join("wide.png"));

        let key = &shots[0].key;
        let (mime, body) = found(fx.service.respond(&format!("/shot/{key}"), None).await);
        assert_eq!((mime, body.as_ref()), ("image/png", &wide));

        let thumb = format!("/shot-thumb/{key}");
        let (mime, body) = found(fx.service.respond(&thumb, None).await);
        assert_eq!((mime, size_of(&body)), ("image/jpeg", (480, 270)));
        assert_eq!(&std::fs::read(fx.cached(key)).unwrap(), body.as_ref());
        std::fs::remove_file(&shots[0].path).unwrap();
        assert_eq!(found(fx.service.respond(&thumb, None).await).1, body);
        assert!(matches!(
            fx.service.respond(&format!("/shot/{key}"), None).await,
            TexResponse::NotFound(_)
        ));

        let (_, body) = found(
            fx.service
                .respond(&format!("/shot-thumb/{}", shots[1].key), None)
                .await,
        );
        assert_eq!(size_of(&body), (64, 32), "本来就小的不放大");
        for path in ["shot", "shot-thumb"] {
            assert!(matches!(
                fx.service
                    .respond(&format!("/{path}/{}", shots[2].key), None)
                    .await,
                TexResponse::Failed(_)
            ));
        }
    }

    /// 宽过 8192 的 PNG 也有缩略图：逐行缩，不受卡面图片的解码上限。左半红、右半蓝，缩成 480 × 10 后两半颜色
    /// 照旧（JPEG 有损，按接近断言）。复制仍按那个上限报错。
    #[tokio::test]
    async fn screenshots_wider_than_the_decode_limit_still_get_a_thumbnail() {
        let fx = Fixture::new();
        let red = [200, 40, 40];
        let blue = [40, 40, 200];
        let huge = png(9600, 200, |x, _| {
            let [r, g, b] = if x < 4800 { red } else { blue };
            [r, g, b, 255]
        });
        let shots = fx.register(vec![fx.put("huge.png", &huge)]).await;
        assert_eq!(shots[0].dimensions, Some((9600, 200)));

        let (mime, body) = found(
            fx.service
                .respond(&format!("/shot-thumb/{}", shots[0].key), None)
                .await,
        );
        assert_eq!(mime, "image/jpeg");
        let thumb = image::load_from_memory(&body).unwrap().to_rgb8();
        assert_eq!(thumb.dimensions(), (480, 10));
        let near = |pixel: &Rgb<u8>, color: [u8; 3]| {
            pixel.0.iter().zip(color).all(|(&a, b)| a.abs_diff(b) <= 8)
        };
        for (x, color) in [(10, red), (200, red), (280, blue), (470, blue)] {
            let pixel = thumb.get_pixel(x, 5);
            assert!(near(pixel, color), "({x}, 5) {pixel:?}");
        }

        let err = clipboard_image(&shots[0].path).unwrap_err();
        assert!(
            matches!(
                &err,
                CoverImageError::Decode {
                    source: image::ImageError::Limits(_),
                    ..
                }
            ),
            "{err:?}"
        );
    }

    fn near(pixel: &Rgb<u8>, color: [u8; 3], tolerance: u8) -> bool {
        pixel
            .0
            .iter()
            .zip(color)
            .all(|(&a, b)| a.abs_diff(b) <= tolerance)
    }

    /// JPEG 解码时就按比例缩小，宽过 8192 的也有缩略图：左半红、右半蓝，缩成 480 × 10 后两半颜色照旧（JPEG 有损，
    /// 按接近断言）。
    #[tokio::test]
    async fn jpeg_screenshots_wider_than_the_decode_limit_still_get_a_thumbnail() {
        let fx = Fixture::new();
        let red = [200, 40, 40];
        let blue = [40, 40, 200];
        let pixels: Vec<u8> = (0..200)
            .flat_map(|_| (0..9600).flat_map(move |x| if x < 4800 { red } else { blue }))
            .collect();
        let mut huge = Vec::new();
        JpegEncoder::new(&mut huge)
            .write_image(&pixels, 9600, 200, ExtendedColorType::Rgb8)
            .unwrap();
        let shots = fx.register(vec![fx.put("huge.jpg", &huge)]).await;
        assert_eq!(shots[0].dimensions, Some((9600, 200)));

        let (mime, body) = found(
            fx.service
                .respond(&format!("/shot-thumb/{}", shots[0].key), None)
                .await,
        );
        assert_eq!(mime, "image/jpeg");
        let thumb = image::load_from_memory(&body).unwrap().to_rgb8();
        assert_eq!(thumb.dimensions(), (480, 10));
        for (x, color) in [(10, red), (200, red), (280, blue), (470, blue)] {
            let pixel = thumb.get_pixel(x, 5);
            assert!(near(pixel, color, 10), "({x}, 5) {pixel:?}");
        }
    }

    /// 缺结尾标记、或只剩前七成的 JPEG 照样有缩略图：jpeg-decoder 读到文件末尾就报错，退回整幅解码，缺的部分由
    /// image 的解码器补上。留下的上部颜色照旧。
    #[tokio::test]
    async fn truncated_jpeg_screenshots_still_get_a_thumbnail() {
        let fx = Fixture::new();
        let red = [200, 40, 40];
        let pixels: Vec<u8> = (0..1920 * 1080).flat_map(|_| red).collect();
        let mut whole = Vec::new();
        JpegEncoder::new(&mut whole)
            .write_image(&pixels, 1920, 1080, ExtendedColorType::Rgb8)
            .unwrap();
        assert!(whole.ends_with(&[0xFF, 0xD9]));
        let shots = fx
            .register(vec![
                fx.put("no-end.jpg", &whole[..whole.len() - 2]),
                fx.put("cut.jpg", &whole[..whole.len() * 7 / 10]),
            ])
            .await;

        for shot in &shots {
            let (_, body) = found(
                fx.service
                    .respond(&format!("/shot-thumb/{}", shot.key), None)
                    .await,
            );
            let thumb = image::load_from_memory(&body).unwrap().to_rgb8();
            assert_eq!(thumb.dimensions(), (480, 270), "{}", shot.file.file_name);
            let pixel = thumb.get_pixel(240, 20);
            assert!(near(pixel, red, 10), "{}：{pixel:?}", shot.file.file_name);
        }
    }

    /// 解码内存按缩小后的尺寸估：65535 见方的基线 JPEG 缩到 1/8 仍有 8192 见方，超过上限，60000 × 40000 的放行；
    /// 渐进式另按原尺寸存系数，10240 × 5760 的超过上限。
    #[test]
    fn jpeg_decode_memory_follows_the_scaled_size() {
        let limit = decode_limits().max_alloc.unwrap();
        assert!(jpeg_decode_bytes((65535, 65535), (8192, 8192), 3, false) > limit);
        assert!(jpeg_decode_bytes((60000, 40000), (7500, 5000), 3, false) <= limit);
        assert!(jpeg_decode_bytes((10240, 5760), (1280, 720), 3, false) <= limit);
        assert!(jpeg_decode_bytes((10240, 5760), (1280, 720), 3, true) > limit);
    }

    /// 8 × 8 的单色四通道 JPEG：每个分量一块，只有直流分量。量化表全是 1，直流系数就是 8 ×（存放值 − 128）；
    /// 直流的哈夫曼表把类别 0 到 11 依次编成 4 位，交流的只有一个 1 位的块结束码。`transform` 写进 Adobe 段：
    /// 0 是 CMYK，2 是 YCCK。image 的编码器写不出四通道的 JPEG。
    fn four_channel_jpeg(stored: [u8; 4], transform: u8) -> Vec<u8> {
        fn segment(bytes: &mut Vec<u8>, marker: u8, body: &[u8]) {
            bytes.extend([0xFF, marker]);
            bytes.extend((body.len() as u16 + 2).to_be_bytes());
            bytes.extend(body);
        }
        let mut bytes = vec![0xFF, 0xD8];
        segment(
            &mut bytes,
            0xEE,
            &[b"Adobe".as_slice(), &[0, 100, 0, 0, 0, 0, transform]].concat(),
        );
        segment(&mut bytes, 0xDB, &[[0].as_slice(), &[1; 64]].concat());
        let mut frame = vec![8, 0, 8, 0, 8, 4];
        let mut scan = vec![4];
        for id in 1..=4 {
            frame.extend([id, 0x11, 0]);
            scan.extend([id, 0]);
        }
        scan.extend([0, 63, 0]);
        segment(&mut bytes, 0xC0, &frame);
        let mut tables = vec![0x00, 0, 0, 0, 12];
        tables.extend([0; 12]);
        tables.extend(0..12);
        tables.extend([0x10, 1]);
        tables.extend([0; 15]);
        tables.push(0x00);
        segment(&mut bytes, 0xC4, &tables);
        segment(&mut bytes, 0xDA, &scan);

        let mut bits = Vec::new();
        let mut put =
            |value: i32, len: u32| bits.extend((0..len).rev().map(|i| value >> i & 1 == 1));
        for sample in stored {
            let dc = 8 * (i32::from(sample) - 128);
            let category = 32 - dc.unsigned_abs().leading_zeros();
            put(category as i32, 4);
            put(if dc < 0 { dc + (1 << category) - 1 } else { dc }, category);
            put(0, 1);
        }
        bits.resize(bits.len().div_ceil(8) * 8, true);
        for byte in bits
            .chunks(8)
            .map(|bits| bits.iter().fold(0u8, |acc, &bit| acc << 1 | u8::from(bit)))
        {
            bytes.push(byte);
            if byte == 0xFF {
                bytes.push(0);
            }
        }
        bytes.extend([0xFF, 0xD9]);
        bytes
    }

    /// CMYK 与 YCCK 的 JPEG 换成 RGB 与 image 的解码器一致。Adobe 的约定是取反存放：CMYK 存 (55, 215, 105, 205)
    /// 约是 (44, 173, 84)；YCCK 存 (150, 100, 170, 205)，前三个先换成 RGB (209, 130, 100)，取反后同样乘黑版，
    /// 约是 (37, 100, 125)。本来就小的不放大。
    #[tokio::test]
    async fn cmyk_jpeg_thumbnails_match_the_image_decoder() {
        let fx = Fixture::new();
        for (name, stored, transform, rgb) in [
            ("cmyk.jpg", [55, 215, 105, 205], 0, [44, 173, 84]),
            ("ycck.jpg", [150, 100, 170, 205], 2, [37, 100, 125]),
        ] {
            let bytes = four_channel_jpeg(stored, transform);
            let shots = fx.register(vec![fx.put(name, &bytes)]).await;
            let (_, body) = found(
                fx.service
                    .respond(&format!("/shot-thumb/{}", shots[0].key), None)
                    .await,
            );
            let thumb = image::load_from_memory(&body).unwrap().to_rgb8();
            assert_eq!(thumb.dimensions(), (8, 8), "{name}");
            let pixel = thumb.get_pixel(4, 4);
            let reference = image::load_from_memory(&bytes).unwrap().to_rgb8();
            let expected = reference.get_pixel(4, 4);
            assert!(
                near(pixel, expected.0, 3),
                "{name}：{pixel:?}，image 解出 {expected:?}"
            );
            assert!(near(pixel, rgb, 4), "{name}：{pixel:?}");
        }
    }

    /// 720 × 3 缩成 480 × 2：每格横竖各盖住一个整像素加半个，按面积 1 : 0.5 计权。灰度值是列、行两部分相加，
    /// 列按 0、30、60 循环，行是 0、90、180：左上格 (0 + 15) / 1.5 + (0 + 45) / 1.5 = 40，余下几格同理。
    /// 灰度带透明度与 RGBA 两种排法结果相同，透明度不看。
    #[test]
    fn area_shrink_weights_partially_covered_rows_and_columns() {
        let value = |x: usize, y: usize| (x % 3 * 30 + y * 90) as u8;
        for channels in [2, 4] {
            let mut shrink = AreaShrink::new(720, 3);
            for y in 0..3 {
                let row: Vec<u8> = (0..720)
                    .flat_map(|x| {
                        let v = value(x, y);
                        // 透明度故意乱填
                        let alpha = (x * 7 % 256) as u8;
                        if channels == 2 {
                            vec![v, alpha]
                        } else {
                            vec![v, v, v, alpha]
                        }
                    })
                    .collect();
                shrink.push_row(&row, channels);
            }
            let small = shrink.finish();
            assert_eq!(small.dimensions(), (480, 2));
            for (x, y, expected) in [
                (0, 0, 40),
                (1, 0, 80),
                (0, 1, 160),
                (1, 1, 200),
                (478, 1, 160),
            ] {
                assert_eq!(
                    small.get_pixel(x, y),
                    &Rgb([expected; 3]),
                    "{channels} 通道 ({x}, {y})"
                );
            }
        }
    }

    /// 剪贴板的 DIB 头写明宽高与 32 位，像素自下而上、按 BGRA 排，透明度一律不透明；PNG 原文件另给原样字节。
    #[test]
    fn clipboard_image_is_a_bottom_up_dib_plus_the_original_png() {
        let tmp = tempfile::tempdir().unwrap();
        // 左上红、右上绿、左下蓝、右下半透明白
        let colors = [
            [[255, 0, 0, 255], [0, 255, 0, 255]],
            [[0, 0, 255, 255], [255, 255, 255, 40]],
        ];
        let bytes = png(2, 2, |x, y| colors[y as usize][x as usize]);
        let path = tmp.path().join("a.png");
        std::fs::write(&path, &bytes).unwrap();

        let image = clipboard_image(&path).unwrap();
        assert_eq!(image.png.as_deref(), Some(bytes.as_slice()));
        let header = &image.dib[..DIB_HEADER_BYTES];
        let field = |at: usize| u32::from_le_bytes(header[at..at + 4].try_into().unwrap());
        assert_eq!((field(0), field(4), field(8)), (40, 2, 2));
        assert_eq!(u16::from_le_bytes([header[14], header[15]]), 32);
        assert_eq!((field(16), field(20)), (0, 16));
        assert_eq!(
            &image.dib[DIB_HEADER_BYTES..],
            [
                [255, 0, 0, 255],
                [255, 255, 255, 255],
                [0, 0, 255, 255],
                [0, 255, 0, 255]
            ]
            .concat()
        );

        let mut jpeg_bytes = Vec::new();
        JpegEncoder::new(&mut jpeg_bytes)
            .write_image(&[10; 12], 2, 2, ExtendedColorType::Rgb8)
            .unwrap();
        let jpeg_path = tmp.path().join("b.jpg");
        std::fs::write(&jpeg_path, jpeg_bytes).unwrap();
        let image = clipboard_image(&jpeg_path).unwrap();
        assert_eq!(image.png, None);
        assert_eq!(image.dib.len(), DIB_HEADER_BYTES + 16);

        assert!(matches!(
            clipboard_image(&tmp.path().join("gone.png")),
            Err(CoverImageError::Unreadable { .. })
        ));
        std::fs::write(tmp.path().join("bad.png"), b"not an image").unwrap();
        assert!(matches!(
            clipboard_image(&tmp.path().join("bad.png")),
            Err(CoverImageError::Decode { .. })
        ));
    }

    /// 只认登记过的键；同一个文件名换了内容或时刻就是另一个键。
    #[tokio::test]
    async fn keys_follow_the_file_and_unknown_keys_are_refused() {
        let fx = Fixture::new();
        let first = fx.put("a.png", &png(8, 8, |_, _| [1, 2, 3, 255]));
        let rewritten = ScreenshotFile {
            modified_at: 2_000,
            ..first.clone()
        };
        let shots = fx.register(vec![first.clone(), rewritten]).await;
        assert_ne!(shots[0].key, shots[1].key);
        assert_eq!(fx.register(vec![first]).await, shots[..1]);

        let unknown = "0".repeat(40);
        for path in ["shot", "shot-thumb"] {
            assert!(matches!(
                fx.service
                    .respond(&format!("/{path}/{unknown}"), None)
                    .await,
                TexResponse::NotFound(_)
            ));
            assert!(matches!(
                fx.service.respond(&format!("/{path}/../a.png"), None).await,
                TexResponse::BadRequest(_)
            ));
        }
    }
}
