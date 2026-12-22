// @vitest-environment jsdom
// @module-tag heavy-page
import { motion, useIsPresent } from "framer-motion";
import { act, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi, type MockInstance } from "vitest";
import { stubCanvas } from "../art/illustrations/test-canvas";
import { INSTANCE_TAB_LABEL, PAGE_LABEL } from "../copy/flows";
import { APP_NAME_EN } from "../lib/app-info";
import { thumbUrl } from "../mc/art";
import { DEFAULT_APPEARANCE, AppearanceProvider } from "../state/appearance";
import { cleanLauncherCache } from "../state/disk-usage";
import type { FlowProps } from "../state/flows";
import { LauncherProvider, useLauncher, type LauncherApi } from "../state/launcher";
import { askPackGate, resetPackGate } from "../state/pack-gate";
import { MICROSOFT_ACCOUNT_SECURITY_URL, PACK_GATE_COPY } from "../copy/pack-follow";
import { PAGE_IDS, type PageId, type Route } from "../state/route";
import { keydown, render, stubMatchMedia, stubResizeObserver, type Rendered } from "../test/dom";
import type { IpcRecorder } from "../test/fake-bridge";
import { GAME_LOG_EVENT } from "../ipc/launch";
import { CORE_EVENT } from "../ipc/tasks";
import { bootOverrides, callsOf, emit, instanceDto, resetRecorder, settle } from "../test/launcher";
import { Card } from "../ui/Card";
import { Page } from "../ui/Page";
import { useRemoteImage, type RemoteImageScope } from "../ui/remote-image";
import { RichText } from "../ui/RichText";
import { parseMarkdown } from "../ui/richtext-parse";
import { AppShell, PAGE_PRELOAD_IDLE_TIMEOUT_MS, type AppShellProps, type ShellFlows } from "./AppShell";
import { DROP_COPY, PAGE_ERROR_COPY, SHELL_ACTION_ERROR, SHELL_DEFECT_COPY } from "../copy/shell";
import { ErrorBoundary } from "./ErrorBoundary";
import type { PageTable } from "./nav";
import { createPageRegistry, type PageRegistry } from "./pages";
import { ShellProvider, useNav, useShell, type NavApi, type ShellApi } from "./shell";
import type { StartupNotice } from "./startup-notices";
import { WindowPortProvider, browserWindowPort, type WindowDropEvent, type WindowPort } from "./window";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

/** 各页面组件渲染的次数。 */
const pageRenders: Partial<Record<PageId, number>> = {};

/** 每个页面渲染一个带页面名的标记；在 broken 里的页面每次渲染都抛错（React 会同步重试一次，只抛一次接不住）。 */
function pageTable(loads: PageId[], broken: Set<PageId>): PageTable {
  const entries = PAGE_IDS.map((page) => {
    function Page({ route }: { route: Route }) {
      pageRenders[page] = (pageRenders[page] === undefined ? 0 : pageRenders[page]) + 1;
      if (broken.has(page)) {
        throw new Error(`${page} 页渲染出错`);
      }
      return (
        <p data-page={page}>
          {`${page}:${JSON.stringify(route)}`}
          {/* 入场探针：带 initial 的 motion 元素，内联透明度说明入场有没有被跳过。过渡拉得极长，用例跑完之前它都停在起点附近 */}
          {/* sk-guard-allow T8: 探针要在整条用例期间停在入场起点，时长故意写成一小时，不是界面动效参数 */}
          <motion.span data-entrance-probe="" initial={{ opacity: 0 }} animate={{ opacity: 1, transition: { duration: 3600, ease: "linear" } }} />
        </p>
      );
    }
    return [page, async () => {
      loads.push(page);
      return { default: Page };
    }] as const;
  });
  return Object.fromEntries(entries) as unknown as PageTable;
}

let view: Rendered | undefined;
let nav: NavApi;
let shell: ShellApi;
let launcher: LauncherApi;
let port: WindowPort & { show: ReturnType<typeof vi.fn> };
let loads: PageId[];
let broken: Set<PageId>;
let registry: PageRegistry;
let warn: MockInstance<typeof console.warn>;

function Probe() {
  nav = useNav();
  shell = useShell();
  launcher = useLauncher();
  return null;
}

function LoginStub({ login }: FlowProps<"login">) {
  return <p data-flow="login">{login.kind}</p>;
}

function OnboardingStub() {
  return <p data-flow="onboarding">向导</p>;
}

const flush = () =>
  act(async () => {
    await settle();
  });

let crashed: unknown;

