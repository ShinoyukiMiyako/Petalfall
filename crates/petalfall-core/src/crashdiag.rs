//! 崩溃诊断与启动日志的读取。
//!
//! 规则匹配在 [`petalfall_launch::analyze_lines`]。这里补门面才做得到的事：给每条线索配上整份日志里的行号
//! 与前两行上下文；把日志点名的 mod id 对到该实例 mods 目录里的具体文件（玩家没法拿一个 `sodium`
//! 字符串去停用文件）；保存每个实例最近一次的崩溃报告，并找回那一次的会话日志。
//!
//! 会话日志之外，崩溃时游戏自己写下的两份文件常常说得更清楚：JVM 死在原生代码里时写的
//! `hs_err_pid<pid>.log`（崩溃的帧、加载的 dll），以及游戏捕获异常后写进 `crash-reports/` 的崩溃报告
//! （Forge 还会在里面列出可疑的 Mod）。它们与会话日志一起参与扫描，每条线索记着来自哪份文件。
//!
//! 线索只是线索：混合加载器环境里一个 Mod 的报错常是另一个 Mod 缺失的连锁反应，所以文件名对不上时
//! 只报 mod id，不猜文件。

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use petalfall_launch::logfile::{LATEST_LOG, logs_dir};
use petalfall_launch::{
    CrashCategory, ExitCodeNote, LogEntry, LogTail, SessionEnded, SessionSummary, analyze_lines,
    exit_code_clue, explain_exit_code, extract_mod_ids, has_crash_marker, jvm_exception_clue,
    list_sessions, read_log_tail, read_log_tail_before, redact_access_tokens, session_log_path,
    suspected_mods,
};
use petalfall_modplatform::{ForgeDescriptor, InstalledMod, scan_mods_dir};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;

use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::failure::{RecordKind, UnknownRecordFormat};
use crate::launch::{LaunchWarning, RecordsLaunchWarnings, WithAddedWarnings};
use crate::modfs::ledger_key;
use crate::session::JavaUsed;

/// 每个实例最近一次崩溃报告的文件名，位于 `versions/<id>/<元数据目录>/`。
pub const CRASH_REPORT_FILE: &str = "last-crash.json";
/// 崩溃报告文件的格式版本；结构不兼容地变化时递增，旧文件读出即报错而不是被误读。
pub(crate) const CRASH_REPORT_FORMAT: u32 = 2;
/// 能读的格式版本。格式 2 只是在 1 上加了带默认值的字段（线索来源、扫描过的文件），1 照读。
const READABLE_FORMATS: [u32; 2] = [1, CRASH_REPORT_FORMAT];
/// 诊断时读日志末尾多少字节。崩溃报告本体（含系统信息与 Mod 列表）在百 KB 量级，取两倍余量，
/// 让读取与扫描的成本和日志总长脱钩。
pub(crate) const CRASH_LOG_TAIL_BYTES: u64 = 512 * 1024;
/// hs_err 与崩溃报告读开头多少字节：原因都写在开头（hs_err 的 Problematic frame、崩溃报告的异常与
/// 可疑 Mod），尾部是系统信息与 Mod 清单。
const CRASH_FILE_HEAD_BYTES: u64 = 512 * 1024;
/// JVM 错误日志里进程全貌一段的标题。从这里起是已捕获的内部异常、加载过的 dll、启动参数与环境变量，不是这次
/// 崩溃的现场：Mod 自己接住的 UnsatisfiedLinkError 也记在里面，扫进去就成了假线索。错误头与崩溃线程的调用栈
/// 都在它之前。
const HS_ERR_PROCESS_SECTION: &str = "---------------  P R O C E S S  ---------------";
/// 判断「在会话开始之后写下」时放宽的毫秒数：FAT / exFAT 的修改时间只精确到 2 秒。
const MTIME_SLACK_MS: u64 = 2000;
/// 游戏把崩溃报告写在工作目录下的这个目录里，文件名形如 `crash-2026-10-29_19.04.12-client.txt`。
const CRASH_REPORTS_DIR: &str = "crash-reports";
/// 日志页一次给出的最大行数，与界面内存里保留的行数一致。
pub const LAUNCH_LOG_MAX_LINES: usize = 5000;
/// 日志页读末尾多少字节；按每行平均两三百字节估，足够装下 [`LAUNCH_LOG_MAX_LINES`] 行。
const LAUNCH_LOG_TAIL_BYTES: u64 = 2 * 1024 * 1024;
/// 每条线索附带命中行之前的几行。
const CONTEXT_BEFORE: usize = 2;

