// @vitest-environment jsdom
// @module-tag heavy-page
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { ACTION_ERROR, CONFIRM_COPY, DELETE_INSTANCE_COPY, GAME_DIR_SWITCH_COPY, REPAIR_EXIT_COPY, SLOW_LOADING_HINT, TOAST_COPY } from "../../copy/flows";
import { PACK_LINK_COPY } from "../../copy/pack-follow";
import { gameDirKey } from "../../domain/paths";
import { INSTANCE_RESCAN_MIN_MS } from "../../domain/limits";
import type { GameDirectoryDto } from "../../ipc/config";
import { IpcError } from "../../ipc/errors";
import type { RawLauncherSettingsPreview } from "../../ipc/foreign";
import type { InstanceDto, WorldDto } from "../../ipc/instances";
import { APP_NAME } from "../../lib/app-info";
import { pickFile } from "../../shell/platform";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider, useNav, useShell, type NavApi, type ShellApi } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../state/launcher";
import { prefetchGameDirectories } from "../../state/queries/catalog";
import { invalidate } from "../../state/resource";
import { DEFAULT_UI_SHAPE, UI_SHAPE_WRITE_DELAY_MS, UiShapeProvider, type UiShape } from "../../state/ui-shape";
import { keydown, render, setRect, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import { emulateFocusFixup } from "../../test/focus-fixup";
import type { IpcRecorder } from "../../test/fake-bridge";
import { CORE_EVENT } from "../../ipc/tasks";
import { REFLOW_PAUSED_ATTR } from "../../lib/reflow";
import { bootOverrides, callsOf, configDto, deferred, emit, instanceDto, resetRecorder, settle, unreadableJson } from "../../test/launcher";
import bannerStyles from "../../ui/Banner.module.css";
import { CLONE_COPY } from "../instance/clone-copy";
import { EXPORT_COPY, HERO_COPY } from "../instance/copy";
import { LAUNCHER_SETTINGS_COPY } from "../settings/launcher-settings-copy";
import { IMPORT_LAUNCHER_COPY } from "./import-launcher-copy";
import { LIBRARY_COPY } from "./copy";
import LibraryPage from "./index";
import styles from "./library.module.css";
import { resetLibraryView } from "./view-state";

// jsdom 没有 requestAnimationFrame，动画库在模块加载时取不到就把帧循环设成空操作，退场永远放不完。
// 在任何模块加载之前补一个走 setTimeout 的版本：调用时取的是当时的 setTimeout，假定时器推进即可驱动动画。
vi.hoisted(() => {
  globalThis.requestAnimationFrame = (callback: FrameRequestCallback) => setTimeout(() => callback(performance.now()), 16) as unknown as number;
  globalThis.cancelAnimationFrame = (handle: number) => clearTimeout(handle);
});
const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

vi.mock("../../shell/platform", async (orig) => {
  const actual = await orig<typeof import("../../shell/platform")>();
  return { ...actual, pickFile: vi.fn(actual.pickFile) };
});

let view: Rendered | undefined;
let nav: NavApi;
let shell: ShellApi;
let launcher: LauncherApi;

function Probe() {
  nav = useNav();
  shell = useShell();
  launcher = useLauncher();
  return null;
}

const HOUR = 3_600_000;
const NOW = Date.UTC(2026, 9, 31, 12);

function sample(): InstanceDto[] {
  return [
    instanceDto("樱花生存", { loaders: [{ kind: "fabric", version: "0.16.10" }], playtime_min: 120, last_played_at: NOW - 2 * HOUR, mod_count: 34 }),
    instanceDto("机械动力", { mc_version: "1.20.1", loaders: [{ kind: "forge", version: "47.3.0" }], playtime_min: 600, last_played_at: NOW - 48 * HOUR, mod_count: 0 }),
    instanceDto("原版", { created_at: NOW - 24 * HOUR }),
    instanceDto("坏掉的", { status: "broken", broken_reason: { kind: "missing_json" }, mc_version: null, created_at: NOW - 400 * 24 * HOUR }),
  ];
}

/** 补全修不好的实例的原因：列表里与补全拒绝时是同一句。 */
const UNREPAIRABLE = "缺少版本 JSON，且未记录原先安装的内容";
/** 补全修不好的损坏实例：版本 JSON 缺失，也没有安装记录。 */
const unrepairable = (id: string, overrides: Partial<InstanceDto> = {}) =>
  instanceDto(id, { status: "broken", broken_reason: { kind: "missing_json" }, unrepairable: { kind: "no_record", rename_to: null }, mc_version: null, ...overrides });
/** 版本 JSON 被别的程序占着、读不出来时的原因：带着这个实例自己那份文件的路径。 */
const unreadableReason = (id: string) =>
  `无法读取版本 JSON：文件 IO 失败: D:\\Games\\Launcher\\.minecraft\\versions\\${id}\\${id}.json：另一个程序正在使用此文件，进程无法访问。 (os error 32)`;
/** 无法读取版本 JSON的损坏实例：带着安装记录也修不好，文件可能完好。overrides 的 incomplete 为 null 时是没有未完成标记的。 */
const unreadable = (id: string, overrides: Partial<InstanceDto> = {}) =>
  instanceDto(id, {
    status: "broken",
    broken_reason: unreadableJson(`D:\\Games\\Launcher\\.minecraft\\versions\\${id}\\${id}.json`, "另一个程序正在使用此文件，进程无法访问。 (os error 32)"),
    unrepairable: { kind: "unreadable" },
    incomplete: { kind: "install", outcome: "pending", started_at: null, spec: { mc_version: "1.21.1", loader: "fabric", loader_version: "0.16.10", optifine: null }, error: null },
    mc_version: null,
    ...overrides,
  });
/** 目录里有一份叫 to.json 的版本文件时接在原因后面的改名提示。 */
const renameHint = (to: string) => `${UNREPAIRABLE}。目录中有名为 ${to}.json 的版本文件，将实例重命名为 ${to} 后即可识别`;
/** 缺版本 JSON、又没有安装记录，但改个名就能认出来的损坏实例。 */
const renamable = (id: string, to: string, overrides: Partial<InstanceDto> = {}) =>
  instanceDto(id, { status: "broken", broken_reason: { kind: "missing_json" }, unrepairable: { kind: "no_record", rename_to: to }, mc_version: null, ...overrides });
/** 此刻的错误通知：点了被拦住的按钮不该多出一条。 */
const errorToasts = () => launcher.state.toasts.filter((t) => t.tone === "error");

let instances: InstanceDto[];
/** 启动时读到的界面形状：默认没记过。 */
let shape: UiShape;

const page = () => (
  <AppearanceProvider initial={DEFAULT_APPEARANCE}>
    <UiShapeProvider initial={shape}>
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          <LibraryPage />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    </UiShapeProvider>
  </AppearanceProvider>
);

async function mount() {
  view = render(page());
  await flush();
}

const flush = () =>
  act(async () => {
    await settle();
  });

/** 等退场动画放完：被筛掉的卡片在退场期间仍留在 DOM 里。 */
const afterMotion = () =>
  act(async () => {
    await vi.advanceTimersByTimeAsync(1000);
  });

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

function byText<T extends HTMLElement>(selector: string, text: string, root: ParentNode = document): T {
  const el = [...root.querySelectorAll<T>(selector)].find((e) => e.textContent === text);
  if (el === undefined) throw new Error(`找不到文字为「${text}」的 ${selector}`);
  return el;
}

function byLabel<T extends HTMLElement>(label: string): T {
  const el = document.querySelector<T>(`[aria-label="${label}"]`);
  if (el === null) throw new Error(`找不到 aria-label 为「${label}」的元素`);
  return el;
}

/** 修复横幅收起时写着的两行：标题与摘要。 */
const headline = (banner: Element) => [banner.querySelector(`.${bannerStyles.title}`)?.textContent, banner.querySelector(`.${styles.repairSummary} > span`)?.textContent];
/** 修复横幅按钮位里的按钮；摘要旁的展开按钮不在其中。 */
const bannerActions = (banner: Element) => [...banner.querySelectorAll(`.${bannerStyles.actions} button`)].map((b) => b.textContent);
/** 摘要旁展开、收起明细的按钮。 */
const detailsToggle = (banner: Element) => banner.querySelector<HTMLButtonElement>("button[aria-expanded]");
/** 修复横幅明细的各行，名称与说明分开；收着时为空。 */
const detailRows = (banner: Element) => [...banner.querySelectorAll(`:not([inert]) > .${styles.repairDetails} > li`)].map((li) => [...li.children].map((cell) => cell.textContent));
function openDetails(banner: Element) {
  const toggle = detailsToggle(banner);
  if (toggle === null) throw new Error("横幅没有展开明细的按钮");
  expect(toggle.getAttribute("aria-expanded")).toBe("false");
  click(toggle);
}

/** 网格里各卡片的实例名，按显示顺序。 */
const cardNames = () => [...document.querySelectorAll<HTMLButtonElement>("article button[aria-label^='打开「']")].map((b) => b.textContent);
const createTile = () => [...document.querySelectorAll("section button")].find((b) => b.textContent === LIBRARY_COPY.createTileTitle + LIBRARY_COPY.createTileBody);
const toastTitles = () => launcher.state.toasts.map((t) => `${t.tone}:${t.title}`);
const menuItem = (text: string) => byText<HTMLElement>('[role="menuitem"]', text);

/** 菜单项悬停后关联的提示气泡写着什么：禁用原因不占标签，放在气泡里。 */
async function reasonOf(item: HTMLElement): Promise<string | null | undefined> {
  act(() => {
    item.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
  });
  await act(async () => {
    await vi.advanceTimersByTimeAsync(1000);
  });
  const tipId = item.getAttribute("aria-describedby");
  if (tipId === null) throw new Error(`「${item.textContent}」悬停后没有关联提示气泡`);
  return document.getElementById(tipId)?.textContent;
}
const dialogButton = (text: string) => byText<HTMLButtonElement>('[role="dialog"] button', text);

beforeEach(() => {
  vi.useFakeTimers({ now: NOW });
  resetRecorder(ipc);
  resetLibraryView();
  shape = DEFAULT_UI_SHAPE;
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
  instances = sample();
  bootOverrides(ipc, { instances, pins: ["樱花生存"] });
  ipc.overrides.set("list_instances", () => instances);
  ipc.overrides.set("preview_launcher_settings", () => ({ game_dir: "D:/Games/.minecraft", entries: [], broken: [] }));
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("set_sidebar_pins", (args) => args.pins);
  // 空实例库要等目录列表才定说法，假后端的命令又带模拟延迟：默认立即给回只有当前目录的列表
  ipc.overrides.set("list_game_directories", (): GameDirectoryDto[] => [{ name: "默认目录", path: "D:\\Games\\Launcher\\.minecraft", is_current: true, available: true, version_count: 0 }]);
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
});

describe("实例库：列表与页头", () => {
  it("窄窗口（compact 档）的页头不写固定数，只剩总数与累计时长", async () => {
    vi.stubGlobal("innerWidth", 960);
    await mount();
    expect(document.querySelector("header p")?.textContent).toBe("共 4 个实例 · 累计 12 小时");
  });

  it("每个实例一张卡，按最近活动排序，末尾是新建卡；页头写总数、固定数与累计时长", async () => {
    vi.stubGlobal("innerWidth", 1120);
    await mount();
    // 樱花生存 2 小时前玩过、原版昨天新建、机械动力 2 天前玩过、坏掉的 400 天前新建
    expect(cardNames()).toEqual(["樱花生存", "原版", "机械动力", "坏掉的"]);
    expect(createTile()).toBeDefined();
    expect(document.querySelector("header p")?.textContent).toBe("共 4 个实例 · 1 个固定在侧栏 · 累计 12 小时");
  });

  it("卡片显示加载器、版本与统计；损坏的卡片用原因替换统计行", async () => {
    await mount();
    const card = byText<HTMLButtonElement>("article button", "樱花生存").closest("article");
    if (card === null) throw new Error("找不到卡片");
    expect(card.textContent).toContain("Fabric0.16.10");
    expect(card.textContent).toContain("1.21.1");
    expect([...card.querySelectorAll("li")].map((li) => li.getAttribute("aria-label"))).toEqual(["上次游玩 2 小时前", "累计时长 2h", "Mod 数 34", "存档数 0"]);
    expect(card.textContent).toContain(LIBRARY_COPY.noDescription);
    const broken = byText<HTMLButtonElement>("article button", "坏掉的").closest("article");
    expect(broken?.textContent).toContain("缺少版本 JSON");
    expect(broken?.querySelector("ul")).toBeNull();
  });

  it("损坏原因是统计行位置上的一行：警示图标加省略的文字，悬停看全文", async () => {
    const reason = "版本 JSON 损坏：key must be a string at line 1 column 3";
    instances = instances.map((i) =>
      i.id === "坏掉的" ? { ...i, broken_reason: { kind: "parse", message: "key must be a string at line 1 column 3", cause: "key must be a string at line 1 column 3" } } : i,
    );
    await mount();
    const card = byText<HTMLButtonElement>("article button", "坏掉的").closest("article");
    if (card === null) throw new Error("找不到卡片");
    const line = card.querySelector<HTMLElement>(`.${styles.broken}`);
    if (line === null) throw new Error("损坏的卡片上没有原因那一行");
    expect(line.getAttribute("title")).toBe(reason);
    expect(line.querySelector(`.${styles.ellipsis}`)?.textContent).toBe(reason);
    expect(line.querySelectorAll("svg")).toHaveLength(1);
    // 不再是带内边距与描边的提示框
    expect(line.hasAttribute("data-tone")).toBe(false);
  });

  it("游玩记录读不出：卡片统计写无法读取，不写从未游玩与 0m；页头不写累计 0", async () => {
    instances = instances.map((i) => ({ ...i, playtime_min: null, last_played_at: null, play_error: { kind: "play_records", path: "playtime.json", error: "EOF" } }));
    await mount();
    const card = byText<HTMLButtonElement>("article button", "樱花生存").closest("article");
    if (card === null) throw new Error("找不到卡片");
    expect([...card.querySelectorAll("li")].map((li) => li.getAttribute("aria-label"))).toEqual(["上次游玩 无法读取", "累计时长 无法读取", "Mod 数 34", "存档数 0"]);
    expect(card.textContent).not.toContain("从未游玩");
    expect(card.textContent).not.toContain("0m");
    expect(document.querySelector("header p")?.textContent).toBe("共 4 个实例 · 无法读取累计时长");
  });

  it("整合包实例的介绍行写整合包名与版本，统计行带存档数；读不出存档数时不写", async () => {
    instances = [
      ...instances,
      instanceDto("我的冒险", {
        description: "自己写的介绍",
        world_count: 3,
        mod_count: 168,
        modpack: { platform: "curseforge", project_id: "285109", version_id: "4", name: "RLCraft", version: "2.9.3" },
      }),
      instanceDto("本地导入", { modpack: { platform: null, project_id: null, version_id: null, name: "空岛生存", version: null }, world_count: null }),
    ];
    await mount();
    const card = byText<HTMLButtonElement>("article button", "我的冒险").closest("article");
    if (card === null) throw new Error("找不到卡片");
    expect(card.querySelector("p")?.textContent).toBe("RLCraft 2.9.3");
    expect([...card.querySelectorAll("li")].map((li) => li.getAttribute("aria-label"))).toContain("存档数 3");
    const local = byText<HTMLButtonElement>("article button", "本地导入").closest("article");
    expect(local?.querySelector("p")?.textContent).toBe("空岛生存");
    expect([...(local?.querySelectorAll("li") ?? [])].map((li) => li.getAttribute("aria-label")).some((l) => l !== null && l.startsWith("存档数"))).toBe(false);
  });

  it("自托管签名整合包的卡片带「自托管」标签，没写介绍时介绍行不说自建；别的实例不带标签", async () => {
    instances = [...instances, instanceDto("基沃托斯", { signed_pack: true }), instanceDto("有介绍的订阅", { signed_pack: true, description: "服主写的介绍" })];
    await mount();
    const signedCard = byText<HTMLButtonElement>("article button", "基沃托斯").closest("article");
    if (signedCard === null) throw new Error("找不到卡片");
    expect([...signedCard.querySelectorAll("span")].some((s) => s.textContent === LIBRARY_COPY.signedPackTag)).toBe(true);
    expect(signedCard.querySelector("p")?.textContent).toBe(LIBRARY_COPY.signedNoDescription);
    const described = byText<HTMLButtonElement>("article button", "有介绍的订阅").closest("article");
    expect(described?.querySelector("p")?.textContent).toBe("服主写的介绍");
    const plain = byText<HTMLButtonElement>("article button", "樱花生存").closest("article");
    if (plain === null) throw new Error("找不到卡片");
    expect([...plain.querySelectorAll("span")].some((s) => s.textContent === LIBRARY_COPY.signedPackTag)).toBe(false);
    expect(plain.querySelector("p")?.textContent).toBe(LIBRARY_COPY.noDescription);
  });

  it("点卡片标题进实例概览，带上这张卡片里可见的方块", async () => {
    await mount();
    act(() => nav.go({ page: "library" }));
    const title = byLabel("打开「机械动力」");
    const block = title.closest("article")?.querySelector('[data-sk-art="iso"]');
    if (!view || !block) throw new Error("实例卡片没有方块");
    setRect(view.container, { left: 84, top: 56, width: 900, height: 600 });
    setRect(block, { left: 130, top: 246, width: 28, height: 32 });
    shell.bindPageScroll(view.container);
    click(title);
    expect(nav.route).toEqual({ page: "instance", id: "机械动力", tab: "overview" });
    expect(nav.arrival).toBe("card");
  });

  it("新建实例：页头主按钮与新建卡都打开新建流程", async () => {
    await mount();
    expect(byText("header button", LIBRARY_COPY.create).getAttribute("data-variant")).toBe("primary");
    click(byText("header button", LIBRARY_COPY.create));
    expect(shell.createInstance.open).toBe(true);
    act(() => shell.closeCreateInstance());
    const tile = createTile();
    if (tile === undefined) throw new Error("找不到新建卡");
    click(tile);
    expect(shell.createInstance).toEqual({ open: true, preset: null });
  });

  it("页头导入整合包直接选择本地文件，取消留在原页，选定后进入预览", async () => {
    await mount();
    act(() => nav.go({ page: "library" }));
    const path = "D:/packs/test.zip";
    vi.mocked(pickFile).mockResolvedValueOnce(null).mockResolvedValueOnce(path);
    click(byText("header button", LIBRARY_COPY.importModpack));
    await flush();
    expect(nav.route).toEqual({ page: "library" });
    click(byText("header button", LIBRARY_COPY.importModpack));
    await flush();
    expect(pickFile).toHaveBeenCalledWith(expect.objectContaining({ filter: expect.objectContaining({ extensions: ["mrpack", "zip"] }) }));
    expect(nav.route).toEqual({ page: "discover", kind: "modpack", importFile: path });
  });
});

describe("实例库：修复横幅按记下的形状占位", () => {
  /** 页面上的横幅外框，退场中的（包在带 inert 的层里）也算。 */
  const banners = () => [...document.querySelectorAll<HTMLElement>(`.${bannerStyles.banner}`)];
  const liveBanners = () => banners().filter((el) => el.closest("[inert]") === null);
  const repairButtons = () => [...document.querySelectorAll("button")].filter((b) => b.textContent === LIBRARY_COPY.repairOne);
  /** 横幅里各处加载层的骨架层（整层 aria-hidden、里面是骨架条）。 */
  const skeletonLayers = (banner: HTMLElement) => [...banner.querySelectorAll('[aria-busy="true"] > [aria-hidden="true"]')];
  const advance = (ms: number) =>
    act(async () => {
      await vi.advanceTimersByTimeAsync(ms);
    });

  it("记下有横幅、列表还在读：首帧就有同一外框的横幅，文字与按钮的位置是骨架，隐身期里看不见", async () => {
    shape = { recentCards: 0, repairBanner: true };
    ipc.overrides.set("list_instances", () => deferred<InstanceDto[]>().promise);
    await mount();
    const [held] = liveBanners();
    expect(liveBanners()).toHaveLength(1);
    expect(held.getAttribute("data-tone")).toBe("warn");
    expect(held.textContent).toBe("");
    expect(repairButtons()).toEqual([]);
    // 标题、说明、按钮三处骨架，等待期都只占位
    expect(held.querySelectorAll("[data-pending]")).toHaveLength(3);
    // 过了隐身期与网格的骨架同时显出来
    await advance(300);
    expect(held.querySelectorAll("[data-pending]")).toHaveLength(0);
    expect(skeletonLayers(held)).toHaveLength(3);
  });

  it("列表到了、有损坏实例：在同一个外框里换上标题、说明与按钮；记下的没变，不写", async () => {
    shape = { recentCards: 0, repairBanner: true };
    const list = deferred<InstanceDto[]>();
    ipc.overrides.set("list_instances", () => list.promise);
    await mount();
    const [held] = liveBanners();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(100);
      list.resolve(instances);
      await settle();
    });
    expect(liveBanners()).toEqual([held]);
    expect(held.textContent).toBe("1 个实例需要修复「坏掉的」缺少游戏文件立即修复");
    expect(repairButtons()).toHaveLength(1);
    await advance(5 * UI_SHAPE_WRITE_DELAY_MS);
    expect(callsOf(ipc, "set_ui_shape")).toEqual([]);
  });

  it("列表到了、损坏实例全都补全修不好且不止一个：同一个外框里换上标题与摘要，按钮位撤下，记下的没变，不写", async () => {
    shape = { recentCards: 0, repairBanner: true };
    instances = [...instances.map((i) => (i.id === "坏掉的" ? unrepairable("坏掉的") : i)), unrepairable("旧电脑拷来的")];
    const list = deferred<InstanceDto[]>();
    ipc.overrides.set("list_instances", () => list.promise);
    await mount();
    const [held] = liveBanners();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(100);
      list.resolve(instances);
      await settle();
    });
    expect(liveBanners()).toEqual([held]);
    expect(headline(held)).toEqual(["2 个实例无法通过补全修复", "2 个版本 JSON 缺失或损坏"]);
    expect(held.querySelector(`.${bannerStyles.actions}`)).toBeNull();
    await advance(5 * UI_SHAPE_WRITE_DELAY_MS);
    expect(callsOf(ipc, "set_ui_shape")).toEqual([]);
  });

  it("列表到了、唯一的损坏实例无法通过补全修复：按钮位不撤，换上它的「删除实例」", async () => {
    shape = { recentCards: 0, repairBanner: true };
    instances = instances.map((i) => (i.id === "坏掉的" ? unrepairable("坏掉的") : i));
    const list = deferred<InstanceDto[]>();
    ipc.overrides.set("list_instances", () => list.promise);
    await mount();
    const [held] = liveBanners();
    const slot = held.querySelector(`.${bannerStyles.actions}`);
    expect(slot).not.toBeNull();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(100);
      list.resolve(instances);
      await settle();
    });
    expect(liveBanners()).toEqual([held]);
    expect(headline(held)).toEqual(["1 个实例无法通过补全修复", "「坏掉的」版本 JSON 缺失或损坏"]);
    expect(bannerActions(held)).toEqual(["删除实例"]);
    expect(held.querySelector(`.${bannerStyles.actions}`)).toBe(slot);
    expect(repairButtons()).toEqual([]);
  });

  it("列表到了、没有损坏实例：占位的横幅淡出让出位置，记下这次没有横幅", async () => {
    shape = { recentCards: 0, repairBanner: true };
    instances = instances.filter((i) => i.status !== "broken");
    const list = deferred<InstanceDto[]>();
    ipc.overrides.set("list_instances", () => list.promise);
    await mount();
    const [held] = liveBanners();
    await act(async () => {
      list.resolve(instances);
      await settle();
    });
    expect(liveBanners()).toEqual([]);
    expect(held.closest("[inert]")).not.toBeNull();
    await advance(UI_SHAPE_WRITE_DELAY_MS);
    expect(held.isConnected).toBe(false);
    expect(callsOf(ipc, "set_ui_shape")).toEqual([{ patch: { repair_banner: false } }]);
  });

  it("没记过横幅：列表还在读时不占位，读完有损坏实例时横幅随内容出现，记下这次有横幅", async () => {
    const list = deferred<InstanceDto[]>();
    ipc.overrides.set("list_instances", () => list.promise);
    await mount();
    expect(banners()).toEqual([]);
    await act(async () => {
      list.resolve(instances);
      await settle();
    });
    expect(repairButtons()).toHaveLength(1);
    await advance(UI_SHAPE_WRITE_DELAY_MS - 1);
    expect(callsOf(ipc, "set_ui_shape")).toEqual([]);
    await advance(1);
    expect(callsOf(ipc, "set_ui_shape")).toEqual([{ patch: { repair_banner: true } }]);
  });

  it("实例列表读取失败：占位的横幅撤下，不把失败记成没有横幅", async () => {
    shape = { recentCards: 0, repairBanner: true };
    ipc.overrides.set("list_instances", () => {
      throw new IpcError("io_failed", "versions 目录读不出来");
    });
    await mount();
    expect(launcher.state.status.instances.kind).toBe("error");
    expect(liveBanners()).toEqual([]);
    await advance(5 * UI_SHAPE_WRITE_DELAY_MS);
    expect(callsOf(ipc, "set_ui_shape")).toEqual([]);
  });
});

