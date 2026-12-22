import type { ConfigDto } from "../../../config";
import { IpcError } from "../../../errors";
import { checkInstanceName, unreadableNameChar, type InstanceActivity, type InstanceDto, type NameRule } from "../../../instances";
import type { MockArgs } from "../../types";
import { handlers as configHandlers } from "../config";
import { mockModFileCount } from "../mods";
import { type MockInstance, instances } from "./state";

export const NAME_MESSAGES: Record<Exclude<NameRule, "unreadable">, string> = {
  empty: "请输入实例名称",
  too_long: "名称最多 32 个字",
  illegal_char: '名称中不能包含 \\ / : * ? " < > | 这些字符',
  reserved: "Windows 不允许将此名称用作文件夹名",
  leading_dot: "名称不能以 . 开头",
  duplicate: "已存在同名实例，请使用其他名称",
};

/** 名称不满足一条规则时的说明与 detail，与后端一致：Java 读不了的带上是哪个字符。 */
export function mockNameProblem(name: string, rule: NameRule): { message: string; detail: { rule: NameRule; name: string; char?: string } } {
  if (rule !== "unreadable") return { message: NAME_MESSAGES[rule], detail: { rule, name } };
  const char = unreadableNameChar(name);
  if (char === null) throw new Error(`mock：「${name}」里没有 Java 读不了的字符`);
  return { message: `此电脑上的 Java 无法读取「${char}」，请更换此字符`, detail: { rule, name, char } };
}

/** 假装系统代码页只表示得了这些非 ASCII 字符；null 为什么字符都表示得了。 */
export let nameCharset: string | null = null;

export function setMockNameCharset(charset: string | null): void {
  nameCharset = charset;
}
// 实例上的全部占用，键不分大小写，与后端 InstanceLocks 一致：同一实例可以同时有几件兼容的事。
// usedBy 只在 inherited 时有：正以这个实例为基底的那个实例；readsOnly 为真时那个实例只读这里（移到其他游戏目录）。
export const holds = new Map<string, { token: number; id: string; activity: InstanceActivity; usedBy: string | null; readsOnly: boolean }[]>();
let nextHoldToken = 0;

// ---------------------------------------------------------------- 共用

export function str(args: MockArgs, key: string): string {
  const value = args[key];
  if (typeof value !== "string") throw new Error(`mock：${key} 应为字符串`);
  return value;
}

export function optStr(args: MockArgs, key: string): string | null {
  const value = args[key];
  if (value === null || value === undefined) return null;
  if (typeof value !== "string") throw new Error(`mock：${key} 应为字符串或 null`);
  return value;
}

export function invalid(field: string, reason: string, message: string, extra: Record<string, unknown> = {}): IpcError {
  return new IpcError("invalid_argument", message, { field, reason, ...extra });
}

export function isSafeId(id: string): boolean {
  return id !== "" && !id.startsWith(".") && !/[\\/:\0]/.test(id);
}

export function find(id: string): MockInstance | undefined {
  return instances.find((i) => i.dto.id === id);
}

/** 与后端一样：id 不能安全拼进路径报 invalid_argument，不存在报 version_not_installed。 */
export function requireInstance(id: string): MockInstance {
  if (!isSafeId(id)) throw invalid("id", "unsafe_id", `实例 id 不合法：${JSON.stringify(id)}`, { id });
  const found = find(id);
  if (!found) throw new IpcError("version_not_installed", `本地未安装版本 ${id}`, { id });
  return found;
}

/** 与后端的改名、新建与复制一致：按实例名规则校验，不分大小写查重。like 是照着谁的布局判 Java 读不读得了，新建为 null。 */
export function checkMockName(name: string, current: string | null, like: string | null): void {
  const rule = checkInstanceName(
    name,
    instances.map((i) => i.dto.id),
    current,
    like === null || nameOnJavaPathOf(requireInstance(like)),
  );
  if (rule === null) return;
  const { message, detail } = mockNameProblem(name, rule);
  throw new IpcError("invalid_argument", `实例名称「${name}」不可用：${message}`, { field: "name", ...detail });
}

/** 同一实例上几件事并行时的先后：实例自己的事（备份存档也算）最要紧，Mod 与设置的改动其次，被当作基底最后，与后端的 report_rank 一致。 */
function reportRank(activity: InstanceActivity): number {
  if (activity === "modifying") return 1;
  if (activity === "inherited") return 2;
  return 0;
}

