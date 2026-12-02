// 实例的锁定矩阵：什么操作被什么挡住。实例页、实例库、启动入口与侧栏共用一份，与后端的占用规则对应，不提前禁用的话只能等后端以 instance_busy 拒绝。

import type { InstanceSummary } from "./adapt";
import type { BaseBlockingActivity } from "./types";

/** 别的实例正以它为基底：那个实例启动到游戏退出、补全或导入整合包期间要读写这里的客户端 jar 与 natives，移到其他游戏目录期间要把这里的版本 JSON 与客户端 jar 带过去。 */
export interface InheritedLock {
  kind: "inherited";
  /** 正在用它的实例。 */
  usedBy: string;
}

/**
 * 继承链上的基底正忙：补全与移动要占住基底，它在运行（移动只读基底，运行不挡移动）或目录正被重写时，任务一开工就被后端拒绝。
 * 启动同样以 inherited 占住基底，与这里的任何一种活动都不兼容。
 */
export interface BaseBusyLock {
  kind: "base_busy";
  /** 挡路的那个基底。 */
  base: string;
  activity: BaseBlockingActivity;
}

/**
 * 锁的来源：本实例的游戏会话、安装或补全任务、正在移到其他游戏目录、正在复制、后端正在改动 Mod、资源或设置，正在备份、恢复、
 * 导出存档，或别的实例正以它为基底。
 */
export type InstanceLock = "running" | "installing" | "moving" | "cloning" | "modifying" | "backing_up" | InheritedLock;

/** 后端占着实例、又不挡 Mod 操作的两种活动。 */
type HeldActivity = "modifying" | "backing_up";

/** 实例忙碌时各类操作的锁：null 为可用，否则为禁用原因的种类。 */
export interface InstanceLocks {
  /** 启用、停用、更新、移除 Mod 与回滚。 */
  mods: "running" | "installing" | "moving" | "cloning" | null;
  rename: InstanceLock | null;
  /** 补全游戏文件：安装中显示「进行中」而不是禁用原因。它要占基底，所以与移动一样看基底忙不忙。 */
  repair: InstanceLock | BaseBusyLock | null;
  delete: "running" | "moving" | "cloning" | HeldActivity | InheritedLock | null;
  /**
   * 启动：正在移走、正在复制、被当作基底、继承链上的基底正忙（不论在做什么）都会挡住，依次报。存档正忙另由 savesBusy 判定，
   * 它还要看前端排着的存档任务；别的局占着加载或工作目录另由准入判定（state/selectors 的 launchAdmission）。
   */
  launch: InheritedLock | BaseBusyLock | "moving" | "cloning" | null;
  /** 移到其他游戏目录：要读整个实例目录并从继承链上的基底带走客户端 jar，所以与补全一样也看基底忙不忙；只读基底，基底在运行不挡。 */
  move: InstanceLock | BaseBusyLock | null;
  /** 复制：整份读实例目录。游戏、安装、移动、改动、备份挡它；被当作基底、另一份复制不挡（复制任务在前端排队）。 */
  clone: Exclude<InstanceLock, InheritedLock | "cloning"> | null;
  /** 升级游戏版本与回滚升级：重写版本 JSON、客户端 jar 与 Mod，与一切互斥；不占基底，不看基底。 */
  upgrade: InstanceLock | null;
}

/**
 * busy：本实例的会话在准备、下载、启动或运行中（JVM 占着 Mod 文件，Windows 下改名、替换、删除都会失败）。
 * installing：安装或补全任务正在写这个实例的目录。
 * modifying：后端正占着实例改动 Mod、资源或设置。backingUp：后端正在备份、恢复或导出存档（游戏退出后的
 * 自动备份也算）。两者都与 Mod 改动兼容，所以不锁 Mod 操作；但与改名、删除、补全、移动互斥，不提前禁用的话
 * 只能等后端以 instance_busy 拒绝后再报错。后端只报告一种活动，两者不会同时为真。
 * usedBy：正以它为基底的实例。基底照样能改动 Mod，所以不锁 Mod 操作；改名、删除、补全、移动会挪走或重写它的目录，
 * 与之互斥；启动也互斥，游戏映射着 natives 时用它的实例写不了。几种原因同时在时报实例自己的事。
 * baseBusy：继承链上容不下基底占用的基底。后端先占实例自己、再占基底，所以它排在所有实例自己的原因之后。移动只读基底，
 * 基底的游戏已经跑起来时后端照样放行；报的是 running 时，它往上的基底都被那一局占着，也不挡移动。启动中的基底仍挡着：
 * 启动会补写客户端 jar。启动以它为基底的实例不论基底在做什么都挡，排在移动与被当作基底之后。
 * moving：实例正被移到其他游戏目录（前端排着的移动任务也算），后端记为与一切互斥，什么都做不了；排在游戏与安装之后，
 * 它们在跑时移动根本开不了工。
 * cloning：实例正被整份复制（前端排着的复制任务也算），排在移动之后；后端只让它与另一份复制、被当作基底并行，所以复制锁
 * 不看它（复制任务在前端排队），启动、删除与其余文件操作都被它挡住。
 */
export function instanceLocks(
  busy: boolean,
  installing: boolean,
  modifying: boolean,
  usedBy: string | null,
  backingUp: boolean,
  baseBusy: InstanceSummary["baseBusy"],
  moving: boolean,
  cloning: boolean,
): InstanceLocks {
  const held: HeldActivity | null = backingUp ? "backing_up" : modifying ? "modifying" : null;
  const inherited: InheritedLock | null = usedBy === null ? null : { kind: "inherited", usedBy };
  const occupied = held !== null ? held : inherited;
  const fileLock = busy ? "running" : installing ? "installing" : moving ? "moving" : cloning ? "cloning" : null;
  const dirLock = fileLock !== null ? fileLock : occupied;
  const baseLock: BaseBusyLock | null = baseBusy === null ? null : { kind: "base_busy", base: baseBusy.id, activity: baseBusy.activity };
  const chainLock = dirLock !== null ? dirLock : baseLock;
  const readBaseLock = baseLock !== null && baseLock.activity === "running" ? null : baseLock;
  return {
    mods: fileLock,
    rename: dirLock,
    repair: chainLock,
    delete: busy ? "running" : moving ? "moving" : cloning ? "cloning" : occupied,
    launch: moving ? "moving" : cloning ? "cloning" : inherited !== null ? inherited : baseLock,
    move: dirLock !== null ? dirLock : readBaseLock,
    clone: fileLock !== null && fileLock !== "cloning" ? fileLock : held,
    upgrade: dirLock,
  };
}

/**
 * 按实例摘要算的锁。busy 是本实例的会话在准备、下载、启动或运行中。实例页与实例库的卡片同一份判定。
 * 后端报着启动或运行而前端没有会话（例如界面重载后）时同样算在跑。
 */
export function locksOf(inst: Pick<InstanceSummary, "status" | "activity" | "usedBy" | "baseBusy">, busy: boolean): InstanceLocks {
  const running = busy || inst.activity === "launching" || inst.activity === "running";
  return instanceLocks(
    running,
    inst.status === "installing",
    inst.activity === "modifying",
    inst.usedBy,
    inst.activity === "backing_up",
    inst.baseBusy,
    inst.activity === "moving",
    inst.activity === "cloning",
  );
}
