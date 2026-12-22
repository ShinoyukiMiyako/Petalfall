// @vitest-environment jsdom
// @module-tag heavy-page
// 实例设置标签的动效与布局稳定：加载占位、横幅出入、卡内切换与提示出没。
// jsdom 不做布局、不派发动画结束：这里断言挂载那一刻的入场起点（内联的 opacity / scale）、退场层的 inert，
// 以及占位槽的结构与样式规则；滑动本身由 lib/reflow 负责，有它自己的测试。
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { act, type ReactNode } from "react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { INSTANCE_NAME_ERROR, SLOW_LOADING_HINT } from "../../copy/flows";
import { SLOW_HINT_MS } from "../../domain/limits";
import type { ConfigDto } from "../../ipc/config";
import type { InstanceDto, InstanceSettingsDto, TemplateInfoDto, WorldDto } from "../../ipc/instances";
import type { JavaInstallationDto } from "../../ipc/java";
import { GAME_EXIT_EVENT } from "../../ipc/launch";
import type { MemoryAdviceDto } from "../../ipc/system";
import { REFLOW_PAUSED_ATTR } from "../../lib/reflow";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider, useNav, type NavApi } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../state/launcher";
import { routeKey } from "../../state/route";
import { sessionOf } from "../../state/selectors";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, callsOf, configDto, deferred, emit, instanceDto, memoryAdviceDto, resetRecorder, settle } from "../../test/launcher";
import { RemoteImageProvider } from "../../ui/remote-image";
import { MORE_MENU_LABEL } from "../../ui/MoreMenu";
import { HERO_COPY, LAUNCH_HOOKS_COPY, OVERVIEW_COPY, SETTINGS_COPY } from "./copy";
import InstancePage from "./index";
import { ISOLATION_SWITCH_COPY } from "./isolation-copy";
import { MANAGE_COPY } from "./manage-copy";
import { REVERT_COPY } from "./revert-copy";
import { SHARE_SETTINGS_COPY } from "./share-settings-copy";
import { UPGRADE_COPY } from "./upgrade-copy";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));
// 让位挂到了哪些容器上：jsdom 不做布局，让位本身在这里测不了，只核对它挂对了地方；挂载照常交给真实现。
// 顺带数调用次数：设置页与外观卡、JVM 卡每渲染一次都要调它，次数没变就是这几处都没重渲染
const reflowed = vi.hoisted(() => new Set<Element>());
const reflowHooks = vi.hoisted(() => ({ calls: 0 }));
vi.mock("../../lib/reflow", async (orig) => {
  const mod = await orig<typeof import("../../lib/reflow")>();
  const { useCallback } = await import("react");
  return {
    ...mod,
    useReflow: <T extends HTMLElement>(spring: Parameters<typeof mod.useReflow>[0] = "settle") => {
      reflowHooks.calls += 1;
      const real = mod.useReflow<T>(spring);
      return useCallback(
        (el: T | null) => {
          if (el !== null) reflowed.add(el);
          return real(el);
        },
        [real],
      );
    },
  };
});

const ID = "樱花生存";
const NO_TEMPLATE: TemplateInfoDto = { present: false, files: [], source_instance: null, saved_at: null, enabled: true };

let view: Rendered | undefined;
let nav: NavApi;
let launcher: LauncherApi;
let instances: InstanceDto[];
let settings: InstanceSettingsDto;

function Probe() {
  nav = useNav();
  launcher = useLauncher();
  return null;
}

function Routed() {
  const { route } = useNav();
  return route.page === "instance" ? <InstancePage key={routeKey(route)} route={route} /> : null;
}

function Providers({ children }: { children: ReactNode }) {
  return (
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <LauncherProvider>
        <ShellProvider>
          <RemoteImageProvider resolve={(url) => Promise.resolve(url)}>
            {children}
            <OverlayRoot />
          </RemoteImageProvider>
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>
  );
}

const flush = () =>
  act(async () => {
    await settle(20);
  });

async function openSettings() {
  view = render(
    <Providers>
      <Probe />
      <Routed />
    </Providers>,
  );
  await flush();
  act(() => nav.go({ page: "instance", id: ID, tab: "settings" }));
  await flush();
}

function textOf(node: Node): string {
  const t = node.textContent;
  if (t === null) throw new Error("节点没有文本内容");
  return t;
}

/** 标题为 title 的卡片。 */
function card(title: string): HTMLElement {
  const heading = [...document.querySelectorAll("h3")].find((h) => h.textContent === title);
  const found = heading?.closest<HTMLElement>('[class*="card"]');
  if (found === undefined || found === null) throw new Error(`找不到「${title}」卡`);
  return found;
}

/** 按标题找设置行。 */
function row(title: string, root: ParentNode = document): HTMLElement {
  const label = [...root.querySelectorAll<HTMLElement>('span[id$="-title"]')].find((s) => s.textContent === title);
  const found = label?.closest<HTMLElement>('[class*="row"]');
  if (found === undefined || found === null) throw new Error(`没有「${title}」这一行`);
  return found;
}

/** 设置行的说明位（SettingRow 用 aria-describedby 指向的那个元素）。 */
function description(rowEl: HTMLElement): HTMLElement {
  const el = rowEl.querySelector<HTMLElement>('span[id$="-desc"]');
  if (el === null) throw new Error("这一行没有说明");
  return el;
}

function button(name: string, root: ParentNode = document): HTMLButtonElement {
  const found = [...root.querySelectorAll<HTMLButtonElement>("button:not([inert] button)")].find((b) => b.textContent === name);
  if (found === undefined) throw new Error(`找不到按钮「${name}」`);
  return found;
}

function radio(name: string, root: ParentNode = document): HTMLButtonElement | null {
  return [...root.querySelectorAll<HTMLButtonElement>('[role="radio"]')].find((b) => textOf(b) === name) ?? null;
}

/** 包住 el 的出入场层（ui/Appear 的包裹层，入场起点写在它的内联样式上）。 */
function appearLayer(el: Element): HTMLElement {
  const layer = el.closest<HTMLElement>('[style*="opacity"]');
  if (layer === null) throw new Error("它不在出入场层里");
  return layer;
}

