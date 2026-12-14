// 下载任务页的纯函数：分组与筛选、行内元信息、剩余时间与用时、吞吐总览、曲线几何、取消前的确认判定。
// 页面组件只负责把这些结果画出来，规则都在这里，便于不挂界面直接测。

import type { IconName } from "../../art/Icon";
import { CONFIRM_COPY, TASK_STATUS_LABEL, TASK_TEXT, taskFailureReason, taskPhaseText } from "../../copy/flows";
import { formatBytes, formatPlaytime, formatRelativeLabel, formatSpeed, percent } from "../../domain/format";
import { MAX_PARALLEL_TASKS } from "../../domain/limits";
import type { Task, TaskKind } from "../../domain/types";
import type { RouteOf, TaskFilter } from "../../state/route";
import { attemptTaskId, batchTrack, DOWNLOADS_WHEN_RUNNING, isStartedTask, KEEPS_DOWNLOADS_COMMANDS, modpackTaskDownloads, modpackTaskOp, SUBSCRIBE_SIGNED_COMMAND } from "../../state/tasks";
import { CHART_CEILING_DECAY, CHART_MIN_CEILING_BPS, CHART_STEP, CHART_VIEW, ETA_WINDOW_SAMPLES, THROUGHPUT_KEPT, THROUGHPUT_SAMPLES } from "./constants";
import { TASKS_COPY } from "./copy";

/** 任务类别的线性图标。修复补的是游戏文件，与新建实例同用「游戏本体」的图标。 */
export const KIND_ICON: Readonly<Record<TaskKind, IconName>> = {
  game: "box",
  loader: "layers",
  mod: "mod",
  modpack: "modpack",
  java: "java",
  resourcepack: "resource-pack",
  shader: "shader",
  datapack: "datapack",
  repair: "box",
  world_backup: "world",
  world_restore: "world",
  modpack_export: "modpack",
  instance_move: "folder-open",
  instance_clone: "copy",
  instance_upgrade: "arrow-up",
  world_import: "world",
  world_copy: "world",
};

/** 备份、恢复、导入与复制存档、移到别的游戏目录、复制实例只碰本机文件，断网时重试照样能成；导出要向平台反查 Mod，其余都要下载。 */
const OFFLINE_RETRY_KINDS: ReadonlySet<TaskKind> = new Set(["world_backup", "world_restore", "world_import", "world_copy", "instance_move", "instance_clone"]);

export function retryNeedsNetwork(task: Task): boolean {
  return !OFFLINE_RETRY_KINDS.has(task.kind);
}

export const TASK_FILTERS = ["all", "active", "done", "failed"] as const satisfies readonly TaskFilter[];

// ---------------------------------------------------------------- 路由

/** 路由不带筛选即「全部」：侧栏与快览进页时都不带参数。 */
export function filterOf(route: RouteOf<"tasks">): TaskFilter {
  return route.filter === undefined ? "all" : route.filter;
}

/** 「全部」写回成不带参数的路由，与侧栏进页的路由相同，再点侧栏不会多出一条历史。 */
export function filterRoute(filter: TaskFilter): RouteOf<"tasks"> {
  return filter === "all" ? { page: "tasks" } : { page: "tasks", filter };
}

// ---------------------------------------------------------------- 分组

export interface TaskBuckets {
  /**
   * 运行中与排队中都按队列（数组）顺序：入队追加到末尾、重试移到末尾，数组顺序就是加入队列的先后。
   * 运行中含暂停着的：命令还在跑，照样占着并行通道。
   */
  running: Task[];
  queued: Task[];
  /** 已结束的三类各自按结束时刻从新到旧。 */
  done: Task[];
  /** 失败与取消合在一起，对应筛选「失败与取消」。 */
  ended: Task[];
  finished: Task[];
}

/** 已结束任务的结束时刻；没有是状态层的契约错误。 */
export function finishedAtOf(task: Task): number {
  if (task.finishedAt === null) throw new Error(`已结束的任务 ${task.id} 没有结束时刻`);
  return task.finishedAt;
}

const newestFirst = (a: Task, b: Task) => finishedAtOf(b) - finishedAtOf(a);

