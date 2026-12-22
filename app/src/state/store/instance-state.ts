import { ACTION_ERROR, LOADER_NAME, TASK_TEXT, TOAST_COPY } from "../../copy/flows";
import { STATE_ERROR_COPY } from "../../copy/state-errors";
import type { InstanceSummary } from "../../domain/adapt";
import { sameGameDir } from "../../domain/paths";
import type { Task } from "../../domain/types";
import { type IpcError, isIpcError } from "../../ipc/errors";
import * as instancesIpc from "../../ipc/instances";
import { ADOPT_MODPACK_FILES_COMMAND, FINISH_MODPACK_UPDATE_COMMAND, ROLLBACK_MODPACK_COMMAND, UPDATE_MODPACK_COMMAND } from "../../ipc/modpack-sync";
import { itemFailureReason } from "../errors";
import type { LoginState } from "../login";
import { renamePackGatePrompt } from "../pack-gate";
import { LAUNCHER_SETTINGS_RESOURCE } from "../queries/foreign";
import { GAME_SETTINGS_BACKUP_KEY } from "../queries/game-settings";
import { MODPACK_ADOPTABLE_RESOURCE, MODPACK_HISTORY_RESOURCE, MODPACK_PLAN_RESOURCE, MODPACK_VERSIONS_RESOURCE } from "../queries/modpack";
import { MODPACK_SYNC_STATUS_RESOURCE, MODPACK_UPDATE_RESOURCE } from "../queries/modpack-follow";
import { SIGNED_STATUS_RESOURCE } from "../queries/pack-signed-card";
import { RESOURCE_HUB_RESOURCE } from "../queries/resource-hub";
import { invalidate as invalidateResources, resources } from "../resource";
import { activeSession } from "../selectors";
import {
  CLONE_TASK_COMMAND,
  COPY_WORLDS_COMMAND,
  EXPORT_WORLD_BACKUP_COMMAND,
  IMPORT_WORLDS_COMMAND,
  inGameDir,
  isActiveTask,
  MOVE_TASK_COMMAND,
  movingKeys,
  SUBSCRIBE_SIGNED_COMMAND,
  SWITCH_ISOLATION_COMMAND,
  UPGRADE_TASK_COMMAND,
} from "../tasks";
import { retargetToasts } from "../toasts";
import type { CreationMeta } from "./derived";
import { type TaskMeta, addsLoaderTask, metaFromSpec } from "./task-spec";
import type { StoreRuntime } from "./runtime";

/** 存档备份列表的查询 key：world-backups:<实例 id>:<存档文件夹名>。共用存档的几个实例看到同一份，失效时按前缀整个失效。 */
export const WORLD_BACKUPS_RESOURCE = "world-backups";

/** 复制与升级的按需数据（见 queries/clone-upgrade）：<前缀>:<实例 id>…。 */
const CLONE_PREVIEW_RESOURCE = "clone-preview";
const UPGRADE_PREVIEW_RESOURCE = "upgrade-preview";
export const UPGRADE_RECORD_RESOURCE = "upgrade-record";

/** 游戏目录列表的查询 key（见 queries/catalog）。按前缀失效，连带发现与检查的条目。 */
export const GAME_DIRS_RESOURCE = "game-dirs";

export function worldBackupsKey(instanceId: string, world: string): string {
  return `${WORLD_BACKUPS_RESOURCE}:${instanceId}:${world}`;
}

/**
 * 实例能找回的存档：与各存档的备份表同一个前缀，备份、恢复、删除备份后一起失效。末段的 * 不会是存档文件夹名
 * （Windows 文件名不许有它），只失效这一份时不会带上这个实例各存档的备份表。
 */
export function recoverableWorldsKey(instanceId: string): string {
  return `${WORLD_BACKUPS_RESOURCE}:${instanceId}:*`;
}

/**
 * 存档里的数据包列表的查询 key：挂在实例内容（content:<实例 id>）底下，实例内容失效（装完数据包、存档变了）时一起重取，
 * 换游戏目录、实例 id 落到新实例上时与实例内容一起丢掉。
 */
export function dataPacksKey(instanceId: string, world: string): string {
  return `content:${instanceId}:datapacks:${world}`;
}

