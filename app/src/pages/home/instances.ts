// 主页上与实例挑选、滚轮切卡有关的纯函数：「继续游玩」大卡的实例序列、信息标签、存档挑选与滚轮手势步进。

import type { InstanceSummary } from "../../domain/adapt";
import type { WorldDto } from "../../state/queries/instance";

/** 一个条目上最多几枚标签，与 Tag 组件约定的上限一致：再多就挤成一团，哪一枚都读不清。 */
export const HERO_TAG_LIMIT = 3;

/** 触控板或高分滚轮累计满多少像素跨过一张实例卡。 */
export const WHEEL_STEP_PX = 56;
/** 单次像素滚轮步进不低于此值时视为离散滚轮的一格刻度，当场切一张。 */
export const WHEEL_NOTCH_PX = 80;
/** 两次滚轮事件间隔超过此时长（毫秒）时清零触控板余量，不让上一次滑动的尾数带进下一次。 */
export const WHEEL_IDLE_MS = 160;

export type HeroTag =
  | { kind: "version"; mcVersion: string }
  | { kind: "loader" }
  | { kind: "modpack"; name: string; version: string | null }
  | { kind: "mods"; count: number };

/**
 * 「继续游玩」大卡的信息标签，按游戏版本、加载器、整合包、Mod 数的先后取前 HERO_TAG_LIMIT 枚。
 * 整合包实例四样都有时让出 Mod 数：整合包的名字与版本比数量更能说明这是哪个实例，数量在实例页里看得到。
 * Mod 数为 0 或数不出来（损坏、设置读不出）时不挂。
 */
export function heroTags(inst: InstanceSummary): HeroTag[] {
  const tags: HeroTag[] = [];
  if (inst.mcVersion !== null) tags.push({ kind: "version", mcVersion: inst.mcVersion });
  tags.push({ kind: "loader" });
  if (inst.modpack !== null) tags.push({ kind: "modpack", name: inst.modpack.name, version: inst.modpack.version });
  if (inst.modCount !== null && inst.modCount > 0) tags.push({ kind: "mods", count: inst.modCount });
  return tags.slice(0, HERO_TAG_LIMIT);
}

/** 排序用的新近度：玩过按上次游玩，没玩过按创建时刻；两者都没有为 null，排在最后。 */
export function recencyOf(inst: InstanceSummary): number | null {
  if (inst.lastPlayedAt !== null) return inst.lastPlayedAt;
  return inst.createdAt;
}

/**
 * 算上本次运行里刚发起的启动时刻（游戏还在跑、尚未退出落盘进 lastPlayedAt 时）：
 * 有启动或游玩时刻的取两者较晚的一个，都没有的退回创建时刻。有实际启动/游玩记录的实例永远排在从未启动过的新建实例前面。
 */
export function launchRecencyOf(inst: InstanceSummary, sessionStarts?: ReadonlyMap<string, number>): { launched: boolean; at: number | null } {
  const sessionAt = sessionStarts?.get(inst.id) ?? null;
  const playedAt = inst.lastPlayedAt;
  if (sessionAt !== null || playedAt !== null) {
    const at = sessionAt === null ? playedAt : playedAt === null ? sessionAt : Math.max(sessionAt, playedAt);
    return { launched: true, at };
  }
  return { launched: false, at: inst.createdAt };
}

function byRecencyDesc(a: InstanceSummary, b: InstanceSummary): number {
  const ra = recencyOf(a);
  const rb = recencyOf(b);
  if (ra === null && rb === null) return 0;
  if (ra === null) return 1;
  if (rb === null) return -1;
  return rb - ra;
}

/** 按新近度倒序（稳定排序，同值保持实例列表顺序）。 */
export function sortByRecency(instances: readonly InstanceSummary[]): InstanceSummary[] {
  return [...instances].sort(byRecencyDesc);
}

/**
 * 「继续游玩」大卡的滚轮序列：按最晚启动优先（已启动过的按最后启动/游玩时刻倒序，从未启动过的按创建时间倒序兜底）。
 * 第一项固定是最晚启动的那个实例（一个都没启动过时是最新创建的实例）。
 */