export function bucketTasks(tasks: readonly Task[]): TaskBuckets {
  const running = tasks.filter(isStartedTask);
  const queued = tasks.filter((t) => t.status === "queued");
  const done = tasks.filter((t) => t.status === "done").sort(newestFirst);
  const ended = tasks.filter((t) => t.status === "failed" || t.status === "cancelled").sort(newestFirst);
  const finished = [...done, ...ended].sort(newestFirst);
  return { running, queued, done, ended, finished };
}

export function filterCounts(b: TaskBuckets): Readonly<Record<TaskFilter, number>> {
  const active = b.running.length + b.queued.length;
  return { all: active + b.finished.length, active, done: b.done.length, failed: b.ended.length };
}

/**
 * 页头副标题。「下载中」只数下载类；排队的都还没开始，不分类别。
 * 只有本地任务在跑、也没有排队的时候，「0 个下载中，0 个排队」读起来像队列是空的，改说进行中的个数。
 * 有暂停着的任务时单独说出来，它们不算下载中。
 */
export function subtitleOf(b: TaskBuckets): string {
  if (b.running.length + b.queued.length === 0) return TASKS_COPY.subtitleIdle;
  const paused = b.running.filter((t) => t.status === "paused").length;
  const downloading = b.running.filter((t) => t.status === "running" && DOWNLOADS_WHEN_RUNNING[t.kind]).length;
  if (paused > 0) return TASKS_COPY.subtitlePaused(downloading, paused, b.queued.length);
  if (downloading === 0 && b.queued.length === 0) return TASKS_COPY.subtitleLocal(b.running.length);
  return TASKS_COPY.subtitleActive(downloading, b.queued.length);
}

/**
 * 列表分组用的桶：刚完成、还在收尾的任务（finishing）仍算运行中，留在它原来的位置上把进度条推满，收尾结束才进已结束。
 * 计数、副标题与筛选都按真实状态，不经这里。
 */
export function listBuckets(tasks: readonly Task[], finishing: ReadonlySet<string>): TaskBuckets {
  const held = (t: Task) => t.status === "done" && finishing.has(t.id);
  const rest = bucketTasks(tasks.filter((t) => !held(t)));
  return { ...rest, running: tasks.filter((t) => isStartedTask(t) || held(t)) };
}

export interface TaskGroup {
  /**
   * 分组容器的身份。已完成、失败与取消都是已结束的子集，用同一个键：换筛选时同一个列表沿用下来，
   * 留下的行原地不动、离开的淡出、其余的滑到新位置，而不是整张列表拆掉重建。
   */
  key: "active" | "finished";
  /** 只有「全部」分组时才有组标题。 */
  label: string | null;
  tasks: Task[];
}

/** 当前筛选下要画的分组，空组不出现；返回空数组即这个筛选下没有任务。 */
export function taskGroups(b: TaskBuckets, filter: TaskFilter): TaskGroup[] {
  const active = [...b.running, ...b.queued];
  let groups: TaskGroup[];
  switch (filter) {
    case "all":
      groups = [
        { key: "active", label: TASKS_COPY.group.active(active.length), tasks: active },
        { key: "finished", label: TASKS_COPY.group.finished(b.finished.length), tasks: b.finished },
      ];
      break;
    case "active":
      groups = [{ key: "active", label: null, tasks: active }];
      break;
    case "done":
      groups = [{ key: "finished", label: null, tasks: b.done }];
      break;
    case "failed":
      groups = [{ key: "finished", label: null, tasks: b.ended }];
      break;
  }
  return groups.filter((g) => g.tasks.length > 0);
}

/** 下载进度快照只改这几个字段。 */
const PROGRESS_FIELDS: ReadonlySet<string> = new Set<keyof Task>(["progress", "bytes", "totalBytes", "doneBytes", "transferredBytes", "batchTransferred", "batchFiles", "batchId", "phase", "speedBps"]);

function sameApartFromProgress(a: Task, b: Task): boolean {
  if (a === b) return true;
  const keys = Object.keys(a) as (keyof Task)[];
  if (keys.length !== Object.keys(b).length) return false;
  return keys.every((key) => PROGRESS_FIELDS.has(key) || Object.is(a[key], b[key]));
}

