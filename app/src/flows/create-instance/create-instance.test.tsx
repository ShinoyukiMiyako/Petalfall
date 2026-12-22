// @vitest-environment jsdom
// @module-tag heavy-page
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { DEFAULT_COVER } from "../../art/iso/covers";
import { coverLabel, INSTANCE_NAME_ERROR, INSTANCE_NAME_UNREADABLE, SLOW_LOADING_HINT } from "../../copy/flows";
import { SLOW_HINT_MS } from "../../domain/limits";
// 版本清单、加载器版本、Java 这几条查询落到假后端。静态引入让假后端在首个查询之前就加载完：
// 几条查询同时触发桥里的动态引入时，后到的会拿到还没执行完的模块。
import { IpcError } from "../../ipc/errors";
import { loadNameCharset } from "../../ipc/instances";
import { fade, springAt } from "../../lib/motion";
import type { JavaInstallationDto } from "../../ipc/java";
import type { ManifestDto } from "../../state/queries/catalog";
import { mockInvoke, resetMocks } from "../../ipc/mock";
import { pickFile } from "../../shell/platform";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider, useNav, type NavApi } from "../../shell/shell";
import type { CreateInstancePreset } from "../../state/flows";
import type { Appearance } from "../../domain/types";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../state/launcher";
import { resources } from "../../state/resource";
import { fakeAnimate, focusByKeyboard, keydown, render, stepFrames, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, callsOf, configDto, deferred, resetRecorder, settle } from "../../test/launcher";
import { CREATE_COPY } from "./copy";
import CreateInstanceFlow from "./index";

// jsdom 没有 requestAnimationFrame，动画库在模块加载时取不到就把帧循环设成空操作，换步的退场永远放不完。
// 在任何模块加载之前补一个走 setTimeout 的版本：调用时取的是当时的 setTimeout，假定时器推进即可驱动动画。
vi.hoisted(() => {
  globalThis.requestAnimationFrame = (callback: FrameRequestCallback) => setTimeout(() => callback(performance.now()), 16) as unknown as number;
  globalThis.cancelAnimationFrame = (handle: number) => clearTimeout(handle);
});
const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));
// 直接调 observeReflow 挂让位的容器记在这里；照常转给真的实现（jsdom 里它什么也不做）
const reflowed = vi.hoisted(() => new Set<HTMLElement>());
// 经 useReflow 挂让位的容器各走哪条弹簧：jsdom 不做布局，让位本身测不了，只核对它挂的弹簧；挂载照常交给真实现
const reflowSprings = vi.hoisted(() => new Map<Element, string>());
vi.mock("../../lib/reflow", async (orig) => {
  const real = await orig<typeof import("../../lib/reflow")>();
  const { useCallback } = await import("react");
  return {
    ...real,
    observeReflow: (container: HTMLElement, spring?: Parameters<typeof real.observeReflow>[1]) => {
      reflowed.add(container);
      return real.observeReflow(container, spring);
    },
    useReflow: <T extends HTMLElement>(spring: Parameters<typeof real.useReflow>[0] = "settle") => {
      const attach = real.useReflow<T>(spring);
      return useCallback(
        (el: T | null) => {
          if (el !== null) reflowSprings.set(el, spring);
          return attach(el);
        },
        [attach, spring],
      );
    },
  };
});

// 外观步色样的卡面每次渲染时文档里已经挂着几个色样、几块方块：色样的装饰层要晚于色样本身，jsdom 里只能这样看出先后。
// 渲染照常交给真实现
const swatchCoverRenders = vi.hoisted(() => [] as { swatches: number; blocks: number }[]);
vi.mock("../../ui/Cover", async (orig) => {
  const real = await orig<typeof import("../../ui/Cover")>();
  const { createElement } = await import("react");
  const { COVER_PRESETS } = await import("../../art/iso/covers");
  const swatchSeeds = new Set(COVER_PRESETS.map((p) => p.block));
  return {
    ...real,
    Cover: (props: Parameters<typeof real.Cover>[0]) => {
      if (swatchSeeds.has(props.seed)) {
        const swatches = document.querySelectorAll('[role="radio"][class*="_swatch_"]');
        swatchCoverRenders.push({ swatches: swatches.length, blocks: [...swatches].filter((s) => s.querySelector('[data-sk-art="iso"]') !== null).length });
      }
      return createElement(real.Cover, props);
    },
  };
});

vi.mock("../../shell/platform", async (orig) => {
  const actual = await orig<typeof import("../../shell/platform")>();
  return { ...actual, pickFile: vi.fn(actual.pickFile) };
});

let view: Rendered | undefined;
let nav: NavApi;
let launcher: LauncherApi;
let onClose: ReturnType<typeof vi.fn<() => void>>;
/** 元素上的程序化滚动：jsdom 没有 Element.scrollTo，这里记下参数并直接落到目标位置。 */
let scrolls: ScrollToOptions[];

function Probe() {
  nav = useNav();
  launcher = useLauncher();
  return null;
}

async function mount(preset: CreateInstancePreset | null = null, appearance: Appearance = DEFAULT_APPEARANCE) {
  view = render(
    <AppearanceProvider initial={appearance}>
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          <CreateInstanceFlow preset={preset} onClose={onClose} />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>,
  );
  await flush();
}

/** 跑完排队的请求与换步动画（退场期间旧步骤仍在 DOM 里）。 */
const flush = () =>
  act(async () => {
    await settle();
    await vi.advanceTimersByTimeAsync(600);
  });

const dialog = () => {
  const el = document.querySelector<HTMLElement>('[role="dialog"]');
  if (el === null) throw new Error("新建实例弹窗没有打开");
  return el;
};
const subtitle = () => dialog().querySelector("h2 + p")?.textContent;

function click(el: Element) {
  act(() => {
    el.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 }));
  });
}