// ---------------------------------------------------------------- 改名

/**
 * 命令参数里指向实例的那一项：失败任务重试时按它重新调用命令。install_version 是要建的名字：新建失败留下的半成品改了名，
 * 重试按这个名字认出半成品改排补全，不跟过去的话会在旧名字下再装一份，半成品一直留着。
 */
const INSTANCE_ARG: Readonly<Record<string, string>> = {
  install_version: "targetName",
  // 失败的导入留下半成品时才改得到名字：任务跟着实例走，半成品占着名字时后端拒绝，玩家删掉它再导入，不在旧名字下悄悄再来一份
  install_modpack: "name",
  repair_instance: "id",
  install_mod: "versionId",
  install_mods: "versionId",
  install_resource: "versionId",
  update_mod: "versionId",
  update_mods: "versionId",
  backup_world: "id",
  export_world: "id",
  restore_world_backup: "id",
  [IMPORT_WORLDS_COMMAND]: "id",
  [COPY_WORLDS_COMMAND]: "id",
  [SWITCH_ISOLATION_COMMAND]: "id",
  export_modpack: "id",
  move_instance: "id",
  [UPDATE_MODPACK_COMMAND]: "id",
  [ROLLBACK_MODPACK_COMMAND]: "id",
  [FINISH_MODPACK_UPDATE_COMMAND]: "id",
  [ADOPT_MODPACK_FILES_COMMAND]: "id",
  // 与 install_modpack 同理
  import_foreign_instance: "name",
  [SUBSCRIBE_SIGNED_COMMAND]: "name",
  clone_instance: "id",
  upgrade_instance: "id",
};

/**
 * 换游戏目录后要重取的按需数据：实例 id 只在一个游戏目录里唯一，同名实例换了目录就是另一个；游玩统计按游戏目录分开记；
 * 多人游戏列表读的是该目录下的 servers.dat；PCL、HMCL 版本设置的预览读的是该目录下的各实例，留着旧目录的预览再写入，
 * 会按旧目录看到的结果写进新目录的同名实例。
 */
export const GAME_DIR_SCOPED_RESOURCES = [
  "mods",
  "content",
  "settings",
  "history",
  "crash",
  "log",
  "mod-updates",
  "mod-changelog",
  "pack-updates",
  "plan",
  "match",
  "installed-sources",
  "memory-advice",
  "play-stats",
  "servers:known",
  "resource-hub",
  WORLD_BACKUPS_RESOURCE,
  MODPACK_UPDATE_RESOURCE,
  MODPACK_SYNC_STATUS_RESOURCE,
  SIGNED_STATUS_RESOURCE,
  MODPACK_VERSIONS_RESOURCE,
  MODPACK_PLAN_RESOURCE,
  MODPACK_HISTORY_RESOURCE,
  MODPACK_ADOPTABLE_RESOURCE,
  LAUNCHER_SETTINGS_RESOURCE,
  UPGRADE_RECORD_RESOURCE,
] as const;

/**
 * key 里带实例 id 的按需数据（<前缀>:<实例 id>…）。实例删除、改名后原 id 下没人订阅的条目还留在缓存里，之后再有实例
 * 用上这个 id（新建、导入同名实例，或把别的实例改成这个名字）时一订阅就直接拿到前一个实例的 Mod、设置、日志与安装计划，
 * 所以 id 一落到新实例上就丢掉它们。不在改名当时丢原 id 的：改名发起的页面那一刻还订阅着原 id，失效会让它按已经不在的
 * 实例重取、在缓存里留下一条报错。
 */
export const INSTANCE_SCOPED_RESOURCES = [
  "mods",
  "content",
  "history",
  "crash",
  "log",
  "settings",
  "mod-updates",
  "mod-changelog",
  "pack-updates",
  "plan",
  "memory-advice",
  WORLD_BACKUPS_RESOURCE,
  MODPACK_UPDATE_RESOURCE,
  MODPACK_SYNC_STATUS_RESOURCE,
  SIGNED_STATUS_RESOURCE,
  MODPACK_VERSIONS_RESOURCE,
  MODPACK_PLAN_RESOURCE,
  MODPACK_HISTORY_RESOURCE,
  MODPACK_ADOPTABLE_RESOURCE,
  CLONE_PREVIEW_RESOURCE,
  UPGRADE_PREVIEW_RESOURCE,
  UPGRADE_RECORD_RESOURCE,
] as const;

