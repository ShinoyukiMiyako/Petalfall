// 状态岛引擎的输入：把状态容器里的会话与任务整理成「正在发生的事」。sources.ts 负责从会话与任务读出这份快照，
// engine.ts 只认这份快照，不直接读状态容器的类型。

import type { Clock, IslandCause, IslandEnginePort, IslandView } from "../../lib/island/types";

export interface EngineOptions {
  /** 状态岛的时钟：保持时间与倒计时都排在它上面。 */
  readonly clock: Clock;
  /** 墙上时钟（毫秒），只用来算游戏时长。 */
  now(): number;
  /** 让外层收起一个会话（「刚刚」到期或看过之后）。 */
  dismiss(sessionId: string): void;
  /** 减少动画是否生效；每次送入进度时现读。生效时进度不平滑，直接取新值。 */
  reduced(): boolean;
}

export interface IslandEngine extends IslandEnginePort {
  /** 结构性变化时回调；进度、时长这类连续量不触发。返回退订函数。 */
  on(fn: (view: IslandView, prev: IslandView, cause: IslandCause) => void): () => void;
  /** 状态容器变化时送入最新快照。 */
  ingest(activities: Activities): void;
  dispose(): void;
}

export interface LaunchActivity {
  readonly sessionId: string;
  readonly instanceId: string;
  /** 实例名；查不到实例时是实例 id。 */
  readonly title: string;
  /** 阶段名；玩家点了取消、还没停下时是「正在结束」的那句。 */
  readonly label: string;
  /** 启动期间可能出现的全部阶段名（按当前语言），含此刻的 label：状态岛按最宽的一条留宽。 */
  readonly labelSet: readonly string[];
  /** 0 到 1，单调不减。 */
  readonly progress: number;
}

export interface GameActivity {
  readonly sessionId: string;
  readonly instanceId: string;
  readonly title: string;
  /** 运行中的说法；点了结束、还没停下时是「正在结束」的那句。 */
  readonly label: string;
  /** 进入运行的时刻（墙上时钟，毫秒）。 */
  readonly since: number;
}

/** 刚正常结束或被取消、还留在状态容器里的那一小段时间。 */
export interface EndedActivity {
  readonly sessionId: string;
  readonly instanceId: string;
  readonly title: string;
  readonly label: string;
  /** 本局玩了多久（毫秒）；没进过游戏就结束的为 null。 */
  readonly elapsedMs: number | null;
}

/** 崩溃或启动失败，还没被玩家收起的会话。 */
export interface AlertActivity {
  readonly sessionId: string;
  readonly instanceId: string;
  readonly title: string;
  readonly label: string;
}

export interface TaskActivity {
  readonly taskId: string;
  readonly title: string;
  /** art/Icon 的图标名。 */
  readonly icon: string;
  /** 这个任务此刻在做什么（阶段或状态的说法）。 */
  readonly label: string;
  /** 它完成后停留的那一面写什么（「已完成」的那句）：完成的任务不再出现在快照里，说法要事先带上。 */
  readonly doneLabel: string;
  /** 0 到 1；大小未知时为 null。 */
  readonly progress: number | null;
  /** 字节每秒；没有速度可言时为 null。 */
  readonly speed: number | null;
}

export interface Activities {
  /** 正在启动的各局，按开始的先后。 */
  readonly launches: readonly LaunchActivity[];
  /** 正在运行的各局，按进入运行的先后。 */
  readonly games: readonly GameActivity[];
  readonly ended: readonly EndedActivity[];
  readonly alerts: readonly AlertActivity[];
  /** 正在进行（不含暂停）的任务，按开始的先后。 */
  readonly tasks: readonly TaskActivity[];
  /** 排队中的任务数。 */
  readonly queued: number;
  /** 这份快照里已经完成的任务 id：引擎据此认出「刚才还在进行、现在完成了」的任务。 */
  readonly finished: ReadonlySet<string>;
}
