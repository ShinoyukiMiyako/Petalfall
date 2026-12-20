// 状态岛陈列：不启动游戏、不下载，用页面自己维护的一份 Activities 驱动真的引擎与时钟，逐个演出各种过渡。
// 时钟用手动模式，由页面按真实帧间隔乘倍速推进：放慢时引擎的保持时间、页面里的进度与时刻表一起变慢，节奏对得上。

import { useEffect, useState } from "react";
import { Icon, type IconName } from "../../art/Icon";
import { ICON_NAMES } from "../../art/icon-paths";
import { COVER_PRESETS, type InstanceCover } from "../../art/iso/covers";
import { InstanceBlock } from "../../art/iso/InstanceBlock";
import type { GalleryEntry } from "../../dev/gallery-types";
import { GalleryRow } from "../../dev/GalleryKit";
import { formatElapsed } from "../../domain/format";
import { createClock } from "../../lib/island/clock";
import type { Clock, IslandView, LeadSlot } from "../../lib/island/types";
import { useAppearance } from "../../state/appearance";
import type { Tier } from "../tier";
import type { Activities, IslandEngine } from "./activity";
import { createIslandEngine } from "./engine";
import { IslandOutline } from "./IslandOutline";
import styles from "./IslandOutline.gallery.module.css";

interface FakeInstance {
  readonly id: string;
  readonly name: string;
  readonly cover: InstanceCover;
}

const INSTANCES: readonly FakeInstance[] = [
  { id: "sakura", name: "樱花生存", cover: COVER_PRESETS[0] },
  { id: "create", name: "机械动力", cover: COVER_PRESETS[3] },
  { id: "skyblock", name: "空岛", cover: COVER_PRESETS[6] },
];
const [INST_A, INST_B, INST_C] = INSTANCES;

const LAUNCH_MS = 2800;
const TASK_MS = 16000;
// 已结束的局在状态容器里留多久
const ENDED_HOLD_MS = 2600;
// 隐藏标签页回来时的那一帧不一次推进太久，免得过渡直接跳完
const MAX_FRAME_MS = 100;
const RATES = [1, 0.5, 0.25, 0.1] as const;
type Rate = (typeof RATES)[number];
const TIERS: readonly Tier[] = ["compact", "regular", "wide"];
// 外部推进时按这个帧长切块，与 60 Hz 帧循环每帧检查一次启动、下载是否完成的粒度一致
const STEP_FRAME_MS = 16;

// 下载速度是两条正弦的叠加，振幅之和为 3，所以恒在 9 到 15 MB/s 之间；进度按速度的积分走，快慢与显示的速度对得上
const SPEED = { base: 12, a1: 2.2, t1: 1700, a2: 0.8, t2: 610 };
const MB = 1024 * 1024;

interface SimLaunch {
  readonly sessionId: string;
  readonly instanceId: string;
  readonly startedAt: number;
}
interface SimGame {
  readonly sessionId: string;
  readonly instanceId: string;
  readonly since: number;
}
interface SimEnded {
  readonly sessionId: string;
  readonly instanceId: string;
  readonly label: string;
  readonly elapsedMs: number | null;
  readonly until: number;
}
interface SimAlert {
  readonly sessionId: string;
  readonly instanceId: string;
  readonly label: string;
}
interface SimTask {
  readonly taskId: string;
  readonly title: string;
  readonly phase1: number;
  readonly phase2: number;
  /** 同时只下一项：开始下载的时刻（时钟毫秒），排队中为 null。 */
  startedAt: number | null;
}
interface Sim {
  seq: number;
  launches: SimLaunch[];
  games: SimGame[];
  ended: SimEnded[];
  alerts: SimAlert[];
  tasks: SimTask[];
  finished: Set<string>;
}

const emptySim = (seq: number): Sim => ({ seq, launches: [], games: [], ended: [], alerts: [], tasks: [], finished: new Set() });

function instanceOf(id: string): FakeInstance {
  const inst = INSTANCES.find((i) => i.id === id);
  if (inst === undefined) throw new Error(`陈列里没有实例 ${id}`);
  return inst;
}

