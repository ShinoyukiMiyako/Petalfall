//! 诊断包里选定实例的部分：summary.txt 的「本实例」一节、最新几份会话日志（并上最近一次崩溃那一局的）、最近一次
//! 崩溃报告与它扫描过的游戏崩溃文件、实例设置与 Mod 列表。

use std::path::Path;

use petalfall_base::error_with_causes;
use petalfall_instance::{
    FileFault, IncompleteKind, IncompleteMarker, IncompleteOutcome, LaunchHooks,
};
use petalfall_launch::logfile::{LATEST_LOG, logs_dir};
use petalfall_modpack::{PackFormat, SourceFormat};
use petalfall_version::LoaderInfo;
use serde::Serialize;

use super::{
    BundleBuilder, CRASH_FILE_HEAD_BYTES, LOG_TAIL_BYTES, RECENT_LOGS, read_head_text,
    read_tail_text,
};
use crate::crashdiag::{CrashReport, CrashSource};
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::instances::{InstanceSummary, InstanceVersion, Readable, broken_reason_text};
use crate::modpack::InstanceModpack;
use crate::mods::InstanceMod;

/// summary.txt 里这一节的标题。
const SECTION: &str = "本实例";
/// 会话日志在包里的目录。
const SESSION_LOGS_ENTRY: &str = "instance/session-logs";
const LAST_CRASH_ENTRY: &str = "instance/last-crash.json";
/// 崩溃报告扫描过的游戏崩溃文件在包里的目录。
const CRASH_FILES_ENTRY: &str = "instance/crash-files";
const SETTINGS_ENTRY: &str = "instance/settings.json";
const MODS_ENTRY: &str = "instance/mods.txt";
/// 与 summary.txt 头部的生成时刻同一写法。
const TIME_FORMAT: &str = "%Y-%m-%d %H:%M:%S %:z";

/// 收集选定实例的部分；读不到的一项记进未收入，不影响其余各项。序列化失败是代码错误，整次失败。
pub(super) async fn collect(
    petalfall: &Petalfall,
    id: &str,
    version_dir: &Path,
    bundle: &mut BundleBuilder,
) -> Result<()> {
    collect_overview(petalfall, id, bundle).await;
    // 崩溃报告先读：那一局的会话日志可能已被后来的几局挤出最新几份，排查要的正是它。
    let crash = match petalfall.last_crash(id).await {
        Ok(report) => report,
        Err(err) => {
            bundle.skip(LAST_CRASH_ENTRY, &error_with_causes(&err));
            None
        }
    };
    let crash_log = crash.as_ref().and_then(|report| {
        let path = Path::new(report.log_path.as_deref()?);
        Some(path.file_name()?.to_str()?.to_owned())
    });
    collect_session_logs(version_dir, crash_log, bundle).await;
    if let Some(report) = &crash {
        collect_crash(report, bundle).await?;
    }
    match petalfall.instance_settings(id).await {
        Ok(settings) => add_json(bundle, SETTINGS_ENTRY, &settings)?,
        Err(err) => bundle.skip(SETTINGS_ENTRY, &error_with_causes(&err)),
    }
    match petalfall.list_mods(id).await {
        Ok(mods) => bundle.add_file(MODS_ENTRY, mods_text(&mods)),
        Err(err) => bundle.skip(MODS_ENTRY, &error_with_causes(&err)),
    }
    Ok(())
}

/// 「本实例」一节，取自实例列表里的这一项：列表与实例页看到的是同一份判定。
async fn collect_overview(petalfall: &Petalfall, id: &str, bundle: &mut BundleBuilder) {
    match petalfall.list_instances().await {
        Ok(list) => match list.iter().find(|summary| summary.id == id) {
            Some(summary) => {
                let mut lines = overview_lines(summary);
                match petalfall.launch_hooks(id).await {
                    Ok(hooks) => lines.extend(hooks_lines(&hooks)),
                    Err(err) => lines.push(format!(
                        "启动前后命令：无法读取：{}",
                        error_with_causes(&err)
                    )),
                }
                bundle.add_section(SECTION, lines);
            }
            None => bundle.skip(SECTION, &"实例列表里没有这个实例"),
        },
        Err(err) => bundle.skip(SECTION, &error_with_causes(&err)),
    }
}