/** 按实例的 Mod 算出来的按需数据（<前缀>:<实例 id>…）：Mod 变了、mods 目录换了都要重读。 */
const MOD_RESOURCES = ["mods", "history", "mod-updates", "plan", "memory-advice", MODPACK_SYNC_STATUS_RESOURCE, SIGNED_STATUS_RESOURCE] as const;

/** 批量动作里失败几项的通知正文：后端给的原因只有一种时照写原文，不止一种时不挑一条代表全部。 */
export function batchFailureReason(errors: readonly { code: string; message: string; detail?: unknown }[]): string {
  const distinct = [...new Set(errors.map(itemFailureReason))];
  if (distinct.length === 0) throw new Error("没有失败项却要写失败原因");
  return distinct.length === 1 ? distinct[0] : TOAST_COPY.mixedReasons;
}

/**
 * 改名、删除只差游玩记录没跟上时命令以这个码拒绝：目录、侧栏固定与当前选中都已改好，照成功处理再提示；
 * 没改成的记录由后端记着，之后读写游玩记录时补上。其余错误照常冒泡。
 */
export function playRecordsLag(err: unknown): IpcError {
  if (isIpcError(err) && err.code === instancesIpc.PLAY_RECORDS_FAILED_ERROR_CODE) return err;
  throw err;
}

/**
 * 改名只差游玩记录或存档备份没跟上时命令以这两个码之一拒绝：目录、侧栏固定与当前选中都已改好，照成功处理再分别提示。
 * 两样都没跟上时后端报的是游玩记录那一个。其余错误照常冒泡。
 */
export function renameLag(err: unknown): IpcError {
  if (isIpcError(err) && (err.code === instancesIpc.PLAY_RECORDS_FAILED_ERROR_CODE || err.code === instancesIpc.WORLD_BACKUPS_NOT_MOVED_ERROR_CODE)) return err;
  throw err;
}

/** world_backups_not_moved 的 detail.path：留在旧名下的备份目录。缺了就是契约被破坏。 */
function strandedBackups(err: IpcError): string {
  const detail = err.detail;
  if (typeof detail === "object" && detail !== null && "path" in detail && typeof detail.path === "string") return detail.path;
  throw new Error(`改名报 ${err.code} 却没给出 detail.path：${err.message}`);
}

/** 改名报 play_records_failed 或 world_backups_not_moved 时的 detail.renamed_to：改名已落盘后的新 id。缺了就是契约被破坏。 */
export function renamedTo(err: IpcError): string {
  const detail = err.detail;
  if (typeof detail === "object" && detail !== null && "renamed_to" in detail && typeof detail.renamed_to === "string") return detail.renamed_to;
  throw new Error(`改名报 ${err.code} 却没给出 detail.renamed_to：${err.message}`);
}

/**
 * 实例改名后任务里的实例 id 一并换掉：任务行的「查看实例」、重试时重新调用的命令参数都要指向新名字，行上写的实例名也一样。
 * 后端拒绝的是正占着实例的任务，这里换的是还没开始的（排队中）与已结束的（失败的可以重试）。
 * 标题只有补全、移动、复制与升级任务写的是实例：别的写 Mod 或存档名，存档与实例同名时也不能跟着改。
 */
function renamedTitle(task: Task, to: string): string {
  if (task.spec.command === MOVE_TASK_COMMAND) return TASK_TEXT.moveTitle(to);
  if (task.spec.command === CLONE_TASK_COMMAND) return TASK_TEXT.cloneTitle(to);
  if (task.spec.command === UPGRADE_TASK_COMMAND) return addsLoaderTask(task) ? addLoaderTitle(task, to) : TASK_TEXT.upgradeTitle(to);
  if (task.spec.command !== "repair_instance") return task.title;
  return task.spec.args.reinstallLoader === true ? TASK_TEXT.reinstallLoaderTitle(to) : TASK_TEXT.repairTitle(to);
}

