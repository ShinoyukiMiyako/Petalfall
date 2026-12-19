// 头图菜单、设置页「实例管理」与崩溃页共用的一组实例操作：重命名、固定、打开文件夹、导出整合包、移到别的游戏目录、复制、
// 升级游戏版本、补全、删除与创建桌面快捷方式。
// 几处入口的锁定判断与反馈都从这里出，保证完全一致（删除确认与实例库共用 delete.tsx）。动作一律经外层统一错误处理执行。

import { ACTION_ERROR, EXTRA_LOADER_NAME, LAUNCH_COPY, lockReason, upgradeBlockerReason } from "../../copy/flows";
import { SHORTCUT_COPY } from "../../copy/shortcut";
import type { InstanceSummary } from "../../domain/adapt";
import { locksOf, type InstanceLocks } from "../../domain/instance-locks";
import { externalLoader, instanceNameError, instanceNameNote, repairExit, repairRefusal } from "../../domain/rules";
import { useRunner } from "../../shell/useRunner";
import { shallowArrayEqual, useLauncherActions, useLauncherSelector } from "../../state/launcher";
import { activeSession } from "../../state/selectors";
import type { LauncherActions } from "../../state/store";
import { HERO_COPY, LOCK_REASON, OVERVIEW_COPY } from "./copy";
import { useDeleteInstance } from "./delete";
import { workLock, type WorkLock } from "./model";
import { PUBLISH_LOCK_REASON } from "./publish-copy";

/** 打开文件夹的目标，与状态层动作的入参同一类型。 */
export type FolderTarget = Parameters<LauncherActions["openFolder"]>[0];

/** 打开前后端要先占住实例（缺了要建出来）的工作子目录；实例文件夹本身与单个存档只是定位，不占。 */
const WORK_FOLDERS: ReadonlySet<FolderTarget> = new Set<FolderTarget>(["mods", "saves", "resourcepacks", "shaderpacks", "logs", "session_logs", "screenshots", "world_datapacks"]);

export interface InstanceOps {
  locks: InstanceLocks;
  /** 打开工作子目录与写实例设置的锁：安装、补全、改名、删除进行中；游戏运行不挡。 */
  work: WorkLock | null;
  busy: boolean;
  installing: boolean;
  /** 校验新名字；与当前名字相同（只改大小写也算不同）时为 null。 */
  nameError(name: string): string | null;
  /** 新名字能用但有条件时的提示（见 rules 的 instanceNameNote）；没有为 null。 */
  nameNote(name: string): string | null;
  /** 成功返回 true；失败已由统一错误处理报告。 */
  rename(name: string): Promise<boolean>;
  togglePin(): void;
  openFolder(target: FolderTarget, world?: string): void;
  /** 这个目标此刻打不开的原因；能打开为 undefined。 */
  folderReason(target: FolderTarget): string | undefined;
  /** 实例设置此刻改不了的原因；能改为 undefined，可以直接交给 disabledReason。 */
  settingsReason: string | undefined;
  /** 此刻不能导出整合包的原因；能导出为 undefined。菜单项与导出弹窗的主按钮共用它。 */
  exportReason: string | undefined;
  /** 此刻不能发布为服务器整合包的原因；能发布为 undefined。菜单项与发布弹窗共用它。 */
  publishReason: string | undefined;
  /** 此刻不能把存档带进整合包的原因；能带为 undefined。 */
  exportSavesReason: string | undefined;
  /** 此刻不能移到别的游戏目录的原因；能移为 undefined。菜单项与移动弹窗的主按钮共用它。 */
  moveReason: string | undefined;
  /** 此刻不能复制的原因；能复制为 undefined。菜单项与复制弹窗的主按钮共用它。 */
  cloneReason: string | undefined;
  /** 此刻不能升级游戏版本（或回滚升级）的原因；能升级为 undefined。菜单项、升级弹窗与回滚确认框的主按钮共用它。 */
  upgradeReason: string | undefined;
  /** 实例上的活动挡着安装加载器的原因；没挡着为 undefined。入口按钮与弹窗的确认键再经 addLoaderReason 补上游戏版本那一条。 */
  addLoaderLockReason: string | undefined;
  /** 此刻不能补全的原因；能补全为 undefined。头图菜单、概览横幅、设置页与崩溃页的补全入口共用它。 */
  repairReason: string | undefined;
  /** 此刻不能创建桌面快捷方式的原因；能创建为 undefined。 */
  shortcutReason: string | undefined;
  /** 在桌面创建双击即启动此实例的快捷方式。 */
  createShortcut(): void;
  /**
   * 此刻不能更新或回滚整合包的原因；能做为 undefined。整合包卡的更新、回到上一版、继续完成与回到中断前的版本，
   * 以及差异摘要与回滚确认的主按钮共用它。跟随级别与清除备份只写记录，用 settingsReason。
   */
  modpackUpdateReason: string | undefined;
  /** 更新检查设置此刻改不了的原因：只写卷宗不碰 jar，游戏运行不挡；但要占住实例，安装、补全、改名、删除挡着。能改为 undefined。 */
  updateHoldReason: string | undefined;
  /** 此刻不能改动 Mod 的原因（启停、更新、移除、回滚）：既要换 jar（游戏运行、补全挡着），也要占住实例（改名、删除挡着）。能改动为 undefined。 */
  modsReason: string | undefined;
  repair(): void;
  reinstallLoader(): void;
  remove(): void;
}

