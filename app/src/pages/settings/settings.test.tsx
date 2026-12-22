// @vitest-environment jsdom
// @module-tag heavy-page
import { act, memo } from "react";
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { ART_DOWNLOAD_COPY } from "../../copy/cover";
import { REVOCATION_COPY } from "../../copy/pack-follow";
import { formatDate } from "../../domain/format";
import { COPY_FEEDBACK_MS } from "../../domain/limits";
import { IpcError } from "../../ipc/errors";
import { APP_NAME, APP_NAME_EN, ISSUES_URL, REPO_URL } from "../../lib/app-info";
import type { GpuAdapterDto, JavaInstallationDto } from "../../ipc/java";
import { mockInvoke, resetMocks } from "../../ipc/mock";
import { setMockGpuAdapters, setMockJavaInstallations, setMockJavaRuntimeInUse } from "../../ipc/mock/handlers/java";
import { setMockRevocationStatus } from "../../ipc/mock/handlers/pack-gate";
import {
  setMockUpdateDataTooNew,
  setMockUpdateManifest,
  setMockUpdatePreference,
  setMockUpdaterUnsupported,
  setMockUpdaterVersion,
  setMockUpdateSourceFailures,
} from "../../ipc/mock/handlers/system";
import type { SwitchJudgmentDto, SwitchPreparationDto, UpdateChannel, UpdaterInfoDto } from "../../ipc/system";
import { COMPLETION_HOLD_S } from "../../lib/progress-display";
import { REFLOW_SKIP_ATTR } from "../../lib/reflow";
import { NO_ART, setArtStatus } from "../../mc/art";
import { catalogFromDto, setBlockCatalog } from "../../mc/catalog";
import { OverlayRoot } from "../../shell/overlay";
import { pickFile, pickSaveFile } from "../../shell/platform";
import { ShellProvider, useNav, type NavApi } from "../../shell/shell";
import { UpdatePanelMount } from "../../shell/UpdatePanel";
import panelStyles from "../../shell/UpdatePanel.module.css";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../state/launcher";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { ICON_PATHS } from "../../art/icon-paths";
import { render, stubMatchMedia, stubMediaQueries, stubResizeObserver, type Rendered } from "../../test/dom";
import { NAV_ANCHOR_ATTR } from "../../ui/Page";
import type { IpcRecorder } from "../../test/fake-bridge";
import { callsOf, deferred, instanceDto, resetRecorder, settle } from "../../test/launcher";
import { SettingsCommandsProvider, type SettingsCommands } from "./commands";
import { LAUNCH_DEFAULTS_COPY as launchCopy, GLOBAL_BACKUPS_COPY as backups, SECTION_META, GAME_DIR_COPY } from "./copy";
import { SETTINGS_SECTION_LABEL } from "../../copy/common";
import SettingsPage from "./index";
import settingsStyles from "./settings.module.css";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));
// 系统选择文件与保存文件对话框只在 Tauri 里有：默认照真实实现在测试里拒绝，「添加 Java」「导出诊断包」的用例改成返回选中的文件
vi.mock("../../shell/platform", async (orig) => {
  const actual = await orig<typeof import("../../shell/platform")>();
  return { ...actual, pickFile: vi.fn(actual.pickFile), pickSaveFile: vi.fn(actual.pickSaveFile) };
});
// 分区导航自己不订阅状态，只随设置页根一起渲染：包一层计数，数设置页根渲染了几次
const navRenders = vi.hoisted(() => ({ count: 0 }));
vi.mock("./SettingsNav", async (orig) => {
  const mod = await orig<typeof import("./SettingsNav")>();
  const { createElement } = await import("react");
  return {
    ...mod,
    SettingsNav: (props: Parameters<typeof mod.SettingsNav>[0]) => {
      navRenders.count++;
      return createElement(mod.SettingsNav, props);
    },
  };
});
// 「下载原版材质」的下载流程由它自己的测试覆盖；外观分区只管放不放、放在哪、用不用紧凑版、说明用哪一套。
// 部件本体与「要不要给下载入口」照用，外面套一层标出用的哪一档
vi.mock("../shared/cover-picker/ArtDownload", async (orig) => {
  const actual = await orig<typeof import("../shared/cover-picker/ArtDownload")>();
  const { createElement } = await import("react");
  return {
    ...actual,
    ArtDownload: (props: Parameters<typeof actual.ArtDownload>[0]) =>
      createElement("div", { "data-art-download": props.compact === true ? "compact" : "full" }, createElement(actual.ArtDownload, props)),
  };
});

let view: Rendered | undefined;
let nav: NavApi;
let launcher: LauncherApi;
let commands: SettingsCommands & { calls: string[] };

/** 与外壳的页面槽一样路由不变就不重渲染：Harness 订阅了整份状态，不隔开的话状态每变一次设置页都跟着重渲染。 */
const RoutedSettingsPage = memo(SettingsPage);

function Harness() {
  nav = useNav();
  launcher = useLauncher();
  return nav.route.page === "settings" ? <RoutedSettingsPage route={nav.route} /> : null;
}

function fakeCommands(): SettingsCommands & { calls: string[] } {
  const calls: string[] = [];
  return {
    calls,
    pickDirectory: async () => {
      calls.push("pick");
      return "D:\\Modded\\.minecraft";
    },
    addGameDirectory: async (name, path) => {
      calls.push(`add:${name}:${path}`);
    },
    removeGameDirectory: async (path) => {
      calls.push(`remove:${path}`);
    },
    openDataDirectory: async () => {
      calls.push("open-data");
    },
    openLauncherLogs: async () => {
      calls.push("open-logs");
    },
  };
}

const flush = () =>
  act(async () => {
    await settle(20);
  });

async function mount(section?: "general" | "download" | "java" | "game" | "storage" | "appearance" | "about") {
  view = render(
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <LauncherProvider>
        <ShellProvider>
          <SettingsCommandsProvider value={commands}>
            <Harness />
          </SettingsCommandsProvider>
          <UpdatePanelMount />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>,
  );
  await flush();
  act(() => nav.go(section === undefined ? { page: "settings" } : { page: "settings", section }));
  await flush();
}

function all<E extends Element = HTMLElement>(selector: string): E[] {
  return [...document.querySelectorAll<E>(selector)];
}

/** 不在退场中、也没被收起的元素：退场的块与收起的按钮带 inert，假定时器下动画走不完，节点会留在文档里。 */
function live<E extends Element = HTMLElement>(selector: string): E[] {
  return all<E>(selector).filter((el) => el.closest("[inert]") === null);
}

/** 按钮上看得见的文字：文案槽（LabelSlot）里叠着全部候选，看得见的只有标着 data-current 的那条。 */
const shownText = (b: Element) => (b.querySelector("[data-align] > [data-current]") ?? b).textContent?.trim();

/** 按可见文字或无障碍名称找按钮（含 role=radio / switch / combobox 的按钮）。 */
function button(name: string): HTMLButtonElement {
  const found = all<HTMLButtonElement>("button").find((b) => b.getAttribute("aria-label") === name || shownText(b) === name);
  if (found === undefined) throw new Error(`找不到按钮「${name}」`);
  return found;
}

/** 打开着的弹窗（退场动画中的不算：假定时器下动画不会走完，节点会留在文档里）。 */
const OPEN_DIALOG = '[data-sk-modal-layer]:not([data-exiting]) [role="dialog"]';
const openDialogs = () => all(OPEN_DIALOG);

/** 分区内容里的按钮（与导航项同名时用它，例如「下载」）。 */
function contentButton(name: string): HTMLButtonElement {
  const found = all<HTMLButtonElement>('[role="region"] button').find((b) => b.textContent?.trim() === name);
  if (found === undefined) throw new Error(`分区内容里找不到按钮「${name}」`);
  return found;
}

/** 分区导航项：名称后面跟着一行说明，按名称开头匹配。 */
function navItem(label: string): HTMLButtonElement {
  const found = all<HTMLButtonElement>('nav[aria-label="设置分区"] button').find((b) => b.textContent?.startsWith(label));
  if (found === undefined) throw new Error(`找不到分区「${label}」`);
  return found;
}

/** 单选项按标题开头匹配（说明里可能也提到别的选项名）。 */
function radio(name: string): HTMLButtonElement {
  const found = all<HTMLButtonElement>('[role="radio"]').find((b) => b.textContent?.startsWith(name));
  if (found === undefined) throw new Error(`找不到单选项「${name}」`);
  return found;
}

/** 设置行里的按钮：按行标题找到那一行，再按按钮文字找。 */
function rowButton(title: string, label: string): HTMLButtonElement {
  const row = all('[class*="row"]').find((r) => r.firstElementChild?.firstElementChild?.textContent === title);
  if (row === undefined) throw new Error(`找不到设置行「${title}」`);
  const found = [...row.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.trim() === label);
  if (found === undefined) throw new Error(`设置行「${title}」里没有按钮「${label}」`);
  return found;
}

/** 按卡片标题找卡片（CardHeader 的标题是卡内第一个标题元素）。 */
function section(title: string): HTMLElement {
  const heading = all("h2, h3").find((h) => h.textContent === title);
  const card = heading?.closest<HTMLElement>('[class*="card"]');
  if (card === undefined || card === null) throw new Error(`找不到卡片「${title}」`);
  return card;
}

const BUILD = { version: "0.3.0-preview.2", channel: "preview", builtAt: "2026-10-30T08:15:30.000Z" } as const;

const MANIFEST = {
  packages: [
    { ecosystem: "npm", name: "@fontsource-variable/outfit", version: "5.3.0", license: "OFL-1.1" },
    { ecosystem: "npm", name: "react", version: "19.1.0", license: "MIT" },
    { ecosystem: "cargo", name: "serde", version: "1.0.219", license: "MIT OR Apache-2.0" },
  ],
};

const click = async (el: HTMLElement) => {
  act(() => el.click());
  await flush();
};

const text = () => document.body.textContent ?? "";
const toasts = () => launcher.state.toasts.map((t) => ({ tone: t.tone, title: t.title, body: t.body }));

beforeEach(() => {
  vi.useFakeTimers();
  resetMocks();
  resetRecorder(ipc);
  stubResizeObserver();
  stubMatchMedia(false);
  stubCanvas();
  commands = fakeCommands();
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
  vi.spyOn(console, "info").mockImplementation(() => undefined);
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  document.documentElement.removeAttribute("data-sk-mode");
  document.documentElement.removeAttribute("data-sk-accent");
  vi.useRealTimers();
});

describe("设置页：骨架与分区导航", () => {
  it("缺省进「常规」；点导航换分区用 replace，后退直接回到进设置之前的页面", async () => {
    await mount();
    expect(document.querySelector("#settings-title")?.textContent).toBe("设置");
    expect(text()).toContain("常规 · 更改立即生效");
    expect(navItem("常规").getAttribute("aria-current")).toBe("page");
    await click(navItem("Java"));
    expect(nav.route).toEqual({ page: "settings", section: "java" });
    expect(text()).toContain("Java · 更改立即生效");
    expect(text()).toContain("Java 运行时");
    act(() => nav.back());
    expect(nav.route).toEqual({ page: "home" });
  });

  it("分区导航每项写名称与一行说明，「常规」的说明涵盖启动后行为与语言", async () => {
    await mount();
    const items = all<HTMLButtonElement>('nav[aria-label="设置分区"] button').slice(0, 6);
    expect(items.map((b) => b.textContent)).toEqual(["常规启动后行为、语言", "下载下载源、速度与代理", "Java运行时与显卡", SETTINGS_SECTION_LABEL.game + SECTION_META.game.hint, SETTINGS_SECTION_LABEL.storage + SECTION_META.storage.hint, "外观明暗、强调色、动画"]);
  });

  it("卡头下挂着让位列、行会变高变矮的卡片，外框下沿跟着让位走：常规「启动」、外观「背景与动效」、关于「更新」；别的卡片不开", async () => {
    vi.stubGlobal("__PETALFALL_BUILD__", BUILD);
    onTestFinished(() => void vi.unstubAllGlobals());
    const edged: Record<string, (string | null | undefined)[]> = {};
    for (const section of ["general", "download", "java", "game", "storage", "appearance", "about"] as const) {
      await mount(section);
      edged[section] = live("[data-edge]").map((card) => card.querySelector("h3")?.textContent);
      view?.unmount();
      view = undefined;
    }
    expect(edged).toEqual({ general: ["启动"], download: [], java: [], game: [], storage: [], appearance: ["背景与动效"], about: [`${APP_NAME}更新`] });
  });

  it("分区布局标为导航锚点：导航与分区面板都在这一行里，一页只有这一个", async () => {
    await mount();
    const anchors = all(`[${NAV_ANCHOR_ATTR}]`);
    expect(anchors).toHaveLength(1);
    const nav = document.querySelector('nav[aria-label="设置分区"]');
    const panel = document.querySelector('[role="region"]');
    if (nav === null || panel === null) throw new Error("设置页没有画出导航或分区面板");
    expect([anchors[0].contains(nav), anchors[0].contains(panel)]).toEqual([true, true]);
  });

  it("进页的第一个分区不自己播入场；换分区时新面板淡入，从导航里它所在的那一侧滑入", async () => {
    await mount("java");
    const panel = () => {
      const found = document.querySelector<HTMLElement>('[role="region"]');
      if (found === null) throw new Error("没有分区面板");
      return found;
    };
    expect([panel().getAttribute("aria-label"), panel().style.opacity, panel().style.transform]).toEqual(["Java", "1", "none"]);
    // 只看挂载那一刻的起点：假定时器下动画推进到哪一帧不可靠
    act(() => navItem("外观").click());
    expect([panel().getAttribute("aria-label"), panel().style.opacity, panel().style.transform]).toEqual(["外观", "0", "translateY(6px)"]);
    await flush();
    act(() => navItem("常规").click());
    expect([panel().getAttribute("aria-label"), panel().style.opacity, panel().style.transform]).toEqual(["常规", "0", "translateY(-6px)"]);
    await flush();
  });

  it("选中胶囊全导航只有一块，换分区时不重挂，摆到新选中项上、高度取那一项", async () => {
    await mount();
    const pills = () => all('nav[aria-label="设置分区"] > [class*="navPill"]');
    expect(pills()).toHaveLength(1);
    const [pill] = pills();
    expect(pill.getAttribute("aria-hidden")).toBe("true");
    // jsdom 不做布局：给目标项一个随机的位置与高度，胶囊必须照它摆
    const top = 8 + Math.floor(Math.random() * 300);
    const height = 40 + Math.floor(Math.random() * 20);
    Object.defineProperty(navItem("游戏"), "offsetTop", { configurable: true, value: top });
    Object.defineProperty(navItem("游戏"), "offsetHeight", { configurable: true, value: height });
    await click(navItem("游戏"));
    expect(pills()).toEqual([pill]);
    expect(pill.style.translate).toBe(`0px ${top}px`);
    expect(pill.style.height).toBe(`${height}px`);
    expect(all('nav[aria-label="设置分区"] button [class*="navPill"]')).toEqual([]);
  });

  it("「关于」的版本号还没读到时说明行也占着（不换行空格、读屏不念），读到后原位换成版本号", async () => {
    const info = deferred<unknown>();
    ipc.overrides.set("updater_info", () => info.promise);
    await mount();
    const hints = () => [...navItem("关于").querySelectorAll<HTMLElement>('[class*="navHint"]')];
    expect(hints().map((h) => ({ text: h.textContent, hidden: h.getAttribute("aria-hidden") }))).toEqual([{ text: " ", hidden: "true" }]);
    await act(async () => {
      info.resolve(await mockInvoke("updater_info", {}));
      await settle(20);
    });
    expect(hints().map((h) => ({ text: h.textContent, hidden: h.getAttribute("aria-hidden") }))).toEqual([{ text: "版本 0.1.0", hidden: null }]);
    // 等过占位的版本号淡入，而不是同帧硬换
    expect(hints()[0].style.opacity).toBe("0");
  });

  it("配置还在读：骨架先只占位不显形，过了出现延迟才显形，照分区真实的卡片画；读到后换成分区内容", async () => {
    const config = deferred<unknown>();
    ipc.overrides.set("get_config", () => config.promise);
    vi.stubGlobal("__PETALFALL_BUILD__", BUILD);
    onTestFinished(() => void vi.unstubAllGlobals());
    await mount("general");
    const skeleton = () => document.querySelector<HTMLElement>('[role="region"] [aria-busy="true"] > [aria-hidden="true"]');
    /** 骨架里逐块的样子：卡片写卡头有没有副标题、几行设置行，不是卡片的整块写 plain。 */
    const shape = () => {
      const layer = skeleton();
      if (layer === null || layer.firstElementChild === null) throw new Error("内容列里没有骨架");
      return [...layer.firstElementChild.children].map((block) =>
        block.hasAttribute("data-pad")
          ? { subtitle: block.querySelector('[class*="subtitle"]') !== null, rows: block.querySelectorAll(':scope > [class*="row"]').length }
          : "plain",
      );
    };
    expect(skeleton()?.hasAttribute("data-pending")).toBe(true);
    // 启动、界面、高级三张
    expect(shape()).toEqual([
      { subtitle: true, rows: 3 },
      { subtitle: false, rows: 1 },
      { subtitle: false, rows: 1 },
    ]);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(skeleton()?.hasAttribute("data-pending")).toBe(false);

    await click(navItem("关于"));
    expect(shape()).toEqual(["plain", { subtitle: false, rows: 1 }, { subtitle: false, rows: 0 }, { subtitle: false, rows: 4 }, { subtitle: false, rows: 0 }, "plain"]);
    // 换分区不让加载门从头计时：新面板里的骨架接着显着，不先隐身再等一个出现延迟
    expect([skeleton()?.hasAttribute("data-pending"), skeleton()?.style.opacity]).toEqual([false, "1"]);
    expect(text()).not.toContain("检查更新");

    await act(async () => {
      config.resolve(await mockInvoke("get_config", {}));
      await settle(20);
    });
    // 骨架一旦显形至少停留一个出现延迟，再换成内容
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(text()).toContain("检查更新");
    expect(document.querySelector('[role="region"] [aria-busy="true"]')).toBeNull();
    // 支持卡的骨架行数就是读到后真实的设置行数，换上内容时这张卡不变高变矮
    expect(section("支持").querySelectorAll(':scope > [class*="row"]').length).toBe(4);
    // 「启动」卡的设置行包在让位的 RowFlow 里，不是卡片的直接子元素；读到后的行数同样要等于骨架画的三行
    await click(navItem("常规"));
    const launchRows = [...section("启动").querySelectorAll<HTMLElement>('[class*="flow"] > [class*="row"]')];
    expect(launchRows.map((row) => row.querySelector('[class*="title"]')?.textContent)).toEqual(["游戏启动后", "游戏语言跟随系统语言", "跳过首次无障碍引导"]);
  });

  it("配置无法读取：内容列是错误卡，导航照常可点；重试成功后显示分区", async () => {
    let fail = true;
    ipc.overrides.set("get_config", async (args) => {
      if (fail) throw new IpcError("config_invalid", "config.json 第 3 行格式不对");
      const { mockInvoke } = await import("../../ipc/mock");
      return mockInvoke("get_config", args);
    });
    await mount();
    expect(text()).toContain("配置载入失败");
    expect(text()).toContain("config.json 第 3 行格式不对");
    // 错误卡里的说明块：重试是文字之后的幽灵小按钮
    expect([button("重试").dataset.variant, button("重试").dataset.size]).toEqual(["ghost", "sm"]);
    await click(navItem("下载"));
    expect(nav.route).toEqual({ page: "settings", section: "download" });
    fail = false;
    await click(button("重试"));
    expect(text()).not.toContain("配置载入失败");
    expect(radio("镜像源优先").getAttribute("aria-checked")).toBe("false");
  });

  it("配置已读到后再读一遍：读的过程与读失败都不让设置页根重渲染，错误卡照样换上，重试成功后回到分区", async () => {
    await mount("general");
    expect(text()).toContain("游戏启动后");
    const again = deferred<unknown>();
    ipc.overrides.set("get_config", () => again.promise);
    const before = navRenders.count;
    let reloading: Promise<void> | undefined;
    act(() => {
      reloading = launcher.actions.reload("settings");
    });
    await flush();
    expect([launcher.state.status.settings.kind, navRenders.count]).toEqual(["loading", before]);
    await act(async () => {
      again.reject(new IpcError("config_invalid", "config.json 第 7 行格式不对"));
      await reloading;
      await settle(20);
    });
    expect([launcher.state.status.settings.kind, navRenders.count]).toEqual(["error", before]);
    // 错误卡由分区门自己订阅状态换上，不靠设置页根重渲染
    expect(text()).toContain("config.json 第 7 行格式不对");
    ipc.overrides.delete("get_config");
    await click(button("重试"));
    expect(launcher.state.status.settings.kind).toBe("ready");
    expect(text()).not.toContain("配置载入失败");
    expect(text()).toContain("游戏启动后");
  });
});