/// 线索来自哪里。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CrashSource {
    /// 这次会话的日志。旧格式的报告里线索不带来源，那时只扫会话日志。
    #[default]
    SessionLog,
    /// `crash-reports/` 下游戏写的崩溃报告。
    CrashReport,
    /// JVM 错误日志 `hs_err_pid<pid>.log`。
    HsErr,
    /// 只凭退出码，不来自任何文件。
    ExitCode,
}

/// 参与扫描的一份文件。`kind` 不会是 [`CrashSource::ExitCode`]。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScannedFile {
    pub kind: CrashSource,
    pub path: String,
}

/// 一条线索。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrashClue {
    pub category: CrashCategory,
    /// 规则的中文说明，只用于日志文件与命令行；界面文案由前端按类别生成。
    pub summary: String,
    pub advice: String,
    /// 从日志提取的附加信息（缺失的 Mod id、class file version 等）。
    pub detail: Option<String>,
    /// 命中的那一行（过长已裁剪）；来源是退出码时为空。
    pub matched: String,
    /// 命中行在来源文件里的行号（从 1 起）；来源是退出码时为 0。
    pub line: u64,
    /// 命中行之前的至多两行，按顺序。
    pub context: Vec<String>,
    #[serde(default)]
    pub source: CrashSource,
}

/// 日志点名的一个 Mod。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrashSuspect {
    /// 日志点名的 mod id；损坏线索认出的 jar 读不出元数据时是去掉后缀的文件名。
    pub mod_id: String,
    /// mods 目录里对得上的文件名；对不上为 `None`。
    pub file_name: Option<String>,
}

/// 一份崩溃报告。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrashReport {
    /// 游戏退出的 Unix 毫秒；对一段任意文本做的诊断没有这个时刻。
    pub at: Option<u64>,
    pub exit_code: Option<i32>,
    /// 那一次会话日志的开始时刻，用来找回日志文件。
    pub session_started_at: Option<u64>,
    /// 那一次会话日志的路径；日志已被滚动淘汰时为 `None`。读报告时现找：存进文件的恒为 `None`，
    /// 日志滚动后存下的路径就会过期。
    pub log_path: Option<String>,
    pub diagnoses: Vec<CrashClue>,
    pub suspects: Vec<CrashSuspect>,
    pub java: Option<JavaUsed>,
    pub max_memory_mb: Option<u32>,
    pub warnings: Vec<LaunchWarning>,
    /// 退出码的说明；表外的码与没有退出码时为 `None`。读报告时按 `exit_code` 现算，存进文件的恒为
    /// `None`：说明文字改了，旧报告也该显示新的。
    #[serde(default)]
    pub exit_code_note: Option<ExitCodeNote>,
    /// 参与扫描的文件，按扫描顺序。会话日志一项与 `log_path` 同理读报告时现找、补在最前，
    /// 存进文件的只有崩溃报告与 hs_err；位于实例目录之内的存成相对实例目录的路径，读报告时拼回当前的
    /// 实例目录：版本隔离的实例改名时整个目录会搬走，存绝对路径就会指向已不存在的位置。
    #[serde(default)]
    pub scanned_files: Vec<ScannedFile>,
}

