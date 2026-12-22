import { TASK_TEXT, TASK_TOAST, TOAST_COPY } from "../../copy/flows";
import { STATE_ERROR_COPY } from "../../copy/state-errors";
import { updateVersions } from "../../domain/mod-history";
import type { TaskKind } from "../../domain/types";
import type { InstallableResourceType } from "../../ipc/discover";
import { type IpcError, isIpcError } from "../../ipc/errors";
import { listHistory, rollback as rollbackIpc, rollbackChecks } from "../../ipc/history";
import * as dataPacksIpc from "../../ipc/data-packs";
import * as instancesIpc from "../../ipc/instances";
import * as worldsIpc from "../../ipc/worlds";
import * as localFilesIpc from "../../ipc/local-files";
import * as modsIpc from "../../ipc/mods";
import * as packsIpc from "../../ipc/packs";
import { describeError } from "../errors";
import { invalidate as invalidateResources } from "../resource";
import {
  COPY_WORLDS_COMMAND,
  EXPORT_WORLD_BACKUP_COMMAND,
  findDuplicate,
  IMPORT_WORLDS_COMMAND,
  modFilesBeingUpdated,
  packProjectKey,
  SAVE_RESOURCE_COMMAND,
  SWITCH_ISOLATION_COMMAND,
  UPDATE_JAVA_COMMAND,
} from "../tasks";
import { wordedRollbackCheck } from "../worded-reasons";
import type { LauncherActions } from "./types";
import { WORLD_BACKUPS_RESOURCE, dataPacksKey, batchFailureReason } from "./instance-state";
import type { StoreRuntime } from "./runtime";

export const RESOURCE_KIND: Readonly<Record<InstallableResourceType, TaskKind>> = {
  mod: "mod",
  resource_pack: "resourcepack",
  shader: "shader",
  data_pack: "datapack",
  world: "world",
};

