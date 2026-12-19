// 长任务的关联、取消与任务日志，以及后端进度事件 petalfall://core-event。
// 安装版本、装 Mod、装 Java、修复、整合包、启动这些长命令都带 taskId 参数；
// 进度事件带 task_id 用来区分并行的任务，不带 task_id 的事件只属于启动会话。
// 按实例名动手的任务命令（新建、导入、补全、装与更新 Mod 和资源、存档的备份恢复与导出、导出整合包）另带 gameDir：
// 入队那一刻的游戏目录，当前目录已经不是它时后端以 GAME_DIR_CHANGED_ERROR_CODE 拒绝，什么都不动。

import type { JournalTaskStatus, TaskKind } from "../domain/types";
import type { PublishStageDto } from "./backend-reasons";
import { invoke, listen, type UnlistenFn } from "./bridge";
import type { MoveBlockerDto } from "./instances";
import type { BlockedFileDto } from "./modpack";

export const CORE_EVENT = "petalfall://core-event";

/** 任务发起时的游戏目录已经不是当前目录（切换目录之后重试）。detail：`{ expected, current }`。 */
export const GAME_DIR_CHANGED_ERROR_CODE = "game_dir_changed";

/**
 * step：命令作为组合任务的一项调用时，调用方给的「第几项」（从 0 计），后端原样标在这次调用的每条事件上。
 * 组合任务的各项共用一个 task_id、各自从 0 报起，上一项的进度可能晚于下一项开始才送到，单看快照分不清，靠它分开。
 * 单独调用的命令没有这一项。
 */
export type CoreEvent =
  | { kind: "stage"; task_id: string | null; step?: number; message: string }
  | { kind: "warning"; task_id: string | null; step?: number; message: string }
  | {
      /** 分步任务（新建、补全、导入与移动实例，导出整合包，恢复存档备份）进入了某一步。后端只在上一批下载返回之后才报下一步。 */
      kind: "phase";
      task_id: string | null;
      step?: number;
      /**
       * 整份步骤表的键（domain/types 的 INSTALL_PHASES）。开工时排定；导入整合包读完包才知道后面的步骤，
       * 后来的事件可以带一份改写过的表，已经走过的步骤（下标不大于上一条的 index）不变。
       */
      plan: string[];
      /** 当前一步在 plan 里的下标，严格变大。 */
      index: number;
    }
  | {
      kind: "download";
      task_id: string | null;
      step?: number;
      /**
       * 这一批在这次命令里的序号，从 0 计，同一批的快照同一个号。先后两批文件数与总字节都相同时（整合包文件整批下载失败、
       * 换备用地址重下的那一轮）只有它分得开；同一批的总量还会随后开工的下载并进来而变大，按总量判会拆成好几批。
       * mock 里只有安装与整合包的合并下载带它，其余不带的前端按总量与文件数判同一批。
       */
      batch?: number;
      /** 本批文件数。一次命令可能连跑几批（先下版本 JSON，再下所需文件），每批 finished 都从 0 重新计起。 */
      total: number;
      /** 本批已结束文件数（成功与最终失败都计入）。 */
      finished: number;
      /** 本批有效字节：已就绪的字节，不含重传，失败的文件退回 0；声明大小与实际不符时仍可能越过 total_bytes，画进度时封顶到 1。 */
      bytes: number;
      /** 本批声明大小之和；有任一文件大小未知时为 null。 */
      total_bytes: number | null;
      /** 本批传输字节：网络上实际读到的字节，含重传，跳过的完整文件不算；批内只增不减，本地任务恒为 0。 */
      transferred: number;
      /** 瞬时速度，字节每秒。 */
      speed: number;
    }
  | {
      /**
       * 启动器自更新的下载开始用某一个下载源：每个源开始前一条，第一个源也有。换源后从头下，
       * 之后的下载进度从 0 报起，总量要等新源的第一条进度。
       */
      kind: "source";
      task_id: string | null;
      step?: number;
      /** 这个源在本次候选表里的下标，从 0 计。 */
      index: number;
      /** 本次候选表里源的总数。 */
      count: number;
      /** 源的短名（cn、hk、global、github；清单没给候选表时为 default），只供日志，界面不显示。 */
      name: string;
    }
  /** 发布签名整合包进到了哪一步；state/queries/pack-publish 写成当前语言的一句，以 stage 的样子交给发布弹窗。 */
  | { kind: "publish"; task_id: string | null; step?: number; stage: PublishStageDto };

