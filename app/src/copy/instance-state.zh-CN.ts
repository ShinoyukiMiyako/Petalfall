// 实例状态的文案（简体中文，源表）：没装完、损坏、删除、补全不了时的出路，以及被占用时各操作的禁用原因。按状态与种类挑句子的
// 逻辑在 instance-state.ts。

import { formatBytes } from "../domain/format";
import type { BaseBusyLock } from "../domain/instance-locks";
import type { FileFaultDetail } from "../ipc/instances";
import { APP_NAME } from "../lib/app-info";
import { REINSTALL_LOADER_LABEL } from "./common";

/**
 * 一份文件读不出来：message 是后端的中文原文（已经写着路径与原因），path、cause 是其中的两段。简体照用原文，译表拿后两段拼自己的句子。
 * 「损坏」「修不好」的几句与后端 broken_reason_text、Unrepairable 的中文逐字相同，错误信息与诊断包用的是后端那一份，改的时候两边一起改。
 */
type FileFault = { message: string } & FileFaultDetail;

// ---------------------------------------------------------------- 实例未完成

export const INCOMPLETE_COPY = {
  markerUnreadable: (fault: FileFault) => `无法读取未完成标记：${fault.message}`,
  /** 标记认不出是新建还是补全；message 是标记里记下的错误，没有为 null。 */
  unknown: (message: string | null) => (message === null ? "上次安装或补全未完成，文件不完整" : `上次安装或补全未完成：${message}`),
  // 导入半途而废时缺的是整合包里的 Mod 与配置，补全补不回来，只能删掉重新导入。
  modpack: "整合包导入未完成，请删除此实例后重新导入",
  install: {
    pending: `安装未完成：${APP_NAME}关闭时中断`,
    cancelled: "安装已取消，文件不完整",
    failed: (message: string | null) => (message === null ? "安装未完成" : `安装未完成：${message}`),
  },
  repair: {
    pending: `补全未完成：${APP_NAME}关闭时中断`,
    cancelled: "补全已取消，文件仍不完整",
    failed: (message: string | null) => (message === null ? "补全未完成" : `补全未完成：${message}`),
  },
} as const;

// ---------------------------------------------------------------- 实例损坏

/** 版本 JSON 为什么用不了。 */
export const BROKEN_COPY = {
  missingJson: "缺少版本 JSON",
  parse: (reason: { message: string; cause: string }) => `版本 JSON 损坏：${reason.message}`,
  unreadable: (fault: FileFault) => `无法读取版本 JSON：${fault.message}`,
} as const;

/** 补全为什么修不好；版本 JSON 读不出来的就是 BROKEN_COPY.unreadable 那一句。 */
export const UNREPAIRABLE_COPY = {
  /** 版本 JSON 缺失或损坏，又没有安装记录可照着重装。 */
  noRecord: {
    missingJson: "缺少版本 JSON，且未记录原先安装的内容",
    parse: (reason: { message: string; cause: string }) => `版本 JSON 损坏：${reason.message}，且未记录原先安装的内容`,
  },
  /** 实例目录里有一份名字对不上的版本 JSON 时，接在上面两句之后。 */
  withRename: (reason: string, name: string) => `${reason}。目录中有名为 ${name}.json 的版本文件，将实例重命名为 ${name} 后即可识别`,
  /** 记着当初安装内容的文件里，加载器认不出来。 */
  unknownLoader: {
    marker: (loader: string) => `未完成标记中的加载器 ${loader} 无法识别`,
    record: (loader: string) => `安装记录中的加载器 ${loader} 无法识别`,
  },
  modpack: "整合包未导入完成，缺失的 Mod 与配置无法补全。请删除此实例后重新导入",
} as const;

/** 补全、重新安装加载器被拒的整句与加载器不能原样装回的原因。简体中文界面直接用后端原文（与这里逐字相同），这几条是译表的底本。 */
export const REPAIR_REFUSED_COPY = {
  sentence: (id: string, reason: string) => `实例 ${id} 无法补全：${reason}`,
  externalLoader: (loader: string) => `已安装 ${loader}。重新安装只支持 Fabric、Quilt、Forge、NeoForge 与单独安装的 OptiFine 正式版，该加载器将丢失`,
  noLoader: "未安装加载器，无需重新安装",
  loaderVersion: (loader: string) => `无法读取 ${loader} 的版本号，不能按原样重新安装`,
  gameVersion: "无法读取游戏版本号，不能按原样重新安装",
} as const;