export function createResourceActions(store: StoreRuntime) {
  return {
    // ---- Mod 与资源
    async toggleMod(instanceId, fileName, enabled) {
      store.instances.assertModsEditable(instanceId);
      await modsIpc.setModEnabled(instanceId, fileName, enabled);
      invalidateResources(`mods:${instanceId}`);
    },
    async updateMod(instanceId, fileName) {
      store.instances.assertModsEditable(instanceId);
      const candidate = (await modsIpc.checkUpdates(instanceId)).candidates.find((c) => c.file_name === fileName);
      if (candidate === undefined) throw new Error(`${fileName} 没有可用的更新`);
      store.queue.enqueueUpdate(instanceId, candidate);
    },
    async toggleMods(instanceId, fileNames, enabled) {
      store.instances.assertModsEditable(instanceId);
      const results = await modsIpc.setModsEnabled(instanceId, fileNames, enabled);
      invalidateResources(`mods:${instanceId}`);
      const failed = results.flatMap((r) => (r.status === "error" ? [r.error] : []));
      if (failed.length > 0) {
        store.pushToast("warning", TOAST_COPY.modsToggleFailed(failed.length, enabled), batchFailureReason(failed));
        return results;
      }
      if (enabled) store.pushToast("info", TOAST_COPY.modsEnabled(results.length));
      else {
        const copy = TOAST_COPY.modsDisabled(results.length);
        store.pushToast("info", copy.title, copy.body);
      }
      return results;
    },
    async addLocalMods(instanceId, paths) {
      if (paths.length === 0) throw new Error("添加本地 Mod 至少要有一个文件");
      store.instances.assertModsEditable(instanceId);
      let results: modsIpc.LocalModResult[];
      try {
        results = await modsIpc.addLocalMods(instanceId, paths);
      } finally {
        // 落盘之后写历史失败也是整次报错，文件已经在 mods 里：列表、历史与可更新项不能停在动手之前
        store.instances.modsChanged(instanceId);
      }
      await store.fetchInstances();
      const added = results.flatMap((r) => (r.status === "ok" ? [r.file_name] : []));
      const failed = results.flatMap((r) => (r.status === "error" ? [r.error] : []));
      if (failed.length > 0) store.pushToast("warning", TOAST_COPY.modsAddFailed(added.length, failed.length), batchFailureReason(failed));
      else store.pushToast("success", added.length === 1 ? TOAST_COPY.modAdded(added[0]) : TOAST_COPY.modsAdded(added.length));
    },
    async updateAllMods(instanceId, picked) {
      store.instances.assertModsEditable(instanceId);
      let found: readonly modsIpc.UpdateCandidate[];
      if (picked === undefined) {
        found = (await modsIpc.checkUpdates(instanceId)).candidates;
        if (found.length === 0) {
          store.pushToast("info", TOAST_COPY.allModsLatest);
          return;
        }
      } else {
        if (picked.length === 0) throw new Error("更新预览至少要勾选一个 Mod");
        found = picked;
      }
      // 已有更新任务在换的文件这次不排：检查更新照样会报它们，更新预览开着时勾的也可能已经排上了；
      // 两个任务同时换同一个文件和卷宗，后跑的那个按旧文件名再换一遍
      const busy = modFilesBeingUpdated(store.raw.tasks, instanceId);
      const candidates = found.filter((c) => !busy.has(c.file_name));
      if (candidates.length === 0) {
        const only = found.length === 1 ? found[0] : null;
        const subject = only === null ? TASK_TEXT.updateAllTitle(found.length) : only.title === null ? only.file_name : only.title;
        store.pushToast("info", TASK_TOAST.duplicate(subject).title);
        return;
      }
      // 只有一个可更新时就是单个 Mod 的更新，标题与通知写 Mod 名；多个合成一个任务、一条通知
      if (candidates.length === 1) {
        store.queue.enqueueUpdate(instanceId, candidates[0]);
        return;
      }
      store.queue.enqueue(
        {
          kind: "mod",
          title: TASK_TEXT.updateAllTitle(candidates.length),
          detail: TASK_TEXT.updateAllDetail(instanceId),
          instanceId,
          spec: {
            command: "update_mods",
            args: {
              versionId: instanceId,
              items: candidates.map((c) => ({
                fileName: c.file_name,
                platform: c.latest.platform,
                projectId: c.latest.project_id,
                modVersionId: c.latest.version_id,
                title: c.title === null ? c.file_name : c.title,
                fileSize: c.latest.file_size,
                fromVersionId: c.current_version_id,
              })),
            },
          },
        },
        { type: "updates", instanceId },
        TASK_TEXT.updateAllTitle(candidates.length),
      );
    },
    async removeMod(instanceId, fileName, name) {
      store.instances.assertModsEditable(instanceId);
      try {
        await modsIpc.removeMod(instanceId, fileName);
      } finally {
        // 文件可能已移走、只是卷宗没写成：失败也重读
        store.instances.modsChanged(instanceId);
      }
      await store.fetchInstances();
      store.pushToast("info", TOAST_COPY.modRemoved(name));
    },
    async removeMods(instanceId, files) {
      if (files.length === 0) throw new Error("批量移除至少要有一个 Mod");
      store.instances.assertModsEditable(instanceId);
      const failed: IpcError[] = [];
      try {
        for (const file of files) {
          try {
            await modsIpc.removeMod(instanceId, file.fileName);
          } catch (err) {
            if (!isIpcError(err)) throw err;
            failed.push(err);
          }
        }
      } finally {
        // 中途出了意外也已经删掉了前面几个：列表、历史与可更新项不能停在动手之前
        store.instances.modsChanged(instanceId);
      }
      await store.fetchInstances();
      if (failed.length > 0) store.pushToast("warning", TOAST_COPY.modsRemoveFailed(failed.length), batchFailureReason(failed));
      else store.pushToast("info", TOAST_COPY.modsRemoved(files.length));
    },
    async setResourcePacks(instanceId, enabled) {
      try {
        await packsIpc.setResourcePacks(instanceId, enabled);
      } finally {
        // 失败也重读：后端拒绝时列表退回盘上的状态，界面不停在乐观的那一份上
        store.instances.packsChanged(instanceId);
      }
    },
    async selectShader(instanceId, fileName) {
      try {
        await packsIpc.selectShader(instanceId, fileName);
      } finally {
        store.instances.packsChanged(instanceId);
      }
    },
    async removePack(instanceId, kind, fileName) {
      try {
        await packsIpc.removePack(instanceId, kind, fileName);
      } finally {
        // 失败也重读：文件夹形式的包可能只移走了一部分，找不到文件时列表本来就是旧的
        store.instances.packFilesChanged(instanceId);
      }
      await store.fetchInstances();
      store.pushToast("info", TOAST_COPY.packRemoved(fileName));
    },
    async addLocalPacks(instanceId, paths) {
      if (paths.length === 0) throw new Error("添加本地资源包至少要有一个文件");
      let results: packsIpc.LocalPackResult[];
      try {
        results = await packsIpc.addLocalPacks(instanceId, paths);
      } finally {
        store.instances.packFilesChanged(instanceId);
      }
      await store.fetchInstances();
      const added = results.flatMap((r) => (r.status === "ok" ? [r.file_name] : []));
      const failed = results.flatMap((r) => (r.status === "error" ? [r.error] : []));
      if (failed.length > 0) store.pushToast("warning", TOAST_COPY.packsAddFailed(added.length, failed.length), batchFailureReason(failed));
      else store.pushToast("success", added.length === 1 ? TOAST_COPY.packAdded(added[0]) : TOAST_COPY.packsAdded(added.length));
    },
    async updatePacks(instanceId, origins) {
      const projects = new Map<string, { origin: packsIpc.PackOriginDto; latest: modsIpc.ModVersionInfo }>();
      for (const origin of origins) {
        if (origin.latest === null) throw new Error(`${origin.file_name} 没有可更新到的版本`);
        // 同一工程的几个文件更新到的是同一个版本：后端按设置里指着的认出要换下的旧文件，排一次就够
        const key = packProjectKey(origin.platform, origin.project_id);
        if (!projects.has(key)) projects.set(key, { origin, latest: origin.latest });
      }
      for (const { origin, latest } of projects.values()) store.queue.enqueuePackUpdate(instanceId, origin, latest);
    },
    async repairModDependencies(instanceId, plan) {
      const { targets } = plan;
      if (targets.length === 0) throw new Error("补装计划里没有可重装的要求方");
      store.queue.enqueue(
        {
          kind: "mod",
          title: TASK_TEXT.depRepairTitle,
          detail: TASK_TEXT.depRepairDetail(instanceId, targets.length),
          instanceId,
          spec: {
            command: "install_mods",
            args: {
              versionId: instanceId,
              platform: targets[0].platform,
              projectId: targets[0].project_id,
              depRepair: true,
              items: targets.map((t) => ({
                platform: t.platform,
                projectId: t.project_id,
                modVersionId: t.version_id,
                title: t.title === null ? t.file_name.replace(/\.jar$/i, "") : t.title,
                // 主项已装、不再下载，这一项的下载量就是它缺的前置之和
                fileSize: t.download_bytes,
              })),
            },
          },
        },
        { type: "dep_repair", instanceId, count: targets.length },
        TASK_TEXT.depRepairTitle,
      );
    },
    async setModUpdateHold(instanceId, fileName, name, hold) {
      // 只写卷宗、不碰 jar，所以运行中照常可用；补全在写整个目录，界面已禁用入口，这里是第二道防线
      if (store.instances.instance(instanceId).status === "installing") throw new Error(STATE_ERROR_COPY.completingFiles(instanceId));
      await modsIpc.setModUpdateHold(instanceId, fileName, hold);
      invalidateResources(`mods:${instanceId}`);
      invalidateResources(`mod-updates:${instanceId}`);
      if (hold === null) store.pushToast("info", TOAST_COPY.updateRestored(name));
      else {
        const copy = hold.kind === "pinned" ? TOAST_COPY.versionLocked(name) : TOAST_COPY.updateIgnored(name);
        store.pushToast("info", copy.title, copy.body);
      }
    },
    async setModsLocked(instanceId, targets, locked) {
      if (targets.length === 0) throw new Error("批量锁定或取消锁定至少要有一个 Mod");
      if (store.instances.instance(instanceId).status === "installing") throw new Error(STATE_ERROR_COPY.completingFiles(instanceId));
      const failed: IpcError[] = [];
      try {
        for (const target of targets) {
          try {
            await modsIpc.setModUpdateHold(instanceId, target.fileName, locked ? { kind: "pinned", version_id: target.versionId } : null);
          } catch (err) {
            if (!isIpcError(err)) throw err;
            failed.push(err);
          }
        }
      } finally {
        // 中途出了意外也已经写了前面几个：列表与可更新项不能停在动手之前
        invalidateResources(`mods:${instanceId}`);
        invalidateResources(`mod-updates:${instanceId}`);
      }
      if (failed.length > 0) {
        const title = locked ? TOAST_COPY.modsLockFailed(failed.length) : TOAST_COPY.modsUnlockFailed(failed.length);
        store.pushToast("warning", title, batchFailureReason(failed));
        return;
      }
      if (locked) {
        const copy = TOAST_COPY.modsLocked(targets.length);
        store.pushToast("info", copy.title, copy.body);
      } else store.pushToast("info", TOAST_COPY.modsUnlocked(targets.length));
    },
    async switchModVersion(instanceId, change) {
      store.instances.assertModsEditable(instanceId);
      const to = change.version.version_number;
      store.queue.enqueue(
        {
          kind: "mod",
          title: TASK_TEXT.switchTitle(change.name),
          detail: TASK_TEXT.updateDetail(change.from, to, instanceId),
          instanceId,
          spec: { command: "update_mod", args: { versionId: instanceId, fileName: change.fileName, modVersionId: change.version.version_id } },
        },
        { type: "switch", instanceId, name: change.name, version: to, versionId: change.version.version_id, offerLock: change.offerLock },
        change.name,
      );
    },
    async installResource(spec) {
      const enqueued: string[] = [];
      // 某个实例的安装计划失败不挡其余实例：先把排得上的排上并照常通知，最后再报出没排上的。半路中断的话，
      // 前面已排上的没有通知，后面的不再排，再点安装时前面的又报「已在下载队列里」
      const failures: { instanceId: string; error: unknown }[] = [];
      for (const target of spec.targets) {
        if (spec.resourceType === "mod") {
          const plan = await modsIpc.planInstall(target.instanceId, spec.platform, spec.projectId, target.fileVersionId, target.optional).catch((error: unknown) => {
            failures.push({ instanceId: target.instanceId, error });
            return null;
          });
          if (plan === null) continue;
          const items = plan.items.filter((item) => !item.already_satisfied);
          if (items.length === 0) {
            store.pushToast("info", TASK_TOAST.alreadyInstalled(spec.name, target.instanceId).title);
            continue;
          }
          const task = store.queue.enqueue(
            {
              kind: "mod",
              title: TASK_TEXT.installTitle(spec.name),
              detail: TASK_TEXT.installDetail(target.instanceId, items.length - 1),
              instanceId: target.instanceId,
              spec: {
                command: "install_mods",
                args: {
                  versionId: target.instanceId,
                  platform: spec.platform,
                  projectId: spec.projectId,
                  items: items.map((item, i) => ({
                    platform: item.version.platform,
                    projectId: item.version.project_id,
                    modVersionId: item.version.version_id,
                    title: i === 0 ? spec.name : item.title === null ? item.version.name : item.title,
                    fileSize: item.version.file_size,
                    // 计划写明要换掉旧文件的前置照点名安装处理，其余的不动实例里已有的同一个 Mod
                    asDependency: item.required_by !== null && item.replaces === undefined,
                  })),
                },
              },
            },
            { type: "mods", instanceId: target.instanceId, name: spec.name, dependencies: items.length - 1 },
            spec.name,
          );
          if (task !== null) enqueued.push(target.instanceId);
          continue;
        }
        // 数据包的详情与完成通知写游戏里显示的存档名，不写文件夹名；读不到实例内容时与安装计划失败一样，不挡其余目标
        const worldName =
          target.world === null
            ? null
            : await store.instances.worldDisplayName(target.instanceId, target.world).catch((error: unknown) => {
                failures.push({ instanceId: target.instanceId, error });
                return undefined;
              });
        if (worldName === undefined) continue;
        const task = store.queue.enqueue(
          {
            kind: RESOURCE_KIND[spec.resourceType],
            title: TASK_TEXT.installTitle(spec.name),
            detail: worldName === null ? TASK_TEXT.installDetail(target.instanceId, 0) : TASK_TEXT.installWorldDetail(target.instanceId, worldName),
            instanceId: target.instanceId,
            spec: {
              command: "install_resource",
              args: {
                versionId: target.instanceId,
                resourceType: spec.resourceType,
                world: target.world,
                platform: spec.platform,
                projectId: spec.projectId,
                fileVersionId: target.fileVersionId,
              },
            },
          },
          { type: "resource", instanceId: target.instanceId, resourceType: spec.resourceType, name: spec.name, worldName },
          spec.name,
        );
        if (task !== null) enqueued.push(target.instanceId);
      }
      if (enqueued.length > 0) {
        // 数据包一个存档一个任务，几个任务可能都在同一个实例里
        const copy = spec.resourceType === "data_pack" && enqueued.length > 1 ? TASK_TOAST.enqueuedWorlds(spec.name, enqueued.length) : TASK_TOAST.enqueued(spec.name, enqueued);
        store.pushToast("info", copy.title, copy.body);
      }
      // 只有一个没排上时原样抛出它的错误，错误码与联网判定照旧；几个时合成一句，逐个写明实例与原因
      if (failures.length === 1) throw failures[0].error;
      if (failures.length > 1) {
        throw new Error(STATE_ERROR_COPY.enqueueFailed(failures.map((f) => ({ instance: f.instanceId, reason: describeError(f.error) }))));
      }
    },
    async saveResourceFile(spec) {
      const task = store.queue.enqueue(
        {
          kind: RESOURCE_KIND[spec.resourceType],
          title: TASK_TEXT.saveTitle(spec.name),
          detail: TASK_TEXT.saveDetail(spec.folder),
          instanceId: null,
          spec: { command: SAVE_RESOURCE_COMMAND, args: { folder: spec.folder, platform: spec.platform, projectId: spec.projectId, fileVersionId: spec.fileVersionId } },
        },
        { type: "saved" },
        spec.name,
      );
      if (task === null) return;
      const copy = TASK_TOAST.saveEnqueued(spec.name, spec.folder);
      store.pushToast("info", copy.title, copy.body);
    },
    async rollback(instanceId, eventId) {
      store.instances.assertModsEditable(instanceId);
      const found = (await rollbackChecks(instanceId)).find((c) => c.event_id === eventId);
      if (found === undefined) throw new Error(`变更历史里没有事件 ${eventId}`);
      const check = wordedRollbackCheck(found);
      if (!check.can_rollback) {
        store.pushToast("warning", TOAST_COPY.cannotRollback, check.reason === null ? undefined : check.reason);
        return;
      }
      const event = (await listHistory(instanceId)).find((e) => e.id === eventId);
      await rollbackIpc(instanceId, eventId);
      store.instances.modsChanged(instanceId);
      if (event !== undefined && event.kind === "update") {
        const name = event.title === null ? event.file_name : event.title;
        const { from, to } = updateVersions(event);
        const copy = TOAST_COPY.rolledBack(name, from, to);
        store.pushToast("success", copy.title, copy.body);
      }
    },
    async installJava(major, opts = {}) {
      store.queue.enqueue(
        {
          kind: "java",
          title: TASK_TEXT.javaTitle(major),
          detail: TASK_TEXT.javaDetailPending,
          instanceId: null,
          spec: { command: "install_java", args: { requiredMajor: major } },
        },
        {
          type: "java",
          major,
          launchAfter: opts.launchAfter === undefined ? null : opts.launchAfter,
          pinFor: opts.pinFor === undefined ? null : opts.pinFor,
        },
        `Java ${major}`,
      );
    },
    async updateJava(major, opts = {}) {
      const auto = opts.auto === true;
      const spec = { command: UPDATE_JAVA_COMMAND, args: { requiredMajor: major } };
      // 后台到点时这一版可能已被玩家手动排上：那是同一件事，不算重复提交
      if (auto && findDuplicate(store.raw.tasks, spec) !== undefined) return;
      store.queue.enqueue(
        { kind: "java", title: TASK_TEXT.javaUpdateTitle(major), detail: TASK_TEXT.javaUpdateDetailPending, instanceId: null, spec },
        { type: "java_update", major, auto },
        `Java ${major}`,
      );
    },

    // ---- 存档备份
    async backupWorld(instanceId, world, name) {
      if (store.instances.sessionActiveFor(instanceId)) throw new Error(STATE_ERROR_COPY.gameRunningBackup(instanceId));
      const task = store.queue.enqueueWorld(instanceId, world, name, "backup", { command: "backup_world", args: { id: instanceId, world } });
      if (task === null) return;
      const copy = TASK_TOAST.backupStarted(name);
      store.pushToast("info", copy.title, copy.body);
    },
    async restoreWorldBackup(instanceId, world, name, file) {
      if (store.instances.sessionActiveFor(instanceId)) throw new Error(STATE_ERROR_COPY.gameRunningRestore(instanceId));
      store.queue.enqueueWorld(instanceId, world, name, "restore", { command: "restore_world_backup", args: { id: instanceId, world, file } });
    },
    async recoverWorld(instanceId, source, world, name, file) {
      if (store.instances.sessionActiveFor(instanceId)) throw new Error(STATE_ERROR_COPY.gameRunningRestore(instanceId));
      store.queue.enqueueWorld(instanceId, world, name, "restore", { command: "restore_world_backup", args: { id: instanceId, world, file, source } });
    },
    async exportWorld(instanceId, world, name, dest) {
      if (store.instances.sessionActiveFor(instanceId)) throw new Error(STATE_ERROR_COPY.gameRunningExport(instanceId));
      store.queue.enqueueWorld(instanceId, world, name, "export", { command: "export_world", args: { id: instanceId, world, dest } });
    },
    async exportWorldBackup(source, world, name, file, dest) {
      // 来源 id 取自备份文件夹名，大小写可能与实例不同；任务按实例自己的写法挂上去，改名、删除与「查看实例」才认得出
      const owner = source.scope === "shared" ? null : (store.raw.scanned.find((i) => i.id.toLowerCase() === source.id.toLowerCase())?.id ?? source.id);
      const title = TASK_TEXT.exportWorldTitle(name);
      store.queue.enqueue(
        {
          kind: "world_backup",
          title,
          detail: owner === null ? TASK_TEXT.sharedSavesDetail : TASK_TEXT.backupDetail(owner),
          instanceId: owner,
          spec: { command: EXPORT_WORLD_BACKUP_COMMAND, args: { source, world, file, destination: dest } },
        },
        { type: "world_backup_export", name },
        title,
      );
    },
    async findImportableWorlds(source) {
      return worldsIpc.findImportableWorlds(source);
    },
    async identifyLocalFile(path) {
      return localFilesIpc.identifyLocalFile(path);
    },
    async importWorlds(instanceId, source, worlds) {
      if (store.instances.sessionActiveFor(instanceId)) throw new Error(STATE_ERROR_COPY.gameRunningImportWorlds(instanceId));
      const names = worlds.map((w) => w.name);
      const title = TASK_TEXT.importWorldsTitle(names);
      store.queue.enqueue(
        {
          kind: "world_import",
          title,
          detail: TASK_TEXT.backupDetail(instanceId),
          instanceId,
          spec: { command: IMPORT_WORLDS_COMMAND, args: { id: instanceId, source, worlds: worlds.map((w) => w.path) } },
        },
        { type: "worlds", instanceId, target: instanceId, names, op: "import" },
        title,
      );
    },
    async copyWorlds(instanceId, worlds, target) {
      if (store.instances.sessionActiveFor(instanceId)) throw new Error(STATE_ERROR_COPY.gameRunningCopyWorlds(instanceId));
      if (store.instances.sessionActiveFor(target)) throw new Error(STATE_ERROR_COPY.gameRunningCopyWorlds(target));
      const names = worlds.map((w) => w.name);
      const title = TASK_TEXT.copyWorldsTitle(names);
      store.queue.enqueue(
        {
          kind: "world_copy",
          title,
          detail: TASK_TEXT.copyWorldsDetail(instanceId, target),
          instanceId,
          spec: { command: COPY_WORLDS_COMMAND, args: { id: instanceId, worlds: worlds.map((w) => w.dir), target } },
        },
        { type: "worlds", instanceId, target, names, op: "copy" },
        title,
      );
    },
    async switchIsolation(instanceId, isolation, worlds, carrySettings) {
      if (store.instances.sessionActiveFor(instanceId)) throw new Error(STATE_ERROR_COPY.gameRunningSwitchIsolation(instanceId));
      const names = worlds.map((w) => w.name);
      const title = TASK_TEXT.switchIsolationTitle;
      store.queue.enqueue(
        {
          kind: "world_copy",
          title,
          detail: TASK_TEXT.backupDetail(instanceId),
          instanceId,
          spec: { command: SWITCH_ISOLATION_COMMAND, args: { id: instanceId, isolation, worlds: worlds.map((w) => w.dir), carrySettings } },
        },
        { type: "worlds", instanceId, target: instanceId, names, op: "isolate" },
        title,
      );
    },
    async renameWorld(instanceId, world, name) {
      await worldsIpc.renameWorld(instanceId, world, name);
      invalidateResources(`content:${instanceId}`);
    },
    async trashWorld(instanceId, world, name) {
      await worldsIpc.trashWorld(instanceId, world);
      invalidateResources(`content:${instanceId}`);
      store.pushToast("info", TOAST_COPY.worldTrashed(name).title);
    },
    async deleteWorldBackup(instanceId, world, file) {
      await instancesIpc.deleteWorldBackup(instanceId, world, file);
      invalidateResources(WORLD_BACKUPS_RESOURCE);
      store.pushToast("info", TOAST_COPY.backupDeleted.title, TOAST_COPY.backupDeleted.body);
    },
    async listWorldBackups(instanceId, world) {
      return instancesIpc.listWorldBackups(instanceId, world);
    },
    async listRecoverableWorlds(instanceId) {
      return instancesIpc.listRecoverableWorlds(instanceId);
    },
    async listDataPacks(instanceId, world) {
      return dataPacksIpc.listDataPacks(instanceId, world);
    },
    async addDataPacks(instanceId, world, paths) {
      const names = await dataPacksIpc.addDataPacks(instanceId, world, paths);
      invalidateResources(`content:${instanceId}`);
      invalidateResources("match");
      return names;
    },
    async trashDataPack(instanceId, world, fileName) {
      await dataPacksIpc.trashDataPack(instanceId, world, fileName);
      invalidateResources(`content:${instanceId}`);
      invalidateResources("match");
    },
    async setDataPackEnabled(instanceId, world, fileName, enabled) {
      await dataPacksIpc.setDataPackEnabled(instanceId, world, fileName, enabled);
      invalidateResources(dataPacksKey(instanceId, world));
    },
    async checkDataPackUpdates(instanceId, world) {
      return dataPacksIpc.checkDataPackUpdates(instanceId, world);
    },
  } satisfies Partial<LauncherActions>;
}
