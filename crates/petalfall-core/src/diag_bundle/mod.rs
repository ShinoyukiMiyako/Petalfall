//! 导出诊断包：把排查要用的日志与本机信息脱敏后打成一个 zip，只写到调用方给的位置，不上传。
//! 包的布局、各条目的来源与上限、summary.txt 与 manifest.json 的写法见 docs/architecture.md 的「诊断包与分享前脱敏」。
//!
//! 收集与打包分两步：各收集器只把原文、summary 的节与未收入的项记进 [`BundleBuilder`]，脱敏、计数与压缩在最后
//! 一次做完，所以 summary 头部的计数行覆盖整个包，收集器也不必各自记得脱敏。

mod instance;
mod launcher;

use std::fmt;
use std::io::{SeekFrom, Write};
use std::path::{Path, PathBuf};

use petalfall_base::brand::APP_NAME;
use petalfall_launch::LaunchError;
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncSeekExt};

use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::redact::{REDACTION_RULES_VERSION, RedactionStats, Redactor};

/// manifest.json 的格式号。
pub const MANIFEST_FORMAT: u32 = 1;
/// 每个日志取末尾这么多字节。
pub(crate) const LOG_TAIL_BYTES: u64 = 4 * 1024 * 1024;
/// 每个崩溃文件取开头这么多字节。
pub(crate) const CRASH_FILE_HEAD_BYTES: u64 = 4 * 1024 * 1024;
/// 启动器日志与会话日志各收最新的几份。
pub(crate) const RECENT_LOGS: usize = 3;

const SUMMARY_ENTRY: &str = "summary.txt";
const MANIFEST_ENTRY: &str = "manifest.json";

/// summary.txt 头部的脱敏说明。
const REDACTION_NOTE: &str = "写入前已将以下信息替换为 <玩家名>、<用户名>、<IP> 等标记：访问令牌与其他令牌、玩家名与 UUID、外置登录的用户名与邮箱、Windows 用户名、计算机名、IP 地址、游戏内聊天。路径中的其他文字、服务器域名、实例与存档名称未做处理，分享前请检查。";

pub struct DiagnosticBundleRequest {
    /// 要收入的实例；None 时只收落樱自身。
    pub instance_id: Option<String>,
    /// 写到哪里：调用方已校验为绝对路径、扩展名 .zip；已存在则覆盖（保存对话框问过）。
    pub dest: PathBuf,
    /// 启动器日志目录 `<数据目录>/logs`（外壳 logging::LOGS_DIR）。
    pub launcher_logs_dir: PathBuf,
    pub host: HostFacts,
}

/// 只有外壳拿得到的环境信息。
pub struct HostFacts {
    /// tauri.conf.json 的版本号。
    pub app_version: String,
    /// `tauri::webview_version()`；拿不到时是错误原文。
    pub webview2: std::result::Result<String, String>,
    /// 每块显卡一行；枚举失败时是错误原文。
    pub gpus: std::result::Result<Vec<String>, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticBundleOutcome {
    pub path: PathBuf,
    pub size_bytes: u64,
    /// 包里的文件数，含 summary.txt 与 manifest.json。
    pub entries: usize,
    pub redactions: RedactionStats,
    /// 没能收入的内容，每条「条目或节名：原因」，已脱敏；与 summary.txt 的「未收入」一节相同。
    pub skipped: Vec<String>,
}

/// 收集阶段的暂存：只存原文，脱敏与压缩在 finish 里一次做完。
pub(crate) struct BundleBuilder {
    /// 包内路径与原文，按收入顺序。
    files: Vec<(String, String)>,
    /// summary.txt 的节：标题与各行。
    sections: Vec<(String, Vec<String>)>,
    /// 「条目或节名：原因」。
    skipped: Vec<String>,
}

impl BundleBuilder {
    pub(crate) fn new() -> Self {
        Self {
            files: Vec::new(),
            sections: Vec::new(),
            skipped: Vec::new(),
        }
    }

    /// 收入一个文本文件。path 是包内路径（ASCII、以 / 分隔、不以 / 开头）；重名是代码错误，直接 panic。
    pub(crate) fn add_file(&mut self, path: impl Into<String>, text: String) {
        let path = path.into();
        assert!(
            path != SUMMARY_ENTRY
                && path != MANIFEST_ENTRY
                && !self.files.iter().any(|(added, _)| *added == path),
            "诊断包里已有条目 {path}"
        );
        self.files.push((path, text));
    }

