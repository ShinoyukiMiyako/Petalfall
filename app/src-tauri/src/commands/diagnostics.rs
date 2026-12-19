//! 诊断：最近一次崩溃报告、保留着的各局启动日志、导出诊断包，以及前端自己的诊断日志。

use std::future::Future;
use std::path::PathBuf;

use petalfall_core::{
    CrashReport, DiagnosticBundleOutcome, DiagnosticBundleRequest, HostFacts, LaunchLog,
    SessionEnded, SessionSummary,
};
use serde::Serialize;
use serde_json::{json, Map, Value};
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::commands::error::code;
use crate::commands::instances::{check_export_dest, invalid_field, ExportedFiles};
use crate::commands::launch::LogLineDto;
use crate::commands::CommandError;
use crate::facade::Facade;

/// 最近一次启动日志。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LaunchLogDto {
    pub path: String,
    /// 会话开始的 Unix 毫秒。
    pub started_at: u64,
    /// 最后至多 5000 行，按时间顺序。
    pub lines: Vec<LogLineDto>,
    /// 更早被省略的行数。
    pub omitted: u64,
    /// 会话结局；会话还在进行、或启动器在会话中途退出时为 `null`。
    pub ended: Option<SessionEnded>,
}

impl From<LaunchLog> for LaunchLogDto {
    fn from(log: LaunchLog) -> Self {
        let LaunchLog {
            path,
            started_at,
            lines,
            omitted,
            ended,
        } = log;
        Self {
            path,
            started_at,
            lines: lines
                .into_iter()
                .map(|entry| LogLineDto {
                    at: entry.at,
                    source: entry.source,
                    level: entry.display_level(),
                    text: entry.text,
                })
                .collect(),
            omitted,
            ended,
        }
    }
}

/// 该实例最近一次的崩溃报告；从没崩溃过为 `null`。
#[tauri::command]
pub async fn last_crash(
    version_id: String,
    facade: State<'_, Facade>,
) -> Result<Option<CrashReport>, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall.last_crash(&version_id).await?)
}

/// 该实例最近一次启动的日志；从没启动过为 `null`。
#[tauri::command]
pub async fn last_launch_log(
    version_id: String,
    facade: State<'_, Facade>,
) -> Result<Option<LaunchLogDto>, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall
        .last_launch_log(&version_id)
        .await?
        .map(Into::into))
}

/// 保留着的一局启动日志。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct LaunchSessionDto {
    /// 会话开始的 Unix 毫秒，读这一局的日志凭它指定。
    pub started_at: u64,
    /// 会话结局；会话还在进行、或启动器在会话中途退出时为 `null`。
    pub ended: Option<SessionEnded>,
    /// 这一局是不是 `last_launch_log` 读的 `latest.log`。
    pub latest: bool,
}

impl From<SessionSummary> for LaunchSessionDto {
    fn from(summary: SessionSummary) -> Self {
        Self {
            started_at: summary.started_at,
            ended: summary.ended,
            latest: summary.latest,
        }
    }
}

/// 该实例保留着的各局启动日志，新的在前；`latest.log` 在列时排第一、`latest` 为 true，它不存在或头部读不懂时
/// 不列，第一项就是一份归档。从没启动过为空数组。
#[tauri::command]
pub async fn list_launch_logs(
    version_id: String,
    facade: State<'_, Facade>,
) -> Result<Vec<LaunchSessionDto>, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall
        .launch_sessions(&version_id)
        .await?
        .into_iter()
        .map(Into::into)
        .collect())
}

/// 该实例开始于 `started_at` 的那一局的启动日志，形状同 `last_launch_log`；那一局已被轮换淘汰为 `null`。
#[tauri::command]
pub async fn launch_log(
    version_id: String,
    started_at: u64,
    facade: State<'_, Facade>,
) -> Result<Option<LaunchLogDto>, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall
        .launch_log(&version_id, started_at)
        .await?
        .map(Into::into))
}

/// 在资源管理器里定位并选中一局启动日志：`started_at` 为 `null` 时是最近一次启动的那份。文件已不在报
/// `invalid_argument`（detail.reason 为 `launch_log_missing`），系统打不开报 `open_failed`。
#[tauri::command]
pub async fn reveal_launch_log(
    app: AppHandle,
    version_id: String,
    started_at: Option<u64>,
    facade: State<'_, Facade>,
) -> Result<(), CommandError> {
    let path = launch_log_target(&facade, &version_id, started_at).await?;
    tracing::info!(path = %path.display(), "在文件管理器里定位启动日志");
    app.opener().reveal_item_in_dir(&path).map_err(|err| {
        tracing::warn!(path = %path.display(), error = %err, "在文件管理器里定位启动日志失败");
        CommandError::new(code::OPEN_FAILED, format!("打开所在文件夹失败：{err}"))
            .with_detail(json!({ "path": path.display().to_string() }))
    })
}