async function mount(flows: Partial<ShellFlows> = {}, startupNotices?: AppShellProps["startupNotices"]) {
  crashed = undefined;
  view = render(
    <WindowPortProvider port={port}>
      <AppearanceProvider initial={{ ...DEFAULT_APPEARANCE, petals: false }}>
        <LauncherProvider>
          <ShellProvider>
            <Probe />
            <ErrorBoundary
              onError={() => undefined}
              fallback={(error) => {
                crashed = error;
                return <p data-crashed="" />;
              }}
            >
              <AppShell pages={registry} flows={{ login: LoginStub, onboarding: null, createInstance: null, ...flows }} startupNotices={startupNotices} />
            </ErrorBoundary>
          </ShellProvider>
        </LauncherProvider>
      </AppearanceProvider>
    </WindowPortProvider>,
  );
  await flush();
}

const pageShown = () => document.querySelector("[data-page]")?.getAttribute("data-page");

/** 接管空闲回调：登记的回调不自己跑，由用例决定空闲时段什么时候到来。 */
function stubIdleCallbacks() {
  const requests: { handle: number; callback: IdleRequestCallback; options: IdleRequestOptions | undefined }[] = [];
  const cancelled: number[] = [];
  vi.stubGlobal("requestIdleCallback", (callback: IdleRequestCallback, options?: IdleRequestOptions) => {
    const handle = requests.length + 1;
    requests.push({ handle, callback, options });
    return handle;
  });
  vi.stubGlobal("cancelIdleCallback", (handle: number) => void cancelled.push(handle));
  return {
    requests,
    cancelled,
    /** 空闲时段到来：跑一遍登记着、没撤掉的回调。 */
    run() {
      for (const request of requests) if (!cancelled.includes(request.handle)) request.callback({ didTimeout: false, timeRemaining: () => 10 });
    },
  };
}

