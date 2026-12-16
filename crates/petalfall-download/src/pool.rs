//! 批量并发下载池。
//!
//! [`DownloadPool`] 控住「同时在下的文件数」，把上千个小文件（如 assets）以合并
//! 并发池的形式跑完，并把总进度经 [`watch`] channel 推给前端。发起前按目标路径去重，避免重复入队
//! 同名任务，再按声明大小从大到小派发。单个文件失败（重试并换源后仍失败）不拖垮整批：失败被收集进
//! [`BatchReport`]，由调用方决定后续处置。
//!
//! 同时在下的文件数还按下载闸的限额封顶（[`DownloadGate::capped_concurrency`]），每派一个文件之前按当时的
//! 限额算：限额在一批下到一半时改了，改低了就等在下的文件减下来再派，改高了立刻多派。这只管派多少个文件；
//! 派出去的文件每发一个请求（整文件、每个分片）还要在闸上占连接名额，名额按同一个闸上全部任务合计封顶，
//! 见 [`crate::gate`]。
//!
//! 挂了取消令牌的池在文件粒度上响应取消：令牌触发后不再派发新文件，进行中的文件在网络等待点上
//! 停下并清掉自己的临时文件，整批以 [`Error::Cancelled`] 返回。引擎装了暂停开关（[`Downloader::with_pause`]）时，
//! 暂停期间不再派发新文件，继续后接着派。
//!
//! 第一轮跑完若只剩少数文件因网络故障失败，等一会儿再把它们跑几轮（收尾重试），见
//! [`DownloadPool::download_all`]：几千个文件的一批里，常有几个文件恰好撞上代理或节点的一阵抖动，
//! 在每个源上都连不上；整批因此判失败、玩家重试时连同前面的步骤再来一遍，代价远大于在这里多等几秒。
//!
//! 线路挂着不回应时，一个文件要把每个源的重试与建连超时都耗完才算失败，一波就是约两分钟。剩下的文件缺了也不要紧的
//! 调用方可以设一个耐心上限，见 [`DownloadPool::with_stall_cutoff`]。

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use tokio::sync::{Notify, watch};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::engine::Downloader;
use crate::error::{Error, Result};
use crate::gate::DownloadGate;
use crate::group::{BatchPriority, DownloadGroup, GroupSlot};
use crate::progress::{DownloadProgress, ProgressReporter};
use crate::task::DownloadTask;

/// 收尾重试最多几轮。
const RETRY_ROUNDS: u32 = 3;
/// 每轮收尾重试前的等待：给代理、镜像节点一点时间从刚才那阵抖动里缓过来。
const RETRY_DELAY: Duration = Duration::from_secs(2);
/// 第一轮因网络故障失败的文件不超过这么多个，才收尾重试。
///
/// 给收尾重试的耗时封顶。重试轮把剩下的文件一次全派出去（并发取文件数与池的文件并发上限中较小者，
/// 门面层默认 64，高于这个上限），一轮就只有一波，耗时约是轮间等待加一个文件在每个源上试满的时间。
/// 限速较低时并发还要按下载闸封顶，可能分成几波，那时限速本来就是瓶颈。
/// 某一轮一个都没救回就停，所以没救回时只多等一轮，每轮都有进展时最多 [`RETRY_ROUNDS`] 轮。
/// 按总数比例放行做不到这一点：几千个文件的一批能放进几十个，并发一旦压不到一波，建连超时下
/// 每个文件约两分钟，一轮就是十几分钟。
const RETRY_MAX_FILES: usize = 32;

/// 单个文件的失败记录。
#[derive(Debug)]
pub struct TaskFailure {
    /// 失败的任务。
    pub task: DownloadTask,
    /// 重试并换源后仍未克服的最终错误。
    pub error: Error,
}

/// 一批下载的结果汇总。
#[derive(Debug)]
pub struct BatchReport {
    /// 去重后的任务总数。
    pub total: usize,
    /// 成功数。
    pub succeeded: usize,
    /// 失败明细：收尾重试后仍失败的文件，各带最后一次的错误。
    pub failures: Vec<TaskFailure>,
}

