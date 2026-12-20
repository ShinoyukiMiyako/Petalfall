// 固定的服务器：把固定列表与状态查询的结果拼成行，「固定服务器」菜单该列什么，以及行上的「加入」用哪个实例。

import type { InstanceSummary } from "../../domain/adapt";
import type { BaseBusyLock } from "../../domain/instance-locks";
import type { LaunchAdmission } from "../../domain/types";
import { MENU_MAX_ACTIONS } from "../../ui/Menu";
import type { KnownServerDto, PinnedServerDto, ServerStatusDto } from "../../state/queries/home";
import type { ResourceStatus } from "../../state/resource";
import { launchAdmission, sameAdmission } from "../../state/selectors";
import type { SessionState } from "../../state/session";
import type { LauncherState } from "../../state/store";

/** 信号格数的延迟分界（毫秒）：< 60 四格、< 120 三格、< 200 两格，其余一格。 */
export const SIGNAL_THRESHOLDS_MS = [60, 120, 200] as const;
export const SIGNAL_BARS = 4;

export type SignalQuality = "good" | "fair" | "poor";

export function signalBars(latencyMs: number): 1 | 2 | 3 | 4 {
  if (latencyMs < SIGNAL_THRESHOLDS_MS[0]) return 4;
  if (latencyMs < SIGNAL_THRESHOLDS_MS[1]) return 3;
  if (latencyMs < SIGNAL_THRESHOLDS_MS[2]) return 2;
  return 1;
}

/** 三格及以上 ok 色、两格 warn 色、一格 danger 色。 */
export function signalQuality(bars: number): SignalQuality {
  if (bars >= 3) return "good";
  if (bars === 2) return "fair";
  return "poor";
}

export type ServerSignal =
  /** 测速中：还没有这台的状态，或恢复联网后正在重测、手里只有断网期间的结果。 */
  | { kind: "pending" }
  | { kind: "online"; latencyMs: number; bars: 1 | 2 | 3 | 4; quality: SignalQuality }
  | { kind: "unreachable" }
  /** 本机离线，测速暂停：这时连不上说明不了服务器宕机，不下结论。 */
  | { kind: "paused" };

export type ServerPopulation =
  | { kind: "online"; online: number; max: number }
  /** 连不上，但记得上次连通时的在线人数。 */
  | { kind: "last-seen"; at: number; online: number }
  | { kind: "none" };

export interface ServerRow {
  name: string;
  address: string;
  /** 记住的「加入」用实例 id；没记住为 null。不保证它此刻还在实例列表里，见 joinPlan。 */
  instance: string | null;
  versionName: string | null;
  motd: string | null;
  favicon: string | null;
  signal: ServerSignal;
  population: ServerPopulation;
  /**
   * 这台还没有任何测速结果、而测速请求正在路上：版本、MOTD 与在线人数随后才到，行要先给它们留好位置。
   * 请求失败、没有在测时等不来结果，不算。
   */
  awaiting: boolean;
}

function signalOf(status: ServerStatusDto): ServerSignal {
  if (!status.reachable) return { kind: "unreachable" };
  if (status.latency_ms === null) throw new Error(`服务器 ${status.address} 标为连通却没有延迟`);
  const bars = signalBars(status.latency_ms);
  return { kind: "online", latencyMs: status.latency_ms, bars, quality: signalQuality(bars) };
}

function populationOf(status: ServerStatusDto): ServerPopulation {
  if (status.reachable) {
    return status.online !== null && status.max !== null ? { kind: "online", online: status.online, max: status.max } : { kind: "none" };
  }
  if (status.last_seen_at !== null && status.last_online !== null) return { kind: "last-seen", at: status.last_seen_at, online: status.last_online };
  return { kind: "none" };
}

/**
 * 手里这份测速结果能不能下连通结论。后端单台测速分不出本机断网与服务器宕机，所以用全应用的联网状态来分：
 * - live：联网时测的，照常判定；
 * - paused：本机离线，测速暂停；
 * - retesting：已恢复联网，但手里的结果是断网期间测的（断网时进主页、改固定列表照样会测），重测回来之前不算数。
 */
