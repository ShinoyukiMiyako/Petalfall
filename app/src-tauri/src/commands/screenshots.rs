//! 实例截图：列出、在资源管理器里定位、复制到剪贴板、设为卡面背景、移至回收站。
//!
//! 前端只传实例 id 与截图文件名，路径一律在这里按实例的工作目录解析；图片字节经材质协议按列出时登记的键取
//! （`/shot/<键>` 与 `/shot-thumb/<键>`，见 petalfall-core 的 `art::shots`）。

use std::path::PathBuf;

use petalfall_core::{
    is_screenshot_file_name, CoreError, Petalfall, RecycleBin, RegisteredShot, TextureService,
};
use serde::Serialize;
use serde_json::json;
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::commands::error::code;
use crate::commands::instances::{
    import_cover_image_with, instance_error, invalid_field, InstanceActivity, InstanceLocks,
    InstanceSettingsDto,
};
use crate::commands::CommandError;
use crate::facade::Facade;

/// 一张截图。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScreenshotDto {
    pub file_name: String,
    pub size_bytes: u64,
    /// 截图时刻：文件的修改时刻（Unix 毫秒）。
    pub taken_at: u64,
    /// 材质协议 `/shot/` 与 `/shot-thumb/` 路径用的键。
    pub key: String,
    /// 宽与高；文件头读不懂（坏文件，或游戏还没写完）时都为 null。
    pub width: Option<u32>,
    pub height: Option<u32>,
}

impl From<RegisteredShot> for ScreenshotDto {
    fn from(shot: RegisteredShot) -> Self {
        Self {
            file_name: shot.file.file_name,
            size_bytes: shot.file.size_bytes,
            taken_at: shot.file.modified_at,
            key: shot.key,
            width: shot.dimensions.map(|(width, _)| width),
            height: shot.dimensions.map(|(_, height)| height),
        }
    }
}

/// 实例的截图，新的在前；还没截过图时为空。每张都登记给材质协议，之后按 `key` 取原图与缩略图。
#[tauri::command]
pub async fn list_screenshots(
    id: String,
    facade: State<'_, Facade>,
    textures: State<'_, TextureService>,
) -> Result<Vec<ScreenshotDto>, CommandError> {
    list_screenshots_with(&facade, &textures, &id).await
}

pub(crate) async fn list_screenshots_with(
    facade: &Facade,
    textures: &TextureService,
    id: &str,
) -> Result<Vec<ScreenshotDto>, CommandError> {
    let petalfall = facade.snapshot().await;
    let shots = petalfall
        .instance_screenshots(id)
        .await
        .map_err(instance_error)?;
    let registered = textures.register_shots(&shots.dir, shots.files).await?;
    Ok(registered.into_iter().map(ScreenshotDto::from).collect())
}

/// 在资源管理器里定位并选中一张截图。截图已不在报 `invalid_argument`（detail.reason 为 `screenshot_missing`），
/// 系统打不开报 `open_failed`。
#[tauri::command]
pub async fn reveal_screenshot(
    app: AppHandle,
    id: String,
    file_name: String,
    facade: State<'_, Facade>,
) -> Result<(), CommandError> {
    let path = screenshot_path(&facade.snapshot().await, &id, &file_name).await?;
    tracing::info!(path = %path.display(), "在文件管理器里定位截图");
    app.opener().reveal_item_in_dir(&path).map_err(|err| {
        tracing::warn!(path = %path.display(), error = %err, "在文件管理器里定位截图失败");
        CommandError::new(code::OPEN_FAILED, format!("打开所在文件夹失败：{err}"))
            .with_detail(json!({ "path": path.display().to_string() }))
    })
}

/// 把一张截图复制到系统剪贴板，换掉剪贴板里原有的内容。截图已不在、读不了或解不开报 `invalid_argument`，
/// 剪贴板被其他程序占着、写不进去报 `clipboard_failed`。
#[tauri::command]
pub async fn copy_screenshot(
    id: String,
    file_name: String,
    facade: State<'_, Facade>,
    webview_window: tauri::WebviewWindow,
) -> Result<(), CommandError> {
    let path = screenshot_path(&facade.snapshot().await, &id, &file_name).await?;
    let image = tokio::task::spawn_blocking(move || petalfall_core::clipboard_image(&path))
        .await
        .map_err(CoreError::from)?
        .map_err(CoreError::from)?;
    put_on_clipboard(&webview_window, image).await
}

#[cfg(windows)]
async fn put_on_clipboard(
    window: &tauri::WebviewWindow,
    image: petalfall_core::ClipboardImage,
) -> Result<(), CommandError> {
    let hwnd = window
        .hwnd()
        .map_err(|err| CommandError::new(code::INTERNAL, format!("取不到主窗口的句柄：{err}")))?;
    // 句柄是裸指针、不能跨线程传，按数值带进阻塞线程
    let owner = hwnd.0 as isize;
    tokio::task::spawn_blocking(move || {
        crate::clipboard::put_image(windows::Win32::Foundation::HWND(owner as _), &image)
    })
    .await
    .map_err(CoreError::from)?
    .map_err(|message| {
        tracing::warn!(%message, "复制截图失败");
        CommandError::new(code::CLIPBOARD_FAILED, message)
    })
}