beforeEach(async () => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  stubResizeObserver();
  stubMatchMedia(false);
  stubCanvas();
  HTMLElement.prototype.scrollTo = function scrollTo(this: HTMLElement) {
    this.scrollTop = 0;
  };
  bootOverrides(ipc, { instances: [instanceDto("生存")] });
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("updater_info", () => ({ current_version: "0.1.0", supported: false, unsupported_reason: null, available: null, downloaded_version: null, install_on_exit: false }));
  const base = browserWindowPort();
  port = { ...base, show: vi.fn(async () => {}) };
  loads = [];
  broken = new Set();
  registry = createPageRegistry(pageTable(loads, broken));
  await registry.load("home");
  warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
});
afterEach(() => {
  act(() => {
    resetPackGate();
  });
  view?.unmount();
  view = undefined;
  warn.mockRestore();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("外壳布局", () => {
  it("首帧就渲染已预载的主页；知道是否首次启动之后的下一帧才显示窗口", async () => {
    await mount();
    expect(pageShown()).toBe("home");
    expect(document.querySelector("nav")).not.toBeNull();
    expect(port.show).not.toHaveBeenCalled();
    // 显示命令应答后外壳记下窗口已显示（预载据此开始），那次重渲染也要落在 act 里
    await act(async () => {
      await vi.advanceTimersByTimeAsync(20);
    });
    expect(port.show).toHaveBeenCalledTimes(1);
  });

  it("首屏画完、窗口显示之后的第一个空闲时段预载其余页面：显示命令应答之前不登记，空闲到来之前不拉，不再等 800 ms", async () => {
    const idle = stubIdleCallbacks();
    const answers: (() => void)[] = [];
    port.show.mockImplementation(() => new Promise<void>((resolve) => void answers.push(resolve)));
    await mount();
    expect(port.show).not.toHaveBeenCalled();
    expect(idle.requests).toEqual([]);
    expect(loads).toEqual(["home"]);
    // 首屏那一帧请求显示窗口；命令还没应答（宿主的 UI 线程还没显示窗口），空闲回调不登记
    await act(async () => {
      await vi.advanceTimersByTimeAsync(20);
    });
    expect(port.show).toHaveBeenCalledTimes(1);
    expect(idle.requests).toEqual([]);
    expect(loads).toEqual(["home"]);
    await act(async () => {
      answers.forEach((answer) => answer());
      await settle();
    });
    expect(idle.requests.map((r) => r.options)).toEqual([{ timeout: PAGE_PRELOAD_IDLE_TIMEOUT_MS }]);
    expect(loads).toEqual(["home"]);
    // 主线程忙着、空闲迟迟不来：再走几帧也不自己开始，也不重复登记
    const busyFrames = 1 + Math.floor(Math.random() * 4);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(busyFrames * 16);
    });
    expect(idle.requests).toHaveLength(1);
    expect(loads).toEqual(["home"]);
    await act(async () => {
      idle.run();
      await settle();
    });
    expect([...loads].sort()).toEqual([...PAGE_IDS].sort());
  });

  it("显示窗口失败：失败进控制台，预载照常在之后的空闲时段开始", async () => {
    const idle = stubIdleCallbacks();
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    port.show.mockImplementation(async () => {
      throw new Error("显示失败");
    });
    await mount();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(20);
      await settle();
    });
    expect(error.mock.calls.filter((call) => call[0] === "窗口没能显示").map((call) => (call[1] as Error).message)).toEqual(["显示失败"]);
    expect(idle.requests).toHaveLength(1);
    await act(async () => {
      idle.run();
      await settle();
    });
    expect([...loads].sort()).toEqual([...PAGE_IDS].sort());
    error.mockRestore();
  });

  it("首屏之前不预载：「是否首次启动」还没读回时窗口不显示，过了 800 ms 与空闲超时也不登记空闲回调", async () => {
    const idle = stubIdleCallbacks();
    ipc.overrides.set("is_first_run", () => new Promise(() => undefined));
    await mount();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(800 + 2 * PAGE_PRELOAD_IDLE_TIMEOUT_MS);
    });
    expect(port.show).not.toHaveBeenCalled();
    expect(idle.requests).toEqual([]);
    expect(loads).toEqual(["home"]);
  });

  it("空闲到来之前外壳就卸载：撤掉登记的空闲回调，不再预载", async () => {
    const idle = stubIdleCallbacks();
    await mount();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(20);
      await settle();
    });
    expect(idle.requests.map((r) => r.handle)).toEqual([1]);
    view?.unmount();
    view = undefined;
    expect(idle.cancelled).toEqual([1]);
    await act(async () => {
      idle.run();
      await settle();
    });
    expect(loads).toEqual(["home"]);
  });

  it("主界面出来后预取一次游戏目录列表，实例库第一帧就有目录选择；首次启动向导期间不取", async () => {
    await mount();
    expect(callsOf(ipc, "list_game_directories")).toHaveLength(1);
    view?.unmount();
    view = undefined;
    resetRecorder(ipc);
    bootOverrides(ipc, { instances: [], firstRun: true });
    ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
    await mount({ onboarding: OnboardingStub });
    expect(document.querySelector("[data-flow='onboarding']")).not.toBeNull();
    expect(callsOf(ipc, "list_game_directories")).toEqual([]);
  });

  it("没加载过的页面挂起后照常出现，标题栏写页面名", async () => {
    await mount();
    act(() => nav.go({ page: "library" }));
    await flush();
    expect(pageShown()).toBe("library");
    expect(document.querySelector("header")?.textContent).toContain(PAGE_LABEL.library);
  });

  it("实例页的标题是面包屑：点「实例库」回到实例库", async () => {
    await mount();
    act(() => nav.go({ page: "instance", id: "生存", tab: "mods" }));
    await flush();
    const header = document.querySelector("header");
    expect(header?.textContent).toContain(`${PAGE_LABEL.library}/生存/${INSTANCE_TAB_LABEL.mods}`);
    const crumb = [...(header?.querySelectorAll("button") ?? [])].find((b) => b.textContent === PAGE_LABEL.library);
    if (crumb === undefined) throw new Error("面包屑里没有实例库");
    act(() => crumb.click());
    await flush();
    expect(nav.route).toEqual({ page: "library" });
  });

  it("页面渲染出错只换掉内容区：侧栏照常可用，「重新加载」让页面从头挂载", async () => {
    broken.add("tasks");
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    await mount();
    act(() => nav.go({ page: "tasks" }));
    await flush();
    expect(pageShown()).toBeUndefined();
    expect(document.querySelector("[role='alert'] h2")?.textContent).toBe(PAGE_ERROR_COPY.title);
    expect(document.querySelector("[data-sidebar-item='home']")).not.toBeNull();
    const reload = [...document.querySelectorAll("button")].find((b) => b.textContent === PAGE_ERROR_COPY.reload);
    if (reload === undefined) throw new Error("错误页没有重新加载");
    broken.delete("tasks");
    act(() => reload.click());
    await flush();
    expect(pageShown()).toBe("tasks");
    error.mockRestore();
  });

  it("错误视图淡入；「复制错误信息」换成「已复制」时两条文案叠在同一格，按钮宽不变", async () => {
    broken.add("tasks");
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    await mount();
    act(() => nav.go({ page: "tasks" }));
    await flush();
    const alert = document.querySelector<HTMLElement>("[role='alert']");
    if (alert === null) throw new Error("没有错误视图");
    expect(alert.style.opacity).toBe("0");
    const copyButton = [...alert.querySelectorAll("button")].find((b) => b.textContent?.includes(PAGE_ERROR_COPY.copy));
    if (copyButton === undefined) throw new Error("错误页没有复制按钮");
    const labels: string[] = [PAGE_ERROR_COPY.copy, PAGE_ERROR_COPY.copied];
    const options = () =>
      [...copyButton.querySelectorAll<HTMLElement>("span")]
        .filter((el) => el.childElementCount === 0 && el.textContent !== null && labels.includes(el.textContent))
        .map((el) => [el.textContent, el.hasAttribute("data-current")]);
    expect(options()).toEqual([
      [PAGE_ERROR_COPY.copy, true],
      [PAGE_ERROR_COPY.copied, false],
    ]);
    act(() => copyButton.click());
    await flush();
    expect(writeText).toHaveBeenCalledTimes(1);
    expect(options()).toEqual([
      [PAGE_ERROR_COPY.copy, false],
      [PAGE_ERROR_COPY.copied, true],
    ]);
    error.mockRestore();
  });

  it("换页之后错误边界随页面重建：别的页面不受上一页错误影响", async () => {
    broken.add("discover");
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    await mount();
    act(() => nav.go({ page: "discover" }));
    await flush();
    expect(pageShown()).toBeUndefined();
    act(() => nav.go({ page: "settings" }));
    await flush();
    expect(pageShown()).toBe("settings");
    error.mockRestore();
  });

  it("Ctrl+数字的目标就是当前页：内容区平滑滚回顶部，不压历史", async () => {
    await mount();
    act(() => nav.go({ page: "library" }));
    await flush();
    const scroller = document.querySelector<HTMLElement>("[data-sk-focus-fallback]");
    if (scroller === null) throw new Error("没有内容区滚动容器");
    const scrollTo = vi.spyOn(scroller, "scrollTo");
    scroller.scrollTop = 480;
    keydown(window, "2", { ctrlKey: true, code: "Digit2" });
    expect(scrollTo).toHaveBeenCalledWith({ top: 0, behavior: "smooth" });
    expect(scroller.scrollTop).toBe(0);
    expect(nav.route).toEqual({ page: "library" });
    act(() => nav.back());
    expect(nav.route).toEqual({ page: "home" });
  });

  it("首次启动：整窗换成向导，没有侧栏", async () => {
    bootOverrides(ipc, { instances: [], firstRun: true });
    ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
    await mount({ onboarding: OnboardingStub });
    expect(document.querySelector("[data-flow='onboarding']")?.textContent).toBe("向导");
    expect(document.querySelector("[data-sidebar-item]")).toBeNull();
  });

  it("首次启动却没有向导模块：构建不完整，外壳抛错交给最外层整屏报错，不进主界面", async () => {
    bootOverrides(ipc, { instances: [], firstRun: true });
    ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    await mount();
    expect(crashed).toBeInstanceOf(Error);
    expect((crashed as Error).message).toBe(SHELL_DEFECT_COPY.missingOnboarding);
    expect(pageShown()).toBeUndefined();
    expect(document.querySelector("[data-crashed]")).not.toBeNull();
    error.mockRestore();
  });

  it("不是首次启动时没有向导模块也照常进主界面", async () => {
    await mount();
    expect(crashed).toBeUndefined();
    expect(pageShown()).toBe("home");
  });

  it("应用启动时的那一屏不播入场：侧栏与主列一挂上就不透明，窗口显示时就是成品", async () => {
    await mount();
    const slot = document.querySelector<HTMLElement>('[data-tauri-drag-region=""]');
    expect(slot?.style.opacity).toBe("1");
  });

  it("页面自己的入场不被外壳跳过：启动那一屏之后换到的每一页都从入场起点开始", async () => {
    await mount();
    const probe = () => {
      const el = document.querySelector<HTMLElement>("[data-entrance-probe]");
      if (el === null) throw new Error("页面里没有入场探针");
      return el;
    };
    // 启动那一屏：外壳两列不淡入，页面区块的入场照播。入场被跳过时探针一挂上就是 1
    expect(document.querySelector<HTMLElement>('[data-tauri-drag-region=""]')?.style.opacity).toBe("1");
    expect(Number(probe().style.opacity)).toBeLessThan(0.01);
    for (const page of ["library", "tasks", "home"] as const) {
      act(() => nav.go({ page }));
      await flush();
      expect(pageShown()).toBe(page);
      expect(Number(probe().style.opacity)).toBeLessThan(0.01);
    }
  });

  describe("左上角品牌", () => {
    const brandRow = () => {
      const row = document.querySelector<HTMLElement>('[data-tauri-drag-region=""] > [data-tauri-drag-region="deep"]');
      if (row === null) throw new Error("侧栏槽位里没有品牌行");
      return row;
    };

    it("侧栏槽位顶上是一行徽记加字标，整条是拖动区，胶囊排在它后面", async () => {
      await mount();
      const row = brandRow();
      expect(row.textContent).toBe(APP_NAME_EN);
      expect(row.querySelectorAll("canvas")).toHaveLength(1);
      expect(row.nextElementSibling?.tagName).toBe("NAV");
    });

    it("品牌行不是 header：标题栏仍是主界面唯一的页眉", async () => {
      await mount();
      expect(brandRow().closest("header")).toBeNull();
      expect(document.querySelectorAll("header")).toHaveLength(1);
    });

    it("窗口失焦时打上失焦标记，回到焦点摘掉", async () => {
      const focusHandlers: ((focused: boolean) => void)[] = [];
      port = {
        ...port,
        isFocused: async () => true,
        onFocusChanged: async (handler) => {
          focusHandlers.push(handler);
          return () => undefined;
        },
      };
      await mount();
      const row = brandRow();
      expect(row.hasAttribute("data-blurred")).toBe(false);
      act(() => focusHandlers.forEach((handler) => handler(false)));
      expect(row.getAttribute("data-blurred")).toBe("true");
      act(() => focusHandlers.forEach((handler) => handler(true)));
      expect(row.hasAttribute("data-blurred")).toBe(false);
    });

    it("向导里没有这一行：向导顶条自己带徽记，不重复", async () => {
      bootOverrides(ipc, { instances: [], firstRun: true });
      ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
      await mount({ onboarding: OnboardingStub });
      expect(document.querySelector('[data-tauri-drag-region=""]')).toBeNull();
      expect(document.querySelectorAll('[data-tauri-drag-region="deep"]')).toHaveLength(1);
    });
  });

  it("文件拖过窗口时整窗显示放置提示", async () => {
    let fire: ((event: WindowDropEvent) => void) | null = null;
    port = {
      ...port,
      onDrop: async (handler) => {
        fire = handler;
        return () => undefined;
      },
    };
    await mount();
    if (fire === null) throw new Error("外壳没有订阅文件拖放");
    const send: (event: WindowDropEvent) => void = fire;
    act(() => send({ type: "enter", content: { kind: "files", paths: ["D:\\pack.mrpack"] } }));
    expect(document.querySelector('[role="status"][data-hint="import"]')?.textContent).toBe(DROP_COPY.importHint);
  });

  it("启动提示：启动后读一次，逐条以 warning 通知显示；重渲染不再读", async () => {
    const run = vi.fn();
    const load = vi.fn(async (): Promise<StartupNotice[]> => [
      { title: "配置文件读不出来，已按默认设置启动", body: "原文件已改名", action: { label: "打开目录", run, errorTitle: "没能打开" } },
      { title: "第二条" },
    ]);
    await mount({}, load);
    expect(load).toHaveBeenCalledTimes(1);
    // 测试替身的账户没有皮肤，外壳另会报一条皮肤读取失败；这里只看启动提示
    expect(launcher.state.toasts.filter((t) => t.tone === "warning").map((t) => [t.title, t.body, t.action?.label])).toEqual([
      ["配置文件读不出来，已按默认设置启动", "原文件已改名", "打开目录"],
      ["第二条", undefined, undefined],
    ]);
    act(() => nav.go({ page: "library" }));
    await flush();
    expect(load).toHaveBeenCalledTimes(1);
  });

  it("启动提示读取失败：经外层统一错误处理报告", async () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    await mount({}, async () => Promise.reject(new Error("命令不存在")));
    expect(launcher.state.toasts.filter((t) => t.title === SHELL_ACTION_ERROR.startupNotices).map((t) => [t.tone, t.body])).toEqual([["error", "命令不存在"]]);
    expect(launcher.state.toasts.filter((t) => t.tone === "warning")).toEqual([]);
    error.mockRestore();
  });

  it("没有注入启动提示的读取函数：什么都不读", async () => {
    await mount();
    expect(launcher.state.toasts.filter((t) => t.tone === "warning" || t.title === SHELL_ACTION_ERROR.startupNotices)).toEqual([]);
  });

  it("没有新建实例模块时，打开请求立即收回", async () => {
    await mount();
    act(() => shell.openCreateInstance());
    await flush();
    expect(shell.createInstance.open).toBe(false);
    expect(warn).toHaveBeenCalledTimes(1);
  });

  it("外壳挂载了启动前门禁弹窗：收到挂起请求时弹出，点击安全设置经外壳打开外部网址，作答后结算", async () => {
    ipc.overrides.set("plugin:opener|open_url", () => undefined);
    await mount();
    let pending!: Promise<string>;
    act(() => {
      pending = askPackGate({
        instanceId: "生存",
        purpose: "launch",
        verdict: {
          kind: "blocked",
          cause: { kind: "revoked_project" },
          can_roll_back: true,
        },
      });
    });
    const dialog = document.querySelector<HTMLElement>('[role="dialog"]');
    expect(dialog).not.toBeNull();
    expect(dialog?.textContent).toContain(PACK_GATE_COPY.blocked.title);

    const linkBtn = dialog?.querySelector<HTMLButtonElement>("[data-gate-security-link]");
    if (linkBtn === null || linkBtn === undefined) throw new Error("门禁弹窗缺少安全设置按钮");
    act(() => linkBtn.click());
    await flush();
    expect(callsOf(ipc, "plugin:opener|open_url")).toEqual([{ url: MICROSOFT_ACCOUNT_SECURITY_URL }]);

    const detachBtn = dialog?.querySelector<HTMLButtonElement>('button[data-gate-choice="detach"]');
    if (detachBtn === null || detachBtn === undefined) throw new Error("门禁弹窗缺少转为普通实例按钮");
    act(() => detachBtn.click());
    await flush();
    expect(await pending).toBe("detach");
  });
});

