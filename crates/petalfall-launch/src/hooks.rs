//! 启动前、退出后命令的执行。
//!
//! 命令交给 `cmd.exe /d /s /c "<命令>"`：玩家写的是命令行，引号、管道、`&&` 都按 cmd 的规则来，不由落樱切分。
//! 工作目录是游戏的工作目录（隔离时是实例文件夹，否则是游戏目录），与 `INST_MC_DIR` 相同：从别的启动器抄来的
//! `"$INST_JAVA" -jar packwiz-installer-bootstrap.jar ...` 按相对路径找 jar，指的就是这个目录。
//!
//! 命令里可用的变量沿用各启动器通行的 `INST_*` 一组，既作为环境变量传给命令（cmd 里写 `%INST_JAVA%`），也把命令
//! 文本里的 `$INST_JAVA`、`${INST_JAVA}` 换成值：别处的说明里写的多是后一种。
//!
//! 进程树放进作业对象：等命令执行完的时候取消启动、或在退出后命令执行时点「结束游戏」，cmd 连同它拉起的程序
//! 一起结束。作业对象不设「句柄关闭即结束」：命令里用 `start` 拉起、本该一直开着的程序（语音、加速器），在命令
//! 正常执行完、落樱放掉句柄后照常运行。

use std::path::PathBuf;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Child;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::error::{LaunchError, Result};
use crate::process::MAX_LINE_BYTES;

/// 命令退出后等它的两条输出流读完的时限。命令用 `start` 拉起的程序会继承输出管道，它不退出管道就不关闭；
/// 一直等下去的话启动停在这里。与游戏进程收尾时的时限同一个道理。
pub const HOOK_OUTPUT_DRAIN: Duration = Duration::from_secs(2);

/// 命令里可用的变量。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookVars {
    /// 实例 id，即实例名：`INST_NAME` 与 `INST_ID` 都是它。
    pub instance_id: String,
    /// 实例文件夹（`versions/<id>`）：`INST_DIR`。
    pub instance_dir: PathBuf,
    /// 游戏的工作目录：`INST_MC_DIR`，也是命令的工作目录。
    pub game_dir: PathBuf,
    /// 运行游戏的 java 可执行文件：`INST_JAVA`。
    pub java: PathBuf,
}

impl HookVars {
    fn pairs(&self) -> [(&'static str, String); 5] {
        [
            ("INST_NAME", self.instance_id.clone()),
            ("INST_ID", self.instance_id.clone()),
            ("INST_DIR", self.instance_dir.to_string_lossy().into_owned()),
            ("INST_MC_DIR", self.game_dir.to_string_lossy().into_owned()),
            ("INST_JAVA", self.java.to_string_lossy().into_owned()),
        ]
    }

    /// 把命令文本里的 `$NAME` 与 `${NAME}` 换成值。只认上面五个名字，别的 `$` 原样留着：cmd 不认 `$`，
    /// 留着的多半是命令自己的参数。`$NAME` 后面紧跟字母、数字或下划线时是另一个更长的名字，不换。
    pub fn expand(&self, command: &str) -> String {
        let pairs = self.pairs();
        let lookup = |name: &str| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.as_str())
        };
        let is_name_char = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let mut out = String::with_capacity(command.len());
        let mut rest = command;
        while let Some(at) = rest.find('$') {
            out.push_str(&rest[..at]);
            let after = &rest[at + 1..];
            let (name, consumed) = match after.strip_prefix('{') {
                Some(braced) => match braced.find('}') {
                    Some(end) => (&braced[..end], end + 2),
                    None => ("", 0),
                },
                None => {
                    let end = after.find(|c| !is_name_char(c)).unwrap_or(after.len());
                    (&after[..end], end)
                }
            };
            match lookup(name) {
                Some(value) if consumed > 0 => {
                    out.push_str(value);
                    rest = &after[consumed..];
                }
                _ => {
                    out.push('$');
                    rest = after;
                }
            }
        }
        out.push_str(rest);
        out
    }
}

/// 命令的一行输出。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookLine {
    /// 来自标准错误。
    pub stderr: bool,
    pub text: String,
}

/// [`HookProcess::next`] 交出的一件事。
#[derive(Debug)]
pub enum HookEvent {
    Line(HookLine),
    /// 命令退出了。`output_cut` 为真时它拉起的程序仍占着输出管道，之后的输出不再记录。
    Exited {
        status: ExitStatus,
        output_cut: bool,
    },
}