impl BatchReport {
    /// 是否整批无失败。调用方应据此判定这批下载可否进入下一步。
    pub fn is_success(&self) -> bool {
        self.failures.is_empty()
    }
}

/// 跑一批时可以另外交代的几件事，见 [`DownloadPool::download_batch`]。
#[derive(Default)]
pub struct BatchOptions {
    /// 这一批的进度快照送往哪里；`None` 时回落到池上挂的观察者。池在一组里时不看它，进度并进组里。
    pub sender: Option<watch::Sender<DownloadProgress>>,
    /// 只停这一批的令牌；`None` 时看池上挂的那个。给了就只看它，所以要传池上那个令牌的子令牌。
    pub cancel: Option<CancellationToken>,
    /// 在组里排在哪一档。
    pub priority: BatchPriority,
}

/// 判断还没下完的这些文件能不能都先放过。
type MayLeave = dyn Fn(&[&DownloadTask]) -> bool + Send + Sync;

/// 没有进展时不再等剩下的文件，见 [`DownloadPool::with_stall_cutoff`]。
#[derive(Clone)]
struct StallCutoff {
    idle: Duration,
    may_leave: Arc<MayLeave>,
}

/// 批量并发下载池。
pub struct DownloadPool {
    downloader: Downloader,
    file_concurrency: usize,
    sample_interval: Duration,
    progress: Option<watch::Sender<DownloadProgress>>,
    cancel: Option<CancellationToken>,
    stall: Option<StallCutoff>,
    /// 与别的池合用的文件名额与进度，见 [`DownloadPool::with_group`]。
    group: Option<Arc<DownloadGroup>>,
    /// 每轮收尾重试前的等待，恒为 `RETRY_DELAY`；单元测试调短。
    retry_delay: Duration,
}

impl DownloadPool {
    /// 用给定引擎与并发上限构造。采样间隔默认 100ms（对齐进度刷新节奏）。
    pub fn new(downloader: Downloader, file_concurrency: usize) -> Self {
        Self {
            downloader,
            file_concurrency: file_concurrency.max(1),
            sample_interval: Duration::from_millis(100),
            progress: None,
            cancel: None,
            stall: None,
            group: None,
            retry_delay: RETRY_DELAY,
        }
    }

    /// 覆盖进度采样间隔。
    pub fn with_sample_interval(mut self, interval: Duration) -> Self {
        self.sample_interval = interval;
        self
    }

    /// 给池挂一个默认的进度观察者：`download_all` 没传 `sender` 时每一批都向它推快照。
    ///
    /// 安装流程要连跑好几批（版本 JSON、库、资源），每批由不同的安装器发起、都不传 `sender`；
    /// 挂在池上才能让整条流程的进度都流到同一个观察者。每批的快照各自从 0 计起。
    pub fn with_progress(mut self, sender: watch::Sender<DownloadProgress>) -> Self {
        self.progress = Some(sender);
        self
    }

    /// 给池挂取消令牌：令牌触发后整批以 [`Error::Cancelled`] 返回，临时文件与分片随之清掉。
    pub fn with_cancel(mut self, token: CancellationToken) -> Self {
        self.cancel = Some(token);
        self
    }

    /// 加入一组：与组里别的批合用文件名额，进度并进组里那一份，不再另报。
    pub fn with_group(mut self, group: Arc<DownloadGroup>) -> Self {
        self.group = Some(group);
        self
    }

    /// 所在的组；没加入组时为 `None`。
    pub fn group(&self) -> Option<&Arc<DownloadGroup>> {
        self.group.as_ref()
    }

