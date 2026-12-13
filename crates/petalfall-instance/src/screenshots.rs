//! 实例工作目录 `screenshots/` 里的截图：列出文件，不解码图片。
//!
//! 只看这一层的普通文件：游戏按 F2 写的截图都平铺在这里，子文件夹是 Mod 自己的产物。

use std::path::Path;
use std::time::UNIX_EPOCH;

use crate::content::{blocking, read_dir_entries};
use crate::error::{Error, Result};
use crate::naming::is_safe_instance_id;

/// 截图所在的子目录名。
pub const SCREENSHOTS_DIR: &str = "screenshots";

/// 原版只写 PNG；JPEG 留给改了截图格式的 Mod。
const EXTENSIONS: [&str; 3] = ["png", "jpg", "jpeg"];

/// 一张截图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenshotFile {
    pub file_name: String,
    pub size_bytes: u64,
    /// 文件的修改时刻（Unix 毫秒）。游戏写完截图就不再动它，等于截图的时刻。
    pub modified_at: u64,
}

/// 列出 `working_dir/screenshots` 下的截图，新的在前；同一时刻的按文件名倒序。目录不存在返回空。
pub async fn list_screenshots(working_dir: &Path) -> Result<Vec<ScreenshotFile>> {
    let dir = working_dir.join(SCREENSHOTS_DIR);
    let scanned = dir.clone();
    blocking(&dir, move || screenshots_in(&scanned)).await
}

/// 能不能当作截图的文件名：单个普通路径段，扩展名是图片。列表只收这样的文件，删除与定位按同一条核对前端给的名字，
/// 挡住拼到目录外面的写法。
pub fn is_screenshot_file_name(name: &str) -> bool {
    is_safe_instance_id(name)
        && name.rsplit_once('.').is_some_and(|(_, extension)| {
            EXTENSIONS
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

fn screenshots_in(dir: &Path) -> Result<Vec<ScreenshotFile>> {
    let Some(entries) = read_dir_entries(dir)? else {
        return Ok(Vec::new());
    };
    let mut shots = Vec::new();
    for entry in entries {
        let file_name = entry.file_name();
        let Some(file_name) = file_name
            .to_str()
            .filter(|name| is_screenshot_file_name(name))
        else {
            continue;
        };
        // 大小与时刻取列目录时已经拿到的信息，不逐个打开文件：截图可以有几千张
        let meta = match entry.metadata() {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(source) => {
                return Err(Error::Io {
                    path: entry.path(),
                    source,
                });
            }
        };
        if !meta.is_file() {
            continue;
        }
        let modified = meta.modified().map_err(|source| Error::Io {
            path: entry.path(),
            source,
        })?;
        shots.push(ScreenshotFile {
            file_name: file_name.to_owned(),
            size_bytes: meta.len(),
            // 早于 1970 年的时刻只会是坏掉的文件时间，排到最后
            modified_at: modified
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_millis() as u64),
        });
    }
    shots.sort_by(|a, b| {
        b.modified_at
            .cmp(&a.modified_at)
            .then_with(|| b.file_name.cmp(&a.file_name))
    });
    Ok(shots)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    fn write(dir: &Path, name: &str, bytes: &[u8], at: SystemTime) {
        std::fs::write(dir.join(name), bytes).unwrap();
        std::fs::File::options()
            .write(true)
            .open(dir.join(name))
            .unwrap()
            .set_modified(at)
            .unwrap();
    }

    #[tokio::test]
    async fn lists_image_files_newest_first() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(
            list_screenshots(tmp.path()).await.unwrap(),
            [],
            "还没截过图，目录不存在"
        );

        let dir = tmp.path().join(SCREENSHOTS_DIR);
        std::fs::create_dir_all(dir.join("2026-12-14.png")).unwrap();
        let base = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        write(&dir, "2026-12-01_10.00.00.png", b"old", base);
        let later = base + Duration::from_millis(60_500);
        write(&dir, "2026-12-01_10.01.00.png", b"first", later);
        write(&dir, "2026-12-01_10.01.00_1.png", b"second", later);
        write(&dir, "Mod.JPEG", b"j", base + Duration::from_secs(1));
        write(&dir, "notes.txt", b"x", later);
        write(&dir, ".hidden.png", b"x", later);

        let shot = |file_name: &str, size_bytes, modified_at| ScreenshotFile {
            file_name: file_name.to_owned(),
            size_bytes,
            modified_at,
        };
        assert_eq!(
            list_screenshots(tmp.path()).await.unwrap(),
            [
                shot("2026-12-01_10.01.00_1.png", 6, 1_800_000_060_500),
                shot("2026-12-01_10.01.00.png", 5, 1_800_000_060_500),
                shot("Mod.JPEG", 1, 1_800_000_001_000),
                shot("2026-12-01_10.00.00.png", 3, 1_800_000_000_000),
            ]
        );
    }

    #[test]
    fn file_names_must_be_plain_image_names() {
        for name in ["2026-12-01_10.00.00.png", "a.JPG", "截图 1.jpeg"] {
            assert!(is_screenshot_file_name(name), "{name}");
        }
        for name in [
            "",
            "png",
            "options.txt",
            "../options.png",
            "a/b.png",
            "a\\b.png",
            "C:a.png",
            ".png",
            "a.png.",
        ] {
            assert!(!is_screenshot_file_name(name), "{name}");
        }
    }
}