describe("设置页：常规", () => {
  it("改「游戏启动后」立即写入后端，说明随选项变化（关闭启动器时为警示）", async () => {
    await mount("general");
    expect(radio("最小化").getAttribute("aria-checked")).toBe("true");
    await click(radio(`关闭${APP_NAME}`));
    expect(callsOf(ipc, "update_config")).toEqual([{ afterLaunch: "close" }]);
    expect(radio(`关闭${APP_NAME}`).getAttribute("aria-checked")).toBe("true");
    const desc = all("span[data-tone='warn']").map((e) => e.textContent);
    expect(desc).toContain(`游戏启动后${APP_NAME}退出。游戏结束前重新打开${APP_NAME}可重新连接本次游戏，否则本次游戏的游玩时长与崩溃诊断将不会记录`);
  });

  it("写入失败：控件回到原值，error 通知标题点名设置项、正文给原因", async () => {
    ipc.overrides.set("update_config", () => {
      throw new IpcError("config_io", "磁盘已满");
    });
    await mount("general");
    await click(radio("保持打开"));
    expect(radio("最小化").getAttribute("aria-checked")).toBe("true");
    expect(radio("保持打开").getAttribute("aria-checked")).toBe("false");
    expect(toasts()).toContainEqual({ tone: "error", title: "无法保存「游戏启动后」", body: "磁盘已满" });
  });

  describe("跳过首次无障碍引导", () => {
    const SKIP = "跳过首次无障碍引导";
    const stored = async () => (await mockInvoke<{ skip_accessibility_onboarding: boolean }>("get_config")).skip_accessibility_onboarding;

    it("放在「启动」卡里、默认开，说明写清不显示什么与只影响哪些实例", async () => {
      await mount("general");
      const toggle = button(SKIP);
      expect(section("启动").contains(toggle)).toBe(true);
      expect(toggle.getAttribute("role")).toBe("switch");
      expect(toggle.getAttribute("aria-checked")).toBe("true");
      expect(section("启动").textContent).toContain("实例首次启动时不显示 Minecraft 的讲述人与无障碍提示。只影响尚未启动过游戏的目录，未隔离的实例共用一个目录。需要讲述人时请关闭此项");
    });

    it("关掉写入 skipAccessibilityOnboarding: false，再打开写回 true，控件、状态层与 mock 读回都跟着变", async () => {
      await mount("general");
      await click(button(SKIP));
      expect(callsOf(ipc, "update_config")).toEqual([{ skipAccessibilityOnboarding: false }]);
      expect(button(SKIP).getAttribute("aria-checked")).toBe("false");
      expect(launcher.state.settings?.skipAccessibilityOnboarding).toBe(false);
      expect(await stored()).toBe(false);

      await click(button(SKIP));
      expect(callsOf(ipc, "update_config")).toEqual([{ skipAccessibilityOnboarding: false }, { skipAccessibilityOnboarding: true }]);
      expect(button(SKIP).getAttribute("aria-checked")).toBe("true");
      expect(await stored()).toBe(true);
    });

    it("配置里已经关掉：打开设置页时开关就是关的", async () => {
      await mockInvoke("update_config", { skipAccessibilityOnboarding: false });
      await mount("general");
      expect(button(SKIP).getAttribute("aria-checked")).toBe("false");
    });

    it("写入中开关先显示关；失败后回到开，error 通知标题点名设置项、正文给原因，配置没变", async () => {
      const write = deferred<null>();
      ipc.overrides.set("update_config", () => write.promise);
      await mount("general");
      await click(button(SKIP));
      expect(callsOf(ipc, "update_config")).toEqual([{ skipAccessibilityOnboarding: false }]);
      expect(button(SKIP).getAttribute("aria-checked")).toBe("false");

      write.reject(new IpcError("config_io", "磁盘已满"));
      await flush();
      expect(button(SKIP).getAttribute("aria-checked")).toBe("true");
      expect(toasts()).toContainEqual({ tone: "error", title: `无法保存「${SKIP}」`, body: "磁盘已满" });
      expect(await stored()).toBe(true);
    });
  });

  describe("游戏语言跟随系统语言", () => {
    const FOLLOW = "游戏语言跟随系统语言";
    const SKIP = "跳过首次无障碍引导";
    const stored = async () => (await mockInvoke<{ follow_system_game_language: boolean }>("get_config")).follow_system_game_language;

    it("放在「启动」卡里、排在跳过无障碍引导上面、默认开，说明写清对哪些实例生效", async () => {
      await mount("general");
      const toggle = button(FOLLOW);
      expect(section("启动").contains(toggle)).toBe(true);
      expect(toggle.getAttribute("role")).toBe("switch");
      expect(toggle.getAttribute("aria-checked")).toBe("true");
      expect(toggle.compareDocumentPosition(button(SKIP)) & Node.DOCUMENT_POSITION_FOLLOWING).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
      expect(section("启动").textContent).toContain("启动前为尚未设置语言的实例应用 Windows 的显示语言，导入的整合包自带的默认英文也照此替换。已在游戏中选择的语言保持不变");
    });

    it("关掉写入 followSystemGameLanguage: false，再打开写回 true；控件、状态层与 mock 读回都跟着变，相邻的跳过无障碍引导不动", async () => {
      await mount("general");
      await click(button(FOLLOW));
      expect(callsOf(ipc, "update_config")).toEqual([{ followSystemGameLanguage: false }]);
      expect(button(FOLLOW).getAttribute("aria-checked")).toBe("false");
      expect(button(SKIP).getAttribute("aria-checked")).toBe("true");
      expect(launcher.state.settings).toMatchObject({ followSystemGameLanguage: false, skipAccessibilityOnboarding: true });
      expect(await stored()).toBe(false);

      await click(button(FOLLOW));
      expect(callsOf(ipc, "update_config")).toEqual([{ followSystemGameLanguage: false }, { followSystemGameLanguage: true }]);
      expect(button(FOLLOW).getAttribute("aria-checked")).toBe("true");
      expect(await stored()).toBe(true);
    });

    it("配置里已经关掉：打开设置页时开关就是关的", async () => {
      await mockInvoke("update_config", { followSystemGameLanguage: false });
      await mount("general");
      expect(button(FOLLOW).getAttribute("aria-checked")).toBe("false");
      expect(button(SKIP).getAttribute("aria-checked")).toBe("true");
    });

    it("写入中开关先显示关；失败后回到开，error 通知标题点名设置项、正文给原因，配置没变", async () => {
      const write = deferred<null>();
      ipc.overrides.set("update_config", () => write.promise);
      await mount("general");
      await click(button(FOLLOW));
      expect(callsOf(ipc, "update_config")).toEqual([{ followSystemGameLanguage: false }]);
      expect(button(FOLLOW).getAttribute("aria-checked")).toBe("false");

      write.reject(new IpcError("config_io", "磁盘已满"));
      await flush();
      expect(button(FOLLOW).getAttribute("aria-checked")).toBe("true");
      expect(toasts()).toContainEqual({ tone: "error", title: `无法保存「${FOLLOW}」`, body: "磁盘已满" });
      expect(await stored()).toBe(true);
    });
  });

  it("client_id：展开输入、保存后写入并提示，不回显已保存的值", async () => {
    await mount("general");
    expect(text()).toContain("已配置");
    await click(button("修改"));
    const input = document.querySelector<HTMLInputElement>('input[aria-label="微软登录 client_id"]');
    if (input === null) throw new Error("没有展开 client_id 输入框");
    expect(input.placeholder).toBe("输入以覆盖现有 client_id");
    expect(button("保存").disabled).toBe(true);
    // 行尾的「清除」「修改」淡出、不可交互，但留着位置：状态标签不横移
    const actions = button("修改").closest("[data-hidden]");
    expect([actions?.hasAttribute("inert"), actions?.textContent]).toEqual([true, "清除修改"]);
    expect(live('[role="region"] button').some((b) => b.textContent === "修改")).toBe(false);
    act(() => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
      setter?.call(input, "  00000000-aaaa-bbbb-cccc-000000000001 ");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await click(button("保存"));
    expect(callsOf(ipc, "update_config")).toEqual([{ clientId: "00000000-aaaa-bbbb-cccc-000000000001" }]);
    expect(toasts()).toContainEqual({ tone: "success", title: "client_id 已保存", body: undefined });
    expect(live('input[aria-label="微软登录 client_id"]')).toEqual([]);
    expect(button("修改").closest("[data-hidden]")).toBeNull();
  });

  it("client_id：编辑行出现时淡入并从略小处落到位，收起时退场期间不可交互", async () => {
    await mount("general");
    act(() => button("修改").click());
    const editor = document.querySelector<HTMLElement>('input[aria-label="微软登录 client_id"]')?.closest<HTMLElement>('[class*="inlineEditor"]')?.parentElement;
    if (editor === null || editor === undefined) throw new Error("没有展开 client_id 输入框");
    expect([editor.style.opacity, editor.style.transform]).toEqual(["0", "scale(0.98)"]);
    await flush();
    await click(button("取消"));
    expect(editor.hasAttribute("inert")).toBe(true);
    expect(live('input[aria-label="微软登录 client_id"]')).toEqual([]);
  });

  it("client_id：已配置时可以清除，先确认会让用它登录的账户重新登录；取消不写，确认后写入并提示", async () => {
    await mount("general");
    const clear = () => contentButton("清除");
    const dialogButton = (name: string) => all<HTMLButtonElement>(OPEN_DIALOG + " button").find((b) => b.textContent === name) as HTMLButtonElement;

    await click(clear());
    expect(openDialogs()[0]?.querySelector("h2")?.textContent).toBe("清除自定义的 client_id？");
    expect(openDialogs()[0]?.textContent).toContain("使用自定义 client_id 登录的微软账户此后续期将被拒绝，需要重新登录");
    await click(dialogButton("取消"));
    expect(callsOf(ipc, "update_config")).toEqual([]);

    await click(clear());
    await click(dialogButton("清除"));
    expect(callsOf(ipc, "update_config")).toEqual([{ clearClientId: true }]);
    expect(toasts()).toContainEqual({ tone: "success", title: "已清除自定义的 client_id", body: undefined });
    // 清掉以后显示未配置，也不再给「清除」
    expect(text()).toContain("未配置");
    expect(live<HTMLButtonElement>('[role="region"] button').some((b) => b.textContent?.trim() === "清除")).toBe(false);
  });

  it("client_id：保存还没回来时再按 Enter 不重复写入，只提示一次", async () => {
    await mount("general");
    await click(button("修改"));
    const input = document.querySelector<HTMLInputElement>('input[aria-label="微软登录 client_id"]');
    if (input === null) throw new Error("没有展开 client_id 输入框");
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, "00000000-aaaa-bbbb-cccc-000000000002");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const pending: (() => void)[] = [];
    ipc.overrides.set("update_config", () => new Promise<null>((resolve) => pending.push(() => resolve(null))));
    for (let i = 0; i < 3; i++) act(() => void input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })));
    await flush();
    expect(callsOf(ipc, "update_config")).toEqual([{ clientId: "00000000-aaaa-bbbb-cccc-000000000002" }]);
    for (const resolve of pending) act(() => resolve());
    await flush();
    expect(toasts().filter((t) => t.title === "client_id 已保存")).toHaveLength(1);
  });
});

describe("设置页：下载", () => {
  it("下载源三档、版本列表源、队列状态", async () => {
    await mount("download");
    expect(radio("自动").getAttribute("aria-checked")).toBe("true");
    await click(radio("镜像源优先"));
    expect(callsOf(ipc, "update_config")).toEqual([{ downloadSource: "mirror_first" }]);
    await click(button("版本列表源"));
    const option = all('[role="option"]').find((o) => o.textContent?.includes("官方源优先"));
    if (option === undefined) throw new Error("没有展开版本列表源");
    await click(option);
    expect(callsOf(ipc, "update_config")).toEqual([{ downloadSource: "mirror_first" }, { versionListSource: "official_first" }]);
    expect(text()).toContain("队列空闲");
    await click(button("查看任务"));
    expect(nav.route).toEqual({ page: "tasks" });
  });

  it("配置还在读：骨架与读到后的分区逐张对应，卡头有没有副标题、几行设置行都一样", async () => {
    const config = deferred<unknown>();
    ipc.overrides.set("get_config", () => config.promise);
    await mount("download");
    /** 逐张卡片的样子：卡头有没有副标题、卡里直接排着几行设置行。 */
    const shapes = (root: Element) =>
      [...root.querySelectorAll("[data-pad]")].map((card) => ({
        subtitle: card.querySelector('[class*="subtitle"]') !== null,
        rows: card.querySelectorAll(':scope > [class*="row"]').length,
      }));
    const layer = document.querySelector('[role="region"] [aria-busy="true"] > [aria-hidden="true"]');
    if (layer === null) throw new Error("内容列里没有骨架");
    const skeleton = shapes(layer);
    expect(skeleton).toEqual([
      { subtitle: true, rows: 1 },
      { subtitle: false, rows: 3 },
      { subtitle: false, rows: 2 },
      { subtitle: true, rows: 1 },
    ]);

    await act(async () => {
      config.resolve(await mockInvoke("get_config", {}));
      await settle(20);
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    const region = document.querySelector('[role="region"]');
    if (region === null || region.querySelector('[aria-busy="true"]') !== null) throw new Error("分区内容还没换上");
    expect(shapes(region)).toEqual(skeleton);
  });

  describe("自动下载受限的 CurseForge 文件", () => {
    const RESTRICTED = "自动下载受限的 CurseForge 文件";
    const stored = async () => (await mockInvoke<{ download_restricted_curseforge_files: boolean }>("get_config")).download_restricted_curseforge_files;

    it("在「CurseForge」卡里，卡排在「速度」之后；默认关，说明写清作者不允许、打开后怎么下、下不到的怎么办", async () => {
      await mount("download");
      const toggle = button(RESTRICTED);
      expect(section("CurseForge").contains(toggle)).toBe(true);
      expect(toggle.getAttribute("role")).toBe("switch");
      expect(toggle.getAttribute("aria-checked")).toBe("false");
      expect(all('[role="region"] h3').map((h) => h.textContent)).toEqual(["下载源", "速度", "CurseForge", "代理"]);
      expect(section("CurseForge").textContent).toContain(
        `部分作者不允许启动器下载自己的文件。开启后，${APP_NAME}将按文件编号生成地址直接下载。仍无法下载的文件，请到 CurseForge 网页手动下载。`,
      );
    });

    it("打开写入 downloadRestrictedCurseforgeFiles: true，再关掉写回 false；控件、状态层与 mock 读回都跟着变", async () => {
      await mount("download");
      await click(button(RESTRICTED));
      expect(callsOf(ipc, "update_config")).toEqual([{ downloadRestrictedCurseforgeFiles: true }]);
      expect(button(RESTRICTED).getAttribute("aria-checked")).toBe("true");
      expect(launcher.state.settings?.downloadRestrictedCurseforgeFiles).toBe(true);
      expect(await stored()).toBe(true);

      await click(button(RESTRICTED));
      expect(callsOf(ipc, "update_config")).toEqual([{ downloadRestrictedCurseforgeFiles: true }, { downloadRestrictedCurseforgeFiles: false }]);
      expect(button(RESTRICTED).getAttribute("aria-checked")).toBe("false");
      expect(launcher.state.settings?.downloadRestrictedCurseforgeFiles).toBe(false);
      expect(await stored()).toBe(false);
    });

    it("配置里已经打开：打开设置页时开关就是开的", async () => {
      await mockInvoke("update_config", { downloadRestrictedCurseforgeFiles: true });
      await mount("download");
      expect(button(RESTRICTED).getAttribute("aria-checked")).toBe("true");
    });

    it("写入中开关先显示开；失败后回到关，error 通知标题点名设置项、正文给原因，配置没变", async () => {
      const write = deferred<null>();
      ipc.overrides.set("update_config", () => write.promise);
      await mount("download");
      await click(button(RESTRICTED));
      expect(callsOf(ipc, "update_config")).toEqual([{ downloadRestrictedCurseforgeFiles: true }]);
      expect(button(RESTRICTED).getAttribute("aria-checked")).toBe("true");

      write.reject(new IpcError("config_io", "磁盘已满"));
      await flush();
      expect(button(RESTRICTED).getAttribute("aria-checked")).toBe("false");
      expect(toasts()).toContainEqual({ tone: "error", title: `无法保存「${RESTRICTED}」`, body: "磁盘已满" });
      expect(await stored()).toBe(false);
    });
  });

  describe("自动识别下载文件夹中的 CurseForge 文件", () => {
    const WATCH = "自动识别下载文件夹中的 CurseForge 文件";
    const RESTRICTED = "自动下载受限的 CurseForge 文件";
    const stored = async () => {
      const config = await mockInvoke<{ watch_downloads_for_curseforge_files: boolean; download_restricted_curseforge_files: boolean }>("get_config");
      return { watch: config.watch_downloads_for_curseforge_files, restricted: config.download_restricted_curseforge_files };
    };

    it("在「CurseForge」卡里，排在「自动下载受限的 CurseForge 文件」下面一行；默认关，说明写清何时检查、只认什么、原文件不动", async () => {
      await mount("download");
      const card = section("CurseForge");
      const toggle = button(WATCH);
      expect(card.contains(toggle)).toBe(true);
      expect(toggle.getAttribute("role")).toBe("switch");
      expect(toggle.getAttribute("aria-checked")).toBe("false");
      expect([...card.querySelectorAll('[role="switch"]')].map((s) => s.getAttribute("aria-label"))).toEqual([RESTRICTED, WATCH]);
      expect(card.textContent).toContain(
        `开启后，「需要手动下载的文件」清单打开期间，${APP_NAME}将定期检查系统的下载文件夹。只识别文件名与清单一致且哈希值匹配的文件，原文件保持不变。`,
      );
    });

    it("打开写入 watchDownloadsForCurseforgeFiles: true，再关掉写回 false；控件、状态层与 mock 读回都跟着变", async () => {
      await mount("download");
      await click(button(WATCH));
      expect(callsOf(ipc, "update_config")).toEqual([{ watchDownloadsForCurseforgeFiles: true }]);
      expect(button(WATCH).getAttribute("aria-checked")).toBe("true");
      expect(launcher.state.settings?.watchDownloadsForCurseforgeFiles).toBe(true);
      expect((await stored()).watch).toBe(true);

      await click(button(WATCH));
      expect(callsOf(ipc, "update_config")).toEqual([{ watchDownloadsForCurseforgeFiles: true }, { watchDownloadsForCurseforgeFiles: false }]);
      expect(button(WATCH).getAttribute("aria-checked")).toBe("false");
      expect(launcher.state.settings?.watchDownloadsForCurseforgeFiles).toBe(false);
      expect((await stored()).watch).toBe(false);
    });

    it("两个开关各写各的键：开自动识别不带出自动下载，再开自动下载也不动自动识别，两项都不被禁用", async () => {
      await mount("download");
      await click(button(WATCH));
      expect(callsOf(ipc, "update_config")).toEqual([{ watchDownloadsForCurseforgeFiles: true }]);
      expect(button(RESTRICTED).getAttribute("aria-checked")).toBe("false");
      expect(launcher.state.settings?.downloadRestrictedCurseforgeFiles).toBe(false);
      expect(await stored()).toEqual({ watch: true, restricted: false });

      await click(button(RESTRICTED));
      expect(callsOf(ipc, "update_config")).toEqual([{ watchDownloadsForCurseforgeFiles: true }, { downloadRestrictedCurseforgeFiles: true }]);
      expect(button(WATCH).getAttribute("aria-checked")).toBe("true");
      expect(button(RESTRICTED).getAttribute("aria-checked")).toBe("true");
      expect(await stored()).toEqual({ watch: true, restricted: true });
      expect(button(WATCH).disabled).toBe(false);
      expect(button(RESTRICTED).disabled).toBe(false);
    });
  });

  describe("限制下载速度", () => {
    const LIMIT = "限制下载速度";
    const HINT = "可设为 0.1 至 1000 MB/s";
    const INVALID = "最高速度须为 0.1 至 1000 之间的数值";
    const stored = async () => {
      const config = await mockInvoke<{ limit_download_speed: boolean; download_speed_limit: number }>("get_config");
      return { on: config.limit_download_speed, limit: config.download_speed_limit };
    };
    // 收起的那一行在退场中（假定时器下走不完）还留在文档里，只认不在退场中的
    const speedInput = () => live<HTMLInputElement>('input[aria-label="最高速度"]')[0] as HTMLInputElement | undefined;
    const type = (value: string) => {
      const input = speedInput();
      if (input === undefined) throw new Error("最高速度的输入框没有显示");
      act(() => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });
    };
    const enter = async () => {
      const input = speedInput();
      if (input === undefined) throw new Error("最高速度的输入框没有显示");
      act(() => void input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })));
      await flush();
    };
    const leave = async () => {
      const input = speedInput();
      if (input === undefined) throw new Error("最高速度的输入框没有显示");
      act(() => {
        input.focus();
        input.blur();
      });
      await flush();
    };

    it("在「速度」卡里、排在同时下载的文件数之后；默认关，上限一行收起，说明写清管哪些下载、改了对进行中的下载即时生效", async () => {
      await mount("download");
      const card = section("速度");
      const toggle = button(LIMIT);
      expect(card.contains(toggle)).toBe(true);
      expect(toggle.getAttribute("aria-checked")).toBe("false");
      expect(liveText(card)).toContain(`开启后，游戏文件、Mod、整合包、Java 与${APP_NAME}更新的下载速度合计不超过设定值。修改后，进行中的下载立即按新设置进行。`);
      expect(speedInput()).toBeUndefined();
    });

    it("打开只写 limitDownloadSpeed，上限一行显示存下的值；改成 2.5 回车按字节写 downloadSpeedLimit，开关不动", async () => {
      await mount("download");
      await click(button(LIMIT));
      expect(callsOf(ipc, "update_config")).toEqual([{ limitDownloadSpeed: true }]);
      expect(launcher.state.settings).toMatchObject({ limitDownloadSpeed: true, downloadSpeedLimit: 4 * 1024 * 1024 });
      expect(speedInput()?.value).toBe("4");
      expect(liveText(section("速度"))).toContain(HINT);

      type("2.5");
      await enter();
      expect(callsOf(ipc, "update_config")).toEqual([{ limitDownloadSpeed: true }, { downloadSpeedLimit: 2.5 * 1024 * 1024 }]);
      expect(await stored()).toEqual({ on: true, limit: 2.5 * 1024 * 1024 });
      expect(speedInput()?.value).toBe("2.5");

      // 没改动时离开输入框不再写
      await leave();
      expect(callsOf(ipc, "update_config")).toHaveLength(2);
    });

    it("填的不是数、低于 0.1 或高于 1000 时就地提示、标红、不写；离开输入框退回存下的值", async () => {
      await mockInvoke("update_config", { limitDownloadSpeed: true, downloadSpeedLimit: 8 * 1024 * 1024 });
      await mount("download");
      expect(speedInput()?.value).toBe("8");
      for (const text of ["abc", "0.05", "1001", "-1", ""]) {
        type(text);
        expect(liveText(section("速度")), text).toContain(INVALID);
        expect(liveText(section("速度")), text).not.toContain(HINT);
        expect(speedInput()?.getAttribute("aria-invalid"), text).toBe("true");
        await enter();
      }
      expect(callsOf(ipc, "update_config")).toEqual([]);
      await leave();
      expect(speedInput()?.value).toBe("8");
      expect(speedInput()?.getAttribute("aria-invalid")).toBeNull();
      expect(await stored()).toEqual({ on: true, limit: 8 * 1024 * 1024 });
    });

    it("关掉只写 limitDownloadSpeed: false，上限一行收起，存下的值留着", async () => {
      await mockInvoke("update_config", { limitDownloadSpeed: true, downloadSpeedLimit: 8 * 1024 * 1024 });
      await mount("download");
      await click(button(LIMIT));
      expect(callsOf(ipc, "update_config")).toEqual([{ limitDownloadSpeed: false }]);
      expect(speedInput()).toBeUndefined();
      expect(await stored()).toEqual({ on: false, limit: 8 * 1024 * 1024 });
    });
  });

  describe("代理", () => {
    const MODE = "代理方式";
    const HINT = "填写主机与端口后按「应用」生效";
    const stored = async () => {
      const config = await mockInvoke<{ proxy_mode: string; proxy_host: string; proxy_port: number | null }>("get_config");
      return { proxy_mode: config.proxy_mode, proxy_host: config.proxy_host, proxy_port: config.proxy_port };
    };
    // 收起的那一行在退场中（假定时器下走不完）还留在文档里，只认不在退场中的
    const hostInput = () => live<HTMLInputElement>('input[aria-label="代理主机"]')[0] as HTMLInputElement | undefined;
    const portInput = () => live<HTMLInputElement>('input[aria-label="代理端口"]')[0] as HTMLInputElement | undefined;
    const applyButton = () => {
      const found = live<HTMLButtonElement>("button").find((b) => shownText(b) === "应用");
      if (found === undefined) throw new Error("没有「应用」按钮");
      return found;
    };
    const card = () => liveText(section("代理"));
    const shownMode = () => button(MODE).textContent;
    const choose = async (label: string) => {
      await click(button(MODE));
      const option = all('[role="option"]').find((o) => o.closest("[data-exiting]") === null && o.textContent?.startsWith(label));
      if (option === undefined) throw new Error(`代理方式里没有「${label}」`);
      await click(option);
    };
    const type = (input: HTMLInputElement | undefined, value: string) => {
      if (input === undefined) throw new Error("代理的输入框没有显示");
      act(() => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });
    };
    const enter = async (input: HTMLInputElement | undefined) => {
      if (input === undefined) throw new Error("代理的输入框没有显示");
      act(() => void input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })));
      await flush();
    };

    it("「代理」卡排在 CurseForge 之后；默认跟随系统，说明写清管哪些联网、按 Windows 设置与环境变量走，不显示主机与端口", async () => {
      await mount("download");
      expect(all('[role="region"] h3').map((h) => h.textContent)).toEqual(["下载源", "速度", "CurseForge", "代理"]);
      expect(section("代理").contains(button(MODE))).toBe(true);
      expect(shownMode()).toBe("跟随系统代理");
      expect(card()).toContain(`下载、登录、资源搜索与${APP_NAME}更新按此设置联网，游戏本身联网不受影响`);
      expect(card()).toContain("使用 Windows 代理设置，Clash 等工具开启「系统代理」后即通过此设置生效。如已设置 HTTPS_PROXY 等环境变量，则以环境变量为准");
      expect([hostInput(), portInput()]).toEqual([undefined, undefined]);
    });

    it("切到 HTTP 先不写、显示主机与端口；填好按「应用」，模式、主机、端口同一次写入，状态层与 mock 读回都跟着变", async () => {
      await mount("download");
      await choose("HTTP 代理");
      expect(callsOf(ipc, "update_config")).toEqual([]);
      expect(shownMode()).toBe("HTTP 代理");
      expect([hostInput()?.value, portInput()?.value]).toEqual(["", ""]);
      expect(card()).toContain(HINT);
      expect(card()).toContain("经下方填写的 HTTP 代理联网，本机地址（localhost、127.0.0.1）照常直连");
      expect(applyButton().getAttribute("aria-disabled")).toBe("true");

      type(hostInput(), " 127.0.0.1 ");
      type(portInput(), "7890");
      expect(applyButton().getAttribute("aria-disabled")).toBeNull();
      await click(applyButton());
      expect(callsOf(ipc, "update_config")).toEqual([{ proxyMode: "http", proxyHost: "127.0.0.1", proxyPort: 7890 }]);
      expect(launcher.state.settings).toMatchObject({ proxyMode: "http", proxyHost: "127.0.0.1", proxyPort: 7890 });
      expect(await stored()).toEqual({ proxy_mode: "http", proxy_host: "127.0.0.1", proxy_port: 7890 });
      expect(shownMode()).toBe("HTTP 代理");
      // 输入框换成存下的值；没有改动可应用了，回车也不再写
      expect([hostInput()?.value, portInput()?.value]).toEqual(["127.0.0.1", "7890"]);
      expect(applyButton().getAttribute("aria-disabled")).toBe("true");
      await enter(portInput());
      expect(callsOf(ipc, "update_config")).toHaveLength(1);
    });

    it("主机空着、主机带了端口或前缀、端口越界或不是整数时不写，就地提示并标出哪一格；改对之后回车就写入", async () => {
      await mount("download");
      await choose("SOCKS5 代理");
      expect(card()).toContain("经下方填写的 SOCKS5 代理联网，域名由代理服务器解析。本机地址照常直连");
      type(portInput(), "1080");
      await enter(portInput());
      expect(card()).toContain(HINT);
      expect(applyButton().getAttribute("aria-disabled")).toBe("true");

      const cases: [host: string, port: string, message: string, invalid: "host" | "port"][] = [
        ["127.0.0.1:7890", "1080", "请将端口填在右侧的输入框中", "host"],
        ["socks5://127.0.0.1", "1080", "请只填写主机，不要包含 http:// 等前缀", "host"],
        ["user@127.0.0.1", "1080", "不支持带用户名与密码的代理", "host"],
        ["127.0.0.1", "65536", "端口需要在 1 到 65535 之间", "port"],
        ["127.0.0.1", "0", "端口需要在 1 到 65535 之间", "port"],
        ["127.0.0.1", "80.5", "端口只能是数字", "port"],
        ["127.0.0.1", "-1", "端口只能是数字", "port"],
      ];
      for (const [host, port, message, invalid] of cases) {
        type(hostInput(), host);
        type(portInput(), port);
        expect(card(), `${host} ${port}`).toContain(message);
        expect(card(), `${host} ${port}`).not.toContain(HINT);
        expect([hostInput()?.getAttribute("aria-invalid"), portInput()?.getAttribute("aria-invalid")], `${host} ${port}`).toEqual(
          invalid === "host" ? ["true", null] : [null, "true"],
        );
        expect(applyButton().getAttribute("aria-disabled"), `${host} ${port}`).toBe("true");
        await enter(hostInput());
        await click(applyButton());
      }
      expect(callsOf(ipc, "update_config")).toEqual([]);
      expect(await stored()).toEqual({ proxy_mode: "system", proxy_host: "", proxy_port: null });

      type(portInput(), " 1080 ");
      expect(card()).toContain(HINT);
      await enter(portInput());
      expect(callsOf(ipc, "update_config")).toEqual([{ proxyMode: "socks5", proxyHost: "127.0.0.1", proxyPort: 1080 }]);
      expect(await stored()).toEqual({ proxy_mode: "socks5", proxy_host: "127.0.0.1", proxy_port: 1080 });
    });

    it("IPv6 地址带着方括号填：写入去掉方括号，输入框换成存下的写法", async () => {
      await mount("download");
      await choose("SOCKS5 代理");
      type(hostInput(), "[::1]");
      type(portInput(), "1080");
      await click(applyButton());
      expect(callsOf(ipc, "update_config")).toEqual([{ proxyMode: "socks5", proxyHost: "::1", proxyPort: 1080 }]);
      expect(hostInput()?.value).toBe("::1");
    });

    it("切回跟随系统或不使用代理只写 proxyMode，主机与端口收起、配置里留着；再选手动代理直接用留着的值三项一起写", async () => {
      await mockInvoke("update_config", { proxyMode: "http", proxyHost: "127.0.0.1", proxyPort: 7890 });
      await mount("download");
      expect(shownMode()).toBe("HTTP 代理");
      expect([hostInput()?.value, portInput()?.value]).toEqual(["127.0.0.1", "7890"]);

      await choose("不使用代理");
      expect(callsOf(ipc, "update_config")).toEqual([{ proxyMode: "none" }]);
      expect([hostInput(), portInput()]).toEqual([undefined, undefined]);
      expect(card()).toContain("一律直连，忽略系统设置与环境变量");
      expect(await stored()).toEqual({ proxy_mode: "none", proxy_host: "127.0.0.1", proxy_port: 7890 });

      await choose("跟随系统代理");
      expect(callsOf(ipc, "update_config")).toEqual([{ proxyMode: "none" }, { proxyMode: "system" }]);

      await choose("SOCKS5 代理");
      expect(callsOf(ipc, "update_config")).toEqual([{ proxyMode: "none" }, { proxyMode: "system" }, { proxyMode: "socks5", proxyHost: "127.0.0.1", proxyPort: 7890 }]);
      expect(await stored()).toEqual({ proxy_mode: "socks5", proxy_host: "127.0.0.1", proxy_port: 7890 });
      expect(shownMode()).toBe("SOCKS5 代理");
    });

    it("选了手动代理、没应用就改回原来的方式：不写，没应用的主机与端口一起收起，下次从存下的值开始", async () => {
      await mount("download");
      await choose("HTTP 代理");
      type(hostInput(), "10.0.0.2");
      type(portInput(), "3128x");
      await choose("跟随系统代理");
      expect(shownMode()).toBe("跟随系统代理");
      expect(hostInput()).toBeUndefined();
      await choose("HTTP 代理");
      expect([hostInput()?.value, portInput()?.value]).toEqual(["", ""]);
      expect(callsOf(ipc, "update_config")).toEqual([]);
    });

    it("写入中按钮转圈、回车不重复写；失败后下拉回到原来的方式，error 通知点名「代理」、正文给原因，配置没变", async () => {
      const write = deferred<null>();
      ipc.overrides.set("update_config", () => write.promise);
      await mount("download");
      await choose("HTTP 代理");
      type(hostInput(), "127.0.0.1");
      type(portInput(), "7890");
      await click(applyButton());
      await enter(hostInput());
      expect(callsOf(ipc, "update_config")).toEqual([{ proxyMode: "http", proxyHost: "127.0.0.1", proxyPort: 7890 }]);
      expect(shownMode()).toBe("HTTP 代理");
      expect(applyButton().getAttribute("aria-busy")).toBe("true");

      write.reject(new IpcError("invalid_argument", "代理主机 127.0.0.1 不合法：请只填写主机名或 IP，端口单独填写"));
      await flush();
      expect(shownMode()).toBe("跟随系统代理");
      expect(hostInput()).toBeUndefined();
      expect(toasts()).toContainEqual({ tone: "error", title: "无法保存「代理」", body: "代理主机 127.0.0.1 不合法：请只填写主机名或 IP，端口单独填写" });
      expect(await stored()).toEqual({ proxy_mode: "system", proxy_host: "", proxy_port: null });
    });
  });
});