describe("实例库：筛选、搜索与空状态", () => {
  it("加载器筛选带数量；只剩一类时新建卡隐藏；清除筛选复原", async () => {
    await mount();
    click(byLabel("Forge，1 个"));
    await afterMotion();
    expect(cardNames()).toEqual(["机械动力"]);
    expect(createTile()).toBeUndefined();
    click(byLabel("Quilt，0 个"));
    await afterMotion();
    expect(cardNames()).toEqual([]);
    expect(document.body.textContent).toContain(LIBRARY_COPY.noMatchTitle);
    expect(document.body.textContent).toContain("暂无 Quilt 实例。");
    click(byText("button", LIBRARY_COPY.clearFilter));
    expect(cardNames()).toHaveLength(4);
  });

  it("搜索按名称子串过滤，没有结果时说明关键词；离开再回来保留筛选", async () => {
    await mount();
    const input = byLabel<HTMLInputElement>(LIBRARY_COPY.searchPlaceholder);
    setInput(input, "机械");
    await afterMotion();
    expect(cardNames()).toEqual(["机械动力"]);
    setInput(input, "不存在");
    expect(document.body.textContent).toContain("未找到与「不存在」相关的实例。");
    setInput(input, "生存");
    view?.unmount();
    await mount();
    expect(byLabel<HTMLInputElement>(LIBRARY_COPY.searchPlaceholder).value).toBe("生存");
    expect(cardNames()).toEqual(["樱花生存"]);
    expect(createTile()).toBeUndefined();
  });

  it("搜索也匹配整合包的名字", async () => {
    instances = [...instances, instanceDto("周末", { modpack: { platform: "modrinth", project_id: "x", version_id: "y", name: "Better MC", version: "v20" } })];
    await mount();
    setInput(byLabel<HTMLInputElement>(LIBRARY_COPY.searchPlaceholder), "better");
    await afterMotion();
    expect(cardNames()).toEqual(["周末"]);
  });

  it("Ctrl+F 聚焦搜索框", async () => {
    await mount();
    keydown(window, "f", { ctrlKey: true });
    expect(document.activeElement).toBe(byLabel(LIBRARY_COPY.searchPlaceholder));
  });

  it("没有实例：空状态的按钮去发现页导入整合包", async () => {
    instances = [];
    await mount();
    expect(document.querySelector("header p")?.textContent).toBe(LIBRARY_COPY.subtitleEmpty);
    click(byText("button", LIBRARY_COPY.emptyAction));
    expect(nav.route).toEqual({ page: "discover", kind: "modpack" });
  });

  /** 骨架网格在 Loadable 的骨架层里，那一层整层 aria-hidden。 */
  const skeletonGrid = () => document.querySelector(`[aria-hidden="true"] > .${styles.grid}`);
  const skeletons = () => skeletonGrid()?.children.length ?? 0;
  /** 骨架在等待期：照常占着位置，但不可见。 */
  const skeletonHidden = () => skeletonGrid()?.closest("[data-pending]") !== null;
  const repairBanner = () => [...document.querySelectorAll("button")].some((b) => b.textContent === LIBRARY_COPY.repairOne);
  /** 网格那一层加载门的播报区：Loadable 的 busyLabel 挂在它根元素前面，根元素里是骨架网格或真实网格。 */
  const loadingStatus = () => {
    const el = [...document.querySelectorAll<HTMLElement>('[role="status"]')].find((s) => s.nextElementSibling?.querySelector(`.${styles.grid}`) != null);
    if (el === undefined) throw new Error("没有加载说明的状态区");
    return el;
  };
  const SUBTITLE = "共 4 个实例 · 累计 12 小时";
  /** 页头副标题那一格里叠着的两层：骨架条那一层没有文字，文字那一层写着副标题。 */
  const subtitleLayers = () => {
    const cell = document.querySelector<HTMLElement>("header p > span");
    if (cell === null) throw new Error("页头副标题行里没有叠放两层的那一格");
    const layers = [...cell.children].filter((el): el is HTMLElement => el instanceof HTMLElement);
    return { bar: layers.find((el) => el.textContent === ""), text: layers.find((el) => el.textContent === SUBTITLE) };
  };
  /** 网格那一层加载门的骨架层与内容层：骨架层包着骨架网格，内容层是它在同一个根里的兄弟。 */
  const gridLayers = () => {
    const skeleton = skeletonGrid()?.parentElement;
    if (skeleton === null || skeleton === undefined) throw new Error("网格的骨架层不在");
    const content = [...(skeleton.parentElement?.children ?? [])].find((el): el is HTMLElement => el instanceof HTMLElement && el !== skeleton);
    if (content === undefined) throw new Error("网格的内容层不在");
    return { skeleton, content };
  };
  const frame = () =>
    act(async () => {
      await vi.advanceTimersByTimeAsync(16);
    });

  it("加载说明在骨架层之外：状态区常驻，骨架显出来时写上「正在读取实例列表」，读到后清空", async () => {
    const list = deferred<InstanceDto[]>();
    ipc.overrides.set("list_instances", () => list.promise);
    await mount();
    expect(loadingStatus().textContent).toBe("");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(loadingStatus().textContent).toBe(LIBRARY_COPY.loadingLabel);
    expect(loadingStatus().closest('[aria-hidden="true"]')).toBeNull();
    await act(async () => {
      list.resolve(instances);
      await settle();
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(cardNames()).toHaveLength(4);
    expect(loadingStatus().textContent).toBe("");
  });

  it("页头副标题：骨架条显出来过时，读到后文字在同一格里淡入，骨架条叠在下面淡出", async () => {
    const list = deferred<InstanceDto[]>();
    ipc.overrides.set("list_instances", () => list.promise);
    await mount();
    const subtitle = document.querySelector<HTMLElement>("header p");
    if (subtitle === null) throw new Error("页头没有副标题行");
    // 等待期这一行空着（页头常驻行高）
    expect(subtitle.textContent).toBe("");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    const { bar } = subtitleLayers();
    if (bar === undefined) throw new Error("骨架显出来时副标题行里没有骨架条");
    // 骨架条从透明淡入，不是一帧出现
    expect(bar.style.opacity).toBe("0");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(100);
      list.resolve(instances);
      await settle();
    });
    // 骨架停满之后换成文字的那一刻：文字从透明起，骨架条还不透明地留在同一格里，之后才淡出
    await act(async () => {
      await vi.advanceTimersByTimeAsync(200);
    });
    const { text } = subtitleLayers();
    if (text === undefined) throw new Error("副标题没有换成文字");
    expect(text.style.opacity).toBe("0");
    expect(bar.isConnected).toBe(true);
    expect(bar.style.opacity).toBe("1");
    // 骨架条的淡出与网格一样等内容画出第一帧才开始：放行的更新排在 act 里，到这一段结束才提交，淡出要下一段才播得完
    await afterMotion();
    await afterMotion();
    expect(bar.isConnected).toBe(false);
    expect(text.style.opacity).toBe("1");
  });

  it("页头副标题与网格同一套交叉淡化：内容到达后都等第一帧画出来才起步，之后每一帧都与网格的两层同步", async () => {
    const list = deferred<InstanceDto[]>();
    ipc.overrides.set("list_instances", () => list.promise);
    await mount();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(100);
      list.resolve(instances);
      await settle();
    });
    // 骨架停满 300 ms 的那一刻换成内容
    await act(async () => {
      await vi.advanceTimersByTimeAsync(200);
    });
    const grid = gridLayers();
    const { bar, text } = subtitleLayers();
    if (bar === undefined || text === undefined) throw new Error("换成内容的那一刻副标题行里没有叠着骨架条与文字");
    const sample = () => ({ text: text.style.opacity, bar: bar.isConnected ? bar.style.opacity : null, content: grid.content.style.opacity, skeleton: grid.skeleton.isConnected ? grid.skeleton.style.opacity : null });
    expect(sample()).toEqual({ text: "0", bar: "1", content: "0", skeleton: "1" });
    // 第一帧画的仍是交叉淡化的起点：提交再短，副标题也不先于这一帧起步
    await frame();
    expect(sample()).toEqual({ text: "0", bar: "1", content: "0", skeleton: "1" });
    const texts: number[] = [];
    for (let i = 0; i < 30; i++) {
      await frame();
      const now = sample();
      expect({ text: now.text, bar: now.bar }).toEqual({ text: now.content, bar: now.skeleton });
      texts.push(Number(now.text));
    }
    // 真走了一段淡入（中间有半透明的帧），走完时文字不透明、两处的骨架都已撤下
    expect(texts.some((o) => o > 0 && o < 1)).toBe(true);
    expect(sample()).toEqual({ text: "1", bar: null, content: "1", skeleton: null });
  });

  it("列表 300 ms 内读到：骨架只占位不显出，数据一到直接换成卡片", async () => {
    const list = deferred<InstanceDto[]>();
    ipc.overrides.set("list_instances", () => list.promise);
    await mount();
    // 等待期也照真实网格占着两行骨架（jsdom 里没有宽度，按 compact 档），只是看不见：数据到达时页面不从 0 高撑开
    expect(skeletons()).toBe(6);
    expect(skeletonHidden()).toBe(true);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(200);
      list.resolve(instances);
      await settle();
    });
    expect(cardNames()).toHaveLength(4);
    expect(repairBanner()).toBe(true);
    await afterMotion();
    expect(skeletonGrid()).toBeNull();
  });

  it("读得慢才显出骨架，出现后至少停留 300 ms；修复横幅与卡片同一帧出现，不先插进来把骨架推下去", async () => {
    const list = deferred<InstanceDto[]>();
    ipc.overrides.set("list_instances", () => list.promise);
    await mount();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(299);
    });
    expect(skeletonHidden()).toBe(true);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    expect(skeletons()).toBe(6);
    expect(skeletonHidden()).toBe(false);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(100);
      list.resolve(instances);
      await settle();
    });
    // 数据已经到了，骨架还要再停一会：这期间横幅也不出现
    expect(skeletons()).toBe(6);
    expect(cardNames()).toEqual([]);
    expect(repairBanner()).toBe(false);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(200);
    });
    expect(cardNames()).toHaveLength(4);
    expect(repairBanner()).toBe(true);
    // 骨架的淡出等内容画出第一帧才开始：放行的更新排在 act 里，到这一段结束才提交，淡出要下一段才播得完
    await afterMotion();
    await afterMotion();
    expect(skeletonGrid()).toBeNull();
  });

  it("骨架卡按真实卡片的三行排：名称、介绍、统计各放在真实那一行的类里，换成卡片时卡高不变", async () => {
    ipc.overrides.set("list_instances", () => deferred<InstanceDto[]>().promise);
    await mount();
    const body = skeletonGrid()?.querySelector(`.${styles.body}`);
    if (body === null || body === undefined) throw new Error("骨架卡没有卡身");
    expect([...body.children].slice(1).map((row) => row.className)).toEqual([styles.name, styles.meta, styles.stats]);
    for (const row of [...body.children].slice(1)) expect(row.children).toHaveLength(1);
  });

  it("实例列表读到之前，筛选各项已经占着计数槽；读完只往槽里填数字", async () => {
    const list = deferred<InstanceDto[]>();
    ipc.overrides.set("list_instances", () => list.promise);
    await mount();
    const radios = () => [...document.querySelectorAll<HTMLButtonElement>(`[role="radiogroup"][aria-label="${LIBRARY_COPY.filterLabel}"] [role="radio"]`)];
    expect(radios()).toHaveLength(6);
    for (const radio of radios()) {
      const slots = radio.querySelectorAll('span[aria-hidden="true"]');
      expect(slots).toHaveLength(1);
      expect(slots[0].textContent).toBe("");
      expect(radio.getAttribute("aria-label")).toBeNull();
    }
    await act(async () => {
      list.resolve(instances);
      await settle();
    });
    expect(radios().map((radio) => radio.getAttribute("aria-label"))).toEqual(["全部，4 个", "原版，1 个", "Fabric，1 个", "Forge，1 个", "NeoForge，0 个", "Quilt，0 个"]);
  });

  it("卡面的加载器标签：版本 JSON 缺失的写「未识别」、圆点不用原版的识别色，读得出的照写", async () => {
    await mount();
    const tagOf = (name: string) => {
      const dot = byLabel(LIBRARY_COPY.openCard(name)).closest("article")?.querySelector<HTMLElement>("[data-loader]");
      return [dot?.dataset.loader, dot?.parentElement?.textContent];
    };
    expect(tagOf("坏掉的")).toEqual(["unrecognized", "未识别"]);
    expect(tagOf("原版")).toEqual(["vanilla", "原版"]);
    expect(tagOf("机械动力")).toEqual(["forge", "Forge47.3.0"]);
  });

  it("筛到没有结果时网格不卸载：卡片照常退场，无结果说明淡入；清除筛选时说明退场、卡片回来", async () => {
    await mount();
    const grid = document.querySelector(`section[aria-label="${LIBRARY_COPY.gridLabel}"]`);
    if (grid === null) throw new Error("找不到实例网格");
    click(byLabel("Quilt，0 个"));
    expect(grid.isConnected).toBe(true);
    const title = byText<HTMLElement>("h2", LIBRARY_COPY.noMatchTitle);
    await afterMotion();
    expect(grid.isConnected).toBe(true);
    expect(cardNames()).toEqual([]);
    click(byText("button", LIBRARY_COPY.clearFilter));
    expect(cardNames()).toHaveLength(4);
    // 回来的卡片各自从透明入场
    expect(byLabel("打开「樱花生存」").closest("article")?.parentElement?.style.opacity).toBe("0");
    // 说明还在原处淡出，已经不可交互
    expect(title.closest("[inert]")).not.toBeNull();
    await afterMotion();
    expect(title.isConnected).toBe(false);
  });

  /** 45 个实例：44 个原版按创建时间排，再加一个最早建的 Fabric。 */
  const manyInstances = async () => {
    instances = [...Array.from({ length: 44 }, (_, i) => instanceDto(`v${i}`, { created_at: NOW - i * HOUR })), instanceDto("织物", { loaders: [{ kind: "fabric", version: "0.16.10" }] })];
    bootOverrides(ipc, { instances, pins: [] });
    ipc.overrides.set("list_instances", () => instances);
    await mount();
    const grid = document.querySelector<HTMLElement>(`section[aria-label="${LIBRARY_COPY.gridLabel}"]`);
    if (grid === null) throw new Error("找不到实例网格");
    return grid;
  };

  it("一次走掉或新来的格子超过让位上限：走掉的直接撤下、新来的直接放上，整片网格淡入一次，这一次提交里让位暂停", async () => {
    const grid = await manyInstances();
    expect(grid.style.opacity).toBe("");
    click(byLabel("Fabric，1 个"));
    expect(grid.style.opacity).toBe("0");
    // 暂停开关只开这一次提交：让位收下这批变化之后就关掉，下一次变化照常滑
    expect(grid.hasAttribute(REFLOW_PAUSED_ATTR)).toBe(true);
    await afterMotion();
    expect(grid.hasAttribute(REFLOW_PAUSED_ATTR)).toBe(false);
    expect(grid.style.opacity).toBe("1");
    expect(cardNames()).toEqual(["织物"]);
    click(byLabel("全部，45 个"));
    expect(cardNames()).toHaveLength(45);
    // 新放上的格子不逐个从透明入场：整片网格的淡入代替了它们
    expect(byLabel("打开「v0」").closest("article")?.parentElement?.style.opacity).toBe("1");
    expect(grid.style.opacity).toBe("0");
    expect(grid.hasAttribute(REFLOW_PAUSED_ATTR)).toBe(true);
  });

  it("实例再多，一次只走掉几张：逐个退场，其余的交给让位滑过去，不整片淡入", async () => {
    const grid = await manyInstances();
    // 搜「v」：织物与新建卡走掉，其余 44 张原样排着
    setInput(byLabel<HTMLInputElement>(LIBRARY_COPY.searchPlaceholder), "v");
    expect(grid.style.opacity).toBe("");
    expect(grid.hasAttribute(REFLOW_PAUSED_ATTR)).toBe(false);
    await afterMotion();
    expect(cardNames()).toHaveLength(44);
  });

  it("实例目录恰好叫 create：卡片与新建卡各占一格", async () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    instances = [...instances, instanceDto("create")];
    await mount();
    expect(cardNames()).toContain("create");
    expect(createTile()).toBeDefined();
    expect(error.mock.calls.map((args) => String(args[0])).filter((message) => message.includes("same key"))).toEqual([]);
    error.mockRestore();
  });

  it("建好第一个实例：空状态淡出、网格在原处淡入，不硬切", async () => {
    instances = [];
    ipc.overrides.set("install_version", () => new Promise(() => undefined));
    await mount();
    const empty = byText<HTMLElement>("h2", LIBRARY_COPY.emptyTitle);
    await act(async () => {
      await launcher.actions.createInstance({ name: "周末生存", mcVersion: "1.21.1", loader: "vanilla", loaderVersion: null, cover: "cherry_planks" });
      await settle();
    });
    expect(cardNames()).toEqual(["周末生存"]);
    expect(empty.closest("[inert]")).not.toBeNull();
    await afterMotion();
    expect(empty.isConnected).toBe(false);
  });

  it("列表超过 10 秒还没读到：骨架下方追加「比平时慢一些」", async () => {
    ipc.overrides.set("list_instances", () => deferred<InstanceDto[]>().promise);
    await mount();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(9_999);
    });
    expect(document.body.textContent).not.toContain(SLOW_LOADING_HINT);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    expect(document.body.textContent).toContain(SLOW_LOADING_HINT);
  });

  it("列表读取失败：显示原因，重试重新读取", async () => {
    let fail = true;
    ipc.overrides.set("list_instances", () => {
      if (fail) throw new Error("扫描 versions 目录失败");
      return instances;
    });
    await mount();
    expect(document.body.textContent).toContain(LIBRARY_COPY.loadErrorTitle);
    expect(document.body.textContent).toContain("扫描 versions 目录失败");
    const before = callsOf(ipc, "list_instances").length;
    fail = false;
    click(byText("button", LIBRARY_COPY.retry));
    await flush();
    expect(callsOf(ipc, "list_instances").length).toBe(before + 1);
    expect(cardNames()).toHaveLength(4);
  });
});