/** 读不出实例当前装的是什么；版本 JSON 用不了的见 BROKEN_COPY。 */
export const CURRENT_UNKNOWN_COPY = {
  loaderVersion: (loader: string) => `无法读取 ${loader} 的版本号`,
  gameVersion: "无法识别游戏版本号",
} as const;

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
  /** 已有备份时的末句，分三段：前半句、备份目录（等宽、可选中）、后半句；后半句接着说以后怎么找回。 */
  backupsKeptLead: (count: number) => `这些存档已有 ${count} 份备份，保留在 `,
  backupsKeptTail: "，不会随实例删除。删除后可在其他实例的存档卡中选择「从备份恢复」。",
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
  /** 删不了（预览失败、有实例依赖它）时取消键的文案：没有要取消的动作，只剩关掉。 */
  close: "关闭",
} as const;

/** 有实例经继承依赖它、删不了时的说法；取哪几个名字由 DELETE_INSTANCE_COPY.hasDependents 定。 */
export const DELETE_BLOCKED_COPY = {
  title: (name: string) => `无法删除「${name}」`,
  /** named 是点名的一两个，total 是依赖它的总数。 */
  body: (named: readonly string[], total: number) =>
    `实例${named.map((d) => `「${d}」`).join("")}${total > named.length ? `等 ${total} 个` : ""}依赖它。请先删除依赖它的实例`,
  /** 确认框的正文：上面两句并成一段。 */
  sentence: (title: string, body: string) => `${title}：${body}。`,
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
  /** 版本 JSON 读不出来时接在原因之后：文件可能完好，要让玩家知道等占用放开或权限修好就行，不必删掉实例。 */
  unreadableHint: "请关闭占用该文件的程序或修复读取权限，重新扫描后即可恢复。",
  /**
   * 同上，但实例还带着未完成标记（装到一半，或上次补全没做完）：扫描只让版本 JSON 重新读得出来，标记还在，接着还得修复一次，
   * 不能说扫描就恢复。
   */
  unreadablePendingHint: "请关闭占用该文件的程序或修复读取权限，然后重新扫描。扫描后需要再修复一次。",
} as const;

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
  addLoader: (user: string) => `实例「${user}」正在使用它，结束后才能安装加载器`,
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

/** 依赖的实例正忙时被挡住的操作，activity 取自 BASE_ACTIVITY_LABEL。 */
export const BASE_BUSY_COPY = {
  repair: (base: string, activity: string) => `它依赖的实例「${base}」正在${activity}，结束后才能补全`,
  reinstallLoader: (base: string, activity: string) => `它依赖的实例「${base}」正在${activity}，结束后才能${REINSTALL_LOADER_LABEL}`,
  move: (base: string, activity: string) => `它依赖的实例「${base}」正在${activity}，结束后才能移动`,
  modpackUpdate: (base: string, activity: string) => `它依赖的实例「${base}」正在${activity}，结束后才能更新整合包`,
} as const;

/** 操作被实例锁挡住时的悬停提示与菜单项 hint。 */
export const INSTANCE_LOCK_REASON = {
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
  addLoaderRunning: "游戏正在运行，结束后才能安装加载器",
  addLoaderInstalling: "安装任务正在写入此实例的文件夹，完成后才能安装加载器",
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
    addLoader: "正在改动此实例的 Mod、资源或设置，完成后才能安装加载器",
  },
  /**
   * 后端以 backing_up 占着存档：备份、恢复、导出、导入或复制存档、切换隔离，游戏退出后的自动备份也算。
   * 前端分不清是哪一种，与头图的状态标签一样只说「正在处理」。
   */
  backingUp: {
    rename: "正在处理此实例的存档，完成后才能重命名",
    repair: "正在处理此实例的存档，完成后才能补全",
    reinstallLoader: `正在处理此实例的存档，完成后才能${REINSTALL_LOADER_LABEL}`,
    delete: "正在处理此实例的存档，完成后才能删除",
    move: "正在处理此实例的存档，完成后才能移动",
    modpackUpdate: "正在处理此实例的存档，完成后才能更新整合包",
    clone: "正在处理此实例的存档，完成后才能复制",
    upgrade: "正在处理此实例的存档，完成后才能升级",
    addLoader: "正在处理此实例的存档，完成后才能安装加载器",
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
    addLoader: "实例正在移动到其他游戏目录，完成后才能安装加载器",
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
    addLoader: "正在复制此实例，完成后才能安装加载器",
  },
} as const;

/** 整合包名全是 Windows 不允许的字符、整理完什么都不剩时，新实例的默认名。 */
export const MODPACK_FALLBACK_NAME = "整合包";