function speedAt(task: SimTask, e: number): number {
  return SPEED.base + SPEED.a1 * Math.sin(e / SPEED.t1 + task.phase1) + SPEED.a2 * Math.sin(e / SPEED.t2 + task.phase2);
}

function amountAt(task: SimTask, e: number): number {
  return (
    SPEED.base * e +
    SPEED.a1 * SPEED.t1 * (Math.cos(task.phase1) - Math.cos(e / SPEED.t1 + task.phase1)) +
    SPEED.a2 * SPEED.t2 * (Math.cos(task.phase2) - Math.cos(e / SPEED.t2 + task.phase2))
  );
}

function taskProgress(task: SimTask, t: number): number {
  if (task.startedAt === null) return 0;
  return Math.min(1, amountAt(task, t - task.startedAt) / (SPEED.base * TASK_MS));
}

const LAUNCH_LABELS = ["正在准备", "正在下载文件", "正在启动"] as const;

function launchLabel(p: number): string {
  if (p < 0.3) return LAUNCH_LABELS[0];
  if (p < 0.7) return LAUNCH_LABELS[1];
  return LAUNCH_LABELS[2];
}

function isIconName(name: string): name is IconName {
  return (ICON_NAMES as readonly string[]).includes(name);
}

/** 一台演出：时钟、引擎与页面维护的那份快照。 */
class Stage {
  readonly clock: Clock;
  readonly engine: IslandEngine;
  private readonly wallBase = Date.now();
  private sim: Sim = emptySim(0);
  private flow: (() => void)[] = [];
  held = false;
  rate: Rate = 1;

  constructor(private readonly changed: () => void) {
    this.clock = createClock({ manual: true });
    this.engine = createIslandEngine({
      clock: this.clock,
      now: () => this.wall(),
      dismiss: (sessionId) => {
        this.sim.alerts = this.sim.alerts.filter((a) => a.sessionId !== sessionId);
        this.sim.ended = this.sim.ended.filter((e) => e.sessionId !== sessionId);
        this.ingest();
      },
      reduced: () => document.documentElement.hasAttribute("data-sk-reduced"),
    });
    this.ingest();
  }

  /** 墙上时钟跟着这台时钟走：放慢时游戏时长也一起变慢。 */
  private wall(): number {
    return this.wallBase + this.clock.now();
  }

  /** 推进一个真实帧：按倍速推进时钟，再让快照里按时间走的部分跟上。时钟交给外部推进时什么也不做。 */
  frame(realMs: number): void {
    if (this.held) return;
    this.clock.step(Math.min(realMs, MAX_FRAME_MS) * this.rate);
    this.advance();
  }

  /** 时钟交给外部推进：帧循环不再推进它，只由 step 推进，脚本能停在确定的时刻截图。 */
  hold(held: boolean): void {
    this.held = held;
    this.changed();
  }

  /** 外部推进 ms 毫秒（时钟毫秒，不乘倍速）。按帧长切块，每块之后像帧循环一样让快照跟上，启动与下载的完成时刻与真实播放一致。 */
  step(ms: number): void {
    if (!this.held) throw new Error("时钟还由帧循环推进，先调用 holdClock(true)");
    if (!Number.isFinite(ms) || ms < 0) throw new Error(`推进的毫秒数无效：${ms}`);
    let left = ms;
    while (left > 0) {
      const d = Math.min(left, STEP_FRAME_MS);
      this.clock.step(d);
      this.advance();
      left -= d;
    }
    this.changed();
  }

  private advance(): void {
    const t = this.clock.now();
    const s = this.sim;
    let structural = false;
    const done = s.launches.filter((l) => t - l.startedAt >= LAUNCH_MS);
    if (done.length > 0) {
      s.launches = s.launches.filter((l) => !done.includes(l));
      for (const l of done) s.games.push({ sessionId: l.sessionId, instanceId: l.instanceId, since: this.wall() });
      structural = true;
    }
    const kept = s.ended.filter((e) => e.until > t);
    if (kept.length !== s.ended.length) {
      s.ended = kept;
      structural = true;
    }
    const active = s.tasks.find((k) => k.startedAt !== null);
    if (active !== undefined && taskProgress(active, t) >= 1) {
      this.complete(active);
      structural = true;
    }
    if (structural || s.launches.length > 0 || s.tasks.some((k) => k.startedAt !== null)) this.ingest();
    if (structural) this.changed();
  }