/// 启动前后命令与环境变量只写设没设、变量叫什么：命令原文可能带着令牌或私人路径，变量的值常是令牌，都不进包。
/// 命令执行时的输出在会话日志里。
fn hooks_lines(hooks: &LaunchHooks) -> Vec<String> {
    let pre_launch = match (&hooks.pre_launch, hooks.wait_pre_launch) {
        (None, _) => "未设置",
        (Some(_), true) => "已设置，等它执行完再启动",
        (Some(_), false) => "已设置，不等它执行完",
    };
    let post_exit = if hooks.post_exit.is_some() {
        "已设置"
    } else {
        "未设置"
    };
    let env = if hooks.env.is_empty() {
        "无".to_owned()
    } else {
        let names: Vec<&str> = hooks.env.iter().map(|var| var.name.as_str()).collect();
        format!("{}（值未收入）", names.join("、"))
    };
    vec![
        format!("启动前命令：{pre_launch}"),
        format!("退出后命令：{post_exit}"),
        format!("环境变量：{env}"),
    ]
}

fn overview_lines(summary: &InstanceSummary) -> Vec<String> {
    let mut lines = Vec::new();
    match &summary.version {
        InstanceVersion::Ready(ready) => {
            lines.push(format!(
                "游戏版本：{}",
                ready.mc_version.as_deref().unwrap_or("无法识别")
            ));
            lines.push(format!("加载器：{}", loaders_text(&ready.loaders)));
            lines.push(format!(
                "版本类型：{}",
                ready.release_type.as_deref().unwrap_or("未声明")
            ));
            lines.push(format!(
                "需要的 Java 主版本：{}",
                ready.java_major.map_or_else(
                    || "无法确定（依赖的版本不在）".to_owned(),
                    |major| major.to_string()
                )
            ));
            let isolated = match ready.isolated {
                Some(true) => "开启",
                Some(false) => "关闭",
                None => "无法确定",
            };
            lines.push(format!("隔离：{isolated}"));
            lines.push("版本状态：正常".to_owned());
        }
        InstanceVersion::Broken(reason) => {
            lines.push(format!("版本状态：{}", broken_reason_text(reason)));
        }
    }
    if let Some(error) = &summary.dir_error {
        lines.push(format!("目录读取失败：{error}"));
    }
    lines.push(format!("整合包：{}", modpack_text(&summary.modpack)));
    lines.push(format!(
        "未完成标记：{}",
        incomplete_text(summary.incomplete.as_ref())
    ));
    let last_crash = match &summary.last_crash_at {
        Readable::Read(None) => "无记录".to_owned(),
        Readable::Read(Some(at)) => local_time(*at),
        Readable::Unreadable(reason) => format!("无法读取：{reason}"),
    };
    lines.push(format!("最近崩溃：{last_crash}"));
    lines
}

fn loaders_text(loaders: &[LoaderInfo]) -> String {
    if loaders.is_empty() {
        return "无".to_owned();
    }
    loaders
        .iter()
        .map(|loader| match &loader.version {
            Some(version) => format!("{} {version}", loader.kind.as_str()),
            None => format!("{}（版本未知）", loader.kind.as_str()),
        })
        .collect::<Vec<_>>()
        .join("、")
}

fn modpack_text(modpack: &Readable<Option<InstanceModpack>>) -> String {
    let pack = match modpack {
        Readable::Read(None) => return "否".to_owned(),
        Readable::Read(Some(pack)) => pack,
        Readable::Unreadable(reason) => return format!("无法读取：{reason}"),
    };
    let name = match &pack.version {
        Some(version) => format!("{} {version}", pack.name),
        None => pack.name.clone(),
    };
    let format = match (pack.source_format, pack.format) {
        (Some(SourceFormat::Mcbbs), _) => "MCBBS 格式",
        (Some(SourceFormat::Hmcl), _) => "HMCL 格式",
        (Some(SourceFormat::MultiMc), _) => "MultiMC 格式",
        (None, PackFormat::Modrinth) => "Modrinth 格式",
        (None, PackFormat::CurseForge) => "CurseForge 格式",
    };
    // 平台与工程、版本标识能让维护者取到同一个包复现；本地文件导入的三项都没有。
    let origin = match pack.platform {
        Some(platform) => format!(
            "来自 {}，工程 {}，版本 {}",
            platform.display_name(),
            pack.project_id.as_deref().unwrap_or("未记录"),
            pack.version_id.as_deref().unwrap_or("未记录")
        ),
        None => "来自本地文件".to_owned(),
    };
    format!("{name}，{format}，{origin}")
}

