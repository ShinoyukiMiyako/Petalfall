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
import { GAME_EXIT_EVENT } from "../ipc/launch";
import { LauncherProvider, useLauncher, type LauncherApi } from "../state/launcher";
import { drainFrames, render, stepFrames, stubMatchMedia, stubResizeObserver } from "../test/dom";
import type { IpcRecorder } from "../test/fake-bridge";
import { bootOverrides, emit, instanceDto, resetRecorder, settle } from "../test/launcher";
import type { IslandOutlineProps } from "./island/IslandOutline";
import { OverlayRoot } from "./overlay";
import { ShellProvider } from "./shell";
import { StatusIsland } from "./StatusIsland";
import styles from "./StatusIsland.module.css";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

// 收起态的轮廓与动画归渲染器与 IslandOutline 自己的测试，这里换成轻替身，只看点开后的内容：引擎视图既没有主岛也没有面板行时
// 什么都不画；否则画一枚点击区按钮（点击调 onOpenChange(!open)），open 为 true 时把正文画进 role="dialog" 的容器，关上即卸。
// 用 createElement 而不是 JSX：工厂提升到 import 之前执行，不依赖 JSX 运行时的导入次序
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

let launcher: LauncherApi;

function Probe() {
  launcher = useLauncher();
  return null;
}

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

// ---- 多局 ----

function islandButton(): HTMLButtonElement {
  const island = document.querySelector<HTMLButtonElement>("[aria-haspopup='dialog']");
  if (island === null) throw new Error("状态岛没有出现");
  return island;
}

/** 一帧里的透明度：从内联样式里读，没写的按静止值 1 算。 */
function opacityOf(el: HTMLElement): number {
  return el.style.opacity === "" ? 1 : Number(el.style.opacity);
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

it("列表里收起的那一行留在流里淡完才拿掉：淡出途中点不到、读屏不读，淡完只剩另外两行", async () => {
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
  const rowNames = () => rows().map((row) => row.querySelector(`.${styles.sessionName}`)?.textContent);
  expect(rowNames().sort()).toEqual(["创造", "生存", "空岛"]);
  // 列表按引擎的级别排，崩溃的几行降级后在最后：按名字找那一行，不按位置
  const survival = rows().find((row) => row.querySelector(`.${styles.sessionName}`)?.textContent === "生存");
  if (survival === undefined) throw new Error("列表里没有「生存」那一行");

  const dismiss = survival.querySelector<HTMLButtonElement>(`button[aria-label="${ISLAND_COPY.rowAction(LAUNCH_COPY.dismiss, "生存")}"]`);
  if (dismiss === null) throw new Error("崩溃那一行没有「收起」");
  act(() => dismiss.click());
  await act(async () => {
    await settle();
  });
  expect(launcher.state.sessions.map((s) => s.instanceId)).toEqual(["创造", "空岛"]);
  const frames: number[] = [];
  for (let i = 0; i < 40 && survival.isConnected; i++) {
    await stepFrames(1);
    if (!survival.isConnected) break;
    frames.push(opacityOf(survival));
    // 淡出途中这一行还在流里占着位置，但带 inert：按钮点不到、聚焦不到，读屏也不再读它
    expect(survival.hasAttribute("inert")).toBe(true);
  }
  expect(survival.isConnected).toBe(false);
  expect(frames.filter((o) => o > 0 && o < 1).length).toBeGreaterThan(0);
  expect(rowNames().sort()).toEqual(["创造", "空岛"]);
});
