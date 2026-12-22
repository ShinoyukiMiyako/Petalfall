//! 安装流程的共享上下文与批量下载收口。
//!
//! 各安装器（原版 / Fabric / Quilt / Forge）都需要同一组协作对象：注入的 HTTP 客户端（读元数据）、
//! petalfall-download 并发池（下文件）、目录布局、运行环境与重试策略。[`InstallContext`] 把它们打成一束
//! 借用引用（整体 `Copy`，按值传递零成本），避免每个方法拖一长串参数。
//!
//! 取消令牌也在这一束里：下文件由下载池自己的令牌停下，读元数据、Forge 排队与处理器子进程不经过
//! 下载池，各自从这里拿令牌。挂在上下文上而不是各安装器上，造上下文的地方给一次就覆盖整条链路。

use petalfall_base::http::network_failure;
use petalfall_base::retry::RetryPolicy;
use petalfall_download::{
    BatchOptions, BatchPriority, BatchReport, CancellationToken, DownloadPool, DownloadProgress,
    DownloadTask,
};
use petalfall_version::RuntimeContext;
use tokio::sync::watch;

use crate::error::{Error, Result};
use crate::layout::GameLayout;
use crate::missing_assets::MissingAssets;

/// 新建、补全实例一路上的各步。枚举只列出有哪些步骤，声明顺序不是执行顺序：实际先后以各任务排定的步骤表为准，
/// 同一步在不同任务的表里可以排在不同位置（导入整合包时 Template 排在 `Modpack*` 之后）。排队与运行安装器、补丁程序
/// 几步由安装器经 [`InstallContext::enter`] 报出，其余由门面报；整份步骤表由门面开工前按请求排定，导入整合包读完包后再改写还没走到的步骤。
///
/// 把实例移到另一个游戏目录也是一份多步任务，借用同一套步骤事件让前端写「第几步，共几步」：`Move*` 四步只出现在
/// 移动的步骤表里，安装与补全不会排到它们。导入整合包同理，`ModpackDownload` 等三步只出现在导入的步骤表里；
/// 就地更新整合包的 `ModpackSync*` 五步、导出整合包的 `Export*` 四步、恢复存档备份的 `Restore*` 三步也各自只出现在
/// 自己的步骤表里（更新整合包换加载器时，安装那几步照常插进它的表里）。`Clone*` 两步只出现在复制实例的步骤表里，
/// `Upgrade*` 两步只出现在升级游戏版本的步骤表里，`Foreign*` 两步只出现在从其他启动器导入的步骤表里。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallPhase {
    Metadata,
    /// 新建、补全与导入实例的全部下载：游戏本体、库、资源、加载器、Java 与整合包的文件同时下，合成一步、一份进度报。
    /// 解压本地库、准备 Java 这些夹在下载中间的活也算在里面，不另报。
    Downloads,
    /// Forge / NeoForge：等前一个 Forge / NeoForge 安装做完再跑处理器（见 [`crate::forge::ForgeTurn`]）。前面没有安装
    /// 在跑时转眼就过，照样报。
    LoaderQueue,
    LoaderProcessors,
    /// OptiFine：下载它的文件。单独安装时下到实例的元数据目录、打完补丁即删；与 Forge、NeoForge 一起安装时直接
    /// 放进 mods。
    OptiFineDownload,
    /// 单独安装 OptiFine：运行它自带的补丁程序生成库文件，写出版本 JSON。
    OptiFinePatch,
    Verify,
    Template,
    /// 移动：把目标游戏目录里缺的共用文件（库、资源、基底版本）补过去。
    MoveDependencies,
    /// 移动：把实例目录与它的备份复制到目标盘的暂存目录（跨盘才有）。
    MoveCopy,
    /// 移动：读回暂存副本逐个比对（跨盘才有）。
    MoveVerify,
    /// 移动：换位提交、迁记录、清原件。
    MoveCommit,
    /// 导入整合包：下载平台整合包本体（只有平台来源才有）。
    ModpackDownload,
    /// 导入整合包：读清单、定实例名、把远程文件换成下载任务。
    ModpackRead,
    /// 导入整合包：解出覆盖文件。
    ModpackOverrides,
    /// 导出整合包：逐个读启用的 Mod 文件、算哈希。
    ExportHash,
    /// 导出整合包：向 Modrinth 查这些 Mod，查得到的只写进清单。
    ExportIdentify,
    /// 导出整合包：把要打包的文件写进包。
    ExportPack,
    /// 导出整合包：读回写好的包校验。
    ExportVerify,
    /// 恢复存档备份：解压之前校验备份。
    RestoreVerify,
    /// 恢复存档备份：解到存档旁的临时目录。
    RestoreExtract,
    /// 恢复存档备份：现在的存档交出去（生产是回收站），解好的换上。
    RestoreCommit,
    /// 从其他启动器导入：读取来源实例、定实例名。
    ForeignRead,
    /// 从其他启动器导入：复制来源的游戏文件。
    ForeignCopy,
    /// 复制实例：把实例目录复制到游戏目录里的暂存处，改好版本 id。
    CloneCopy,
    /// 复制实例：暂存目录换位成新实例。
    CloneCommit,
    /// 升级游戏版本：实例不隔离时，先把选中的共用存档与按键设置、服务器列表复制进实例自己的目录，开启隔离。
    UpgradeCarry,
    /// 升级游戏版本：动手之前逐个备份存档。
    UpgradeBackup,
    /// 升级游戏版本：按预检的选择更新、停用 Mod。
    UpgradeMods,
    /// 就地更新整合包：复核计划（含把整包下到暂存区与内容核对）。
    ModpackSyncPlan,
    /// 就地更新整合包：下载新版本的文件、解出覆盖文件到暂存区。
    ModpackSyncFetch,
    /// 就地更新整合包：替换实例里的文件。
    ModpackSyncApply,
    /// 回到整合包的上一版：把备份里的文件换回实例。
    ModpackSyncRestore,
    /// 完成或撤回上次中断的整合包更新。
    ModpackSyncResume,
    /// 改用整合包的配置：取出整合包当前版本里的这些文件，覆盖文件要先把整包下到暂存区。
    ModpackSyncAdopt,
}

