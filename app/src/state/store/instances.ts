import { ACTION_ERROR, DIAG_BUNDLE_COPY, LOADER_NAME, TASK_TEXT, TASK_TOAST, TOAST_COPY } from "../../copy/flows";
import { MODPACK_SYNC_COPY } from "../../copy/modpack-sync";
import { STATE_ERROR_COPY } from "../../copy/state-errors";
import { instanceSettingsFromDto, instanceSettingsToDto } from "../../domain/adapt";
import { SIDEBAR_PIN_LIMIT } from "../../domain/limits";
import { instanceNameError } from "../../domain/rules";
import { thirdPartyPlain } from "../../domain/third-party-text";
import type { LoaderKind } from "../../domain/types";
import { invoke } from "../../ipc/bridge";
import { revertInstanceUpgrade } from "../../ipc/clone-upgrade";
import * as configIpc from "../../ipc/config";
import { exportDiagnosticBundle } from "../../ipc/diagnostics";
import { type IpcError, isIpcError } from "../../ipc/errors";
import * as gameSettingsIpc from "../../ipc/game-settings";
import * as instancesIpc from "../../ipc/instances";
import { claimBlockedFiles, claimBlockedFilesFromDownloads, downloadsFolder } from "../../ipc/modpack";
import * as modpackSyncIpc from "../../ipc/modpack-sync";
import { ADOPT_MODPACK_FILES_COMMAND, FINISH_MODPACK_UPDATE_COMMAND, ROLLBACK_MODPACK_COMMAND, UPDATE_MODPACK_COMMAND } from "../../ipc/modpack-sync";
import * as screenshotsIpc from "../../ipc/screenshots";
import { forgetBisectOutcome } from "../crash-bisect";
import { errorText } from "../errors";
import { cancelPackGateFor } from "../pack-gate";
import { MODPACK_SUMMARY_RESOURCE } from "../queries/discover";
import { GAME_SETTINGS_BACKUP_KEY } from "../queries/game-settings";
import { modpackSyncStatusKey } from "../queries/modpack-follow";
import { RESOURCE_HUB_RESOURCE } from "../queries/resource-hub";
import { invalidate as invalidateResources } from "../resource";
import { sessionOf } from "../selectors";
import {
  findDuplicate,
  finishModpackOp,
  isActiveTask,
  MOVE_TASK_COMMAND,
  SUBSCRIBE_SIGNED_COMMAND,
  UPGRADE_TASK_COMMAND,
} from "../tasks";
import { detachToasts } from "../toasts";
import type { ClaimOutcome, LauncherActions } from "./types";
import { packVersion, addsLoader, starterArgs } from "./task-spec";
import { INSTANCE_SCOPED_RESOURCES, playRecordsLag, renameLag, renamedTo, omitRecordKey } from "./instance-state";
import type { StoreRuntime } from "./runtime";

/**
 * 实例列表里带着结果的实例设置，改了要重扫列表：简介、封面与卡面背景直接显示（图片的取图键由列表登记）；
 * 隔离会换掉工作目录，列表里的隔离生效值、存档数与 Mod 数随之变；自定内存直接给出 memoryMb。
 */
const LISTED_INSTANCE_SETTINGS = ["description", "cover", "coverImage", "background", "backgroundImage", "isolation", "memoryMb"] as const;

/** opener 插件打开网址的命令（能力里已授予 opener:allow-open-url，默认作用域放行 http 与 https）。 */
const OPEN_URL_COMMAND = "plugin:opener|open_url";

/** 读写本机文件失败的错误码；认领时多半是选的文件夹读不了。 */
const IO_ERROR_CODE = "io";