export function heroDeckInstances(instances: readonly InstanceSummary[], sessionStarts?: ReadonlyMap<string, number>): InstanceSummary[] {
  return [...instances].sort((a, b) => {
    const ra = launchRecencyOf(a, sessionStarts);
    const rb = launchRecencyOf(b, sessionStarts);
    if (ra.launched !== rb.launched) return ra.launched ? -1 : 1;
    if (ra.at === null && rb.at === null) return 0;
    if (ra.at === null) return 1;
    if (rb.at === null) return -1;
    return rb.at - ra.at;
  });
}

/** 「继续游玩」大卡默认指向的实例：固定取最晚启动的实例；一个实例都没有时为 null。 */
export function continueTarget(instances: readonly InstanceSummary[], sessionStarts?: ReadonlyMap<string, number>): InstanceSummary | null {
  const deck = heroDeckInstances(instances, sessionStarts);
  return deck.length === 0 ? null : deck[0];
}

/** 在长度为 total 的循环序列里从 index 走 step 步后的下标。 */
export function wrapDeckIndex(index: number, step: number, total: number): number {
  if (total <= 0) return 0;
  return (((index + step) % total) + total) % total;
}

export interface WheelAccumulator {
  carry: number;
  lastAt: number;
}

export function createWheelAccumulator(): WheelAccumulator {
  return { carry: 0, lastAt: -Infinity };
}

/**
 * 把一次 wheel 事件折算成大卡切换步进（1 为下一张、-1 为上一张、0 为还在攒触控板位移）。
 * - 离散鼠标滚轮（按行/按页模式，或像素模式下单次步幅达到 WHEEL_NOTCH_PX）：每一格刻度立即切一张，连续快速拨动不吞格；
 * - 触控板连续滑动：累加像素位移到 WHEEL_STEP_PX 切一张并清零余量，反向拨动或停顿超过 WHEEL_IDLE_MS 时立即重置余量。
 */
export function wheelStep(
  event: { deltaX: number; deltaY: number; deltaMode: number },
  state: WheelAccumulator,
  now: number,
): -1 | 0 | 1 {
  const raw = Math.abs(event.deltaY) >= Math.abs(event.deltaX) ? event.deltaY : event.deltaX;
  if (raw === 0) return 0;
  if (now - state.lastAt > WHEEL_IDLE_MS || (state.carry !== 0 && Math.sign(raw) !== Math.sign(state.carry))) {
    state.carry = 0;
  }
  state.lastAt = now;
  const dir: -1 | 1 = raw > 0 ? 1 : -1;
  if (event.deltaMode !== 0 || Math.abs(raw) >= WHEEL_NOTCH_PX) {
    state.carry = 0;
    return dir;
  }
  state.carry += raw;
  if (Math.abs(state.carry) >= WHEEL_STEP_PX) {
    state.carry = 0;
    return dir;
  }
  return 0;
}

/**
 * 「继续游玩」信息行里的存档：level.dat 记的最后游玩时刻最新的那个；读不出游玩时刻的存档按目录修改时刻排在后面，
 * 两者都没有的不参与。没有可选的存档时为 null（信息行省略这一段）。
 */
export function latestWorld(worlds: readonly WorldDto[]): WorldDto | null {
  const played = worlds.filter((w): w is WorldDto & { last_played: number } => w.last_played !== null);
  if (played.length > 0) return played.reduce((a, b) => (b.last_played > a.last_played ? b : a));
  const touched = worlds.filter((w): w is WorldDto & { modified_at: number } => w.modified_at !== null);
  if (touched.length > 0) return touched.reduce((a, b) => (b.modified_at > a.modified_at ? b : a));
  return null;
}

/** 存档的显示名：level.dat 读不出名字时用目录名。 */
export function worldName(world: WorldDto): string {
  return world.name === null ? world.dir_name : world.name;
}
