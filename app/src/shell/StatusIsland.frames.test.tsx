// @vitest-environment jsdom
// @module-tag heavy-page
//
// 要逐帧看动画的用例单独一个文件：假定时器下 framer-motion 的帧跟着假时钟走（jsdom 的 requestAnimationFrame 每次排帧都用
// 被假掉的 setInterval），推进多少就走多少帧。换计时器之前旧计时器上可能还排着一帧，那一帧永远不来，同文件里之后的用例帧循环就停了：
// 每个用例开始前先在真实计时器上排空再换假时钟（见 test/dom.ts）。
import { MotionConfig } from "framer-motion";
import { act } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { stubCanvas } from "../art/illustrations/test-canvas";
import { ISLAND_COPY } from "../copy/shell";
import { LAUNCH_COPY } from "../copy/flows";
import { GAME_EXIT_EVENT, LAUNCH_PHASE_EVENT } from "../ipc/launch";
import { LauncherProvider, useLauncher, type LauncherApi } from "../state/launcher";
import type { SessionState } from "../state/session";
import { drainFrames, render, stepFrames, stubMatchMedia, stubResizeObserver } from "../test/dom";
import type { IpcRecorder } from "../test/fake-bridge";
import { bootOverrides, emit, instanceDto, resetRecorder, runningGameInfo, settle } from "../test/launcher";
import { OverlayRoot } from "./overlay";
import { ShellProvider } from "./shell";
import { listLayoutKey, StatusIsland } from "./StatusIsland";
import styles from "./StatusIsland.module.css";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

// 开着的浮层收到的布局键：形变本身在 jsdom 里测不了，只核对状态岛在哪一刻把哪个键交给了 Popover；渲染照常交给真实现
const popoverKeys = vi.hoisted(() => [] as (string | number | undefined)[]);
vi.mock("../ui/Popover", async (orig) => {
  const mod = await orig<typeof import("../ui/Popover")>();
  return {
    ...mod,
    Popover: (props: Parameters<typeof mod.Popover>[0]) => {
      if (props.open) popoverKeys.push(props.layoutKey);
      return mod.Popover(props);
    },
  };
});

let launcher: LauncherApi;

function Probe() {
  launcher = useLauncher();
  return null;
}

/** 此刻唯一的那一局；不是恰好一局就是用例写错了。 */
function soleSession(): SessionState {
  const all = launcher.state.sessions;
  if (all.length !== 1) throw new Error(`应恰好一条会话，实为 ${all.length} 条`);
  return all[0];
}

const advance = (ms: number) =>
  act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });

beforeEach(async () => {
  await drainFrames();
  vi.useFakeTimers();
  resetRecorder(ipc);
  stubResizeObserver();
  stubCanvas();
  stubMatchMedia(false);
  bootOverrides(ipc, { instances: [instanceDto("生存")] });
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
});
afterEach(() => {
  vi.unstubAllGlobals();
});

const islandTree = (reducedMotion: "never" | "always") => (
  <MotionConfig reducedMotion={reducedMotion}>
    <LauncherProvider>
      <ShellProvider>
        <Probe />
        <StatusIsland />
        <OverlayRoot />
      </ShellProvider>
    </LauncherProvider>
  </MotionConfig>
);