/** 去掉退场中的块之后的文字。 */
function liveText(root: Element = document.body): string {
  const copy = root.cloneNode(true) as Element;
  for (const leaving of copy.querySelectorAll("[inert]")) leaving.remove();
  return copy.textContent ?? "";
}

describe("设置页：Java", () => {
  beforeEach(() => {
    ipc.overrides.set("list_instances", () => [
      instanceDto("生存", { java_major: 21 }),
      instanceDto("怀旧", { java_major: 8, mc_version: "1.12.2" }),
      instanceDto("新快照", { java_major: 25, mc_version: "26.1" }),
    ]);
  });

  it("列出探测到的运行时与需要它的实例数；缺的主版本按自动下载开关给出提醒", async () => {
    await mount("java");
    expect(radio("自动选择").getAttribute("aria-checked")).toBe("true");
    expect(text()).toContain("按每个实例的游戏版本选择匹配的主版本：Java 25 / Java 21 / Java 8，缺少时自动下载。");
    expect(text()).toContain("1 个实例需要 Java 21");
    expect(text()).toContain("缺少 Java 25，首次启动对应实例时将自动下载。");
    await click(button("自动下载 Java"));
    expect(callsOf(ipc, "update_config")).toEqual([{ autoDownloadJava: false }]);
    expect(text()).toContain("缺少 Java 25，对应实例将启动失败。请在下方手动下载，或开启「自动下载 Java」。");
  });

  it("一个运行时都没扫到：列表位置换成空状态，缺版本的提醒照常出现", async () => {
    ipc.overrides.set("detect_java", () => []);
    await mount("java");
    expect(text()).toContain("未在本机找到 Java");
    expect(text()).toContain("首次启动时将自动下载");
    expect(text()).toContain("缺少 Java 25、Java 21、Java 8，首次启动对应实例时将自动下载。");
    expect(all('[role="radio"]')).toEqual([]);
  });

  it("扫描出错：列表位置换成写着原因的说明块，重试是文字之后的幽灵小按钮，点了再扫一次", async () => {
    let fail = true;
    ipc.overrides.set("detect_java", async (args) => {
      if (fail) throw new Error("拒绝访问 C:\\Program Files\\Java");
      return mockInvoke("detect_java", args);
    });
    await mount("java");
    const alert = section("Java 运行时").querySelector<HTMLElement>('[data-tone="danger"]');
    if (alert === null) throw new Error("Java 卡里没有读失败的说明块");
    expect(alert.textContent).toBe("扫描 Java 时出错拒绝访问 C:\\Program Files\\Java重试");
    const retry = [...alert.querySelectorAll<HTMLButtonElement>("button")];
    expect(retry.map((b) => [b.textContent, b.dataset.variant, b.dataset.size])).toEqual([["重试", "ghost", "sm"]]);

    fail = false;
    const before = callsOf(ipc, "detect_java").length;
    await click(retry[0]);
    expect(callsOf(ipc, "detect_java")).toHaveLength(before + 1);
    expect(radio("自动选择").getAttribute("aria-checked")).toBe("true");
  });

  it("本机扫出 7 个运行时：列表照常列出全部 8 项（含自动选择），可以选中最后一个", async () => {
    const runtimes = [8, 11, 16, 17, 21, 22, 25].map((major) => ({
      path: `C:\\Java\\jdk-${major}\\bin\\java.exe`,
      version: { major, minor: 0, security: 1, patch: 0, build: 1, raw: `${major}.0.1` },
      is_64bit: true,
      vendor: "Eclipse Adoptium",
      source: "common_dir",
      missing_files: [],
    }));
    ipc.overrides.set("detect_java", () => runtimes);
    await mount("java");
    expect(all('[role="radio"]')).toHaveLength(8);
    await click(radio("Java 8"));
    expect(callsOf(ipc, "update_config")).toEqual([{ defaultJava: "C:\\Java\\jdk-8\\bin\\java.exe" }]);
  });

  it("固定成某个运行时：写入路径并出现固定提醒", async () => {
    await mount("java");
    await click(radio("Java 8"));
    expect(callsOf(ipc, "update_config")).toEqual([{ defaultJava: "C:\\Program Files\\Java\\jre1.8.0_421\\bin\\java.exe" }]);
    expect(radio("Java 8").getAttribute("aria-checked")).toBe("true");
    expect(text()).toContain("固定为单一 Java 后，需要其他主版本的实例");
  });

  describe("固定的默认 Java 已不在扫描结果里", () => {
    const JRE8 = "C:\\Program Files\\Java\\jre1.8.0_421\\bin\\java.exe";
    const JDK21 = "C:\\Program Files\\Eclipse Adoptium\\jdk-21.0.5.11-hotspot\\bin\\java.exe";
    const jdk21 = {
      path: JDK21,
      version: { major: 21, minor: 0, security: 5, patch: 0, build: 11, raw: "21.0.5" },
      is_64bit: true,
      vendor: "Eclipse Adoptium",
      source: "registry",
      missing_files: [],
    };
    const warnTitle = "未找到默认 Java，跟随全局的实例将启动失败";

    beforeEach(async () => {
      // 「重新选择」把选项平滑地带进视口；jsdom 没有 scrollIntoView
      Object.defineProperty(Element.prototype, "scrollIntoView", { value: vi.fn(), configurable: true, writable: true });
      // 先在假后端里固定 Java 8，再让扫描只报出 Java 21：等于那个 Java 8 被卸载了
      await mockInvoke("update_config", { defaultJava: JRE8 });
    });

    afterEach(() => {
      Reflect.deleteProperty(Element.prototype, "scrollIntoView");
    });

    it("列表一项都不选中，给出带路径的专门提醒，「改回自动选择」写回 auto", async () => {
      ipc.overrides.set("detect_java", () => [jdk21]);
      await mount("java");
      expect(all('[role="radio"]').map((r) => r.getAttribute("aria-checked"))).toEqual(["false", "false"]);
      const alert = all('[role="alert"]').find((el) => el.textContent?.includes(warnTitle));
      if (alert === undefined) throw new Error("没有出现固定 Java 找不到的提醒");
      expect(alert.textContent).toContain(JRE8);
      expect(text()).not.toContain("固定为单一 Java 后");
      expect([...alert.querySelectorAll("button")].map((b) => b.textContent)).toEqual(["改回自动选择", "重新选择"]);

      await click(button("改回自动选择"));
      expect(callsOf(ipc, "update_config")).toEqual([{ defaultJava: "auto" }]);
      expect(radio("自动选择").getAttribute("aria-checked")).toBe("true");
      expect(liveText()).not.toContain(warnTitle);
    });

    it("扫描结果里的路径只差大小写：不报找不到，列表里照常选中它", async () => {
      ipc.overrides.set("detect_java", () => [{ ...jdk21, path: JRE8.toUpperCase(), version: { major: 8, minor: 0, security: 0, patch: 0, build: 421, raw: "1.8.0_421" } }]);
      await mount("java");
      expect(radio("Java 8").getAttribute("aria-checked")).toBe("true");
      expect(text()).not.toContain(warnTitle);
    });

    it("「重新选择」把焦点移到列表里第一个运行时，不改写设置", async () => {
      ipc.overrides.set("detect_java", () => [jdk21]);
      await mount("java");
      await click(button("重新选择"));
      expect(document.activeElement).toBe(radio("Java 21"));
      expect(callsOf(ipc, "update_config")).toEqual([]);
      expect(text()).toContain(warnTitle);
    });

    it("排在最前的运行时不完整：「重新选择」跳过它，焦点落到第一个能选的运行时", async () => {
      const jdk17 = { ...jdk21, path: "D:\\Java\\jdk-17\\bin\\java.exe", version: { major: 17, minor: 0, security: 12, patch: 0, build: 7, raw: "17.0.12" } };
      ipc.overrides.set("detect_java", () => [{ ...jdk21, missing_files: ["lib/modules"] }, jdk17]);
      await mount("java");
      await click(button("重新选择"));
      expect(document.activeElement).toBe(radio("Java 17"));
      expect(callsOf(ipc, "update_config")).toEqual([]);
    });

    it("扫到的运行时全都不完整：列表还在，但只给「改回自动选择」", async () => {
      ipc.overrides.set("detect_java", () => [{ ...jdk21, missing_files: ["lib/modules"] }]);
      await mount("java");
      expect(radio("Java 21").disabled).toBe(true);
      const alert = all('[role="alert"]').find((el) => el.textContent?.includes(warnTitle));
      if (alert === undefined) throw new Error("没有出现固定 Java 找不到的提醒");
      expect([...alert.querySelectorAll("button")].map((b) => b.textContent)).toEqual(["改回自动选择"]);
    });

    it("一个运行时都没扫到：只给「改回自动选择」，没有可重新选的", async () => {
      ipc.overrides.set("detect_java", () => []);
      await mount("java");
      expect(text()).toContain("未在本机找到 Java");
      const alert = all('[role="alert"]').find((el) => el.textContent?.includes(warnTitle));
      if (alert === undefined) throw new Error("没有出现固定 Java 找不到的提醒");
      expect(alert.textContent).toContain(JRE8);
      expect([...alert.querySelectorAll("button")].map((b) => b.textContent)).toEqual(["改回自动选择"]);
    });
  });

  describe("同一张卡里的提醒", () => {
    // 假后端只接受它自己列出的路径：沿用它的 Java 8，把扫描结果改成 32 位
    const X86 = "C:\\Program Files\\Java\\jre1.8.0_421\\bin\\java.exe";
    const x86 = {
      path: X86,
      version: { major: 8, minor: 0, security: 0, patch: 0, build: 421, raw: "1.8.0_421" },
      is_64bit: false,
      vendor: "Oracle",
      source: "registry",
      missing_files: [],
    };
    /** 说明块带色调，提醒行没有；两者都要播报，信息色调的说明块用礼貌式。 */
    const callouts = () => live(':is([role="alert"], [role="status"])[data-tone]');
    const reminderRows = () => live('[role="alert"]:not([data-tone])').map((el) => el.textContent);
    const missingPinned = "缺少 Java 25、Java 21。默认 Java 固定后不会自动下载。请在下方手动下载，再到实例设置中单独指定。";
    const bits32 = "32 位 Java 最多只能使用约 1.5 GB 内存，已安装 Mod 的实例很容易内存不足。";

    it("固定了 32 位 Java 又缺版本：只有一条说明块写固定的后果，其余逐行列在下面", async () => {
      ipc.overrides.set("detect_java", () => [x86]);
      await mockInvoke("update_config", { defaultJava: X86 });
      await mount("java");
      expect(callouts().map((el) => el.dataset.tone)).toEqual(["warn"]);
      expect(callouts()[0].textContent).toContain("固定为单一 Java 后");
      expect(reminderRows()).toEqual([missingPinned, bits32]);
      expect(text()).not.toContain("首次启动对应实例时将自动下载");
    });

    it("固定的 Java 找不到又缺版本：说明块留给找不到，两个按钮还在，缺版本写成提醒行", async () => {
      ipc.overrides.set("detect_java", () => []);
      await mockInvoke("update_config", { defaultJava: X86 });
      await mount("java");
      expect(callouts()).toHaveLength(1);
      expect(callouts()[0].textContent).toContain("未找到默认 Java，跟随全局的实例将启动失败");
      expect(callouts()[0].textContent).toContain(X86);
      expect([...callouts()[0].querySelectorAll("button")].map((b) => b.textContent)).toEqual(["改回自动选择"]);
      expect(reminderRows()).toEqual(["缺少 Java 25、Java 21、Java 8。默认 Java 固定后不会自动下载。请在下方手动下载，再到实例设置中单独指定。"]);
    });

    it("改回自动选择后只剩缺版本一条，回到说明块，也回到按开关写的文案", async () => {
      ipc.overrides.set("detect_java", () => [x86]);
      await mockInvoke("update_config", { defaultJava: X86 });
      await mount("java");
      await click(radio("自动选择"));
      expect(callouts().map((el) => [el.dataset.tone, el.textContent])).toEqual([["info", "缺少 Java 25、Java 21，首次启动对应实例时将自动下载。"]]);
      expect(reminderRows()).toEqual([]);
    });
  });

  it("重新扫描：再发一次探测，完成后报告找到的个数", async () => {
    await mount("java");
    expect(callsOf(ipc, "detect_java")).toHaveLength(1);
    await click(button("重新扫描"));
    expect(callsOf(ipc, "detect_java")).toHaveLength(2);
    expect(toasts()).toContainEqual({ tone: "success", title: "扫描完成，找到 2 个 Java 运行时", body: undefined });
  });

  it("下载运行时：按选中的主版本入队一个 Java 任务", async () => {
    await mount("java");
    expect(button("要下载的主版本").textContent).toContain("Java 25");
    await click(contentButton("下载"));
    const java = launcher.state.tasks.filter((t) => t.kind === "java" && t.status !== "done");
    expect(java.map((t) => t.spec)).toEqual([{ command: "install_java", args: { requiredMajor: 25 } }]);
    expect(toasts()).toContainEqual({ tone: "info", title: "已加入下载队列：Java 25", body: undefined });
  });

  describe("更新托管的 Java", () => {
    const MANAGED_21 = "D:\\Games\\Launcher\\runtime\\21\\bin\\java.exe";
    const managed21 = () => installation(MANAGED_21, 21, { source: "managed", vendor: "Mojang" });
    const rows = () => live('ul[aria-label="可更新的托管 Java"] > li').map((row) => row.textContent);
    // 假后端的任务记录里还有一条早已完成的自动下载，只看这里排的更新任务
    const updateTasks = () => launcher.state.tasks.filter((t) => t.spec.command === "update_java");
    const finishTasks = () =>
      act(async () => {
        await vi.advanceTimersByTimeAsync(1000);
      });

    it("列出托管目录里的版本与清单上的版本，点「更新」排一个更新任务；换上新版本后通知，这一行随之移走", async () => {
      setMockJavaInstallations([managed21(), installation("C:\\Java\\jdk-17\\bin\\java.exe", 17)]);
      await mount("java");
      const card = section("下载运行时");
      expect(card.textContent).toContain("可更新的托管 Java");
      // 系统里别处装的 Java 17 不列
      expect(rows()).toEqual(["Java 2121.0.5 → 21.0.7更新"]);

      await click(contentButton("更新"));
      expect(updateTasks().map((t) => [t.title, t.status, t.spec])).toEqual([["更新 Java 21", "running", { command: "update_java", args: { requiredMajor: 21 } }]]);
      expect(toasts()).toContainEqual({ tone: "info", title: "已加入下载队列：更新 Java 21", body: undefined });
      expect(contentButton("更新").getAttribute("aria-busy")).toBe("true");

      await finishTasks();
      await flush();
      expect(updateTasks().map((t) => [t.status, t.detail])).toEqual([["done", "Mojang 21.0.7 · 已更新"]]);
      expect(toasts()).toContainEqual({ tone: "success", title: "Java 21 已更新到 21.0.7", body: undefined });
      expect(rows()).toEqual([]);
    });

    it("旧版本正被使用：新版本只下载不替换，通知说明下次更新时替换，这一行留着", async () => {
      setMockJavaInstallations([managed21()]);
      setMockJavaRuntimeInUse(21, true);
      await mount("java");
      await click(contentButton("更新"));
      await finishTasks();
      await flush();
      expect(updateTasks().map((t) => [t.status, t.detail])).toEqual([["done", "Mojang 21.0.7 · 等待替换"]]);
      expect(toasts()).toContainEqual({ tone: "info", title: "Java 21 正在使用中，暂未更新", body: "新版本 21.0.7 已下载，将在下次更新时替换" });
      expect(rows()).toEqual(["Java 2121.0.5 → 21.0.7更新"]);
    });

    it("检查失败：原位写出原因，点重试再查一次", async () => {
      setMockJavaInstallations([managed21()]);
      let fail = true;
      ipc.overrides.set("check_java_updates", async (args) => {
        if (fail) throw new Error("连接 piston-meta.mojang.com 超时");
        return mockInvoke("check_java_updates", args);
      });
      await mount("java");
      const alert = section("下载运行时").querySelector<HTMLElement>('[data-tone="danger"]');
      if (alert === null) throw new Error("下载卡里没有检查失败的说明块");
      expect(alert.textContent).toBe("无法检查 Java 更新连接 piston-meta.mojang.com 超时重试");
      fail = false;
      await click(alert.querySelector<HTMLButtonElement>("button") ?? alert);
      expect(rows()).toEqual(["Java 2121.0.5 → 21.0.7更新"]);
    });
  });

  describe("下载运行时的默认主版本", () => {
    const instancesNeed = (...majors: number[]) =>
      ipc.overrides.set("list_instances", () => majors.map((major) => instanceDto(`要 Java ${major}`, { java_major: major })));
    const installed = (...majors: number[]) => setMockJavaInstallations(majors.map((major) => installation(`C:\\Java\\jdk-${major}\\bin\\java.exe`, major)));
    const shown = () => button("要下载的主版本").textContent;

    it("缺一个：实例要 21 和 17、本机只装了 21，默认选 17，点下载入队的也是 17", async () => {
      instancesNeed(21, 17);
      installed(21);
      await mount("java");
      expect(shown()).toContain("Java 17");
      await click(contentButton("下载"));
      const java = launcher.state.tasks.filter((t) => t.kind === "java" && t.status !== "done");
      expect(java.map((t) => t.spec)).toEqual([{ command: "install_java", args: { requiredMajor: 17 } }]);
    });

    it("缺多个：选缺的里最高的，而不是实例要求里最高的", async () => {
      instancesNeed(25, 17, 8);
      installed(25);
      await mount("java");
      expect(shown()).toContain("Java 17");
    });

    it("都不缺：保持实例要求里最高的主版本", async () => {
      instancesNeed(21, 17);
      installed(21, 17);
      await mount("java");
      expect(shown()).toContain("Java 21");
    });

    it("没手动选过：默认跟着扫描结果走，补上一个就换到下一个缺的，全补齐后回到最高的", async () => {
      instancesNeed(21, 17, 8);
      installed(21);
      await mount("java");
      expect(shown()).toContain("Java 17");
      installed(21, 17);
      await click(button("重新扫描"));
      expect(shown()).toContain("Java 8");
      installed(21, 17, 8);
      await click(button("重新扫描"));
      expect(shown()).toContain("Java 21");
    });

    it("手动选过的不被扫描结果改掉", async () => {
      instancesNeed(21, 17, 8);
      installed(21);
      await mount("java");
      await click(button("要下载的主版本"));
      const option = all('[role="option"]').find((o) => o.textContent?.startsWith("Java 8"));
      if (option === undefined) throw new Error("「要下载的主版本」里没有 Java 8");
      await click(option);
      expect(shown()).toContain("Java 8");
      installed(21, 8);
      await click(button("重新扫描"));
      expect(shown()).toContain("Java 8");
    });

    it("首次扫描还没回来：先按都不缺显示最高的，回来后换到缺的那个", async () => {
      const scan = deferred<JavaInstallationDto[]>();
      instancesNeed(21, 17);
      ipc.overrides.set("detect_java", () => scan.promise);
      await mount("java");
      expect(shown()).toContain("Java 21");
      await act(async () => {
        scan.resolve([installation("C:\\Java\\jdk-21\\bin\\java.exe", 21)]);
        await settle(20);
      });
      expect(shown()).toContain("Java 17");
    });

    it("首次扫描还没回来：下载带原因禁用，点了不入队；回来后入队的是缺的那个，而不是最高的", async () => {
      const scan = deferred<JavaInstallationDto[]>();
      instancesNeed(21, 17);
      ipc.overrides.set("detect_java", () => scan.promise);
      await mount("java");
      const javaTasks = () => launcher.state.tasks.filter((t) => t.kind === "java" && t.status !== "done").map((t) => t.spec);

      expect(contentButton("下载").getAttribute("aria-disabled")).toBe("true");
      const host = contentButton("下载").closest("[data-tooltip-host]");
      if (host === null) throw new Error("「下载」外面没有提示宿主");
      act(() => {
        host.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1000);
      });
      expect(document.querySelector('[role="tooltip"]')?.textContent).toBe("正在扫描本机的 Java，扫描完成后才能得知缺少的版本");
      await click(contentButton("下载"));
      expect(javaTasks()).toEqual([]);

      await act(async () => {
        scan.resolve([installation("C:\\Java\\jdk-21\\bin\\java.exe", 21)]);
        await settle(20);
      });
      expect(contentButton("下载").getAttribute("aria-disabled")).toBeNull();
      await click(contentButton("下载"));
      expect(javaTasks()).toEqual([{ command: "install_java", args: { requiredMajor: 17 } }]);
    });

    it("首次扫描就失败：说不出缺哪个，按都不缺显示最高的，下载照常可点", async () => {
      instancesNeed(21, 17);
      ipc.overrides.set("detect_java", () => {
        throw new Error("拒绝访问");
      });
      await mount("java");
      expect(text()).toContain("扫描 Java 时出错");
      expect(shown()).toContain("Java 21");
      expect(contentButton("下载").getAttribute("aria-disabled")).toBeNull();
    });

    it("重新扫描失败：沿用上一次的结果，下拉留在缺的那个上", async () => {
      instancesNeed(21, 17);
      installed(21);
      await mount("java");
      expect(shown()).toContain("Java 17");
      ipc.overrides.set("detect_java", () => {
        throw new Error("拒绝访问");
      });
      await click(button("重新扫描"));
      expect(text()).toContain("扫描 Java 时出错");
      expect(shown()).toContain("Java 17");
    });
  });
});

