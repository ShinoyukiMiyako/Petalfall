// 状态岛的定级引擎：吃状态容器整理出的快照（Activities），产出主岛、副岛与面板的视图。
// 保持时间与倒计时排在状态岛自己的时钟上；进度、速度、时长这类连续量不发变化，只请时钟出一帧。

import { formatElapsed, formatSpeed, percent } from "../../domain/format";
import type {
  EngineCauseType,
  Face,
  FaceInstance,
  IslandCause,
  IslandView,
  Row,
  RowSection,
  Value,
} from "../../lib/island/types";
import type {
  Activities,
  AlertActivity,
  EndedActivity,
  EngineOptions,
  GameActivity,
  IslandEngine,
  LaunchActivity,
  TaskActivity,
} from "./activity";

/** 警报占主岛的时长，到期降为「刚刚」。 */
export const ALERT_HOLD_MS = 5000;
/** 「刚刚」在面板关着时的存活时长。 */
export const RECENT_TTL_MS = 20000;
/** 「下载完成」保持的时长。 */
export const DONE_HOLD_MS = 1600;

type Listener = (view: IslandView, prev: IslandView, cause: IslandCause) => void;

interface LaunchRec {
  act: LaunchActivity;
  readonly order: number;
  readonly smooth: Value;
  target: number;
}

interface TaskRec {
  act: TaskActivity;
  smooth: Value | null;
  target: number;
}

interface Holder<T> {
  act: T;
}

interface AlertRec {
  act: AlertActivity;
  state: "alert" | "recent" | "gone";
  at: number;
  expiresAt: number;
  /** 面板开着时冻结的剩余毫秒；没冻结为 null。 */
  frozen: number | null;
  cancel: (() => void) | null;
}

interface DoneHold {
  readonly rec: TaskRec;
  readonly at: number;
  cancel: (() => void) | null;
}

interface Group {
  readonly order: number;
  face(compact: boolean): Face;
  rows(): Row[];
}

const EMPTY: Activities = {
  launches: [],
  games: [],
  ended: [],
  alerts: [],
  tasks: [],
  queued: 0,
  finished: new Set<string>(),
};

// 同一 ingest 里认出多件事时只发一次变化，取最能说明这次变化的那个
const CAUSE_PRIORITY: readonly EngineCauseType[] = [
  "crash",
  "launch",
  "running",
  "exit",
  "task-done",
  "task-add",
  "task-next",
  "task-end",
  "task-queue",
  "alert-end",
  "ended-end",
  "recent-expire",
];

const none = (): null => null;

function clamp01(v: number): number {
  return Math.min(1, Math.max(0, v));
}

function faceSig(f: Face | null): string {
  return f === null ? "-" : `${f.key}/${f.more}/${f.compact ? 1 : 0}`;
}

/** 视图的结构：只有这些变了才算一次变化，文字与连续量不算。 */
function structure(v: IslandView): string {
  return [
    v.layout,
    faceSig(v.main),
    faceSig(v.under),
    faceSig(v.side),
    String(v.recentCount),
    v.panel.map((r) => `${r.key}/${r.section}/${r.state}`).join(","),
  ].join("|");
}

function asRow(face: Face, section: RowSection, state: Row["state"]): Row {
  return Object.assign(face, { section, state });
}