    /// summary.txt 的一节，按调用顺序排在固定头部之后。
    pub(crate) fn add_section(&mut self, title: &str, lines: Vec<String>) {
        self.sections.push((title.to_owned(), lines));
    }

    /// 记下没能收入的一项，并记一条 tracing::warn。what 写包内路径或节名；reason 是错误时传
    /// `petalfall_base::error_with_causes` 的结果，系统给的原因常在第二层。
    pub(crate) fn skip(&mut self, what: &str, reason: &dyn fmt::Display) {
        tracing::warn!(item = what, %reason, "诊断包有一项未能收入");
        self.skipped.push(format!("{what}：{reason}"));
    }

    /// 逐个文件、summary 的各节与未收入的各项脱敏并合计，写固定头部与 manifest.json，压成 zip。
    fn finish(mut self, redactor: &Redactor, meta: BundleMeta) -> Result<Packed> {
        let mut redactions = RedactionStats::default();
        for (_, text) in &mut self.files {
            redactions.merge(&redactor.redact(text));
        }
        for (_, lines) in &mut self.sections {
            for line in lines {
                redactions.merge(&redactor.redact(line));
            }
        }
        for entry in &mut self.skipped {
            redactions.merge(&redactor.redact(entry));
        }
        // 实例 id 是玩家起的名字，可能带着玩家名。
        let instance = meta.instance.map(|mut id| {
            redactions.merge(&redactor.redact(&mut id));
            id
        });

        let mut listed: Vec<String> = vec![SUMMARY_ENTRY.to_owned(), MANIFEST_ENTRY.to_owned()];
        listed.extend(self.files.iter().map(|(path, _)| path.clone()));
        let skipped_lines = if self.skipped.is_empty() {
            vec!["无".to_owned()]
        } else {
            self.skipped.clone()
        };
        self.add_section("未收入", skipped_lines);
        self.add_section("包内文件", listed);

        let summary = render_summary(
            &meta.created,
            instance.as_deref(),
            &redactions,
            &self.sections,
        );
        let created_at = u64::try_from(meta.created.timestamp_millis())
            .map_err(|_| LaunchError::ClockBeforeEpoch)?;
        let manifest = Manifest {
            format: MANIFEST_FORMAT,
            redaction_rules: REDACTION_RULES_VERSION,
            created_at,
            app_version: &meta.app_version,
            instance: instance.as_deref(),
            files: std::iter::once(SUMMARY_ENTRY)
                .chain(self.files.iter().map(|(path, _)| path.as_str()))
                .collect(),
            skipped: &self.skipped,
            redactions: &redactions,
        };
        let manifest = serde_json::to_string_pretty(&manifest).map_err(CoreError::JsonSerialize)?;

        let mut entries: Vec<(&str, &str)> = vec![
            (SUMMARY_ENTRY, summary.as_str()),
            (MANIFEST_ENTRY, manifest.as_str()),
        ];
        entries.extend(
            self.files
                .iter()
                .map(|(path, text)| (path.as_str(), text.as_str())),
        );
        let bytes = zip_in_memory(&entries);
        Ok(Packed {
            bytes,
            entries: entries.len(),
            redactions,
            skipped: self.skipped,
        })
    }
}

/// 收集阶段之外、写头部与 manifest.json 要的事实。
struct BundleMeta {
    created: chrono::DateTime<chrono::Local>,
    instance: Option<String>,
    app_version: String,
}

/// 打好、还没落盘的包。
struct Packed {
    bytes: Vec<u8>,
    entries: usize,
    redactions: RedactionStats,
    skipped: Vec<String>,
}

#[derive(Serialize)]
struct Manifest<'a> {
    format: u32,
    redaction_rules: u32,
    created_at: u64,
    app_version: &'a str,
    instance: Option<&'a str>,
    /// 不含 manifest.json 自己。
    files: Vec<&'a str>,
    skipped: &'a [String],
    redactions: &'a RedactionStats,
}