fn incomplete_text(incomplete: Option<&Readable<IncompleteMarker, FileFault>>) -> String {
    let marker = match incomplete {
        None => return "无".to_owned(),
        Some(Readable::Read(marker)) => marker,
        Some(Readable::Unreadable(fault)) => return format!("无法读取：{}", fault.message),
    };
    let kind = match &marker.kind {
        IncompleteKind::Install { .. } => "新建实例的安装",
        IncompleteKind::Repair => "补全文件",
        IncompleteKind::Modpack { .. } => "整合包导入",
    };
    let outcome = match marker.outcome {
        IncompleteOutcome::Pending => "没有记下结局（进行中或中途被关闭）",
        IncompleteOutcome::Failed => "失败",
        IncompleteOutcome::Cancelled => "已取消",
    };
    let mut text = format!(
        "{kind}，{outcome}，开始于 {}",
        local_time(marker.started_at)
    );
    if let Some(error) = &marker.error {
        text.push_str(&format!("，错误 {}：{}", error.code, error.message));
    }
    text
}

/// Unix 毫秒换成本机时区的时刻。
fn local_time(unix_millis: u64) -> String {
    i64::try_from(unix_millis)
        .ok()
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map_or_else(
            || format!("无法换算的时刻 {unix_millis}"),
            |at| {
                at.with_timezone(&chrono::Local)
                    .format(TIME_FORMAT)
                    .to_string()
            },
        )
}

/// 收 RECENT_LOGS 份会话日志，并上崩溃那一局的（`crash_log` 是它的文件名，已在其中的不重复），各取末尾；
/// 目录不在记进未收入。
async fn collect_session_logs(
    version_dir: &Path,
    crash_log: Option<String>,
    bundle: &mut BundleBuilder,
) {
    let dir = logs_dir(version_dir);
    let mut names = match newest_session_logs(&dir).await {
        Ok(names) => names,
        Err(err) => {
            bundle.skip(SESSION_LOGS_ENTRY, &err);
            Vec::new()
        }
    };
    if let Some(name) = crash_log
        && !names.contains(&name)
    {
        names.push(name);
    }
    for name in names {
        let entry = format!("{SESSION_LOGS_ENTRY}/{name}");
        match read_tail_text(&dir.join(&name), LOG_TAIL_BYTES).await {
            Ok(text) => bundle.add_file(entry, text),
            Err(err) => bundle.skip(&entry, &error_with_causes(&err)),
        }
    }
}

/// 最新的 RECENT_LOGS 份会话日志，从新到旧：`latest.log` 最新，归档的 `<开始的 unix 毫秒>.log` 按毫秒数排。
async fn newest_session_logs(dir: &Path) -> std::io::Result<Vec<String>> {
    let mut read = tokio::fs::read_dir(dir).await?;
    let mut has_latest = false;
    let mut archived = Vec::new();
    while let Some(entry) = read.next_entry().await? {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name == LATEST_LOG {
            has_latest = true;
        } else if let Some(started_at) = name
            .strip_suffix(".log")
            .and_then(|stem| stem.parse::<u64>().ok())
        {
            archived.push((started_at, name.to_owned()));
        }
    }
    archived.sort_unstable_by(|a, b| b.cmp(a));
    Ok(has_latest
        .then(|| LATEST_LOG.to_owned())
        .into_iter()
        .chain(archived.into_iter().map(|(_, name)| name))
        .take(RECENT_LOGS)
        .collect())
}

/// 崩溃报告本身，与它扫描过的游戏崩溃报告和 JVM 错误日志各取开头；会话日志一项已随会话日志收入。
async fn collect_crash(report: &CrashReport, bundle: &mut BundleBuilder) -> Result<()> {
    add_json(bundle, LAST_CRASH_ENTRY, report)?;
    for file in &report.scanned_files {
        if !matches!(file.kind, CrashSource::CrashReport | CrashSource::HsErr) {
            continue;
        }
        let path = Path::new(&file.path);
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            bundle.skip(CRASH_FILES_ENTRY, &format!("{} 不是文件路径", file.path));
            continue;
        };
        let entry = format!("{CRASH_FILES_ENTRY}/{name}");
        match read_head_text(path, CRASH_FILE_HEAD_BYTES).await {
            Ok(text) => bundle.add_file(entry, text),
            Err(err) => bundle.skip(&entry, &error_with_causes(&err)),
        }
    }
    Ok(())
}