/**
 * 损坏实例上导出、移动与进入存档被挡住的原因。修得好的照旧说修复后才能做（repairable）；修不好的不承诺修复，说的是 rules 的
 * repairRefusal 那一句，与补全入口同一份判定，先后顺序不在这里另存一份。整合包没导入完的指向重新导入；版本 JSON 读不出来的文件
 * 可能完好，后端原因自己就说清了是读不出来，不再冠上「文件不完整」；其余冠上 LOCK_REASON.unrepairable。
 */
export function brokenBlockReason(inst: Pick<InstanceSummary, "status" | "incomplete" | "unrepairableReason" | "unrepairableKind" | "renameTo">, repairable: string): string {
  const refusal = repairRefusal(inst);
  if (refusal === null) return repairable;
  const exit = repairExit(inst);
  if (exit === null) throw new Error(`补全被拒却判不出剩下的出路：${refusal}`);
  return exit.kind === "reimport" || exit.kind === "rescan" ? refusal : LOCK_REASON.unrepairable(refusal);
}

/**
 * 导出读的是此刻的文件，与「改动中」同属一类：游戏运行、存档备份、装 Mod 都不挡；安装、补全、改名、删除会挪走或重写目录，挡住。
 * 占位项的目录还没落盘，损坏的实例写不出可用的整合包。
 */
export function exportReason(inst: InstanceSummary, work: WorkLock | null): string | undefined {
  if (inst.placeholder) return LOCK_REASON.export.placeholder;
  if (work !== null) return LOCK_REASON.export[work];
  if (inst.status === "broken") return brokenBlockReason(inst, LOCK_REASON.export.broken);
  return undefined;
}

/**
 * 发布为服务器整合包：只读实例目录，与导出整合包同级占用（Modifying）；游戏运行、存档备份与 Mod 改动不挡，
 * 安装、补全、改名、删除、移动与复制挡住；占位项与损坏实例不可发布。
 */
export function publishReason(inst: InstanceSummary, work: WorkLock | null): string | undefined {
  if (inst.placeholder) return PUBLISH_LOCK_REASON.placeholder;
  if (work !== null) return PUBLISH_LOCK_REASON[work];
  if (inst.status === "broken") return brokenBlockReason(inst, PUBLISH_LOCK_REASON.broken);
  return undefined;
}

/**
 * 带上存档要把存档整份读走，后端在存档会变的时候以 instance_busy 拒绝：游戏启动或运行中，或者正在备份、恢复。
 * 这里提前禁用那一项；共用存档时别的实例挡住的情况要看隔离，这里不判，由后端报。
 */
export function exportSavesReason(inst: Pick<InstanceSummary, "activity">, busy: boolean): string | undefined {
  if (inst.activity === "backing_up") return LOCK_REASON.export.savesBackingUp;
  return busy || inst.activity === "launching" || inst.activity === "running" ? LOCK_REASON.export.savesInGame : undefined;
}

/**
 * 移到别的游戏目录：要整份读走实例目录、从基底带走客户端 jar，实例与基底上的活动都挡它（见 InstanceLocks.move）。
 * 占位项的目录还没落盘；损坏的实例读不出版本 JSON，算不出要带过去的共用文件。只有一个游戏目录时照样能开：可以选一个文件夹。
 */