/** 有几件事并行时报最值得界面知道的那一件。 */
export function activityOf(id: string): InstanceActivity | null {
  const held = holds.get(id.toLowerCase());
  if (held === undefined) return null;
  let primary = held[0];
  for (const entry of held) if (reportRank(entry.activity) < reportRank(primary.activity)) primary = entry;
  return primary.activity;
}

/** 版本 id 此刻在做的事，口径同列表的 activity。不在实例库里的依赖版本也从这张表上取，与后端共用一张占用表一致。 */
export function mockVersionActivity(id: string): InstanceActivity | null {
  return activityOf(id);
}

/** 正以它为基底的实例；有几个时报最早占到的那个，与 instance_busy 报的是同一个。 */
export function usedByOf(id: string): string | null {
  const held = holds.get(id.toLowerCase());
  if (held === undefined) return null;
  const user = held.find((h) => h.usedBy !== null);
  return user === undefined ? null : user.usedBy;
}

/** 继承链上第一个容不下基底占用的基底，与后端 InstanceLocks::blocking_base 一致。 */
export function baseBusyOf(id: string): InstanceDto["base_busy"] {
  for (const base of mockInheritanceChain(id)) {
    const held = holds.get(base.toLowerCase());
    const conflicts = held === undefined ? [] : held.filter((h) => !compatible("inherited", h.activity));
    if (conflicts.length > 0) {
      let conflict = conflicts[0];
      for (const h of conflicts) if (reportRank(h.activity) < reportRank(conflict.activity)) conflict = h;
      return { id: base, activity: conflict.activity };
    }
  }
  return null;
}

const ACTIVITY_LABELS: Record<InstanceActivity, string> = {
  installing: "安装",
  repairing: "补全文件",
  renaming: "重命名",
  deleting: "删除",
  launching: "启动",
  running: "运行",
  modifying: "改动 Mod、资源或设置",
  inherited: "被其他实例使用",
  backing_up: "处理存档",
  moving: "移动到其他游戏目录",
  cloning: "复制",
  upgrading: "升级游戏版本",
};

/**
 * 两件事能否同时在一个实例上进行，与后端 InstanceActivity::compatible_with 同一张表：Mod、资源与设置的改动彼此兼容，
 * 也与启动、运行中的游戏、存档备份兼容；被别的实例当作基底时，基底照样能改动、备份存档，几个实例也能同时以它为基底，基底自己的
 * 启动、运行与之互斥（游戏映射着 natives，用它的实例写不了）；备份要读整个存档，游戏开着会边写边打包，所以与启动、运行互斥，
 * 同一实例也只备份一份，兼容集合比运行宽，游戏退出后才能原地转过去；复制只整份读实例目录，只与另一份复制、被当作基底并行；
 * 新建、补全、改名、删除、移到其他游戏目录、升级游戏版本会挪走或重写整个目录，与任何事都互斥。
 */
function compatible(a: InstanceActivity, b: InstanceActivity): boolean {
  if (a === "modifying") return b === "modifying" || b === "launching" || b === "running" || b === "backing_up" || b === "inherited";
  if (a === "inherited") return b === "modifying" || b === "backing_up" || b === "inherited" || b === "cloning";
  if (a === "cloning") return b === "cloning" || b === "inherited";
  if (a === "backing_up") return b === "modifying" || b === "inherited";
  return (a === "launching" || a === "running") && b === "modifying";
}

/**
 * 已有的一份占用容不容得下再来一份 activity，与后端 Hold::admits 一致：先看两件事本身；移动只读基底，基底的游戏已经跑起来时
 * 另行放行，基底还在启动时不行（启动会补写客户端 jar）。
 */
function admits(held: { activity: InstanceActivity; readsOnly: boolean }, activity: InstanceActivity, readsOnly: boolean): boolean {
  return compatible(activity, held.activity) || (readsOnly && held.activity === "running") || (held.readsOnly && activity === "running");
}

/** 实例上的一份占用。release 放开它；setActivity 只用于转向兼容集合不比原来窄的事（启动转运行、运行转备份）。 */
export interface MockInstanceHold {
  release(): void;
  setActivity(activity: InstanceActivity): void;
}

