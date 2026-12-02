//! 诊断包里落樱自身的部分：最新几份启动器日志。

use std::path::Path;

use super::{BundleBuilder, DiagnosticBundleRequest, LOG_TAIL_BYTES, RECENT_LOGS, read_tail_text};
use crate::facade::Petalfall;

/// 启动器日志在包里的目录。
const LOGS_ENTRY: &str = "launcher/logs";

/// 收 RECENT_LOGS 份启动器日志到 launcher/logs/<文件名>，各取末尾；目录不在记进未收入。
pub(super) async fn collect(
    _petalfall: &Petalfall,
    request: &DiagnosticBundleRequest,
    bundle: &mut BundleBuilder,
) {
    let dir = &request.launcher_logs_dir;
    let names = match newest_logs(dir).await {
        Ok(names) => names,
        Err(err) => {
            bundle.skip(LOGS_ENTRY, &err);
            return;
        }
    };
    for name in names {
        let entry = format!("{LOGS_ENTRY}/{name}");
        match read_tail_text(&dir.join(&name), LOG_TAIL_BYTES).await {
            Ok(text) => bundle.add_file(entry, text),
            Err(err) => bundle.skip(&entry, &petalfall_base::error_with_causes(&err)),
        }
    }
}

/// 按文件名最新的 RECENT_LOGS 份启动器日志，从新到旧。只认外壳写的 `<unix 秒>.log`，名字全是 ASCII。
async fn newest_logs(dir: &Path) -> std::io::Result<Vec<String>> {
    let mut read = tokio::fs::read_dir(dir).await?;
    let mut logs = Vec::new();
    while let Some(entry) = read.next_entry().await? {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if let Some(started_at) = name
            .strip_suffix(".log")
            .and_then(|stem| stem.parse::<u64>().ok())
        {
            logs.push((started_at, name.to_owned()));
        }
    }
    logs.sort_unstable_by(|a, b| b.cmp(a));
    Ok(logs
        .into_iter()
        .take(RECENT_LOGS)
        .map(|(_, name)| name)
        .collect())
}
