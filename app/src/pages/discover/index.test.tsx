// @vitest-environment jsdom
// @module-tag heavy-page
import { MotionConfig } from "framer-motion";
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi, type Mock } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { LOCAL_FILE_COPY } from "../../copy/shell";
import { mockInvoke } from "../../ipc/mock";
import { MOCK_DOWNLOADS_DIR, reset as resetModpackMock, seedMockDownloads } from "../../ipc/mock/handlers/modpack";
import type { InstanceSources } from "../../ipc/mods";
import { APP_NAME } from "../../lib/app-info";
import { OverlayRoot } from "../../shell/overlay";
import { pickFile } from "../../shell/platform";
import { ShellProvider, useNav, type NavApi } from "../../shell/shell";
import { WindowPortProvider, browserWindowPort, type WindowDropEvent, type WindowPort } from "../../shell/window";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../state/launcher";
import type { ProjectDetail, SearchArgs, SearchEntry, SearchResultDto, ZhCandidate, ZhQuery } from "../../state/queries/discover";
import type { BlockedFileDto, PackModDto } from "../../state/store";
import { focusByKeyboard, keydown, render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcArgs, IpcRecorder } from "../../test/fake-bridge";
import { emulateFocusFixup, refuseHiddenFocus } from "../../test/focus-fixup";
import { bootOverrides, callsOf, cancelledError, configDto, deferred, instanceDto, resetRecorder, settle, type Deferred } from "../../test/launcher";
import { entry, match, modVersion, result } from "./fixtures";
import DiscoverPage from "./index";
import { PAGE_SIZE } from "./model";
import { PickFolderProvider, type PickFolder } from "./platform";
import { SKELETON_CARDS } from "./ResultCard";
import { clearSnapshot } from "./session";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));
// 系统选择文件对话框只在 Tauri 里有：默认照真实实现在测试里拒绝，个别用例改成返回选中的文件
vi.mock("../../shell/platform", async (orig) => {
  const actual = await orig<typeof import("../../shell/platform")>();
  return { ...actual, pickFile: vi.fn(actual.pickFile) };
});

let view: Rendered | undefined;
let nav: NavApi;
let launcher: LauncherApi;
let observers: { callback: IntersectionObserverCallback; options: IntersectionObserverInit | undefined; targets: Element[] }[];
let online: boolean;
let dropHandlers: ((event: WindowDropEvent) => void)[];
let port: WindowPort;
/** 系统选择文件夹对话框的替身：默认选中系统下载文件夹。 */
let pickFolder: Mock<PickFolder>;

function Probe() {
  nav = useNav();
  launcher = useLauncher();
  return null;
}

/** 外壳的页面区：一个纵向滚动容器里按路由渲染发现页。 */
function PageArea() {
  const { route } = useNav();
  return <div style={{ overflowY: "auto" }}>{route.page === "discover" && <DiscoverPage route={route} />}</div>;
}

const flush = () =>
  act(async () => {
    await settle();
  });

async function mount(route: Parameters<NavApi["go"]>[0] = { page: "discover" }, reducedMotion: "always" | "never" = "never") {
  view = render(
    <MotionConfig reducedMotion={reducedMotion}>
      <WindowPortProvider port={port}>
        <LauncherProvider>
          <ShellProvider>
            <PickFolderProvider value={pickFolder}>
              <Probe />
              <PageArea />
              <OverlayRoot />
            </PickFolderProvider>
          </ShellProvider>
        </LauncherProvider>
      </WindowPortProvider>
    </MotionConfig>,
  );
  await flush();
  act(() => nav.go(route));
  await flush();
}

function searchCalls(): SearchArgs[] {
  return callsOf(ipc, "search_resources").map((a) => a as unknown as SearchArgs);
}

function lastSearch(): SearchArgs {
  const calls = searchCalls();
  const last = calls[calls.length - 1];
  if (last === undefined) throw new Error("还没有发起搜索");
  return last;
}

function searchInput(): HTMLInputElement {
  const el = document.querySelector<HTMLInputElement>('input[aria-label="搜索资源"]');
  if (el === null) throw new Error("找不到搜索框");
  return el;
}

