// @vitest-environment jsdom
// @module-tag heavy-page
import { MotionConfig } from "framer-motion";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../art/illustrations/test-canvas";
import { AVATAR_LINE, LAUNCH_COPY, PAGE_LABEL, STOPPED_LABEL } from "../copy/flows";
import { PACK_CHECK_COPY } from "../copy/pack-follow";
import type { InstanceSummary } from "../domain/adapt";
import type { ConfigDto } from "../ipc/config";
import { mockInvoke, resetMocks } from "../ipc/mock";
import type { InstanceDto } from "../ipc/instances";
import type { LaunchView } from "../launch/launchView";
import type { LaunchEntry } from "../launch/useLaunch";
import { fade, springs, TOOLTIP_TIMING } from "../lib/motion";
import { startSession } from "../state/session";
import type { Task } from "../domain/types";
import { LauncherProvider, useLauncherActions, useLauncherSelector } from "../state/launcher";
import type { LauncherState } from "../state/store";
import { keydown, render, stubMatchMedia, stubResizeObserver, type Rendered } from "../test/dom";
import type { IpcRecorder } from "../test/fake-bridge";
import { IpcError } from "../ipc/errors";
import { bootOverrides, callsOf, cancelledError, instanceDto, resetRecorder, runningGameInfo, settle, unreadableJson } from "../test/launcher";
import { ChromeProvider, type ChromeApi } from "./chrome";
import { SIDEBAR_COPY } from "../copy/shell";
import { OverlayRoot } from "./overlay";
import { ShellProvider, useNav, useShell, type NavApi, type ShellApi } from "./shell";
import { dragShift, dropIndex, moveItem, PIN_STEP, pinCheckItems, pinLaunchItem, pinLine, pinTarget, Sidebar, sidebarSelection, topWithin } from "./Sidebar";
import styles from "./Sidebar.module.css";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

const launchOverride = vi.hoisted(() => ({ current: null as ((orig: LaunchEntry) => LaunchEntry) | null }));
vi.mock("../launch/useLaunch", async (orig) => {
  const mod = await orig<typeof import("../launch/useLaunch")>();
  return {
    ...mod,
    useLaunch: (instanceId: string) => {
      const entry = mod.useLaunch(instanceId);
      return launchOverride.current === null ? entry : launchOverride.current(entry);
    },
  };
});

/** 侧栏经 animate 驱动的固定项位移：起点与所用弹簧。jsdom 里动画不走帧，只看它是怎么被发起的。 */
const motionCalls = vi.hoisted(() => [] as { from: unknown; transition: unknown }[]);
vi.mock("framer-motion", async (importOriginal) => {
  const actual = await importOriginal<typeof import("framer-motion")>();
  const animate = (...args: unknown[]) => {
    const [subject, , transition] = args;
    if (actual.isMotionValue(subject)) motionCalls.push({ from: subject.get(), transition });
    return (actual.animate as (...forwarded: unknown[]) => unknown)(...args);
  };
  return { ...actual, animate };
});

const T0 = 1_700_000_000_000;
const inst = { id: "生存", name: "生存", lastPlayedAt: null, playError: null, unrepairableReason: null } as InstanceSummary;
const session = startSession("生存", "launch-1", { uuid: "u", name: "Steve", kind: "microsoft" }, T0, null);

describe("侧栏选中项", () => {
  it("主导航页各自对应；账户页没有选中项", () => {
    expect(sidebarSelection({ page: "discover" }, [])).toBe("discover");
    expect(sidebarSelection({ page: "resources", tab: "shaders" }, [])).toBe("resources");
    expect(sidebarSelection({ page: "settings", section: "java" }, [])).toBe("settings");
    expect(sidebarSelection({ page: "accounts" }, [])).toBeNull();
  });

  it("实例页：固定了就选中固定项，没固定选中实例库", () => {
    expect(sidebarSelection({ page: "instance", id: "生存", tab: "mods" }, ["生存"])).toBe("pin:生存");
    expect(sidebarSelection({ page: "instance", id: "创造", tab: "overview" }, ["生存"])).toBe("library");
  });

  it("点固定实例：崩溃了进崩溃诊断，其余进概览", () => {
    expect(pinTarget({ kind: "crashed", session }, "生存")).toEqual({ page: "instance", id: "生存", tab: "crash" });
    expect(pinTarget({ kind: "ready", admission: null }, "生存")).toEqual({ page: "instance", id: "生存", tab: "overview" });
  });
});

describe("固定实例名称提示的第二行", () => {
  const queuedTask = { id: "t", status: "queued", progress: 0, spec: { command: "install_modpack", args: {} } } as Task;
  /** 正在跑的任务：命令与参数决定说法。 */
  const running = (command: string, args: Record<string, unknown> = {}): LaunchView => ({
    kind: "installing",
    task: { ...queuedTask, status: "running", progress: 0.5, spec: { command, args } },
    queuePosition: null,
  });
  const cases: [string, LaunchView, string][] = [
    ["就绪且从没玩过", { kind: "ready", admission: null }, AVATAR_LINE.ready(null, T0)],
    ["启动前检查整合包更新", { kind: "checking", since: T0 }, PACK_CHECK_COPY.shortStatus],
    ["加载中封顶 99%", { kind: "loading", session: { ...session, progress: 0.999 }, phase: "launching" }, AVATAR_LINE.loading("launching", "99%")],
    ["运行中写计时", { kind: "running", session: { ...session, phase: "running", runningSince: T0 - 125_000 } }, AVATAR_LINE.running(125_000)],
    ["已结束写原因", { kind: "stopped", session, reason: "killed" }, STOPPED_LABEL.killed],
    ["排队安装写名次", { kind: "installing", task: queuedTask, queuePosition: 2 }, AVATAR_LINE.queued(2)],
    ["安装中写百分比", { kind: "installing", task: { ...queuedTask, status: "running", progress: 0.5 }, queuePosition: null }, AVATAR_LINE.installing("50%")],
    ["后端在装、前端没有任务", { kind: "installing", task: null, queuePosition: null }, SIDEBAR_COPY.waitingInstall],
    ["补全照旧写安装中", running("repair_instance", { id: "生存" }), AVATAR_LINE.installing("50%")],
    ["整合包更新写更新整合包", running("update_modpack", { id: "生存" }), AVATAR_LINE.updating("50%")],
    ["整合包回滚写回滚整合包", running("rollback_modpack", { id: "生存" }), AVATAR_LINE.rollingBack("50%")],
    ["继续完成中断的更新算更新", running("finish_modpack_update", { id: "生存", mode: "complete" }), AVATAR_LINE.updating("50%")],
    ["回到中断前的版本算回滚", running("finish_modpack_update", { id: "生存", mode: "revert" }), AVATAR_LINE.rollingBack("50%")],
    ["中断的改用配置回到中断前写恢复配置", running("finish_modpack_update", { id: "生存", mode: "revert", pendingKind: "adopt" }), AVATAR_LINE.restoringConfig("50%")],
    ["中断的改用配置继续完成算更新", running("finish_modpack_update", { id: "生存", mode: "complete", pendingKind: "adopt" }), AVATAR_LINE.updating("50%")],
    ["中断的更新回到中断前算回滚", running("finish_modpack_update", { id: "生存", mode: "revert", pendingKind: "update" }), AVATAR_LINE.rollingBack("50%")],
    ["继续完成中断的回滚算回滚", running("finish_modpack_update", { id: "生存", mode: "complete", pendingKind: "rollback" }), AVATAR_LINE.rollingBack("50%")],
    ["中断的回滚回到中断前算更新", running("finish_modpack_update", { id: "生存", mode: "revert", pendingKind: "rollback" }), AVATAR_LINE.updating("50%")],
    ["不知道中断的是哪种操作：继续完成不分方向", running("finish_modpack_update", { id: "生存", mode: "complete", pendingKind: "unknown" }), AVATAR_LINE.processing("50%")],
    ["不知道中断的是哪种操作：回到中断前不分方向", running("finish_modpack_update", { id: "生存", mode: "revert", pendingKind: "unknown" }), AVATAR_LINE.processing("50%")],
    ["安装暂停着写已暂停", { kind: "installing", task: { ...queuedTask, status: "paused", progress: 0.5 }, queuePosition: null }, "已暂停 · 50%"],
    ["整合包更新暂停着同样写已暂停", { kind: "installing", task: { ...queuedTask, status: "paused", progress: 0.5, spec: { command: "update_modpack", args: { id: "生存" } } }, queuePosition: null }, "已暂停 · 50%"],
    ["损坏、补全修得好", { kind: "broken", reason: "x", reimport: false }, "需要修复"],
  ];
  it.each(cases)("%s", (_name, view, expected) => {
    expect(pinLine(view, inst, T0)).toBe(expected);
  });

  it("损坏但修复没用的不说需要修复：整合包没导入完的指向重新导入，补全修不好的照实说", () => {
    const lost = { ...inst, unrepairableReason: "缺少版本 JSON，且未记录原先安装的内容" };
    expect(pinLine({ kind: "broken", reason: "整合包没有导入完", reimport: true }, inst, T0)).toBe("整合包未完成导入，需要重新导入");
    expect(pinLine({ kind: "broken", reason: "缺少版本 JSON", reimport: false }, lost, T0)).toBe("文件不完整，补全无法修复");
    // 整合包没导入完、后端也报了修不好：菜单第一项是重新导入，这一行跟着它
    expect(pinLine({ kind: "broken", reason: "整合包没有导入完", reimport: true }, lost, T0)).toBe("整合包未完成导入，需要重新导入");
  });

  it("游玩记录读不出：就绪时写读不到，不说从未游玩；别的状态照常", () => {
    const unread = { ...inst, playError: "解析 游玩记录 失败" };
    expect(pinLine({ kind: "ready", admission: null }, unread, T0)).toBe("无法读取上次游玩时间");
    expect(pinLine({ kind: "broken", reason: "x", reimport: false }, unread, T0)).toBe(AVATAR_LINE.broken);
  });

  it("排队中却没有名次是状态坏了，直接抛错", () => {
    expect(() => pinLine({ kind: "installing", task: queuedTask, queuePosition: null }, inst, T0)).toThrow("没有名次");
  });
});

describe("拖动排序的几何", () => {
  it("移动一项保持其余相对顺序；越界抛错", () => {
    expect(moveItem(["a", "b", "c", "d"], 0, 2)).toEqual(["b", "c", "a", "d"]);
    expect(moveItem(["a", "b", "c", "d"], 3, 1)).toEqual(["a", "d", "b", "c"]);
    expect(() => moveItem(["a"], 0, 1)).toThrow("越界");
  });

  it("越过半格才换位，并夹在首尾之内", () => {
    expect(dropIndex(1, PIN_STEP / 2 - 1, 4)).toBe(1);
    expect(dropIndex(1, PIN_STEP / 2 + 1, 4)).toBe(2);
    expect(dropIndex(1, -PIN_STEP * 5, 4)).toBe(0);
    expect(dropIndex(1, PIN_STEP * 9, 4)).toBe(3);
  });

  it("被越过的项朝反方向让一格，其余不动", () => {
    expect([0, 1, 2, 3].map((i) => dragShift(i, 0, 2))).toEqual([0, -PIN_STEP, -PIN_STEP, 0]);
    expect([0, 1, 2, 3].map((i) => dragShift(i, 3, 1))).toEqual([0, PIN_STEP, PIN_STEP, 0]);
  });
});

describe("行在胶囊里的纵向位置", () => {
  /** jsdom 不做布局：手工给出每个元素的 offsetTop、定位祖先与已滚过的距离。 */
  function box(offsetTop: number, offsetParent: HTMLElement | null, scrollTop = 0): HTMLElement {
    const el = document.createElement("div");
    Object.defineProperty(el, "offsetTop", { value: offsetTop });
    Object.defineProperty(el, "offsetParent", { value: offsetParent });
    el.scrollTop = scrollTop;
    Object.defineProperty(el, "scrollTop", { value: scrollTop });
    return el;
  }

  it("主导航的行：定位祖先就是胶囊，直接取 offsetTop", () => {
    const capsule = box(0, null);
    expect(topWithin(box(160, capsule), capsule)).toBe(160);
  });

  it("固定实例的行：逐级累加，并扣掉滚动容器已滚过的距离", () => {
    const capsule = box(0, null);
    const scroller = box(221, capsule, 30);
    const list = box(0, scroller);
    const row = box(54, list);
    expect(topWithin(row, capsule)).toBe(54 + 0 + 221 - 30);
  });
});