impl InstallPhase {
    /// 事件负载与前端文案表里用的键。
    pub fn key(self) -> &'static str {
        match self {
            Self::Metadata => "metadata",
            Self::Downloads => "downloads",
            Self::LoaderQueue => "loader_queue",
            Self::LoaderProcessors => "loader_processors",
            Self::OptiFineDownload => "optifine_download",
            Self::OptiFinePatch => "optifine_patch",
            Self::Verify => "verify",
            Self::Template => "template",
            Self::MoveDependencies => "move_dependencies",
            Self::MoveCopy => "move_copy",
            Self::MoveVerify => "move_verify",
            Self::MoveCommit => "move_commit",
            Self::ModpackDownload => "modpack_download",
            Self::ModpackRead => "modpack_read",
            Self::ModpackOverrides => "modpack_overrides",
            Self::ExportHash => "export_hash",
            Self::ExportIdentify => "export_identify",
            Self::ExportPack => "export_pack",
            Self::ExportVerify => "export_verify",
            Self::RestoreVerify => "restore_verify",
            Self::RestoreExtract => "restore_extract",
            Self::RestoreCommit => "restore_commit",
            Self::ForeignRead => "foreign_read",
            Self::ForeignCopy => "foreign_copy",
            Self::CloneCopy => "clone_copy",
            Self::CloneCommit => "clone_commit",
            Self::UpgradeCarry => "upgrade_carry",
            Self::UpgradeBackup => "upgrade_backup",
            Self::UpgradeMods => "upgrade_mods",
            Self::ModpackSyncPlan => "modpack_sync_plan",
            Self::ModpackSyncFetch => "modpack_sync_fetch",
            Self::ModpackSyncApply => "modpack_sync_apply",
            Self::ModpackSyncRestore => "modpack_sync_restore",
            Self::ModpackSyncResume => "modpack_sync_resume",
            Self::ModpackSyncAdopt => "modpack_sync_adopt",
        }
    }
}

/// 安装流程共享的协作对象（全为借用，`Copy`）。
#[derive(Clone, Copy)]
pub struct InstallContext<'a> {
    /// 读元数据用的 HTTP 客户端（由 petalfall-base 工厂构建）。
    pub client: &'a reqwest::Client,
    /// 下文件用的并发池（内含单文件引擎与镜像源调度）。
    pub pool: &'a DownloadPool,
    /// 目标游戏根目录布局。
    pub layout: &'a GameLayout,
    /// 运行环境（决定 library rules 与 natives classifier）。
    pub runtime: &'a RuntimeContext,
    /// 元数据抓取的退避重试策略（文件下载自有 petalfall-download 的策略）。
    pub policy: &'a RetryPolicy,
    /// 安装的取消令牌：元数据抓取（等连接、读响应体、退避）、Forge 安装排队与处理器子进程都看它。
    /// 应与 `pool` 上挂的是同一个令牌，或它的子令牌：每一批下载都带上它，几路同时做时一路失败只停这几路。
    pub cancel: Option<&'a CancellationToken>,
    /// 进入下一步时的回调；`None` 表示不报。只在上一批下载已经返回、下一批还没开始时调：之后才送到的
    /// 上一批快照都已下完（`finished == total`），前端凭这一点不把它们算进新的一步。
    pub phases: Option<&'a (dyn Fn(InstallPhase) + Send + Sync)>,
}