describe("远程图片", () => {
  const ICON_URL = "https://cdn.modrinth.com/data/x/icon.webp";
  const BODY_URL = "https://i.example.org/shot.png";

  function Picture({ url, scope }: { url: string; scope: RemoteImageScope }) {
    return <i data-picture={useRemoteImage(url, true, 64, scope).status} />;
  }

  let reopen: () => void;
  function PicturePage() {
    const [visit, setVisit] = useState(0);
    reopen = () => setVisit((v) => v + 1);
    return (
      <div key={visit} data-page="home">
        <Picture url={ICON_URL} scope="thumb" />
        <Picture url={BODY_URL} scope="body" />
      </div>
    );
  }

  const shown = () => [...document.querySelectorAll<HTMLElement>("[data-picture]")].map((el) => el.dataset.picture);

  it("看过的图再看不重新登记；清理启动器缓存之后再看，图标与配图都重新登记、照常显示", async () => {
    vi.stubGlobal("fetch", async () => ({ ok: true, status: 200, blob: async () => new Blob() }));
    vi.stubGlobal("createImageBitmap", async () => ({ width: 16, height: 16, close: () => undefined }));
    ipc.overrides.set("thumb_register", () => "a".repeat(40));
    ipc.overrides.set("body_image_register", () => "b".repeat(40));
    ipc.overrides.set("clean_launcher_cache", () => ({ files: 2, bytes: 1024 }));
    registry = createPageRegistry({ ...pageTable(loads, broken), home: async () => ({ default: PicturePage }) });
    await registry.load("home");
    await mount();
    act(() => reopen());
    await flush();
    expect(shown()).toEqual(["ready", "ready"]);
    expect(callsOf(ipc, "thumb_register")).toEqual([{ url: ICON_URL }]);
    expect(callsOf(ipc, "body_image_register")).toEqual([{ url: BODY_URL }]);

    await act(async () => void (await cleanLauncherCache()));
    act(() => reopen());
    await flush();
    expect(shown()).toEqual(["ready", "ready"]);
    expect(callsOf(ipc, "thumb_register")).toEqual([{ url: ICON_URL }, { url: ICON_URL }]);
    expect(callsOf(ipc, "body_image_register")).toEqual([{ url: BODY_URL }, { url: BODY_URL }]);
  });

  it("看过的图被后端的缓存淘汰后再看，图标与配图都重新登记、照常显示", async () => {
    // 后端此刻存着的图：登记时放进去，不在里面的取图答 404
    const cached = new Set<string>();
    vi.stubGlobal("fetch", async (src: string) => (cached.has(src) ? { ok: true, status: 200, blob: async () => new Blob() } : { ok: false, status: 404 }));
    vi.stubGlobal("createImageBitmap", async () => ({ width: 16, height: 16, close: () => undefined }));
    ipc.overrides.set("thumb_register", () => (cached.add(thumbUrl(ICON_URL)), "a".repeat(40)));
    ipc.overrides.set("body_image_register", () => (cached.add(thumbUrl(BODY_URL)), "b".repeat(40)));
    registry = createPageRegistry({ ...pageTable(loads, broken), home: async () => ({ default: PicturePage }) });
    await registry.load("home");
    await mount();
    await flush();
    expect(shown()).toEqual(["ready", "ready"]);

    cached.clear();
    ipc.calls.length = 0;
    act(() => reopen());
    await flush();
    expect(shown()).toEqual(["ready", "ready"]);
    expect(callsOf(ipc, "thumb_register")).toEqual([{ url: ICON_URL }]);
    expect(callsOf(ipc, "body_image_register")).toEqual([{ url: BODY_URL }]);
  });
});

