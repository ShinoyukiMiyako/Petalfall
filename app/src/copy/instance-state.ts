// 实例状态的文案：没装完、删除、补全不了时的出路，以及被占用时各操作的禁用原因。

import { formatBytes } from "../domain/format";
import type { BaseBusyLock, InstanceLock } from "../domain/instance-locks";
import { APP_NAME } from "../lib/app-info";
import { REINSTALL_LOADER_LABEL } from "./common";

// ---------------------------------------------------------------- 实例未完成

type IncompleteInput = {
  kind: "install" | "repair" | "modpack" | "unknown";
  outcome: "pending" | "failed" | "cancelled" | "unknown";
  error: { code: string; message: string } | null;
};

/** 实例未完成标记对应的 brokenReason。 */
export function incompleteReason(incomplete: IncompleteInput): string {
  if (incomplete.error?.code === "marker_unreadable") return `无法读取未完成标记：${incomplete.error.message}`;
  if (incomplete.kind === "unknown" || incomplete.outcome === "unknown") {
    return incomplete.error === null ? "上次安装或补全未完成，文件不完整" : `上次安装或补全未完成：${incomplete.error.message}`;
  }
  // 导入半途而废时缺的是整合包里的 Mod 与配置，补全补不回来，只能删掉重新导入。
  if (incomplete.kind === "modpack") return "整合包导入未完成，请删除此实例后重新导入";
  const what = incomplete.kind === "install" ? "安装" : "补全";
  switch (incomplete.outcome) {
    case "pending":
      return `${what}未完成：${APP_NAME}关闭时中断`;
    case "cancelled":
      return incomplete.kind === "install" ? "安装已取消，文件不完整" : "补全已取消，文件仍不完整";
    case "failed":
      return incomplete.error === null ? `${what}未完成` : `${what}未完成：${incomplete.error.message}`;
  }
}

// ---------------------------------------------------------------- 删除实例

/**
 * 实例库卡片菜单、头图菜单与实例管理卡共用的删除确认。删除是把实例文件夹移入回收站，
 * 所以正文按「移入回收站」写；存档只数实例文件夹里的（共用 .minecraft/saves 的不随实例删除）。
 */
export const DELETE_INSTANCE_COPY = {
  title: (name: string) => `删除「${name}」？`,
  /** 有存档时正文的三段：前半句、加粗的存档数、带总体积的后半句；其后列出存档名。 */
  worldsLead: "实例文件夹将移至回收站，其中的 ",
  worldsCount: (n: number) => `${n} 个存档`,
  worldsTail: (bytes: number) => `（共 ${formatBytes(bytes)}）也将一并删除：`,
  /** 这个实例的存档还没有备份时的末句。 */
  backupHint: "如需保留存档，请先在概览的存档菜单中选择「备份存档」。",
  /** 已有备份时的末句，分三段：前半句、备份目录（等宽、可选中）、后半句。 */
  backupsKeptLead: (count: number) => `这些存档已有 ${count} 份备份，保留在 `,
  backupsKeptTail: "，不会随实例删除。",
  /** 实例已经没有存档、游戏目录里还留着它以前的存档备份时，接在 noWorlds 之后，同样分三段。 */
  backupsLeftLead: (count: number) => `此实例以前的存档仍有 ${count} 份备份，保留在 `,
  noWorlds: "此实例没有存档。实例文件夹、Mod 与配置将一并移至回收站。",
  /** 实例上还挂着没完成的任务（新建、导入、补全、装 Mod）时追加：确认后先取消任务再删除。 */
  pendingTask: "将先取消正在进行的安装任务。",
  confirmLabel: (worlds: number) => (worlds > 0 ? `删除实例和 ${worlds} 个存档` : "删除实例"),
  /** 点了删除先开框、后问后端：清点期间正文占位，骨架出现时读屏听到这句。 */
  previewLoading: "正在清点将一并删除的存档…",
  /** 删除预览没读出来：框里写明原因，确认键一直不可按。 */
  previewFailed: (reason: string) => `未能清点将随实例一并删除的存档，此次无法删除：${reason}`,
  /** 删除预览看出有实例依赖它时确认框的正文：删不了，确认键一直不可按。 */
  blocked: (name: string, dependents: readonly string[]): string => {
    const { title, body } = DELETE_INSTANCE_COPY.hasDependents(name, dependents);
    return `${title}：${body}。`;
  },
  /** 删不了（预览失败、有实例依赖它）时取消键的文案：没有要取消的动作，只剩关掉。 */
  close: "关闭",
  /** 删除预览看出有实例经继承依赖它：这时删不了，确认框里经 blocked 说明。只点两个名字，其余写总数。 */
  hasDependents: (name: string, dependents: readonly string[]) => {
    if (dependents.length === 0) throw new Error(`没有实例依赖「${name}」，不该走到这句`);
    const named = dependents
      .slice(0, 2)
      .map((d) => `「${d}」`)
      .join("");
    const rest = dependents.length > 2 ? `等 ${dependents.length} 个` : "";
    return { title: `无法删除「${name}」`, body: `实例${named}${rest}依赖它。请先删除依赖它的实例` };
  },
} as const;