const JRE8 = "C:\\Program Files\\Java\\jre1.8.0_421\\bin\\java.exe";
const MANUAL_LIST = 'ul[aria-label="手动添加的 Java"]';

function installation(path: string, major: number, overrides: Partial<JavaInstallationDto> = {}): JavaInstallationDto {
  return {
    path,
    version: { major, minor: 0, security: 5, patch: 0, build: 0, raw: `${major}.0.5` },
    is_64bit: true,
    vendor: "Eclipse Adoptium",
    source: "registry",
    missing_files: [],
    ...overrides,
  };
}

const pickNext = (path: string | null) => vi.mocked(pickFile).mockResolvedValueOnce(path);

/** 「手动添加的 Java」区块里路径为 path 的那一行。 */
function manualRow(path: string): HTMLElement {
  const row = all(`${MANUAL_LIST} > li`).find((li) => li.textContent?.includes(path));
  if (row === undefined) throw new Error(`手动添加的 Java 里没有 ${path}`);
  return row;
}

function removeButton(path: string): HTMLButtonElement {
  const found = [...manualRow(path).querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.trim() === "移除");
  if (found === undefined) throw new Error(`${path} 那一行没有「移除」`);
  return found;
}

describe("设置页：Java · 手动添加与不完整的运行时", () => {
  beforeEach(() => {
    vi.mocked(pickFile).mockClear();
    ipc.overrides.set("list_instances", () => [
      instanceDto("生存", { java_major: 21 }),
      instanceDto("怀旧", { java_major: 8, mc_version: "1.12.2" }),
      instanceDto("新快照", { java_major: 25, mc_version: "26.1" }),
    ]);
  });

  it("选择框开着时再点「添加 Java」不再开第二个；关掉之后按钮恢复", async () => {
    const picking = deferred<string | null>();
    vi.mocked(pickFile).mockReturnValueOnce(picking.promise);
    await mount("java");
    await click(button("添加 Java"));
    await click(button("添加 Java"));
    expect(vi.mocked(pickFile)).toHaveBeenCalledTimes(1);
    expect(button("添加 Java").getAttribute("aria-busy")).toBe("true");

    picking.resolve(null);
    await flush();
    expect(button("添加 Java").getAttribute("aria-busy")).toBeNull();
    expect(callsOf(ipc, "add_java_path")).toEqual([]);
  });

  it("添加 Java：选中的 javaw.exe 交给 add_java_path，列表刷新出按 java.exe 记下的「手动添加」项，并提示加了哪个", async () => {
    await mount("java");
    const configReads = callsOf(ipc, "get_config").length;
    pickNext("D:\\Java\\jdk-17.0.12\\bin\\javaw.exe");
    await click(button("添加 Java"));
    expect(vi.mocked(pickFile).mock.calls.map((c) => c[0])).toEqual([{ title: "选择 java.exe 或 javaw.exe", filter: { name: "Java 可执行文件", extensions: ["exe"] } }]);
    expect(callsOf(ipc, "add_java_path")).toEqual([{ path: "D:\\Java\\jdk-17.0.12\\bin\\javaw.exe" }]);
    expect(callsOf(ipc, "detect_java")).toHaveLength(2);
    expect(callsOf(ipc, "get_config")).toHaveLength(configReads + 1);
    const added = radio("Java 17");
    expect(added.textContent).toContain("手动添加");
    expect(added.textContent).toContain("D:\\Java\\jdk-17.0.12\\bin\\java.exe");
    expect(added.disabled).toBe(false);
    expect(toasts()).toContainEqual({ tone: "success", title: "已添加 Java 17", body: "Eclipse Adoptium 17.0.2" });
    const row = manualRow("D:\\Java\\jdk-17.0.12\\bin\\java.exe");
    expect(row.textContent).toContain("Java 17 · Eclipse Adoptium 17.0.2");
    expect(row.textContent).not.toContain("不完整");
    expect(all(`${MANUAL_LIST} > li`)).toHaveLength(1);
  });

  it("添加 Java：取消选择什么都不做；识别期间按钮转圈，结束后恢复", async () => {
    await mount("java");
    const before = toasts().length;
    pickNext(null);
    await click(button("添加 Java"));
    expect(callsOf(ipc, "add_java_path")).toEqual([]);
    expect(toasts()).toHaveLength(before);

    const gate = deferred<void>();
    ipc.overrides.set("add_java_path", async (args) => {
      await gate.promise;
      return mockInvoke("add_java_path", args);
    });
    pickNext("D:\\Java\\jdk-21\\bin\\java.exe");
    await click(button("添加 Java"));
    expect(button("添加 Java").getAttribute("aria-busy")).toBe("true");
    await act(async () => {
      gate.resolve();
      await settle(20);
    });
    expect(button("添加 Java").getAttribute("aria-busy")).toBeNull();
    expect(callsOf(ipc, "add_java_path")).toEqual([{ path: "D:\\Java\\jdk-21\\bin\\java.exe" }]);
    expect(toasts()).toContainEqual({ tone: "success", title: "已添加 Java 21", body: "Eclipse Adoptium 21.0.2" });
  });

  it("添加 Java：后端拒绝时报「无法添加 Java」、正文是后端原文，列表与记录都不变", async () => {
    await mount("java");
    pickNext("D:\\Tools\\launcher.exe");
    await click(button("添加 Java"));
    pickNext("D:\\broken\\jdk-21\\bin\\java.exe");
    await click(button("添加 Java"));
    expect(callsOf(ipc, "add_java_path")).toEqual([{ path: "D:\\Tools\\launcher.exe" }, { path: "D:\\broken\\jdk-21\\bin\\java.exe" }]);
    expect(toasts().filter((t) => t.tone === "error")).toEqual([
      { tone: "error", title: "无法添加 Java", body: "只能添加 java.exe 或 javaw.exe：D:\\Tools\\launcher.exe" },
      { tone: "error", title: "无法添加 Java", body: "此 Java 缺少 release、lib/modules，可能未完整安装：D:\\broken\\jdk-21\\bin\\java.exe" },
    ]);
    expect(callsOf(ipc, "detect_java")).toHaveLength(1);
    expect(document.querySelector(MANUAL_LIST)).toBeNull();
  });

  it("一个运行时都没扫到：手动添加的记录照样列出来，标识别不出、能移除", async () => {
    const gone = "D:\\Java\\jdk-17.0.12\\bin\\java.exe";
    await mockInvoke("add_java_path", { path: gone });
    setMockJavaInstallations([]);
    await mount("java");
    expect(text()).toContain("未在本机找到 Java");
    expect(all('[role="radio"]')).toEqual([]);
    expect(manualRow(gone).textContent).toContain("无法识别");
    await click(removeButton(gone));
    expect(callsOf(ipc, "remove_java_path")).toEqual([{ path: gone }]);
    expect(live(MANUAL_LIST)).toEqual([]);
  });

  it("不完整的运行时：标「不完整」并写出缺的文件，单选项禁用；只有它时照样提示还缺这个主版本", async () => {
    const broken = "D:\\Java\\jdk-21-partial\\bin\\java.exe";
    await mockInvoke("add_java_path", { path: broken });
    setMockJavaInstallations([installation(broken, 21, { source: "manual", missing_files: ["release", "lib/modules"] }), installation(JRE8, 8)]);
    await mount("java");
    const tile = radio("Java 21");
    expect(tile.textContent).toContain("不完整");
    expect(tile.textContent).toContain("缺少 release、lib/modules，自动选择将跳过此运行时");
    expect(tile.disabled).toBe(true);
    expect(radio("Java 8").disabled).toBe(false);
    expect(text()).toContain("缺少 Java 25、Java 21，首次启动对应实例时将自动下载。");
    const row = manualRow(broken);
    expect(row.textContent).toContain("Java 21 · Eclipse Adoptium 21.0.5");
    expect(row.textContent).toContain("不完整");
    await click(tile);
    expect(callsOf(ipc, "update_config")).toEqual([]);
  });

  it("已经设为默认的不完整运行时照常显示为选中；改回自动选择之后就不能再选它", async () => {
    const broken = "D:\\Java\\jdk-21-partial\\bin\\java.exe";
    setMockJavaInstallations([installation(broken, 21, { missing_files: ["lib/modules"] }), installation(JRE8, 8)]);
    await mockInvoke("update_config", { defaultJava: broken });
    await mount("java");
    expect(radio("Java 21").getAttribute("aria-checked")).toBe("true");
    expect(radio("Java 21").disabled).toBe(false);
    await click(radio("自动选择"));
    expect(callsOf(ipc, "update_config")).toEqual([{ defaultJava: "auto" }]);
    expect(radio("Java 21").disabled).toBe(true);
  });

  it("托管的 Java 不完整时不算装了，「下载」照常可点；完整的才带原因禁用", async () => {
    const managed = "D:\\Games\\Launcher\\runtime\\25\\bin\\java.exe";
    // 只留要 Java 25 的实例：还缺别的主版本时，25 装齐后默认会换到缺的那个
    ipc.overrides.set("list_instances", () => [instanceDto("新快照", { java_major: 25, mc_version: "26.1" })]);
    setMockJavaInstallations([installation(managed, 25, { source: "managed", missing_files: ["lib/modules"] })]);
    await mount("java");
    expect(button("要下载的主版本").textContent).toContain("Java 25");
    expect(contentButton("下载").getAttribute("aria-disabled")).toBeNull();
    setMockJavaInstallations([installation(managed, 25, { source: "managed" })]);
    await click(button("重新扫描"));
    expect(button("要下载的主版本").textContent).toContain("Java 25");
    expect(contentButton("下载").getAttribute("aria-disabled")).toBe("true");
  });

  it("移除手动添加的 Java：用 { path } 调 remove_java_path；移除的正是默认 Java 时默认改回自动选择并写明", async () => {
    const plain = "D:\\Java\\jdk-17\\bin\\java.exe";
    const pinned = "E:\\Portable\\jdk-25\\bin\\java.exe";
    await mockInvoke("add_java_path", { path: plain });
    await mockInvoke("add_java_path", { path: pinned });
    await mockInvoke("update_config", { defaultJava: pinned });
    await mount("java");
    expect(radio("Java 25").getAttribute("aria-checked")).toBe("true");
    expect(all(`${MANUAL_LIST} > li`)).toHaveLength(2);

    await click(removeButton(plain));
    expect(callsOf(ipc, "remove_java_path")).toEqual([{ path: plain }]);
    expect(toasts()).toContainEqual({ tone: "success", title: "已移除手动添加的 Java", body: undefined });
    // 移除的那一行还在淡出，已经标了 inert，不算列表的行
    expect(all(`${MANUAL_LIST} > li:not([inert])`)).toHaveLength(1);
    expect(radio("Java 25").getAttribute("aria-checked")).toBe("true");

    await click(removeButton(pinned));
    expect(callsOf(ipc, "remove_java_path")).toEqual([{ path: plain }, { path: pinned }]);
    expect(toasts()).toContainEqual({ tone: "success", title: "已移除手动添加的 Java", body: "默认 Java 已改回自动选择" });
    expect(radio("自动选择").getAttribute("aria-checked")).toBe("true");
    expect(live(MANUAL_LIST)).toEqual([]);
    expect(liveText()).not.toContain(pinned);
  });

  it("手动添加的记录这次识别不出：标「识别不出」并说明，不进单选列表，照样可以移除", async () => {
    const gone = "D:\\Java\\jdk-17\\bin\\java.exe";
    await mockInvoke("add_java_path", { path: gone });
    setMockJavaInstallations([installation(JRE8, 8)]);
    await mount("java");
    const row = manualRow(gone);
    expect(row.textContent).toContain("无法识别");
    expect(row.textContent).toContain("此位置当前无法识别 Java，文件可能已被移动");
    expect(all('[role="radio"]').some((r) => r.textContent?.includes(gone))).toBe(false);
    await click(removeButton(gone));
    expect(callsOf(ipc, "remove_java_path")).toEqual([{ path: gone }]);
    expect(live(MANUAL_LIST)).toEqual([]);
  });

  it("移除失败：报「无法移除 Java」、正文是原文，记录还在", async () => {
    const path = "D:\\Java\\jdk-17\\bin\\java.exe";
    await mockInvoke("add_java_path", { path });
    ipc.overrides.set("remove_java_path", () => {
      throw new IpcError("io", "写入 config.json 失败: 拒绝访问");
    });
    await mount("java");
    await click(removeButton(path));
    expect(toasts()).toContainEqual({ tone: "error", title: "无法移除 Java", body: "写入 config.json 失败: 拒绝访问" });
    expect(manualRow(path).textContent).toContain("Java 17");
  });
});

function gpuAdapter(name: string, over: Partial<GpuAdapterDto> = {}): GpuAdapterDto {
  return { name, vendor_id: 0x1002, dedicated_video_memory_mb: 16368, high_performance: false, power_saving: false, ...over };
}

describe("设置页：Java · 显卡", () => {
  it("两块显卡：说明块写出两块的名字，开关说明写出会用哪块；打开开关写入 preferDedicatedGpu", async () => {
    await mount("java");
    const card = section("显卡");
    expect(card.textContent).toContain(`${APP_NAME}启动的游戏所使用的显卡`);
    const note = card.querySelector('[data-tone="info"]');
    expect(note?.textContent).toBe("本机有两块显卡：Intel(R) UHD Graphics 与 NVIDIA GeForce RTX 4060 Laptop GPU。笔记本电脑常默认使用省电的显卡运行游戏，帧数明显偏低。");
    expect(card.textContent).toContain("启动前将本次使用的 Java 设为 Windows 图形设置中的「高性能」，游戏将使用 NVIDIA GeForce RTX 4060 Laptop GPU");
    expect(card.textContent).toContain("关闭后，已写入 Windows 的设置不会自动改回");
    const toggle = button("游戏使用独立显卡");
    expect(toggle.getAttribute("aria-checked")).toBe("false");
    await click(toggle);
    expect(callsOf(ipc, "update_config")).toEqual([{ preferDedicatedGpu: true }]);
    expect(button("游戏使用独立显卡").getAttribute("aria-checked")).toBe("true");
    expect((await mockInvoke<{ prefer_dedicated_gpu: boolean }>("get_config")).prefer_dedicated_gpu).toBe(true);
  });

  it("只有一块显卡：没有说明块，开关说明写明不会换显卡", async () => {
    setMockGpuAdapters({ adapters: [gpuAdapter("AMD Radeon RX 7800 XT", { high_performance: true, power_saving: true })], switchable: false });
    await mount("java");
    const card = section("显卡");
    expect(card.querySelector('[data-tone="info"]')).toBeNull();
    expect(card.textContent).not.toContain("本机有两块显卡");
    expect(card.textContent).toContain("本机只找到一块显卡，开启后也不会更换显卡");
  });

  it("两块显卡挑的是同一块：不提示切换，也不写会用哪块", async () => {
    setMockGpuAdapters({
      adapters: [gpuAdapter("NVIDIA RTX A4000", { vendor_id: 0x10de, high_performance: true, power_saving: true }), gpuAdapter("NVIDIA RTX A2000", { vendor_id: 0x10de })],
      switchable: false,
    });
    await mount("java");
    const card = section("显卡");
    expect(card.querySelector('[data-tone="info"]')).toBeNull();
    expect(card.textContent).toContain("启动前将本次使用的 Java 设为 Windows 图形设置中的「高性能」");
    expect(card.textContent).not.toContain("游戏将使用");
    expect(card.textContent).not.toContain("只找到一块显卡");
  });

  it("读取中：不放推测的骨架行（多数机器读完没有说明块），开关说明写正在读取，开关照常可用", async () => {
    const pending = deferred<unknown>();
    ipc.overrides.set("gpu_adapters", () => pending.promise);
    await mount("java");
    const card = section("显卡");
    expect(card.querySelector('[aria-busy="true"]')).not.toBeNull();
    expect(card.querySelector('[class*="skeleton"]')).toBeNull();
    expect(card.textContent).toContain("正在读取显卡信息");
    await click(button("游戏使用独立显卡"));
    expect(callsOf(ipc, "update_config")).toEqual([{ preferDedicatedGpu: true }]);
  });

  it("读不到显卡信息：卡内说明原因并可重试，开关照常可用", async () => {
    ipc.overrides.set("gpu_adapters", () => {
      throw new IpcError("gpu_query_failed", "枚举显卡失败: 不支持的接口", { hresult: "0x887A0004", causes: [] });
    });
    await mount("java");
    const card = section("显卡");
    expect(card.querySelector('[data-tone="danger"]')?.textContent).toContain("无法读取显卡信息枚举显卡失败: 不支持的接口");
    expect(card.textContent).toContain("启动前将本次使用的 Java 设为 Windows 图形设置中的「高性能」");
    expect(card.textContent).not.toContain("游戏将使用");
    await click(button("游戏使用独立显卡"));
    expect(callsOf(ipc, "update_config")).toEqual([{ preferDedicatedGpu: true }]);

    ipc.overrides.delete("gpu_adapters");
    const retry = [...card.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.trim() === "重试");
    if (retry === undefined) throw new Error("显卡卡里没有「重试」");
    expect([retry.dataset.variant, retry.dataset.size]).toEqual(["ghost", "sm"]);
    await click(retry);
    expect(callsOf(ipc, "gpu_adapters")).toHaveLength(2);
    expect(section("显卡").querySelector('[data-tone="info"]')?.textContent).toContain("Intel(R) UHD Graphics 与 NVIDIA GeForce RTX 4060 Laptop GPU");
  });
});