/**
 * 两张任务表除了下载进度以外完全相同：任务没有增删、没有换状态、没有重试。页面按它订阅任务表，
 * 每 100 ms 一次的进度只让进度相关的部件（吞吐卡、通道卡、运行中的那一行）各自重渲染，分组、筛选与已结束的行不动。
 * 不认识的字段一律算结构：以后给任务加了字段，宁可多重排一次，也不漏掉变化。
 */
export function sameTaskLayout(a: readonly Task[], b: readonly Task[]): boolean {
  return a.length === b.length && a.every((task, i) => sameApartFromProgress(task, b[i]));
}

/** 还没有分配过通道时的上一次分配：全部空闲。 */
export const NO_LANES: readonly (string | null)[] = Array.from({ length: MAX_PARALLEL_TASKS }, () => null);

/**
 * 三条并行通道各放哪个任务；空闲的通道为 null。previous 是上一次各通道里任务的 id。
 * 通道粘住任务：上一次在哪条通道，只要还在跑、或刚完成还在收尾（finishing），就留在哪条，别的任务结束不会让它换道。
 * 新开始的任务按开始顺序填进编号最小的空通道；收尾的任务还占着通道、一时没有空位的，先不画，等它让出来。
 */
export function laneSlots(previous: readonly (string | null)[], running: readonly Task[], finishing: readonly Task[]): (Task | null)[] {
  if (running.length > MAX_PARALLEL_TASKS) throw new Error(`同时运行的任务有 ${running.length} 个，超过了上限 ${MAX_PARALLEL_TASKS}`);
  if (previous.length !== MAX_PARALLEL_TASKS) throw new Error(`上一次的通道分配有 ${previous.length} 条，应为 ${MAX_PARALLEL_TASKS} 条`);
  const present = new Map([...running, ...finishing].map((t) => [t.id, t]));
  // 上一次的任务已经离开（结束、收尾完、被取消）：这条通道空出来
  const lanes = previous.map((id) => {
    const stay = id === null ? undefined : present.get(id);
    return stay === undefined ? null : stay;
  });
  const placed = new Set(lanes.flatMap((t) => (t === null ? [] : [t.id])));
  for (const task of running) {
    if (placed.has(task.id)) continue;
    const free = lanes.indexOf(null);
    if (free === -1) break;
    lanes[free] = task;
    placed.add(task.id);
  }
  return lanes;
}

// ---------------------------------------------------------------- 时间

/**
 * 剩余时间：不足 60 秒按 5 秒向上取整（逐秒跳动的个位数没有意义），不足 1 小时按分钟向上取整，更久不再细说。
 * 算不出（速度为 0 带来的无穷）或已经下完时写「即将完成」。
 */
export function etaText(seconds: number): string {
  if (Number.isNaN(seconds)) throw new Error("剩余时间不能是 NaN");
  if (!Number.isFinite(seconds) || seconds <= 0) return TASKS_COPY.eta.soon;
  if (seconds < 60) {
    const rounded = Math.ceil(seconds / 5) * 5;
    if (rounded < 60) return TASKS_COPY.eta.seconds(rounded);
  }
  if (seconds < 3600) return TASKS_COPY.eta.minutes(Math.ceil(seconds / 60));
  return TASKS_COPY.eta.overHour;
}

/** 用时：不足 60 秒写秒（至少 1 秒），否则按游玩时长的写法写分钟与小时。 */
export function durationText(ms: number): string {
  if (!Number.isFinite(ms) || ms < 0) throw new Error(`用时必须是非负有限数，收到 ${ms}`);
  const seconds = Math.round(ms / 1000);
  if (seconds < 60) return TASKS_COPY.took.seconds(Math.max(1, seconds));
  return formatPlaytime(ms / 60_000);
}

// ---------------------------------------------------------------- 吞吐采样

export interface ThroughputSample {
  /** 这一秒所有运行中任务的速度之和。 */
  total: number;
  /** 这一秒各任务的速度，键是这一次尝试的 taskId：重试后的新尝试不沿用上一次的速度。 */
  tasks: Readonly<Record<string, number>>;
}

export function takeSample(running: readonly Task[]): ThroughputSample {
  const tasks: Record<string, number> = {};
  let total = 0;
  for (const t of running) {
    tasks[attemptTaskId(t)] = t.speedBps;
    total += t.speedBps;
  }
  return { total, tasks };
}