export function createInstanceActions(store: StoreRuntime) {
  const actions = {
    // ---- 实例
    async selectInstance(id) {
      // 已经是当前实例时不再写配置（新建实例入队时已设过，新建流程收尾可能再设一次）
      if (store.raw.settings !== null && store.raw.settings.selectedVersion === id) return;
      const readsIssued = store.settingsIssued;
      await configIpc.updateConfig({ selectedVersion: id });
      store.selectionWrite = { id, readsIssued };
      store.set((raw) => ({ settings: raw.settings === null ? null : { ...raw.settings, selectedVersion: id } }));
    },
    togglePin(id) {
      return store.instances.queueSidebarPins(async () => {
        // 侧栏显示的固定项含安装中自动固定的新实例，上限按显示的算
        const shown = store.getState().sidebarPins;
        if (!shown.includes(id) && shown.length >= SIDEBAR_PIN_LIMIT) {
          store.pushToast("warning", TOAST_COPY.pinLimit);
          return;
        }
        const creation = store.instances.creationOf(id);
        if (creation !== null) {
          // 还在安装的新实例后端不认，只改它装好后要不要固定
          store.set((raw) => ({ taskMeta: { ...raw.taskMeta, [creation.taskId]: { ...creation.meta, autoPin: !shown.includes(id) } } }));
          // 配置里留着同名的旧固定、半成品目录建好后又被读回固定列表：取消固定还得从列表里去掉，否则它照旧显示、装好后照旧固定。
          // 先改打算再写：写入回来之前它靠固定列表留在原位，不会先跳到末尾
          if (!store.raw.pins.includes(id)) return;
        }
        const pins = store.raw.pins;
        const next = pins.includes(id) ? pins.filter((p) => p !== id) : [...pins, id];
        await store.writePins(next);
      });
    },
    setSidebarPins(ids) {
      return store.instances.queueSidebarPins(async () => {
        // 安装中自动固定的新实例总排在末尾，不写进固定列表（装好后才写）
        const persisted = ids.filter((id) => store.instances.pendingCreate(id) === null);
        const before = store.raw.pins;
        store.set({ pins: persisted });
        // 拖动排序先乐观改顺序；写入失败恢复原顺序后把错误原样交给外层
        try {
          await store.writePins(persisted);
        } catch (error) {
          store.set({ pins: before });
          throw error;
        }
      });
    },
    async createInstance(spec) {
      const nameError = instanceNameError(spec.name, store.instances.instanceIds());
      if (nameError !== null) throw new Error(nameError);
      if (spec.loader !== "vanilla" && spec.loaderVersion === null) throw new Error(`${spec.loader} 实例需要加载器版本`);
      const loader = spec.loader === "vanilla" ? null : spec.loader;
      const autoPin = store.getState().sidebarPins.length < SIDEBAR_PIN_LIMIT;
      const useTemplate = spec.useTemplate === true;
      const starter = spec.starterMods === undefined ? [] : spec.starterMods;
      const optifine = spec.optifine === undefined ? null : spec.optifine;
      if (optifine !== null && (spec.loader === "fabric" || spec.loader === "quilt")) throw new Error(`OptiFine 不能与 ${spec.loader} 一起安装`);
      const task = store.queue.enqueue(
        {
          kind: "game",
          title: TASK_TEXT.createTitle(spec.mcVersion, spec.loader, spec.loaderVersion, optifine),
          detail: TASK_TEXT.createDetail(spec.name),
          instanceId: spec.name,
          spec: {
            command: "install_version",
            // 不装 OptiFine 时不写这个键，命令参数与之前的版本一样
            args: { id: spec.mcVersion, loader, loaderVersion: loader === null ? null : spec.loaderVersion, targetName: spec.name, useTemplate, ...starterArgs(starter), ...(optifine === null ? {} : { optifine }) },
          },
        },
        { type: "create", name: spec.name, mcVersion: spec.mcVersion, loader: spec.loader, loaderVersion: spec.loaderVersion, optifine, cover: spec.cover, autoPin, starter },
        spec.name,
      );
      // 新实例即成为当前实例：主页「继续游玩」显示它的安装进度
      if (task !== null) await actions.selectInstance(spec.name);
      return spec.name;
    },
    async installModpack(spec) {
      const nameError = instanceNameError(spec.name, store.instances.instanceIds());
      if (nameError !== null) throw new Error(nameError);
      const autoPin = store.getState().sidebarPins.length < SIDEBAR_PIN_LIMIT;
      const expectedPackHash = spec.expectedPackHash ?? null;
      const followAfter = spec.followAfter ?? null;
      store.queue.enqueue(
        {
          kind: "modpack",
          title: TASK_TEXT.modpackTitle(spec.packName),
          detail: TASK_TEXT.modpackDetail(spec.packVersion, spec.modCount),
          instanceId: spec.name,
          spec: {
            command: "install_modpack",
            args: {
              source: spec.source,
              name: spec.name,
              excludedOptional: [...spec.excludedOptional],
              ...(expectedPackHash === null ? {} : { expectedPackHash }),
            },
          },
        },
        {
          type: "modpack",
          name: spec.name,
          cover: spec.cover,
          modCount: spec.modCount,
          mcVersion: spec.mcVersion,
          loader: spec.loader,
          loaderVersion: spec.loaderVersion,
          autoPin,
          followAfter,
        },
        spec.packName,
      );
      return spec.name;
    },
    async subscribeSignedPack(spec) {
      const nameError = instanceNameError(spec.name, store.instances.instanceIds());
      if (nameError !== null) throw new Error(nameError);
      const autoPin = store.getState().sidebarPins.length < SIDEBAR_PIN_LIMIT;
      // 任务种类沿用 modpack：任务日志按封闭集合校验种类，新种类会让旧版本整份读不了日志
      store.queue.enqueue(
        {
          kind: "modpack",
          title: TASK_TEXT.subscribeTitle(spec.packName),
          detail: TASK_TEXT.modpackDetail(spec.packVersion, null),
          instanceId: spec.name,
          spec: {
            command: SUBSCRIBE_SIGNED_COMMAND,
            args: { link: spec.link, digest: spec.digest, name: spec.name, groups: [...spec.groups], pinServers: [...spec.pinServers], mode: spec.mode },
          },
        },
        { type: "modpack", name: spec.name, cover: null, modCount: null, mcVersion: spec.mcVersion, loader: spec.loader, loaderVersion: spec.loaderVersion, autoPin },
        spec.packName,
      );
      return spec.name;
    },
    async exportModpack(id, options) {
      const inst = store.instances.instance(id);
      const spec = { command: "export_modpack", args: { id, options } };
      const task = store.queue.enqueue(
        { kind: "modpack_export", title: TASK_TEXT.exportTitle(options.name), detail: TASK_TEXT.exportDetail(options.version, inst.name), instanceId: id, spec },
        { type: "export", name: options.name },
        options.name,
      );
      if (task === null) {
        // 同一份导出（同实例、同参数、同位置）已在队列里：入队已经提示过，交回那个任务
        const existing = findDuplicate(store.raw.tasks, spec);
        if (existing === undefined) throw new Error(`导出「${options.name}」没有入队，队列里也没有同样的任务`);
        return existing.id;
      }
      const copy = TASK_TOAST.exportStarted(options.name);
      store.pushToast("info", copy.title, copy.body);
      return task.id;
    },
    async moveInstance(id, source, target, targetName) {
      if (store.instances.sessionActiveFor(id)) throw new Error(STATE_ERROR_COPY.gameRunning(id));
      const title = TASK_TEXT.moveTitle(id);
      const spec = { command: MOVE_TASK_COMMAND, args: { id, source, target } };
      const task = store.queue.enqueue({ kind: "instance_move", title, detail: TASK_TEXT.moveDetail(targetName, target), instanceId: id, spec }, { type: "move", instanceId: id }, title);
      if (task === null) {
        const existing = findDuplicate(store.raw.tasks, spec);
        if (existing === undefined) throw new Error(`${title}没有入队，队列里也没有同样的任务`);
        return existing.id;
      }
      const copy = TASK_TOAST.moveStarted(id);
      store.pushToast("info", copy.title, copy.body);
      return task.id;
    },
    async cloneInstance(id, newName) {
      if (store.instances.sessionActiveFor(id)) throw new Error(STATE_ERROR_COPY.gameRunning(id));
      const task = store.queue.enqueueClone(id, newName);
      if (task.fresh) {
        const copy = TASK_TOAST.cloneStarted(id);
        store.pushToast("info", copy.title, copy.body);
      }
      return task.id;
    },
    async upgradeInstance(plan) {
      const target = plan.cloneAs === null ? plan.id : plan.cloneAs;
      // 就地升级与复制都与运行中的游戏互斥
      if (store.instances.sessionActiveFor(plan.id)) throw new Error(STATE_ERROR_COPY.gameRunning(plan.id));
      // 在副本上升级：复制排在前面，升级挂在副本名上，等复制做完才开工（见 tasks 的 excludes）；原实例的存档就是备份
      if (plan.cloneAs !== null) store.queue.enqueueClone(plan.id, plan.cloneAs);
      const loader: LoaderKind = plan.target.loader === null ? "vanilla" : plan.target.loader;
      const adding = addsLoader(store.instances.instance(plan.id), plan);
      const title = adding ? TASK_TEXT.addLoaderTitle(target, LOADER_NAME[loader]) : TASK_TEXT.upgradeTitle(target);
      const detail = adding ? TASK_TEXT.addLoaderDetail(plan.target.mc_version, loader, plan.target.loader_version) : TASK_TEXT.upgradeDetail(plan.target.mc_version, loader, plan.target.loader_version);
      const spec = {
        command: UPGRADE_TASK_COMMAND,
        args: {
          id: target,
          target: plan.target,
          migrations: plan.migrations,
          disable: plan.disable,
          backupWorlds: plan.cloneAs === null && plan.carryWorlds === null,
          ...(plan.carryWorlds === null ? {} : { carryWorlds: plan.carryWorlds }),
          // 后端不读。改名时重写标题、任务行挑类别都只看命令与参数（从任务日志恢复的任务也一样），靠它认出这是安装加载器
          ...(adding ? { addLoader: true } : {}),
        },
      };
      const task = store.queue.enqueue(
        { kind: "instance_upgrade", title, detail, instanceId: target, spec },
        { type: "upgrade", instanceId: target, mcVersion: plan.target.mc_version, loader, loaderVersion: plan.target.loader_version },
        title,
      );
      if (task === null) {
        const existing = findDuplicate(store.raw.tasks, spec);
        if (existing === undefined) throw new Error(`${title}没有入队，队列里也没有同样的任务`);
        return existing.id;
      }
      const copy = adding ? TASK_TOAST.loaderStarted(target, LOADER_NAME[loader]) : TASK_TOAST.upgradeStarted(target);
      store.pushToast("info", copy.title, copy.body);
      return task.id;
    },
    async revertUpgrade(id) {
      if (store.instances.sessionActiveFor(id)) throw new Error(STATE_ERROR_COPY.gameRunning(id));
      const outcome = await revertInstanceUpgrade(id).catch((error: unknown) => {
        // 回滚停在中途时可能已退回了一部分，按盘上重读
        store.instances.upgradeChanged(id);
        store.background(ACTION_ERROR.refreshInstances, store.fetchInstances());
        throw error;
      });
      store.instances.upgradeChanged(id);
      // 回滚已经落盘，之后读不出来不是回滚失败：照成功返回，读取的失败按刷新失败另发通知
      await store.fetchInstances().catch((error: unknown) => store.report(ACTION_ERROR.refreshInstances, error));
      return outcome;
    },
    async previewInstanceDeletion(id) {
      return instancesIpc.previewInstanceDeletion(id);
    },
    async deleteInstance(id, worldCount) {
      if (store.instances.sessionActiveFor(id)) throw new Error(STATE_ERROR_COPY.gameRunning(id));
      store.launch.cancelPackCheck(id);
      cancelPackGateFor(id);
      store.packGatePending.delete(id);
      // 取消排队中的新建任务后占位项随之消失，先记下它是不是占位
      const placeholder = store.instances.instance(id).placeholder;
      const doomed = store.raw.tasks.filter((t) => isActiveTask(t) && t.instanceId === id).map((t) => t.id);
      for (const taskId of doomed) store.discardLanding.add(taskId);
      let lagged: IpcError | null = null;
      try {
        await store.queue.cancelInstanceTasks(id);
        // 占位实例的取消没赶上时（安装在宽限期内做完，或取消到达前就失败、留下了未完成的目录），实例已经在盘上，
        // 照样要删；赶上了的，后端已经删掉半成品。重扫一次按盘上的实际情况定
        if (placeholder) await store.fetchInstances();
        if (!placeholder || store.raw.scanned.some((i) => i.id === id)) {
          lagged = await instancesIpc.deleteInstance(id).then(
            () => null,
            (err: unknown) => playRecordsLag(err),
          );
        }
      } finally {
        for (const taskId of doomed) store.discardLanding.delete(taskId);
      }
      const ended = sessionOf(store.raw, id);
      if (ended !== null) store.events.removeSession(ended.taskId);
      store.launch.cancelPackCheck(id);
      cancelPackGateFor(id);
      store.packGatePending.delete(id);
      store.set((raw) => ({ toasts: detachToasts(raw.toasts, id), packEntryHints: omitRecordKey(raw.packEntryHints, id) }));
      // 之后在这个目录里再建同名实例，不能挂上旧实例的排查结论
      forgetBisectOutcome(store.queue.currentGameDir(), id);
      await Promise.all([store.fetchInstances(), store.fetchPins(), store.fetchSettings()]);
      for (const prefix of INSTANCE_SCOPED_RESOURCES) invalidateResources(`${prefix}:${id}`);
      // 资源库的汇总还列着它的截图与包，照旧汇总操作会按不存在的实例被拒
      invalidateResources(RESOURCE_HUB_RESOURCE);
      // 后端随删除清掉了它的游玩记录，日历与洞察不能还算着它；记住它的固定服务器也一并忘掉了
      invalidateResources("play-stats");
      invalidateResources("servers");
      const copy = TOAST_COPY.instanceDeleted(id, worldCount);
      store.pushToast("info", copy.title, copy.body);
      if (lagged !== null) store.instances.playRecordsLagged(id, lagged);
    },
    async renameInstance(id, name) {
      const nameError = instanceNameError(name, store.instances.instanceIds(), id, store.instances.nameOnJavaPath(id));
      if (nameError !== null) throw new Error(nameError);
      // 后端按此刻的快照改名：等它期间切换了目录，迁移也照这一刻的目录来
      const dir = store.queue.currentGameDir();
      const { newId, lagged } = await instancesIpc.renameInstance(id, name).then(
        (outcome): { newId: string; lagged: IpcError | null } => ({ newId: outcome.id, lagged: null }),
        (err: unknown) => {
          const lag = renameLag(err);
          return { newId: renamedTo(lag), lagged: lag };
        },
      );
      store.instances.instanceIdTaken(newId);
      // 游玩记录已迁到新名字下（没跟上的由后端在下一次读时补上）：主页日历按旧 id 找不到实例，会把改了名的说成已删除。
      // 记住它的固定服务器也跟到了新名字下
      invalidateResources("play-stats");
      invalidateResources("servers");
      store.instances.migrateRenamed(id, newId, dir);
      store.launch.dismissRepairedFailure(newId, ["rename_instance"]);
      // 旧名字下的排查结论不跟过去，也不留给之后同名的新实例
      forgetBisectOutcome(dir, id);
      store.queue.scheduleJournal();
      if (lagged !== null && lagged.code === instancesIpc.WORLD_BACKUPS_NOT_MOVED_ERROR_CODE) store.instances.backupsLagged(newId, lagged);
      else if (lagged !== null) store.instances.playRecordsLagged(newId, lagged);
      // 改名已经落盘，之后读不出来不是改名失败：照成功返回，读取的失败按刷新失败另发通知，不说成没改成
      await Promise.all([store.fetchPins(), store.fetchSettings(), store.fetchInstances()]).catch((error: unknown) =>
        store.report(ACTION_ERROR.refreshInstances, error),
      );
      return newId;
    },
    async updateInstanceSettings(id, patch) {
      const saved = await store.instances.queueInstanceSettings(id, async () => {
        const current = instanceSettingsFromDto(await instancesIpc.getInstanceSettings(id));
        return instanceSettingsFromDto(await instancesIpc.setInstanceSettings(id, instanceSettingsToDto({ ...current, ...patch })));
      });
      invalidateResources(`settings:${id}`);
      if ("isolation" in patch) store.instances.workingDirsChanged([id]);
      if (LISTED_INSTANCE_SETTINGS.some((key) => key in patch)) await store.fetchInstances();
      return saved;
    },
    async updateLaunchHooks(id, patch) {
      const saved = await store.instances.queueInstanceSettings(id, async () => {
        const current = await instancesIpc.getLaunchHooks(id);
        return instancesIpc.setLaunchHooks(id, { ...current, ...patch });
      });
      invalidateResources(`settings:${id}:hooks`);
      return saved;
    },
    async importCoverImage(id, slot, path) {
      // 导入也写实例设置：与设置的读改写交错时，读改写拿导入之前读到的设置写回会冲掉新图的文件名，
      // 后端保存后随即清掉这张不再被引用的新图，所以排进同一条链
      const saved = await store.instances.queueInstanceSettings(id, async () => instanceSettingsFromDto(await instancesIpc.importCoverImage(id, slot, path)));
      invalidateResources(`settings:${id}`);
      await store.fetchInstances();
      return saved;
    },
    async setScreenshotAsCover(id, fileName) {
      // 同 importCoverImage：写的是同一份实例设置，排进同一条读改写链
      const saved = await store.instances.queueInstanceSettings(id, async () => instanceSettingsFromDto(await screenshotsIpc.setScreenshotAsCover(id, fileName)));
      invalidateResources(`settings:${id}`);
      await store.fetchInstances();
      return saved;
    },
    async repairInstance(id, opts = {}) {
      if (store.instances.sessionActiveFor(id)) throw new Error(STATE_ERROR_COPY.gameRunning(id));
      store.queue.enqueueRepair(id, opts.launchAfter === true, [], opts.reinstallLoader === true);
    },
    async updateModpack(spec) {
      const id = spec.instanceId;
      if (store.instances.sessionActiveFor(id)) throw new Error(STATE_ERROR_COPY.gameRunning(id));
      const pack = thirdPartyPlain(spec.packName, "project_name");
      const title = TASK_TEXT.modpackUpdateTitle(pack);
      const args = { id, versionId: spec.target.versionId, planDigest: spec.planDigest, confirmed: [...spec.confirmed], choices: spec.choices };
      const detail = TASK_TEXT.modpackUpdateDetail(packVersion(spec.fromVersion), packVersion(spec.target.versionNumber), id);
      store.queue.enqueueModpackSync({ kind: "modpack", title, detail, instanceId: id, spec: { command: UPDATE_MODPACK_COMMAND, args } }, "update");
    },
    async updateSignedPackNow(id, known) {
      return store.launch.runUpdateNow(id, known);
    },
    async rollbackModpack(spec) {
      const id = spec.instanceId;
      if (store.instances.sessionActiveFor(id)) throw new Error(STATE_ERROR_COPY.gameRunning(id));
      const title = TASK_TEXT.modpackRollbackTitle(thirdPartyPlain(spec.packName, "project_name"));
      const args = { id, backupId: spec.backupId, allowUnlisted: spec.allowUnlisted };
      const detail = TASK_TEXT.modpackUpdateDetail(packVersion(spec.fromVersion), packVersion(spec.toVersion), id);
      store.queue.enqueueModpackSync({ kind: "modpack", title, detail, instanceId: id, spec: { command: ROLLBACK_MODPACK_COMMAND, args } }, "rollback");
    },
    async finishModpackUpdate(spec) {
      const id = spec.instanceId;
      if (store.instances.sessionActiveFor(id)) throw new Error(STATE_ERROR_COPY.gameRunning(id));
      const pack = thirdPartyPlain(spec.packName, "project_name");
      const complete = spec.mode === "complete";
      // 中断的种类一并记进参数（后端不读它）：重启后从任务日志恢复的任务据此认出改用配置，见 metaFromSpec
      const taskSpec = { command: FINISH_MODPACK_UPDATE_COMMAND, args: { id, mode: spec.mode, pendingKind: spec.pendingKind } };
      // 改用配置不换版本：做完的照改用配置说，回到中断前的说成回到改用之前，不说成回滚；详情都只写一版，不写成两端相同的「a → a」
      if (spec.pendingKind === "adopt") {
        const title = complete ? TASK_TEXT.modpackAdoptTitle(pack) : TASK_TEXT.modpackAdoptRevertTitle(pack);
        const detail = TASK_TEXT.modpackAdoptDetail(packVersion(complete ? spec.pendingTo : spec.pendingFrom), id);
        store.queue.enqueueModpackSync({ kind: "modpack", title, detail, instanceId: id, spec: taskSpec }, complete ? "adopt" : "adopt_revert");
        return;
      }
      const title = complete ? TASK_TEXT.modpackResumeTitle(pack) : TASK_TEXT.modpackRevertTitle(pack);
      // 继续完成是去往中断时的目标，回到中断前的版本是反过来
      const [from, to] = complete ? [spec.pendingFrom, spec.pendingTo] : [spec.pendingTo, spec.pendingFrom];
      const detail = TASK_TEXT.modpackUpdateDetail(packVersion(from), packVersion(to), id);
      // 完成通知与进度同一个说法：中断的是回滚时继续完成算回滚、回到中断前算更新，不知道中断的是哪种时不分方向
      store.queue.enqueueModpackSync({ kind: "modpack", title, detail, instanceId: id, spec: taskSpec }, finishModpackOp(spec.mode, spec.pendingKind));
    },
    async adoptModpackFiles(spec) {
      const id = spec.instanceId;
      if (store.instances.sessionActiveFor(id)) throw new Error(STATE_ERROR_COPY.gameRunning(id));
      const title = TASK_TEXT.modpackAdoptTitle(thirdPartyPlain(spec.packName, "project_name"));
      const args = { id, paths: [...spec.paths] };
      const detail = TASK_TEXT.modpackAdoptDetail(packVersion(spec.version), id);
      store.queue.enqueueModpackSync({ kind: "modpack", title, detail, instanceId: id, spec: { command: ADOPT_MODPACK_FILES_COMMAND, args } }, "adopt");
    },
    async setModpackFollow(id, level) {
      await modpackSyncIpc.setModpackFollowLevel(id, level);
      invalidateResources(modpackSyncStatusKey(id));
    },
    async clearModpackBackups(id) {
      await modpackSyncIpc.clearModpackBackups(id, "all");
      invalidateResources(modpackSyncStatusKey(id));
      store.pushToast("success", MODPACK_SYNC_COPY.cleared);
    },
    async identifyModpackOrigin(id) {
      if (!(await modpackSyncIpc.identifyModpackOrigin(id))) return;
      // 账本与跟随状态都改写过：卡换成可更新的那张时重新读
      invalidateResources(modpackSyncStatusKey(id));
      await store.fetchInstances();
    },
    async saveInstanceAsTemplate(id) {
      await instancesIpc.saveInstanceAsTemplate(id);
      invalidateResources("template");
      const copy = TOAST_COPY.templateSaved(id);
      store.pushToast("success", copy.title, copy.body);
    },
    async clearTemplate() {
      await instancesIpc.clearTemplate();
      invalidateResources("template");
      store.pushToast("info", TOAST_COPY.templateCleared);
    },
    async applyGameSettings(source, targets, parts) {
      try {
        return await gameSettingsIpc.applyGameSettings(source, [...targets], [...parts]);
      } finally {
        invalidateResources(GAME_SETTINGS_BACKUP_KEY);
      }
    },
    async restoreGameSettings(ids) {
      try {
        // 逐个恢复，遇到失败就停下报出来：后面的实例备份还在，仍可在各自的菜单里恢复
        for (const id of ids) await gameSettingsIpc.restoreGameSettings(id);
      } finally {
        invalidateResources(GAME_SETTINGS_BACKUP_KEY);
      }
    },
    async setGraphicsBackend(id, backend) {
      return gameSettingsIpc.setGraphicsBackend(id, backend);
    },
    async openFolder(target, id = null, world = null) {
      await instancesIpc.openFolder(target, id, world);
    },
    async revealPath(path) {
      await instancesIpc.revealInFolder(path);
    },
    async openExternal(url) {
      const parsed = new URL(url);
      if (parsed.protocol !== "https:" && parsed.protocol !== "http:") throw new Error(`只能打开 http(s) 网址：${url}`);
      // 交给 opener 插件的命令而不是 target="_blank" 的链接：注入脚本接管链接点击时不等结果，打开失败就悄悄没了
      await invoke<void>(OPEN_URL_COMMAND, { url: parsed.href });
    },
    async downloadsFolder() {
      return downloadsFolder();
    },
    async claimBlockedFiles(folder, files) {
      return claimBlockedFiles(folder, files).then(
        (report): ClaimOutcome => {
          // 认领到的可能是整合包本体：之前因为它读不出来的摘要现在读得到了
          if (report.claimed.length > 0) invalidateResources(MODPACK_SUMMARY_RESOURCE);
          return { kind: "report", report };
        },
        (error: unknown): ClaimOutcome => {
          if (isIpcError(error) && error.code === IO_ERROR_CODE) return { kind: "folder_error", message: errorText(error) };
          throw error;
        },
      );
    },
    async claimFromDownloads(files) {
      const report = await claimBlockedFilesFromDownloads(files);
      // 认领到的可能是整合包本体：之前因为它读不出来的摘要现在读得到了
      if (report.claimed.length > 0) invalidateResources(MODPACK_SUMMARY_RESOURCE);
      return report;
    },
    async refreshInstances() {
      await store.fetchInstances();
    },
    async exportDiagnosticBundle(instanceId, dest) {
      // 只读、不改实例：没有要更新的状态，也没有要失效的缓存
      const outcome = await exportDiagnosticBundle(instanceId, dest);
      const copy = DIAG_BUNDLE_COPY.exported(outcome.path, outcome.skipped.length);
      store.pushToast("success", copy.title, copy.body, {
        label: TASK_TOAST.revealAction,
        run: () => store.actions.revealPath(outcome.path),
        errorTitle: ACTION_ERROR.revealExport,
      });
    },
  } satisfies Partial<LauncherActions>;
  return actions;
}