export type ProbeState = "live" | "paused" | "retesting";

/**
 * 整批测速失败的提示此刻挂哪一次的失败。重测途中（每 60 秒的重测、点「重试」）测速结果会先回到加载或后台重取，
 * 这一轮成没成要等它回来：途中沿用上一轮的结论，提示不随每次重测消失又出现、卡底不跟着反复伸缩。
 */
export function shownProbeError(status: { status: ResourceStatus; error: Error | null; refreshing: boolean }, previous: Error | null): Error | null {
  if (status.status === "error") return status.error;
  if (status.status === "ready" && !status.refreshing) return null;
  return previous;
}

/**
 * 固定列表与状态按地址对位（状态查询原样回传查询用的地址）。固定列表刚变、状态还没跟上时，
 * 新加的那台没有状态，显示测速中。
 *
 * 结果不能下结论时不把每台都标成连不上：本机离线时每台的信号都是暂停，恢复联网后在重测的每台都是测速中；
 * 版本、MOTD、在线人数与上次在线照旧取手里的结果。
 * probing：测速请求此刻在路上（首测、周期重测、固定列表变了之后的重测）。断网时照样会测，回来的结果照样显示人数。
 */
export function serverRows(pinned: readonly PinnedServerDto[], statuses: readonly ServerStatusDto[] | undefined, probe: ProbeState, probing: boolean): ServerRow[] {
  const byAddress = new Map((statuses === undefined ? [] : statuses).map((s) => [s.address, s]));
  const paused: ServerSignal = { kind: "paused" };
  const pending: ServerSignal = { kind: "pending" };
  return pinned.map((server) => {
    const status = byAddress.get(server.address);
    if (status === undefined) {
      return {
        name: server.name,
        address: server.address,
        instance: server.instance,
        versionName: null,
        motd: null,
        favicon: null,
        signal: probe === "paused" ? paused : pending,
        population: { kind: "none" },
        awaiting: probing,
      };
    }
    // 结果不算数时也先判一遍：标为连通却没有延迟是契约破坏，不因为暂停或重测而放过
    const signal = signalOf(status);
    return {
      name: server.name,
      address: server.address,
      instance: server.instance,
      versionName: status.version_name,
      motd: status.motd,
      favicon: status.favicon,
      signal: probe === "live" ? signal : probe === "paused" ? paused : pending,
      population: populationOf(status),
      awaiting: false,
    };
  });
}

/** 可以固定的服务器：多人游戏列表里还没固定的，按列表顺序。刚固定的还没选过加入用的实例。 */
export function pinCandidates(known: readonly KnownServerDto[]): PinnedServerDto[] {
  return known.filter((s) => !s.pinned).map((s) => ({ name: s.name, address: s.address, instance: null }));
}

export interface PinMenuPlan {
  /** 直接列在加号菜单里的服务器。 */
  inline: PinnedServerDto[];
  /** 放不下时菜单末尾「全部 N 台服务器」的 N，打开弹窗挑选；放得下为 null。 */
  overflow: number | null;
}

/** 加号菜单里留给服务器的可操作项：末尾的「输入地址…」总要占一项。 */
export const PIN_MENU_SLOTS = MENU_MAX_ACTIONS - 1;

/**
 * 加号菜单怎么排：菜单的可操作项有上限、也不支持子菜单，候选放得下就全部列出；放不下时列前面几台，
 * 再留一项给「全部 N 台服务器」打开弹窗，这样每台服务器都有入口，连同「输入地址…」菜单项数也不超过上限。
 */
export function pinMenuPlan(candidates: readonly PinnedServerDto[]): PinMenuPlan {
  if (candidates.length <= PIN_MENU_SLOTS) return { inline: [...candidates], overflow: null };
  return { inline: candidates.slice(0, PIN_MENU_SLOTS - 1), overflow: candidates.length };
}

// ---------------------------------------------------------------- 加入服务器