/** 追加一个采样，只留最近 THROUGHPUT_KEPT 个（窗口再多一个，见常量）。 */
export function pushSample(history: readonly ThroughputSample[], sample: ThroughputSample): ThroughputSample[] {
  return [...history, sample].slice(-THROUGHPUT_KEPT);
}

function mean(values: readonly number[]): number {
  return values.reduce((sum, v) => sum + v, 0) / values.length;
}

/**
 * 估算剩余时间用的速度：最近 ETA_WINDOW_SAMPLES 秒的平均。窗口里还没有这个任务的采样（刚开始），
 * 或平均下来为 0（刚从停顿里恢复），用当前的瞬时速度。
 */
export function etaSpeed(history: readonly ThroughputSample[], task: Task): number {
  const key = attemptTaskId(task);
  const recent = history
    .slice(-ETA_WINDOW_SAMPLES)
    .filter((s) => Object.hasOwn(s.tasks, key))
    .map((s) => s.tasks[key]);
  if (recent.length === 0) return task.speedBps;
  const avg = mean(recent);
  return avg > 0 ? avg : task.speedBps;
}

/** 总览的剩余时间速度：规则同 etaSpeed，对象换成总速度。 */
export function totalEtaSpeed(history: readonly ThroughputSample[], current: number): number {
  const recent = history.slice(-ETA_WINDOW_SAMPLES).map((s) => s.total);
  if (recent.length === 0) return current;
  const avg = mean(recent);
  return avg > 0 ? avg : current;
}

// ---------------------------------------------------------------- 行内元信息

export interface RowMeta {
  left: string;
  right: string;
  /** 左侧是失败原因，用危险色。 */
  danger: boolean;
}

export interface RowMetaContext {
  /** queued 任务在队里的位次（从 1 计）；其余状态为 null。 */
  queuePosition: number | null;
  /** 估算剩余时间用的速度（etaSpeed）。 */
  etaSpeed: number;
  /** 写出来的速度：平滑过、换字有节制的那个（lib/progress-display 的 useDisplaySpeed），不是每 100 ms 一跳的瞬时值。 */
  speed: number;
  /**
   * 写出来的已下字节：按节拍换字的那个（lib/progress-display 的 useDisplayCount），不是每 100 ms 一跳的原值。
   * 只有运行中的行用到，已下大小与剩余时间都按它算。
   */
  bytes: number;
  /** 相对时间的参照时刻。 */
  now: number;
}

function sizeOrPending(bytes: number | null): string {
  return bytes === null ? TASKS_COPY.row.sizePending : formatBytes(bytes);
}

/**
 * 分步任务这一步还没认下下载批次时，字节与速度还是上一批留下的，写出来像在下这一步，所以只写在第几步；
 * 认下之后写的量与剩余时间都是这一步这一批的。
 * 量与剩余时间都按写出来的已下字节算：剩余时间挨着已下大小，两段字同一拍换，不各跳各的。
 */
function runningMeta(task: Task, speedForEta: number, shownSpeed: number, shownBytes: number): { left: string; right: string } {
  const left = startedLeft(task, shownBytes);
  if (task.phase !== null && task.phase.batch === null) return { left, right: "" };
  const total = task.totalBytes;
  if (task.speedBps <= 0) return { left, right: TASKS_COPY.row.waitingData };
  // 总量未知时估不出剩余时间，只报速度
  if (total === null) return { left, right: formatSpeed(shownSpeed) };
  const speed = speedForEta > 0 ? speedForEta : task.speedBps;
  return { left, right: TASKS_COPY.row.speedEta(formatSpeed(shownSpeed), etaText(Math.max(0, total - shownBytes) / speed)) };
}

/** 运行中与暂停着的行左侧：在第几步、下了多少（见 runningMeta）。 */
function startedLeft(task: Task, shownBytes: number): string {
  if (task.phase !== null && task.phase.batch === null) return taskPhaseText(task.phase, "short");
  const total = task.totalBytes;
  const amount =
    total === null ? (shownBytes > 0 ? TASKS_COPY.row.transferPending(formatBytes(shownBytes)) : TASKS_COPY.row.sizePending) : TASKS_COPY.row.transfer(formatBytes(shownBytes), formatBytes(total));
  return task.phase === null ? amount : `${taskPhaseText(task.phase, "short")} · ${amount}`;
}