// ---------------------------------------------------------------- 整合包没导入完

/** 整合包导入中断的实例补全补不回来：实例库卡片、头图菜单、概览横幅与实例管理卡都改给这两个入口。 */
export const MODPACK_REIMPORT_COPY = {
  reimport: "重新导入",
  menuReimport: "重新导入整合包",
  delete: "删除",
  deleteInstance: "删除实例",
  note: "整合包导入未完成，补全无法补回缺失的 Mod 与配置。请删除此实例后重新导入。",
} as const;

// ---------------------------------------------------------------- 补全修不好时的出路

/** 补全修不好的实例另外两条出路（见 rules 的 repairExit）的说法，实例库与实例详情页共用。 */
export const REPAIR_EXIT_COPY = {
  /** 版本 JSON 读不出来时的按钮：重读实例列表。 */
  rescan: "重新扫描",
  /** 目录里有一份名字对不上的版本 JSON 时的按钮。 */
  rename: (name: string) => `重命名为「${name}」`,
  /** 版本 JSON 读不出来时接在后端给的原因之后：文件可能完好，要让玩家知道等占用放开或权限修好就行，不必删掉实例。 */
  unreadableHint: "请关闭占用该文件的程序或修复读取权限，重新扫描后即可恢复。",
  /**
   * 同上，但实例还带着未完成标记（装到一半，或上次补全没做完）：扫描只让版本 JSON 重新读得出来，标记还在，接着还得修复一次，
   * 不能说扫描就恢复。
   */
  unreadablePendingHint: "请关闭占用该文件的程序或修复读取权限，然后重新扫描。扫描后需要再修复一次。",
} as const;

/** 版本 JSON 读不出来的实例接在原因后面的那句提示；pending：实例还带着未完成标记。 */
export function unreadableHint(pending: boolean): string {
  return pending ? REPAIR_EXIT_COPY.unreadablePendingHint : REPAIR_EXIT_COPY.unreadableHint;
}

/** 整合包的显示名：「RLCraft 2.9.3」；整合包没写版本时只写名字。实例库卡片、头图标签与实例信息共用。 */
export function modpackLabel(pack: { name: string; version: string | null }): string {
  return pack.version === null ? pack.name : `${pack.name} ${pack.version}`;
}

// ---------------------------------------------------------------- 实例被当作基底

/**
 * 原版实例正被别的实例当作基底（instance_busy 的 activity 为 inherited）：那个实例启动到游戏退出、补全或导入整合包
 * 期间，原版的启动、删除、改名、补全都被拒。`user` 是正在用它的实例名。状态短句用于实例库卡片与删除确认；
 * 其余四条是对应控件禁用时的悬停提示与菜单项 hint。
 */
export const INSTANCE_IN_USE_COPY = {
  reason: (user: string) => `实例「${user}」正在使用它`,
  rename: (user: string) => `实例「${user}」正在使用它，结束后才能重命名`,
  repair: (user: string) => `实例「${user}」正在使用它，结束后才能补全`,
  reinstallLoader: (user: string) => `实例「${user}」正在使用它，结束后才能${REINSTALL_LOADER_LABEL}`,
  delete: (user: string) => `实例「${user}」正在使用它，结束后才能删除`,
  launch: (user: string) => `实例「${user}」正在使用它，结束后才能启动`,
  move: (user: string) => `实例「${user}」正在使用它，结束后才能移动`,
  modpackUpdate: (user: string) => `实例「${user}」正在使用它，结束后才能更新整合包`,
  upgrade: (user: string) => `实例「${user}」正在使用它，结束后才能升级`,
} as const;