fn render_summary(
    created: &chrono::DateTime<chrono::Local>,
    instance: Option<&str>,
    redactions: &RedactionStats,
    sections: &[(String, Vec<String>)],
) -> String {
    let hidden = if redactions.total() == 0 {
        "无".to_owned()
    } else {
        redactions
            .iter()
            .map(|(kind, n)| format!("{} {n} 处", kind.label()))
            .collect::<Vec<_>>()
            .join(" · ")
    };
    let mut summary = format!(
        "{APP_NAME}诊断包\n生成时刻：{}\n实例：{}\n已隐藏：{hidden}\n{REDACTION_NOTE}\n",
        created.format("%Y-%m-%d %H:%M:%S %:z"),
        instance.unwrap_or("未选择实例"),
    );
    for (title, lines) in sections {
        summary.push_str(&format!("\n【{title}】\n"));
        for line in lines {
            summary.push_str(line);
            summary.push('\n');
        }
    }
    summary
}

/// 在内存里压 zip（Deflated）。
fn zip_in_memory(entries: &[(&str, &str)]) -> Vec<u8> {
    // 写进内存里的 Vec 不会有 IO 错误；条目重名已在 add_file 挡住。
    const IN_MEMORY: &str = "在内存里写 zip 不会失败";
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, text) in entries {
        zip.start_file(*name, options).expect(IN_MEMORY);
        zip.write_all(text.as_bytes()).expect(IN_MEMORY);
    }
    zip.finish().expect(IN_MEMORY).into_inner()
}

/// 读文件末尾至多 max_bytes，丢掉被截断的半行，有损 UTF-8 解码；截断时第一行写「[诊断包：此前的 N 字节已省略]」。
pub(crate) async fn read_tail_text(path: &Path, max_bytes: u64) -> Result<String> {
    let io_error = |source| {
        CoreError::from(petalfall_base::Error::Io {
            path: path.to_owned(),
            source,
        })
    };
    let mut file = tokio::fs::File::open(path).await.map_err(io_error)?;
    let len = file.metadata().await.map_err(io_error)?.len();
    if len <= max_bytes {
        let mut bytes = Vec::new();
        file.take(max_bytes)
            .read_to_end(&mut bytes)
            .await
            .map_err(io_error)?;
        return Ok(String::from_utf8_lossy(&bytes).into_owned());
    }
    // 多读截断点前的一个字节：它是换行时截断点正好落在行首，第一行是完整的。
    let start = len - max_bytes;
    file.seek(SeekFrom::Start(start - 1))
        .await
        .map_err(io_error)?;
    let mut bytes = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(io_error)?;
    let body = bytes
        .iter()
        .position(|&byte| byte == b'\n')
        .map_or(bytes.len(), |newline| newline + 1);
    let omitted = start - 1 + u64::try_from(body).expect("usize 放得进 u64");
    Ok(format!(
        "[诊断包：此前的 {omitted} 字节已省略]\n{}",
        String::from_utf8_lossy(&bytes[body..])
    ))
}

/// 读文件开头至多 max_bytes，有损 UTF-8 解码；截断时最后一行写「[诊断包：此后的 N 字节已省略]」。
pub(crate) async fn read_head_text(path: &Path, max_bytes: u64) -> Result<String> {
    let io_error = |source| {
        CoreError::from(petalfall_base::Error::Io {
            path: path.to_owned(),
            source,
        })
    };
    let file = tokio::fs::File::open(path).await.map_err(io_error)?;
    let len = file.metadata().await.map_err(io_error)?.len();
    let mut bytes = Vec::new();
    file.take(max_bytes)
        .read_to_end(&mut bytes)
        .await
        .map_err(io_error)?;
    let read = u64::try_from(bytes.len()).expect("usize 放得进 u64");
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if len > read {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&format!("[诊断包：此后的 {} 字节已省略]\n", len - read));
    }
    Ok(text)
}

