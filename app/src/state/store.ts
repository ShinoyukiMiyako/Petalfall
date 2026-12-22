// 启动器的状态容器：一份原始状态 + 事件订阅 + 全部动作。与 React 解耦（LauncherProvider 只做订阅），
// 测试可以直接实例化它并配合假定时器驱动。
//
// - 事件订阅只在 start() 时建立一次、stop() 时全部撤销；先订阅再首查，首查期间的事件不会漏掉。
// - 动作返回 Promise，失败原样抛给调用方，由外层（useRunner）统一转成通知；这里不吞错误。
//   动作在后台继续的工作（任务完成后的落地、退出后的崩溃报告）没有调用方可抛，经 report 进通知并写控制台。
// - 对外的 LauncherState 由原始状态派生（实例的「安装中」「固定」由任务与侧栏固定推出）：整份按原始状态记忆，
//   实例列表另按输入记忆、按实例增量复用（见 StateDeriver），高频的下载进度与游戏日志不让它换引用。

import { CONFIRM_COPY } from "../copy/flows";
import { DEVICE_CODE_FETCH_TIMEOUT_MS } from "../domain/limits";
import type { Task } from "../domain/types";
import { CANCELLED_ERROR_CODE, IpcError } from "../ipc/errors";
import * as instancesIpc from "../ipc/instances";
import { parseBlockedFiles } from "../ipc/modpack";
import { network as appNetwork, type NetworkMonitor } from "./online";
import { wordedMoveBlocker } from "./worded-reasons";
import type { LaunchPrompt, RawState, LauncherState, LauncherActions } from "./store/types";
import { initialRaw, prunedTaskRefs, StateDeriver } from "./store/derived";
import { StoreRuntime } from "./store/runtime";

export type {
  BlockedFileDto,
  ClaimReportDto,
  PackFileAvailability,
  PackModDto,
  QuickPlayArg,
  RecoverableWorldDto,
  RecoverableWorldsDto,
  WorldBackupDto,
  WorldBackupListDto,
  WorldSourceDto,
  DataPackDto,
  DataPackUpdateDto,
  WorldDataPacksDto,
  LocalFileDto,
  LocalFileKindDto,
  CoverImageSlotDto,
  ClaimOutcome,
  Slice,
  SliceStatus,
  LaunchPrompt,
  PackCheckState,
  StarterPick,
  CreateInstanceSpec,
  InstallModpackSpec,
  ImportForeignSpec,
  SubscribeSignedSpec,
  ModVersionChange,
  InstallResourceSpec,
  SaveResourceSpec,
  ModpackUpdateSpec,
  ModpackRollbackSpec,
  ModpackAdoptSpec,
  ModpackFinishSpec,
  UpgradePlan,
  AuthlibLoginOutcome,
  LauncherState,
  FailureFixTarget,
  ToastOptions,
  LauncherActions,
} from "./store/types";
export { WORLD_BACKUPS_RESOURCE, worldBackupsKey, recoverableWorldsKey, dataPacksKey } from "./store/instance-state";
export { addsLoaderTask } from "./store/task-spec";

/** 任务日志里读回的失败记录：带着清单或拦截项时逐项校验，形状不对按日志损坏报错；较早的日志没有它们，原样读入。 */
function journalTask(task: Task): Task {
  const error = task.error;
  if (error === null || (error.blocked_files === undefined && error.move_blocker === undefined)) return task;
  const where = `任务 ${task.id} 的 error`;
  return {
    ...task,
    error: {
      ...error,
      ...(error.blocked_files === undefined ? {} : { blocked_files: parseBlockedFiles(error.blocked_files, `${where}.blocked_files`) }),
      ...(error.move_blocker === undefined ? {} : { move_blocker: wordedMoveBlocker(instancesIpc.parseMoveBlocker(error.move_blocker, `${where}.move_blocker`)) }),
    },
  };
}

// ---------------------------------------------------------------- 容器

export class LauncherStore {
  private raw: RawState = initialRaw();
  private view: LauncherState | null = null;
  private viewOf: RawState | null = null;
  private readonly deriver = new StateDeriver();
  private listeners = new Set<() => void>();
  private readonly runtime: StoreRuntime;
  readonly actions: LauncherActions;

  /** network 供测试注入；应用里用全应用唯一的联网状态。 */
  constructor(options: { network?: NetworkMonitor } = {}) {
    this.runtime = new StoreRuntime(
      options.network === undefined ? appNetwork : options.network,
      () => this.raw,
      (patch) => this.set(patch),
      this.getState,
      this.subscribe,
      journalTask,
      () => new IpcError(CANCELLED_ERROR_CODE, "已取消"),
      () => `${DEVICE_CODE_FETCH_TIMEOUT_MS / 1000} 秒内未收到代码`,
    );
    this.actions = this.runtime.actions;
  }

  // ---------------------------------------------------------------- 订阅

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  getState = (): LauncherState => {
    if (this.view === null || this.viewOf !== this.raw) {
      this.view = this.deriver.derive(this.raw);
      this.viewOf = this.raw;
    }
    return this.view;
  };

  private set(patch: Partial<RawState> | ((raw: RawState) => Partial<RawState>)): void {
    const next = typeof patch === "function" ? patch(this.raw) : patch;
    const before = this.raw;
    const merged = { ...this.raw, ...next };
    // 任务只会经任务表与 landing 离开，它们变了才核对挂在任务 id 上的记录
    this.raw = next.tasks !== undefined || next.landing !== undefined ? { ...merged, ...prunedTaskRefs(merged) } : merged;
    if (next.toasts !== undefined && next.toasts !== before.toasts) this.runtime.scheduleToastExpiry();
    if (next.sessions !== undefined && next.sessions !== before.sessions) this.runtime.events.scheduleLingers();
    for (const listener of [...this.listeners]) listener();
  }

  /**
   * 建立事件订阅；第一次订阅就绪后加载初始数据。可重复调用（StrictMode 的卸载再挂载），数据只加载一次。
   * 每次 start 是新的一代：上一代的订阅晚于 stop 才就绪时直接撤销，不会和这一代的订阅叠成两份。
   */
  start(): void {
    this.runtime.start();
  }

  stop(): void {
    this.runtime.stop();
  }
}

/** 同号确认的文案，供外壳弹确认时用。 */
export function launchPromptCopy(prompt: LaunchPrompt): { title: string; body: string; confirmLabel: string; tone: "primary" } {
  return { ...CONFIRM_COPY.sameAccount(prompt.instanceId, prompt.sharedWith, prompt.accountName), tone: "primary" };
}