function typeInto(input: HTMLInputElement, value: string) {
  const descriptor = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  if (descriptor === undefined || descriptor.set === undefined) throw new Error("jsdom 的 input 没有 value 设置器");
  const set = descriptor.set;
  act(() => {
    set.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

/** 按钮上显示的文案：文案槽（LabelSlot）里叠着全部候选，看得见的只有标着 data-current 的那条。 */
function labelOf(button: HTMLButtonElement): string | null {
  const current = button.querySelector("[data-current]");
  return current === null ? button.textContent : current.textContent;
}

function buttonByText(text: string, root: ParentNode = document): HTMLButtonElement {
  const el = [...root.querySelectorAll<HTMLButtonElement>("button")].find((b) => labelOf(b) === text);
  if (el === undefined) throw new Error(`找不到按钮 ${text}`);
  return el;
}

function card(title: string): HTMLElement {
  const el = document.querySelector<HTMLElement>(`[role="button"][aria-label="${title}，查看详情"]`);
  if (el === null) throw new Error(`找不到结果卡 ${title}`);
  return el;
}

const cardTitles = () => [...document.querySelectorAll('[role="button"][aria-label$="，查看详情"]')].map((el) => el.getAttribute("aria-label"));

/** 卡上还在场的「已装入」标签；退场中（正在淡出）的不算。 */
const installedTag = (title: string) => card(title).querySelector("[data-installed]:not([data-leaving])");

/**
 * 还在场的文字：退场中的节点（带 inert，已让出位置、正在淡出）不算。
 * jsdom 里 framer-motion 的帧循环跑在真实时间上，用例走完之前退场播不完，淡出的节点一直留在 DOM 里。
 * LabelSlot 里没在显示的候选只用来撑宽（visibility: hidden），也不算。
 */
function liveText(root: Element = document.body): string {
  const copy = root.cloneNode(true) as Element;
  for (const el of copy.querySelectorAll("[inert]")) el.remove();
  for (const shown of copy.querySelectorAll("[data-current]")) {
    const slot = shown.parentElement;
    if (slot === null) continue;
    for (const candidate of [...slot.children]) if (candidate !== shown) candidate.remove();
  }
  return copy.textContent as string;
}

/** 结果说明行的计数槽：正在显示的那条，与叠在同一格里撑宽的全部候选。说明行没有计数（失败、超时）时为 null。 */
function infoSlot(): { shown: string | null; candidates: (string | null)[] } | null {
  const shown = document.querySelector('section[aria-label="搜索资源"] [aria-live="polite"] [data-current]');
  if (shown === null || shown.parentElement === null) return null;
  return { shown: shown.textContent, candidates: [...shown.parentElement.children].map((el) => el.textContent) };
}

/** 计数槽里正在显示的那条。 */
function infoCount(): string | null {
  const slot = infoSlot();
  return slot === null ? null : slot.shown;
}

const SLOW_HINT = "比平时慢一些，仍在加载…";

/** 打开着的弹窗：关闭后在退场动画期间仍挂着，带 data-exiting 的不算。 */
function openDialogs(): HTMLElement[] {
  return [...document.querySelectorAll<HTMLElement>('[role="dialog"]')].filter((el) => el.closest("[data-exiting]") === null);
}

function dialog(): HTMLElement {
  const [el] = openDialogs();
  if (el === undefined) throw new Error("弹窗没有打开");
  return el;
}

function detailOf(e: SearchEntry, overrides: Partial<ProjectDetail> = {}): ProjectDetail {
  return {
    platform: e.platform,
    project_id: e.project_id,
    slug: e.slug,
    title: e.title,
    summary: e.description,
    body: "## 简介\n\n一段介绍。",
    body_format: "markdown",
    author: e.author,
    downloads: e.downloads,
    follows: e.follows,
    icon_url: null,
    gallery: [],
    hue: e.hue,
    categories: [],
    resource_type: e.resource_type,
    loaders: e.loaders,
    game_versions: ["1.21.1"],
    date_published: null,
    date_modified: null,
    page_url: null,
    source_url: null,
    issues_url: null,
    wiki_url: null,
    latest_version: null,
    dependencies: [],
    distribution_allowed: true,
    zh_name: null,
    ...overrides,
  };
}

/** 预览里的 n 个照常下载的 Mod，条数与 mod_files 对上。 */
function packMods(n: number): PackModDto[] {
  return Array.from({ length: n }, (_, i) => ({
    path: `mods/mod-${String(i + 1).padStart(3, "0")}.jar`,
    file_name: `mod-${String(i + 1).padStart(3, "0")}.jar`,
    origin: "remote",
    optional: false,
    project_id: null,
    file_id: null,
    availability: "download",
  }));
}

/** installed_sources 的一行：实例里装着这些 Modrinth 工程。 */
function sourcesOf(versionId: string, projectIds: readonly string[]): InstanceSources {
  return { status: "ready", version_id: versionId, sources: projectIds.map((id) => ({ platform: "modrinth", project_id: id })) };
}

const CURSOR = {
  modrinth: { offset: 24, exhausted: false, total: 30, absorbed: [] },
  curseforge: { offset: 0, exhausted: true, total: 0, absorbed: [] },
};

let pages: (args: IpcArgs) => SearchResultDto;

beforeEach(() => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  clearSnapshot();
  stubMatchMedia(false);
  stubCanvas();
  stubResizeObserver();
  observers = [];
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      private entry: (typeof observers)[number];
      constructor(callback: IntersectionObserverCallback, options?: IntersectionObserverInit) {
        this.entry = { callback, options, targets: [] };
        observers.push(this.entry);
      }
      observe(el: Element) {
        this.entry.targets.push(el);
      }
      disconnect() {
        this.entry.targets = [];
      }
    },
  );
  online = true;
  vi.spyOn(navigator, "onLine", "get").mockImplementation(() => online);
  dropHandlers = [];
  pickFolder = vi.fn<PickFolder>(async () => MOCK_DOWNLOADS_DIR);
  port = {
    ...browserWindowPort(),
    onDrop: async (handler) => {
      dropHandlers.push(handler);
      return () => {
        dropHandlers = dropHandlers.filter((h) => h !== handler);
      };
    },
  };
  bootOverrides(ipc, { instances: [instanceDto("生存", { loaders: [{ kind: "fabric", version: "0.16.5" }] }), instanceDto("创造")], config: configDto({ selected_version: "生存" }) });
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("list_manifest", () => ({ latest: { release: "1.21.1", snapshot: "24w14a" }, versions: [], loader_errors: [], stale_since: null, fetch_error: null }));
  ipc.overrides.set("installed_sources", () => [sourcesOf("创造", []), sourcesOf("生存", ["A"])]);
  pages = (args) =>
    args.cursor === null
      ? result([entry("A"), entry("B")], { total: 57, next_cursor: CURSOR })
      : result([entry("B"), entry("C")], { total: 57, next_cursor: null });
  ipc.overrides.set("search_resources", (args) => pages(args));
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("发现页：搜索", () => {
  it("进页带关键词与类型：首页按这组条件搜一次，结果卡与总数照后端返回", async () => {
    await mount({ page: "discover", query: "sod", kind: "mod" });
    expect(searchCalls()).toHaveLength(1);
    expect(lastSearch()).toEqual({
      query: "sod",
      resourceTypes: ["mod"],
      categories: [],
      platform: null,
      loaders: [],
      gameVersions: [],
      sort: "relevance",
      limit: 24,
      cursor: null,
      zh: "auto",
    });
    expect(cardTitles()).toEqual(["资源 A，查看详情", "资源 B，查看详情"]);
    expect(infoCount()).toBe("约 57 个结果");
    expect(searchInput().value).toBe("sod");
  });

  it.each([
    [true, ["hero:0", "toolbar:1", "panel:2"]],
    [false, ["banner:0", "hero:1", "toolbar:2", "panel:3"]],
  ] as const)("进页的错开序号（联网：%s）：离线横幅的常驻槽空着时不占号，头图、工具条、结果面板不因它晚一拍", async (connected, expected) => {
    online = connected;
    await mount();
    const label = (el: HTMLElement) => {
      if (el.dataset.tone !== undefined) return "banner";
      if (el.querySelector("h1") !== null) return "hero";
      if (el.getAttribute("role") === "tabpanel") return "panel";
      if (el.className.includes("toolbarWrap")) return "toolbar";
      throw new Error(`没想到的入场区块：${el.outerHTML.slice(0, 80)}`);
    };
    expect([...document.querySelectorAll<HTMLElement>("[data-entrance]")].map((el) => `${label(el)}:${el.dataset.entrance}`)).toEqual(expected);
  });

  it("从实例的 Mod 页过来：写回路由之后适配实例还在，搜索按它的版本与加载器", async () => {
    await mount({ page: "discover", kind: "mod", forInstance: "生存" });
    expect(nav.route).toEqual({ page: "discover", kind: "mod" });
    expect(document.body.textContent).toContain("适配：生存");
    expect(lastSearch()).toMatchObject({ gameVersions: ["1.21.1"], loaders: ["fabric"] });
  });

  it("适配 1.20.1 的 NeoForge 实例：搜索把借来的 Forge 排在后面一并下推，说明行只写实例自己的加载器", async () => {
    bootOverrides(ipc, { instances: [instanceDto("整合", { mc_version: "1.20.1", loaders: [{ kind: "neoforge", version: "47.1.106" }] })], config: configDto({ selected_version: "整合" }) });
    await mount({ page: "discover", kind: "mod", forInstance: "整合" });
    expect(document.body.textContent).toContain("适配：整合");
    expect(lastSearch()).toMatchObject({ gameVersions: ["1.20.1"], loaders: ["neoforge", "forge"] });
    const info = document.querySelector('section[aria-label="搜索资源"] [aria-live="polite"]');
    if (info === null) throw new Error("找不到结果说明行");
    // 说明行里除了计数槽与「清除筛选」，剩下的就是条件片段
    const parts = [...info.children].filter((el) => el.tagName === "SPAN" && el.querySelector("[data-current], button") === null).map((el) => el.textContent);
    expect(parts).toEqual(["1.20.1", "NeoForge"]);
  });

  it("「整合包」下适配 1.20.1 的 NeoForge 实例：只下推实例自己的加载器，切到 Mod 才把 Forge 借上", async () => {
    bootOverrides(ipc, { instances: [instanceDto("整合", { mc_version: "1.20.1", loaders: [{ kind: "neoforge", version: "47.1.106" }] })], config: configDto({ selected_version: "整合" }) });
    await mount({ page: "discover", kind: "modpack", forInstance: "整合" });
    expect(document.body.textContent).toContain("适配：整合");
    expect(lastSearch()).toMatchObject({ resourceTypes: ["modpack"], gameVersions: ["1.20.1"], loaders: ["neoforge"] });
    const modTab = [...document.querySelectorAll<HTMLElement>('[role="tab"]')].find((t) => t.textContent === "Mod");
    if (modTab === undefined) throw new Error("找不到 Mod 标签");
    act(() => modTab.click());
    await flush();
    expect(lastSearch()).toMatchObject({ resourceTypes: ["mod"], gameVersions: ["1.20.1"], loaders: ["neoforge", "forge"] });
  });

  describe("同一个 id 的适配实例换了加载器或游戏版本：适配回到不限，搜索与说明行都照筛选里的版本与加载器", () => {
    const NEO = instanceDto("整合", { mc_version: "1.20.1", loaders: [{ kind: "neoforge", version: "47.1.106" }] });
    const fitTrigger = () => {
      const el = document.querySelector<HTMLButtonElement>('button[role="combobox"][aria-label="适配实例"]');
      if (el === null) throw new Error("找不到适配实例下拉");
      return el;
    };
    const infoParts = () => {
      const info = document.querySelector('section[aria-label="搜索资源"] [aria-live="polite"]');
      if (info === null) throw new Error("找不到结果说明行");
      return [...info.children].filter((el) => el.tagName === "SPAN" && el.querySelector("[data-current], button") === null).map((el) => el.textContent);
    };

    // 按实时的实例借，前一种会搜 Fabric；后一种搜的仍是 NeoForge，但工具条会一直写着适配一个已经不是 1.20.1 的实例
    it.each([
      ["换了加载器", instanceDto("整合", { mc_version: "1.20.1", loaders: [{ kind: "fabric", version: "0.16.5" }] })],
      ["换了游戏版本", instanceDto("整合", { mc_version: "1.21.1", loaders: [{ kind: "neoforge", version: "21.1.77" }] })],
    ])("被别的启动器原地改装（%s）、重扫之后", async (_, changed) => {
      bootOverrides(ipc, { instances: [NEO], config: configDto({ selected_version: "整合" }) });
      await mount({ page: "discover", kind: "mod", forInstance: "整合" });
      expect(labelOf(fitTrigger())).toBe("适配：整合");
      expect(lastSearch()).toMatchObject({ gameVersions: ["1.20.1"], loaders: ["neoforge", "forge"] });

      ipc.overrides.set("list_instances", () => [changed]);
      await act(async () => {
        await launcher.actions.refreshInstances();
        await settle();
      });
      await flush();
      expect(labelOf(fitTrigger())).toBe("适配：不限");
      expect(searchCalls().map((a) => [a.gameVersions, a.loaders])).toEqual([
        [["1.20.1"], ["neoforge", "forge"]],
        [["1.20.1"], ["neoforge"]],
      ]);
      expect(infoParts()).toEqual(["1.20.1", "NeoForge"]);
    });

    it("换了游戏目录、新目录里恰好有同名的 Fabric 实例，回到发现页恢复上次的筛选时", async () => {
      bootOverrides(ipc, { instances: [NEO], config: configDto({ selected_version: "整合" }) });
      await mount({ page: "discover", kind: "mod", forInstance: "整合" });
      expect(lastSearch()).toMatchObject({ gameVersions: ["1.20.1"], loaders: ["neoforge", "forge"] });
      view?.unmount();
      view = undefined;

      ipc.overrides.set("list_instances", () => [instanceDto("整合", { mc_version: "1.20.1", loaders: [{ kind: "fabric", version: "0.16.5" }] })]);
      await mount();
      expect(labelOf(fitTrigger())).toBe("适配：不限");
      expect(searchCalls().map((a) => a.loaders)).not.toContainEqual(["fabric"]);
      expect(lastSearch()).toMatchObject({ resourceTypes: ["mod"], gameVersions: ["1.20.1"], loaders: ["neoforge"] });
      expect(infoParts()).toEqual(["1.20.1", "NeoForge"]);
    });
  });

  it("输入停 300 ms 才搜；生效的关键词写回路由", async () => {
    await mount();
    expect(lastSearch().query).toBeNull();
    typeInto(searchInput(), "钠");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(299);
    });
    expect(searchCalls().map((a) => a.query)).toEqual([null]);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    await flush();
    expect(searchCalls().map((a) => a.query)).toEqual([null, "钠"]);
    expect(nav.route).toEqual({ page: "discover", query: "钠" });
  });

  it("热门分类再点一次取消（回到已搜过的条件直接用缓存）；换成没有该分类的类型时分类清掉", async () => {
    await mount();
    act(() => buttonByText("优化").click());
    await flush();
    expect(lastSearch().categories).toEqual(["optimization"]);
    expect(buttonByText("优化").getAttribute("aria-pressed")).toBe("true");
    act(() => buttonByText("优化").click());
    await flush();
    expect(buttonByText("优化").getAttribute("aria-pressed")).toBe("false");
    expect(searchCalls().map((a) => a.categories)).toEqual([[], ["optimization"]]);
    expect(cardTitles()).toEqual(["资源 A，查看详情", "资源 B，查看详情"]);
    act(() => buttonByText("优化").click());
    await flush();
    const shaderTab = [...document.querySelectorAll<HTMLElement>('[role="tab"]')].find((t) => t.textContent === "光影");
    if (shaderTab === undefined) throw new Error("找不到光影标签");
    act(() => shaderTab.click());
    await flush();
    expect([lastSearch().resourceTypes, lastSearch().categories]).toEqual([["shader"], []]);
  });

  it("「更多」展开全部分类并可同时选几个；收起后选中的仍在那一排，「清除分类」一次清掉；CurseForge 没有对应分类时说明行写出是哪几个", async () => {
    pages = (args) => {
      const unmapped = (args.categories as string[]).filter((c) => c === "decoration" || c === "cursed");
      return result([entry("A")], { total: 1, skipped: unmapped.length === 0 ? [] : [{ platform: "curseforge", reason: "category_unmapped", categories: unmapped }] });
    };
    vi.stubGlobal("innerWidth", 1200);
    await mount({ page: "discover", kind: "mod" });
    const chipsOf = (label: string) => {
      const group = [...document.querySelectorAll(`[role="group"][aria-label="${label}"]`)].find((g) => g.closest("[inert]") === null);
      if (group === undefined) throw new Error(`找不到分类组 ${label}`);
      return [...group.querySelectorAll<HTMLButtonElement>("button[aria-pressed]")].filter((b) => b.closest("[inert]") === null);
    };
    const pressed = (label: string) => chipsOf(label).filter((b) => b.getAttribute("aria-pressed") === "true").map(labelOf);
    const toggle = buttonByText("更多");
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(chipsOf("热门分类")).toHaveLength(7);

    act(() => toggle.click());
    await flush();
    expect([toggle.getAttribute("aria-expanded"), labelOf(toggle)]).toEqual(["true", "收起"]);
    expect(chipsOf("全部分类").map(labelOf).slice(0, 9)).toEqual(["优化", "科技", "魔法", "冒险", "装饰", "实用", "世界生成", "食物", "装备"]);
    expect(chipsOf("全部分类")).toHaveLength(19);
    act(() => buttonByText("食物").click());
    await flush();
    act(() => buttonByText("科技").click());
    await flush();
    expect(lastSearch().categories).toEqual(["technology", "food"]);

    // 收起：展开键还是同一个按钮，选中的「食物」接在热门分类后面
    act(() => toggle.click());
    await flush();
    expect(labelOf(toggle)).toBe("更多");
    expect(chipsOf("热门分类").map(labelOf)).toEqual(["优化", "科技", "魔法", "冒险", "装饰", "实用", "世界生成", "食物"]);
    expect(pressed("热门分类")).toEqual(["科技", "食物"]);

    act(() => buttonByText("装饰").click());
    await flush();
    expect(lastSearch().categories).toEqual(["technology", "decoration", "food"]);
    expect(liveText()).toContain("仅 Modrinth（CurseForge 无「装饰」分类）");

    // 点掉接在后面的那枚：它从这一排撤下，焦点交给展开键
    act(() => buttonByText("食物").click());
    await flush();
    expect(chipsOf("热门分类")).toHaveLength(7);
    expect(document.activeElement).toBe(toggle);

    // 回到不带分类的条件：进页时搜过，直接用缓存
    act(() => buttonByText("清除分类").click());
    await flush();
    expect(pressed("热门分类")).toEqual([]);
    expect(liveText()).not.toContain("仅 Modrinth");
    expect(document.activeElement).toBe(toggle);
  });

  it("compact 档收起时只放五枚热门分类；展开后选中没排进来的「实用」，收起后接在后面，点掉时撤下并把焦点交给展开键", async () => {
    vi.stubGlobal("innerWidth", 1024);
    await mount({ page: "discover", kind: "mod" });
    const chips = () => [...document.querySelectorAll<HTMLButtonElement>('[role="group"][aria-label="热门分类"] button[aria-pressed]')].filter((b) => b.closest("[inert]") === null).map(labelOf);
    expect(chips()).toEqual(["优化", "科技", "魔法", "冒险", "装饰"]);
    const toggle = buttonByText("更多");
    act(() => toggle.click());
    await flush();
    act(() => buttonByText("实用").click());
    await flush();
    act(() => toggle.click());
    await flush();
    expect(chips()).toEqual(["优化", "科技", "魔法", "冒险", "装饰", "实用"]);
    act(() => buttonByText("实用").click());
    await flush();
    expect(chips()).toEqual(["优化", "科技", "魔法", "冒险", "装饰"]);
    expect(lastSearch().categories).toEqual(["utility"]);
    expect(document.activeElement).toBe(toggle);
  });

  it("页面以「发现」命名：头图里没有口号，标题只留给读屏", async () => {
    await mount();
    const title = document.querySelector("h1");
    if (title === null) throw new Error("找不到页面标题");
    expect([title.textContent, title.className]).toEqual(["发现", "sk-sr-only"]);
    expect(document.querySelector(`[aria-labelledby="${title.id}"]`)?.contains(searchInput())).toBe(true);
  });

  it("资源包与光影展开后按组列出：资源包分风格、内容、分辨率，光影分风格、特性、性能；换类型时保留新类型也有的分类", async () => {
    await mount({ page: "discover", kind: "resourcepack" });
    const more = buttonByText("更多");
    act(() => more.focus());
    act(() => more.click());
    await flush();
    const groups = () => [...document.querySelectorAll('[role="group"]')].filter((g) => g.closest("[inert]") === null).map((g) => g.getAttribute("aria-label"));
    expect(groups()).toEqual(expect.arrayContaining(["风格", "内容", "分辨率"]));
    // 展开键换到最后一排的末尾，焦点跟着过去
    const less = document.activeElement;
    if (!(less instanceof HTMLButtonElement)) throw new Error("焦点不在按钮上");
    expect([labelOf(less), less.closest('[role="group"]')?.getAttribute("aria-label")]).toEqual(["收起", "分辨率"]);
    act(() => buttonByText("64x").click());
    await flush();
    act(() => buttonByText("写实").click());
    await flush();
    expect(lastSearch().categories).toEqual(["realistic", "64x"]);
    const shaderTab = [...document.querySelectorAll<HTMLElement>('[role="tab"]')].find((t) => t.textContent === "光影");
    if (shaderTab === undefined) throw new Error("找不到光影标签");
    act(() => shaderTab.click());
    await flush();
    expect(groups()).toEqual(expect.arrayContaining(["风格", "特性", "性能"]));
    expect(groups()).not.toContain("分辨率");
    expect([lastSearch().resourceTypes, lastSearch().categories]).toEqual([["shader"], ["realistic"]]);
    expect(nav.route).toEqual({ page: "discover", kind: "shader" });
  });

  it("资源包收起后、下面几排还没淡完就再展开：焦点落在被拉回的最后一排的展开键上，不掉回页面开头", async () => {
    await mount({ page: "discover", kind: "resourcepack" });
    const focusedToggle = () => {
      const el = document.activeElement;
      if (!(el instanceof HTMLButtonElement)) throw new Error("焦点不在按钮上");
      return { label: labelOf(el), row: el.closest('[role="group"]')?.getAttribute("aria-label"), leaving: el.closest("[inert]") !== null };
    };
    act(() => buttonByText("更多").focus());
    act(() => buttonByText("更多").click());
    await flush();
    expect(focusedToggle()).toEqual({ label: "收起", row: "分辨率", leaving: false });
    // 收起：下面几排开始淡出（jsdom 不出帧，一直停在退场中），展开键换到第一排
    act(() => (document.activeElement as HTMLButtonElement).click());
    expect(focusedToggle()).toEqual({ label: "更多", row: "热门分类", leaving: false });
    // 再展开：退场中的几排被拉回、节点没有重挂，焦点要交给最后一排原来那个展开键
    act(() => (document.activeElement as HTMLButtonElement).click());
    await flush();
    expect(focusedToggle()).toEqual({ label: "收起", row: "分辨率", leaving: false });
  });

  it("换类型时新面板从所选标签在标签条上的那一侧横移淡入：往右换从右边来，往左换从左边来", async () => {
    await mount();
    const kindTab = (label: string) => {
      const el = [...document.querySelectorAll<HTMLElement>('[role="tab"]')].find((t) => t.textContent === label);
      if (el === undefined) throw new Error(`找不到 ${label} 标签`);
      return el;
    };
    const panel = () => {
      const found = [...document.querySelectorAll<HTMLElement>('[role="tabpanel"]')];
      if (found.length !== 1) throw new Error(`应只有一个类型面板，实际有 ${found.length} 个`);
      return found[0];
    };
    // 光影排在全部右边隔了三格，Mod 排在光影左边：方向只看先后，不看隔了几格
    act(() => kindTab("光影").click());
    await flush();
    expect([panel().id.endsWith("-panel-shader"), panel().style.opacity, panel().style.transform]).toEqual([true, "0", "translateX(8px)"]);
    act(() => kindTab("Mod").click());
    await flush();
    expect([panel().id.endsWith("-panel-mod"), panel().style.opacity, panel().style.transform]).toEqual([true, "0", "translateX(-8px)"]);
  });

  it("热门分类每枚都留着对勾位：选中与取消只换对勾的显隐与按钮底色，胶囊不变宽", async () => {
    vi.stubGlobal("innerWidth", 1200);
    await mount();
    const chips = () => [...document.querySelectorAll<HTMLButtonElement>('[role="group"][aria-label="热门分类"] button[aria-pressed]')];
    const glyphs = () => chips().map((b) => b.querySelector('[data-glyph="check"]') !== null);
    const ALL = [true, true, true, true, true, true, true];
    expect(glyphs()).toEqual(ALL);
    act(() => buttonByText("优化").click());
    await flush();
    expect(chips().filter((b) => b.getAttribute("aria-pressed") === "true").map((b) => b.textContent)).toEqual(["优化"]);
    expect(glyphs()).toEqual(ALL);
  });

  it("筛选条件数是叠在按钮右上角的角标，不在按钮文字后面占宽度", async () => {
    await mount({ page: "discover", kind: "mod", forInstance: "生存" });
    const filter = document.querySelector('button[aria-label="筛选，2 个条件生效"]');
    if (filter === null) throw new Error("找不到带条件数的筛选按钮");
    const badge = [...filter.querySelectorAll("span")].find((el) => el.className.split(" ").some((c) => c.includes("filterBadge")));
    expect(badge?.textContent).toBe("2");
  });

  // 面板 portal 在文档末尾：焦点不进面板的话 Tab 从筛选按钮走到排序下拉，面板一直开着，键盘到不了里面的条件
  it("打开筛选浮层：面板可见之后焦点进入面板容器，隐藏时一次也不聚焦；Esc 关闭后焦点回到筛选按钮", async () => {
    await mount();
    const filter = document.querySelector<HTMLButtonElement>('button[aria-label="筛选"]');
    if (filter === null) throw new Error("找不到筛选按钮");
    act(() => filter.focus());
    const calls = refuseHiddenFocus();
    act(() => filter.click());
    await flush();
    const panel = document.querySelector<HTMLElement>('[role="dialog"][aria-label="筛选条件"]');
    if (panel === null) throw new Error("筛选浮层没有打开");
    expect(calls.map((c) => [c.target, c.hidden])).toEqual([[panel, false]]);
    expect(document.activeElement).toBe(panel);
    keydown(panel, "Escape");
    expect(filter.getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(filter);
  });

  it("筛选按钮向读屏说明它弹出对话框：开着时指向面板，关上后不再指向", async () => {
    await mount();
    const filter = document.querySelector<HTMLButtonElement>('button[aria-label="筛选"]');
    if (filter === null) throw new Error("找不到筛选按钮");
    expect([filter.getAttribute("aria-haspopup"), filter.getAttribute("aria-expanded"), filter.getAttribute("aria-controls")]).toEqual(["dialog", "false", null]);
    act(() => filter.click());
    await flush();
    const panel = document.querySelector<HTMLElement>('[role="dialog"][aria-label="筛选条件"]');
    if (panel === null) throw new Error("筛选浮层没有打开");
    expect(panel.id).not.toBe("");
    expect([filter.getAttribute("aria-expanded"), filter.getAttribute("aria-controls")]).toEqual(["true", panel.id]);
    keydown(panel, "Escape");
    expect([filter.getAttribute("aria-expanded"), filter.getAttribute("aria-controls")]).toEqual(["false", null]);
  });

  it("筛选浮层的宽度上限放到窗口内：不受浮层默认 360 的上限，加载器一行排满五项时最后一项不被面板裁掉", async () => {
    await mount({ page: "discover", kind: "mod" });
    const filter = document.querySelector<HTMLButtonElement>('button[aria-label="筛选"]');
    if (filter === null) throw new Error("找不到筛选按钮");
    act(() => filter.click());
    await flush();
    const panel = document.querySelector<HTMLElement>('[role="dialog"][aria-label="筛选条件"]');
    if (panel === null) throw new Error("筛选浮层没有打开");
    expect([...panel.querySelectorAll('[role="radiogroup"][aria-label="加载器"] [role="radio"]')].map((item) => item.textContent)).toEqual(["不限", "Fabric", "Forge", "NeoForge", "Quilt"]);
    expect(panel.getAttribute("data-max-width")).toBe("window");
  });

  /** 触发器里叠着撑宽的候选文案（不进文字内容）。 */
  const reserved = (label: string) => {
    const trigger = document.querySelector(`button[role="combobox"][aria-label="${label}"]`);
    if (trigger === null) throw new Error(`找不到下拉 ${label}`);
    return [...trigger.querySelectorAll("[data-label]")].map((el) => el.getAttribute("data-label")).sort();
  };

  it("排序下拉按最长的选项预留宽度，换选中项时不挤动同排；适配实例下拉由样式定宽、不放候选；筛选浮层里撑满的版本下拉不预留", async () => {
    await mount({ page: "discover", kind: "mod", forInstance: "生存" });
    expect(reserved("适配实例")).toEqual([]);
    expect(reserved("排序")).toEqual(["选择", "相关度", "下载量", "关注数", "最新发布", "最近更新"].sort());

    const filter = document.querySelector<HTMLButtonElement>('button[aria-label="筛选，2 个条件生效"]');
    if (filter === null) throw new Error("找不到带条件数的筛选按钮");
    act(() => filter.click());
    await flush();
    expect(reserved("游戏版本")).toEqual([]);
  });

  it("实例列表晚到、带着很长的实例名：适配实例触发器不按实例名撑宽，选项照常列出", async () => {
    const list = deferred<unknown>();
    ipc.overrides.set("list_instances", () => list.promise);
    await mount();
    const trigger = document.querySelector<HTMLButtonElement>('button[role="combobox"][aria-label="适配实例"]');
    if (trigger === null) throw new Error("找不到适配实例下拉");
    const before = { className: trigger.className, text: trigger.textContent, reserved: reserved("适配实例") };
    expect(before.className).toContain("fitSelect");
    expect(before.text).toBe("适配：不限");

    const long = "一个名字相当长的大型科技整合包实例";
    await act(async () => {
      list.resolve([instanceDto(long, { loaders: [{ kind: "fabric", version: "0.16.5" }] }), instanceDto("生存")]);
      await settle();
    });
    // 同一个触发器、同样的类名与文字、没有多出撑宽的候选：宽度只由 .fitSelect 定
    expect(document.querySelector('button[role="combobox"][aria-label="适配实例"]')).toBe(trigger);
    expect({ className: trigger.className, text: trigger.textContent, reserved: reserved("适配实例") }).toEqual(before);
    expect(before.reserved).toEqual([]);

    act(() => trigger.click());
    await flush();
    const options = [...document.querySelectorAll('[role="option"]')].map((o) => o.querySelector("span span")?.textContent);
    expect(options).toEqual(["适配：不限", `适配：${long}`, "适配：生存"]);
  });

  // 「适配：」加 32 个汉字的实例名约 490px：留在浮层默认的 360 里，触发器省略掉的全名在列表里也看不全
  it("适配实例的弹出列表放开浮层的宽度上限、显示全名；排序下拉的列表照旧", async () => {
    await mount({ page: "discover", kind: "mod", forInstance: "生存" });
    /** 点开指定的下拉，返回当前（未在退场的）列表所在的浮层面板。 */
    const openPanel = async (label: string) => {
      const trigger = document.querySelector<HTMLButtonElement>(`button[role="combobox"][aria-label="${label}"]`);
      if (trigger === null) throw new Error(`找不到下拉 ${label}`);
      act(() => trigger.click());
      await flush();
      const list = document.querySelector<HTMLElement>('[data-side]:not([data-exiting]) [role="listbox"]');
      const panel = list === null ? null : list.closest<HTMLElement>("[data-side]");
      if (panel === null) throw new Error(`${label} 没有打开列表`);
      return { trigger, panel };
    };
    const fit = await openPanel("适配实例");
    expect(fit.panel.getAttribute("data-max-width")).toBe("window");
    act(() => fit.trigger.click());
    await flush();

    const sort = await openPanel("排序");
    expect(sort.panel.querySelector('[role="option"]')?.textContent).toBe("相关度");
    expect(sort.panel.hasAttribute("data-max-width")).toBe(false);
  });

  it("「已装入」一条 installed_sources 取齐全部实例的已装来源，不逐个读 Mod 列表", async () => {
    await mount();
    expect(callsOf(ipc, "installed_sources")).toEqual([{}]);
    expect(callsOf(ipc, "list_mods")).toEqual([]);
    expect(card("资源 A").textContent).toContain("已安装到 1 个实例");
    expect(card("资源 B").textContent).not.toContain("已装入");
  });

  it("「已装入」只数可用实例里装着同平台同工程的：读不出的、列表外的、别的平台的都不算", async () => {
    const ids = ["甲", "乙", "丙", "丁", "戊"];
    bootOverrides(ipc, { instances: ids.map((id) => instanceDto(id, { loaders: [{ kind: "fabric", version: "0.16.5" }] })), config: configDto({ selected_version: "甲" }) });
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    ipc.overrides.set("installed_sources", () => [
      sourcesOf("丁", ["A", "B"]),
      sourcesOf("丙", []),
      { status: "error", version_id: "乙", error: { code: "config_invalid", message: "卷宗不是合法的 JSON" } },
      { status: "ready", version_id: "戊", sources: [{ platform: "curseforge", project_id: "A" }] },
      sourcesOf("甲", ["A"]),
      sourcesOf("盘上还有但列表里没有", ["A", "B"]),
    ]);
    await mount();
    expect(card("资源 A").textContent).toContain("已安装到 2 个实例");
    expect(card("资源 B").textContent).toContain("已安装到 1 个实例");
    expect(warn.mock.calls.map((c) => c[0])).toContain("「乙」的已装 Mod 来源读不出来，发现页的「已安装到」不计这个实例");
  });

  it("移除 Mod 后已装来源失效重取，「已装入」随之更新", async () => {
    let installed = ["A"];
    ipc.overrides.set("installed_sources", () => [sourcesOf("创造", []), sourcesOf("生存", installed)]);
    ipc.overrides.set("remove_mod", () => {
      installed = [];
      return null;
    });
    await mount();
    expect(installedTag("资源 A")?.textContent).toBe("已安装到 1 个实例");
    await act(async () => {
      await launcher.actions.removeMod("生存", "A.jar", "资源 A");
      await settle();
    });
    expect(callsOf(ipc, "installed_sources")).toHaveLength(2);
    expect(installedTag("资源 A")).toBeNull();
  });

  it.each([
    ["never", "scale(0.8)"],
    ["always", null],
  ] as const)("「已装入」晚于结果卡到达时弹出（减少动画：%s）：按有尺寸的小标记从 0.8 弹出，减少动画时只淡入", async (reduced, transform) => {
    const sources = deferred<InstanceSources[]>();
    ipc.overrides.set("installed_sources", () => sources.promise);
    await mount({ page: "discover" }, reduced);
    expect(installedTag("资源 A")).toBeNull();
    await act(async () => {
      sources.resolve([sourcesOf("创造", []), sourcesOf("生存", ["A"])]);
      await settle();
    });
    const tag = installedTag("资源 A");
    if (!(tag instanceof HTMLElement)) throw new Error("「已装入」标签没有出现");
    // 假定时器下帧循环不走：标签停在入场的起点
    expect(tag.style.opacity).toBe("0");
    expect(tag.style.transform === "" || tag.style.transform === "none" ? null : tag.style.transform).toBe(transform);
  });

  it("结果里一个 Mod 都没有时不读已装来源", async () => {
    pages = () => result([entry("R", { title: "材质", resource_type: "resource_pack", loaders: [] }), entry("P", { title: "整合包", resource_type: "modpack" })]);
    await mount();
    expect(cardTitles()).toEqual(["材质，查看详情", "整合包，查看详情"]);
    expect(callsOf(ipc, "installed_sources")).toEqual([]);
  });

  it("滚到底部附近按游标接下一页，同一工程只留先到的一张，到底后提示", async () => {
    await mount();
    const near = observers.find((o) => o.options !== undefined && o.options.rootMargin === "0px 0px 600px 0px" && o.targets.length > 0);
    if (near === undefined) throw new Error("没有观察列表尾");
    await act(async () => {
      near.callback([{ isIntersecting: true, target: near.targets[0] } as unknown as IntersectionObserverEntry], {} as IntersectionObserver);
      await settle();
    });
    expect(searchCalls()).toHaveLength(2);
    expect(lastSearch().cursor).toEqual(CURSOR);
    expect(cardTitles()).toEqual(["资源 A，查看详情", "资源 B，查看详情", "资源 C，查看详情"]);
    expect(document.body.textContent).toContain("已显示全部结果");
    // 翻页接上来的卡各自淡入，首页的卡随结果区整块出现、不再逐张动
    const fresh = (title: string) => card(title).className.split(" ").some((c) => c.includes("fresh"));
    expect(["资源 A", "资源 B", "资源 C"].map(fresh)).toEqual([false, false, true]);
  });
});

/** 结果区的加载占位层（Loadable 的骨架层）。结果到了之后结果区不再 aria-busy，正在淡出的旧骨架层不算。 */
const skeletonLayers = () => [...document.querySelectorAll<HTMLElement>('section[aria-label="搜索资源"] [aria-busy="true"] > [aria-hidden="true"]')];

/** 骨架层里网格的格子：骨架卡与空着的同高格子。 */
function skeletonCells(layer: Element): Element[] {
  const grid = layer.firstElementChild;
  if (grid === null) throw new Error("骨架层里没有网格");
  return [...grid.children];
}

const isSlot = (cell: Element) => cell.className.split(" ").some((c) => c.includes("skeletonSlot"));

/** 看得见的骨架卡数：等待期（data-pending）占着位但看不见的不算，空着的格子不算。 */
const skeletonCards = () =>
  skeletonLayers()
    .filter((layer) => !layer.hasAttribute("data-pending"))
    .flatMap(skeletonCells)
    .filter((cell) => !isSlot(cell)).length;

/** 等待期看不见、只占位的骨架格子数：换条件时结果区靠它保住一整页的高度。 */
const pendingCells = () =>
  skeletonLayers()
    .filter((layer) => layer.hasAttribute("data-pending"))
    .flatMap(skeletonCells).length;

/** jsdom 的窗口宽 1024，外壳按 compact 档：骨架画 2 列 × 4 行。 */
const DRAWN_SKELETONS = SKELETON_CARDS.compact;

/** CSS 模块的类名（_name_hash）还原成样式表里的名字；没有类名为 null。 */
function moduleClass(el: Element): string | null {
  const raw = el.getAttribute("class");
  if (raw === null) return null;
  const m = /(?:^|\s)_([A-Za-z]+)_/.exec(raw);
  return m === null ? null : m[1];
}

/** 一张卡（结果卡或骨架卡）的版式：有没有色带与压在下沿的图标，正文由哪几行组成。 */
function cardShape(el: Element): { band: boolean; icon: boolean; rows: (string | null)[] } {
  const all = [...el.querySelectorAll("*")];
  const body = all.find((node) => moduleClass(node) === "cardBody");
  if (body === undefined) throw new Error("卡里没有正文");
  return {
    band: all.some((node) => moduleClass(node) === "band"),
    icon: all.some((node) => moduleClass(node) === "cardIcon"),
    rows: [...body.children].map(moduleClass),
  };
}

describe("发现页：加载态的时机", () => {
  const advance = (ms: number) =>
    act(async () => {
      await vi.advanceTimersByTimeAsync(ms);
    });

  it("300 ms 内返回的搜索不出骨架；超过 300 ms 才出，出现后至少停留 300 ms", async () => {
    pages = () => new Promise<SearchResultDto>((resolve) => setTimeout(() => resolve(result([entry("A")])), 280)) as never;
    await mount();
    await advance(279);
    expect(skeletonCards()).toBe(0);
    // 等待期照常占住一整页结果的位置，只是看不见：结果区不是先 0 高、数据一到再撑开
    expect(pendingCells()).toBe(PAGE_SIZE);
    await advance(1);
    await flush();
    expect(cardTitles()).toEqual(["资源 A，查看详情"]);
    expect(skeletonCards()).toBe(0);
    expect(pendingCells()).toBe(0);

    // 换个关键词：这次 320 ms 才返回，骨架在 300 ms 出现，数据到了也要停满 300 ms
    pages = () => new Promise<SearchResultDto>((resolve) => setTimeout(() => resolve(result([entry("B")])), 320)) as never;
    typeInto(searchInput(), "慢");
    act(() => searchInput().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })));
    await flush();
    // 旧结果撤下的同一帧（让出位置、带 inert 淡出），看不见的占位接住整页的高度：结果区不塌，往下滚过的位置不被夹回
    expect([...document.querySelectorAll('[role="button"][aria-label$="，查看详情"]')].filter((el) => el.closest("[inert]") === null)).toEqual([]);
    expect(pendingCells()).toBe(PAGE_SIZE);
    await advance(299);
    expect(skeletonCards()).toBe(0);
    await advance(1);
    // 骨架只画头一屏，其余格子空着占位
    expect(skeletonCards()).toBe(DRAWN_SKELETONS);
    expect(skeletonLayers().flatMap(skeletonCells)).toHaveLength(PAGE_SIZE);
    await advance(20);
    await flush();
    expect(skeletonCards()).toBe(DRAWN_SKELETONS);
    await advance(280);
    await flush();
    expect(skeletonCards()).toBe(0);
    expect(cardTitles()).toEqual(["资源 B，查看详情"]);
  });

  it("骨架卡与结果卡逐行对齐：色带、压在下沿的图标、正文各行用同一套内边距与行高", async () => {
    pages = () => new Promise<SearchResultDto>((resolve) => setTimeout(() => resolve(result([entry("A")])), 400)) as never;
    await mount();
    await advance(300);
    const skeleton = skeletonLayers()
      .flatMap(skeletonCells)
      .find((cell) => !isSlot(cell));
    if (skeleton === undefined) throw new Error("骨架没有画出来");
    await advance(300);
    await flush();
    const real = card("资源 A");
    expect(cardShape(skeleton)).toEqual({ band: true, icon: true, rows: ["cardName", "cardAuthor", "skeletonSummary", "cardFoot"] });
    expect(cardShape(real)).toEqual({ band: true, icon: true, rows: ["cardName", "cardAuthor", "cardSummary", "cardFoot"] });
  });

  it("首页请求 10 s 还没回来，说明行的「搜索中…」原位换成「比平时慢」；20 s 按超时呈现可重试", async () => {
    pages = () => new Promise<SearchResultDto>(() => {}) as never;
    await mount();
    // 计数槽从一开始就按候选里最宽的那条留宽：换成慢提示时，后面的条件片段不被挤动
    expect(infoSlot()?.candidates).toEqual(expect.arrayContaining(["搜索中…", SLOW_HINT]));
    await advance(9_999);
    expect(infoCount()).toBe("搜索中…");
    expect(liveText()).not.toContain(SLOW_HINT);
    await advance(1);
    expect(infoCount()).toBe(SLOW_HINT);
    // 只在说明行里说这一次：不再另起一行排在整页骨架下面
    expect(liveText().split(SLOW_HINT)).toHaveLength(2);
    await advance(9_999);
    expect(document.body.textContent).not.toContain("请求超时");
    await advance(1);
    expect(document.body.textContent).toContain("请求超时");
    expect(document.body.textContent).toContain("资源平台 20 秒内未响应。");
  });

  it("超时后点重试：重新开始一轮加载，超时说明立即收起；新一轮照样 10 s 提示慢、20 s 超时", async () => {
    let call = 0;
    pages = () => {
      call += 1;
      // 第一次一直不回；重试那次 25 s 才回，足够再超时一次
      if (call === 1) return new Promise<SearchResultDto>(() => {}) as never;
      return new Promise<SearchResultDto>((resolve) => setTimeout(() => resolve(result([entry("A")])), 25_000)) as never;
    };
    await mount();
    // 分两步走到 20 s：慢提示在 10 s 那一刻渲染出来，超时接在它后面计
    await advance(10_000);
    await advance(10_000);
    expect(document.body.textContent).toContain("请求超时");

    act(() => buttonByText("重试").click());
    await flush();
    expect(searchCalls()).toHaveLength(2);
    expect(liveText()).not.toContain("请求超时");
    expect(infoCount()).toBe("搜索中…");
    await advance(9_999);
    expect(infoCount()).toBe("搜索中…");
    await advance(1);
    expect(infoCount()).toBe(SLOW_HINT);
    await advance(9_999);
    expect(liveText()).not.toContain("请求超时");
    await advance(1);
    expect(liveText()).toContain("请求超时");
    // 超时之后结果才到：照常换成结果
    await advance(5_000);
    await flush();
    expect(cardTitles()).toEqual(["资源 A，查看详情"]);
    expect(document.body.textContent).not.toContain("请求超时");
  });

  it("超时后结果晚到；之后同一组条件的首页缓存丢了、再从头加载：重新计时，不直接显示超时", async () => {
    let first = true;
    pages = (args) => {
      if (args.query === "换一个") return result([entry("B")]);
      if (first) {
        first = false;
        return new Promise<SearchResultDto>((resolve) => setTimeout(() => resolve(result([entry("A")])), 25_000)) as never;
      }
      return new Promise<SearchResultDto>(() => {}) as never;
    };
    await mount();
    await advance(10_000);
    await advance(10_000);
    expect(document.body.textContent).toContain("请求超时");
    await advance(5_000);
    await flush();
    expect(cardTitles()).toEqual(["资源 A，查看详情"]);

    // 换个关键词后断网再恢复：没人在看的首页缓存随之丢弃
    typeInto(searchInput(), "换一个");
    act(() => searchInput().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })));
    await flush();
    expect(cardTitles()).toEqual(["资源 B，查看详情"]);
    online = false;
    act(() => {
      window.dispatchEvent(new Event("offline"));
    });
    online = true;
    await act(async () => {
      window.dispatchEvent(new Event("online"));
      await settle();
    });

    // 回到最初的条件：这是新的一次请求，刚开始加载
    const before = searchCalls().length;
    typeInto(searchInput(), "");
    await flush();
    expect(searchCalls()).toHaveLength(before + 1);
    expect(infoCount()).toBe("搜索中…");
    expect(document.body.textContent).not.toContain("请求超时");
    // 分两步走：慢提示在 10 s 那一刻渲染出来，超时接在它后面计
    await advance(10_000);
    expect(infoCount()).toBe(SLOW_HINT);
    await advance(9_999);
    expect(document.body.textContent).not.toContain("请求超时");
    await advance(1);
    expect(document.body.textContent).toContain("请求超时");
  });

  it("超时后断网再恢复联网：恢复时重发的首页请求从头计时，不沿用上一次的超时", async () => {
    let call = 0;
    pages = () => {
      call += 1;
      // 第一次一直不回；恢复联网重发的那次 25 s 才回
      if (call === 1) return new Promise<SearchResultDto>(() => {}) as never;
      return new Promise<SearchResultDto>((resolve) => setTimeout(() => resolve(result([entry("A")])), 25_000)) as never;
    };
    await mount();
    await advance(10_000);
    await advance(10_000);
    expect(document.body.textContent).toContain("请求超时");

    online = false;
    act(() => {
      window.dispatchEvent(new Event("offline"));
    });
    online = true;
    await act(async () => {
      window.dispatchEvent(new Event("online"));
      await settle();
    });
    expect(searchCalls()).toHaveLength(2);
    expect(document.body.textContent).not.toContain("请求超时");
    expect(infoCount()).toBe("搜索中…");
    await advance(300);
    expect(skeletonCards()).toBe(DRAWN_SKELETONS);
    await advance(9_700);
    expect(infoCount()).toBe(SLOW_HINT);
    await advance(9_999);
    expect(document.body.textContent).not.toContain("请求超时");
    await advance(1);
    expect(document.body.textContent).toContain("请求超时");
    await advance(5_000);
    await flush();
    expect(cardTitles()).toEqual(["资源 A，查看详情"]);
  });

  // 慢提示与超时说的是眼前这次请求：加载中途换了条件，两者一起按新请求从头计时，不会一个重来一个不重来；
  // 骨架一直在，不因换了请求再多等一个出现延迟
  it("首页加载中途换关键词：慢提示与超时按新请求从头计时", async () => {
    pages = () => new Promise<SearchResultDto>(() => {}) as never;
    await mount();
    await advance(10_000);
    expect(infoCount()).toBe(SLOW_HINT);
    await advance(2_000);
    typeInto(searchInput(), "换一个");
    act(() => searchInput().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })));
    await flush();
    expect(searchCalls()).toHaveLength(2);
    expect(infoCount()).toBe("搜索中…");
    expect(skeletonCards()).toBe(DRAWN_SKELETONS);
    // 旧请求本该超时的时刻（开始后 20 s）过去了，新请求才等了 8 s
    await advance(8_000);
    expect(document.body.textContent).not.toContain("请求超时");
    await advance(1_999);
    expect(infoCount()).toBe("搜索中…");
    // 分两步走到新请求的 20 s：慢提示在 10 s 那一刻渲染出来，超时接在它后面计
    await advance(1);
    expect(infoCount()).toBe(SLOW_HINT);
    await advance(9_999);
    expect(document.body.textContent).not.toContain("请求超时");
    await advance(1);
    expect(document.body.textContent).toContain("请求超时");
  });

  it("下一页 300 ms 还没回来才在列表尾出加载行，10 s 还没回来才写「比平时慢」，回来后收起", async () => {
    let resolveNext: ((r: SearchResultDto) => void) | undefined;
    pages = (args) =>
      args.cursor === null
        ? result([entry("A"), entry("B")], { total: 57, next_cursor: CURSOR })
        : (new Promise<SearchResultDto>((resolve) => {
            resolveNext = resolve;
          }) as never);
    await mount();
    const near = observers.find((o) => o.options !== undefined && o.options.rootMargin === "0px 0px 600px 0px" && o.targets.length > 0);
    if (near === undefined) throw new Error("没有观察列表尾");
    await act(async () => {
      near.callback([{ isIntersecting: true, target: near.targets[0] } as unknown as IntersectionObserverEntry], {} as IntersectionObserver);
      await settle();
    });
    expect(searchCalls()).toHaveLength(2);
    const section = document.querySelector('section[aria-label="搜索资源"]');
    if (section === null) throw new Error("找不到结果区");
    // 说明行写的是总数，「搜索中…」只可能来自列表尾的加载行
    const foot = () => liveText(section);
    // 与首页骨架同一口径：300 ms 内回来的下一页不出加载行，列表尾不一闪
    await advance(299);
    expect(foot()).not.toContain("搜索中…");
    await advance(1);
    expect(foot()).toContain("搜索中…");
    await advance(9_699);
    expect(foot()).not.toContain("比平时慢一些");
    await advance(1);
    expect(foot()).toContain("比平时慢一些");
    const finish = resolveNext;
    if (finish === undefined) throw new Error("下一页请求没有发出");
    await act(async () => {
      finish(result([entry("C")], { total: 57, next_cursor: null }));
      await settle();
    });
    expect(foot()).not.toContain("比平时慢一些");
    expect(foot()).toContain("已显示全部结果");
    expect(cardTitles()).toEqual(["资源 A，查看详情", "资源 B，查看详情", "资源 C，查看详情"]);
  });
});