impl Petalfall {
    /// 导出诊断包：按此刻的账户构造脱敏器，收集落樱自身与选定实例的部分，脱敏、压缩后原子写到 `request.dest`。
    ///
    /// 账户库读不出、实例不存在（[`CoreError::VersionNotInstalled`]）、序列化或写盘失败时整次失败，什么都不写；单个文件或
    /// 目录读不到只记进未收入，照常导出。
    pub async fn export_diagnostic_bundle(
        &self,
        request: DiagnosticBundleRequest,
    ) -> Result<DiagnosticBundleOutcome> {
        let redactor = self.redactor().await?;
        let selected = match &request.instance_id {
            Some(id) => Some((id.as_str(), self.existing_instance_dir(id).await?)),
            None => None,
        };

        let mut bundle = BundleBuilder::new();
        launcher::collect(self, &request, &mut bundle).await;
        if let Some((id, version_dir)) = &selected {
            instance::collect(self, id, version_dir, &mut bundle).await?;
        }

        let meta = BundleMeta {
            created: chrono::Local::now(),
            instance: request.instance_id.clone(),
            app_version: request.host.app_version.clone(),
        };
        // 最坏几十 MiB 的正则替换与压缩，不能占着异步线程。
        let packed = tokio::task::spawn_blocking(move || bundle.finish(&redactor, meta)).await??;
        petalfall_base::fs::atomic_write(&request.dest, &packed.bytes).await?;

        let size_bytes = u64::try_from(packed.bytes.len()).expect("usize 放得进 u64");
        tracing::info!(
            path = %request.dest.display(),
            size_bytes,
            entries = packed.entries,
            skipped = packed.skipped.len(),
            "已导出诊断包"
        );
        Ok(DiagnosticBundleOutcome {
            path: request.dest,
            size_bytes,
            entries: packed.entries,
            redactions: packed.redactions,
            skipped: packed.skipped,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;
    use crate::crashdiag::{CrashReport, CrashSource, ScannedFile, save_crash_report};
    use crate::instances::tests::{petalfall_at, vanilla_json, write_version};

    const TOKEN: &str = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ0ZXN0In0.c2lnbmF0dXJl";

    fn host() -> HostFacts {
        HostFacts {
            app_version: "1.0.0".into(),
            webview2: Ok("131.0.2903.70".into()),
            gpus: Ok(vec!["Test GPU · 显存 8192 MB".into()]),
        }
    }

    fn request(root: &Path, instance: Option<&str>) -> DiagnosticBundleRequest {
        DiagnosticBundleRequest {
            instance_id: instance.map(str::to_owned),
            dest: root.join("out").join("diagnostics.zip"),
            launcher_logs_dir: root.join("logs"),
            host: host(),
        }
    }

    /// 包里每个条目的名字与正文，按包内顺序。
    fn read_zip(path: &Path) -> Vec<(String, String)> {
        let mut archive = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
        (0..archive.len())
            .map(|index| {
                let mut entry = archive.by_index(index).unwrap();
                let mut text = String::new();
                entry.read_to_string(&mut text).unwrap();
                (entry.name().unwrap().into_owned(), text)
            })
            .collect()
    }

    fn entry<'a>(entries: &'a [(String, String)], name: &str) -> &'a str {
        &entries
            .iter()
            .find(|(entry, _)| entry == name)
            .unwrap_or_else(|| panic!("包里没有 {name}"))
            .1
    }

    #[tokio::test]
    async fn tail_drops_the_cut_half_line_and_says_how_much_was_left_out() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.log");
        std::fs::write(&path, "first line\nsecond line\nthird\n").unwrap();
        // 末尾 12 字节从 second line 的中间截开：那半行丢掉，省略数含被丢掉的半行。
        assert_eq!(
            read_tail_text(&path, 12).await.unwrap(),
            "[诊断包：此前的 23 字节已省略]\nthird\n"
        );
        // 截断点正好在行首：第一行完整保留。
        assert_eq!(
            read_tail_text(&path, 18).await.unwrap(),
            "[诊断包：此前的 11 字节已省略]\nsecond line\nthird\n"
        );
        assert_eq!(
            read_tail_text(&path, 64).await.unwrap(),
            "first line\nsecond line\nthird\n"
        );
    }