export function moveReason(inst: InstanceSummary, locks: InstanceLocks): string | undefined {
  if (inst.placeholder) return LOCK_REASON.move.placeholder;
  const locked = lockReason(locks.move, "move");
  if (locked !== undefined) return locked;
  return inst.status === "broken" ? brokenBlockReason(inst, LOCK_REASON.move.broken) : undefined;
}

/**
 * 复制：整份读实例目录，游戏、安装、移动、改动与备份挡它，被当作基底、另一份复制不挡（见 InstanceLocks.clone）。
 * 占位项的目录还没落盘；损坏的实例后端按未就绪拦下。
 */
export function cloneReason(inst: InstanceSummary, locks: InstanceLocks): string | undefined {
  if (inst.placeholder) return LOCK_REASON.clone.placeholder;
  const locked = lockReason(locks.clone, "clone");
  if (locked !== undefined) return locked;
  return inst.status === "broken" ? brokenBlockReason(inst, LOCK_REASON.clone.broken) : undefined;
}

/**
 * 升级游戏版本与回滚升级：重写版本 JSON、客户端 jar 与 Mod，与实例上的一切互斥（见 InstanceLocks.upgrade）。
 * 占位项的目录还没落盘；损坏的实例后端按未就绪拦下。
 */
export function upgradeReason(inst: InstanceSummary, locks: InstanceLocks): string | undefined {
  return upgradeTaskReason(inst, locks, "upgrade");
}

/**
 * 头图菜单「升级游戏版本」与崩溃页「更新加载器」两个入口的禁用原因：在 upgradeReason 之外，装着 OptiFine 或 LiteLoader 的实例
 * 升级装不回它们，预检必定按 external_loader 拦下，入口不等预检直接说。回滚升级退回的是升级前的那一份，不受这一条限制，仍只看
 * upgradeReason。
 */
export function upgradeEntryReason(inst: Pick<InstanceSummary, "extraLoaders">, upgradeReason: string | undefined): string | undefined {
  if (upgradeReason !== undefined) return upgradeReason;
  const external = externalLoader(inst);
  return external === null ? undefined : upgradeBlockerReason({ kind: "external_loader", name: EXTRA_LOADER_NAME[external] });
}

/** 为原版实例安装加载器：底下就是升级任务，挡它的与升级完全相同，只是原因说的是安装加载器。 */
export function addLoaderLockReason(inst: InstanceSummary, locks: InstanceLocks): string | undefined {
  return upgradeTaskReason(inst, locks, "addLoader");
}

function upgradeTaskReason(inst: InstanceSummary, locks: InstanceLocks, kind: "upgrade" | "addLoader"): string | undefined {
  if (inst.placeholder) return LOCK_REASON[kind].placeholder;
  const locked = lockReason(locks.upgrade, kind);
  if (locked !== undefined) return locked;
  return inst.status === "broken" ? brokenBlockReason(inst, LOCK_REASON[kind].broken) : undefined;
}

/**
 * 补全：修不好的实例后端一律拒绝，不管此刻排不排得上，说法取 rules 的 repairRefusal（整合包半成品说重新导入，其余照后端原文）；
 * 修得好的才看实例与基底的锁。整合包半成品在头图、概览与设置页先给重新导入，只有崩溃页的补全按钮不分这一支。
 */
export function repairReason(inst: InstanceSummary, locks: InstanceLocks): string | undefined {
  const refusal = repairRefusal(inst);
  return refusal === null ? lockReason(locks.repair, "repair") : refusal;
}

/**
 * 桌面快捷方式只记下实例名与游戏目录，不碰实例目录：游戏、安装、损坏都不挡，启动时再照常拦截。占位项的目录可能还没建，后端会报实例不存在。
 * 实例库卡片的菜单与头图菜单共用。
 */
export function shortcutReason(inst: Pick<InstanceSummary, "placeholder">): string | undefined {
  return inst.placeholder ? SHORTCUT_COPY.placeholder : undefined;
}

/**
 * 整合包的就地更新、回滚与中断后的收尾：后端按安装中占住实例连同基底链，挡它的与补全同一套锁（InstanceLocks.repair）。
 * 占位项（新建、导入还没装完）的状态就是安装中，由这把锁挡住。损坏的实例要先修复，修不好的照 repairRefusal 说。
 */