describe("发现页：换一组条件时回到结果区顶", () => {
  /** 结果区顶边在滚动内容里的位置。 */
  const RESULTS_TOP = 400;
  /** 滚动容器的视口在窗口里的位置。 */
  const VIEW_TOP = 40;
  /** 滚回之后的滚动位置：1px 高的哨兵整个出了顶边再多 1px，吸顶的工具条保持吸住（见 hooks.test.ts）。 */
  const REVEALED = RESULTS_TOP + 2;

  const rectAt = (top: number) => ({ left: 0, top, width: 1000, height: 1, x: 0, y: top, right: 1000, bottom: top + 1, toJSON: () => null }) as DOMRect;

  /**
   * jsdom 不做布局：把页面滚动容器摆成已滚到 scrollTop，结果区顶边的哨兵随滚动位置移动。返回读当前滚动位置的函数。
   * onWrite：每次写滚动位置时调用，用来记下写的那一刻界面处在哪一步。
   */
  function scrolledTo(scrollTop: number, onWrite?: () => void): () => number {
    const sentinel = document.querySelector<HTMLElement>('section[aria-label="搜索资源"] > [aria-hidden="true"]');
    if (sentinel === null) throw new Error("找不到结果区顶边的哨兵");
    let scroller = sentinel.parentElement;
    while (scroller !== null && scroller.style.overflowY !== "auto") scroller = scroller.parentElement;
    if (scroller === null) throw new Error("找不到页面滚动容器");
    let top = scrollTop;
    Object.defineProperty(scroller, "scrollTop", {
      configurable: true,
      get: () => top,
      set: (value: number) => {
        top = value;
        onWrite?.();
      },
    });
    scroller.getBoundingClientRect = () => rectAt(VIEW_TOP);
    sentinel.getBoundingClientRect = () => rectAt(VIEW_TOP + RESULTS_TOP - top);
    return () => top;
  }

  const tab = (label: string) => {
    const el = [...document.querySelectorAll<HTMLElement>('[role="tab"]')].find((t) => t.textContent === label);
    if (el === undefined) throw new Error(`找不到 ${label} 标签`);
    return el;
  };

  it("已经往下滚过结果区顶边时点热门分类：瞬时滚回结果区顶，新结果从头看起", async () => {
    await mount();
    const scrollTop = scrolledTo(1500);
    act(() => buttonByText("优化").click());
    await flush();
    expect(lastSearch().categories).toEqual(["optimization"]);
    expect(scrollTop()).toBe(REVEALED);
  });

  it("吸顶时切类型：同样滚回结果区顶，吸顶的工具条停在原处；先滚再提交，标签指示块不按滚动差纵向飞", async () => {
    await mount();
    const selected = () => {
      const el = document.querySelector('[role="tab"][aria-selected="true"]');
      return el === null ? null : el.textContent;
    };
    // 每次写滚动位置的那一刻，标签条上选中的是哪一个
    const selectedAtWrite: (string | null)[] = [];
    const scrollTop = scrolledTo(2200, () => selectedAtWrite.push(selected()));
    act(() => tab("光影").click());
    await flush();
    expect(lastSearch().resourceTypes).toEqual(["shader"]);
    expect(scrollTop()).toBe(REVEALED);
    // 只写了一次，写的时候选中的还是旧标签：滚动发生在提交之前，指示块的布局动画前后两次快照都量在滚回之后的位置上
    expect(selectedAtWrite).toEqual(["全部"]);
  });

  it("关键词在防抖之后才生效：生效那一刻才滚回，输入期间不动", async () => {
    await mount();
    const scrollTop = scrolledTo(1500);
    typeInto(searchInput(), "钠");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(299);
    });
    expect(scrollTop()).toBe(1500);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    await flush();
    expect(lastSearch().query).toBe("钠");
    expect(scrollTop()).toBe(REVEALED);
  });

  it("结果区顶边还在视口里时换条件不滚动", async () => {
    await mount();
    const scrollTop = scrolledTo(120);
    act(() => buttonByText("优化").click());
    await flush();
    expect(lastSearch().categories).toEqual(["optimization"]);
    expect(scrollTop()).toBe(120);
  });
});

describe("发现页：失败与离线", () => {
  it("首页失败原位给出原因，重试成功后出现结果", async () => {
    let fail = true;
    pages = () => {
      if (fail) throw new Error("Modrinth 返回 502");
      return result([entry("A")]);
    };
    await mount();
    expect(document.body.textContent).toContain("暂时无法连接资源平台");
    expect(document.body.textContent).toContain("Modrinth 返回 502");
    fail = false;
    act(() => buttonByText("重试").click());
    await flush();
    expect(cardTitles()).toEqual(["资源 A，查看详情"]);
    expect(searchCalls()).toHaveLength(2);
  });

  it("只有一个平台失败：照常列出另一个平台的结果并说明", async () => {
    pages = () => result([entry("A")], { errors: [{ platform: "curseforge", code: "mod_platform_failed", message: "503" }] });
    await mount();
    expect(cardTitles()).toEqual(["资源 A，查看详情"]);
    expect(document.body.textContent).toContain("CurseForge 暂无响应，下方只显示 Modrinth 的结果。");
  });

  it("一个平台失败、另一个平台确实一条都没有：空状态上方照样说明失败的平台并可重试，不让人以为两个平台都没有", async () => {
    let fail = true;
    pages = () => (fail ? result([], { errors: [{ platform: "modrinth", code: "mod_platform_failed", message: "502" }] }) : result([entry("A")]));
    await mount();
    expect(document.body.textContent).toContain("Modrinth 暂无响应，下方只显示 CurseForge 的结果。");
    expect(document.body.textContent).toContain("暂无符合条件的资源");
    fail = false;
    act(() => buttonByText("重试").click());
    await flush();
    expect(cardTitles()).toEqual(["资源 A，查看详情"]);
    expect(liveText()).not.toContain("暂无响应");
    expect(searchCalls()).toHaveLength(2);
  });

  it("断网时顶部提示；恢复联网后正在看的搜索立即重取", async () => {
    await mount();
    expect(searchCalls()).toHaveLength(1);
    online = false;
    act(() => {
      window.dispatchEvent(new Event("offline"));
    });
    expect(document.body.textContent).toContain("无网络连接");
    online = true;
    await act(async () => {
      window.dispatchEvent(new Event("online"));
      await settle();
    });
    expect(liveText()).not.toContain("搜索与安装需要联网");
    expect(searchCalls()).toHaveLength(2);
  });
});

describe("发现页：中文查询", () => {
  const SODIUM: ZhCandidate = { kind: "mod", mcmod_id: 2785, zh: "钠", en: "Sodium" };
  const LITHIUM: ZhCandidate = { kind: "mod", mcmod_id: 2292, zh: "锂", en: "Lithium" };
  const FO: ZhCandidate = { kind: "modpack", mcmod_id: 365, zh: "极致优化", en: "Fabulously Optimized" };

  /** 像后端那样按选择给出「优化」的改写情况；别的关键词不改写。 */
  function zhQueryOf(args: IpcArgs): ZhQuery | null {
    if (args.query !== "优化") return null;
    switch (args.zh) {
      case "auto":
        return { input: "优化", sent: "Sodium", outcome: "auto", used: SODIUM, others: [LITHIUM, FO] };
      case "pick:mod:2292":
        return { input: "优化", sent: "Lithium", outcome: "picked", used: LITHIUM, others: [SODIUM, FO] };
      case "raw":
        return { input: "优化", sent: "优化", outcome: "raw", used: null, others: [SODIUM, LITHIUM, FO] };
    }
    throw new Error(`用例没准备 zh 为 ${String(args.zh)} 的结果`);
  }

  beforeEach(() => {
    pages = (args) =>
      args.cursor === null
        ? result([entry("A"), entry("B")], { total: 3, next_cursor: CURSOR, zh_query: zhQueryOf(args) })
        : result([entry("C")], { total: 3, next_cursor: null, zh_query: zhQueryOf(args) });
  });

  /** 还在场的按钮：退场中（带 inert、正在淡出）的不算。 */
  const liveButtons = () => [...document.querySelectorAll<HTMLButtonElement>("button")].filter((b) => b.closest("[inert]") === null);

  /** 按钮的读屏名：另给了 aria-label 时是它，否则是按钮上显示的字。 */
  function accessibleName(button: HTMLButtonElement): string | null {
    const label = button.getAttribute("aria-label");
    return label === null ? labelOf(button) : label;
  }

  function liveButton(name: string): HTMLButtonElement {
    const found = liveButtons().find((b) => accessibleName(b) === name);
    if (found === undefined) throw new Error(`找不到按钮 ${name}`);
    return found;
  }

  /** 说明条上列出的候选。 */
  const candidates = () => liveButtons().flatMap((b) => {
    const name = accessibleName(b);
    return name !== null && name.startsWith("按「") ? [name] : [];
  });

  async function choose(name: string) {
    act(() => liveButton(name).click());
    await flush();
  }

  async function reachListEnd() {
    const near = observers.filter((o) => o.options !== undefined && o.options.rootMargin === "0px 0px 600px 0px" && o.targets.length > 0).pop();
    if (near === undefined) throw new Error("没有观察列表尾");
    await act(async () => {
      near.callback([{ isIntersecting: true, target: near.targets[0] } as unknown as IntersectionObserverEntry], {} as IntersectionObserver);
      await settle();
    });
  }

  async function commitQuery(query: string) {
    typeInto(searchInput(), query);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    await flush();
  }

  it("说明条随结果出现，写明按哪个候选搜的；点其他候选按 pick 重搜，点「按原文搜索」按 raw 重搜", async () => {
    await mount({ page: "discover", query: "优化" });
    expect(searchCalls().map((a) => [a.query, a.zh])).toEqual([["优化", "auto"]]);
    expect(liveText()).toContain("已按「钠（Sodium）」搜索");
    expect(candidates()).toEqual(["按「锂（Lithium）」搜索", "按「极致优化（Fabulously Optimized）」搜索"]);

    await choose("按「锂（Lithium）」搜索");
    expect(lastSearch()).toMatchObject({ query: "优化", zh: "pick:mod:2292", cursor: null });
    expect(liveText()).toContain("已按「锂（Lithium）」搜索");
    expect(liveText()).not.toContain("已按「钠（Sodium）」搜索");
    expect(candidates()).toEqual(["按「钠（Sodium）」搜索", "按「极致优化（Fabulously Optimized）」搜索"]);

    await choose("按原文搜索");
    expect(lastSearch()).toMatchObject({ query: "优化", zh: "raw", cursor: null });
    expect(liveText()).toContain("已按原文搜索");
    expect(candidates()).toEqual(["按「钠（Sodium）」搜索", "按「锂（Lithium）」搜索", "按「极致优化（Fabulously Optimized）」搜索"]);
    expect(liveButtons().map(accessibleName)).not.toContain("按原文搜索");
    expect(searchCalls().map((a) => a.zh)).toEqual(["auto", "pick:mod:2292", "raw"]);
  });

  it("往下翻页原样带着改选", async () => {
    await mount({ page: "discover", query: "优化" });
    await choose("按「锂（Lithium）」搜索");
    await reachListEnd();
    expect(lastSearch()).toMatchObject({ query: "优化", cursor: CURSOR, zh: "pick:mod:2292" });
    expect(cardTitles()).toEqual(["资源 A，查看详情", "资源 B，查看详情", "资源 C，查看详情"]);
  });

  it("离开发现页再回来：恢复改选与说明条，接着翻页也带着它", async () => {
    await mount({ page: "discover", query: "优化" });
    await choose("按「锂（Lithium）」搜索");
    view?.unmount();
    view = undefined;

    const before = searchCalls().length;
    await mount();
    expect(searchInput().value).toBe("优化");
    expect(liveText()).toContain("已按「锂（Lithium）」搜索");
    expect(searchCalls().slice(before).every((a) => a.zh === "pick:mod:2292")).toBe(true);
    await reachListEnd();
    expect(lastSearch()).toMatchObject({ query: "优化", cursor: CURSOR, zh: "pick:mod:2292" });
  });

  it("换了生效的关键词或类型回到 auto：输入期间不拿旧关键词按 auto 重搜，改回原来的关键词也不再沿用改选", async () => {
    await mount({ page: "discover", query: "优化" });
    await choose("按「锂（Lithium）」搜索");

    typeInto(searchInput(), "钠");
    await flush();
    // 旧关键词「优化」按 auto 的那一页还在缓存里：要是输入当下就回到 auto，说明条会先闪回按钠搜的那条
    expect(searchCalls().map((a) => [a.query, a.zh])).toEqual([
      ["优化", "auto"],
      ["优化", "pick:mod:2292"],
    ]);
    expect(liveText()).toContain("已按「锂（Lithium）」搜索");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    await flush();
    expect(lastSearch()).toMatchObject({ query: "钠", zh: "auto" });
    expect(liveText()).not.toContain("已按");

    await commitQuery("优化");
    expect(liveText()).toContain("已按「钠（Sodium）」搜索");
    expect(searchCalls().filter((a) => a.zh === "pick:mod:2292")).toHaveLength(1);

    await choose("按「锂（Lithium）」搜索");
    const modTab = [...document.querySelectorAll<HTMLElement>('[role="tab"]')].find((t) => t.textContent === "Mod");
    if (modTab === undefined) throw new Error("找不到 Mod 标签");
    act(() => modTab.click());
    await flush();
    expect(lastSearch()).toMatchObject({ query: "优化", resourceTypes: ["mod"], zh: "auto" });
    expect(liveText()).toContain("已按「钠（Sodium）」搜索");
  });
});