/** 「安装加载器」发起的升级任务的标题：装的是哪个加载器从参数的目标里读。 */
function addLoaderTitle(task: Task, instance: string): string {
  const meta = metaFromSpec(task);
  if (meta === null || meta.type !== "upgrade" || meta.loader === "vanilla") throw new Error(`任务 ${task.id} 标着安装加载器，目标里却没有加载器`);
  return TASK_TEXT.addLoaderTitle(instance, LOADER_NAME[meta.loader]);
}

function renamedTask(task: Task, from: string, to: string): Task {
  // 复制存档另按 target 指着目标实例（可以就是自己）：目标改了名，重试要复制进新名字，不能落到旧名字（之后可能是另一个实例）上
  const retargeted =
    task.spec.command === COPY_WORLDS_COMMAND && task.spec.args.target === from
      ? { ...task, detail: TASK_TEXT.renamedDetail(task.detail, from, to), spec: { ...task.spec, args: { ...task.spec.args, target: to } } }
      : recoversFrom(task, from)
        ? { ...task, spec: { ...task.spec, args: { ...task.spec.args, source: { scope: "instance", id: to } satisfies instancesIpc.WorldSourceDto } } }
        : task;
  if (retargeted.instanceId !== from) return retargeted;
  const title = renamedTitle(retargeted, to);
  return { ...retargeted, instanceId: to, title, detail: TASK_TEXT.renamedDetail(retargeted.detail, from, to), spec: { ...retargeted.spec, args: renamedArgs(retargeted.spec, from, to) } };
}

/**
 * 任务是不是从这个实例的备份里找回存档：任务挂在恢复到的那个实例上，来源另写在 source 里，来源改名后备份挪到了新名字下。
 * 来源 id 取自备份文件夹名，大小写可能与实例不同。
 */
function recoversFrom({ spec }: Task, instanceId: string): boolean {
  if (spec.command !== "restore_world_backup" || spec.args.source === undefined) return false;
  const source = spec.args.source as instancesIpc.WorldSourceDto;
  return source.scope === "instance" && source.id.toLowerCase() === instanceId.toLowerCase();
}

/** 挂在改名实例上的任务的命令参数。备份随实例改名挪到新名字下：导出备份的来源跟着换，否则重试时在旧名字下找不到那一份。 */
function renamedArgs({ command, args }: Task["spec"], from: string, to: string): Record<string, unknown> {
  if (command === EXPORT_WORLD_BACKUP_COMMAND) return { ...args, source: { scope: "instance", id: to } satisfies instancesIpc.WorldSourceDto };
  const key = INSTANCE_ARG[command];
  return key !== undefined && args[key] === from ? { ...args, [key]: to } : args;
}

/** 入队上下文里指向实例的字段：落地时的失效、通知文案与装好后的启动、固定都按它走。 */
function renamedMeta(meta: TaskMeta, from: string, to: string): TaskMeta {
  const swap = (value: string | null) => (value === from ? to : value);
  switch (meta.type) {
    case "mods":
    case "starter":
    case "dep_repair":
    case "resource":
    case "update":
    case "switch":
    case "updates":
    case "world":
    case "move":
    case "modpack_update":
    case "clone":
    case "upgrade":
      return meta.instanceId === from ? { ...meta, instanceId: to } : meta;
    case "java":
      return meta.launchAfter === from || meta.pinFor === from ? { ...meta, launchAfter: swap(meta.launchAfter), pinFor: swap(meta.pinFor) } : meta;
    case "worlds":
      return meta.instanceId === from || meta.target === from ? { ...meta, instanceId: meta.instanceId === from ? to : meta.instanceId, target: meta.target === from ? to : meta.target } : meta;
    case "create":
    case "modpack":
      return meta.name === from ? { ...meta, name: to } : meta;
    case "repair":
    case "export":
    case "world_backup_export":
    case "saved":
    case "java_update":
      return meta;
  }
}

/** 等登录后继续的启动挂在实例上：改名在弹窗开着时落盘的话，登录后要启动的是新名字。 */
function renamedLogin(login: LoginState | null, from: string, to: string): LoginState | null {
  if (login === null || login.intent.kind !== "launch" || login.intent.instanceId !== from) return login;
  return { ...login, intent: { ...login.intent, instanceId: to } };
}

