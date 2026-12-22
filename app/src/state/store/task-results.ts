import {
  ACTION_ERROR,
  BOOT_SLICE_ERROR,
  GAME_DIR_SWITCH_COPY,
  LOADER_NAME,
  NEXT_LAUNCH_SUFFIX,
  TASK_TEXT,
  TASK_TOAST,
  taskFailureReason,
  versionWithLoader,
} from "../../copy/flows";
import { MODPACK_SYNC_COPY } from "../../copy/modpack-sync";
import { AUTO_FOLLOW_COPY, PACK_GATE_COPY } from "../../copy/pack-follow";
import { javaVersionText } from "../../domain/format";
import { instanceSettingsFromDto, instanceSettingsToDto } from "../../domain/adapt";
import { FAILURE_TOAST_MERGE_MS, SIDEBAR_PIN_LIMIT } from "../../domain/limits";
import { sameGameDir } from "../../domain/paths";
import type { Task, TaskError } from "../../domain/types";
import type { CloneOutcomeDto, UpgradeOutcomeDto } from "../../ipc/clone-upgrade";
import type { ResourceInstallOutcomeDto, SavedFileDto } from "../../ipc/discover";
import { isCancelled } from "../../ipc/errors";
import * as instancesIpc from "../../ipc/instances";
import type { BackupResultDto, ExportResultDto, InstallResultDto, MoveOutcomeDto, RestoreResultDto } from "../../ipc/instances";
import type { InstalledRuntimeDto, JavaUpdateOutcomeDto } from "../../ipc/java";
import type { ModpackExportOutcomeDto, ModpackInstallOutcomeDto } from "../../ipc/modpack";
import type { ModpackSyncOutcomeDto } from "../../ipc/modpack-sync";
import type * as modsIpc from "../../ipc/mods";
import type * as packSignedIpc from "../../ipc/pack-signed";
import { forgetBisectOutcome } from "../crash-bisect";
import { requestAutoFollow } from "../pack-gate";
import { JAVA_UPDATES_RESOURCE } from "../queries/catalog";
import { GAME_SETTINGS_BACKUP_KEY } from "../queries/game-settings";
import { MODPACK_ADOPTABLE_RESOURCE, MODPACK_HISTORY_RESOURCE, MODPACK_VERSIONS_RESOURCE, modpackHistoryKey } from "../queries/modpack";
import { MODPACK_UPDATE_RESOURCE } from "../queries/modpack-follow";
import { RESOURCE_HUB_RESOURCE } from "../queries/resource-hub";
import { invalidate as invalidateResources } from "../resource";
import { activeSession, gameDirInUse, launchAdmission } from "../selectors";
import {
  attemptTaskId,
  CLONE_TASK_COMMAND,
  copyWorldsTarget,
  dropSuperseded,
  EXPORT_WORLD_BACKUP_COMMAND,
  followMove,
  INSTANCE_TASK_COMMANDS,
  isStartedTask,
  KEEPS_DOWNLOADS_COMMANDS,
  markCancelled,
  markDone,
  markFailed,
  MODPACK_SYNC_COMMANDS,
  MOVE_TASK_COMMAND,
  retryRepeatsReason,
  SUBSCRIBE_SIGNED_COMMAND,
  strandedByClone,
  strandedByMove,
  trimHistory,
  UPGRADE_TASK_COMMAND,
  WORLD_TASK_COMMANDS,
} from "../tasks";
import { detachToasts, dismissToast, instanceAction, type ToastAction } from "../toasts";
import { wordedMoveFollowUp } from "../worded-reasons";
import type { StarterPick, RawState } from "./types";
import {
  type TaskMeta,
  COMPOSITE_TASKS,
  failureRecord,
  strArg,
  packVersion,
  type UpdatesOutcome,
  type InstallsOutcome,
} from "./task-spec";
import { WORLD_BACKUPS_RESOURCE, UPGRADE_RECORD_RESOURCE, GAME_DIRS_RESOURCE, INSTANCE_SCOPED_RESOURCES } from "./instance-state";
import type { StoreRuntime } from "./runtime";