/** 实例连同基底的占用。intoBackup 是后端的 into_backup：游戏退出转自动备份，实例原地转成备份，基底当即放开。 */
export interface MockChainHold extends MockInstanceHold {
  intoBackup(): void;
}

/** instance_busy 的形状与后端 busy() 一致：detail 带实例 id 与正在做的事，基底占用再带正在用它的实例。 */
export function busyError(id: string, activity: InstanceActivity, usedBy: string | null = null): IpcError {
  if (usedBy !== null) {
    return new IpcError("instance_busy", `实例 ${id} 正在被实例 ${usedBy} 使用，请稍后重试`, { id, activity, used_by: usedBy });
  }
  return new IpcError("instance_busy", `实例 ${id} 正在${ACTIVITY_LABELS[activity]}，请稍后重试`, { id, activity });
}

/** 占住实例做 activity；有与它不兼容的事在做时报 instance_busy，形状与后端一致。 */
export function acquireMockInstance(id: string, activity: InstanceActivity): MockInstanceHold {
  if (activity === "inherited") throw new Error("mock：基底占用要记下使用者，只经 acquireMockInstanceWithBases 占");
  return hold(id, activity, null, false);
}

/**
 * 占住实例 id 做 activity，同时以它的名义占住继承链上的基底 bases，与后端 acquire_with_bases 一致：先占实例自己，
 * 再依次占基底，任一处冲突报 instance_busy（基底被占时 detail.id 是那个基底），已占到的一并放开；与 id 同名或
 * 彼此只差大小写的基底只占一次。setActivity 只改实例自己那一份。
 */
export function acquireMockInstanceWithBases(id: string, activity: InstanceActivity, bases: readonly string[]): MockChainHold {
  const own = acquireMockInstance(id, activity);
  const keys = new Set([id.toLowerCase()]);
  let held: MockInstanceHold[] = [];
  const readsOnly = activity === "moving";
  try {
    for (const base of bases) {
      const key = base.toLowerCase();
      if (keys.has(key)) continue;
      keys.add(key);
      held.push(hold(base, "inherited", id, readsOnly));
    }
  } catch (error) {
    for (const h of held) h.release();
    own.release();
    throw error;
  }
  return {
    release: () => {
      for (const h of held) h.release();
      own.release();
    },
    setActivity: (next) => own.setActivity(next),
    intoBackup: () => {
      own.setActivity("backing_up");
      for (const h of held) h.release();
      held = [];
    },
  };
}

/**
 * id 继承链上除它自己以外的实例，由近及远，与后端 inheritance_chain 一致：链上某一环不在时停在那一环（它的 id
 * 已收进结果），判环不分大小写。
 */
export function mockInheritanceChain(id: string): string[] {
  const seen = new Set([id.toLowerCase()]);
  const chain: string[] = [];
  let current = find(id);
  while (current !== undefined && current.inheritsFrom !== null) {
    const parent = current.inheritsFrom;
    if (seen.has(parent.toLowerCase())) break;
    seen.add(parent.toLowerCase());
    chain.push(parent);
    current = instances.find((i) => i.dto.id.toLowerCase() === parent.toLowerCase());
  }
  return chain;
}

function hold(id: string, activity: InstanceActivity, usedBy: string | null, readsOnly: boolean): MockInstanceHold {
  const key = id.toLowerCase();
  const held = holds.get(key);
  // 冲突有几处时报列表里也报的那一件，与后端同一优先级；同级时报最早占到的
  const conflicts = held === undefined ? [] : held.filter((h) => !admits(h, activity, readsOnly));
  if (conflicts.length > 0) {
    let conflict = conflicts[0];
    for (const h of conflicts) if (reportRank(h.activity) < reportRank(conflict.activity)) conflict = h;
    throw busyError(id, conflict.activity, conflict.usedBy);
  }
  const entry = { token: nextHoldToken, id, activity, usedBy, readsOnly };
  nextHoldToken += 1;
  holds.set(key, held === undefined ? [entry] : [...held, entry]);
  const ownEntry = () => {
    const list = holds.get(key);
    const found = list === undefined ? undefined : list.find((h) => h.token === entry.token);
    if (list === undefined || found === undefined) throw new Error(`mock：实例 ${id} 的这份占用（${activity}）已经放开`);
    return { list, found };
  };
  return {
    release: () => {
      const { list } = ownEntry();
      const rest = list.filter((h) => h.token !== entry.token);
      if (rest.length === 0) holds.delete(key);
      else holds.set(key, rest);
      // 占着实例时装、删的 Mod 与存档（含 Mod mock 里的改动）此刻都已落盘；实例已删掉或改了名就不在这个键下了
      const instance = instances.find((i) => i.dto.id.toLowerCase() === key);
      if (instance !== undefined) noteVersionDirData(instance);
    },
    setActivity: (next) => {
      ownEntry().found.activity = next;
    },
  };
}

