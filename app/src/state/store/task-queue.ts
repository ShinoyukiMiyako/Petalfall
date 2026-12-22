import { ACTION_ERROR, TASK_INTERRUPTED_CODE, TASK_TEXT, TASK_TOAST } from "../../copy/flows";
import { skipNoteText } from "../../copy/dep-notes";
import { STATE_ERROR_COPY } from "../../copy/state-errors";
import { taskToRecord } from "../../domain/adapt";
import { STOP_TIMEOUT_MS, TASK_JOURNAL_DEBOUNCE_MS } from "../../domain/limits";
import { instanceNameError } from "../../domain/rules";
import type { Task } from "../../domain/types";
import { invoke } from "../../ipc/bridge";
import { installMod } from "../../ipc/discover";
import type * as launchIpc from "../../ipc/launch";
import * as modsIpc from "../../ipc/mods";
import type * as packsIpc from "../../ipc/packs";
import * as tasksIpc from "../../ipc/tasks";
import { invalidate as invalidateResources } from "../resource";
import {
  attemptTaskId,
  batchRetryable,
  clearFinished,
  CLONE_TASK_COMMAND,
  commandGameDir,
  completeCompositeStep,
  compositeProgress,
  findDuplicate,
  GAME_DIR_FREE_COMMANDS,
  canPause,
  isActiveTask,
  isStartedTask,
  markCancelled,
  markPaused,
  markResumed,
  markRunning,
  newTask,
  retryBlockedReason,
  retryTask,
  sharedSavesKeys,
  startComposite,
  strandedByClone,
  tasksToStart,
  trimHistory,
  type TaskDraft,
} from "../tasks";
import type { StarterPick, RawState, LauncherActions } from "./types";
import { markedInstall, scannedOptifine } from "./derived";
import {
  type ModpackSyncOp,
  type TaskMeta,
  MAY_DOWNLOAD_JAVA,
  TASK_COMMANDS,
  requiredGameDir,
  strArg,
  loaderOfArg,
  metaFromSpec,
  modItems,
  starterArgs,
  type UpdateItem,
  updateItems,
  type UpdatesOutcome,
  type InstallsOutcome,
} from "./task-spec";
import { RESOURCE_KIND } from "./resources";
import { freshId, waitUntil } from "./events";
import type { StoreRuntime } from "./runtime";

