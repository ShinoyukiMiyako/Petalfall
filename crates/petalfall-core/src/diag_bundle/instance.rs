//! 诊断包里选定实例的部分：最新几份会话日志。

use std::path::Path;

use petalfall_launch::logfile::{LATEST_LOG, logs_dir};

use super::{BundleBuilder, LOG_TAIL_BYTES, RECENT_LOGS, read_tail_text};
use crate::facade::Petalfall;

/// 会话日志在包里的目录。
const SESSION_LOGS_ENTRY: &str = "instance/session-logs";

/// 收 RECENT_LOGS 份会话日志到 instance/session-logs/<文件名>，各取末尾；目录不在记进未收入。
pub(super) async fn collect(
    _petalfall: &Petalfall,
    _id: &str,
    version_dir: &Path,
    bundle: &mut BundleBuilder,
) {
    let dir = logs_dir(version_dir);
    let names = match newest_session_logs(&dir).await {
        Ok(names) => names,
        Err(err) => {
            bundle.skip(SESSION_LOGS_ENTRY, &err);
            return;
        }
    };
    for name in names {
        let entry = format!("{SESSION_LOGS_ENTRY}/{name}");
        match read_tail_text(&dir.join(&name), LOG_TAIL_BYTES).await {
            Ok(text) => bundle.add_file(entry, text),
            Err(err) => bundle.skip(&entry, &petalfall_base::error_with_causes(&err)),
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