/// 路径只按实例 id 与开始时刻在实例的会话日志目录里解析，前端不传路径。
async fn launch_log_target(
    facade: &Facade,
    version_id: &str,
    started_at: Option<u64>,
) -> Result<PathBuf, CommandError> {
    let petalfall = facade.snapshot().await;
    petalfall
        .launch_log_path(version_id, started_at)
        .await?
        .ok_or_else(|| {
            invalid_field(
                "started_at",
                "launch_log_missing",
                "该次启动的日志已不再保留",
            )
        })
}

/// 导出诊断包的结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiagnosticBundleDto {
    pub path: String,
    pub size_bytes: u64,
    /// 没能收进包的内容，每条一句，已脱敏；全部收齐时为空。
    pub skipped: Vec<String>,
}

impl From<DiagnosticBundleOutcome> for DiagnosticBundleDto {
    fn from(outcome: DiagnosticBundleOutcome) -> Self {
        Self {
            path: outcome.path.display().to_string(),
            size_bytes: outcome.size_bytes,
            skipped: outcome.skipped,
        }
    }
}

/// 把诊断信息脱敏后打包写到 dest（保存对话框选定的 .zip，已存在则覆盖）；version_id 为 null 时只收落樱自身。
/// 先校验 dest（check_export_dest），再采外壳才有的环境（WebView2 版本、显卡），取门面快照导出，写成的路径记进 ExportedFiles。
#[tauri::command]
pub async fn export_diagnostic_bundle(
    app: AppHandle,
    version_id: Option<String>,
    dest: String,
    facade: State<'_, Facade>,
    exports: State<'_, ExportedFiles>,
) -> Result<DiagnosticBundleDto, CommandError> {
    export_diagnostic_bundle_with(&facade, &exports, version_id, &dest, host_facts(&app)).await
}

/// `host` 是还没开始的采集：future 在 await 之前不跑，dest 不合法时显卡也不必枚举。
pub(crate) async fn export_diagnostic_bundle_with(
    facade: &Facade,
    exports: &ExportedFiles,
    version_id: Option<String>,
    dest: &str,
    host: impl Future<Output = HostFacts>,
) -> Result<DiagnosticBundleDto, CommandError> {
    let dest = check_export_dest(dest)?;
    let host = host.await;
    let petalfall = facade.snapshot().await;
    let request = DiagnosticBundleRequest {
        instance_id: version_id,
        dest,
        launcher_logs_dir: petalfall.data_dir().join(crate::logging::LOGS_DIR),
        host,
    };
    let outcome = petalfall.export_diagnostic_bundle(request).await?;
    // 成功通知上的「打开所在文件夹」要定位它
    exports.record(&outcome.path);
    Ok(outcome.into())
}

/// 只有外壳拿得到的环境。拿不到的项放错误原文，由门面写进 summary 并记为未收入，不让整次导出失败。
async fn host_facts(app: &AppHandle) -> HostFacts {
    let gpus = match tokio::task::spawn_blocking(crate::gpu::enumerate).await {
        Ok(Ok(summary)) => Ok(summary.adapters.iter().map(gpu_line).collect()),
        Ok(Err(err)) => Err(err.to_string()),
        Err(err) => Err(err.to_string()),
    };
    HostFacts {
        app_version: app.package_info().version.to_string(),
        webview2: tauri::webview_version().map_err(|err| err.to_string()),
        gpus,
    }
}

/// 「名称 · 显存 N MB」，Windows 按偏好挑中的再标出来。
fn gpu_line(adapter: &crate::gpu::GpuAdapter) -> String {
    let mut line = format!(
        "{} · 显存 {} MB",
        adapter.name, adapter.dedicated_video_memory_mb
    );
    if adapter.high_performance {
        line.push_str(" · 高性能首选");
    }
    if adapter.power_saving {
        line.push_str(" · 省电首选");
    }
    line
}

/// 前端诊断日志的级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiagnosticLevel {
    Debug,
    Info,
    Warn,
    Error,
}