/** 能用来加入服务器的实例：就绪，且版本的启动参数支持直接加入服务器。 */
export function canJoinWith(inst: Pick<InstanceSummary, "status" | "quickPlay">): boolean {
  return inst.status === "ready" && inst.quickPlay !== null && inst.quickPlay.multiplayer;
}

/** 实例选择里列出的实例：只列能加入的，按上次游玩倒序；没玩过的排在后面，彼此保持实例列表的顺序。 */
export function joinCandidates(instances: readonly InstanceSummary[]): InstanceSummary[] {
  return instances
    .filter(canJoinWith)
    .map((inst, index) => ({ inst, index }))
    .sort((a, b) => {
      const x = a.inst.lastPlayedAt;
      const y = b.inst.lastPlayedAt;
      if (x !== y) return x === null ? 1 : y === null ? -1 : y - x;
      return a.index - b.index;
    })
    .map((entry) => entry.inst);
}

/** 实例选择默认选中谁：当前选中的实例在候选里就选它，否则第一项；没有候选为 null。 */
export function defaultJoinChoice(candidates: readonly InstanceSummary[], selectedInstanceId: string | null): string | null {
  if (selectedInstanceId !== null && candidates.some((i) => i.id === selectedInstanceId)) return selectedInstanceId;
  const first = candidates[0];
  return first === undefined ? null : first.id;
}

/** 占着游戏进程的一局：实例 id 与它在加载还是运行。 */
export interface BusySession {
  instanceId: string;
  phase: "loading" | "running";
}

/** 加载或运行中的各局（按开局先后）只留实例 id 与在加载还是运行。 */
export function busySessions(active: readonly Pick<SessionState, "instanceId" | "phase">[]): BusySession[] {
  return active.map((session) => ({ instanceId: session.instanceId, phase: session.phase === "running" ? "running" : "loading" }));
}

/**
 * 两份占用列表逐项的实例与阶段都相同。订阅时按值比较：会话因下载进度与游戏日志每 100 ms 换一份，
 * 映射出的对象每次都是新的，按引用比较会让订阅它的卡片跟着重渲染。
 */
export function sameBusySessions(a: readonly BusySession[], b: readonly BusySession[]): boolean {
  return a.length === b.length && a.every((item, i) => item.instanceId === b[i].instanceId && item.phase === b[i].phase);
}

/** 实例列表里此刻被准入规则挡住的一个实例与原因。 */
export interface AdmissionBlock {
  instanceId: string;
  admission: LaunchAdmission;
}

/**
 * 实例列表里此刻被准入规则（state/selectors 的 launchAdmission）挡住的各实例，按列表顺序，不挡的不列。
 * 卡片按值订阅它（sameAdmissionBlocks），别的局只是推进下载进度、刷日志时不重渲染。
 */
export function admissionBlocks(state: Pick<LauncherState, "sessions" | "instances">): AdmissionBlock[] {
  const blocks: AdmissionBlock[] = [];
  for (const inst of state.instances) {
    const admission = launchAdmission(state, inst);
    if (admission !== null) blocks.push({ instanceId: inst.id, admission });
  }
  return blocks;
}

export function sameAdmissionBlocks(a: readonly AdmissionBlock[], b: readonly AdmissionBlock[]): boolean {
  return a.length === b.length && a.every((item, i) => item.instanceId === b[i].instanceId && sameAdmission(item.admission, b[i].admission));
}

/**
 * 某个实例此刻为什么不能拿来加入：它自己正在启动或运行，正在移到别的游戏目录或正在复制（排着的任务也算），存档正在备份、恢复或导出，
 * 别的实例正以它为基底，继承链上的基底正忙（这些由后端以 instance_busy 拒绝启动），或者被准入规则挡住（后端报 busy）。
 */
export type JoinBlock =
  | { kind: "busy"; phase: BusySession["phase"] }
  | { kind: "moving" }
  | { kind: "cloning" }
  | { kind: "backingUp" }
  | { kind: "inherited"; usedBy: string }
  | BaseBusyLock
  | LaunchAdmission;