/// 一条正在执行的命令。
pub struct HookProcess {
    child: Child,
    tree: sys::JobTree,
    /// 两条输出流的行；不收输出、或两条流都读完了为 `None`。
    lines: Option<mpsc::UnboundedReceiver<HookLine>>,
    readers: Vec<JoinHandle<()>>,
    /// 进程已退出：退出状态与读完剩余输出的期限。
    exited: Option<(ExitStatus, tokio::time::Instant)>,
}

/// 拉起一条命令。`capture` 为假时不接输出（在后台运行、不等它的启动前命令）。
pub fn spawn_hook(command: &str, vars: &HookVars, capture: bool) -> Result<HookProcess> {
    let mut cmd = sys::shell(&vars.expand(command));
    cmd.envs(vars.pairs());
    cmd.current_dir(&vars.game_dir);
    cmd.stdin(Stdio::null());
    let output = || {
        if capture {
            Stdio::piped()
        } else {
            Stdio::null()
        }
    };
    cmd.stdout(output());
    cmd.stderr(output());
    let mut child = cmd.spawn().map_err(LaunchError::HookSpawn)?;
    let tree = match sys::JobTree::adopt(&child) {
        Ok(tree) => tree,
        Err(err) => {
            // 管不住它的进程树，取消时就结束不了它拉起的程序：这条命令不跑。
            if let Err(kill) = child.start_kill() {
                tracing::warn!(error = %kill, "进程树放不进作业对象，结束刚拉起的命令也失败了");
            }
            return Err(LaunchError::HookJob(err));
        }
    };
    let (tx, rx) = mpsc::unbounded_channel();
    let mut readers = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        readers.push(spawn_reader(stdout, false, tx.clone()));
    }
    if let Some(stderr) = child.stderr.take() {
        readers.push(spawn_reader(stderr, true, tx.clone()));
    }
    drop(tx);
    Ok(HookProcess {
        child,
        tree,
        lines: capture.then_some(rx),
        readers,
        exited: None,
    })
}

impl HookProcess {
    pub fn pid(&self) -> Option<u32> {
        self.child.id()
    }

    /// 下一行输出，或命令退出。退出之后在 [`HOOK_OUTPUT_DRAIN`] 内把管道里剩下的行读完，再交出退出；交出退出之后
    /// 再调用仍是同一个退出。
    pub async fn next(&mut self) -> Result<HookEvent> {
        loop {
            if let Some((status, deadline)) = self.exited {
                let Some(rx) = self.lines.as_mut() else {
                    return Ok(HookEvent::Exited {
                        status,
                        output_cut: false,
                    });
                };
                return Ok(match tokio::time::timeout_at(deadline, rx.recv()).await {
                    Ok(Some(line)) => HookEvent::Line(line),
                    Ok(None) => {
                        self.lines = None;
                        HookEvent::Exited {
                            status,
                            output_cut: false,
                        }
                    }
                    Err(_) => {
                        for reader in &self.readers {
                            reader.abort();
                        }
                        self.lines = None;
                        HookEvent::Exited {
                            status,
                            output_cut: true,
                        }
                    }
                });
            }
            let status = match self.lines.as_mut() {
                Some(rx) => tokio::select! {
                    line = rx.recv() => match line {
                        Some(line) => return Ok(HookEvent::Line(line)),
                        None => {
                            self.lines = None;
                            continue;
                        }
                    },
                    status = self.child.wait() => status,
                },
                None => self.child.wait().await,
            };
            let status = status.map_err(LaunchError::HookWait)?;
            self.exited = Some((status, tokio::time::Instant::now() + HOOK_OUTPUT_DRAIN));
        }
    }

    /// 结束整棵进程树。之后照常经 [`Self::next`] 等它退出。
    pub fn stop(&mut self) -> Result<()> {
        self.tree
            .terminate(&mut self.child)
            .map_err(LaunchError::Kill)
    }

    /// 不等它：在后台等它退出，退出码只记启动器日志。
    pub fn detach(self, label: &'static str) {
        let HookProcess {
            mut child, tree, ..
        } = self;
        tokio::spawn(async move {
            // 作业对象不设「句柄关闭即结束」，留着句柄只是为了让它与进程活得一样久，不影响进程。
            let _tree = tree;
            match child.wait().await {
                Ok(status) => {
                    tracing::info!(command = label, code = ?status.code(), "后台运行的命令已退出")
                }
                Err(err) => {
                    tracing::warn!(command = label, error = %err, "等后台运行的命令退出失败")
                }
            }
        });
    }
}