export function modpackUpdateReason(inst: InstanceSummary, locks: InstanceLocks): string | undefined {
  if (inst.status === "broken") return brokenBlockReason(inst, LAUNCH_COPY.needsRepair);
  return lockReason(locks.repair, "modpackUpdate");
}

export function useInstanceOps(inst: InstanceSummary): InstanceOps {
  const actions = useLauncherActions();
  const run = useRunner();
  const deleteInstance = useDeleteInstance();
  const id = inst.id;
  const busy = useLauncherSelector((s) => activeSession(s, id) !== null);
  // 改名校验要全部实例名；只订阅名字，别的实例的进度与状态变化不让页面重渲染
  const ids = useLauncherSelector((s) => s.instances.map((i) => i.id), shallowArrayEqual);
  const installing = inst.status === "installing";
  const locks = locksOf(inst, busy);
  const work = workLock(installing, inst.activity);
  const name = inst.name;

  const nameError = (next: string) => (next.trim() === name ? null : instanceNameError(next.trim(), ids, id, inst.nameOnJavaPath));
  const nameNote = (next: string) => (next.trim() === name ? null : instanceNameNote(next.trim(), inst));

  const rename = async (next: string): Promise<boolean> => {
    const trimmed = next.trim();
    if (trimmed === name) return true;
    const outcome = await run(() => actions.renameInstance(id, trimmed), ACTION_ERROR.renameInstance);
    if (outcome.ok) actions.toast("success", HERO_COPY.renamed(outcome.value));
    return outcome.ok;
  };

  const togglePin = () => {
    void run(() => actions.togglePin(id), ACTION_ERROR.pin);
  };

  const openFolder = (target: FolderTarget, world?: string) => {
    void run(() => actions.openFolder(target, id, world === undefined ? null : world), ACTION_ERROR.openFolder);
  };

  const folderReason = (target: FolderTarget) => {
    // 占位项的目录要等任务排到、导入要等读完整合包定下名字才建，前端分不清建了没有，一律先挡住
    if (inst.placeholder) return LOCK_REASON.placeholderFolder;
    return work === null || !WORK_FOLDERS.has(target) ? undefined : LOCK_REASON.work.folder[work];
  };
  const settingsReason = work === null ? undefined : LOCK_REASON.work.settings[work];
  const updateHoldReason = work === null ? undefined : LOCK_REASON.work.mods[work];
  const modsLock = lockReason(locks.mods, "mods");

  const repair = () => {
    void run(() => actions.repairInstance(id), ACTION_ERROR.repair).then((outcome) => {
      if (outcome.ok) actions.toast("info", OVERVIEW_COPY.repairStarted(name), OVERVIEW_COPY.repairStartedBody);
    });
  };

  const reinstallLoader = () => {
    void run(() => actions.repairInstance(id, { reinstallLoader: true }), ACTION_ERROR.reinstallLoader).then((outcome) => {
      if (outcome.ok) actions.toast("info", OVERVIEW_COPY.reinstallLoaderStarted(name), OVERVIEW_COPY.repairStartedBody);
    });
  };

  const remove = () => {
    void deleteInstance(inst);
  };

  const createShortcut = () => {
    void run(() => actions.createDesktopShortcut(id, null, name), SHORTCUT_COPY.createError);
  };

  return {
    locks,
    work,
    busy,
    installing,
    nameError,
    nameNote,
    rename,
    togglePin,
    openFolder,
    folderReason,
    settingsReason,
    exportReason: exportReason(inst, work),
    publishReason: publishReason(inst, work),
    exportSavesReason: exportSavesReason(inst, busy),
    moveReason: moveReason(inst, locks),
    cloneReason: cloneReason(inst, locks),
    upgradeReason: upgradeReason(inst, locks),
    addLoaderLockReason: addLoaderLockReason(inst, locks),
    repairReason: repairReason(inst, locks),
    shortcutReason: shortcutReason(inst),
    createShortcut,
    modpackUpdateReason: modpackUpdateReason(inst, locks),
    updateHoldReason,
    modsReason: modsLock !== undefined ? modsLock : updateHoldReason,
    repair,
    reinstallLoader,
    remove,
  };
}