describe("发现页：资源详情与安装", () => {
  const pack = entry("R1", { title: "柔光材质", resource_type: "resource_pack", loaders: [] });
  const v = modVersion("rp-2", { project_id: "R1", loaders: [], game_versions: ["1.21.1"], file_size: 2048 });

  beforeEach(() => {
    pages = () => result([pack]);
    ipc.overrides.set("project_detail", () => detailOf(pack, { latest_version: v }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [v], truncated: false }));
    ipc.overrides.set("match_instances", () => [
      match("生存", { best_version: v }),
      match("创造", { state: "incompatible", compatibility: { kind: "mismatch", reason: { kind: "game_version_mismatch", mc_version: "1.21.1" } }, best_version: null }),
    ]);
    ipc.overrides.set("install_resource", (args) => ({ file_name: "rp.zip", path: "x", platform: "modrinth", resource_type: "resource_pack", world: args.world, replaced: [], active: false }));
  });

  it("默认勾选当前实例；确认后按勾选的实例与版本发起安装并关闭弹窗", async () => {
    await mount();
    act(() => card("柔光材质").click());
    await flush();
    expect(callsOf(ipc, "project_detail")).toEqual([{ platform: "modrinth", projectId: "R1" }]);
    const survival = dialog().querySelector('[role="checkbox"][aria-label^="生存，兼容"]');
    const creative = dialog().querySelector('[role="checkbox"][aria-label^="创造，不兼容"]');
    if (survival === null || creative === null) throw new Error("目标列表里缺少实例");
    expect(survival.getAttribute("aria-checked")).toBe("true");
    expect(creative.getAttribute("aria-checked")).toBe("false");
    expect(creative.hasAttribute("disabled")).toBe(true);
    expect(dialog().textContent).toContain("已选 1 个实例");
    expect(liveText(dialog())).not.toContain("只列出其中一部分");

    act(() => buttonByText("安装", dialog()).click());
    await flush();
    const installs = callsOf(ipc, "install_resource");
    expect(installs).toHaveLength(1);
    expect(installs[0]).toMatchObject({ versionId: "生存", resourceType: "resource_pack", world: null, platform: "modrinth", projectId: "R1", fileVersionId: "rp-2" });
    expect(openDialogs()).toHaveLength(0);
  });

  it("Mod 的前置预览：已装前置在平台上已下架时照常列出并标明，不计进待下载的文件", async () => {
    const mod = entry("M1", { title: "钠" });
    const main = modVersion("main2", { project_id: "M1", file_size: 4096 });
    pages = () => result([mod]);
    ipc.overrides.set("project_detail", () => detailOf(mod, { latest_version: main }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [main], truncated: false }));
    ipc.overrides.set("match_instances", () => [match("生存", { best_version: main })]);
    ipc.overrides.set("plan_install", () => ({
      items: [
        { version: main, title: "钠", icon_url: null, required_by: null, already_satisfied: false },
        {
          version: modVersion("gone1", { project_id: "D1", name: "dep-gone.jar", version_number: "0.9.1", file_name: "dep-gone.jar", file_size: null, game_versions: [], loaders: [] }),
          title: "织布机",
          icon_url: null,
          required_by: "M1",
          already_satisfied: true,
          delisted: true,
        },
        { version: modVersion("kept1", { project_id: "D2", version_number: "1.2.0" }), title: "线团", icon_url: null, required_by: "M1", already_satisfied: true },
      ],
      optional: [],
      skipped: [],
    }));
    await mount();
    act(() => card("钠").click());
    await flush();
    const rows = [...dialog().querySelectorAll<HTMLElement>("[data-satisfied]")].map((row) => row.textContent);
    expect(rows).toEqual(["织布机前置已安装，平台上未找到此版本", "线团前置已满足，跳过"]);
    expect(dialog().textContent).not.toContain("0.9.1");
    expect(dialog().textContent).toContain("已选 1 个实例 · 共 1 个文件待下载");
  });

  it("经 Sinytra Connector 安装：勾上后原生装不了的 Forge 实例可勾选，预览说明会一并安装 Connector 与 1.20.1 版已停止维护", async () => {
    const mod = entry("M1", { title: "钠" });
    const main = modVersion("main2", { project_id: "M1" });
    const fabric = modVersion("fabric-1201", { project_id: "M1", version_number: "0.5.3", game_versions: ["1.20.1"], loaders: ["fabric"] });
    pages = () => result([mod]);
    bootOverrides(ipc, {
      instances: [instanceDto("生存", { loaders: [{ kind: "fabric", version: "0.16.5" }] }), instanceDto("创造", { mc_version: "1.20.1", loaders: [{ kind: "forge", version: "47.3.0" }] })],
      config: configDto({ selected_version: "生存" }),
    });
    ipc.overrides.set("project_detail", () => detailOf(mod, { latest_version: main }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [main, fabric], truncated: false }));
    ipc.overrides.set("match_instances", () => [
      match("生存", { best_version: main }),
      match("创造", {
        mc_version: "1.20.1",
        loaders: ["forge"],
        state: "incompatible",
        compatibility: { kind: "mismatch", reason: { kind: "loader_mismatch", needed: ["fabric"], installed: ["forge"] } },
        best_version: null,
        bridge: { version: fabric, connector_installed: false },
      }),
    ]);
    ipc.overrides.set("plan_install", (args: IpcArgs) => ({
      items: [{ version: args.modVersionId === fabric.version_id ? fabric : main, title: "钠", icon_url: null, required_by: null, already_satisfied: false }],
      optional: [],
      skipped: [],
    }));
    const withConnector = "经 Sinytra Connector 安装到 Forge、NeoForge 实例";
    const connectorBox = () => [...dialog().querySelectorAll<HTMLElement>('[role="checkbox"]')].find((el) => el.textContent === withConnector);
    const creative = () => {
      const el = dialog().querySelector<HTMLElement>('[role="checkbox"][aria-label^="创造，"]');
      if (el === null) throw new Error("目标列表里缺少实例「创造」");
      return el;
    };
    await mount();
    act(() => card("钠").click());
    await flush();

    expect(creative().getAttribute("aria-label")).toBe("创造，不兼容，需要 Fabric，该实例安装的是 Forge");
    expect(creative().hasAttribute("disabled")).toBe(true);
    const box = connectorBox();
    if (box === undefined) throw new Error("没有出现「经 Sinytra Connector 安装」");
    expect(box.getAttribute("aria-checked")).toBe("false");
    expect(liveText(dialog())).toContain("Sinytra Connector 让 Forge、NeoForge 加载 Fabric Mod，目前仍是测试版，部分 Mod 无法运行。");

    act(() => box.click());
    await flush();
    expect(creative().getAttribute("aria-label")).toBe("创造，可能可行，经 Sinytra Connector 运行，可能无法正常工作");
    expect(creative().hasAttribute("disabled")).toBe(false);
    // 勾上后复选框自己不消失
    expect(connectorBox()?.getAttribute("aria-checked")).toBe("true");

    act(() => creative().click());
    await flush();
    expect(creative().getAttribute("aria-checked")).toBe("true");
    expect(callsOf(ipc, "plan_install")).toContainEqual(expect.objectContaining({ versionId: "创造", modVersionId: "fabric-1201" }));
    const preview = liveText(dialog());
    expect(preview).toContain("将同时安装 Sinytra Connector 与 Forgified Fabric API。出现问题时，请先移除这个 Mod；Connector 环境下的问题请勿报告给 Mod 作者。");
    expect(preview).toContain("Connector 的 1.20.1 版本已停止维护。");
    expect(preview).not.toContain("「创造」只是可能可行");
    expect(dialog().textContent).toContain("已选 2 个实例");

    // 取消勾选后桥接行回到不兼容，已勾的那一行自动去掉
    act(() => box.click());
    await flush();
    expect(creative().hasAttribute("disabled")).toBe(true);
    expect(creative().getAttribute("aria-checked")).toBe("false");
    expect(dialog().textContent).toContain("已选 1 个实例");
  });

  it("版本列表截断时，安装面板的版本下拉与版本标签都说明列表不全", async () => {
    const note = "CurseForge 上的文件过多，此处只列出其中一部分。未找到的版本请到 CurseForge 网页查看";
    const notes = () => liveText(dialog()).split(note).length - 1;
    ipc.overrides.set("list_mod_versions", () => ({ versions: [v], truncated: true }));
    await mount();
    act(() => card("柔光材质").click());
    await flush();
    // 不过滤的列表带回截断标记，再按实例用到的游戏版本补拉一份；补过仍不全，照样说明
    expect(callsOf(ipc, "list_mod_versions")).toEqual([
      { platform: "modrinth", projectId: "R1", gameVersions: [], loaders: [], resourceType: "resource_pack" },
      { platform: "modrinth", projectId: "R1", gameVersions: ["1.21.1"], loaders: [], resourceType: "resource_pack" },
    ]);
    expect(notes()).toBe(1);
    const versionsTab = [...dialog().querySelectorAll<HTMLElement>('[role="tab"]')].find((t) => t.textContent === "版本");
    if (versionsTab === undefined) throw new Error("没有版本标签");
    act(() => versionsTab.click());
    await flush();
    expect(notes()).toBe(2);
  });

  it("离线时不发起安装，只提示恢复联网后再装", async () => {
    await mount();
    act(() => card("柔光材质").click());
    await flush();
    online = false;
    act(() => {
      window.dispatchEvent(new Event("offline"));
    });
    act(() => buttonByText("安装", dialog()).click());
    await flush();
    expect(callsOf(ipc, "install_resource")).toHaveLength(0);
    expect(launcher.state.toasts.map((t) => [t.tone, t.title, t.body])).toContainEqual(["warning", "无网络连接", "请在网络恢复后安装"]);
    expect(openDialogs()).toHaveLength(1);
  });

  it("同时发布成 Mod 的数据包：结果卡标数据包，点开后头图的类型标与卡一致", async () => {
    const dual = entry("D0", { title: "地貌重塑", resource_type: "data_pack" });
    pages = () => result([dual]);
    ipc.overrides.set("project_detail", () => detailOf(dual, { resource_type: "mod", latest_version: v }));
    await mount();
    act(() => card("地貌重塑").click());
    await flush();
    const tags = dialog().querySelector("h2")?.previousElementSibling;
    if (tags === null || tags === undefined) throw new Error("头图没有标签行");
    expect(tags.firstElementChild?.textContent).toBe("数据包");
  });

  it("数据包：逐个读各实例的存档，同时在读的不超过 2 个；读完后按存档判定", async () => {
    const ids = ["甲", "乙", "丙", "丁"];
    const dp = entry("D1", { title: "地形", resource_type: "data_pack", loaders: [] });
    const dv = modVersion("dp-1", { project_id: "D1", loaders: [] });
    bootOverrides(ipc, { instances: ids.map((id) => instanceDto(id)), config: configDto({ selected_version: "甲" }) });
    pages = () => result([dp]);
    ipc.overrides.set("project_detail", () => detailOf(dp, { latest_version: dv }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [dv], truncated: false }));
    ipc.overrides.set("match_instances", () => ids.map((id) => match(id, { best_version: dv, world_copies: [] })));
    const waiting = new Map<string, Deferred<unknown>>();
    let inFlight = 0;
    let peak = 0;
    ipc.overrides.set("list_instance_content", (args) => {
      const d = deferred<unknown>();
      waiting.set(String(args.id), d);
      inFlight++;
      peak = Math.max(peak, inFlight);
      return d.promise.finally(() => inFlight--);
    });
    await mount();
    act(() => card("地形").click());
    await flush();
    expect(callsOf(ipc, "list_instance_content").map((a) => a.id)).toEqual(["甲", "乙"]);
    const world = { dir_name: "w", level_status: "ok", level_error: null, name: "主世界", mode: null, last_played: null, game_version: null, size_bytes: 0, modified_at: null };
    for (const id of ids) {
      const d = waiting.get(id);
      if (d === undefined) throw new Error(`「${id}」的存档还没开始读`);
      await act(async () => {
        d.resolve({ resource_packs: [], shader_packs: [], worlds: id === "乙" ? [] : [world] });
        await settle();
      });
    }
    expect(callsOf(ipc, "list_instance_content").map((a) => a.id)).toEqual(ids);
    expect(peak).toBe(2);
    expect(dialog().querySelector('[role="checkbox"][aria-label^="甲，兼容"]')?.getAttribute("aria-checked")).toBe("true");
    expect(dialog().querySelector('[role="checkbox"][aria-label^="乙，不可用，暂无存档"]')).not.toBeNull();
  });

  it("数据包可更新：默认勾上装着旧版本的存档，不是最近游玩的那个；再勾上别的存档时一次装进几个存档", async () => {
    const dp = entry("D2", { title: "地形扩展", resource_type: "data_pack", loaders: [] });
    const next = modVersion("dp-2", { project_id: "D2", loaders: [], version_number: "1.1.0" });
    bootOverrides(ipc, { instances: [instanceDto("甲")], config: configDto({ selected_version: "甲" }) });
    pages = () => result([dp]);
    ipc.overrides.set("project_detail", () => detailOf(dp, { latest_version: next }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [next], truncated: false }));
    const old = { file_name: "terrain-1.0.0.zip", version_id: "dp-1", version_number: "1.0.0", world: "Old" };
    const current = { file_name: "terrain-1.1.0.zip", version_id: "dp-2", version_number: "1.1.0", world: "Done" };
    ipc.overrides.set("match_instances", () => [match("甲", { state: "installed", best_version: next, installed: current, world_copies: [current, old] })]);
    const world = (dir: string, name: string, lastPlayed: number) => ({ dir_name: dir, level_status: "ok", level_error: null, name, mode: null, last_played: lastPlayed, game_version: null, size_bytes: 0, modified_at: null });
    // 最近玩的是「新世界」，旧版本装在「老世界」，「已更新」里已是新版本
    ipc.overrides.set("list_instance_content", () => ({ resource_packs: [], shader_packs: [], worlds: [world("New", "新世界", 2_000), world("Old", "老世界", 1_000), world("Done", "已更新", 500)] }));
    await mount();
    act(() => card("地形扩展").click());
    await flush();
    expect(dialog().querySelector('[role="checkbox"][aria-label^="甲，可更新，已安装 1.0.0，将更换为 1.1.0"]')?.getAttribute("aria-checked")).toBe("true");
    const worldBox = (name: string) => {
      const box = [...dialog().querySelectorAll<HTMLButtonElement>('[role="group"][aria-label="甲：安装到存档"] [role="checkbox"]')].find((b) => b.textContent === name);
      if (box === undefined) throw new Error(`没有存档「${name}」的勾选框`);
      return box;
    };
    expect(["新世界", "老世界", "已更新"].map((name) => [worldBox(name).getAttribute("aria-checked"), worldBox(name).disabled])).toEqual([
      ["false", false],
      ["true", false],
      ["false", true],
    ]);

    act(() => buttonByText("更新", dialog()).click());
    await flush();
    expect(callsOf(ipc, "install_resource")).toEqual([expect.objectContaining({ versionId: "甲", resourceType: "data_pack", world: "Old", fileVersionId: "dp-2" })]);
  });

  it("数据包勾选几个存档时每个存档各排一个任务，主按钮写存档数", async () => {
    const dp = entry("D3", { title: "地形", resource_type: "data_pack", loaders: [] });
    const dv = modVersion("dp-1", { project_id: "D3", loaders: [] });
    bootOverrides(ipc, { instances: [instanceDto("甲")], config: configDto({ selected_version: "甲" }) });
    pages = () => result([dp]);
    ipc.overrides.set("project_detail", () => detailOf(dp, { latest_version: dv }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [dv], truncated: false }));
    ipc.overrides.set("match_instances", () => [match("甲", { best_version: dv, world_copies: [] })]);
    const world = (dir: string, lastPlayed: number) => ({ dir_name: dir, level_status: "ok", level_error: null, name: dir, mode: null, last_played: lastPlayed, size_bytes: 0, modified_at: null });
    ipc.overrides.set("list_instance_content", () => ({ resource_packs: [], shader_packs: [], worlds: [world("一", 1), world("二", 9), world("三", 5)] }));
    await mount();
    act(() => card("地形").click());
    await flush();
    const boxes = () => [...dialog().querySelectorAll<HTMLButtonElement>('[role="group"][aria-label="甲：安装到存档"] [role="checkbox"]')];
    // 默认只勾最近游玩的
    expect(boxes().map((b) => b.getAttribute("aria-checked"))).toEqual(["false", "true", "false"]);
    act(() => boxes()[0].click());
    await flush();
    act(() => buttonByText("安装到 2 个存档", dialog()).click());
    await flush();
    expect(callsOf(ipc, "install_resource").map((a) => a.world).sort()).toEqual(["一", "二"]);
  });

  it("路由带 open 时进页直接打开该资源的详情", async () => {
    await mount({ page: "discover", open: { platform: "modrinth", projectId: "R1" } });
    expect(callsOf(ipc, "project_detail")).toEqual([{ platform: "modrinth", projectId: "R1" }]);
    expect(dialog().textContent).toContain("柔光材质");
    expect(nav.route).toEqual({ page: "discover" });
  });
});

