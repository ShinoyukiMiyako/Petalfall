//! 桌面快捷方式：给实例、存档、服务器在桌面建一个快捷方式，双击由落樱直接启动；前端来取从快捷方式来的启动请求。
//! 快捷方式的参数怎么写、落樱已经开着时怎么交过去，见 [`crate::external_launch`]。

use std::path::{Path, PathBuf};

use petalfall_core::{is_safe_instance_id, CoreError};
use serde_json::json;
use tauri::{AppHandle, Manager, State};

use crate::commands::error::code;
use crate::commands::instances::{instance_error, invalid_field};
use crate::commands::launch::QuickPlayArg;
use crate::commands::CommandError;
use crate::external_launch::{self, ExternalLaunch, ExternalLaunches};
use crate::facade::Facade;

/// 文件名最多留这么多个字符（不含重名时加的序号与 `.lnk`）：桌面路径本身就占几十个字符，整条路径要落在 260 以内，
/// 不认长路径的程序才打得开它。
const NAME_MAX_CHARS: usize = 80;

/// 在桌面建一个启动 `version_id`（`quick_play` 不为空时直接进存档或服务器）的快捷方式，交回它的完整路径。
/// `name` 是界面给的显示名，做文件名用：文件名里不能有的字符换成下划线，同名文件已在时加「 (2)」这样的序号，
/// 不覆盖桌面上已有的文件。实例、存档要在当前游戏目录里，快捷方式记下的就是这个游戏目录。
#[tauri::command]
pub async fn create_desktop_shortcut(
    app: AppHandle,
    version_id: String,
    quick_play: Option<QuickPlayArg>,
    name: String,
    facade: State<'_, Facade>,
) -> Result<String, CommandError> {
    let stem =
        file_stem(&name).ok_or_else(|| invalid_field("name", "empty", "快捷方式名称为空"))?;
    let game_dir = shortcut_game_dir(&facade, &version_id, quick_play.as_ref()).await?;
    let desktop = app.path().desktop_dir().map_err(|err| {
        CommandError::new(code::IO, "未找到桌面文件夹")
            .with_detail(json!({ "causes": [err.to_string()] }))
    })?;
    // 安装版更新时原地替换这个文件，路径不变，建好的快捷方式一直有效
    let exe = std::env::current_exe().map_err(|err| {
        CommandError::new(code::IO, "无法确定落樱程序的位置")
            .with_detail(json!({ "causes": [err.to_string()] }))
    })?;
    let arguments = external_launch::command_line(&version_id, &game_dir, quick_play.as_ref());
    let path = tauri::async_runtime::spawn_blocking(move || {
        write_shortcut(&desktop, &stem, &exe, &arguments)
    })
    .await
    .map_err(|err| CommandError::internal(format!("创建快捷方式的线程异常结束：{err}")))??;
    tracing::info!(path = %path.display(), instance = version_id, "已在桌面创建快捷方式");
    Ok(path.display().to_string())
}

/// 取走等着办的启动请求（从桌面快捷方式来的）。前端在使用须知与首次启动向导走完之后取一次，之后每收到
/// [`external_launch::EXTERNAL_LAUNCH_EVENT`] 再取。
#[tauri::command]
pub async fn take_external_launches(
    launches: State<'_, ExternalLaunches>,
) -> Result<Vec<ExternalLaunch>, CommandError> {
    Ok(launches.take())
}

/// 核对实例（与要进的存档）在当前游戏目录里，交回这个游戏目录。实例不在照实例领域报错，存档不在报 `world_not_found`。
async fn shortcut_game_dir(
    facade: &Facade,
    version_id: &str,
    quick_play: Option<&QuickPlayArg>,
) -> Result<PathBuf, CommandError> {
    let petalfall = facade.snapshot().await;
    petalfall
        .existing_instance_dir(version_id)
        .await
        .map_err(instance_error)?;
    match quick_play {
        Some(QuickPlayArg::Singleplayer { world_dir_name }) => {
            if !is_safe_instance_id(world_dir_name) {
                return Err(invalid_field(
                    "world_dir_name",
                    "unsafe",
                    format!("存档文件夹名不合法：{world_dir_name:?}"),
                ));
            }
            let resolved = petalfall
                .resolve_working_dir(version_id)
                .await
                .map_err(instance_error)?;
            if !resolved
                .working_dir
                .join("saves")
                .join(world_dir_name)
                .is_dir()
            {
                return Err(CoreError::WorldNotFound {
                    version_id: version_id.to_owned(),
                    world: world_dir_name.clone(),
                }
                .into());
            }
        }
        Some(QuickPlayArg::Multiplayer { address }) if address.trim().is_empty() => {
            return Err(invalid_field("address", "empty", "服务器地址为空"));
        }
        Some(QuickPlayArg::Multiplayer { .. }) | None => {}
    }
    Ok(petalfall.game_dir().to_path_buf())
}