    /// 连续 `idle` 没有任何下载进展，而还没下完的文件按 `may_leave` 判断都可以先放过时，不再等它们：停下进行中的，
    /// 连同还没轮到的一起以 [`Error::Stalled`] 记进失败明细，照常返回报告。之前已经失败的文件留着自己的错误。
    ///
    /// 进展指网络上读到了字节或有文件下完；重试、换源、又失败了一个都不算。还在往下走、或剩下的里面有放不过的
    /// 文件时照常等。
    pub fn with_stall_cutoff(
        mut self,
        idle: Duration,
        may_leave: impl Fn(&[&DownloadTask]) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.stall = Some(StallCutoff {
            idle,
            may_leave: Arc::new(may_leave),
        });
        self
    }

    /// 批量下载。`sender` 提供则全程推送进度快照（含起始与最终快照），否则回落到
    /// [`with_progress`](Self::with_progress) 挂的观察者。
    ///
    /// 返回汇总报告：即便有文件失败也返回 `Ok(report)`，失败明细在 `report.failures`。返回 `Err`
    /// 只有三种情况：某个下载任务本身 panic（而非下载失败）、引擎内部不变量被破坏，或取消令牌在
    /// 本批完成前触发。无论哪种，都先等已派发的文件全部收尾再返回。
    /// 调用方务必检查 [`BatchReport::is_success`]。
    ///
    /// 第一轮跑完后，若有成功的文件、这一批从网络上读到过字节、因网络故障（连接超时、连接被重置、
    /// 读超时、5xx 之类）失败的文件不超过 32 个，就把这些文件再跑至多 3 轮，每轮先等 2 秒、一次全部派出
    /// （不超过池的文件并发），仍走完整的换源与重试；某一轮一个都没救回来就停。一个都没成、一个字节都
    /// 没读到或失败一大片，多半是断网或线路整体不行，再跑只是让玩家白等，照常直接返回。4xx、密钥被拒、
    /// 主机策略拒绝、超限、校验不符这类确定性失败不重跑，关掉了 [`DownloadTask::tail_retry`] 的文件也不重跑。
    pub async fn download_all(
        &self,
        tasks: Vec<DownloadTask>,
        sender: Option<watch::Sender<DownloadProgress>>,
    ) -> Result<BatchReport> {
        self.download_batch(
            tasks,
            BatchOptions {
                sender,
                ..BatchOptions::default()
            },
        )
        .await
    }