impl<'a> InstallContext<'a> {
    /// 组装上下文，不挂取消令牌（需要时再接 [`with_cancel`](Self::with_cancel)）。
    pub fn new(
        client: &'a reqwest::Client,
        pool: &'a DownloadPool,
        layout: &'a GameLayout,
        runtime: &'a RuntimeContext,
        policy: &'a RetryPolicy,
    ) -> Self {
        Self {
            client,
            pool,
            layout,
            runtime,
            policy,
            cancel: None,
            phases: None,
        }
    }

    /// 挂上取消令牌；传 `None` 表示不可取消。
    pub fn with_cancel(mut self, cancel: Option<&'a CancellationToken>) -> Self {
        self.cancel = cancel;
        self
    }

    /// 挂上报步骤的回调；传 `None` 表示这一段不报。
    pub fn with_phases(mut self, phases: Option<&'a (dyn Fn(InstallPhase) + Send + Sync)>) -> Self {
        self.phases = phases;
        self
    }

    /// 报告进入了 `phase` 这一步；没挂回调时什么也不做。
    pub fn enter(&self, phase: InstallPhase) {
        if let Some(report) = self.phases {
            report(phase);
        }
    }

    /// 只管这几路活的子令牌：传给 [`join_or_stop`](petalfall_download::join_or_stop)，再经
    /// [`with_cancel`](Self::with_cancel) 挂到这几路用的上下文上。
    pub(crate) fn child_cancel(&self) -> CancellationToken {
        match self.cancel {
            Some(token) => token.child_token(),
            None => CancellationToken::new(),
        }
    }

    /// 跑一批下载并把「有文件最终失败」收敛为 [`Error::BatchIncomplete`]。
    ///
    /// petalfall-download 的批量池对单文件失败返回 `Ok(report)` 而非 `Err`，故这里必须显式检查
    /// `is_success()`，绝不放过部分失败（缺文件会在启动时才炸，代价更高）。资源文件那一批例外，走
    /// [`run_asset_batch`](Self::run_asset_batch)。
    pub(crate) async fn run_batch(
        &self,
        tasks: Vec<DownloadTask>,
        stage: &'static str,
        progress: Option<watch::Sender<DownloadProgress>>,
    ) -> Result<usize> {
        if tasks.is_empty() {
            return Ok(0);
        }
        let report = self
            .pool
            .download_batch(
                tasks,
                BatchOptions {
                    sender: progress,
                    cancel: self.cancel.cloned(),
                    priority: BatchPriority::Blocking,
                },
            )
            .await?;
        if report.is_success() {
            return Ok(report.succeeded);
        }
        Err(batch_incomplete(report, stage))
    }

    /// 跑一个版本的全部资源文件（`tasks` 是索引里列的全部对象，已就绪的由下载池跳过），返回就绪的个数与没下完、
    /// 先放过的那些（判据见 [`MissingAssets::tolerate`]），后者在盘上的旧文件一并删掉。放不过的失败同
    /// [`run_batch`](Self::run_batch) 收敛。
    pub(crate) async fn run_asset_batch(
        &self,
        tasks: Vec<DownloadTask>,
        stage: &'static str,
    ) -> Result<(usize, MissingAssets)> {
        if tasks.is_empty() {
            return Ok((0, MissingAssets::default()));
        }
        let report = self
            .pool
            .download_batch(
                tasks,
                BatchOptions {
                    sender: None,
                    cancel: self.cancel.cloned(),
                    priority: BatchPriority::Assets,
                },
            )
            .await?;
        match MissingAssets::tolerate(&report, self.layout, report.total) {
            Some(missing) => {
                missing.remove_stale().await?;
                Ok((report.succeeded, missing))
            }
            None => Err(batch_incomplete(report, stage)),
        }
    }
}

