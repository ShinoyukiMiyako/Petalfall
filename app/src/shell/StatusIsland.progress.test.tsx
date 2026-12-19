// @vitest-environment jsdom
// @module-tag heavy-page
//
// 逐帧看状态岛点开后的进度显示：详情里的进度环在加载走完时推满、留一拍再退场，列表里加载那一行的百分数逐帧走、不回退，
// 换一局时直接跳到新一局的进度。收起态的轮廓与动画由渲染器与 IslandOutline 自己的测试负责，这里换成轻替身。
// 假定时器下 framer-motion 的帧跟着假时钟走，用 stepFrames 逐帧推进。
import { MotionConfig, type MotionValue } from "framer-motion";
import { act, type ReactNode } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { stubCanvas } from "../art/illustrations/test-canvas";
import { PHASE_LABEL } from "../copy/flows";
import { GAME_EXIT_EVENT, LAUNCH_PHASE_EVENT } from "../ipc/launch";
import { COMPLETION_HOLD_S } from "../lib/progress-display";
import { LauncherProvider, useLauncher, type LauncherApi } from "../state/launcher";
import type { SessionState } from "../state/session";
import { render, stepFrames, stubMatchMedia, stubResizeObserver, type Rendered } from "../test/dom";
import type { IpcRecorder } from "../test/fake-bridge";
import { bootOverrides, deferred, emit, instanceDto, resetRecorder, settle } from "../test/launcher";
import { MIN_VISIBLE_PROGRESS } from "../ui/ProgressBar";
import type { IslandOutlineProps } from "./island/IslandOutline";
import { OverlayRoot } from "./overlay";
import { ShellProvider } from "./shell";
import { StatusIsland, useIslandProgress } from "./StatusIsland";
import styles from "./StatusIsland.module.css";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

// 收起态的轮廓替身：引擎视图没有主岛也没有面板行时什么都不画；否则画一枚点击区按钮（点击调 onOpenChange(!open)），
// open 为 true 时把正文画进 role="dialog" 的容器。用 createElement 而不是 JSX：工厂提升到 import 之前执行，不依赖 JSX 运行时的导入次序
vi.mock("./island/IslandOutline", async () => {
  const { createElement: h } = await import("react");
  return {
    IslandOutline: ({ engine, label, panelLabel, open, onOpenChange, renderLead, children }: IslandOutlineProps) => {
      const main = engine.view.main;
      if (main === null && engine.view.panel.length === 0) return null;
      const lead = main === null ? null : renderLead({ id: 0, el: document.createElement("span"), inst: main.inst, icon: main.icon });
      return h(
        "div",
        null,
        h("button", { type: "button", "aria-haspopup": "dialog", "aria-expanded": open, "aria-label": label, onClick: () => onOpenChange(!open) }),
        h("span", { "data-island-lead": "" }, lead),
        open ? h("div", { role: "dialog", "aria-label": panelLabel }, children) : null,
      );
    },
  };
});

let view: Rendered | undefined;
let launcher: LauncherApi;

function Probe() {
  launcher = useLauncher();
  return null;
}

/** 一帧的毫秒数，与 stepFrames 每步推进的一致。 */
const FRAME_MS = 16;

beforeEach(() => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  stubResizeObserver();
  stubCanvas();
  stubMatchMedia(false);
  bootOverrides(ipc, { instances: [instanceDto("生存")] });
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  // 启动一直停在加载：进入运行由阶段事件推进
  ipc.overrides.set("launch_game", () => deferred<never>().promise);
});
afterEach(() => {
  vi.unstubAllGlobals();
});

function mount(wrap: (node: ReactNode) => ReactNode = (node) => node) {
  view = render(
    wrap(
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          <StatusIsland />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>,
    ),
  );
}

async function launch(): Promise<string> {
  await act(async () => {
    await settle();
    void launcher.actions.launch("生存");
    await settle();
  });
  return soleSession().taskId;
}

/** 此刻唯一的那一局；同一实例再开一局时换掉它自己那条结束态，这里始终恰好一局。 */
function soleSession(): SessionState {
  const all = launcher.state.sessions;
  if (all.length !== 1) throw new Error(`应恰好一条会话，实为 ${all.length} 条`);
  return all[0];
}

function islandButton(): HTMLButtonElement {
  const island = document.querySelector<HTMLButtonElement>("[aria-haspopup='dialog']");
  if (island === null) throw new Error("状态岛没有出现");
  return island;
}