    #[tokio::test]
    async fn head_keeps_the_start_and_notes_the_rest_on_its_own_line() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("crash.txt");
        std::fs::write(&path, "line one\nline two\n").unwrap();
        assert_eq!(
            read_head_text(&path, 12).await.unwrap(),
            "line one\nlin\n[诊断包：此后的 6 字节已省略]\n"
        );
        assert_eq!(
            read_head_text(&path, 9).await.unwrap(),
            "line one\n[诊断包：此后的 9 字节已省略]\n"
        );
        assert_eq!(
            read_head_text(&path, 64).await.unwrap(),
            "line one\nline two\n"
        );
    }

    #[test]
    fn summary_says_nothing_was_hidden_when_no_rule_matched() {
        let summary = render_summary(&chrono::Local::now(), None, &RedactionStats::default(), &[]);
        assert!(
            summary.contains("\n实例：未选择实例\n已隐藏：无\n"),
            "{summary}"
        );
    }

    #[tokio::test]
    async fn export_writes_a_readable_zip_with_redacted_logs_and_a_matching_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let petalfall = petalfall_at(root);
        std::fs::create_dir_all(root.join("logs")).unwrap();
        std::fs::write(
            root.join("logs").join("1798000000.log"),
            format!("INFO 启动参数 --accessToken {TOKEN} --userType msa\n"),
        )
        .unwrap();
        let version_dir =
            write_version(&root.join(".minecraft"), "1.20.1", &vanilla_json("1.20.1"));
        let session_logs = petalfall_launch::logfile::logs_dir(&version_dir);
        std::fs::create_dir_all(&session_logs).unwrap();
        std::fs::write(session_logs.join("latest.log"), "[main/INFO]: Loading\n").unwrap();

        let outcome = petalfall
            .export_diagnostic_bundle(request(root, Some("1.20.1")))
            .await
            .unwrap();

        let dest = root.join("out").join("diagnostics.zip");
        assert_eq!(outcome.path, dest);
        assert_eq!(outcome.size_bytes, std::fs::metadata(&dest).unwrap().len());
        assert_eq!(outcome.entries, 6);
        assert_eq!(outcome.skipped, Vec::<String>::new());
        assert_eq!(
            outcome
                .redactions
                .count(crate::redact::RedactionKind::AccessToken),
            1
        );

        let entries = read_zip(&dest);
        let names: Vec<&str> = entries.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            [
                "summary.txt",
                "manifest.json",
                "launcher/logs/1798000000.log",
                "instance/session-logs/latest.log",
                "instance/settings.json",
                "instance/mods.txt",
            ]
        );
        assert_eq!(
            entry(&entries, "launcher/logs/1798000000.log"),
            "INFO 启动参数 --accessToken <已隐藏> --userType msa\n"
        );
        assert_eq!(
            entry(&entries, "instance/session-logs/latest.log"),
            "[main/INFO]: Loading\n"
        );

        let manifest: serde_json::Value =
            serde_json::from_str(entry(&entries, "manifest.json")).unwrap();
        assert_eq!(manifest["format"], 1);
        assert_eq!(manifest["redaction_rules"], 1);
        assert!(manifest["created_at"].as_u64().unwrap() > 1_700_000_000_000);
        assert_eq!(manifest["app_version"], "1.0.0");
        assert_eq!(manifest["instance"], "1.20.1");
        assert_eq!(
            manifest["files"],
            serde_json::json!([
                "summary.txt",
                "launcher/logs/1798000000.log",
                "instance/session-logs/latest.log",
                "instance/settings.json",
                "instance/mods.txt"
            ])
        );
        assert_eq!(manifest["skipped"], serde_json::json!([]));
        // 落樱一节写的是本机的系统数据目录，其中的用户目录计入 Windows 用户名，次数随机器而变；只钉访问令牌。
        assert_eq!(
            manifest["redactions"],
            serde_json::json!(outcome.redactions)
        );
        assert_eq!(manifest["redactions"]["access_token"], 1);

        let summary = entry(&entries, "summary.txt");
        let lines: Vec<&str> = summary.lines().collect();
        assert_eq!(lines[0], format!("{APP_NAME}诊断包"));
        assert!(lines[1].starts_with("生成时刻："), "{summary}");
        assert_eq!(lines[2], "实例：1.20.1");
        assert!(lines[3].starts_with("已隐藏：访问令牌 1 处"), "{summary}");
        assert_eq!(lines[4], REDACTION_NOTE);
        assert!(
            summary.ends_with(
                "\n【未收入】\n无\n\n【包内文件】\nsummary.txt\nmanifest.json\n\
                 launcher/logs/1798000000.log\ninstance/session-logs/latest.log\n\
                 instance/settings.json\ninstance/mods.txt\n"
            ),
            "{summary}"
        );
        assert!(!summary.contains(TOKEN));
    }

    /// 账户、会话日志与崩溃文件里的个人信息走完整条导出后，包里任何条目都不剩原文。
    #[tokio::test]
    async fn personal_information_in_logs_and_crash_files_is_gone_from_every_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let petalfall = petalfall_at(root);
        petalfall.add_offline_account("Shinobu_42", None).unwrap();
        let game_dir = root.join(".minecraft");
        let version_dir = write_version(&game_dir, "1.20.1", &vanilla_json("1.20.1"));
        let session_logs = petalfall_launch::logfile::logs_dir(&version_dir);
        std::fs::create_dir_all(&session_logs).unwrap();
        std::fs::write(
            session_logs.join("latest.log"),
            format!(
                "[19:04:10] [main/INFO]: Setting user: Shinobu_42\n\
                 [19:04:10] [main/INFO]: gameDir C:\\Users\\Shinobu Test\\AppData\\Roaming\\.minecraft\n\
                 [19:04:11] [main/INFO]: --accessToken {TOKEN} --userType msa\n\
                 [19:04:12] [Render thread/INFO]: Connecting to 203.0.113.7, 25565\n\
                 [19:04:13] [Render thread/INFO]: [CHAT] <Bob> hi\n"
            ),
        )
        .unwrap();
        let crash_txt = game_dir
            .join("crash-reports")
            .join("crash-2026-12-02_15.30.00-client.txt");
        std::fs::create_dir_all(crash_txt.parent().unwrap()).unwrap();
        std::fs::write(
            &crash_txt,
            "---- Minecraft Crash Report ----\nPlayer: Shinobu_42\n",
        )
        .unwrap();
        let report = CrashReport {
            at: Some(1_798_000_000_123),
            exit_code: Some(1),
            session_started_at: None,
            log_path: None,
            diagnoses: Vec::new(),
            suspects: Vec::new(),
            java: None,
            max_memory_mb: Some(4096),
            warnings: Vec::new(),
            exit_code_note: None,
            scanned_files: vec![ScannedFile {
                kind: CrashSource::CrashReport,
                path: crash_txt.display().to_string(),
            }],
        };
        save_crash_report(&version_dir, &report).await.unwrap();

        let outcome = petalfall
            .export_diagnostic_bundle(request(root, Some("1.20.1")))
            .await
            .unwrap();

        let entries = read_zip(&outcome.path);
        let names: Vec<&str> = entries.iter().map(|(name, _)| name.as_str()).collect();
        assert!(
            names.contains(&"instance/session-logs/latest.log")
                && names.contains(&"instance/crash-files/crash-2026-12-02_15.30.00-client.txt"),
            "{names:?}"
        );
        let everything: String = entries.iter().map(|(_, text)| text.as_str()).collect();
        for original in [
            "Shinobu_42",
            "Shinobu Test",
            "203.0.113.7",
            TOKEN,
            "<Bob> hi",
        ] {
            assert!(!everything.contains(original), "包里还有 {original}");
        }
        let manifest: serde_json::Value =
            serde_json::from_str(entry(&entries, "manifest.json")).unwrap();
        for kind in [
            "player_name",
            "os_user",
            "ip_address",
            "access_token",
            "chat",
        ] {
            assert!(
                manifest["redactions"][kind]
                    .as_u64()
                    .is_some_and(|count| count > 0),
                "{kind}：{}",
                manifest["redactions"]
            );
        }
    }

    #[tokio::test]
    async fn a_missing_instance_fails_the_export_and_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let err = petalfall_at(root)
            .export_diagnostic_bundle(request(root, Some("不存在")))
            .await
            .unwrap_err();
        assert!(
            matches!(&err, CoreError::VersionNotInstalled { id } if id == "不存在"),
            "{err:?}"
        );
        assert!(!root.join("out").join("diagnostics.zip").exists());
    }

    #[tokio::test]
    async fn a_missing_launcher_log_dir_is_listed_as_skipped_and_the_export_goes_on() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let outcome = petalfall_at(root)
            .export_diagnostic_bundle(request(root, None))
            .await
            .unwrap();
        assert_eq!(outcome.skipped.len(), 1, "{:?}", outcome.skipped);
        assert!(outcome.skipped[0].starts_with("launcher/logs："));
        assert_eq!(outcome.entries, 2);

        let entries = read_zip(&outcome.path);
        let manifest: serde_json::Value =
            serde_json::from_str(entry(&entries, "manifest.json")).unwrap();
        assert_eq!(manifest["instance"], serde_json::Value::Null);
        assert_eq!(manifest["skipped"], serde_json::json!(outcome.skipped));
        assert_eq!(
            manifest["redactions"],
            serde_json::json!(outcome.redactions)
        );
        let summary = entry(&entries, "summary.txt");
        assert!(
            summary.contains("\n实例：未选择实例\n已隐藏："),
            "{summary}"
        );
        assert!(
            summary.contains(&format!("\n【未收入】\n{}\n", outcome.skipped[0])),
            "{summary}"
        );
    }
}