    /// 同 [`download_all`](Self::download_all)，另可给这一批单独的取消令牌与它在组里的档次。
    pub async fn download_batch(
        &self,
        tasks: Vec<DownloadTask>,
        options: BatchOptions,
    ) -> Result<BatchReport> {
        let BatchOptions {
            sender,
            cancel,
            priority,
        } = options;
        let cancel = cancel.or_else(|| self.cancel.clone());
        let started = Instant::now();
        let mut tasks = dedup_by_dest(tasks);
        order_largest_first(&mut tasks);
        let total = tasks.len();
        // 任一任务大小未知即无总量：拿部分和冒充总量，进度条会在最后一刻倒退。
        let total_bytes = tasks.iter().map(|t| t.size).sum::<Option<u64>>();
        let sender = sender.or_else(|| self.progress.clone());
        let reporter = match &self.group {
            Some(group) => {
                ProgressReporter::joined(total as u64, total_bytes, sender, group.progress())
            }
            None => ProgressReporter::new(total as u64, total_bytes, sender),
        };
        reporter.publish(); // 先把 total 发出去，前端立刻能画出「0/total」。
        // 不再等剩下的文件时只停这一批：另起一个令牌，用户的取消仍会传下来。
        let stop = match (&self.stall, &cancel) {
            (None, cancel) => cancel.clone(),
            (Some(_), Some(cancel)) => Some(cancel.child_token()),
            (Some(_), None) => Some(CancellationToken::new()),
        };
        // 派发的任务只读借用同一份列表，不再逐个克隆；只有失败的任务才克隆进报告。
        let batch = Arc::new(Batch {
            done: tasks.iter().map(|_| AtomicBool::new(false)).collect(),
            tasks,
            reporter,
            stop,
        });
        let Batch {
            tasks, reporter, ..
        } = batch.as_ref();
        let _stall_watch = self.stall.clone().map(|cutoff| {
            AbortOnDrop(tokio::spawn(stop_when_stalled(
                batch.clone(),
                cutoff,
                self.downloader.clone(),
            )))
        });

        // 守卫保证本 future 被上层丢弃时采样循环也随之停下，不留一个永远在跑的后台任务。
        let _sampler = if reporter.has_sender() {
            Some(AbortOnDrop(reporter.spawn_sampler(self.sample_interval)))
        } else {
            None
        };

        let first = self
            .run_round(
                &batch,
                (0..total).collect(),
                self.file_concurrency,
                priority,
            )
            .await;
        let mut succeeded = first.succeeded;
        let mut failures = first.failures;
        let mut stopped = first.stopped;
        let mut fatal = first.fatal;
        let mut rounds = 0u32;
        let mut rescued = 0usize;
        let network_failed = failures
            .iter()
            .filter(|(index, err)| may_retry(&tasks[*index], err))
            .count();
        if fatal.is_none()
            && !stopped
            && !any_cancelled(&failures)
            && worth_retrying(succeeded, reporter.transferred_bytes(), network_failed)
        {
            while rounds < RETRY_ROUNDS {
                let (retry, settled): (Vec<_>, Vec<_>) = failures
                    .into_iter()
                    .partition(|(index, err)| may_retry(&tasks[*index], err));
                failures = settled;
                if retry.is_empty() {
                    break;
                }
                rounds += 1;
                tracing::info!(
                    round = rounds,
                    files = retry.len(),
                    delay_ms = self.retry_delay.as_millis() as u64,
                    "批量下载有文件因网络故障失败，稍后收尾重试"
                );
                if !self.pause(batch.stop.as_ref()).await {
                    failures.extend(retry);
                    stopped = true;
                    break;
                }
                let indices: Vec<usize> = retry.into_iter().map(|(index, _)| index).collect();
                // 一轮只派一波：每多分一波，这一轮就多一次完整换源重试的时间。
                let concurrency = indices.len().min(self.file_concurrency);
                let round = self.run_round(&batch, indices, concurrency, priority).await;
                succeeded += round.succeeded;
                rescued += round.succeeded;
                failures.extend(round.failures);
                stopped = round.stopped;
                fatal = round.fatal;
                if fatal.is_some() || stopped || any_cancelled(&failures) || round.succeeded == 0 {
                    break;
                }
            }
        }
        // 停下来却不是用户取消，就是不再等剩下的文件了：它们算失败，整批照常交报告。
        if let Some(cutoff) = &self.stall
            && (stopped || any_cancelled(&failures))
            && !cancel.as_ref().is_some_and(CancellationToken::is_cancelled)
        {
            failures = batch.give_up_on_rest(failures, cutoff.idle);
            stopped = false;
        }
        // 可能重跑的失败文件跑 run_round 时没计入已结束，到这里结局已定。
        let deferred = failures
            .iter()
            .filter(|(index, err)| may_retry(&tasks[*index], err))
            .count();
        reporter.finish_files(deferred as u64);
        reporter.finalize();
        // 两者之差是重传与丢弃分片白传的字节：线路差时这里会明显大于有效字节。
        tracing::info!(
            total,
            succeeded,
            failed = failures.len(),
            rescued,
            retry_rounds = rounds,
            effective_bytes = reporter.effective_bytes(),
            transferred_bytes = reporter.transferred_bytes(),
            elapsed_ms = started.elapsed().as_millis() as u64,
            "批量下载结束"
        );
        if let Some(err) = fatal {
            return Err(err);
        }

        if stopped || any_cancelled(&failures) {
            tracing::debug!(total, succeeded, "批量下载已取消");
            return Err(Error::Cancelled);
        }

        Ok(BatchReport {
            total,
            succeeded,
            failures: failures
                .into_iter()
                .map(|(index, error)| TaskFailure {
                    task: tasks[index].clone(),
                    error,
                })
                .collect(),
        })
    }