describe("发现页：整合包", () => {
  it("平台整合包：默认名避开已有实例，装成新实例后面板原位切到进度", async () => {
    const pack = entry("M1", { title: "生存", resource_type: "modpack", loaders: ["fabric"] });
    const v = modVersion("mp-1", { project_id: "M1", version_number: "2.0.0", loaders: ["fabric"], game_versions: ["1.20.1"] });
    pages = () => result([pack]);
    ipc.overrides.set("project_detail", () => detailOf(pack, { latest_version: v }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [v], truncated: false }));
    ipc.overrides.set("summarize_platform_modpack", () => new Promise(() => {}));
    // 导入任务一直在跑：面板停在进度态
    ipc.overrides.set("install_modpack", () => new Promise(() => {}));
    await mount();
    act(() => card("生存").click());
    await flush();
    const nameInput = dialog().querySelector<HTMLInputElement>("input");
    if (nameInput === null) throw new Error("没有名称输入框");
    expect(nameInput.value).toBe("生存 2");
    expect(dialog().textContent).toContain("1.20.1 · Fabric");

    act(() => buttonByText("安装为新实例", dialog()).click());
    await flush();
    const installs = callsOf(ipc, "install_modpack");
    expect(installs).toHaveLength(1);
    // 平台整合包不提供可选文件勾选：可选文件照装
    expect(installs[0]).toMatchObject({ source: { kind: "platform", platform: "modrinth", project_id: "M1", version_id: "mp-1" }, name: "生存 2", excludedOptional: [] });
    // 平台版本没声明包含的工程：不知道 Mod 数，任务详情只写版本，不写「0 个 Mod」
    expect(launcher.state.tasks.map((t) => [t.title, t.detail])).toEqual([["导入整合包 生存", "2.0.0"]]);
    expect(openDialogs()).toHaveLength(1);
    expect(buttonByText("查看实例", dialog())).toBeDefined();
  });

  it("平台整合包导入失败后断网：面板的重试与安装一样只提示恢复联网后再装，不把任务重新排进队列", async () => {
    const { IpcError } = await import("../../ipc/errors");
    const pack = entry("M1", { title: "樱落", resource_type: "modpack", loaders: ["fabric"] });
    const v = modVersion("mp-1", { project_id: "M1", version_number: "2.0.0", loaders: ["fabric"], game_versions: ["1.20.1"] });
    pages = () => result([pack]);
    ipc.overrides.set("project_detail", () => detailOf(pack, { latest_version: v }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [v], truncated: false }));
    ipc.overrides.set("summarize_platform_modpack", () => new Promise(() => {}));
    ipc.overrides.set("install_modpack", () => {
      throw new IpcError("network_failed", "连接 cdn.modrinth.com 失败");
    });
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    await mount();
    act(() => card("樱落").click());
    await flush();
    act(() => buttonByText("安装为新实例", dialog()).click());
    await flush();
    expect(launcher.state.tasks.map((t) => t.status)).toEqual(["failed"]);

    online = false;
    act(() => {
      window.dispatchEvent(new Event("offline"));
    });
    act(() => buttonByText("重试", dialog()).click());
    await flush();
    expect(launcher.state.tasks.map((t) => [t.status, t.attempt])).toEqual([["failed", 1]]);
    expect(callsOf(ipc, "install_modpack")).toHaveLength(1);
    expect(launcher.state.toasts.map((t) => [t.tone, t.title, t.body])).toContainEqual(["warning", "无网络连接", "请在网络恢复后安装"]);
  });

  it("平台整合包缺下载密钥：面板写「安装失败」加规定的原因，主按钮仍是重试", async () => {
    const { IpcError } = await import("../../ipc/errors");
    const pack = entry("M1", { title: "樱落", resource_type: "modpack", loaders: ["fabric"] });
    const v = modVersion("mp-1", { project_id: "M1", version_number: "2.0.0", loaders: ["fabric"], game_versions: ["1.20.1"] });
    pages = () => result([pack]);
    ipc.overrides.set("project_detail", () => detailOf(pack, { latest_version: v }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [v], truncated: false }));
    ipc.overrides.set("summarize_platform_modpack", () => new Promise(() => {}));
    ipc.overrides.set("install_modpack", () => {
      throw new IpcError("curseforge_key_missing", "CurseForge API key 未配置（环境变量 PETALFALL_CURSEFORGE_API_KEY 缺失），该源已禁用");
    });
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    await mount();
    act(() => card("樱落").click());
    await flush();
    act(() => buttonByText("安装为新实例", dialog()).click());
    await flush();
    expect(dialog().textContent).toContain("安装失败：部分文件只能从 CurseForge 下载。请先设置环境变量 PETALFALL_CURSEFORGE_API_KEY");
    expect(dialog().textContent).not.toContain("该源已禁用");
    // jsdom 不排版，截不截成两行只能看文字容器上的 data-full；这条原因最长，截成两行就看不到要设的环境变量名
    expect([...dialog().querySelectorAll('[data-tone="danger"] [data-full]')].map((el) => el.textContent)).toEqual([
      "安装失败：部分文件只能从 CurseForge 下载。请先设置环境变量 PETALFALL_CURSEFORGE_API_KEY",
    ]);
    expect(buttonByText("重试", dialog())).toBeDefined();
  });

  it("平台整合包导入撞上实例自己的版本文件：面板写后端原文，不给重试；表单放开，改名后「重新安装」排新任务，失败的那个不重排", async () => {
    const { IpcError } = await import("../../ipc/errors");
    const pack = entry("M1", { title: "樱落", resource_type: "modpack", loaders: ["fabric"] });
    const v = modVersion("mp-1", { project_id: "M1", version_number: "2.0.0", loaders: ["fabric"], game_versions: ["1.20.1"] });
    const message = "整合包里的 overrides/樱落.json 落在实例「樱落」自己的版本文件（版本 JSON、主 jar 或 natives 目录）上，换一个实例名再导入";
    pages = () => result([pack]);
    ipc.overrides.set("project_detail", () => detailOf(pack, { latest_version: v }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [v], truncated: false }));
    ipc.overrides.set("summarize_platform_modpack", () => new Promise(() => {}));
    ipc.overrides.set("install_modpack", (args: IpcArgs) => {
      if (args.name === "樱落") throw new IpcError("modpack_unsafe_path", message, { path: "overrides/樱落.json" });
      return new Promise(() => {});
    });
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    await mount();
    act(() => card("樱落").click());
    await flush();
    act(() => buttonByText("安装为新实例", dialog()).click());
    await flush();
    expect(dialog().textContent).toContain(`安装失败：${message}`);
    expect(() => buttonByText("重试", dialog())).toThrow("找不到按钮 重试");

    // 退场中的旧名称框还挂着（带 inert），取在场的那一个
    const nameInput = [...dialog().querySelectorAll<HTMLInputElement>("aside input")].find((el) => el.closest("[inert]") === null);
    if (nameInput === undefined) throw new Error("失败后面板没有放开名称框");
    typeInto(nameInput, "樱落 2");
    await flush();
    act(() => buttonByText("重新安装", dialog()).click());
    await flush();
    expect(callsOf(ipc, "install_modpack").map((a) => a.name)).toEqual(["樱落", "樱落 2"]);
    expect(launcher.state.tasks.map((t) => [t.instanceId, t.status, t.attempt])).toEqual([
      ["樱落", "failed", 1],
      ["樱落 2", "running", 1],
    ]);
  });

  it("平台整合包导入失败后换了游戏目录：面板里的重试置灰、聚焦写明发起于哪个目录，点了不重排；切回去后照常可点", async () => {
    const { IpcError } = await import("../../ipc/errors");
    const other = "E:\\HMCL\\.minecraft";
    const pack = entry("M1", { title: "樱落", resource_type: "modpack", loaders: ["fabric"] });
    const v = modVersion("mp-1", { project_id: "M1", version_number: "2.0.0", loaders: ["fabric"], game_versions: ["1.20.1"] });
    pages = () => result([pack]);
    ipc.overrides.set("project_detail", () => detailOf(pack, { latest_version: v }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [v], truncated: false }));
    ipc.overrides.set("summarize_platform_modpack", () => new Promise(() => {}));
    ipc.overrides.set("install_modpack", () => {
      throw new IpcError("network_failed", "连接超时");
    });
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    await mount();
    act(() => card("樱落").click());
    await flush();
    act(() => buttonByText("安装为新实例", dialog()).click());
    await flush();
    const origin = launcher.state.tasks.find((t) => t.spec.command === "install_modpack")?.gameDir;
    if (origin === undefined || origin === null) throw new Error("导入任务没有记下发起时的游戏目录");
    expect(buttonByText("重试", dialog()).getAttribute("aria-disabled")).toBeNull();

    ipc.overrides.set("set_game_directory", () => null);
    ipc.overrides.set("get_config", () => configDto({ game_dir: other }));
    await act(() => launcher.actions.setGameDirectory(other));
    await flush();
    const retry = buttonByText("重试", dialog());
    expect(retry.getAttribute("aria-disabled")).toBe("true");
    focusByKeyboard(retry);
    expect(document.querySelector('[role="tooltip"]')?.textContent).toBe(`此任务发起于游戏目录 ${origin}，请切换回该目录后重试`);
    act(() => retry.click());
    await flush();
    expect(callsOf(ipc, "install_modpack")).toHaveLength(1);
    expect(launcher.state.tasks.map((t) => [t.status, t.attempt])).toEqual([["failed", 1]]);

    ipc.overrides.set("get_config", () => configDto({ game_dir: origin }));
    await act(() => launcher.actions.setGameDirectory(origin));
    await flush();
    expect(buttonByText("重试", dialog()).getAttribute("aria-disabled")).toBeNull();
  });

  it("平台整合包的名称按去掉首尾空格后的样子校验：前面多个空格撞上已有实例就报重名，末尾多个空格照常装、装成去掉空格的名字", async () => {
    const pack = entry("M1", { title: "樱落", resource_type: "modpack", loaders: ["fabric"] });
    const v = modVersion("mp-1", { project_id: "M1", version_number: "2.0.0", loaders: ["fabric"], game_versions: ["1.20.1"] });
    pages = () => result([pack]);
    ipc.overrides.set("project_detail", () => detailOf(pack, { latest_version: v }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [v], truncated: false }));
    ipc.overrides.set("summarize_platform_modpack", () => new Promise(() => {}));
    ipc.overrides.set("install_modpack", () => new Promise(() => {}));
    await mount();
    act(() => card("樱落").click());
    await flush();
    const nameInput = dialog().querySelector<HTMLInputElement>("input");
    if (nameInput === null) throw new Error("没有名称输入框");

    typeInto(nameInput, " 生存");
    await flush();
    expect(dialog().textContent).toContain("已存在同名实例，请使用其他名称");
    expect(buttonByText("安装为新实例", dialog()).disabled).toBe(true);

    typeInto(nameInput, "樱落 ");
    await flush();
    expect(dialog().textContent).not.toContain("Windows 不允许");
    act(() => buttonByText("安装为新实例", dialog()).click());
    await flush();
    expect(callsOf(ipc, "install_modpack").map((a) => a.name)).toEqual(["樱落"]);
  });

  it("本地整合包的名称同样按去掉首尾空格后的样子校验", async () => {
    ipc.overrides.set("preview_modpack", () => ({
      format: "modrinth",
      name: "樱落",
      version: "1.0.0",
      summary: null,
      author: null,
      minecraft: "1.21.1",
      loader: null,
      remote_files: 0,
      mod_files: 0,
      remote_bytes: 0,
      override_files: 0,
      override_bytes: 0,
      bundled_jars: [],
      mods: [],
      optional_extras: [],
      blocked_files: [],
      left_out: [],
    }));
    ipc.overrides.set("install_modpack", () => new Promise(() => {}));
    await mount();
    act(() => buttonByText("导入整合包文件").click());
    await flush();
    const path = dialog().querySelector<HTMLInputElement>('input[aria-label="整合包文件的完整路径"]');
    if (path === null) throw new Error("没有路径输入框");
    typeInto(path, "D:\\Downloads\\pack.mrpack");
    act(() => buttonByText("读取", dialog()).click());
    await flush();
    const nameInput = dialog().querySelector<HTMLInputElement>("input");
    if (nameInput === null) throw new Error("没有名称输入框");

    typeInto(nameInput, " 创造");
    await flush();
    expect(dialog().textContent).toContain("已存在同名实例，请使用其他名称");
    expect(buttonByText("导入为新实例").disabled).toBe(true);

    typeInto(nameInput, "樱落 ");
    await flush();
    expect(dialog().textContent).not.toContain("Windows 不允许");
    act(() => buttonByText("导入为新实例").click());
    await flush();
    expect(callsOf(ipc, "install_modpack").map((a) => a.name)).toEqual(["樱落"]);
  });

  it("整合包表单的名称错误行常驻占位：清空或重名时版本与清单不被推下去", async () => {
    await mount({ page: "discover", importFile: "D:\\Downloads\\生存.mrpack" });
    const name = dialog().querySelector<HTMLInputElement>('input:not([aria-label="整合包文件的完整路径"])');
    if (name === null) throw new Error("没有名称输入框");
    const message = document.getElementById(name.getAttribute("aria-describedby") ?? "");
    expect(message?.hasAttribute("data-reserve")).toBe(true);
  });

  it("换封面：选中的勾标在新的一格弹出，旧的一格淡出；面板打开时已选中的那一格不弹", async () => {
    await mount({ page: "discover", importFile: "D:\\Downloads\\生存.mrpack" });
    await act(async () => {
      buttonByText("更换封面", dialog()).click();
      await settle();
    });
    const grid = document.querySelector<HTMLElement>('[role="radiogroup"]');
    if (grid === null) throw new Error("换封面面板没有打开");
    const checkOf = (cell: Element | null) => cell?.querySelector<HTMLElement>("[data-cover-check]");
    const selected = () => grid.querySelector('[role="radio"][aria-checked="true"]');
    const first = selected();
    expect(checkOf(first)?.style.opacity).toBe("1");

    act(() => {
      grid.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
    });
    const next = selected();
    expect(next).not.toBe(first);
    expect(checkOf(next)?.style.opacity).toBe("0");
    expect(checkOf(next)?.style.transform).toContain("scale(0.6)");
  });

  it("整合包表单的清单读完后才多出来的行淡入，一开始就在的行不另播", async () => {
    const pack = entry("M1", { title: "生存", resource_type: "modpack", loaders: ["fabric"] });
    const v = modVersion("mp-1", { project_id: "M1", version_number: "2.0.0", loaders: ["fabric"], game_versions: ["1.20.1"] });
    pages = () => result([pack]);
    ipc.overrides.set("project_detail", () => detailOf(pack, { latest_version: v }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [v], truncated: false }));
    const summary = deferred<unknown>();
    ipc.overrides.set("summarize_platform_modpack", () => summary.promise);
    await mount();
    act(() => card("生存").click());
    await flush();
    const line = (text: string) => [...dialog().querySelectorAll("li")].find((li) => li.textContent?.startsWith(text));
    expect(line("内存跟随全局设置")?.querySelector("span")).toBeNull();

    await act(async () => {
      summary.resolve({
        format: "modrinth",
        name: "生存",
        version: "2.0.0",
        minecraft: "1.21.1",
        loader: { kind: "fabric", version: "0.16.9" },
        pack_bytes: 1_048_576,
        remote_files: 48,
        mod_files: 41,
        remote_bytes: 9 * 1_048_576,
        override_files: 3,
        override_bytes: 512,
        bundled_jars: [],
      });
      await settle();
    });
    expect(line("41 个 Mod")?.querySelector("span")?.style.opacity).toBe("0");
    expect(line("内存跟随全局设置")?.querySelector("span")).toBeNull();
  });

  it("选到的 .zip 先认种类：存档关上弹窗到实例页问放进哪个实例（默认适配实例），游戏不认的写明原因，整合包照常读取", async () => {
    const kinds: Record<string, { kind: string; folder: string | null }> = {
      "D:\\Downloads\\Skyblock.zip": { kind: "world", folder: null },
      "D:\\Downloads\\Wrapped.zip": { kind: "shader", folder: "BSL_v8.2" },
      "D:\\Downloads\\pack.zip": { kind: "modpack", folder: null },
    };
    ipc.overrides.set("identify_local_file", (args) => kinds[args.path as string]);
    const { IpcError } = await import("../../ipc/errors");
    ipc.overrides.set("preview_modpack", () => {
      throw new IpcError("modpack_manifest_missing", "manifest not found");
    });
    await mount({ page: "discover", forInstance: "创造" });
    act(() => buttonByText("导入整合包文件").click());
    await flush();
    const path = dialog().querySelector<HTMLInputElement>('input[aria-label="整合包文件的完整路径"]');
    if (path === null) throw new Error("没有路径输入框");

    typeInto(path, "D:\\Downloads\\pack.zip");
    act(() => buttonByText("读取", dialog()).click());
    await flush();
    expect(callsOf(ipc, "preview_modpack")).toEqual([{ path: "D:\\Downloads\\pack.zip" }]);

    typeInto(path, "D:\\Downloads\\Wrapped.zip");
    act(() => buttonByText("读取", dialog()).click());
    await flush();
    expect(dialog().textContent).toContain(LOCAL_FILE_COPY.wrappedShader("BSL_v8.2"));
    expect(callsOf(ipc, "preview_modpack")).toHaveLength(1);

    typeInto(path, "D:\\Downloads\\Skyblock.zip");
    act(() => buttonByText("读取", dialog()).click());
    await flush();
    expect(nav.route).toEqual({ page: "instance", id: "创造", tab: "overview", place: { kind: "world", file: "D:\\Downloads\\Skyblock.zip" } });
    expect(callsOf(ipc, "preview_modpack")).toHaveLength(1);
    expect(openDialogs()).toHaveLength(0);
  });

  it("本地整合包：读取失败按错误码说明原因并留在第一步；读取成功后导入为新实例", async () => {
    const { IpcError } = await import("../../ipc/errors");
    let broken = true;
    ipc.overrides.set("preview_modpack", () => {
      if (broken) throw new IpcError("modpack_manifest_missing", "manifest not found");
      return {
        format: "modrinth",
        name: "创造",
        version: null,
        summary: null,
        author: null,
        minecraft: "1.21.1",
        loader: { kind: "quilt", version: "0.26.0" },
        remote_files: 120,
        mod_files: 96,
        remote_bytes: 3 * 1024 * 1024,
        override_files: 8,
        override_bytes: 4096,
        bundled_jars: [],
        mods: packMods(96),
        optional_extras: [],
        blocked_files: [],
        left_out: [],
      };
    });
    ipc.overrides.set("install_modpack", () => new Promise(() => {}));
    await mount();
    act(() => buttonByText("导入整合包文件").click());
    await flush();
    const path = dialog().querySelector<HTMLInputElement>('input[aria-label="整合包文件的完整路径"]');
    if (path === null) throw new Error("没有路径输入框");
    typeInto(path, "D:\\Downloads\\pack.mrpack");
    act(() => buttonByText("读取", dialog()).click());
    await flush();
    expect(callsOf(ipc, "preview_modpack")).toEqual([{ path: "D:\\Downloads\\pack.mrpack" }]);
    expect(dialog().textContent).toContain("此压缩包中未找到可识别的整合包清单，可能不是整合包");

    broken = false;
    act(() => buttonByText("读取", dialog()).click());
    await flush();
    expect(dialog().textContent).toContain("整合包未标注版本号");
    expect(dialog().textContent).toContain("120 个文件需要下载");
    // 120 个待下载文件里只有一部分是 Mod：Mod 数取预览给的口径，不拿文件数充数
    expect(dialog().textContent).toContain("96 个 Mod");
    expect(dialog().textContent).toContain("1.21.1 · Quilt · 96 个 Mod");
    const nameInput = dialog().querySelector<HTMLInputElement>('input:not([aria-label="整合包文件的完整路径"])');
    if (nameInput === null) throw new Error("没有名称输入框");
    expect(nameInput.value).toBe("创造 2");

    act(() => buttonByText("导入为新实例", dialog()).click());
    await flush();
    const installs = callsOf(ipc, "install_modpack");
    expect(installs).toHaveLength(1);
    expect(installs[0]).toMatchObject({ source: { kind: "file", path: "D:\\Downloads\\pack.mrpack" }, name: "创造 2", excludedOptional: [] });
    expect(launcher.state.tasks.map((t) => [t.title, t.detail])).toEqual([["导入整合包 创造", "未标注版本号 · 96 个 Mod"]]);
    expect(launcher.state.toasts.map((t) => t.title)).toContain("已开始导入「创造 2」");
    expect(openDialogs()).toHaveLength(0);
  });
});

describe("发现页：平台整合包的清单摘要与同包提醒", () => {
  const pack = entry("M1", { title: "樱落", resource_type: "modpack", loaders: ["fabric"] });
  const v = modVersion("mp-3", { project_id: "M1", version_number: "3.0.0", loaders: ["fabric"], game_versions: ["1.20.1"], file_size: 2_000_000 });
  const summary = (overrides: Record<string, unknown> = {}) => ({
    format: "modrinth",
    name: "樱落",
    version: "3.0.0",
    minecraft: "1.21.1",
    loader: { kind: "quilt", version: "0.26.4" },
    pack_bytes: 1_048_576,
    remote_files: 48,
    mod_files: 41,
    remote_bytes: 9 * 1_048_576,
    override_files: 3,
    override_bytes: 512,
    bundled_jars: [],
    ...overrides,
  });

  beforeEach(() => {
    pages = () => result([pack]);
    ipc.overrides.set("project_detail", () => detailOf(pack, { latest_version: v }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [v], truncated: false }));
    ipc.overrides.set("install_modpack", () => new Promise(() => {}));
  });

  async function openPack() {
    await mount();
    act(() => card("樱落").click());
    await flush();
  }

  it("Modrinth：按所选版本读清单，清单里的游戏版本、加载器、Mod 数与下载量为准，并随任务带上", async () => {
    ipc.overrides.set("summarize_platform_modpack", () => summary());
    await openPack();
    expect(callsOf(ipc, "summarize_platform_modpack")).toEqual([{ platform: "modrinth", projectId: "M1", versionId: "mp-3" }]);
    expect(dialog().textContent).toContain("41 个 Mod");
    // 整合包文件本身加上清单里要另外下载的文件
    expect(dialog().textContent).toContain("下载约 10.0 MB");
    expect(dialog().textContent).toContain("1.21.1 · Quilt · 41 个 Mod");
    act(() => buttonByText("安装为新实例", dialog()).click());
    await flush();
    expect(launcher.state.tasks.map((t) => t.detail)).toEqual(["3.0.0 · 41 个 Mod"]);
  });

  it("CurseForge：摘要同样给出 Mod 数与下载量，并随任务带上", async () => {
    ipc.overrides.set("summarize_platform_modpack", () => summary({ format: "curseforge", mod_files: 37, remote_bytes: 4 * 1_048_576 }));
    await openPack();
    expect(dialog().textContent).toContain("1.21.1 · Quilt · 37 个 Mod");
    expect(dialog().textContent).toContain("下载约 5.0 MB");
    expect(dialog().textContent).not.toContain("个文件需要下载");
    act(() => buttonByText("安装为新实例", dialog()).click());
    await flush();
    expect(launcher.state.tasks.map((t) => t.detail)).toEqual(["3.0.0 · 37 个 Mod"]);
  });

  it("平台没给齐每个文件的大小：照写 Mod 数，下载量不显示；一个 Mod 都没有时写 0 个", async () => {
    ipc.overrides.set("summarize_platform_modpack", () => summary({ format: "curseforge", mod_files: 0, remote_bytes: null }));
    await openPack();
    expect(dialog().textContent).toContain("0 个 Mod");
    expect(dialog().textContent).not.toContain("下载约");
    expect(dialog().textContent).not.toContain("个文件需要下载");
  });

  it("清单无法读取：说明原因可重试，仍可按平台版本信息安装", async () => {
    const { IpcError } = await import("../../ipc/errors");
    let fail = true;
    ipc.overrides.set("summarize_platform_modpack", () => {
      if (fail) throw new IpcError("remote_pack_unreadable", "服务器不支持分段下载", { url: "https://x/p.mrpack", reason: "no_range" });
      return summary();
    });
    await openPack();
    expect(dialog().textContent).toContain("无法预先读取整合包清单");
    expect(dialog().textContent).toContain("服务器不支持分段下载");
    expect(dialog().textContent).toContain("1.20.1 · Fabric");
    fail = false;
    const retry = [...dialog().querySelectorAll<HTMLButtonElement>("button")].filter((b) => b.textContent === "重试");
    expect(retry).toHaveLength(1);
    act(() => retry[0].click());
    await flush();
    expect(dialog().textContent).toContain("41 个 Mod");
    expect(liveText(dialog())).not.toContain("无法预先读取整合包清单");
  });

  it("CurseForge 拒绝了下载密钥：摘要失败处写统一说法，不只给后端原文", async () => {
    const { IpcError } = await import("../../ipc/errors");
    ipc.overrides.set("summarize_platform_modpack", () => {
      throw new IpcError("curseforge_key_rejected", "CurseForge 拒绝了下载密钥（HTTP 401）：https://edge.forgecdn.net/files/1/2/p.zip", {
        realm: "curseforge",
        url: "https://edge.forgecdn.net/files/1/2/p.zip",
        status: 401,
      });
    });
    await openPack();
    expect(dialog().textContent).toContain("无法预先读取整合包清单");
    expect(dialog().textContent).toContain(`无法连接 CurseForge，更新${APP_NAME}后可能恢复`);
    expect(dialog().textContent).not.toContain("HTTP 401");
  });

  it("清单用了不支持的压缩格式：摘要失败处写统一说法，不给后端原文里的方法编号与条目名", async () => {
    const { IpcError } = await import("../../ipc/errors");
    ipc.overrides.set("summarize_platform_modpack", () => {
      throw new IpcError("modpack_unsupported_compression", "整合包条目 manifest.json 用了不支持的压缩方法 93", { method: 93, entry: "manifest.json" });
    });
    await openPack();
    expect(dialog().textContent).toContain("无法预先读取整合包清单");
    expect(dialog().textContent).toContain("整合包使用了不支持的压缩方式。请使用整合包作者发布的原始文件重试");
    expect(dialog().textContent).not.toContain("方法 93");
    expect(dialog().textContent).not.toContain("manifest.json");
  });

  it("已有来自同一整合包的实例：卡片写出个数，面板提醒再装一次是独立的新实例", async () => {
    ipc.overrides.set("summarize_platform_modpack", () => summary());
    const fromPack = { platform: "modrinth" as const, project_id: "M1", version_id: "mp-2", name: "樱落", version: "2.0.0" };
    bootOverrides(ipc, {
      instances: [instanceDto("樱落周目", { modpack: fromPack }), instanceDto("另一份", { modpack: { ...fromPack, project_id: "M2" } }), instanceDto("樱落二周目", { modpack: fromPack })],
      config: configDto({ selected_version: "樱落周目" }),
    });
    await mount();
    expect(card("樱落").textContent).toContain("已有 2 个实例来自此整合包");
    act(() => card("樱落").click());
    await flush();
    expect(dialog().textContent).toContain("已有 2 个来自此整合包的实例（「樱落周目」）。再次安装将创建一个独立的新实例。");
  });

  it("没有来自它的实例时卡片与面板都不提", async () => {
    ipc.overrides.set("summarize_platform_modpack", () => summary());
    await openPack();
    expect(card("樱落").textContent).not.toContain("实例来自此整合包");
    expect(liveText(dialog())).not.toContain("来自此整合包");
  });

  describe("一步至多一条说明块", () => {
    const panel = () => {
      const found = dialog().querySelector("aside");
      if (found === null) throw new Error("详情弹窗里没有安装面板");
      return found;
    };
    // 撤下的提醒若在原处淡出，退场期间带 inert 留在 DOM 里：只数还在场的
    const live = (selector: string) => [...panel().querySelectorAll<HTMLElement>(selector)].filter((el) => el.closest("[inert]") === null);
    const callouts = () => live('[class*="_callout_"]').map((el) => el.textContent);
    const rows = () => live('[class*="_warnNote_"]').map((el) => el.textContent);
    const fromPack = { platform: "modrinth" as const, project_id: "M1", version_id: "mp-2", name: "樱落", version: "2.0.0" };
    const hasInstanceFromPack = () => bootOverrides(ipc, { instances: [instanceDto("樱落周目", { modpack: fromPack })], config: configDto({ selected_version: "樱落周目" }) });
    const DUPLICATE = "已有 1 个来自此整合包的实例（「樱落周目」）。再次安装将创建一个独立的新实例。";
    const BLOCKED = "作者不允许启动器直接下载此整合包。开始安装后将列出需要从 CurseForge 网页手动下载的文件。";
    const VERSIONS_FAILED = "无法加载整合包的版本列表，只能安装最新版本";
    const SUMMARY_FAILED = "无法预先读取整合包清单。Mod 数与下载大小在导入时才能得知";

    it("四条同时成立：手动下载说明留作说明块，其余按版本列表、清单、重名的顺序写成行，读取失败的重试都还在", async () => {
      const { IpcError } = await import("../../ipc/errors");
      hasInstanceFromPack();
      let versionsFail = true;
      ipc.overrides.set("project_detail", () => detailOf(pack, { latest_version: v, distribution_allowed: false }));
      ipc.overrides.set("list_mod_versions", () => {
        if (versionsFail) throw new IpcError("network_failed", "版本接口超时");
        return { versions: [v], truncated: false };
      });
      ipc.overrides.set("summarize_platform_modpack", () => Promise.reject(new IpcError("remote_pack_unreadable", "服务器不支持分段下载", { url: "https://x/p.mrpack", reason: "no_range" })));
      await openPack();

      expect(callouts()).toEqual([BLOCKED]);
      expect(rows()).toEqual([`${VERSIONS_FAILED}版本接口超时重试`, `${SUMMARY_FAILED}服务器不支持分段下载重试`, DUPLICATE]);

      versionsFail = false;
      const [versionsRow] = live('[class*="_warnNote_"]');
      act(() => buttonByText("重试", versionsRow).click());
      await flush();
      expect(rows()).toEqual([`${SUMMARY_FAILED}服务器不支持分段下载重试`, DUPLICATE]);
    });

    it("这个版本没标游戏版本：说明块留给挡住安装的这一条，重名写成行", async () => {
      hasInstanceFromPack();
      const unlabeled = modVersion("mp-3", { project_id: "M1", version_number: "3.0.0", loaders: ["fabric"], game_versions: [] });
      ipc.overrides.set("project_detail", () => detailOf(pack, { latest_version: unlabeled }));
      ipc.overrides.set("list_mod_versions", () => ({ versions: [unlabeled], truncated: false }));
      ipc.overrides.set("summarize_platform_modpack", () => new Promise(() => {}));
      await openPack();
      expect(callouts()).toEqual(["此版本未标注游戏版本，无法创建实例"]);
      expect(rows()).toEqual([DUPLICATE]);
      expect(buttonByText("安装为新实例", dialog()).disabled).toBe(true);
    });

    it("受限清单排在后面写成行：打开清单的入口还在", async () => {
      const { IpcError } = await import("../../ipc/errors");
      const unlabeled = modVersion("mp-3", { project_id: "M1", version_number: "3.0.0", loaders: ["fabric"], game_versions: [] });
      const body = { project_id: 700, file_id: 7001, file_name: "sakura-3.0.0.zip", web_url: "https://www.curseforge.com/minecraft/modpacks/sakura/files/7001", destination: "sakura-3.0.0.zip", sha1: "3f786850e387550fdab836ed7e6dc881de23001b", fingerprint: 0, size: 2048 };
      ipc.overrides.set("project_detail", () => detailOf(pack, { latest_version: unlabeled }));
      ipc.overrides.set("list_mod_versions", () => ({ versions: [unlabeled], truncated: false }));
      ipc.overrides.set("summarize_platform_modpack", () => Promise.reject(new IpcError("distribution_blocked", "原文", { files: [body] })));
      await openPack();
      expect(callouts()).toEqual(["此版本未标注游戏版本，无法创建实例"]);
      expect(rows()).toEqual(["作者不允许启动器直接下载此整合包。请从 CurseForge 网页手动下载。查看这些文件"]);

      act(() => buttonByText("查看这些文件", panel()).click());
      await flush();
      expect(document.body.textContent).toContain("sakura-3.0.0.zip");
    });

    it("只有重名一条：照旧是说明块，不写成行", async () => {
      hasInstanceFromPack();
      ipc.overrides.set("summarize_platform_modpack", () => summary());
      await openPack();
      expect(callouts()).toEqual([DUPLICATE]);
      expect(rows()).toEqual([]);
    });

    it("开始安装后这些提醒都收起：版本选择已经不在了，面板上只留进度态那一条说明块", async () => {
      const { IpcError } = await import("../../ipc/errors");
      hasInstanceFromPack();
      ipc.overrides.set("list_mod_versions", () => {
        throw new IpcError("network_failed", "版本接口超时");
      });
      ipc.overrides.set("summarize_platform_modpack", () => new Promise(() => {}));
      ipc.overrides.set("install_modpack", () => {
        throw new IpcError("network_failed", "连接 cdn.modrinth.com 失败");
      });
      vi.spyOn(console, "error").mockImplementation(() => undefined);
      await openPack();
      expect(callouts()).toEqual([expect.stringContaining(VERSIONS_FAILED)]);
      act(() => buttonByText("安装为新实例", dialog()).click());
      await flush();
      expect(callouts()).toEqual(["安装失败：网络连接失败"]);
      expect([...panel().querySelectorAll('[data-tone="danger"] [data-full]')].map((el) => el.textContent)).toEqual(["安装失败：网络连接失败"]);
      expect(rows()).toEqual([]);
    });
  });
});

