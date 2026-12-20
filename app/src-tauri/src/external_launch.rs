//! 从落樱外面来的启动请求：桌面快捷方式带的启动参数怎么写、怎么认，落樱已经开着时怎么交给它，前端怎么来取。
//!
//! 参数只有一种写法，也只表达一件事，启动某个游戏目录里的某个实例，可以再指定进哪个存档或哪台服务器：
//!
//! ```text
//! Petalfall.exe --launch <实例名> --game-dir <游戏目录> [--world <存档文件夹名> | --server <服务器地址>]
//! ```
//!
//! 几个游戏目录里可以有同名的实例，所以总带着游戏目录；存档写文件夹名，显示名可以重名。快捷方式建出去之后留在用户的
//! 桌面上，这几个名字与含义不能改，只能加。这里只认写法，实例在不在、能不能启动由前端走界面上那一整条启动流程时判；
//! 认不出的参数同样交给前端，由它说明，不静默打开一个空手的主窗口。
//!
//! 落樱已经开着时，新进程把请求写成一份文件再唤醒它（见 [`crate::single_instance`]）：唤醒用的具名事件带不了内容。
//! 文件先写临时名再改名，读的一方看不到半份；先来者被唤醒后读完即删，读完才应答。新进程不管自己那份有没有被取走：
//! 先来者正在退出时由接手的那个进程读，没人来取的（先来者是不认它的旧版本）过了 [`HANDOFF_TTL`] 作废，下次启动时删掉，
//! 不会隔了很久突然把游戏打开。

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::commands::launch::QuickPlayArg;

/// 有启动请求等着取：前端收到后调 `take_external_launches`。没有负载，请求放在后端，前端还没准备好时也不会丢。
pub const EXTERNAL_LAUNCH_EVENT: &str = "petalfall://external-launch";

const LAUNCH_ARG: &str = "--launch";
const GAME_DIR_ARG: &str = "--game-dir";
const WORLD_ARG: &str = "--world";
const SERVER_ARG: &str = "--server";

/// 交接文件多久没人取就作废。要长过后来者等先来者的时限（[`crate::single_instance::TAKEOVER_WAIT`]）加上接手后
/// 启动到读它的时间。
const HANDOFF_TTL: Duration = Duration::from_secs(60);

/// 一条启动请求。前端拿到的、交接文件里写的都是这个形状。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExternalLaunch {
    /// 启动 `game_dir` 里的实例 `version_id`；`quick_play` 为空是普通启动。
    Instance {
        version_id: String,
        game_dir: String,
        quick_play: Option<QuickPlayArg>,
    },
    /// 参数不是约定的写法。
    Invalid,
}

impl ExternalLaunch {
    /// 从启动参数（不含程序自己）里认；没有参数为 `None`，是普通的打开落樱。
    pub fn from_args(args: impl IntoIterator<Item = OsString>) -> Option<Self> {
        let args: Vec<OsString> = args.into_iter().collect();
        if args.is_empty() {
            return None;
        }
        Some(parse_instance(&args).unwrap_or(Self::Invalid))
    }
}

/// 名字与值成对出现，不看先后；缺了、重了、空着、多出认不得的，都不算约定的写法。
fn parse_instance(args: &[OsString]) -> Option<ExternalLaunch> {
    let (mut version_id, mut game_dir, mut world, mut server) = (None, None, None, None);
    let (pairs, rest) = args.as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    for pair in pairs {
        let slot = match pair[0].to_str()? {
            LAUNCH_ARG => &mut version_id,
            GAME_DIR_ARG => &mut game_dir,
            WORLD_ARG => &mut world,
            SERVER_ARG => &mut server,
            _ => return None,
        };
        let value = pair[1].to_str()?;
        if value.is_empty() || slot.replace(value.to_owned()).is_some() {
            return None;
        }
    }
    let quick_play = match (world, server) {
        (None, None) => None,
        (Some(world_dir_name), None) => Some(QuickPlayArg::Singleplayer { world_dir_name }),
        (None, Some(address)) => Some(QuickPlayArg::Multiplayer { address }),
        (Some(_), Some(_)) => return None,
    };
    Some(ExternalLaunch::Instance {
        version_id: version_id?,
        game_dir: game_dir?,
        quick_play,
    })
}