  private complete(task: SimTask): void {
    const s = this.sim;
    s.tasks = s.tasks.filter((k) => k !== task);
    s.finished.add(task.taskId);
    const next = s.tasks[0];
    if (next !== undefined) next.startedAt = this.clock.now();
  }

  private ingest(): void {
    this.engine.ingest(this.snapshot());
  }

  private snapshot(): Activities {
    const t = this.clock.now();
    const s = this.sim;
    const active = s.tasks.filter((k) => k.startedAt !== null);
    return {
      launches: s.launches.map((l) => {
        const p = Math.min(1, (t - l.startedAt) / LAUNCH_MS);
        return { sessionId: l.sessionId, instanceId: l.instanceId, title: instanceOf(l.instanceId).name, label: launchLabel(p), labelSet: LAUNCH_LABELS, progress: p };
      }),
      games: s.games.map((g) => ({ sessionId: g.sessionId, instanceId: g.instanceId, title: instanceOf(g.instanceId).name, label: "游戏中", since: g.since })),
      ended: s.ended.map((e) => ({ sessionId: e.sessionId, instanceId: e.instanceId, title: instanceOf(e.instanceId).name, label: e.label, elapsedMs: e.elapsedMs })),
      alerts: s.alerts.map((a) => ({ sessionId: a.sessionId, instanceId: a.instanceId, title: instanceOf(a.instanceId).name, label: a.label })),
      tasks: active.map((k) => {
        const started = k.startedAt;
        if (started === null) throw new Error(`任务 ${k.taskId} 还没开始下载`);
        return { taskId: k.taskId, title: k.title, icon: "download", label: "正在下载", doneLabel: "已完成", progress: taskProgress(k, t), speed: speedAt(k, t - started) * MB };
      }),
      queued: s.tasks.length - active.length,
      finished: new Set(s.finished),
    };
  }

  private act(fn: (s: Sim, t: number) => void): void {
    fn(this.sim, this.clock.now());
    this.ingest();
    this.changed();
  }

  busy(instanceId: string): "launch" | "game" | null {
    if (this.sim.launches.some((l) => l.instanceId === instanceId)) return "launch";
    if (this.sim.games.some((g) => g.instanceId === instanceId)) return "game";
    return null;
  }

  hasActiveTask(): boolean {
    return this.sim.tasks.some((k) => k.startedAt !== null);
  }

  launch(instanceId: string): void {
    if (this.busy(instanceId) !== null) return;
    this.act((s, t) => {
      // 同一实例又开一局时，上一局留下的警报与「已结束」跟着收起，与状态容器一致
      s.alerts = s.alerts.filter((a) => a.instanceId !== instanceId);
      s.ended = s.ended.filter((e) => e.instanceId !== instanceId);
      s.seq += 1;
      s.launches.push({ sessionId: `s${s.seq}`, instanceId, startedAt: t });
    });
  }

  crash(instanceId: string): void {
    const state = this.busy(instanceId);
    if (state === null) return;
    this.act((s) => {
      if (state === "launch") {
        const l = s.launches.find((x) => x.instanceId === instanceId);
        if (l === undefined) throw new Error(`实例 ${instanceId} 不在启动中`);
        s.launches = s.launches.filter((x) => x !== l);
        s.alerts.push({ sessionId: l.sessionId, instanceId, label: "启动失败" });
      } else {
        const g = s.games.find((x) => x.instanceId === instanceId);
        if (g === undefined) throw new Error(`实例 ${instanceId} 不在运行中`);
        s.games = s.games.filter((x) => x !== g);
        s.alerts.push({ sessionId: g.sessionId, instanceId, label: "已崩溃" });
      }
    });
  }

  exit(instanceId: string): void {
    const state = this.busy(instanceId);
    if (state === null) return;
    this.act((s, t) => {
      if (state === "launch") {
        const l = s.launches.find((x) => x.instanceId === instanceId);
        if (l === undefined) throw new Error(`实例 ${instanceId} 不在启动中`);
        s.launches = s.launches.filter((x) => x !== l);
        s.ended.push({ sessionId: l.sessionId, instanceId, label: "已取消", elapsedMs: null, until: t + ENDED_HOLD_MS });
      } else {
        const g = s.games.find((x) => x.instanceId === instanceId);
        if (g === undefined) throw new Error(`实例 ${instanceId} 不在运行中`);
        s.games = s.games.filter((x) => x !== g);
        s.ended.push({ sessionId: g.sessionId, instanceId, label: "已结束", elapsedMs: this.wall() - g.since, until: t + ENDED_HOLD_MS });
      }
    });
  }