/// 一个扫描来源：哪类文件、在哪（粘贴的文本与日志没能建立时没有路径）、按该文件行号编好的行。
pub(crate) struct ScanInput<'a> {
    pub source: CrashSource,
    pub path: Option<String>,
    pub lines: Vec<(&'a str, u64)>,
}

impl ScanInput<'_> {
    /// 整份文件文本按行编号，行号从 1 起。JVM 错误日志只取崩溃现场那部分（见 [`HS_ERR_PROCESS_SECTION`]）。
    pub(crate) fn numbered(source: CrashSource, path: Option<String>, text: &str) -> ScanInput<'_> {
        let scene = match (source, text.find(HS_ERR_PROCESS_SECTION)) {
            (CrashSource::HsErr, Some(end)) => &text[..end],
            _ => text,
        };
        ScanInput {
            source,
            path,
            lines: scene
                .lines()
                .enumerate()
                .map(|(index, line)| (line, index as u64 + 1))
                .collect(),
        }
    }
}

impl CrashReport {
    /// 由若干来源得出线索与点名的 Mod（尚未对到文件）。来源按传入顺序扫，同一类别只留第一次命中：
    /// 会话日志在前，玩家在日志页看到的就是诊断页指的那一行。
    pub(crate) fn from_sources(inputs: &[ScanInput<'_>], exit_code: Option<i32>) -> Self {
        let mut diagnoses: Vec<CrashClue> = Vec::new();
        let mut marked = false;
        let mut suspected: Vec<String> = Vec::new();
        let mut named: Vec<String> = Vec::new();
        for input in inputs {
            let texts: Vec<&str> = input.lines.iter().map(|(text, _)| *text).collect();
            for diagnosis in analyze_lines(&texts) {
                if diagnoses.iter().any(|c| c.category == diagnosis.category) {
                    continue;
                }
                let index = diagnosis.line;
                diagnoses.push(CrashClue {
                    category: diagnosis.category,
                    summary: diagnosis.summary,
                    advice: diagnosis.advice,
                    detail: diagnosis.detail,
                    matched: diagnosis.matched,
                    line: input.lines[index].1,
                    context: texts[index.saturating_sub(CONTEXT_BEFORE)..index]
                        .iter()
                        .map(|line| (*line).to_owned())
                        .collect(),
                    source: input.source,
                });
            }
            marked |= texts.iter().any(|line| has_crash_marker(line));
            let joined = texts.join("\n");
            suspected.extend(suspected_mods(&joined));
            named.extend(extract_mod_ids(&joined));
        }
        // 手动触发的崩溃是玩家按出来的：日志里顺带命中的线索和点名的 Mod 都与这次退出无关，留着只会让人去改没问题的东西。
        if diagnoses
            .iter()
            .any(|c| c.category == CrashCategory::ManualDebugCrash)
        {
            diagnoses.retain(|c| c.category == CrashCategory::ManualDebugCrash);
            suspected.clear();
            named.clear();
        }
        // 没有任何崩溃迹象时不报 Mod：正常启动的日志同样会点名 Mod，照单端出来会让玩家去停用无辜的 Mod。
        // 只凭退出码的兜底线索不算迹象，所以这道门在补兜底之前判。
        let suspects = if diagnoses.is_empty() && !marked {
            Vec::new()
        } else {
            // 崩溃报告点名的可疑 Mod 是加载器按调用栈认出来的，排在从日志措辞里捞出的 id 之前。
            let mut ids: Vec<String> = Vec::new();
            for id in suspected.into_iter().chain(named) {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            ids.into_iter()
                .map(|mod_id| CrashSuspect {
                    mod_id,
                    file_name: None,
                })
                .collect()
        };
        // JVM 错误头排在退出码前面：它能指到具体的行，而 JVM 自己接住异常时退出码只是 1。
        if diagnoses.is_empty() {
            diagnoses.extend(inputs.iter().find_map(|input| {
                let texts: Vec<&str> = input.lines.iter().map(|(text, _)| *text).collect();
                let clue = jvm_exception_clue(&texts)?;
                Some(CrashClue {
                    category: clue.category,
                    summary: clue.summary,
                    advice: clue.advice,
                    detail: clue.detail,
                    matched: clue.matched,
                    line: input.lines[clue.line].1,
                    context: texts[clue.line.saturating_sub(CONTEXT_BEFORE)..clue.line]
                        .iter()
                        .map(|line| (*line).to_owned())
                        .collect(),
                    source: input.source,
                })
            }));
        }
        if diagnoses.is_empty()
            && let Some(clue) = exit_code_clue(exit_code)
        {
            diagnoses.push(CrashClue {
                category: clue.category,
                summary: clue.summary,
                advice: clue.advice,
                detail: clue.detail,
                matched: String::new(),
                line: 0,
                context: Vec::new(),
                source: CrashSource::ExitCode,
            });
        }
        Self {
            at: None,
            exit_code,
            session_started_at: None,
            log_path: None,
            diagnoses,
            suspects,
            java: None,
            max_memory_mb: None,
            warnings: Vec::new(),
            exit_code_note: exit_code.and_then(explain_exit_code),
            scanned_files: inputs
                .iter()
                .filter_map(|input| {
                    input.path.as_ref().map(|path| ScannedFile {
                        kind: input.source,
                        path: path.clone(),
                    })
                })
                .collect(),
        }
    }

    /// 把点名的 Mod 对到 `<工作目录>/mods` 里的文件，并入损坏线索命中行里的 jar。mods 目录不存在
    /// （从没装过 Mod）不是错误。
    pub(crate) async fn join_suspects(&mut self, working_dir: &Path) -> Result<()> {
        // 损坏的 jar 读不出 mod id，日志点不了它的名，所以点名为空时也要去 mods 目录认
        let corrupted = self
            .diagnoses
            .iter()
            .find(|clue| clue.category == CrashCategory::CorruptedJar);
        if self.suspects.is_empty() && corrupted.is_none() {
            return Ok(());
        }
        let mods_dir = working_dir.join("mods");
        let exists =
            tokio::fs::try_exists(&mods_dir)
                .await
                .map_err(|source| petalfall_base::Error::Io {
                    path: mods_dir.clone(),
                    source,
                })?;
        if !exists {
            return Ok(());
        }
        // 只拿 mod id 对文件名，用不到依赖，看哪一份描述文件都一样。
        let mods = scan_mods_dir(&mods_dir, ForgeDescriptor::default()).await?;
        for suspect in &mut self.suspects {
            suspect.file_name = file_for_mod_id(&mods, &suspect.mod_id);
        }
        if let Some(found) = corrupted.and_then(|clue| corrupted_mod_file(&clue.matched, &mods))
            && !self
                .suspects
                .iter()
                .any(|s| s.file_name.as_deref() == Some(found.file_name.as_str()))
        {
            // 命中行直接写着这个文件，比从日志措辞里捞出的 id 更确凿，也是一键尝试点名的那个
            self.suspects.insert(0, corrupted_suspect(found));
        }
        Ok(())
    }
}

/// 损坏线索的命中行对到已装文件：路径落在 mods 目录下，且文件名紧跟在路径分隔符之后。只认整段文件名：
/// 子串匹配会把 `pfbad-1.0.0.jar` 认成 `bad-1.0.0.jar`，玩家就照着无辜的 Mod 下手了。
fn corrupted_mod_file<'a>(matched: &str, mods: &'a [InstalledMod]) -> Option<&'a InstalledMod> {
    let line = matched.replace('\\', "/").to_ascii_lowercase();
    if !line.contains("/mods/") {
        return None;
    }
    mods.iter().find(|m| {
        let name = ledger_key(&m.file_name).to_ascii_lowercase();
        line.contains(&format!("/{name}"))
    })
}