fn add_json(bundle: &mut BundleBuilder, entry: &str, value: &impl Serialize) -> Result<()> {
    let json = serde_json::to_string_pretty(value).map_err(CoreError::JsonSerialize)?;
    bundle.add_file(entry, json);
    Ok(())
}

/// 每行一个文件：启用态、文件名、mod id、版本、来源平台；没有 Mod 时一行「无 Mod」。
fn mods_text(mods: &[InstanceMod]) -> String {
    if mods.is_empty() {
        return "无 Mod\n".to_owned();
    }
    mods.iter()
        .map(|item| {
            let metadata = item.installed.metadata.as_ref();
            format!(
                "{} · {} · {} · {} · {}\n",
                if item.installed.enabled {
                    "启用"
                } else {
                    "停用"
                },
                item.installed.file_name,
                metadata.map_or("未识别", |metadata| metadata.mod_id.as_str()),
                metadata
                    .and_then(|metadata| metadata.version.as_deref())
                    .unwrap_or("未知版本"),
                item.source
                    .as_ref()
                    .map_or("未知来源", |source| source.platform.display_name()),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::path::PathBuf;

    use chrono::TimeZone;
    use petalfall_instance::VersionSettings;
    use petalfall_modplatform::Platform;

    use super::*;
    use crate::crashdiag::{ScannedFile, save_crash_report};
    use crate::instances::tests::{petalfall_at, vanilla_json, write_version};
    use crate::ledger::{Ledger, LedgerEntry};

    const FABRIC: &str = "fabric-1.20.1";
    /// 测试里崩溃报告记的退出时刻。
    const CRASHED_AT: u64 = 1_798_000_000_123;

    /// 游戏目录里放原版 1.20.1 与装在它上面的 Fabric 实例，返回门面与 Fabric 实例的版本目录。
    fn fabric_instance(root: &Path) -> (Petalfall, PathBuf) {
        let game_dir = root.join(".minecraft");
        write_version(&game_dir, "1.20.1", &vanilla_json("1.20.1"));
        let dir = write_version(
            &game_dir,
            FABRIC,
            &format!(
                r#"{{"id":"{FABRIC}","inheritsFrom":"1.20.1","type":"release",
                    "mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient",
                    "libraries":[{{"name":"net.fabricmc:fabric-loader:0.16.10"}}]}}"#
            ),
        );
        (petalfall_at(root), dir)
    }

    fn crash_report(session_started_at: u64, scanned_files: Vec<ScannedFile>) -> CrashReport {
        CrashReport {
            at: Some(CRASHED_AT),
            exit_code: Some(1),
            session_started_at: Some(session_started_at),
            log_path: None,
            diagnoses: Vec::new(),
            suspects: Vec::new(),
            java: None,
            max_memory_mb: Some(4096),
            warnings: Vec::new(),
            exit_code_note: None,
            scanned_files,
        }
    }

    /// 会话日志目录里按名字写几份内容为「<名字> 的内容」的日志。
    fn write_session_logs(version_dir: &Path, names: &[&str]) {
        let dir = logs_dir(version_dir);
        std::fs::create_dir_all(&dir).unwrap();
        for name in names {
            std::fs::write(dir.join(name), format!("{name} 的内容\n")).unwrap();
        }
    }

    /// 只含 fabric.mod.json 的最小 jar。
    fn write_mod_jar(path: &Path, mod_id: &str, version: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        write!(
            zip,
            r#"{{"schemaVersion":1,"id":"{mod_id}","version":"{version}"}}"#
        )
        .unwrap();
        zip.finish().unwrap();
    }

    async fn collected(petalfall: &Petalfall, id: &str, version_dir: &Path) -> BundleBuilder {
        let mut bundle = BundleBuilder::new();
        collect(petalfall, id, version_dir, &mut bundle)
            .await
            .unwrap();
        bundle
    }

    fn entries(bundle: &BundleBuilder) -> Vec<&str> {
        bundle.files.iter().map(|(path, _)| path.as_str()).collect()
    }

    fn file<'a>(bundle: &'a BundleBuilder, entry: &str) -> &'a str {
        &bundle
            .files
            .iter()
            .find(|(path, _)| path == entry)
            .unwrap_or_else(|| panic!("没有收入 {entry}：{:?}", entries(bundle)))
            .1
    }

    fn section<'a>(bundle: &'a BundleBuilder, title: &str) -> &'a [String] {
        &bundle
            .sections
            .iter()
            .find(|(name, _)| name == title)
            .unwrap_or_else(|| panic!("没有「{title}」一节"))
            .1
    }

    fn session_logs(bundle: &BundleBuilder) -> Vec<&str> {
        entries(bundle)
            .into_iter()
            .filter(|entry| entry.starts_with("instance/session-logs/"))
            .collect()
    }

    #[tokio::test]
    async fn session_logs_keep_the_newest_three_and_add_the_crashed_session() {
        let tmp = tempfile::tempdir().unwrap();
        let (petalfall, dir) = fabric_instance(tmp.path());
        write_session_logs(
            &dir,
            &["1000.log", "2000.log", "3000.log", "4000.log", LATEST_LOG],
        );

        // 崩溃的是最早那一局：它不在最新三份里，另外并进来。
        save_crash_report(&dir, &crash_report(1000, Vec::new()))
            .await
            .unwrap();
        let bundle = collected(&petalfall, FABRIC, &dir).await;
        assert_eq!(
            session_logs(&bundle),
            [
                "instance/session-logs/latest.log",
                "instance/session-logs/4000.log",
                "instance/session-logs/3000.log",
                "instance/session-logs/1000.log",
            ]
        );
        assert_eq!(
            file(&bundle, "instance/session-logs/1000.log"),
            "1000.log 的内容\n"
        );
        assert_eq!(bundle.skipped, Vec::<String>::new());

        // 崩溃那一局已在最新三份里：不重复收。
        save_crash_report(&dir, &crash_report(4000, Vec::new()))
            .await
            .unwrap();
        let bundle = collected(&petalfall, FABRIC, &dir).await;
        assert_eq!(
            session_logs(&bundle),
            [
                "instance/session-logs/latest.log",
                "instance/session-logs/4000.log",
                "instance/session-logs/3000.log",
            ]
        );
    }

    #[tokio::test]
    async fn a_session_log_over_the_limit_keeps_only_its_tail() {
        let tmp = tempfile::tempdir().unwrap();
        let (petalfall, dir) = fabric_instance(tmp.path());
        let line = format!("{}\n", "x".repeat(99));
        let lines = usize::try_from(LOG_TAIL_BYTES).unwrap() / line.len() + 10;
        let log = format!("{}最后一行\n", line.repeat(lines));
        let logs = logs_dir(&dir);
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join(LATEST_LOG), &log).unwrap();

        let bundle = collected(&petalfall, FABRIC, &dir).await;
        let tail = file(&bundle, "instance/session-logs/latest.log");
        assert!(
            tail.starts_with("[诊断包：此前的 "),
            "{}",
            tail.lines().next().unwrap()
        );
        assert!(tail.ends_with(&format!("{line}最后一行\n")));
        assert!(
            tail.len() < log.len() && tail.len() as u64 <= LOG_TAIL_BYTES + 64,
            "{} 字节",
            tail.len()
        );
    }

    #[tokio::test]
    async fn the_last_crash_and_its_crash_files_are_included_and_a_deleted_one_is_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        let (petalfall, dir) = fabric_instance(tmp.path());
        write_session_logs(&dir, &[LATEST_LOG]);
        // Fabric 实例默认隔离：工作目录就是版本目录，游戏把崩溃报告写在这里。
        let crash_txt = dir
            .join("crash-reports")
            .join("crash-2026-12-02_15.30.00-client.txt");
        std::fs::create_dir_all(crash_txt.parent().unwrap()).unwrap();
        let crash_text = "---- Minecraft Crash Report ----\nDescription: Ticking entity\n";
        std::fs::write(&crash_txt, crash_text).unwrap();
        let hs_err = dir.join("hs_err_pid4242.log");
        save_crash_report(
            &dir,
            &crash_report(
                5000,
                vec![
                    ScannedFile {
                        kind: CrashSource::CrashReport,
                        path: crash_txt.display().to_string(),
                    },
                    ScannedFile {
                        kind: CrashSource::HsErr,
                        path: hs_err.display().to_string(),
                    },
                ],
            ),
        )
        .await
        .unwrap();

        let bundle = collected(&petalfall, FABRIC, &dir).await;

        let stored = petalfall.last_crash(FABRIC).await.unwrap().unwrap();
        let restored: CrashReport =
            serde_json::from_str(file(&bundle, "instance/last-crash.json")).unwrap();
        assert_eq!(restored, stored);
        assert_eq!(
            file(
                &bundle,
                "instance/crash-files/crash-2026-12-02_15.30.00-client.txt"
            ),
            crash_text
        );
        // hs_err 已被删掉：这一项记进未收入，其余照常收入。
        assert_eq!(
            entries(&bundle),
            [
                "instance/session-logs/latest.log",
                "instance/last-crash.json",
                "instance/crash-files/crash-2026-12-02_15.30.00-client.txt",
                "instance/settings.json",
                "instance/mods.txt",
            ]
        );
        assert_eq!(bundle.skipped.len(), 1, "{:?}", bundle.skipped);
        assert!(
            bundle.skipped[0].starts_with("instance/crash-files/hs_err_pid4242.log："),
            "{:?}",
            bundle.skipped
        );

        let crashed_at = chrono::Local
            .timestamp_millis_opt(i64::try_from(CRASHED_AT).unwrap())
            .unwrap()
            .format("%Y-%m-%d %H:%M:%S %:z");
        assert_eq!(
            section(&bundle, SECTION),
            [
                "游戏版本：1.20.1".to_owned(),
                "加载器：Fabric 0.16.10".to_owned(),
                "版本类型：release".to_owned(),
                "需要的 Java 主版本：21".to_owned(),
                "隔离：开启".to_owned(),
                "版本状态：正常".to_owned(),
                "整合包：否".to_owned(),
                "未完成标记：无".to_owned(),
                format!("最近崩溃：{crashed_at}"),
                "启动前命令：未设置".to_owned(),
                "退出后命令：未设置".to_owned(),
                "环境变量：无".to_owned(),
            ]
        );
    }

    #[tokio::test]
    async fn mods_txt_lists_enabled_and_disabled_files_with_their_source() {
        let tmp = tempfile::tempdir().unwrap();
        let (petalfall, dir) = fabric_instance(tmp.path());
        let mods = petalfall
            .resolve_working_dir(FABRIC)
            .await
            .unwrap()
            .working_dir
            .join("mods");
        write_mod_jar(&mods.join("sodium.jar"), "sodium", "0.5.8");
        write_mod_jar(&mods.join("lithium.jar.disabled"), "lithium", "0.11.2");
        std::fs::write(mods.join("mystery.jar"), b"not a jar").unwrap();
        let mut ledger = Ledger::default();
        ledger.upsert(LedgerEntry {
            file_name: "sodium.jar".to_owned(),
            platform: Platform::Modrinth,
            project_id: "AANobbMI".to_owned(),
            version_id: "v0.5.8".to_owned(),
            version_number: Some("0.5.8".to_owned()),
            title: Some("Sodium".to_owned()),
            icon_url: None,
            sha1: None,
            installed_at: 1_754_000_000,
            installed_as_dependency_of: None,
            update_hold: None,
        });
        petalfall.ledger_store(FABRIC).save(&ledger).await.unwrap();

        let bundle = collected(&petalfall, FABRIC, &dir).await;
        assert_eq!(
            file(&bundle, "instance/mods.txt"),
            "停用 · lithium.jar.disabled · lithium · 0.11.2 · 未知来源\n\
             启用 · mystery.jar · 未识别 · 未知版本 · 未知来源\n\
             启用 · sodium.jar · sodium · 0.5.8 · Modrinth\n"
        );
    }

    #[tokio::test]
    async fn a_vanilla_instance_without_mods_says_so_and_carries_its_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let dir = write_version(&root.join(".minecraft"), "1.20.1", &vanilla_json("1.20.1"));
        let petalfall = petalfall_at(root);

        let bundle = collected(&petalfall, "1.20.1", &dir).await;
        assert_eq!(file(&bundle, "instance/mods.txt"), "无 Mod\n");
        let settings: VersionSettings =
            serde_json::from_str(file(&bundle, "instance/settings.json")).unwrap();
        assert_eq!(settings, VersionSettings::default());
        assert_eq!(
            section(&bundle, SECTION),
            [
                "游戏版本：1.20.1",
                "加载器：无",
                "版本类型：release",
                "需要的 Java 主版本：21",
                "隔离：关闭",
                "版本状态：正常",
                "整合包：否",
                "未完成标记：无",
                "最近崩溃：无记录",
                "启动前命令：未设置",
                "退出后命令：未设置",
                "环境变量：无",
            ]
        );
        // 从没启动过：会话日志目录还不在，记进未收入。
        assert_eq!(bundle.skipped.len(), 1, "{:?}", bundle.skipped);
        assert!(bundle.skipped[0].starts_with("instance/session-logs："));
    }

    #[tokio::test]
    async fn launch_hooks_are_named_without_commands_or_values() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let dir = write_version(&root.join(".minecraft"), "1.20.1", &vanilla_json("1.20.1"));
        petalfall_instance::LaunchHooksStore::for_version_dir(&dir)
            .save(&LaunchHooks {
                pre_launch: Some("sync.bat --token SECRET-CMD".into()),
                wait_pre_launch: false,
                post_exit: None,
                env: vec![
                    petalfall_instance::EnvVar {
                        name: "API_TOKEN".into(),
                        value: "SECRET-VALUE".into(),
                    },
                    petalfall_instance::EnvVar {
                        name: "MESA_GL_VERSION_OVERRIDE".into(),
                        value: "4.5".into(),
                    },
                ],
            })
            .await
            .unwrap();
        let petalfall = petalfall_at(root);

        let bundle = collected(&petalfall, "1.20.1", &dir).await;
        let lines = section(&bundle, SECTION);
        assert_eq!(
            lines[lines.len() - 3..],
            [
                "启动前命令：已设置，不等它执行完",
                "退出后命令：未设置",
                "环境变量：API_TOKEN、MESA_GL_VERSION_OVERRIDE（值未收入）",
            ]
        );
        for (_, text) in &bundle.files {
            assert!(!text.contains("SECRET"), "{text}");
        }
    }

    /// 借 Modrinth 形状导入的 HMCL 包照实写 HMCL 格式，不写成 Modrinth 格式。
    #[tokio::test]
    async fn a_pack_imported_from_hmcl_is_named_by_its_own_format() {
        let tmp = tempfile::tempdir().unwrap();
        let (petalfall, dir) = fabric_instance(tmp.path());
        crate::modpack::write_instance_modpack(
            &dir,
            &InstanceModpack {
                schema: crate::modpack::MODPACK_INFO_SCHEMA,
                format: PackFormat::Modrinth,
                platform: None,
                project_id: None,
                version_id: None,
                name: "旧整合包".into(),
                version: Some("1.0".into()),
                minecraft: "1.20.1".into(),
                loader: None,
                remote_files: 0,
                override_files: 3,
                installed_at: 1_767_225_600,
                recommended_ram_mb: None,
                source_format: Some(SourceFormat::Hmcl),
            },
        )
        .await
        .unwrap();

        let bundle = collected(&petalfall, FABRIC, &dir).await;
        assert!(
            section(&bundle, SECTION)
                .contains(&"整合包：旧整合包 1.0，HMCL 格式，来自本地文件".to_owned()),
            "{:?}",
            section(&bundle, SECTION)
        );
    }

    #[tokio::test]
    async fn a_broken_version_json_is_named_in_the_section() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let dir = root.join(".minecraft").join("versions").join("broken");
        std::fs::create_dir_all(&dir).unwrap();
        let petalfall = petalfall_at(root);

        let bundle = collected(&petalfall, "broken", &dir).await;
        let lines = section(&bundle, SECTION);
        assert_eq!(lines[0], "版本状态：缺少版本 JSON");
        assert!(
            !lines.iter().any(|line| line.starts_with("游戏版本：")),
            "{lines:?}"
        );
    }
}