it.each(["never", "always"] as const)("状态岛的入场（减少动画 %s）：第一帧画的仍是起点，画出来之后才起步，点击启动那一帧再长也不吃掉入场的开头；之后会话怎么变都不再入场", async (reducedMotion) => {
  // 停在加载中：岛的第二段与尾部之后还会随阶段变，岛本身不该再入场一次
  ipc.overrides.set("launch_game", () => new Promise(() => undefined));
  render(islandTree(reducedMotion));
  await act(async () => {
    await settle();
  });
  act(() => void launcher.actions.launch("生存"));
  await act(async () => {
    await settle();
  });
  const session = soleSession();
  const island = document.querySelector<HTMLButtonElement>("[aria-haspopup='dialog']");
  if (island === null) throw new Error("状态岛没有出现");
  const scaled = reducedMotion === "never";
  const shown = () => [island.style.opacity, island.style.transform];
  expect(shown()).toEqual(["0", "scale(0.92)"]);
  await stepFrames(1);
  expect(shown()).toEqual(["0", "scale(0.92)"]);
  // 放行排在绘制之后的任务里，假时钟要再推进一帧才到点
  await stepFrames(2);
  const opacity = Number(island.style.opacity);
  expect(opacity).toBeGreaterThan(0);
  expect(opacity).toBeLessThan(1);
  if (scaled) {
    const scale = /^scale\((.+)\)$/.exec(island.style.transform);
    if (scale === null) throw new Error(`状态岛没有在落到位的半路上：${island.style.transform}`);
    expect(Number(scale[1])).toBeGreaterThan(0.92);
    expect(Number(scale[1])).toBeLessThan(1);
  } else {
    // 减少动画时缩放一步到位，只有透明度在走
    expect(island.style.transform).toBe("none");
  }
  await stepFrames(60);
  expect(shown()).toEqual(["1", "none"]);

  act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "downloading", stage_index: 4, download: { finished: 2, total: 10, bytes: 0, total_bytes: null, speed: 1024 } }));
  await act(async () => {
    await settle();
  });
  expect(soleSession().phase).toBe("downloading");
  for (let i = 0; i < 4; i++) {
    await stepFrames(1);
    expect(shown()).toEqual(["1", "none"]);
  }
});

it("减少动画下状态岛退场只淡出，整段退场里一帧都不缩", async () => {
  render(
    <MotionConfig reducedMotion="always">
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          <StatusIsland />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    </MotionConfig>,
  );
  await act(async () => {
    await settle();
    await launcher.actions.launch("生存");
    await settle();
  });
  const { taskId } = soleSession();
  act(() => emit(GAME_EXIT_EVENT, { session_id: taskId, version_id: "生存", exit_code: 1, crashed: true, killed: false, duration_ms: 60_000 }));
  await act(async () => {
    await settle();
  });
  expect(soleSession().phase).toBe("crashed");
  const island = document.querySelector<HTMLButtonElement>("[aria-haspopup='dialog']");
  if (island === null) throw new Error("状态岛没有出现");
  // 逐帧推进让入场播完，再逐帧采样整段退场。入场在画出第一帧之后的任务里才放行，放行的那次重渲染要在一次 act 收尾时才提交，
  // 一口气推进一整段的话它落在这段的末尾，入场还没起步
  await stepFrames(60);
  expect(island.style.opacity).toBe("1");

  act(() => launcher.actions.dismissSession(taskId));
  const frames: { transform: string; opacity: number }[] = [];
  for (let i = 0; i < 40 && island.isConnected; i++) {
    await advance(16);
    frames.push({ transform: island.style.transform, opacity: Number(island.style.opacity) });
  }
  expect(island.isConnected).toBe(false);
  // 退场确实分几帧淡出，且每一帧都没有缩放
  expect(frames.filter((f) => f.opacity > 0 && f.opacity < 1).length).toBeGreaterThan(2);
  expect(frames.filter((f) => /scale/.test(f.transform))).toEqual([]);
});

// ---- 多局 ----

function islandButton(): HTMLButtonElement {
  const island = document.querySelector<HTMLButtonElement>("[aria-haspopup='dialog']");
  if (island === null) throw new Error("状态岛没有出现");
  return island;
}

/** 一帧里的透明度、竖直位移与缩放：从内联样式里读，没写的按静止值算。 */
function sample(el: HTMLElement): { opacity: number; y: number; scale: number } {
  const transform = el.style.transform;
  const y = /translateY\((-?[\d.e-]+)px\)/.exec(transform);
  const scale = /scale\((-?[\d.e-]+)\)/.exec(transform);
  return { opacity: el.style.opacity === "" ? 1 : Number(el.style.opacity), y: y === null ? 0 : Number(y[1]), scale: scale === null ? 1 : Number(scale[1]) };
}