/// 损坏的 jar 通常没有元数据，这时拿去掉后缀的文件名当名字：界面按 `file_name` 对文件，
/// 只有文件后来不在了才显示它。
fn corrupted_suspect(found: &InstalledMod) -> CrashSuspect {
    let enabled_name = ledger_key(&found.file_name);
    let mod_id = match &found.metadata {
        Some(meta) => meta.mod_id.clone(),
        None => enabled_name
            .strip_suffix(".jar")
            .unwrap_or(enabled_name)
            .to_owned(),
    };
    CrashSuspect {
        mod_id,
        file_name: Some(found.file_name.clone()),
    }
}

/// 拿 mod id 找磁盘文件：先认 jar 里声明的 mod id，没有元数据的 jar 再按文件名惯例认。
fn file_for_mod_id(mods: &[InstalledMod], mod_id: &str) -> Option<String> {
    mods.iter()
        .find(|m| {
            m.metadata
                .as_ref()
                .is_some_and(|meta| meta.mod_id.eq_ignore_ascii_case(mod_id))
        })
        .or_else(|| {
            mods.iter()
                .find(|m| m.metadata.is_none() && file_name_matches_mod_id(&m.file_name, mod_id))
        })
        .map(|m| m.file_name.clone())
}

/// 文件名是否以该 mod id 起头且后接分隔符（忽略大小写与 `.jar` / `.disabled` 后缀）。只认前缀加分隔符：
/// `api` 若能匹配 `fabric-api-*.jar`，玩家就会照着一个错误的文件下手。
fn file_name_matches_mod_id(file_name: &str, mod_id: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    let stem = lower.strip_suffix(".disabled").unwrap_or(&lower);
    let stem = stem.strip_suffix(".jar").unwrap_or(stem);
    let Some(rest) = stem.strip_prefix(&mod_id.to_ascii_lowercase()) else {
        return false;
    };
    rest.is_empty() || rest.starts_with(['-', '_', '+', '.', ' '])
}