/// 逐行读一条输出流。超长的行只留前 [`MAX_LINE_BYTES`] 字节，与游戏输出同一个上限。
fn spawn_reader<R>(reader: R, stderr: bool, tx: mpsc::UnboundedSender<HookLine>) -> JoinHandle<()>
where
    R: AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut reader = BufReader::new(reader);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf).await {
                Ok(0) => break,
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(error = %err, stderr, "读取命令输出失败，停止读取这条流");
                    break;
                }
            }
            while matches!(buf.last(), Some(b'\n' | b'\r')) {
                buf.pop();
            }
            buf.truncate(MAX_LINE_BYTES);
            let line = HookLine {
                stderr,
                text: decode_output(&buf),
            };
            // 收的一方不再要输出时发不出去；管道照样读空，命令不至于卡在写输出上。
            let _ = tx.send(line);
        }
    })
}

/// 解码一行输出。先按 UTF-8 认：Go、Rust、新版 Node 写的工具都输出 UTF-8；不是合法 UTF-8 的按 OEM 代码页解码，
/// cmd 自己的提示（「不是内部或外部命令」）按控制台代码页输出，在简体中文系统上就是 GBK。少数 GBK 文本恰好也是
/// 合法 UTF-8，会被当成 UTF-8 显示成乱码，只影响展示。
fn decode_output(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => sys::decode_oem(bytes),
    }
}

#[cfg(windows)]
mod sys {
    use tokio::process::{Child, Command};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject,
    };

    /// 抑制 cmd 的控制台窗口，理由同游戏进程。
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    pub(super) fn shell(command: &str) -> Command {
        let mut cmd = Command::new("cmd.exe");
        // /d 不跑注册表里的 AutoRun；/s 配合外层引号，引号里的命令原样交给 cmd。cmd 不按 CommandLineToArgvW
        // 的规则解析，所以整段原样拼上，不经 Rust 的参数转义。
        cmd.raw_arg(format!("/d /s /c \"{command}\""));
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    }

    /// 命令的进程树所在的作业对象。
    pub(super) struct JobTree(HANDLE);

    // 作业对象句柄是内核对象句柄，不绑线程。
    unsafe impl Send for JobTree {}

    impl JobTree {
        pub(super) fn adopt(child: &Child) -> std::io::Result<Self> {
            // SAFETY: 两个指针参数都允许为空：默认安全属性，不命名。
            let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if job.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let tree = Self(job);
            let Some(process) = child.raw_handle() else {
                return Ok(tree);
            };
            // SAFETY: job 有效；process 由 child 持有，借用期间不会关闭。
            if unsafe { AssignProcessToJobObject(job, process as HANDLE) } == 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(tree)
        }

        pub(super) fn terminate(&self, child: &mut Child) -> std::io::Result<()> {
            // SAFETY: 句柄是 adopt 里拿到的，此时还没关。
            if unsafe { TerminateJobObject(self.0, 1) } != 0 {
                return Ok(());
            }
            let err = std::io::Error::last_os_error();
            // 命令恰好已经自己退出、树里没有进程时，系统也可能拒绝：不算失败。
            match child.try_wait() {
                Ok(Some(_)) => Ok(()),
                _ => Err(err),
            }
        }
    }

    impl Drop for JobTree {
        fn drop(&mut self) {
            // SAFETY: 句柄是 adopt 里拿到的，只在这里关一次。没设「句柄关闭即结束」，关掉不影响树里的进程。
            unsafe { CloseHandle(self.0) };
        }
    }

    /// 按 OEM 代码页解码；系统不认时按 UTF-8 有损解码并记日志，命令本身的结果才是要报的。
    pub(super) fn decode_oem(bytes: &[u8]) -> String {
        use windows_sys::Win32::Globalization::{CP_OEMCP, MultiByteToWideChar};

        if bytes.is_empty() {
            return String::new();
        }
        let fall_back = || {
            tracing::warn!(error = %std::io::Error::last_os_error(), "按 OEM 代码页解码命令输出失败，改按 UTF-8 解码");
            String::from_utf8_lossy(bytes).into_owned()
        };
        let input_len = i32::try_from(bytes.len()).expect("单行输出有长度上限");
        // SAFETY: 输入指针与长度出自同一切片；输出缓冲传空指针与 0，只询问需要的 UTF-16 长度。
        let needed = unsafe {
            MultiByteToWideChar(
                CP_OEMCP,
                0,
                bytes.as_ptr(),
                input_len,
                std::ptr::null_mut(),
                0,
            )
        };
        if needed <= 0 {
            return fall_back();
        }
        let mut wide = vec![0u16; needed as usize];
        // SAFETY: 输入同上；输出缓冲是刚按 needed 分配的 wide，长度如实告知。
        let written = unsafe {
            MultiByteToWideChar(
                CP_OEMCP,
                0,
                bytes.as_ptr(),
                input_len,
                wide.as_mut_ptr(),
                needed,
            )
        };
        if written <= 0 {
            return fall_back();
        }
        wide.truncate(written as usize);
        String::from_utf16_lossy(&wide)
    }
}