describe("设置页：全局启动参数与备份", () => {
  function typeField(label: string, value: string) {
    const input = all<HTMLInputElement | HTMLTextAreaElement>("input, textarea").find((el) => el.getAttribute("aria-label") === label);
    if (!input) throw new Error("未找到输入框");
    const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), "value")?.set;
    if (!setter) throw new Error("输入框没有赋值方法");
    act(() => {
      setter.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
  }

  it("窗口尺寸宽高各按自己的上下界校验，清除后保留全屏开关", async () => {
    const pick = async (label: string) => {
      await click(button(launchCopy.size));
      const option = all('[role="option"]').find((el) => el.closest("[data-exiting]") === null && el.textContent?.includes(label));
      if (!option) throw new Error(`未找到默认窗口选项「${label}」`);
      await click(option);
    };
    const invalid = (label: string) => all("input").find((el) => el.getAttribute("aria-label") === label)?.getAttribute("aria-invalid") === "true";
    await mount("game");
    await click(button(launchCopy.fullscreen));
    await pick(launchCopy.custom);
    for (const [width, height, bad] of [["7681", "4320", [true, false]], ["319", "240", [true, false]], ["7680", "4321", [false, true]], ["320", "239", [false, true]]] as const) {
      typeField(launchCopy.width, width);
      typeField(launchCopy.height, height);
      expect([invalid(launchCopy.width), invalid(launchCopy.height)]).toEqual(bad);
      expect(button(launchCopy.saveSize).getAttribute("aria-disabled")).toBe("true");
    }
    typeField(launchCopy.width, "7680");
    typeField(launchCopy.height, "240");
    await click(button(launchCopy.saveSize));
    expect(launcher.state.settings?.defaultResolution).toEqual({ width: 7680, height: 240 });
    await pick(launchCopy.unspecified);
    expect(callsOf(ipc, "update_config")).toEqual([{ defaultFullscreen: true }, { defaultResolution: { width: 7680, height: 240 } }, { clearDefaultResolution: true }]);
    expect(launcher.state.settings).toMatchObject({ defaultFullscreen: true, defaultResolution: null });
  });

  it("JVM 参数按空格和换行拆分，引号保留路径空格，重置还原草稿，清空保存写入空数组", async () => {
    await mount("game");
    typeField(launchCopy.jvm, '-Da=one -Db="C:\\My Files"\n-Xms1G');
    await click(button(launchCopy.saveArgs));
    expect(launcher.state.settings?.globalJvmArgs).toEqual(["-Da=one", "-Db=C:\\My Files", "-Xms1G"]);
    typeField(launchCopy.jvm, '"broken');
    expect(button(launchCopy.saveArgs).getAttribute("aria-disabled")).toBe("true");
    await click(button(launchCopy.reset));
    expect(all<HTMLTextAreaElement>("textarea")[0].value).toContain('"-Db=C:\\My Files"');
    typeField(launchCopy.jvm, "");
    await click(button(launchCopy.saveArgs));
    expect(launcher.state.settings?.globalJvmArgs).toEqual([]);
  });

  it("环境变量阻止保留名、空名、等号与大小写重名，增删整组写入", async () => {
    await mount("game");
    for (const name of ["  ", "a=b", "Path", "java_tool_options", "_java_options", "JDK_JAVA_OPTIONS"]) {
      typeField(launchCopy.name, name);
      expect(button(launchCopy.add).getAttribute("aria-disabled")).toBe("true");
    }
    typeField(launchCopy.name, "  TEST_KEY ");
    typeField(launchCopy.value, "one=two");
    await click(button(launchCopy.add));
    expect(launcher.state.settings?.globalEnvVars).toEqual([{ name: "TEST_KEY", value: "one=two" }]);
    typeField(launchCopy.name, "test_key");
    expect(button(launchCopy.add).getAttribute("aria-disabled")).toBe("true");
    await click(button(launchCopy.remove));
    expect(launcher.state.settings?.globalEnvVars).toEqual([]);
  });

  it("从选择的实例打开应用设置弹窗", async () => {
    ipc.overrides.set("list_instances", () => [instanceDto("A")]);
    ipc.overrides.set("game_settings_backup", () => null);
    ipc.overrides.set("game_settings_plan", () => ({ parts: [], targets: [], servers_unreadable: false }));
    await mount("game");
    expect(section(launchCopy.window).textContent).toContain(launchCopy.fullscreen);
    await click(button(launchCopy.share));
    expect(callsOf(ipc, "game_settings_plan")).toEqual([{ id: "A" }]);
    expect(openDialogs()).toHaveLength(1);
  });

  it("有备份时可恢复所选实例上次覆盖前的设置", async () => {
    ipc.overrides.set("list_instances", () => [instanceDto("A")]);
    ipc.overrides.set("game_settings_backup", () => ({ source: "B", applied_at: 1700000000000 }));
    await mount("game");
    await click(button(launchCopy.restore));
    expect(openDialogs()[0].textContent).toContain("B");
  });

  const source = { scope: "instance", id: "Old" };
  const archive = { file: "backup.zip", kind: "manual", created_at: 1700000000000, size_bytes: 512, level_name: "Level" };
  const world = { source, world: "world", source_exists: false, backups: [archive], total_bytes: 512 };

  it("没有实例仍可打开目录和导出已删除实例的备份，恢复按钮禁用；导出排进任务队列，进行中弹窗照常可用、可关", async () => {
    ipc.overrides.set("list_instances", () => []);
    ipc.overrides.set("list_all_world_backups", () => ({ worlds: [world], unreadable: [], backups_dir: "D:\\Backups" }));
    ipc.overrides.set("open_world_backups_dir", () => null);
    const destination = "D:\\Backup.zip";
    const copied = deferred<{ path: string; size_bytes: number }>();
    ipc.overrides.set("export_world_backup_archive", () => copied.promise);
    onTestFinished(() => void vi.mocked(pickSaveFile).mockClear());
    vi.mocked(pickSaveFile).mockResolvedValueOnce(destination);
    await mount("storage");
    expect(callsOf(ipc, "list_all_world_backups")).toEqual([]);
    await click(button(backups.openFolder));
    expect(callsOf(ipc, "open_world_backups_dir")).toHaveLength(1);
    await click(button(backups.manage));
    expect(openDialogs()[0].textContent).toContain(backups.noTarget);
    expect(openDialogs()[0].textContent).toContain("Old");
    expect(openDialogs()[0].querySelector('[data-tone="warn"]')?.textContent).toBe(backups.deleted);
    expect(button(backups.restore).getAttribute("aria-disabled")).toBe("true");
    await click(button(backups.export));
    const task = launcher.state.tasks[launcher.state.tasks.length - 1];
    expect(task).toMatchObject({ kind: "world_backup", title: "导出「Level」", detail: "「Old」", instanceId: "Old", status: "running" });
    expect(callsOf(ipc, "export_world_backup_archive")).toEqual([{ taskId: `${task.id}#1`, gameDir: task.gameDir, source, world: "world", file: archive.file, destination }]);
    // 复制还没做完：各按钮已放开，弹窗关得掉
    for (const label of [backups.export, backups.remove]) expect(button(label).getAttribute("aria-disabled")).not.toBe("true");
    act(() => void window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
    await settle();
    expect(openDialogs()).toHaveLength(0);
    await act(async () => {
      copied.resolve({ path: destination, size_bytes: 512 });
      await settle();
    });
    expect(toasts()).toContainEqual({ tone: "success", title: "已导出「Level」", body: destination });
  });

  it("确认恢复到现存实例时保留共用存档的来源与文件名", async () => {
    const shared = { scope: "shared" };
    ipc.overrides.set("list_instances", () => [instanceDto("Other"), instanceDto("Target")]);
    ipc.overrides.set("list_all_world_backups", () => ({ worlds: [{ ...world, source: shared, source_exists: true }], unreadable: [], backups_dir: "D:\\Backups" }));
    ipc.overrides.set("restore_world_backup", () => ({ world: "world", previous_in_recycle_bin: false }));
    await mount("storage");
    await click(button(backups.manage));
    await click(button(backups.target));
    const target = all('[role="option"]').find((el) => el.textContent === "Target");
    if (!target) throw new Error("没有目标实例");
    await click(target);
    await click(button(backups.restore));
    const box = openDialogs().at(-1);
    expect(box?.textContent).toContain("Target");
    const confirm = box?.querySelectorAll("button");
    if (!confirm) throw new Error("没有恢复确认框");
    await click(confirm[confirm.length - 1]);
    expect(callsOf(ipc, "restore_world_backup")).toMatchObject([{ id: "Target", source: shared, world: "world", file: archive.file }]);
  });

  it("移至回收站须确认，删除后刷新清单", async () => {
    let deleted = false;
    ipc.overrides.set("list_all_world_backups", () => ({ worlds: deleted ? [] : [world], unreadable: [], backups_dir: "D:\\Backups" }));
    ipc.overrides.set("delete_source_world_backup", () => {
      deleted = true;
      return null;
    });
    await mount("storage");
    await click(button(backups.manage));
    await click(button(backups.remove));
    expect(deleted).toBe(false);
    const confirm = all<HTMLButtonElement>(OPEN_DIALOG + " button").reverse().find((b) => shownText(b) === backups.remove);
    if (!confirm) throw new Error("没有移至回收站确认框");
    await click(confirm);
    expect(callsOf(ipc, "delete_source_world_backup")).toEqual([{ source, world: "world", file: archive.file }]);
    expect(openDialogs()[0].textContent).toContain(backups.empty);
  });
});

describe("设置页：游戏", () => {
  it("内存：数据来自内存建议；关掉自动分配写入整组内存设置", async () => {
    await mount("game");
    expect(text()).toContain("本机共 16 GB，此处为所有实例的默认值");
    expect(text()).toContain("按每个实例的 Mod 数量与整合包推荐值估算。暂无当前实例，按原版估算，建议 2.5 GB");
    expect(text()).toContain("当前空闲 9 GB");
    await click(button("自动分配"));
    expect(callsOf(ipc, "update_config")).toEqual([{ memory: { max_mb: 4096, min_mb: null, auto: false } }]);
  });

  it("内存：关掉自动分配还没写完就调最大内存，第二次写入沿用「关」，不把自动分配写回去", async () => {
    await mount("game");
    const pending: (() => void)[] = [];
    ipc.overrides.set("update_config", () => new Promise<null>((resolve) => pending.push(() => resolve(null))));
    await click(button("自动分配"));
    const slider = document.querySelector<HTMLInputElement>('input[type="range"][aria-label="最大内存"]');
    if (slider === null) throw new Error("没有最大内存滑杆");
    expect(slider.disabled).toBe(false);
    act(() => void slider.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true })));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(400);
    });
    expect(callsOf(ipc, "update_config")).toEqual([
      { memory: { max_mb: 4096, min_mb: null, auto: false } },
      { memory: { max_mb: 4608, min_mb: null, auto: false } },
    ]);
    for (const resolve of pending) act(() => resolve());
    await flush();
  });

  it("内存：调了最大内存还没写完就打开自动分配，开关这次写入带上刚调的值", async () => {
    await mockInvoke("update_config", { memory: { max_mb: 4096, min_mb: null, auto: false } });
    await mount("game");
    const pending: (() => void)[] = [];
    ipc.overrides.set("update_config", () => new Promise<null>((resolve) => pending.push(() => resolve(null))));
    const slider = document.querySelector<HTMLInputElement>('input[type="range"][aria-label="最大内存"]');
    if (slider === null) throw new Error("没有最大内存滑杆");
    act(() => void slider.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true })));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(400);
    });
    await click(button("自动分配"));
    expect(callsOf(ipc, "update_config")).toEqual([
      { memory: { max_mb: 4608, min_mb: null, auto: false } },
      { memory: { max_mb: 4608, min_mb: null, auto: true } },
    ]);
    for (const resolve of pending) act(() => resolve());
    await flush();
  });

  describe("内存：自动分配的估算依据", () => {
    const ADVICE = {
      total_mb: 16384,
      available_mb: 9000,
      version_id: "整合包A",
      need_mb: 5632,
      limit: { mb: 16384, reason: "physical" },
      recommended_mb: 5632,
      factors: [
        { kind: "base", loader: "modded", mb: 2765 },
        { kind: "mods", count: 120, mb: 2457 },
      ],
    };

    beforeEach(() => {
      ipc.overrides.set("list_instances", () => [instanceDto("整合包A", { mc_version: "1.20.1", loaders: [{ kind: "forge", version: "47.2.0" }], mod_count: 120 })]);
    });

    /** 悬停滑杆上的推荐标记，读出它的提示。 */
    async function markerTip(): Promise<string | null> {
      const marker = document.querySelector<HTMLElement>("[style*='--marker-p']");
      if (marker === null) throw new Error("滑杆上没有推荐标记");
      act(() => {
        marker.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1000);
      });
      const tip = document.querySelector('[role="tooltip"]');
      if (tip === null) throw new Error("推荐标记没有弹出提示");
      return tip.textContent;
    }

    it("说明写当前实例的依据整句，推荐标记的提示是同一句", async () => {
      ipc.overrides.set("memory_advice", () => ADVICE);
      await mount("game");
      const card = section("内存");
      expect(card.textContent).toContain("按每个实例的 Mod 数量与整合包推荐值估算。当前实例「整合包A」：Forge 1.20.1 · 120 个 Mod，建议 5.5 GB");
      expect(card.querySelector('[data-tone="warn"]')).toBeNull();
      expect(await markerTip()).toBe("Forge 1.20.1 · 120 个 Mod，建议 5.5 GB");
    });

    it("按当前实例的 id 取内存建议，没有当前实例时不带 id", async () => {
      ipc.overrides.set("memory_advice", () => ADVICE);
      await mount("game");
      expect(callsOf(ipc, "memory_advice")).toEqual([{ versionId: undefined }]);
    });

    it("有当前实例时带上它的 id：换当前实例、改名与 Mod 变化都随实例作用域的失效重取", async () => {
      ipc.overrides.set("memory_advice", () => ADVICE);
      ipc.overrides.set("get_config", async (args) => ({ ...(await mockInvoke<object>("get_config", args)), selected_version: "整合包A" }));
      await mount("game");
      expect(callsOf(ipc, "memory_advice")).toEqual([{ versionId: "整合包A" }]);
    });

    it("当前实例在实例列表里找不到：加载器与版本不编，从组成项写起", async () => {
      ipc.overrides.set("memory_advice", () => ({ ...ADVICE, version_id: "已删" }));
      await mount("game");
      expect(section("内存").textContent).toContain("当前实例「已删」：120 个 Mod，建议 5.5 GB");
    });

    it("被封顶到物理内存总量：开着自动分配时提示需要多少、本机最多给多少，提示整句补上原因，滑杆停在最大值、带着警示条；关掉后不再提示", async () => {
      // 8 GB 的机器需要 13 GB：自动分配封到物理内存总量 8 GB，滑杆在超过一半的警示区里，占用说明变警示色、下方有警示条
      ipc.overrides.set("memory_advice", () => ({
        ...ADVICE,
        total_mb: 8192,
        available_mb: 3072,
        need_mb: 13312,
        limit: { mb: 8192, reason: "physical" },
        recommended_mb: 8192,
        factors: [ADVICE.factors[0], { kind: "mods", count: 1100, mb: 10437 }],
      }));
      await mount("game");
      const card = section("内存");
      expect(card.textContent).toContain("当前实例「整合包A」：Forge 1.20.1 · 1100 个 Mod，建议 8 GB");
      expect(card.querySelector<HTMLInputElement>('input[type="range"]')?.value).toBe("8192");
      expect(card.querySelector("[data-warn]")?.querySelector('p[data-tone="warn"]')?.textContent).toBe("占系统内存 100%（共 8 GB） · 当前空闲 3 GB");
      expect([...card.querySelectorAll('[role="alert"][data-tone="warn"]')].map((el) => el.textContent)).toEqual([
        "超过物理内存一半，系统与浏览器可能因内存不足而卡顿",
        "需要 13 GB，本机最多可分配 8 GB（物理内存总量），内存可能不足。",
      ]);
      expect(await markerTip()).toBe("Forge 1.20.1 · 1100 个 Mod，建议 8 GB。需要 13 GB，本机最多可分配 8 GB（物理内存总量）");
      await click(button("自动分配"));
      expect(liveText(section("内存"))).not.toContain("内存可能不足");
    });
  });

  it("版本隔离：关闭档的例外写目录里有内容，不写已有目录（隔离时启动一次就会建出空目录，空目录不强制隔离）", async () => {
    await mockInvoke("update_config", { isolationPolicy: "disabled" });
    await mount("game");
    expect(text()).toContain("所有实例共用同一目录，Mod 与配置可能互相干扰（mods 或 saves 中有内容的实例仍单独存放）");
    expect(text()).not.toContain("已有 mods 或 saves");
  });

  describe("改全局隔离档位", () => {
    const choose = async (label: string) => {
      await click(button("隔离档位"));
      const option = all('[role="option"]').find((o) => o.closest("[data-exiting]") === null && o.textContent?.startsWith(label));
      if (option === undefined) throw new Error(`隔离档位里没有「${label}」`);
      await click(option);
    };
    const dialogButton = (label: string) => {
      const found = live<HTMLButtonElement>(OPEN_DIALOG + " button").find((b) => b.textContent === label);
      if (found === undefined) throw new Error(`确认框里没有「${label}」`);
      return found;
    };

    it("有跟随全局、共用存档的实例会因此换到自己的文件夹时先确认，写出个数与存档位置；取消不改，确认才写", async () => {
      ipc.overrides.set("list_instances", () => [
        instanceDto("原版", { world_count: 2 }),
        instanceDto("没存档", { world_count: 0 }),
        instanceDto("单独关掉", { world_count: 2, isolation: "disabled" }),
        instanceDto("已隔离", { world_count: 1, isolated: true }),
      ]);
      const saves = `${(await mockInvoke<{ game_dir: string }>("get_config")).game_dir}\\saves`;
      await mount("game");
      await choose("全部隔离");
      expect(all(OPEN_DIALOG + " h2").map((h) => h.textContent)).toEqual(["更改隔离档位？"]);
      expect(text()).toContain(`1 个实例将改用自己的文件夹，${saves} 中的存档在该实例中将不再显示。`);
      await click(dialogButton("取消"));
      expect(callsOf(ipc, "update_config")).toEqual([]);

      await choose("全部隔离");
      await click(dialogButton("更改档位"));
      expect(callsOf(ipc, "update_config")).toEqual([{ isolationPolicy: "all" }]);
    });

    it("按档位隔离、文件夹里没有 Mod 与存档的实例会因此换回共用目录时也先确认，写出个数与不再生效的设置", async () => {
      ipc.overrides.set("list_instances", () => [instanceDto("Fabric", { loaders: [{ kind: "fabric", version: "0.16.10" }], isolated: true }), instanceDto("原版", { world_count: 2 })]);
      await mount("game");
      await choose("关闭隔离");
      expect(all(OPEN_DIALOG + " h2").map((h) => h.textContent)).toEqual(["更改隔离档位？"]);
      expect(text()).toContain("1 个实例将改用共用的 .minecraft，该实例文件夹中的 config 与游戏设置将不再生效。");
      expect(text()).not.toContain("将改用自己的文件夹");
      await click(dialogButton("更改档位"));
      expect(callsOf(ipc, "update_config")).toEqual([{ isolationPolicy: "disabled" }]);
    });

    it("没有实例受影响时直接改，不确认", async () => {
      ipc.overrides.set("list_instances", () => [instanceDto("原版", { world_count: 2 })]);
      await mount("game");
      await choose("仅加载器版本");
      expect(openDialogs()).toEqual([]);
      expect(callsOf(ipc, "update_config")).toEqual([{ isolationPolicy: "mod_loaders_only" }]);
    });
  });

  describe("新实例沿用默认设置", () => {
    const TEMPLATE = "沿用默认设置";
    const stored = async () => (await mockInvoke<{ new_instance_template: boolean }>("get_config")).new_instance_template;
    const enabledInTemplateInfo = async () => (await mockInvoke<{ enabled: boolean }>("template_info")).enabled;

    it("在「新实例」卡里，卡排在版本隔离之后、默认窗口之前；默认开，说明写清补什么、关掉后怎样", async () => {
      await mount("game");
      const toggle = button(TEMPLATE);
      expect(section("新实例").contains(toggle)).toBe(true);
      expect(toggle.getAttribute("role")).toBe("switch");
      expect(toggle.getAttribute("aria-checked")).toBe("true");
      const titles = all('[role="region"] h3').map((h) => h.textContent);
      expect(titles.slice(titles.indexOf("版本隔离"), titles.indexOf(launchCopy.window) + 1)).toEqual(["版本隔离", "新实例", launchCopy.window]);
      expect(titles).not.toContain(GAME_DIR_COPY.title);
      expect(section("新实例").textContent).toContain(
        "新建实例与导入整合包时，自动补充已保存的默认设置（options.txt 键位与视距、servers.dat 服务器列表，以及 OptiFine 设置文件），实例中已有的文件保持不变。关闭后一律不沿用，已保存的默认设置仍保留。",
      );
    });

    it("关掉写入 newInstanceTemplate: false，再打开写回 true；控件、状态层、配置与默认设置的 enabled 都跟着变", async () => {
      await mount("game");
      await click(button(TEMPLATE));
      expect(callsOf(ipc, "update_config")).toEqual([{ newInstanceTemplate: false }]);
      expect(button(TEMPLATE).getAttribute("aria-checked")).toBe("false");
      expect(launcher.state.settings?.newInstanceTemplate).toBe(false);
      expect([await stored(), await enabledInTemplateInfo()]).toEqual([false, false]);

      await click(button(TEMPLATE));
      expect(callsOf(ipc, "update_config")).toEqual([{ newInstanceTemplate: false }, { newInstanceTemplate: true }]);
      expect(button(TEMPLATE).getAttribute("aria-checked")).toBe("true");
      expect([await stored(), await enabledInTemplateInfo()]).toEqual([true, true]);
    });

    it("配置里已经关掉：打开设置页时开关就是关的", async () => {
      await mockInvoke("update_config", { newInstanceTemplate: false });
      await mount("game");
      expect(button(TEMPLATE).getAttribute("aria-checked")).toBe("false");
    });

    it("写入中开关先显示关；失败后回到开，error 通知标题点名设置项、正文给原因，配置没变", async () => {
      const write = deferred<null>();
      ipc.overrides.set("update_config", () => write.promise);
      await mount("game");
      await click(button(TEMPLATE));
      expect(callsOf(ipc, "update_config")).toEqual([{ newInstanceTemplate: false }]);
      expect(button(TEMPLATE).getAttribute("aria-checked")).toBe("false");

      write.reject(new IpcError("config_io", "磁盘已满"));
      await flush();
      expect(button(TEMPLATE).getAttribute("aria-checked")).toBe("true");
      expect(toasts()).toContainEqual({ tone: "error", title: `无法保存「${TEMPLATE}」`, body: "磁盘已满" });
      expect(await stored()).toBe(true);
    });
  });

  it("其他文件夹：切换前二次确认，确认后切换并刷新列表；访问不到的不能切；移除只删记录", async () => {
    let dirs = [
      { name: "默认目录", path: "D:\\Games\\Launcher\\.minecraft", is_current: true, available: true },
      { name: "HMCL", path: "D:\\HMCL\\.minecraft", is_current: false, available: true },
      { name: "移动硬盘", path: "F:\\.minecraft", is_current: false, available: false },
    ];
    ipc.overrides.set("list_game_directories", () => dirs);
    await mount("storage");
    const listCalls = callsOf(ipc, "list_game_directories").length;
    const switches = all<HTMLButtonElement>("button").filter((b) => b.textContent === "切换");
    expect(switches).toHaveLength(2);
    expect(switches[1].getAttribute("aria-disabled")).toBe("true");
    await click(switches[1]);
    expect(openDialogs()).toEqual([]);

    await click(switches[0]);
    expect(openDialogs()[0]?.querySelector("h2")?.textContent).toBe("切换到「HMCL」？");
    dirs = dirs.map((d) => ({ ...d, is_current: d.name === "HMCL" }));
    await click(all<HTMLButtonElement>(OPEN_DIALOG + ' button').find((b) => b.textContent === "切换") as HTMLButtonElement);
    expect(callsOf(ipc, "set_game_directory")).toEqual([{ path: "D:\\HMCL\\.minecraft" }]);
    expect(callsOf(ipc, "list_game_directories").length).toBeGreaterThan(listCalls);

    const removes = all<HTMLButtonElement>("button").filter((b) => b.textContent === "移除");
    await click(removes[removes.length - 1]);
    expect(commands.calls).toEqual(["remove:F:\\.minecraft"]);
  });

  it("自定义内存的实例：直接按实例列表的 memory_mb 计数，不再逐个读实例设置", async () => {
    ipc.overrides.set("list_instances", () => [
      instanceDto("生存", { memory_mb: 8192 }),
      instanceDto("创造", { memory_mb: null }),
      instanceDto("整合包", { memory_mb: 512 }),
      instanceDto("坏掉的", { memory_mb: null, settings_error: { kind: "instance_settings", path: "settings.json", error: "EOF" } }),
    ]);
    await mount("game");
    expect(text()).toContain("2 个实例使用自定义内存，不受此设置影响");
    expect(callsOf(ipc, "get_instance_settings")).toEqual([]);
  });

  it("没有实例自定义内存时不显示那一行", async () => {
    ipc.overrides.set("list_instances", () => [instanceDto("生存", { memory_mb: null })]);
    await mount("game");
    expect(text()).not.toContain("个实例用自定义内存");
  });

  it("打开文件夹：游戏目录走 open_folder 的 game_dir，数据目录走注入的宿主实现", async () => {
    ipc.overrides.set("open_folder", () => null);
    await mount("storage");
    const opens = all<HTMLButtonElement>('button[aria-label="打开文件夹"]');
    expect(opens).toHaveLength(2);
    await click(opens[0]);
    expect(callsOf(ipc, "open_folder")).toEqual([{ target: "game_dir", id: null, world: null }]);
    await click(opens[1]);
    expect(commands.calls).toEqual(["open-data"]);
    expect(toasts()).toEqual([]);
  });

  it("探测到、还没登记的文件夹可以添加", async () => {
    await mount("storage");
    expect(text()).toContain("发现未记录的文件夹");
    const add = all<HTMLButtonElement>("button").filter((b) => b.textContent === "添加");
    expect(add).toHaveLength(2);
    await click(add[1]);
    expect(commands.calls).toEqual(["add:HMCL:D:\\HMCL\\.minecraft"]);
  });

  it("探测其他启动器的文件夹失败：提示框完整显示标题与后端原因，不截成两行", async () => {
    const reason = "读取注册表 HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall 失败：拒绝访问，可能被安全软件拦截，请把启动器加入白名单后点「重新探测」";
    ipc.overrides.set("discover_game_directories", () => {
      throw new IpcError("io", reason);
    });
    await mount("storage");
    const callouts = [...section("游戏目录").querySelectorAll<HTMLElement>('[data-tone="danger"]')];
    expect(callouts).toHaveLength(1);
    // jsdom 不排版，截不截成两行只能看文字容器上的 data-full
    const body = callouts[0].querySelector<HTMLElement>("[data-full]");
    expect(body?.getAttribute("data-full")).toBe("true");
    expect(body?.textContent).toBe(`无法探测其他启动器的文件夹${reason}`);
  });

  it("更改目录：选到带「!」的路径直接拒绝，不切换", async () => {
    commands.pickDirectory = async () => "D:\\Hi!\\.minecraft";
    await mount("storage");
    await click(button("更改"));
    expect(toasts()).toContainEqual({ tone: "error", title: "无法切换游戏目录", body: "路径中不能包含「!」，否则 Java 无法读取该位置的游戏文件" });
    expect(callsOf(ipc, "set_game_directory")).toEqual([]);
  });

  it("复制路径：写进剪贴板后按钮原位换成「已复制」；写入失败只报一次，按钮保持原样", async () => {
    const writeText = vi.fn(async (_text: string) => undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    await mount("storage");
    await click(button("复制路径"));
    expect(writeText).toHaveBeenCalledWith("D:\\Games\\Launcher\\.minecraft");
    expect(button("已复制")).toBeDefined();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(COPY_FEEDBACK_MS);
    });
    writeText.mockRejectedValueOnce(new Error("剪贴板被其他程序占用"));
    await click(button("复制路径"));
    expect(toasts().filter((t) => t.tone === "error")).toEqual([{ tone: "error", title: "复制失败", body: "剪贴板被其他程序占用" }]);
    expect(all("button").some((b) => b.getAttribute("aria-label") === "已复制")).toBe(false);
  });

  it("Java 下载在进行时照样能更改与切换；有任务要读写游戏目录时「更改」「切换」带原因禁用", async () => {
    ipc.overrides.set("list_game_directories", () => [
      { name: "默认目录", path: "D:\\Games\\Launcher\\.minecraft", is_current: true, available: true, version_count: 0 },
      { name: "HMCL", path: "D:\\HMCL\\.minecraft", is_current: false, available: true, version_count: 3 },
    ]);
    ipc.overrides.set("install_java", () => new Promise(() => undefined));
    ipc.overrides.set("backup_world", () => new Promise(() => undefined));
    await mount("storage");
    await act(async () => {
      await launcher.actions.installJava(17);
    });
    await flush();
    expect(launcher.state.tasks.filter((t) => t.status !== "done").map((t) => [t.spec.command, t.status])).toEqual([["install_java", "running"]]);
    expect(button("更改").hasAttribute("aria-disabled")).toBe(false);
    expect(button("切换").hasAttribute("aria-disabled")).toBe(false);

    await act(async () => {
      await launcher.actions.backupWorld("生存", "新的世界", "新的世界");
    });
    await flush();
    expect(button("更改").getAttribute("aria-disabled")).toBe("true");
    await click(button("更改"));
    expect(commands.calls).toEqual([]);
    expect(button("切换").getAttribute("aria-disabled")).toBe("true");
    await click(button("切换"));
    expect(openDialogs()).toEqual([]);
  });
});