function typeInto(el: HTMLTextAreaElement, value: string) {
  const descriptor = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value");
  if (descriptor === undefined || descriptor.set === undefined) throw new Error("取不到 value 的 setter");
  const setter = descriptor.set;
  act(() => {
    setter.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

function java(path: string, major: number): JavaInstallationDto {
  return { path, version: { major, minor: 0, security: 5, patch: 0, build: 0, raw: `${major}.0.5` }, is_64bit: true, vendor: "Microsoft", source: "registry", missing_files: [] };
}

beforeAll(async () => {
  await import("../../ipc/mock");
});

beforeEach(() => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  reflowed.clear();
  stubMatchMedia(false);
  stubResizeObserver();
  stubCanvas();
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
  vi.spyOn(console, "info").mockImplementation(() => undefined);
  instances = [instanceDto(ID, { loaders: [{ kind: "fabric", version: "0.16.10" }] })];
  settings = {
    description: null,
    cover: "grass_block",
    cover_image: null,
    background: "follow",
    background_image: null,
    isolation: "follow_global",
    memory_mb: null,
    java: "auto",
    jvm_args: "",
    resolution: { width: 854, height: 480 },
    fullscreen: false,
    window_follows_global: null,
  };
  bootOverrides(ipc, { instances, config: configDto({ memory: { max_mb: 4096, min_mb: null, auto: false } }) });
  ipc.overrides.set("list_instances", () => instances);
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("get_instance_settings", () => settings);
  ipc.overrides.set("set_instance_settings", (args) => {
    settings = args.settings as InstanceSettingsDto;
    return settings;
  });
  ipc.overrides.set("list_mods", () => []);
  ipc.overrides.set("check_updates", () => ({ checked: [], candidates: [] }));
  ipc.overrides.set("list_instance_content", () => ({ resource_packs: [], shader_packs: [], worlds: [] }));
  ipc.overrides.set("detect_java", () => [java("C:/Java/jdk-21/bin/java.exe", 21), java("C:/Java/jdk-17/bin/java.exe", 17)]);
  ipc.overrides.set("memory_advice", () => memoryAdviceDto({ version_id: ID }));
  ipc.overrides.set("last_crash", () => null);
  ipc.overrides.set("last_launch_log", () => null);
  ipc.overrides.set("list_history", () => []);
  ipc.overrides.set("rollback_checks", () => []);
  ipc.overrides.set("template_info", () => NO_TEMPLATE);
  ipc.overrides.set("get_upgrade_record", () => null);
  ipc.overrides.set("game_settings_backup", () => null);
  ipc.overrides.set("launch_game", () => ({ pid: 42 }));
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("实例设置：横幅", () => {
  it("停在设置页时启动游戏：横幅由常驻槽位淡入落位，不同帧硬插；游戏退出后原地淡出、不可交互", async () => {
    await openSettings();
    expect(textOf(document.body)).not.toContain(SETTINGS_COPY.runningNote);
    await act(async () => {
      await launcher.actions.launch(ID);
      await settle(20);
    });
    const note = [...document.querySelectorAll<HTMLElement>("div")].find((el) => el.textContent === SETTINGS_COPY.runningNote && el.children.length === 0);
    if (note === undefined) throw new Error("没有运行横幅");
    const layer = appearLayer(note);
    expect(layer.style.opacity).toBe("0");
    expect(layer.hasAttribute("inert")).toBe(false);
    const session = sessionOf(launcher.state, ID);
    if (session === null) throw new Error("启动后应有会话");
    act(() => emit(GAME_EXIT_EVENT, { session_id: session.taskId, version_id: ID, exit_code: 0, crashed: false, killed: false, duration_ms: 60_000 }));
    await flush();
    expect(layer.hasAttribute("inert")).toBe(true);
  });
});

describe("实例设置：内存卡", () => {
  it("分段等数据到了才挂上：单独设置过内存的实例，分段一出现就落在「单独设置」，不先停在「跟随全局」", async () => {
    settings = { ...settings, memory_mb: 6144 };
    const advice = deferred<MemoryAdviceDto>();
    ipc.overrides.set("memory_advice", () => advice.promise);
    await openSettings();
    expect(radio(SETTINGS_COPY.follow, card(SETTINGS_COPY.memoryTitle))).toBeNull();
    expect(radio(SETTINGS_COPY.custom, card(SETTINGS_COPY.memoryTitle))).toBeNull();
    await act(async () => {
      advice.resolve(memoryAdviceDto({ version_id: ID }));
      await settle(20);
    });
    expect(radio(SETTINGS_COPY.custom, card(SETTINGS_COPY.memoryTitle))?.getAttribute("aria-checked")).toBe("true");
    expect(radio(SETTINGS_COPY.follow, card(SETTINGS_COPY.memoryTitle))?.getAttribute("aria-checked")).toBe("false");
  });

  it("切换模式：挂载时的正文不淡入；切过去的新正文只淡入（不位移）", async () => {
    await openSettings();
    const memory = card(SETTINGS_COPY.memoryTitle);
    const follow = memory.querySelector<HTMLElement>('[data-memory-mode="follow"]');
    expect(follow?.style.opacity).not.toBe("0");
    const custom = radio(SETTINGS_COPY.custom, memory);
    if (custom === null) throw new Error("没有「单独设置」");
    act(() => custom.click());
    await flush();
    const next = memory.querySelector<HTMLElement>('[data-memory-mode="custom"]');
    expect(next?.style.opacity).toBe("0");
    expect(next?.style.transform ?? "").toBe("");
  });

  /** 内存卡上在场的警示（退场中的不算）。 */
  const memoryWarnings = () =>
    [...card(SETTINGS_COPY.memoryTitle).querySelectorAll<HTMLElement>('[data-tone="warn"][class*="callout"]')].filter((el) => el.closest("[inert]") === null).map(textOf);

  function bootGlobalArgs(args: string[]) {
    bootOverrides(ipc, { instances, config: configDto({ global_jvm_args: args }) });
    ipc.overrides.set("list_instances", () => instances);
  }

  it("全局参数里写了 -Xmx：写明内存设置不生效，单独设置时附去全局设置的按钮", async () => {
    bootGlobalArgs(["-Xmx8G", "-XX:+UseG1GC"]);
    settings = { ...settings, memory_mb: 6144 };
    await openSettings();
    expect(memoryWarnings()).toEqual([`「设置 · 游戏」的全局 JVM 参数中含有 -Xmx，此处的内存设置不生效${SETTINGS_COPY.globalSettings}`]);
    act(() => button(SETTINGS_COPY.globalSettings, card(SETTINGS_COPY.memoryTitle)).click());
    expect(nav.route).toMatchObject({ page: "settings", section: "game" });
  });

  it("实例自己的参数里也写了 -Xmx：以实例为准，不再提全局参数", async () => {
    bootGlobalArgs(["-Xmx8G"]);
    await openSettings();
    expect(memoryWarnings()).toEqual([SETTINGS_COPY.globalHeapOverride]);
    const jvm = card(SETTINGS_COPY.jvmTitle);
    const area = jvm.querySelector("textarea");
    if (area === null) throw new Error("没有 JVM 参数框");
    typeInto(area, "-Xmx4G");
    act(() => button(SETTINGS_COPY.saveArgs, jvm).click());
    await flush();
    expect(settings.jvm_args).toBe("-Xmx4G");
    expect(memoryWarnings()).toEqual([]);
  });

  it("全局参数里只有 -Xms：内存设置照常生效，不提示", async () => {
    bootGlobalArgs(["-Xms1G"]);
    await openSettings();
    expect(memoryWarnings()).toEqual([]);
  });
});

describe("实例设置：Java 卡", () => {
  it("读取中卡头先占住副标题一行，版本要求读到后原位填上", async () => {
    const detecting = deferred<JavaInstallationDto[]>();
    ipc.overrides.set("detect_java", () => detecting.promise);
    await openSettings();
    const header = card(SETTINGS_COPY.javaTitle).querySelector("h3")?.parentElement;
    expect(header?.querySelector("[data-reserve]")).not.toBeNull();
    await act(async () => {
      detecting.resolve([java("C:/Java/jdk-21/bin/java.exe", 21)]);
      await settle(20);
    });
    expect(header?.querySelector("[data-reserve]")).toBeNull();
    expect(textOf(header as HTMLElement)).toContain("Java 21");
  });

  it("结论变了：旧说明原地淡出、不可交互，新说明淡入落位", async () => {
    settings = { ...settings, java: "C:/Java/jdk-17/bin/java.exe" };
    await openSettings();
    const javaCard = card(SETTINGS_COPY.javaTitle);
    const before = SETTINGS_COPY.fitLower(21);
    expect(textOf(javaCard)).toContain(before);
    act(() => button(SETTINGS_COPY.useAuto, javaCard).click());
    await flush();
    const leaving = [...javaCard.querySelectorAll<HTMLElement>("[inert]")];
    expect(leaving).toHaveLength(1);
    expect(textOf(leaving[0])).toContain(before);
    const fresh = [...javaCard.querySelectorAll<HTMLElement>("strong")].find((s) => s.textContent === SETTINGS_COPY.fitMatch(21));
    if (fresh === undefined) throw new Error("没有新结论");
    expect(appearLayer(fresh).style.opacity).toBe("0");
    expect(appearLayer(fresh).hasAttribute("inert")).toBe(false);
  });

  it("固定的 Java 低于要求：说明块里的「改用自动」是幽灵小号", async () => {
    settings = { ...settings, java: "C:/Java/jdk-17/bin/java.exe" };
    await openSettings();
    const useAuto = button(SETTINGS_COPY.useAuto, card(SETTINGS_COPY.javaTitle));
    expect([useAuto.dataset.variant, useAuto.dataset.size]).toEqual(["ghost", "sm"]);
  });

  it("跟随的默认 Java 低于要求：说明块里的「更改默认 Java」是幽灵小号", async () => {
    bootOverrides(ipc, { instances, config: configDto({ default_java: "C:/Java/jdk-17/bin/java.exe", memory: { max_mb: 4096, min_mb: null, auto: false } }) });
    ipc.overrides.set("list_instances", () => instances);
    await openSettings();
    const fix = button(SETTINGS_COPY.openJavaSettings, card(SETTINGS_COPY.javaTitle));
    expect([fix.dataset.variant, fix.dataset.size]).toEqual(["ghost", "sm"]);
  });
});

describe("实例设置：JVM 参数卡", () => {
  const area = () => {
    const el = document.querySelector<HTMLTextAreaElement>('textarea[aria-label="JVM 参数"]');
    if (el === null) throw new Error("没有 JVM 参数框");
    return el;
  };

  it("改出未保存的内容：卡头标签从 0.6 弹出；输入覆盖堆的参数时警示淡入落位，删掉后原地淡出", async () => {
    await openSettings();
    const jvm = card(SETTINGS_COPY.jvmTitle);
    typeInto(area(), "-Xmx8G");
    const tag = [...jvm.querySelectorAll<HTMLElement>("span")].find((s) => s.textContent === SETTINGS_COPY.unsaved && s.children.length === 0);
    if (tag === undefined) throw new Error("没有未保存标签");
    const pop = appearLayer(tag);
    expect(pop.style.opacity).toBe("0");
    expect(pop.style.transform).toContain("scale(0.6)");

    const warn = [...jvm.querySelectorAll<HTMLElement>("div")].find((d) => d.textContent === SETTINGS_COPY.heapOverride && d.children.length === 0);
    if (warn === undefined) throw new Error("没有堆参数警示");
    const layer = appearLayer(warn);
    expect(layer.style.opacity).toBe("0");
    // 警示与操作行同在一段让位容器里：警示出没时只推动操作行，不连文本框一起
    expect(layer.parentElement?.contains(button(SETTINGS_COPY.saveArgs, jvm))).toBe(true);
    expect(layer.parentElement?.contains(area())).toBe(false);

    typeInto(area(), "-XX:+UseG1GC");
    expect(layer.hasAttribute("inert")).toBe(true);
  });

  it("按住参数框（拖尺寸手柄）期间网格的让位暂停，下面的卡片跟着指针走；在哪儿松手都恢复", async () => {
    await openSettings();
    const grid = document.querySelector<HTMLElement>('[class*="settingsGrid"]');
    if (grid === null) throw new Error("没有设置网格");
    // 参数框所在的左列推动同列下面的命令卡，网格推动通栏的管理卡，两处都要停
    const column = card(SETTINGS_COPY.jvmTitle).parentElement;
    if (column === null) throw new Error("JVM 卡没有列容器");
    const paused = () => [grid.hasAttribute(REFLOW_PAUSED_ATTR), column.hasAttribute(REFLOW_PAUSED_ATTR)];
    expect(paused()).toEqual([false, false]);
    act(() => {
      area().dispatchEvent(new Event("pointerdown", { bubbles: true }));
    });
    expect(paused()).toEqual([true, true]);
    act(() => {
      window.dispatchEvent(new Event("pointerup"));
    });
    expect(paused()).toEqual([false, false]);
  });

  const grid = () => {
    const el = document.querySelector<HTMLElement>('[class*="settingsGrid"]');
    if (el === null) throw new Error("没有设置网格");
    return el;
  };
  const press = () =>
    act(() => {
      area().dispatchEvent(new Event("pointerdown", { bubbles: true }));
    });
  const fire = (type: string) =>
    act(() => {
      window.dispatchEvent(new Event(type));
    });
  /** 从现在起挂到窗口上、还没摘掉的松手类监听（pointerup、pointercancel、blur）各几份。监听照常挂上，这里只记账。 */
  const trackReleaseListeners = () => {
    const added = vi.spyOn(window, "addEventListener");
    const removed = vi.spyOn(window, "removeEventListener");
    return () => {
      const live = { pointerup: new Set<unknown>(), pointercancel: new Set<unknown>(), blur: new Set<unknown>() };
      const watched = (type: string): type is keyof typeof live => Object.hasOwn(live, type);
      // 每次按下挂的都是新函数：先全记上、再按摘掉的划去，与先后无关
      for (const [type, listener] of added.mock.calls) if (watched(type)) live[type].add(listener);
      for (const [type, listener] of removed.mock.calls) if (watched(type)) live[type].delete(listener);
      return { pointerup: live.pointerup.size, pointercancel: live.pointercancel.size, blur: live.blur.size };
    };
  };

  it("按下、松手只在网格节点上开关暂停属性：设置页、外观卡与 JVM 卡都不重渲染", async () => {
    await openSettings();
    const before = reflowHooks.calls;
    press();
    expect(grid().hasAttribute(REFLOW_PAUSED_ATTR)).toBe(true);
    fire("pointerup");
    expect(grid().hasAttribute(REFLOW_PAUSED_ATTR)).toBe(false);
    expect(reflowHooks.calls).toBe(before);
  });

  it("按着时窗口失焦（抬起事件会丢）也算松手；pointercancel 同样恢复", async () => {
    await openSettings();
    press();
    fire("blur");
    expect(grid().hasAttribute(REFLOW_PAUSED_ATTR)).toBe(false);
    press();
    expect(grid().hasAttribute(REFLOW_PAUSED_ATTR)).toBe(true);
    fire("pointercancel");
    expect(grid().hasAttribute(REFLOW_PAUSED_ATTR)).toBe(false);
  });

  it("连按两次只挂一份松手监听，松手后全部摘掉；按着时离开设置页也不留监听", async () => {
    await openSettings();
    const live = trackReleaseListeners();
    press();
    press();
    expect(live()).toEqual({ pointerup: 1, pointercancel: 1, blur: 1 });
    fire("pointerup");
    expect(grid().hasAttribute(REFLOW_PAUSED_ATTR)).toBe(false);
    expect(live()).toEqual({ pointerup: 0, pointercancel: 0, blur: 0 });
    press();
    expect(live()).toEqual({ pointerup: 1, pointercancel: 1, blur: 1 });
    view?.unmount();
    view = undefined;
    expect(live()).toEqual({ pointerup: 0, pointercancel: 0, blur: 0 });
  });
});

describe("实例设置：卡片排布", () => {
  const gridChildren = () => {
    const grid = document.querySelector<HTMLElement>('[class*="settingsGrid"]');
    if (grid === null) throw new Error("没有设置网格");
    return [...grid.children];
  };
  /** 网格的每个直接子项里依次有哪几张卡；报错的那张没有卡头，是空的。 */
  const blocks = () => gridChildren().map((block) => [...block.querySelectorAll("h3")].map(textOf));

  it("外观与实例管理通栏，中间两列各自往下排：左列内存、JVM 参数、启动命令，右列 Java、版本隔离与窗口、环境变量", async () => {
    await openSettings();
    expect(blocks()).toEqual([
      [SETTINGS_COPY.appearanceTitle],
      [SETTINGS_COPY.memoryTitle, SETTINGS_COPY.jvmTitle, LAUNCH_HOOKS_COPY.commandsTitle],
      [SETTINGS_COPY.javaTitle, SETTINGS_COPY.windowTitle, LAUNCH_HOOKS_COPY.envTitle],
      [SETTINGS_COPY.manageTitle],
    ]);
  });

  it("命令与环境变量读不出来：两列里都不画这两张卡，通栏报一次；重试读到后各回各列", async () => {
    ipc.overrides.set("get_launch_hooks", () => Promise.reject({ kind: "io", detail: "磁盘读取失败" }));
    await openSettings();
    expect(blocks()).toEqual([
      [SETTINGS_COPY.appearanceTitle],
      [SETTINGS_COPY.memoryTitle, SETTINGS_COPY.jvmTitle],
      [SETTINGS_COPY.javaTitle, SETTINGS_COPY.windowTitle],
      [],
      [SETTINGS_COPY.manageTitle],
    ]);
    expect(textOf(gridChildren()[3])).toContain(LAUNCH_HOOKS_COPY.loadError);
    ipc.overrides.set("get_launch_hooks", () => ({ pre_launch: null, wait_pre_launch: true, post_exit: null, env: [] }));
    act(() => button(OVERVIEW_COPY.retry).click());
    await flush();
    expect(blocks().slice(1, 4)).toEqual([
      [SETTINGS_COPY.memoryTitle, SETTINGS_COPY.jvmTitle, LAUNCH_HOOKS_COPY.commandsTitle],
      [SETTINGS_COPY.javaTitle, SETTINGS_COPY.windowTitle, LAUNCH_HOOKS_COPY.envTitle],
      [SETTINGS_COPY.manageTitle],
    ]);
  });
});

describe("实例设置：让位挂在哪里", () => {
  it("横幅与网格所在的竖排、卡片网格、左右两列、JVM 卡的警示与操作行一段都挂了让位；参数框不在让位的段里", async () => {
    await openSettings();
    const grid = document.querySelector<HTMLElement>('[class*="settingsGrid"]');
    if (grid === null) throw new Error("没有设置网格");
    expect(reflowed.has(grid)).toBe(true);
    const columns = [SETTINGS_COPY.jvmTitle, SETTINGS_COPY.windowTitle].map((title) => card(title).parentElement);
    expect(columns.map((column) => column !== null && column !== grid && reflowed.has(column))).toEqual([true, true]);
    const stack = grid.parentElement;
    if (stack === null) throw new Error("网格没有外层");
    expect(stack.className).toMatch(/stack/);
    expect(reflowed.has(stack)).toBe(true);
    const jvm = card(SETTINGS_COPY.jvmTitle);
    const tail = button(SETTINGS_COPY.saveArgs, jvm).closest('[class*="actionsRow"]')?.parentElement;
    if (tail === null || tail === undefined) throw new Error("没有操作行所在的那一段");
    expect(reflowed.has(tail)).toBe(true);
    const textarea = jvm.querySelector("textarea");
    if (textarea === null) throw new Error("没有 JVM 参数框");
    expect(tail.contains(textarea)).toBe(false);
  });
});

describe("实例设置：比平时慢一些", () => {
  it("加载超过 10 s：外观卡与 JVM 卡的慢提示在骨架层外面（读屏读得到）、淡入落位；读到之后撤下", async () => {
    const advice = deferred<MemoryAdviceDto>();
    ipc.overrides.set("memory_advice", () => advice.promise);
    await openSettings();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(SLOW_HINT_MS);
    });
    const hints = () => [...document.querySelectorAll<HTMLElement>("p")].filter((p) => p.textContent === SLOW_LOADING_HINT);
    const shown = hints();
    expect(shown.map((hint) => [card(SETTINGS_COPY.appearanceTitle).contains(hint), card(SETTINGS_COPY.jvmTitle).contains(hint)])).toEqual([
      [true, false],
      [false, true],
    ]);
    for (const hint of shown) {
      expect(hint.closest('[aria-hidden="true"]')).toBeNull();
      expect(appearLayer(hint).style.opacity).toBe("0");
    }
    await act(async () => {
      advice.resolve(memoryAdviceDto({ version_id: ID }));
      await settle(20);
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(shown.every((hint) => hint.closest("[inert]") !== null)).toBe(true);
  });
});

describe("实例设置：实例管理卡", () => {
  function typeInput(title: string, value: string) {
    const input = row(title).querySelector("input");
    if (input === null) throw new Error(`没有「${title}」输入框`);
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    if (setter === undefined) throw new Error("取不到 value 的 setter");
    act(() => {
      setter.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
  }

  it("介绍预填，保存去掉两端空白并刷新实例库，清空写入 null", async () => {
    settings.description = "Survival";
    await openSettings();
    const line = row(MANAGE_COPY.description);
    expect(row(SETTINGS_COPY.nameTitle).nextElementSibling).toBe(line);
    const save = button(MANAGE_COPY.save, line);
    expect(line.querySelector("input")?.value).toBe("Survival");
    expect(save.disabled).toBe(true);
    typeInput(MANAGE_COPY.description, " Survival ");
    expect(save.disabled).toBe(true);
    const reads = callsOf(ipc, "list_instances").length;
    const original = settings;
    typeInput(MANAGE_COPY.description, "  Creative  ");
    act(() => save.click());
    await flush();
    expect(callsOf(ipc, "set_instance_settings")).toEqual([{ id: ID, settings: { ...original, description: "Creative" } }]);
    expect(callsOf(ipc, "list_instances")).toHaveLength(reads + 1);
    expect(line.querySelector("input")?.value).toBe("Creative");
    expect(save.disabled).toBe(true);
    typeInput(MANAGE_COPY.description, "   ");
    act(() => save.click());
    await flush();
    expect(settings.description).toBeNull();
    expect(line.querySelector("input")?.value).toBe("");
    expect(save.disabled).toBe(true);
  });

  it.each([
    [MANAGE_COPY.share, SHARE_SETTINGS_COPY.title],
    [MANAGE_COPY.upgrade, UPGRADE_COPY.title],
    [MANAGE_COPY.restore, SHARE_SETTINGS_COPY.restoreTitle(ID)],
    [MANAGE_COPY.revert, REVERT_COPY.title(ID)],
  ])("从管理卡打开「%s」对应的弹窗，头图和管理卡共用查询", async (label, title) => {
    ipc.overrides.set("game_settings_plan", () => ({ parts: ["keys"], servers_unreadable: false, targets: [] }));
    ipc.overrides.set("game_settings_backup", () => ({ source: "Creative", applied_at: Date.now() }));
    ipc.overrides.set("get_upgrade_record", () => ({
      started_at: Date.now(),
      from: { mc_version: "1.20.1", loader: null, loader_version: null, optifine: null },
      to: { mc_version: "1.21.1", loader: "fabric", loader_version: "0.16.10", optifine: null },
      stage: "done",
      migrated: 0,
      disabled: 0,
      world_backups: [],
    }));
    await openSettings();
    expect(callsOf(ipc, "get_upgrade_record")).toHaveLength(1);
    expect(callsOf(ipc, "game_settings_backup")).toHaveLength(1);
    act(() => button(label, card(SETTINGS_COPY.manageTitle)).click());
    await flush();
    expect(document.querySelector('[role="dialog"] h2')?.textContent).toBe(title);
  });

  it("无记录时隐藏两项恢复操作，补全期间禁止编辑、同步和升级", async () => {
    instances = [instanceDto(ID, { activity: "repairing" })];
    await openSettings();
    const controls = [...card(SETTINGS_COPY.manageTitle).querySelectorAll("button:not([inert] button)")].map(textOf);
    expect(controls).not.toContain(MANAGE_COPY.restore);
    expect(controls).not.toContain(MANAGE_COPY.revert);
    expect(row(MANAGE_COPY.description).querySelector("input")?.disabled).toBe(true);
    for (const label of [MANAGE_COPY.share, MANAGE_COPY.upgrade]) {
      const entry = button(label);
      expect(entry.getAttribute("aria-disabled")).toBe("true");
      act(() => entry.click());
    }
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  });

  it("同步与升级两行在紧凑档不把按钮折到标题下面撑满；恢复与主按钮同在可换行的一组里", async () => {
    await openSettings();
    for (const [title, main, history] of [
      [MANAGE_COPY.shareTitle, MANAGE_COPY.share, MANAGE_COPY.restore],
      [MANAGE_COPY.upgradeTitle, MANAGE_COPY.upgrade, MANAGE_COPY.revert],
    ]) {
      const line = row(title);
      expect(line.hasAttribute("data-stack")).toBe(false);
      const actions = button(main, line).closest('[class*="historyActions"]');
      if (actions === null) throw new Error(`「${title}」的按钮不在可换行的一组里`);
      expect([...actions.querySelectorAll("button")].map(textOf)).toEqual([history, main]);
    }
  });

  it("头图菜单将文件操作、迁移导出、快捷方式和维护操作分隔开", async () => {
    await openSettings();
    const more = document.querySelector<HTMLButtonElement>(`button[aria-label="${MORE_MENU_LABEL}"]`);
    if (more === null) throw new Error("未找到头图菜单按钮");
    act(() => more.click());
    const entries = [...document.querySelectorAll('[role="menu"] [role="menuitem"], [role="menu"] [role="separator"]')];
    const groups = entries.map((entry) => entry.getAttribute("role") === "separator" ? null : textOf(entry));
    expect(groups[groups.indexOf(HERO_COPY.openFolder) + 1]).toBeNull();
    expect(groups[groups.indexOf(HERO_COPY.exportModpack) - 1]).toBeNull();
    expect(groups[groups.indexOf(HERO_COPY.repair) - 1]).toBeNull();
    expect(groups.slice(-2)).toEqual([null, HERO_COPY.delete]);
  });

  it("名称校验错误换进说明槽：原来的说明留作占位，这一行不变高；错误用危险色，改对后说明换回来", async () => {
    await openSettings();
    const slot = description(row(SETTINGS_COPY.nameTitle)).firstElementChild as HTMLElement;
    expect(textOf(slot)).toBe(SETTINGS_COPY.nameNote);
    expect(slot.hasAttribute("data-tone")).toBe(false);
    typeInput(SETTINGS_COPY.nameTitle, "");
    expect(textOf(slot)).toBe(INSTANCE_NAME_ERROR.empty);
    expect(slot.dataset.reserveA).toBe(SETTINGS_COPY.nameNote);
    expect(slot.dataset.tone).toBe("danger");
    typeInput(SETTINGS_COPY.nameTitle, ID);
    expect(textOf(slot)).toBe(SETTINGS_COPY.nameNote);
    expect(slot.hasAttribute("data-tone")).toBe(false);
  });

  it("游戏运行中危险区追加一句：换的是同一个说明槽，没运行时就按追加之后的那条占位", async () => {
    instances = [instanceDto(ID, { loaders: [{ kind: "fabric", version: "0.16.10" }], isolated: true, world_count: 3 })];
    await openSettings();
    const zone = document.querySelector<HTMLElement>('[class*="dangerZone"]');
    const slot = zone?.querySelector<HTMLElement>("[data-reserve-a]");
    if (slot === null || slot === undefined) throw new Error("危险区没有说明槽");
    const base = SETTINGS_COPY.deleteWorlds(3);
    expect(textOf(slot)).toBe(base);
    expect(slot.dataset.reserveA).toBe(`${base}${SETTINGS_COPY.deleteRunning}`);
    await act(async () => {
      await launcher.actions.launch(ID);
      await settle(20);
    });
    expect(textOf(slot)).toBe(`${base}${SETTINGS_COPY.deleteRunning}`);
    expect(slot.dataset.reserveA).toBe(base);
  });
});

describe("实例设置：切换版本隔离", () => {
  const world = (dir: string, level_status: WorldDto["level_status"] = "ok"): WorldDto => ({ dir_name: dir, level_status, level_error: null, name: dir, mode: "survival", last_played: null, game_version: null, size_bytes: 1024, modified_at: null });
  const FROM = "D:/Games/.minecraft/saves";
  const TO = `D:/Games/.minecraft/versions/${ID}/saves`;

  beforeEach(() => {
    instances = [instanceDto(ID, { loaders: [{ kind: "fabric", version: "0.16.10" }], world_count: 3, isolated: false })];
    ipc.overrides.set("preview_isolation_switch", () => ({ from_saves: FROM, to_saves: TO, worlds: [world("w1"), world("w2"), world("坏档", "missing")], settings_files: ["options.txt", "servers.dat"] }));
  });

  function dialog(): HTMLElement {
    const found = document.querySelector<HTMLElement>('[role="dialog"]');
    if (found === null) throw new Error("没有弹窗");
    return found;
  }

  async function pickOn() {
    await openSettings();
    const on = radio(SETTINGS_COPY.isolationOn, row(SETTINGS_COPY.isolation, card(SETTINGS_COPY.windowTitle)));
    if (on === null) throw new Error("没有「开启」");
    act(() => on.click());
    await flush();
  }

  it("共用处有存档时开启隔离：先弹窗写出两处位置，存档全勾（没有 level.dat 的也列）；复制并切换入队，设置等任务去写，期间这一行不可改", async () => {
    ipc.overrides.set("switch_isolation", () => new Promise(() => undefined));
    await pickOn();
    expect(callsOf(ipc, "preview_isolation_switch")).toEqual([{ id: ID, isolation: "enabled" }]);
    const text = textOf(dialog());
    expect(text).toContain(FROM);
    expect(text).toContain(TO);
    expect(text).toContain("坏档");
    act(() => button(ISOLATION_SWITCH_COPY.copyAndSwitch, dialog()).click());
    await flush();
    expect(callsOf(ipc, "switch_isolation")).toMatchObject([{ id: ID, isolation: "enabled", worlds: ["w1", "w2", "坏档"], carrySettings: true }]);
    expect(callsOf(ipc, "set_instance_settings")).toEqual([]);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(textOf(document.body)).toContain(ISOLATION_SWITCH_COPY.switching);
    expect(radio(SETTINGS_COPY.isolationOff, row(SETTINGS_COPY.isolation, card(SETTINGS_COPY.windowTitle)))?.disabled).toBe(true);
  });

  it("直接切换：只写设置，不复制", async () => {
    await pickOn();
    act(() => button(ISOLATION_SWITCH_COPY.switchOnly, dialog()).click());
    await flush();
    expect(callsOf(ipc, "switch_isolation")).toEqual([]);
    expect(callsOf(ipc, "set_instance_settings")).toMatchObject([{ id: ID, settings: { isolation: "enabled" } }]);
  });

  it("共用处没有存档、只有键位与服务器列表时开启隔离：先读预览，弹窗只问带不带设置，复制并切换带上设置文件", async () => {
    instances = [instanceDto(ID, { loaders: [{ kind: "fabric", version: "0.16.10" }], world_count: 0, isolated: false })];
    ipc.overrides.set("preview_isolation_switch", () => ({ from_saves: FROM, to_saves: TO, worlds: [], settings_files: ["options.txt", "servers.dat"] }));
    ipc.overrides.set("switch_isolation", () => new Promise(() => undefined));
    await pickOn();
    expect(callsOf(ipc, "preview_isolation_switch")).toEqual([{ id: ID, isolation: "enabled" }]);
    expect(callsOf(ipc, "set_instance_settings")).toEqual([]);
    expect(textOf(dialog())).toContain(ISOLATION_SWITCH_COPY.carrySettings);
    act(() => button(ISOLATION_SWITCH_COPY.copyAndSwitch, dialog()).click());
    await flush();
    expect(callsOf(ipc, "switch_isolation")).toMatchObject([{ id: ID, isolation: "enabled", worlds: [], carrySettings: true }]);
  });

  it("共用处存档与游戏设置都没有时开启隔离：读过预览后直接写设置，不弹窗", async () => {
    instances = [instanceDto(ID, { loaders: [{ kind: "fabric", version: "0.16.10" }], world_count: 0, isolated: false })];
    ipc.overrides.set("preview_isolation_switch", () => ({ from_saves: FROM, to_saves: TO, worlds: [], settings_files: [] }));
    await pickOn();
    expect(callsOf(ipc, "preview_isolation_switch")).toEqual([{ id: ID, isolation: "enabled" }]);
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(callsOf(ipc, "set_instance_settings")).toMatchObject([{ id: ID, settings: { isolation: "enabled" } }]);
  });

  it("关掉隔离不弹窗，照常写设置", async () => {
    await openSettings();
    const off = radio(SETTINGS_COPY.isolationOff, row(SETTINGS_COPY.isolation, card(SETTINGS_COPY.windowTitle)));
    if (off === null) throw new Error("没有「关闭」");
    act(() => off.click());
    await flush();
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(callsOf(ipc, "preview_isolation_switch")).toEqual([]);
    expect(callsOf(ipc, "set_instance_settings")).toMatchObject([{ id: ID, settings: { isolation: "disabled" } }]);
  });
});

describe("实例设置：游戏窗口跟随全局或单独设置", () => {
  const windowCard = () => card(SETTINGS_COPY.windowTitle);
  const body = (mode: "follow" | "custom") => windowCard().querySelector<HTMLElement>(`[data-window-mode="${mode}"]`);
  const written = () => callsOf(ipc, "set_instance_settings").map((a) => a.settings as InstanceSettingsDto);
  const pick = async (name: string) => {
    const option = radio(name, row(SETTINGS_COPY.windowMode, windowCard()));
    if (option === null) throw new Error(`没有「${name}」`);
    act(() => option.click());
    await flush();
  };
  const withGlobal = (overrides: Partial<ConfigDto>) =>
    bootOverrides(ipc, { instances, config: configDto({ memory: { max_mb: 4096, min_mb: null, auto: false }, ...overrides }) });

  it("没改过窗口的旧实例算跟随，显示此刻生效的全局尺寸，不摆自己的尺寸与全屏开关", async () => {
    settings = { ...settings, resolution: { width: 1280, height: 720 } };
    withGlobal({ default_resolution: { width: 1920, height: 1080 } });
    await openSettings();
    const follow = body("follow");
    if (follow === null) throw new Error("应显示跟随全局");
    expect(follow.textContent).toContain("1920 × 1080");
    expect(follow.textContent).toContain(SETTINGS_COPY.windowFollowSize);
    expect(windowCard().querySelector('[role="switch"]')).toBeNull();
    expect(windowCard().querySelector("input")).toBeNull();
  });

  it("全局开着全屏：跟随时显示全屏；切到单独设置以全局值起步，关掉全屏后留在 1280×720 的单独设置", async () => {
    settings = { ...settings, resolution: { width: 1280, height: 720 } };
    withGlobal({ default_fullscreen: true });
    await openSettings();
    expect(body("follow")?.textContent).toContain(SETTINGS_COPY.windowFollowFullscreen);

    await pick(SETTINGS_COPY.windowCustom);
    expect(written().at(-1)).toMatchObject({ window_follows_global: false, resolution: { width: 1280, height: 720 }, fullscreen: true });

    const toggle = windowCard().querySelector<HTMLButtonElement>('[role="switch"]');
    if (toggle === null) throw new Error("没有全屏开关");
    act(() => toggle.click());
    await flush();
    expect(written().at(-1)).toMatchObject({ window_follows_global: false, resolution: { width: 1280, height: 720 }, fullscreen: false });
    expect(body("custom")).not.toBeNull();
  });

  it("旧实例设过别的尺寸算单独设置；改选 1280×720 记为单独设置，不变回跟随", async () => {
    await openSettings();
    expect(body("custom")).not.toBeNull();
    act(() => button("1280×720", windowCard()).click());
    await flush();
    expect(written()).toHaveLength(1);
    expect(written()[0]).toMatchObject({ window_follows_global: false, resolution: { width: 1280, height: 720 } });
    expect(body("custom")).not.toBeNull();
  });

  it("分辨率一行：说明只写范围，预设与输入框同在控件区；四个预设同一种按钮，只有当前尺寸那个按下", async () => {
    await openSettings();
    const resolution = row(SETTINGS_COPY.resolution, windowCard());
    expect(description(resolution).textContent).toBe(SETTINGS_COPY.resolutionNote);
    const presets = () => [...resolution.querySelectorAll<HTMLButtonElement>("button[aria-pressed]")];
    const pressed = () => presets().filter((b) => b.getAttribute("aria-pressed") === "true").map((b) => b.textContent);
    expect(presets().map((b) => [b.textContent, b.dataset.variant])).toEqual([
      ["854×480", "secondary"],
      ["1280×720", "secondary"],
      ["1600×900", "secondary"],
      ["1920×1080", "secondary"],
    ]);
    expect(pressed()).toEqual(["854×480"]);

    act(() => button("1600×900", resolution).click());
    await flush();
    expect(pressed()).toEqual(["1600×900"]);
    expect([...resolution.querySelectorAll("input")].map((i) => i.value)).toEqual(["1600", "900"]);
  });

  it("单独设置时「游戏窗口」与「窗口分辨率」之间有分隔线；跟随全局时下面是一块底色框，不画线", async () => {
    const css = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "instance.module.css"), "utf8").replace(/\r\n/g, "\n");
    expect(css).toContain(".windowOwn {\n  border-top: 1px solid var(--sk-line);\n}");
    await openSettings();
    const own = body("custom");
    if (own === null) throw new Error("应是单独设置");
    expect(own.matches('[class*="windowOwn"]')).toBe(true);
    expect(own.previousElementSibling).toBe(row(SETTINGS_COPY.windowMode, windowCard()));
    expect(own.firstElementChild).toBe(row(SETTINGS_COPY.resolution, windowCard()));

    await pick(SETTINGS_COPY.follow);
    expect(body("follow")?.matches('[class*="windowOwn"]')).toBe(false);
  });

  it("切回跟随全局：自己的尺寸与全屏回到默认", async () => {
    settings = { ...settings, fullscreen: true, window_follows_global: false };
    await openSettings();
    await pick(SETTINGS_COPY.follow);
    expect(written()).toHaveLength(1);
    expect(written()[0]).toMatchObject({ window_follows_global: true, resolution: { width: 1280, height: 720 }, fullscreen: false });
    expect(body("follow")?.textContent).toContain(SETTINGS_COPY.windowFollowUnspecified);
  });
});

describe("实例设置：会换的说明与按钮文案", () => {
  it("版本隔离的说明槽：文本只有当前这条，其余两条占位；换选项后新说明淡入", async () => {
    await openSettings();
    const isolation = row(SETTINGS_COPY.isolation, card(SETTINGS_COPY.windowTitle));
    const slot = description(isolation).firstElementChild as HTMLElement;
    const current = textOf(slot);
    expect(current).not.toBe("");
    expect([slot.dataset.reserveA, slot.dataset.reserveB]).toEqual([SETTINGS_COPY.isolationOnNote, SETTINGS_COPY.isolationOffNote]);
    const on = radio(SETTINGS_COPY.isolationOn, isolation);
    if (on === null) throw new Error("没有「开启」");
    act(() => on.click());
    await flush();
    expect(textOf(slot)).toBe(SETTINGS_COPY.isolationOnNote);
    expect(slot.firstElementChild?.hasAttribute("data-enter")).toBe(true);
    expect([slot.dataset.reserveA, slot.dataset.reserveB]).toEqual([SETTINGS_COPY.isolationOffNote, current]);
  });

  it("跟随全局的说明行写的档位名与设置页「隔离档位」下拉的选项同名", async () => {
    await openSettings();
    const slot = description(row(SETTINGS_COPY.isolation, card(SETTINGS_COPY.windowTitle))).firstElementChild as HTMLElement;
    expect(textOf(slot)).toBe("跟随全局：加载器与非正式版本。此实例与其他未隔离的实例共用存档与配置。");
  });

  it("补全与重装加载器：按钮文案槽另一条画在伪元素里占宽；任务进行中两行都换成「进行中」，说明槽按两条里长的占位", async () => {
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    await openSettings();
    const repair = button(SETTINGS_COPY.repair);
    expect(repair.querySelector<HTMLElement>("[data-reserve]")?.dataset.reserve).toBe(SETTINGS_COPY.repairing);
    const repairNote = description(row(SETTINGS_COPY.repairTitle)).firstElementChild as HTMLElement;
    expect(textOf(repairNote)).toBe(SETTINGS_COPY.repairNote);
    expect(repairNote.dataset.reserveA).toBe(SETTINGS_COPY.repairRunning);

    act(() => button(SETTINGS_COPY.reinstallLoader).click());
    await flush();
    const busy = [...document.querySelectorAll<HTMLButtonElement>("button")].filter((b) => b.textContent === SETTINGS_COPY.repairing);
    expect(busy.map((b) => b.querySelector<HTMLElement>("[data-reserve]")?.dataset.reserve)).toEqual([SETTINGS_COPY.repair, SETTINGS_COPY.reinstallLoader]);
  });

  it("游戏运行中补全说明换成要先结束游戏：换的是同一个说明槽，原来那条留作占位", async () => {
    await openSettings();
    await act(async () => {
      await launcher.actions.launch(ID);
      await settle(20);
    });
    const slot = description(row(SETTINGS_COPY.repairTitle)).firstElementChild as HTMLElement;
    expect(textOf(slot)).toBe(SETTINGS_COPY.repairRunning);
    expect(slot.dataset.reserveA).toBe(SETTINGS_COPY.repairNote);
  });
});

describe("实例设置：补全修不好的损坏实例", () => {
  const REASON = "缺少版本 JSON，且未记录原先安装的内容";

  it("补全一行的说明换成后端给的原因，原来两条留作占位；「补全」带同一句原因禁用，点了不发补全", async () => {
    instances = [instanceDto(ID, { status: "broken", broken_reason: { kind: "missing_json" }, unrepairable: { kind: "no_record", rename_to: null }, mc_version: null })];
    await openSettings();
    const repairRow = row(SETTINGS_COPY.repairTitle);
    const slot = description(repairRow).firstElementChild as HTMLElement;
    expect(textOf(slot)).toBe(REASON);
    expect([slot.dataset.reserveA, slot.dataset.reserveB]).toEqual([SETTINGS_COPY.repairNote, SETTINGS_COPY.repairRunning]);
    const repair = button(SETTINGS_COPY.repair, repairRow);
    expect(repair.disabled).toBe(false);
    expect(repair.getAttribute("aria-disabled")).toBe("true");
    act(() => {
      repair.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tipId = repair.getAttribute("aria-describedby");
    if (tipId === null) throw new Error("「补全」悬停后没有关联提示气泡");
    expect(document.getElementById(tipId)?.textContent).toBe(REASON);
    act(() => repair.click());
    await flush();
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
    expect(launcher.state.tasks).toEqual([]);
  });

  it("修得好的损坏实例照旧：说明写补全会做什么，「补全」能点并发出补全", async () => {
    instances = [instanceDto(ID, { status: "broken", broken_reason: { kind: "missing_json" }, mc_version: null })];
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    await openSettings();
    const repairRow = row(SETTINGS_COPY.repairTitle);
    const slot = description(repairRow).firstElementChild as HTMLElement;
    expect(textOf(slot)).toBe(SETTINGS_COPY.repairNote);
    expect([slot.dataset.reserveA, slot.dataset.reserveB]).toEqual([SETTINGS_COPY.repairRunning, undefined]);
    const repair = button(SETTINGS_COPY.repair, repairRow);
    expect(repair.getAttribute("aria-disabled")).toBeNull();
    act(() => repair.click());
    await flush();
    expect(callsOf(ipc, "repair_instance").map((a) => a.id)).toEqual([ID]);
  });
});

describe("实例设置：默认设置一行", () => {
  const templateRow = () => row(SETTINGS_COPY.templateTitle);

  /** 第二行（来源、没存过、已关闭、读不到）。 */
  const templateLine = () => {
    const line = templateRow().querySelector<HTMLElement>('[class*="templateLine"]');
    if (line === null) throw new Error("默认设置一行没有第二行");
    return line;
  };

  it("读取中第二行走加载门：300 ms 内骨架占位但不可见，之后才显出；没存过默认设置时写明没有可沿用的", async () => {
    const pending = deferred<TemplateInfoDto>();
    ipc.overrides.set("template_info", () => pending.promise);
    await openSettings();
    const layer = () => templateRow().querySelector<HTMLElement>('[aria-busy="true"] > [aria-hidden="true"]');
    expect(layer()?.hasAttribute("data-pending")).toBe(true);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(layer()?.hasAttribute("data-pending")).toBe(false);
    await act(async () => {
      pending.resolve(NO_TEMPLATE);
      await settle(20);
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(layer()).toBeNull();
    expect(textOf(templateLine())).toBe("暂无默认设置，新建实例时无可沿用的设置。");
  });

  it("存过默认设置、沿用开着：第二行写取自哪个实例", async () => {
    ipc.overrides.set("template_info", (): TemplateInfoDto => ({ present: true, files: [{ name: "options.txt", size: 2048 }], source_instance: "创造", saved_at: null, enabled: true }));
    await openSettings();
    expect(textOf(templateLine())).toBe("当前默认取自「创造」");
  });

  it("来源实例名最长 32 字：窄列里只截实例名、悬停给全名，前后两段照常写全，这一行不折成两行", async () => {
    const source = "樱花".repeat(16);
    ipc.overrides.set("template_info", (): TemplateInfoDto => ({ present: true, files: [{ name: "options.txt", size: 2048 }], source_instance: source, saved_at: null, enabled: true }));
    await openSettings();
    const line = templateLine();
    expect(textOf(line)).toBe(`当前默认取自「${source}」`);
    const sentence = line.querySelector<HTMLElement>('[class*="templateSource"]');
    if (sentence === null) throw new Error("来源一句没有按单行排");
    expect([...sentence.children].map(textOf)).toEqual(["当前默认取自「", source, "」"]);
    const name = sentence.children[1] as HTMLElement;
    expect(name.className).toMatch(/ellipsis/);
    expect(name.title).toBe(source);
  });

  it.each([
    ["存过", true],
    ["没存过", false],
  ])("配置里关了沿用（%s默认设置）：第二行写已关闭，不写取自哪个实例", async (_name, present) => {
    ipc.overrides.set(
      "template_info",
      (): TemplateInfoDto => ({ present, files: present ? [{ name: "options.txt", size: 2048 }] : [], source_instance: present ? "创造" : null, saved_at: null, enabled: false }),
    );
    await openSettings();
    expect(textOf(templateLine())).toBe("新建实例时沿用默认设置已关闭。可在「设置 · 游戏」中开启。");
  });

  it("在设置里关掉、再打开新实例沿用默认设置：第二行跟着换，不用重开实例页", async () => {
    // 后端：配置里的开关就是 template_info 的 enabled
    let enabled = true;
    ipc.overrides.set("update_config", (args) => {
      if (typeof args.newInstanceTemplate === "boolean") enabled = args.newInstanceTemplate;
      return null;
    });
    ipc.overrides.set("template_info", (): TemplateInfoDto => ({ ...NO_TEMPLATE, enabled }));
    await openSettings();
    expect(textOf(templateLine())).toBe("暂无默认设置，新建实例时无可沿用的设置。");
    await act(async () => {
      await launcher.actions.updateSettings({ newInstanceTemplate: false });
      await settle(20);
    });
    expect(textOf(templateLine())).toBe("新建实例时沿用默认设置已关闭。可在「设置 · 游戏」中开启。");
    await act(async () => {
      await launcher.actions.updateSettings({ newInstanceTemplate: true });
      await settle(20);
    });
    expect(textOf(templateLine())).toBe("暂无默认设置，新建实例时无可沿用的设置。");
    expect(callsOf(ipc, "update_config")).toEqual([{ newInstanceTemplate: false }, { newInstanceTemplate: true }]);
  });

  it("「清除」常驻占位：清除成功后还是同一个按钮，淡出并进了不可交互的层；焦点从它身上交给「保存为默认」", async () => {
    let template: TemplateInfoDto = { present: true, files: [{ name: "options.txt", size: 2048 }], source_instance: "创造", saved_at: Date.now() - 60_000, enabled: true };
    ipc.overrides.set("template_info", () => template);
    ipc.overrides.set("clear_template", () => {
      template = NO_TEMPLATE;
      return template;
    });
    await openSettings();
    const clear = [...templateRow().querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === SETTINGS_COPY.templateClear);
    if (clear === undefined) throw new Error("没有「清除」");
    const slot = clear.closest<HTMLElement>('[class*="clearSlot"]');
    if (slot === null) throw new Error("「清除」不在常驻槽里");
    expect(slot.hasAttribute("inert")).toBe(false);
    expect(slot.hasAttribute("data-hidden")).toBe(false);
    act(() => clear.focus());
    act(() => clear.click());
    await flush();
    expect(callsOf(ipc, "clear_template")).toHaveLength(1);
    expect(templateRow().contains(clear)).toBe(true);
    expect(slot.hasAttribute("inert")).toBe(true);
    expect(slot.hasAttribute("data-hidden")).toBe(true);
    expect(document.activeElement).toBe(button(SETTINGS_COPY.templateSave, templateRow()));
  });

  it("没存过默认设置：「清除」照样占着位置，只是透明、不可交互", async () => {
    await openSettings();
    const slot = templateRow().querySelector<HTMLElement>('[class*="clearSlot"]');
    expect(slot?.hasAttribute("inert")).toBe(true);
    expect(slot?.hasAttribute("data-hidden")).toBe(true);
    expect(slot?.textContent).toBe(SETTINGS_COPY.templateClear);
  });
});

describe("实例设置：占位规则（读样式表）", () => {
  const css = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "instance.module.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
  const rule = (selector: string) => {
    const found = [...css.matchAll(/([^{}]+)\{([^}]*)\}/g)].find((m) => m[1].trim() === selector);
    if (found === undefined) throw new Error(`样式表里没有 ${selector}`);
    return found[2];
  };

  it("恢复与主按钮并排放不下时换行、仍靠右", () => {
    const actions = rule(".historyActions");
    expect(actions).toMatch(/flex-wrap:\s*wrap/);
    expect(actions).toMatch(/justify-content:\s*flex-end/);
  });

  it("默认设置的第二行常驻一行高", () => {
    expect(rule(".templateLine")).toMatch(/min-height:\s*var\(--sk-lh-small\)/);
  });

  it("默认设置的来源一句不折行：整句一行排开，可收窄的只有实例名，它按单行截断", () => {
    const sentence = rule(".templateSource");
    expect(sentence).toMatch(/display:\s*flex/);
    expect(sentence).toMatch(/white-space:\s*nowrap/);
    expect(sentence).toMatch(/min-width:\s*0/);
    const ellipsis = rule(".ellipsis");
    expect(ellipsis).toMatch(/min-width:\s*0/);
    expect(ellipsis).toMatch(/overflow:\s*hidden/);
    expect(ellipsis).toMatch(/text-overflow:\s*ellipsis/);
  });

  it("按钮文案槽：另一条画在零高、不可见的伪元素里，只撑宽", () => {
    expect(rule(".swapLabel")).toMatch(/flex-direction:\s*column/);
    const after = rule(".swapLabel::after");
    expect(after).toMatch(/content:\s*attr\(data-reserve\)/);
    expect(after).toMatch(/height:\s*0/);
    expect(after).toMatch(/visibility:\s*hidden/);
  });

  it("内存骨架的跟随框去掉底色，外框与行高照真实的来", () => {
    expect(rule(".followSkeleton")).toMatch(/background:\s*none/);
  });

  it("「清除」的常驻槽：隐藏时只把透明度降到 0，进出只过渡透明度", () => {
    expect(rule(".clearSlot")).toMatch(/transition:\s*opacity var\(--sk-dur-in\) var\(--sk-ease-out\)/);
    const hidden = rule(".clearSlot[data-hidden]");
    expect(hidden).toMatch(/opacity:\s*0/);
    expect(hidden).toMatch(/transition:\s*opacity var\(--sk-dur-out\) var\(--sk-ease-in\)/);
  });

  it("骨架下方的慢提示与卡内各块隔 14，用内边距（退场抽出布局时外边距会让它下移）", () => {
    const slow = rule(".settingsSlow");
    expect(slow).toMatch(/padding-top:\s*var\(--sk-space-14\)/);
    expect(slow).not.toMatch(/margin/);
  });
});