#[cfg(not(windows))]
mod sys {
    use tokio::process::{Child, Command};

    pub(super) fn shell(command: &str) -> Command {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(command);
        cmd
    }

    /// 别的系统上没有作业对象，结束时只结束 shell 本身。
    pub(super) struct JobTree;

    impl JobTree {
        pub(super) fn adopt(_child: &Child) -> std::io::Result<Self> {
            Ok(Self)
        }

        pub(super) fn terminate(&self, child: &mut Child) -> std::io::Result<()> {
            child.start_kill()
        }
    }

    pub(super) fn decode_oem(bytes: &[u8]) -> String {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn vars(dir: &std::path::Path) -> HookVars {
        HookVars {
            instance_id: "樱花 生存".into(),
            instance_dir: dir.join("versions").join("樱花 生存"),
            game_dir: dir.to_path_buf(),
            java: PathBuf::from(r"C:\Java\jdk-21\bin\java.exe"),
        }
    }

    async fn run(hook: &mut HookProcess) -> (Vec<HookLine>, ExitStatus, bool) {
        let mut lines = Vec::new();
        loop {
            match hook.next().await.unwrap() {
                HookEvent::Line(line) => lines.push(line),
                HookEvent::Exited { status, output_cut } => return (lines, status, output_cut),
            }
        }
    }

    #[test]
    fn dollar_names_are_expanded_only_for_known_variables() {
        let tmp = tempfile::tempdir().unwrap();
        let v = vars(tmp.path());
        assert_eq!(
            v.expand("\"$INST_JAVA\" -jar a.jar ${INST_ID} $INST_IDX $HOME ${NOPE} $ $"),
            "\"C:\\Java\\jdk-21\\bin\\java.exe\" -jar a.jar 樱花 生存 $INST_IDX $HOME ${NOPE} $ $"
        );
        assert_eq!(v.expand("${INST_NAME"), "${INST_NAME");
        assert_eq!(v.expand("a$INST_ID.txt"), "a樱花 生存.txt");
    }

    #[tokio::test]
    async fn output_exit_code_and_variables_reach_the_caller() {
        let tmp = tempfile::tempdir().unwrap();
        // cmd 按控制台代码页输出，实例名用 ASCII，结果才不随测试机的系统语言变
        let vars = HookVars {
            instance_id: "Pack One".into(),
            ..vars(tmp.path())
        };
        let mut hook = spawn_hook(
            "echo %INST_ID%& echo %CD%& (echo boom)1>&2& exit /b 3",
            &vars,
            true,
        )
        .unwrap();
        let (lines, status, cut) = run(&mut hook).await;
        assert_eq!(status.code(), Some(3));
        assert!(!cut);
        let out: Vec<&str> = lines
            .iter()
            .filter(|l| !l.stderr)
            .map(|l| l.text.as_str())
            .collect();
        assert_eq!(out[0], "Pack One");
        assert_eq!(
            std::path::Path::new(out[1]).canonicalize().unwrap(),
            tmp.path().canonicalize().unwrap()
        );
        assert!(
            lines.iter().any(|l| l.stderr && l.text == "boom"),
            "{lines:?}"
        );
    }

    #[tokio::test]
    async fn stop_ends_the_whole_tree() {
        let tmp = tempfile::tempdir().unwrap();
        // 命令自己又拉起一个子 cmd：只结束最外层的话，子进程还占着管道，读不到退出
        let mut hook =
            spawn_hook("cmd /c ping -n 30 127.0.0.1 >nul", &vars(tmp.path()), true).unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        hook.stop().unwrap();
        let (_, status, cut) = tokio::time::timeout(Duration::from_secs(10), run(&mut hook))
            .await
            .expect("结束之后很快就该退出");
        assert_eq!(status.code(), Some(1));
        assert!(!cut, "整棵树都结束了，管道随之关闭");
    }
}