function renameRecordKey<T>(record: Readonly<Record<string, T>>, from: string, to: string): Readonly<Record<string, T>> {
  if (!(from in record)) return record;
  const { [from]: moved, ...rest } = record;
  return { ...rest, [to]: moved };
}

export function omitRecordKey<T>(record: Readonly<Record<string, T>>, key: string): Readonly<Record<string, T>> {
  if (!(key in record)) return record;
  const { [key]: _removed, ...rest } = record;
  return rest;
}

export function createInstanceState(store: StoreRuntime) {
  let renameSeq = 0;
  /**
   * 侧栏固定的读改写同样排成一条链：每一次都按 raw.pins 算出整份新列表写回，前一次还没写完时读到的是旧列表，
   * 两次固定、或装好的新实例落地自动固定撞上用户取消固定，后写的会把先写的那一项冲掉。
   */
  let sidebarPinChain: Promise<void> = Promise.resolve();
  /**
   * 实例设置只能整份写入，改一项要先读出整份再写回。设置页连着改两项（或装好的 Java 落地固定、崩溃页一键调内存撞上
   * 用户在改设置）时，两次都读到改前的那份，后写的会把先写的那一项冲回去。所以同一实例（键不分大小写）的读改写排成一条链。
   */
  const settingsChains = new Map<string, Promise<void>>();

  // ---------------------------------------------------------------- 查询辅助

  function instance(id: string): InstanceSummary {
    const found = store.getState().instances.find((i) => i.id === id);
    if (found === undefined) throw new Error(`实例 ${id} 不存在`);
    return found;
  }

  function instanceIds(): string[] {
    return store.getState().instances.map((i) => i.id);
  }

  /**
   * 实例的名字是否落在启动时交给 Java 的路径上：改名、复制出来的名字据此拦不拦 Java 读不了的字符。
   * 列表里还没有它（失败的新建留下的半成品、没重扫到）时这里不拦，由后端照盘上的布局判。
   */
  function nameOnJavaPath(id: string): boolean {
    const found = store.getState().instances.find((i) => i.id === id);
    return found !== undefined && found.nameOnJavaPath;
  }

  /** 正在移到别的游戏目录的实例（见 movingKeys），按派生后的实例列表取：排着的移动任务也算。 */
  function movingInstances(): Set<string> {
    return movingKeys(store.getState().instances);
  }

  function sessionActiveFor(instanceId: string): boolean {
    return activeSession(store.raw, instanceId) !== null;
  }

  /**
   * 实例里的 Mod 变了：该实例的列表、历史、可更新项与安装计划失效。发现页的落位矩阵按「装没装、装的哪一版」判定可装与否，
   * 它的 key 按工程而不是按实例划分，装上的前置也会改变别的工程的判定，所以整个 match 前缀一起失效。
   * 「已安装到 n 个实例」一次读全部实例的已装来源，同样整个前缀失效。自动内存按启用的 Mod 估算，内存建议跟着失效。
   * 整合包状态里记着整合包带来的 Mod 有没有被单独改过（Mod 页据此标注），也要重读。
   * 不隔离的实例共用同一个 mods 目录，别的不隔离实例的这几份同样过时。换游戏目录之后才落地的任务，实例不在当前列表里，
   * 只失效它自己的。
   */
  function modsChanged(instanceId: string): void {
    const listed = store.getState().instances.some((i) => i.id === instanceId);
    for (const id of listed ? sharingPackFolders(instanceId) : [instanceId]) {
      for (const prefix of MOD_RESOURCES) invalidateResources(`${prefix}:${id}`);
    }
    invalidateResources("match");
    invalidateResources("installed-sources");
  }

  /**
   * 实例的版本隔离变了，工作目录可能换到另一个文件夹：文件没有动，但 Mod、资源包、光影、存档、截图与按它们算的结论从此读的都是
   * 新位置，存档备份与应用游戏设置前的备份也按工作目录分开记。只失效这些实例自己的，留在原处的实例看到的不变；按全部实例
   * 汇总的（发现页的判定、资源库）整份重读。
   */
  function workingDirsChanged(instanceIds: readonly string[]): void {
    if (instanceIds.length === 0) return;
    for (const id of instanceIds) {
      for (const prefix of [...MOD_RESOURCES, "content", "pack-updates", GAME_SETTINGS_BACKUP_KEY, WORLD_BACKUPS_RESOURCE]) invalidateResources(`${prefix}:${id}`);
    }
    invalidateResources("match");
    invalidateResources("installed-sources");
    invalidateResources(RESOURCE_HUB_RESOURCE);
  }

  /**
   * 实例的资源包或光影变了：资源与存档列表失效。不隔离的实例共用同一个工作目录（同一份 options.txt、同一个资源包文件夹），
   * 别的不隔离实例的列表也跟着变。资源库汇总了全部实例的包与启用状态，它的保存又按勾选整组写回，留着旧汇总会把刚移除的包装回去。
   */
  function packsChanged(instanceId: string): void {
    for (const id of sharingPackFolders(instanceId)) invalidateResources(`content:${id}`);
    invalidateResources(`${RESOURCE_HUB_RESOURCE}:packs`);
  }

  /**
   * 资源包或光影文件夹里的文件变了（装、更新、移除、添加）：资源与存档列表失效，平台来源与可更新项也要重查。启停与排序
   * 只改设置，不走这里：重查要算全部包的哈希、问平台。
   */
  function packFilesChanged(instanceId: string): void {
    packsChanged(instanceId);
    for (const id of sharingPackFolders(instanceId)) invalidateResources(`pack-updates:${id}`);
  }

  /** 与 instanceId 共用资源包与光影文件夹的实例，含它自己：不隔离的实例共用同一个工作目录。 */
  function sharingPackFolders(instanceId: string): string[] {
    if (instance(instanceId).isolated !== false) return [instanceId];
    return [instanceId, ...store.getState().instances.filter((other) => other.id !== instanceId && other.isolated === false).map((other) => other.id)];
  }

  /**
   * 实例升级过、升级被退回或回滚过：游戏版本、加载器、Mod 与历史都可能变了。Mod 一族照 modsChanged 失效，资源与存档列表、
   * 资源包与光影的可更新项（按游戏版本挑）、升级记录与升级预检也一并失效。就地升级开工前给每个存档写了一份手动备份，无论升级
   * 成败都已在盘上，存档备份列表同样失效。升到按全局档位不再隔离的版本时后端把实例的隔离设为开启，实例设置跟着重读，
   * 按工作目录汇总的资源库也重读。
   */
  function upgradeChanged(instanceId: string): void {
    modsChanged(instanceId);
    for (const prefix of ["content", "pack-updates", "settings", UPGRADE_RECORD_RESOURCE, UPGRADE_PREVIEW_RESOURCE]) invalidateResources(`${prefix}:${instanceId}`);
    invalidateResources(WORLD_BACKUPS_RESOURCE);
    invalidateResources(RESOURCE_HUB_RESOURCE);
  }

  /** 改名已照成功落地，只差存档备份没挪过来：原因留在控制台，提示备份还在哪里，给出打开那个文件夹。 */
  function backupsLagged(name: string, err: IpcError): void {
    const path = strandedBackups(err);
    console.warn(err.message, err.detail);
    const copy = TOAST_COPY.backupsNotMoved(name, path);
    store.pushToast("warning", copy.title, copy.body, { label: TOAST_COPY.openFolderAction, run: () => store.actions.revealPath(path), errorTitle: ACTION_ERROR.openFolder });
  }

  /** 改名、删除已照成功落地，只差游玩记录：原因留在控制台，提示玩家记录之后会补上。 */
  function playRecordsLagged(name: string, err: IpcError): void {
    console.warn(err.message, err.detail);
    const copy = TOAST_COPY.playRecordsLagging(name);
    store.pushToast("warning", copy.title, copy.body);
  }

  /**
   * 存档在游戏里显示的名字（level.dat 里的名字）。与实例页、发现页的存档列表读同一份实例内容，多数时候已在缓存里。
   * level.dat 读不出名字时界面一向写文件夹名；列表里已没有这个存档时也写文件夹名，存档不在由安装本身报出。
   */
  async function worldDisplayName(instanceId: string, dir: string): Promise<string> {
    const content = await resources.read(`content:${instanceId}`, () => instancesIpc.listInstanceContent(instanceId));
    const found = content.worlds.find((w) => w.dir_name === dir);
    return found === undefined || found.name === null ? dir : found.name;
  }

  /** Mod 文件操作的锁：运行中（含加载中）JVM 占着文件，安装中任务在写目录。界面已禁用入口，这里是第二道防线。 */
  function assertModsEditable(instanceId: string): void {
    if (sessionActiveFor(instanceId)) throw new Error(STATE_ERROR_COPY.modsInUse(instanceId));
    if (instance(instanceId).status === "installing") throw new Error(STATE_ERROR_COPY.completingFiles(instanceId));
  }

  /** 排进侧栏固定的链（见 sidebarPinChain）：前一次落定后才开始；这一次的结果与失败照常交给调用方，不挡后面排着的。 */
  function queueSidebarPins<T>(work: () => Promise<T>): Promise<T> {
    const run = sidebarPinChain.then(work);
    sidebarPinChain = run.then(
      () => undefined,
      () => undefined,
    );
    return run;
  }

  /**
   * 排进这个实例的设置读改写链（见 settingsChains）：前一次落定后才开始；这一次的结果与失败照常交给调用方，不挡后面排着的。
   * 链在排空时撤掉，不随用过的实例 id 越积越多。
   */
  function queueInstanceSettings<T>(id: string, work: () => Promise<T>): Promise<T> {
    const key = id.toLowerCase();
    const previous = settingsChains.get(key);
    const run = (previous === undefined ? Promise.resolve() : previous).then(work);
    const settled = run.then(
      () => undefined,
      () => undefined,
    );
    settingsChains.set(key, settled);
    void settled.then(() => {
      if (settingsChains.get(key) === settled) settingsChains.delete(key);
    });
    return run;
  }

  /**
   * 这个 id 落到了一个新实例上：丢掉之前用过这个 id 的实例留下的按需数据（见 INSTANCE_SCOPED_RESOURCES）。
   * 资源库的汇总里记着各实例的 id，多了一个实例或换了名字都要重读。
   */
  function instanceIdTaken(id: string): void {
    for (const prefix of INSTANCE_SCOPED_RESOURCES) invalidateResources(`${prefix}:${id}`);
    invalidateResources(RESOURCE_HUB_RESOURCE);
  }

  /**
   * 改名已落盘：内存里挂在旧 id 上的引用一次迁到新 id，不等之后的重扫与读取（它们失败时任务重试、会话修复动作都还指着
   * 已经不在的旧名字）。实例列表里那一项就地改名、与 lastRename 在同一次更新里：外壳按 lastRename 改写历史、按实例列表
   * 剪路由，新 id 晚一帧进列表，实例页就被当成已删除剪掉。后端随改名迁了侧栏固定与当前实例，这里同样就地换掉；
   * 改名之前发出、还没回来的重扫与读取读的是改名前的盘面，晚到时不再采纳。
   *
   * dir 是发起改名那一刻的游戏目录：后端按那一刻的快照改名，等后端期间切换了目录，改的仍是那个目录里的实例。
   */
  function migrateRenamed(from: string, to: string, dir: string | null): void {
    store.scanApplied = store.scanIssued;
    store.pinsApplied = store.pinsIssued;
    store.settingsApplied = store.settingsIssued;
    renameSeq += 1;
    const seq = renameSeq;
    store.renames.push({ from, to });
    store.set((raw) => {
      // 别的目录里同名实例的任务不跟着改，否则切回去重试就落到那边另一个实例上
      const elsewhere = new Set(raw.tasks.filter((t) => !inGameDir(t, dir)).map((t) => t.id));
      const tasks = raw.tasks.map((t) => (elsewhere.has(t.id) ? t : renamedTask(t, from, to)));
      const taskMeta = Object.fromEntries(Object.entries(raw.taskMeta).map(([taskId, meta]) => [taskId, elsewhere.has(taskId) ? meta : renamedMeta(meta, from, to)]));
      // 等后端期间已经切到了别的目录：手里的列表、固定、设置与页面都是那个目录的，同名的是那边另一个实例，只迁任务
      const current = raw.settings === null ? null : raw.settings.gameDir;
      if (dir !== null && current !== null && !sameGameDir(dir, current)) return { tasks, taskMeta };
      return {
        lastRename: { from, to, seq },
        scanned: raw.scanned.map((i) => (i.id === from ? { ...i, id: to, name: to } : i)),
        // 与后端同一口径：与新名字同名（不分大小写）的别的固定是在落樱之外删掉的同名旧实例留下的，去掉，否则有两项新名字，
        // 之后整组写回都按重复被拒
        pins: raw.pins.filter((p) => p === from || p.toLowerCase() !== to.toLowerCase()).map((p) => (p === from ? to : p)),
        settings: raw.settings === null || raw.settings.selectedVersion !== from ? raw.settings : { ...raw.settings, selectedVersion: to },
        tasks,
        taskMeta,
        // 已结束的失败、崩溃会话不算占用，允许改名；它的修复动作与「查看诊断」都按会话里的实例 id 走，必须一起迁过去
        sessions: raw.sessions.some((s) => s.instanceId === from) ? raw.sessions.map((s) => (s.instanceId === from ? { ...s, instanceId: to } : s)) : raw.sessions,
        toasts: retargetToasts(raw.toasts, from, to),
        login: renamedLogin(raw.login, from, to),
        launchPrompt:
          raw.launchPrompt === null
            ? null
            : {
                ...raw.launchPrompt,
                instanceId: raw.launchPrompt.instanceId === from ? to : raw.launchPrompt.instanceId,
                sharedWith: raw.launchPrompt.sharedWith === from ? to : raw.launchPrompt.sharedWith,
              },
        packChecks: renameRecordKey(raw.packChecks, from, to),
        packEntryHints: renameRecordKey(raw.packEntryHints, from, to),
      };
    });
    const currentDir = store.raw.settings === null ? null : store.raw.settings.gameDir;
    if (dir === null || currentDir === null || sameGameDir(dir, currentDir)) {
      const ctx = store.packCheckContext.get(from);
      if (ctx !== undefined) {
        store.packCheckContext.delete(from);
        store.packCheckContext.set(to, ctx);
      }
      if (store.packGatePending.delete(from)) {
        store.packGatePending.add(to);
      }
      renamePackGatePrompt(from, to);
    }
  }

  /** mark（当时的 renames.length）之后 id 改成了什么；没改过原样返回。 */
  function renamedSince(id: string, mark: number): string {
    return store.renames.slice(mark).reduce((cur, r) => (r.from === cur ? r.to : cur), id);
  }

  /** 还在新建或导入的实例：它的任务与入队上下文；没有为 null。装到一半被重扫扫到的半成品目录也算。 */
  function creationOf(id: string): { taskId: string; meta: CreationMeta } | null {
    for (const task of store.raw.tasks) {
      if (!isActiveTask(task)) continue;
      const meta = store.raw.taskMeta[task.id];
      if (meta !== undefined && (meta.type === "create" || meta.type === "modpack") && meta.name === id) return { taskId: task.id, meta };
    }
    return null;
  }

  /**
   * 还在安装、还没写进固定列表的新建或导入实例：它的任务与入队上下文；不是这种实例为 null。装到一半被重扫扫到的半成品目录也算，
   * 与派生里的自动固定一致：取消固定、拖动排序只改装好后的打算，不把半成品写进固定列表。已在固定列表里的照常经后端改。
   */
  function pendingCreate(id: string): { taskId: string; meta: CreationMeta } | null {
    return store.raw.pins.includes(id) ? null : creationOf(id);
  }

  return {
    instance,
    instanceIds,
    nameOnJavaPath,
    movingInstances,
    sessionActiveFor,
    modsChanged,
    workingDirsChanged,
    packsChanged,
    packFilesChanged,
    sharingPackFolders,
    upgradeChanged,
    backupsLagged,
    playRecordsLagged,
    worldDisplayName,
    assertModsEditable,
    queueSidebarPins,
    queueInstanceSettings,
    instanceIdTaken,
    migrateRenamed,
    renamedSince,
    creationOf,
    pendingCreate,
  };
}