/// 显示名换成文件名：文件名里不能有的字符换成下划线，去掉首尾空白与结尾的点，过长的截短；什么都不剩为 `None`。
fn file_stem(name: &str) -> Option<String> {
    let replaced: String = name
        .chars()
        .map(|ch| {
            if ch.is_control() || r#"<>:"/\|?*"#.contains(ch) {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let shortened: String = replaced.trim().chars().take(NAME_MAX_CHARS).collect();
    let stem = shortened.trim_end_matches(['.', ' ']);
    (!stem.is_empty()).then(|| stem.to_owned())
}

/// 桌面上还没有的文件名：`名称.lnk`，有了就依次试 `名称 (2).lnk`、`名称 (3).lnk`。
fn free_path(dir: &Path, stem: &str) -> std::io::Result<PathBuf> {
    for n in 1.. {
        let file = if n == 1 {
            format!("{stem}.lnk")
        } else {
            format!("{stem} ({n}).lnk")
        };
        let path = dir.join(file);
        if !path.try_exists()? {
            return Ok(path);
        }
    }
    unreachable!("序号用不完")
}

fn write_shortcut(
    desktop: &Path,
    stem: &str,
    exe: &Path,
    arguments: &str,
) -> Result<PathBuf, CommandError> {
    let io_error = |path: &Path, source: std::io::Error| -> CommandError {
        petalfall_base::Error::Io {
            path: path.to_owned(),
            source,
        }
        .into()
    };
    let path = free_path(desktop, stem).map_err(|source| io_error(desktop, source))?;
    save_link(&path, exe, arguments).map_err(|source| io_error(&path, source))?;
    Ok(path)
}

/// 经系统的 ShellLink 写快捷方式。图标取程序自己的第一个图标，起始位置是程序所在的文件夹。
#[cfg(windows)]
fn save_link(path: &Path, exe: &Path, arguments: &str) -> std::io::Result<()> {
    use windows::Win32::System::Com::{IPersistFile, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows_core::{Interface, HSTRING};

    let _com = ComApartment::enter()?;
    // SAFETY: COM 已在本线程初始化；传入的字符串在各次调用期间有效
    unsafe {
        let link: IShellLinkW =
            windows::Win32::System::Com::CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(exe))?;
        link.SetArguments(&HSTRING::from(arguments))?;
        if let Some(dir) = exe.parent() {
            link.SetWorkingDirectory(&HSTRING::from(dir))?;
        }
        link.SetIconLocation(&HSTRING::from(exe), 0)?;
        link.cast::<IPersistFile>()?
            .Save(&HSTRING::from(path), true)?;
    }
    Ok(())
}

#[cfg(not(windows))]
fn save_link(_path: &Path, _exe: &Path, _arguments: &str) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "只有 Windows 能创建桌面快捷方式",
    ))
}

/// 本线程的 COM 初始化，放下时配对反初始化。阻塞线程池的线程会被复用，不配对的话初始化计数一直涨。
#[cfg(windows)]
struct ComApartment {
    entered: bool,
}

#[cfg(windows)]
impl ComApartment {
    fn enter() -> std::io::Result<Self> {
        use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
        use windows::Win32::System::Com::{
            CoInitializeEx, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
        };
        // SAFETY: 只影响当前线程
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        if hr.is_ok() {
            return Ok(Self { entered: true });
        }
        // 这个线程已按多线程套间初始化过：ShellLink 两种套间都能用，照用，也不由这里反初始化
        if hr == RPC_E_CHANGED_MODE {
            return Ok(Self { entered: false });
        }
        Err(windows_core::Error::from_hresult(hr).into())
    }
}

