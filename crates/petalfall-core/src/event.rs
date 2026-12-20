//! 门面统一暴露的进度/事件。
//!
//! 各粗粒度操作（安装、启动、Java 下载等）在推进过程中通过一个可选的 [`EventSink`] 发出
//! [`CoreEvent`]，供前端/CLI 实时展示阶段与告警。细粒度的下载字节进度由 petalfall-download 的
//! [`DownloadProgress`] 表达，这里一并透传其类型定义，前端只依赖本 crate 即可拿到进度模型。

use std::path::PathBuf;

use serde::Serialize;
use tokio::sync::mpsc;

use crate::failure::display_path;

/// 门面事件通道的发送端。`None` 表示调用方不关心事件。
pub type EventSink = mpsc::UnboundedSender<CoreEvent>;

/// 下载进度快照（从 petalfall-download 透传，前端进度条直接消费）。
pub use petalfall_download::DownloadProgress;

/// 新建、补全实例的步骤（从 petalfall-install 透传，前端按它的键取文案）。
pub use petalfall_install::InstallPhase;

/// 一次操作过程中发出的事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoreEvent {
    /// 阶段推进（人类可读的一句话，如「原版安装完成」）。
    Stage(String),
    /// 非阻断性告警（如离线用户名含非标准字符）。
    Warning(String),
    /// 批量下载进度快照。
    Download(DownloadProgress),
    /// 几批同时跑的下载合并后的进度快照（见 [`DownloadGroup`](petalfall_download::DownloadGroup)）。与单独一批不同，文件数与声明大小
    /// 会随着后开工的批变大；`group` 是这一组的编号，同一组的快照同一个号，进程内不重复。
    GroupDownload {
        group: u64,
        progress: DownloadProgress,
    },
    /// 进入多步任务（新建、补全、导入与移动实例，导出整合包，恢复存档备份）的某一步。`plan` 是这次的整份步骤表，
    /// `index` 是这一步在表里的下标，严格变大。表在开工时排定；开工时还排不准的任务（导入整合包读到包之前不知道
    /// 加载器）后来的事件可以带一份改写过的表，已经走过的步骤（下标不大于上一条的 `index`）原样不变。
    /// 前端据此写「第几步，共几步」，按步折算整体进度，并单画这一步自己的进度。
    Phase {
        plan: Vec<InstallPhase>,
        index: usize,
    },
    /// 自更新开始从某个下载源取更新包，每个源开始前发一次，第一个也发。`index` 是这个源在本次排好的候选表里的
    /// 下标（从 0 起），`count` 是候选总数，`name` 是源名。前端据此写「第几个源，共几个」；每个源的下载进度各自
    /// 从零算，换源时进度条跟着重来。
    Source {
        index: usize,
        count: usize,
        name: String,
    },
    /// 发布签名整合包进到了哪一步。发布弹窗把它写在进度条旁，所以带种类与参数，不像 [`CoreEvent::Stage`] 只有一句话。
    Publish(PublishStage),
}

/// 发布签名整合包的阶段。`Display` 是简体中文的一句，命令行照它打印；界面按种类用当前语言写出同一句
/// （`app/src/copy/backend-reasons.ts`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PublishStage {
    #[error("读取并计算 {count} 个文件的哈希")]
    Hash { count: usize },
    #[error("向 Modrinth 查询 {count} 个 Mod")]
    QueryModrinth { count: usize },
    #[error("向 CurseForge 查询 {count} 个文件")]
    QueryCurseforge { count: usize },
    /// `count` 是这次新增的自托管文件数。
    #[error("写出清单与 {count} 个新增自托管文件")]
    Write { count: u64 },
    #[error("签名并自校验清单")]
    Verify,
    #[error("已发布到 {path}")]
    Published {
        #[serde(serialize_with = "display_path")]
        path: PathBuf,
    },
}

impl CoreEvent {
    /// 构造一个阶段事件。
    pub fn stage(message: impl Into<String>) -> Self {
        CoreEvent::Stage(message.into())
    }

    /// 构造一个告警事件。
    pub fn warning(message: impl Into<String>) -> Self {
        CoreEvent::Warning(message.into())
    }
}

/// 向可选的事件通道投递一条事件；无接收者或通道已关闭时静默忽略（事件是尽力而为的通知）。
pub(crate) fn emit(sink: Option<&EventSink>, event: CoreEvent) {
    if let Some(tx) = sink {
        let _ = tx.send(event);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn publish_stages_read_as_sentences_and_carry_parameters() {
        for (stage, text, wire) in [
            (
                PublishStage::Hash { count: 12 },
                "读取并计算 12 个文件的哈希",
                json!({ "kind": "hash", "count": 12 }),
            ),
            (
                PublishStage::QueryModrinth { count: 5 },
                "向 Modrinth 查询 5 个 Mod",
                json!({ "kind": "query_modrinth", "count": 5 }),
            ),
            (
                PublishStage::QueryCurseforge { count: 6 },
                "向 CurseForge 查询 6 个文件",
                json!({ "kind": "query_curseforge", "count": 6 }),
            ),
            (
                PublishStage::Write { count: 0 },
                "写出清单与 0 个新增自托管文件",
                json!({ "kind": "write", "count": 0 }),
            ),
            (
                PublishStage::Verify,
                "签名并自校验清单",
                json!({ "kind": "verify" }),
            ),
            (
                PublishStage::Published {
                    path: PathBuf::from(r"D:\发布"),
                },
                r"已发布到 D:\发布",
                json!({ "kind": "published", "path": r"D:\发布" }),
            ),
        ] {
            assert_eq!(stage.to_string(), text);
            assert_eq!(serde_json::to_value(&stage).unwrap(), wire);
        }
    }
}