/** 依次启动这几个实例，每一局进入运行后就崩溃：崩溃卡不算活动会话，后面的实例照常启动。 */
async function crashOneByOne(ids: readonly string[]) {
  ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
  for (const id of ids) {
    await act(async () => {
      await launcher.actions.launch(id);
      await settle();
    });
    const started = launcher.state.sessions.find((s) => s.instanceId === id);
    if (started === undefined || started.phase !== "running") throw new Error(`「${id}」没有进入运行`);
    act(() => emit(GAME_EXIT_EVENT, { session_id: started.taskId, version_id: id, exit_code: 1, crashed: true, killed: false, duration_ms: 60_000 }));
    await act(async () => {
      await settle();
    });
  }
}

it.each(["never", "always"] as const)("「+1」的出没（减少动画 %s）：多出一局时从 0.8 弹入并淡入（减少动画只淡入）；少了一局时原地淡出、不缩，淡完拿掉", async (reducedMotion) => {
  bootOverrides(ipc, { instances: [instanceDto("生存"), instanceDto("创造")] });
  render(islandTree(reducedMotion));
  await act(async () => {
    await settle();
  });
  await crashOneByOne(["生存"]);
  const [crashed] = launcher.state.sessions;
  await stepFrames(60);
  expect(islandButton().querySelector(`.${styles.more}`)).toBeNull();

  ipc.overrides.set("launch_game", () => new Promise(() => undefined));
  act(() => void launcher.actions.launch("创造"));
  await act(async () => {
    await settle();
  });
  const badge = islandButton().querySelector<HTMLElement>(`.${styles.more}`);
  if (badge === null) throw new Error("两局时应带「+1」");
  const enter: ReturnType<typeof sample>[] = [];
  for (let i = 0; i < 40; i++) {
    await stepFrames(1);
    enter.push(sample(badge));
  }
  expect(enter.filter((f) => f.opacity > 0 && f.opacity < 1).length).toBeGreaterThan(2);
  if (reducedMotion === "never") {
    // 从 0.8 起弹，途中有几帧在 0.8 与 1 之间
    expect(enter.filter((f) => f.scale > 0.8 && f.scale < 1).length).toBeGreaterThan(2);
  } else {
    expect(enter.filter((f) => f.scale !== 1)).toEqual([]);
  }
  expect(enter.at(-1)).toEqual({ opacity: 1, y: 0, scale: 1 });

  // 收起崩溃那一局：只剩一局，「+1」原地淡出、不缩，淡完拿掉
  act(() => launcher.actions.dismissSession(crashed.taskId));
  const leave: ReturnType<typeof sample>[] = [];
  for (let i = 0; i < 40 && badge.isConnected; i++) {
    await stepFrames(1);
    if (badge.isConnected) leave.push(sample(badge));
  }
  expect(badge.isConnected).toBe(false);
  expect(leave.filter((f) => f.opacity > 0 && f.opacity < 1).length).toBeGreaterThan(0);
  expect(leave.filter((f) => f.scale !== 1)).toEqual([]);
});