describe("实例库：游戏目录的数据格式不合", () => {
  const GAME_DIR = "D:\\Games\\.minecraft";
  const tooNew = (written_by: string | null, written_by_channel: "dev" | "beta" | "stable" | null) =>
    new IpcError("game_dir_data_too_new", `游戏目录 ${GAME_DIR} 的数据格式 3 比这一版认得的 2 新`, { path: GAME_DIR, found: 3, supported: 2, written_by, written_by_channel });
  const unreadable = (reason: string) => new IpcError("data_format_unreadable", `游戏目录 ${GAME_DIR} 的数据格式记号读不懂`, { path: GAME_DIR, reason });
  const listFailsWith = (error: Error) =>
    ipc.overrides.set("list_instances", () => {
      throw error;
    });

  /** 在场的元素：交叉淡化时退场的那一份带 inert 还留在文档里。 */
  const live = (selector: string) => [...document.querySelectorAll<HTMLElement>(selector)].filter((el) => el.closest("[inert]") === null);
  const errorTitles = () => live("h2").map((el) => el.textContent);
  const errorActions = () =>
    live("button")
      .map((b) => b.textContent)
      .filter((label) => label === LIBRARY_COPY.changeGameDir || label === LIBRARY_COPY.retry || label === LIBRARY_COPY.openGameDir);
  const bodyShows = (text: string) => live("p").some((p) => p.textContent === text);

  it("被预览版用过：标题说打不开，正文点名那一版和该装的版本，出路依次是换目录、重试、打开游戏目录", async () => {
    listFailsWith(tooNew("1.1.0-dev.57", "dev"));
    await mount();
    expect(errorTitles()).toEqual(["无法打开此游戏目录"]);
    expect(bodyShows("游戏目录 D:\\Games\\.minecraft 已被预览版 1.1.0-dev.57 使用过，此版本无法读取该目录中的实例。请安装预览版 1.1.0-dev.57 或更高版本，或更换游戏目录。")).toBe(true);
    expect(errorActions()).toEqual(["更换游戏目录", "重试", "打开游戏目录"]);
    expect(cardNames()).toEqual([]);
  });

  it("目录被拒时一屏只有一个主按钮：更换游戏目录是主按钮，页头的新建实例降为次按钮；换成别的读取失败时新建实例回到主按钮", async () => {
    listFailsWith(tooNew("1.1.0-dev.57", "dev"));
    await mount();
    expect(byText("button", LIBRARY_COPY.changeGameDir).getAttribute("data-variant")).toBe("primary");
    expect(byText("header button", LIBRARY_COPY.create).getAttribute("data-variant")).toBe("secondary");
    listFailsWith(new Error("扫描 versions 目录失败"));
    click(byText("button", LIBRARY_COPY.retry));
    await flush();
    await afterMotion();
    expect(errorTitles()).toEqual([LIBRARY_COPY.loadErrorTitle]);
    expect(byText("header button", LIBRARY_COPY.create).getAttribute("data-variant")).toBe("primary");
  });

  it("先读到了列表、窗口回到前台的重扫被拒：实例卡片换成打不开的说明，出路依次是换目录、重试、打开游戏目录", async () => {
    await mount();
    expect(cardNames()).toHaveLength(4);
    listFailsWith(tooNew("1.1.0-dev.57", "dev"));
    vi.setSystemTime(Date.now() + INSTANCE_RESCAN_MIN_MS);
    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    await flush();
    await afterMotion();
    expect(errorTitles()).toEqual(["无法打开此游戏目录"]);
    expect(bodyShows("游戏目录 D:\\Games\\.minecraft 已被预览版 1.1.0-dev.57 使用过，此版本无法读取该目录中的实例。请安装预览版 1.1.0-dev.57 或更高版本，或更换游戏目录。")).toBe(true);
    expect(errorActions()).toEqual(["更换游戏目录", "重试", "打开游戏目录"]);
    expect(cardNames()).toEqual([]);
  });

  it("被测试版用过：通道名取测试版", async () => {
    listFailsWith(tooNew("1.2.0-beta.3", "beta"));
    await mount();
    expect(bodyShows("游戏目录 D:\\Games\\.minecraft 已被测试版 1.2.0-beta.3 使用过，此版本无法读取该目录中的实例。请安装测试版 1.2.0-beta.3 或更高版本，或更换游戏目录。")).toBe(true);
  });

  it("不知道是哪一版用过：正文说更高版本的产品名、装上更高版本", async () => {
    listFailsWith(tooNew(null, null));
    await mount();
    expect(errorTitles()).toEqual(["无法打开此游戏目录"]);
    expect(bodyShows(`游戏目录 D:\\Games\\.minecraft 已被更高版本的${APP_NAME}使用过，此版本无法读取该目录中的实例。请安装更高版本，或更换游戏目录。`)).toBe(true);
    expect(errorActions()).toEqual(["更换游戏目录", "重试", "打开游戏目录"]);
  });

  it("格式记录读不懂：同一个标题，正文带出目录与原因原文", async () => {
    listFailsWith(unreadable("expected value at line 1 column 1"));
    await mount();
    expect(errorTitles()).toEqual(["无法打开此游戏目录"]);
    expect(bodyShows("游戏目录 D:\\Games\\.minecraft 中的格式记录无法解析（expected value at line 1 column 1）。为避免损坏目录中的实例，本次未打开该目录。")).toBe(true);
    expect(errorActions()).toEqual(["更换游戏目录", "重试", "打开游戏目录"]);
  });

  it.each([
    ["数据格式太新", () => tooNew("1.1.0-dev.57", "dev")],
    ["格式记录读不懂", () => unreadable("missing field `format`")],
  ])("%s时点「更换游戏目录」：去设置的游戏分区，不重读实例列表", async (_, error) => {
    listFailsWith(error());
    await mount();
    expect(nav.route).toEqual({ page: "home" });
    const reads = callsOf(ipc, "list_instances").length;
    click(byText("button", LIBRARY_COPY.changeGameDir));
    expect(nav.route).toEqual({ page: "settings", section: "storage" });
    await flush();
    expect(callsOf(ipc, "list_instances")).toHaveLength(reads);
  });

  it("别的错误码照旧：标题是无法读取实例列表，正文是后端原文，没有换目录的按钮", async () => {
    listFailsWith(new IpcError("invalid_game_directory", `游戏目录 ${GAME_DIR} 不可用：访问被拒绝`, { path: GAME_DIR, problem: "unavailable" }));
    await mount();
    expect(errorTitles()).toEqual([LIBRARY_COPY.loadErrorTitle]);
    expect(bodyShows("游戏目录 D:\\Games\\.minecraft 不可用：访问被拒绝")).toBe(true);
    expect(errorActions()).toEqual(["重试", "打开游戏目录"]);
  });

  it("重试后换成别的失败：打不开的说法交叉换回无法读取实例列表，换目录的按钮随之撤下；再重试成功出卡片", async () => {
    listFailsWith(tooNew("1.1.0-dev.57", "dev"));
    await mount();
    expect(errorTitles()).toEqual(["无法打开此游戏目录"]);
    listFailsWith(new Error("扫描 versions 目录失败"));
    click(byText("button", LIBRARY_COPY.retry));
    await flush();
    // 两种失败各占一个键：换过去的那一刻旧场景还在、带 inert 原地淡出，不是同一个场景就地换字
    const titles = () => [...document.querySelectorAll("h2")].map((h) => `${h.closest("[inert]") === null ? "live" : "leaving"}:${h.textContent}`);
    expect(titles()).toEqual(["leaving:无法打开此游戏目录", `live:${LIBRARY_COPY.loadErrorTitle}`]);
    await afterMotion();
    expect(errorTitles()).toEqual([LIBRARY_COPY.loadErrorTitle]);
    expect(bodyShows("扫描 versions 目录失败")).toBe(true);
    expect(errorActions()).toEqual(["重试", "打开游戏目录"]);
    ipc.overrides.set("list_instances", () => instances);
    click(byText("button", LIBRARY_COPY.retry));
    await flush();
    await afterMotion();
    expect(errorTitles()).toEqual([]);
    expect(cardNames()).toHaveLength(4);
  });
});