/**
 * 能拿来加入为 null。busy 是加载或运行中的各局，这里只看这个实例自己的那一局；别的局挡不挡由准入规则说了算，
 * admissions 是 admissionBlocks 的结果。savesBusy 是存档正忙的实例 id。
 * 与启动入口、存档行「进入」同一口径：移动排在存档之前，存档先于基底，准入最后。
 */
export function joinBlock(
  inst: Pick<InstanceSummary, "id" | "usedBy" | "activity" | "baseBusy">,
  busy: readonly BusySession[],
  savesBusy: readonly string[],
  admissions: readonly AdmissionBlock[],
): JoinBlock | null {
  const own = busy.find((session) => session.instanceId === inst.id);
  if (own !== undefined) return { kind: "busy", phase: own.phase };
  if (inst.activity === "moving") return { kind: "moving" };
  if (inst.activity === "cloning") return { kind: "cloning" };
  if (savesBusy.includes(inst.id)) return { kind: "backingUp" };
  if (inst.usedBy !== null) return { kind: "inherited", usedBy: inst.usedBy };
  if (inst.baseBusy !== null) return { kind: "base_busy", base: inst.baseBusy.id, activity: inst.baseBusy.activity };
  const blocked = admissions.find((b) => b.instanceId === inst.id);
  return blocked === undefined ? null : blocked.admission;
}

/**
 * 记住的实例已经不在实例列表里。比对口径与 joinPlan 相同。listed 为假（实例列表还没读出来或读取失败）时手里的列表是空的，
 * 下不了这个结论。
 */
export function rememberedGone(remembered: string | null, instances: readonly InstanceSummary[], listed: boolean): boolean {
  return listed && remembered !== null && !instances.some((i) => i.id === remembered);
}

export type JoinPlan =
  /** 记住的实例可用：点「加入」直接以它启动并进服。 */
  | { kind: "direct"; instanceId: string }
  /** 记住的实例正在启动或运行：按钮带原因禁用。 */
  | { kind: "busy"; instanceId: string; phase: BusySession["phase"] }
  /** 记住的实例正在移到别的游戏目录：按钮带原因禁用。 */
  | { kind: "moving"; instanceId: string }
  /** 记住的实例正在复制：按钮带原因禁用。 */
  | { kind: "cloning"; instanceId: string }
  /** 记住的实例正在备份、恢复或导出存档：按钮带原因禁用。 */
  | { kind: "backingUp"; instanceId: string }
  /** 记住的实例正被别的实例当作基底：按钮带原因禁用。 */
  | { kind: "inherited"; instanceId: string; usedBy: string }
  /** 记住的实例继承链上的基底正忙：按钮带原因禁用。 */
  | (BaseBusyLock & { instanceId: string })
  /** 记住的实例被准入规则挡住（另一局正在加载，或另一局占着同一个工作目录）：按钮带原因禁用。 */
  | (LaunchAdmission & { instanceId: string })
  /** 没记住，或记住的实例已经不在、损坏、在安装、版本不支持：弹实例选择。 */
  | { kind: "pick" };

/**
 * 行上的「加入」怎么走。记住的实例只有仍在实例列表里、就绪、版本支持加入服务器时才算数（被删除或换了游戏目录后
 * 同名的未必是同一个），否则按没记住处理。别的实例只是在运行、又不与它共用工作目录时照常直接启动，两局并存。
 */
export function joinPlan(
  remembered: string | null,
  instances: readonly InstanceSummary[],
  busy: readonly BusySession[],
  savesBusy: readonly string[],
  admissions: readonly AdmissionBlock[],
): JoinPlan {
  if (remembered === null) return { kind: "pick" };
  const inst = instances.find((i) => i.id === remembered);
  if (inst === undefined || !canJoinWith(inst)) return { kind: "pick" };
  const block = joinBlock(inst, busy, savesBusy, admissions);
  return block === null ? { kind: "direct", instanceId: inst.id } : { ...block, instanceId: inst.id };
}