/// 快捷方式「参数」一栏的整串，[`ExternalLaunch::from_args`] 认得回来。
pub fn command_line(
    version_id: &str,
    game_dir: &Path,
    quick_play: Option<&QuickPlayArg>,
) -> String {
    let game_dir = game_dir.display().to_string();
    let mut args = vec![LAUNCH_ARG, version_id, GAME_DIR_ARG, &game_dir];
    match quick_play {
        Some(QuickPlayArg::Singleplayer { world_dir_name }) => {
            args.extend([WORLD_ARG, world_dir_name]);
        }
        Some(QuickPlayArg::Multiplayer { address }) => args.extend([SERVER_ARG, address]),
        None => {}
    }
    args.into_iter().map(quoted).collect::<Vec<_>>().join(" ")
}

/// 按 Windows 拆命令行的规则给一个参数加引号：引号前面的反斜杠要成倍，盘符根目录（`D:\`）的收尾反斜杠否则会把
/// 收尾引号转义掉。参数名本身不含空白与引号，原样写。
fn quoted(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_owned();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', backslashes + 1));
                backslashes = 0;
            }
            _ => backslashes = 0,
        }
        out.push(ch);
    }
    out.extend(std::iter::repeat_n('\\', backslashes));
    out.push('"');
    out
}

/// 等前端来取的启动请求（managed state），按来的先后。使用须知、首次启动向导没走完时一直留着。
#[derive(Default)]
pub struct ExternalLaunches(Mutex<Vec<ExternalLaunch>>);

impl ExternalLaunches {
    pub fn push(&self, launches: impl IntoIterator<Item = ExternalLaunch>) {
        self.pending().extend(launches);
    }

    pub fn take(&self) -> Vec<ExternalLaunch> {
        std::mem::take(&mut *self.pending())
    }

    fn pending(&self) -> std::sync::MutexGuard<'_, Vec<ExternalLaunch>> {
        self.0.lock().expect("启动请求的锁已中毒")
    }
}

/// 交接文件的内容。
#[derive(Serialize, Deserialize)]
struct Handoff {
    /// 写下时的 Unix 毫秒。
    created_at: u64,
    launch: ExternalLaunch,
}

/// 交接文件所在的目录。按数据目录分开，与单实例占位的范围相同；放在缓存里，卸载时随缓存一起删。
fn handoff_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("cache").join("launch-requests")
}

/// 唤醒已经开着的落樱之前调：把这次的请求写给它。写成了就从 `launch` 里拿走，之后由读文件的一方去启动；没写成的
/// 留在 `launch` 里，这个进程接手的话还能自己启动。
pub fn hand_over(launch: &mut Option<ExternalLaunch>) {
    let Some(request) = launch.as_ref() else {
        return;
    };
    let written = petalfall_base::fs::data_dir()
        .and_then(|dir| write_handoff(&handoff_dir(&dir), request, SystemTime::now()));
    match written {
        Ok(()) => *launch = None,
        // 此时还没有日志（见 run 的开头），这个进程多半马上退出：已有的窗口照样会被叫到前台
        Err(err) => eprintln!(
            "启动请求没能交给已经打开的落樱：{}",
            petalfall_base::error_with_causes(&err)
        ),
    }
}

fn write_handoff(
    dir: &Path,
    launch: &ExternalLaunch,
    now: SystemTime,
) -> petalfall_base::Result<()> {
    let created_at = unix_millis(now);
    let handoff = Handoff {
        created_at,
        launch: launch.clone(),
    };
    let json = serde_json::to_vec(&handoff).expect("启动请求总能序列化成 JSON");
    // 名字以时刻开头，读的一方按名字排序就是先后；连点几下时各写各的
    let path = dir.join(format!("{created_at}-{}.json", std::process::id()));
    tauri::async_runtime::block_on(petalfall_base::fs::atomic_write(path, &json))
}

/// 读出别的进程交来的请求，读完即删。占到数据目录的进程启动时、之后每次被唤醒时各调一次。
pub fn collect() -> Vec<ExternalLaunch> {
    match petalfall_base::fs::data_dir() {
        Ok(dir) => collect_from(&handoff_dir(&dir), SystemTime::now()),
        Err(err) => {
            tracing::error!(error = %err, "定位不到数据目录，没去看有没有交来的启动请求");
            Vec::new()
        }
    }
}

fn collect_from(dir: &Path, now: SystemTime) -> Vec<ExternalLaunch> {
    let mut paths: Vec<PathBuf> = match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .filter_map(|entry| match entry {
                Ok(entry) => Some(entry.path()),
                Err(err) => {
                    tracing::warn!(error = %err, "列启动请求的交接目录时有一项读不出来");
                    None
                }
            })
            // 原子写入途中的临时文件是 .tmp
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .collect(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(err) => {
            tracing::error!(error = %err, dir = ?dir, "列不出启动请求的交接目录");
            return Vec::new();
        }
    };
    paths.sort();
    paths
        .into_iter()
        .filter_map(|path| read_handoff(&path, now))
        .collect()
}