#[cfg(not(windows))]
async fn put_on_clipboard(
    _window: &tauri::WebviewWindow,
    _image: petalfall_core::ClipboardImage,
) -> Result<(), CommandError> {
    Err(CoreError::PlatformUnsupported.into())
}

/// 把一张截图导入成实例的卡面背景，同时把背景设为图片，返回写下的设置。做法与规则同 `import_cover_image`
/// 的背景位，另外截图已不在时报 `invalid_argument`（detail.reason 为 `screenshot_missing`）。
#[tauri::command]
pub async fn set_screenshot_as_cover(
    id: String,
    file_name: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<InstanceSettingsDto, CommandError> {
    set_screenshot_as_cover_with(&facade, &locks, &id, &file_name).await
}

pub(crate) async fn set_screenshot_as_cover_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    file_name: &str,
) -> Result<InstanceSettingsDto, CommandError> {
    let path = screenshot_path(&facade.snapshot().await, id, file_name).await?;
    let path = path.to_str().ok_or_else(|| {
        CommandError::invalid_argument(format!("截图路径含无法表示的字符：{}", path.display()))
    })?;
    import_cover_image_with(facade, locks, id, "background", path).await
}

/// 把截图移至回收站，返回实际移走的张数：已经不在的跳过，不报错。文件名有一个不合规就什么都不做，报
/// `invalid_argument`。以「改动」占住实例：游戏运行中照常能删，改名、删除、移动实例进行中报 `instance_busy`。
#[tauri::command]
pub async fn trash_screenshots(
    id: String,
    file_names: Vec<String>,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<usize, CommandError> {
    trash_screenshots_with(&facade, &locks, &id, &file_names, RecycleBin).await
}

pub(crate) async fn trash_screenshots_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    file_names: &[String],
    disposer: impl petalfall_core::Disposer + 'static,
) -> Result<usize, CommandError> {
    for name in file_names {
        check_file_name(name)?;
    }
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    petalfall
        .trash_screenshots(id, file_names, disposer)
        .await
        .map_err(instance_error)
}