/** 依赖的实例在做什么，接在「正在」之后。 */
export const BASE_ACTIVITY_LABEL: Readonly<Record<BaseBusyLock["activity"], string>> = {
  installing: "安装",
  repairing: "补全文件",
  renaming: "重命名",
  deleting: "删除",
  launching: "启动",
  running: "运行",
  moving: "移动到其他游戏目录",
  upgrading: "升级游戏版本",
};

/** 操作被实例锁挡住时的悬停提示与菜单项 hint。 */
const INSTANCE_LOCK_REASON = {
  running: "游戏正在运行，请先结束游戏",
  runningMods: "游戏正在运行，Mod 文件被占用",
  installing: "实例正在补全文件",
  renameRunning: "游戏正在运行，结束后才能重命名",
  renameInstalling: "安装任务正在写入此实例的文件夹",
  moveRunning: "游戏正在运行，结束后才能移动",
  moveInstalling: "安装任务正在写入此实例的文件夹，完成后才能移动",
  cloneRunning: "游戏正在运行，结束后才能复制",
  cloneInstalling: "安装任务正在写入此实例的文件夹，完成后才能复制",
  upgradeRunning: "游戏正在运行，结束后才能升级",
  upgradeInstalling: "安装任务正在写入此实例的文件夹，完成后才能升级",
  repairInProgress: "进行中",
  modifying: {
    rename: "正在改动此实例的 Mod、资源或设置，完成后才能重命名",
    repair: "正在改动此实例的 Mod、资源或设置，完成后才能补全",
    reinstallLoader: `正在改动此实例的 Mod、资源或设置，完成后才能${REINSTALL_LOADER_LABEL}`,
    delete: "正在改动此实例的 Mod、资源或设置，完成后才能删除",
    move: "正在改动此实例的 Mod、资源或设置，完成后才能移动",
    modpackUpdate: "正在改动此实例的 Mod、资源或设置，完成后才能更新整合包",
    clone: "正在改动此实例的 Mod、资源或设置，完成后才能复制",
    upgrade: "正在改动此实例的 Mod、资源或设置，完成后才能升级",
  },
  /** 备份、恢复或导出存档进行中，游戏退出后的自动备份也算。 */
  backingUp: {
    rename: "正在备份或恢复此实例的存档，完成后才能重命名",
    repair: "正在备份或恢复此实例的存档，完成后才能补全",
    reinstallLoader: `正在备份或恢复此实例的存档，完成后才能${REINSTALL_LOADER_LABEL}`,
    delete: "正在备份或恢复此实例的存档，完成后才能删除",
    move: "正在备份或恢复此实例的存档，完成后才能移动",
    modpackUpdate: "正在备份或恢复此实例的存档，完成后才能更新整合包",
    clone: "正在备份或恢复此实例的存档，完成后才能复制",
    upgrade: "正在备份或恢复此实例的存档，完成后才能升级",
  },
  /** 移到其他游戏目录进行中（排着的移动任务也算），与一切互斥。 */
  moving: {
    mods: "实例正在移动到其他游戏目录，完成后才能改动 Mod",
    rename: "实例正在移动到其他游戏目录，完成后才能重命名",
    repair: "实例正在移动到其他游戏目录，完成后才能补全",
    reinstallLoader: `实例正在移动到其他游戏目录，完成后才能${REINSTALL_LOADER_LABEL}`,
    delete: "实例正在移动到其他游戏目录，完成后才能删除",
    move: "实例正在移动到其他游戏目录",
    modpackUpdate: "实例正在移动到其他游戏目录，完成后才能更新整合包",
    clone: "实例正在移动到其他游戏目录，完成后才能复制",
    upgrade: "实例正在移动到其他游戏目录，完成后才能升级",
  },
  /** 复制进行中（排着的复制任务也算）。另一份复制不被它挡（复制任务在前端排队），所以没有 clone 一项。 */
  cloning: {
    mods: "正在复制此实例，完成后才能改动 Mod",
    rename: "正在复制此实例，完成后才能重命名",
    repair: "正在复制此实例，完成后才能补全",
    reinstallLoader: `正在复制此实例，完成后才能${REINSTALL_LOADER_LABEL}`,
    delete: "正在复制此实例，完成后才能删除",
    move: "正在复制此实例，完成后才能移动",
    modpackUpdate: "正在复制此实例，完成后才能更新整合包",
    upgrade: "正在复制此实例，完成后才能升级",
  },
} as const;