/** 快照在提交后的微任务里送进引擎：推事件或改状态后排空微任务，再读点击区与面板。 */
const flush = () =>
  act(async () => {
    await settle();
  });

/** 一段文字末尾的百分数。 */
function facePercent(face: HTMLElement): number {
  const text = face.textContent;
  const m = text === null ? null : /(\d+)%$/.exec(text);
  if (m === null) throw new Error(`这一行没有百分数：${text}`);
  return Number(m[1]);
}

/** 推一条阶段事件并等快照送进引擎；只有下载阶段带进度快照（共 10 个文件，已完成 finished 个）。 */
async function emitPhase(taskId: string, phase: "preparing" | "downloading" | "launching" | "running", stageIndex: number, finished = 0) {
  act(() =>
    emit(LAUNCH_PHASE_EVENT, {
      task_id: taskId,
      phase,
      stage_index: stageIndex,
      ...(phase === "downloading" ? { download: { finished, total: 10, bytes: 0, total_bytes: null, speed: 0 } } : {}),
    }),
  );
  await flush();
}

/** 详情头里在场（不在退场中）的进度环。 */
const ring = () => document.querySelector<HTMLElement>(`[role="dialog"] .${styles.headRing}:not([inert]) [role="progressbar"]`);

/** 挂一个只调 useIslandProgress 的探针，返回读它此刻平滑值（百分数，不取整）的函数与换输入的函数。 */
function mountProbe(value: number, track: string, wrap: (node: ReactNode) => ReactNode = (node) => node) {
  let probe: MotionValue<number> | null = null;
  function ProgressProbe({ value, track }: { value: number; track: string }) {
    probe = useIslandProgress(value, track);
    return null;
  }
  view = render(wrap(<ProgressProbe value={value} track={track} />));
  const rendered = view;
  return {
    read: () => {
      if (probe === null) throw new Error("探针还没挂上");
      return probe.get() * 100;
    },
    feed: (next: number, nextTrack: string) => rendered.rerender(wrap(<ProgressProbe value={next} track={nextTrack} />)),
  };
}

it("加载走完进入运行：详情里的进度环推到满格（环写 100%），留一拍再退场", async () => {
  mount();
  const taskId = await launch();
  await emitPhase(taskId, "launching", 7);
  await stepFrames(40);
  act(() => islandButton().click());
  await flush();
  await stepFrames(30);
  // 停在启动阶段的起点 91%
  expect(ring()?.textContent).toBe("91%");

  await emitPhase(taskId, "running", 8);
  expect(soleSession().phase).toBe("running");
  // 收尾这一拍里环还在、从 91% 向满格走；没有收尾的话它在进入运行的那一刻就开始淡出，120 ms 后已经撤下
  const texts: string[] = [];
  const holdFrames = Math.floor((COMPLETION_HOLD_S * 1000) / FRAME_MS) - 1;
  for (let i = 0; i < holdFrames; i++) {
    await stepFrames(1);
    const text = ring()?.textContent;
    if (text === undefined || text === null) throw new Error(`第 ${i + 1} 帧进度环就撤下了，收尾没有留住`);
    texts.push(text);
  }
  const values = texts.map((t) => Number(/^(\d+)%$/.exec(t)?.[1]));
  expect(values.some((v) => v > 91 && v < 100)).toBe(true);
  expect(values.filter((v, i) => i > 0 && v < values[i - 1])).toEqual([]);
  // 运行中了：环不再封顶 99%
  expect(texts.at(-1)).toBe("100%");

  // 留够一拍之后照常退场
  await stepFrames(30);
  expect(ring()).toBeNull();
});

it("减少动画：进入运行时不留，进度环直接退场", async () => {
  mount((node) => <MotionConfig reducedMotion="always">{node}</MotionConfig>);
  const taskId = await launch();
  await emitPhase(taskId, "launching", 7);
  await stepFrames(10);
  act(() => islandButton().click());
  await flush();
  await stepFrames(10);
  expect(ring()?.textContent).toBe("91%");

  await emitPhase(taskId, "running", 8);
  // 淡出 120 ms：留住一拍的话这时还在
  await stepFrames(Math.floor((COMPLETION_HOLD_S * 1000) / FRAME_MS) - 1);
  expect(ring()).toBeNull();
});

it("换一局时直接跳到新一局的进度：新的一局从 0% 起步，不从上一局停下的位置往回走", async () => {
  const p = mountProbe(0, "a");
  p.feed(0.3, "a");
  await stepFrames(40);
  expect(p.read()).toBeCloseTo(30, 6);

  p.feed(0, "b");
  expect(p.read()).toBe(0);
  const frames: number[] = [];
  for (let i = 0; i < 20; i++) {
    await stepFrames(1);
    frames.push(p.read());
  }
  expect(frames.filter((v) => v !== 0)).toEqual([]);
});