/**
 * 完成行的量。下载类写这一次尝试跨批次实际传输的字节（一次安装连跑好几批，最后一批只是其中一段）：有效字节含跳过的完整文件，
 * 补全时比真正下载的多出几百 MB，不能当下载量说。一个字节都没传就是文件都已就绪。
 * 较早写入的下载记录没有传输量，不写，也不说已就绪：那时到底下了多少已经无从得知。
 * 导出、备份、恢复没有网络传输，写处理的字节，没处理过什么时不写。
 */
function doneAmount(task: Task): string | null {
  if (!DOWNLOADS_WHEN_RUNNING[task.kind]) return task.doneBytes > 0 ? formatBytes(task.doneBytes) : null;
  if (task.transferredBytes === null) return null;
  return task.transferredBytes > 0 ? formatBytes(task.transferredBytes) : TASKS_COPY.row.doneReady;
}

/**
 * 完成行左侧的「量 · 用时」。用时从这一次尝试开始运行算起，扣掉暂停的时长，不含排队等待，也不含之前失败的尝试；
 * 较早写入的任务记录没有开始时刻，不写用时，而不是拿加入队列的时刻冒充。
 * 运行期间系统时钟往回调过时结束时刻会早于开始时刻（或扣掉暂停后为负）：几个时刻都是真实记下的，只是用时无从得知，同样不写；
 * 任务表会落盘，按契约错误抛出的话下载任务页每次打开都崩，清理已结束任务的按钮也在这一页上。
 */
function doneSummary(task: Task): string {
  const amount = doneAmount(task);
  const elapsed = task.startedAt === null ? null : finishedAtOf(task) - task.startedAt - task.pausedMs;
  const took = elapsed === null || elapsed < 0 ? null : durationText(elapsed);
  if (amount !== null && took !== null) return TASKS_COPY.row.doneWithAmount(amount, took);
  if (took !== null) return TASKS_COPY.row.doneNoSize(took);
  if (amount !== null) return amount;
  return TASK_STATUS_LABEL.done;
}

export function rowMeta(task: Task, ctx: RowMetaContext): RowMeta {
  let meta: RowMeta;
  switch (task.status) {
    case "running":
      meta = { ...runningMeta(task, ctx.etaSpeed, ctx.speed, ctx.bytes), danger: false };
      break;
    // 暂停着没有速度可言，剩余时间也就无从估算：右侧只写状态
    case "paused":
      meta = { left: startedLeft(task, ctx.bytes), right: TASK_STATUS_LABEL.paused, danger: false };
      break;
    case "queued": {
      if (ctx.queuePosition === null) throw new Error(`排队中的任务 ${task.id} 没有队列位次`);
      meta = { left: TASK_TEXT.queuePosition(ctx.queuePosition), right: sizeOrPending(task.totalBytes), danger: false };
      break;
    }
    case "done":
      meta = { left: doneSummary(task), right: formatRelativeLabel(finishedAtOf(task), ctx.now), danger: false };
      break;
    case "failed": {
      if (task.error === null) throw new Error(`失败的任务 ${task.id} 没有失败原因`);
      meta = { left: TASKS_COPY.row.failed(taskFailureReason(task.error)), right: formatRelativeLabel(finishedAtOf(task), ctx.now), danger: true };
      break;
    }
    case "cancelled":
      meta = { left: TASKS_COPY.row.cancelledAt(percent(task.progress)), right: formatRelativeLabel(finishedAtOf(task), ctx.now), danger: false };
      break;
  }
  if (task.attempt >= 2) meta = { ...meta, left: `${meta.left} · ${TASK_TEXT.attempt(task.attempt)}` };
  return meta;
}

// ---------------------------------------------------------------- 吞吐总览

/** running：有在跑的；paused：没有在跑的，开始了的都暂停着；waiting：只有排队的。 */
export type OverviewLabel = "running" | "paused" | "waiting" | "idle";