export function createTaskResults(store: StoreRuntime) {
  let failureBatch: { toastId: string; startedAt: number; reasons: string[]; taskIds: string[] } | null = null;
  /**
   * 任务失败通知报的是哪些任务：通知 id 到任务 id。这些任务都离开失败（重试排回队列、改排补全、被接替或中断前已装完而撤下、
   * 被清除）之后撤下这条通知：它说的失败已经不成立，上面的「重试」再点会因任务不在失败态被拒。
   */
  const failureToasts = new Map<string, Set<string>>();
  let moveSeq = 0;

  function onTaskDone(id: string, attempt: number, result: unknown): void {
    const before = store.queue.findTask(id);
    if (!isStartedTask(before) || before.attempt !== attempt) return;
    const repaired = before.spec.command === "repair_instance" ? before.instanceId : null;
    // 补全、整合包更新/回滚与升级成功没有占位项，也一样记进 landing：落地重扫回来之前实例照旧按安装中派生
    const synced = MODPACK_SYNC_COMMANDS.has(before.spec.command);
    const upgraded = before.spec.command === UPGRADE_TASK_COMMAND;
    const keep = keepsPlaceholder(before) || ((repaired !== null || synced || upgraded) && !store.discardLanding.has(id));
    const moved = before.spec.command === MOVE_TASK_COMMAND;
    // 移走的实例上还排着的任务开始了也做不成（见 strandedByMove）：与完成记在同一次更新里取消，下面的调度才不会先把它们拉起来
    const stranded = moved ? strandedByMove(store.raw.tasks, before) : [];
    store.set((raw) => {
      const now = Date.now();
      const settled = stranded.reduce((tasks, t) => markCancelled(tasks, t.id, now), markDone(raw.tasks, id, attempt, now));
      // 随之取消的与之前失败、取消的一起跟着实例记到目标目录，切过去就能重试（见 followMove）
      const done = trimHistory(moved ? followMove(settled, before) : settled);
      return { tasks: repaired === null ? done : dropSuperseded(done, repaired, before.gameDir), ...(keep ? { landing: [...raw.landing, id] } : {}) };
    });
    store.queue.tasksChanged();
    rescanHeld(before.instanceId);
    if (store.discardLanding.has(id)) return;
    const mark = store.renames.length;
    const landed = landTask(before, result).then(() => reportMissingAssets(before, mark, result));
    store.background(
      ACTION_ERROR.landTask(before.title),
      landed.finally(() => {
        endLanding(id);
        // 排在完成通知与跟进提醒之后：先说移到了哪里，再说哪些任务因此取消；落地失败也照样说，任务已经取消了
        if (stranded.length > 0) reportStranded(before, stranded);
      }),
    );
  }

  /** 装游戏文件的任务成了、有少量资源文件先放过：完成通知之后补一条。只有这类任务的结果里有 missing_assets。 */
  function reportMissingAssets(task: Task, mark: number, result: unknown): void {
    if (typeof result !== "object" || result === null || !("missing_assets" in result)) return;
    if (typeof result.missing_assets !== "number") throw new Error(`任务 ${task.spec.command} 的 missing_assets 应为数字`);
    if (task.instanceId === null) throw new Error(`任务 ${task.id} 没有挂在实例上`);
    const copy = TASK_TOAST.assetsMissing(store.instances.renamedSince(task.instanceId, mark), result.missing_assets);
    store.pushToast("info", copy.title, copy.body);
  }

  /** 移动完成时随之取消的排队任务：补一条通知列出它们，「查看」去下载任务的失败与取消。 */
  function reportStranded(move: Task, stranded: readonly Task[]): void {
    if (move.instanceId === null) throw new Error(`移动任务 ${move.id} 没有挂在实例上`);
    const copy = TASK_TOAST.moveQueueCancelled(move.instanceId, stranded.map((t) => t.title));
    store.pushToast("warning", copy.title, copy.body, { label: TASK_TOAST.viewAction, to: { page: "tasks", filter: "failed" } });
  }

  /**
   * 任务进行中的重扫把后端当时的占用记进了列表，派生时留着它。任务结束时后端已放开，有的任务落地时不重扫（更新 Mod、
   * 导出整合包），不重读的话改名、删除、补全一直按占用禁用到下一次重扫。落地也重扫的按序号采纳后一次，多扫一遍无妨。
   */
  function rescanHeld(instanceId: string | null): void {
    if (instanceId === null) return;
    const key = instanceId.toLowerCase();
    if (store.raw.scanned.some((i) => i.id.toLowerCase() === key && i.activity !== null)) store.background(ACTION_ERROR.refreshInstances, store.fetchInstances());
  }

  /** 新建与导入任务结束时它的占位项要留到落地重扫落定（见 RawState.landing）；用户正在删除它时不留。 */
  function keepsPlaceholder(task: Task): boolean {
    const meta = store.raw.taskMeta[task.id];
    return meta !== undefined && (meta.type === "create" || meta.type === "modpack") && !store.discardLanding.has(task.id);
  }

  function withoutLanding(raw: RawState, taskId: string): Partial<RawState> {
    return raw.landing.includes(taskId) ? { landing: raw.landing.filter((id) => id !== taskId) } : {};
  }

  /** 落地重扫没走到（之前的步骤失败）或重扫本身失败时，占位项也不再留着。 */
  function endLanding(taskId: string): void {
    if (store.raw.landing.includes(taskId)) store.set((raw) => withoutLanding(raw, taskId));
  }

  function onTaskFailed(id: string, attempt: number, error: unknown): void {
    const before = store.queue.findTask(id);
    if (!isStartedTask(before) || before.attempt !== attempt) return;
    const keep = keepsPlaceholder(before);
    const landing = (raw: RawState): Partial<RawState> => (keep ? { landing: [...raw.landing, id] } : {});
    // 副本没建成，挂在新实例名上排着的任务（在副本上升级）开工也做不成（见 strandedByClone）：与失败、取消记在同一次更新里
    const stranded = before.spec.command === CLONE_TASK_COMMAND ? strandedByClone(store.raw.tasks, before) : [];
    const withStranded = (tasks: Task[], now: number): Task[] => stranded.reduce((acc, t) => markCancelled(acc, t.id, now), tasks);
    if (isCancelled(error)) {
      store.set((raw) => {
        const now = Date.now();
        return { tasks: trimHistory(withStranded(markCancelled(raw.tasks, id, now), now)), ...landing(raw) };
      });
      if (KEEPS_DOWNLOADS_COMMANDS.has(before.spec.command)) {
        const toast = TASK_TOAST.cancelledKeeping(before.title);
        store.pushToast("info", toast.title, toast.body);
      } else {
        store.pushToast("info", TASK_TOAST.cancelled(before.title).title);
      }
    } else {
      console.error(`任务失败：${before.title}`, error);
      store.net.reportFailure(error);
      const record = failureRecord(error);
      const now = Date.now();
      store.set((raw) => ({
        tasks: trimHistory(withStranded(markFailed(raw.tasks, id, attempt, record, now), now)),
        unseenFailures: [...raw.unseenFailures, attemptTaskId(before)],
        ...landing(raw),
      }));
      if (WORLD_TASK_COMMANDS.has(before.spec.command) || before.spec.command === EXPORT_WORLD_BACKUP_COMMAND) worldFailureToast(before, taskFailureReason(record));
      else failureToast(before, record);
    }
    store.queue.tasksChanged();
    rescanHeld(before.instanceId);
    // 恢复没做完时原来的存档可能已经进了回收站；备份失败也可能清掉了半截的临时文件；导入、复制就位到一半时已放好的那几个留着。
    // 列表、存档与实例的活动都按盘上重读
    if (WORLD_TASK_COMMANDS.has(before.spec.command) && before.instanceId !== null) {
      invalidateResources(WORLD_BACKUPS_RESOURCE);
      invalidateResources(`content:${before.instanceId}`);
      const copyTarget = copyWorldsTarget(before);
      if (copyTarget !== null) invalidateResources(`content:${copyTarget}`);
      store.background(ACTION_ERROR.refreshInstances, store.fetchInstances());
    }
    // 新建与导入取消后后端删除实例，修复失败或取消后实例带着未完成标记，都要重扫。占位项与重扫结果在同一次
    // 更新里交接：盘上留了目录就由扫描项接替，没留就移除。固定列表一并重读：半成品目录在的时候后端认这个名字，
    // 配置里留着同名的旧固定时它就在读到的固定列表里；目录删掉之后不重读，下一次固定或排序把整份列表写回去，
    // 后端按找不到拒掉，那次操作整个落空
    if (INSTANCE_TASK_COMMANDS.has(before.spec.command)) {
      store.background(
        ACTION_ERROR.refreshInstances,
        Promise.all([store.fetchInstances((raw) => withoutLanding(raw, id)).finally(() => endLanding(id)), store.fetchPins()]),
      );
    }
    // 升级失败或取消时后端已按升级记录退回，版本、Mod 与历史可能都动过又回来了，按盘上重读
    if (before.spec.command === UPGRADE_TASK_COMMAND && before.instanceId !== null) store.instances.upgradeChanged(before.instanceId);
    // 整合包导入删掉半成品、新建被取消删掉目录时，后端连同固定一起去掉了配置里对这个名字的当前选中与固定服务器记住的实例
    // （新建入队时就把它设成了当前实例）。手里的设置不重读，主页一直指着已删的名字；同一会话里再建同名实例后，选中它会因
    // 与旧值相同而跳过写入，后端记下的当前实例一直是空的
    if (before.spec.command === "install_modpack" || before.spec.command === "import_foreign_instance" || before.spec.command === SUBSCRIBE_SIGNED_COMMAND || (before.spec.command === "install_version" && isCancelled(error))) {
      store.background(BOOT_SLICE_ERROR.settings, store.fetchSettings());
      invalidateResources("servers");
    }
    // 整合包操作在替换文件途中停下会留下未完成的状态（卡上给出继续完成与回到中断前的版本），收尾也会写记录。停下之前已经
    // 换掉的文件不撤回，Mod 列表与资源、存档照盘上重读，不停在任务开始前（modsChanged 已含整合包状态）
    if (MODPACK_SYNC_COMMANDS.has(before.spec.command) && before.instanceId !== null) {
      store.instances.modsChanged(before.instanceId);
      invalidateResources(`content:${before.instanceId}`);
      invalidateResources(`pack-updates:${before.instanceId}`);
      invalidateResources(`${RESOURCE_HUB_RESOURCE}:packs`);
      invalidateResources(modpackHistoryKey(before.instanceId));
    }
    // 组合任务停下之前做完的那几项已经落盘，Mod 列表与数目不能停在任务开始前
    if (COMPOSITE_TASKS.has(before.spec.command) && before.instanceId !== null) {
      store.instances.modsChanged(before.instanceId);
      store.background(ACTION_ERROR.refreshInstances, store.fetchInstances());
    }
  }

  function worldExportedToast(name: string, outcome: ExportResultDto): void {
    const copy = TASK_TOAST.worldExported(name, outcome.path);
    store.pushToast("success", copy.title, copy.body, { label: TASK_TOAST.openContainingAction, run: () => store.actions.revealPath(outcome.path), errorTitle: ACTION_ERROR.openFolder });
  }

  /** 备份、导出、恢复存档失败：各自一条，不并进下载失败的合并通知（它们不是下载）。 */
  function worldFailureToast(task: Task, reason: string): void {
    const copy = TASK_TOAST.worldFailed(task.title, reason);
    trackFailureToast(
      store.pushToast("error", copy.title, copy.body, { label: TASK_TOAST.retryAction, run: () => store.actions.retryTask(task.id), errorTitle: ACTION_ERROR.install }),
      [task.id],
    );
  }

  /**
   * 单个失败一条「下载失败」；10 s 内再有失败合并成一条「n 个下载失败」，操作改为查看失败筛选。
   * 导出与导入整合包不是下载：它们的失败各自单独一条，不并进也不开启下载失败的合并。
   */
  function failureToast(task: Task, error: TaskError): void {
    const reason = taskFailureReason(error);
    const now = Date.now();
    if (task.kind === "modpack_export") {
      const copy = TASK_TOAST.exportFailed(task.title, reason);
      trackFailureToast(
        store.pushToast("error", copy.title, copy.body, { label: TASK_TOAST.retryAction, run: () => store.actions.retryTask(task.id), errorTitle: ACTION_ERROR.exportModpack }),
        [task.id],
      );
      return;
    }
    if (task.kind === "instance_move" || task.kind === "instance_clone") {
      const copy = TASK_TOAST.moveFailed(task.title, reason);
      const errorTitle = task.kind === "instance_move" ? ACTION_ERROR.moveInstance : ACTION_ERROR.cloneInstance;
      trackFailureToast(store.pushToast("error", copy.title, copy.body, { label: TASK_TOAST.retryAction, run: () => store.actions.retryTask(task.id), errorTitle }), [task.id]);
      return;
    }
    // 整合包的就地更新同属 modpack 类别，但不是导入：启动前自动更新/回滚失败或含需要手动下载的文件时单独成条
    if (task.kind === "modpack" && MODPACK_SYNC_COMMANDS.has(task.spec.command)) {
      const meta = store.raw.taskMeta[task.id];
      if (meta?.type === "modpack_update" && meta.launchAfter !== undefined) {
        if (meta.op === "rollback") {
          const action: ToastAction = { label: PACK_GATE_COPY.rollbackFailed.viewDetail, to: { page: "tasks", filter: "failed" } };
          trackFailureToast(store.pushToast("error", PACK_GATE_COPY.rollbackFailed.title(meta.instanceId), reason, action), [task.id]);
          return;
        }
        const launchAfter = meta.launchAfter;
        const action: ToastAction =
          error.blocked_files !== undefined
            ? { label: PACK_GATE_COPY.updateFailed.viewDetail, to: { page: "tasks", filter: "failed" } }
            : instanceAction(meta.instanceId, (id) => ({
                label: PACK_GATE_COPY.updateFailed.launchCurrent,
                run: () => store.launch.requestLaunch(id, launchAfter.quickPlay, launchAfter.sameAccountConfirmed, "local_only"),
                errorTitle: ACTION_ERROR.launch(id),
              }));
        trackFailureToast(store.pushToast("error", PACK_GATE_COPY.updateFailed.title(meta.instanceId), reason, action), [task.id]);
        return;
      }
      if (error.blocked_files !== undefined) {
        const single = TASK_TOAST.failed(task.title, reason);
        trackFailureToast(store.pushToast("error", single.title, single.body, failedTaskAction(task, error)), [task.id]);
        return;
      }
    }
    if (task.kind === "modpack" && !MODPACK_SYNC_COMMANDS.has(task.spec.command)) {
      const copy = TASK_TOAST.importFailed(strArg(task.spec.args, "name", task.spec.command), reason);
      trackFailureToast(store.pushToast("error", copy.title, copy.body, failedTaskAction(task, error)), [task.id]);
      return;
    }
    const batch = failureBatch;
    if (batch !== null && now - batch.startedAt <= FAILURE_TOAST_MERGE_MS) {
      failureToasts.delete(batch.toastId);
      store.set({ toasts: dismissToast(store.raw.toasts, batch.toastId) });
      const reasons = [...batch.reasons, reason];
      const taskIds = [...batch.taskIds, task.id];
      const merged = TASK_TOAST.failedMany(reasons.length, reasons);
      const toastId = store.pushToast("error", merged.title, merged.body, { label: TASK_TOAST.viewAction, to: { page: "tasks", filter: "failed" } });
      trackFailureToast(toastId, taskIds);
      failureBatch = { toastId, startedAt: batch.startedAt, reasons, taskIds };
      return;
    }
    const single = task.kind === "repair" || task.kind === "instance_upgrade" ? TASK_TOAST.repairFailed(task.title, reason) : TASK_TOAST.failed(task.title, reason);
    const toastId = store.pushToast("error", single.title, single.body, failedTaskAction(task, error));
    trackFailureToast(toastId, [task.id]);
    failureBatch = { toastId, startedAt: now, reasons: [reason], taskIds: [task.id] };
  }

  function trackFailureToast(toastId: string, taskIds: readonly string[]): void {
    // 文案相同的通知会并进同一条（toasts.ts 的去重），同一个通知 id 可能先后对应几个任务
    const tracked = failureToasts.get(toastId);
    const set = tracked === undefined ? new Set<string>() : tracked;
    for (const id of taskIds) set.add(id);
    failureToasts.set(toastId, set);
  }

  /** 见 failureToasts。任务表变化之后调用；玩家自己关掉的、被挤出的通知顺手忘掉。 */
  function settleFailureToasts(): void {
    if (failureToasts.size === 0) return;
    let toasts = store.raw.toasts;
    for (const [toastId, taskIds] of failureToasts) {
      if (!toasts.items.some((t) => t.id === toastId)) {
        failureToasts.delete(toastId);
        continue;
      }
      if ([...taskIds].some((id) => store.raw.tasks.some((t) => t.id === id && t.status === "failed"))) continue;
      failureToasts.delete(toastId);
      toasts = dismissToast(toasts, toastId);
      // 合并窗口里的那条撤了，下一个失败另起一条，不把已经重试的原因并进去
      if (failureBatch !== null && failureBatch.toastId === toastId) failureBatch = null;
    }
    if (toasts !== store.raw.toasts) store.set({ toasts });
  }

  /**
   * 带手动下载清单的失败，通知上不给重试，转去失败筛选看清单：「自动下载受限的 CurseForge 文件」关着时原样重跑只会再失败；
   * 开着时清单里能直接点「重新安装」再试。原样重试必然同样失败的（见 retryRepeatsReason）同样不给重试、转去失败筛选：出路写在
   * 原因的末尾（如「换一个实例名再导入」），通知正文最多三行，长的原因到那里被截掉；任务行按页面宽度排一行，悬停时给出全文。
   */
  function failedTaskAction(task: Task, error: TaskError): ToastAction {
    return error.blocked_files === undefined && retryRepeatsReason({ error }) === null
      ? { label: TASK_TOAST.retryAction, run: () => store.actions.retryTask(task.id), errorTitle: ACTION_ERROR.install }
      : { label: TASK_TOAST.viewAction, to: { page: "tasks", filter: "failed" } };
  }

  function withRunningSuffix(instanceId: string, body: string): string {
    return store.instances.sessionActiveFor(instanceId) ? `${body}${NEXT_LAUNCH_SUFFIX}` : body;
  }

  function launchAction(instanceId: string): ToastAction {
    return instanceAction(instanceId, (id) => ({ label: TASK_TOAST.launchAction, run: () => store.actions.launch(id), errorTitle: ACTION_ERROR.launch(id) }));
  }

  /**
   * 新建、导入、补全、存档备份以及带着实例的 Java 下载落地时，发起它的游戏目录已经不是当前目录：返回那个目录；还是当前目录时为 null。
   * 跟着要做的事（写封面、自动固定、接着启动、固定 Java、通知上的启动与查看备份按钮）都按实例名作用在当前目录上，目录换了还照做就落到这边的同名实例上。
   * 还没读到当前目录时同样不做：说不准是哪个目录。
   */
  function landedElsewhere(task: Task): string | null {
    if (task.gameDir === null) throw new Error(`任务 ${task.id} 没有记下发起时的游戏目录`);
    const current = store.queue.currentGameDir();
    return current !== null && sameGameDir(task.gameDir, current) ? null : task.gameDir;
  }

  /**
   * 新建、导入的实例：写封面；固定列表按后端重读，要固定且侧栏此刻没满时追加到末尾。重扫结果与撤下占位项在同一次更新里。
   *
   * 后端在新建、导入结束时去掉了配置里与它同名的旧固定（在落樱之外删掉的同名实例留下的）。手里的固定列表可能还留着那一项：
   * 按它判断，要固定的会当成已经固定、不再写入，之后一读就没了；不要固定的照样画成已固定。所以不论要不要固定都先重读。
   */
  async function settleNewInstance(taskId: string, id: string, cover: string | null, pin: boolean): Promise<void> {
    if (cover !== null) {
      await store.instances.queueInstanceSettings(id, async () => {
        const current = instanceSettingsFromDto(await instancesIpc.getInstanceSettings(id));
        await instancesIpc.setInstanceSettings(id, instanceSettingsToDto({ ...current, cover }));
      });
    }
    await store.instances.queueSidebarPins(async () => {
      await store.fetchPins();
      if (!pin) return;
      const pins = store.raw.pins;
      if (pins.length < SIDEBAR_PIN_LIMIT && !pins.includes(id)) await store.writePins([...pins, id]);
    });
    store.instances.instanceIdTaken(id);
    await store.fetchInstances((raw) => withoutLanding(raw, taskId));
  }

  /** 任务完成后的落地与通知（任务完成一律弹，不论用户此时在哪一页）。 */
  async function landTask(task: Task, result: unknown): Promise<void> {
    const meta = store.queue.metaOf(task);
    const command = task.spec.command;
    if (meta === null) {
      if (task.instanceId !== null) {
        store.instances.modsChanged(task.instanceId);
        invalidateResources(`content:${task.instanceId}`);
        await store.fetchInstances();
      }
      store.pushToast("success", TASK_TOAST.finished(task.title).title);
      if (command === "update_mod") store.queue.reportSkippedDeps(task.id, strArg(task.spec.args, "versionId", command), (result as modsIpc.ModUpdateOutcomeDto).skipped);
      return;
    }
    switch (meta.type) {
      case "create": {
        const outcome = result as InstallResultDto;
        const id = outcome.id;
        const elsewhere = landedElsewhere(task);
        if (elsewhere === null) {
          await settleNewInstance(task.id, id, meta.cover, meta.autoPin);
          const copy = TASK_TOAST.ready(id);
          store.pushToast("success", copy.title, undefined, launchAction(id));
        } else {
          await store.fetchInstances((raw) => withoutLanding(raw, task.id));
          const copy = TASK_TOAST.readyElsewhere(id, elsewhere, meta.cover !== null, meta.autoPin);
          store.pushToast("success", copy.title, copy.body);
        }
        // 勾选与否以任务参数为准：重启后恢复的任务没有入队时的上下文，参数里仍记着
        if (task.spec.args.useTemplate === true) {
          const template = outcome.template;
          if (template === null || template === undefined) throw new Error(`新建「${id}」请求了沿用默认设置，安装结果里却没有套用结果`);
          if (template.status === "skipped") {
            const skipped = TASK_TOAST.templateSkipped(id, template.reason);
            store.pushToast("info", skipped.title, skipped.body);
          }
        }
        if (meta.starter.length > 0) enqueueStarter(id, meta.starter, task.gameDir);
        return;
      }
      case "modpack": {
        const subscribed = command === SUBSCRIBE_SIGNED_COMMAND;
        const id = subscribed ? (result as packSignedIpc.SubscribeSignedOutcomeDto).instance_id : (result as ModpackInstallOutcomeDto).version_id;
        // 订阅成功时后端已把勾选的服务器并进固定服务器
        if (subscribed) invalidateResources("servers");
        const elsewhere = landedElsewhere(task);
        if (elsewhere !== null) {
          await store.fetchInstances((raw) => withoutLanding(raw, task.id));
          const copy = TASK_TOAST.importedElsewhere(id, elsewhere, meta.cover !== null, meta.autoPin);
          store.pushToast("success", copy.title, copy.body);
          return;
        }
        await settleNewInstance(task.id, id, meta.cover, meta.autoPin);
        if (meta.followAfter === "auto") {
          requestAutoFollow(id);
          store.pushToast("success", AUTO_FOLLOW_COPY.followAfterTitle(id), AUTO_FOLLOW_COPY.followAfterBody, {
            label: AUTO_FOLLOW_COPY.followAfterAction,
            to: { page: "instance", id, tab: "overview" },
          });
          return;
        }
        if (subscribed) {
          store.pushToast("success", TASK_TOAST.subscribed(id).title, undefined, launchAction(id));
          return;
        }
        // 重启后恢复的导入任务不知道 Mod 数，正文省略
        const copy = TASK_TOAST.imported(id, meta.modCount);
        store.pushToast("success", copy.title, "body" in copy ? copy.body : undefined, launchAction(id));
        return;
      }
      case "repair": {
        const mark = store.renames.length;
        // 撤下 landing 与新的列表在同一次更新里：分两次的话中间那一拍实例又按补全前扫的那份画成损坏
        await store.fetchInstances((raw) => withoutLanding(raw, task.id));
        const id = store.instances.renamedSince(strArg(task.spec.args, "id", command), mark);
        // 补全会按未完成标记装回升级前的版本，升级记录对不对得上要重读
        invalidateResources(`${UPGRADE_RECORD_RESOURCE}:${id}`);
        // 排在接着启动之前：启动可能停在登录弹窗上不换会话，失败卡留着的话入口只剩再修一次，和修好了对不上
        store.launch.dismissRepairedFailure(id, ["repair", "reinstall_loader"]);
        if (meta.starter.length > 0) enqueueStarter(id, meta.starter, task.gameDir);
        const elsewhere = landedElsewhere(task);
        if (elsewhere !== null) {
          const copy = TASK_TOAST.repairedElsewhere(id, elsewhere, task.spec.args.reinstallLoader === true, meta.launchAfter);
          store.pushToast("success", copy.title, copy.body);
          return;
        }
        // 被准入规则挡住时这次启动只会被拒，改为发带「启动」的通知，由玩家等挡路那一局之后再点
        if (meta.launchAfter && activeSession(store.raw, id) === null && launchAdmission(store.getState(), store.instances.instance(id)) === null) {
          // 接着的启动不并进落地：落地失败的标题是「补全已完成，后续设置未写入」，启动被拒或出错时与事实对不上。
          // 与登录后接着启动一样转到后台，失败按启动自己的标题报
          store.background(ACTION_ERROR.launch(id), store.actions.launch(id));
          return;
        }
        const copy = task.spec.args.reinstallLoader === true ? TASK_TOAST.loaderReinstalled(id) : TASK_TOAST.repaired(id);
        store.pushToast("success", copy.title, undefined, launchAction(id));
        return;
      }
      case "java": {
        const runtime = result as InstalledRuntimeDto;
        store.set((raw) => ({ tasks: raw.tasks.map((t) => (t.id === task.id ? { ...t, detail: TASK_TEXT.javaDetail(javaVersionText(runtime.version)) } : t)) }));
        store.queue.scheduleJournal();
        invalidateResources("java");
        // 装进的是已有的托管目录时，那一份换成了清单上的版本
        invalidateResources(JAVA_UPDATES_RESOURCE);
        // 运行时装在数据目录里、哪个目录都能用；固定与通知上的启动却按实例名作用在当前目录上，下载途中切了目录就落到这边的同名实例上
        const target = meta.pinFor !== null ? meta.pinFor : meta.launchAfter;
        const elsewhere = target === null ? null : landedElsewhere(task);
        if (target !== null && elsewhere !== null) {
          const copy = TASK_TOAST.javaElsewhere(meta.major, target, elsewhere, meta.pinFor !== null);
          store.pushToast("success", copy.title, copy.body);
          return;
        }
        const mark = store.renames.length;
        if (meta.pinFor !== null) await store.actions.updateInstanceSettings(meta.pinFor, { java: runtime.java_executable });
        const copy = meta.pinFor === null ? TASK_TOAST.java(meta.major) : TASK_TOAST.javaPinned(meta.major, store.instances.renamedSince(meta.pinFor, mark));
        store.pushToast("success", copy.title, copy.body, meta.launchAfter === null ? undefined : launchAction(store.instances.renamedSince(meta.launchAfter, mark)));
        return;
      }
      case "java_update": {
        const outcome = result as JavaUpdateOutcomeDto;
        const detail =
          outcome.status === "updated"
            ? TASK_TEXT.javaUpdatedDetail(outcome.to)
            : outcome.status === "deferred"
              ? TASK_TEXT.javaUpdateDeferredDetail(outcome.to)
              : TASK_TEXT.javaCurrentDetail(outcome.version);
        store.set((raw) => ({ tasks: raw.tasks.map((t) => (t.id === task.id ? { ...t, detail } : t)) }));
        store.queue.scheduleJournal();
        invalidateResources("java");
        invalidateResources(JAVA_UPDATES_RESOURCE);
        if (outcome.status === "updated") store.pushToast("success", TASK_TOAST.javaUpdated(meta.major, outcome.to).title);
        else if (outcome.status === "deferred") {
          const copy = TASK_TOAST.javaUpdateDeferred(meta.major, outcome.to);
          store.pushToast("info", copy.title, copy.body);
        } else if (!meta.auto) store.pushToast("info", TASK_TOAST.javaCurrent(meta.major).title);
        return;
      }
      case "mods": {
        store.instances.modsChanged(meta.instanceId);
        await store.fetchInstances();
        const { kept, skipped } = result as InstallsOutcome;
        const dependencies = Math.max(0, meta.dependencies - kept);
        if (kept > 0) {
          // 入队时按计划写的前置个数里有几个其实没装
          store.set((raw) => ({ tasks: raw.tasks.map((t) => (t.id === task.id ? { ...t, detail: TASK_TEXT.installDetail(meta.instanceId, dependencies) } : t)) }));
          store.queue.scheduleJournal();
        }
        // 主项早已装着、要补的前置实例里也都有：这一次什么都没装
        if (kept > meta.dependencies) store.pushToast("info", TASK_TOAST.alreadyInstalled(meta.name, meta.instanceId).title);
        else {
          const copy = TASK_TOAST.modInstalled(meta.name, dependencies, kept, meta.instanceId);
          store.pushToast("success", copy.title, withRunningSuffix(meta.instanceId, copy.body));
        }
        // 其余说明在确认计划里已经列过，只有落盘时才认出来的要在这里说
        store.queue.reportSkippedDeps(task.id, meta.instanceId, skipped.filter((note) => note.kind === "kept_existing"));
        return;
      }
      case "starter": {
        store.instances.modsChanged(meta.instanceId);
        await store.fetchInstances();
        store.pushToast("success", TASK_TOAST.starterInstalled(meta.instanceId, meta.count).title);
        // 发现页的安装在确认计划里已经列过，开局 Mod 没有这一步
        store.queue.reportSkippedDeps(task.id, meta.instanceId, (result as InstallsOutcome).skipped);
        return;
      }
      case "dep_repair": {
        store.instances.modsChanged(meta.instanceId);
        await store.fetchInstances();
        store.pushToast("success", TASK_TOAST.depRepaired(meta.instanceId).title);
        // 执行时按要求方重算的计划可能与确认时不同，以这一次实际没有照办的为准
        store.queue.reportSkippedDeps(task.id, meta.instanceId, (result as InstallsOutcome).skipped);
        return;
      }
      case "resource": {
        const outcome = result as ResourceInstallOutcomeDto;
        invalidateResources(`content:${meta.instanceId}`);
        // 地图落地后是一个普通存档：落位矩阵不认它装没装，也不等下次启动才生效
        if (outcome.resource_type === "world") {
          const imported = TASK_TOAST.mapImported(meta.name, outcome.file_name, meta.instanceId);
          store.pushToast("success", imported.title, imported.body);
          return;
        }
        // 换游戏目录之后才落地的任务，实例不在当前列表里，没有要重查的
        if ((outcome.resource_type === "resource_pack" || outcome.resource_type === "shader") && store.getState().instances.some((i) => i.id === meta.instanceId)) {
          store.instances.packFilesChanged(meta.instanceId);
        }
        invalidateResources("match");
        const copy =
          outcome.resource_type === "resource_pack"
            ? TASK_TOAST.resourcePack(meta.name, outcome)
            : outcome.resource_type === "shader"
              ? TASK_TOAST.shader(meta.name, meta.instanceId, outcome)
              : outcome.resource_type === "data_pack"
                ? TASK_TOAST.datapack(meta.name, meta.worldName, outcome)
                : TASK_TOAST.modInstalled(meta.name, 0, 0, meta.instanceId);
        if (outcome.resource_type === "mod") {
          store.instances.modsChanged(meta.instanceId);
          await store.fetchInstances();
        }
        // 资源包与光影在运行中的游戏里就能选上，不接「下次启动生效」
        const inGame = outcome.resource_type === "resource_pack" || outcome.resource_type === "shader";
        store.pushToast("success", copy.title, inGame ? copy.body : withRunningSuffix(meta.instanceId, copy.body));
        return;
      }
      case "saved": {
        // 不改实例：没有要失效的缓存
        const outcome = result as SavedFileDto;
        const copy = TASK_TOAST.saved(outcome.file_name, outcome.path);
        store.pushToast("success", copy.title, copy.body, { label: TASK_TOAST.openContainingAction, run: () => store.actions.revealPath(outcome.path), errorTitle: ACTION_ERROR.openFolder });
        return;
      }
      case "update": {
        store.instances.modsChanged(meta.instanceId);
        const copy = TASK_TOAST.modUpdated(meta.name, meta.instanceId);
        store.pushToast("success", copy.title, withRunningSuffix(meta.instanceId, copy.body));
        store.queue.reportSkippedDeps(task.id, meta.instanceId, (result as modsIpc.ModUpdateOutcomeDto).skipped);
        return;
      }
      case "switch": {
        const outcome = result as modsIpc.ModUpdateOutcomeDto;
        store.instances.modsChanged(meta.instanceId);
        if (meta.offerLock) {
          const copy = TASK_TOAST.modSwitchedBehind(meta.name, meta.version, meta.instanceId);
          // 换下来的文件名已作废：锁定按落盘的新文件名写卷宗
          const hold: modsIpc.UpdateHold = { kind: "pinned", version_id: meta.versionId };
          const action = instanceAction(meta.instanceId, (id) => ({
            label: TASK_TOAST.lockVersionAction,
            run: () => store.actions.setModUpdateHold(id, outcome.file_name, meta.name, hold),
            errorTitle: ACTION_ERROR.updateHold,
          }));
          store.pushToast("success", copy.title, withRunningSuffix(meta.instanceId, copy.body), action);
        } else {
          const copy = TASK_TOAST.modSwitched(meta.name, meta.version, meta.instanceId);
          store.pushToast("success", copy.title, withRunningSuffix(meta.instanceId, copy.body));
        }
        store.queue.reportSkippedDeps(task.id, meta.instanceId, outcome.skipped);
        return;
      }
      case "updates": {
        // 重试时上一次尝试已经换掉的不再计入：通知只说这一次实际换了什么
        const { updated, skipped } = result as UpdatesOutcome;
        store.instances.modsChanged(meta.instanceId);
        if (updated.length === 0) {
          const latest = TASK_TOAST.modsAlreadyLatest(meta.instanceId);
          store.pushToast("info", latest.title, latest.body);
          return;
        }
        const only = updated.length === 1 ? updated[0].title : null;
        const copy = only === null ? TASK_TOAST.modsUpdated(updated.length, meta.instanceId) : TASK_TOAST.modUpdated(only, meta.instanceId);
        store.pushToast("success", copy.title, withRunningSuffix(meta.instanceId, copy.body));
        store.queue.reportSkippedDeps(task.id, meta.instanceId, skipped);
        return;
      }
      case "world": {
        // 共用存档的几个实例看到同一份备份表，整个前缀一起失效；恢复换掉了存档，存档列表跟着重读
        invalidateResources(WORLD_BACKUPS_RESOURCE);
        invalidateResources(`content:${meta.instanceId}`);
        const mark = store.renames.length;
        await store.fetchInstances();
        if (meta.op === "backup") {
          const outcome = result as BackupResultDto;
          // 「查看备份」按实例名跳实例页：备份途中切了目录，就跳到这边的同名实例上。按推通知这一刻比对，读实例列表期间切的也算
          const elsewhere = landedElsewhere(task);
          if (elsewhere !== null) {
            const copy = TASK_TOAST.worldBackedUpElsewhere(meta.name, outcome.backup.size_bytes, outcome.pruned, elsewhere);
            store.pushToast("success", copy.title, copy.body);
            return;
          }
          const copy = TASK_TOAST.worldBackedUp(meta.name, outcome.backup.size_bytes, outcome.pruned);
          store.pushToast("success", copy.title, copy.body, { label: TASK_TOAST.viewBackupsAction, to: { page: "instance", id: store.instances.renamedSince(meta.instanceId, mark), tab: "overview" } });
          return;
        }
        if (meta.op === "export") {
          worldExportedToast(meta.name, result as ExportResultDto);
          return;
        }
        const outcome = result as RestoreResultDto;
        // 从别处找回时撞上同名存档会另起文件夹名，说出来，免得在存档列表里认不出是哪一个
        const copy = outcome.world === meta.world ? TASK_TOAST.worldRestored(meta.name, outcome.previous_in_recycle_bin) : TASK_TOAST.worldRestoredAs(meta.name, outcome.world);
        store.pushToast("success", copy.title, "body" in copy ? copy.body : undefined);
        return;
      }
      case "world_backup_export":
        // 只读备份区：没有要失效的缓存
        worldExportedToast(meta.name, result as ExportResultDto);
        return;
      case "worlds": {
        invalidateResources(`content:${meta.instanceId}`);
        invalidateResources(`content:${meta.target}`);
        const mark = store.renames.length;
        await store.fetchInstances();
        if (meta.op === "import") {
          store.pushToast("success", TASK_TOAST.worldsImported(meta.names).title);
          return;
        }
        if (meta.op === "isolate") {
          invalidateResources(`settings:${meta.instanceId}`);
          // 换了工作目录，应用游戏设置前留的备份跟着换成新目录里的那份
          invalidateResources(`${GAME_SETTINGS_BACKUP_KEY}:${meta.instanceId}`);
          // 资源库按工作目录汇总截图与包
          invalidateResources(RESOURCE_HUB_RESOURCE);
          const copy = TASK_TOAST.isolationSwitched(meta.names);
          store.pushToast("success", copy.title, "body" in copy ? copy.body : undefined);
          return;
        }
        if (meta.target.toLowerCase() === meta.instanceId.toLowerCase()) {
          store.pushToast("success", TASK_TOAST.worldsCopied(meta.names, null).title);
          return;
        }
        const target = store.instances.renamedSince(meta.target, mark);
        const copy = TASK_TOAST.worldsCopied(meta.names, target);
        store.pushToast("success", copy.title, "body" in copy ? copy.body : undefined, { label: TASK_TOAST.viewAction, to: { page: "instance", id: target, tab: "overview" } });
        return;
      }
      case "export": {
        // 导出不改实例：没有要失效的缓存，也不追加「下次启动生效」
        const outcome = result as ModpackExportOutcomeDto;
        const copy = TASK_TOAST.exported(meta.name, outcome.bundled_mods.length);
        store.pushToast("success", copy.title, "body" in copy ? copy.body : undefined, {
          label: TASK_TOAST.revealAction,
          run: () => store.actions.revealPath(outcome.path),
          errorTitle: ACTION_ERROR.revealExport,
        });
        return;
      }
      case "move":
        await landMove(result as MoveOutcomeDto);
        return;
      case "modpack_update":
        await landModpackSync(task, meta, result as ModpackSyncOutcomeDto);
        return;
      case "clone": {
        // 新实例与固定列表一起重读：后端在复制成功后去掉了配置里与新名字同名的旧固定
        const outcome = result as CloneOutcomeDto;
        store.instances.instanceIdTaken(outcome.new_id);
        await Promise.all([store.fetchInstances(), store.instances.queueSidebarPins(() => store.fetchPins())]);
        const copy = TASK_TOAST.cloned(outcome.new_id);
        store.pushToast("success", copy.title, copy.body);
        return;
      }
      case "upgrade": {
        const outcome = result as UpgradeOutcomeDto;
        store.instances.upgradeChanged(meta.instanceId);
        const mark = store.renames.length;
        // 撤下 landing 与新的列表在同一次更新里：分两次的话中间那一拍实例按升级前扫的那份画成旧版本
        await store.fetchInstances((raw) => withoutLanding(raw, task.id));
        // 原版在同一游戏版本上装好了加载器：说装了什么，带着去发现页给它装 Mod 的入口。入口按实例名跳，做的途中切了游戏目录
        // 就会落到这边的同名实例上，那时不带
        if (outcome.from.loader === null && outcome.to.loader !== null && outcome.to.loader_version !== null && outcome.from.mc_version === outcome.to.mc_version) {
          const id = store.instances.renamedSince(meta.instanceId, mark);
          const copy = TASK_TOAST.loaderAdded(id, LOADER_NAME[outcome.to.loader], outcome.to.loader_version);
          const action = landedElsewhere(task) === null ? { label: TASK_TOAST.findModsAction, to: { page: "discover" as const, kind: "mod" as const, forInstance: id } } : undefined;
          store.pushToast("success", copy.title, undefined, action);
          return;
        }
        const to = versionWithLoader(outcome.to.mc_version, outcome.to.loader === null ? "vanilla" : outcome.to.loader, outcome.to.loader_version, " · ");
        const copy = TASK_TOAST.upgraded(meta.instanceId, to, outcome.migrated.length, outcome.disabled.length, outcome.failed.length);
        store.pushToast("success", copy.title, copy.body);
        return;
      }
    }
  }

  /**
   * 整合包的更新、回滚或收尾做完：Mod、资源（连同资源包与光影的可更新项）、整合包状态、版本表、更新记录与新版本检查都换了，
   * 一并失效；普通更新撤下 landing 与新的列表在同一次更新里（同补全）。通知标题固定，正文里的版本号是第三方文字，先过滤；「查看」跳到
   * 整合包卡的更新记录。做的途中切了游戏目录时不给「查看」：它按实例名跳，会落到当前目录里的同名实例上。
   */
  async function landModpackSync(task: Task, meta: Extract<TaskMeta, { type: "modpack_update" }>, outcome: ModpackSyncOutcomeDto): Promise<void> {
    // modsChanged 已含整合包状态
    store.instances.modsChanged(meta.instanceId);
    for (const prefix of ["content", "pack-updates", MODPACK_VERSIONS_RESOURCE, MODPACK_HISTORY_RESOURCE, MODPACK_ADOPTABLE_RESOURCE, MODPACK_UPDATE_RESOURCE]) invalidateResources(`${prefix}:${meta.instanceId}`);
    invalidateResources(`${RESOURCE_HUB_RESOURCE}:packs`);
    const mark = store.renames.length;
    // 启动前自动对齐时，让撤下 landing 与接续启动发生在同一轮，存档入口不会短暂失去直达目标。
    await store.fetchInstances(meta.launchAfter === undefined ? (raw) => withoutLanding(raw, task.id) : undefined);
    if (meta.launchAfter !== undefined) endLanding(task.id);
    const id = store.instances.renamedSince(meta.instanceId, mark);
    const elsewhere = landedElsewhere(task);
    if (meta.launchAfter !== undefined && elsewhere === null && activeSession(store.raw, id) === null && launchAdmission(store.getState(), store.instances.instance(id)) === null) {
      const { quickPlay, sameAccountConfirmed } = meta.launchAfter;
      store.background(ACTION_ERROR.launch(id), store.launch.requestLaunch(id, quickPlay, sameAccountConfirmed, "local_only"));
      if (outcome.unlinked.length === 0) return;
    }
    const version = packVersion(outcome.version.version_number);
    const copy = {
      update: () => TASK_TOAST.modpackUpdated(id, version),
      rollback: () => TASK_TOAST.modpackRolledBack(id, version),
      adopt: () => TASK_TOAST.modpackAdopted(id, version),
      adopt_revert: () => TASK_TOAST.modpackAdoptReverted(id),
      resolve: () => TASK_TOAST.modpackResolved(id, version),
    }[meta.op]();
    const body = outcome.unlinked.length === 0 ? copy.body : TASK_TOAST.modpackBodyWithUnlinked(copy.body, MODPACK_SYNC_COPY.unlinkedToast(outcome.unlinked.length));
    const action: ToastAction | undefined = elsewhere === null ? { label: TASK_TOAST.viewAction, to: { page: "instance", id, tab: "overview", open: "modpack-history" } } : undefined;
    store.pushToast("success", copy.title, body, action);
  }

  /**
   * 移动完成：实例已不在当前游戏目录，按删除的口径撤掉挂在它身上的通知动作、结束了的会话与按需数据；后端随移动去掉了
   * 侧栏固定与当前选中（配置没存上时留到下次打开再去，跟进项里有 config），一并重读。重扫结果与 lastMove 在同一次更新里
   * 到达，外壳据此把开着的实例页送回实例库。目标目录的版本数变了，新记进列表的目录也要出现，目录列表一并失效。
   */
  async function landMove(outcome: MoveOutcomeDto): Promise<void> {
    const id = outcome.id;
    moveSeq += 1;
    const seq = moveSeq;
    store.set((raw) => ({
      toasts: detachToasts(raw.toasts, id),
      sessions: raw.sessions.some((s) => s.instanceId === id) ? raw.sessions.filter((s) => s.instanceId !== id) : raw.sessions,
    }));
    // 实例已不在这个目录里：之后在这里再建同名实例，不能挂上它的排查结论
    forgetBisectOutcome(store.queue.currentGameDir(), id);
    await Promise.all([store.fetchInstances(() => ({ lastMove: { id, seq } })), store.fetchPins(), store.fetchSettings()]);
    for (const prefix of INSTANCE_SCOPED_RESOURCES) invalidateResources(`${prefix}:${id}`);
    invalidateResources(RESOURCE_HUB_RESOURCE);
    // 游玩记录随实例挪到了目标目录那本账下，记住它的固定服务器也忘掉了
    invalidateResources("play-stats");
    invalidateResources("servers");
    invalidateResources(GAME_DIRS_RESOURCE);
    const copy = TASK_TOAST.moved(id, outcome.target_name);
    store.pushToast("success", copy.title, copy.body, { label: TASK_TOAST.switchAction, run: () => switchToMoved(outcome.target), errorTitle: ACTION_ERROR.gameDirectory });
    if (outcome.follow_ups.length > 0) {
      const notes = TASK_TOAST.moveFollowUps(id, outcome.follow_ups.map(wordedMoveFollowUp));
      store.pushToast("warning", notes.title, notes.body);
    }
  }

  /**
   * 移动完成通知上的「切换过去」。通知里已经说清楚实例在那边，点它就是要切，不再弹页面上那一步确认；有游戏或读写游戏目录的
   * 任务在进行时照页面上的规矩不切，原因经通知动作的统一错误处理报出来。
   */
  async function switchToMoved(target: string): Promise<void> {
    if (gameDirInUse(store.getState())) throw new Error(GAME_DIR_SWITCH_COPY.busyReason);
    await store.actions.setGameDirectory(target);
    invalidateResources(GAME_DIRS_RESOURCE);
  }

  /**
   * 新实例就绪后接着装开局 Mod：排一个组合任务，在下载任务里只占一行。它是实例之外的一步，失败照任务失败呈现，
   * 实例本身照常可用；重试时前面已经装上的几项后端认出已装、直接跳过。
   */
  /**
   * 开局 Mod 跟着新建、补全记下的游戏目录（gameDir），不按落地那一刻的当前目录记：落地前切了目录的话，后端按它核对拒绝，
   * 任务落为失败并说明原因，切回去能重试，不会装进当前目录的同名实例。
   */
  function enqueueStarter(instanceId: string, starter: readonly StarterPick[], gameDir: string | null): void {
    const title = TASK_TEXT.starterTitle(starter.length);
    store.queue.enqueue(
      {
        kind: "mod",
        title,
        detail: TASK_TEXT.starterDetail(instanceId),
        instanceId,
        spec: {
          command: "install_mods",
          args: {
            versionId: instanceId,
            platform: "modrinth",
            projectId: starter[0].projectId,
            starter: true,
            items: starter.map((pick) => ({ platform: "modrinth", projectId: pick.projectId, modVersionId: pick.modVersionId, title: pick.title, fileSize: pick.fileSize })),
          },
        },
      },
      { type: "starter", instanceId, count: starter.length },
      title,
      gameDir,
    );
  }

  return {
    onTaskDone,
    rescanHeld,
    onTaskFailed,
    settleFailureToasts,
  };
}