    /// 以 `concurrency` 为文件并发上限（限速时再按下载闸封顶），把 `indices` 指向的文件各跑一遍。池在一组里时
    /// 名额改用组里合用的那份，上限再按组的并发封顶，`priority` 定这一批在组里排哪一档，见 [`DownloadGroup::take`]。
    ///
    /// 可能在收尾重试里重跑的失败文件（见 [`may_retry`]）不计入进度的已结束数：先计了再重下，已结束数就会
    /// 超过总数；由 [`download_all`](Self::download_all) 在结局定了以后补记。
    async fn run_round(
        &self,
        batch: &Arc<Batch>,
        indices: Vec<usize>,
        concurrency: usize,
        priority: BatchPriority,
    ) -> Round {
        let gate = self.downloader.gate();
        // 组里的上限管的是各批合计：收尾重试轮只剩几个文件，拿这几个当上限，就要等整组几乎下空才派得出去。
        let wanted = self.group.as_ref().map_or(concurrency, |group| {
            group.concurrency().min(self.file_concurrency)
        });
        let capped = gate.capped_concurrency(wanted);
        if capped < wanted {
            tracing::info!(
                concurrency = wanted,
                capped,
                limit = gate.limit().map(|rate| rate.get()),
                "限速较低，压低同时下载的文件数"
            );
        }
        let slots = Arc::new(Slots::default());
        let mut set: JoinSet<(usize, Result<()>)> = JoinSet::new();
        let mut round = Round::default();
        let planned = indices.len();
        let mut dispatched = 0usize;
        for index in indices {
            // 先占位置再 spawn：在下的文件满了就在此等，起到「文件级并发上限」的节流作用。
            // 等位置期间取消即停止派发：没开始的文件不产生任何临时文件，无需清理。
            let take = async {
                match &self.group {
                    Some(group) => FileSlot::Group(group.take(gate, wanted, priority).await),
                    None => FileSlot::Own(slots.take(gate, concurrency).await),
                }
            };
            let slot = match &batch.stop {
                Some(token) => match token.run_until_cancelled(take).await {
                    Some(slot) => slot,
                    None => break,
                },
                None => take.await,
            };
            // 任务暂停时不再派新文件：已派出的在各自的请求与读取上停住，没派出的连本地已有文件的校验都不做，
            // 进度不会在暂停期间往前走。
            if let Some(pause) = self.downloader.pause_switch() {
                let resumed = match &batch.stop {
                    Some(token) => token.run_until_cancelled(pause.resumed()).await.is_some(),
                    None => {
                        pause.resumed().await;
                        true
                    }
                };
                if !resumed {
                    break;
                }
            }
            let downloader = self.downloader.clone();
            let batch = batch.clone();
            set.spawn(async move {
                let _slot = slot;
                let task = &batch.tasks[index];
                let result = downloader
                    .run(task, Some(&batch.reporter), batch.stop.as_ref())
                    .await;
                batch.done[index].store(result.is_ok(), Ordering::Relaxed);
                if !result.as_ref().is_err_and(|err| may_retry(task, err)) {
                    batch.reporter.finish_file();
                }
                (index, result)
            });
            dispatched += 1;
        }
        round.stopped = dispatched < planned;

        // 取消后也要把已派发的文件等完：它们在网络等待点上很快停下并清掉自己的临时文件，
        // 提前返回会让清理与调用方的后续动作（如删除实例目录）赛跑。
        while let Some(joined) = set.join_next().await {
            match joined {
                Ok((_, Ok(()))) => round.succeeded += 1,
                Ok((index, Err(err))) => round.failures.push((index, err)),
                Err(join) => {
                    if round.fatal.is_none() {
                        round.fatal = Some(Error::TaskJoin(join));
                    }
                }
            }
        }
        round
    }