/// 读会话日志尾部供诊断。`game_end` 是游戏这一局的输出在日志里的终点：退出后命令的输出从那里接着写，命令输出
/// 多时会把游戏自己的崩溃行挤出读取范围，所以只读到它为止；没有接着写的内容时为 `None`，读到文件末尾。
pub(crate) async fn read_tail_for_diagnosis(path: &Path, game_end: Option<u64>) -> Result<LogTail> {
    Ok(match game_end {
        Some(end) => read_log_tail_before(path, end, CRASH_LOG_TAIL_BYTES, usize::MAX).await?,
        None => read_log_tail(path, CRASH_LOG_TAIL_BYTES, usize::MAX).await?,
    })
}

/// 文件修改时间的 Unix 毫秒。早于 1970 年的时间戳（文件系统或复制工具写坏的）按 0 算，它必然早于
/// 任何一次会话，结论与「不是这一次写的」一致。
fn modified_millis(meta: &std::fs::Metadata, path: &Path) -> Result<u64> {
    let modified = meta
        .modified()
        .map_err(|source| petalfall_base::Error::Io {
            path: path.to_path_buf(),
            source,
        })?;
    Ok(modified.duration_since(UNIX_EPOCH).map_or(0, |elapsed| {
        u64::try_from(elapsed.as_millis()).expect("毫秒数在 u64 范围内")
    }))
}