/// 实例截图目录里一张还在的截图。
async fn screenshot_path(
    petalfall: &Petalfall,
    id: &str,
    file_name: &str,
) -> Result<PathBuf, CommandError> {
    check_file_name(file_name)?;
    let path = petalfall
        .screenshots_dir(id)
        .await
        .map_err(instance_error)?
        .join(file_name);
    match tokio::fs::metadata(&path).await {
        Ok(meta) if meta.is_file() => Ok(path),
        Ok(_) => Err(missing(file_name)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Err(missing(file_name)),
        Err(source) => Err(CoreError::from(petalfall_core::BaseError::Io { path, source }).into()),
    }
}

/// 文件名来自列表，不合规只会是调用方拼错了，挡住拼到截图目录外面的写法。
fn check_file_name(name: &str) -> Result<(), CommandError> {
    if is_screenshot_file_name(name) {
        Ok(())
    } else {
        Err(invalid_field(
            "file_name",
            "unsafe",
            format!("截图文件名不合法：{name:?}"),
        ))
    }
}

/// 列表是早先读的，截图可能已在资源管理器里被删掉或改名。
fn missing(file_name: &str) -> CommandError {
    CommandError::invalid_argument(format!("截图 {file_name} 已不存在，可能已移动或删除"))
        .with_detail(json!({
            "field": "file_name",
            "reason": "screenshot_missing",
            "file_name": file_name,
        }))
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use image::ImageEncoder;
    use petalfall_core::{CoverBackground, DownloadSourcePolicy, InstanceError, PetalfallConfig};

    use super::*;
    use crate::commands::instances::test_textures;

    struct Env {
        dir: tempfile::TempDir,
        facade: Arc<Facade>,
    }

    impl Env {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let config = PetalfallConfig {
                game_directory: Some(dir.path().join(".minecraft")),
                download_source: DownloadSourcePolicy::OfficialFirst,
                version_list_source: DownloadSourcePolicy::OfficialFirst,
                ..PetalfallConfig::default()
            };
            let petalfall = Petalfall::open(
                config,
                dir.path().to_path_buf(),
                dir.path().join("config.json"),
            )
            .unwrap();
            Self {
                facade: Arc::new(Facade::new(petalfall)),
                dir,
            }
        }

        /// 不隔离的原版实例：截图在游戏目录的 screenshots 里。
        fn vanilla(&self, id: &str) -> PathBuf {
            let dir = self.dir.path().join(".minecraft/versions").join(id);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join(format!("{id}.json")),
                format!(r#"{{"id":"{id}","type":"release","mainClass":"M"}}"#),
            )
            .unwrap();
            let shots = self.dir.path().join(".minecraft/screenshots");
            std::fs::create_dir_all(&shots).unwrap();
            shots
        }
    }

    /// 测试里不往开发者的回收站放东西：直接删掉。
    struct Remove;

    impl petalfall_core::Disposer for Remove {
        fn dispose(&self, path: &Path) -> Result<(), InstanceError> {
            std::fs::remove_file(path).map_err(|source| InstanceError::Io {
                path: path.to_path_buf(),
                source,
            })
        }
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        image::codecs::png::PngEncoder::new(&mut bytes)
            .write_image(
                image::RgbImage::from_pixel(width, height, image::Rgb([90, 140, 200])).as_raw(),
                width,
                height,
                image::ExtendedColorType::Rgb8,
            )
            .unwrap();
        bytes
    }

    fn reason(err: &CommandError) -> Option<&str> {
        err.detail.as_ref()?.get("reason")?.as_str()
    }

    /// 列表给出文件名、大小、时刻、取图键与尺寸，新的在前；不是截图的文件不列。
    #[tokio::test]
    async fn lists_registered_screenshots_with_dimensions() {
        let env = Env::new();
        let shots = env.vanilla("1.21.1");
        std::fs::write(shots.join("2026-12-01_10.00.00.png"), png(32, 18)).unwrap();
        std::fs::write(shots.join("notes.txt"), b"x").unwrap();
        let textures = test_textures();

        let listed = list_screenshots_with(&env.facade, &textures, "1.21.1")
            .await
            .unwrap();
        assert_eq!(listed.len(), 1);
        let shot = &listed[0];
        assert_eq!(shot.file_name, "2026-12-01_10.00.00.png");
        assert_eq!(shot.size_bytes, png(32, 18).len() as u64);
        assert_eq!((shot.width, shot.height), (Some(32), Some(18)));
        assert_eq!(shot.key.len(), 40);
        assert!(matches!(
            textures.respond(&format!("/shot/{}", shot.key), None).await,
            petalfall_core::TexResponse::Found {
                content_type: "image/png",
                ..
            }
        ));
    }

    /// 移至回收站只动截图目录里的这几张，不在的跳过；文件名不合规时一张都不动。
    #[tokio::test]
    async fn trash_moves_named_shots_and_refuses_unsafe_names() {
        let env = Env::new();
        let shots = env.vanilla("1.21.1");
        for name in ["a.png", "b.png"] {
            std::fs::write(shots.join(name), b"x").unwrap();
        }
        std::fs::write(env.dir.path().join(".minecraft/options.png"), b"x").unwrap();
        let locks = InstanceLocks::default();

        let names = |list: &[&str]| list.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let err = trash_screenshots_with(
            &env.facade,
            &locks,
            "1.21.1",
            &names(&["a.png", "../options.png"]),
            Remove,
        )
        .await
        .unwrap_err();
        assert_eq!(
            (err.code, reason(&err)),
            (code::INVALID_ARGUMENT, Some("unsafe"))
        );
        assert!(shots.join("a.png").exists(), "有一个名字不合规就一张都不动");

        let moved = trash_screenshots_with(
            &env.facade,
            &locks,
            "1.21.1",
            &names(&["a.png", "gone.png"]),
            Remove,
        )
        .await
        .unwrap();
        assert_eq!(moved, 1);
        assert!(!shots.join("a.png").exists());
        assert!(shots.join("b.png").exists());
        assert!(env.dir.path().join(".minecraft/options.png").exists());
    }

    /// 设为卡面背景走卡面图片的导入：设置里背景改为图片并引用新写下的文件；截图已不在时报 screenshot_missing。
    #[tokio::test]
    async fn sets_a_screenshot_as_the_card_background() {
        let env = Env::new();
        let shots = env.vanilla("1.21.1");
        std::fs::write(shots.join("a.png"), png(64, 36)).unwrap();
        let locks = InstanceLocks::default();

        let saved = set_screenshot_as_cover_with(&env.facade, &locks, "1.21.1", "a.png")
            .await
            .unwrap();
        assert_eq!(saved.background, CoverBackground::Image);
        let file = saved.background_image.expect("背景图片写进了设置");
        let version_dir = env.dir.path().join(".minecraft/versions/1.21.1");
        assert!(petalfall_core::cover_image_dir(&version_dir)
            .join(&file)
            .is_file());

        let err = set_screenshot_as_cover_with(&env.facade, &locks, "1.21.1", "gone.png")
            .await
            .unwrap_err();
        assert_eq!(
            (err.code, reason(&err)),
            (code::INVALID_ARGUMENT, Some("screenshot_missing"))
        );
    }
}