describe("实例库：游戏目录", () => {
  const HOME = "D:\\Games\\Launcher\\.minecraft";
  const PCL = "E:\\Plain Craft Launcher 2\\.minecraft";
  const HMCL = "D:\\HMCL\\.minecraft";
  const directory = (name: string, path: string, version_count: number | null, overrides: Partial<GameDirectoryDto> = {}): GameDirectoryDto => ({
    name,
    path,
    is_current: false,
    available: true,
    version_count,
    ...overrides,
  });
  const home = directory("默认目录", HOME, 0, { is_current: true });
  const pcl = directory("PCL2", PCL, 12);
  const hmcl = directory("HMCL", HMCL, 3);
  const unplugged = directory("移动硬盘", "F:\\.minecraft", null, { available: false });

  const dirsAre = (dirs: GameDirectoryDto[]) => ipc.overrides.set("list_game_directories", () => dirs);
  const picker = () => document.querySelector<HTMLButtonElement>(`[role="combobox"][aria-label="${LIBRARY_COPY.directoryLabel}"]`);
  const openPicker = () => {
    const trigger = picker();
    if (trigger === null) throw new Error("工具条上没有目录选择");
    click(trigger);
  };
  const options = () => [...document.querySelectorAll<HTMLElement>('[role="option"]')];
  const dialogTitle = () => document.querySelector('[role="dialog"] h2')?.textContent;

  beforeEach(() => {
    ipc.overrides.set("set_game_directory", () => null);
  });

  it("当前目录没有实例、别的目录有版本：空状态点名版本最多的目录和版本数，主按钮切过去，去发现与页头的新建实例降为次按钮", async () => {
    instances = [];
    dirsAre([home, hmcl, unplugged, pcl]);
    await mount();
    const text = document.body.textContent;
    expect(text).toContain(GAME_DIR_SWITCH_COPY.emptyTitle);
    expect(text).toContain("「PCL2」中有 12 个版本。切换时不会移动文件。");
    expect(text).not.toContain(LIBRARY_COPY.emptyTitle);
    expect(text).not.toContain(LIBRARY_COPY.emptyBody);
    expect(byText("button", "切换到 PCL2").getAttribute("data-variant")).toBe("primary");
    expect(byText("header button", LIBRARY_COPY.create).getAttribute("data-variant")).toBe("secondary");
    const discover = byText("button", LIBRARY_COPY.emptyAction);
    expect(discover.getAttribute("data-variant")).toBe("secondary");
    click(discover);
    expect(nav.route).toEqual({ page: "discover", kind: "modpack" });
  });

  it("空状态的主按钮沿用切换流程：确认后切到那个目录并刷新目录列表", async () => {
    instances = [];
    dirsAre([home, pcl]);
    await mount();
    const listed = callsOf(ipc, "list_game_directories").length;
    click(byText("button", "切换到 PCL2"));
    await flush();
    expect(dialogTitle()).toBe("切换到「PCL2」？");
    expect(callsOf(ipc, "set_game_directory")).toEqual([]);
    instances = sample();
    dirsAre([{ ...pcl, is_current: true }, { ...home, is_current: false }]);
    click(dialogButton("切换"));
    await flush();
    expect(callsOf(ipc, "set_game_directory")).toEqual([{ path: PCL }]);
    expect(callsOf(ipc, "list_game_directories").length).toBeGreaterThan(listed);
    await afterMotion();
    expect(cardNames()).toHaveLength(4);
    expect(picker()?.textContent).toBe("PCL2");
  });

  it("确认框点取消不切", async () => {
    instances = [];
    dirsAre([home, pcl]);
    await mount();
    click(byText("button", "切换到 PCL2"));
    await flush();
    click(dialogButton(CONFIRM_COPY.cancel));
    await flush();
    expect(callsOf(ipc, "set_game_directory")).toEqual([]);
  });

  it("切换被后端拒绝：通知说明原因，空状态还在", async () => {
    instances = [];
    dirsAre([home, pcl]);
    ipc.overrides.set("set_game_directory", () => {
      throw new Error("当前无法访问此位置");
    });
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    await mount();
    click(byText("button", "切换到 PCL2"));
    await flush();
    click(dialogButton("切换"));
    await flush();
    expect(toastTitles()).toContain("error:无法切换游戏目录");
    expect(document.body.textContent).toContain(GAME_DIR_SWITCH_COPY.emptyTitle);
    vi.restoreAllMocks();
  });

  it("路径带「!」：不弹确认，直接报错，不发切换", async () => {
    instances = [];
    dirsAre([home, directory("Hi!", "D:\\Hi!\\.minecraft", 2)]);
    await mount();
    click(byText("button", "切换到 Hi!"));
    await flush();
    expect(dialogTitle()).toBeUndefined();
    expect(launcher.state.toasts.map((t) => [t.tone, t.title, t.body])).toEqual([["error", "无法切换游戏目录", "路径中不能包含「!」，否则 Java 无法读取该位置的游戏文件"]]);
    expect(callsOf(ipc, "set_game_directory")).toEqual([]);
  });

  it("Java 下载不挡切换；有读写游戏目录的任务在进行时主按钮带原因禁用，点了不弹确认，目录选择里别的目录也切不了", async () => {
    instances = [];
    dirsAre([home, pcl]);
    ipc.overrides.set("install_java", () => new Promise(() => undefined));
    ipc.overrides.set("backup_world", () => new Promise(() => undefined));
    await mount();
    await act(async () => {
      await launcher.actions.installJava(17);
    });
    await flush();
    const primary = byText<HTMLButtonElement>("button", "切换到 PCL2");
    expect(primary.hasAttribute("aria-disabled")).toBe(false);
    await act(async () => {
      await launcher.actions.backupWorld("生存", "w1", "新的世界");
    });
    await flush();
    expect(primary.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(primary)).toBe("有游戏正在运行，或有任务正在使用当前游戏目录，结束后才能切换");
    click(primary);
    await flush();
    expect(dialogTitle()).toBeUndefined();
    openPicker();
    const target = options()[1];
    expect(target.textContent).toBe("PCL2有游戏正在运行，或有任务正在使用当前游戏目录，结束后才能切换");
    expect(target.getAttribute("aria-disabled")).toBe("true");
    click(target);
    await flush();
    expect(dialogTitle()).toBeUndefined();
    expect(callsOf(ipc, "set_game_directory")).toEqual([]);
  });

  it.each([
    ["别的目录是空的", [home, directory("空的", "D:\\Empty", 0)]],
    ["别的目录访问不到", [home, unplugged]],
    ["别的目录读不到版本数", [home, directory("无法读取", "D:\\Locked", null)]],
    ["只有当前目录", [home]],
  ])("%s：空状态还是「实例库为空」，没有切换入口，页头的新建实例仍是主按钮", async (_label, dirs) => {
    instances = [];
    dirsAre(dirs);
    await mount();
    expect(document.body.textContent).toContain(LIBRARY_COPY.emptyTitle);
    expect(document.body.textContent).toContain(LIBRARY_COPY.emptyBody);
    expect(document.body.textContent).not.toContain(GAME_DIR_SWITCH_COPY.emptyTitle);
    expect([...document.querySelectorAll("button")].filter((b) => b.textContent?.startsWith("切换到"))).toEqual([]);
    expect(byText("button", LIBRARY_COPY.emptyAction)).toBeDefined();
    expect(byText("header button", LIBRARY_COPY.create).getAttribute("data-variant")).toBe("primary");
  });

  it("目录列表还没回来：先不下结论，不闪「实例库为空」；回来后直接给切换入口", async () => {
    instances = [];
    const list = deferred<GameDirectoryDto[]>();
    ipc.overrides.set("list_game_directories", () => list.promise);
    await mount();
    expect(document.body.textContent).not.toContain(LIBRARY_COPY.emptyTitle);
    expect(document.querySelector(`[aria-hidden="true"] > .${styles.grid}`)).not.toBeNull();
    await act(async () => {
      list.resolve([home, pcl]);
      await settle();
    });
    expect(document.body.textContent).toContain(GAME_DIR_SWITCH_COPY.emptyTitle);
  });

  it("目录列表无法读取：页面照常，退回普通空状态，没有目录选择", async () => {
    instances = [];
    ipc.overrides.set("list_game_directories", () => {
      throw new Error("读不出配置");
    });
    await mount();
    expect(document.body.textContent).toContain(LIBRARY_COPY.emptyTitle);
    expect(picker()).toBeNull();
  });

  it("目录列表读得慢不耽误有实例的目录：卡片先出来", async () => {
    ipc.overrides.set("list_game_directories", () => deferred<GameDirectoryDto[]>().promise);
    await mount();
    expect(cardNames()).toHaveLength(4);
    expect(picker()).toBeNull();
  });

  it("回到实例库时后台重读目录列表：别的启动器后来装的版本能看到", async () => {
    instances = [];
    dirsAre([home, { ...pcl, version_count: 0 }]);
    await mount();
    expect(document.body.textContent).toContain(LIBRARY_COPY.emptyTitle);
    view?.unmount();
    dirsAre([home, pcl]);
    await mount();
    expect(document.body.textContent).toContain(GAME_DIR_SWITCH_COPY.emptyTitle);
  });

  it("目录列表晚于页面到达：目录选择从透明淡入插进工具条，不是一帧出现", async () => {
    const list = deferred<GameDirectoryDto[]>();
    ipc.overrides.set("list_game_directories", () => list.promise);
    await mount();
    expect(picker()).toBeNull();
    await act(async () => {
      list.resolve([home, pcl]);
      await settle();
    });
    const slot = picker()?.closest<HTMLElement>(`.${styles.tools} > *`);
    if (slot === null || slot === undefined) throw new Error("目录选择不在工具条的槽位里");
    expect(slot.style.opacity).toBe("0");
    await afterMotion();
    expect(slot.style.opacity).toBe("1");
  });

  it("目录选择撤掉时按右缘定位淡出：组内靠右排，退场项留在原处，不叠到排序上", async () => {
    dirsAre([home, pcl]);
    await mount();
    const slot = picker()?.closest<HTMLElement>(`.${styles.tools} > *`);
    if (slot === null || slot === undefined) throw new Error("工具条上没有目录选择");
    // jsdom 没有布局：只给这一格报出尺寸，popLayout 才会把它抽出布局、写下定位规则
    const real = window.getComputedStyle.bind(window);
    const measured = vi.spyOn(window, "getComputedStyle").mockImplementation((el, pseudo) => {
      const style = real(el, pseudo);
      if (el !== slot) return style;
      return new Proxy(style, {
        get: (target, key) => {
          if (key === "width") return "148px";
          if (key === "height") return "30px";
          const value: unknown = Reflect.get(target, key, target);
          return typeof value === "function" ? value.bind(target) : value;
        },
      });
    });
    dirsAre([home]);
    await act(async () => {
      invalidate("game-dirs");
      await settle();
    });
    const id = slot.dataset.motionPopId;
    if (id === undefined) throw new Error("目录选择撤掉时没有被抽出布局");
    const rules = [...document.head.querySelectorAll("style")].flatMap((s) => [...(s.sheet?.cssRules ?? [])].map((r) => r.cssText)).filter((text) => text.includes(id));
    expect(rules).toHaveLength(1);
    expect(rules[0]).toMatch(/\bright: /);
    expect(rules[0]).not.toMatch(/\bleft: /);
    measured.mockRestore();
    await afterMotion();
    expect(picker()).toBeNull();
  });

  it("外壳已预取目录列表：进实例库的第一帧就带目录选择，不等页面自己去要、晚到再插进来", async () => {
    dirsAre([home, pcl]);
    prefetchGameDirectories();
    await flush();
    const listed = callsOf(ipc, "list_game_directories").length;
    // 渲染那一刻就断言：页面自己发的请求要等微任务才回来，这时还在路上
    view = render(page());
    const slot = picker()?.closest<HTMLElement>(`.${styles.tools} > *`);
    if (slot === null || slot === undefined) throw new Error("第一帧的工具条上没有目录选择");
    expect(slot.style.opacity).toBe("1");
    expect(picker()?.textContent).toBe("默认目录");
    // 回到页面照常后台重读一次，盘上的变化仍能看到
    expect(callsOf(ipc, "list_game_directories")).toHaveLength(listed + 1);
    await flush();
  });

  it("预取过之后目录列表被失效、当时没人订阅：条目被丢掉，进实例库时目录选择晚到，淡入插进同一个工具组", async () => {
    dirsAre([home, pcl]);
    prefetchGameDirectories();
    await flush();
    // 切换目录、移动实例之后的失效：实例库不在时没人订阅，预取来的条目直接丢掉，不会替页面重读
    const listed = callsOf(ipc, "list_game_directories").length;
    invalidate("game-dirs");
    expect(callsOf(ipc, "list_game_directories")).toHaveLength(listed);
    const list = deferred<GameDirectoryDto[]>();
    ipc.overrides.set("list_game_directories", () => list.promise);
    view = render(page());
    expect(picker()).toBeNull();
    const tools = document.querySelector(`.${styles.tools}`);
    if (tools === null) throw new Error("工具条上没有工具组");
    // 晚到的这一段不靠这里补救：工具组按带目录选择的宽度占位（见 library-layout.test.ts），插进来不改变工具条的行数
    await act(async () => {
      list.resolve([home, pcl]);
      await settle();
    });
    const slot = picker()?.closest<HTMLElement>(`.${styles.tools} > *`);
    if (slot === null || slot === undefined) throw new Error("目录选择没有插进工具组");
    expect(slot.parentElement).toBe(tools);
    expect(slot.style.opacity).toBe("0");
    await afterMotion();
    expect(slot.style.opacity).toBe("1");
  });

  it("只登记了一个目录：工具条上没有目录选择", async () => {
    dirsAre([home]);
    await mount();
    expect(picker()).toBeNull();
  });

  it("登记了不止一个目录：工具条显示当前目录名，选项带版本数，当前目录的数跟实例列表走，访问不到的禁用并说明原因", async () => {
    dirsAre([home, pcl, directory("无法读取", "D:\\Locked", null), unplugged]);
    await mount();
    expect(picker()?.textContent).toBe("默认目录");
    openPicker();
    expect(options().map((o) => [o.textContent, o.getAttribute("aria-disabled"), o.getAttribute("aria-selected")])).toEqual([
      ["默认目录4 个版本", null, "true"],
      ["PCL212 个版本", null, "false"],
      ["无法读取无法读取版本数", null, "false"],
      ["移动硬盘位置不可访问，无法切换", "true", "false"],
    ]);
    click(options()[3]);
    await flush();
    expect(dialogTitle()).toBeUndefined();
  });

  it("当前目录的盘拔掉了：实例列表读到空，目录选择写无法读取版本数，不写 0 个版本", async () => {
    instances = [];
    dirsAre([{ ...unplugged, is_current: true }, pcl]);
    await mount();
    openPicker();
    expect(options()[0].textContent).toBe("移动硬盘无法读取版本数");
  });

  it("目录选择选中别的目录：用登记的名字问确认，切换前显示的还是原目录，确认后切过去", async () => {
    dirsAre([home, directory("我的 HMCL", HMCL, 3)]);
    await mount();
    openPicker();
    click(options()[1]);
    await flush();
    expect(dialogTitle()).toBe("切换到「我的 HMCL」？");
    expect(picker()?.textContent).toBe("默认目录");
    click(dialogButton("切换"));
    await flush();
    expect(callsOf(ipc, "set_game_directory")).toEqual([{ path: HMCL }]);
  });

  it("目录选择再选当前目录：什么都不做", async () => {
    dirsAre([home, pcl]);
    await mount();
    openPicker();
    click(options()[0]);
    await flush();
    expect(dialogTitle()).toBeUndefined();
    expect(callsOf(ipc, "set_game_directory")).toEqual([]);
  });
});