/// 读元数据；不存在为 `None`。
async fn metadata_if_exists(path: &Path) -> Result<Option<std::fs::Metadata>> {
    match tokio::fs::metadata(path).await {
        Ok(meta) => Ok(Some(meta)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(petalfall_base::Error::Io {
            path: path.to_path_buf(),
            source,
        }
        .into()),
    }
}

/// 找这一次会话留下的 hs_err。两份文件各找各的：一份找不了不该连累另一份已经找到的。
///
/// 只认工作目录下文件名里 pid 与这次进程一致的那份：JVM 不会覆盖别的 pid 的旧文件，工作目录里
/// 常年躺着几份往日的 hs_err。pid 会被系统复用，所以还要求修改时间不早于会话开始。JVM 写不了工作目录时
/// 会退到系统临时目录，那里不扫：临时目录是所有程序共用的，按 pid 认很容易认错。pid 未知时不找，
/// 文件不存在不是错误。
pub(crate) async fn find_hs_err(
    working_dir: &Path,
    pid: Option<u32>,
    session_started_at: u64,
) -> Result<Option<PathBuf>> {
    let Some(pid) = pid else {
        return Ok(None);
    };
    let path = working_dir.join(format!("hs_err_pid{pid}.log"));
    let found = match metadata_if_exists(&path).await? {
        Some(meta) => {
            meta.is_file()
                && modified_millis(&meta, &path)?
                    >= session_started_at.saturating_sub(MTIME_SLACK_MS)
        }
        None => false,
    };
    Ok(found.then_some(path))
}

/// 找这一次会话留下的崩溃报告：`crash-reports/` 下会话开始后写下的最新一份。目录不存在不是错误。
pub(crate) async fn find_crash_report(
    working_dir: &Path,
    session_started_at: u64,
) -> Result<Option<PathBuf>> {
    let since = session_started_at.saturating_sub(MTIME_SLACK_MS);
    let dir = working_dir.join(CRASH_REPORTS_DIR);
    let mut entries = match tokio::fs::read_dir(&dir).await {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(petalfall_base::Error::Io { path: dir, source }.into()),
    };
    let io_err = |source| petalfall_base::Error::Io {
        path: dir.clone(),
        source,
    };
    let mut newest: Option<(u64, PathBuf)> = None;
    while let Some(entry) = entries.next_entry().await.map_err(io_err)? {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !(name.starts_with("crash-") && name.ends_with(".txt")) {
            continue;
        }
        let path = entry.path();
        let meta = entry
            .metadata()
            .await
            .map_err(|source| petalfall_base::Error::Io {
                path: path.clone(),
                source,
            })?;
        if !meta.is_file() {
            continue;
        }
        let modified = modified_millis(&meta, &path)?;
        if modified >= since && newest.as_ref().is_none_or(|(best, _)| modified > *best) {
            newest = Some((modified, path));
        }
    }
    Ok(newest.map(|(_, path)| path))
}

/// 读 hs_err 或崩溃报告的开头供诊断。它们由 JVM 与游戏按系统默认编码写，可能不是 UTF-8，按有损解码读。
///
/// 读出就遮掉访问令牌：hs_err 开头摘要的 `Command Line:` 一行在扫描范围里，线索的命中行与上下文取自这段文字，
/// 还会存进崩溃报告文件。磁盘上 JVM 写的原文件不动。
pub(crate) async fn read_head_for_diagnosis(path: &Path) -> Result<String> {
    let io_err = |source| petalfall_base::Error::Io {
        path: path.to_path_buf(),
        source,
    };
    let file = tokio::fs::File::open(path).await.map_err(io_err)?;
    let mut bytes = Vec::new();
    file.take(CRASH_FILE_HEAD_BYTES)
        .read_to_end(&mut bytes)
        .await
        .map_err(io_err)?;
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    redact_access_tokens(&mut text);
    Ok(text)
}

fn crash_report_path(version_dir: &Path) -> PathBuf {
    version_dir
        .join(petalfall_instance::PETALFALL_META_DIR)
        .join(CRASH_REPORT_FILE)
}

#[derive(Serialize, Deserialize)]
struct CrashReportFile<R = WithAddedWarnings<CrashReport>> {
    format: u32,
    report: R,
}

impl RecordsLaunchWarnings for CrashReport {
    fn launch_warnings(&mut self) -> &mut Vec<LaunchWarning> {
        &mut self.warnings
    }
}

/// 列表只要崩溃时刻：只反序列化这一项，不把线索与上下文行整份建出来。
#[derive(Deserialize)]
struct CrashMoment {
    at: Option<u64>,
}

/// 读实例目录里的崩溃报告文件；没有为 `None`，格式版本不认识报 [`CoreError::RecordFormatUnknown`]。
async fn load_crash_file<R: serde::de::DeserializeOwned>(version_dir: &Path) -> Result<Option<R>> {
    let path = crash_report_path(version_dir);
    let bytes = match tokio::fs::read(&path).await {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(petalfall_base::Error::Io { path, source }.into()),
    };
    let file: CrashReportFile<R> =
        serde_json::from_slice(&bytes).map_err(|source| petalfall_instance::Error::Json {
            context: "崩溃报告",
            path: path.clone(),
            source,
        })?;
    if !READABLE_FORMATS.contains(&file.format) {
        return Err(CoreError::RecordFormatUnknown {
            path,
            source: UnknownRecordFormat {
                record: RecordKind::CrashReport,
                found: file.format,
                supported: READABLE_FORMATS,
            },
        });
    }
    Ok(Some(file.report))
}

/// 该实例最近一次崩溃的时刻（Unix 毫秒）；没崩溃过为 `None`。调用方负责先校验实例目录。
pub(crate) async fn last_crash_at(version_dir: &Path) -> Result<Option<u64>> {
    Ok(load_crash_file::<CrashMoment>(version_dir)
        .await?
        .and_then(|moment| moment.at))
}

/// 覆盖保存实例最近一次的崩溃报告。
pub(crate) async fn save_crash_report(version_dir: &Path, report: &CrashReport) -> Result<()> {
    let path = crash_report_path(version_dir);
    let mut stored = report.clone();
    stored.log_path = None;
    stored.exit_code_note = None;
    stored
        .scanned_files
        .retain(|file| file.kind != CrashSource::SessionLog);
    for file in &mut stored.scanned_files {
        if let Ok(relative) = Path::new(&file.path).strip_prefix(version_dir) {
            file.path = relative.display().to_string();
        }
    }
    let bytes = serde_json::to_vec_pretty(&CrashReportFile {
        format: CRASH_REPORT_FORMAT,
        report: WithAddedWarnings::store(stored),
    })
    .map_err(|source| petalfall_instance::Error::Json {
        context: "崩溃报告",
        path: path.clone(),
        source,
    })?;
    petalfall_base::fs::atomic_write(&path, &bytes).await?;
    Ok(())
}

/// 最近一次启动的日志。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LaunchLog {
    pub path: String,
    pub started_at: u64,
    /// 最后至多 [`LAUNCH_LOG_MAX_LINES`] 行。
    pub lines: Vec<LogEntry>,
    /// 更早被省略的行数。
    pub omitted: u64,
    /// 会话结局；会话还在进行或中途中断时为 `None`。
    pub ended: Option<SessionEnded>,
}