describe("外部链接", () => {
  const DOC_URL = "https://docs.example.org/guide";
  const OPEN_URL = "plugin:opener|open_url";

  function LinkPage() {
    return (
      <div data-page="home">
        <RichText blocks={parseMarkdown(`见[安装说明](${DOC_URL})`)} />
      </div>
    );
  }

  const clickLink = () =>
    act(() => {
      document.querySelector(`a[href="${DOC_URL}"]`)?.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
    });

  beforeEach(async () => {
    registry = createPageRegistry({ ...pageTable(loads, broken), home: async () => ({ default: LinkPage }) });
    await registry.load("home");
  });

  it("页面里富文本的链接经外壳交给打开外部网址的命令，地址原样、每次一条", async () => {
    ipc.overrides.set(OPEN_URL, () => undefined);
    await mount();
    clickLink();
    await flush();
    expect(callsOf(ipc, OPEN_URL)).toEqual([{ url: DOC_URL }]);
    expect(launcher.state.toasts.filter((t) => t.title === SHELL_ACTION_ERROR.openLink)).toEqual([]);
  });

  it("打开失败经外层统一错误处理弹通知，标题说清是链接没打开", async () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    ipc.overrides.set(OPEN_URL, () => {
      throw new Error("没有可用的浏览器");
    });
    await mount();
    clickLink();
    await flush();
    expect(callsOf(ipc, OPEN_URL)).toEqual([{ url: DOC_URL }]);
    expect(launcher.state.toasts.filter((t) => t.title === SHELL_ACTION_ERROR.openLink).map((t) => [t.tone, t.body])).toEqual([["error", "没有可用的浏览器"]]);
    error.mockRestore();
  });
});