describe("实例库：动作", () => {
  it("右键打开该卡片的菜单，复制实例使用所点的实例", async () => {
    await mount();
    const event = new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 40, clientY: 80 });
    act(() => {
      byLabel(LIBRARY_COPY.openCard("原版")).dispatchEvent(event);
    });
    expect(event.defaultPrevented).toBe(true);
    expect(document.querySelector('[role="menu"]')?.getAttribute("aria-label")).toBe(LIBRARY_COPY.moreLabel("原版"));
    expect(menuItem(LIBRARY_COPY.menu.exportModpack).getAttribute("aria-disabled")).toBeNull();
    click(menuItem(HERO_COPY.cloneInstance));
    await flush();
    expect(document.querySelector('[role="dialog"] h2')?.textContent).toBe(CLONE_COPY.title);
    expect(document.querySelector('[role="dialog"]')?.textContent).toContain(CLONE_COPY.subtitle("原版"));
  });

  it("更多菜单中移动时禁止复制和导出，就绪实例能打开导出弹窗", async () => {
    instances = instances.map((i) => i.id === "机械动力" ? { ...i, activity: "moving" } : i);
    await mount();
    click(byLabel(LIBRARY_COPY.moreLabel("机械动力")));
    expect(menuItem(HERO_COPY.cloneInstance).getAttribute("aria-disabled")).toBe("true");
    expect(menuItem(LIBRARY_COPY.menu.exportModpack).getAttribute("aria-disabled")).toBe("true");
    keydown(document, "Escape");
    await afterMotion();
    click(byLabel(LIBRARY_COPY.moreLabel("樱花生存")));
    click(menuItem(LIBRARY_COPY.menu.exportModpack));
    await flush();
    expect(document.querySelector('[role="dialog"] h2')?.textContent).toBe(EXPORT_COPY.title);
  });

  it("卡片菜单「移动到其他游戏目录…」：正在移动的实例与损坏的实例禁用并写原因；能移时打开移动弹窗，列出别的游戏目录", async () => {
    ipc.overrides.set("list_game_directories", (): GameDirectoryDto[] => [
      { name: "默认目录", path: "D:\\Games\\Launcher\\.minecraft", is_current: true, available: true, version_count: 4 },
      { name: "HMCL", path: "D:\\HMCL\\.minecraft", is_current: false, available: true, version_count: 12 },
    ]);
    instances = instances.map((i) => (i.id === "机械动力" ? { ...i, activity: "moving" } : i));
    await mount();
    click(byLabel("「机械动力」的更多操作"));
    const moving = menuItem(LIBRARY_COPY.menu.move);
    expect(moving.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(moving)).toBe("实例正在移动到其他游戏目录");
    keydown(document, "Escape");
    await afterMotion();
    click(byLabel("「坏掉的」的更多操作"));
    expect(await reasonOf(menuItem(LIBRARY_COPY.menu.move))).toBe("实例文件不完整，修复后才能移动");
    keydown(document, "Escape");
    await afterMotion();

    click(byLabel("「樱花生存」的更多操作"));
    const item = menuItem(LIBRARY_COPY.menu.move);
    expect(item.getAttribute("aria-disabled")).toBeNull();
    click(item);
    await flush();
    const dialog = document.querySelector('[role="dialog"]');
    if (dialog === null) throw new Error("没有打开移动弹窗");
    expect(dialog.querySelector("h2")?.textContent).toBe("移动到其他游戏目录");
    expect([...dialog.querySelectorAll('[role="option"]')].map((o) => o.textContent)).toEqual(["HMCLD:\\HMCL\\.minecraft"]);
  });

  it("修复横幅只列着一个修得好的实例：摘要点名并说原因，没有更多可展开的；「立即修复」为它排一个补全任务", async () => {
    await mount();
    const banner = document.querySelector(`.${bannerStyles.banner}`);
    if (banner === null) throw new Error("没有修复横幅");
    expect(headline(banner)).toEqual(["1 个实例需要修复", "「坏掉的」缺少游戏文件"]);
    expect(detailsToggle(banner)).toBeNull();
    click(byText("button", LIBRARY_COPY.repairOne));
    await flush();
    const repairs = launcher.state.tasks.filter((t) => t.spec.command === "repair_instance");
    expect(repairs.map((t) => t.spec.args)).toEqual([{ id: "坏掉的" }]);
    expect(callsOf(ipc, "repair_instance").map((a) => a.id)).toEqual(["坏掉的"]);
  });

  it("修复横幅：四种损坏同列时标题写总数与可修复的个数，摘要只有分类计数，路径与系统错误只在展开的明细里；收起后明细撤下", async () => {
    instances = [...instances, unrepairable("旧电脑拷来的"), renamable("朋友发来的", "1.20.1-NeoForge"), unreadable("网盘同步的", { incomplete: null })];
    await mount();
    const banner = document.querySelector(`.${bannerStyles.banner}`);
    if (banner === null) throw new Error("没有修复横幅");
    expect(headline(banner)).toEqual(["4 个实例无法启动，其中 1 个可修复", "1 个缺少游戏文件，2 个版本 JSON 缺失或损坏，1 个版本 JSON 无法读取"]);
    expect(banner.textContent).not.toContain("os error");
    expect(banner.textContent).not.toContain(".minecraft");
    expect(detailRows(banner)).toEqual([]);
    openDetails(banner);
    expect(detailRows(banner)).toEqual([
      ["坏掉的", "缺少游戏文件，补全后即可启动。"],
      ["旧电脑拷来的", `无法通过补全修复：${UNREPAIRABLE}。`],
      ["朋友发来的", `无法通过补全修复：${renameHint("1.20.1-NeoForge")}。`],
      ["网盘同步的", `暂时无法启动：${unreadableReason("网盘同步的")}。${REPAIR_EXIT_COPY.unreadableHint}`],
    ]);
    const toggle = detailsToggle(banner);
    expect(toggle?.getAttribute("aria-expanded")).toBe("true");
    if (toggle === null) throw new Error("展开后没有收起明细的按钮");
    click(toggle);
    await afterMotion();
    expect(detailsToggle(banner)?.getAttribute("aria-expanded")).toBe("false");
    expect(banner.querySelector(`.${styles.repairDetails}`)).toBeNull();
  });

  it("修复横幅：掺着补全修不好的时，「立即修复」只为修得好的那个排补全", async () => {
    instances = [...instances, unrepairable("旧电脑拷来的")];
    await mount();
    const button = byText<HTMLButtonElement>("button", LIBRARY_COPY.repairOne);
    const banner = button.closest(`.${bannerStyles.banner}`);
    if (banner === null) throw new Error("没有修复横幅");
    expect(headline(banner)).toEqual(["2 个实例无法启动，其中 1 个可修复", "1 个缺少游戏文件，1 个版本 JSON 缺失或损坏"]);
    expect(button.getAttribute("aria-disabled")).toBeNull();
    click(button);
    await flush();
    expect(callsOf(ipc, "repair_instance").map((a) => a.id)).toEqual(["坏掉的"]);
    expect(launcher.state.tasks.filter((t) => t.spec.command === "repair_instance").map((t) => t.spec.args)).toEqual([{ id: "坏掉的" }]);
  });

  it("修复横幅：两个修得好、一个修不好时标题的可修复个数与「全部修复」都按修得好的个数，只为那两个排补全", async () => {
    instances = [...instances, unrepairable("旧电脑拷来的"), instanceDto("也坏了", { status: "broken", broken_reason: { kind: "missing_json" } })];
    await mount();
    const button = byText<HTMLButtonElement>("button", LIBRARY_COPY.repairAll);
    const banner = button.closest(`.${bannerStyles.banner}`);
    if (banner === null) throw new Error("没有修复横幅");
    expect(headline(banner)).toEqual(["3 个实例无法启动，其中 2 个可修复", "2 个缺少游戏文件，1 个版本 JSON 缺失或损坏"]);
    click(button);
    await flush();
    expect(callsOf(ipc, "repair_instance").map((a) => a.id)).toEqual(["坏掉的", "也坏了"]);
  });

  it("修复横幅：修得好的与一个修不好的同列时点了修复，按钮位换成重新挂上的「删除实例」，不是刚按过的那个节点，焦点也不在它上面", async () => {
    // 补全一直不结束：修得好的那个停在安装中，横幅只剩修不好的那一个
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    instances = [...instances, unrepairable("旧电脑拷来的")];
    await mount();
    const repair = byText<HTMLButtonElement>(`.${bannerStyles.banner} button`, LIBRARY_COPY.repairOne);
    const banner = repair.closest(`.${bannerStyles.banner}`);
    if (banner === null) throw new Error("没有修复横幅");
    act(() => repair.focus());
    expect(document.activeElement).toBe(repair);
    click(repair);
    await flush();
    expect(callsOf(ipc, "repair_instance").map((a) => a.id)).toEqual(["坏掉的"]);
    expect(banner.closest("[inert]")).toBeNull();
    expect(headline(banner)).toEqual(["1 个实例无法通过补全修复", "「旧电脑拷来的」版本 JSON 缺失或损坏"]);
    expect(bannerActions(banner)).toEqual(["删除实例"]);
    const remove = byText<HTMLButtonElement>("button", LIBRARY_COPY.menu.remove, banner);
    expect(remove).not.toBe(repair);
    expect(repair.isConnected).toBe(false);
    expect(document.activeElement).not.toBe(remove);
    expect(document.activeElement).toBe(document.body);
  });

  it("修复横幅：修得好的都被别的实例当作基底、另有修不好的时，按钮带锁的原因禁用，点了什么都不排", async () => {
    instances = [...instances.map((i): InstanceDto => (i.id === "坏掉的" ? { ...i, activity: "inherited", used_by: "Fabric 整合" } : i)), unrepairable("旧电脑拷来的")];
    await mount();
    const button = byText<HTMLButtonElement>("button", LIBRARY_COPY.repairOne);
    expect(button.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(button)).toBe("实例「Fabric 整合」正在使用它，结束后才能补全");
    click(button);
    await flush();
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
  });

  it("损坏实例全都无法通过补全修复：横幅照样出现，标题不说需要修复，写明原因、不给修复按钮，记下这次有横幅", async () => {
    instances = instances.map((i) => (i.id === "坏掉的" ? unrepairable("坏掉的") : i));
    await mount();
    const banners = [...document.querySelectorAll<HTMLElement>(`.${bannerStyles.banner}`)];
    expect(banners.map(headline)).toEqual([["1 个实例无法通过补全修复", "「坏掉的」版本 JSON 缺失或损坏"]]);
    expect(bannerActions(banners[0])).toEqual([LIBRARY_COPY.menu.remove]);
    openDetails(banners[0]);
    expect(detailRows(banners[0])).toEqual([["坏掉的", "无法通过补全修复：缺少版本 JSON，且未记录原先安装的内容。"]]);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(UI_SHAPE_WRITE_DELAY_MS);
    });
    expect(callsOf(ipc, "set_ui_shape")).toEqual([{ patch: { repair_banner: true } }]);
  });

  it("唯一修不好的实例：横幅上的「删除实例」走删除确认，先问后端删除预览，不排补全；确认后删掉的是它，横幅淡出，记下这次没有横幅", async () => {
    shape = { recentCards: 0, repairBanner: true };
    instances = instances.map((i) => (i.id === "坏掉的" ? unrepairable("坏掉的") : i));
    ipc.overrides.set("preview_instance_deletion", (args) => ({ id: args.id, worlds: [], size_bytes: 0, file_count: 0, dependents: [], activity: null }));
    ipc.overrides.set("delete_instance", (args) => {
      instances = instances.filter((i) => i.id !== args.id);
      return { existed: true };
    });
    await mount();
    const remove = byText<HTMLButtonElement>(`.${bannerStyles.banner} button`, LIBRARY_COPY.menu.remove);
    const banner = remove.closest(`.${bannerStyles.banner}`);
    if (banner === null) throw new Error("没有修复横幅");
    expect(remove.getAttribute("aria-disabled")).toBeNull();
    click(remove);
    await flush();
    expect(callsOf(ipc, "preview_instance_deletion")).toEqual([{ id: "坏掉的" }]);
    expect(document.querySelector('[role="dialog"] h2')?.textContent).toBe(DELETE_INSTANCE_COPY.title("坏掉的"));
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
    // 预览落定后确认键才可按
    await afterMotion();
    const confirm = dialogButton("删除实例");
    expect(confirm.getAttribute("aria-disabled")).toBeNull();
    click(confirm);
    await flush();
    expect(callsOf(ipc, "delete_instance")).toEqual([{ id: "坏掉的" }]);
    expect(banner.closest("[inert]")).not.toBeNull();
    await afterMotion();
    expect(cardNames()).toEqual(["樱花生存", "原版", "机械动力"]);
    expect(banner.isConnected).toBe(false);
    expect(document.querySelector(`.${bannerStyles.banner}`)).toBeNull();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(UI_SHAPE_WRITE_DELAY_MS);
    });
    expect(callsOf(ipc, "set_ui_shape")).toEqual([{ patch: { repair_banner: false } }]);
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
  });

  it("唯一修不好的实例正被别的实例当作基底：横幅上的「删除实例」带锁的原因禁用，点了不开确认", async () => {
    instances = instances.map((i) => (i.id === "坏掉的" ? unrepairable("坏掉的", { activity: "inherited", used_by: "Fabric 整合" }) : i));
    await mount();
    const remove = byText<HTMLButtonElement>(`.${bannerStyles.banner} button`, LIBRARY_COPY.menu.remove);
    expect(remove.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(remove)).toBe("实例「Fabric 整合」正在使用它，结束后才能删除");
    click(remove);
    await flush();
    expect(callsOf(ipc, "preview_instance_deletion")).toEqual([]);
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  });

  it("唯一修不好的实例是无法读取版本 JSON：标题说暂时无法启动，明细接上怎么恢复，按钮位给「重新扫描」；占用放开后重读列表，横幅随之淡出", async () => {
    // 没有未完成标记：版本 JSON 重新读得出来就是好的
    instances = [...instances.filter((i) => i.id !== "坏掉的"), unreadable("网盘同步的", { incomplete: null })];
    await mount();
    const banner = document.querySelector<HTMLElement>(`.${bannerStyles.banner}`);
    if (banner === null) throw new Error("没有修复横幅");
    expect(headline(banner)).toEqual(["1 个实例暂时无法启动", "「网盘同步的」版本 JSON 无法读取"]);
    openDetails(banner);
    expect(detailRows(banner)).toEqual([["网盘同步的", `暂时无法启动：${unreadableReason("网盘同步的")}。${REPAIR_EXIT_COPY.unreadableHint}`]]);
    expect(banner.textContent).not.toContain("无法通过补全修复");
    expect(bannerActions(banner)).toEqual([REPAIR_EXIT_COPY.rescan]);
    const scans = callsOf(ipc, "list_instances").length;
    const errorsBefore = errorToasts();
    instances = instances.map((i) => (i.id === "网盘同步的" ? instanceDto("网盘同步的") : i));
    click(byText<HTMLButtonElement>("button", REPAIR_EXIT_COPY.rescan, banner));
    await flush();
    expect(callsOf(ipc, "list_instances")).toHaveLength(scans + 1);
    expect(errorToasts()).toEqual(errorsBefore);
    expect(banner.closest("[inert]")).not.toBeNull();
    await afterMotion();
    expect(document.querySelector(`.${bannerStyles.banner}`)).toBeNull();
    expect(callsOf(ipc, "preview_instance_deletion")).toEqual([]);
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
  });

  it("读不出来的实例还带着安装没做完的标记：提示说扫描后还要再修复一次，不说扫描就能恢复；扫完版本 JSON 读得出来了，横幅换成要修复", async () => {
    instances = [...instances.filter((i) => i.id !== "坏掉的"), unreadable("网盘同步的")];
    await mount();
    const banner = document.querySelector<HTMLElement>(`.${bannerStyles.banner}`);
    if (banner === null) throw new Error("没有修复横幅");
    openDetails(banner);
    expect(detailRows(banner)).toEqual([["网盘同步的", `暂时无法启动：${unreadableReason("网盘同步的")}。请关闭占用该文件的程序或修复读取权限，然后重新扫描。扫描后需要再修复一次。`]]);
    expect(banner.textContent).not.toContain("重新扫描后即可恢复");
    // 网盘同步程序放开了版本 JSON：扫描读得出它，安装没做完的标记还在
    const marker = instances.find((i) => i.id === "网盘同步的")?.incomplete;
    if (marker === undefined || marker === null) throw new Error("读不出来的实例应当带着未完成标记");
    instances = instances.map((i) => (i.id === "网盘同步的" ? instanceDto("网盘同步的", { incomplete: marker }) : i));
    click(byText<HTMLButtonElement>("button", REPAIR_EXIT_COPY.rescan, banner));
    await flush();
    expect(banner.closest("[inert]")).toBeNull();
    expect(headline(banner)).toEqual(["1 个实例需要修复", "「网盘同步的」缺少游戏文件"]);
    expect(bannerActions(banner)).toEqual([LIBRARY_COPY.repairOne]);
    // 展开着的明细随展开按钮一起撤下：摘要已经说全了
    expect(detailsToggle(banner)).toBeNull();
    expect(detailRows(banner)).toEqual([]);
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
  });

  it("读不出来的有的带未完成标记、有的不带：明细里各行接各自的提示，按列表顺序排", async () => {
    instances = [
      ...instances.filter((i) => i.id !== "坏掉的"),
      unreadable("网盘甲"),
      unreadable("网盘乙", { incomplete: null }),
      unreadable("网盘丙"),
      unreadable("网盘丁", { incomplete: null }),
    ];
    await mount();
    const banner = document.querySelector<HTMLElement>(`.${bannerStyles.banner}`);
    if (banner === null) throw new Error("没有修复横幅");
    expect(headline(banner)).toEqual(["4 个实例暂时无法启动", "4 个版本 JSON 无法读取"]);
    openDetails(banner);
    const row = (id: string, hint: string) => [id, `暂时无法启动：${unreadableReason(id)}。${hint}`];
    const pending = "请关闭占用该文件的程序或修复读取权限，然后重新扫描。扫描后需要再修复一次。";
    const plain = "请关闭占用该文件的程序或修复读取权限，重新扫描后即可恢复。";
    expect(detailRows(banner)).toEqual([row("网盘甲", pending), row("网盘乙", plain), row("网盘丙", pending), row("网盘丁", plain)]);
    expect(bannerActions(banner)).toEqual([REPAIR_EXIT_COPY.rescan]);
  });

  it("「重新扫描」读不出列表：按刷新失败报一条错误通知，实例列表与横幅都留着，不换成读取失败的整页", async () => {
    instances = [...instances.filter((i) => i.id !== "坏掉的"), unreadable("网盘同步的")];
    await mount();
    ipc.overrides.set("list_instances", () => {
      throw new IpcError("io_failed", "versions 目录读不出来");
    });
    click(byText<HTMLButtonElement>(`.${bannerStyles.banner} button`, REPAIR_EXIT_COPY.rescan));
    await flush();
    expect(toastTitles()).toContain(`error:${ACTION_ERROR.refreshInstances}`);
    expect(launcher.state.status.instances.kind).toBe("ready");
    expect(cardNames()).toContain("网盘同步的");
    expect(document.querySelector(`.${bannerStyles.banner}`)?.textContent).toContain("1 个实例暂时无法启动");
  });

  it("「重新扫描」进行中：按钮转圈、连点不重复扫描；扫完复位，文件还锁着时照样能再扫一次", async () => {
    instances = [...instances.filter((i) => i.id !== "坏掉的"), unreadable("网盘同步的", { incomplete: null })];
    await mount();
    const scan = deferred<InstanceDto[]>();
    ipc.overrides.set("list_instances", () => scan.promise);
    const rescan = () => byText<HTMLButtonElement>(`.${bannerStyles.banner} button`, REPAIR_EXIT_COPY.rescan);
    const scans = callsOf(ipc, "list_instances").length;
    expect(rescan().getAttribute("aria-busy")).toBeNull();
    click(rescan());
    await flush();
    expect(rescan().getAttribute("aria-busy")).toBe("true");
    expect(rescan().getAttribute("aria-disabled")).toBe("true");
    click(rescan());
    click(rescan());
    await flush();
    expect(callsOf(ipc, "list_instances")).toHaveLength(scans + 1);
    // 扫回来还是读不出来：横幅原样，按钮复位
    await act(async () => {
      scan.resolve(instances);
      await settle();
    });
    expect(rescan().getAttribute("aria-busy")).toBeNull();
    expect(rescan().getAttribute("aria-disabled")).toBeNull();
    ipc.overrides.set("list_instances", () => instances);
    click(rescan());
    await flush();
    expect(callsOf(ipc, "list_instances")).toHaveLength(scans + 2);
    expect(rescan().getAttribute("aria-busy")).toBeNull();
  });

  it("唯一修不好的实例改个名就能认出来：明细照后端原因说改名，按钮位给「重命名为「X」」，点了就地改名、不跳转也不删；进行中转圈、连点只改一次，改好后横幅淡出", async () => {
    instances = [...instances.filter((i) => i.id !== "坏掉的"), renamable("朋友发来的", "1.20.1-NeoForge")];
    const renamed = deferred<{ id: string }>();
    ipc.overrides.set("rename_instance", (args) => {
      const to = String(args.newName);
      instances = instances.map((i) => (i.id === args.id ? instanceDto(to) : i));
      return renamed.promise;
    });
    await mount();
    const route = nav.route;
    const banner = document.querySelector<HTMLElement>(`.${bannerStyles.banner}`);
    if (banner === null) throw new Error("没有修复横幅");
    expect(headline(banner)).toEqual(["1 个实例无法通过补全修复", "「朋友发来的」版本 JSON 缺失或损坏"]);
    openDetails(banner);
    expect(detailRows(banner)).toEqual([["朋友发来的", `无法通过补全修复：${renameHint("1.20.1-NeoForge")}。`]]);
    const rename = byText<HTMLButtonElement>("button", REPAIR_EXIT_COPY.rename("1.20.1-NeoForge"), banner);
    expect(bannerActions(banner)).toEqual(["重命名为「1.20.1-NeoForge」"]);
    expect(rename.getAttribute("aria-disabled")).toBeNull();
    click(rename);
    await flush();
    expect(rename.getAttribute("aria-busy")).toBe("true");
    click(rename);
    await flush();
    expect(callsOf(ipc, "rename_instance")).toEqual([{ id: "朋友发来的", newName: "1.20.1-NeoForge" }]);
    expect(nav.route).toEqual(route);
    expect(nav.route).not.toEqual({ page: "instance", id: "朋友发来的", tab: "overview" });
    await act(async () => {
      renamed.resolve({ id: "1.20.1-NeoForge" });
      await settle();
    });
    expect(toastTitles()).toContain("success:已重命名为「1.20.1-NeoForge」");
    expect(errorToasts()).toEqual([]);
    expect(banner.closest("[inert]")).not.toBeNull();
    await afterMotion();
    expect(cardNames()).toContain("1.20.1-NeoForge");
    expect(cardNames()).not.toContain("朋友发来的");
    expect(document.querySelector(`.${bannerStyles.banner}`)).toBeNull();
    expect(nav.route).toEqual(route);
    expect(callsOf(ipc, "preview_instance_deletion")).toEqual([]);
  });

  it("「重命名为「X」」此刻改不成：被占着时带锁的原因禁用；已有同名实例时带名字校验的原因禁用，两样都在时说名字；点了都不发改名", async () => {
    instances = [...instances.filter((i) => i.id !== "坏掉的"), renamable("朋友发来的", "1.20.1-NeoForge", { activity: "backing_up" })];
    await mount();
    const rename = () => byText<HTMLButtonElement>(`.${bannerStyles.banner} button`, REPAIR_EXIT_COPY.rename("1.20.1-NeoForge"));
    expect(rename().getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(rename())).toBe("正在处理此实例的存档，完成后才能重命名");
    click(rename());
    await flush();
    expect(callsOf(ipc, "rename_instance")).toEqual([]);
    // 别处已有一个只差大小写的同名实例：实例名不分大小写唯一
    instances = [...instances, instanceDto("1.20.1-neoforge")];
    await act(async () => {
      await launcher.actions.refreshInstances();
      await settle();
    });
    expect(rename().getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(rename())).toBe("已存在同名实例，请使用其他名称");
    instances = instances.map((i) => (i.id === "朋友发来的" ? { ...i, activity: null } : i));
    await act(async () => {
      await launcher.actions.refreshInstances();
      await settle();
    });
    expect(rename().getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(rename())).toBe("已存在同名实例，请使用其他名称");
    click(rename());
    await flush();
    expect(callsOf(ipc, "rename_instance")).toEqual([]);
    expect(errorToasts()).toEqual([]);
  });

  it("两份拷来的副本带着同一句改名提示：明细里各占一行，按钮位不给按钮", async () => {
    instances = [...instances.filter((i) => i.id !== "坏掉的"), renamable("生存", "1.20.1"), renamable("创造", "1.20.1")];
    await mount();
    const banner = document.querySelector<HTMLElement>(`.${bannerStyles.banner}`);
    if (banner === null) throw new Error("没有修复横幅");
    expect(headline(banner)).toEqual(["2 个实例无法通过补全修复", "2 个版本 JSON 缺失或损坏"]);
    openDetails(banner);
    expect(detailRows(banner)).toEqual([
      ["生存", `无法通过补全修复：${renameHint("1.20.1")}。`],
      ["创造", `无法通过补全修复：${renameHint("1.20.1")}。`],
    ]);
    expect(bannerActions(banner)).toEqual([]);
  });

  it("修不好的不止一个、其中有读不出来的：横幅给「重新扫描」，点了重读一次列表；全是读不出来的标题说暂时无法启动；掺着只能删除的标题说无法启动，展开着的明细随列表更新", async () => {
    instances = [...instances.filter((i) => i.id !== "坏掉的"), unreadable("网盘甲", { incomplete: null }), unreadable("网盘乙", { incomplete: null })];
    await mount();
    const banner = () => {
      const live = [...document.querySelectorAll<HTMLElement>(`.${bannerStyles.banner}`)].filter((el) => el.closest("[inert]") === null);
      if (live.length !== 1) throw new Error(`修复横幅应当恰有一条，实为 ${live.length} 条`);
      return live[0];
    };
    const unreadableRow = (id: string) => [id, `暂时无法启动：${unreadableReason(id)}。${REPAIR_EXIT_COPY.unreadableHint}`];
    expect(headline(banner())).toEqual(["2 个实例暂时无法启动", "2 个版本 JSON 无法读取"]);
    openDetails(banner());
    expect(detailRows(banner())).toEqual([unreadableRow("网盘甲"), unreadableRow("网盘乙")]);
    expect(bannerActions(banner())).toEqual([REPAIR_EXIT_COPY.rescan]);
    // 网盘乙的占用放开了，网盘甲还锁着；这期间又拷进来一个没有安装记录的
    instances = [...instances.filter((i) => i.id !== "网盘乙"), instanceDto("网盘乙"), unrepairable("旧电脑拷来的")];
    const scans = callsOf(ipc, "list_instances").length;
    click(byText<HTMLButtonElement>("button", REPAIR_EXIT_COPY.rescan, banner()));
    await flush();
    expect(callsOf(ipc, "list_instances")).toHaveLength(scans + 1);
    expect(headline(banner())).toEqual(["2 个实例无法启动", "1 个版本 JSON 缺失或损坏，1 个版本 JSON 无法读取"]);
    expect(detailRows(banner())).toEqual([unreadableRow("网盘甲"), ["旧电脑拷来的", `无法通过补全修复：${UNREPAIRABLE}。`]]);
    expect(bannerActions(banner())).toEqual([REPAIR_EXIT_COPY.rescan]);
    expect(callsOf(ipc, "preview_instance_deletion")).toEqual([]);
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
  });

  it("修得好的掺着读不出来的：「立即修复」旁边跟一个次一级的「重新扫描」，点了只重读一次列表、不排补全；修得好的转入安装后重新扫描升到主按钮位", async () => {
    // 补全一直不结束：修得好的那个停在安装中，横幅只剩读不出来的那一个
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    instances = [...instances, unreadable("网盘同步的", { incomplete: null })];
    await mount();
    const repair = byText<HTMLButtonElement>("button", LIBRARY_COPY.repairOne);
    const banner = repair.closest<HTMLElement>(`.${bannerStyles.banner}`);
    if (banner === null) throw new Error("没有修复横幅");
    expect(headline(banner)).toEqual(["2 个实例无法启动，其中 1 个可修复", "1 个缺少游戏文件，1 个版本 JSON 无法读取"]);
    const rescan = byText<HTMLButtonElement>("button", REPAIR_EXIT_COPY.rescan, banner);
    expect([...banner.querySelectorAll(`.${bannerStyles.actions} button`)]).toEqual([repair, rescan]);
    expect([repair.getAttribute("data-variant"), rescan.getAttribute("data-variant")]).toEqual(["secondary", "ghost"]);
    const scans = callsOf(ipc, "list_instances").length;
    click(rescan);
    await flush();
    expect(callsOf(ipc, "list_instances")).toHaveLength(scans + 1);
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
    click(repair);
    await flush();
    expect(callsOf(ipc, "repair_instance").map((a) => a.id)).toEqual(["坏掉的"]);
    expect(banner.closest("[inert]")).toBeNull();
    expect(headline(banner)).toEqual(["1 个实例暂时无法启动", "「网盘同步的」版本 JSON 无法读取"]);
    expect(bannerActions(banner)).toEqual([REPAIR_EXIT_COPY.rescan]);
    expect(byText<HTMLButtonElement>("button", REPAIR_EXIT_COPY.rescan, banner).getAttribute("data-variant")).toBe("secondary");
  });

  it("修不好的不止一个：横幅不给批量删除，各自卡片菜单里的「删除实例」照常可用", async () => {
    instances = [...instances.map((i) => (i.id === "坏掉的" ? unrepairable("坏掉的") : i)), unrepairable("旧电脑拷来的")];
    await mount();
    const banner = document.querySelector<HTMLElement>(`.${bannerStyles.banner}`);
    if (banner === null) throw new Error("没有修复横幅");
    expect(headline(banner)).toEqual(["2 个实例无法通过补全修复", "2 个版本 JSON 缺失或损坏"]);
    expect(bannerActions(banner)).toEqual([]);
    for (const id of ["坏掉的", "旧电脑拷来的"]) {
      click(byLabel(LIBRARY_COPY.moreLabel(id)));
      expect(menuItem(LIBRARY_COPY.menu.remove).getAttribute("aria-disabled")).toBeNull();
      keydown(document, "Escape");
      await afterMotion();
    }
  });

  it("补全修不好的卡片：底栏「修复并启动」以后端给的原因禁用，点了不排补全；被当作基底时也先说修不好", async () => {
    instances = [...instances.filter((i) => i.id !== "坏掉的"), unrepairable("旧电脑拷来的"), unrepairable("坏掉的", { activity: "inherited", used_by: "Fabric 整合" })];
    await mount();
    // 点击漏进启动流程时，状态容器对修不好的实例先抛修不好的原因：既不排补全也不启动，只多一条错误通知
    const errorsBefore = errorToasts();
    for (const id of ["旧电脑拷来的", "坏掉的"]) {
      const card = byText<HTMLButtonElement>("article button", id).closest("article");
      if (card === null) throw new Error("找不到卡片");
      const repair = byText<HTMLButtonElement>("button", "修复并启动", card);
      expect(repair.getAttribute("aria-disabled")).toBe("true");
      expect(await reasonOf(repair)).toBe(UNREPAIRABLE);
      click(repair);
      await flush();
      expect(errorToasts()).toEqual(errorsBefore);
    }
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
    expect(callsOf(ipc, "launch_game")).toEqual([]);
    expect(launcher.state.tasks).toEqual([]);
  });

  it("开始修复：横幅淡出并让出位置，卡身的损坏原因淡出、统计行在原处淡入，底栏换成安装面", async () => {
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    await mount();
    const card = byText<HTMLButtonElement>("article button", "坏掉的").closest("article");
    if (card === null) throw new Error("找不到卡片");
    const reason = byText<HTMLElement>("div", "缺少版本 JSON", card);
    const repairButton = byText<HTMLButtonElement>("button", LIBRARY_COPY.repairOne);
    click(repairButton);
    await flush();
    expect(repairButton.closest("[inert]")).not.toBeNull();
    expect(reason.closest("[inert]")).not.toBeNull();
    const stats = card.querySelector<HTMLElement>(`ul[aria-label="${LIBRARY_COPY.statsLabel}"]`);
    expect(stats?.parentElement?.style.opacity).toBe("0");
    expect(card.querySelector('[data-view="installing"]:not([inert])')).not.toBeNull();
    await afterMotion();
    expect(reason.isConnected).toBe(false);
    expect(repairButton.isConnected).toBe(false);
    // 统计行的淡入等它画出第一帧才开始：放行的更新排在 act 里，到上一段结束才提交，淡入要这一段才播得完
    await afterMotion();
    expect(stats?.parentElement?.style.opacity).toBe("1");
  });

  it("补全连跑两批下载：卡片底栏的进度条第二批从当批进度重新走，不停在上一批的满格", async () => {
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    await mount();
    click(byText("button", LIBRARY_COPY.repairOne));
    await flush();
    const [task] = launcher.state.tasks;
    const bar = () => {
      const card = byText<HTMLButtonElement>("article button", "坏掉的").closest("article");
      const el = card === null ? null : card.querySelector<HTMLElement>('[role="progressbar"]');
      if (el === null) throw new Error("卡片上没有进度条");
      return el;
    };
    act(() => emit(CORE_EVENT, { kind: "download", task_id: `${task.id}#1`, total: 3, finished: 3, bytes: 3_000, total_bytes: 3_000, speed: 1_000 }));
    await flush();
    expect(bar().getAttribute("aria-valuenow")).toBe("100");
    act(() => emit(CORE_EVENT, { kind: "download", task_id: `${task.id}#1`, total: 40, finished: 2, bytes: 5_000, total_bytes: 100_000, speed: 1_000 }));
    await flush();
    expect(bar().getAttribute("aria-valuenow")).toBe("5");
    // 换批时进度条与卡片底栏的动画还在帧循环里：放完再收尾，免得排在假时钟上的帧留给下一个用例
    await afterMotion();
  });

  it("整合包没导入完的实例不进修复横幅，卡片底栏给「重新导入」与「删除」而不是「修复并启动」", async () => {
    const incomplete = { kind: "modpack" as const, outcome: "failed" as const, started_at: NOW - HOUR, spec: null, error: { code: "network_failed", message: "连接被重置" } };
    instances = [
      ...instances,
      instanceDto("RLCraft", {
        status: "broken",
        broken_reason: null,
        incomplete,
        modpack: { platform: "modrinth", project_id: "rlc", version_id: "v293", name: "RLCraft", version: "2.9.3" },
      }),
      instanceDto("本地包", { status: "broken", broken_reason: null, incomplete, modpack: null }),
    ];
    await mount();
    // 横幅只数补全能修好的那一个
    expect(document.body.textContent).toContain("1 个实例需要修复「坏掉的」缺少游戏文件");
    const card = byText<HTMLButtonElement>("article button", "RLCraft").closest("article");
    if (card === null) throw new Error("找不到卡片");
    expect(card.textContent).toContain("整合包导入未完成，请删除此实例后重新导入");
    expect([...card.querySelectorAll("button")].map((b) => b.textContent)).not.toContain("修复并启动");
    click(byText("button", LIBRARY_COPY.repairOne));
    await flush();
    expect(callsOf(ipc, "repair_instance").map((a) => a.id)).toEqual(["坏掉的"]);
    click(byText("button", "重新导入", card));
    expect(nav.route).toEqual({ page: "discover", kind: "modpack", open: { platform: "modrinth", projectId: "rlc" } });
    const local = byText<HTMLButtonElement>("article button", "本地包").closest("article");
    if (local === null) throw new Error("找不到卡片");
    click(byText("button", "重新导入", local));
    expect(nav.route).toEqual({ page: "discover", kind: "modpack" });
    ipc.overrides.set("preview_instance_deletion", (args) => ({ id: args.id, worlds: [], size_bytes: 0, file_count: 0, dependents: [], activity: null }));
    click(byText("button", "删除", local));
    await flush();
    expect(callsOf(ipc, "preview_instance_deletion")).toEqual([{ id: "本地包" }]);
    expect(document.querySelector('[role="dialog"] h2')?.textContent).toBe("删除「本地包」？");
  });

  it("图钉：追加到固定列表末尾并通知；已固定的取消固定", async () => {
    await mount();
    click(byLabel("将「机械动力」固定到侧栏"));
    await flush();
    expect(callsOf(ipc, "set_sidebar_pins").map((a) => a.pins)).toEqual([["樱花生存", "机械动力"]]);
    expect(toastTitles()).toContain("success:已将「机械动力」固定到侧栏");
    click(byLabel("从侧栏取消固定「樱花生存」"));
    await flush();
    expect(callsOf(ipc, "set_sidebar_pins").map((a) => a.pins)).toEqual([["樱花生存", "机械动力"], ["机械动力"]]);
    expect(toastTitles()).toContain("success:已从侧栏取消固定「樱花生存」");
  });

  it("侧栏从满到不满：聚焦着的图钉不重挂，焦点留在它上面", async () => {
    instances = ["a", "b", "c", "d", "e", "f"].map((id) => instanceDto(id));
    bootOverrides(ipc, { instances, pins: ["a", "b", "c", "d", "e"] });
    ipc.overrides.set("list_instances", () => instances);
    await mount();
    const pin = byLabel("将「f」固定到侧栏");
    act(() => pin.focus());
    await act(async () => {
      await launcher.actions.togglePin("a");
    });
    await flush();
    expect(byLabel("将「f」固定到侧栏")).toBe(pin);
    expect(document.activeElement).toBe(pin);
    expect(pin.getAttribute("aria-disabled")).toBeNull();
    expect(pin.dataset.disabled).toBeUndefined();
  });

  it("侧栏已满 5 个：图钉外观同禁用，不写固定列表，只给上限提示；菜单项禁用并说明原因", async () => {
    instances = ["a", "b", "c", "d", "e", "f"].map((id) => instanceDto(id));
    bootOverrides(ipc, { instances, pins: ["a", "b", "c", "d", "e"] });
    ipc.overrides.set("list_instances", () => instances);
    await mount();
    const pin = byLabel("将「f」固定到侧栏");
    expect(pin.getAttribute("aria-disabled")).toBe("true");
    expect(pin.dataset.disabled).toBe("true");
    expect(byLabel(LIBRARY_COPY.unpin("a")).dataset.disabled).toBeUndefined();
    expect(await reasonOf(pin)).toBe(TOAST_COPY.pinLimit);
    click(pin);
    await flush();
    expect(callsOf(ipc, "set_sidebar_pins")).toEqual([]);
    expect(toastTitles()).toEqual([`warning:${TOAST_COPY.pinLimit}`]);
    click(byLabel("「f」的更多操作"));
    const item = menuItem(LIBRARY_COPY.menu.pin);
    expect(item.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(item)).toBe(LIBRARY_COPY.menu.pinFull);
  });

  it("导入中的整合包占位项：与新建的占位项一样入队就已固定，图钉与菜单项照常可点，只改装好后要不要固定、不写固定列表", async () => {
    ipc.overrides.set("install_modpack", () => new Promise(() => undefined));
    ipc.overrides.set("install_version", () => new Promise(() => undefined));
    await mount();
    await act(async () => {
      await launcher.actions.installModpack({
        source: { kind: "file", path: "D:/整合包/周末联机.mrpack" },
        name: "周末联机",
        cover: "grass",
        packName: "周末联机",
        packVersion: "1.0.0",
        modCount: 12,
        mcVersion: "1.21.1",
        loader: "fabric",
        loaderVersion: "0.16.10",
        excludedOptional: [],
      });
      await launcher.actions.createInstance({ name: "周末生存", mcVersion: "1.21.1", loader: "vanilla", loaderVersion: null, cover: "cherry_planks" });
      await settle();
    });
    expect(launcher.state.tasks.filter((t) => t.kind === "modpack").map((t) => t.status)).toEqual(["running"]);
    const before = callsOf(ipc, "set_sidebar_pins").length;

    // 入队就排进侧栏：图钉显示已固定，提示照常只写名称
    const pin = byLabel(LIBRARY_COPY.unpin("周末联机"));
    expect(pin.getAttribute("aria-disabled")).toBeNull();
    expect(pin.getAttribute("aria-pressed")).toBe("true");
    expect(await reasonOf(pin)).toBe(LIBRARY_COPY.unpin("周末联机"));
    click(pin);
    await flush();
    expect(launcher.state.sidebarPins).toEqual(["樱花生存", "周末生存"]);

    click(byLabel("「周末联机」的更多操作"));
    const item = menuItem(LIBRARY_COPY.menu.pin);
    expect(item.getAttribute("aria-disabled")).toBeNull();
    click(item);
    await flush();
    expect(byLabel(LIBRARY_COPY.unpin("周末联机")).getAttribute("aria-pressed")).toBe("true");
    expect(launcher.state.sidebarPins).toEqual(["樱花生存", "周末联机", "周末生存"]);
    expect(callsOf(ipc, "set_sidebar_pins")).toHaveLength(before);
    expect(toastTitles()).toEqual([`success:${LIBRARY_COPY.unpinned("周末联机")}`, `success:${LIBRARY_COPY.pinned("周末联机")}`]);

    // 新建的占位项同样
    expect(byLabel(LIBRARY_COPY.unpin("周末生存")).getAttribute("aria-disabled")).toBeNull();
  });

  it("设为当前实例：写配置并通知；之后卡片标出「当前」、菜单项禁用", async () => {
    await mount();
    click(byLabel("「原版」的更多操作"));
    click(menuItem(LIBRARY_COPY.menu.select));
    await flush();
    expect(callsOf(ipc, "update_config")).toEqual([{ selectedVersion: "原版" }]);
    expect(toastTitles()).toContain("info:「原版」已设为当前实例");
    const card = byText<HTMLButtonElement>("article button", "原版").closest("article");
    expect(card?.textContent).toContain(LIBRARY_COPY.current);
    // 标签从透明、缩小处弹出，不是一帧出现。文字为「当前」的第一个 span 是弹入弹出的包裹层，标签本身在它里面
    const tag = card === null ? undefined : byText<HTMLElement>("span", LIBRARY_COPY.current, card);
    expect(tag?.firstElementChild?.textContent).toBe(LIBRARY_COPY.current);
    expect(tag?.style.opacity).toBe("0");
    expect(tag?.style.transform).toContain("scale(0.6)");
    await afterMotion();
    expect(tag?.style.opacity).toBe("1");
    click(byLabel("「原版」的更多操作"));
    expect(menuItem(LIBRARY_COPY.menu.selected).getAttribute("aria-disabled")).toBe("true");
  });

  it("删除：先问后端有几个存档，确认框照实列出并说明移入回收站，确认后删除", async () => {
    const world = (dir: string, name: string | null, size: number): WorldDto => ({
      dir_name: dir,
      level_status: "ok",
      level_error: null,
      name,
      mode: "survival",
      last_played: null,
      game_version: null,
      size_bytes: size,
      modified_at: null,
    });
    ipc.overrides.set("preview_instance_deletion", (args) => ({
      id: args.id,
      worlds: [world("w1", "新的世界", 512 * 1024), world("生存", null, 512 * 1024)],
      size_bytes: 4096 * 1024,
      file_count: 3,
      dependents: [],
      activity: null,
    }));
    ipc.overrides.set("delete_instance", (args) => {
      instances = instances.filter((i) => i.id !== args.id);
      return { existed: true };
    });
    await mount();
    click(byLabel("「原版」的更多操作"));
    click(menuItem(LIBRARY_COPY.menu.remove));
    await flush();
    expect(callsOf(ipc, "preview_instance_deletion")).toEqual([{ id: "原版" }]);
    const dialog = document.querySelector('[role="dialog"]');
    expect(dialog?.querySelector("h2")?.textContent).toBe("删除「原版」？");
    expect(dialog?.textContent).toContain("实例文件夹将移至回收站，其中的 2 个存档（共 1.0 MB）也将一并删除：");
    expect([...(dialog?.querySelectorAll("li") ?? [])].map((li) => li.textContent)).toEqual(["新的世界", "生存"]);
    expect(dialog?.textContent).toContain(DELETE_INSTANCE_COPY.backupHint);
    expect(dialog?.textContent).not.toContain(DELETE_INSTANCE_COPY.pendingTask);
    click(dialogButton("删除实例和 2 个存档"));
    await flush();
    expect(callsOf(ipc, "delete_instance")).toEqual([{ id: "原版" }]);
    expect(toastTitles()).toContain("info:已删除「原版」");
  });

  describe("删除：框先开、清点结果晚到", () => {
    const world = (dir: string, name: string | null, size: number): WorldDto => ({
      dir_name: dir,
      level_status: "ok",
      level_error: null,
      name,
      mode: "survival",
      last_played: null,
      game_version: null,
      size_bytes: size,
      modified_at: null,
    });
    const preview = (over: { worlds?: WorldDto[]; dependents?: string[] } = {}) => ({
      id: "原版",
      worlds: over.worlds ?? [],
      size_bytes: 0,
      file_count: 0,
      dependents: over.dependents ?? [],
      activity: null,
      used_by: null,
      backups_dir: "D:/Games/.minecraft/.petalfall/backups/instances/原版",
      backup_count: 0,
    });
    const openDelete = async () => {
      click(byLabel("「原版」的更多操作"));
      click(menuItem(LIBRARY_COPY.menu.remove));
      await flush();
    };
    const liveLayers = () => document.querySelectorAll("[data-sk-modal-layer]:not([data-exiting])");

    // 清点是一次扫盘，大实例要等一会儿：点了删除到弹框之间不能什么反应都没有，等的时候也不能按得到确认键
    it("点了马上开框：清点完之前正文占位、确认键不可按，点了不删；清点到了在同一个框里换成存档清单再确认", async () => {
      const pending = deferred<ReturnType<typeof preview>>();
      ipc.overrides.set("preview_instance_deletion", () => pending.promise);
      ipc.overrides.set("delete_instance", () => ({ existed: true }));
      await mount();
      await openDelete();
      const dialog = document.querySelector<HTMLElement>('[role="dialog"]');
      if (dialog === null) throw new Error("点了删除没有马上开框");
      expect(dialog.querySelector("h2")?.textContent).toBe("删除「原版」？");
      expect(callsOf(ipc, "preview_instance_deletion")).toEqual([{ id: "原版" }]);
      const early = dialogButton("删除实例");
      expect(early.getAttribute("aria-disabled")).toBe("true");
      // 正文是加载占位：还没有任何清点结果
      expect(dialog.querySelector("[aria-busy='true']")).not.toBeNull();
      expect(dialog.textContent).not.toContain(DELETE_INSTANCE_COPY.noWorlds);
      click(early);
      await flush();
      expect(callsOf(ipc, "delete_instance")).toEqual([]);
      expect(liveLayers()).toHaveLength(1);

      await act(async () => {
        pending.resolve(preview({ worlds: [world("w1", "新的世界", 512 * 1024), world("生存", null, 512 * 1024)] }));
        await settle();
      });
      await afterMotion();
      expect(document.querySelector('[role="dialog"]')).toBe(dialog);
      expect(dialog.querySelector("[aria-busy='true']")).toBeNull();
      expect(dialog.textContent).toContain("实例文件夹将移至回收站，其中的 2 个存档（共 1.0 MB）也将一并删除：");
      expect([...dialog.querySelectorAll("li:not([inert] li)")].map((li) => li.textContent)).toEqual(["新的世界", "生存"]);
      const ready = dialogButton("删除实例和 2 个存档");
      expect(ready.getAttribute("aria-disabled")).toBeNull();
      click(ready);
      await flush();
      expect(callsOf(ipc, "delete_instance")).toEqual([{ id: "原版" }]);
    });

    it("清点失败：框里写明原因，确认键一直不可按，取消键改叫「关闭」；关掉之后不删", async () => {
      ipc.overrides.set("preview_instance_deletion", () => {
        throw new IpcError("io_failed", "拒绝访问：saves");
      });
      await mount();
      await openDelete();
      await afterMotion();
      const dialog = document.querySelector<HTMLElement>('[role="dialog"]');
      expect(dialog?.textContent).toContain(DELETE_INSTANCE_COPY.previewFailed("拒绝访问：saves"));
      const confirm = dialogButton("删除实例");
      expect(confirm.getAttribute("aria-disabled")).toBe("true");
      click(confirm);
      await flush();
      expect(callsOf(ipc, "delete_instance")).toEqual([]);
      // 外层统一错误处理照常记一笔
      expect(toastTitles()).toContain("error:无法删除「原版」");
      click(dialogButton(DELETE_INSTANCE_COPY.close));
      await flush();
      expect(liveLayers()).toHaveLength(0);
      expect(callsOf(ipc, "delete_instance")).toEqual([]);
    });

    it("清点看出有实例依赖它：框里说明是谁依赖它，确认键一直不可按，不另弹提示、不删", async () => {
      ipc.overrides.set("preview_instance_deletion", () => preview({ dependents: ["机械动力"] }));
      await mount();
      await openDelete();
      await afterMotion();
      const dialog = document.querySelector<HTMLElement>('[role="dialog"]');
      expect(dialog?.textContent).toContain("无法删除「原版」：实例「机械动力」依赖它。请先删除依赖它的实例。");
      expect(dialog?.textContent).not.toContain(DELETE_INSTANCE_COPY.noWorlds);
      expect(dialogButton("删除实例").getAttribute("aria-disabled")).toBe("true");
      click(dialogButton("删除实例"));
      await flush();
      expect(toastTitles().filter((t) => t.startsWith("warning:"))).toEqual([]);
      click(dialogButton(DELETE_INSTANCE_COPY.close));
      await flush();
      expect(liveLayers()).toHaveLength(0);
      expect(callsOf(ipc, "delete_instance")).toEqual([]);
    });

    it("清点期间点了取消：框关上，清点回来之后不再弹框、不删", async () => {
      const pending = deferred<ReturnType<typeof preview>>();
      ipc.overrides.set("preview_instance_deletion", () => pending.promise);
      await mount();
      await openDelete();
      click(dialogButton(CONFIRM_COPY.cancel));
      await flush();
      expect(liveLayers()).toHaveLength(0);
      await act(async () => {
        pending.resolve(preview({ worlds: [world("w1", "新的世界", 1024)] }));
        await settle();
      });
      await afterMotion();
      expect(liveLayers()).toHaveLength(0);
      expect(callsOf(ipc, "delete_instance")).toEqual([]);
    });
  });

  it("删除排队中的新建实例：磁盘上还没有目录，不问后端预览，确认框说明会先取消任务", async () => {
    ipc.overrides.set("install_version", () => new Promise(() => undefined));
    await mount();
    await act(async () => {
      await launcher.actions.createInstance({ name: "周末生存", mcVersion: "1.21.1", loader: "vanilla", loaderVersion: null, cover: "cherry_planks" });
      await settle();
    });
    // 安装命令已经发出、任务在跑：原因不能说「还没开始安装」，与实例详情页同一句
    expect(launcher.state.tasks.filter((t) => t.spec.command === "install_version").map((t) => t.status)).toEqual(["running"]);
    click(byLabel("「周末生存」的更多操作"));
    // 占位项盘上可能还没有目录：打开文件夹只写标签并禁用，原因在悬停气泡里，点了不发起
    const folder = menuItem(LIBRARY_COPY.menu.openFolder);
    expect(folder.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(folder)).toBe("新建的实例尚未安装完成，完成后才能打开文件夹");
    click(folder);
    expect(callsOf(ipc, "open_folder")).toEqual([]);
    click(menuItem(LIBRARY_COPY.menu.remove));
    await flush();
    expect(callsOf(ipc, "preview_instance_deletion")).toEqual([]);
    const dialog = document.querySelector('[role="dialog"]');
    expect(dialog?.textContent).toContain(DELETE_INSTANCE_COPY.noWorlds);
    expect(dialog?.textContent).toContain(DELETE_INSTANCE_COPY.pendingTask);
  });

  it("「崩溃诊断」只给崩溃过的实例；之后没再正常玩过才提示「上次崩溃」", async () => {
    instances = instances.map((i) => {
      if (i.id === "樱花生存") return { ...i, last_crash_at: NOW - HOUR, last_played_at: NOW - HOUR };
      if (i.id === "机械动力") return { ...i, last_crash_at: NOW - 72 * HOUR };
      return i;
    });
    await mount();
    const items = () => [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].map((el) => el.textContent);
    click(byLabel("「樱花生存」的更多操作"));
    expect(items()).toContain(LIBRARY_COPY.menu.crash + LIBRARY_COPY.menu.crashActive);
    click(menuItem(LIBRARY_COPY.menu.crash + LIBRARY_COPY.menu.crashActive));
    expect(nav.route).toEqual({ page: "instance", id: "樱花生存", tab: "crash" });
    act(() => nav.go({ page: "library" }));
    await afterMotion();
    click(byLabel("「机械动力」的更多操作"));
    expect(items()).toContain(LIBRARY_COPY.menu.crash);
    keydown(document, "Escape");
    await afterMotion();
    click(byLabel("「原版」的更多操作"));
    expect(items().some((t) => t !== null && t.startsWith(LIBRARY_COPY.menu.crash))).toBe(false);
  });

  it("取消删除确认不删", async () => {
    ipc.overrides.set("preview_instance_deletion", (args) => ({ id: args.id, worlds: [], size_bytes: 0, file_count: 0, dependents: [], activity: null }));
    await mount();
    click(byLabel("「原版」的更多操作"));
    click(menuItem(LIBRARY_COPY.menu.remove));
    await flush();
    expect(document.querySelector('[role="dialog"]')?.textContent).toContain("此实例没有存档。实例文件夹、Mod 与配置将一并移至回收站。");
    expect(dialogButton("删除实例")).toBeDefined();
    click(dialogButton(CONFIRM_COPY.cancel));
    await flush();
    expect(callsOf(ipc, "delete_instance")).toEqual([]);
  });

  it("加载态按下「取消启动」后进入正在结束：按钮保持可聚焦，焦点留在它上面，再按不重复发取消", async () => {
    onTestFinished(emulateFocusFixup());
    const launch = deferred<{ pid: number | null }>();
    ipc.overrides.set("launch_game", () => launch.promise);
    const cancel = deferred<boolean>();
    ipc.overrides.set("cancel_task", () => cancel.promise);
    await mount();
    const card = byText<HTMLButtonElement>("article button", "原版").closest("article");
    if (card === null) throw new Error("找不到卡片");
    click(byText("button", "启动", card));
    await flush();
    const stop = card.querySelector<HTMLButtonElement>('[aria-label="取消启动"]');
    if (stop === null) throw new Error("加载态没有「取消启动」");
    act(() => stop.focus());
    click(stop);
    await flush();
    expect(callsOf(ipc, "cancel_task")).toHaveLength(1);
    expect(card.querySelector('[aria-label="取消启动"]')).toBe(stop);
    expect(stop.getAttribute("aria-disabled")).toBe("true");
    expect(document.activeElement).toBe(stop);
    click(stop);
    await flush();
    expect(callsOf(ipc, "cancel_task")).toHaveLength(1);
  });

  it("键盘按「启动」换成加载面：旧面留在原处淡出且不可交互，新面从透明入场，焦点交给「取消启动」", async () => {
    ipc.overrides.set("launch_game", () => deferred<{ pid: number | null }>().promise);
    await mount();
    const card = byText<HTMLButtonElement>("article button", "原版").closest("article");
    if (card === null) throw new Error("找不到卡片");
    const launch = byText<HTMLButtonElement>("button", "启动", card);
    act(() => launch.focus());
    click(launch);
    await flush();
    const cancel = card.querySelector<HTMLButtonElement>('[aria-label="取消启动"]');
    if (cancel === null) throw new Error("加载态没有「取消启动」");
    expect(document.activeElement).toBe(cancel);
    const leaving = launch.closest<HTMLElement>("[data-view]");
    expect(leaving?.getAttribute("data-view")).toBe("ready");
    expect(leaving?.hasAttribute("inert")).toBe(true);
    const entering = cancel.closest<HTMLElement>("[data-view]");
    expect(entering?.getAttribute("data-view")).toBe("loading");
    expect(entering?.style.opacity).toBe("0");
    await afterMotion();
    expect(launch.isConnected).toBe(false);
    expect(entering?.style.opacity).toBe("1");
  });

  it("焦点不在旧面上时换面不抢焦点", async () => {
    ipc.overrides.set("launch_game", () => deferred<{ pid: number | null }>().promise);
    await mount();
    const card = byText<HTMLButtonElement>("article button", "原版").closest("article");
    if (card === null) throw new Error("找不到卡片");
    const search = byLabel<HTMLInputElement>(LIBRARY_COPY.searchPlaceholder);
    act(() => search.focus());
    click(byText<HTMLButtonElement>("button", "启动", card));
    await flush();
    expect(card.querySelector('[aria-label="取消启动"]')).not.toBeNull();
    expect(document.activeElement).toBe(search);
  });

  it("启动：卡片底栏进入加载态，别的卡注明哪个实例正在启动；运行中的实例不能删除", async () => {
    const launch = deferred<{ pid: number | null }>();
    ipc.overrides.set("launch_game", () => launch.promise);
    await mount();
    const card = byText<HTMLButtonElement>("article button", "原版").closest("article");
    if (card === null) throw new Error("找不到卡片");
    click(byText("button", "启动", card));
    await flush();
    expect(callsOf(ipc, "launch_game").map((a) => a.versionId)).toEqual(["原版"]);
    expect(card.querySelector('[aria-label="取消启动"]')).not.toBeNull();
    const other = byText<HTMLButtonElement>("article button", "樱花生存").closest("article");
    expect(other?.textContent).toContain("「原版」正在启动，完成后才能启动其他实例");
    click(byLabel("「原版」的更多操作"));
    const remove = menuItem(LIBRARY_COPY.menu.remove);
    expect(remove.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(remove)).toBe("游戏正在运行，请先结束游戏");
  });

  it("后端在备份或恢复存档（含游戏退出后的自动备份）：底栏「启动」与菜单里的删除都带原因禁用，点了不发 launch_game 与删除预览", async () => {
    instances = instances.map((i) => (i.id === "原版" ? { ...i, activity: "backing_up" } : i));
    await mount();
    const card = byText<HTMLButtonElement>("article button", "原版").closest("article");
    if (card === null) throw new Error("找不到卡片");
    const launch = byText<HTMLButtonElement>("button", "启动", card);
    expect(launch.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(launch)).toBe("正在处理存档，完成后才能启动");
    click(launch);
    await flush();
    expect(callsOf(ipc, "launch_game")).toEqual([]);
    click(byLabel("「原版」的更多操作"));
    const remove = menuItem(LIBRARY_COPY.menu.remove);
    expect(remove.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(remove)).toBe("正在处理此实例的存档，完成后才能删除");
    click(remove);
    await flush();
    expect(callsOf(ipc, "preview_instance_deletion")).toEqual([]);
    // 别的实例不受影响
    const other = byText<HTMLButtonElement>("article button", "樱花生存").closest("article");
    if (other === null) throw new Error("找不到卡片");
    expect(byText<HTMLButtonElement>("button", "启动", other).getAttribute("aria-disabled")).toBeNull();
  });

  it("损坏的实例被别的实例当作基底：底栏「修复并启动」与修复横幅都带原因禁用，点了不排补全", async () => {
    instances = instances.map((i) => (i.id === "坏掉的" ? { ...i, activity: "inherited", used_by: "Fabric 整合" } : i));
    await mount();
    const card = byText<HTMLButtonElement>("article button", "坏掉的").closest("article");
    if (card === null) throw new Error("找不到卡片");
    const repair = byText<HTMLButtonElement>("button", "修复并启动", card);
    expect(repair.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(repair)).toBe("实例「Fabric 整合」正在使用它，结束后才能补全");
    click(repair);
    await flush();
    const banner = byText<HTMLButtonElement>("button", LIBRARY_COPY.repairOne);
    expect(banner.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(banner)).toBe("实例「Fabric 整合」正在使用它，结束后才能补全");
    click(banner);
    await flush();
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
    expect(launcher.state.tasks).toEqual([]);
  });

  it("另一个实例正在启动：修得好的损坏实例底栏「修复并启动」写明那个实例正在启动并禁用，点了不排补全也不报错", async () => {
    ipc.overrides.set("launch_game", () => deferred<{ pid: number | null }>().promise);
    await mount();
    const card = byText<HTMLButtonElement>("article button", "原版").closest("article");
    if (card === null) throw new Error("找不到卡片");
    click(byText("button", "启动", card));
    await flush();
    const broken = byText<HTMLButtonElement>("article button", "坏掉的").closest("article");
    if (broken === null) throw new Error("找不到卡片");
    const repair = byText<HTMLButtonElement>("button", "修复并启动", broken);
    expect(repair.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(repair)).toBe("「原版」正在启动，完成后才能启动其他实例");
    const errorsBefore = errorToasts();
    click(repair);
    await flush();
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
    expect(launcher.state.tasks).toEqual([]);
    expect(errorToasts()).toEqual(errorsBefore);
  });

  it("修复横幅的「全部修复」：两个修得好的、其中一个被占着时标题照样写 2 个，点了只为没被占着的排补全，被占着的留在横幅上带原因禁用", async () => {
    // 补全一直不结束：排上的那个停在安装中，横幅只剩被占着的那一个
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    instances = [...instances, instanceDto("也坏了", { status: "broken", broken_reason: { kind: "missing_json" }, activity: "backing_up" })];
    await mount();
    const repairAll = byText<HTMLButtonElement>("button", LIBRARY_COPY.repairAll);
    const banner = repairAll.closest<HTMLElement>(`.${bannerStyles.banner}`);
    if (banner === null) throw new Error("没有修复横幅");
    expect(headline(banner)).toEqual(["2 个实例需要修复", "2 个缺少游戏文件"]);
    expect(bannerActions(banner)).toEqual(["全部修复"]);
    expect(repairAll.getAttribute("aria-disabled")).toBeNull();
    click(repairAll);
    await flush();
    expect(callsOf(ipc, "repair_instance").map((a) => a.id)).toEqual(["坏掉的"]);
    expect(headline(banner)).toEqual(["1 个实例需要修复", "「也坏了」缺少游戏文件"]);
    const repairOne = byText<HTMLButtonElement>("button", LIBRARY_COPY.repairOne, banner);
    expect(repairOne.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(repairOne)).toBe("正在处理此实例的存档，完成后才能补全");
  });

  it("整合包没导入完的实例在备份或恢复存档：底栏「删除」带原因禁用，不发删除预览", async () => {
    const incomplete = { kind: "modpack" as const, outcome: "failed" as const, started_at: NOW - HOUR, spec: null, error: { code: "network_failed", message: "连接被重置" } };
    instances = [...instances, instanceDto("本地包", { status: "broken", broken_reason: null, incomplete, modpack: null, activity: "backing_up" })];
    await mount();
    const card = byText<HTMLButtonElement>("article button", "本地包").closest("article");
    if (card === null) throw new Error("找不到卡片");
    const remove = byText<HTMLButtonElement>("button", "删除", card);
    expect(remove.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(remove)).toBe("正在处理此实例的存档，完成后才能删除");
    click(remove);
    await flush();
    expect(callsOf(ipc, "preview_instance_deletion")).toEqual([]);
  });

  it("后端正在改动 Mod、资源或设置：删除入口提前禁用并写明原因，不发预览与删除", async () => {
    instances = instances.map((i) => (i.id === "原版" ? { ...i, activity: "modifying" } : i));
    await mount();
    click(byLabel("「原版」的更多操作"));
    const remove = menuItem(LIBRARY_COPY.menu.remove);
    expect(remove.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(remove)).toBe("正在改动此实例的 Mod、资源或设置，完成后才能删除");
    click(remove);
    await flush();
    expect(callsOf(ipc, "preview_instance_deletion")).toEqual([]);
    expect(callsOf(ipc, "delete_instance")).toEqual([]);
  });

  it("别的实例正以它为基底：删除入口提前禁用，原因写明是哪个实例在用，不发预览与删除", async () => {
    instances = instances.map((i) => (i.id === "原版" ? { ...i, activity: "inherited", used_by: "Fabric 整合" } : i));
    await mount();
    click(byLabel("「原版」的更多操作"));
    const remove = menuItem(LIBRARY_COPY.menu.remove);
    expect(remove.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(remove)).toBe("实例「Fabric 整合」正在使用它，结束后才能删除");
    click(remove);
    await flush();
    expect(callsOf(ipc, "preview_instance_deletion")).toEqual([]);
    expect(callsOf(ipc, "delete_instance")).toEqual([]);
  });
});