export interface Overview {
  label: OverviewLabel;
  /** 运行中任务的瞬时速度之和。 */
  speed: number;
  /** 总量已知的活动任务：已下字节之和与总字节之和。总量未知的任务两边都不计，避免进度超过 100%。 */
  downloaded: number;
  total: number;
  /** 0-1；没有总量已知的活动任务时为 null（进度环圆心写「--」，而不是一个没有意义的 0%）。 */
  fraction: number | null;
  /** 有活动任务且全是本地读写（导出、备份、恢复）：这时字节不是下载来的。 */
  localOnly: boolean;
}

export function overviewOf(b: TaskBuckets): Overview {
  const active = [...b.running, ...b.queued];
  let downloaded = 0;
  let total = 0;
  for (const t of active) {
    if (t.totalBytes === null) continue;
    total += t.totalBytes;
    downloaded += Math.min(t.bytes, t.totalBytes);
  }
  const speed = b.running.reduce((sum, t) => sum + t.speedBps, 0);
  const label: OverviewLabel = b.running.some((t) => t.status === "running") ? "running" : b.running.length > 0 ? "paused" : active.length > 0 ? "waiting" : "idle";
  const localOnly = active.length > 0 && !active.some((t) => DOWNLOADS_WHEN_RUNNING[t.kind]);
  return { label, speed, downloaded, total, fraction: total > 0 ? downloaded / total : null, localOnly };
}

/**
 * 总进度环的平滑标识：活动任务连同各自所在的批次。有任务结束或入队、某个任务换了批次时标识就变，
 * 环直接跳到按新集合加权的值，不从旧值倒退着动画过去；标识不变时只增不减。
 * 环画的是各任务当前这一批的字节，所以分步任务也按批次认（batchTrack），不用它整次尝试不变的 progressTrack：
 * 那样换批次时标识不变，第一批下完环就停在满格。标题栏下载入口的汇总环（shell/DownloadPeek 的 overallTrack）同理。
 */
export function overviewTrack(active: readonly Task[]): string {
  return active.map(batchTrack).sort().join("\n");
}

/**
 * 总览副行：剩余字节与剩余时间；没有任何下载流量时写「等待数据」。downloaded 是写出来的已下字节（按节拍换字的那个，
 * 与「已下载」小统计同一个），不是 o.downloaded 的原值：剩余字节与旁边的已下载同一拍换。
 */
export function overviewRemaining(o: Overview, downloaded: number, speedForEta: number): string {
  const remaining = Math.max(0, o.total - downloaded);
  // 开始了的都暂停着：近几秒的平均速度还不是 0，照它估出来的剩余时间不会兑现
  if (o.label === "paused") return TASKS_COPY.flow.remaining(formatBytes(remaining), TASK_STATUS_LABEL.paused);
  const speed = speedForEta > 0 ? speedForEta : o.speed;
  return TASKS_COPY.flow.remaining(formatBytes(remaining), speed > 0 ? etaText(remaining / speed) : TASKS_COPY.row.waitingData);
}

// ---------------------------------------------------------------- 吞吐曲线

export interface ChartGeometry {
  line: string;
  area: string;
  /** 采满一个窗口且全部为 0：曲线贴底，改为显示「最近 N 秒没有下载流量」。 */
  idle: boolean;
}

/**
 * 曲线纵轴的上限：至少 CHART_MIN_CEILING_BPS，不低于要画的任何一个采样；峰值滑出窗口后不一下子落到新的最大值，
 * 每个采样只回落到上一次的 CHART_CEILING_DECAY 倍。previous 是上一个采样时的上限，第一次为 null。
 */
export function chartCeiling(previous: number | null, totals: readonly number[]): number {
  const drawn = totals.slice(-THROUGHPUT_KEPT);
  return Math.max(CHART_MIN_CEILING_BPS, ...drawn, previous === null ? 0 : previous * CHART_CEILING_DECAY);
}

/**
 * 最近的总速度曲线：画 THROUGHPUT_KEPT 个点，不足时左侧补 0，点距 CHART_STEP。最新的一个在视图右缘外一格，最旧的一个在左缘：
 * 调用方让整条曲线在一个采样间隔里向左滑一格、新采样到时复位，最新的那个就从右缘外滑进来，曲线连续地走，不是每秒整条跳一格。
 * 补的 0 只是画图用的：采样从进页才开始，更早有没有流量不知道，窗口没采满就不能说这段时间没有流量。
 */