    /// 收尾重试前的等待；等待中整批被叫停返回 `false`。此刻没有派发中的文件，不必等谁收尾。
    async fn pause(&self, stop: Option<&CancellationToken>) -> bool {
        let sleep = tokio::time::sleep(self.retry_delay);
        match stop {
            Some(token) => token.run_until_cancelled(sleep).await.is_some(),
            None => {
                sleep.await;
                true
            }
        }
    }
}

/// 一轮里在下的文件占着的位置。
#[derive(Default)]
struct Slots {
    busy: AtomicUsize,
    /// 有文件下完、让出了位置。
    freed: Notify,
}

impl Slots {
    /// 等到在下的文件数低于上限再占一个位置。上限是 `concurrency` 按下载闸此刻的限额封顶后的值，限额改了就重新算：
    /// 改低了等在下的减下来，改高了立刻放行。只有派发那一处调用，占位置不会和别人抢。
    async fn take(self: &Arc<Self>, gate: &DownloadGate, concurrency: usize) -> Slot {
        loop {
            // 先拿到两个通知再看数：看完到开始等之间有文件下完或限额改了，也叫得醒。
            let changed = gate.limit_changed();
            let freed = self.freed.notified();
            if self.busy.load(Ordering::Acquire) < gate.capped_concurrency(concurrency) {
                self.busy.fetch_add(1, Ordering::AcqRel);
                return Slot(self.clone());
            }
            tokio::select! {
                () = changed => {}
                () = freed => {}
            }
        }
    }
}

/// 一个在下的文件占着的位置，放下即让出。
struct Slot(Arc<Slots>);

/// 一个在下的文件占着的名额：池不在组里时占自己这一轮的位置，在组里时占组里合用的名额。
#[expect(dead_code, reason = "只拿着它，放下时归还名额")]
enum FileSlot {
    Own(Slot),
    Group(GroupSlot),
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.busy.fetch_sub(1, Ordering::AcqRel);
        self.0.freed.notify_one();
    }
}

/// 一批下载里各轮共用的东西。
struct Batch {
    tasks: Vec<DownloadTask>,
    /// 各个文件下完了没有，下标同 `tasks`。
    done: Vec<AtomicBool>,
    reporter: ProgressReporter,
    /// 叫停这一批的令牌：用户取消，或没有进展、不再等剩下的文件。
    stop: Option<CancellationToken>,
}

impl Batch {
    /// 还没下完的文件的下标，失败过的也在内。
    fn unfinished(&self) -> impl Iterator<Item = usize> {
        self.done
            .iter()
            .enumerate()
            .filter(|(_, done)| !done.load(Ordering::Relaxed))
            .map(|(index, _)| index)
    }

    /// 不再等剩下的文件：被停下的与还没轮到的都记成 [`Error::Stalled`]，`failures` 里原有的失败留着自己的错误。
    fn give_up_on_rest(
        &self,
        failures: Vec<(usize, Error)>,
        idle: Duration,
    ) -> Vec<(usize, Error)> {
        let (halted, mut failures): (Vec<_>, Vec<_>) = failures
            .into_iter()
            .partition(|(_, err)| err.is_cancelled());
        let failed: HashSet<usize> = failures.iter().map(|(index, _)| *index).collect();
        let halted: HashSet<usize> = halted.into_iter().map(|(index, _)| index).collect();
        for index in self.unfinished().filter(|index| !failed.contains(index)) {
            // 跑到一半停下的在 run_round 里已计入已结束，没轮到的在这里补。
            if !halted.contains(&index) {
                self.reporter.finish_file();
            }
            failures.push((
                index,
                Error::Stalled {
                    url: self.tasks[index].url.clone(),
                    idle_secs: idle.as_secs(),
                },
            ));
        }
        failures
    }
}