describe("页面入场随到达方式", () => {
  function EntrancePage({ route }: { route: Route }) {
    if (broken.has(route.page)) throw new Error(`${route.page} 页渲染出错`);
    return (
      <Page>
        <Card>{route.page}</Card>
      </Page>
    );
  }

  beforeEach(async () => {
    const real = Object.fromEntries(PAGE_IDS.map((page) => [page, async () => ({ default: EntrancePage })]));
    registry = createPageRegistry(real as unknown as PageTable);
    await registry.load("home");
    await registry.load("library");
  });

  const root = () => {
    const el = document.querySelector<HTMLElement>("[data-width]");
    if (el === null) throw new Error("没有页面根");
    return el;
  };
  const staggered = () => document.querySelectorAll("[data-entrance]").length;

  it("启动那一屏是成品；go 进来的页面错开入场；后退、前进回到的页面只有根淡入", async () => {
    await mount();
    expect(root().style.opacity).toBe("1");
    expect(staggered()).toBe(0);

    act(() => nav.go({ page: "library" }));
    await flush();
    expect(root().textContent).toBe("library");
    expect(root().style.opacity).toBe("0");
    expect(staggered()).toBe(1);

    act(() => nav.back());
    await flush();
    expect(root().textContent).toBe("home");
    expect(root().style.opacity).toBe("0");
    expect(staggered()).toBe(0);

    act(() => nav.forward());
    await flush();
    expect(root().textContent).toBe("library");
    expect(staggered()).toBe(0);
  });

  it("页面槽在挂上时取定到达方式：主界面之后重渲染过（窗口失焦暂停花瓣），槽里再重挂的页面根拿到的仍是挂上时那一次", async () => {
    const handle: { remount: (() => void) | null } = { remount: null };
    function RemountingPage({ route }: { route: Route }) {
      const [generation, setGeneration] = useState(0);
      handle.remount = () => setGeneration((n) => n + 1);
      return (
        <Page key={generation}>
          <Card>{`${route.page}:${generation}`}</Card>
        </Page>
      );
    }
    registry = createPageRegistry({
      ...(Object.fromEntries(PAGE_IDS.map((page) => [page, async () => ({ default: EntrancePage })])) as unknown as PageTable),
      home: async () => ({ default: RemountingPage }),
    });
    await registry.load("home");
    const focusHandlers: ((focused: boolean) => void)[] = [];
    port = {
      ...port,
      isFocused: async () => true,
      onFocusChanged: async (handler) => {
        focusHandlers.push(handler);
        return () => undefined;
      },
    };
    await mount();
    expect(root().style.opacity).toBe("1");
    // 启动那一屏用掉之后主界面重渲染：槽也跟着重渲染，取值要是按渲染时读，这里就从 still 变成了 enter
    act(() => focusHandlers.forEach((handler) => handler(false)));
    await flush();
    const again = handle.remount;
    if (again === null) throw new Error("页面没有挂上");
    act(() => again());
    await flush();
    expect(root().textContent).toBe("home:1");
    expect(root().style.opacity).toBe("1");
    expect(staggered()).toBe(0);
  });

  it("启动那一屏只有一次：还没导航过，错误页点「重新加载」挂回来的页面照常入场，不一帧硬切", async () => {
    broken.add("home");
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    await mount();
    expect(nav.arrival).toBe("boot");
    expect(document.querySelector("[data-width]")).toBeNull();
    const reload = [...document.querySelectorAll("button")].find((b) => b.textContent === PAGE_ERROR_COPY.reload);
    if (reload === undefined) throw new Error("错误页没有重新加载");
    broken.delete("home");
    act(() => reload.click());
    await flush();
    expect(nav.arrival).toBe("boot");
    expect(root().textContent).toBe("home");
    expect(root().style.opacity).toBe("0");
    expect(staggered()).toBe(1);
    error.mockRestore();
  });
});