describe("固定实例菜单的第一项", () => {
  const entry = (view: LaunchView, blocked: string | null = null, repairBlocked: string | null = null) => ({ view, blocked, repairBlocked, launch: vi.fn(), cancel: vi.fn(), stop: vi.fn(), openCrash: vi.fn() });

  it("按启动视图给出启动、取消、结束、诊断或修复", () => {
    expect(pinLaunchItem(entry({ kind: "ready", admission: null })).label).toBe(LAUNCH_COPY.launch);
    expect(pinLaunchItem(entry({ kind: "loading", session, phase: "preparing" })).label).toBe(LAUNCH_COPY.cancel);
    expect(pinLaunchItem(entry({ kind: "running", session })).label).toBe(LAUNCH_COPY.stopGame);
    expect(pinLaunchItem(entry({ kind: "crashed", session })).label).toBe(LAUNCH_COPY.viewCrash);
    expect(pinLaunchItem(entry({ kind: "broken", reason: "x", reimport: false })).label).toBe(LAUNCH_COPY.repairAndLaunch);
    expect(pinLaunchItem(entry({ kind: "broken", reason: "x", reimport: true }))).toMatchObject({ label: "重新导入整合包", icon: "modpack" });
  });

  it("损坏实例被占着：修复是带原因的禁用项；重新导入不受影响", () => {
    const blocked = pinLaunchItem(entry({ kind: "broken", reason: "x", reimport: false }, null, "实例「Fabric」正在使用它，结束后才能补全"));
    expect(blocked).toMatchObject({ label: LAUNCH_COPY.repairAndLaunch, disabled: true, disabledReason: "实例「Fabric」正在使用它，结束后才能补全" });
    expect(pinLaunchItem(entry({ kind: "broken", reason: "x", reimport: true }))).not.toHaveProperty("disabled");
  });

  it("结束游戏走入口自己的确认，不直接调用", () => {
    const e = entry({ kind: "running", session });
    pinLaunchItem(e).onSelect();
    expect(e.stop).toHaveBeenCalledTimes(1);
    expect(e.launch).not.toHaveBeenCalled();
  });

  it("存档备份或恢复进行中：启动与重新启动是带原因的禁用项，点了不启动；取消、结束、诊断照常", () => {
    const reason = "正在处理存档，完成后才能启动";
    const launchable: LaunchView[] = [
      { kind: "ready", admission: null },
      { kind: "stopped", session, reason: "exited" },
      { kind: "failed", session, code: "spawn_failed", params: {} },
    ];
    for (const view of launchable) {
      const e = entry(view, reason);
      const item = pinLaunchItem(e);
      expect(item).toMatchObject({ disabled: true, disabledReason: reason });
    }
    for (const view of [{ kind: "running", session }, { kind: "crashed", session }] as LaunchView[]) {
      expect(pinLaunchItem(entry(view, reason)).disabled).toBeUndefined();
    }
  });

  it("安装中是禁用项", () => {
    const item = pinLaunchItem(entry({ kind: "installing", task: null, queuePosition: null }));
    expect(item.disabled).toBe(true);
    expect(item.label).toBe(SIDEBAR_COPY.installing);
  });

  it("检查整合包更新中：启动项禁用并说明原因，附带跳过检查与取消两项", () => {
    const checking: LaunchView = { kind: "checking", since: T0 };
    const launchItem = pinLaunchItem(entry(checking));
    expect(launchItem).toMatchObject({ label: LAUNCH_COPY.launch, icon: "play", disabled: true, disabledReason: PACK_CHECK_COPY.busyReason });
    expect(() => launchItem.onSelect()).toThrow("不能重复启动");

    const skipCheck = vi.fn();
    const cancelCheck = vi.fn();
    const extras = pinCheckItems({ view: checking, skipCheck, cancelCheck });
    expect(extras.map((i) => i.label)).toEqual([PACK_CHECK_COPY.skipAndLaunch, PACK_CHECK_COPY.cancel]);
    extras[0].onSelect();
    extras[1].onSelect();
    expect(skipCheck).toHaveBeenCalledTimes(1);
    expect(cancelCheck).toHaveBeenCalledTimes(1);
    expect(pinCheckItems({ view: { kind: "ready", admission: null }, skipCheck, cancelCheck })).toEqual([]);
  });
});

let view: Rendered | undefined;
let config: ConfigDto;
let nav: NavApi;
let shell: ShellApi;
let launcher: ReturnType<typeof useLauncherActions>;
let toasts: LauncherState["toasts"] = [];
const chrome: ChromeApi = { scrollContentToTop: vi.fn(), focusContent: vi.fn() };

function Probe() {
  nav = useNav();
  shell = useShell();
  launcher = useLauncherActions();
  toasts = useLauncherSelector((s) => s.toasts);
  return null;
}

/** 此刻的错误通知：标题与正文。入口的点击漏进状态容器时，启动拦截报的错会多出一条。 */
const errorToasts = () => toasts.filter((t) => t.tone === "error").map((t) => [t.title, t.body]);

const flush = () =>
  act(async () => {
    await settle();
  });

async function mount() {
  view = render(
    <LauncherProvider>
      <ShellProvider>
        <ChromeProvider value={chrome}>
          <Probe />
          <Sidebar />
          <OverlayRoot />
        </ChromeProvider>
      </ShellProvider>
    </LauncherProvider>,
  );
  await flush();
}

const item = (key: string) => {
  const el = document.querySelector<HTMLButtonElement>(`[data-sidebar-item="${key}"]`);
  if (el === null) throw new Error(`侧栏没有条目 ${key}`);
  return el;
};

const selection = () => {
  const el = document.querySelector<HTMLElement>("[data-sidebar-selection]");
  if (el === null) throw new Error("侧栏没有选中滑块");
  return el;
};

/** 第 i 个可选中的行（主导航 0-4、固定实例、设置）按固定项的拖动步长排列：jsdom 不做布局，滑块的位置靠它算。 */
const rowTop = (index: number) => 10 + index * PIN_STEP;
/** onRead：每读一次行的布局时调用，读布局的那一刻就是浏览器按当时的属性算样式的时刻。 */
function stubRowLayout(onRead?: (row: HTMLElement) => void): void {
  vi.spyOn(HTMLElement.prototype, "offsetTop", "get").mockImplementation(function (this: HTMLElement) {
    const index = [...document.querySelectorAll("[data-sidebar-row]")].indexOf(this);
    if (index >= 0) onRead?.(this);
    return index < 0 ? 0 : rowTop(index);
  });
}

/** 固定项按钮自己的缩放过渡播完。 */
function transformEnd(pin: HTMLElement, propertyName = "transform"): void {
  act(() => {
    pin.dispatchEvent(new TransitionEvent("transitionend", { bubbles: true, propertyName }));
  });
}

// jsdom 不算层叠，样式表也没挂进文档：把样式表里的选择器换成 DOM 上实际挂的类名，直接拿去匹配真实的节点，
// 规则写得对不上 DOM 树（比如漏算了按钮外面那层名称提示的包裹）时这里会挂
const SHEET = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "Sidebar.module.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");

/** 样式表里经由行去找固定项按钮（含按钮的伪元素）的选择器，原样。 */
const PIN_SELECTORS = [...SHEET.matchAll(/([^{}]+)\{[^}]*\}/g)]
  .flatMap((m) => m[1].split(","))
  .map((s) => s.trim())
  .filter((s) => /\.row(?![\w-])/.test(s) && /\.pin(?![\w-])\S*$/.test(s));

/** 换成浏览器认识的选择器：拆掉构建期的 :global()，局部类名换成 CSS 模块给的类名（vitest 按 stable 策略取名）。 */
function domSelector(selector: string): string {
  return selector.replace(/:global\(([^)]*)\)/g, "$1").replace(/\.([A-Za-z][\w-]*)/g, (_m, name: string) => `.${styles[name]}`);
}

/** 只留类名与组合符：去掉根上的条件、状态属性、:not()、伪类与伪元素，只看这条路径在 DOM 树上走不走得通。 */
function skeleton(selector: string): string {
  return domSelector(selector.replace(/:global\([^)]*\)/g, "").replace(/:not\([^)]*\)|\[[^\]]*\]|::?[\w-]+/g, "")).trim();
}

/** 样式表里带 marker 的那条固定项按钮规则（不含伪元素；:not() 里的不算带），换成 DOM 上的类名。 */
function pinRule(marker: string): string {
  const found = PIN_SELECTORS.filter((s) => s.replace(/:not\([^)]*\)/g, "").includes(marker) && !s.includes("::"));
  if (found.length !== 1) throw new Error(`样式表里带 ${marker} 的固定项按钮规则应正好一条，实际 ${found.length} 条`);
  return domSelector(found[0]);
}

/** 固定项的按下缩小（不含减少动画那条）去掉 :active、换成 DOM 上的类名：按住时它会不会落在这个按钮上。 */
function pressShrinkRule(): string {
  const found = PIN_SELECTORS.filter((s) => s.endsWith(".pin:active") && !s.includes("[data-sk-reduced]"));
  if (found.length !== 1) throw new Error(`样式表里固定项的按下缩小应正好一条，实际 ${found.length} 条`);
  return domSelector(found[0].slice(0, -":active".length));
}