/// 盯着整批的进展，满足 [`DownloadPool::with_stall_cutoff`] 的条件时叫停这一批。
///
/// 没有进展的时长按走过的节拍累计，不看时钟：电脑睡眠一小时再醒来，网络刚要恢复，不能当成等了一小时。
///
/// 下载闸前有读取在等、任务暂停着也不算停住：那是落樱自己在限速、玩家让它停，不是线路不通。排队等连接名额的
/// 不算进展：占着名额的连接一个字节都收不到时，排队的再多也是线路不通，见 [`DownloadGate::held`]。
async fn stop_when_stalled(batch: Arc<Batch>, cutoff: StallCutoff, downloader: Downloader) {
    let tick = (cutoff.idle / 20).clamp(Duration::from_millis(1), Duration::from_secs(1));
    let progress = || {
        (
            batch.reporter.transferred_bytes(),
            batch.unfinished().count(),
            downloader.held(),
        )
    };
    let mut seen = progress();
    let mut idle = Duration::ZERO;
    loop {
        tokio::time::sleep(tick).await;
        let now = progress();
        if now != seen {
            seen = now;
            idle = Duration::ZERO;
            continue;
        }
        idle += tick;
        if idle < cutoff.idle {
            continue;
        }
        let left: Vec<&DownloadTask> = batch.unfinished().map(|i| &batch.tasks[i]).collect();
        if left.is_empty() || !(cutoff.may_leave)(&left) {
            continue;
        }
        tracing::warn!(
            left = left.len(),
            idle_secs = idle.as_secs(),
            "批量下载一直没有进展，剩下的文件都可以先放过，不再等待"
        );
        if let Some(stop) = &batch.stop {
            stop.cancel();
        }
        return;
    }
}

/// 一轮派发的结果。
#[derive(Default)]
struct Round {
    succeeded: usize,
    /// 失败文件在任务列表里的下标与这一轮的错误。
    failures: Vec<(usize, Error)>,
    /// 整批被叫停时还有文件没派发。
    stopped: bool,
    /// 让整批失败的错误（任务 panic、内部错误）。记下后继续收完已派发的文件，再统一返回。
    fatal: Option<Error>,
}

fn any_cancelled(failures: &[(usize, Error)]) -> bool {
    failures.iter().any(|(_, err)| err.is_cancelled())
}

/// 这次失败之后，这个文件还可能在收尾重试里重跑：失败出在网络上，调用方也没有关掉它的收尾重试。
fn may_retry(task: &DownloadTask, err: &Error) -> bool {
    task.tail_retry && err.is_transient_network()
}

/// 第一轮的结果值不值得收尾重试：一个都没成、或这一批没从网络上读到过一个字节的多半是断网或源全挂，
/// 因网络故障失败的超过 [`RETRY_MAX_FILES`] 个多半是线路整体不行，这几种再跑几轮只是让玩家白等。
///
/// 成功数之外还要看读到的字节：本地已有、校验通过而跳过的文件也计入成功数，补全类的批次里绝大多数文件
/// 都是这样跳过的，断网时成功数照样大于 0。同理门槛只能按失败数封顶，不能按占总数的比例：比例会随跳过的
/// 文件水涨船高，既说明不了线路好坏，也封不住重试的耗时。
fn worth_retrying(succeeded: usize, transferred: u64, network_failed: usize) -> bool {
    succeeded > 0 && transferred > 0 && (1..=RETRY_MAX_FILES).contains(&network_failed)
}

/// 后台任务句柄：被丢弃时中止任务。
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// 按目标路径去重，保留首次出现，丢弃后续同目标任务（下载重复任务检测）。
fn dedup_by_dest(tasks: Vec<DownloadTask>) -> Vec<DownloadTask> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(tasks.len());
    for task in tasks {
        if seen.insert(task.dest.clone()) {
            out.push(task);
        } else {
            tracing::debug!(dest = %task.dest.display(), "已存在同目标任务，跳过重复入队");
        }
    }
    out
}