it.each(["never", "always"] as const)("收起时画的那一局换了实例（减少动画 %s）：旧面上移淡出、淡完拿掉，新面从下方升入到位；减少动画时两面只交叉淡化", async (reducedMotion) => {
  const now = 1_700_086_400_000;
  vi.setSystemTime(now);
  const survival = runningGameInfo({ started_at: now - 70_000, running_since: now - 65_000 });
  const creative = runningGameInfo({ session_id: "reattach-5151-133000000000000001", version_id: "创造", pid: 5151, started_at: now - 30_000, running_since: now - 20_000 });
  bootOverrides(ipc, { instances: [instanceDto("生存"), instanceDto("创造")], runningGame: { games: [survival, creative], broken_records: [] } });
  ipc.overrides.set("last_launch_log", () => null);
  render(islandTree(reducedMotion));
  await act(async () => {
    await settle();
  });
  await stepFrames(60);
  const faces = () => [...islandButton().querySelectorAll<HTMLElement>(`.${styles.focus}`)];
  const [before] = faces();
  expect(before.querySelector(`.${styles.name}`)?.textContent).toBe("创造");

  // 「生存」在「创造」开局之后崩溃：收起时改画它
  act(() => emit(GAME_EXIT_EVENT, { session_id: survival.session_id, version_id: "生存", exit_code: 1, crashed: true, killed: false, duration_ms: 70_000 }));
  await act(async () => {
    await settle();
  });
  const [, after] = faces();
  expect(after.querySelector(`.${styles.name}`)?.textContent).toBe("生存");
  const old: ReturnType<typeof sample>[] = [];
  const next: ReturnType<typeof sample>[] = [];
  for (let i = 0; i < 40; i++) {
    await stepFrames(1);
    if (before.isConnected) old.push(sample(before));
    next.push(sample(after));
  }
  expect(before.isConnected).toBe(false);
  expect(old.filter((f) => f.opacity > 0 && f.opacity < 1).length).toBeGreaterThan(0);
  expect(next.filter((f) => f.opacity > 0 && f.opacity < 1).length).toBeGreaterThan(2);
  if (reducedMotion === "never") {
    // 旧面往上走、新面从下方往上落：位移各朝一个方向
    expect(old.some((f) => f.y < 0)).toBe(true);
    expect(old.filter((f) => f.y > 0)).toEqual([]);
    expect(next.some((f) => f.y > 0 && f.y < 4)).toBe(true);
  } else {
    expect([...old, ...next].filter((f) => f.y !== 0)).toEqual([]);
  }
  expect(next.at(-1)).toEqual({ opacity: 1, y: 0, scale: 1 });
});

it("列表里收起的那一行留在流里淡完才拿掉：拿掉的那一刻浮层的布局键记上一笔，外框在真正变矮时形变", async () => {
  popoverKeys.length = 0;
  bootOverrides(ipc, { instances: [instanceDto("生存"), instanceDto("创造"), instanceDto("空岛")] });
  render(islandTree("never"));
  await act(async () => {
    await settle();
  });
  await crashOneByOne(["生存", "创造"]);
  ipc.overrides.set("launch_game", () => new Promise(() => undefined));
  act(() => void launcher.actions.launch("空岛"));
  await act(async () => {
    await settle();
  });
  await stepFrames(60);
  act(() => islandButton().click());
  await act(async () => {
    await settle();
  });
  await stepFrames(30);
  const rows = () => [...document.querySelectorAll<HTMLElement>(`[role="dialog"] .${styles.session}`)];
  const [survival] = rows();
  expect(rows()).toHaveLength(3);

  const dismiss = survival.querySelector<HTMLButtonElement>(`button[aria-label="${ISLAND_COPY.rowAction(LAUNCH_COPY.dismiss, "生存")}"]`);
  if (dismiss === null) throw new Error("崩溃那一行没有「收起」");
  act(() => dismiss.click());
  await act(async () => {
    await settle();
  });
  const remaining = launcher.state.sessions;
  expect(remaining.map((s) => s.instanceId)).toEqual(["创造", "空岛"]);
  expect(popoverKeys.at(-1)).toBe(listLayoutKey(remaining, 0));
  const frames: number[] = [];
  for (let i = 0; i < 40 && survival.isConnected; i++) {
    await stepFrames(1);
    if (survival.isConnected) frames.push(sample(survival).opacity);
    // 淡出途中这一行还占着位置：布局键一直没记上那一笔
    if (survival.isConnected) expect(popoverKeys.at(-1)).toBe(listLayoutKey(remaining, 0));
  }
  expect(survival.isConnected).toBe(false);
  expect(frames.filter((o) => o > 0 && o < 1).length).toBeGreaterThan(0);
  expect(rows()).toHaveLength(2);
  expect(popoverKeys.at(-1)).toBe(listLayoutKey(remaining, 1));
});