describe("发现页：本地整合包的三种入口", () => {
  const PACK = "D:\\Downloads\\生存.mrpack";
  const preview = (path: string) => ({
    format: "modrinth",
    name: path.includes("创造") ? "创造包" : "生存包",
    version: "1.2.0",
    summary: null,
    author: null,
    minecraft: "1.21.1",
    loader: { kind: "fabric", version: "0.16.9" },
    remote_files: 12,
    mod_files: 10,
    remote_bytes: 2048,
    override_files: 3,
    override_bytes: 512,
    bundled_jars: [],
    mods: packMods(10),
    optional_extras: [],
    blocked_files: [],
    left_out: [],
  });
  const fire = (event: WindowDropEvent) =>
    act(async () => {
      for (const handler of [...dropHandlers]) handler(event);
      await settle();
    });
  const nameValue = () => {
    const input = dialog().querySelector<HTMLInputElement>('input:not([aria-label="整合包文件的完整路径"])');
    if (input === null) throw new Error("没有名称输入框");
    return input.value;
  };
  const dropZone = () => {
    const el = dialog().querySelector<HTMLElement>("[data-drop-zone]");
    if (el === null) throw new Error("没有投放区");
    return el;
  };
  const clickInDialog = (text: string) =>
    act(async () => {
      buttonByText(text, dialog()).click();
      await settle();
    });

  beforeEach(() => {
    // pickFile 是文件级 vi.fn，restoreMocks 只还原 spyOn，调用记录不清就会带进下一个用例
    vi.mocked(pickFile).mockClear();
    ipc.overrides.set("preview_modpack", (args) => preview(String(args.path)));
  });

  it("路由带入文件路径：进页直接打开导入弹窗并读取它，随后路由里去掉这个路径", async () => {
    await mount({ page: "discover", importFile: PACK });
    expect(callsOf(ipc, "preview_modpack")).toEqual([{ path: PACK }]);
    expect(nameValue()).toBe("生存包");
    expect(dialog().textContent).toContain("版本 1.2.0");
    expect(nav.route).toEqual({ page: "discover" });
  });

  it("已在发现页时外壳带来新的文件路径：同样打开弹窗读取", async () => {
    await mount();
    act(() => nav.go({ page: "discover", importFile: PACK }));
    await flush();
    expect(callsOf(ipc, "preview_modpack")).toEqual([{ path: PACK }]);
    expect(nameValue()).toBe("生存包");
    expect(nav.route).toEqual({ page: "discover" });
  });

  it("「选择文件」：选中即读取；取消选择什么都不做", async () => {
    await mount();
    act(() => buttonByText("导入整合包文件").click());
    await flush();
    vi.mocked(pickFile).mockResolvedValueOnce(null);
    await clickInDialog("选择文件");
    expect(callsOf(ipc, "preview_modpack")).toEqual([]);
    expect(dialog().textContent).toContain("将整合包文件拖放到此处");

    vi.mocked(pickFile).mockResolvedValueOnce("C:\\packs\\创造.zip");
    await clickInDialog("选择文件");
    expect(vi.mocked(pickFile).mock.calls.map((c) => c[0].filter.extensions)).toEqual([
      ["mrpack", "zip"],
      ["mrpack", "zip"],
    ]);
    expect(callsOf(ipc, "preview_modpack")).toEqual([{ path: "C:\\packs\\创造.zip" }]);
    expect(nameValue()).toBe("创造包");
  });

  it("浏览器预览里没有系统对话框：如实报错，弹窗停在第一步", async () => {
    await mount();
    act(() => buttonByText("导入整合包文件").click());
    await flush();
    await clickInDialog("选择文件");
    const toast = launcher.state.toasts.find((t) => t.title === "无法打开文件选择");
    expect(toast?.tone).toBe("error");
    expect(toast?.body).toContain("浏览器预览里没有系统的选择文件对话框");
    expect(callsOf(ipc, "preview_modpack")).toEqual([]);
    expect(dialog().textContent).toContain("将整合包文件拖放到此处");
  });

  it("弹窗打开时拖进文件：投放区高亮，松开读第一个整合包，外壳不再自己导航", async () => {
    await mount({ page: "discover", query: "钠" });
    act(() => buttonByText("导入整合包文件").click());
    await flush();
    await fire({ type: "enter", content: { kind: "files", paths: ["D:\\notes.txt", PACK] } });
    expect(dropZone().dataset.state).toBe("over");
    await fire({ type: "leave" });
    expect(dropZone().dataset.state).toBeUndefined();
    await fire({ type: "enter", content: { kind: "files", paths: [PACK] } });
    await fire({ type: "drop", content: { kind: "files", paths: ["D:\\notes.txt", PACK] } });
    expect(callsOf(ipc, "preview_modpack")).toEqual([{ path: PACK }]);
    expect(nameValue()).toBe("生存包");
    expect(nav.route).toEqual({ page: "discover", query: "钠" });
  });

  const closeDialog = () =>
    act(async () => {
      const close = dialog().querySelector<HTMLButtonElement>('button[aria-label="关闭"]');
      if (close === null) throw new Error("弹窗没有关闭按钮");
      close.click();
      await settle();
    });

  /** 第一次读失败（文件没下载完），之后读得出来：模拟用户等下载完成后再带入同一个文件。 */
  async function failOnceThenRead() {
    const { IpcError } = await import("../../ipc/errors");
    let calls = 0;
    ipc.overrides.set("preview_modpack", (args) => {
      calls += 1;
      if (calls === 1) throw new IpcError("modpack_corrupt", "unexpected end of archive");
      return preview(String(args.path));
    });
  }

  it("读失败后关掉弹窗，外壳再带入同一个文件：重新读取，不直接显示上次的错误", async () => {
    await failOnceThenRead();
    await mount({ page: "discover", importFile: PACK });
    expect(dialog().textContent).toContain("文件不完整或已损坏，请重新下载后重试");
    await closeDialog();
    expect(openDialogs()).toHaveLength(0);

    act(() => nav.go({ page: "discover", importFile: PACK }));
    // 请求发出到结果回来之间显示读取中，而不是缓存里那条旧错误
    expect(dialog().textContent).toContain("正在读取 生存.mrpack");
    expect(dialog().textContent).not.toContain("文件不完整或已损坏");
    await flush();
    expect(callsOf(ipc, "preview_modpack")).toEqual([{ path: PACK }, { path: PACK }]);
    expect(dialog().textContent).not.toContain("文件不完整或已损坏");
    expect(nameValue()).toBe("生存包");
  });

  it("读失败后关掉弹窗，重新打开再把同一个文件拖进投放区：同样重新读取", async () => {
    await failOnceThenRead();
    await mount();
    act(() => buttonByText("导入整合包文件").click());
    await flush();
    await fire({ type: "drop", content: { kind: "files", paths: [PACK] } });
    expect(dialog().textContent).toContain("文件不完整或已损坏，请重新下载后重试");
    await closeDialog();

    act(() => buttonByText("导入整合包文件").click());
    await flush();
    // 重新打开是从选文件开始，不带着上次的错误
    expect(dialog().textContent).not.toContain("文件不完整或已损坏");
    await fire({ type: "drop", content: { kind: "files", paths: [PACK] } });
    expect(callsOf(ipc, "preview_modpack")).toEqual([{ path: PACK }, { path: PACK }]);
    expect(nameValue()).toBe("生存包");
  });

  it("读成功过的文件关掉后再带入：也重新读取，显示文件现在的内容", async () => {
    let version = "1.2.0";
    ipc.overrides.set("preview_modpack", (args) => ({ ...preview(String(args.path)), version }));
    await mount({ page: "discover", importFile: PACK });
    expect(dialog().textContent).toContain("版本 1.2.0");
    await closeDialog();

    version = "1.3.0";
    act(() => nav.go({ page: "discover", importFile: PACK }));
    expect(dialog().textContent).toContain("正在读取 生存.mrpack");
    await flush();
    expect(callsOf(ipc, "preview_modpack")).toEqual([{ path: PACK }, { path: PACK }]);
    expect(dialog().textContent).toContain("版本 1.3.0");
    expect(dialog().textContent).not.toContain("版本 1.2.0");
  });

  it("拖进来的都不是整合包：照样交给后端读，按错误码说明只认哪两种文件", async () => {
    const { IpcError } = await import("../../ipc/errors");
    ipc.overrides.set("preview_modpack", () => {
      throw new IpcError("modpack_unsupported_extension", "unsupported");
    });
    await mount();
    act(() => buttonByText("导入整合包文件").click());
    await flush();
    await fire({ type: "drop", content: { kind: "files", paths: ["D:\\a.png", "D:\\b.jar"] } });
    expect(callsOf(ipc, "preview_modpack")).toEqual([{ path: "D:\\a.png" }]);
    expect(dialog().textContent).toContain("只支持 .mrpack 与 .zip 文件");
    expect(dropZone()).toBeDefined();
  });

  it("认 .zip 的种类期间又拖进 .mrpack：读后来的整合包，先前那个 .zip 认出的种类不再作数", async () => {
    const sorted = deferred<{ kind: string; folder: string | null }>();
    ipc.overrides.set("identify_local_file", () => sorted.promise);
    await mount();
    act(() => buttonByText("导入整合包文件").click());
    await flush();
    await fire({ type: "drop", content: { kind: "files", paths: ["D:\\Downloads\\Skyblock.zip"] } });
    await fire({ type: "drop", content: { kind: "files", paths: [PACK] } });
    await act(async () => {
      sorted.resolve({ kind: "world", folder: null });
      await settle();
    });
    expect(nav.route).toEqual({ page: "discover" });
    expect(callsOf(ipc, "preview_modpack")).toEqual([{ path: PACK }]);
    expect(nameValue()).toBe("生存包");
  });

  const advance = (ms: number) =>
    act(async () => {
      await vi.advanceTimersByTimeAsync(ms);
    });
  const pathInput = () => dialog().querySelector('input[aria-label="整合包文件的完整路径"]');
  /** 投放区里的读取面（与选文件面叠在同一格）。 */
  const readingFace = () => [...dropZone().children].find((el) => el.textContent === "正在读取 生存.mrpack…");

  it("读取不换掉选文件这一步：300 ms 内只在投放区里不可见地占位，超过才换上读取面，路径区一直在；读完后读取面留满 300 ms 才换成确认步", async () => {
    const gate = deferred<void>();
    ipc.overrides.set("preview_modpack", (args) => gate.promise.then(() => preview(String(args.path))));
    await mount();
    act(() => buttonByText("导入整合包文件").click());
    await flush();
    await fire({ type: "drop", content: { kind: "files", paths: [PACK] } });

    expect(readingFace()?.getAttribute("aria-hidden")).toBe("true");
    expect(dropZone().dataset.state).toBeUndefined();
    expect(dropZone().getAttribute("aria-busy")).toBe("true");
    expect(pathInput()).not.toBeNull();
    // 等待期界面照旧：两颗按钮不先变暗，但点了也不从这里再起一次读取
    expect(buttonByText("选择文件", dialog()).hasAttribute("data-disabled")).toBe(false);
    expect(buttonByText("读取", dialog()).hasAttribute("data-disabled")).toBe(false);
    await clickInDialog("选择文件");
    await clickInDialog("读取");
    expect(vi.mocked(pickFile)).not.toHaveBeenCalled();
    expect(callsOf(ipc, "preview_modpack")).toEqual([{ path: PACK }]);

    await advance(300);
    expect(readingFace()?.hasAttribute("aria-hidden")).toBe(false);
    expect(dropZone().dataset.state).toBe("reading");
    expect(pathInput()).not.toBeNull();
    // 读取面露出后才显示为不可用，按钮保持可聚焦
    expect(buttonByText("选择文件", dialog()).getAttribute("aria-disabled")).toBe("true");
    expect(buttonByText("读取", dialog()).getAttribute("aria-disabled")).toBe("true");

    await act(async () => {
      gate.resolve();
      await settle();
    });
    expect(dropZone().dataset.state).toBe("reading");
    expect(dialog().textContent).not.toContain("版本 1.2.0");
    await advance(300);
    expect(nameValue()).toBe("生存包");
  });

  it("300 ms 内读完：读取面始终不露面，直接换成确认步", async () => {
    await mount();
    act(() => buttonByText("导入整合包文件").click());
    await flush();
    await fire({ type: "drop", content: { kind: "files", paths: [PACK] } });
    expect(nameValue()).toBe("生存包");
    expect(dialog().querySelector("[data-drop-zone]")).toBeNull();
  });

  it("已有读取错误时再读：等待期错误照旧留着，很快又失败就原地换成新原因；读得慢时读取面露出才收起", async () => {
    const { IpcError } = await import("../../ipc/errors");
    const CORRUPT = "文件不完整或已损坏，请重新下载后重试";
    const EXTENSION = "只支持 .mrpack 与 .zip 文件";
    let gate = deferred<void>();
    let code = "modpack_corrupt";
    ipc.overrides.set("preview_modpack", () =>
      gate.promise.then(() => {
        throw new IpcError(code, "x");
      }),
    );
    const finish = () =>
      act(async () => {
        gate.resolve();
        await settle();
      });
    await mount();
    act(() => buttonByText("导入整合包文件").click());
    await flush();
    await fire({ type: "drop", content: { kind: "files", paths: [PACK] } });
    await finish();
    expect(liveText(dialog())).toContain(CORRUPT);
    // 错误条画出第一帧才开始淡入，放行（rAF 加一个任务里的 setState）在 act 里只入队、到 act 结束才提交：先推一段让它提交，
    // 再推一段把淡入播完。不推的话放行拖到下面等读取面露出的那一段，与撤掉错误条同一次提交，错误条停在起点、与退场目标相同，不建退场就直接移除
    await advance(100);
    await advance(1000);

    gate = deferred<void>();
    code = "modpack_unsupported_extension";
    await clickInDialog("读取");
    expect(callsOf(ipc, "preview_modpack")).toHaveLength(2);
    expect(liveText(dialog())).toContain(CORRUPT);
    expect(pathInput()?.getAttribute("aria-invalid")).toBe("true");
    await finish();
    // 同一处错误原地换字，没有旧的一条在淡出
    expect(liveText(dialog())).toContain(EXTENSION);
    expect(dialog().textContent).not.toContain(CORRUPT);

    gate = deferred<void>();
    await clickInDialog("读取");
    expect(liveText(dialog())).toContain(EXTENSION);
    await advance(300);
    expect(liveText(dialog())).not.toContain(EXTENSION);
    expect([...dialog().querySelectorAll("[inert]")].some((el) => el.textContent === EXTENSION)).toBe(true);
    await finish();
    await advance(300);
    expect(liveText(dialog())).toContain(EXTENSION);
  });

  it("换步后焦点落在新一步里，不掉回 body：读完换成确认步落在名称框，「换一个文件」回到选文件步落在「选择文件」", async () => {
    await mount({ page: "discover", importFile: PACK });
    const name = dialog().querySelector('input:not([aria-label="整合包文件的完整路径"])');
    expect(name).not.toBeNull();
    expect(document.activeElement).toBe(name);

    await clickInDialog("更换文件");
    expect(document.activeElement).toBe(buttonByText("选择文件", dialog()));

    // 自己点「选择文件」读进来的同样落在名称框
    vi.mocked(pickFile).mockResolvedValueOnce(PACK);
    await clickInDialog("选择文件");
    expect(document.activeElement).toBe(dialog().querySelector('input:not([aria-label="整合包文件的完整路径"])'));
  });

  it("换步时新的一步淡入并从下方落到位；弹窗打开时就在的那一步不另播，跟着弹窗入场", async () => {
    await mount();
    act(() => buttonByText("导入整合包文件").click());
    await flush();
    const chooseStep = dropZone().parentElement?.parentElement;
    expect(chooseStep?.style.opacity).toBe("1");

    await fire({ type: "drop", content: { kind: "files", paths: [PACK] } });
    const confirmStep = dialog().querySelector('section[aria-label="包内 Mod"]')?.parentElement?.parentElement;
    expect(confirmStep?.style.opacity).toBe("0");
    expect(confirmStep?.style.transform).toContain("translateY(6px)");
  });
});