// 读崩溃记录与日志前的实例目录一律经 existing_instance_dir：它先拦下带路径成分的 id（否则
// `..\..\某目录` 能读出游戏目录之外的文件），再要求目录存在——对不存在的实例回「没有记录」会把
// 拼错的 id 伪装成正常的空状态。
impl Petalfall {
    /// 该实例最近一次的崩溃报告；从没崩溃过为 `None`。
    pub async fn last_crash(&self, version_id: &str) -> Result<Option<CrashReport>> {
        let version_dir = self.existing_instance_dir(version_id).await?;
        let Some(stored) = load_crash_file::<WithAddedWarnings<CrashReport>>(&version_dir).await?
        else {
            return Ok(None);
        };
        let mut report = stored.restore();
        for file in &mut report.scanned_files {
            if Path::new(&file.path).is_relative() {
                file.path = version_dir.join(&file.path).display().to_string();
            }
        }
        if let Some(started_at) = report.session_started_at {
            report.log_path = session_log_path(&logs_dir(&version_dir), started_at)
                .await?
                .map(|p| p.display().to_string());
        }
        if let Some(path) = &report.log_path {
            report.scanned_files.insert(
                0,
                ScannedFile {
                    kind: CrashSource::SessionLog,
                    path: path.clone(),
                },
            );
        }
        report.exit_code_note = report.exit_code.and_then(explain_exit_code);
        // 现在存下的报告取自遮过的文字，旧版本存下的没有：命中行、上下文与从中提取的信息都要再遮一遍。
        for clue in &mut report.diagnoses {
            redact_access_tokens(&mut clue.matched);
            clue.context.iter_mut().for_each(redact_access_tokens);
            if let Some(detail) = clue.detail.as_mut() {
                redact_access_tokens(detail);
            }
        }
        Ok(Some(report))
    }