it("减少动画：进度直接写目标值，不逐帧走", async () => {
  const p = mountProbe(0, "task", (node) => <MotionConfig reducedMotion="always">{node}</MotionConfig>);
  p.feed(0.2, "task");
  expect(p.read()).toBeCloseTo(20, 6);
  p.feed(0.75, "task");
  expect(p.read()).toBeCloseTo(75, 6);
});

it("进度从 0 沿弹簧逐帧走到真实进度：不带最少显示长度，目标比它还小时也照实停住，途中不回退", async () => {
  const p = mountProbe(0, "task");
  expect(p.read()).toBe(0);

  const tiny = MIN_VISIBLE_PROGRESS * 0.5;
  p.feed(tiny, "task");
  const rise: number[] = [];
  for (let i = 0; i < 40; i++) {
    await stepFrames(1);
    rise.push(p.read());
  }
  // 离开 0 的第一帧还在目标之下，落定时写真实进度，不是最少显示长度
  expect(rise.find((v) => v > 0)).toBeLessThan(tiny * 100);
  expect(rise.at(-1)).toBeCloseTo(tiny * 100, 6);

  p.feed(0.6, "task");
  const climb: number[] = [];
  for (let i = 0; i < 40; i++) {
    await stepFrames(1);
    climb.push(p.read());
  }
  expect(climb.filter((v) => v > tiny * 100 + 1 && v < 59).length).toBeGreaterThan(2);
  // 显示的整数百分数逐帧不回退（弹簧落定前可能高出目标极小一点再收回，取整后看不见）
  const shown = climb.map((v) => Math.round(v));
  expect(shown.filter((v, i) => v < (i === 0 ? Math.round(tiny * 100) : shown[i - 1]))).toEqual([]);
  expect(climb.at(-1)).toBeCloseTo(60, 6);
});

it("多局时列表里加载中那一行的百分数读平滑后的进度：逐帧走过中间值、不回退，不随每次上报跳字", async () => {
  bootOverrides(ipc, { instances: [instanceDto("生存"), instanceDto("创造")] });
  mount();
  await act(async () => {
    await settle();
  });
  // 先开一局并让它崩溃：崩溃卡不算活动会话，第二局照常启动，两局同在列表里
  ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
  await act(async () => {
    await launcher.actions.launch("生存");
    await settle();
  });
  const [first] = launcher.state.sessions;
  act(() => emit(GAME_EXIT_EVENT, { session_id: first.taskId, version_id: "生存", exit_code: 1, crashed: true, killed: false, duration_ms: 60_000 }));
  await flush();
  ipc.overrides.set("launch_game", () => deferred<never>().promise);
  await act(async () => {
    void launcher.actions.launch("创造");
    await settle();
  });
  const loading = launcher.state.sessions.find((s) => s.instanceId === "创造");
  if (loading === undefined) throw new Error("第二局没有开起来");
  await emitPhase(loading.taskId, "downloading", 4, 0);
  await stepFrames(40);
  act(() => islandButton().click());
  await flush();
  await stepFrames(30);
  const row = () => {
    const found = [...document.querySelectorAll<HTMLElement>(`[role="dialog"] .${styles.session}`)].find((el) => el.querySelector(`.${styles.sessionName}`)?.textContent === "创造");
    if (found === undefined) throw new Error("列表里没有加载中的那一行");
    return found;
  };
  const rowFace = () => {
    const face = [...row().querySelectorAll<HTMLElement>(`.${styles.sessionFace}`)].at(-1);
    if (face === undefined) throw new Error("那一行没有阶段文字");
    return face;
  };
  expect(rowFace().textContent).toBe(`${PHASE_LABEL.downloading} 30%`);

  await emitPhase(loading.taskId, "downloading", 4, 2);
  const seen: number[] = [];
  for (let i = 0; i < 40; i++) {
    await stepFrames(1);
    seen.push(facePercent(rowFace()));
  }
  // 中途有不是起点也不是终点的值，逐帧不回退，最后停在新值
  expect(seen.filter((r) => r !== 30 && r !== 39).length).toBeGreaterThan(0);
  expect(seen.filter((r, i) => r < (i === 0 ? 30 : seen[i - 1]))).toEqual([]);
  expect(seen.at(-1)).toBe(39);
});