/**
 * 失败任务挂在移动中的实例上时重试的悬停原因，与移动菜单项同一句。不说「完成后才能重试」：移动成功后这些任务跟着实例
 * 记到了目标目录，要切过去才能重试。
 */
export const RETRY_MOVING_REASON = INSTANCE_LOCK_REASON.moving.move;

/** 依赖的实例正忙时被挡住的事，接在「结束后才能」之后。 */
const BASE_BLOCKED_LABEL = { repair: "补全", reinstallLoader: REINSTALL_LOADER_LABEL, move: "移动", modpackUpdate: "更新整合包" } as const;

/**
 * 锁定原因的悬停文字；没有锁为 undefined，可以直接交给 disabledReason。
 * modpackUpdate 是整合包的就地更新、回滚与处理中断：它们连同依赖的版本一起占住、借安装中的占用，锁的矩阵与补全相同。
 */
export function lockReason(
  lock: InstanceLock | BaseBusyLock | null,
  kind: "mods" | "rename" | "repair" | "reinstallLoader" | "delete" | "move" | "modpackUpdate" | "clone" | "upgrade",
): string | undefined {
  if (lock === null) return undefined;
  if (typeof lock === "object") {
    if (lock.kind === "base_busy") {
      if (kind !== "repair" && kind !== "reinstallLoader" && kind !== "move" && kind !== "modpackUpdate") throw new Error(`依赖的实例正忙只挡补全、移动与更新整合包，不会锁住 ${kind}`);
      return `它依赖的实例「${lock.base}」正在${BASE_ACTIVITY_LABEL[lock.activity]}，结束后才能${BASE_BLOCKED_LABEL[kind]}`;
    }
    if (kind === "mods") throw new Error("被别的实例当作基底时照样能改动 Mod，不会因此锁住 Mod 操作");
    if (kind === "clone") throw new Error("复制只读实例目录，与被别的实例当作基底兼容，不会因此锁住复制");
    return INSTANCE_IN_USE_COPY[kind](lock.usedBy);
  }
  if (lock === "moving") return INSTANCE_LOCK_REASON.moving[kind];
  if (lock === "cloning") {
    if (kind === "clone") throw new Error("另一份复制在前端排队，正在复制不会锁住复制");
    return INSTANCE_LOCK_REASON.cloning[kind];
  }
  if (lock === "modifying" || lock === "backing_up") {
    if (kind === "mods") throw new Error(`${lock} 与改动 Mod 互相兼容，不会因此锁住 Mod 操作`);
    return lock === "modifying" ? INSTANCE_LOCK_REASON.modifying[kind] : INSTANCE_LOCK_REASON.backingUp[kind];
  }
  if (kind === "rename") return lock === "running" ? INSTANCE_LOCK_REASON.renameRunning : INSTANCE_LOCK_REASON.renameInstalling;
  if (kind === "move") return lock === "running" ? INSTANCE_LOCK_REASON.moveRunning : INSTANCE_LOCK_REASON.moveInstalling;
  if (kind === "clone") return lock === "running" ? INSTANCE_LOCK_REASON.cloneRunning : INSTANCE_LOCK_REASON.cloneInstalling;
  if (kind === "upgrade") return lock === "running" ? INSTANCE_LOCK_REASON.upgradeRunning : INSTANCE_LOCK_REASON.upgradeInstalling;
  if (kind === "mods") return lock === "running" ? INSTANCE_LOCK_REASON.runningMods : INSTANCE_LOCK_REASON.installing;
  if ((kind === "repair" || kind === "reinstallLoader" || kind === "modpackUpdate") && lock === "installing") return INSTANCE_LOCK_REASON.repairInProgress;
  return INSTANCE_LOCK_REASON.running;
}

/** 整合包名全是 Windows 不允许的字符、整理完什么都不剩时，新实例的默认名。 */
export const MODPACK_FALLBACK_NAME = "整合包";