    /// 诊断一段日志文本（如玩家粘贴的崩溃报告），点名的 Mod 对到该实例当前的 mods 目录。不保存。
    pub async fn diagnose_crash(&self, version_id: &str, log_text: &str) -> Result<CrashReport> {
        let working_dir = self.resolve_working_dir(version_id).await?.working_dir;
        // 粘贴的文本不是磁盘上的文件，没有路径，也没有退出码。
        let input = ScanInput::numbered(CrashSource::SessionLog, None, log_text);
        let mut report = CrashReport::from_sources(&[input], None);
        report.join_suspects(&working_dir).await?;
        Ok(report)
    }

    /// 该实例最近一次启动的日志；从没启动过为 `None`。
    pub async fn last_launch_log(&self, version_id: &str) -> Result<Option<LaunchLog>> {
        let Some(path) = self.launch_log_path(version_id, None).await? else {
            return Ok(None);
        };
        Ok(Some(read_launch_log(&path).await?))
    }

    /// 该实例保留着的各局启动日志，新的在前；从没启动过为空。
    pub async fn launch_sessions(&self, version_id: &str) -> Result<Vec<SessionSummary>> {
        let version_dir = self.existing_instance_dir(version_id).await?;
        Ok(list_sessions(&logs_dir(&version_dir)).await?)
    }

    /// 该实例开始于 `started_at` 的那一局的启动日志；已被轮换淘汰为 `None`。
    pub async fn launch_log(&self, version_id: &str, started_at: u64) -> Result<Option<LaunchLog>> {
        let Some(path) = self.launch_log_path(version_id, Some(started_at)).await? else {
            return Ok(None);
        };
        Ok(Some(read_launch_log(&path).await?))
    }

    /// 某一局启动日志的文件：`started_at` 为 `None` 时是最近一次启动的 `latest.log`。文件已不在（从没启动过，
    /// 或那一局已被轮换淘汰）为 `None`。
    pub async fn launch_log_path(
        &self,
        version_id: &str,
        started_at: Option<u64>,
    ) -> Result<Option<PathBuf>> {
        let logs = logs_dir(&self.existing_instance_dir(version_id).await?);
        if let Some(started_at) = started_at {
            return Ok(session_log_path(&logs, started_at).await?);
        }
        let path = logs.join(LATEST_LOG);
        let exists =
            tokio::fs::try_exists(&path)
                .await
                .map_err(|source| petalfall_base::Error::Io {
                    path: path.clone(),
                    source,
                })?;
        Ok(exists.then_some(path))
    }
}

/// 日志页读一局日志：末尾至多 [`LAUNCH_LOG_MAX_LINES`] 行。
async fn read_launch_log(path: &Path) -> Result<LaunchLog> {
    let tail = read_log_tail(path, LAUNCH_LOG_TAIL_BYTES, LAUNCH_LOG_MAX_LINES).await?;
    Ok(LaunchLog {
        path: tail.path.display().to_string(),
        started_at: tail.started_at,
        omitted: tail.omitted(),
        ended: tail.ended,
        lines: tail.entries,
    })
}

#[cfg(test)]
mod tests;