export function createTaskQueue(store: StoreRuntime) {
  /**
   * 已请求取消、还没落定的尝试（attemptTaskId）。后端只记「取消时不在运行」的 id：组合任务的某一项在取消宽限期内
   * 照常做完时按成功返回，同一个 id 再登记拿到的是全新的令牌，下一项会照常开始。所以取消要由前端记着，每开始一项前查一次。
   */
  const cancelRequested = new Set<string>();

  // ---------------------------------------------------------------- 下载任务

  /** origin 是跟着别的任务排进来的后续任务继承的游戏目录；不给就记此刻的当前目录。 */
  function enqueue(draft: Omit<TaskDraft, "id" | "gameDir">, meta: TaskMeta | null, subject: string, origin?: string | null): Task | null {
    const duplicate = findDuplicate(store.raw.tasks, draft.spec);
    if (duplicate !== undefined) {
      store.pushToast("info", TASK_TOAST.duplicate(subject).title);
      return null;
    }
    if (!TASK_COMMANDS.has(draft.spec.command)) throw new Error(`不是可排队的命令：${draft.spec.command}`);
    // 记下这一刻的游戏目录：重试前与当前的比对，命令也带上它供后端核对。不知道当前目录就排不出能重试的任务
    const gameDir = origin === undefined ? currentGameDir() : origin;
    if (gameDir === null && !GAME_DIR_FREE_COMMANDS.has(draft.spec.command)) throw new Error(`还没读到当前的游戏目录，不能排「${subject}」`);
    const task = newTask({ ...draft, id: freshId("task"), gameDir }, Date.now());
    store.set((raw) => ({
      tasks: [...raw.tasks, task],
      taskMeta: meta === null ? raw.taskMeta : { ...raw.taskMeta, [task.id]: meta },
    }));
    tasksChanged();
    return task;
  }

  /**
   * 整合包的更新、回滚、收尾与改用配置：同一实例同时只排一个，去重键不分这四条命令，撞上时提示的是已在队列里的那一个，
   * 不是这次想排的。
   */
  function enqueueModpackSync(
    draft: Omit<TaskDraft, "id" | "gameDir">,
    op: ModpackSyncOp,
    launchAfter?: { quickPlay: launchIpc.QuickPlayArg | null; sameAccountConfirmed: boolean },
  ): Task | null {
    const instanceId = draft.instanceId;
    if (instanceId === null) throw new Error(`整合包任务 ${draft.spec.command} 没有挂在实例上`);
    const existing = findDuplicate(store.raw.tasks, draft.spec);
    return enqueue(
      draft,
      { type: "modpack_update", instanceId, op, ...(launchAfter === undefined ? {} : { launchAfter }) },
      existing === undefined ? draft.title : existing.title,
    );
  }

  /**
   * 入队一次复制，返回任务 id；同样的复制已在队里时返回那一个（fresh 为 false，入队已提示过重复）。新名字先按命名规则校验：
   * 界面已校验过，这里是第二道防线，后端开工前照样再校验。
   */
  function enqueueClone(id: string, newName: string): { id: string; fresh: boolean } {
    const nameError = instanceNameError(newName, store.instances.instanceIds(), null, store.instances.nameOnJavaPath(id));
    if (nameError !== null) throw new Error(nameError);
    const title = TASK_TEXT.cloneTitle(id);
    const spec = { command: CLONE_TASK_COMMAND, args: { id, newName } };
    const task = enqueue({ kind: "instance_clone", title, detail: TASK_TEXT.cloneDetail(newName), instanceId: id, spec }, { type: "clone", instanceId: id, newName }, title);
    if (task !== null) return { id: task.id, fresh: true };
    const existing = findDuplicate(store.raw.tasks, spec);
    if (existing === undefined) throw new Error(`${title}没有入队，队列里也没有同样的任务`);
    return { id: existing.id, fresh: false };
  }

  /**
   * 取消一个实例上的全部活动任务，等它们都落了结局再返回（删除实例前用）。
   * 排队的先一次性标为取消，再取消运行中的：反过来的话，运行中的一结束就空出通道，同实例排队的下一个会被立即拉起。
   * 排队的取消不逐条发通知，删除完成的那条通知已经交代了结果；运行中的仍按命令返回 cancelled 的常规路径落态。
   */
  async function cancelInstanceTasks(instanceId: string): Promise<void> {
    const pending = store.raw.tasks.filter((t) => isActiveTask(t) && t.instanceId === instanceId);
    if (pending.length === 0) return;
    const now = Date.now();
    store.set((raw) => ({ tasks: trimHistory(cancelQueued(raw.tasks, pending.filter((t) => t.status === "queued"), now)) }));
    tasksChanged();
    const ids = new Set(pending.map((t) => t.id));
    await Promise.all(store.raw.tasks.filter((t) => ids.has(t.id) && isStartedTask(t)).map((t) => requestCancel(t)));
    await waitUntil(
      store.subscribe,
      () => !store.raw.tasks.some((t) => ids.has(t.id) && isActiveTask(t)),
      STOP_TIMEOUT_MS,
      () => new Error(STATE_ERROR_COPY.cancelTimeout(instanceId, pending.length)),
    );
  }

  /**
   * 把排着的任务标为取消。其中的复制还没开工，副本建不成，挂在副本名下排着的任务（在副本上升级）一并取消（见 strandedByClone）：
   * 复制一取消就不再挡着它们，留着的话调度会接着把它们拉起来，升级一个不存在、或者此间被别的实例占了这个名字的实例。
   */
  function cancelQueued(tasks: Task[], queued: readonly Task[], now: number): Task[] {
    const stranded = queued.flatMap((t) => (t.spec.command === CLONE_TASK_COMMAND ? strandedByClone(tasks, t) : []));
    return [...queued, ...stranded].reduce((acc, t) => markCancelled(acc, t.id, now), tasks);
  }

  /** 任务表变化后：防抖写日志、调度空出来的通道、撤下所报任务都已离开失败的失败通知。 */
  function tasksChanged(): void {
    scheduleJournal();
    pump();
    store.results.settleFailureToasts();
  }

  function scheduleJournal(): void {
    if (store.journalTimer !== null) clearTimeout(store.journalTimer);
    store.journalTimer = setTimeout(() => {
      store.journalTimer = null;
      store.background(ACTION_ERROR.saveJournal, saveJournal());
    }, TASK_JOURNAL_DEBOUNCE_MS);
  }

  async function saveJournal(): Promise<void> {
    if (store.journalState === "unread") return;
    // 序号与表在同一步取：序号大的那份一定是更新的表，防抖写入与关窗前的立即写入并发时后端据此丢掉晚到的旧表
    const seq = ++store.journalSeq;
    await tasksIpc.saveTaskJournal(seq, store.raw.tasks.map(taskToRecord));
  }

  function pump(): void {
    for (const task of tasksToStart(store.raw.tasks, sharedSavesKeys(store.raw.scanned))) {
      store.set((raw) => ({ tasks: markRunning(raw.tasks, task.id, Date.now()) }));
      const attempt = task.attempt;
      const attemptId = attemptTaskId(task);
      execute(task).then(
        (result) => {
          attemptSettled(task, attemptId);
          store.results.onTaskDone(task.id, attempt, result);
        },
        (error: unknown) => {
          attemptSettled(task, attemptId);
          store.results.onTaskFailed(task.id, attempt, error);
        },
      );
    }
  }

  /** 一次尝试落定，成败都走这里。 */
  function attemptSettled(task: Task, attemptId: string): void {
    cancelRequested.delete(attemptId);
    store.composites.delete(attemptId);
    if (MAY_DOWNLOAD_JAVA.has(task.spec.command)) invalidateResources("java");
  }

  /** 请后端取消运行中的这一次尝试，并记下请求：组合任务据此不再开始下一项。返回后端此刻是否在运行它。 */
  function requestCancel(task: Task): Promise<boolean> {
    const attemptId = attemptTaskId(task);
    cancelRequested.add(attemptId);
    return tasksIpc.cancelTask(attemptId);
  }

  /**
   * 逐项执行组合任务：每开始一项前查一次取消（见 cancelRequested），进度按各项的声明大小折成整体（见 CompositeProgress）。
   * 每一项拿到自己的序号（从 0 计），调后端命令时带上，它的进度事件据此归到这一项。
   * 游标留到这一次尝试落定才清：最后一项做完到任务落为完成之间晚到的进度也按组合任务的口径记账，不会把进度条拉回单项。
   */
  async function runSteps(attemptId: string, steps: readonly { size: number | null; run: (step: number) => Promise<unknown> }[]): Promise<void> {
    const start = compositeProgress(steps.map((step) => step.size));
    store.composites.set(attemptId, start);
    store.set((raw) => ({ tasks: startComposite(raw.tasks, attemptId, start) }));
    for (const [index, step] of steps.entries()) {
      if (cancelRequested.has(attemptId)) throw store.cancelledError();
      await step.run(index);
      const cursor = store.composites.get(attemptId);
      if (cursor === undefined) throw new Error(`组合任务 ${attemptId} 的进度游标不见了`);
      const next = completeCompositeStep(store.raw.tasks, attemptId, cursor);
      store.composites.set(attemptId, next.cursor);
      store.set({ tasks: next.tasks });
    }
  }

  async function execute(task: Task): Promise<unknown> {
    const taskId = attemptTaskId(task);
    const { command, args } = task.spec;
    if (!TASK_COMMANDS.has(command)) throw new Error(`任务日志里有不可重放的命令：${command}`);
    const gameDir = commandGameDir(task);
    // 组合任务逐个调后端命令，复用同一个 taskId
    if (command === "install_mods") {
      const versionId = strArg(args, "versionId", command);
      const skipped: modsIpc.SkipNoteDto[] = [];
      const items = modItems(args);
      const kept = new Set<string>();
      const dir = requiredGameDir(gameDir, command);
      try {
        await runSteps(
          taskId,
          items.map((item) => ({
            size: item.fileSize,
            run: async (step) => {
              // 补装的一项只补要求方缺的前置：执行时它已不是计划里的版本（被更新或移除）就跳过，按 installMod 的口径会降级或装回来
              if (args.depRepair === true) {
                const outcome = await modsIpc.installMissingDependencies(taskId, dir, versionId, item.platform, item.projectId, item.modVersionId, step);
                skipped.push(...outcome.skipped);
                return;
              }
              // 装主项时后端已连同前置一起算过，认出实例里已有它：再装一次只会重新下载一遍再丢掉
              if (item.asDependency && kept.has(item.projectId)) return;
              const outcome = await installMod(taskId, dir, versionId, item.platform, item.projectId, item.modVersionId, step, item.asDependency);
              skipped.push(...outcome.skipped);
              for (const project of outcome.kept) kept.add(project);
            },
          })),
        );
      } catch (error) {
        // 开局 Mod 与补装前置都不经发现页那样逐项列出的计划：停在中途时已经装上的几项没有照办的前置要在这里说
        if (args.starter === true || args.depRepair === true) reportSkippedDeps(task.id, versionId, skipped);
        throw error;
      }
      const outcome: InstallsOutcome = { skipped, kept: items.filter((item) => item.asDependency && kept.has(item.projectId)).length };
      return outcome;
    }
    if (command === "update_mods") {
      const versionId = strArg(args, "versionId", command);
      const dir = requiredGameDir(gameDir, command);
      const items = task.attempt > 1 ? await pendingUpdates(versionId, dir, updateItems(args)) : updateItems(args);
      const updated: UpdateItem[] = [];
      const skipped: modsIpc.SkipNoteDto[] = [];
      try {
        await runSteps(
          taskId,
          items.map((item) => ({
            size: item.fileSize,
            run: async (step) => {
              const outcome = await modsIpc.updateMod(taskId, dir, versionId, item.fileName, item.modVersionId, step);
              // 已随前面某个 Mod 的更新换掉（更新 Iris 时换掉它指定版本的 Sodium），或已被移除
              if (outcome === null) return;
              updated.push(item);
              skipped.push(...outcome.skipped);
            },
          })),
        );
      } catch (error) {
        // 停在中途时前面几项已经换好：失败与取消的通知只说这次停了，它们没有照办的前置要在这里说
        reportSkippedDeps(task.id, versionId, skipped);
        throw error;
      }
      const outcome: UpdatesOutcome = { updated, skipped };
      return outcome;
    }
    // starterMods 只供前端在重启后恢复「就绪后接着装」，后端的新建与补全命令没有这个参数，不往下传
    const wire: Record<string, unknown> = { ...args, taskId, ...(gameDir === null ? {} : { gameDir }) };
    delete wire.starterMods;
    return invoke<unknown>(command, wire);
  }

  /** 此刻的当前游戏目录；设置还没读到时为 null。 */
  function currentGameDir(): string | null {
    return store.raw.settings === null ? null : store.raw.settings.gameDir;
  }

  /**
   * 重试「全部更新」时，上一次尝试里已经换过的不再更新。按工程重新对一遍：Mod 已被移除不再有更新的、装着的已不是入队时那一版的
   * 跳过，其余用它现在的文件名。换成了别的版本的也不再追到目标版本：那是随别的 Mod 的更新换上的，往上更新会超出那个 Mod 指定的版本。
   * 较早的记录没写入队时的版本，只跳过已经是目标版本的。
   * 带上任务发起时的目录：之后的各项更新由后端核对，这一步按名字查的话，排队期间切了目录就读到新目录里的同名实例，
   * 还会给它反查身份写卷宗；那边没有可更新的，组合任务就零项做完，原任务被误记为完成。
   */
  async function pendingUpdates(versionId: string, gameDir: string, items: UpdateItem[]): Promise<UpdateItem[]> {
    const { candidates } = await modsIpc.checkUpdates(versionId, gameDir);
    return items.flatMap((item) => {
      const current = candidates.find((c) => c.latest.platform === item.platform && c.latest.project_id === item.projectId);
      if (current === undefined || current.current_version_id === item.modVersionId) return [];
      if (item.fromVersionId !== null && current.current_version_id !== item.fromVersionId) return [];
      return [{ ...item, fileName: current.file_name }];
    });
  }

  /**
   * 更新不走确认计划，新版本要的必需前置没有照办时玩家没有别处可知：补一条通知，并把全文记进任务详情。
   * 通知正文最多三行、还会消失，全文要到下载任务页去看。几项撞上同一个前置时只说一次。
   */
  function reportSkippedDeps(taskId: string, instanceId: string, skipped: readonly modsIpc.SkipNoteDto[]): void {
    const notes = [...new Set(skipped.map(skipNoteText))];
    if (notes.length === 0) return;
    const copy = TASK_TOAST.updateDepsSkipped(instanceId, notes);
    store.set((raw) => ({ tasks: raw.tasks.map((t) => (t.id === taskId ? { ...t, detail: TASK_TEXT.updateDetailWithDeps(t.detail, copy.body) } : t)) }));
    scheduleJournal();
    store.pushToast("warning", copy.title, copy.body, { label: TASK_TOAST.viewAction, to: { page: "tasks" } });
  }

  function findTask(id: string): Task {
    const task = store.raw.tasks.find((t) => t.id === id);
    if (task === undefined) throw new Error(`没有任务 ${id}`);
    return task;
  }

  function metaOf(task: Task): TaskMeta | null {
    const meta = store.raw.taskMeta[task.id];
    return meta === undefined ? metaFromSpec(task) : meta;
  }

  /**
   * 重试时补上入队上下文：重启后恢复的任务没有它，而实例列表的占位项、结束时留占位到重扫落定、装好后自动固定都只认
   * taskMeta。不补的话，重试上次关闭时中断的新建或导入，安装期间实例不在列表里，任务行的「查看实例」也无处可去。
   */
  function restoredMeta(raw: RawState, task: Task): Partial<RawState> {
    if (raw.taskMeta[task.id] !== undefined) return {};
    const meta = metaFromSpec(task);
    return meta === null ? {} : { taskMeta: { ...raw.taskMeta, [task.id]: meta } };
  }

  /**
   * 排一个补全任务；同一件事已在队列里时提示重复并返回 null。starter 为补全好之后接着装的开局 Mod。reinstallLoader 记在命令
   * 参数里，任务重试、重启后恢复都原样带着；不重装时不写这个键，后端按缺省的补全处理。
   *
   * 详情先取 install 标记里记下的安装内容：后端补全见到 install 标记就照它记下的内容重装，而空闲时的实例摘要是扫到的
   * （可能是装到一半留下的原版，见 applyTaskEffect），照它写会说成原版。标记里的加载器认不出时后端照它装不回去，不取它。
   * 没有这样的标记时，扫到版本就写扫到的，扫不到再看标记里记下的，都没有时写读不出来。OptiFine 与版本同源：照标记写时取标记里
   * 记下的，照扫到的写时取扫到的。
   */
  function enqueueRepair(id: string, launchAfter: boolean, starter: StarterPick[], reinstallLoader: boolean): Task | null {
    const inst = store.instances.instance(id);
    const marked = markedInstall(inst);
    const spec = inst.incomplete === null ? null : inst.incomplete.spec;
    const mcVersion = inst.mcVersion !== null ? inst.mcVersion : spec === null ? null : spec.mcVersion;
    const detail =
      marked !== null
        ? TASK_TEXT.repairDetail(marked.mcVersion, marked.loader, marked.loaderVersion, spec === null ? null : spec.optifine)
        : mcVersion === null
          ? TASK_TEXT.repairDetailUnknown
          : inst.mcVersion !== null
            ? TASK_TEXT.repairDetail(mcVersion, inst.loader, inst.loaderVersion, scannedOptifine(inst))
            : TASK_TEXT.repairDetail(
                mcVersion,
                loaderOfArg(spec === null ? null : spec.loader),
                spec === null ? null : spec.loaderVersion,
                spec === null ? null : spec.optifine,
              );
    return enqueue(
      {
        kind: "repair",
        title: reinstallLoader ? TASK_TEXT.reinstallLoaderTitle(id) : TASK_TEXT.repairTitle(id),
        detail,
        instanceId: id,
        spec: { command: "repair_instance", args: { id, ...starterArgs(starter), ...(reinstallLoader ? { reinstallLoader } : {}) } },
      },
      { type: "repair", launchAfter, starter },
      id,
    );
  }

  /**
   * 失败的新建在盘上留下了带安装标记的目录时，它的实例 id；否则 null。这时照原样重跑 install_version 必然
   * 以名称重复失败（后端把这个目录算作已有实例），重试要改成按标记里记下的内容补全。
   */
  function leftoverOfFailedCreate(task: Task): string | null {
    if (task.spec.command !== "install_version") return null;
    const name = strArg(task.spec.args, "targetName", task.spec.command).toLowerCase();
    const leftover = store.raw.scanned.find((i) => i.id.toLowerCase() === name && i.incomplete !== null && i.incomplete.kind === "install");
    return leftover === undefined ? null : leftover.id;
  }

  /**
   * 「关闭时中断」的新建其实已经装完时的实例 id；否则 null。结局写进任务日志有防抖，装完到写下之间进程没了就是这样：
   * 盘上的实例已经没有安装标记，重跑 install_version 只会撞名，那一行也永远留在失败里。
   */
  function installedBeforeInterrupt(task: Task): string | null {
    if (task.spec.command !== "install_version" || task.error === null || task.error.code !== TASK_INTERRUPTED_CODE) return null;
    const name = strArg(task.spec.args, "targetName", task.spec.command).toLowerCase();
    const installed = store.raw.scanned.find((i) => i.id.toLowerCase() === name && i.incomplete === null);
    return installed === undefined ? null : installed.id;
  }

  function retireTask(task: Task): void {
    store.set((raw) => ({ tasks: raw.tasks.filter((t) => t.id !== task.id) }));
    scheduleJournal();
    store.results.settleFailureToasts();
  }

  /**
   * 失败新建的重试改排补全：补全任务接替这一行，失败的那一行撤下，不再留着一个点了也没用的重试。新建时勾的开局 Mod
   * 跟着交给补全任务，否则重试成功后玩家勾的 Mod 一个都没装上，也没有任何提示。
   */
  function retryAsRepair(task: Task, instanceId: string): boolean {
    const meta = metaOf(task);
    const starter = meta !== null && meta.type === "create" ? meta.starter : [];
    if (enqueueRepair(instanceId, false, starter, false) === null) return false;
    store.set((raw) => ({ tasks: raw.tasks.filter((t) => t.id !== task.id) }));
    tasksChanged();
    return true;
  }

  /** 排一个备份、导出或恢复任务；导出与备份同是打包，都记作 world_backup。同一件事已在队列里时提示重复并返回 null。 */
  function enqueueWorld(instanceId: string, world: string, name: string, op: "backup" | "restore" | "export", spec: Task["spec"]): Task | null {
    const title = op === "backup" ? TASK_TEXT.backupTitle(name) : op === "export" ? TASK_TEXT.exportWorldTitle(name) : TASK_TEXT.restoreTitle(name);
    return enqueue(
      { kind: op === "restore" ? "world_restore" : "world_backup", title, detail: TASK_TEXT.backupDetail(instanceId), instanceId, spec },
      { type: "world", instanceId, world, name, op },
      title,
    );
  }

  function enqueueUpdate(instanceId: string, candidate: modsIpc.UpdateCandidate): void {
    const name = candidate.title === null ? candidate.file_name : candidate.title;
    const from = candidate.current_version_number === null ? candidate.current_version_id : candidate.current_version_number;
    enqueue(
      {
        kind: "mod",
        title: TASK_TEXT.updateTitle(name),
        detail: TASK_TEXT.updateDetail(from, candidate.latest.version_number, instanceId),
        instanceId,
        spec: { command: "update_mod", args: { versionId: instanceId, fileName: candidate.file_name, modVersionId: candidate.latest.version_id } },
      },
      { type: "update", instanceId, name },
      name,
    );
  }

  /**
   * 资源包、光影的更新与发现页安装同一条命令：完成后照安装落地，换下了旧文件时通知写「已更新」。换不下旧文件的（keeps_current，
   * 资源标签上的「另装」）只在旁边另放一份新版本，任务行按安装写，与完成通知的「已安装」一致，不说成更新、不写旧版本。
   */
  function enqueuePackUpdate(instanceId: string, origin: packsIpc.PackOriginDto, latest: modsIpc.ModVersionInfo): void {
    const name = origin.title === null ? origin.file_name : origin.title;
    enqueue(
      {
        kind: RESOURCE_KIND[origin.kind],
        title: origin.keeps_current ? TASK_TEXT.installTitle(name) : TASK_TEXT.updateTitle(name),
        detail: origin.keeps_current
          ? TASK_TEXT.installVersionDetail(latest.version_number, instanceId)
          : TASK_TEXT.updateDetail(origin.current.version_number, latest.version_number, instanceId),
        instanceId,
        spec: {
          command: "install_resource",
          args: { versionId: instanceId, resourceType: origin.kind, world: null, platform: origin.platform, projectId: origin.project_id, fileVersionId: latest.version_id },
        },
      },
      { type: "resource", instanceId, resourceType: origin.kind, name, worldName: null },
      name,
    );
  }

  return {
    enqueue,
    enqueueModpackSync,
    enqueueClone,
    cancelInstanceTasks,
    cancelQueued,
    tasksChanged,
    scheduleJournal,
    saveJournal,
    requestCancel,
    currentGameDir,
    reportSkippedDeps,
    findTask,
    metaOf,
    restoredMeta,
    enqueueRepair,
    leftoverOfFailedCreate,
    installedBeforeInterrupt,
    retireTask,
    retryAsRepair,
    enqueueWorld,
    enqueueUpdate,
    enqueuePackUpdate,
  };
}