function setInput(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  if (!setter) throw new Error("jsdom 没有 input.value 的 setter");
  act(() => {
    setter.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

/**
 * 按钮上看得见的那条文案：定宽文案槽里叠着全部候选，主按钮还把每条文案各放一层交叉淡化。
 * 只认没对读屏隐藏的当前项，层层套着时取最里面那一个。
 */
function visibleText(el: Element): string | null {
  const shown = (node: Element) => {
    for (let n: Element | null = node; n !== null && n !== el; n = n.parentElement) if (n.getAttribute("aria-hidden") === "true") return false;
    return true;
  };
  const current = [...el.querySelectorAll("[data-current]")].filter(shown).at(-1);
  return current === undefined ? el.textContent : current.textContent;
}

/** 在场的按钮：退场中（inert）的「上一步」与撑宽度的隐形主按钮都不算。 */
function button(text: string, root: ParentNode = document): HTMLButtonElement {
  const el = [...root.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.closest("[inert]") === null && visibleText(b) === text);
  if (el === undefined) throw new Error(`找不到按钮「${text}」`);
  return el;
}

/** 在场的元素：换步后退场中的那一步带 inert，淡出期间还在 DOM 里，不算。 */
function presentAll<T extends Element>(selector: string): T[] {
  return [...dialog().querySelectorAll<T>(selector)].filter((el) => el.closest("[inert]") === null);
}

/** 单选项：文字以 text 开头的 role="radio"（版本行后面还跟着标签与副行）。 */
function radio(text: string): HTMLButtonElement {
  const el = presentAll<HTMLButtonElement>('[role="radio"]').find((b) => b.getAttribute("aria-label") === text || b.textContent?.startsWith(text));
  if (el === undefined) throw new Error(`找不到单选项「${text}」`);
  return el;
}

const radios = () => presentAll<HTMLButtonElement>('[role="radio"]');
const checkedRadio = () => radios().find((r) => r.getAttribute("aria-checked") === "true");
const nameInput = () => {
  const el = presentAll<HTMLInputElement>("input").at(0);
  if (el === undefined) throw new Error("名称步没有输入框");
  return el;
};
/** 步骤导航里的一项：按步骤名精确匹配（「加载器」与「加载器版本」是两步）。 */
const stepButton = (label: string) => {
  const el = [...dialog().querySelectorAll<HTMLButtonElement>("ol button")].find((b) => b.querySelector("span + span > span:first-child")?.textContent === label);
  if (el === undefined) throw new Error(`步骤导航里没有「${label}」`);
  return el;
};
const heading = () => {
  const el = presentAll<HTMLHeadingElement>("h3").at(0);
  if (el === undefined) throw new Error("当前步骤没有标题");
  return el;
};

async function next() {
  click(button(CREATE_COPY.next));
  await flush();
}

async function fillName(name: string) {
  setInput(nameInput(), name);
  await next();
}

beforeEach(() => {
  vi.useFakeTimers({ now: Date.UTC(2026, 9, 31, 12) });
  resetRecorder(ipc);
  resetMocks();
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
  onClose = vi.fn<() => void>();
  scrolls = [];
  reflowed.clear();
  reflowSprings.clear();
  swatchCoverRenders.length = 0;
  Object.defineProperty(HTMLElement.prototype, "scrollTo", {
    configurable: true,
    value(this: HTMLElement, options: ScrollToOptions) {
      scrolls.push(options);
      if (options.top !== undefined) this.scrollTop = options.top;
    },
  });
  bootOverrides(ipc);
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("set_sidebar_pins", (args) => args.pins);
  // 安装任务一直挂着：用例只关心排进队列的参数，不跑假后端的下载进度
  ipc.overrides.set("install_version", () => deferred<never>().promise);
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  // 帧循环排了下一帧就不会再排：换回真实时钟前把排在假时钟上的帧放掉，否则下一个用例的动画永远等不到这一帧
  act(() => {
    vi.advanceTimersByTime(200);
  });
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  Reflect.deleteProperty(HTMLElement.prototype, "scrollTo");
  Reflect.deleteProperty(HTMLButtonElement.prototype, "animate");
});

/**
 * 按钮上的 Web Animations 调用：jsdom 没有 animate，装一个只记参数的替身。只装在按钮上（版本行）：
 * 装到 Element.prototype 上会让 framer-motion 改走 WAAPI。afterEach 里拆掉。
 */
function stubButtonAnimations(): { el: Element; keyframes: Keyframe[] }[] {
  const calls: { el: Element; keyframes: Keyframe[] }[] = [];
  Object.defineProperty(HTMLButtonElement.prototype, "animate", {
    configurable: true,
    value: fakeAnimate<HTMLButtonElement>((el, keyframes) => calls.push({ el, keyframes })),
  });
  return calls;
}

describe("新建实例：快捷入口", () => {
  it("取消选文件保留草稿，选定后关闭向导并打开本地整合包预览", async () => {
    await mount();
    const path = "D:/packs/test.mrpack";
    vi.mocked(pickFile).mockResolvedValueOnce(null).mockResolvedValueOnce(path);
    setInput(nameInput(), "Adventure");
    click(button(CREATE_COPY.importLocal));
    await flush();
    expect(onClose).not.toHaveBeenCalled();
    expect(nameInput().value).toBe("Adventure");
    click(button(CREATE_COPY.importLocal));
    await flush();
    expect(pickFile).toHaveBeenCalledWith(expect.objectContaining({ filter: expect.objectContaining({ extensions: ["mrpack", "zip"] }) }));
    expect(onClose).toHaveBeenCalledOnce();
    expect(nav.route).toEqual({ page: "discover", kind: "modpack", importFile: path });
  });

  it("通过链接订阅时请求空白订阅框", async () => {
    await mount();
    click(button(CREATE_COPY.subscribe));
    await flush();
    expect(onClose).toHaveBeenCalledOnce();
    expect(nav.route).toEqual({ page: "library", subscribe: "" });
  });

  it("从其他启动器导入时关闭向导并通知实例库", async () => {
    onTestFinished(() => sessionStorage.removeItem("petalfall:import-launcher"));
    await mount();
    click(button(CREATE_COPY.importLauncher));
    await flush();
    expect(onClose).toHaveBeenCalledOnce();
    expect(nav.route).toEqual({ page: "library" });
    expect(sessionStorage.getItem("petalfall:import-launcher")).toBe("open");
  });
});

describe("新建实例：名称", () => {
  it("为空时不提示错误、只禁用下一步；重名与非法字符给出规则表里的那一句", async () => {
    await mount();
    expect(subtitle()).toBe("第 1 步，共 5 步 · 名称");
    expect(button(CREATE_COPY.next).disabled).toBe(true);
    expect(dialog().textContent).not.toContain(INSTANCE_NAME_ERROR.empty);
    setInput(nameInput(), "生存");
    expect(dialog().textContent).toContain(INSTANCE_NAME_ERROR.duplicate);
    expect(button(CREATE_COPY.next).disabled).toBe(true);
    setInput(nameInput(), "a:b");
    expect(dialog().textContent).toContain(INSTANCE_NAME_ERROR.illegal_char);
    setInput(nameInput(), "周末生存");
    expect(button(CREATE_COPY.next).disabled).toBe(false);
    expect(dialog().textContent).toContain("4/32");
  });

  it("含 Java 读不了的字符：点名是哪个字符并挡住下一步；同样读不了的建议名称不摆出来", async () => {
    ipc.overrides.set("get_name_charset", () => "建筑创造");
    await loadNameCharset();
    onTestFinished(async () => {
      ipc.overrides.set("get_name_charset", () => null);
      await loadNameCharset();
    });
    await mount();
    const ideas = () => [...dialog().querySelectorAll("button")].map((b) => b.textContent).filter((text) => CREATE_COPY.name.ideas.some((idea) => idea === text));
    expect(ideas()).toEqual(["建筑创造"]);
    setInput(nameInput(), "建筑 한글");
    expect(dialog().textContent).toContain(INSTANCE_NAME_UNREADABLE.error("한"));
    expect(button(CREATE_COPY.next).disabled).toBe(true);
    setInput(nameInput(), "建筑 2");
    expect(button(CREATE_COPY.next).disabled).toBe(false);
  });

  it("灵感片填入名称，预览随之更新；Enter 进入下一步", async () => {
    await mount();
    expect(dialog().querySelector("aside")?.textContent).toContain(CREATE_COPY.untitled);
    click(button("建筑创造"));
    expect(nameInput().value).toBe("建筑创造");
    expect(dialog().querySelector("aside")?.textContent).toContain("建筑创造");
    keydown(nameInput(), "Enter");
    await flush();
    expect(subtitle()).toBe("第 2 步，共 5 步 · 游戏版本");
  });

  it("逐字输入名称不量弹窗面板：面板只按步骤形变，换步的那一次才量", async () => {
    await mount();
    const panel = dialog();
    let measures = 0;
    const real = panel.getBoundingClientRect.bind(panel);
    panel.getBoundingClientRect = () => {
      measures += 1;
      return real();
    };
    for (const typed of ["周", "周末", "周末生", "周末生存"]) setInput(nameInput(), typed);
    await flush();
    expect(nameInput().value).toBe("周末生存");
    expect(measures).toBe(0);
    await next();
    expect(subtitle()).toBe("第 2 步，共 5 步 · 游戏版本");
    expect(measures).toBeGreaterThan(0);
  });

  it("换步时正在淡出的上一步带 inert：旧步骤里的控件点不到、聚焦不到，新的一步照常可用", async () => {
    await mount();
    setInput(nameInput(), "周末生存");
    const leaving = nameInput().closest<HTMLElement>('[class*="_pane_"]');
    if (leaving === null) throw new Error("名称步不在步骤容器里");
    const main = leaving.parentElement;
    if (main === null) throw new Error("名称步没有挂在主列里");
    click(button(CREATE_COPY.next));
    // 提交的那一刻：名称步还在 DOM 里淡出，版本步已经挂上
    const panes = [...main.children];
    expect(panes).toHaveLength(2);
    expect(panes).toContain(leaving);
    expect(leaving.hasAttribute("inert")).toBe(true);
    const entering = panes.find((pane) => pane !== leaving);
    expect(entering?.hasAttribute("inert")).toBe(false);
    expect(heading().textContent).toBe(CREATE_COPY.version.title);
    expect(heading().closest('[class*="_pane_"]')).toBe(entering);
    await flush();
    expect(leaving.isConnected).toBe(false);
    expect(main.children).toHaveLength(1);
  });
});

describe("新建实例：换步后的焦点", () => {
  /**
   * 按在当前焦点上的 Enter：键盘用户连续前进时，按键落在哪里由上一步留下的焦点决定。
   * 不等入场播完：新的一步一挂上焦点就该交接好，这里按完立即断言，再跑完动画。
   */
  function enterOnFocused() {
    const el = document.activeElement;
    if (el === null) throw new Error("没有聚焦的元素");
    keydown(el, "Enter");
  }

  it("从名称连按 Enter 走到确认：新一步一挂上焦点就落在这一步的已选项上，不落进版本搜索框；确认步落在标题上，再按 Enter 不创建", async () => {
    await mount();
    setInput(nameInput(), "连按");
    keydown(nameInput(), "Enter");
    expect(subtitle()).toBe("第 2 步，共 5 步 · 游戏版本");
    expect(document.activeElement).toBe(checkedRadio());
    expect(document.activeElement?.textContent).toMatch(/^1\.21\.1/);
    await flush();
    expect(document.activeElement).toBe(checkedRadio());

    enterOnFocused();
    expect(subtitle()).toBe("第 3 步，共 5 步 · 加载器");
    expect(document.activeElement).toBe(checkedRadio());
    expect(document.activeElement?.textContent).toMatch(/^原版/);
    await flush();

    enterOnFocused();
    expect(subtitle()).toBe("第 4 步，共 5 步 · 外观");
    expect(document.activeElement).toBe(checkedRadio());
    expect(document.activeElement?.getAttribute("aria-label")).toBe(coverLabel(DEFAULT_COVER.block));
    await flush();

    enterOnFocused();
    expect(subtitle()).toBe("第 5 步，共 5 步 · 确认");
    expect(document.activeElement).toBe(heading());
    expect(heading().textContent).toBe(CREATE_COPY.confirm.title);
    await flush();

    enterOnFocused();
    await flush();
    expect(subtitle()).toBe("第 5 步，共 5 步 · 确认");
    expect(callsOf(ipc, "install_version")).toEqual([]);
  });

  it("连按两下 Enter 前进两步：第二下落在刚挂上的新一步里，不因入场还没播完被吞掉", async () => {
    await mount();
    setInput(nameInput(), "连按两下");
    keydown(nameInput(), "Enter");
    enterOnFocused();
    expect(subtitle()).toBe("第 3 步，共 5 步 · 加载器");
    expect(document.activeElement).toBe(checkedRadio());
    expect(document.activeElement?.textContent).toMatch(/^原版/);
    await flush();
    expect(subtitle()).toBe("第 3 步，共 5 步 · 加载器");
    expect(document.activeElement).toBe(checkedRadio());
  });

  it("减少动画：同样在新一步挂上时就把焦点交给已选项，连按两下照样前进两步", async () => {
    await mount(null, { ...DEFAULT_APPEARANCE, reduceMotion: true });
    setInput(nameInput(), "减少动画");
    keydown(nameInput(), "Enter");
    expect(subtitle()).toBe("第 2 步，共 5 步 · 游戏版本");
    expect(document.activeElement).toBe(checkedRadio());
    expect(document.activeElement?.textContent).toMatch(/^1\.21\.1/);
    enterOnFocused();
    expect(subtitle()).toBe("第 3 步，共 5 步 · 加载器");
    expect(document.activeElement?.textContent).toMatch(/^原版/);
  });

  it("已选的版本排在首批先画的行之后：首批照样画到它，挂上时焦点落在它上面，而不是排第一的那一行", async () => {
    ipc.overrides.set("list_manifest", async () => {
      const base = await mockInvoke<ManifestDto>("list_manifest");
      const older = Array.from({ length: 20 }, (_, i) => ({ ...base.versions[0], id: `1.0.${19 - i}` }));
      return { ...base, versions: [...base.versions, ...older] };
    });
    await mount({ mcVersion: "1.0.4" });
    setInput(nameInput(), "老版本");
    keydown(nameInput(), "Enter");
    expect(subtitle()).toBe("第 2 步，共 5 步 · 游戏版本");
    expect(document.activeElement).toBe(checkedRadio());
    expect(document.activeElement?.textContent).toMatch(/^1\.0\.4正式版/);
  });

  it("版本清单还没到：焦点落在这一步的标题上；清单到了焦点不跳，在标题上按 Enter 照样前进", async () => {
    const manifest = deferred<ManifestDto>();
    ipc.overrides.set("list_manifest", () => manifest.promise);
    await mount();
    setInput(nameInput(), "晚到");
    keydown(nameInput(), "Enter");
    await flush();
    expect(subtitle()).toBe("第 2 步，共 5 步 · 游戏版本");
    expect(radios()).toEqual([]);
    expect(document.activeElement).toBe(heading());
    expect(heading().textContent).toBe(CREATE_COPY.version.title);

    await act(async () => {
      manifest.resolve(await mockInvoke<ManifestDto>("list_manifest"));
      await settle();
      await vi.advanceTimersByTimeAsync(600);
    });
    expect(checkedRadio()?.textContent).toMatch(/^1\.21\.1/);
    expect(document.activeElement).toBe(heading());

    enterOnFocused();
    expect(subtitle()).toBe("第 3 步，共 5 步 · 加载器");
    expect(document.activeElement).toBe(checkedRadio());
    expect(document.activeElement?.textContent).toMatch(/^原版/);
  });

  it("点「下一步」换步：焦点留在主按钮上，不被拉进新的一步", async () => {
    await mount();
    setInput(nameInput(), "点按钮");
    const primary = button(CREATE_COPY.next);
    act(() => primary.focus());
    click(primary);
    await flush();
    expect(subtitle()).toBe("第 2 步，共 5 步 · 游戏版本");
    expect(document.activeElement).toBe(primary);
  });

  it("换步还在入场时用户已经把焦点放到别处：入场播完不把焦点抢回新的一步", async () => {
    await mount();
    setInput(nameInput(), "抢焦点");
    keydown(nameInput(), "Enter");
    const back = button(CREATE_COPY.back);
    act(() => back.focus());
    await flush();
    expect(subtitle()).toBe("第 2 步，共 5 步 · 游戏版本");
    expect(document.activeElement).toBe(back);
  });
});

describe("新建实例：完整走一遍", () => {
  it("版本列表迟迟不来：骨架层里说一句比平时慢，不是干等着；这句叠在骨架上，列表区不因它变矮", async () => {
    ipc.overrides.set("list_manifest", () => new Promise(() => undefined));
    await mount();
    await fillName("慢");
    const skeleton = () => {
      const el = dialog().querySelector('[aria-busy="true"] > [aria-hidden="true"]');
      if (el === null) throw new Error("版本步没有骨架层");
      return el;
    };
    const hint = () => {
      const el = [...dialog().querySelectorAll<HTMLElement>("p")].find((p) => p.textContent === SLOW_LOADING_HINT);
      if (el === undefined) throw new Error("版本步没有加载慢的说明");
      return el;
    };
    const status = () => dialog().querySelector('[role="status"]')?.textContent;
    const pane = skeleton().closest<HTMLElement>('[class*="_pane_"]');
    if (pane === null) throw new Error("骨架不在步骤容器里");
    const paneItems = [...pane.children];
    // 常驻在骨架层里，到点之前透明，读屏只听到正在读取
    expect(skeleton().contains(hint())).toBe(true);
    expect(hint().hasAttribute("data-shown")).toBe(false);
    expect(status()).toBe(CREATE_COPY.version.loadingLabel);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(SLOW_HINT_MS);
    });
    expect(skeleton().contains(hint())).toBe(true);
    expect(hint().hasAttribute("data-shown")).toBe(true);
    // 骨架层对读屏隐藏：这句经加载说明的播报区读出
    expect(status()).toBe(CREATE_COPY.version.slowLoadingLabel);
    // 步骤容器里没有多出兄弟项，列表区的高度不被它分走
    expect([...pane.children]).toEqual(paneItems);
  });

  it("选版本、加载器、加载器版本、封面后创建：排入安装任务、通知、设为当前并打开详情", async () => {
    await mount();
    await fillName("周末生存");
    // 默认选中最新正式版
    expect(checkedRadio()?.textContent).toContain("1.21.1");
    click(radio("1.20.1"));
    await flush();
    expect(checkedRadio()?.textContent).toContain("需要 Java 17");
    await next();

    expect(radios().map((r) => r.textContent?.match(/^(原版|Fabric|Quilt|Forge|NeoForge)/)?.[0])).toEqual(["原版", "Fabric", "Quilt", "Forge", "NeoForge"]);
    click(radio("Fabric"));
    await flush();
    expect(subtitle()).toBe("第 3 步，共 6 步 · 加载器");
    await next();

    expect(subtitle()).toBe("第 4 步，共 6 步 · 加载器版本");
    expect(checkedRadio()?.textContent).toContain("Fabric 0.16.10");
    await next();

    click(radio("草方块"));
    await next();

    expect(subtitle()).toBe("第 6 步，共 6 步 · 确认");
    const text = dialog().textContent;
    expect(text).toContain("1.20.1 · 正式版");
    expect(text).toContain("Fabric 0.16.10");
    expect(text).toContain("草方块");
    expect(text).toContain("需要 Java 17，将自动下载");
    expect(text).toContain("预计下载约 655 MB · 不含加载器");
    expect(text).toContain("D:/Games/.minecraft/versions/周末生存");
    expect(text).toContain(CREATE_COPY.confirm.autoPin);

    click(button(CREATE_COPY.create));
    await flush();
    // 没有默认设置时不沿用；Fabric API 默认勾着，装好实例后再装
    expect(callsOf(ipc, "install_version")).toEqual([{ taskId: expect.any(String), gameDir: "D:/Games/.minecraft", id: "1.20.1", loader: "fabric", loaderVersion: "0.16.10", targetName: "周末生存", useTemplate: false }]);
    expect(launcher.state.toasts.map((t) => `${t.tone}:${t.title}:${t.body}`)).toContain(`info:已开始安装「周末生存」:${CREATE_COPY.startedBody}`);
    expect(callsOf(ipc, "update_config")).toEqual([{ selectedVersion: "周末生存" }]);
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(nav.route).toEqual({ page: "instance", id: "周末生存", tab: "overview" });
  });

  it("确认步不响应 Enter；取消勾选「创建后打开」时只关闭不跳转", async () => {
    await mount();
    await fillName("原版生存");
    await next();
    await next();
    await next();
    expect(subtitle()).toBe("第 5 步，共 5 步 · 确认");
    expect(dialog().textContent).toContain("Java 21 · 已安装（Eclipse Adoptium）");
    expect(dialog().textContent).toContain("预计下载约 712 MB");
    expect(dialog().textContent).not.toContain("不含加载器");
    keydown(heading(), "Enter");
    await flush();
    expect(callsOf(ipc, "install_version")).toEqual([]);
    click(button(CREATE_COPY.confirm.openAfter));
    click(button(CREATE_COPY.create));
    await flush();
    expect(callsOf(ipc, "install_version")).toEqual([{ taskId: expect.any(String), gameDir: "D:/Games/.minecraft", id: "1.21.1", loader: null, loaderVersion: null, targetName: "原版生存", useTemplate: false }]);
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(nav.route).toEqual({ page: "home" });
  });

  const java21 = (vendor: string, security: number, missing: string[]): JavaInstallationDto => ({
    path: `C:/Java/${vendor}-21.0.${security}/bin/java.exe`,
    version: { major: 21, minor: 0, security, patch: 0, build: 0, raw: `21.0.${security}` },
    is_64bit: true,
    vendor,
    source: "registry",
    missing_files: missing,
  });

  async function confirmJavaText(): Promise<string> {
    await mount();
    await fillName("原版生存");
    await next();
    await next();
    await next();
    expect(subtitle()).toBe("第 5 步，共 5 步 · 确认");
    const text = dialog().textContent;
    if (text === null) throw new Error("确认步没有文字");
    return text;
  }

  it("确认步的 Java 跳过缺运行时文件的：同主版本另有完整的就写完整的那个，哪怕版本更低", async () => {
    ipc.overrides.set("detect_java", () => [java21("Eclipse Adoptium", 9, ["release", "lib/modules"]), java21("Microsoft", 3, [])]);
    const text = await confirmJavaText();
    expect(text).toContain("Java 21 · 已安装（Microsoft）");
    expect(text).not.toContain("Eclipse Adoptium");
  });

  it("确认步的 Java：同主版本只有不完整的，按要下载写", async () => {
    ipc.overrides.set("detect_java", () => [java21("Eclipse Adoptium", 9, ["lib/modules"])]);
    const text = await confirmJavaText();
    expect(text).toContain("需要 Java 21，将自动下载");
    expect(text).not.toContain("已安装");
  });

  it("版本清单没给全下载体积时预计下载写估不出，不写数字也不删掉这一行", async () => {
    await mount();
    await fillName("怀旧");
    click(button(CREATE_COPY.version.old));
    click(radio("1.5.2"));
    await flush();
    await next();
    await next();
    await next();
    expect(subtitle()).toBe("第 5 步，共 5 步 · 确认");
    expect(dialog().textContent).toContain("1.5.2 · 正式版");
    expect(dialog().textContent).toContain("Java 8 · 已安装（Oracle Corporation）");
    const keys = [...dialog().querySelectorAll("dt")].map((d) => d.textContent);
    expect(keys).toEqual(["名称", "游戏版本", "加载器", "封面", "Java", CREATE_COPY.confirm.download, "存放位置"]);
    const download = [...dialog().querySelectorAll("dt")].find((d) => d.textContent === CREATE_COPY.confirm.download);
    expect(download?.nextElementSibling?.textContent).toBe(CREATE_COPY.confirm.downloadUnknown);
    expect(dialog().textContent).not.toContain("约 ");
  });

  it("创建进行中新实例已进实例列表、名称与它重名：主按钮仍是加载态，不变成禁用、不降不透明度，焦点不丢", async () => {
    await mount();
    await fillName("周末生存");
    await next();
    await next();
    await next();
    expect(subtitle()).toBe("第 5 步，共 5 步 · 确认");
    // 实例先入队进了列表，设为当前实例那一步还没回来：创建仍在进行
    const selecting = deferred<void>();
    ipc.overrides.set("update_config", async (args) => {
      await selecting.promise;
      return mockInvoke("update_config", args);
    });
    const primary = button(CREATE_COPY.create);
    primary.focus();
    click(primary);
    await flush();
    expect(launcher.state.instances.map((i) => i.id)).toContain("周末生存");
    expect(onClose).not.toHaveBeenCalled();
    expect(primary.getAttribute("aria-busy")).toBe("true");
    expect(visibleText(primary)).toBe(CREATE_COPY.creating);
    // 不是原生禁用：原生禁用整颗降到禁用的不透明度，聚焦着的按钮还会把焦点丢回 body
    expect(primary.disabled).toBe(false);
    expect(primary.hasAttribute("data-disabled")).toBe(false);
    expect(document.activeElement).toBe(primary);
    // 加载态照样挡住再点：不会第二次创建
    expect(primary.getAttribute("aria-disabled")).toBe("true");
    click(primary);
    await flush();
    expect(callsOf(ipc, "install_version")).toHaveLength(1);

    await act(async () => {
      selecting.resolve();
      await settle();
      await vi.advanceTimersByTimeAsync(600);
    });
    expect(callsOf(ipc, "update_config")).toEqual([{ selectedVersion: "周末生存" }]);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("创建失败：弹窗留在确认步，顶部给出原因，主按钮恢复可点", async () => {
    await mount();
    await fillName("周末生存");
    await next();
    await next();
    await next();
    vi.spyOn(launcher.actions, "createInstance").mockRejectedValue(new Error("磁盘空间不足"));
    click(button(CREATE_COPY.create));
    await flush();
    expect(dialog().textContent).toContain(CREATE_COPY.confirm.failed);
    expect(dialog().textContent).toContain("磁盘空间不足");
    expect(button(CREATE_COPY.create).disabled).toBe(false);
    expect(onClose).not.toHaveBeenCalled();
    expect(callsOf(ipc, "update_config")).toEqual([]);
  });

  it("创建失败后再点：旧横幅留到这一次有结果，不先撤掉再插回；再失败换一个横幅节点重新播报，原因一字不差也换", async () => {
    await mount();
    await fillName("周末生存");
    await next();
    await next();
    await next();
    const second = deferred<string>();
    const third = deferred<string>();
    const create = vi
      .spyOn(launcher.actions, "createInstance")
      .mockRejectedValueOnce(new Error("磁盘空间不足"))
      .mockReturnValueOnce(second.promise)
      .mockReturnValueOnce(third.promise);
    click(button(CREATE_COPY.create));
    await flush();
    const banners = () => [...dialog().querySelectorAll('[class*="_banner_"]')].filter((el) => el.closest("[inert]") === null);
    expect(banners().map((el) => el.textContent)).toEqual([`${CREATE_COPY.confirm.failed}磁盘空间不足`]);
    const first = banners()[0];
    const slot = first.closest('[class*="_failed_"]');
    if (slot === null) throw new Error("失败横幅不在横幅槽里");

    click(button(CREATE_COPY.create));
    await flush();
    expect(create).toHaveBeenCalledTimes(2);
    // 第二次还在进行：按钮换成进行中的文案，旧横幅还是同一个节点
    const busy = dialog().querySelector('button[aria-busy="true"]');
    if (busy === null) throw new Error("创建中的主按钮没有进入加载态");
    expect(visibleText(busy)).toBe(CREATE_COPY.creating);
    expect(banners()).toHaveLength(1);
    expect(banners()[0]).toBe(first);

    const fail = async (attempt: ReturnType<typeof deferred<string>>, reason: string) => {
      await act(async () => {
        attempt.reject(new Error(reason));
        await settle();
        await vi.advanceTimersByTimeAsync(600);
      });
    };
    // 原因与上一次一字不差：原地换字等于没变，读屏不会再念；换成新插入的 alert 才会
    await fail(second, "磁盘空间不足");
    expect(banners()).toHaveLength(1);
    const again = banners()[0];
    expect(again).not.toBe(first);
    expect(first.isConnected).toBe(false);
    expect(again.getAttribute("role")).toBe("alert");
    expect(again.textContent).toBe(`${CREATE_COPY.confirm.failed}磁盘空间不足`);
    // 槽位还是原来那一个：没有退场再入场，下面的内容不跳
    expect(again.closest('[class*="_failed_"]')).toBe(slot);
    expect(dialog().querySelectorAll('[class*="_failed_"]')).toHaveLength(1);

    click(button(CREATE_COPY.create));
    await flush();
    await fail(third, "目标文件夹被占用");
    expect(banners()).toHaveLength(1);
    expect(banners()[0]).not.toBe(again);
    expect(banners()[0].textContent).toBe(`${CREATE_COPY.confirm.failed}目标文件夹被占用`);
    expect(banners()[0].closest('[class*="_failed_"]')).toBe(slot);
  });

  it("创建失败时确认步滚回顶部：开局选项让这一步常要滚动，原因写在最上面，不能停在视野之外", async () => {
    await mount();
    await fillName("周末生存");
    await next();
    await next();
    await next();
    const pane = heading().closest<HTMLElement>('[class*="_pane_"]');
    if (pane === null) throw new Error("确认步不在滚动容器里");
    pane.scrollTop = 240;
    vi.spyOn(launcher.actions, "createInstance").mockRejectedValue(new Error("磁盘空间不足"));
    click(button(CREATE_COPY.create));
    await flush();
    expect(dialog().textContent).toContain("磁盘空间不足");
    // 平滑地滚回去，看得出内容往哪边走
    expect(scrolls).toEqual([{ top: 0, behavior: "smooth" }]);
    expect(pane.scrollTop).toBe(0);
  });
});

describe("新建实例：版本与加载器的联动", () => {
  it("只支持原版的版本：加载器步只有原版并注明缺哪些，步骤共 5 步、加载器版本标为跳过", async () => {
    await mount();
    await fillName("老版本");
    click(radio("1.5.2"));
    await next();
    expect(radios().map((r) => r.getAttribute("aria-checked"))).toEqual(["true"]);
    expect(dialog().textContent).toContain("1.5.2 暂无 Fabric、Quilt、Forge、NeoForge 可用。如需使用，请更换游戏版本。");
    expect(subtitle()).toBe("第 3 步，共 5 步 · 加载器");
    expect(stepButton("加载器版本").textContent).toContain(CREATE_COPY.skippedValue);
  });

  it("关掉快照显示时选中的快照退回最新正式版；换到不支持当前加载器的版本时回到原版并收回进度", async () => {
    await mount();
    await fillName("快照尝鲜");
    click(button(CREATE_COPY.version.snapshots));
    click(radio("24w14a"));
    await next();
    click(radio("Fabric"));
    await next();
    expect(subtitle()).toBe("第 4 步，共 6 步 · 加载器版本");

    click(stepButton("游戏版本"));
    await flush();
    click(button(CREATE_COPY.version.snapshots));
    await flush();
    expect(checkedRadio()?.textContent).toContain("1.21.1");
    expect(stepButton("加载器").textContent).toContain("Fabric");

    click(radio("1.12.2"));
    await flush();
    expect(subtitle()).toBe("第 2 步，共 5 步 · 游戏版本");
    expect(stepButton("加载器").disabled).toBe(true);
    await next();
    expect(checkedRadio()?.textContent).toContain("原版");
  });

  it("几个加载器都拉不到：说明块只留一条，每个加载器的原因逐行写全，后端原文不被两行截断", async () => {
    const offline = "连不上 meta.fabricmc.net：操作超时";
    ipc.overrides.set("list_manifest", async () => ({
      ...(await mockInvoke<ManifestDto>("list_manifest")),
      loader_errors: [
        { loader: "forge", code: "install_failed", message: offline, detail: { network: "timeout" } },
        { loader: "neoforge", code: "install_failed", message: offline, detail: { network: "timeout" } },
      ],
    }));
    await mount();
    await fillName("无法获取");
    click(radio("1.5.2"));
    await next();
    expect(dialog().querySelectorAll('[class*="_callout_"]')).toHaveLength(1);
    expect(dialog().textContent).toContain("1.5.2 暂无 Fabric、Quilt 可用。如需使用，请更换游戏版本。");
    const rows = [...dialog().querySelectorAll('[class*="_warnNote_"]')].map((el) => el.textContent);
    expect(rows).toEqual([`暂时无法获取 Forge 的版本信息：${offline}`, `暂时无法获取 NeoForge 的版本信息：${offline}`]);
  });

  it("带预设版本打开：选中预设版本并按它的类型打开快照显示", async () => {
    await mount({ mcVersion: "24w14a" });
    await fillName("资讯新建");
    expect(checkedRadio()?.textContent).toContain("24w14a");
    expect(button(CREATE_COPY.version.snapshots).getAttribute("aria-checked")).toBe("true");
  });

  it("为装 Mod 带预设打开：加载器停在预设的那个上，不勾「创建后打开」，建好后把新实例交给打开它的地方", async () => {
    const onCreated = vi.fn<(id: string) => void>();
    await mount({ mcVersion: "1.20.1", loaders: ["neoforge", "forge"], onCreated });
    await fillName("装 Mod");
    expect(checkedRadio()?.textContent).toContain("1.20.1");
    await next();
    // 1.20.1 上 Forge 排在 NeoForge 前面
    expect(checkedRadio()?.textContent).toContain("Forge");
    expect(checkedRadio()?.textContent).not.toContain("NeoForge");
    await next();
    await next();
    await next();
    expect(subtitle()).toBe("第 6 步，共 6 步 · 确认");
    expect(button(CREATE_COPY.confirm.openAfter).getAttribute("aria-checked")).toBe("false");
    click(button(CREATE_COPY.create));
    await flush();
    expect(callsOf(ipc, "install_version")).toEqual([expect.objectContaining({ id: "1.20.1", loader: "forge", targetName: "装 Mod" })]);
    expect(onCreated).toHaveBeenCalledWith("装 Mod");
    expect(nav.route).toEqual({ page: "home" });
  });

  it("版本搜索按版本号子串过滤，没有结果时说明", async () => {
    await mount();
    await fillName("搜索");
    const search = () => {
      const el = dialog().querySelector<HTMLInputElement>(`input[aria-label="${CREATE_COPY.version.search}"]`);
      if (el === null) throw new Error("版本步没有搜索框");
      return el;
    };
    expect(dialog().textContent).toContain("共 5 个版本");
    setInput(search(), "1.20");
    expect(radios().map((r) => r.textContent?.split("正式版")[0])).toEqual(["1.20.1"]);
    expect(dialog().textContent).toContain("共 1 个版本");
    setInput(search(), "1.19.5");
    expect(dialog().textContent).toContain("未找到名为「1.19.5」的版本");
  });

  it("「随机一块」从其余 15 块里取，不会抽到当前这块", async () => {
    await mount();
    await fillName("随机");
    await next();
    // 封面步渲染时取走 Math.random 的引用，替身要在进入这一步之前装上
    const random = vi.spyOn(Math, "random").mockReturnValue(0);
    await next();
    expect(checkedRadio()?.getAttribute("aria-label")).toBe("樱花木板");
    click(button(CREATE_COPY.cover.shuffle));
    // 默认樱花木板被排除，其余 15 块的第一块是樱花树叶
    expect(checkedRadio()?.getAttribute("aria-label")).toBe("樱花树叶");
    random.mockReturnValue(0.999);
    click(button(CREATE_COPY.cover.shuffle));
    expect(checkedRadio()?.getAttribute("aria-label")).toBe("末地石砖");
    random.mockReturnValue(0);
    click(button(CREATE_COPY.cover.shuffle));
    expect(checkedRadio()?.getAttribute("aria-label")).toBe("樱花木板");
  });
});

describe("新建实例：确认步的 Java 与全局固定的默认 Java", () => {
  // 假后端扫描出的两个运行时
  const JRE8 = "C:\\Program Files\\Java\\jre1.8.0_421\\bin\\java.exe";
  const JDK21 = "C:\\Program Files\\Eclipse Adoptium\\jdk-21.0.5.11-hotspot\\bin\\java.exe";

  /** 全局固定 defaultJava 后走到原版的确认步；oldVersions 打开远古版本的显示。 */
  async function confirmWith(defaultJava: string, mcVersion: string | null, oldVersions = false) {
    ipc.overrides.set("get_config", () => configDto({ default_java: defaultJava }));
    await mount();
    await fillName("固定测试");
    if (oldVersions) click(button(CREATE_COPY.version.old));
    if (mcVersion !== null) {
      click(radio(mcVersion));
      await flush();
    }
    await next();
    await next();
    await next();
    expect(subtitle()).toBe("第 5 步，共 5 步 · 确认");
  }

  /** 键值表里「Java」那一行的值。 */
  const javaRow = () => {
    const key = [...dialog().querySelectorAll("dt")].find((d) => d.textContent === CREATE_COPY.confirm.java);
    const value = key?.nextElementSibling;
    if (value === null || value === undefined) throw new Error("确认步没有 Java 一行");
    return value;
  };
  const isWarn = () => javaRow().querySelector('[class*="warnText"]') !== null;

  it("固定的 Java 低于要求：这一行显示 warn，写明会用 Java 8、需要 Java 21，并指向实例设置", async () => {
    await confirmWith(JRE8, null);
    expect(javaRow().textContent).toBe("将使用固定的 Java 8，此版本需要 Java 21");
    expect(isWarn()).toBe(true);
    expect(dialog().textContent).toContain("设置中固定的 Java 8 低于要求，此实例启动时将失败。创建后，请在实例设置中为此实例单独指定 Java 21。");
    expect(dialog().textContent).not.toContain("Java 21 · 已安装");
    // 只是提醒，不挡创建
    expect(button(CREATE_COPY.create).disabled).toBe(false);
  });

  it("固定的 Java 高于要求：同样 warn，说明旧版 Forge 与部分 Mod 会报错", async () => {
    await confirmWith(JDK21, "1.5.2", true);
    expect(javaRow().textContent).toBe("将使用固定的 Java 21，此版本需要 Java 8");
    expect(isWarn()).toBe(true);
    expect(dialog().textContent).toContain("设置中固定的 Java 21 高于要求，旧版 Forge 与部分 Mod 将直接报错。创建后，请在实例设置中为此实例单独指定 Java 8。");
  });

  it("要求的主版本本机没有：先下载再到实例设置里指定", async () => {
    await confirmWith(JRE8, "1.20.1");
    expect(javaRow().textContent).toBe("将使用固定的 Java 8，此版本需要 Java 17");
    expect(dialog().textContent).toContain("请先在设置中下载 Java 17，创建后在实例设置中为此实例单独指定。");
    expect(dialog().textContent).not.toContain("将自动下载");
  });

  it("固定的路径已不在扫描结果里：不写已安装，说明启动会失败", async () => {
    await confirmWith("E:\\portable\\jdk-21\\bin\\java.exe", null);
    expect(javaRow().textContent).toBe("将使用固定的默认 Java，但未找到该 Java");
    expect(isWarn()).toBe(true);
    expect(dialog().textContent).toContain("未找到设置中固定的默认 Java，此实例启动时将失败。创建后，请在实例设置中为此实例单独指定 Java 21。");
  });

  it("Java 不符、快照与开局选项并存：只有一条说明块，自上而下是键值表、说明块、快照注记、开局选项、创建后打开", async () => {
    ipc.overrides.set("get_config", () => configDto({ default_java: JRE8 }));
    await mount({ mcVersion: "24w14a" });
    await fillName("快照尝鲜");
    await next();
    click(radio("Fabric"));
    await flush();
    await next();
    await next();
    await next();
    expect(heading().textContent).toBe(CREATE_COPY.confirm.title);
    expect(button(CREATE_COPY.create).disabled).toBe(false);

    const callouts = [...dialog().querySelectorAll('[class*="_callout_"]')];
    expect(callouts.map((el) => el.textContent)).toEqual(["设置中固定的 Java 8 低于要求，此实例启动时将失败。创建后，请在实例设置中为此实例单独指定 Java 21。"]);
    expect([...dialog().querySelectorAll('[class*="_warnNote_"]')].map((el) => el.textContent)).toEqual([CREATE_COPY.confirm.snapshotWarning]);

    const body = dialog().textContent;
    if (body === null) throw new Error("确认步没有内容");
    const order = ["存放位置", "设置中固定的 Java 8",CREATE_COPY.confirm.snapshotWarning, CREATE_COPY.confirm.starter.template, "同时安装 Fabric API", CREATE_COPY.confirm.openAfter].map((part) => body.indexOf(part));
    expect(order).not.toContain(-1);
    expect(order).toEqual([...order].sort((x, y) => x - y));
  });

  it("固定的 Java 与要求一致：照常写已安装与它的发行方，没有提醒", async () => {
    await confirmWith(JDK21, null);
    expect(javaRow().textContent).toBe("Java 21 · 已安装（Eclipse Adoptium）");
    expect(isWarn()).toBe(false);
    expect(dialog().textContent).not.toContain("实例设置中为此实例单独指定");
  });

  const runtime = (path: string, major: number, missing: string[]): JavaInstallationDto => ({
    path,
    version: { major, minor: 0, security: 5, patch: 0, build: 0, raw: `${major}.0.5` },
    is_64bit: true,
    vendor: "Eclipse Adoptium",
    source: "registry",
    missing_files: missing,
  });

  it("要求的主版本只有不完整的：不算本机有，出路写先下载再指定", async () => {
    ipc.overrides.set("detect_java", () => [runtime(JRE8, 8, []), runtime(JDK21, 21, ["lib/modules"])]);
    await confirmWith(JRE8, null);
    expect(javaRow().textContent).toBe("将使用固定的 Java 8，此版本需要 Java 21");
    expect(dialog().textContent).toContain("请先在设置中下载 Java 21，创建后在实例设置中为此实例单独指定。");
  });

  it("固定的 Java 本身不完整但主版本一致：后端照用固定路径，写已安装、不提醒", async () => {
    ipc.overrides.set("detect_java", () => [runtime(JDK21, 21, ["lib/modules"])]);
    await confirmWith(JDK21, null);
    expect(javaRow().textContent).toBe("Java 21 · 已安装（Eclipse Adoptium）");
    expect(isWarn()).toBe(false);
  });
});

describe("新建实例：确认步的开局选项", () => {
  const s = CREATE_COPY.confirm.starter;
  const DAY = 86_400_000;

  /** 开局选项里的一个复选框：按可见标签精确匹配。 */
  function checkbox(label: string): HTMLButtonElement {
    const el = [...dialog().querySelectorAll<HTMLButtonElement>('[role="checkbox"]')].find((b) => b.textContent === label);
    if (el === undefined) throw new Error(`找不到复选框「${label}」`);
    return el;
  }
  const checkboxLabels = () => [...dialog().querySelectorAll<HTMLButtonElement>('[role="checkbox"]')].map((b) => b.textContent);
  const isChecked = (el: HTMLElement) => el.getAttribute("aria-checked") === "true";
  const isBlocked = (el: HTMLElement) => el.getAttribute("aria-disabled") === "true";

  /** 走到 1.21.1 的确认步；loader 为 null 时停在原版。 */
  async function toConfirm(name: string, loader: "Fabric" | "Quilt" | "Forge" | "NeoForge" | null) {
    await mount();
    await fillName(name);
    await next();
    if (loader !== null) {
      click(radio(loader));
      await flush();
      await next();
    }
    await next();
    await next();
    expect(heading().textContent).toBe(CREATE_COPY.confirm.title);
  }

  it("Fabric 默认勾选 Fabric API、不勾性能组合；组合标签只数能装的 4 个；勾上后提交的 starterMods 依次是 5 项", async () => {
    await toConfirm("周末生存", "Fabric");
    expect(checkboxLabels()).toEqual([s.template, "同时安装 Fabric API", "安装性能优化组合（Sodium、Lithium 等 4 个）", CREATE_COPY.confirm.openAfter]);
    const api = checkbox("同时安装 Fabric API");
    const performance = checkbox("安装性能优化组合（Sodium、Lithium 等 4 个）");
    expect([isChecked(api), isBlocked(api)]).toEqual([true, false]);
    expect([isChecked(performance), isBlocked(performance)]).toEqual([false, false]);
    expect(dialog().textContent).toContain("大多数 Fabric Mod 都需要它");
    expect(dialog().textContent).toContain("Sodium、Lithium、FerriteCore、ModernFix");
    expect(dialog().textContent).toContain(s.footnote);

    click(performance);
    expect(isChecked(performance)).toBe(true);
    const spy = vi.spyOn(launcher.actions, "createInstance");
    click(button(CREATE_COPY.create));
    await flush();
    expect(spy).toHaveBeenCalledTimes(1);
    const spec = spy.mock.calls[0][0];
    expect(spec.useTemplate).toBe(false);
    expect(spec.starterMods?.map((m) => [m.projectId, m.modVersionId, m.title])).toEqual([
      ["P7dR8mSH", "fapi-0115", "Fabric API"],
      ["AANobbMI", "sodium-121", "Sodium"],
      ["gvQqBUqZ", "lith-0143", "Lithium"],
      ["uXXizFIs", "fc-702-fabric", "FerriteCore"],
      ["nmDcB62a", "mfix-5194-fabric", "ModernFix"],
    ]);
    expect(spec.starterMods?.map((m) => m.fileSize)).toEqual([2_097_152, 1_048_576, 786_432, 143_360, 696_320]);
    expect(callsOf(ipc, "starter_mods")).toEqual([{ loader: "fabric", mcVersion: "1.21.1" }]);
  });

  it("取消勾选 Fabric API 后只提交性能组合；原版实例没有 API 与性能组合两项，也不查开局 Mod", async () => {
    await toConfirm("轻量", "Fabric");
    click(checkbox("同时安装 Fabric API"));
    click(checkbox("安装性能优化组合（Sodium、Lithium 等 4 个）"));
    const spy = vi.spyOn(launcher.actions, "createInstance");
    click(button(CREATE_COPY.create));
    await flush();
    expect(spy.mock.calls[0][0].starterMods?.map((m) => m.projectId)).toEqual(["AANobbMI", "gvQqBUqZ", "uXXizFIs", "nmDcB62a"]);
    view?.unmount();
    view = undefined;

    resetRecorder(ipc);
    bootOverrides(ipc);
    ipc.overrides.set("install_version", () => deferred<never>().promise);
    await toConfirm("原版", null);
    expect(checkboxLabels()).toEqual([s.template, s.optifine, CREATE_COPY.confirm.openAfter]);
    expect(dialog().textContent).not.toContain(s.footnote);
    expect(callsOf(ipc, "starter_mods")).toEqual([]);
  });

  it("Quilt 显示 QFAPI：1.21.1 没有适配的版本时不勾并说明原因；性能组合只剩 Lithium 一项，缺的写在警示行里", async () => {
    await toConfirm("拼布", "Quilt");
    const api = checkbox("同时安装 QFAPI");
    expect([isChecked(api), isBlocked(api)]).toEqual([false, true]);
    expect(dialog().textContent).toContain("大多数 Quilt Mod 都需要它");
    const performance = checkbox("安装性能优化组合（Lithium）");
    expect([isChecked(performance), isBlocked(performance)]).toEqual([false, false]);
    expect(dialog().textContent).toContain("Sodium、FerriteCore 尚未适配 1.21.1，将不会安装");
    // 禁用原因在键盘聚焦时立即给出，经 aria-describedby 关联到复选框上
    focusByKeyboard(api);
    const tip = document.getElementById(api.getAttribute("aria-describedby") ?? "");
    expect(tip?.textContent).toBe("QFAPI 暂无适配 1.21.1 的版本");
    click(api);
    expect(isChecked(api)).toBe(false);
  });

  it("没有默认设置时「沿用默认设置」禁用并写出原因；有模板时默认勾选，写出取自哪个实例", async () => {
    await toConfirm("无模板", "Fabric");
    const none = checkbox(s.template);
    expect([isChecked(none), isBlocked(none)]).toEqual([false, true]);
    expect(dialog().textContent).toContain("暂无默认设置。可在任一实例的设置中保存为默认设置。");
    click(none);
    expect(isChecked(none)).toBe(false);
    view?.unmount();
    view = undefined;

    ipc.overrides.set("template_info", () => ({
      present: true,
      files: [{ name: "options.txt", size: 2048 }],
      source_instance: "樱花生存",
      saved_at: Date.now() - 3 * DAY,
      enabled: true,
    }));
    // 上一次挂载读到的「没有默认设置」还在缓存里
    resources.clear();
    await toConfirm("有模板", "Fabric");
    const on = checkbox(s.template);
    expect([isChecked(on), isBlocked(on)]).toEqual([true, false]);
    expect(dialog().textContent).toContain("取自「樱花生存」，3 天前保存");
    const spy = vi.spyOn(launcher.actions, "createInstance");
    click(button(CREATE_COPY.create));
    await flush();
    expect(spy.mock.calls[0][0].useTemplate).toBe(true);
    expect(callsOf(ipc, "install_version")[0].useTemplate).toBe(true);
  });

  it("设置里关了新实例沿用默认设置：有模板也禁用不勾，原因点名开关所在的「游戏」分区；创建时不带 useTemplate", async () => {
    ipc.overrides.set("template_info", () => ({ present: true, files: [{ name: "options.txt", size: 2048 }], source_instance: "樱花生存", saved_at: null, enabled: false }));
    await toConfirm("关了沿用", "Fabric");
    const off = checkbox(s.template);
    expect([isChecked(off), isBlocked(off)]).toEqual([false, true]);
    expect(dialog().textContent).toContain("新建实例时沿用默认设置已关闭。可在「设置 · 游戏」中开启。");
    expect(dialog().textContent).not.toContain("取自「樱花生存」");
    click(button(CREATE_COPY.create));
    await flush();
    expect(callsOf(ipc, "install_version")[0].useTemplate).toBe(false);
  });

  it("有模板但新实例按全局策略不隔离（原版正式版）：不勾并说明用不上；手放的模板写来源不明", async () => {
    ipc.overrides.set("template_info", () => ({ present: true, files: [{ name: "servers.dat", size: 512 }], source_instance: null, saved_at: null, enabled: true }));
    await toConfirm("原版", null);
    const shared = checkbox(s.template);
    expect([isChecked(shared), isBlocked(shared)]).toEqual([false, true]);
    expect(dialog().textContent).toContain("此实例与其他未隔离的实例共用 .minecraft 中的设置，无法使用默认设置。");
    click(button(CREATE_COPY.back));
    await flush();
    click(button(CREATE_COPY.back));
    await flush();
    click(radio("Fabric"));
    await flush();
    await next();
    await next();
    await next();
    expect(isChecked(checkbox(s.template))).toBe(true);
    expect(dialog().textContent).toContain("取自数据目录中的默认设置");
  });

  it("开局 Mod 查不到：两项禁用并给出后端原文，说明行有「重试」，重查成功后恢复；创建不受影响", async () => {
    let fail = true;
    ipc.overrides.set("starter_mods", () => {
      if (fail) throw new IpcError("mod_platform_failed", "Modrinth 请求失败: HTTP 503");
      return { loader: "fabric", mc_version: "1.21.1", available: [], missing: [{ group: "api", project_id: "P7dR8mSH", name: "Fabric API", reason: "no_version" }] };
    });
    await toConfirm("断网", "Fabric");
    const api = checkbox("同时安装 Fabric API");
    const performance = checkbox("安装性能优化组合");
    expect([isBlocked(api), isChecked(api), isBlocked(performance), isChecked(performance)]).toEqual([true, false, true, false]);
    expect(dialog().textContent).toContain("无法查询可安装的版本：Modrinth 请求失败: HTTP 503");
    expect(button(CREATE_COPY.create).disabled).toBe(false);

    fail = false;
    click(button(CREATE_COPY.retry, dialog()));
    await flush();
    expect(callsOf(ipc, "starter_mods")).toHaveLength(2);
    expect(dialog().textContent).not.toContain("无法查询可安装的版本");
    // 这个版本一项都装不了：两项仍禁用，原因换成缺版本
    expect(isBlocked(checkbox("同时安装 Fabric API"))).toBe(true);
    expect(isBlocked(checkbox("安装性能优化组合"))).toBe(true);
  });

  it("原版与 Forge 多一项 OptiFine：默认不勾，说明写出要装的那一版；勾上后提交它的版本号，Forge 时按所选 Forge 查并写明放进 mods", async () => {
    await toConfirm("光影", null);
    const optifine = checkbox(s.optifine);
    expect([isChecked(optifine), isBlocked(optifine)]).toEqual([false, false]);
    expect(dialog().textContent).toContain("将安装 OptiFine HD U J1");
    expect(callsOf(ipc, "list_optifine_builds")).toEqual([{ mcVersion: "1.21.1", loader: null, loaderVersion: null }]);
    click(optifine);
    expect(isChecked(optifine)).toBe(true);
    const spy = vi.spyOn(launcher.actions, "createInstance");
    click(button(CREATE_COPY.create));
    await flush();
    expect(spy.mock.calls[0][0].optifine).toBe("HD_U_J1");
    view?.unmount();
    view = undefined;

    resetRecorder(ipc);
    bootOverrides(ipc);
    ipc.overrides.set("install_version", () => deferred<never>().promise);
    await toConfirm("锻造光影", "Forge");
    expect(isBlocked(checkbox(s.optifine))).toBe(false);
    expect(dialog().textContent).toContain("将安装 OptiFine HD U J1，作为 Mod 放入 mods 文件夹");
    // 停在原版的前几步已经按原版查过一次；到了确认步按所选的 Forge 版本查
    expect(callsOf(ipc, "list_optifine_builds").at(-1)).toEqual({ mcVersion: "1.21.1", loader: "forge", loaderVersion: "52.0.20" });
  });

  it("NeoForge 与 Forge 一样能同时安装 OptiFine：按所选 NeoForge 版本查，勾上后提交它的版本号；不支持时写出原因", async () => {
    ipc.overrides.set("install_version", () => deferred<never>().promise);
    ipc.overrides.set("list_optifine_builds", () => [{ edition: "HD_U_K3", loader_fit: "fits" }]);
    await toConfirm("新锻造光影", "NeoForge");
    expect(callsOf(ipc, "list_optifine_builds").at(-1)).toEqual({ mcVersion: "1.21.1", loader: "neoforge", loaderVersion: "21.1.77" });
    expect(dialog().textContent).toContain("将安装 OptiFine HD U K3，作为 Mod 放入 mods 文件夹");
    click(checkbox(s.optifine));
    click(button(CREATE_COPY.create));
    await flush();
    expect(callsOf(ipc, "install_version").at(-1)).toMatchObject({ loader: "neoforge", loaderVersion: "21.1.77", optifine: "HD_U_K3" });
    view?.unmount();
    view = undefined;

    resetRecorder(ipc);
    bootOverrides(ipc);
    await toConfirm("新锻造", "NeoForge");
    expect(isBlocked(checkbox(s.optifine))).toBe(true);
    expect(dialog().textContent).toContain("适配 1.21.1 的 OptiFine 不支持与 NeoForge 一起安装");
  });

  it("OptiFine 用不上时不勾并写出原因：都要更新的加载器版本时点名所选的版本；Fabric 没有这一项", async () => {
    ipc.overrides.set("list_optifine_builds", () => [{ edition: "HD_U_J1", loader_fit: "needs_newer" }]);
    await toConfirm("旧锻造", "Forge");
    const optifine = checkbox(s.optifine);
    expect([isChecked(optifine), isBlocked(optifine)]).toEqual([false, true]);
    expect(dialog().textContent).toContain("OptiFine 不支持 Forge 52.0.20。请在「加载器版本」一步选择更新的版本");
    click(optifine);
    expect(isChecked(optifine)).toBe(false);
    view?.unmount();
    view = undefined;

    resetRecorder(ipc);
    bootOverrides(ipc);
    await toConfirm("织布", "Fabric");
    expect(checkboxLabels()).not.toContain(s.optifine);
  });
});

describe("新建实例：占位与换态", () => {
  const live = (selector: string) => [...dialog().querySelectorAll<HTMLElement>(selector)].filter((el) => el.closest("[inert]") === null);

  it("底栏：「上一步」第 2 步起才在；主按钮从头到尾是同一个按钮，底栏里不垫隐形的按钮", async () => {
    await mount();
    expect(() => button(CREATE_COPY.back)).toThrow();
    const primary = button(CREATE_COPY.next);
    expect(dialog().querySelectorAll('[class*="_footActions_"] button[data-variant="primary"]')).toHaveLength(1);
    expect(dialog().querySelector('[class*="_footActions_"] [inert]')).toBeNull();

    await fillName("周末生存");
    expect(button(CREATE_COPY.back).closest('[class*="_footActions_"]')).not.toBeNull();
    await next();
    await next();
    await next();
    // 进确认步换成创建，仍是同一个按钮：聚焦着的按钮不丢焦点
    expect(button(CREATE_COPY.create)).toBe(primary);

    click(stepButton("名称"));
    await flush();
    expect(subtitle()).toBe("第 1 步，共 5 步 · 名称");
    expect(() => button(CREATE_COPY.back)).toThrow();
    expect(button(CREATE_COPY.next)).toBe(primary);
  });

  it("主按钮的三条文案各一层叠着，换步、创建中只换当前层；前置图标位常驻，进出确认步只换它的显隐", async () => {
    await mount();
    const primary = button(CREATE_COPY.next);
    // 每层：[看得见的文字, 是否当前, aria-hidden, 层里有没有图标]
    const faces = () =>
      [...primary.querySelectorAll<HTMLElement>('[class*="_primaryFace_"]')].map((face) => [
        (face.querySelector("[data-current]") ?? face).textContent,
        face.hasAttribute("data-current"),
        face.getAttribute("aria-hidden"),
        face.querySelector("svg") !== null,
      ]);
    const glyphs = () => [...primary.querySelectorAll("[data-glyph]:not([data-leaving])")].map((g) => g.getAttribute("data-glyph"));
    const onNext = [
      [CREATE_COPY.next, true, null, true],
      [CREATE_COPY.create, false, "true", false],
      [CREATE_COPY.creating, false, "true", false],
    ];
    const onCreate = [
      [CREATE_COPY.next, false, "true", true],
      [CREATE_COPY.create, true, null, false],
      [CREATE_COPY.creating, false, "true", false],
    ];
    expect(primary.dataset.face).toBe("next");
    expect(faces()).toEqual(onNext);
    // 下载图标在「下一步」时也挂着（样式表让它透明）：进出确认步按钮不变宽，图标淡入淡出而不是一帧出没
    expect(glyphs()).toEqual(["download"]);

    await fillName("周末生存");
    await next();
    await next();
    await next();
    expect(subtitle()).toBe("第 5 步，共 5 步 · 确认");
    expect(primary.dataset.face).toBe("create");
    expect(faces()).toEqual(onCreate);
    expect(glyphs()).toEqual(["download"]);

    const attempt = deferred<string>();
    vi.spyOn(launcher.actions, "createInstance").mockReturnValueOnce(attempt.promise);
    click(primary);
    await flush();
    expect(primary.getAttribute("aria-busy")).toBe("true");
    expect(visibleText(primary)).toBe(CREATE_COPY.creating);
    expect(faces()).toEqual([
      [CREATE_COPY.next, false, "true", true],
      [CREATE_COPY.create, false, "true", false],
      [CREATE_COPY.creating, true, null, false],
    ]);
    expect(glyphs()).toEqual(["spinner"]);

    await act(async () => {
      attempt.reject(new Error("磁盘空间不足"));
      await settle();
      await vi.advanceTimersByTimeAsync(600);
    });
    expect(primary.getAttribute("aria-busy")).toBeNull();
    expect(faces()).toEqual(onCreate);
    expect(glyphs()).toEqual(["download"]);

    click(stepButton("名称"));
    await flush();
    expect(button(CREATE_COPY.next)).toBe(primary);
    expect(primary.dataset.face).toBe("next");
    expect(faces()).toEqual(onNext);
    expect(glyphs()).toEqual(["download"]);
  });

  it("底栏按钮行的让位走 morph：起步时刻钉在提交那一刻，「上一步」的入场延迟按同一条弹簧、同一个时钟算", async () => {
    await mount();
    const actions = dialog().querySelector('[class*="_footActions_"]');
    if (actions === null) throw new Error("底栏没有按钮行");
    expect(reflowSprings.get(actions)).toBe("morph");
  });

  describe("底栏：「上一步」出没时与「取消」不叠着画", () => {
    /** 「上一步」所在的那一格（按钮外包的那层），不在时为 null。 */
    const backItem = () => [...dialog().querySelectorAll<HTMLElement>('[class*="_footActions_"] > [class*="_footItem_"]')].find((item) => item.textContent === CREATE_COPY.back) ?? null;

    it("插进来时先保持透明，「取消」沿 morph 滑出这一格之前一帧也不显出来，之后淡入到不透明", async () => {
      await mount();
      setInput(nameInput(), "周末生存");
      click(button(CREATE_COPY.next));
      const item = backItem();
      if (item === null) throw new Error("换到第 2 步后底栏没有「上一步」");
      // 这一格是「上一步」的宽加一个间距（默认字号下约 95 + 10 px）：「取消」离终点还超过一个间距时，它还压在这一格上
      const gap = 10;
      const width = 95;
      let clearMs = 0;
      while (springAt("morph", 1, 0, clearMs / 1000).x > gap / (width + gap)) clearMs += 1;
      const opacities: number[] = [];
      for (let t = 16; t <= clearMs; t += 16) {
        await act(async () => {
          await vi.advanceTimersByTimeAsync(16);
        });
        opacities.push(Number(item.style.opacity));
      }
      expect(opacities.length).toBeGreaterThan(8);
      expect(opacities).toEqual(opacities.map(() => 0));
      await flush();
      expect(item.style.opacity).toBe("1");
      expect(item.isConnected).toBe(true);
    });

    // 「取消」的让位传 morph，起步钉在提交后的微任务里；淡入要按同一个时钟排，等首帧画出再计时的话，提交越长落后越多
    it("淡入从插进来那次提交起算：「取消」离终点只剩这一格的 1/20 时起步，不等首帧画出再晚一截", async () => {
      await mount();
      setInput(nameInput(), "周末生存");
      click(button(CREATE_COPY.next));
      const committedAt = performance.now();
      const item = backItem();
      if (item === null) throw new Error("换到第 2 步后底栏没有「上一步」");
      let enterMs = 0;
      while (springAt("morph", 1, 0, enterMs / 1000).x > 1 / 20) enterMs += 1;
      let startedAfter: number | null = null;
      while (startedAfter === null) {
        if (performance.now() - committedAt > enterMs + 200) throw new Error("「上一步」一直没开始淡入");
        await stepFrames(1);
        if (Number(item.style.opacity) > 0) startedAfter = performance.now() - committedAt;
      }
      expect(startedAfter).toBeGreaterThan(enterMs);
      // 到点之后的头一帧就在淡入；等首帧画出的话要再晚放行之前的一两帧
      expect(startedAfter).toBeLessThanOrEqual(enterMs + 16);
    });

    it("减少动画：「取消」一步换到新位置，「上一步」不用等，当场淡入", async () => {
      await mount(null, { ...DEFAULT_APPEARANCE, reduceMotion: true });
      setInput(nameInput(), "周末生存");
      click(button(CREATE_COPY.next));
      const item = backItem();
      if (item === null) throw new Error("换到第 2 步后底栏没有「上一步」");
      await act(async () => {
        await vi.advanceTimersByTimeAsync((fade.in.duration * 1000) / 2);
      });
      expect(Number(item.style.opacity)).toBeGreaterThan(0.5);
      await flush();
      expect(item.style.opacity).toBe("1");
    });

    it("退场时留在布局里淡完才拿掉：不先抽出布局，「取消」等它淡完才滑回来", async () => {
      await mount();
      await fillName("周末生存");
      const item = backItem();
      if (item === null) throw new Error("第 2 步的底栏没有「上一步」");
      // jsdom 不做布局：给它一个尺寸，抽出布局（popLayout）才认得出它
      item.style.width = "95px";
      item.style.height = "36px";
      click(button(CREATE_COPY.back));
      expect(subtitle()).toBe("第 1 步，共 5 步 · 名称");
      // 退场中点不到、聚焦不到
      expect(item.hasAttribute("inert")).toBe(true);
      const seen: { popped: boolean; opacity: number }[] = [];
      while (item.isConnected) {
        if (seen.length > 60) throw new Error("「上一步」的退场一直没播完");
        seen.push({ popped: item.hasAttribute("data-motion-pop-id"), opacity: Number(item.style.opacity) });
        await act(async () => {
          await vi.advanceTimersByTimeAsync(16);
        });
      }
      expect(seen.length).toBeGreaterThan(3);
      expect(seen.filter((s) => s.popped)).toEqual([]);
      // 一路淡下去，拿掉时已经全透明
      expect(seen.map((s) => s.opacity)).toEqual(seen.map((s) => s.opacity).sort((a, b) => b - a));
      expect(item.style.opacity).toBe("0");
      expect(backItem()).toBeNull();
    });

    /** 最长连续几帧不透明度一点没动。 */
    const longestStall = (opacities: readonly number[]) => {
      let run = 0;
      let longest = 0;
      for (let i = 1; i < opacities.length; i++) {
        run = opacities[i] === opacities[i - 1] ? run + 1 : 0;
        longest = Math.max(longest, run);
      }
      return longest;
    };

    it("退场途中被拉回：「取消」一直没动，不再等它让位，从淡出到半路的不透明度直接回到 1，中途不停住", async () => {
      await mount();
      await fillName("周末生存");
      const item = backItem();
      if (item === null) throw new Error("第 2 步的底栏没有「上一步」");
      expect(item.style.opacity).toBe("1");
      click(button(CREATE_COPY.back));
      expect(item.hasAttribute("inert")).toBe(true);
      await stepFrames(4);
      const left = Number(item.style.opacity);
      expect(left).toBeGreaterThan(0);
      expect(left).toBeLessThan(1);

      click(button(CREATE_COPY.next));
      expect(subtitle()).toBe(CREATE_COPY.subtitle(2, 5, "version"));
      // 拉回的是退场中的那一格，不是重新插进来的一格
      expect(backItem()).toBe(item);
      expect(item.hasAttribute("inert")).toBe(false);
      const opacities = [left];
      while (opacities.at(-1) !== 1) {
        if (opacities.length > 60) throw new Error("「上一步」被拉回后一直没回到不透明");
        await stepFrames(1);
        opacities.push(Number(item.style.opacity));
      }
      expect(opacities).toEqual([...opacities].sort((a, b) => a - b));
      expect(longestStall(opacities)).toBeLessThanOrEqual(1);
      // 一段淡入的时长就回到 1，不先停着等一个入场延迟
      expect(opacities.length - 1).toBeLessThanOrEqual(Math.ceil((fade.in.duration * 1000) / 16) + 1);
    });

    it("插进来还没开始淡入就退场：当场拿掉，再点下一步是新插进来的一格，照旧等「取消」滑出这一格才显出来", async () => {
      await mount();
      setInput(nameInput(), "周末生存");
      click(button(CREATE_COPY.next));
      const first = backItem();
      if (first === null) throw new Error("换到第 2 步后底栏没有「上一步」");
      await stepFrames(4);
      expect(first.style.opacity).toBe("0");
      click(stepButton("名称"));
      // 不透明度与缩放都已在退场的终点上，没有可播的退场：不会留下来等着被拉回、跳过入场的等待
      await stepFrames(3);
      expect(first.isConnected).toBe(false);

      click(button(CREATE_COPY.next));
      const item = backItem();
      if (item === null) throw new Error("回到第 2 步后底栏没有「上一步」");
      expect(item).not.toBe(first);
      // 与第一条同一个口径：「取消」离终点还超过一个间距时，它还压在这一格上
      let clearMs = 0;
      while (springAt("morph", 1, 0, clearMs / 1000).x > 10 / (95 + 10)) clearMs += 1;
      const opacities: number[] = [];
      for (let t = 16; t <= clearMs; t += 16) {
        await stepFrames(1);
        opacities.push(Number(item.style.opacity));
      }
      expect(opacities.length).toBeGreaterThan(8);
      expect(opacities).toEqual(opacities.map(() => 0));
      await flush();
      expect(item.style.opacity).toBe("1");
    });
  });

  it("底栏提示：三句叠在同一格，名称为空时要求输入名称、能用了才提示 Enter、之后各步说明 Esc；名称不能用时都不显示", async () => {
    await mount();
    const lines = () => [...dialog().querySelectorAll('[class*="_footHintLine_"]')].map((el) => [el.textContent, el.hasAttribute("data-current"), el.getAttribute("aria-hidden")]);
    const showing = (current: string | null) => ["输入名称后继续", "按Enter继续", CREATE_COPY.hintEsc].map((line) => [line, line === current, line === current ? null : "true"]);
    expect(lines()).toEqual(showing("输入名称后继续"));
    setInput(nameInput(), "   ");
    expect(lines()).toEqual(showing("输入名称后继续"));
    // 重名：原因写在输入框下，按 Enter 前进不了
    setInput(nameInput(), "生存");
    expect(lines()).toEqual(showing(null));
    setInput(nameInput(), "周末生存");
    expect(lines()).toEqual(showing("按Enter继续"));
    await next();
    expect(lines()).toEqual(showing(CREATE_COPY.hintEsc));
  });

  it("名称为空按 Enter：不前进，输入框抖一次后归位", async () => {
    await mount();
    const shaker = nameInput().closest<HTMLElement>("[data-shaker]");
    if (shaker === null) throw new Error("名称输入框外面没有抖动层");
    keydown(nameInput(), "Enter");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(80);
    });
    expect(subtitle()).toBe("第 1 步，共 5 步 · 名称");
    expect(shaker.style.transform).toMatch(/translateX\(-?[1-9]/);
    await flush();
    expect(shaker.style.transform).toBe("none");
  });

  it("版本清单没到：前 300 ms 骨架只占位不可见，计数槽透明占位；之后骨架出现，读屏在骨架层外听到正在读取", async () => {
    const manifest = deferred<ManifestDto>();
    ipc.overrides.set("list_manifest", () => manifest.promise);
    await mount();
    setInput(nameInput(), "慢");
    click(button(CREATE_COPY.next));
    await act(async () => {
      await settle();
      await vi.advanceTimersByTimeAsync(100);
    });
    expect(subtitle()).toBe("第 2 步，共 5 步 · 游戏版本");
    const skeleton = () => {
      const el = dialog().querySelector('[aria-busy="true"] > [aria-hidden="true"]');
      if (el === null) throw new Error("版本步没有骨架层");
      return el;
    };
    const status = () => {
      const el = dialog().querySelector('[role="status"]');
      if (el === null) throw new Error("版本步没有读取状态的播报区");
      return el;
    };
    expect(skeleton().hasAttribute("data-pending")).toBe(true);
    expect(skeleton().querySelectorAll('[class*="_skeletonRow_"]')).toHaveLength(6);
    // 骨架层对读屏隐藏，层里的名称读不到：不挂失效的 aria-label，说明放在层外
    expect(skeleton().querySelector("[aria-label]")).toBeNull();
    expect(status().closest('[aria-hidden="true"]')).toBeNull();
    expect(status().textContent).toBe("");
    const count = dialog().querySelector('[class*="_filterCount_"]');
    expect(count?.hasAttribute("data-pending")).toBe(true);
    expect(count?.getAttribute("aria-hidden")).toBe("true");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(skeleton().hasAttribute("data-pending")).toBe(false);
    expect(status().textContent).toBe(CREATE_COPY.version.loadingLabel);

    await act(async () => {
      manifest.resolve(await mockInvoke<ManifestDto>("list_manifest"));
      await settle();
      await vi.advanceTimersByTimeAsync(600);
    });
    expect(radios().length).toBeGreaterThan(0);
    expect(status().textContent).toBe("");
  });

  it("加载器版本没到：前 300 ms 读屏什么也听不到，骨架出现时在骨架层外听到正在读取，版本到了清空", async () => {
    let release: () => void = () => undefined;
    ipc.overrides.set("list_loader_versions", (args) => new Promise((resolve) => (release = () => resolve(mockInvoke("list_loader_versions", args)))));
    await mount();
    await fillName("慢加载器");
    await next();
    click(radio("Fabric"));
    await flush();
    click(button(CREATE_COPY.next));
    await act(async () => {
      await settle();
      await vi.advanceTimersByTimeAsync(100);
    });
    expect(subtitle()).toBe("第 4 步，共 6 步 · 加载器版本");
    // 这一步只有一个播报区，且不在对读屏隐藏的骨架层里
    const status = () => {
      const found = presentAll<HTMLElement>('[role="status"]');
      expect(found).toHaveLength(1);
      expect(found[0].closest('[aria-hidden="true"]')).toBeNull();
      return found[0];
    };
    expect(status().textContent).toBe("");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(status().textContent).toBe(CREATE_COPY.loaderVersion.loadingLabel);

    await act(async () => {
      release();
      await settle();
      await vi.advanceTimersByTimeAsync(600);
    });
    expect(checkedRadio()?.textContent).toContain("Fabric 0.16.10");
    expect(status().textContent).toBe("");
  });

  it("离线缓存的版本列表：计数只写条数，离线说明在列表下面另起一行", async () => {
    const since = Date.now() - 3 * 86_400_000;
    ipc.overrides.set("list_manifest", async () => ({ ...(await mockInvoke<ManifestDto>("list_manifest")), stale_since: since }));
    await mount();
    await fillName("离线");
    const count = dialog().querySelector('[class*="_filterCount_"]');
    expect(count?.textContent).toBe("共 5 个版本");
    expect(count?.hasAttribute("data-pending")).toBe(false);
    expect(live('[class*="_listNote_"]').map((el) => el.textContent)).toEqual([CREATE_COPY.version.stale(since, Date.now())]);
  });

  const versionList = () => {
    const el = dialog().querySelector<HTMLElement>(`[role="radiogroup"][aria-label="${CREATE_COPY.version.listLabel}"]`);
    if (el === null) throw new Error("版本步没有列表");
    return el;
  };
  const versionSearch = () => {
    const el = dialog().querySelector<HTMLInputElement>(`input[aria-label="${CREATE_COPY.version.search}"]`);
    if (el === null) throw new Error("版本步没有搜索框");
    return el;
  };

  it("换筛选、进出的行不多：列表不整个重新淡入，只有新来的行淡入并从略小处落到位，留下的行由让位接住", async () => {
    const calls = stubButtonAnimations();
    await mount();
    await fillName("筛选");
    expect(reflowed.has(versionList())).toBe(true);
    const kept = radios();
    expect(kept).toHaveLength(5);

    click(button(CREATE_COPY.version.snapshots));
    const entered = radio("24w14a");
    expect(versionList().style.opacity).toBe("");
    expect(versionList().hasAttribute("data-reflow-paused")).toBe(false);
    expect(calls.map((c) => c.el)).toEqual([entered, entered]);
    expect(calls[0].keyframes).toEqual([{ opacity: 0 }, { opacity: 1 }]);
    expect(calls[1].keyframes[0]).toEqual({ scale: "0.98" });
    expect(calls[1].keyframes.at(-1)).toEqual({ scale: "1" });
    // 留下的行还是原来的节点，不跟着闪
    expect(radios().filter((r) => r !== entered)).toEqual(kept);

    // 搜索收窄：删掉的行直接离开，留下的行不重播入场，列表也不重新淡入
    calls.length = 0;
    setInput(versionSearch(), "1.2");
    expect(radios().map((r) => r.textContent?.match(/^[\w.]+/)?.[0])).toEqual(["1.21.1", "1.21", "1.20.1"]);
    expect(versionList().style.opacity).toBe("");
    expect(calls).toEqual([]);
    await flush();
    expect(versionList().style.opacity).toBe("");
  });

  it("减少动画：新来的行只淡入，不缩放", async () => {
    const calls = stubButtonAnimations();
    await mount(null, { ...DEFAULT_APPEARANCE, reduceMotion: true });
    await fillName("筛选");
    click(button(CREATE_COPY.version.snapshots));
    expect(calls.map((c) => c.keyframes)).toEqual([[{ opacity: 0 }, { opacity: 1 }]]);
  });

  it("一次进出超过 40 行算换了一批：整个列表从透明淡入一次，这一批不让位、也不逐行入场", async () => {
    ipc.overrides.set("list_manifest", async () => {
      const base = await mockInvoke<ManifestDto>("list_manifest");
      const snapshot = base.versions.find((v) => v.release_type === "snapshot");
      if (snapshot === undefined) throw new Error("模拟版本清单里没有快照");
      const snapshots = Array.from({ length: 41 }, (_, i) => ({ ...snapshot, id: `25w${10 + i}a` }));
      return { ...base, versions: [...base.versions, ...snapshots] };
    });
    const calls = stubButtonAnimations();
    await mount();
    await fillName("筛选");
    expect(radios()).toHaveLength(5);

    click(button(CREATE_COPY.version.snapshots));
    expect(radios()).toHaveLength(47);
    // 透明度在提交时就压到 0；暂停开关与这一批增删同一次提交打开，下一帧关上
    expect(versionList().style.opacity).toBe("0");
    expect(versionList().hasAttribute("data-reflow-paused")).toBe(true);
    expect(calls).toEqual([]);
    await flush();
    expect(versionList().style.opacity).toBe("1");
    expect(versionList().hasAttribute("data-reflow-paused")).toBe(false);

    // 关回去：一次走掉 42 行，同样整批换上
    click(button(CREATE_COPY.version.snapshots));
    expect(radios()).toHaveLength(5);
    expect(versionList().style.opacity).toBe("0");
    expect(versionList().hasAttribute("data-reflow-paused")).toBe(true);
    await flush();
    expect(versionList().style.opacity).toBe("1");
    expect(calls).toEqual([]);
  });

  it("开局脚注常驻占位：两项都不勾时只是隐藏，勾上一项又显示", async () => {
    await mount();
    await fillName("脚注");
    await next();
    click(radio("Fabric"));
    await flush();
    await next();
    await next();
    await next();
    const note = () => {
      const el = [...dialog().querySelectorAll("p")].find((p) => p.textContent === CREATE_COPY.confirm.starter.footnote);
      if (el === undefined) throw new Error("确认步没有开局脚注");
      return el;
    };
    expect(note().getAttribute("aria-hidden")).toBeNull();
    const api = [...dialog().querySelectorAll<HTMLButtonElement>('[role="checkbox"]')].find((b) => b.textContent === "同时安装 Fabric API");
    if (api === undefined) throw new Error("确认步没有 Fabric API 一项");
    click(api);
    expect(note().getAttribute("aria-hidden")).toBe("true");
    expect(note().hasAttribute("data-hidden")).toBe(true);
    click(api);
    expect(note().hasAttribute("data-hidden")).toBe(false);
  });

  it("左栏：当前步的底色是同一块滑块；走过的步骤圆点换成勾号；预览卡不是悬停宿主", async () => {
    await mount();
    const marks = () => dialog().querySelectorAll('ol > [class*="_stepMark_"]');
    expect(marks()).toHaveLength(1);
    const mark = marks()[0];
    expect(mark.getAttribute("aria-hidden")).toBe("true");
    expect(stepButton("名称").querySelector("[data-glyph]:not([data-leaving])")?.getAttribute("data-glyph")).toBe("n1");
    await fillName("左栏");
    expect(marks()).toHaveLength(1);
    expect(marks()[0]).toBe(mark);
    expect(stepButton("名称").querySelector("[data-glyph]:not([data-leaving])")?.getAttribute("data-glyph")).toBe("check");
    expect(dialog().querySelector("aside [data-sk-hover-host]")).toBeNull();
  });

  describe("左栏：当前步底色的滑块换行", () => {
    interface MarkCall {
      el: Element;
      frames: Keyframe[];
      options: KeyframeAnimationOptions;
      animation: Animation;
    }
    /** 滑块是 li：jsdom 没有 animate，只在 li 上装记录用的替身（装到 Element 上会让 framer-motion 改走 Web Animations），afterEach 里拆掉。 */
    function stubMarkAnimations(): MarkCall[] {
      const calls: MarkCall[] = [];
      const animate = fakeAnimate<HTMLLIElement>();
      Object.defineProperty(HTMLLIElement.prototype, "animate", {
        configurable: true,
        value(this: HTMLLIElement, frames: Keyframe[], options: KeyframeAnimationOptions) {
          const animation = animate.call(this, frames, options) as unknown as Animation;
          calls.push({ el: this, frames, options, animation });
          return animation;
        },
      });
      return calls;
    }
    const mark = () => {
      const el = dialog().querySelector<HTMLElement>('ol > [class*="_stepMark_"]');
      if (el === null) throw new Error("步骤导航里没有当前步的滑块");
      return el;
    };
    /** 给这一步的那一行一个随机的位置（jsdom 不做布局），返回它。 */
    const placeRow = (label: string) => {
      const top = 50 + Math.floor(Math.random() * 300);
      const item = stepButton(label).closest("li");
      if (item === null) throw new Error(`「${label}」不在列表项里`);
      Object.defineProperty(item, "offsetTop", { configurable: true, value: top });
      return top;
    };
    const fadesOf = (calls: MarkCall[]) => calls.filter((c) => c.el === mark() && "opacity" in c.frames[0]);
    const slidesOf = (calls: MarkCall[]) => calls.filter((c) => c.el === mark() && "translate" in c.frames[0]);

    afterEach(() => {
      Reflect.deleteProperty(HTMLLIElement.prototype, "animate");
    });

    it("减少动画：换步时一步换到新的一行，在那里从透明淡入，不滑；打开时直接摆好、不淡", async () => {
      const calls = stubMarkAnimations();
      await mount(null, { ...DEFAULT_APPEARANCE, reduceMotion: true });
      expect(fadesOf(calls)).toEqual([]);
      const top = placeRow("游戏版本");
      await fillName("减少动画");
      expect(mark().style.translate).toBe(`0px ${top}px`);
      expect(slidesOf(calls)).toEqual([]);
      const fades = fadesOf(calls);
      expect(fades).toHaveLength(1);
      expect(fades[0].frames).toEqual([{ opacity: 0 }, { opacity: 1 }]);
      // 时长与曲线照搬 fade.in
      expect(fades[0].options.duration).toBe(fade.in.duration * 1000);
      expect(fades[0].options.easing).toContain(`(${fade.in.ease.join(", ")})`);
    });

    it("减少动画下淡入还没播完又换步：上一段停掉，新的一段从透明起，滑块落在最后那一步上", async () => {
      const calls = stubMarkAnimations();
      await mount(null, { ...DEFAULT_APPEARANCE, reduceMotion: true });
      setInput(nameInput(), "连换两步");
      keydown(nameInput(), "Enter");
      const first = fadesOf(calls);
      expect(first).toHaveLength(1);
      const top = placeRow("名称");
      click(stepButton("名称"));
      const fades = fadesOf(calls);
      expect(fades).toHaveLength(2);
      expect(first[0].animation.playState).toBe("idle");
      expect(fades[1].animation.playState).toBe("running");
      expect(mark().style.translate).toBe(`0px ${top}px`);
      await flush();
    });

    it("不减少动画：沿弹簧滑到新的一行，不淡", async () => {
      const calls = stubMarkAnimations();
      await mount();
      const top = placeRow("游戏版本");
      await fillName("滑过去");
      expect(mark().style.translate).toBe(`0px ${top}px`);
      const slides = slidesOf(calls);
      expect(slides).toHaveLength(1);
      expect(slides[0].frames.at(0)).toEqual({ translate: "0px 0px" });
      expect(slides[0].frames.at(-1)).toEqual({ translate: `0px ${top}px` });
      expect(fadesOf(calls)).toEqual([]);
    });
  });

  it("左栏：步骤有了值才多出的那一行淡入；每一行挂着让位，值行出没时标签的上下移由它接住", async () => {
    await mount();
    for (const label of ["名称", "游戏版本", "加载器", "加载器版本", "外观", "确认"]) expect(reflowSprings.get(stepButton(label))).toBe("settle");
    const value = () => stepButton("名称").querySelector<HTMLElement>('[class*="_stepValue_"]:not([inert])');
    expect(value()).toBeNull();
    setInput(nameInput(), "取值");
    expect(value()?.textContent).toBe("取值");
    expect(value()?.style.opacity).toBe("0");
    // 淡入等这一行画出第一帧才起步：放行是 rAF 之后那个任务里的一次状态更新，推进它的 act 收尾时才提交，
    // 所以淡入要到下一段推进里才走
    await flush();
    await flush();
    expect(value()?.style.opacity).toBe("1");
    // 同一行换值只换字，不重播淡入
    setInput(nameInput(), "取值二");
    expect(value()?.textContent).toBe("取值二");
    expect(value()?.style.opacity).toBe("1");
  });

  it("外观步：换上来的那一次只挂色样与方块，卡面底纹在之后补上，补在定高的画面格里", async () => {
    await mount();
    await fillName("外观");
    await next();
    await next();
    expect(subtitle()).toBe("第 4 步，共 5 步 · 外观");
    // 色样的卡面第一次渲染时，16 个色样连同各自的方块已经挂在文档里
    expect(swatchCoverRenders.length).toBeGreaterThan(0);
    expect(swatchCoverRenders[0]).toEqual({ swatches: 16, blocks: 16 });
    const swatches = presentAll<HTMLElement>('[role="radio"][class*="_swatch_"]');
    expect(swatches).toHaveLength(16);
    for (const swatch of swatches) {
      const art = swatch.querySelector<HTMLElement>('[class*="_swatchArt_"]');
      if (art === null) throw new Error("色样没有画面格");
      expect(art.style.height).toBe("48px");
      expect(art.querySelector('[data-source="art"]')).not.toBeNull();
      expect(art.querySelector('[data-sk-art="iso"]')).not.toBeNull();
    }
  });

  it.each([
    ["常规动效", false],
    ["减少动画", true],
  ])("外观步（%s）：卡面底纹等这一步入场播完才补上，补卡面那次提交不落在入场途中", async (_, reduceMotion) => {
    await mount(null, { ...DEFAULT_APPEARANCE, reduceMotion });
    await fillName("外观");
    await next();
    click(button(CREATE_COPY.next));
    // 入场（滑入加淡入、减少动画时只有淡入）都要 200 ms 以上：100 ms 时还在途中
    await act(async () => {
      await vi.advanceTimersByTimeAsync(100);
    });
    expect(subtitle()).toBe("第 4 步，共 5 步 · 外观");
    const pane = heading().closest<HTMLElement>('[class*="_pane_"]');
    if (pane === null) throw new Error("外观步不在步骤容器里");
    expect(Number(pane.style.opacity)).toBeLessThan(1);
    expect(presentAll('[role="radio"][class*="_swatch_"]')).toHaveLength(16);
    expect(swatchCoverRenders).toEqual([]);
    expect(presentAll('[class*="_swatchCover_"]')).toEqual([]);
    await flush();
    expect(pane.style.opacity).toBe("1");
    expect(swatchCoverRenders.length).toBeGreaterThan(0);
    expect(presentAll('[class*="_swatchCover_"]')).toHaveLength(16);
  });

  it("预览卡的版本行常驻：清单没到时空着占一行，到了填上版本", async () => {
    const manifest = deferred<ManifestDto>();
    ipc.overrides.set("list_manifest", () => manifest.promise);
    await mount();
    const meta = () => {
      const el = dialog().querySelector('aside [class*="_previewMeta_"]');
      if (el === null) throw new Error("预览卡没有版本行");
      return el;
    };
    expect(meta().hasAttribute("data-pending")).toBe(true);
    expect(meta().textContent).toBe("");
    await act(async () => {
      manifest.resolve(await mockInvoke<ManifestDto>("list_manifest"));
      await settle();
      await vi.advanceTimersByTimeAsync(600);
    });
    expect(meta().hasAttribute("data-pending")).toBe(false);
    expect(meta().textContent).toBe("1.21.1 · 原版");
  });
});

describe("新建实例：关闭", () => {
  it("只填了名称：取消直接关闭", async () => {
    await mount();
    setInput(nameInput(), "周末生存");
    click(button(CREATE_COPY.cancel));
    await flush();
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("填过两项以上：先确认放弃，「继续填写」留在流程里", async () => {
    await mount();
    await fillName("周末生存");
    click(radio("1.20.1"));
    await flush();
    click(button(CREATE_COPY.cancel));
    await flush();
    expect(document.body.textContent).toContain(CREATE_COPY.discard.title);
    click(button(CREATE_COPY.discard.cancel));
    await flush();
    expect(onClose).not.toHaveBeenCalled();
    click(button(CREATE_COPY.cancel));
    await flush();
    click(button(CREATE_COPY.discard.confirm));
    await flush();
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