/// 读一份并删掉。作废的、读不出来的为 `None`；读得出但内容不认得的（写它的是别的版本）按参数无效交出去，由前端说明。
fn read_handoff(path: &Path, now: SystemTime) -> Option<ExternalLaunch> {
    let read = std::fs::read(path);
    if let Err(err) = std::fs::remove_file(path) {
        tracing::warn!(error = %err, path = ?path, "启动请求的交接文件删不掉，过期后不再处理");
    }
    let bytes = match read {
        Ok(bytes) => bytes,
        Err(err) => {
            tracing::error!(error = %err, path = ?path, "启动请求的交接文件读不出来");
            return None;
        }
    };
    match serde_json::from_slice::<Handoff>(&bytes) {
        Ok(handoff) => {
            let age = unix_millis(now).abs_diff(handoff.created_at);
            if age > HANDOFF_TTL.as_millis() as u64 {
                tracing::info!(age_ms = age, "启动请求隔了太久没人取，作废");
                return None;
            }
            tracing::info!(launch = ?handoff.launch, "收到另一个进程交来的启动请求");
            Some(handoff.launch)
        }
        Err(err) => {
            tracing::error!(error = %err, path = ?path, "启动请求的交接文件内容不认得");
            Some(ExternalLaunch::Invalid)
        }
    }
}

fn unix_millis(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH)
        .expect("系统时间早于 1970 年")
        .as_millis() as u64
}