describe("设置页：外观", () => {
  it("非当前的明暗与强调色也画出真实颜色：预览按各自的明暗与当前强调色，色块各画各的", async () => {
    await mount("appearance");
    const previews = () => all('[role="radiogroup"][aria-label="明暗"] [data-mode]').map((p) => [p.getAttribute("data-mode"), p.getAttribute("data-tint")]);
    // 跟随系统那张卡左右并排画日樱、夜樱两幅
    expect(previews()).toEqual([
      ["day", "sakura"],
      ["night", "sakura"],
      ["day", "sakura"],
      ["night", "sakura"],
    ]);
    expect(all('[role="radiogroup"][aria-label="强调色"] [data-tint]').map((p) => p.getAttribute("data-tint"))).toEqual(["sakura", "amethyst", "moss"]);
    await click(radio("青苔"));
    expect(callsOf(ipc, "set_appearance")).toEqual([{ patch: { accent: "moss" } }]);
    expect(previews()).toEqual([
      ["day", "moss"],
      ["night", "moss"],
      ["day", "moss"],
      ["night", "moss"],
    ]);
    expect(radio("青苔").getAttribute("aria-checked")).toBe("true");
  });

  it("明暗三档：默认选中日樱；选跟随系统写 mode: system，按系统此刻的深浅色画，系统切换时当场换，卡头图标换成显示器", async () => {
    // 明暗卡预览里的花枝按设备像素比现画，要听分辨率查询
    const media = stubMediaQueries({ "(prefers-reduced-motion: reduce)": false, "(prefers-color-scheme: dark)": true, "(resolution: 1dppx)": false });
    await mount("appearance");
    expect(all('[role="radiogroup"][aria-label="明暗"] [role="radio"]').map((r) => [r.textContent?.slice(0, 4), r.getAttribute("aria-checked")])).toEqual([
      ["日樱浅粉", "true"],
      ["夜樱深紫", "false"],
      ["跟随系统", "false"],
    ]);
    // 系统是深色也不影响默认的日樱
    expect(document.documentElement.getAttribute("data-sk-mode")).toBe("day");

    await click(radio("跟随系统"));
    expect(callsOf(ipc, "set_appearance")).toEqual([{ patch: { mode: "system" } }]);
    expect(radio("跟随系统").getAttribute("aria-checked")).toBe("true");
    expect(document.documentElement.getAttribute("data-sk-mode")).toBe("night");
    expect(section("明暗").querySelector("svg > path")?.getAttribute("d")).toBe(ICON_PATHS.monitor.s);
    expect((await mockInvoke<{ mode: string }>("get_appearance")).mode).toBe("system");

    media["(prefers-color-scheme: dark)"].set(false);
    await flush();
    expect(document.documentElement.getAttribute("data-sk-mode")).toBe("day");
    expect(radio("跟随系统").getAttribute("aria-checked")).toBe("true");
    expect(callsOf(ipc, "set_appearance")).toHaveLength(1);
  });

  it("明暗即时生效并写后端；本机没有樱花林全景时开关禁用并说明原因", async () => {
    await mount("appearance");
    await click(radio("夜樱"));
    expect(callsOf(ipc, "set_appearance")).toEqual([{ patch: { mode: "night" } }]);
    expect(document.documentElement.getAttribute("data-sk-mode")).toBe("night");
    expect(button("樱花林全景背景").disabled).toBe(true);
    expect(text()).toContain("本机暂无带樱花林全景的游戏版本");
    await click(button("飘落花瓣"));
    expect(callsOf(ipc, "set_appearance")).toEqual([{ patch: { mode: "night" } }, { patch: { petals: false } }]);
  });

  it("「减少动画」的说明照实写：花瓣定格、位移缩放停掉、页面切换只留淡入，并写明系统偏好盖过这里", async () => {
    await mount("appearance");
    const row = button("减少动画").closest('[class*="row"]');
    // 页面换场时旧页直接卸下、只有新页淡入，所以不能写成「页面过渡停掉」或「淡入淡出」
    expect(row?.querySelector('[class*="description"]')?.textContent).toBe(
      "花瓣不再飘落，卡面视差、按下时的收缩等各处的位移与缩放全部停止，页面切换只保留淡入。系统已开启「减少动态效果」时，无论此处如何设置均生效。",
    );
  });

  it("实例卡面默认背景：两档各写出外观补丁；本机没有原版材质时这一行下面放紧凑的材质下载，有了就收起", async () => {
    onTestFinished(() => setBlockCatalog(null));
    await mount("appearance");
    expect(radio("方块平铺").getAttribute("aria-checked")).toBe("true");
    expect(text()).toContain("本机暂无原版材质，方块平铺暂以渐变花瓣显示。");
    const download = all("[data-art-download]");
    expect(download.map((d) => d.getAttribute("data-art-download"))).toEqual(["compact"]);
    // 下载块包在一层出入场的外壳里，外壳紧跟在这一行后面
    const host = download[0].parentElement;
    expect(host?.previousElementSibling?.textContent).toMatch(/^实例卡面默认背景/);
    // 这一行的说明已经写了没有材质：下载块不加标题，只有一句说明
    expect([...download[0].querySelectorAll("p")].map((p) => p.textContent)).toEqual(["从 Mojang 官方源或镜像下载原版材质，整包约 20 到 40 MB。下载完成后只保留不足 1 MB。"]);
    expect(text()).not.toContain("本机的原版材质不完整");

    await click(radio("渐变花瓣"));
    expect(callsOf(ipc, "set_appearance")).toEqual([{ patch: { cover_background: "art" } }]);
    expect(radio("渐变花瓣").getAttribute("aria-checked")).toBe("true");
    await click(radio("方块平铺"));
    expect(callsOf(ipc, "set_appearance")).toEqual([{ patch: { cover_background: "art" } }, { patch: { cover_background: "texture" } }]);

    act(() => setBlockCatalog(catalogFromDto({ version_id: "1.21.1", blocks: [] })));
    // 收起是退场：淡出期间不可交互，不再算作页面上的下载块
    expect(host?.hasAttribute("inert")).toBe(true);
    expect(live("[data-art-download]")).toEqual([]);
    expect(text()).toContain("方块平铺采用封面方块的材质，读取自本机的游戏文件。");
  });

  it("本机最新的原版早于 1.20：卡面默认背景下面同样放紧凑的材质下载，标题与说明写材质不全，与方块选择框同一份文案", async () => {
    onTestFinished(() => {
      setBlockCatalog(null);
      setArtStatus(NO_ART);
    });
    // 外壳的材质绑定开机就按材质状态载入目录：降级集也有目录
    ipc.overrides.set("art_status", () => ({ source: { version_id: "1.16.5", degraded: true, legacy_skins: true }, panorama: false }));
    ipc.overrides.set("art_blocks", () => ({ version_id: "1.16.5", blocks: [] }));
    await mount("appearance");
    expect(text()).toContain("方块平铺采用封面方块的材质，读取自本机的游戏文件。");
    const download = live("[data-art-download]");
    expect(download.map((d) => d.getAttribute("data-art-download"))).toEqual(["compact"]);
    expect(download[0].parentElement?.previousElementSibling?.textContent).toMatch(/^实例卡面默认背景/);
    const paragraphs = [...download[0].querySelectorAll("p")].map((p) => p.textContent);
    expect(paragraphs).toEqual(["本机的原版材质不完整", ART_DOWNLOAD_COPY.degradedBody]);
    expect(paragraphs[1]).toMatch(/^本机最新的原版早于 1\.20，推荐中的部分方块当时尚未加入，只能显示为实例徽记。下载最新正式版的材质即可补齐。/);
    expect([...download[0].querySelectorAll("button")].map((b) => b.textContent)).toEqual(["下载原版材质"]);
  });

  it("本机的原版材质齐全：卡面默认背景下面不放材质下载", async () => {
    onTestFinished(() => {
      setBlockCatalog(null);
      setArtStatus(NO_ART);
    });
    ipc.overrides.set("art_status", () => ({ source: { version_id: "1.21.4", degraded: false, legacy_skins: false }, panorama: false }));
    ipc.overrides.set("art_blocks", () => ({ version_id: "1.21.4", blocks: [] }));
    await mount("appearance");
    expect(text()).toContain("方块平铺采用封面方块的材质，读取自本机的游戏文件。");
    expect(all("[data-art-download]")).toEqual([]);
    expect(all("button").filter((b) => b.textContent === "下载原版材质")).toEqual([]);
  });
});