/// 把有文件最终失败的一批收敛成 [`Error::BatchIncomplete`]。
fn batch_incomplete(mut report: BatchReport, stage: &'static str) -> Error {
    let failed = report.failures.len();
    // 挑一条挂上原因链：有网络层失败就取它，否则取第一条。命令层沿原因链判断要不要
    // 标 detail.network，404 排在前面时也不能把「连不上」藏起来。
    let representative = report
        .failures
        .iter()
        .position(|failure| network_failure(&failure.error).is_some())
        .unwrap_or(0);
    let cause = report.failures.swap_remove(representative).error;
    Error::BatchIncomplete {
        stage,
        total: report.total,
        failed,
        cause: Box::new(cause),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use petalfall_base::http::{NetworkFailure, network_failure};
    use petalfall_download::{DownloadConfig, Downloader, MirrorSource, SourcePlan};
    use petalfall_version::OsName;
    use std::time::Duration;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// 端口先占后放：随后的连接一定被拒，不必真的去等一次超时。
    fn closed_port_url(name: &str) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        format!("http://127.0.0.1:{port}/{name}")
    }

    /// 只走官方源、每个源只试一次的池：失败立刻落定，测试不被退避拖慢。
    fn single_shot_pool(client: &reqwest::Client) -> DownloadPool {
        let once = RetryPolicy {
            max_attempts: 1,
            initial_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(1),
            multiplier: 1.0,
            jitter: false,
        };
        let config = DownloadConfig {
            retry: once,
            sources: SourcePlan::new(vec![MirrorSource::Official]),
            ..Default::default()
        };
        DownloadPool::new(Downloader::new(client.clone(), config), 4)
    }

    async fn batch_error(tasks: impl FnOnce(&std::path::Path) -> Vec<DownloadTask>) -> Error {
        let dir = tempfile::tempdir().unwrap();
        let client = petalfall_base::http::build_client().unwrap();
        let pool = single_shot_pool(&client);
        let layout = GameLayout::new(dir.path());
        let runtime = RuntimeContext::new(OsName::Windows, "x86_64", 64);
        let policy = RetryPolicy::default();
        let cx = InstallContext::new(&client, &pool, &layout, &runtime, &policy);
        cx.run_batch(tasks(dir.path()), "库", None)
            .await
            .expect_err("这批下载应有文件失败")
    }

    fn counts(err: &Error) -> (usize, usize) {
        match err {
            Error::BatchIncomplete { total, failed, .. } => (*total, *failed),
            other => panic!("应为 BatchIncomplete，实际 {other:?}"),
        }
    }

    // 安装批次把单文件失败收成一个计数错误；连不上的那条原因必须留在原因链上，
    // 命令层才能据此标出 detail.network，让前端去做一次连通性探测。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_batch_that_could_not_connect_keeps_the_network_failure_on_its_cause_chain() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/ok.jar"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"jar".to_vec()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/missing.jar"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        let ok = format!("{}/ok.jar", server.uri());
        let missing = format!("{}/missing.jar", server.uri());

        // 全部失败：都连不上。
        let err = batch_error(|dir| {
            vec![
                DownloadTask::new(closed_port_url("a.jar"), dir.join("a.jar")),
                DownloadTask::new(closed_port_url("b.jar"), dir.join("b.jar")),
            ]
        })
        .await;
        assert_eq!(counts(&err), (2, 2));
        assert_eq!(err.to_string(), "库 阶段有 2/2 个文件下载失败");
        assert_eq!(network_failure(&err), Some(NetworkFailure::Connect));

        // 部分失败：一个下好了，另一个连不上。
        let err = batch_error(|dir| {
            vec![
                DownloadTask::new(ok.clone(), dir.join("ok.jar")),
                DownloadTask::new(closed_port_url("b.jar"), dir.join("b.jar")),
            ]
        })
        .await;
        assert_eq!(counts(&err), (2, 1));
        assert_eq!(network_failure(&err), Some(NetworkFailure::Connect));

        // 全部失败，排在前面的是 404：仍挑连不上的那条挂上原因链。
        let err = batch_error(|dir| {
            vec![
                DownloadTask::new(missing.clone(), dir.join("missing.jar")),
                DownloadTask::new(closed_port_url("b.jar"), dir.join("b.jar")),
            ]
        })
        .await;
        assert_eq!(counts(&err), (2, 2));
        assert_eq!(network_failure(&err), Some(NetworkFailure::Connect));

        // 部分失败但服务器回了 404：网络是通的，不能标成断网。
        let err = batch_error(|dir| {
            vec![
                DownloadTask::new(ok.clone(), dir.join("ok2.jar")),
                DownloadTask::new(missing.clone(), dir.join("missing2.jar")),
            ]
        })
        .await;
        assert_eq!(counts(&err), (2, 1));
        assert_eq!(network_failure(&err), None);
        let causes: Vec<String> =
            std::iter::successors(std::error::Error::source(&err), |e| e.source())
                .map(|e| e.to_string())
                .collect();
        assert!(causes.iter().any(|c| c.contains("404")), "{causes:?}");
    }
}