/// 框架登记的启动参数里只留程序自己。更新插件把这里的参数原样交给安装程序，装完重开落樱时再带回来：快捷方式的
/// 参数这次已经办过，带回去就会在更新之后把游戏又启动一遍。框架构建时见这个 state 已经登记就不再覆盖，所以要在
/// `build` 之前登记。
pub fn env_without_launch_args() -> tauri::Env {
    let mut env = tauri::Env::default();
    env.args_os.truncate(1);
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    fn instance(
        version_id: &str,
        game_dir: &str,
        quick_play: Option<QuickPlayArg>,
    ) -> ExternalLaunch {
        ExternalLaunch::Instance {
            version_id: version_id.to_owned(),
            game_dir: game_dir.to_owned(),
            quick_play,
        }
    }

    fn world(dir: &str) -> Option<QuickPlayArg> {
        Some(QuickPlayArg::Singleplayer {
            world_dir_name: dir.to_owned(),
        })
    }

    fn server(address: &str) -> Option<QuickPlayArg> {
        Some(QuickPlayArg::Multiplayer {
            address: address.to_owned(),
        })
    }

    /// 已经建出去的快捷方式写的就是这几串，把写法钉成字面量：改了名字，桌面上的快捷方式就都不认得了。
    #[test]
    fn shortcuts_already_on_desktops_keep_working() {
        let dir = r"D:\Games\.minecraft";
        for (line, launch) in [
            (
                args(&["--launch", "ATM10", "--game-dir", dir]),
                instance("ATM10", dir, None),
            ),
            (
                args(&[
                    "--launch",
                    "ATM10",
                    "--game-dir",
                    dir,
                    "--world",
                    "新的世界",
                ]),
                instance("ATM10", dir, world("新的世界")),
            ),
            (
                args(&[
                    "--launch",
                    "ATM10",
                    "--game-dir",
                    dir,
                    "--server",
                    "mc.example.com:25566",
                ]),
                instance("ATM10", dir, server("mc.example.com:25566")),
            ),
        ] {
            assert_eq!(ExternalLaunch::from_args(line), Some(launch));
        }
    }

    #[test]
    fn no_arguments_is_a_plain_start() {
        assert_eq!(ExternalLaunch::from_args(args(&[])), None);
    }

    /// 参数只能表达「启动这个实例」：别的写法一律不猜、不照做，交给前端说明。
    #[test]
    fn anything_else_is_reported_as_invalid() {
        for line in [
            &["--launch"][..],
            &["--launch", "ATM10"],
            &["--game-dir", "D:/mc"],
            &["--launch", "", "--game-dir", "D:/mc"],
            &["--launch", "a", "--launch", "b", "--game-dir", "D:/mc"],
            &["--launch", "a", "--game-dir", "D:/mc", "--world"],
            &[
                "--launch",
                "a",
                "--game-dir",
                "D:/mc",
                "--world",
                "w",
                "--server",
                "s",
            ],
            &["--launch", "a", "--game-dir", "D:/mc", "--delete", "a"],
            &[r"C:\pack.mrpack"],
        ] {
            assert_eq!(
                ExternalLaunch::from_args(args(line)),
                Some(ExternalLaunch::Invalid),
                "{line:?}"
            );
        }
    }

    /// 写进快捷方式的整串由系统拆回参数，拆出来的要与写进去的一样：空格、中文、收尾的反斜杠与引号都不能走样。
    #[cfg(windows)]
    #[test]
    fn the_command_line_survives_windows_splitting() {
        use windows::Win32::Foundation::{LocalFree, HLOCAL};
        use windows::Win32::UI::Shell::CommandLineToArgvW;
        use windows_core::HSTRING;

        fn split(line: &str) -> Vec<OsString> {
            let line = HSTRING::from(format!("Petalfall.exe {line}"));
            let mut count = 0;
            // SAFETY: line 在调用期间有效；返回的数组由系统一次分配，读完后整块释放
            unsafe {
                let argv = CommandLineToArgvW(&line, &mut count);
                assert!(!argv.is_null());
                let out = (1..count as usize)
                    .map(|i| OsString::from((*argv.add(i)).to_string().unwrap()))
                    .collect();
                LocalFree(Some(HLOCAL(argv.cast())));
                out
            }
        }

        for (id, dir, quick_play) in [
            ("ATM10", r"D:\Games\.minecraft", None),
            ("我的 整合包", "D:\\", None),
            ("1.20.1", r"D:\My Games\", world("新的 世界")),
            ("1.20.1", r"\\nas\mc share\\", server("mc.example.com")),
            ("a", "D:/mc", server(r#"odd "quoted\" name\"#)),
        ] {
            let line = command_line(id, Path::new(dir), quick_play.as_ref());
            assert_eq!(
                ExternalLaunch::from_args(split(&line)),
                Some(instance(id, dir, quick_play)),
                "{line}"
            );
        }
    }

    #[test]
    fn a_handoff_is_read_once_in_order_and_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let dir = handoff_dir(dir.path());
        let now = SystemTime::now();
        let first = instance("a", "D:/mc", None);
        let second = instance("b", "D:/mc", world("w"));
        write_handoff(&dir, &second, now).unwrap();
        write_handoff(&dir, &first, now - Duration::from_secs(5)).unwrap();

        assert_eq!(collect_from(&dir, now), [first, second]);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "读完即删");
        assert!(collect_from(&dir, now).is_empty());
    }

    /// 没人来取的请求（先来者是不认它的旧版本）隔很久才被看到：删掉，不再去启动。
    #[test]
    fn a_handoff_nobody_took_expires() {
        let dir = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        let launch = instance("a", "D:/mc", None);
        write_handoff(
            dir.path(),
            &launch,
            now - HANDOFF_TTL - Duration::from_secs(1),
        )
        .unwrap();
        assert!(collect_from(dir.path(), now).is_empty());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    /// 写到一半的临时文件不碰；写完了但内容不认得的按参数无效交出去，并删掉。
    #[test]
    fn half_written_files_are_left_alone_and_unknown_content_is_invalid() {
        let dir = tempfile::tempdir().unwrap();
        let tmp = dir.path().join(".1-2.json.0123456789abcdef.tmp");
        std::fs::write(&tmp, b"{\"created_at\":1,").unwrap();
        std::fs::write(dir.path().join("3-4.json"), b"{\"later\":true}").unwrap();

        assert_eq!(
            collect_from(dir.path(), SystemTime::now()),
            [ExternalLaunch::Invalid]
        );
        assert!(tmp.exists());
        assert!(!dir.path().join("3-4.json").exists());
    }

    #[test]
    fn no_handoff_directory_means_nothing_to_collect() {
        let dir = tempfile::tempdir().unwrap();
        assert!(collect_from(&dir.path().join("missing"), SystemTime::now()).is_empty());
    }

    #[test]
    fn a_handoff_outlives_the_wait_for_the_previous_process() {
        assert!(HANDOFF_TTL > crate::single_instance::TAKEOVER_WAIT * 2);
    }

    #[test]
    fn requests_wait_until_taken_and_are_taken_once() {
        let launches = ExternalLaunches::default();
        let launch = instance("a", "D:/mc", None);
        launches.push([launch.clone()]);
        launches.push([ExternalLaunch::Invalid]);
        assert_eq!(launches.take(), [launch, ExternalLaunch::Invalid]);
        assert!(launches.take().is_empty());
    }

    /// 更新插件从第二项起取启动参数交给安装程序，第一项是程序自己，不能一起去掉。
    #[test]
    fn the_updater_gets_no_launch_arguments_to_pass_on() {
        assert_eq!(env_without_launch_args().args_os.len(), 1);
    }
}