export function createTaskActions(store: StoreRuntime) {
  const actions = {
    // ---- 下载任务
    async cancelTask(id) {
      const task = store.queue.findTask(id);
      if (task.status === "queued") {
        store.set((raw) => ({ tasks: trimHistory(store.queue.cancelQueued(raw.tasks, [task], Date.now())) }));
        store.pushToast("info", TASK_TOAST.cancelled(task.title).title);
        store.queue.tasksChanged();
        return;
      }
      if (!isStartedTask(task)) throw new Error(`任务 ${id} 已经结束`);
      // 运行中与暂停着的任务由命令以 cancelled 返回后落态与通知；暂停着的在等继续时照样响应取消
      await store.queue.requestCancel(task);
    },
    async pauseTask(id) {
      const task = store.queue.findTask(id);
      if (!canPause(task)) throw new Error(`任务 ${id} 此刻不能暂停（${task.status}）`);
      // 先落态再告诉后端：按钮立刻换成「继续」，这一次尝试晚到的进度也按暂停记（速度记 0）
      store.set((raw) => ({ tasks: markPaused(raw.tasks, id, task.attempt) }));
      await tasksIpc.pauseTask(attemptTaskId(task));
    },
    async resumeTask(id) {
      const task = store.queue.findTask(id);
      if (task.status !== "paused") throw new Error(`任务 ${id} 没有暂停（${task.status}）`);
      store.set((raw) => ({ tasks: markResumed(raw.tasks, id, task.attempt) }));
      await tasksIpc.resumeTask(attemptTaskId(task));
    },
    async cancelAllTasks() {
      const active = store.raw.tasks.filter(isActiveTask);
      // 取消排着的复制会连带取消副本名下排着的任务，轮到它们时已经结束，跳过
      await Promise.all(active.map((t) => (store.raw.tasks.some((x) => x.id === t.id && isActiveTask(x)) ? actions.cancelTask(t.id) : undefined)));
    },
    retryTask(id) {
      const task = store.queue.findTask(id);
      // 排在下面两个按实例名查当前目录扫描结果的判断前面：目录换过之后它们认出的是另一个目录里的同名实例
      const blocked = retryBlockedReason(task, store.queue.currentGameDir(), store.instances.movingInstances());
      if (blocked !== null) throw new Error(blocked);
      const leftover = store.queue.leftoverOfFailedCreate(task);
      if (leftover !== null) {
        store.queue.retryAsRepair(task, leftover);
        return;
      }
      const installed = store.queue.installedBeforeInterrupt(task);
      if (installed !== null) {
        store.queue.retireTask(task);
        store.pushToast("info", TASK_TOAST.installFinishedBeforeInterrupt(installed).title);
        return;
      }
      const duplicate = findDuplicate(store.raw.tasks, task.spec);
      if (duplicate !== undefined) {
        store.pushToast("info", TASK_TOAST.duplicate(task.title).title);
        return;
      }
      store.set((raw) => ({ tasks: retryTask(raw.tasks, id), ...store.queue.restoredMeta(raw, task) }));
      store.queue.tasksChanged();
    },
    retryFailedTasks() {
      let retried = 0;
      const current = store.queue.currentGameDir();
      const moving = store.instances.movingInstances();
      try {
        for (const task of store.raw.tasks.filter((t) => batchRetryable(t, current, moving))) {
          const leftover = store.queue.leftoverOfFailedCreate(task);
          if (leftover !== null) {
            // 与下面一样，已在队列里的同一件事静默跳过，不逐条提示重复
            if (findDuplicate(store.raw.tasks, { command: "repair_instance", args: { id: leftover } }) === undefined && store.queue.retryAsRepair(task, leftover)) retried += 1;
            continue;
          }
          if (store.queue.installedBeforeInterrupt(task) !== null) {
            store.queue.retireTask(task);
            continue;
          }
          // 逐个排：前一个重试后，同一件事的后一个就算重复
          if (findDuplicate(store.raw.tasks, task.spec) !== undefined) continue;
          store.set((raw) => ({ tasks: retryTask(raw.tasks, task.id), ...store.queue.restoredMeta(raw, task) }));
          retried += 1;
        }
      } finally {
        // 任务日志里的坏记录读参数时会抛错：已经排回队列的照样要调度，否则停在排队，再也没有事件拉起它们
        if (retried > 0) store.queue.tasksChanged();
      }
      return retried;
    },
    clearFinishedTasks() {
      store.set((raw) => ({ tasks: clearFinished(raw.tasks, raw.landing), unseenFailures: [] }));
      store.queue.scheduleJournal();
      store.results.settleFailureToasts();
    },
    markFailuresSeen() {
      if (store.raw.unseenFailures.length === 0) return;
      store.set({ unseenFailures: [] });
    },
    async flushTaskJournal() {
      if (store.journalTimer !== null) clearTimeout(store.journalTimer);
      store.journalTimer = null;
      await store.queue.saveJournal();
    },
  } satisfies Partial<LauncherActions>;
  return actions;
}