export interface TaskErrorDto {
  code: string;
  message: string;
  /** 以 distribution_blocked 失败时需要手动下载的文件清单；其余失败与较早写入的日志没有这一项。 */
  blocked_files?: readonly BlockedFileDto[];
  /** 以 instance_move_blocked 失败时拦着它的那一项；其余失败没有这一项。 */
  move_blocker?: MoveBlockerDto;
}

/** 重新执行该任务所需的命令与参数（不含 taskId）。 */
export interface TaskSpecDto {
  command: string;
  args: Record<string, unknown>;
}

/** 任务日志里的一条记录；时间均为毫秒时间戳。 */
export interface TaskRecordDto {
  id: string;
  kind: TaskKind;
  title: string;
  detail: string;
  instance_id: string | null;
  status: JournalTaskStatus;
  progress: number;
  bytes: number;
  total_bytes: number | null;
  /** 较早写入的日志没有这一项。 */
  done_bytes?: number;
  /** 这一次尝试实际传输的字节。较早写入的日志没有这一项，读回后再写时为 null。 */
  transferred_bytes?: number | null;
  speed_bps: number;
  /** 较早写入的日志没有这一项。 */
  started_at?: number | null;
  /** 这一次尝试已结束的各段暂停共计多少毫秒，「用时」要扣掉它。较早写入的日志没有这一项。 */
  paused_ms?: number;
  attempt: number;
  error: TaskErrorDto | null;
  created_at: number;
  finished_at: number | null;
  spec: TaskSpecDto;
  /** 入队那一刻的游戏目录。较早写入的日志没有这一项，读回后再写时为 null。 */
  game_dir?: string | null;
}

/**
 * 取消任务，返回它此刻是否在运行。不在运行（已结束，或取消先于命令登记到达）不是错误：
 * 后端会记住这个 id，同 id 随后登记时直接拿到已取消状态，所以每次调用长命令（含重试）都要用新 id。
 * 在运行的命令在 1000 ms 内以 { code: "cancelled" } 拒绝。
 */
export const cancelTask = (taskId: string): Promise<boolean> => invoke<boolean>("cancel_task", { taskId });

/**
 * 暂停一个下载任务，返回它此刻是否在运行。暂停期间不再发起新的下载，在途的连接断开、已下载的部分保留；不下载的步骤
 * （执行加载器安装器、解压）照常做完，到下一次下载前停住，所以暂停着的命令也可能就此返回。不在运行时后端同样记下，
 * 组合任务的下一项登记时直接暂停着开始。只在本次运行内有效。
 */
export const pauseTask = (taskId: string): Promise<boolean> => invoke<boolean>("pause_task", { taskId });

/** 继续一个暂停的下载任务，从断点接着下载，返回它此刻是否在运行。 */
export const resumeTask = (taskId: string): Promise<boolean> => invoke<boolean>("resume_task", { taskId });

/** 读回的任务日志。 */
export interface TaskJournalDto {
  /** 已落盘那份的序号；从未写过或加序号之前写的日志为 0。此后的写入从它之后接着编。 */
  seq: number;
  tasks: TaskRecordDto[];
}

/**
 * 整表写入任务日志（含已结束的最近若干条）。每条的 id 须非空且互不重复，否则整次拒绝、不落盘。
 * seq 是这份的序号，从 1 起单调递增：几次写入并发时到达后端的先后不定，后端只接受比已落盘那份大的，
 * 晚到的旧版本直接丢弃，不报错。
 */
export const saveTaskJournal = (seq: number, tasks: TaskRecordDto[]): Promise<void> =>
  invoke<void>("save_task_journal", { seq, tasks });

/** 读取上次写入的任务日志；从未写过时为 { seq: 0, tasks: [] }，文件损坏或版本不符时以 task_journal_invalid 拒绝。 */
export const loadTaskJournal = (): Promise<TaskJournalDto> => invoke<TaskJournalDto>("load_task_journal");

/** 删掉 `dest` 旁边上次没写完的导出临时文件。只收导出的命名，别的文件不碰；没有残留也算成功。 */
export const discardExportLeftovers = (dest: string): Promise<void> => invoke<void>("discard_export_leftovers", { dest });

export const onCoreEvent = (handler: (event: CoreEvent) => void): Promise<UnlistenFn> =>
  listen<CoreEvent>(CORE_EVENT, handler);