/// 最长作业优先：按声明大小从大到小排，大小未知的排最后，同级保持原序。
///
/// 池是固定并发的信号量；按清单原序下发时，收尾阶段往往只剩几个还没跑完的大文件，并发度从
/// 几十掉到个位数，总带宽跟着塌。大的先开工、小的填进空隙，收尾时仍有足够任务在跑——一批整合包
/// 文件里最大的 8 个占了 53.8% 的字节，而 51 个小文件加起来只有 1.6%。估不出耗时的不占前排。
fn order_largest_first(tasks: &mut [DownloadTask]) {
    tasks.sort_by_key(|task| std::cmp::Reverse(task.size));
}

#[cfg(test)]
mod cap_tests;

#[cfg(test)]
mod retry_tests;

#[cfg(test)]
mod stall_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sized(name: &str, size: Option<u64>) -> DownloadTask {
        let task = DownloadTask::new(format!("https://e/{name}"), name);
        match size {
            Some(size) => task.with_size(size),
            None => task,
        }
    }

    fn names(tasks: &[DownloadTask]) -> Vec<&str> {
        tasks.iter().map(|t| t.dest.to_str().unwrap()).collect()
    }

    #[test]
    fn largest_tasks_are_dispatched_first() {
        let mut tasks = vec![
            sized("small", Some(1)),
            sized("huge", Some(1 << 30)),
            sized("mid", Some(1 << 20)),
        ];
        order_largest_first(&mut tasks);
        assert_eq!(names(&tasks), vec!["huge", "mid", "small"]);
    }

    #[test]
    fn unknown_sizes_go_last_and_ties_keep_input_order() {
        let mut tasks = vec![
            sized("unknown-a", None),
            sized("tie-a", Some(10)),
            sized("big", Some(999)),
            sized("unknown-b", None),
            sized("tie-b", Some(10)),
            sized("zero", Some(0)),
        ];
        order_largest_first(&mut tasks);
        assert_eq!(
            names(&tasks),
            vec!["big", "tie-a", "tie-b", "zero", "unknown-a", "unknown-b"]
        );
    }

    #[test]
    fn ordering_empty_or_single_is_a_no_op() {
        let mut empty: Vec<DownloadTask> = Vec::new();
        order_largest_first(&mut empty);
        assert!(empty.is_empty());
        let mut one = vec![sized("only", Some(5))];
        order_largest_first(&mut one);
        assert_eq!(names(&one), vec!["only"]);
    }

    #[test]
    fn dedup_keeps_first_by_dest() {
        let tasks = vec![
            DownloadTask::new("https://a/1", "out/x.jar"),
            DownloadTask::new("https://b/2", "out/x.jar"), // 同目标，丢弃
            DownloadTask::new("https://c/3", "out/y.jar"),
        ];
        let deduped = dedup_by_dest(tasks);
        assert_eq!(deduped.len(), 2);
        assert_eq!(deduped[0].url, "https://a/1");
        assert_eq!(deduped[0].dest, PathBuf::from("out/x.jar"));
        assert_eq!(deduped[1].dest, PathBuf::from("out/y.jar"));
    }

    #[test]
    fn retry_only_when_few_files_failed_on_the_network() {
        // 几千个文件的一批里只有几个因网络故障失败。
        assert!(worth_retrying(3573, 1 << 30, 4));
        assert!(worth_retrying(1, 1, 32));
        assert!(
            !worth_retrying(3544, 1 << 30, 33),
            "门槛不随批次大小放宽，几千个文件的一批也一样"
        );
        assert!(!worth_retrying(0, 4096, 5), "一个都没成多半是断网");
        assert!(!worth_retrying(0, 0, 1));
        assert!(
            !worth_retrying(3573, 0, 4),
            "成功的全是跳过的已有文件，没读到过一个字节"
        );
        assert!(!worth_retrying(5, 4096, 0), "没有网络故障无需重试");
    }

    #[test]
    fn empty_report_is_success() {
        let report = BatchReport {
            total: 0,
            succeeded: 0,
            failures: Vec::new(),
        };
        assert!(report.is_success());
    }
}