export function chartGeometry(totals: readonly number[], ceiling: number): ChartGeometry {
  const drawn = totals.slice(-THROUGHPUT_KEPT);
  if (drawn.some((v) => v > ceiling)) throw new Error(`纵轴上限 ${ceiling} 低于要画的采样，曲线会画出视图`);
  const padded = [...Array<number>(THROUGHPUT_KEPT - drawn.length).fill(0), ...drawn];
  const { height, peak } = CHART_VIEW;
  const points = padded.map((v, i) => `${(i * CHART_STEP).toFixed(2)},${(height - (v / ceiling) * peak).toFixed(2)}`);
  const line = points.map((p, i) => `${i === 0 ? "M" : "L"}${p}`).join(" ");
  const right = ((THROUGHPUT_KEPT - 1) * CHART_STEP).toFixed(2);
  const visible = totals.slice(-THROUGHPUT_SAMPLES);
  return { line, area: `${line} L${right},${height} L0,${height} Z`, idle: visible.length === THROUGHPUT_SAMPLES && visible.every((v) => v === 0) };
}

// ---------------------------------------------------------------- 取消前的确认

export interface CancelConfirm {
  title: string;
  body: string;
  confirmLabel: string;
  cancelLabel: string;
  tone: "danger";
}

/** 取消后会动到实例本体的任务：新建与导入（取消即撤掉实例，整合包导入与首次订阅的已下载文件留给下一次）、修复（实例停在文件不完整）。 */
const CREATE_COMMANDS = new Set(["install_version", "install_modpack", "import_foreign_instance", SUBSCRIBE_SIGNED_COMMAND]);
const REPAIR_COMMAND = "repair_instance";

/** 实例级任务的实例名。实例 id 就是版本目录名，也是显示名。 */
function instanceNameOf(task: Task): string {
  if (task.instanceId === null) throw new Error(`实例级任务 ${task.id} 没有关联实例`);
  return task.instanceId;
}

/**
 * 取消单个任务前要不要确认、确认什么。只有运行中的实例级任务要确认：排队中的取消只是移出队列，
 * Mod、资源、Java 任务取消后只丢弃临时文件，代价都很小。
 * 整合包的就地更新、回滚与中断后的收尾在替换文件开始之后不再理会取消，点了也会做完，要先说清楚；
 * 回滚与中断后的收尾不下载，取消键不写「继续下载」。
 */
export function cancelConfirm(task: Task): CancelConfirm | null {
  if (!isStartedTask(task)) return null;
  const tail = { cancelLabel: CONFIRM_COPY.keepDownloading, tone: "danger" } as const;
  if (KEEPS_DOWNLOADS_COMMANDS.has(task.spec.command)) return { ...CONFIRM_COPY.cancelImport(task.title, instanceNameOf(task)), ...tail };
  if (CREATE_COMMANDS.has(task.spec.command)) return { ...CONFIRM_COPY.cancelCreate(task.title, instanceNameOf(task)), ...tail };
  if (task.spec.command === REPAIR_COMMAND) return { ...CONFIRM_COPY.cancelRepair(task.title, instanceNameOf(task)), ...tail };
  const op = modpackTaskOp(task);
  if (op !== null) {
    const cancelLabel = modpackTaskDownloads(task) ? CONFIRM_COPY.keepDownloading : CONFIRM_COPY.keepTasks;
    return { ...CONFIRM_COPY.cancelModpackUpdate(task.title, instanceNameOf(task)), cancelLabel, tone: "danger" };
  }
  return null;
}

/**
 * 全部取消一律确认。排队中的新建任务被取消后占位实例同样消失，排队中的修复任务同样让实例停在不完整，
 * 所以两类计数都包括排队中的。
 */
export function cancelAllConfirm(active: readonly Task[]): CancelConfirm {
  const creating = active.filter((t) => CREATE_COMMANDS.has(t.spec.command)).length;
  const repairing = active.filter((t) => t.spec.command === REPAIR_COMMAND).length;
  const downloads = active.filter((t) => DOWNLOADS_WHEN_RUNNING[t.kind]).length;
  return { ...CONFIRM_COPY.cancelAll(active.length, creating, repairing, downloads), cancelLabel: downloads > 0 ? CONFIRM_COPY.keepDownloading : CONFIRM_COPY.keepTasks, tone: "danger" };
}