describe("设置页：关于与启动器更新", () => {
  beforeEach(() => {
    vi.stubGlobal("__PETALFALL_BUILD__", BUILD);
  });
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("未检查：写当前版本；检查到更新后导航挂提示点并改写新版本号", async () => {
    await mount("about");
    expect(text()).toContain("当前版本 0.1.0");
    expect(navItem("关于").textContent).toContain("版本 0.1.0");
    expect(document.querySelector<HTMLCanvasElement>('[class*="brandMark"] canvas')?.style.width).toBe("48px");
    await click(button("检查更新"));
    expect(callsOf(ipc, "check_update")).toHaveLength(1);
    expect(text()).toContain("有新版本 0.2.0");
    expect(text()).toContain("发布于 2026年10月29日");
    expect(button("关于，有可用更新").textContent).toContain("新版 0.2.0");
  });

  it("查看更新 -> 下载（进度）-> 重启并安装；打开过面板后提示点消失，装完回到新版本", async () => {
    await mount("about");
    await click(button("检查更新"));
    await click(button("查看更新"));
    expect(openDialogs()[0]?.querySelector("h2")?.textContent).toBe("更新到 0.2.0");
    expect(text()).toContain("新增首次启动向导与主页服务器卡片。");
    expect(all("button").some((b) => b.getAttribute("aria-label") === "关于，有可用更新")).toBe(false);

    await click(button("下载更新"));
    const [download] = callsOf(ipc, "download_update");
    expect(typeof download.taskId).toBe("string");
    // 假后端每 120 ms 报一次进度，共 12 MB。卡片主句的百分数在第一条到时直接写出，之后与进度条同一条平滑逐帧走；
    // 面板与卡片的已下大小从 0 开始传的第一条立即换上，之后按 500 ms 的节拍换字
    await act(async () => {
      await vi.advanceTimersByTimeAsync(130);
    });
    expect(text()).toContain("正在下载 0.2.0 · 20%");
    expect(text()).toContain("2.4 MB / 12.0 MB");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(120);
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    // 换上 2.4 MB 之后还不满 500 ms：其后报上来的几条都还没换上
    expect(text()).toContain("2.4 MB / 12.0 MB");
    expect(text()).not.toContain("9.6 MB");
    expect(button("后台下载").textContent).toBe("后台下载");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    await flush();
    // 假后端 600 ms 时报完。完成后卡片与面板都先按下载中留一拍：已下大小立即到总量，百分数与进度条推满，再换成已下好
    expect(text()).toContain("12.0 MB / 12.0 MB");
    expect(text()).toContain("正在下载 0.2.0 · ");
    expect(text()).not.toContain("新版本已下载。");
    expect(text()).not.toContain("0.2.0 已下载，等待安装");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(COMPLETION_HOLD_S * 1000);
    });
    expect(text()).toContain("新版本已下载。");
    expect(text()).toContain("0.2.0 已下载，等待安装");
    expect(callsOf(ipc, "save_task_journal")).toHaveLength(0);

    const install = all<HTMLButtonElement>(OPEN_DIALOG + ' button').find((b) => b.textContent === "重启并安装");
    if (install === undefined) throw new Error("面板里没有「重启并安装」");
    await click(install);
    expect(callsOf(ipc, "save_task_journal")).toHaveLength(1);
    expect(callsOf(ipc, "install_update")).toHaveLength(1);
    // 假后端装完不退出，直接切到新版本：面板收起，卡片回到「当前版本」
    expect(openDialogs()).toEqual([]);
    expect(text()).toContain("当前版本 0.2.0");
  });

  it("已下载时设为退出时安装，卡片随之改写；有下载任务时重启前先确认", async () => {
    await mount("about");
    await click(button("检查更新"));
    await click(button("查看更新"));
    await click(button("下载更新"));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    await flush();
    await click(all<HTMLButtonElement>(OPEN_DIALOG + ' button').find((b) => b.textContent === "退出时安装") as HTMLButtonElement);
    expect(callsOf(ipc, "set_install_on_exit")).toEqual([{ enabled: true }]);
    expect(text()).toContain("将自动安装 0.2.0。");
    expect(text()).toContain("时将安装 0.2.0");

    await act(async () => {
      await launcher.actions.installJava(17);
    });
    const switchNow = () => all<HTMLButtonElement>(OPEN_DIALOG + ' button').find((b) => b.textContent === "改为立即安装") as HTMLButtonElement;
    const confirmButton = (label: string) => {
      // 更新面板换阶段时退场的那一组键还在原处淡出，同名的「重启并安装」不算
      const found = live<HTMLButtonElement>(OPEN_DIALOG + ' button').find((b) => b.textContent === label);
      if (found === undefined) throw new Error(`确认框里没有「${label}」`);
      return found;
    };
    await click(switchNow());
    expect(all(OPEN_DIALOG + ' h2').map((h) => h.textContent)).toContain("重启并安装更新？");
    expect(text()).toContain("仍有 1 个下载任务。重启将中断这些任务，中断后需要重新开始。");
    expect(confirmButton("重启并安装").dataset.variant).toBe("danger");
    expect(callsOf(ipc, "install_update")).toHaveLength(0);

    // 选「继续下载」回到面板，什么都不装；确认后才装
    await click(confirmButton("继续下载"));
    expect(callsOf(ipc, "install_update")).toHaveLength(0);
    await click(switchNow());
    await click(confirmButton("重启并安装"));
    expect(callsOf(ipc, "install_update")).toHaveLength(1);
  });

  it("跳过此版本：写入配置并收起面板，卡片标注跳过", async () => {
    await mount("about");
    await click(button("检查更新"));
    await click(button("查看更新"));
    await click(button("跳过此版本"));
    expect(callsOf(ipc, "update_config")).toEqual([{ skippedUpdateVersion: "0.2.0" }]);
    expect(openDialogs()).toEqual([]);
    expect(text()).toContain("发布于 2026年10月29日 · 已跳过此版本");
  });

  it("更新信息还没到：状态行先放同结构的骨架、只占位不显形；到了原位换成当前版本", async () => {
    const info = deferred<unknown>();
    ipc.overrides.set("updater_info", () => info.promise);
    await mount("about");
    const card = section(`${APP_NAME}更新`);
    const layer = card.querySelector<HTMLElement>('[aria-busy="true"] > [aria-hidden="true"]');
    if (layer === null) throw new Error("更新卡里没有骨架");
    expect(layer.hasAttribute("data-pending")).toBe(true);
    // 主句、次句各一行，右边一个按钮
    expect(layer.querySelectorAll('[class*="updateTitle"], [class*="mutedText"]')).toHaveLength(2);
    // 选项块按支持自更新画：小标题、两行说明、三个同高的块，与真实的选项块同在一块带分隔线的区域里
    const channel = layer.querySelector(`.${settingsStyles.channelBlock}`);
    expect(channel?.querySelectorAll(`.${settingsStyles.channelDesc} [data-last]`)).toHaveLength(1);
    expect([...(channel?.querySelector(`.${settingsStyles.channelSkeleton}`)?.children ?? [])].map((block) => (block as HTMLElement).style.height)).toEqual(["86px", "86px", "86px"]);
    expect([...card.querySelectorAll("button")].some((b) => b.textContent === "检查更新")).toBe(false);
    expect(card.querySelector('[role="radiogroup"]')).toBeNull();

    await act(async () => {
      info.resolve(await mockInvoke("updater_info", {}));
      await settle(20);
    });
    expect(card.textContent).toContain("当前版本 0.1.0");
    expect(card.querySelector('[aria-busy="true"]')).toBeNull();
    expect(card.querySelector('[role="radiogroup"]')?.closest(`.${settingsStyles.channelBlock}`)).not.toBeNull();
  });

  it("检查失败：卡内如实显示后端原因并给出重试，重试成功后显示新版本", async () => {
    let fail = true;
    ipc.overrides.set("check_update", async (args) => {
      if (fail) throw new IpcError("update_check_failed", "无法连接更新服务器：连接超时");
      const { mockInvoke } = await import("../../ipc/mock");
      return mockInvoke("check_update", args);
    });
    await mount("about");
    await click(button("检查更新"));
    expect(text()).toContain("检查更新失败");
    expect(text()).toContain("无法连接更新服务器：连接超时");
    fail = false;
    await click(button("重试"));
    expect(callsOf(ipc, "check_update")).toHaveLength(2);
    expect(text()).toContain("有新版本 0.2.0");
  });

  it("检查失败是网络层的：主句写中文说明，英文原文放进可选中的细节", async () => {
    const raw = "error sending request for url (https://petalfall.org/updates/latest.json)";
    ipc.overrides.set("check_update", () => {
      throw new IpcError("update_check_failed", raw, { network: "connect", causes: ["client error (Connect)"] });
    });
    await mount("about");
    await click(button("检查更新"));
    expect(text()).toContain("无法连接更新服务器");
    expect(all("[data-selectable]").map((el) => el.textContent)).toContain(raw);
    expect(button("重试").textContent).toBe("重试");
  });

  it("下载失败是网络层的：面板与卡片都写中文原因，英文原文另放且可选中，不拼进句子", async () => {
    const raw = "error sending request for url (https://petalfall.org/updates/setup-0.2.0.exe)";
    ipc.overrides.set("download_update", () => {
      throw new IpcError("update_download_failed", raw, { network: "connect", causes: ["client error (Connect)"] });
    });
    await mount("about");
    await click(button("检查更新"));
    await click(button("查看更新"));
    await click(button("下载更新"));
    await flush();

    const panel = openDialogs()[0];
    expect(panel?.querySelector('[role="alert"]')?.textContent).toBe("下载失败：无法连接更新服务器");
    expect(panel?.querySelector("[data-selectable]")?.textContent).toBe(raw);
    expect(text()).not.toContain(`下载失败：${raw}`);

    await click(button("稍后"));
    expect(text()).toContain("下载失败：无法连接更新服务器");
    // 面板还在退场动画里，节点没卸载；这里只看卡片
    const inCard = all("[data-selectable]").filter((el) => el.closest("[data-sk-modal-layer]") === null);
    expect(inCard.map((el) => el.textContent)).toEqual([raw]);
  });

  it("下载失败不是网络层的：说明块只写下载失败，后端原文另放", async () => {
    const raw = "`Download request failed with status: 503 Service Unavailable`";
    ipc.overrides.set("download_update", () => {
      throw new IpcError("update_download_failed", raw);
    });
    await mount("about");
    await click(button("检查更新"));
    await click(button("查看更新"));
    await click(button("下载更新"));
    await flush();

    const panel = openDialogs()[0];
    expect(panel?.querySelector('[role="alert"]')?.textContent).toBe("下载失败");
    expect(panel?.querySelector("[data-selectable]")?.textContent).toBe(raw);
  });

  it("试过的下载源全都连不上：面板与卡片写所有下载源的说法，逐源原文按行另放且可选中", async () => {
    const lines = ["cn：error sending request for url (https://dl.petalfall.org/dev/a.exe)", "hk：operation timed out", "global：error sending request", "github：error sending request"];
    const raw = lines.join("\n");
    const sources = [
      { source: "cn", failure: "connect", message: "error sending request for url (https://dl.petalfall.org/dev/a.exe)" },
      { source: "hk", failure: "timeout", message: "operation timed out" },
      { source: "global", failure: "connect", message: "error sending request" },
      { source: "github", failure: "connect", message: "error sending request" },
    ];
    ipc.overrides.set("download_update", () => {
      throw new IpcError("update_download_failed", raw, { network: "connect", sources });
    });
    await mount("about");
    await click(button("检查更新"));
    await click(button("查看更新"));
    await click(button("下载更新"));
    await flush();

    const panel = openDialogs()[0];
    expect(panel?.querySelector('[role="alert"]')?.textContent).toBe("下载失败：所有下载源均无法连接或无响应");
    const panelRaw = panel?.querySelector("[data-selectable]");
    expect(panelRaw?.textContent?.split("\n")).toEqual(lines);
    // textContent 里的换行不论样式都在，屏幕上逐行显示靠 white-space: pre-line（update-failure-layout.test.ts 读样式表核对）；
    // 这里核对原文节点挂的正是声明了它的那条规则的类
    expect(panelRaw?.classList.contains(panelStyles.failureRaw)).toBe(true);
    expect(text()).not.toContain("无法连接更新服务器");

    await click(button("稍后"));
    expect(text()).toContain("下载失败：所有下载源均无法连接或无响应");
    const inCard = all("[data-selectable]").filter((el) => el.closest("[data-sk-modal-layer]") === null);
    expect(inCard.map((el) => el.textContent)).toEqual([raw]);
    expect(inCard[0]?.classList.contains(settingsStyles.errorText)).toBe(true);
    expect(inCard[0]?.parentElement?.classList.contains(settingsStyles.updateText)).toBe(true);
  });

  it("下载途中换了源：面板与卡片说换用了第几个备用源，进度从头接着报，下完照常", async () => {
    setMockUpdateSourceFailures(1);
    await mount("about");
    await click(button("检查更新"));
    await click(button("查看更新"));
    await click(button("下载更新"));
    // 假后端：第一个源 120 ms 时报 2.4 MB，240 ms 时断开换第二个源，之后每 120 ms 报一次
    await act(async () => {
      await vi.advanceTimersByTimeAsync(130);
    });
    // 已下大小从 0 开始传的第一条立即换上，与卡片主句的百分数同时到
    expect(text()).toContain("正在下载 0.2.0 · 20%");
    expect(text()).toContain("2.4 MB / 12.0 MB");
    expect(text()).not.toContain("已切换到备用下载源");
    // 换源提示要让读屏念出来：status 节点在第一个源时就挂着、是空的，换源时只换文字
    const panel = openDialogs()[0];
    const liveRegions = Array.from(panel?.querySelectorAll('[role="status"]') ?? []);
    expect(liveRegions.map((el) => el.textContent)).toEqual([""]);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(120);
    });
    expect(openDialogs()[0]).toBe(panel);
    expect(panel?.querySelector('[role="status"]')).toBe(liveRegions[0]);
    expect(liveRegions[0]?.textContent).toBe("已切换到备用下载源（2/4）");
    expect(panel?.textContent).not.toContain("2.4 MB");
    expect(text()).toContain("0 B · 已切换到备用下载源（2/4）");

    // 换源那一刻字回到 0 B；新源报上来的第一条立即换上，之后按 500 ms 的节拍换
    await act(async () => {
      await vi.advanceTimersByTimeAsync(120);
    });
    expect(text()).toContain("2.4 MB / 12.0 MB · 已切换到备用下载源（2/4）");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(380);
    });
    expect(text()).toContain("2.4 MB / 12.0 MB · 已切换到备用下载源（2/4）");
    expect(text()).not.toContain("9.6 MB");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(150);
    });
    await flush();
    // 下完后留住的那一拍里换源说明还在，与推满的进度同处一句
    expect(text()).toContain("12.0 MB / 12.0 MB · 已切换到备用下载源（2/4）");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(COMPLETION_HOLD_S * 1000);
    });
    expect(text()).toContain("新版本已下载。");
    expect(text()).not.toContain("已切换到备用下载源");
  });

  it("签名不符：说明块写固定原因，没有另放的原文", async () => {
    ipc.overrides.set("download_update", () => {
      throw new IpcError("update_signature_invalid", "signature verification failed");
    });
    await mount("about");
    await click(button("检查更新"));
    await click(button("查看更新"));
    await click(button("下载更新"));
    await flush();

    const panel = openDialogs()[0];
    expect(panel?.querySelector('[role="alert"]')?.textContent).toBe("下载失败：更新包签名校验未通过，已丢弃，不会安装");
    expect(panel?.querySelector("[data-selectable]")).toBeNull();
  });

  it("更新源上没有清单：后端按没有新版本回 null，卡片写已是最新，不算失败", async () => {
    ipc.overrides.set("check_update", () => null);
    await mount("about");
    await click(button("检查更新"));
    expect(text()).toContain("已是最新版本");
    expect(text()).not.toContain("检查更新失败");
    expect(all("button").some((b) => b.textContent === "重试")).toBe(false);
  });

  describe("上次拉起的安装程序没起来", () => {
    const missedNotice = () => section(`${APP_NAME}更新`).querySelector('[data-tone="warn"]');

    it("卡片在状态行上面说明可能被安全软件拦截，「手动下载」交给 opener 插件打开发布页", async () => {
      ipc.overrides.set("update_installer_missed", () => "0.2.0");
      ipc.overrides.set("plugin:opener|open_url", () => null);
      await mount("about");
      const notice = missedNotice();
      if (notice === null) throw new Error("更新卡上没有说明块");
      expect(notice.querySelector('[class*="calloutTitle"]')?.textContent).toBe("安装程序未能启动，可能被安全软件拦截");
      expect(notice.textContent).toContain("上次更新到 0.2.0 时安装程序未能运行，更新未安装。请从发布页手动下载安装包并安装。");
      // 排在状态行之前：先读到没装上，再看状态行
      expect(notice.compareDocumentPosition(button("检查更新")) & Node.DOCUMENT_POSITION_FOLLOWING).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
      await click(button("手动下载"));
      expect(callsOf(ipc, "plugin:opener|open_url")).toEqual([{ url: `${REPO_URL}/releases` }]);
    });

    it("没有这回事时没有说明块", async () => {
      await mount("about");
      expect(callsOf(ipc, "update_installer_missed")).toHaveLength(1);
      expect(missedNotice()).toBeNull();
      expect(text()).not.toContain("安装程序未能启动");
    });

    it("读不出来时写明原因、给重试，重试成功就收起", async () => {
      let calls = 0;
      ipc.overrides.set("update_installer_missed", () => {
        calls += 1;
        if (calls === 1) throw new IpcError("internal", "后端没有回应");
        return null;
      });
      await mount("about");
      const alert = section(`${APP_NAME}更新`).querySelector('[data-tone="danger"]');
      expect(alert?.querySelector('[class*="calloutTitle"]')?.textContent).toBe("无法读取上次更新的结果");
      expect(alert?.querySelector('[class*="errorText"]')?.textContent).toBe("后端没有回应");
      await click(button("重试"));
      expect(calls).toBe(2);
      expect(section(`${APP_NAME}更新`).querySelector('[data-tone="danger"]')).toBeNull();
    });
  });

  describe("更新通道", () => {
    const card = () => section(`${APP_NAME}更新`);
    /** 卡里在场的状态行（退场中的旧内容层带 inert）。 */
    const statusLine = () => {
      const found = live(`.${settingsStyles.updateRow}`).find((row) => card().contains(row));
      if (found === undefined) throw new Error("更新卡里没有状态行");
      return found;
    };
    const status = () => [statusLine().querySelector(`.${settingsStyles.updateTitle}`)?.textContent, statusLine().querySelector(`.${settingsStyles.mutedText}`)?.textContent];
    const checkedTiles = () => live<HTMLButtonElement>('[role="radiogroup"] [role="radio"][aria-checked="true"]').map((t) => t.textContent?.slice(0, 3));
    const dialogButton = (label: string) => {
      const found = all<HTMLButtonElement>(OPEN_DIALOG + " button").find((b) => b.textContent === label);
      if (found === undefined) throw new Error(`确认框里没有「${label}」`);
      return found;
    };
    const commandOrder = (...cmds: string[]) => ipc.calls.filter((c) => cmds.includes(c.cmd)).map((c) => c.cmd);
    const advance = (ms: number) =>
      act(async () => {
        await vi.advanceTimersByTimeAsync(ms);
      });

    it("放在状态行之下、「自动检查更新」之上；勾选生效的偏好，「当前安装」标在包的通道上", async () => {
      await mount("about");
      const group = card().querySelector<HTMLElement>('[role="radiogroup"]');
      const toggle = card().querySelector<HTMLElement>('[role="switch"]');
      if (group === null || toggle === null) throw new Error("更新卡里少了选项块或开关");
      expect(group.getAttribute("aria-label")).toBe("更新通道");
      expect(statusLine().compareDocumentPosition(group) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      expect(group.compareDocumentPosition(toggle) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      expect(group.closest(`.${settingsStyles.channelBlock}`)?.textContent).toContain(
        "更新通道从所选通道接收更新。选择更稳定的通道时，将保留当前版本，待该通道发布更高版本后再切换。",
      );
      expect(checkedTiles()).toEqual(["正式版"]);
      expect(radio("正式版").textContent).toContain("当前安装");
      expect([radio("预览版").textContent, radio("测试版").textContent].some((t) => t?.includes("当前安装"))).toBe(false);
    });

    it("选更快的线：马上写入、不弹确认；检查后状态行写出新版本属于哪条线", async () => {
      await mount("about");
      await click(radio("测试版"));
      expect(callsOf(ipc, "set_update_channel")).toEqual([{ channel: "beta" }]);
      expect(openDialogs()).toEqual([]);
      expect(checkedTiles()).toEqual(["测试版"]);
      expect(status()).toEqual(["当前版本 0.1.0", "已开启启动时自动检查"]);

      await click(button("检查更新"));
      expect(status()).toEqual(["有新版本 0.3.0-beta.1", "属于测试版 · 发布于 2026年10月30日"]);
    });

    it("选更慢的线：不弹确认，状态行当场写明要等到哪个正式版、在那之前收不到哪条线的更新；检查过后照样这么写", async () => {
      setMockUpdaterVersion("1.0.0-dev.60");
      await mount("about");
      expect(checkedTiles()).toEqual(["预览版"]);
      expect(radio("预览版").textContent).toContain("当前安装");
      await click(radio("测试版"));
      expect(callsOf(ipc, "set_update_channel")).toEqual([{ channel: "beta" }]);
      expect(openDialogs()).toEqual([]);
      expect(status()).toEqual(["测试版暂无可升级版本", "需要等待正式版 1.0.0 发布，在此之前不会收到预览版的更新"]);

      await click(button("检查更新"));
      const [title, sub] = status();
      expect(title).toBe("测试版暂无可升级版本");
      expect(sub).toMatch(/^需要等待正式版 1\.0\.0 发布，在此之前不会收到预览版的更新 · 上次检查：.+$/);
    });

    it("偏好选成还没发布的正式版：允许选，检查后状态行说发布前不会收到任何更新", async () => {
      setMockUpdaterVersion("1.0.0-beta.3");
      setMockUpdateManifest("stable", { state: "not_published" });
      await mount("about");
      await click(radio("正式版"));
      expect(callsOf(ipc, "set_update_channel")).toEqual([{ channel: "stable" }]);
      expect(status()).toEqual(["正式版暂无可升级版本", "需要等待正式版 1.0.0 发布，在此之前不会收到测试版的更新"]);

      await click(button("检查更新"));
      const [title, sub] = status();
      expect(title).toBe("正式版尚未发布");
      expect(sub).toMatch(/^发布前不会收到任何更新 · 上次检查：.+$/);
    });

    it("正在下载时改通道：先确认，继续下载则不写、下载照旧；确认后先取消下载、等它返回再写，状态行回到未检查", async () => {
      await mount("about");
      await click(button("检查更新"));
      await click(button("查看更新"));
      await click(button("下载更新"));
      // 第一条进度到时百分数直接写出；之后的随平滑逐帧走，到哪一格不在这里核对
      await advance(130);
      await click(button("后台下载"));
      expect(status()[0]).toBe("正在下载 0.2.0 · 20%");

      await click(radio("测试版"));
      expect(all(OPEN_DIALOG + " h2").map((h) => h.textContent)).toEqual(["将更新通道更改为测试版？"]);
      expect(openDialogs()[0]?.textContent).toContain("正在下载的 0.2.0 将被取消。更改后按测试版检查更新。");
      await click(dialogButton("继续下载"));
      expect(callsOf(ipc, "set_update_channel")).toEqual([]);
      expect(callsOf(ipc, "cancel_task")).toEqual([]);
      expect(checkedTiles()).toEqual(["正式版"]);
      expect(status()[0]).toMatch(/^正在下载 0\.2\.0/);

      await click(radio("测试版"));
      await click(dialogButton("更改为测试版"));
      // 假后端每 120 ms 才看一次取消，走过这一步下载命令才返回
      await advance(150);
      await flush();
      expect(commandOrder("cancel_task", "set_update_channel")).toEqual(["cancel_task", "set_update_channel"]);
      expect(callsOf(ipc, "set_update_channel")).toEqual([{ channel: "beta" }]);
      expect(checkedTiles()).toEqual(["测试版"]);
      expect(status()).toEqual(["当前版本 0.1.0", "已开启启动时自动检查"]);
    });

    it("已下好时改通道：确认框说丢掉下好的那一版；确认后写入，不取消任何下载，状态行回到未检查", async () => {
      await mount("about");
      await click(button("检查更新"));
      await click(button("查看更新"));
      await click(button("下载更新"));
      await advance(250);
      await click(button("后台下载"));
      await advance(1000);
      await flush();
      expect(status()[0]).toBe("0.2.0 已下载，等待安装");

      await click(radio("预览版"));
      expect(openDialogs()[0]?.textContent).toContain("已下载的 0.2.0 将被丢弃。更改后按预览版检查更新。");
      expect(all<HTMLButtonElement>(OPEN_DIALOG + " button").map((b) => b.textContent)).toEqual(["取消", "更改为预览版"]);
      await click(dialogButton("更改为预览版"));
      expect(callsOf(ipc, "set_update_channel")).toEqual([{ channel: "dev" }]);
      expect(callsOf(ipc, "cancel_task")).toEqual([]);
      expect(checkedTiles()).toEqual(["预览版"]);
      expect(status()).toEqual(["当前版本 0.1.0", "已开启启动时自动检查"]);
    });

    it("下好的那一版读不了这台电脑上的数据：状态行说暂时没有能装的、已丢弃；再检查时写被拒的那一版", async () => {
      setMockUpdateDataTooNew(["0.2.0"]);
      await mount("about");
      await click(button("检查更新"));
      await click(button("查看更新"));
      await click(button("下载更新"));
      await advance(250);
      await click(button("后台下载"));
      await advance(1000);
      await flush();
      expect(status()).toEqual(["暂无可安装的新版本", "0.2.0 无法读取本机数据，已丢弃"]);
      expect(statusLine().querySelector("button")?.textContent).toBe("检查更新");

      await click(statusLine().querySelector("button") as HTMLButtonElement);
      expect(callsOf(ipc, "check_update")).toHaveLength(2);
      const [title, sub] = status();
      expect(title).toBe("暂无可安装的新版本");
      expect(sub).toMatch(/^0\.2\.0 无法读取本机数据 · 上次检查：.+$/);
    });

    it("偏好通道的更新源还没跟上：状态行用中性的说法，按钮是重试", async () => {
      setMockUpdateManifest("stable", { state: "stale", version: "0.1.0", seen: "0.2.0" });
      await mount("about");
      await click(button("检查更新"));
      expect(status()).toEqual(["正式版的更新源尚未同步", "该更新源返回的版本比本机此前获取的版本旧。请稍后重试"]);
      expect(statusLine().querySelector("button")?.textContent).toBe("重试");
      expect(all("[data-selectable]").filter((el) => card().contains(el))).toEqual([]);
    });

    it("写入失败：弹「无法保存「更新通道」」，选项回到原值", async () => {
      ipc.overrides.set("set_update_channel", () => {
        throw new IpcError("config_write_failed", "配置文件写不进去");
      });
      await mount("about");
      await click(radio("测试版"));
      expect(toasts()).toContainEqual({ tone: "error", title: "无法保存「更新通道」", body: "配置文件写不进去" });
      expect(checkedTiles()).toEqual(["正式版"]);
      expect(status()).toEqual(["当前版本 0.1.0", "已开启启动时自动检查"]);
    });

    it.each([
      { name: "没配签名公钥", setup: () => setMockUpdaterUnsupported("missing_pubkey"), sub: "此版本未配置更新签名公钥，无法校验更新包，因此不检查更新" },
      { name: "版本号认不出通道", setup: () => setMockUpdaterVersion("0.1.0-alpha.1"), sub: "无法从此版本的版本号识别发布通道，更新来源未知，因此不检查更新" },
    ])("不支持自更新（$name）：没有选项块，状态行照旧说明原因", async ({ setup, sub }) => {
      setup();
      await mount("about");
      expect(status()).toEqual(["当前环境不支持自动更新", sub]);
      expect(card().querySelector('[role="radiogroup"]')).toBeNull();
      expect(card().querySelector(`.${settingsStyles.channelBlock}`)).toBeNull();
    });

    it("更新信息无法读取：换成带重试的说明块，没有选项块", async () => {
      ipc.overrides.set("updater_info", () => {
        throw new IpcError("io", "读不到更新信息");
      });
      await mount("about");
      expect(card().textContent).toContain("无法读取版本信息");
      expect(card().querySelector('[role="radiogroup"]')).toBeNull();
      const retry = [...card().querySelectorAll<HTMLButtonElement>('[data-tone="danger"] button')];
      expect(retry.map((b) => [b.textContent, b.dataset.variant, b.dataset.size])).toEqual([["重试", "ghost", "sm"]]);
    });

    describe("立即切换到更慢的通道", () => {
      const CURRENT = "1.0.0-dev.60";
      const BETA5_DATE = Date.UTC(2026, 10, 20, 8, 0, 0);
      const READY: SwitchJudgmentDto = { target_channel: "beta", state: "ready", version: "1.0.0-beta.5", date: BETA5_DATE };

      /** 后端此刻的判定与已下好的切换包：由用例设定，三条切换命令与更新信息都按它答。 */
      let judgment: SwitchJudgmentDto | null;
      let switchPackage: { version: string; channel: UpdateChannel } | null;

      /** 在假后端给的更新信息上补上判定（只在等待时给）与已下好的切换包。 */
      const withSwitch = (info: UpdaterInfoDto): UpdaterInfoDto => ({
        ...info,
        switch: info.relation === "waiting" ? judgment : null,
        ...(switchPackage === null ? {} : { downloaded_version: switchPackage.version, downloaded_channel: switchPackage.channel, downloaded_intent: "switch" as const, install_on_exit: false }),
      });

      beforeEach(() => {
        setMockUpdaterVersion(CURRENT);
        judgment = { target_channel: "beta", state: "unknown", version: null, date: null };
        switchPackage = null;
        ipc.overrides.set("updater_info", async (args) => withSwitch(await mockInvoke<UpdaterInfoDto>("updater_info", args)));
        // 改了偏好后端随之丢掉已下好的包
        ipc.overrides.set("set_update_channel", async (args) => {
          switchPackage = null;
          return withSwitch(await mockInvoke<UpdaterInfoDto>("set_update_channel", args));
        });
      });

      /** 后端判定之后答 prepare_channel_switch，并把判定记下，之后的更新信息同样报它。 */
      function prepareAnswers(next: SwitchJudgmentDto, candidate: SwitchPreparationDto["candidate"] = null) {
        ipc.overrides.set("prepare_channel_switch", () => {
          judgment = next;
          return { judgment: next, candidate };
        });
      }

      const switchRows = () => live(`.${settingsStyles.switchRow}`).filter((row) => card().contains(row));
      function switchRow(): HTMLElement {
        const rows = switchRows();
        if (rows.length !== 1) throw new Error(`更新卡里应当恰好一行「立即切换到…」，实为 ${rows.length} 行`);
        return rows[0];
      }
      function switchButton(): HTMLButtonElement {
        const found = switchRow().querySelector<HTMLButtonElement>("button");
        if (found === null) throw new Error("「立即切换到…」一行里没有按钮");
        return found;
      }
      const switchText = () => [switchRow().querySelector('[id$="-title"]')?.textContent, switchRow().querySelector('[id$="-desc"]')?.textContent, shownText(switchButton())];
      const switchStatus = () => switchRow().querySelector('[role="status"]')?.textContent;

      it("选更慢的线后在选项块下面出现那一行；点「切换到测试版…」先检查加判定，判定为可以切换时进入可切换并打开更新面板", async () => {
        const prepared = deferred<SwitchPreparationDto>();
        ipc.overrides.set("prepare_channel_switch", () => prepared.promise);
        await mount("about");
        expect(switchRows()).toEqual([]);

        await click(radio("测试版"));
        expect(switchText()).toEqual(["立即切换到测试版", "将安装测试版的最新版本，该版本比当前安装的版本旧。账户与游戏文件将保留。", "切换到测试版…"]);
        // 排在选项块之后、「自动检查更新」之前
        const group = card().querySelector('[role="radiogroup"]');
        const toggle = card().querySelector('[role="switch"]');
        if (group === null || toggle === null) throw new Error("更新卡里少了选项块或开关");
        expect([group.compareDocumentPosition(switchRow()) & Node.DOCUMENT_POSITION_FOLLOWING, switchRow().compareDocumentPosition(toggle) & Node.DOCUMENT_POSITION_FOLLOWING]).toEqual([
          Node.DOCUMENT_POSITION_FOLLOWING,
          Node.DOCUMENT_POSITION_FOLLOWING,
        ]);
        expect(switchStatus()).toBe("");

        await click(switchButton());
        expect(callsOf(ipc, "prepare_channel_switch")).toHaveLength(1);
        expect(status()[0]).toBe("正在检查…");
        expect([switchButton().getAttribute("aria-busy"), switchStatus()]).toEqual(["true", "正在获取测试版的当前版本…"]);
        expect(openDialogs()).toEqual([]);

        judgment = READY;
        await act(async () => {
          prepared.resolve({ judgment: READY, candidate: { version: "1.0.0-beta.5", current_version: CURRENT, notes: "测试版的说明。", date: BETA5_DATE, channel: "beta", switch: true } });
          await settle(20);
        });
        expect(status()).toEqual(["可切换到测试版 1.0.0-beta.5", "此版本比当前安装的版本旧"]);
        expect(openDialogs()).toHaveLength(1);
        expect([switchButton().getAttribute("aria-busy"), switchStatus()]).toEqual([null, "将安装测试版 1.0.0-beta.5，此版本比当前安装的 1.0.0-dev.60 旧。账户与游戏文件将保留。"]);
        // 判定本身就是那一次检查，不另发普通检查
        expect(callsOf(ipc, "check_update")).toEqual([]);
      });

      it("判定不是可以切换：回到点之前的阶段、不开面板，那一行换成判定的说明并念出来，按钮带原因不可用", async () => {
        setMockUpdatePreference("beta");
        prepareAnswers({ target_channel: "beta", state: "below_floor", version: "1.0.0-beta.3", date: null });
        await mount("about");
        await click(switchButton());
        expect(callsOf(ipc, "prepare_channel_switch")).toHaveLength(1);
        expect(status()).toEqual(["测试版暂无可升级版本", "需要等待正式版 1.0.0 发布，在此之前不会收到预览版的更新"]);
        expect(openDialogs()).toEqual([]);
        expect(switchText()).toEqual(["立即切换到测试版", "测试版的更新源尚未同步。请稍后重试。", "切换到测试版…"]);
        expect([switchButton().getAttribute("aria-disabled"), switchStatus()]).toEqual(["true", "测试版的更新源尚未同步。请稍后重试。"]);
        // 判定结果不是失败，不弹通知
        expect(toasts()).toEqual([]);
      });

      it("读不了本机数据：按钮是「更改为预览版」，点了直接把偏好改回包的通道、不弹确认，那一行随之收起，焦点交给选回的那一块", async () => {
        setMockUpdatePreference("beta");
        judgment = { target_channel: "beta", state: "data_too_new", version: "1.0.0-beta.5", date: null };
        await mount("about");
        expect(switchText()).toEqual([
          "立即切换到测试版",
          "测试版 1.0.0-beta.5 无法读取本机数据，当前无法切换。如需继续接收更新，可将更新通道更改为预览版。",
          "更改为预览版",
        ]);
        await click(switchButton());
        expect(callsOf(ipc, "set_update_channel")).toEqual([{ channel: "dev" }]);
        expect(callsOf(ipc, "prepare_channel_switch")).toEqual([]);
        expect(openDialogs()).toEqual([]);
        expect(checkedTiles()).toEqual(["预览版"]);
        expect(switchRows()).toEqual([]);
        expect(document.activeElement).toBe(radio("预览版"));
        expect(status()).toEqual(["当前版本 1.0.0-dev.60", "已开启启动时自动检查"]);
      });

      it("已下好的是切换包：状态行说等待切换、按钮「重启并切换」；改通道的确认框里版本带着通道，确认后丢掉、回到未检查", async () => {
        setMockUpdatePreference("beta");
        judgment = READY;
        switchPackage = { version: "1.0.0-beta.5", channel: "beta" };
        await mount("about");
        expect(status()).toEqual(["测试版 1.0.0-beta.5 已下载，等待切换", `切换时${APP_NAME}将短暂关闭`]);
        expect(shownText(statusLine().querySelector("button") as HTMLButtonElement)).toBe("重启并切换");
        expect(shownText(switchButton())).toBe("切换到测试版…");

        await click(radio("预览版"));
        expect(openDialogs()[0]?.textContent).toContain("已下载的测试版 1.0.0-beta.5 将被丢弃。更改后按预览版检查更新。");
        await click(dialogButton("更改为预览版"));
        expect(callsOf(ipc, "set_update_channel")).toEqual([{ channel: "dev" }]);
        expect(checkedTiles()).toEqual(["预览版"]);
        expect(status()).toEqual(["当前版本 1.0.0-dev.60", "已开启启动时自动检查"]);
        expect(switchRows()).toEqual([]);
      });
    });
  });

  it("支持卡：打开日志目录", async () => {
    await mount("about");
    await click(rowButton("打开日志目录", "打开"));
    expect(commands.calls).toEqual(["open-logs"]);
  });

  it("支持卡：导出诊断包不选实例，默认文件名不带实例段，写成后通知带路径", async () => {
    const dest = "D:\\反馈\\诊断包.zip";
    vi.mocked(pickSaveFile).mockResolvedValueOnce(dest);
    await mount("about");
    await click(rowButton("导出诊断包", "导出"));
    expect(vi.mocked(pickSaveFile).mock.calls).toEqual([
      [{ title: "导出诊断包", filter: { name: "诊断包（*.zip）", extensions: ["zip"] }, defaultPath: expect.stringMatching(new RegExp(`^${APP_NAME_EN}-diagnostics-\\d{8}-\\d{6}\\.zip$`)) }],
    ]);
    expect(callsOf(ipc, "export_diagnostic_bundle")).toEqual([{ versionId: null, dest }]);
    expect(toasts()).toContainEqual({ tone: "success", title: "已导出诊断包", body: dest });
  });

  // AGPL 第 5(d) 条要界面上有版权声明、无担保与可按协议转发的说明，以及看协议全文的入口（入口见下面的协议全文用例）；
  // 素材不按 AGPL 授权，所以自由软件一句只说程序代码，素材许可与名称商标另起两句
  it("页尾依次写版权声明、代码的自由软件与无担保声明、素材许可、名称商标、Minecraft 商标与数据来源声明", async () => {
    await mount("about");
    expect(all('[class*="disclaimer"]').map((p) => p.textContent)).toEqual([
      "Copyright \u00A9 2026 Shinoyuki_Miyako",
      `${APP_NAME}的程序代码是自由软件，可按 AGPL-3.0-only 及附加条款转发与修改。程序代码按现状提供，不提供任何担保。`,
      "应用图标、像素花瓣徽记等列于素材许可中的美术素材另按 CC BY-NC-ND 4.0 授权：可非商业地原样转发并署名，不可商用，也不可改作后发布。",
      `「${APP_NAME}」「${APP_NAME_EN}」的名称与徽记不授予商标权。向他人提供修改版的构建产物时，须改用不会混淆的名称与图标，并注明该版本不出自原作者。`,
      `Minecraft 是 Mojang Studios 的商标。实例图标、皮肤与全景图等原版图案读取自本机的游戏文件，不随${APP_NAME}分发。` +
        "Mod 与整合包的信息和文件来自 Modrinth 与 CurseForge。Mod 的中文名整理自 MC 百科（mcmod.cn，CC BY-NC-SA 3.0 CN）。" +
        `${APP_NAME}是社区开源项目，与 Mojang Studios 和 Microsoft 无关联。`,
    ]);
  });

  it("支持卡里问题反馈紧跟诊断包；六份文本另成一张须知与许可卡，排在支持卡之后", async () => {
    await mount("about");
    const titles = (card: string) =>
      [...section(card).querySelectorAll('button:not([role="combobox"])')].map((b) => b.closest('[class*="row"]')?.firstElementChild?.firstElementChild?.textContent);
    expect(titles("支持")).toEqual(["使用文档", "导出诊断包", "问题反馈", "打开日志目录"]);
    expect(titles("须知与许可")).toEqual(["使用须知", "隐私说明", "协议全文", "附加条款", "素材许可", "第三方许可"]);
    expect(section("支持").compareDocumentPosition(section("须知与许可"))).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
  });

  describe.each([
    { title: "使用须知", url: "/usage-notice.md" },
    { title: "隐私说明", url: "/privacy.md" },
  ])("$title", ({ title, url }) => {
    it("打开弹窗时才读产物里的文件：副标题是文首的版本号，正文按富文本画、加粗照样加粗，文首两行不重复显示；关上再开不重读", async () => {
      // 随机的版本号与正文：显示的必须是读回来的那份，而不是哪里写死的文本
      const version = 1 + Math.floor(Math.random() * 999);
      const marker = Math.random().toString(36).slice(2);
      const body = `# ${APP_NAME}${title}\n\n版本：${version}\n\n开头一段 ${marker}。\n\n## 1. 小节\n\n- **重要的一条。**\n- 普通的一条。\n`;
      const fetchMock = vi.fn(async (_url: string) => ({ ok: true, status: 200, text: async () => body }));
      vi.stubGlobal("fetch", fetchMock);
      await mount("about");
      expect(fetchMock).not.toHaveBeenCalled();

      await click(rowButton(title, "查看"));
      expect(fetchMock.mock.calls.map((c) => c[0])).toEqual([url]);
      const [dialog] = openDialogs();
      expect(dialog.querySelector("h2")?.textContent).toBe(title);
      expect(dialog.className).toContain("noticeDialog");
      expect(dialog.querySelector("h2 + p")?.textContent).toBe(`第 ${version} 版`);
      const region = dialog.querySelector<HTMLElement>('[role="region"]');
      if (region === null) throw new Error("须知的正文区没有画出来");
      expect(region.getAttribute("aria-label")).toBe(title);
      expect(region.tabIndex).toBe(0);
      expect([...region.querySelectorAll("p, h4, li")].map((el) => [el.tagName, el.textContent])).toEqual([
        ["P", `开头一段 ${marker}。`],
        ["H4", "1. 小节"],
        ["LI", "重要的一条。"],
        ["P", "重要的一条。"],
        ["LI", "普通的一条。"],
        ["P", "普通的一条。"],
      ]);
      expect([...region.querySelectorAll("strong")].map((el) => el.textContent)).toEqual(["重要的一条。"]);
      expect(region.textContent).not.toContain("版本：");
      expect(region.textContent).not.toContain(`${APP_NAME}${title}`);
      expect(dialog.querySelector("pre")).toBeNull();

      await click(button("关闭"));
      expect(openDialogs()).toHaveLength(0);
      await click(rowButton(title, "查看"));
      expect(fetchMock).toHaveBeenCalledTimes(1);
      expect(openDialogs()[0]?.querySelector("h2 + p")?.textContent).toBe(`第 ${version} 版`);
    });

    it("读不出来：弹窗里写明原因与请求地址，不留白、没有版本号；重试再读一次", async () => {
      const body = `# ${title}\n\n版本：3\n\n正文\n`;
      const fetchMock = vi
        .fn(async (_url: string) => ({ ok: true, status: 200, text: async () => body }))
        .mockResolvedValueOnce({ ok: false, status: 404, text: async () => "Not Found" });
      vi.stubGlobal("fetch", fetchMock);
      await mount("about");
      await click(rowButton(title, "查看"));

      const [dialog] = openDialogs();
      const alert = dialog.querySelector('[role="alert"]');
      expect(alert?.querySelector('[class*="calloutTitle"]')?.textContent).toBe(`无法读取${title}`);
      // 标题已点名是哪份，原文只给原因
      expect(alert?.querySelector('[class*="errorText"]')?.textContent).toBe(`${url} 返回 404`);
      expect(dialog.querySelector("h2 + p")).toBeNull();
      expect(dialog.querySelector('[role="region"]')).toBeNull();

      await click(all<HTMLButtonElement>(OPEN_DIALOG + " button").find((b) => b.textContent === "重试") as HTMLButtonElement);
      expect(fetchMock).toHaveBeenCalledTimes(2);
      expect(openDialogs()[0]?.querySelector("h2 + p")?.textContent).toBe("第 3 版");
      expect(openDialogs()[0]?.querySelector('[role="region"]')?.textContent).toBe("正文");
    });

    it("文首没有版本号：按读失败显示原因，不当成第 1 版", async () => {
      vi.stubGlobal("fetch", vi.fn(async (_url: string) => ({ ok: true, status: 200, text: async () => `# ${title}\n\n正文\n` })));
      await mount("about");
      await click(rowButton(title, "查看"));
      const [dialog] = openDialogs();
      // 标题已点名是哪份，原文只给原因
      expect(dialog.querySelector('[role="alert"] [class*="errorText"]')?.textContent).toBe("文首应为一行「# 标题」，下一行为「版本：N」（N 为从 1 起的整数）");
      expect(dialog.querySelector('[role="region"]')).toBeNull();
    });
  });

  describe.each([
    { title: "附加条款", url: "/LICENSE-ADDITIONAL-TERMS.md" },
    { title: "素材许可", url: "/LICENSE-ASSETS.md" },
  ])("$title", ({ title, url }) => {
    it("打开弹窗时才读产物里的文件，Markdown 原样显示；关上再开不重读", async () => {
      // 随机一行：显示的必须是读回来的那份，而不是哪里写死的文本
      const body = `# ${title}\n\nCopyright (C) 2026 维护者\n\n> ${Math.random().toString(36).slice(2)}\n\n- 一\n- 二\n`;
      const fetchMock = vi.fn(async (_url: string) => ({ ok: true, status: 200, text: async () => body }));
      vi.stubGlobal("fetch", fetchMock);
      await mount("about");
      expect(fetchMock).not.toHaveBeenCalled();

      await click(rowButton(title, "查看"));
      expect(fetchMock.mock.calls.map((c) => c[0])).toEqual([url]);
      const [dialog] = openDialogs();
      expect(dialog.querySelector("h2")?.textContent).toBe(title);
      expect(dialog.className).toContain("licenseDialog");
      expect(dialog.querySelector("h2 + p")?.textContent).toBe("中文为准，附英文对照");
      const region = dialog.querySelector<HTMLElement>('pre[role="region"]');
      expect(region?.getAttribute("aria-label")).toBe(title);
      expect(region?.tabIndex).toBe(0);
      expect(region?.textContent).toBe(body);

      await click(button("关闭"));
      expect(openDialogs()).toHaveLength(0);
      await click(rowButton(title, "查看"));
      expect(fetchMock).toHaveBeenCalledTimes(1);
      expect(openDialogs()[0]?.querySelector('pre[role="region"]')?.textContent).toBe(body);
    });

    it("读不出来：弹窗里写明原因与请求地址，不留白；重试再读一次", async () => {
      const body = `# ${title}\n`;
      const fetchMock = vi
        .fn(async (_url: string) => ({ ok: true, status: 200, text: async () => body }))
        .mockResolvedValueOnce({ ok: false, status: 404, text: async () => "Not Found" });
      vi.stubGlobal("fetch", fetchMock);
      await mount("about");
      await click(rowButton(title, "查看"));

      const [dialog] = openDialogs();
      const alert = dialog.querySelector('[role="alert"]');
      expect(alert?.querySelector('[class*="calloutTitle"]')?.textContent).toBe(`无法读取${title}`);
      // 标题已点名是哪份，原文只给原因
      expect(alert?.querySelector('[class*="errorText"]')?.textContent).toBe(`${url} 返回 404`);
      expect(dialog.querySelector("pre")).toBeNull();

      await click(all<HTMLButtonElement>(OPEN_DIALOG + " button").find((b) => b.textContent === "重试") as HTMLButtonElement);
      expect(fetchMock).toHaveBeenCalledTimes(2);
      expect(openDialogs()[0]?.querySelector('pre[role="region"]')?.textContent).toBe(body);
    });
  });

  it("协议全文弹窗打开就取满高；读取中的转圈先只占位不显形，过了出现延迟才显形，读到后换成原文", async () => {
    const response = deferred<unknown>();
    vi.stubGlobal("fetch", vi.fn(async () => response.promise));
    await mount("about");
    await click(rowButton("协议全文", "查看"));
    const [dialog] = openDialogs();
    expect(dialog.className).toContain("licenseDialog");
    const loading = () => dialog.querySelector<HTMLElement>('[aria-busy="true"] > [aria-hidden="true"]');
    expect(loading()?.hasAttribute("data-pending")).toBe(true);
    expect(loading()?.textContent).toBe("正在读取协议全文…");
    // 转圈所在的骨架层对读屏隐藏：读取中的说明另有一份在它外面，转圈显形时才写进去，读屏念得到
    const statuses = [...dialog.querySelectorAll<HTMLElement>('[role="status"]')].filter((el) => el.closest('[aria-hidden="true"]') === null);
    if (statuses.length !== 1) throw new Error(`弹窗里读屏听得到的读取中说明应只有一份，实际有 ${statuses.length} 份`);
    const [status] = statuses;
    expect(status.textContent).toBe("");
    // 用的是加载层自带的那一份：紧挨着加载层的根（带 aria-busy），带着不参与让位的标记
    expect([status.nextElementSibling?.getAttribute("aria-busy"), status.hasAttribute(REFLOW_SKIP_ATTR)]).toEqual(["true", true]);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(loading()?.hasAttribute("data-pending")).toBe(false);
    expect(status.textContent).toBe("正在读取协议全文…");

    const license = `GNU AFFERO GENERAL PUBLIC LICENSE ${Math.random().toString(36).slice(2)}\n`;
    await act(async () => {
      response.resolve({ ok: true, status: 200, text: async () => license });
      await settle(20);
    });
    // 转圈一旦显形至少停留一个出现延迟，再换成原文
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(dialog.querySelector('pre[role="region"]')?.textContent).toBe(license);
    expect(dialog.querySelector('[aria-busy="true"]')).toBeNull();
    expect(status.textContent).toBe("");
  });

  it("第三方许可：条数读到之前副标题先占住一行，读到后原位换成条数；弹窗打开就取满高", async () => {
    const response = deferred<unknown>();
    vi.stubGlobal("fetch", vi.fn(async () => response.promise));
    await mount("about");
    await click(rowButton("第三方许可", "查看"));
    const [dialog] = openDialogs();
    expect(dialog.className).toContain("licenseDialog");
    const subtitle = () => dialog.querySelector<HTMLElement>("h2 + p");
    expect([subtitle()?.hasAttribute("data-pending"), subtitle()?.textContent]).toEqual([true, ""]);
    await act(async () => {
      response.resolve({ ok: true, status: 200, json: async () => MANIFEST });
      await settle(20);
    });
    expect([subtitle()?.hasAttribute("data-pending"), subtitle()?.textContent]).toEqual([false, "共 3 个，构建时从依赖树生成"]);
  });

  it("协议全文、附加条款与素材许可各读各的文件，先开过一份不影响另一份", async () => {
    const fetchMock = vi.fn(async (url: string) => ({ ok: true, status: 200, text: async () => `正文 ${url}` }));
    vi.stubGlobal("fetch", fetchMock);
    await mount("about");
    for (const [title, url] of [
      ["协议全文", "/LICENSE.txt"],
      ["附加条款", "/LICENSE-ADDITIONAL-TERMS.md"],
      ["素材许可", "/LICENSE-ASSETS.md"],
    ]) {
      await click(rowButton(title, "查看"));
      expect(openDialogs()[0]?.querySelector('pre[role="region"]')?.textContent).toBe(`正文 ${url}`);
      await click(button("关闭"));
    }
    expect(fetchMock.mock.calls.map((c) => c[0])).toEqual(["/LICENSE.txt", "/LICENSE-ADDITIONAL-TERMS.md", "/LICENSE-ASSETS.md"]);
  });

  it("协议全文：打开弹窗时才读 LICENSE.txt，换行与缩进原样显示；关上再开不重读", async () => {
    // 随机一行：显示的必须是读回来的那份，而不是哪里写死的文本
    const marker = `  ${Math.random().toString(36).slice(2)}`;
    const license = `                    GNU AFFERO GENERAL PUBLIC LICENSE\n                       Version 3, 19 November 2007\n\n${marker}\n\n  0. Definitions.\n`;
    const fetchMock = vi.fn(async (_url: string) => ({ ok: true, status: 200, text: async () => license }));
    vi.stubGlobal("fetch", fetchMock);
    await mount("about");
    expect(fetchMock).not.toHaveBeenCalled();

    await click(rowButton("协议全文", "查看"));
    expect(fetchMock.mock.calls.map((c) => c[0])).toEqual(["/LICENSE.txt"]);
    const [dialog] = openDialogs();
    expect(dialog.querySelector("h2")?.textContent).toBe("协议全文");
    expect(dialog.querySelector("h2 + p")?.textContent).toBe("AGPL-3.0-only，协议全文只有英文版");
    const region = dialog.querySelector<HTMLElement>('pre[role="region"]');
    expect(region?.getAttribute("aria-label")).toBe("协议全文");
    expect(region?.tabIndex).toBe(0);
    expect(region?.textContent).toBe(license);

    await click(button("关闭"));
    expect(openDialogs()).toHaveLength(0);
    await click(rowButton("协议全文", "查看"));
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(openDialogs()[0]?.querySelector('pre[role="region"]')?.textContent).toBe(license);
  });

  it("无法读取协议全文：弹窗里写明原因与请求地址，不留白；重试再读一次", async () => {
    const license = "GNU AFFERO GENERAL PUBLIC LICENSE\n";
    const fetchMock = vi
      .fn(async (_url: string) => ({ ok: true, status: 200, text: async () => license }))
      .mockResolvedValueOnce({ ok: false, status: 404, text: async () => "Not Found" });
    vi.stubGlobal("fetch", fetchMock);
    await mount("about");
    await click(rowButton("协议全文", "查看"));

    const [dialog] = openDialogs();
    const alert = dialog.querySelector('[role="alert"]');
    expect(alert?.querySelector('[class*="calloutTitle"]')?.textContent).toBe("无法读取协议全文");
    // 标题已点名是哪份，原文只给原因
    expect(alert?.querySelector('[class*="errorText"]')?.textContent).toBe("/LICENSE.txt 返回 404");
    expect(dialog.querySelector("pre")).toBeNull();
    expect(dialog.textContent).not.toContain("Not Found");

    await click(all<HTMLButtonElement>(OPEN_DIALOG + " button").find((b) => b.textContent === "重试") as HTMLButtonElement);
    expect(fetchMock).toHaveBeenCalledTimes(2);
    expect(openDialogs()[0]?.querySelector('[role="alert"]')).toBeNull();
    expect(openDialogs()[0]?.querySelector('pre[role="region"]')?.textContent).toBe(license);
  });

  it("品牌卡与版本信息取构建信息：版本、发布通道、构建日期、协议、素材许可与仓库地址；可复制整段或只复制仓库地址", async () => {
    const writeText = vi.fn(async (_text: string) => undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    await mount("about");
    // 品牌卡只写版本号，不挂程序的协议名：素材另有许可，协议与素材许可由版本信息卡逐项写
    expect(document.querySelector('[class*="brandSub"]')?.textContent).toBe("版本 0.3.0-preview.2");
    const card = section("版本信息");
    const rows = [...card.querySelectorAll("dl > div")].map((row) => [row.querySelector("dt")?.textContent, row.querySelector("dd")?.textContent]);
    const defaultRevocationDate = formatDate(Date.parse("2026-12-01T00:00:00Z"));
    expect(rows).toEqual([
      ["版本", "0.3.0-preview.2"],
      ["发布通道", "预览版"],
      ["构建日期", "2026年10月30日"],
      ["开源协议", "AGPL-3.0-only"],
      ["素材许可", "CC BY-NC-ND 4.0"],
      ["源代码", REPO_URL],
      [REVOCATION_COPY.label, `${REVOCATION_COPY.updatedAt(defaultRevocationDate)} · ${REVOCATION_COPY.serial(1)}`],
    ]);
    const copies = [...card.querySelectorAll<HTMLButtonElement>('button[aria-label="复制"]')];
    expect(copies).toHaveLength(2);
    await click(copies[1]);
    await click(copies[0]);
    expect(writeText.mock.calls.map((c) => c[0])).toEqual([
      REPO_URL,
      [`${APP_NAME_EN} 0.3.0-preview.2`, "发布通道：预览版", "构建日期：2026年10月30日", "开源协议：AGPL-3.0-only", "素材许可：CC BY-NC-ND 4.0", `源代码：${REPO_URL}`].join("\n"),
    ]);
  });

  it("安全列表状态：已获取时显示更新日期与编号，从未获取时显示尚未获取，读取失败时显示失败提示", async () => {
    const unmountCurrent = () => {
      view?.unmount();
      view = undefined;
    };
    const revocationValue = () => {
      const card = section("版本信息");
      const dt = [...card.querySelectorAll("dt")].find((el) => el.textContent === REVOCATION_COPY.label);
      return dt?.nextElementSibling?.textContent;
    };

    setMockRevocationStatus({ serial: 4, issued_at: "2026-12-15T12:00:00Z", fetched_at_ms: Date.parse("2026-12-16T00:00:00Z") });
    await mount("about");
    expect(revocationValue()).toBe("安全列表更新于 2026年12月15日 · 编号 4");

    unmountCurrent();
    resetRecorder(ipc);
    setMockRevocationStatus({ serial: null, issued_at: null, fetched_at_ms: null });
    await mount("about");
    expect(revocationValue()).toBe(REVOCATION_COPY.notFetched);

    unmountCurrent();
    resetRecorder(ipc);
    ipc.overrides.set("revocation_status", () => {
      throw new IpcError("io", "无法读取缓存");
    });
    await mount("about");
    expect(revocationValue()).toBe(REVOCATION_COPY.loadFailed);
  });

  it("本机与 fork 构建（构建信息的通道为 local）：品牌卡的通道标、「发布通道」一行与复制文本都写本机构建", async () => {
    vi.stubGlobal("__PETALFALL_BUILD__", { ...BUILD, version: "1.0.0", channel: "local" });
    const writeText = vi.fn(async (_text: string) => undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    await mount("about");
    expect(document.querySelector('[class*="brandName"] [data-tone]')?.textContent).toBe("本机构建");
    const card = section("版本信息");
    const rows = [...card.querySelectorAll("dl > div")].map((row) => [row.querySelector("dt")?.textContent, row.querySelector("dd")?.textContent]);
    expect(rows.slice(0, 2)).toEqual([
      ["版本", "1.0.0"],
      ["发布通道", "本机构建"],
    ]);
    await click(card.querySelector<HTMLButtonElement>('button[aria-label="复制"]') as HTMLButtonElement);
    expect(writeText.mock.calls.map((c) => c[0].split("\n").slice(0, 2))).toEqual([[`${APP_NAME_EN} 1.0.0`, "发布通道：本机构建"]]);
    // 版本号像正式版也不标成正式版：本机构建推不出它属于哪条线
    expect(document.querySelector('[class*="brandName"]')?.textContent).toBe(`${APP_NAME}${APP_NAME_EN}本机构建`);
  });

  it("第三方许可：打开弹窗时才读清单，按前端与 Rust 分组列出名称、版本与许可证", async () => {
    const fetchMock = vi.fn(async (_url: string) => ({ ok: true, status: 200, json: async () => MANIFEST }));
    vi.stubGlobal("fetch", fetchMock);
    await mount("about");
    expect(fetchMock).not.toHaveBeenCalled();
    await click(rowButton("第三方许可", "查看"));
    expect(fetchMock.mock.calls.map((c) => c[0])).toEqual(["/third-party-licenses.json"]);
    const [dialog] = openDialogs();
    expect(dialog.querySelector("h2")?.textContent).toBe("第三方许可");
    expect(dialog.textContent).toContain("共 3 个，构建时从依赖树生成");
    const groups = [...dialog.querySelectorAll("section[aria-label]")].map((g) => ({
      name: g.getAttribute("aria-label"),
      rows: [...g.querySelectorAll("li")].map((li) => [...li.children].map((c) => c.textContent)),
    }));
    expect(groups).toEqual([
      { name: "前端依赖与字体", rows: [["@fontsource-variable/outfit", "5.3.0", "OFL-1.1"], ["react", "19.1.0", "MIT"]] },
      { name: "Rust 依赖", rows: [["serde", "1.0.219", "MIT OR Apache-2.0"]] },
    ]);
  });

  it("第三方许可：含内置运行时条目时按三组渲染并列出对应版本与许可证", async () => {
    const manifestWithRuntime = {
      packages: [
        ...MANIFEST.packages,
        { ecosystem: "runtime", name: "QuickJS-NG", version: "0.18.0", license: "MIT" },
        { ecosystem: "runtime", name: "wasi-libc", version: "wasi-sdk-34.0", license: "Apache-2.0 WITH LLVM-exception AND MIT AND CC0-1.0" },
      ],
    };
    vi.stubGlobal("fetch", vi.fn(async () => ({ ok: true, status: 200, json: async () => manifestWithRuntime })));
    await mount("about");
    await click(rowButton("第三方许可", "查看"));
    const [dialog] = openDialogs();
    expect(dialog.textContent).toContain("共 5 个，构建时从依赖树生成");
    const groups = [...dialog.querySelectorAll("section[aria-label]")].map((g) => ({
      name: g.getAttribute("aria-label"),
      rows: [...g.querySelectorAll("li")].map((li) => [...li.children].map((c) => c.textContent)),
    }));
    expect(groups).toEqual([
      { name: "前端依赖与字体", rows: [["@fontsource-variable/outfit", "5.3.0", "OFL-1.1"], ["react", "19.1.0", "MIT"]] },
      { name: "Rust 依赖", rows: [["serde", "1.0.219", "MIT OR Apache-2.0"]] },
      {
        name: "插件运行时",
        rows: [
          ["QuickJS-NG", "0.18.0", "MIT"],
          ["wasi-libc", "wasi-sdk-34.0", "Apache-2.0 WITH LLVM-exception AND MIT AND CC0-1.0"],
        ],
      },
    ]);
  });

  it("第三方许可：名称过长时截断，悬停提示给出全名；很长的许可证表达式原样完整写出", async () => {
    const longName = "wasm-bindgen-backend-with-a-rather-long-crate-name";
    const longLicense = "(MIT OR Apache-2.0) AND Unicode-DFS-2016 AND Apache-2.0 WITH LLVM-exception";
    const fetchMock = vi.fn(async (_url: string) => ({
      ok: true,
      status: 200,
      json: async () => ({ packages: [{ ecosystem: "cargo", name: longName, version: "0.11.1+wasi-snapshot-preview1", license: longLicense }] }),
    }));
    vi.stubGlobal("fetch", fetchMock);
    await mount("about");
    await click(rowButton("第三方许可", "查看"));
    const [dialog] = openDialogs();
    const row = dialog.querySelector("li");
    if (row === null) throw new Error("许可列表是空的");
    const [nameCell, versionCell, licenseCell] = [...row.children] as HTMLElement[];
    expect(nameCell.textContent).toBe(longName);
    expect(nameCell.title).toBe(longName);
    expect(versionCell.textContent).toBe("0.11.1+wasi-snapshot-preview1");
    expect(licenseCell.textContent).toBe(longLicense);
  });

  it("无法读取第三方许可清单：弹窗里写明原因，重试再读一次", async () => {
    const fetchMock = vi
      .fn(async (_url: string) => ({ ok: true, status: 200, json: async () => MANIFEST }))
      .mockResolvedValueOnce({ ok: false, status: 404, json: async () => MANIFEST });
    vi.stubGlobal("fetch", fetchMock);
    await mount("about");
    await click(rowButton("第三方许可", "查看"));
    const [dialog] = openDialogs();
    const alert = dialog.querySelector('[role="alert"]');
    expect(alert?.querySelector('[class*="calloutTitle"]')?.textContent).toBe("无法读取第三方许可清单");
    expect(alert?.querySelector('[class*="errorText"]')?.textContent).toBe("/third-party-licenses.json 返回 404");
    await click(all<HTMLButtonElement>(OPEN_DIALOG + " button").find((b) => b.textContent === "重试") as HTMLButtonElement);
    expect(fetchMock).toHaveBeenCalledTimes(2);
    expect(openDialogs()[0]?.textContent).toContain("serde");
  });

  it("问题反馈：交给 opener 插件用系统浏览器打开仓库的 Issues 页", async () => {
    ipc.overrides.set("plugin:opener|open_url", () => null);
    await mount("about");
    await click(rowButton("问题反馈", "打开"));
    expect(callsOf(ipc, "plugin:opener|open_url")).toEqual([{ url: ISSUES_URL }]);
  });

  it("使用文档：用系统浏览器打开官网的文档首页", async () => {
    ipc.overrides.set("plugin:opener|open_url", () => null);
    await mount("about");
    await click(rowButton("使用文档", "打开"));
    expect(callsOf(ipc, "plugin:opener|open_url")).toEqual([{ url: "https://petalfall.org/docs/" }]);
  });
});