beforeEach(async () => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  resetMocks();
  config = await mockInvoke<ConfigDto>("get_config");
  stubResizeObserver();
  stubMatchMedia(false);
  stubCanvas();
  bootOverrides(ipc, { config, instances: [instanceDto("生存"), instanceDto("创造"), instanceDto("空岛")], pins: ["生存", "创造", "空岛"] });
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("updater_info", () => ({ current_version: "0.1.0", supported: true, unsupported_reason: null, available: null, downloaded_version: null, install_on_exit: false }));
  ipc.overrides.set("set_sidebar_pins", (args) => args.pins);
  vi.mocked(chrome.scrollContentToTop).mockClear();
});
afterEach(() => {
  view?.unmount();
  view = undefined;
  launchOverride.current = null;
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("无法读取版本 JSON的固定实例：名称提示第二行不说文件不完整", () => {
  const UNREADABLE = "无法读取版本 JSON：文件 IO 失败: D:\\Games\\.minecraft\\versions\\生存\\生存.json：拒绝访问。 (os error 5)";
  const RENAMABLE = "缺少版本 JSON，且未记录原先安装的内容。目录中有名为 1.20.1.json 的版本文件，将实例重命名为 1.20.1 后即可识别";

  it("照后端给的种类说读不出来；同样修不好、种类是没有记录（带不带改名目标）的照旧说文件不完整", () => {
    expect(pinLine({ kind: "broken", reason: UNREADABLE, reimport: false }, { ...inst, unrepairableReason: UNREADABLE, unrepairableKind: "unreadable", renameTo: null }, T0)).toBe(
      "无法读取版本 JSON",
    );
    const missing: LaunchView = { kind: "broken", reason: "缺少版本 JSON", reimport: false };
    expect(pinLine(missing, { ...inst, unrepairableReason: RENAMABLE, unrepairableKind: "no_record", renameTo: "1.20.1" }, T0)).toBe("文件不完整，补全无法修复");
    expect(pinLine(missing, { ...inst, unrepairableReason: "缺少版本 JSON，且未记录原先安装的内容", unrepairableKind: "no_record", renameTo: null }, T0)).toBe("文件不完整，补全无法修复");
  });

  it("悬停固定着的读不出来的实例：名称提示第二行写无法读取版本 JSON", async () => {
    ipc.overrides.set("list_instances", () => [
      instanceDto("生存", { status: "broken", broken_reason: unreadableJson("D:\\Games\\.minecraft\\versions\\生存\\生存.json", "拒绝访问。 (os error 5)"), unrepairable: { kind: "unreadable" }, mc_version: null }),
      instanceDto("创造"),
      instanceDto("空岛"),
    ]);
    await mount();
    act(() => {
      item("pin:生存").dispatchEvent(new PointerEvent("pointerover", { bubbles: true }));
    });
    act(() => {
      vi.advanceTimersByTime(TOOLTIP_TIMING.sidebarDelay);
    });
    const tip = document.querySelector("[role='tooltip']");
    if (tip === null) throw new Error("悬停后没有出现名称提示");
    expect(tip.querySelector("[class*='pinLine']")?.textContent).toBe("无法读取版本 JSON");
  });
});

describe("设置上的更新点", () => {
  const info = (patch: Record<string, unknown>) => ({
    current_version: "0.1.0",
    supported: true,
    unsupported_reason: null,
    available: null,
    downloaded_version: null,
    install_on_exit: false,
    ...patch,
  });
  const release = (version: string) => ({ version, current_version: "0.1.0", notes: null, date: null });
  const dotted = () => item("settings").getAttribute("aria-label") === SIDEBAR_COPY.settingsWithUpdate;

  it("检查到新版本时亮；打开更新面板看过之后熄灭", async () => {
    ipc.overrides.set("updater_info", () => info({ available: release("1.2.0") }));
    await mount();
    expect(dotted()).toBe(true);
    act(() => shell.openUpdatePanel());
    await flush();
    expect(dotted()).toBe(false);
    expect(item("settings").getAttribute("aria-label")).toBe(PAGE_LABEL.settings);
  });

  const skipped = () => bootOverrides(ipc, { config: { ...config, skipped_update_version: "1.2.0" }, instances: [], pins: [] });
  const cases: [string, () => void, Record<string, unknown>, boolean][] = [
    ["跳过的版本不亮", skipped, { available: release("1.2.0") }, false],
    ["跳过了但已下载待安装：照样亮", skipped, { available: release("1.2.0"), downloaded_version: "1.2.0", downloaded_channel: "stable", downloaded_intent: "update" }, true],
    ["不支持自动更新时不亮", () => undefined, { supported: false, unsupported_reason: "debug_build", available: release("1.2.0") }, false],
    ["没有新版本时不亮", () => undefined, {}, false],
  ];
  it.each(cases)("%s", async (_name, boot, patch, expected) => {
    boot();
    ipc.overrides.set("updater_info", () => info(patch));
    await mount();
    expect(dotted()).toBe(expected);
  });

  it("已下好的是切换包：点照样亮，读屏名写等待切换到哪个通道，不写有可用更新", async () => {
    ipc.overrides.set("updater_info", () =>
      info({
        current_version: "1.0.0-dev.70",
        package_channel: "dev",
        preference: "beta",
        relation: "waiting",
        downloaded_version: "1.0.0-beta.4",
        downloaded_channel: "beta",
        downloaded_intent: "switch",
        switch: { target_channel: "beta", state: "ready", version: "1.0.0-beta.4", date: null },
      }),
    );
    await mount();
    expect(item("settings").getAttribute("aria-label")).toBe("设置，等待切换到测试版");
    expect(item("settings").querySelector(`.${styles.dot}`)).not.toBeNull();
  });

  // jsdom 里动画不走帧：之后才亮的点停在入场起点上，看得出它从哪里起步
  const entrances: [string, "never" | "always", string][] = [
    ["平常从 0 弹出", "never", "scale(0)"],
    ["减少动画只淡入，不缩放", "always", ""],
  ];
  it.each(entrances)("设置读到之后才亮的点：%s", async (_name, reducedMotion, transform) => {
    let arrive: () => void = () => {
      throw new Error("设置还没被请求");
    };
    ipc.overrides.set("get_config", () => new Promise((resolve) => (arrive = () => resolve(config))));
    ipc.overrides.set("updater_info", () => info({ available: release("1.2.0") }));
    view = render(
      <MotionConfig reducedMotion={reducedMotion}>
        <LauncherProvider>
          <ShellProvider>
            <ChromeProvider value={chrome}>
              <Probe />
              <Sidebar />
              <OverlayRoot />
            </ChromeProvider>
          </ShellProvider>
        </LauncherProvider>
      </MotionConfig>,
    );
    await flush();
    expect(dotted()).toBe(false);
    arrive();
    await flush();
    expect(dotted()).toBe(true);
    const dot = item("settings").querySelector<HTMLElement>(`.${styles.dot}`);
    if (dot === null) throw new Error("设置上没有更新点");
    expect(dot.style.opacity).toBe("0");
    expect(dot.style.transform).toBe(transform);
  });
});

describe("侧栏", () => {
  it("只有选中项在 Tab 顺序里；↑↓ 逐项移动不循环，End 到最后", async () => {
    await mount();
    const keys = [...document.querySelectorAll<HTMLElement>("[data-sidebar-item]")].map((el) => [el.dataset.sidebarItem, el.tabIndex]);
    expect(keys).toEqual([
      ["home", 0],
      ["library", -1],
      ["discover", -1],
      ["resources", -1],
      ["tasks", -1],
      ["pin:生存", -1],
      ["pin:创造", -1],
      ["pin:空岛", -1],
      ["create", -1],
      ["settings", -1],
    ]);
    act(() => item("home").focus());
    keydown(item("home"), "ArrowUp");
    expect(document.activeElement).toBe(item("home"));
    keydown(item("home"), "ArrowDown");
    expect(document.activeElement).toBe(item("library"));
    keydown(item("library"), "End");
    expect(document.activeElement).toBe(item("settings"));
    keydown(item("settings"), "ArrowDown");
    expect(document.activeElement).toBe(item("settings"));
  });

  it("点固定实例进它的概览并选中；再点一次只滚回顶部", async () => {
    await mount();
    act(() => item("pin:创造").click());
    expect(nav.route).toEqual({ page: "instance", id: "创造", tab: "overview" });
    expect(item("pin:创造").getAttribute("aria-current")).toBe("page");
    expect(item("pin:创造").tabIndex).toBe(0);
    act(() => item("pin:创造").click());
    expect(chrome.scrollContentToTop).toHaveBeenCalledTimes(1);
    expect(nav.canForward).toBe(false);
  });

  it("拖动固定实例途中按 Esc 放弃：松手后补发的那次点击不进实例页，也不写入顺序", async () => {
    Object.defineProperty(HTMLElement.prototype, "setPointerCapture", { configurable: true, value: () => undefined });
    try {
      await mount();
      const pin = item("pin:创造");
      const pointer = (type: string, clientY: number) =>
        act(() => {
          pin.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, button: 0, pointerId: 7, clientY }));
        });
      pointer("pointerdown", 100);
      pointer("pointermove", 100 + PIN_STEP);
      keydown(window, "Escape");
      // 放弃就地放下：不等什么落地，缩回按 pop
      expect(pin.closest("li")?.hasAttribute("data-dragging")).toBe(false);
      expect(pin.closest("li")?.hasAttribute("data-landing")).toBe(true);
      pointer("pointerup", 100 + PIN_STEP);
      act(() => pin.click());
      await flush();
      expect(nav.route).toEqual({ page: "home" });
      expect(callsOf(ipc, "set_sidebar_pins")).toEqual([]);
      // 放弃之后的下一次正常点击照常进实例页
      act(() => pin.click());
      expect(nav.route).toEqual({ page: "instance", id: "创造", tab: "overview" });
    } finally {
      delete (HTMLElement.prototype as { setPointerCapture?: unknown }).setPointerCapture;
    }
  });

  it("拖动途中按 Esc 放弃时指针还按着：刚放下的那一项不吃按下缩小，缩回播完也等松开才摘掉放下的记号", async () => {
    Object.defineProperty(HTMLElement.prototype, "setPointerCapture", { configurable: true, value: () => undefined });
    try {
      await mount();
      const pin = item("pin:创造");
      const row = pin.closest("li");
      if (row === null) throw new Error("固定项不在列表项里");
      // jsdom 没有指针捕获：按住期间由这里报指针 7 还被按钮捕获着
      let pressed = false;
      Object.defineProperty(pin, "hasPointerCapture", { configurable: true, value: (pointerId: number) => pressed && pointerId === 7 });
      const pointer = (type: string, clientY: number) =>
        act(() => {
          pin.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, button: 0, pointerId: 7, clientY }));
        });
      const press = pressShrinkRule();
      expect(pin.matches(press)).toBe(true);

      pressed = true;
      pointer("pointerdown", 100);
      pointer("pointermove", 100 + PIN_STEP);
      keydown(window, "Escape");
      expect(row.hasAttribute("data-landing")).toBe(true);
      expect(pin.matches(press)).toBe(false);
      // 缩回播完时还按着：记号留着，按下缩小不在这时补上来
      transformEnd(pin);
      expect(row.hasAttribute("data-landing")).toBe(true);
      expect(pin.matches(press)).toBe(false);

      pressed = false;
      pointer("pointerup", 100 + PIN_STEP);
      expect(row.hasAttribute("data-landing")).toBe(false);
      expect(pin.matches(press)).toBe(true);
    } finally {
      delete (HTMLElement.prototype as { setPointerCapture?: unknown }).setPointerCapture;
    }
  });

  it("拖动中方块保持上浮；松手提交新顺序后，被拖项从松手处用 pop 飞进空位，其余项 settle", async () => {
    Object.defineProperty(HTMLElement.prototype, "setPointerCapture", { configurable: true, value: () => undefined });
    try {
      // 松手之后每次读被拖那一行的布局时，它是不是还保持拿起的样子
      let released: HTMLElement | null = null;
      const liftedAtRead: boolean[] = [];
      stubRowLayout((row) => {
        if (row === released) liftedAtRead.push(row.hasAttribute("data-dragging"));
      });
      // 松手点要落在胶囊里才算提交：jsdom 不做布局，给一个足够大的矩形
      vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({ left: 0, top: 0, right: 1000, bottom: 1000, width: 1000, height: 1000, x: 0, y: 0, toJSON: () => ({}) });
      await mount();
      const pin = item("pin:生存");
      const row = pin.closest("li");
      if (row === null) throw new Error("固定项不在列表项里");
      // jsdom 没有指针捕获：缩回播完时指针早已松开，不再被按钮捕获
      Object.defineProperty(pin, "hasPointerCapture", { configurable: true, value: () => false });
      const pointer = (type: string, clientY: number) =>
        act(() => {
          pin.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, button: 0, pointerId: 7, clientX: 10, clientY }));
        });
      // 越过一格再多 5px：落点是第二格，松手时被拖项比空位低 5px
      const overshoot = 5;
      pointer("pointerdown", 100);
      pointer("pointermove", 100 + PIN_STEP + overshoot);
      expect(row.hasAttribute("data-dragging")).toBe(true);
      expect(pin.querySelector("[data-sk-art='iso']")?.className).toMatch(/lift/);

      motionCalls.length = 0;
      released = row;
      pointer("pointerup", 100 + PIN_STEP + overshoot);
      // 新顺序还没落地：保持拿起
      expect(row.hasAttribute("data-dragging")).toBe(true);
      expect(row.hasAttribute("data-landing")).toBe(false);
      await flush();
      expect(callsOf(ipc, "set_sidebar_pins")).toEqual([{ pins: ["创造", "生存", "空岛"] }]);
      expect(motionCalls.filter((call) => call.transition === springs.pop)).toEqual([{ from: overshoot, transition: springs.pop }]);
      expect(motionCalls.filter((call) => call.transition === springs.settle)).toHaveLength(2);
      // 落地时读布局（节点已按新顺序挪好）那一刻还是拿起的样子，读完才放下：缩回与阴影淡出从挪好的节点上起步
      expect(liftedAtRead.length).toBeGreaterThan(0);
      expect(liftedAtRead.every(Boolean)).toBe(true);
      expect(row.hasAttribute("data-dragging")).toBe(false);
      expect(row.hasAttribute("data-landing")).toBe(true);
      // 样式表里按 pop 缩回的那条规则真的落在这个按钮上
      expect(pin.matches(pinRule("[data-landing]"))).toBe(true);

      // 别的属性（阴影叠层的透明度）播完不算；缩放播完才清掉放下的记号
      transformEnd(pin, "opacity");
      expect(row.hasAttribute("data-landing")).toBe(true);
      transformEnd(pin);
      expect(row.hasAttribute("data-landing")).toBe(false);
      expect(pin.matches(pinRule("[data-landing]"))).toBe(false);
    } finally {
      delete (HTMLElement.prototype as { setPointerCapture?: unknown }).setPointerCapture;
    }
  });

  it("放下之后焦点还在这一项、键盘按住空格时缩回播完：照常摘掉放下的记号，按下缩小显出来，不等一次不会来的指针松开", async () => {
    Object.defineProperty(HTMLElement.prototype, "setPointerCapture", { configurable: true, value: () => undefined });
    try {
      stubRowLayout();
      vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({ left: 0, top: 0, right: 1000, bottom: 1000, width: 1000, height: 1000, x: 0, y: 0, toJSON: () => ({}) });
      await mount();
      const pin = item("pin:生存");
      const row = pin.closest("li");
      if (row === null) throw new Error("固定项不在列表项里");
      // 指针已经松开，不再被按钮捕获；键盘按住空格时按钮处在 :active（jsdom 只在派发 mousedown 的那一刻认 :active，由这里报）
      let keyHeld = false;
      Object.defineProperty(pin, "hasPointerCapture", { configurable: true, value: () => false });
      const matches = pin.matches.bind(pin);
      Object.defineProperty(pin, "matches", { configurable: true, value: (selector: string) => (selector === ":active" ? keyHeld : matches(selector)) });
      const pointer = (type: string, clientY: number) =>
        act(() => {
          pin.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, button: 0, pointerId: 7, clientX: 10, clientY }));
        });
      pointer("pointerdown", 100);
      pointer("pointermove", 100 + PIN_STEP);
      pointer("pointerup", 100 + PIN_STEP);
      await flush();
      expect(callsOf(ipc, "set_sidebar_pins")).toEqual([{ pins: ["创造", "生存", "空岛"] }]);
      expect(row.hasAttribute("data-landing")).toBe(true);

      keyHeld = true;
      transformEnd(pin);
      expect(row.hasAttribute("data-landing")).toBe(false);
      expect(pin.matches(pressShrinkRule())).toBe(true);
    } finally {
      delete (HTMLElement.prototype as { setPointerCapture?: unknown }).setPointerCapture;
    }
  });

  /** 已固定 pins，另有一个安装一直不结束的新实例「新世界」停在「安装中、自动固定」，排在固定区末尾。 */
  async function mountWithInstalling(pins: string[]) {
    stubRowLayout();
    // 松手点要落在胶囊里才算提交：jsdom 不做布局，给一个足够大的矩形
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({ left: 0, top: 0, right: 1000, bottom: 1000, width: 1000, height: 1000, x: 0, y: 0, toJSON: () => ({}) });
    bootOverrides(ipc, { config, instances: [instanceDto("生存"), instanceDto("创造")], pins });
    ipc.overrides.set("install_version", () => new Promise(() => undefined));
    await mount();
    await act(async () => {
      await launcher.createInstance({ name: "新世界", mcVersion: "1.21.1", loader: "vanilla", loaderVersion: null, cover: "grass" });
    });
    await flush();
  }

  const pinOrder = () => [...document.querySelectorAll<HTMLElement>("[data-sidebar-item^='pin:']")].map((el) => el.dataset.sidebarItem);

  /** 按住 key 那一项从 fromY 拖到 toY 松手（指针 7）。 */
  function dragPin(key: string, fromY: number, toY: number): HTMLLIElement {
    const pin = item(key);
    const row = pin.closest("li");
    if (row === null) throw new Error("固定项不在列表项里");
    const pointer = (type: string, clientY: number) =>
      act(() => {
        pin.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, button: 0, pointerId: 7, clientX: 10, clientY }));
      });
    pointer("pointerdown", fromY);
    pointer("pointermove", toY);
    motionCalls.length = 0;
    pointer("pointerup", toY);
    return row;
  }

  it("拖动安装中自动固定的项越过已落库的项：已落库的顺序没变，不写入，松手当场放下，各项按 pop 弹回原位；之后不相干的增删不再给它用 pop", async () => {
    Object.defineProperty(HTMLElement.prototype, "setPointerCapture", { configurable: true, value: () => undefined });
    try {
      await mountWithInstalling(["生存"]);
      expect(pinOrder()).toEqual(["pin:生存", "pin:新世界"]);

      const row = dragPin("pin:新世界", 200, 200 - PIN_STEP);
      // 松手那一次提交里就放下，不等写入往返：被拖项从松手处、被越过的项从让位处，一起弹回原位
      expect(row.hasAttribute("data-dragging")).toBe(false);
      expect(row.hasAttribute("data-landing")).toBe(true);
      const back = motionCalls.filter((call) => call.transition === springs.pop);
      expect(back).toHaveLength(2);
      expect(back.map((call) => call.from)).toContain(-PIN_STEP);
      expect(motionCalls.filter((call) => call.transition === springs.settle)).toEqual([]);
      await flush();
      // 占位项写不进固定列表，写下去的内容与现状一样：不发这次写入
      expect(callsOf(ipc, "set_sidebar_pins")).toEqual([]);
      expect(pinOrder()).toEqual(["pin:生存", "pin:新世界"]);
      // 下一次按下固定项：按下的缩小走平常的 tap，放下的记号清掉
      act(() => {
        item("pin:生存").dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0, pointerId: 8, clientX: 10, clientY: 100 }));
        item("pin:生存").dispatchEvent(new PointerEvent("pointerup", { bubbles: true, cancelable: true, button: 0, pointerId: 8, clientX: 10, clientY: 100 }));
      });
      expect(row.hasAttribute("data-landing")).toBe(false);

      motionCalls.length = 0;
      await act(async () => {
        await launcher.togglePin("创造");
      });
      await flush();
      expect(pinOrder()).toEqual(["pin:生存", "pin:创造", "pin:新世界"]);
      // 新世界被新固定的创造挤到下一格：照常 settle，不再当成刚松手的那一项
      expect(motionCalls.filter((call) => call.transition === springs.pop)).toEqual([]);
      expect(motionCalls.filter((call) => call.transition === springs.settle).length).toBeGreaterThan(0);
    } finally {
      delete (HTMLElement.prototype as { setPointerCapture?: unknown }).setPointerCapture;
    }
  });

  it("已落库的末项拖过排在它后面的安装中的项：已落库的顺序没变，不写入，松手当场放下并弹回原位", async () => {
    Object.defineProperty(HTMLElement.prototype, "setPointerCapture", { configurable: true, value: () => undefined });
    try {
      await mountWithInstalling(["生存", "创造"]);
      expect(pinOrder()).toEqual(["pin:生存", "pin:创造", "pin:新世界"]);

      const row = dragPin("pin:创造", 150, 150 + PIN_STEP);
      expect(row.hasAttribute("data-dragging")).toBe(false);
      expect(row.hasAttribute("data-landing")).toBe(true);
      // 三项都按 pop 归位，被拖项从松手处（下面一格）弹回
      const back = motionCalls.filter((call) => call.transition === springs.pop);
      expect(back).toHaveLength(3);
      expect(back.map((call) => call.from)).toContain(PIN_STEP);
      expect(motionCalls.filter((call) => call.transition === springs.settle)).toEqual([]);
      await flush();
      expect(callsOf(ipc, "set_sidebar_pins")).toEqual([]);
      expect(pinOrder()).toEqual(["pin:生存", "pin:创造", "pin:新世界"]);
    } finally {
      delete (HTMLElement.prototype as { setPointerCapture?: unknown }).setPointerCapture;
    }
  });

  it("有安装中的项时把已落库的两项换了位：写入不含占位项的新顺序，不等写入回来就按新顺序落位", async () => {
    Object.defineProperty(HTMLElement.prototype, "setPointerCapture", { configurable: true, value: () => undefined });
    try {
      await mountWithInstalling(["生存", "创造"]);
      // 写入一直停在路上：落位只能来自乐观更新
      ipc.overrides.set("set_sidebar_pins", () => new Promise(() => undefined));

      const row = dragPin("pin:生存", 100, 100 + PIN_STEP);
      await flush();
      expect(callsOf(ipc, "set_sidebar_pins")).toEqual([{ pins: ["创造", "生存"] }]);
      expect(pinOrder()).toEqual(["pin:创造", "pin:生存", "pin:新世界"]);
      expect(row.hasAttribute("data-dragging")).toBe(false);
      expect(row.hasAttribute("data-landing")).toBe(true);
      expect(motionCalls.filter((call) => call.transition === springs.pop)).toHaveLength(1);
      expect(motionCalls.filter((call) => call.transition === springs.settle).length).toBeGreaterThan(0);
    } finally {
      delete (HTMLElement.prototype as { setPointerCapture?: unknown }).setPointerCapture;
    }
  });

  it("松手后新顺序还没落地（前一次写入还在路上）期间按下另一项、还没拖起来时按 Esc：Esc 照常放行，随后的点击照常进实例页", async () => {
    Object.defineProperty(HTMLElement.prototype, "setPointerCapture", { configurable: true, value: () => undefined });
    try {
      stubRowLayout();
      vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({ left: 0, top: 0, right: 1000, bottom: 1000, width: 1000, height: 1000, x: 0, y: 0, toJSON: () => ({}) });
      // 写入停在路上，按发出的先后逐个放行
      const writes: (() => void)[] = [];
      ipc.overrides.set("set_sidebar_pins", (args) => new Promise((resolve) => writes.push(() => resolve(args.pins))));
      await mount();
      // 第一次换位：乐观改顺序后当场落位，写入挂着
      dragPin("pin:生存", 100, 100 + PIN_STEP);
      await flush();
      expect(pinOrder()).toEqual(["pin:创造", "pin:生存", "pin:空岛"]);
      // 第二次换位排在第一次写入之后，乐观更新也要等它：被拖项保持拿起
      const dragged = dragPin("pin:空岛", 200, 200 - PIN_STEP);
      await flush();
      expect(dragged.hasAttribute("data-dragging")).toBe(true);

      const other = item("pin:创造");
      const pointer = (type: string) =>
        act(() => {
          other.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, button: 0, pointerId: 8, clientX: 10, clientY: 50 }));
        });
      pointer("pointerdown");
      expect(keydown(window, "Escape").defaultPrevented).toBe(false);
      pointer("pointerup");
      act(() => other.click());
      expect(nav.route).toEqual({ page: "instance", id: "创造", tab: "overview" });

      writes[0]();
      await flush();
      expect(callsOf(ipc, "set_sidebar_pins")).toEqual([{ pins: ["创造", "生存", "空岛"] }, { pins: ["创造", "空岛", "生存"] }]);
      expect(pinOrder()).toEqual(["pin:创造", "pin:空岛", "pin:生存"]);
      expect(dragged.hasAttribute("data-dragging")).toBe(false);
    } finally {
      delete (HTMLElement.prototype as { setPointerCapture?: unknown }).setPointerCapture;
    }
  });

  it("样式表里经由行去找固定项按钮的规则都对得上 DOM 树：按钮外面隔着名称提示的包裹层，子选择器走不通", async () => {
    await mount();
    const pin = item("pin:生存");
    // 按下缩小、拿起、放下、减少动画的降级都在里面：筛选本身漏了规则时这里先挂
    expect(PIN_SELECTORS.some((s) => s.includes("[data-landing]"))).toBe(true);
    expect(PIN_SELECTORS.some((s) => s.endsWith(":active"))).toBe(true);
    expect(PIN_SELECTORS.some((s) => s.includes("[data-sk-reduced]"))).toBe(true);
    for (const selector of PIN_SELECTORS) {
      expect(pin.matches(skeleton(selector)), selector).toBe(true);
    }
  });

  it("选中滑块停在选中那一行上；落到固定实例上只留指示条；账户页没有选中项时收起", async () => {
    stubRowLayout();
    await mount();
    expect(selection().hasAttribute("data-on")).toBe(true);
    expect(selection().dataset.kind).toBe("nav");
    expect(selection().style.translate).toBe(`0px ${rowTop(0)}px`);
    // 选中条目自己不铺底：浅底由滑块给
    expect(document.querySelectorAll("[data-sidebar-selection]")).toHaveLength(1);

    act(() => item("discover").click());
    expect(selection().style.translate).toBe(`0px ${rowTop(2)}px`);
    expect(selection().dataset.kind).toBe("nav");

    act(() => item("pin:创造").click());
    expect(selection().style.translate).toBe(`0px ${rowTop(6)}px`);
    expect(selection().dataset.kind).toBe("pin");

    act(() => nav.go({ page: "accounts" }));
    expect(selection().hasAttribute("data-on")).toBe(false);

    act(() => nav.go({ page: "settings" }));
    expect(selection().hasAttribute("data-on")).toBe(true);
    expect(selection().dataset.kind).toBe("nav");
    expect(selection().style.translate).toBe(`0px ${rowTop(8)}px`);
  });

  it("冷启动：滑块在侧栏挂上那一刻关着过渡显出；之后从收起到显出先关着过渡换好种类，再按过渡淡入", async () => {
    // jsdom 不算样式：读行布局的那一刻，就是浏览器按滑块当时的属性算样式、决定起不起过渡的时刻
    const atLayoutRead: { on: boolean; instant: boolean; kind: string | undefined }[] = [];
    vi.spyOn(HTMLElement.prototype, "offsetTop", "get").mockImplementation(function (this: HTMLElement) {
      const index = [...document.querySelectorAll("[data-sidebar-row]")].indexOf(this);
      const slider = document.querySelector<HTMLElement>("[data-sidebar-selection]");
      if (index >= 0 && slider !== null) atLayoutRead.push({ on: slider.hasAttribute("data-on"), instant: slider.hasAttribute("data-instant"), kind: slider.dataset.kind });
      return index < 0 ? 0 : rowTop(index);
    });
    await mount();
    expect(atLayoutRead[0]).toEqual({ on: true, instant: true, kind: "nav" });
    expect(selection().hasAttribute("data-instant")).toBe(false);
    expect(selection().hasAttribute("data-on")).toBe(true);

    act(() => nav.go({ page: "accounts" }));
    expect(selection().hasAttribute("data-on")).toBe(false);
    atLayoutRead.length = 0;
    act(() => item("pin:创造").click());
    // 种类在收起时就换成固定项、关着过渡；显出留到读完布局之后，照常淡入
    expect(atLayoutRead[0]).toEqual({ on: false, instant: true, kind: "pin" });
    expect(selection().hasAttribute("data-instant")).toBe(false);
    expect(selection().hasAttribute("data-on")).toBe(true);
    expect(selection().style.translate).toBe(`0px ${rowTop(6)}px`);

    // 显着的滑块从固定项滑回主导航：浅底照常淡入，不关过渡
    atLayoutRead.length = 0;
    act(() => item("home").click());
    expect(atLayoutRead[0]).toEqual({ on: true, instant: false, kind: "nav" });
  });

  it("收起的淡出还没播完就又要显出：不关过渡，从此刻的透明度反向淡回；只有位移动画在播时照常关着过渡换种类", async () => {
    const atLayoutRead: { on: boolean; instant: boolean; kind: string | undefined }[] = [];
    vi.spyOn(HTMLElement.prototype, "offsetTop", "get").mockImplementation(function (this: HTMLElement) {
      const index = [...document.querySelectorAll("[data-sidebar-row]")].indexOf(this);
      const slider = document.querySelector<HTMLElement>("[data-sidebar-selection]");
      if (index >= 0 && slider !== null) atLayoutRead.push({ on: slider.hasAttribute("data-on"), instant: slider.hasAttribute("data-instant"), kind: slider.dataset.kind });
      return index < 0 ? 0 : rowTop(index);
    });
    // jsdom 没有 Web Animations：给滑块补上 getAnimations，按需报出此刻在播的动画
    class FakeTransition {
      constructor(readonly transitionProperty: string) {}
    }
    vi.stubGlobal("CSSTransition", FakeTransition);
    let running: object[] = [];
    await mount();
    Object.defineProperty(selection(), "getAnimations", { configurable: true, value: () => running });

    act(() => nav.go({ page: "accounts" }));
    expect(selection().hasAttribute("data-on")).toBe(false);
    // 淡出途中（滑块自己的位移动画也还在）点回固定项
    running = [{}, new FakeTransition("opacity")];
    atLayoutRead.length = 0;
    act(() => item("pin:创造").click());
    expect(atLayoutRead[0]).toEqual({ on: false, instant: false, kind: "pin" });
    expect(selection().hasAttribute("data-on")).toBe(true);
    expect(selection().style.translate).toBe(`0px ${rowTop(6)}px`);

    // 淡出已经播完，只剩位移动画：照常关着过渡先换好种类
    act(() => nav.go({ page: "accounts" }));
    running = [{}];
    atLayoutRead.length = 0;
    act(() => item("home").click());
    expect(atLayoutRead[0]).toEqual({ on: false, instant: true, kind: "nav" });
    expect(selection().hasAttribute("data-instant")).toBe(false);
    expect(selection().hasAttribute("data-on")).toBe(true);
  });

  it("淡出没播完就又显出、而且换了一行：按仍显示着处理，从停着的那一行沿弹簧滑过去；淡出播完后再显出则直接出现在新行上", async () => {
    stubRowLayout();
    class FakeTransition {
      constructor(readonly transitionProperty: string) {}
    }
    vi.stubGlobal("CSSTransition", FakeTransition);
    let running: object[] = [];
    await mount();
    const slider = selection();
    Object.defineProperty(slider, "getAnimations", { configurable: true, value: () => running });
    // jsdom 没有 Web Animations：记下滑块交给合成线程的每一条轨迹。滑过去才有轨迹，直接到位没有
    const tracks: Keyframe[][] = [];
    Object.defineProperty(slider, "animate", {
      configurable: true,
      value: (frames: Keyframe[]) => {
        tracks.push(frames);
        return { currentTime: 0, cancel: () => undefined, onfinish: null };
      },
    });

    act(() => nav.go({ page: "accounts" }));
    running = [new FakeTransition("opacity")];
    act(() => item("pin:创造").click());
    expect(tracks).toHaveLength(1);
    expect(tracks[0][0].translate).toBe(`0px ${rowTop(0)}px`);
    expect(tracks[0].at(-1)?.translate).toBe(`0px ${rowTop(6)}px`);
    expect(slider.style.translate).toBe(`0px ${rowTop(6)}px`);
    expect(slider.hasAttribute("data-on")).toBe(true);

    act(() => nav.go({ page: "accounts" }));
    running = [];
    tracks.length = 0;
    act(() => item("home").click());
    expect(tracks).toEqual([]);
    expect(slider.style.translate).toBe(`0px ${rowTop(0)}px`);
  });

  it("在实例页取消固定当前实例：选中项换到实例库与固定顺序变化落在同一次提交里，滑块照样从固定行沿弹簧滑过去，不被直接到位掐断", async () => {
    stubRowLayout();
    await mount();
    act(() => item("pin:创造").click());
    const slider = selection();
    expect(slider.style.translate).toBe(`0px ${rowTop(6)}px`);
    // jsdom 没有 Web Animations：记下滑块交给合成线程的每一条轨迹，以及之后有没有被取消
    const tracks: { frames: Keyframe[]; cancelled: boolean }[] = [];
    Object.defineProperty(slider, "animate", {
      configurable: true,
      value: (frames: Keyframe[]) => {
        const track = { frames, cancelled: false };
        tracks.push(track);
        return {
          currentTime: 0,
          cancel: () => {
            track.cancelled = true;
          },
          onfinish: null,
        };
      },
    });

    await act(async () => {
      await launcher.togglePin("创造");
    });
    await flush();
    expect(callsOf(ipc, "set_sidebar_pins")).toEqual([{ pins: ["生存", "空岛"] }]);
    expect(nav.route).toEqual({ page: "instance", id: "创造", tab: "overview" });
    expect(tracks).toHaveLength(1);
    expect(tracks[0].frames[0].translate).toBe(`0px ${rowTop(6)}px`);
    expect(tracks[0].frames.at(-1)?.translate).toBe(`0px ${rowTop(1)}px`);
    expect(tracks[0].cancelled).toBe(false);
    expect(slider.style.translate).toBe(`0px ${rowTop(1)}px`);
  });

  describe("减少动画时的选中滑块", () => {
    async function mountReduced() {
      view = render(
        <MotionConfig reducedMotion="always">
          <LauncherProvider>
            <ShellProvider>
              <ChromeProvider value={chrome}>
                <Probe />
                <Sidebar />
                <OverlayRoot />
              </ChromeProvider>
            </ShellProvider>
          </LauncherProvider>
        </MotionConfig>,
      );
      await flush();
    }

    interface PartFade {
      part: string;
      frames: Keyframe[];
      ms: unknown;
      easing: unknown;
      cancelled: boolean;
    }
    let fades: PartFade[] = [];
    /** 读行布局的那一刻滑块身上的属性：那一刻就是浏览器按当时的属性算样式、决定起不起过渡的时刻。 */
    let atLayoutRead: { on: boolean; instant: boolean; kind: string | undefined }[] = [];
    /** 按 fade.in 从透明淡到不透明。 */
    const fadeOf = (part: string): PartFade => ({
      part,
      frames: [{ opacity: 0 }, { opacity: 1 }],
      ms: fade.in.duration * 1000,
      easing: expect.stringContaining(fade.in.ease.join(", ")),
      cancelled: false,
    });

    beforeEach(() => {
      fades = [];
      atLayoutRead = [];
      stubRowLayout(() => {
        const slider = selection();
        atLayoutRead.push({ on: slider.hasAttribute("data-on"), instant: slider.hasAttribute("data-instant"), kind: slider.dataset.kind });
      });
      // jsdom 没有 Web Animations：给 span 补上 animate，记下滑块里浅底与指示条的透明度动画（滑块自己是 div，位移不经这里）
      Object.defineProperty(HTMLSpanElement.prototype, "animate", {
        configurable: true,
        value(this: HTMLSpanElement, frames: Keyframe[], options: KeyframeAnimationOptions) {
          const part = this.className === styles.selBlock ? "block" : this.className === styles.selBar ? "bar" : this.className;
          const entry: PartFade = { part, frames, ms: options.duration, easing: options.easing, cancelled: false };
          if (this.closest("[data-sidebar-selection]") !== null) fades.push(entry);
          return {
            cancel: () => {
              entry.cancelled = true;
            },
          };
        },
      });
    });
    afterEach(() => {
      delete (HTMLSpanElement.prototype as { animate?: unknown }).animate;
    });

    it("换行时一步到位，浅底与指示条在新行上按 fade.in 从透明淡入；挂载那一次不淡，落到固定项上只淡指示条", async () => {
      await mountReduced();
      expect(selection().style.translate).toBe(`0px ${rowTop(0)}px`);
      expect(fades).toEqual([]);

      act(() => item("discover").click());
      expect(selection().style.translate).toBe(`0px ${rowTop(2)}px`);
      expect(selection().hasAttribute("data-on")).toBe(true);
      expect(fades).toEqual([fadeOf("block"), fadeOf("bar")]);

      // 换到固定项：关着过渡换好种类，浅底不在固定项上先显出再淡掉；上一次还没播完的淡入停掉，只淡指示条
      const previous = fades;
      fades = [];
      atLayoutRead = [];
      act(() => item("pin:创造").click());
      expect(atLayoutRead[0]).toEqual({ on: true, instant: true, kind: "pin" });
      expect(selection().hasAttribute("data-instant")).toBe(false);
      expect(selection().style.translate).toBe(`0px ${rowTop(6)}px`);
      expect(previous.map((entry) => entry.cancelled)).toEqual([true, true]);
      expect(fades).toEqual([fadeOf("bar")]);

      // 还在同一行（再点一次只滚回顶部）：不淡
      fades = [];
      act(() => item("pin:创造").click());
      expect(fades).toEqual([]);
    });

    it("指针按下主导航就在那一行淡入，点成之后不再淡一次；在别处松开没点成，就在原来那一行淡回", async () => {
      await mountReduced();
      act(() => {
        item("tasks").dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0 }));
      });
      expect(selection().style.translate).toBe(`0px ${rowTop(4)}px`);
      expect(fades).toEqual([fadeOf("block"), fadeOf("bar")]);
      fades = [];
      // 点击是离散事件，浏览器里它引起的更新在事件结束时就提交了，排在松手时那个定时器之前
      act(() => {
        window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true }));
        item("tasks").click();
      });
      act(() => {
        vi.advanceTimersByTime(0);
      });
      expect(nav.route).toEqual({ page: "tasks" });
      expect(selection().style.translate).toBe(`0px ${rowTop(4)}px`);
      expect(fades).toEqual([]);

      act(() => {
        item("library").dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0 }));
      });
      fades = [];
      act(() => {
        window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true }));
        vi.advanceTimersByTime(0);
      });
      expect(selection().style.translate).toBe(`0px ${rowTop(4)}px`);
      expect(fades).toEqual([fadeOf("block"), fadeOf("bar")]);
    });

    it("收起的淡出没播完就在另一行显出：同样在新行上从透明淡入；回到原来那一行则从此刻的透明度淡回，不另做淡入", async () => {
      class FakeTransition {
        constructor(readonly transitionProperty: string) {}
      }
      vi.stubGlobal("CSSTransition", FakeTransition);
      let running: object[] = [];
      await mountReduced();
      Object.defineProperty(selection(), "getAnimations", { configurable: true, value: () => running });

      act(() => nav.go({ page: "accounts" }));
      expect(selection().hasAttribute("data-on")).toBe(false);
      running = [new FakeTransition("opacity")];
      atLayoutRead = [];
      act(() => item("pin:创造").click());
      // 关着过渡显出：停住还在播的淡出，透明度全交给浅底与指示条自己的淡入
      expect(atLayoutRead[0]).toEqual({ on: true, instant: true, kind: "pin" });
      expect(selection().hasAttribute("data-instant")).toBe(false);
      expect(selection().hasAttribute("data-on")).toBe(true);
      expect(selection().style.translate).toBe(`0px ${rowTop(6)}px`);
      expect(fades).toEqual([fadeOf("bar")]);

      act(() => nav.go({ page: "accounts" }));
      fades = [];
      atLayoutRead = [];
      act(() => nav.go({ page: "instance", id: "创造", tab: "overview" }));
      expect(atLayoutRead[0]).toEqual({ on: false, instant: false, kind: "pin" });
      expect(selection().hasAttribute("data-on")).toBe(true);
      expect(fades).toEqual([]);
    });

    it("从收起到显出（淡出已经播完）照常由样式表的过渡淡入，不另做淡入；之前没播完的淡入停掉", async () => {
      await mountReduced();
      act(() => item("library").click());
      const stale = fades;
      expect(stale.map((entry) => entry.part)).toEqual(["block", "bar"]);
      act(() => nav.go({ page: "accounts" }));
      fades = [];
      atLayoutRead = [];
      act(() => item("pin:空岛").click());
      expect(atLayoutRead[0]).toEqual({ on: false, instant: true, kind: "pin" });
      expect(selection().hasAttribute("data-on")).toBe(true);
      expect(selection().style.translate).toBe(`0px ${rowTop(7)}px`);
      // 浅底的淡入还在播的话会在固定项上把它显出来
      expect(stale.map((entry) => entry.cancelled)).toEqual([true, true]);
      expect(fades).toEqual([]);
    });

    it("不减少动画时换行照常滑，浅底与指示条不另做淡入", async () => {
      await mount();
      act(() => item("discover").click());
      act(() => item("pin:创造").click());
      expect(selection().style.translate).toBe(`0px ${rowTop(6)}px`);
      expect(fades).toEqual([]);
    });
  });

  it("指针按下主导航条目：滑块先行出发；在别处松开没点成，就滑回当前选中项", async () => {
    stubRowLayout();
    await mount();
    act(() => {
      item("tasks").dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0 }));
    });
    expect(selection().style.translate).toBe(`0px ${rowTop(4)}px`);
    expect(nav.route).toEqual({ page: "home" });
    act(() => {
      window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true }));
      vi.advanceTimersByTime(0);
    });
    expect(selection().style.translate).toBe(`0px ${rowTop(0)}px`);
  });

  it("按下后点成了：滑块留在新选中项上；右键按下不出发", async () => {
    stubRowLayout();
    await mount();
    act(() => {
      item("library").dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 2 }));
    });
    expect(selection().style.translate).toBe(`0px ${rowTop(0)}px`);
    act(() => {
      item("library").dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0 }));
    });
    act(() => {
      window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true }));
      item("library").click();
      vi.advanceTimersByTime(0);
    });
    expect(nav.route).toEqual({ page: "library" });
    expect(selection().style.translate).toBe(`0px ${rowTop(1)}px`);
  });

  it("取消固定：退场的那一项被抽出布局，其余项不必等它淡完再补位", async () => {
    await mount();
    const row = item("pin:生存").closest("li");
    if (row === null) throw new Error("固定项不在列表项里");
    // popLayout 要量到非零的宽高才抽出布局，jsdom 里没有布局，手工给出
    row.style.width = "64px";
    row.style.height = "44px";
    act(() => item("pin:生存").focus());
    keydown(item("pin:生存"), "ContextMenu");
    await flush();
    const unpin = [...document.querySelectorAll<HTMLElement>("[role='menuitem']")].find((el) => el.textContent === SIDEBAR_COPY.unpin);
    if (unpin === undefined) throw new Error("菜单里没有取消固定");
    act(() => unpin.click());
    await flush();
    expect(callsOf(ipc, "set_sidebar_pins")).toEqual([{ pins: ["创造", "空岛"] }]);
    // 这个标记由 popLayout 写在它拿到的元素上：固定项没把 ref 交出去时它拿不到元素，标记不会出现
    expect(row.dataset.motionPopId).toMatch(/\S/);
  });

  it("随固定区一起出现的项不播入场；之后新固定的项从小处弹入", async () => {
    bootOverrides(ipc, { config, instances: [instanceDto("生存"), instanceDto("创造"), instanceDto("空岛"), instanceDto("末地")], pins: ["生存", "创造", "空岛"] });
    await mount();
    const rowOf = (key: string) => {
      const row = item(key).closest("li");
      if (row === null) throw new Error(`${key} 不在列表项里`);
      return row;
    };
    // jsdom 里动画不走帧：入场的项停在起点（透明），不播的项直接是终点
    expect(rowOf("pin:生存").style.opacity).toBe("1");
    await act(async () => {
      await launcher.togglePin("末地");
    });
    await flush();
    expect(callsOf(ipc, "set_sidebar_pins")).toEqual([{ pins: ["生存", "创造", "空岛", "末地"] }]);
    expect(rowOf("pin:末地").style.opacity).toBe("0");
    expect(rowOf("pin:生存").style.opacity).toBe("1");
  });

  // jsdom 里动画不走帧：新固定的项停在入场起点上，看得出它从哪里起步。退场见 Sidebar.pin-exit.test.tsx
  const pinEntrances: [string, "never" | "always", string][] = [
    ["平常从 0.6 弹入", "never", "scale(0.6)"],
    ["减少动画只淡入，不缩放", "always", "none"],
  ];
  it.each(pinEntrances)("之后新固定的项：%s", async (_name, reducedMotion, transform) => {
    bootOverrides(ipc, { config, instances: [instanceDto("生存"), instanceDto("末地")], pins: ["生存"] });
    view = render(
      <MotionConfig reducedMotion={reducedMotion}>
        <LauncherProvider>
          <ShellProvider>
            <ChromeProvider value={chrome}>
              <Probe />
              <Sidebar />
              <OverlayRoot />
            </ChromeProvider>
          </ShellProvider>
        </LauncherProvider>
      </MotionConfig>,
    );
    await flush();
    await act(async () => {
      await launcher.togglePin("末地");
    });
    await flush();
    const row = item("pin:末地").closest("li");
    if (row === null) throw new Error("新固定的项不在列表项里");
    expect(row.style.opacity).toBe("0");
    expect(row.style.transform).toBe(transform);
  });

  it("分隔线常驻：一个固定实例都没有时也在", async () => {
    bootOverrides(ipc, { config, instances: [instanceDto("生存")], pins: [] });
    await mount();
    expect(document.querySelectorAll("[data-sidebar-item^='pin:']")).toHaveLength(0);
    expect(document.querySelectorAll("nav [role='separator']")).toHaveLength(1);
  });

  it("冷启动：实例还没读到时不画固定区与新建按钮，读到后一起出现并淡入", async () => {
    let arrive: () => void = () => {
      throw new Error("实例列表还没被请求");
    };
    ipc.overrides.set(
      "list_instances",
      () =>
        new Promise((resolve) => {
          arrive = () => resolve([instanceDto("生存"), instanceDto("创造"), instanceDto("空岛")]);
        }),
    );
    await mount();
    expect(document.querySelector("[data-sidebar-item='create']")).toBeNull();
    expect(document.querySelectorAll("[data-sidebar-item^='pin:']")).toHaveLength(0);
    // 主导航、分隔线与设置不等数据
    expect(item("home").tabIndex).toBe(0);
    expect(item("settings")).toBeInstanceOf(HTMLButtonElement);
    expect(document.querySelectorAll("nav [role='separator']")).toHaveLength(1);

    arrive();
    await flush();
    expect([...document.querySelectorAll<HTMLElement>("[data-sidebar-item^='pin:']")].map((el) => el.dataset.sidebarItem)).toEqual(["pin:生存", "pin:创造", "pin:空岛"]);
    expect(item("create").closest("[data-late]")).not.toBeNull();
    expect(item("pin:生存").closest("ul")?.parentElement?.hasAttribute("data-late")).toBe(true);
  });

  it("侧栏挂载前数据就读到了（首次启动向导收尾后才换上主界面）：固定区与新建按钮直接出现，不播淡入", async () => {
    const tree = (withSidebar: boolean) => (
      <LauncherProvider>
        <ShellProvider>
          <ChromeProvider value={chrome}>
            <Probe />
            {withSidebar && <Sidebar />}
            <OverlayRoot />
          </ChromeProvider>
        </ShellProvider>
      </LauncherProvider>
    );
    view = render(tree(false));
    await flush();
    view.rerender(tree(true));
    await flush();
    expect(item("create").closest("[data-late]")).toBeNull();
    expect(item("pin:生存").closest("ul")?.parentElement?.hasAttribute("data-late")).toBe(false);
  });

  it("固定实例名称提示的第二行套在等宽数字的槽里", async () => {
    await mount();
    act(() => {
      item("pin:生存").dispatchEvent(new PointerEvent("pointerover", { bubbles: true }));
    });
    act(() => {
      vi.advanceTimersByTime(TOOLTIP_TIMING.sidebarDelay);
    });
    const tip = document.querySelector("[role='tooltip']");
    if (tip === null) throw new Error("悬停后没有出现名称提示");
    const line = tip.querySelector("[class*='pinLine']");
    expect(line?.textContent).toBe(AVATAR_LINE.ready(null, Date.now()));
  });

  it("名称提示第二行的时长按起点满整秒时跳，不从提示出现的时刻起跳：运行中从进入运行算，就绪时从上次游玩算", async () => {
    const since = Date.now() - 65_300;
    const played = Date.now() - 20_700;
    ipc.overrides.set("list_instances", () => [instanceDto("生存"), instanceDto("创造", { last_played_at: played }), instanceDto("空岛")]);
    ipc.overrides.set("running_game", () => ({ games: [runningGameInfo({ running_since: since })], broken_records: [] }));
    await mount();
    const follow = async (name: string, expected: () => string) => {
      act(() => {
        item(`pin:${name}`).dispatchEvent(new PointerEvent("pointerover", { bubbles: true }));
      });
      act(() => {
        vi.advanceTimersByTime(TOOLTIP_TIMING.sidebarDelay);
      });
      const tip = [...document.querySelectorAll("[role='tooltip']")].find((el) => el.textContent?.startsWith(name));
      if (tip === undefined) throw new Error(`悬停「${name}」后没有出现名称提示`);
      for (let i = 0; i < 20; i++) {
        await act(async () => {
          await vi.advanceTimersByTimeAsync(100);
        });
        expect(tip.querySelector("[class*='pinLine']")?.textContent).toBe(expected());
      }
    };
    await follow("生存", () => AVATAR_LINE.running(Date.now() - since));
    await follow("创造", () => AVATAR_LINE.ready(played, Date.now()));
  });

  it.each<[string, Partial<InstanceDto>, string]>([
    ["补全修得好", { status: "broken", broken_reason: { kind: "missing_json" } }, "需要修复"],
    ["补全修不好", { status: "broken", broken_reason: { kind: "missing_json" }, unrepairable: { kind: "no_record", rename_to: null }, mc_version: null }, "文件不完整，补全无法修复"],
    ["整合包没导入完", { incomplete: { kind: "modpack", outcome: "pending", started_at: 1_699_000_000_000, spec: null, error: null } }, "整合包未完成导入，需要重新导入"],
  ])("损坏的固定实例（%s）：名称提示第二行按修不修得好换说法", async (_name, over, expected) => {
    ipc.overrides.set("list_instances", () => [instanceDto("生存", over), instanceDto("创造"), instanceDto("空岛")]);
    await mount();
    act(() => {
      item("pin:生存").dispatchEvent(new PointerEvent("pointerover", { bubbles: true }));
    });
    act(() => {
      vi.advanceTimersByTime(TOOLTIP_TIMING.sidebarDelay);
    });
    const tip = document.querySelector("[role='tooltip']");
    if (tip === null) throw new Error("悬停后没有出现名称提示");
    expect(tip.querySelector("[class*='pinLine']")?.textContent).toBe(expected);
  });

  it("主导航条目的名称写页面名，快捷键写在 aria-keyshortcuts 上", async () => {
    await mount();
    const pages = ["home", "library", "discover", "resources", "tasks"] as const;
    pages.forEach((page, index) => {
      expect(item(page).getAttribute("aria-label")).toBe(PAGE_LABEL[page]);
      expect(item(page).getAttribute("aria-keyshortcuts")).toBe(`Control+${index + 1}`);
    });
  });

  it.each(["vanilla", "fabric"] as const)("固定实例菜单按加载器列出管理入口并直达分页 %s", async (loader) => {
    const instance = instanceDto("test", { loaders: loader === "vanilla" ? [] : [{ kind: loader, version: "0.16.10" }] });
    bootOverrides(ipc, { config, instances: [instance], pins: [instance.id] });
    await mount();
    act(() => item("pin:test").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true })));
    await flush();
    const items = [...document.querySelectorAll<HTMLElement>("[role='menuitem']")];
    expect(items.map((entry) => entry.textContent)).toEqual([
      LAUNCH_COPY.launch,
      SIDEBAR_COPY.openDetail,
      ...(loader === "vanilla" ? [] : [SIDEBAR_COPY.openMods]),
      SIDEBAR_COPY.openSettings,
      SIDEBAR_COPY.openFolder,
      SIDEBAR_COPY.moveUp,
      SIDEBAR_COPY.moveDown,
      SIDEBAR_COPY.unpin,
    ]);
    act(() => items[2].click());
    expect(nav.route).toEqual({ page: "instance", id: instance.id, tab: loader === "vanilla" ? "settings" : "mods" });
  });

  describe("菜单开着时打开另一固定项的菜单：旧菜单留下播完退场，新菜单开着", () => {
    const menuOf = (name: string) => {
      const menu = [...document.querySelectorAll("[role='menu']")].find((el) => el.getAttribute("aria-label") === SIDEBAR_COPY.menuLabel(name));
      if (menu === undefined) throw new Error(`没有 ${name} 的菜单`);
      return menu;
    };
    // 浮层面板退场时带 data-exiting；jsdom 里退场动画不走帧，退场中的面板一直留在 DOM 里
    const exiting = (name: string) => menuOf(name).closest("[data-exiting]") !== null;

    it("键盘：旧菜单开着时用菜单键打开另一项", async () => {
      await mount();
      act(() => item("pin:生存").focus());
      keydown(item("pin:生存"), "ContextMenu");
      await flush();
      expect(exiting("生存")).toBe(false);
      keydown(item("pin:创造"), "ContextMenu");
      await flush();
      expect(exiting("创造")).toBe(false);
      expect(exiting("生存")).toBe(true);
    });

    it("指针：右键按下先把旧菜单当外部点击关掉，随后的 contextmenu 再打开新菜单", async () => {
      await mount();
      act(() => {
        item("pin:生存").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true }));
      });
      await flush();
      expect(exiting("生存")).toBe(false);
      act(() => {
        item("pin:创造").dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 2 }));
      });
      // 打开新菜单之前，旧菜单已经关上、开始退场
      expect(exiting("生存")).toBe(true);
      act(() => {
        item("pin:创造").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true }));
      });
      await flush();
      expect(exiting("创造")).toBe(false);
      expect(exiting("生存")).toBe(true);
    });
  });

  describe("开着菜单的实例被删掉", () => {
    const menuOf = (name: string) => [...document.querySelectorAll("[role='menu']")].find((el) => el.getAttribute("aria-label") === SIDEBAR_COPY.menuLabel(name));

    /** 键盘聚焦 name 那一项并用菜单键打开它的菜单。 */
    async function openMenu(name: string) {
      act(() => item(`pin:${name}`).focus());
      keydown(item(`pin:${name}`), "ContextMenu");
      await flush();
      const menu = menuOf(name);
      if (menu === undefined) throw new Error(`没有 ${name} 的菜单`);
      expect(menu.contains(document.activeElement)).toBe(true);
    }

    /** 实例列表重读回来，只剩 left 这几个实例。 */
    async function deleteAllBut(left: string[]) {
      ipc.overrides.set("list_instances", () => left.map((id) => instanceDto(id)));
      await act(async () => {
        await launcher.refreshInstances();
      });
      await flush();
    }

    it("菜单面板用删掉前的条目播退场，侧栏记成关上，别的固定项的名称提示照常出现", async () => {
      await mount();
      await openMenu("生存");
      await deleteAllBut(["创造", "空岛"]);
      // 面板还在、正在退场（jsdom 里退场不走帧，节点留着），名称与条目是删掉前的那一份
      const menu = menuOf("生存");
      if (menu === undefined) throw new Error("实例删掉后菜单一帧消失，没有播退场");
      expect(menu.closest("[data-exiting]")).not.toBeNull();
      expect([...menu.querySelectorAll("[role='menuitem']")].map((el) => el.textContent)).toContain(SIDEBAR_COPY.unpin);

      act(() => {
        item("pin:创造").dispatchEvent(new PointerEvent("pointerover", { bubbles: true }));
      });
      act(() => {
        vi.advanceTimersByTime(TOOLTIP_TIMING.sidebarDelay);
      });
      const tips = [...document.querySelectorAll("[role='tooltip']")].map((tip) => tip.textContent);
      expect(tips.some((text) => text !== null && text.startsWith("创造"))).toBe(true);
    });

    it("菜单开着时实例的启动视图变了：条目跟着刷新", async () => {
      await mount();
      await openMenu("生存");
      const first = () => menuOf("生存")?.querySelector("[role='menuitem']")?.textContent;
      expect(first()).toBe(LAUNCH_COPY.launch);
      ipc.overrides.set("list_instances", () => [instanceDto("生存", { status: "broken", broken_reason: { kind: "missing_json" } }), instanceDto("创造"), instanceDto("空岛")]);
      await act(async () => {
        await launcher.refreshInstances();
      });
      await flush();
      expect(first()).toBe(LAUNCH_COPY.repairAndLaunch);
      expect(menuOf("生存")?.closest("[data-exiting]")).toBeNull();
    });

    it("补全修不好的固定实例：第一项「修复并启动」带原因禁用，原因是后端给的原文，按下不排补全", async () => {
      const reason = "缺少版本 JSON，且未记录原先安装的内容";
      ipc.overrides.set("list_instances", () => [instanceDto("生存", { status: "broken", broken_reason: { kind: "missing_json" }, unrepairable: { kind: "no_record", rename_to: null }, mc_version: null }), instanceDto("创造"), instanceDto("空岛")]);
      await mount();
      await openMenu("生存");
      const first = menuOf("生存")?.querySelector<HTMLElement>("[role='menuitem']");
      if (first === null || first === undefined) throw new Error("菜单里没有条目");
      expect(first.textContent).toBe(LAUNCH_COPY.repairAndLaunch);
      expect(first.getAttribute("aria-disabled")).toBe("true");
      const tipId = first.getAttribute("aria-describedby");
      if (tipId === null) throw new Error("键盘高亮着的禁用项没有关联原因");
      expect(document.getElementById(tipId)?.textContent).toBe(reason);
      const errorsBefore = errorToasts();
      const active = document.activeElement;
      if (!(active instanceof HTMLElement)) throw new Error("菜单打开后焦点不在元素上");
      keydown(active, "Enter");
      await flush();
      expect(callsOf(ipc, "repair_instance")).toEqual([]);
      // 按键漏到状态容器的话，启动拦截同样不排补全，却会报一条错：没有新的错误通知才说明按键在菜单项上就被拦下了
      expect(errorToasts()).toEqual(errorsBefore);
    });

    it.each<[string, () => unknown, string]>([
      ["启动失败", () => new IpcError("files_offline", "还缺文件", { count: 3 }), LAUNCH_COPY.relaunch],
      ["启动被取消", () => cancelledError(), LAUNCH_COPY.launch],
    ])("%s后实例被重扫成无法通过补全修复：第一项带那一句原因禁用，按下不启动、不多报错", async (_name, failure, label) => {
      const reason = "缺少版本 JSON，且未记录原先安装的内容";
      ipc.overrides.set("launch_game", () => {
        throw failure();
      });
      await mount();
      await act(async () => {
        await launcher.launch("生存");
      });
      await flush();
      ipc.overrides.set("list_instances", () => [instanceDto("生存", { status: "broken", broken_reason: { kind: "missing_json" }, unrepairable: { kind: "no_record", rename_to: null }, mc_version: null }), instanceDto("创造"), instanceDto("空岛")]);
      await act(async () => {
        await launcher.refreshInstances();
      });
      await flush();
      await openMenu("生存");
      const first = menuOf("生存")?.querySelector<HTMLElement>("[role='menuitem']");
      if (first === null || first === undefined) throw new Error("菜单里没有条目");
      // 会话视图排在损坏之前：第一项仍是启动类的说法，只是带原因禁用
      expect(first.textContent).toBe(label);
      expect(first.getAttribute("aria-disabled")).toBe("true");
      const tipId = first.getAttribute("aria-describedby");
      if (tipId === null) throw new Error("键盘高亮着的禁用项没有关联原因");
      expect(document.getElementById(tipId)?.textContent).toBe(reason);
      const errorsBefore = errorToasts();
      const active = document.activeElement;
      if (!(active instanceof HTMLElement)) throw new Error("菜单打开后焦点不在元素上");
      keydown(active, "Enter");
      await flush();
      expect(callsOf(ipc, "launch_game")).toHaveLength(1);
      expect(callsOf(ipc, "repair_instance")).toEqual([]);
      expect(errorToasts()).toEqual(errorsBefore);
    });

    it("启动失败后实例照旧完好：第一项「重新启动」能按，按下再启动一次", async () => {
      ipc.overrides.set("launch_game", () => {
        throw new IpcError("files_offline", "还缺文件", { count: 3 });
      });
      await mount();
      await act(async () => {
        await launcher.launch("生存");
      });
      await flush();
      await openMenu("生存");
      const first = menuOf("生存")?.querySelector<HTMLElement>("[role='menuitem']");
      if (first === null || first === undefined) throw new Error("菜单里没有条目");
      expect(first.textContent).toBe(LAUNCH_COPY.relaunch);
      expect(first.getAttribute("aria-disabled")).toBeNull();
      const active = document.activeElement;
      if (!(active instanceof HTMLElement)) throw new Error("菜单打开后焦点不在元素上");
      keydown(active, "Enter");
      await flush();
      expect(callsOf(ipc, "launch_game")).toHaveLength(2);
    });

    it.each<[string, () => unknown, (repair: () => Promise<void>) => Promise<void>, string]>([
      [
        "启动失败后点了失败卡上的修复实例",
        () => new IpcError("version_broken", "无法读取版本 JSON"),
        async () => {
          const target = launcher.failureFix(String(callsOf(ipc, "launch_game")[0].taskId), "repair");
          if (!("run" in target)) throw new Error("修复实例应是命令类修复动作");
          await target.run();
        },
        LAUNCH_COPY.relaunch,
      ],
      ["启动被取消后补全了实例", () => cancelledError(), (repair) => repair(), LAUNCH_COPY.launch],
    ])("%s、补全进行中：第一项带「实例还在安装」禁用，按下不启动、不多报错", async (_name, failure, startRepair, label) => {
      ipc.overrides.set("launch_game", () => {
        throw failure();
      });
      // 补全一直不返回：实例停在安装中，会话视图仍排在它前面
      ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
      await mount();
      await act(async () => {
        await launcher.launch("生存");
      });
      await flush();
      await act(async () => {
        await startRepair(() => launcher.repairInstance("生存"));
      });
      await flush();
      expect(callsOf(ipc, "repair_instance")).toHaveLength(1);
      await openMenu("生存");
      const first = menuOf("生存")?.querySelector<HTMLElement>("[role='menuitem']");
      if (first === null || first === undefined) throw new Error("菜单里没有条目");
      expect(first.textContent).toBe(label);
      expect(first.getAttribute("aria-disabled")).toBe("true");
      const tipId = first.getAttribute("aria-describedby");
      if (tipId === null) throw new Error("键盘高亮着的禁用项没有关联原因");
      expect(document.getElementById(tipId)?.textContent).toBe("实例仍在安装");
      const errorsBefore = errorToasts();
      const active = document.activeElement;
      if (!(active instanceof HTMLElement)) throw new Error("菜单打开后焦点不在元素上");
      keydown(active, "Enter");
      await flush();
      expect(callsOf(ipc, "launch_game")).toHaveLength(1);
      // 按键漏到状态容器的话，启动拦截会以「实例还在安装」报一条错：没有新的错误通知才说明按键在菜单项上就被拦下了
      expect(errorToasts()).toEqual(errorsBefore);
    });

    it.each<[string, Partial<InstanceDto>, string]>([
      ["它依赖的实例正在运行", { base_busy: { id: "创造", activity: "running" } }, "它依赖的实例「创造」正在运行，结束后才能补全"],
      ["后端正在改动它的 Mod", { activity: "modifying" }, "正在改动此实例的 Mod、资源或设置，完成后才能补全"],
    ])("启动失败后实例被重扫成修得好的损坏、%s：第一项带补全的锁原因禁用，按下不排补全、不启动", async (_name, busy, reason) => {
      ipc.overrides.set("launch_game", () => {
        throw new IpcError("files_offline", "还缺文件", { count: 3 });
      });
      await mount();
      await act(async () => {
        await launcher.launch("生存");
      });
      await flush();
      ipc.overrides.set("list_instances", () => [instanceDto("生存", { status: "broken", broken_reason: { kind: "missing_json" }, ...busy }), instanceDto("创造"), instanceDto("空岛")]);
      await act(async () => {
        await launcher.refreshInstances();
      });
      await flush();
      await openMenu("生存");
      const first = menuOf("生存")?.querySelector<HTMLElement>("[role='menuitem']");
      if (first === null || first === undefined) throw new Error("菜单里没有条目");
      expect(first.textContent).toBe(LAUNCH_COPY.relaunch);
      expect(first.getAttribute("aria-disabled")).toBe("true");
      const tipId = first.getAttribute("aria-describedby");
      if (tipId === null) throw new Error("键盘高亮着的禁用项没有关联原因");
      expect(document.getElementById(tipId)?.textContent).toBe(reason);
      const errorsBefore = errorToasts();
      const active = document.activeElement;
      if (!(active instanceof HTMLElement)) throw new Error("菜单打开后焦点不在元素上");
      keydown(active, "Enter");
      await flush();
      // 按键漏到状态容器的话，启动拦截会把它转成修复并启动、排上补全
      expect(callsOf(ipc, "repair_instance")).toEqual([]);
      expect(callsOf(ipc, "launch_game")).toHaveLength(1);
      expect(errorToasts()).toEqual(errorsBefore);
    });

    it("焦点交给侧栏里原来的下一项", async () => {
      await mount();
      await openMenu("创造");
      await deleteAllBut(["生存", "空岛"]);
      expect(document.activeElement).toBe(item("pin:空岛"));
    });

    it("删掉的是末项：焦点交给上一项", async () => {
      await mount();
      await openMenu("空岛");
      await deleteAllBut(["生存", "创造"]);
      expect(document.activeElement).toBe(item("pin:创造"));
    });

    it("删掉的是唯一的固定项：焦点交给主页入口", async () => {
      bootOverrides(ipc, { config, instances: [instanceDto("生存"), instanceDto("创造")], pins: ["生存"] });
      await mount();
      await openMenu("生存");
      await deleteAllBut(["创造"]);
      expect(document.activeElement).toBe(item("home"));
    });

    it("焦点已经被带去侧栏之外：留在那里，不抢回来", async () => {
      await mount();
      await openMenu("创造");
      const elsewhere = document.createElement("button");
      document.body.append(elsewhere);
      try {
        act(() => elsewhere.focus());
        await deleteAllBut(["生存", "空岛"]);
        expect(document.activeElement).toBe(elsewhere);
      } finally {
        elsewhere.remove();
      }
    });
  });

  it("键盘从菜单里取消固定：菜单把焦点还给这一项，它退场时焦点交给原来的下一项", async () => {
    await mount();
    act(() => item("pin:生存").focus());
    keydown(item("pin:生存"), "ContextMenu");
    await flush();
    const unpin = [...document.querySelectorAll<HTMLElement>("[role='menuitem']")].find((el) => el.textContent === SIDEBAR_COPY.unpin);
    if (unpin === undefined) throw new Error("菜单里没有取消固定");
    act(() => unpin.click());
    await flush();
    expect(callsOf(ipc, "set_sidebar_pins")).toEqual([{ pins: ["创造", "空岛"] }]);
    expect(document.activeElement).toBe(item("pin:创造"));
  });

  it("菜单键打开固定实例的菜单，「下移」把它和下一项对调并写入", async () => {
    await mount();
    act(() => item("pin:生存").focus());
    keydown(item("pin:生存"), "ContextMenu");
    await flush();
    const moveDown = [...document.querySelectorAll<HTMLElement>("[role='menuitem']")].find((el) => el.textContent === SIDEBAR_COPY.moveDown);
    if (moveDown === undefined) throw new Error("菜单里没有下移");
    const moveUp = [...document.querySelectorAll<HTMLElement>("[role='menuitem']")].find((el) => el.textContent === SIDEBAR_COPY.moveUp);
    expect(moveUp?.getAttribute("aria-disabled")).toBe("true");
    act(() => moveDown.click());
    await flush();
    expect(callsOf(ipc, "set_sidebar_pins")).toEqual([{ pins: ["创造", "生存", "空岛"] }]);
    const pins = [...document.querySelectorAll<HTMLElement>("[data-sidebar-item^='pin:']")].map((el) => el.dataset.sidebarItem);
    expect(pins).toEqual(["pin:创造", "pin:生存", "pin:空岛"]);
  });

  it("末尾有安装中的项：上移下移只在已落库的项之间算，紧挨在它前面的项不能下移，它自己不能移，点了也不写入", async () => {
    await mountWithInstalling(["生存", "创造"]);
    expect(pinOrder()).toEqual(["pin:生存", "pin:创造", "pin:新世界"]);
    /** 键盘打开 name 那一项的菜单，返回其中「上移」「下移」两项。 */
    async function moveItemsOf(name: string) {
      act(() => item(`pin:${name}`).focus());
      keydown(item(`pin:${name}`), "ContextMenu");
      await flush();
      const menu = [...document.querySelectorAll("[role='menu']")].find((el) => el.getAttribute("aria-label") === SIDEBAR_COPY.menuLabel(name) && el.closest("[data-exiting]") === null);
      if (menu === undefined) throw new Error(`没有 ${name} 的菜单`);
      const entry = (label: string) => {
        const found = [...menu.querySelectorAll<HTMLElement>("[role='menuitem']")].find((el) => el.textContent === label);
        if (found === undefined) throw new Error(`${name} 的菜单里没有 ${label}`);
        return found;
      };
      return { up: entry(SIDEBAR_COPY.moveUp), down: entry(SIDEBAR_COPY.moveDown) };
    }

    const last = await moveItemsOf("创造");
    expect(last.up.getAttribute("aria-disabled")).toBeNull();
    expect(last.down.getAttribute("aria-disabled")).toBe("true");
    act(() => last.down.click());
    await flush();
    expect(callsOf(ipc, "set_sidebar_pins")).toEqual([]);
    keydown(window, "Escape");
    await flush();

    const installing = await moveItemsOf("新世界");
    expect(installing.up.getAttribute("aria-disabled")).toBe("true");
    expect(installing.down.getAttribute("aria-disabled")).toBe("true");
    act(() => installing.up.click());
    await flush();
    expect(callsOf(ipc, "set_sidebar_pins")).toEqual([]);
    keydown(window, "Escape");
    await flush();

    // 已落库的两项之间照常对调，写下去的不含安装中的项
    const first = await moveItemsOf("生存");
    expect(first.up.getAttribute("aria-disabled")).toBe("true");
    expect(first.down.getAttribute("aria-disabled")).toBeNull();
    act(() => first.down.click());
    await flush();
    expect(callsOf(ipc, "set_sidebar_pins")).toEqual([{ pins: ["创造", "生存"] }]);
    expect(pinOrder()).toEqual(["pin:创造", "pin:生存", "pin:新世界"]);
  });

  it("固定项处于启动前检查中：右键菜单里启动项禁用并说明，可点「跳过检查直接启动」或「取消」", async () => {
    const skipCheck = vi.fn();
    const cancelCheck = vi.fn();
    launchOverride.current = (entry) =>
      entry.instance.id === "生存" ? { ...entry, view: { kind: "checking", since: T0 }, skipCheck, cancelCheck } : entry;
    await mount();
    act(() => {
      item("pin:生存").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true }));
    });
    await flush();
    const menu = [...document.querySelectorAll("[role='menu']")].find(
      (el) => el.getAttribute("aria-label") === SIDEBAR_COPY.menuLabel("生存") && el.closest("[data-exiting]") === null,
    );
    if (menu === undefined) throw new Error("没有打开生存的菜单");
    const items = [...menu.querySelectorAll<HTMLElement>("[role='menuitem']")];
    expect(items[0].textContent).toBe(LAUNCH_COPY.launch);
    expect(items[0].getAttribute("aria-disabled")).toBe("true");

    const skip = items.find((el) => el.textContent === PACK_CHECK_COPY.skipAndLaunch);
    const cancel = items.find((el) => el.textContent === PACK_CHECK_COPY.cancel);
    if (skip === undefined || cancel === undefined) throw new Error("检查中菜单缺少跳过或取消项");
    act(() => skip.click());
    await flush();
    expect(skipCheck).toHaveBeenCalledTimes(1);

    act(() => {
      item("pin:生存").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true }));
    });
    await flush();
    const reopened = [...document.querySelectorAll("[role='menu']")].find(
      (el) => el.getAttribute("aria-label") === SIDEBAR_COPY.menuLabel("生存") && el.closest("[data-exiting]") === null,
    );
    const cancelAgain = [...(reopened?.querySelectorAll<HTMLElement>("[role='menuitem']") ?? [])].find((el) => el.textContent === PACK_CHECK_COPY.cancel);
    if (cancelAgain === undefined) throw new Error("再次打开菜单缺少取消项");
    act(() => cancelAgain.click());
    await flush();
    expect(cancelCheck).toHaveBeenCalledTimes(1);
  });
});