  addTask(): void {
    this.act((s, t) => {
      s.seq += 1;
      const first = !s.tasks.some((k) => k.startedAt !== null);
      s.tasks.push({ taskId: `t${s.seq}`, title: `整合包文件 ${s.seq}`, phase1: Math.random() * Math.PI * 2, phase2: Math.random() * Math.PI * 2, startedAt: first ? t : null });
    });
  }

  finishTask(): void {
    const active = this.sim.tasks.find((k) => k.startedAt !== null);
    if (active === undefined) return;
    this.act(() => this.complete(active));
  }

  clear(): void {
    for (const cancel of this.flow) cancel();
    this.flow = [];
    this.act((s) => {
      this.sim = emptySim(s.seq);
    });
  }

  /** 全流程：A、B、C 三局与两项下载按固定时刻表演一遍。 */
  playFlow(): void {
    this.clear();
    const steps: readonly (readonly [number, () => void])[] = [
      [0, () => this.launch(INST_A.id)],
      [3200, () => this.launch(INST_B.id)],
      [7000, () => this.addTask()],
      [11000, () => this.addTask()],
      [14000, () => this.crash(INST_A.id)],
      [20000, () => this.finishTask()],
      [26000, () => this.launch(INST_C.id)],
      [26500, () => this.crash(INST_C.id)],
      [32000, () => this.finishTask()],
      [39000, () => this.exit(INST_B.id)],
    ];
    this.flow = steps.map(([at, fn]) => this.clock.after(at, fn));
  }

  dispose(): void {
    for (const cancel of this.flow) cancel();
    this.engine.dispose();
    this.clock.dispose();
  }
}

/** 给浏览器里的脚本用：精确走到某个时刻再截图。实例 id 见 instances。 */
interface IslandGalleryDebug {
  readonly instances: readonly string[];
  launch(instanceId: string): void;
  crash(instanceId: string): void;
  exit(instanceId: string): void;
  addTask(): void;
  finishTask(): void;
  playFlow(): void;
  clear(): void;
  /** true：时钟只由 step 推进；false：交回帧循环。 */
  holdClock(held: boolean): void;
  step(ms: number): void;
  now(): number;
}

declare global {
  interface Window {
    __islandGallery?: IslandGalleryDebug;
  }
}

function debugApi(stage: Stage): IslandGalleryDebug {
  return {
    instances: INSTANCES.map((i) => i.id),
    launch: (id) => stage.launch(instanceOf(id).id),
    crash: (id) => stage.crash(instanceOf(id).id),
    exit: (id) => stage.exit(instanceOf(id).id),
    addTask: () => stage.addTask(),
    finishTask: () => stage.finishTask(),
    playFlow: () => stage.playFlow(),
    clear: () => stage.clear(),
    holdClock: (held) => stage.hold(held),
    step: (ms) => stage.step(ms),
    now: () => stage.clock.now(),
  };
}

function renderLead(slot: LeadSlot) {
  if (slot.inst !== null) {
    const inst = instanceOf(slot.inst.id);
    return <InstanceBlock instanceId={inst.id} cover={inst.cover} width={20} />;
  }
  if (slot.icon !== null) {
    if (!isIconName(slot.icon)) throw new Error(`没有名为 ${slot.icon} 的图标`);
    return <Icon name={slot.icon} size={16} />;
  }
  throw new Error(`槽位 ${slot.id} 既没有实例也没有图标`);
}

function PanelRows({ view }: { view: IslandView }) {
  if (view.panel.length === 0) return <p className={styles.meta}>没有进行中的事</p>;
  return (
    <ul className={styles.rows}>
      {view.panel.map((row) => {
        const pct = row.percent();
        return (
          <li key={row.key} className={styles.row}>
            <span>{row.title}</span>
            <span className={styles.state}>{pct === null ? row.label : `${row.label} ${pct}`}</span>
          </li>
        );
      })}
    </ul>
  );
}