describe("发现页：需要手动下载的文件与可选文件", () => {
  const BLOCKED_PACK = "D:\\Downloads\\blocked-pack.zip";
  const MRPACK = "D:\\Downloads\\生存.mrpack";
  const FILES: BlockedFileDto[] = [
    {
      project_id: 900001,
      file_id: 5000001,
      file_name: "blocked-a.jar",
      web_url: "https://www.curseforge.com/minecraft/mc-mods/blocked-a/files/5000001",
      destination: "mods/blocked-a.jar",
      sha1: "3f786850e387550fdab836ed7e6dc881de23001b",
      fingerprint: 0,
      size: 1024,
    },
    {
      project_id: 900002,
      file_id: 5000002,
      file_name: "blocked-b.jar",
      web_url: "https://www.curseforge.com/minecraft/mc-mods/blocked-b/files/5000002",
      destination: "mods/blocked-b.jar",
      sha1: "89e6c98d92887913cadf06b2adb97f26cde4849b",
      fingerprint: 0,
      size: 1024,
    },
  ];

  beforeEach(() => {
    // 下载文件夹里的文件与认领过的文件是假后端的内存状态，用例之间不能串
    resetModpackMock();
  });

  const clickIn = (root: ParentNode, text: string) =>
    act(async () => {
      buttonByText(text, root).click();
      await settle();
    });
  /** 看得见的文字：状态标签、说明块换一个时旧的还在淡出（标着 data-exiting 或 inert），不算。 */
  const shownText = (el: Element) => {
    const copy = el.cloneNode(true) as Element;
    for (const gone of copy.querySelectorAll("[data-exiting], [inert]")) gone.remove();
    return copy.textContent;
  };
  const blockedDialog = () => {
    const el = openDialogs().find((d) => d.querySelector("h2")?.textContent === "需要手动下载的文件");
    if (el === undefined) throw new Error("需要手动下载的文件清单没有打开");
    return el;
  };
  const blockedRow = (file: string) => {
    const row = [...blockedDialog().querySelectorAll("li")].find((li) => li.textContent?.startsWith(file));
    if (row === undefined) throw new Error(`清单里没有 ${file}`);
    return row;
  };
  const modRows = () => [...dialog().querySelectorAll('ul[aria-label="包内 Mod"] > li')];
  const rowsTagged = (tag: string) =>
    modRows()
      .map((li) => shownText(li))
      .filter((text) => text !== null && text.endsWith(tag))
      .map((text) => text?.slice(0, -tag.length));
  const submitButton = () => buttonByText("导入为新实例", dialog());
  const checkbox = (label: string) => {
    const el = dialog().querySelector<HTMLButtonElement>(`[role="checkbox"][aria-label="${label}"]`);
    if (el === null) throw new Error(`没有勾选框 ${label}`);
    return el;
  };

  it("本地 .mrpack：Mod 行数等于 mod_files，可选文件默认勾上；取消勾选一个可选 Mod 后导入，只跳过它", async () => {
    await mount({ page: "discover", importFile: MRPACK });
    expect(modRows()).toHaveLength(41);
    expect(dialog().textContent).toContain("包内 Mod · 41");
    expect(rowsTagged("包内自带")).toEqual(["config-helper.jar", "pack-tweaks.jar"]);
    expect(rowsTagged("可选")).toEqual(["optional-helper.jar"]);
    expect(dialog().textContent).toContain("其他可选文件");
    expect(checkbox("安装 optional-helper.jar").getAttribute("aria-checked")).toBe("true");
    expect(checkbox("安装 optional-pack.zip").getAttribute("aria-checked")).toBe("true");

    act(() => checkbox("安装 optional-helper.jar").click());
    expect(checkbox("安装 optional-helper.jar").getAttribute("aria-checked")).toBe("false");
    // 勾选只决定下不下载，清单里的 Mod 数与下载量照整包写
    expect(dialog().textContent).toContain("包内 Mod · 41");
    expect(dialog().textContent).toContain("1.21.1 · Fabric · 41 个 Mod");

    ipc.overrides.set("install_modpack", () => new Promise(() => {}));
    await clickIn(dialog(), "导入为新实例");
    const installs = callsOf(ipc, "install_modpack");
    expect(installs).toHaveLength(1);
    expect(installs[0].excludedOptional).toEqual(["mods/optional-helper.jar"]);
    expect(launcher.state.tasks[0].spec.args.excludedOptional).toEqual(["mods/optional-helper.jar"]);
  });

  it("减少动效时清单的状态标签与说明块照常淡入淡出：换成「已找到」时旧标签连同「打开网页」先留在原处淡出", async () => {
    seedMockDownloads(["blocked-a.jar"]);
    await mount({ page: "discover", importFile: BLOCKED_PACK }, "always");
    await clickIn(dialog(), "查看这些文件");
    await clickIn(blockedDialog(), "已下载，重新检查");
    expect(shownText(blockedRow("blocked-b.jar"))).toBe("blocked-b.jar安装到 mods/尚未找到打开网页");

    seedMockDownloads(["blocked-b.jar"]);
    await clickIn(blockedDialog(), "已下载，重新检查");
    const row = blockedRow("blocked-b.jar");
    expect([...row.querySelectorAll("[data-exiting]")].map((el) => el.textContent)).toEqual(["尚未找到打开网页"]);
    expect(shownText(row)).toBe("blocked-b.jar安装到 mods/已找到");
    expect([...blockedDialog().querySelectorAll("[data-exiting]")].map((el) => el.textContent)).toContain("已找到 1 个，仍缺 1 个。文件需与网页上的完全一致，重命名后也可识别。");
  });

  it("受限文件挡住导入；清单里检查下载文件夹：只下了 a 时 a 已找到、b 尚未找到，都找到后继续导入，确认步原地重新读取", async () => {
    seedMockDownloads(["blocked-a.jar"]);
    await mount({ page: "discover", importFile: BLOCKED_PACK });
    expect(modRows()).toHaveLength(41);
    expect(rowsTagged("需手动下载")).toEqual(["blocked-a.jar", "blocked-b.jar"]);
    expect(dialog().textContent).toContain("2 个文件需要从 CurseForge 网页手动下载。下载完成前无法导入。");
    // 说明块里的操作只用小号幽灵按钮
    expect(buttonByText("查看这些文件", dialog())).toMatchObject({ dataset: { variant: "ghost", size: "sm" } });
    expect(submitButton().getAttribute("aria-disabled")).toBe("true");
    await clickIn(dialog(), "导入为新实例");
    expect(callsOf(ipc, "install_modpack")).toEqual([]);

    // 改过的名字在重新读取后还在
    const nameInput = dialog().querySelector<HTMLInputElement>('input:not([aria-label="整合包文件的完整路径"])');
    if (nameInput === null) throw new Error("没有名称输入框");
    typeInto(nameInput, "周末联机");

    await clickIn(dialog(), "查看这些文件");
    expect(blockedDialog().textContent).toContain("这 2 个文件的作者不允许启动器直接下载。请从 CurseForge 网页下载后，返回此处重新检查。");
    expect(blockedRow("blocked-a.jar").textContent).toBe("blocked-a.jar安装到 mods/打开网页");
    expect(blockedDialog().textContent).toContain("下载完成后请选择文件所在的文件夹");
    // 底栏说明叠上清单自己的 12 号 text-2 样式，不沿用共用说明的 text-3
    const footNote = [...blockedDialog().querySelectorAll("span")].find((s) => s.textContent === "下载完成后请选择文件所在的文件夹");
    expect(footNote?.className.split(" ").some((c) => c.includes("blockedFootNote"))).toBe(true);

    await clickIn(blockedDialog(), "已下载，重新检查");
    expect(pickFolder.mock.calls).toEqual([[MOCK_DOWNLOADS_DIR, "选择已下载文件所在的文件夹"]]);
    expect(callsOf(ipc, "claim_blocked_files").map((c) => [c.folder, (c.files as BlockedFileDto[]).map((f) => f.file_id)])).toEqual([[MOCK_DOWNLOADS_DIR, [5000001, 5000002]]]);
    expect(shownText(blockedRow("blocked-a.jar"))).toBe("blocked-a.jar安装到 mods/已找到");
    expect(blockedRow("blocked-b.jar").textContent).toBe("blocked-b.jar安装到 mods/尚未找到打开网页");
    expect(blockedDialog().textContent).toContain("已找到 1 个，仍缺 1 个。文件需与网页上的完全一致，重命名后也可识别。");
    expect(buttonByText("已下载，重新检查", blockedDialog())).toBeDefined();

    seedMockDownloads(["blocked-b.jar"]);
    await clickIn(blockedDialog(), "已下载，重新检查");
    expect(shownText(blockedRow("blocked-b.jar"))).toBe("blocked-b.jar安装到 mods/已找到");
    expect(shownText(blockedDialog())).toContain("2 个文件都已找到。");
    expect(shownText(blockedDialog())).not.toContain("仍缺");

    // 第二次读取挂起：确认步原地等新结果，主按钮不能点；等待期界面照旧，受限说明还在，但不再打开那份旧清单
    const gate = deferred<void>();
    ipc.overrides.set("preview_modpack", (args) => gate.promise.then(() => mockInvoke("preview_modpack", args)));
    await clickIn(blockedDialog(), "继续导入");
    expect(openDialogs()).toHaveLength(1);
    expect(shownText(dialog())).toContain("下载完成前无法导入");
    expect(dialog().textContent).not.toContain("正在重新读取");
    expect(submitButton().disabled).toBe(true);
    await clickIn(dialog(), "查看这些文件");
    expect(openDialogs()).toHaveLength(1);
    await act(async () => {
      gate.resolve();
      await settle();
    });
    expect(callsOf(ipc, "preview_modpack")).toEqual([{ path: BLOCKED_PACK }, { path: BLOCKED_PACK }]);
    expect(dialog().textContent).not.toContain("正在重新读取");
    expect(rowsTagged("已找到")).toEqual(["blocked-a.jar", "blocked-b.jar"]);
    // 读得快：受限说明在结果出来后才原地淡出（不可交互），只收起这一次
    expect(shownText(dialog())).not.toContain("下载完成前无法导入");
    expect(nameInput.isConnected && nameInput.value).toBe("周末联机");
    expect(submitButton().getAttribute("aria-disabled")).toBeNull();

    ipc.overrides.set("install_modpack", () => new Promise(() => {}));
    await clickIn(dialog(), "导入为新实例");
    expect(callsOf(ipc, "install_modpack")).toMatchObject([{ source: { kind: "file", path: BLOCKED_PACK }, name: "周末联机", excludedOptional: [] }]);
  });

  /** 确认步的名称框：换到确认步时的焦点落点。 */
  const nameField = () => {
    const input = dialog().querySelector<HTMLInputElement>('input:not([aria-label="整合包文件的完整路径"])');
    if (input === null) throw new Error("没有名称输入框");
    return input;
  };

  it("「继续导入」：焦点先还给还在原处的「查看这些文件」；读完说明收起时按钮随说明淡出，焦点交给名称框，不掉回 body", async () => {
    seedMockDownloads(["blocked-a.jar", "blocked-b.jar"]);
    await mount({ page: "discover", importFile: BLOCKED_PACK });
    const view = buttonByText("查看这些文件", dialog());
    act(() => view.focus());
    await clickIn(dialog(), "查看这些文件");
    await clickIn(blockedDialog(), "已下载，重新检查");

    const gate = deferred<void>();
    ipc.overrides.set("preview_modpack", (args) => gate.promise.then(() => mockInvoke("preview_modpack", args)));
    await clickIn(blockedDialog(), "继续导入");
    expect(view.closest("[inert]")).toBeNull();
    expect(document.activeElement).toBe(view);

    await act(async () => {
      gate.resolve();
      await settle();
    });
    expect(view.isConnected && view.closest("[inert]") !== null).toBe(true);
    expect(document.activeElement).toBe(nameField());
  });

  it("读得慢时「查看这些文件」聚焦着、说明换成重读行：焦点同样交给名称框，读完不被新内容打断", async () => {
    seedMockDownloads(["blocked-a.jar", "blocked-b.jar"]);
    await mount({ page: "discover", importFile: BLOCKED_PACK });
    const view = buttonByText("查看这些文件", dialog());
    act(() => view.focus());
    await clickIn(dialog(), "查看这些文件");
    await clickIn(blockedDialog(), "已下载，重新检查");
    const gate = deferred<void>();
    ipc.overrides.set("preview_modpack", (args) => gate.promise.then(() => mockInvoke("preview_modpack", args)));
    await clickIn(blockedDialog(), "继续导入");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(view.closest("[inert]")).not.toBeNull();
    expect(document.activeElement).toBe(nameField());

    await act(async () => {
      gate.resolve();
      await settle();
    });
    expect(document.activeElement).toBe(nameField());
  });

  it("认领完原地重读：等待期受限说明照旧；读得慢时 300 ms 后换成「正在重新读取」，说明连同按钮原地淡出，重读行露出后留满 300 ms；行内标签交叉淡化成「已找到」", async () => {
    const advance = (ms: number) =>
      act(async () => {
        await vi.advanceTimersByTimeAsync(ms);
      });
    seedMockDownloads(["blocked-a.jar", "blocked-b.jar"]);
    await mount({ page: "discover", importFile: BLOCKED_PACK });
    await clickIn(dialog(), "查看这些文件");
    await clickIn(blockedDialog(), "已下载，重新检查");
    const gate = deferred<void>();
    ipc.overrides.set("preview_modpack", (args) => gate.promise.then(() => mockInvoke("preview_modpack", args)));
    await clickIn(blockedDialog(), "继续导入");

    const notice = "2 个文件需要从 CurseForge 网页手动下载。下载完成前无法导入。";
    const lines = () => [...dialog().querySelectorAll<HTMLElement>("[aria-busy]")].filter((el) => el.textContent === "正在重新读取 blocked-pack.zip…" && el.closest("[inert]") === null);
    expect(shownText(dialog())).toContain(notice);
    expect(lines()).toHaveLength(0);

    await advance(300);
    expect(lines()).toHaveLength(1);
    // 按钮留在正在淡出的说明里一起淡出，说明文字不在淡出途中铺进它让出的位置
    const leaving = [...dialog().querySelectorAll("[inert]")].find((el) => el.textContent === `${notice}查看这些文件`);
    expect(leaving?.querySelector("button")?.textContent).toBe("查看这些文件");

    await act(async () => {
      gate.resolve();
      await settle();
    });
    expect(rowsTagged("已找到")).toEqual(["blocked-a.jar", "blocked-b.jar"]);
    expect(modRows().flatMap((li) => [...li.querySelectorAll("[data-exiting]")].map((el) => el.textContent))).toEqual(["需手动下载", "需手动下载"]);
    expect(lines()).toHaveLength(1);
    await advance(300);
    expect(lines()).toHaveLength(0);
    expect(shownText(dialog())).not.toContain("下载完成前无法导入");
  });

  it("选文件夹时取消什么都不变；选的文件夹读不了时原位写出后端原文，列表状态不变；别的失败交给外层通知", async () => {
    const { IpcError } = await import("../../ipc/errors");
    await mount({ page: "discover", importFile: BLOCKED_PACK });
    await clickIn(dialog(), "查看这些文件");
    pickFolder.mockResolvedValueOnce(null);
    await clickIn(blockedDialog(), "已下载，重新检查");
    expect(callsOf(ipc, "claim_blocked_files")).toEqual([]);
    expect(blockedRow("blocked-a.jar").textContent).toBe("blocked-a.jar安装到 mods/打开网页");

    ipc.overrides.set("claim_blocked_files", () => {
      throw new IpcError("io", "选的文件夹不存在：D:\\nope", { path: "D:\\nope" });
    });
    pickFolder.mockResolvedValueOnce("D:\\nope");
    await clickIn(blockedDialog(), "已下载，重新检查");
    expect(blockedDialog().textContent).toContain("选的文件夹不存在：D:\\nope");
    expect(blockedRow("blocked-a.jar").textContent).toBe("blocked-a.jar安装到 mods/打开网页");
    expect(launcher.state.toasts.filter((t) => t.tone === "error")).toEqual([]);

    ipc.overrides.set("claim_blocked_files", () => {
      throw new IpcError("invalid_argument", "file_id 5000001 出现了不止一次");
    });
    await clickIn(blockedDialog(), "已下载，重新检查");
    expect(launcher.state.toasts.find((t) => t.title === "无法检查已下载的文件")?.body).toBe("file_id 5000001 出现了不止一次");
  });

  it("系统对话框弹出之前连点「已下载，重新检查」只弹一个；用户取消后可以再检查一次", async () => {
    const picked = deferred<string | null>();
    pickFolder.mockImplementationOnce(() => picked.promise);
    await mount({ page: "discover", importFile: BLOCKED_PACK });
    await clickIn(dialog(), "查看这些文件");
    await clickIn(blockedDialog(), "已下载，重新检查");
    await clickIn(blockedDialog(), "已下载，重新检查");
    expect(pickFolder).toHaveBeenCalledTimes(1);

    await act(async () => {
      picked.resolve(null);
      await settle();
    });
    await clickIn(blockedDialog(), "已下载，重新检查");
    expect(pickFolder).toHaveBeenCalledTimes(2);
    expect(callsOf(ipc, "claim_blocked_files")).toHaveLength(1);
  });

  it("取下载文件夹失败后还能再检查一次：通知交给外层，这次检查不留下占位", async () => {
    const { IpcError } = await import("../../ipc/errors");
    ipc.overrides.set("downloads_folder", () => {
      throw new IpcError("io", "找不到系统的下载文件夹");
    });
    await mount({ page: "discover", importFile: BLOCKED_PACK });
    await clickIn(dialog(), "查看这些文件");
    await clickIn(blockedDialog(), "已下载，重新检查");
    expect(launcher.state.toasts.find((t) => t.title === "无法检查已下载的文件")?.body).toBe("找不到系统的下载文件夹");
    expect(pickFolder).not.toHaveBeenCalled();

    ipc.overrides.set("downloads_folder", () => MOCK_DOWNLOADS_DIR);
    await clickIn(blockedDialog(), "已下载，重新检查");
    expect(pickFolder).toHaveBeenCalledTimes(1);
  });

  it("等系统对话框期间关掉了清单：选好文件夹也不再认领", async () => {
    const picked = deferred<string | null>();
    pickFolder.mockImplementationOnce(() => picked.promise);
    await mount({ page: "discover", importFile: BLOCKED_PACK });
    await clickIn(dialog(), "查看这些文件");
    await clickIn(blockedDialog(), "已下载，重新检查");
    await clickIn(blockedDialog(), "关闭");
    await act(async () => {
      picked.resolve(MOCK_DOWNLOADS_DIR);
      await settle();
    });
    expect(callsOf(ipc, "claim_blocked_files")).toEqual([]);
  });

  it("检查中：主按钮写「正在检查…」，行内「打开网页」不能点；关掉清单不打断检查，晚到的结果丢弃，再打开从头开始", async () => {
    const gate = deferred<unknown>();
    ipc.overrides.set("claim_blocked_files", () => gate.promise);
    await mount({ page: "discover", importFile: BLOCKED_PACK });
    await clickIn(dialog(), "查看这些文件");
    await clickIn(blockedDialog(), "已下载，重新检查");
    expect(buttonByText("正在检查…", blockedDialog()).getAttribute("aria-busy")).toBe("true");
    const openButtons = [...blockedDialog().querySelectorAll<HTMLButtonElement>("button")].filter((b) => b.textContent === "打开网页");
    expect(openButtons.map((b) => b.getAttribute("aria-disabled"))).toEqual(["true", "true"]);
    act(() => openButtons[0].click());
    expect(callsOf(ipc, "plugin:opener|open_url")).toEqual([]);

    await clickIn(blockedDialog(), "关闭");
    await act(async () => {
      gate.resolve({ claimed: [{ file_id: 5000001, source_path: "x" }], missing: [5000002] });
      await settle();
    });
    await clickIn(dialog(), "查看这些文件");
    expect(blockedRow("blocked-a.jar").textContent).toBe("blocked-a.jar安装到 mods/打开网页");
    expect(blockedRow("blocked-b.jar").textContent).toBe("blocked-b.jar安装到 mods/打开网页");
    expect(buttonByText("已下载，重新检查", blockedDialog()).getAttribute("aria-busy")).toBeNull();
  });

  it("主按钮在「已下载，重新检查」「正在检查…」「继续导入」之间换字时按最宽那条留宽：三条始终叠在同一格，看得见的只有当前这条，也不重挂", async () => {
    seedMockDownloads(["blocked-a.jar", "blocked-b.jar"]);
    const gate = deferred<void>();
    ipc.overrides.set("claim_blocked_files", (args) => gate.promise.then(() => mockInvoke("claim_blocked_files", args)));
    await mount({ page: "discover", importFile: BLOCKED_PACK });
    await clickIn(dialog(), "查看这些文件");
    const primary = buttonByText("已下载，重新检查", blockedDialog());
    const ALL = ["已下载，重新检查", "正在检查…", "继续导入"];
    /** 文案槽：当前显示的那条，与叠在同一格里撑宽的全部候选。 */
    const slot = () => {
      const shown = primary.querySelector<HTMLElement>("[data-current]");
      if (shown === null || shown.parentElement === null) throw new Error("主按钮的文案没有留宽");
      return [shown.textContent, [...shown.parentElement.children].map((el) => el.textContent)];
    };
    expect(slot()).toEqual(["已下载，重新检查", ALL]);

    await clickIn(blockedDialog(), "已下载，重新检查");
    expect(slot()).toEqual(["正在检查…", ALL]);

    await act(async () => {
      gate.resolve();
      await settle();
    });
    expect(buttonByText("继续导入", blockedDialog())).toBe(primary);
    expect(slot()).toEqual(["继续导入", ALL]);
  });

  it("文件夹读不了时错误顶替上一次的检查结果：说明块只有一处，旧结果原地淡出、不可交互", async () => {
    const { IpcError } = await import("../../ipc/errors");
    seedMockDownloads(["blocked-a.jar"]);
    await mount({ page: "discover", importFile: BLOCKED_PACK });
    await clickIn(dialog(), "查看这些文件");
    await clickIn(blockedDialog(), "已下载，重新检查");
    const partial = "已找到 1 个，仍缺 1 个。文件需与网页上的完全一致，重命名后也可识别。";
    expect(shownText(blockedDialog())).toContain(partial);

    ipc.overrides.set("claim_blocked_files", () => {
      throw new IpcError("io", "选的文件夹不存在：D:\\nope", { path: "D:\\nope" });
    });
    pickFolder.mockResolvedValueOnce("D:\\nope");
    await clickIn(blockedDialog(), "已下载，重新检查");
    expect(shownText(blockedDialog())).toContain("选的文件夹不存在：D:\\nope");
    expect(shownText(blockedDialog())).not.toContain(partial);
    const leaving = [...blockedDialog().querySelectorAll<HTMLElement>("[data-exiting]")].find((el) => el.textContent === partial);
    expect(leaving?.hasAttribute("inert")).toBe(true);
  });

  it("「打开网页」聚焦着时开始检查：焦点留在按钮上；这个文件找到后按钮消失，焦点交给主按钮，没找到的行照旧", async () => {
    onTestFinished(emulateFocusFixup());
    seedMockDownloads(["blocked-a.jar"]);
    const gate = deferred<void>();
    ipc.overrides.set("claim_blocked_files", (args) => gate.promise.then(() => mockInvoke("claim_blocked_files", args)));
    await mount({ page: "discover", importFile: BLOCKED_PACK });
    await clickIn(dialog(), "查看这些文件");
    const web = buttonByText("打开网页", blockedRow("blocked-a.jar"));
    act(() => web.focus());
    await clickIn(blockedDialog(), "已下载，重新检查");
    expect(web.disabled).toBe(false);
    expect(document.activeElement).toBe(web);

    await act(async () => {
      gate.resolve();
      await settle();
    });
    expect(shownText(blockedRow("blocked-a.jar"))).toBe("blocked-a.jar安装到 mods/已找到");
    expect(document.activeElement).toBe(buttonByText("已下载，重新检查", blockedDialog()));

    // 还在的那一行不受影响：焦点在它上面时检查完留在原处
    const other = buttonByText("打开网页", blockedRow("blocked-b.jar"));
    act(() => other.focus());
    ipc.overrides.delete("claim_blocked_files");
    await clickIn(blockedDialog(), "已下载，重新检查");
    expect(shownText(blockedRow("blocked-b.jar"))).toBe("blocked-b.jar安装到 mods/尚未找到打开网页");
    expect(document.activeElement).toBe(other);
  });

  it("平台整合包以 distribution_blocked 失败：面板写出个数，「查看这些文件」打开清单，「打开网页」用系统浏览器打开文件页；都找到后重新安装", async () => {
    const { IpcError } = await import("../../ipc/errors");
    const opened = vi.fn();
    vi.stubGlobal("open", opened);
    const pack = entry("M1", { title: "生存", resource_type: "modpack", loaders: ["fabric"] });
    const v = modVersion("mp-1", { project_id: "M1", version_number: "2.0.0", loaders: ["fabric"], game_versions: ["1.20.1"] });
    pages = () => result([pack]);
    ipc.overrides.set("project_detail", () => detailOf(pack, { latest_version: v }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [v], truncated: false }));
    ipc.overrides.set("summarize_platform_modpack", () => new Promise(() => {}));
    let attempts = 0;
    ipc.overrides.set("install_modpack", () => {
      attempts += 1;
      if (attempts === 1) throw new IpcError("distribution_blocked", "这些文件的作者不允许启动器直接下载，请在 CurseForge 网页手动下载：blocked-a.jar、blocked-b.jar", { files: FILES });
      return new Promise(() => {});
    });
    await mount();
    act(() => card("生存").click());
    await flush();
    await clickIn(dialog(), "安装为新实例");
    expect(dialog().textContent).toContain("安装失败：有 2 个文件需要到 CurseForge 网页手动下载");
    expect(launcher.state.tasks[0].error).toEqual({ code: "distribution_blocked", message: expect.any(String), blocked_files: FILES });
    expect([...dialog().querySelectorAll("button")].some((b) => b.textContent === "重试")).toBe(false);

    await clickIn(dialog(), "查看这些文件");
    await clickIn(blockedRow("blocked-b.jar"), "打开网页");
    expect(callsOf(ipc, "plugin:opener|open_url")).toEqual([{ url: FILES[1].web_url }]);
    expect(opened).toHaveBeenCalledWith(FILES[1].web_url, "_blank", "noopener,noreferrer");

    seedMockDownloads(["Blocked-A.jar", "blocked-b.JAR"]);
    await clickIn(blockedDialog(), "已下载，重新检查");
    expect(blockedDialog().textContent).toContain("2 个文件都已找到。");
    await clickIn(blockedDialog(), "重新安装");
    const installs = callsOf(ipc, "install_modpack");
    expect(installs).toHaveLength(2);
    const { taskId: firstId, ...firstArgs } = installs[0];
    const { taskId: secondId, ...secondArgs } = installs[1];
    expect(secondArgs).toEqual(firstArgs);
    expect([firstId, secondId]).toEqual([`${launcher.state.tasks[0].id}#1`, `${launcher.state.tasks[0].id}#2`]);
    expect(launcher.state.tasks[0]).toMatchObject({ status: "running", attempt: 2, error: null });
    expect(openDialogs()).toHaveLength(1);
  });

  it("清单开着时任务已被别处重试并取消：「重新安装」重排不了，失败报出来，不悄悄没反应", async () => {
    const { IpcError } = await import("../../ipc/errors");
    const pack = entry("M1", { title: "生存", resource_type: "modpack", loaders: ["fabric"] });
    const v = modVersion("mp-1", { project_id: "M1", version_number: "2.0.0", loaders: ["fabric"], game_versions: ["1.20.1"] });
    pages = () => result([pack]);
    ipc.overrides.set("project_detail", () => detailOf(pack, { latest_version: v }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [v], truncated: false }));
    ipc.overrides.set("summarize_platform_modpack", () => new Promise(() => {}));
    let attempts = 0;
    ipc.overrides.set("install_modpack", () => {
      attempts += 1;
      if (attempts === 1) throw new IpcError("distribution_blocked", "原文", { files: FILES });
      throw cancelledError();
    });
    await mount();
    act(() => card("生存").click());
    await flush();
    await clickIn(dialog(), "安装为新实例");
    await clickIn(dialog(), "查看这些文件");
    seedMockDownloads(["blocked-a.jar", "blocked-b.jar"]);
    await clickIn(blockedDialog(), "已下载，重新检查");

    const { id } = launcher.state.tasks[0];
    await act(async () => {
      launcher.actions.retryTask(id);
      await settle();
    });
    expect(launcher.state.tasks[0].status).toBe("cancelled");
    await clickIn(blockedDialog(), "重新安装");
    expect(launcher.state.toasts.find((t) => t.title === "无法加入下载队列")?.body).toBe(`任务 ${id} 是 cancelled，只有失败的任务能重试`);
  });

  it("清单里的文件都找到后断网：重新安装与面板的重试同一口径，只提示恢复联网后再装，不把任务重新排进队列", async () => {
    const { IpcError } = await import("../../ipc/errors");
    const pack = entry("M1", { title: "生存", resource_type: "modpack", loaders: ["fabric"] });
    const v = modVersion("mp-1", { project_id: "M1", version_number: "2.0.0", loaders: ["fabric"], game_versions: ["1.20.1"] });
    pages = () => result([pack]);
    ipc.overrides.set("project_detail", () => detailOf(pack, { latest_version: v }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [v], truncated: false }));
    ipc.overrides.set("summarize_platform_modpack", () => new Promise(() => {}));
    ipc.overrides.set("install_modpack", () => {
      throw new IpcError("distribution_blocked", "这些文件的作者不允许启动器直接下载，请在 CurseForge 网页手动下载：blocked-a.jar、blocked-b.jar", { files: FILES });
    });
    await mount();
    act(() => card("生存").click());
    await flush();
    await clickIn(dialog(), "安装为新实例");
    await clickIn(dialog(), "查看这些文件");
    seedMockDownloads(["blocked-a.jar", "blocked-b.jar"]);
    await clickIn(blockedDialog(), "已下载，重新检查");
    expect(blockedDialog().textContent).toContain("2 个文件都已找到。");

    online = false;
    act(() => {
      window.dispatchEvent(new Event("offline"));
    });
    await clickIn(blockedDialog(), "重新安装");
    expect(launcher.state.tasks.map((t) => [t.status, t.attempt])).toEqual([["failed", 1]]);
    expect(callsOf(ipc, "install_modpack")).toHaveLength(1);
    expect(launcher.state.toasts.map((t) => [t.tone, t.title, t.body])).toContainEqual(["warning", "无网络连接", "请在网络恢复后安装"]);
  });

  it("以 distribution_blocked 失败后换了游戏目录：「查看这些文件」置灰、聚焦写明发起于哪个目录，点了不开清单；切回去后照常打开", async () => {
    const { IpcError } = await import("../../ipc/errors");
    const other = "E:\\HMCL\\.minecraft";
    const pack = entry("M1", { title: "生存", resource_type: "modpack", loaders: ["fabric"] });
    const v = modVersion("mp-1", { project_id: "M1", version_number: "2.0.0", loaders: ["fabric"], game_versions: ["1.20.1"] });
    pages = () => result([pack]);
    ipc.overrides.set("project_detail", () => detailOf(pack, { latest_version: v }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [v], truncated: false }));
    ipc.overrides.set("summarize_platform_modpack", () => new Promise(() => {}));
    ipc.overrides.set("install_modpack", () => {
      throw new IpcError("distribution_blocked", "这些文件的作者不允许启动器直接下载，请在 CurseForge 网页手动下载：blocked-a.jar、blocked-b.jar", { files: FILES });
    });
    await mount();
    act(() => card("生存").click());
    await flush();
    await clickIn(dialog(), "安装为新实例");
    const origin = launcher.state.tasks.find((t) => t.spec.command === "install_modpack")?.gameDir;
    if (origin === undefined || origin === null) throw new Error("导入任务没有记下发起时的游戏目录");
    expect(buttonByText("查看这些文件", dialog()).getAttribute("aria-disabled")).toBeNull();

    ipc.overrides.set("set_game_directory", () => null);
    ipc.overrides.set("get_config", () => configDto({ game_dir: other }));
    await act(() => launcher.actions.setGameDirectory(other));
    await flush();
    const view = buttonByText("查看这些文件", dialog());
    expect(view.getAttribute("aria-disabled")).toBe("true");
    focusByKeyboard(view);
    expect(document.querySelector('[role="tooltip"]')?.textContent).toBe(`此任务发起于游戏目录 ${origin}，请切换回该目录后重试`);
    await clickIn(dialog(), "查看这些文件");
    expect(openDialogs()).toHaveLength(1);
    expect(() => blockedDialog()).toThrow("需要手动下载的文件清单没有打开");

    ipc.overrides.set("get_config", () => configDto({ game_dir: origin }));
    await act(() => launcher.actions.setGameDirectory(origin));
    await flush();
    expect(buttonByText("查看这些文件", dialog()).getAttribute("aria-disabled")).toBeNull();
    await clickIn(dialog(), "查看这些文件");
    expect(blockedDialog().textContent).toContain("blocked-a.jar");
  });

  it("作者不允许启动器下载的 Mod：说明块里的「打开网页」用系统浏览器打开工程页，打不开时报出来；安装按钮禁用", async () => {
    const { IpcError } = await import("../../ipc/errors");
    vi.stubGlobal("open", vi.fn());
    const mod = entry("M1", { title: "受限 Mod", resource_type: "mod", loaders: ["fabric"] });
    const url = "https://www.curseforge.com/minecraft/mc-mods/locked";
    pages = () => result([mod]);
    ipc.overrides.set("project_detail", () => detailOf(mod, { distribution_allowed: false, page_url: url }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [], truncated: false }));
    await mount();
    act(() => card("受限 Mod").click());
    await flush();
    expect(dialog().textContent).toContain("作者不允许在启动器中下载此资源，只能从 CurseForge 网页下载。");
    expect(buttonByText("安装", dialog()).disabled).toBe(true);

    await clickIn(dialog(), "打开网页");
    expect(callsOf(ipc, "plugin:opener|open_url")).toEqual([{ url }]);

    ipc.overrides.set("plugin:opener|open_url", () => {
      throw new IpcError("internal", "没有默认浏览器");
    });
    await clickIn(dialog(), "打开网页");
    expect(launcher.state.toasts.find((t) => t.title === "无法打开网页")?.body).toBe("没有默认浏览器");
  });

  it("打开了「自动下载受限的 CurseForge 文件」：作者不允许的 Mod 照样能装，按勾选的实例发起安装；说明块只说明会先试着直接下载，打开网页还在", async () => {
    vi.stubGlobal("open", vi.fn());
    const mod = entry("M1", { platform: "curseforge", title: "受限 Mod", resource_type: "mod", loaders: ["fabric"] });
    const url = "https://www.curseforge.com/minecraft/mc-mods/locked";
    const main = modVersion("cf-7001", { project_id: "M1", platform: "curseforge", version_number: "2.1.0", file_size: 4096 });
    ipc.overrides.set("get_config", () => configDto({ selected_version: "生存", download_restricted_curseforge_files: true }));
    pages = () => result([mod]);
    ipc.overrides.set("project_detail", () => detailOf(mod, { distribution_allowed: false, page_url: url, latest_version: main }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [main], truncated: false }));
    ipc.overrides.set("match_instances", () => [
      match("生存", { best_version: main }),
      match("创造", { state: "incompatible", compatibility: { kind: "mismatch", reason: { kind: "game_version_mismatch", mc_version: "1.21.1" } }, best_version: null }),
    ]);
    ipc.overrides.set("plan_install", () => ({ items: [{ version: main, title: "受限 Mod", icon_url: null, required_by: null, already_satisfied: false }], optional: [], skipped: [] }));
    // 下载一直在跑：只看发出去的参数
    ipc.overrides.set("install_mod", () => new Promise(() => undefined));
    await mount();
    act(() => card("受限 Mod").click());
    await flush();

    const panel = dialog().querySelector("aside") as HTMLElement;
    const callouts = () => [...panel.querySelectorAll<HTMLElement>('[class*="_callout_"]')].filter((el) => el.closest("[inert]") === null);
    expect(callouts().map((el) => [el.dataset.tone, el.textContent])).toEqual([
      ["info", "作者不允许启动器直接下载此资源。已开启「自动下载受限的 CurseForge 文件」。安装时将先尝试直接下载，无法下载时再列出需要手动下载的文件。打开网页"],
    ]);
    expect(liveText(dialog())).not.toContain("只能从 CurseForge 网页下载");
    expect(dialog().querySelector('[role="checkbox"][aria-label^="生存，兼容"]')?.getAttribute("aria-checked")).toBe("true");

    await clickIn(dialog(), "打开网页");
    expect(callsOf(ipc, "plugin:opener|open_url")).toEqual([{ url }]);

    const install = buttonByText("安装", dialog());
    expect(install.disabled).toBe(false);
    await clickIn(dialog(), "安装");
    await flush();
    // 预览算一次，点安装时按计划排任务再算一次
    const plan = { versionId: "生存", platform: "curseforge", projectId: "M1", modVersionId: "cf-7001", optional: [] };
    expect(callsOf(ipc, "plan_install")).toEqual([plan, plan]);
    expect(callsOf(ipc, "install_mod")).toMatchObject([{ gameDir: "D:/Games/.minecraft", versionId: "生存", platform: "curseforge", projectId: "M1", modVersionId: "cf-7001" }]);
    expect(launcher.state.tasks.map((t) => [t.spec.command, t.instanceId, t.status])).toEqual([["install_mods", "生存", "running"]]);
    expect(openDialogs()).toHaveLength(0);
  });

  it("Mod 的安装面板一步至多一条说明块：判断失败留作说明块，手动下载写成行，重试与打开网页的入口都还在", async () => {
    const { IpcError } = await import("../../ipc/errors");
    vi.stubGlobal("open", vi.fn());
    const mod = entry("M1", { title: "受限 Mod", resource_type: "mod", loaders: ["fabric"] });
    pages = () => result([mod]);
    ipc.overrides.set("project_detail", () => detailOf(mod, { distribution_allowed: false, page_url: "https://www.curseforge.com/minecraft/mc-mods/locked" }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [], truncated: false }));
    let failing = true;
    ipc.overrides.set("match_instances", () => {
      if (failing) throw new IpcError("network_failed", "连接超时");
      return [];
    });
    await mount();
    act(() => card("受限 Mod").click());
    await flush();

    const panel = dialog().querySelector("aside") as HTMLElement;
    // 撤下的提醒若在原处淡出，退场期间带 inert 留在 DOM 里：只数还在场的
    const live = (selector: string) => [...panel.querySelectorAll<HTMLElement>(selector)].filter((el) => el.closest("[inert]") === null);
    const callouts = () => live('[class*="_callout_"]');
    const rows = () => live('[class*="_warnNote_"]');
    expect(callouts().map((el) => [el.dataset.tone, el.textContent])).toEqual([["danger", "无法判断可安装到哪些实例连接超时重试"]]);
    expect(rows().map((el) => el.textContent)).toEqual(["作者不允许在启动器中下载此资源，只能从 CurseForge 网页下载。打开网页"]);

    failing = false;
    act(() => buttonByText("重试", panel).click());
    await flush();
    expect(callouts().map((el) => [el.dataset.tone, el.textContent])).toEqual([["warn", "作者不允许在启动器中下载此资源，只能从 CurseForge 网页下载。打开网页"]]);
    expect(rows()).toEqual([]);
  });

  it("介绍末尾的「在网页上打开」用系统浏览器打开工程页，打不开时报出来", async () => {
    const { IpcError } = await import("../../ipc/errors");
    // 第一次点击走到假后端的 opener，它在浏览器预览里真开标签页；jsdom 没有实现 window.open
    vi.stubGlobal("open", vi.fn());
    const mod = entry("M1", { title: "有工程页", resource_type: "mod", loaders: ["fabric"] });
    const url = "https://modrinth.com/mod/sodium";
    pages = () => result([mod]);
    ipc.overrides.set("project_detail", () => detailOf(mod, { page_url: url }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [], truncated: false }));
    await mount();
    act(() => card("有工程页").click());
    await flush();

    await clickIn(dialog(), "在网页上打开");
    expect(callsOf(ipc, "plugin:opener|open_url")).toEqual([{ url }]);
    expect(launcher.state.toasts.filter((t) => t.tone === "error")).toEqual([]);

    ipc.overrides.set("plugin:opener|open_url", () => {
      throw new IpcError("internal", "没有默认浏览器");
    });
    await clickIn(dialog(), "在网页上打开");
    expect(launcher.state.toasts.filter((t) => t.tone === "error").map((t) => [t.title, t.body])).toEqual([["无法打开网页", "没有默认浏览器"]]);
  });

  describe("整合包本体要手动下载时的提前说明", () => {
    const NOTE = "作者不允许启动器直接下载此整合包。开始安装后将列出需要从 CurseForge 网页手动下载的文件。";
    const LISTED = "作者不允许启动器直接下载此整合包。请从 CurseForge 网页手动下载。";
    const SUMMARY_FAILED = "无法预先读取整合包清单";
    const BODY = {
      project_id: 700,
      file_id: 7001,
      file_name: "生存 2.0.0.zip",
      web_url: "https://www.curseforge.com/minecraft/modpacks/survival/files/7001",
      destination: "生存 2.0.0.zip",
      sha1: "3f786850e387550fdab836ed7e6dc881de23001b",
      fingerprint: 0,
      size: 2048,
    };

    async function openPack(allowed: boolean, summary: () => unknown) {
      const pack = entry("M1", { title: "生存", resource_type: "modpack", loaders: ["fabric"] });
      const v = modVersion("mp-1", { project_id: "M1", version_number: "2.0.0", loaders: ["fabric"], game_versions: ["1.20.1"] });
      pages = () => result([pack]);
      ipc.overrides.set("project_detail", () => detailOf(pack, { latest_version: v, distribution_allowed: allowed }));
      ipc.overrides.set("list_mod_versions", () => ({ versions: [v], truncated: false }));
      ipc.overrides.set("summarize_platform_modpack", summary);
      await mount();
      act(() => card("生存").click());
      await flush();
    }

    const READY_SUMMARY = {
      name: "生存",
      version: "2.0.0",
      minecraft: "1.20.1",
      loader: { kind: "fabric", version: "0.16.5" },
      format: "curseforge",
      pack_bytes: 2048,
      remote_files: 2,
      mod_files: 2,
      remote_bytes: 4096,
      override_files: 0,
      override_bytes: 0,
      bundled_jars: [],
    };

    const blockedSummary = async () => {
      const { IpcError } = await import("../../ipc/errors");
      throw new IpcError("distribution_blocked", "这些文件的作者不允许启动器直接下载，请在 CurseForge 网页手动下载：生存 2.0.0.zip", { files: [BODY] });
    };

    it("摘要报本体受限：只说要手动下载，不当成清单读不出来，也不给重试；安装照常能点，点了走手动下载", async () => {
      await openPack(false, blockedSummary);
      expect(dialog().textContent).toContain(LISTED);
      expect(liveText(dialog())).not.toContain(NOTE);
      expect(liveText(dialog())).not.toContain(SUMMARY_FAILED);
      expect([...dialog().querySelectorAll("button")].some((b) => b.textContent === "重试")).toBe(false);

      const { IpcError } = await import("../../ipc/errors");
      ipc.overrides.set("install_modpack", () => {
        throw new IpcError("distribution_blocked", "原文", { files: [BODY] });
      });
      await clickIn(dialog(), "安装为新实例");
      expect(dialog().textContent).toContain("安装失败：有 1 个文件需要到 CurseForge 网页手动下载");
      expect(liveText(dialog())).not.toContain(LISTED);
      expect(buttonByText("查看这些文件", dialog())).toBeDefined();
    });

    it("工程允许下载、这个版本的本体受限：以摘要为准，同样提前说明", async () => {
      await openPack(true, blockedSummary);
      expect(dialog().textContent).toContain(LISTED);
      expect(liveText(dialog())).not.toContain(SUMMARY_FAILED);
    });

    it("安装前就能打开清单：认领到本体后摘要重读，说明收起、Mod 数出来，没有发起安装", async () => {
      let claimed = false;
      await openPack(false, () => (claimed ? READY_SUMMARY : blockedSummary()));
      ipc.overrides.set("claim_blocked_files", () => {
        claimed = true;
        return { claimed: [{ file_id: 7001, source_path: `${MOCK_DOWNLOADS_DIR}\\生存 2.0.0 (1).zip` }], missing: [] };
      });

      await clickIn(dialog(), "查看这些文件");
      expect(blockedRow("生存 2.0.0.zip").textContent).not.toContain("装到");
      await clickIn(blockedDialog(), "已下载，重新检查");
      expect(callsOf(ipc, "summarize_platform_modpack")).toHaveLength(2);
      await clickIn(blockedDialog(), "继续导入");

      expect(liveText(dialog())).not.toContain(LISTED);
      expect(dialog().textContent).toContain("2 个 Mod");
      expect(callsOf(ipc, "install_modpack")).toEqual([]);
    });

    it("认领完不点继续、直接关掉清单：摘要照样已经重读过", async () => {
      let claimed = false;
      await openPack(false, () => (claimed ? READY_SUMMARY : blockedSummary()));
      ipc.overrides.set("claim_blocked_files", () => {
        claimed = true;
        return { claimed: [{ file_id: 7001, source_path: `${MOCK_DOWNLOADS_DIR}\\生存 2.0.0 (1).zip` }], missing: [] };
      });

      await clickIn(dialog(), "查看这些文件");
      await clickIn(blockedDialog(), "已下载，重新检查");
      await clickIn(blockedDialog(), "关闭");

      expect(liveText(dialog())).not.toContain(LISTED);
    });

    it("清单里没找到本体：摘要不重读，说明还在", async () => {
      await openPack(false, blockedSummary);
      ipc.overrides.set("claim_blocked_files", () => ({ claimed: [], missing: [7001] }));

      await clickIn(dialog(), "查看这些文件");
      await clickIn(blockedDialog(), "已下载，重新检查");

      expect(callsOf(ipc, "summarize_platform_modpack")).toHaveLength(1);
      expect(dialog().textContent).toContain(LISTED);
    });

    it("工程标着不允许、摘要还没到：先按工程标记说明，还没有清单可开", async () => {
      await openPack(false, () => new Promise(() => {}));
      expect(dialog().textContent).toContain(NOTE);
      expect([...dialog().querySelectorAll("button")].some((b) => b.textContent === "查看这些文件")).toBe(false);
    });

    describe("打开了「自动下载受限的 CurseForge 文件」", () => {
      beforeEach(() => {
        ipc.overrides.set("get_config", () => configDto({ selected_version: "生存", download_restricted_curseforge_files: true }));
      });

      it("工程标着不允许、摘要还没到：不按工程标记预告，面板照常", async () => {
        await openPack(false, () => new Promise(() => {}));
        expect(liveText(dialog())).toContain("整合包始终单独创建一个实例");
        expect(liveText(dialog())).not.toContain(NOTE);
        expect(liveText(dialog())).not.toContain(LISTED);
        expect(buttonByText("安装为新实例", dialog()).disabled).toBe(false);
      });

      it("摘要报本体受限（拼出的地址也下不到）：照旧按摘要给的清单说明，清单打得开", async () => {
        await openPack(false, blockedSummary);
        expect(liveText(dialog())).toContain(LISTED);
        expect(liveText(dialog())).not.toContain(NOTE);
        await clickIn(dialog(), "查看这些文件");
        expect([...blockedDialog().querySelectorAll("li")].map((li) => li.textContent?.startsWith("生存 2.0.0.zip"))).toEqual([true]);
      });
    });

    it("切换「自动下载受限的 CurseForge 文件」后摘要重读：打开后本体读得到，说明收起；关回去又报要手动下载", async () => {
      let restricted = false;
      ipc.overrides.set("get_config", () => configDto({ selected_version: "生存", download_restricted_curseforge_files: restricted }));
      // 假后端：摘要按配置里的开关决定本体受限时报不报 distribution_blocked
      ipc.overrides.set("update_config", (args) => {
        if (typeof args.downloadRestrictedCurseforgeFiles === "boolean") restricted = args.downloadRestrictedCurseforgeFiles;
        return null;
      });
      await openPack(false, () => (restricted ? READY_SUMMARY : blockedSummary()));
      expect(liveText(dialog())).toContain(LISTED);
      expect(callsOf(ipc, "summarize_platform_modpack")).toHaveLength(1);

      await act(async () => {
        await launcher.actions.updateSettings({ downloadRestrictedCurseforgeFiles: true });
        await settle(20);
      });
      expect(callsOf(ipc, "summarize_platform_modpack")).toHaveLength(2);
      expect(liveText(dialog())).not.toContain(LISTED);
      expect(liveText(dialog())).toContain("2 个 Mod");

      await act(async () => {
        await launcher.actions.updateSettings({ downloadRestrictedCurseforgeFiles: false });
        await settle(20);
      });
      expect(callsOf(ipc, "summarize_platform_modpack")).toHaveLength(3);
      expect(liveText(dialog())).toContain(LISTED);
      expect(callsOf(ipc, "update_config")).toEqual([{ downloadRestrictedCurseforgeFiles: true }, { downloadRestrictedCurseforgeFiles: false }]);
    });

    it("工程标着不允许、这个版本的摘要读到了：本体拿得到，不说明", async () => {
      await openPack(false, () => READY_SUMMARY);
      expect(liveText(dialog())).not.toContain(NOTE);
      expect(liveText(dialog())).not.toContain(SUMMARY_FAILED);
    });

    it("工程允许、摘要因别的原因失败：照旧写清单读不出来并给重试，不说要手动下载", async () => {
      const { IpcError } = await import("../../ipc/errors");
      await openPack(true, () => Promise.reject(new IpcError("network_failed", "连接超时")));
      expect(liveText(dialog())).not.toContain(NOTE);
      expect(dialog().textContent).toContain(SUMMARY_FAILED);
      expect(buttonByText("重试", dialog())).toBeDefined();
    });
  });

  it("CurseForge 整合包本体就需要手动下载：清单照常列出这个包，不写落点目录；找到后重新安装", async () => {
    const { IpcError } = await import("../../ipc/errors");
    const PACK: BlockedFileDto[] = [
      {
        project_id: 700,
        file_id: 7001,
        file_name: "生存 2.0.0.zip",
        web_url: "https://www.curseforge.com/minecraft/modpacks/survival/files/7001",
        destination: "生存 2.0.0.zip",
        sha1: "3f786850e387550fdab836ed7e6dc881de23001b",
        fingerprint: 0,
        size: 2048,
      },
    ];
    const pack = entry("M1", { title: "生存", resource_type: "modpack", loaders: ["fabric"] });
    const v = modVersion("mp-1", { project_id: "M1", version_number: "2.0.0", loaders: ["fabric"], game_versions: ["1.20.1"] });
    pages = () => result([pack]);
    ipc.overrides.set("project_detail", () => detailOf(pack, { latest_version: v }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [v], truncated: false }));
    ipc.overrides.set("summarize_platform_modpack", () => new Promise(() => {}));
    let attempts = 0;
    ipc.overrides.set("install_modpack", () => {
      attempts += 1;
      if (attempts === 1) throw new IpcError("distribution_blocked", "这些文件的作者不允许启动器直接下载，请在 CurseForge 网页手动下载：生存 2.0.0.zip", { files: PACK });
      return new Promise(() => {});
    });
    ipc.overrides.set("claim_blocked_files", () => ({ claimed: [{ file_id: 7001, source_path: `${MOCK_DOWNLOADS_DIR}\\生存 2.0.0 (1).zip` }], missing: [] }));
    await mount();
    act(() => card("生存").click());
    await flush();
    await clickIn(dialog(), "安装为新实例");
    expect(dialog().textContent).toContain("安装失败：有 1 个文件需要到 CurseForge 网页手动下载");

    await clickIn(dialog(), "查看这些文件");
    const row = blockedRow("生存 2.0.0.zip");
    expect(row.textContent).not.toContain("装到");
    await clickIn(blockedDialog(), "已下载，重新检查");
    expect(blockedDialog().textContent).toContain("1 个文件都已找到。");
    await clickIn(blockedDialog(), "重新安装");
    expect(callsOf(ipc, "install_modpack")).toHaveLength(2);
  });
});