export function createIslandEngine(options: EngineOptions): IslandEngine {
  const { clock, now, dismiss, reduced } = options;

  const listeners = new Set<Listener>();
  let pending: Array<[IslandView, IslandView, IslandCause]> = [];
  let delivering = false;
  let disposed = false;

  let snap: Activities = EMPTY;
  let primed = false;
  let panelOpen = false;
  let order = 0;
  let rev = 0;

  const launches = new Map<string, LaunchRec>();
  const games = new Map<string, Holder<GameActivity>>();
  const ended = new Map<string, Holder<EndedActivity>>();
  const tasks = new Map<string, TaskRec>();
  const known = new Map<string, AlertRec>();
  let held: AlertRec | null = null;
  /** 最新的在前。 */
  let recents: AlertRec[] = [];
  let focus: TaskRec | null = null;
  let done: DoneHold | null = null;
  let taskOrder: number | null = null;
  let tickCancel: (() => void) | null = null;

  // 同一实例同名时给同一个对象：渲染器按引用认方块该不该交接
  const instCache = new Map<string, FaceInstance>();
  function inst(id: string, name: string): FaceInstance {
    const hit = instCache.get(id);
    if (hit !== undefined && hit.name === name) return hit;
    const next = Object.freeze({ id, name });
    instCache.set(id, next);
    return next;
  }

  // ---- 进度平滑 ----

  // 同一会话或任务的进度只增不减（后端分批上报时会回落），新值经弹簧送到，节拍与进度条的平滑一致；
  // 减少动画时不平滑，直接取新值
  function pushProgress(rec: { smooth: Value | null; target: number }, p: number | null): Value | null {
    if (p === null) return rec.smooth;
    if (Number.isNaN(p)) throw new Error("状态岛收到的进度是 NaN");
    const v = clamp01(p);
    if (rec.smooth === null) {
      rec.target = v;
      return clock.value(v);
    }
    if (v > rec.target) {
      rec.target = v;
      if (reduced()) rec.smooth.set(v);
      else rec.smooth.spring(v, "settle");
    }
    return rec.smooth;
  }

  // ---- 面 ----

  function launchFace(rec: LaunchRec, compact: boolean): Face {
    const progress = () => rec.smooth.get();
    return {
      group: "launch",
      key: `launch:${rec.act.sessionId}`,
      kind: "launch",
      tone: "loading",
      inst: inst(rec.act.instanceId, rec.act.title),
      icon: null,
      sessionId: rec.act.sessionId,
      taskId: null,
      get title() {
        return rec.act.title;
      },
      get label() {
        return rec.act.label;
      },
      get labelSet() {
        return rec.act.labelSet;
      },
      more: 0,
      compact,
      progress,
      speed: none,
      clock: none,
      // 100% 等于已经进了游戏，那时这一面已换成游戏中
      percent: () => percent(progress(), true),
      remain: none,
      hold: null,
    };
  }

  function gameFace(h: Holder<GameActivity>, compact: boolean, more: number): Face {
    return {
      group: "games",
      key: `game:${h.act.sessionId}`,
      kind: "game",
      tone: "running",
      inst: inst(h.act.instanceId, h.act.title),
      icon: null,
      sessionId: h.act.sessionId,
      taskId: null,
      get title() {
        return h.act.title;
      },
      get label() {
        return h.act.label;
      },
      labelSet: null,
      more,
      compact,
      progress: none,
      speed: none,
      clock: () => formatElapsed(now() - h.act.since),
      percent: none,
      remain: none,
      hold: null,
    };
  }

  function endedFace(h: Holder<EndedActivity>, compact: boolean): Face {
    return {
      group: "games",
      key: `ended:${h.act.sessionId}`,
      kind: "ended",
      tone: "neutral",
      inst: inst(h.act.instanceId, h.act.title),
      icon: null,
      sessionId: h.act.sessionId,
      taskId: null,
      get title() {
        return h.act.title;
      },
      get label() {
        return h.act.label;
      },
      labelSet: null,
      more: 0,
      compact,
      progress: none,
      speed: none,
      clock: () => (h.act.elapsedMs === null ? null : formatElapsed(h.act.elapsedMs)),
      percent: none,
      remain: none,
      hold: null,
    };
  }

  function taskFace(rec: TaskRec, compact: boolean, more: number): Face {
    const progress = () => (rec.act.progress === null || rec.smooth === null ? null : rec.smooth.get());
    return {
      group: "task",
      key: `task:${rec.act.taskId}`,
      kind: "task",
      tone: "accent",
      inst: null,
      icon: rec.act.icon,
      sessionId: null,
      taskId: rec.act.taskId,
      get title() {
        return rec.act.title;
      },
      get label() {
        return rec.act.label;
      },
      labelSet: null,
      more,
      compact,
      progress,
      speed: () => (rec.act.speed === null ? null : formatSpeed(rec.act.speed)),
      clock: none,
      percent: () => {
        const p = progress();
        return p === null ? null : percent(p);
      },
      remain: none,
      hold: null,
    };
  }

  function doneFace(d: DoneHold, compact: boolean, more: number): Face {
    const rec = d.rec;
    return {
      group: "task",
      key: `done:${rec.act.taskId}`,
      kind: "done",
      tone: "accent",
      inst: null,
      icon: rec.act.icon,
      sessionId: null,
      taskId: rec.act.taskId,
      get title() {
        return rec.act.title;
      },
      get label() {
        return rec.act.doneLabel;
      },
      labelSet: null,
      more,
      compact,
      progress: () => 1,
      speed: none,
      clock: none,
      percent: none,
      remain: () => Math.max(0, d.at + DONE_HOLD_MS - clock.now()),
      hold: DONE_HOLD_MS,
    };
  }

  function alertFace(a: AlertRec): Face {
    return {
      group: "alert",
      key: `alert:${a.act.sessionId}`,
      kind: "alert",
      tone: "danger",
      inst: inst(a.act.instanceId, a.act.title),
      icon: null,
      sessionId: a.act.sessionId,
      taskId: null,
      get title() {
        return a.act.title;
      },
      get label() {
        return a.act.label;
      },
      labelSet: null,
      more: 0,
      compact: false,
      progress: none,
      speed: none,
      clock: none,
      percent: none,
      remain: () => (a.state === "alert" ? Math.max(0, a.at + ALERT_HOLD_MS - clock.now()) : 0),
      hold: ALERT_HOLD_MS,
    };
  }

  function recentFace(r: AlertRec): Face {
    return {
      group: "recent",
      key: `recent:${r.act.sessionId}`,
      kind: "recent",
      tone: "neutral",
      inst: inst(r.act.instanceId, r.act.title),
      icon: null,
      sessionId: r.act.sessionId,
      taskId: null,
      get title() {
        return r.act.title;
      },
      get label() {
        return r.act.label;
      },
      labelSet: null,
      more: 0,
      compact: false,
      progress: none,
      speed: none,
      clock: none,
      percent: none,
      remain: () => {
        if (r.state === "gone") return 0;
        if (r.frozen !== null) return r.frozen;
        return Math.max(0, r.expiresAt - clock.now());
      },
      hold: RECENT_TTL_MS,
    };
  }

  // ---- 视图 ----

  /** 快照里的顺序就是开始的先后，最新的在末尾；这里按新到旧取出对应的记录。 */
  function newestFirst<T>(ids: readonly string[], map: Map<string, T>): T[] {
    const out: T[] = [];
    for (let i = ids.length - 1; i >= 0; i--) {
      const rec = map.get(ids[i]);
      if (rec === undefined) throw new Error(`状态岛引擎丢了记录 ${ids[i]}`);
      out.push(rec);
    }
    return out;
  }

  function taskMore(): number {
    return (done !== null ? tasks.size : tasks.size - 1) + snap.queued;
  }

  function buildView(nextRev: number): IslandView {
    const stack: Group[] = [];

    const launching = newestFirst(
      snap.launches.map((l) => l.sessionId),
      launches,
    );
    if (launching.length > 0) {
      const head = launching[0];
      stack.push({
        order: head.order,
        face: (compact) => launchFace(head, compact),
        rows: () => launching.map((rec) => asRow(launchFace(rec, false), "now", "active")),
      });
    }

    if (done !== null || focus !== null) {
      if (taskOrder === null) throw new Error("状态岛的下载组没有先后号");
      const d = done;
      const f = focus;
      const others = newestFirst(
        snap.tasks.map((t) => t.taskId),
        tasks,
      ).filter((rec) => rec !== f);
      stack.push({
        order: taskOrder,
        face: (compact) => {
          if (d !== null) return doneFace(d, compact, taskMore());
          if (f === null) throw new Error("状态岛的下载组没有焦点任务");
          return taskFace(f, compact, taskMore());
        },
        rows: () => {
          const head = d !== null ? doneFace(d, false, 0) : f !== null ? taskFace(f, false, 0) : null;
          if (head === null) throw new Error("状态岛的下载组没有焦点任务");
          return [asRow(head, "now", "active"), ...others.map((rec) => asRow(taskFace(rec, false, 0), "now", "active"))];
        },
      });
    }

    stack.sort((a, b) => b.order - a.order);

    // 游戏组排在主动操作之后，不参与先后比较
    const playing = newestFirst(
      snap.games.map((g) => g.sessionId),
      games,
    );
    const over = newestFirst(
      snap.ended.map((e) => e.sessionId),
      ended,
    );
    if (playing.length > 0) {
      const head = playing[0];
      stack.push({
        order: 0,
        face: (compact) => gameFace(head, compact, playing.length - 1),
        // 刚结束的那局还留在状态容器里时照样有行，否则面板会从列表直接跳成剩下那局的详情
        rows: () => [
          ...playing.map((h) => asRow(gameFace(h, false, 0), "now", "active")),
          ...over.map((h) => asRow(endedFace(h, false), "now", "active")),
        ],
      });
    } else if (over.length > 0) {
      stack.push({
        order: 0,
        face: (compact) => endedFace(over[0], compact),
        rows: () => over.map((h) => asRow(endedFace(h, false), "now", "active")),
      });
    }

    const alert = held;
    // 什么都没有时让最新的「刚刚」占主岛，否则岛整个消失，面板就打不开了
    const recentOnMain = alert === null && stack.length === 0 && recents.length > 0;
    const top = recentOnMain ? recentFace(recents[0]) : stack.length > 0 ? stack[0].face(false) : null;
    const side = stack.length > 1 ? stack[1].face(true) : null;
    const main = alert !== null ? alertFace(alert) : top;
    const under = alert !== null ? top : null;
    const layout = main === null ? "none" : side === null ? "single" : "dual";

    const panel: Row[] = [];
    if (alert !== null) panel.push(asRow(alertFace(alert), "now", "active"));
    for (const g of stack) panel.push(...g.rows());
    for (const r of recents) panel.push(asRow(recentFace(r), "recent", "active"));

    return { rev: nextRev, layout, main, under, side, recentCount: recents.length, panel };
  }

  let view: IslandView = buildView(0);

  // ---- 投递 ----

  // 监听方在回调里再触发变化（比如见岛消失就收起面板）时，新变化排到本轮之后，保证各监听方看到同样的先后
  function commit(next: IslandView, cause: IslandCause): void {
    const prev = view;
    rev = next.rev;
    view = next;
    pending.push([next, prev, cause]);
    syncTicker();
    if (delivering) return;
    delivering = true;
    try {
      for (let item = pending.shift(); item !== undefined; item = pending.shift()) {
        const [v, p, c] = item;
        for (const fn of [...listeners]) fn(v, p, c);
      }
    } finally {
      pending = [];
      delivering = false;
    }
  }

  function emit(type: EngineCauseType): void {
    commit(buildView(rev + 1), { type });
  }

  // ---- 游戏计时 ----

  function gameShown(): boolean {
    const shown = (f: Face | null) => f !== null && f.kind === "game";
    if (shown(view.main) || shown(view.under) || shown(view.side)) return true;
    return panelOpen && view.panel.some((r) => r.kind === "game");
  }

  // 游戏时长每秒变一次：对齐焦点那局的整秒请一帧，别的时候时钟可以挂起
  function syncTicker(): void {
    const want = gameShown();
    if (!want) {
      if (tickCancel !== null) {
        tickCancel();
        tickCancel = null;
      }
      return;
    }
    if (tickCancel !== null) return;
    const head = snap.games[snap.games.length - 1];
    const elapsed = now() - head.since;
    const phase = ((elapsed % 1000) + 1000) % 1000;
    tickCancel = clock.after(1000 - phase, () => {
      tickCancel = null;
      clock.requestFrame();
      syncTicker();
    });
  }

  // ---- 警报与「刚刚」 ----

  function freeze(r: AlertRec): void {
    if (r.cancel !== null) {
      r.cancel();
      r.cancel = null;
    }
    r.frozen = Math.max(0, r.expiresAt - clock.now());
  }

  function demote(a: AlertRec, when: number): void {
    if (a.cancel !== null) {
      a.cancel();
      a.cancel = null;
    }
    if (held === a) held = null;
    a.state = "recent";
    a.expiresAt = when + RECENT_TTL_MS;
    if (panelOpen) {
      freeze(a);
    } else {
      a.cancel = clock.after(Math.max(0, a.expiresAt - clock.now()), () => {
        a.cancel = null;
        a.state = "gone";
        recents = recents.filter((r) => r !== a);
        emit("recent-expire");
        dismiss(a.act.sessionId);
      });
    }
    recents.unshift(a);
  }

  function raise(act: AlertActivity): void {
    if (held !== null) demote(held, clock.now());
    const a: AlertRec = { act, state: "alert", at: clock.now(), expiresAt: 0, frozen: null, cancel: null };
    a.cancel = clock.after(ALERT_HOLD_MS, () => {
      a.cancel = null;
      demote(a, a.at + ALERT_HOLD_MS);
      emit("alert-end");
    });
    held = a;
    known.set(act.sessionId, a);
  }

  function dropAlert(sid: string, a: AlertRec, causes: Set<EngineCauseType>): void {
    if (a.cancel !== null) {
      a.cancel();
      a.cancel = null;
    }
    known.delete(sid);
    if (a.state === "alert") {
      held = null;
      causes.add("alert-end");
    } else if (a.state === "recent") {
      recents = recents.filter((r) => r !== a);
      causes.add("recent-expire");
    }
    a.state = "gone";
  }

  // ---- 下载组 ----

  function taskFaceKey(): string | null {
    if (done !== null) return `done:${done.rec.act.taskId}`;
    if (focus !== null) return `task:${focus.act.taskId}`;
    return null;
  }

  function latestTask(): TaskRec | null {
    const last = snap.tasks[snap.tasks.length - 1];
    if (last === undefined) return null;
    const rec = tasks.get(last.taskId);
    if (rec === undefined) throw new Error(`状态岛引擎丢了任务 ${last.taskId}`);
    return rec;
  }

  function endDone(): void {
    done = null;
    focus = latestTask();
    if (focus !== null) {
      emit("task-next");
    } else {
      taskOrder = null;
      emit("task-end");
    }
  }

  // ---- ingest ----

  function ingest(next: Activities): void {
    if (disposed) throw new Error("状态岛引擎已经销毁");
    const first = !primed;
    primed = true;
    // 要在换成新快照之前取：剩余数里含快照的排队数，换完再取就看不出只有排队数变了
    const prevKey = taskFaceKey();
    const prevMore = prevKey === null ? 0 : taskMore();
    snap = next;
    const causes = new Set<EngineCauseType>();

    const alertIds = new Set(next.alerts.map((a) => a.sessionId));
    const gameIds = new Set(next.games.map((g) => g.sessionId));

    // 启动
    const launchIds = new Set<string>();
    for (const act of next.launches) {
      launchIds.add(act.sessionId);
      const rec = launches.get(act.sessionId);
      if (rec === undefined) {
        const fresh: LaunchRec = { act, order: ++order, smooth: clock.value(clamp01(act.progress)), target: clamp01(act.progress) };
        launches.set(act.sessionId, fresh);
        causes.add("launch");
      } else {
        rec.act = act;
        pushProgress(rec, act.progress);
      }
    }
    for (const sid of [...launches.keys()]) {
      if (launchIds.has(sid)) continue;
      launches.delete(sid);
      causes.add(gameIds.has(sid) ? "running" : alertIds.has(sid) ? "crash" : "exit");
    }

    // 游戏
    for (const act of next.games) {
      const h = games.get(act.sessionId);
      if (h === undefined) {
        games.set(act.sessionId, { act });
        causes.add("running");
      } else {
        h.act = act;
      }
    }
    for (const sid of [...games.keys()]) {
      if (gameIds.has(sid)) continue;
      games.delete(sid);
      causes.add(alertIds.has(sid) ? "crash" : "exit");
    }

    // 已结束
    const endedIds = new Set<string>();
    for (const act of next.ended) {
      endedIds.add(act.sessionId);
      const h = ended.get(act.sessionId);
      if (h === undefined) {
        ended.set(act.sessionId, { act });
        causes.add("exit");
      } else {
        h.act = act;
      }
    }
    for (const sid of [...ended.keys()]) {
      if (endedIds.has(sid)) continue;
      ended.delete(sid);
      causes.add("ended-end");
    }

    // 警报：建立时就已在的直接算「刚刚」；后来的占主岛
    for (const sid of [...known.keys()]) {
      const a = known.get(sid);
      if (a === undefined) throw new Error(`状态岛引擎丢了警报 ${sid}`);
      if (!alertIds.has(sid)) dropAlert(sid, a, causes);
    }
    for (const act of next.alerts) {
      const a = known.get(act.sessionId);
      if (a !== undefined) {
        a.act = act;
        continue;
      }
      if (first) {
        const r: AlertRec = { act, state: "alert", at: clock.now(), expiresAt: 0, frozen: null, cancel: null };
        known.set(act.sessionId, r);
        demote(r, clock.now());
        // 出现方式与保持到期降成「刚刚」相同
        causes.add("alert-end");
      } else {
        raise(act);
        causes.add("crash");
      }
    }

    // 下载
    const taskIds = new Set<string>();
    for (const act of next.tasks) {
      taskIds.add(act.taskId);
      const rec = tasks.get(act.taskId);
      if (rec === undefined) {
        const fresh: TaskRec = { act, smooth: null, target: 0 };
        fresh.smooth = pushProgress(fresh, act.progress);
        tasks.set(act.taskId, fresh);
      } else {
        rec.act = act;
        rec.smooth = pushProgress(rec, act.progress);
      }
    }
    for (const id of [...tasks.keys()]) if (!taskIds.has(id)) tasks.delete(id);

    if (focus !== null && !taskIds.has(focus.act.taskId)) {
      const finishedFocus = focus;
      focus = null;
      if (next.finished.has(finishedFocus.act.taskId) && done === null) {
        const d: DoneHold = { rec: finishedFocus, at: clock.now(), cancel: null };
        d.cancel = clock.after(DONE_HOLD_MS, () => {
          d.cancel = null;
          endDone();
        });
        done = d;
        causes.add("task-done");
      }
    }
    if (done === null) focus = latestTask();
    const nextKey = taskFaceKey();
    if (prevKey === null && nextKey !== null) {
      taskOrder = ++order;
      causes.add("task-add");
    } else if (prevKey !== null && nextKey === null) {
      taskOrder = null;
      causes.add("task-end");
    } else if (prevKey !== null && nextKey !== null) {
      if (prevKey !== nextKey && !causes.has("task-done")) causes.add("task-next");
      if (taskMore() !== prevMore) causes.add("task-queue");
    }

    const built = buildView(rev + 1);
    if (structure(built) === structure(view)) {
      // 只是进度、速度、文字在变：不发变化，请一帧让渲染器现读
      clock.requestFrame();
      return;
    }
    // 第一次送入也按普通变化发：挂载后状态岛演着入场，而不是直接出现
    const type = CAUSE_PRIORITY.find((t) => causes.has(t));
    if (type === undefined) throw new Error("状态岛引擎认不出这次结构变化的起因");
    commit(built, { type });
  }

  // ---- 面板 ----

  function setPanelOpen(open: boolean): void {
    if (disposed) throw new Error("状态岛引擎已经销毁");
    if (open === panelOpen) return;
    panelOpen = open;
    if (open) {
      for (const r of recents) freeze(r);
      emit("panel");
      return;
    }
    // 开着时「刚刚」不倒计时，开着时新降级的也直接进了面板，所以关上时全部算展示过
    const shown = recents;
    for (const r of shown) r.state = "gone";
    recents = [];
    emit("panel");
    for (const r of shown) dismiss(r.act.sessionId);
  }

  function dispose(): void {
    if (disposed) return;
    disposed = true;
    if (tickCancel !== null) tickCancel();
    tickCancel = null;
    for (const a of known.values()) if (a.cancel !== null) a.cancel();
    if (done !== null && done.cancel !== null) done.cancel();
    listeners.clear();
    pending = [];
  }

  return {
    get view() {
      return view;
    },
    on(fn) {
      listeners.add(fn);
      return () => {
        listeners.delete(fn);
      };
    },
    ingest,
    setPanelOpen,
    dispose,
  };
}