impl DiagnosticLevel {
    fn parse(level: &str) -> Option<Self> {
        match level {
            "debug" => Some(Self::Debug),
            "info" => Some(Self::Info),
            "warn" => Some(Self::Warn),
            "error" => Some(Self::Error),
            _ => None,
        }
    }
}

/// 把前端的一条诊断写进启动器日志文件（花瓣降级、材质回落统计之类）；不弹任何界面。
///
/// target 固定为 `petalfall::frontend`：默认过滤只收 petalfall 开头的 info，用 `RUST_LOG` 也能单独调它的级别。
#[tauri::command]
pub async fn log_diagnostic(
    level: String,
    message: String,
    fields: Map<String, Value>,
) -> Result<(), CommandError> {
    let parsed = DiagnosticLevel::parse(&level).ok_or_else(|| {
        CommandError::invalid_argument(format!(
            "诊断日志级别 {level} 无效，只支持 debug / info / warn / error"
        ))
        .with_detail(json!({ "level": level }))
    })?;
    write_diagnostic(parsed, &message, &Value::Object(fields));
    Ok(())
}

fn write_diagnostic(level: DiagnosticLevel, message: &str, fields: &Value) {
    match level {
        DiagnosticLevel::Debug => {
            tracing::debug!(target: "petalfall::frontend", %fields, "{message}")
        }
        DiagnosticLevel::Info => {
            tracing::info!(target: "petalfall::frontend", %fields, "{message}")
        }
        DiagnosticLevel::Warn => {
            tracing::warn!(target: "petalfall::frontend", %fields, "{message}")
        }
        DiagnosticLevel::Error => {
            tracing::error!(target: "petalfall::frontend", %fields, "{message}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use petalfall_core::{LauncherLevel, LogEntry, LogSource, SessionOutcome};

    #[test]
    fn diagnostic_levels_are_exactly_the_four_names() {
        assert_eq!(
            DiagnosticLevel::parse("debug"),
            Some(DiagnosticLevel::Debug)
        );
        assert_eq!(DiagnosticLevel::parse("info"), Some(DiagnosticLevel::Info));
        assert_eq!(DiagnosticLevel::parse("warn"), Some(DiagnosticLevel::Warn));
        assert_eq!(
            DiagnosticLevel::parse("error"),
            Some(DiagnosticLevel::Error)
        );
        for bad in ["", "WARN", "warning", "trace", "fatal"] {
            assert_eq!(DiagnosticLevel::parse(bad), None, "{bad}");
        }
    }

    #[tokio::test]
    async fn bad_level_is_an_invalid_argument() {
        let err = log_diagnostic("loud".into(), "x".into(), Map::new())
            .await
            .unwrap_err();
        assert_eq!(err.code, "invalid_argument");
        assert_eq!(err.detail, Some(json!({ "level": "loud" })));
        assert!(
            log_diagnostic("info".into(), "petals off".into(), Map::new())
                .await
                .is_ok()
        );
    }

    /// last_crash 直接返回门面的 CrashReport，没有 DTO：这里钉住前端读的 JSON 字段名与取值形状。
    #[test]
    fn crash_report_json_carries_sources_scanned_files_and_exit_code_note() {
        use petalfall_core::{
            CrashCategory, CrashClue, CrashReport, CrashSource, ExitCodeKind, ExitCodeNote,
            LaunchWarning, ScannedFile,
        };
        let report = CrashReport {
            at: Some(2_000),
            exit_code: Some(-1_073_741_819),
            session_started_at: Some(1_000),
            log_path: Some(r"E:\mc\logs\latest.log".into()),
            diagnoses: vec![
                CrashClue {
                    category: CrashCategory::IntelGraphicsDriver,
                    summary: "Intel 集成显卡驱动出错".into(),
                    advice: "更新驱动".into(),
                    detail: Some("ig9icd64.dll".into()),
                    matched: "# C  [ig9icd64.dll+0x57a41c]".into(),
                    line: 8,
                    context: vec!["# Problematic frame:".into()],
                    source: CrashSource::HsErr,
                },
                CrashClue {
                    category: CrashCategory::NativeCrash,
                    summary: "游戏进程异常退出".into(),
                    advice: "更新显卡驱动".into(),
                    detail: Some("0xC0000005".into()),
                    matched: String::new(),
                    line: 0,
                    context: Vec::new(),
                    source: CrashSource::ExitCode,
                },
            ],
            suspects: Vec::new(),
            java: None,
            max_memory_mb: Some(4096),
            warnings: vec![LaunchWarning::OnedriveFolder, LaunchWarning::JvmMaxTooLow],
            exit_code_note: Some(ExitCodeNote {
                code: -1_073_741_819,
                hex: "0xC0000005".into(),
                kind: ExitCodeKind::AccessViolation,
                summary: "访问冲突".into(),
            }),
            scanned_files: vec![
                ScannedFile {
                    kind: CrashSource::SessionLog,
                    path: r"E:\mc\logs\latest.log".into(),
                },
                ScannedFile {
                    kind: CrashSource::CrashReport,
                    path: r"E:\mc\crash-reports\crash-2026-10-29_19.04.12-client.txt".into(),
                },
                ScannedFile {
                    kind: CrashSource::HsErr,
                    path: r"E:\mc\hs_err_pid4242.log".into(),
                },
            ],
        };
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["diagnoses"][0]["source"], json!("hs_err"));
        assert_eq!(
            json["diagnoses"][0]["category"],
            json!("intel_graphics_driver")
        );
        assert_eq!(json["diagnoses"][1]["source"], json!("exit_code"));
        assert_eq!(json["diagnoses"][1]["category"], json!("native_crash"));
        assert_eq!(json["diagnoses"][1]["line"], json!(0));
        assert_eq!(json["diagnoses"][1]["matched"], json!(""));
        assert_eq!(
            json["exit_code_note"],
            json!({ "code": -1_073_741_819, "hex": "0xC0000005", "kind": "access_violation", "summary": "访问冲突" })
        );
        assert_eq!(
            json["scanned_files"],
            json!([
                { "kind": "session_log", "path": r"E:\mc\logs\latest.log" },
                { "kind": "crash_report", "path": r"E:\mc\crash-reports\crash-2026-10-29_19.04.12-client.txt" },
                { "kind": "hs_err", "path": r"E:\mc\hs_err_pid4242.log" }
            ])
        );
        assert_eq!(
            json["warnings"],
            json!(["onedrive_folder", "jvm_max_too_low"])
        );
        let mut fields: Vec<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        let mut expected = vec![
            "at",
            "diagnoses",
            "exit_code",
            "exit_code_note",
            "java",
            "log_path",
            "max_memory_mb",
            "scanned_files",
            "session_started_at",
            "suspects",
            "warnings",
        ];
        expected.sort_unstable();
        fields.sort_unstable();
        assert_eq!(fields, expected);
        // 表外的退出码没有说明，序列化为 null 而不是缺字段。
        let plain = CrashReport {
            exit_code_note: None,
            scanned_files: Vec::new(),
            ..report
        };
        let json = serde_json::to_value(&plain).unwrap();
        assert_eq!(json["exit_code_note"], serde_json::Value::Null);
        assert_eq!(json["scanned_files"], json!([]));
    }

    const TOKEN: &str = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ0ZXN0In0.c2lnbmF0dXJl";

    fn facade_at(dir: &std::path::Path) -> Facade {
        let config = petalfall_core::PetalfallConfig {
            game_directory: Some(dir.join(".minecraft")),
            ..petalfall_core::PetalfallConfig::default()
        };
        Facade::new(
            petalfall_core::Petalfall::open(config, dir.to_path_buf(), dir.join("config.json"))
                .unwrap(),
        )
    }

    async fn host() -> HostFacts {
        HostFacts {
            app_version: "1.0.0".into(),
            webview2: Ok("131.0.2903.70".into()),
            gpus: Ok(vec!["Test GPU · 显存 8192 MB · 高性能首选".into()]),
        }
    }

    #[test]
    fn diagnostic_bundle_dto_json_has_exactly_path_size_and_skipped() {
        let dto = DiagnosticBundleDto::from(DiagnosticBundleOutcome {
            path: std::path::PathBuf::from(r"E:\out\Petalfall-diagnostics.zip"),
            size_bytes: 2_516_582,
            entries: 4,
            redactions: petalfall_core::redact::RedactionStats::default(),
            skipped: vec!["launcher/logs：系统找不到指定的路径。 (os error 3)".into()],
        });
        assert_eq!(
            serde_json::to_value(&dto).unwrap(),
            json!({
                "path": r"E:\out\Petalfall-diagnostics.zip",
                "size_bytes": 2_516_582,
                "skipped": ["launcher/logs：系统找不到指定的路径。 (os error 3)"]
            })
        );
    }

    /// dest 不合法时报 invalid_argument，detail 指明字段与原因；不采集环境、不写任何文件、不记进导出白名单。
    #[tokio::test]
    async fn an_invalid_dest_is_rejected_before_anything_is_collected_or_written() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_at(dir.path());
        let exports = ExportedFiles::default();
        let txt = dir.path().join("diagnostics.txt").display().to_string();
        for (dest, reason) in [
            ("diagnostics.zip".to_owned(), "not_absolute"),
            (txt.clone(), "not_zip"),
        ] {
            let err = export_diagnostic_bundle_with(&facade, &exports, None, &dest, async {
                unreachable!("dest 不合法时不该采集环境")
            })
            .await
            .unwrap_err();
            assert_eq!(err.code, crate::commands::error::code::INVALID_ARGUMENT);
            assert_eq!(
                err.detail,
                Some(json!({ "field": "dest", "reason": reason })),
                "{dest}"
            );
        }
        assert!(!std::path::Path::new("diagnostics.zip").exists());
        assert!(!std::path::Path::new(&txt).exists());
    }

    /// 启动器日志取自 <数据目录>/logs；写成的包在 dest，出参与盘上一致，「打开所在文件夹」放行这条路径。
    #[tokio::test]
    async fn a_written_bundle_is_recorded_so_reveal_in_folder_accepts_it() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_at(dir.path());
        let exports = ExportedFiles::default();
        let logs = dir.path().join(crate::logging::LOGS_DIR);
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(
            logs.join("1798000000.log"),
            format!("INFO 启动参数 --accessToken {TOKEN} --version 1.21\n"),
        )
        .unwrap();
        let dest = dir.path().join("Petalfall-diagnostics.zip");
        let dest_text = dest.display().to_string();

        let dto = export_diagnostic_bundle_with(&facade, &exports, None, &dest_text, host())
            .await
            .unwrap();

        assert_eq!(dto.path, dest_text);
        assert_eq!(dto.size_bytes, std::fs::metadata(&dest).unwrap().len());
        let mut archive = zip::ZipArchive::new(std::fs::File::open(&dest).unwrap()).unwrap();
        let mut log = String::new();
        std::io::Read::read_to_string(
            &mut archive.by_name("launcher/logs/1798000000.log").unwrap(),
            &mut log,
        )
        .unwrap();
        assert!(log.contains("--accessToken <已隐藏>"), "{log}");
        assert!(!log.contains(TOKEN), "{log}");

        let elsewhere = dir.path().join("backups");
        assert_eq!(
            crate::commands::instances::reveal_target(&dto.path, &elsewhere, &exports).unwrap(),
            dest
        );
    }

    /// 选了不存在的实例：报 version_not_installed，dest 不存在，也不放行定位。
    #[tokio::test]
    async fn a_missing_instance_is_version_not_installed_and_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_at(dir.path());
        let exports = ExportedFiles::default();
        let dest = dir.path().join("Petalfall-diagnostics-gone.zip");
        let dest_text = dest.display().to_string();

        let err = export_diagnostic_bundle_with(
            &facade,
            &exports,
            Some("gone".into()),
            &dest_text,
            host(),
        )
        .await
        .unwrap_err();

        assert_eq!(
            err.code,
            crate::commands::error::code::VERSION_NOT_INSTALLED
        );
        assert!(!dest.exists());
        let refused = crate::commands::instances::reveal_target(
            &dest_text,
            &dir.path().join("backups"),
            &exports,
        )
        .unwrap_err();
        assert_eq!(
            refused.detail,
            Some(json!({ "field": "path", "reason": "not_launcher_output" }))
        );
    }

    #[test]
    fn gpu_lines_carry_memory_and_the_preferred_marks() {
        let adapter = |name: &str, high_performance, power_saving| crate::gpu::GpuAdapter {
            name: name.into(),
            vendor_id: 0x10DE,
            dedicated_video_memory_mb: 8192,
            high_performance,
            power_saving,
        };
        assert_eq!(
            gpu_line(&adapter("NVIDIA GeForce RTX 4060 Laptop GPU", true, false)),
            "NVIDIA GeForce RTX 4060 Laptop GPU · 显存 8192 MB · 高性能首选"
        );
        assert_eq!(
            gpu_line(&adapter("Intel(R) UHD Graphics", false, true)),
            "Intel(R) UHD Graphics · 显存 8192 MB · 省电首选"
        );
        assert_eq!(
            gpu_line(&adapter("AMD Radeon RX 7600", true, true)),
            "AMD Radeon RX 7600 · 显存 8192 MB · 高性能首选 · 省电首选"
        );
        assert_eq!(
            gpu_line(&adapter("Old GPU", false, false)),
            "Old GPU · 显存 8192 MB"
        );
    }

    /// 定位启动日志只在实例的会话日志目录里按开始时刻解析：最近一次是 latest.log，以前的是归档；轮换淘汰了的报
    /// launch_log_missing，不存在的实例照常报 version_not_installed。
    #[tokio::test]
    async fn launch_log_target_resolves_sessions_by_their_start() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_at(dir.path());
        let version_dir = dir.path().join(".minecraft/versions/1.21");
        std::fs::create_dir_all(&version_dir).unwrap();
        std::fs::write(
            version_dir.join("1.21.json"),
            r#"{"id":"1.21","type":"release","mainClass":"M"}"#,
        )
        .unwrap();
        let logs = version_dir
            .join(concat!(".", petalfall_base::app_slug!()))
            .join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let header = |started_at: u64| {
            format!(
                "# {}-launch-log 1\n# started_at {started_at}\n# instance 1.21\n",
                petalfall_base::app_slug!()
            )
        };
        std::fs::write(logs.join("1000.log"), header(1_000)).unwrap();
        std::fs::write(logs.join("latest.log"), header(2_000)).unwrap();

        assert_eq!(
            launch_log_target(&facade, "1.21", None).await.unwrap(),
            logs.join("latest.log")
        );
        assert_eq!(
            launch_log_target(&facade, "1.21", Some(1_000))
                .await
                .unwrap(),
            logs.join("1000.log")
        );
        let gone = launch_log_target(&facade, "1.21", Some(500))
            .await
            .unwrap_err();
        assert_eq!(gone.code, crate::commands::error::code::INVALID_ARGUMENT);
        assert_eq!(
            gone.detail,
            Some(json!({ "field": "started_at", "reason": "launch_log_missing" }))
        );
        let ghost = launch_log_target(&facade, "ghost", None).await.unwrap_err();
        assert_eq!(
            ghost.code,
            crate::commands::error::code::VERSION_NOT_INSTALLED
        );
    }

    #[test]
    fn launch_session_json_has_the_start_and_the_outcome() {
        let ended = LaunchSessionDto::from(SessionSummary {
            started_at: 1_000,
            ended: Some(SessionEnded {
                at: 2_000,
                outcome: SessionOutcome::Crashed,
            }),
            latest: false,
        });
        let running = LaunchSessionDto::from(SessionSummary {
            started_at: 3_000,
            ended: None,
            latest: true,
        });
        assert_eq!(
            serde_json::to_value([ended, running]).unwrap(),
            json!([
                { "started_at": 1_000, "ended": { "at": 2_000, "outcome": "crashed" }, "latest": false },
                { "started_at": 3_000, "ended": null, "latest": true }
            ])
        );
    }

    #[test]
    fn launch_log_lines_get_a_level_for_every_source() {
        let dto = LaunchLogDto::from(LaunchLog {
            path: "D:/mc/versions/1.21/.petalfall/logs/latest.log".into(),
            started_at: 1_000,
            lines: vec![
                LogEntry {
                    at: 1_010,
                    source: LogSource::Launcher,
                    level: Some(LauncherLevel::Warn),
                    text: "路径含中文".into(),
                },
                LogEntry {
                    at: 1_020,
                    source: LogSource::Game,
                    level: None,
                    text: "[main/ERROR]: boom".into(),
                },
            ],
            omitted: 7,
            ended: Some(SessionEnded {
                at: 2_000,
                outcome: SessionOutcome::Crashed,
            }),
        });
        assert_eq!(
            serde_json::to_value(&dto).unwrap(),
            json!({
                "path": "D:/mc/versions/1.21/.petalfall/logs/latest.log",
                "started_at": 1_000,
                "lines": [
                    { "at": 1_010, "source": "launcher", "level": "warn", "text": "路径含中文" },
                    { "at": 1_020, "source": "game", "level": "error", "text": "[main/ERROR]: boom" }
                ],
                "omitted": 7,
                "ended": { "at": 2_000, "outcome": "crashed" }
            })
        );
    }
}