/**
 * 清理不再使用的文件之前的核对，与后端 ScopedLocks::sweep 一致：游戏目录里有改 Mod、存档备份以外的占用时报
 * instance_busy，有几处时报列表里也报的那一件。
 */
export function assertMockSweepAllowed(): void {
  let conflict: { id: string; activity: InstanceActivity; usedBy: string | null } | null = null;
  for (const held of holds.values()) {
    for (const h of held) {
      if (h.activity === "modifying" || h.activity === "backing_up") continue;
      if (conflict === null || reportRank(h.activity) < reportRank(conflict.activity)) conflict = h;
    }
  }
  if (conflict !== null) throw busyError(conflict.id, conflict.activity, conflict.usedBy);
}

/** 占着实例执行 work，结束（含异步完成与失败）即放开；同步的处理函数仍同步返回。 */
export function withMockInstance<T>(id: string, activity: InstanceActivity, work: () => T): T {
  const hold = acquireMockInstance(id, activity);
  let result: T;
  try {
    result = work();
  } catch (error) {
    hold.release();
    throw error;
  }
  if (result instanceof Promise) return result.finally(() => hold.release()) as T;
  hold.release();
  return result;
}

export function acquire(id: string, activity: InstanceActivity): () => void {
  const hold = acquireMockInstance(id, activity);
  return () => hold.release();
}

export function dependentsOf(id: string): string[] {
  return instances.filter((i) => i.inheritsFrom === id).map((i) => i.dto.id);
}

export function ensureNoDependents(id: string): void {
  const dependents = dependentsOf(id);
  if (dependents.length > 0) {
    throw new IpcError("instance_has_dependents", `实例 ${id} 被 ${dependents.join("、")} 依赖，无法重命名或删除`, { id, dependents });
  }
}

/**
 * 隔离生效值，与后端 is_isolated 同一顺序：版本目录的 mods 或 saves 里有内容就强制隔离；其次实例覆盖；跟随全局时按模拟配置里的
 * 全局档位，与后端 policy_isolates 同一张表：装了任一加载器（OptiFine、LiteLoader 也算）为模组版本，不是正式版为非正式版。
 */
export function isolatedOf(instance: MockInstance): boolean {
  if (instance.versionDirData) return true;
  const { isolation } = instance.settings;
  if (isolation === "enabled") return true;
  if (isolation === "disabled") return false;
  const modded = instance.dto.loaders.length > 0;
  const nonRelease = !instance.dto.is_release;
  const policy = (configHandlers.get_config({}) as ConfigDto).isolation_policy;
  switch (policy) {
    case "disabled":
      return false;
    case "mod_loaders_only":
      return modded;
    case "non_release_only":
      return nonRelease;
    case "mod_loaders_and_non_release":
      return modded || nonRelease;
    case "all":
      return true;
  }
}

/** 隔离时实例的 Mod 与存档都在版本目录里，按此刻有没有重记 versionDirData；不隔离时动的是共用目录，版本目录原样。 */
export function noteVersionDirData(instance: MockInstance): void {
  if (!isolatedOf(instance)) return;
  instance.versionDirData = mockModFileCount(instance.dto.id) > 0 || instance.content.worlds.length > 0;
}

/** 指定版本目录的 mods、saves 里有没有内容；给 false 即实例的 Mod 与存档都放在共用的 .minecraft 里，关掉隔离不再被强制隔离挡住。 */
export function setMockVersionDirData(id: string, has: boolean): void {
  requireInstance(id).versionDirData = has;
}

/** 与后端一致：没有继承别的版本、或隔离的实例，名字落在启动时交给 Java 的路径上；损坏的不算。 */
export function nameOnJavaPathOf(instance: MockInstance): boolean {
  return instance.dto.status === "ready" && (instance.inheritsFrom === null || isolatedOf(instance));
}