describe("按片订阅", () => {
  // 下载进度每个任务约 100 ms 一次、游戏日志每 100 ms 一批：外壳根与主框架若整份订阅状态，当前页面就跟着每秒重渲染十次
  it("20 次下载进度加 20 批游戏日志：页面一次都不重渲染", async () => {
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
    bootOverrides(ipc, { instances: [instanceDto("生存"), instanceDto("创造")] });
    await mount();
    expect(pageShown()).toBe("home");
    await act(async () => {
      await launcher.actions.repairInstance("生存");
      await launcher.actions.launch("创造");
      await settle();
    });
    const [task] = launcher.state.tasks;
    expect(task.status).toBe("running");
    expect(launcher.state.sessions).toMatchObject([{ instanceId: "创造", phase: "running" }]);
    const sessionId = launcher.state.sessions[0].taskId;
    const before = pageRenders.home;
    for (let i = 1; i <= 20; i++) {
      act(() => {
        emit(CORE_EVENT, { kind: "download", task_id: `${task.id}#1`, total: 20, finished: i, bytes: i * 1000, total_bytes: 20_000, speed: 1_000_000 });
      });
      act(() => {
        emit(GAME_LOG_EVENT, { session_id: sessionId, version_id: "创造", lines: [{ level: "info", source: "game", text: `第 ${i} 行` }] });
      });
    }
    expect(launcher.state.tasks[0].progress).toBe(1);
    expect(launcher.state.sessions[0].logs).toHaveLength(20);
    expect(pageRenders.home).toBe(before);
  });

  // 外壳根整份读 useShell：命令面板开合让它重渲染。主界面里的 motion 元素都读外壳根那一层的在场上下文，
  // 上下文每次换新对象的话，它们全跟着重渲染，带布局动画的还要再量一次布局
  it("外壳根因无关状态重渲染（命令面板开合）：主界面里只读在场上下文的组件一次都不重渲染", async () => {
    let presenceRenders = 0;
    /** 页面本身不重渲染时，它再渲染只可能是外壳根那一层的在场上下文换了值。 */
    function PresenceProbe() {
      useIsPresent();
      presenceRenders += 1;
      return null;
    }
    function ProbePage() {
      return (
        <div data-page="home">
          <PresenceProbe />
        </div>
      );
    }
    registry = createPageRegistry({ ...pageTable(loads, broken), home: async () => ({ default: ProbePage }) });
    await registry.load("home");
    await mount();
    expect(pageShown()).toBe("home");
    const before = presenceRenders;
    expect(before).toBeGreaterThan(0);

    const toggles = 3 + Math.floor(Math.random() * 5);
    for (let i = 0; i < toggles; i++) {
      // 面板开合换了外壳上下文的值，读它的外壳根这一次必然重渲染
      act(() => shell.openPalette());
      await flush();
      expect(shell.palette.open).toBe(true);
      act(() => shell.closePalette());
      await flush();
      expect(shell.palette.open).toBe(false);
    }
    expect(presenceRenders).toBe(before);
  });
});