#[cfg(windows)]
impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.entered {
            // SAFETY: 与 enter 里成功的那次 CoInitializeEx 配对
            unsafe { windows::Win32::System::Com::CoUninitialize() };
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use petalfall_core::{DownloadSourcePolicy, Petalfall, PetalfallConfig};

    use super::*;

    #[test]
    fn display_names_become_safe_file_names() {
        assert_eq!(file_stem("ATM10").as_deref(), Some("ATM10"));
        assert_eq!(
            file_stem("生存 - 我的世界: 第二季?").as_deref(),
            Some("生存 - 我的世界_ 第二季_")
        );
        assert_eq!(file_stem("  a/b\\c\t. . ").as_deref(), Some("a_b_c_"));
        assert_eq!(file_stem(" ... ").as_deref(), None);
        assert_eq!(file_stem("").as_deref(), None);
        let long = "长".repeat(200);
        assert_eq!(file_stem(&long).unwrap().chars().count(), NAME_MAX_CHARS);
    }

    /// 桌面上已有同名文件（多半是上次建的那个，也可能是别的东西）时不覆盖，加序号另建。
    #[test]
    fn an_existing_file_is_never_overwritten() {
        let desktop = tempfile::tempdir().unwrap();
        assert_eq!(
            free_path(desktop.path(), "ATM10").unwrap(),
            desktop.path().join("ATM10.lnk")
        );
        std::fs::write(desktop.path().join("ATM10.lnk"), b"x").unwrap();
        std::fs::write(desktop.path().join("ATM10 (2).lnk"), b"x").unwrap();
        assert_eq!(
            free_path(desktop.path(), "ATM10").unwrap(),
            desktop.path().join("ATM10 (3).lnk")
        );
    }

    fn facade_with(game_dir: &Path, data_dir: &Path) -> Arc<Facade> {
        let config = PetalfallConfig {
            game_directory: Some(game_dir.to_path_buf()),
            download_source: DownloadSourcePolicy::OfficialFirst,
            version_list_source: DownloadSourcePolicy::OfficialFirst,
            ..PetalfallConfig::default()
        };
        let petalfall =
            Petalfall::open(config, data_dir.to_path_buf(), data_dir.join("config.json")).unwrap();
        Arc::new(Facade::new(petalfall))
    }

    /// 只给当前游戏目录里还在的实例与存档建：快捷方式记下的是此刻的游戏目录。
    #[tokio::test]
    async fn only_existing_instances_and_worlds_get_a_shortcut() {
        let dir = tempfile::tempdir().unwrap();
        let game_dir = dir.path().join(".minecraft");
        let instance = game_dir.join("versions").join("生存");
        std::fs::create_dir_all(instance.join("saves").join("新的世界")).unwrap();
        std::fs::write(
            instance.join("生存.json"),
            r#"{"id":"生存","type":"release","mainClass":"M"}"#,
        )
        .unwrap();
        let facade = facade_with(&game_dir, dir.path());

        assert_eq!(
            shortcut_game_dir(&facade, "生存", None).await.unwrap(),
            game_dir
        );
        let world = |name: &str| QuickPlayArg::Singleplayer {
            world_dir_name: name.to_owned(),
        };
        assert_eq!(
            shortcut_game_dir(&facade, "生存", Some(&world("新的世界")))
                .await
                .unwrap(),
            game_dir
        );
        let server = QuickPlayArg::Multiplayer {
            address: "mc.example.com".to_owned(),
        };
        assert!(shortcut_game_dir(&facade, "生存", Some(&server))
            .await
            .is_ok());

        let gone = shortcut_game_dir(&facade, "不在了", None)
            .await
            .unwrap_err();
        assert_eq!(gone.code, code::VERSION_NOT_INSTALLED);
        let no_world = shortcut_game_dir(&facade, "生存", Some(&world("旧世界")))
            .await
            .unwrap_err();
        assert_eq!(no_world.code, code::WORLD_NOT_FOUND);
        let unsafe_world = shortcut_game_dir(&facade, "生存", Some(&world("../生存")))
            .await
            .unwrap_err();
        assert_eq!(unsafe_world.code, code::INVALID_ARGUMENT);
        let blank = QuickPlayArg::Multiplayer {
            address: " ".to_owned(),
        };
        assert_eq!(
            shortcut_game_dir(&facade, "生存", Some(&blank))
                .await
                .unwrap_err()
                .code,
            code::INVALID_ARGUMENT
        );
    }

    /// 系统读回来的快捷方式指向程序本身、带着原样的参数、用程序自己的图标。
    #[cfg(windows)]
    #[test]
    fn the_saved_shortcut_runs_the_launcher_with_the_arguments() {
        use windows::Win32::System::Com::{IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ};
        use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
        use windows_core::{Interface, HSTRING};

        let desktop = tempfile::tempdir().unwrap();
        let exe = desktop.path().join("程序").join("Petalfall.exe");
        let arguments = r#"--launch "我的 整合包" --game-dir "D:\My Games\\" --world 新的世界"#;
        let path = write_shortcut(desktop.path(), "我的 整合包", &exe, arguments).unwrap();
        assert_eq!(path, desktop.path().join("我的 整合包.lnk"));

        let text = |buf: &[u16]| {
            let end = buf.iter().position(|&c| c == 0).unwrap();
            String::from_utf16(&buf[..end]).unwrap()
        };
        let _com = ComApartment::enter().unwrap();
        // SAFETY: COM 已在本线程初始化；缓冲区按长度传入
        unsafe {
            let link: IShellLinkW = windows::Win32::System::Com::CoCreateInstance(
                &ShellLink,
                None,
                CLSCTX_INPROC_SERVER,
            )
            .unwrap();
            link.cast::<IPersistFile>()
                .unwrap()
                .Load(&HSTRING::from(path.as_path()), STGM_READ)
                .unwrap();
            let mut buf = [0u16; 1024];
            link.GetArguments(&mut buf).unwrap();
            assert_eq!(text(&buf), arguments);
            link.GetPath(&mut buf, std::ptr::null_mut(), 0).unwrap();
            assert_eq!(text(&buf), exe.display().to_string());
            let mut index = -1;
            link.GetIconLocation(&mut buf, &mut index).unwrap();
            assert_eq!((text(&buf), index), (exe.display().to_string(), 0));
        }
    }
}