describe("实例库：其他启动器的版本设置", () => {
  const gameDir = "D:/Games/.minecraft";
  const changes = { java: null, jvm_args: null, resolution: null, fullscreen: null, isolation: null, description: null, ignored: [] };
  const preview: RawLauncherSettingsPreview = {
    game_dir: gameDir,
    entries: [
      { id: "原版", source: "pcl", changes: { ...changes, memory_mb: 4096 }, kept: [] },
      { id: "机械动力", source: "hmcl", changes: { ...changes, memory_mb: null }, kept: ["memory_mb"] },
    ],
    broken: [],
  };

  it("只提示和提交确实有改动的实例，写入后提示消失", async () => {
    let applied = false;
    ipc.overrides.set("preview_launcher_settings", () => applied ? { game_dir: gameDir, entries: [], broken: [] } : preview);
    ipc.overrides.set("apply_launcher_settings", () => {
      applied = true;
      return { applied: ["原版"] };
    });
    await mount();
    expect(document.body.textContent).toContain(LIBRARY_COPY.settingsAvailable(1));
    click(byText("button", LIBRARY_COPY.reviewSettings));
    await flush();
    expect(document.querySelector('[role="dialog"] h2')?.textContent).toBe(LAUNCHER_SETTINGS_COPY.entry);
    click(dialogButton(LAUNCHER_SETTINGS_COPY.submit));
    await flush();
    await afterMotion();
    expect(callsOf(ipc, "apply_launcher_settings")).toEqual([{ gameDir, ids: ["原版"] }]);
    expect(document.body.textContent).not.toContain(LIBRARY_COPY.reviewSettings);
  });

  it("忽略后本目录重新进入不再提示，也不影响其他目录", async () => {
    const key = `petalfall:launcher-settings:${gameDirKey(gameDir)}`;
    onTestFinished(() => sessionStorage.removeItem(key));
    ipc.overrides.set("preview_launcher_settings", () => preview);
    await mount();
    click(byText("button", LIBRARY_COPY.dismissSettings));
    await afterMotion();
    expect(sessionStorage.getItem(key)).toBe("dismissed");
    view?.unmount();
    await mount();
    expect(document.body.textContent).not.toContain(LIBRARY_COPY.reviewSettings);

    view?.unmount();
    const other = "D:/HMCL/.minecraft";
    ipc.overrides.set("get_config", () => configDto({ game_dir: other }));
    ipc.overrides.set("preview_launcher_settings", () => ({ ...preview, game_dir: other }));
    await mount();
    expect(document.body.textContent).toContain(LIBRARY_COPY.settingsAvailable(1));
    expect(callsOf(ipc, "apply_launcher_settings")).toEqual([]);
  });
});