function IslandStage() {
  const { appearance, reduced, setAppearance } = useAppearance();
  const [stage, setStage] = useState<Stage | null>(null);
  const [view, setView] = useState<IslandView | null>(null);
  const [rate, setRate] = useState<Rate>(1);
  const [tier, setTier] = useState<Tier>("regular");
  const [open, setOpen] = useState(false);
  const [, bump] = useState(0);

  useEffect(() => {
    const next = new Stage(() => bump((n) => n + 1));
    setStage(next);
    setView(next.engine.view);
    const off = next.engine.on((v) => setView(v));
    let raf = 0;
    // 第一帧只记时刻、不推进：帧回调给的时间戳是这一帧开始的时刻，可能早于此处读到的 performance.now()
    let last: number | null = null;
    const loop = (now: number) => {
      if (last !== null) next.frame(now - last);
      last = now;
      raf = requestAnimationFrame(loop);
    };
    raf = requestAnimationFrame(loop);
    return () => {
      cancelAnimationFrame(raf);
      off();
      next.dispose();
    };
  }, []);

  useEffect(() => {
    if (stage !== null) stage.rate = rate;
  }, [stage, rate]);

  useEffect(() => {
    if (stage === null) return;
    window.__islandGallery = debugApi(stage);
    return () => {
      delete window.__islandGallery;
    };
  }, [stage]);

  if (stage === null || view === null) return null;

  return (
    <>
      <div className={styles.bar}>
        <span className={styles.side}>樱花生存 / 概览</span>
        <div className={styles.center}>
          <IslandOutline
            clock={stage.clock}
            engine={stage.engine}
            tier={tier}
            label="状态岛"
            panelLabel="进行中的事"
            open={open}
            onOpenChange={setOpen}
            renderLead={renderLead}
          >
            <PanelRows view={view} />
          </IslandOutline>
        </div>
        <span />
      </div>
      {INSTANCES.map((inst) => {
        const state = stage.busy(inst.id);
        return (
          <GalleryRow key={inst.id} label={inst.name}>
            <button type="button" disabled={state !== null} onClick={() => stage.launch(inst.id)}>
              启动
            </button>
            <button type="button" disabled={state === null} onClick={() => stage.crash(inst.id)}>
              崩溃
            </button>
            <button type="button" disabled={state === null} onClick={() => stage.exit(inst.id)}>
              {state === "launch" ? "取消启动" : "正常结束"}
            </button>
          </GalleryRow>
        );
      })}
      <GalleryRow label="下载任务">
        <button type="button" onClick={() => stage.addTask()}>
          新建任务
        </button>
        <button type="button" disabled={!stage.hasActiveTask()} onClick={() => stage.finishTask()}>
          完成进行中的任务
        </button>
      </GalleryRow>
      <GalleryRow label="演出">
        <button type="button" onClick={() => stage.playFlow()}>
          全流程
        </button>
        <button type="button" onClick={() => stage.clear()}>
          清空
        </button>
        <span className={styles.meta}>
          时钟 {formatElapsed(stage.clock.now())}
          {stage.held ? "（外部推进）" : ""}
        </span>
      </GalleryRow>
      <GalleryRow label="档位">
        {TIERS.map((t) => (
          <button key={t} type="button" aria-pressed={tier === t} onClick={() => setTier(t)}>
            {t}
          </button>
        ))}
      </GalleryRow>
      <GalleryRow label="倍速">
        {RATES.map((r) => (
          <button key={r} type="button" aria-pressed={rate === r} onClick={() => setRate(r)}>
            {r}×
          </button>
        ))}
        <button type="button" aria-pressed={appearance.reduceMotion} onClick={() => void setAppearance({ reduceMotion: !appearance.reduceMotion })}>
          减少动画
        </button>
        <span className={styles.meta}>{reduced ? "减少动画生效" : "完整动画"}</span>
      </GalleryRow>
    </>
  );
}

export const gallery: GalleryEntry = {
  title: "IslandOutline",
  group: "外壳",
  order: 1,
  render: () => <IslandStage />,
};