describe("页面组件表", () => {
  it("加载前取不到组件，加载后同步可用", async () => {
    const reg = createPageRegistry(pageTable([], new Set()));
    expect(reg.resolved("accounts")).toBeNull();
    await reg.load("accounts");
    expect(reg.resolved("accounts")).not.toBeNull();
  });

  it("同一页面并发加载只请求一次模块", async () => {
    const seen: PageId[] = [];
    const reg = createPageRegistry(pageTable(seen, new Set()));
    await Promise.all([reg.load("tasks"), reg.load("tasks")]);
    expect(seen).toEqual(["tasks"]);
  });

  it("加载失败不缓存：下一次重新请求", async () => {
    let attempts = 0;
    const table = { ...pageTable([], new Set()) } as Record<PageId, () => Promise<unknown>>;
    const ok = table.home;
    table.home = async () => {
      attempts += 1;
      if (attempts === 1) throw new Error("模块加载失败");
      return ok();
    };
    const reg = createPageRegistry(table as unknown as PageTable);
    await expect(reg.load("home")).rejects.toThrow("模块加载失败");
    await reg.load("home");
    expect(attempts).toBe(2);
    expect(reg.resolved("home")).not.toBeNull();
  });

  it("模块没有默认导出组件时报错", async () => {
    const table = { ...pageTable([], new Set()), home: async () => ({ default: undefined }) } as unknown as PageTable;
    await expect(createPageRegistry(table).load("home")).rejects.toThrow("没有默认导出页面组件");
  });
});