describe("实例库：从其他启动器导入", () => {
  it("在实例库内关闭新建向导时也能接手启动器导入请求", async () => {
    await mount();
    act(() => nav.go({ page: "library" }));
    act(() => shell.openCreateInstance());
    sessionStorage.setItem("petalfall:import-launcher", "open");
    act(() => shell.closeCreateInstance());
    await flush();
    expect(document.querySelector('[role="dialog"] h2')?.textContent).toBe(IMPORT_LAUNCHER_COPY.title);
    expect(sessionStorage.getItem("petalfall:import-launcher")).toBeNull();
  });
});

describe("实例库：订阅整合包入口", () => {
  it("空串也打开订阅框，输入为空并清除一次性参数", async () => {
    await mount();
    act(() => nav.go({ page: "library", subscribe: "" }));
    await flush();
    expect(document.querySelector<HTMLInputElement>('[role="dialog"] input')?.value).toBe("");
    expect(nav.route).toEqual({ page: "library" });
  });

  it("页头「订阅整合包」按钮打开订阅弹窗", async () => {
    await mount();
    click(byText("header button", PACK_LINK_COPY.entryButton));
    await flush();
    const dlg = document.querySelector('[role="dialog"]');
    expect(dlg).not.toBeNull();
    expect(dlg?.textContent).toContain(PACK_LINK_COPY.dialogTitle);
  });

  it("路由带 subscribe 时自动打开订阅弹窗并预填链接，随后用 replace 清掉路由参数", async () => {
    const link = "https://modrinth.com/modpack/fabulously-optimized";
    await mount();
    act(() => {
      nav.go({ page: "library", subscribe: link });
    });
    await flush();
    const dlg = document.querySelector<HTMLElement>('[role="dialog"]');
    expect(dlg).not.toBeNull();
    expect(dlg?.querySelector<HTMLInputElement>("input")?.value).toBe(link);
    expect(nav.route).toEqual({ page: "library" });
  });

  it("路由带入 #petalfall-key= 签名整合包链接时直接打开签名订阅确认页，并用 replace 清掉路由参数", async () => {
    const signedLink = "https://pack.lotus.example.org/manifest.json#petalfall-key=RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
    await mount();
    act(() => {
      nav.go({ page: "library", subscribe: signedLink });
    });
    await flush();
    expect(callsOf(ipc, "preview_signed_subscription")).toEqual([{ link: signedLink }]);
    const dlg = document.querySelector<HTMLElement>('[role="dialog"]');
    expect(dlg).not.toBeNull();
    expect(dlg?.textContent).toContain("订阅服务器整合包");
    expect(nav.route).toEqual({ page: "library" });
  });
});
