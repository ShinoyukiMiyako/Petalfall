// @vitest-environment jsdom
// @module-tag heavy-page
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import type { InstanceDto } from "../../ipc/instances";
import { IpcError } from "../../ipc/errors";
import { GAME_EXIT_EVENT, type GameExitEvent } from "../../ipc/launch";
import { APP_NAME } from "../../lib/app-info";
import { TOOLTIP_TIMING } from "../../lib/motion";
import type { KnownServerDto, NewsItemDto, PinnedServerDto, PlayDayDto, ServerStatusDto } from "../../state/queries/home";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider, useNav, useShell, type NavApi, type ShellApi } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE, useAppearance, type AppearanceApi } from "../../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../state/launcher";
import { DEFAULT_UI_SHAPE, UiShapeProvider, type UiShape } from "../../state/ui-shape";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcArgs, IpcRecorder } from "../../test/fake-bridge";
import { accountDto, bootOverrides, callsOf, configDto, deferred, emit, instanceDto, resetRecorder, runningGameInfo, settle } from "../../test/launcher";
import { heatLevel } from "../../ui/CalendarHeatmap";
import { MENU_MAX_ACTIONS } from "../../ui/Menu";
import { RemoteImageProvider } from "../../ui/remote-image";
import { barValue } from "./activity";
import { HOME_COPY } from "./copy";
import s from "./home.module.css";
import HomePage from "./index";
import { world } from "./test-data";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;
/** 2026-10-30 是星期五，下午三点。 */
const NOW = new Date(2026, 9, 30, 15, 0, 0).getTime();

let view: Rendered | undefined;
let nav: NavApi;
let shell: ShellApi;
let launcher: LauncherApi;
let appearance: AppearanceApi;
let instances: InstanceDto[];
let pinned: PinnedServerDto[];
let writeText: ReturnType<typeof vi.fn>;
/** 启动时读到的界面形状：默认没记过。 */
let shape: UiShape;

function Probe() {
  nav = useNav();
  shell = useShell();
  launcher = useLauncher();
  appearance = useAppearance();
  return null;
}

const flush = () =>
  act(async () => {
    await settle();
  });

async function mount(initialAppearance: typeof DEFAULT_APPEARANCE = DEFAULT_APPEARANCE) {
  view = render(
    <AppearanceProvider initial={initialAppearance}>
      <UiShapeProvider initial={shape}>
        <LauncherProvider>
          <ShellProvider>
            <RemoteImageProvider resolve={async (url) => url}>
              <Probe />
              <HomePage route={{ page: "home" }} />
            </RemoteImageProvider>
            <OverlayRoot />
          </ShellProvider>
        </LauncherProvider>
      </UiShapeProvider>
    </AppearanceProvider>,
  );
  await flush();
}

function day(date: string, entries: [string, number][]): PlayDayDto {
  return { date, minutes: entries.reduce((t, [, m]) => t + m, 0), instances: entries.map(([version_id, minutes]) => ({ version_id, minutes })) };
}

const PLAY_DAYS: PlayDayDto[] = [
  day("2026-10-20", [["创造", 15]]),
  day("2026-10-26", [["生存", 120]]),
  day("2026-10-28", [["已删除", 30]]),
  day("2026-10-29", [["创造", 40]]),
  day("2026-10-30", [["生存", 95]]),
];

const NEWS: NewsItemDto[] = [
  { id: "n-live", title: "Minecraft Live 回顾", summary: "直播内容一览。", date: NOW - 3 * DAY, tag: "event", thumbnail_url: null, game_version: null },
  { id: "n-1211", title: "Minecraft 1.21.1", summary: "修复若干问题。", date: NOW - DAY, tag: "release", thumbnail_url: null, game_version: "1.21.1" },
  { id: "n-263", title: "Minecraft 26.3", summary: "新的方块与生物。", date: NOW - 2 * DAY, tag: "release", thumbnail_url: null, game_version: "26.3" },
];

const KNOWN = (): KnownServerDto[] => [
  { name: "晨星", address: "play.example", pinned: pinned.some((p) => p.address === "play.example") },
  { name: "本地", address: "localhost", pinned: pinned.some((p) => p.address === "localhost") },
];

function ping(address: string): ServerStatusDto {
  const base = { address, version_name: null, motd: null, favicon: null, checked_at: NOW, error: null };
  if (address === "play.example") {
    return { ...base, reachable: true, latency_ms: 38, online: 127, max: 500, version_name: "Paper 1.21.4", motd: "第六周目开荒中", last_seen_at: NOW, last_online: 127 };
  }
  return { ...base, reachable: false, latency_ms: null, online: null, max: null, last_seen_at: NOW - 2 * HOUR, last_online: 12_000, error: "连接被拒绝" };
}

beforeEach(() => {
  vi.useFakeTimers({ now: NOW });
  resetRecorder(ipc);
  shape = DEFAULT_UI_SHAPE;
  stubResizeObserver();
  stubMatchMedia(false);
  stubCanvas();
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  writeText = vi.fn(async () => undefined);
  Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });

  instances = [
    instanceDto("生存", { loaders: [{ kind: "fabric", version: "0.16.9" }], mc_version: "1.21.1", playtime_min: 2480, last_played_at: NOW - 2 * MINUTE, mod_count: 78, world_count: 2 }),
    instanceDto("创造", { mc_version: "1.20.1", playtime_min: 60, last_played_at: NOW - 2 * HOUR }),
    instanceDto("空岛", { mc_version: "1.21.1", created_at: NOW - DAY }),
    instanceDto("红石", { mc_version: "1.19.2", playtime_min: 10, last_played_at: NOW - 3 * DAY }),
  ];
  pinned = [{ name: "晨星", address: "play.example", instance: null }];
  bootOverrides(ipc, { instances, config: configDto({ selected_version: "生存" }) });
  ipc.overrides.set("list_instances", () => instances);
  ipc.overrides.set("list_screenshots", () => []);
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("skin_info", () => null);
  ipc.overrides.set("play_stats", (args: IpcArgs) => {
    const range = args.range as { from: string; to: string };
    return { from: range.from, to: range.to, days: PLAY_DAYS, total_minutes: 300, instances: [] };
  });
  ipc.overrides.set("list_news", () => ({ items: NEWS, fetched_at: NOW, offline: false, launcher_error: null }));
  ipc.overrides.set("list_pinned_servers", () => pinned);
  ipc.overrides.set("set_pinned_servers", (args: IpcArgs) => {
    pinned = args.servers as PinnedServerDto[];
    return pinned;
  });
  ipc.overrides.set("list_known_servers", () => KNOWN());
  ipc.overrides.set("ping_servers", () => pinned.map((p) => ping(p.address)));
  ipc.overrides.set("list_instance_content", () => ({
    resource_packs: [],
    shader_packs: [],
    worlds: [world("New World", { name: "海岛据点", last_played: NOW - 2 * MINUTE }), world("旧档", { last_played: NOW - 9 * DAY })],
  }));
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

const text = () => document.body.textContent as string;

/** 浏览器报告的联网状态：改返回值后发出对应事件，订阅方立即重算。 */
function setOnline(onLine: boolean) {
  vi.spyOn(navigator, "onLine", "get").mockReturnValue(onLine);
  act(() => {
    window.dispatchEvent(new Event(onLine ? "online" : "offline"));
  });
}
/** 窗口最小化或还原：改读数后发出 visibilitychange，宿主把 WebView2 设为不可见或可见时页面收到的就是它。 */
function setPageVisibility(state: DocumentVisibilityState) {
  vi.spyOn(document, "visibilityState", "get").mockReturnValue(state);
  act(() => {
    document.dispatchEvent(new Event("visibilitychange"));
  });
}
const buttonByLabel = (label: string) => {
  const el = document.querySelector<HTMLElement>(`[aria-label="${label}"]`);
  if (el === null) throw new Error(`找不到名称为 ${label} 的元素`);
  return el;
};
const buttonByText = (label: string, root: ParentNode = document) => {
  const el = [...root.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.trim() === label);
  if (el === undefined) throw new Error(`找不到按钮 ${label}`);
  return el;
};
const click = (el: Element) =>
  act(() => {
    el.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 }));
  });
const openMenu = async (trigger: HTMLElement) => {
  act(() => trigger.focus());
  click(trigger);
  await flush();
};
/** 退场动画期间旧菜单还在文档里，取未在退场的那一个。 */
const menuItems = () => [...document.querySelectorAll<HTMLElement>(':not([data-exiting]) > [role="menu"] [role="menuitem"]')];
const menuItem = (prefix: string) => {
  const item = menuItems().find((el) => el.textContent?.startsWith(prefix));
  if (item === undefined) throw new Error(`菜单里找不到 ${prefix}`);
  return item;
};
const dialog = () => {
  const all = [...document.querySelectorAll<HTMLElement>('[role="dialog"]')];
  return all.length === 0 ? null : all[all.length - 1];
};
function typeInto(input: HTMLInputElement, value: string) {
  const descriptor = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  if (descriptor === undefined || descriptor.set === undefined) throw new Error("jsdom 的 input 没有 value 设置器");
  const set = descriptor.set;
  act(() => {
    set.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
/** 近 7 天花期的七个日位，按页面上的先后。 */
const weekDays = () => [...document.querySelectorAll<HTMLButtonElement>('[aria-label="近 7 天每日游玩时长"] button')];
const weekDay = (datePrefix: string) => {
  const el = weekDays().find((b) => b.getAttribute("aria-label")?.startsWith(datePrefix));
  if (el === undefined) throw new Error(`找不到 ${datePrefix} 的日位`);
  return el;
};
/** 日位图形区里画的是什么：花期图形的档位（数字），或没玩那天的圆点（0）。两样都在、都不在都算错。 */
const bloomLevel = (day: HTMLElement): number => {
  const slot = day.querySelector<HTMLElement>(`.${s.weekSlot}`);
  if (slot === null) throw new Error("日位里没有图形区");
  const dot = slot.querySelector(`.${s.weekDot}`);
  const art = slot.querySelector("[data-level]");
  if ((dot === null) === (art === null)) throw new Error(`图形区里圆点与花应当二选一：${slot.innerHTML}`);
  return dot !== null ? 0 : Number(art?.getAttribute("data-level"));
};
/** 日位图形区上方那一行写的时长；没写时为空串。空着的一行必须带透明占位标记，写了字的不能带。 */
const dayValue = (day: HTMLElement): string => {
  const el = day.querySelector<HTMLElement>(`.${s.weekValue}`);
  if (el === null) throw new Error("日位里没有时长一行");
  const value = el.textContent;
  if (value === null) throw new Error("时长一行没有文字内容");
  if ((value === "") !== el.hasAttribute("data-empty")) throw new Error(`时长一行的文字与占位标记对不上：「${value}」`);
  return value;
};

describe("主页：问候与继续游玩", () => {
  it("问候当前账户，右上垫半透明樱花枝，底栏展示生涯累计、今日连续时长与近 7 天花期", async () => {
    await mount();
    expect(document.querySelector("h1")?.textContent).toBe("下午好，Steve");
    expect(text()).toContain("10月30日 · 星期五");
    expect(text()).toContain("离线账户");
    expect(text()).toContain("43 小时累计游玩");
    // 今日时长与连续天数各带一份短写，露出哪一种由样式表按宽度定
    const rhythm = [...document.querySelectorAll(`.${s.greetStat}`)][1];
    expect([...rhythm.querySelectorAll(`.${s.fitFull}`)].map((el) => el.textContent)).toEqual(["1 小时 35 分钟", "今天 · 连续 3 天"]);
    expect([...rhythm.querySelectorAll(`.${s.fitShort}`)].map((el) => el.textContent)).toEqual(["1.5 小时", "今天 · 3 天"]);
    expect(document.querySelector(`.${s.greetBranch}[data-mirror][data-dim]`)).not.toBeNull();
  });

  it("继续游玩的「实例详情」保留大号点击区域，透明底，点击打开当前实例的概览", async () => {
    await mount();
    const details = buttonByText("实例详情");
    expect(details.dataset.variant).toBe("ghost");
    expect(details.dataset.size).toBe("lg");
    expect(details.classList.contains(s.heroDetails)).toBe(true);
    click(details);
    expect(nav.route).toEqual({ page: "instance", id: "生存", tab: "overview" });
  });

  it("下载行：暂停着的单列，不算下载中；开始了的全都暂停着时总进度条换成 warn", async () => {
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    await mount();
    await act(async () => {
      await launcher.actions.repairInstance("创造");
      await launcher.actions.repairInstance("红石");
      await settle();
    });
    const [first, second] = launcher.state.tasks;
    const bar = () => buttonByLabel("下载总进度");
    expect(text()).toContain("2 个下载中");
    expect(bar().dataset.tone).toBe("info");

    await act(async () => {
      await launcher.actions.pauseTask(first.id);
      await settle();
    });
    expect(text()).toContain("1 个下载中，1 个已暂停");
    expect(bar().dataset.tone).toBe("info");

    await act(async () => {
      await launcher.actions.pauseTask(second.id);
      await settle();
    });
    expect(text()).toContain("2 个下载已暂停");
    expect(text()).not.toContain("个下载中");
    expect(bar().dataset.tone).toBe("warn");
  });

  it("下载行：只有存档备份这类本地任务在跑时说任务进行中，不说成下载", async () => {
    ipc.overrides.set("backup_world", () => new Promise(() => undefined));
    await mount();
    await act(async () => {
      await launcher.actions.backupWorld("生存", "New World", "海岛据点");
      await settle();
    });
    expect(launcher.state.tasks.map((t) => t.status)).toEqual(["running"]);
    expect(text()).toContain("1 个任务进行中");
    expect(text()).not.toContain("个下载中");
  });

  it("下载行：开始了的全都暂停着、另有任务在排队时，排队的单列，不算进下载中", async () => {
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    ipc.overrides.set("backup_world", () => new Promise(() => undefined));
    await mount();
    // 补全占着「生存」，同一实例上的备份只能排队
    await act(async () => {
      await launcher.actions.repairInstance("生存");
      await launcher.actions.backupWorld("生存", "New World", "海岛据点");
      await settle();
    });
    const [repair] = launcher.state.tasks;
    expect(launcher.state.tasks.map((t) => t.status)).toEqual(["running", "queued"]);
    expect(text()).toContain("1 个下载中，1 个排队");

    await act(async () => {
      await launcher.actions.pauseTask(repair.id);
      await settle();
    });
    expect(text()).toContain("1 个下载已暂停，1 个排队");
    expect(text()).not.toContain("个下载中");
    expect(buttonByLabel("下载总进度").dataset.tone).toBe("warn");
  });

  it("大卡显示当前实例的名称、版本、加载器、Mod 数、累计时长与最近玩的存档", async () => {
    await mount();
    expect(document.querySelector("h2")?.textContent).toBe("生存");
    expect(text()).toContain("上次 2 分钟前");
    for (const fragment of ["1.21.1", "Fabric", "0.16.9", "78 个 Mod", "累计 41 小时 20 分钟", "存档「海岛据点」"]) expect(text()).toContain(fragment);
  });

  it("实例一个存档都没有：不读存档目录，信息行只写累计时长；游戏退出后数到了新存档才去读", async () => {
    instances = instances.map((i) => (i.id === "生存" ? { ...i, world_count: 0 } : i));
    await mount();
    expect(callsOf(ipc, "list_instance_content")).toEqual([]);
    expect(text()).toContain("累计 41 小时 20 分钟");
    expect(text()).not.toContain("存档「");

    instances = instances.map((i) => (i.id === "生存" ? { ...i, world_count: 1, last_played_at: NOW } : i));
    act(() => emit(GAME_EXIT_EVENT, { session_id: "reattach-4242-133000000000000000", version_id: "生存", exit_code: 0, crashed: false, killed: false, duration_ms: 30 * MINUTE } satisfies GameExitEvent));
    await flush();
    expect(callsOf(ipc, "list_instance_content")).toEqual([{ id: "生存" }]);
    expect(text()).toContain("存档「海岛据点」");
  });

  it("大卡落到缺版本 JSON 的实例且存档数不出来：工作目录解析不出来，不读存档目录，也不弹错误", async () => {
    instances = instances.map((i) => (i.id === "生存" ? { ...i, status: "broken", broken_reason: { kind: "missing_json" }, mc_version: null, world_count: null, mod_count: null } : i));
    ipc.overrides.set("list_instance_content", () => {
      throw new IpcError("instance_failed", "实例 生存 的版本 JSON 不可用：缺少版本 JSON");
    });
    await mount();
    expect(document.querySelector("h2")?.textContent).toBe("生存");
    expect(callsOf(ipc, "list_instance_content")).toEqual([]);
    expect(launcher.state.toasts).toEqual([]);
  });

  it("大卡落到正在安装的实例（目录已建好、版本 JSON 还没写）：不读存档目录，也不弹错误", async () => {
    instances = instances.map((i) =>
      i.id === "生存" ? { ...i, status: "broken", broken_reason: { kind: "missing_json" }, activity: "installing", mc_version: null, world_count: null, mod_count: null } : i,
    );
    ipc.overrides.set("list_instance_content", () => {
      throw new IpcError("instance_failed", "实例 生存 的版本 JSON 不可用：缺少版本 JSON");
    });
    await mount();
    expect(document.querySelector("h2")?.textContent).toBe("生存");
    expect(callsOf(ipc, "list_instance_content")).toEqual([]);
    expect(launcher.state.toasts).toEqual([]);
  });

  it("未完成但版本 JSON 还在的实例数得出存档：照常读，信息行写存档名", async () => {
    instances = instances.map((i) =>
      i.id === "生存" ? { ...i, incomplete: { kind: "repair", outcome: "pending", started_at: NOW - MINUTE, spec: null, error: null }, world_count: 2 } : i,
    );
    await mount();
    expect(callsOf(ipc, "list_instance_content")).toEqual([{ id: "生存" }]);
    expect(text()).toContain("存档「海岛据点」");
  });

  it("整合包实例：大卡挂出整合包名与版本，让出 Mod 数", async () => {
    instances = instances.map((i) =>
      i.id === "生存" ? { ...i, modpack: { platform: "modrinth", project_id: "1KVo5zza", version_id: "v6", name: "Fabulously Optimized", version: "6.2.0" } } : i,
    );
    await mount();
    const meta = document.querySelector("h2")?.nextElementSibling as HTMLElement;
    expect([...meta.children].map((el) => el.textContent)).toEqual(["1.21.1", "Fabric0.16.9", "Fabulously Optimized 6.2.0"]);
    expect(text()).not.toContain("78 个 Mod");
  });

  it("大卡固定显示最晚启动的实例（忽略旧的 selected_version），去掉「换一个」，支持点右侧纵向刻度与键盘方向键切换，序号印在每张卡自己的右上角", async () => {
    bootOverrides(ipc, { instances, config: configDto({ selected_version: "红石" }) });
    ipc.overrides.set("list_instances", () => instances);
    await mount();
    const card = document.querySelector(`.${s.heroLoadable}`)?.closest<HTMLElement>("[data-span]") as HTMLElement;
    const front = () => card.querySelector<HTMLElement>(`.${s.slotCard}[data-role="front"]`) as HTMLElement;
    const liveTitle = () => front().querySelector("h2")?.textContent;
    const badge = () => front().querySelector(`.${s.deckBadge}`)?.textContent;
    expect(liveTitle()).toBe("生存");
    expect([...card.querySelectorAll("button")].some((b) => b.textContent?.includes("换一个"))).toBe(false);
    expect(badge()).toBe("1/4");
    const dots = [...card.querySelectorAll<HTMLButtonElement>(`.${s.slotDot}`)];
    expect(dots).toHaveLength(4);
    expect(dots[0].dataset.active).toBe("true");

    // 点右侧纵向刻度轨的第 2 个刻度直接滑到「创造」，不写回全局配置
    click(dots[1]);
    await flush();
    expect(callsOf(ipc, "update_config")).toEqual([]);
    expect(liveTitle()).toBe("创造");
    expect(badge()).toBe("2/4");

    // 卡槽舞台聚焦时 ArrowDown 切到第 3 个「红石」（已启动过的排在从未启动过的「空岛」前面）
    const stage = card.querySelector<HTMLElement>(`.${s.heroFrame}`) as HTMLElement;
    expect(stage.tabIndex).toBe(0);
    act(() => {
      stage.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    });
    expect(liveTitle()).toBe("红石");
    expect(badge()).toBe("3/4");
  });

  it("没有账户：写「尚未登录账户」，「添加账户」去账户页；没有实例：空状态的主按钮打开新建流程", async () => {
    bootOverrides(ipc, { accounts: [], instances: [] });
    instances = [];
    await mount();
    expect(document.querySelector("h1")?.textContent).toBe("下午好");
    expect(text()).toContain("尚未登录账户");
    expect(text()).toContain("暂无可继续的实例");
    click(buttonByText("新建实例"));
    expect(shell.createInstance).toEqual({ open: true, preset: null });
    click(buttonByText("添加账户"));
    expect(nav.route).toEqual({ page: "accounts" });
  });

  it("没有实例：空状态的「导入整合包」去发现页的整合包", async () => {
    bootOverrides(ipc, { instances: [] });
    instances = [];
    await mount();
    expect(buttonByText("导入整合包").getAttribute("data-variant")).toBe("secondary");
    click(buttonByText("导入整合包"));
    expect(nav.route).toEqual({ page: "discover", kind: "modpack" });
  });
});

describe("主页：当前目录没有实例", () => {
  const dir = (name: string, version_count: number | null, extra: { is_current?: boolean; available?: boolean } = {}) => ({
    name,
    path: `D:\\${name}\\.minecraft`,
    is_current: extra.is_current === true,
    available: extra.available !== false,
    version_count,
  });
  const current = dir("默认目录", 0, { is_current: true });

  beforeEach(() => {
    bootOverrides(ipc, { instances: [] });
    instances = [];
  });

  it("别的目录里有版本：点名它，主按钮切过去，新建实例退为次按钮", async () => {
    ipc.overrides.set("list_game_directories", () => [current, dir("HMCL", 3), dir("PCL2", 12)]);
    await mount();
    expect(text()).toContain("此目录中暂无实例");
    expect(text()).toContain("「PCL2」中有 12 个版本。切换时不会移动文件。");
    expect(text()).not.toContain("暂无可继续的实例");
    expect(buttonByText("切换到 PCL2").getAttribute("data-variant")).toBe("primary");
    expect(buttonByText("新建实例").getAttribute("data-variant")).toBe("secondary");
    // 这一面的正文不提整合包，也不给导入按钮
    expect(() => buttonByText("导入整合包")).toThrow();
  });

  it("主按钮走切换流程：确认之后才切到那个目录", async () => {
    ipc.overrides.set("list_game_directories", () => [current, dir("PCL2", 12)]);
    await mount();
    click(buttonByText("切换到 PCL2"));
    await flush();
    expect(text()).toContain("切换到「PCL2」？");
    expect(callsOf(ipc, "set_game_directory")).toEqual([]);
    click(buttonByText("切换"));
    await flush();
    expect(callsOf(ipc, "set_game_directory")).toEqual([{ path: "D:\\PCL2\\.minecraft" }]);
  });

  it("别的目录空着、访问不到或读不到版本数：维持原来的说法", async () => {
    ipc.overrides.set("list_game_directories", () => [current, dir("空的", 0), dir("移动硬盘", 30, { available: false }), dir("无法读取", null)]);
    await mount();
    expect(text()).toContain("暂无可继续的实例");
    expect(text()).not.toContain("切换到");
    expect(buttonByText("新建实例").getAttribute("data-variant")).toBe("primary");
  });

  it("目录列表读不出：不挡新建实例", async () => {
    ipc.overrides.set("list_game_directories", () => {
      throw new IpcError("io", "读不出");
    });
    await mount();
    expect(text()).toContain("暂无可继续的实例");
    expect(buttonByText("新建实例").getAttribute("data-variant")).toBe("primary");
  });

  it("有实例时不读目录列表：探测目录要摸盘", async () => {
    bootOverrides(ipc, { instances: [instanceDto("生存")] });
    instances = [instanceDto("生存")];
    await mount();
    expect(callsOf(ipc, "list_game_directories")).toEqual([]);
  });
});

describe("主页：大卡滚轮多实例与自动跟随最新启动", () => {
  it("滚轮翻到其他实例后，一旦从别处启动了新局，大卡自动回到新启动的实例；重新进入主页也固定回到最晚启动的实例", async () => {
    ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
    await mount();
    const card = document.querySelector(`.${s.heroLoadable}`)?.closest<HTMLElement>("[data-span]") as HTMLElement;
    const frame = card.querySelector<HTMLElement>(`.${s.heroFrame}`) as HTMLElement;
    const liveTitle = () =>
      [...card.querySelectorAll<HTMLElement>(`.${s.heroFace}`)].find((el) => el.closest("[inert]") === null)?.querySelector("h2")?.textContent;
    expect(liveTitle()).toBe("生存");

    // 滚轮向下拨一格浏览「创造」
    act(() => {
      frame.dispatchEvent(new WheelEvent("wheel", { deltaY: 100, deltaMode: 0, bubbles: true, cancelable: true }));
    });
    expect(liveTitle()).toBe("创造");

    // 玩家启动了「红石」：它跃升为最晚启动的实例，卡槽立即切回「红石」，序号是 1/4
    await act(async () => {
      await launcher.actions.launch("红石");
      await settle();
    });
    expect(liveTitle()).toBe("红石");
    expect(card.querySelector(`.${s.slotCard}[data-role="front"] .${s.deckBadge}`)?.textContent).toBe("1/4");
  });

  it("实例很多时：右侧纵向刻度轨最多显示 7 个窗口化刻度，序号到两位数；方向键与滚轮仍能遍历全部实例并循环", async () => {
    instances = Array.from({ length: 10 }, (_, i) =>
      instanceDto(`实例${i + 1}`, { mc_version: "1.21.1", playtime_min: 10, last_played_at: NOW - (i + 1) * MINUTE }),
    );
    bootOverrides(ipc, { instances });
    ipc.overrides.set("list_instances", () => instances);
    await mount();
    const card = document.querySelector(`.${s.heroLoadable}`)?.closest<HTMLElement>("[data-span]") as HTMLElement;
    const stage = card.querySelector<HTMLElement>(`.${s.heroFrame}`) as HTMLElement;
    const liveTitle = () => card.querySelector<HTMLElement>(`.${s.slotCard}[data-role="front"] h2`)?.textContent;
    const badge = () => card.querySelector(`.${s.slotCard}[data-role="front"] .${s.deckBadge}`)?.textContent;
    const key = (name: string) =>
      act(() => {
        stage.dispatchEvent(new KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true }));
      });
    expect(liveTitle()).toBe("实例1");
    expect(badge()).toBe("1/10");
    expect(card.querySelectorAll(`.${s.slotDot}`)).toHaveLength(7);

    act(() => {
      stage.dispatchEvent(new WheelEvent("wheel", { deltaY: 100, deltaMode: 0, bubbles: true, cancelable: true }));
    });
    expect(liveTitle()).toBe("实例2");
    expect(badge()).toBe("2/10");

    key("ArrowUp");
    expect(liveTitle()).toBe("实例1");
    key("ArrowUp");
    expect(liveTitle()).toBe("实例10");
    expect(badge()).toBe("10/10");
    expect(card.querySelectorAll(`.${s.slotDot}`)).toHaveLength(7);
  });
});

describe("主页：游玩日历与近 7 天花期", () => {
  it("两排五卡布局：第一排 4:8 双大卡，wide 档第二排 5:4:3 三卡，无最近游玩条与独立洞察卡", async () => {
    vi.stubGlobal("innerWidth", 1440);
    await mount();
    expect(document.querySelector('section[aria-labelledby="home-recent-title"]')).toBeNull();
    const cards = [...document.querySelectorAll<HTMLElement>("[data-span]")];
    expect(cards).toHaveLength(5);
    expect(cards.map((c) => c.style.getPropertyValue("--card-span-wide"))).toEqual(["4", "8", "5", "4", "3"]);
  });

  it.each([
    ["compact", 960],
    ["regular", 1200],
  ])("%s 档：服务器紧接日历 7:5 同排，资讯排在最后占满下一排", async (tier, width) => {
    vi.stubGlobal("innerWidth", width);
    await mount();
    const cards = [...document.querySelectorAll<HTMLElement>("[data-span]")];
    expect(cards.slice(2).map((c) => c.querySelector("h2")?.textContent)).toEqual(["游玩日历", "固定的服务器", "资讯"]);
    expect(cards.map((c) => c.style.getPropertyValue(`--card-span-${tier}`))).toEqual(["4", "8", "7", "5", "12"]);
  });

  it("副标题是当月天数与合计；当日详情列出当天玩的实例", async () => {
    await mount();
    expect(text()).toContain("2026年10月 · 5 天 · 共 5 小时");
    expect(text()).toContain("10月30日 · 周五");
    expect(document.querySelector('[aria-label="打开「生存」"]')).not.toBeNull();
  });

  it("一天玩了多个实例时，当日详情每行写各自当天的时长，不是当月合计", async () => {
    ipc.overrides.set("play_stats", (args: IpcArgs) => {
      const range = args.range as { from: string; to: string };
      const days = [day("2026-10-29", [["创造", 40]]), day("2026-10-30", [["生存", 95], ["已删除", 20], ["创造", 15]])];
      return { from: range.from, to: range.to, days, total_minutes: 170, instances: [] };
    });
    await mount();
    expect(document.querySelector(`.${s.dayDetail} .${s.dayTime}`)?.textContent).toBe("2 小时 10 分钟");
    const rows = [...document.querySelectorAll(`.${s.dayDetail} li`)];
    expect(rows.map((row) => [row.querySelector("button")?.getAttribute("aria-label"), row.querySelector(`.${s.dayRowTime}`)?.textContent])).toEqual([
      ["打开「生存」", "1 小时 35 分钟"],
      ["打开「创造」", "15 分钟"],
    ]);
  });

  it("今天与昨天都未游玩时：问候卡改显近 30 天常玩加载器，避免摆出双零值；游戏退出有了今日记录后立即切回今日时长", async () => {
    let days = [day("2026-10-26", [["生存", 120]])];
    ipc.overrides.set("play_stats", (args: IpcArgs) => {
      const range = args.range as { from: string; to: string };
      return { from: range.from, to: range.to, days, total_minutes: 120, instances: [] };
    });
    await mount();
    const greetCard = document.querySelector("h1")?.closest<HTMLElement>("[data-span]") as HTMLElement;
    expect(greetCard.textContent).toContain("43 小时");
    expect(greetCard.textContent).toContain("Fabric");
    expect(greetCard.textContent).toContain("常玩加载器");

    days = [...days, day("2026-10-30", [["生存", 30]])];
    act(() => emit(GAME_EXIT_EVENT, { session_id: "reattach-4242-133000000000000000", version_id: "生存", exit_code: 0, crashed: false, killed: false, duration_ms: 30 * MINUTE } satisfies GameExitEvent));
    await flush();
    expect(greetCard.textContent).toContain("30 分钟");
    expect(greetCard.textContent).toContain("今天");
  });

  it("点近 7 天里的一天在日历里选中那天：没玩的日子除写「当天未游玩」外，顺带列出当月常玩实例并可点击直达", async () => {
    await mount();
    const picked = () => weekDays().flatMap((b) => (b.hasAttribute("data-picked") ? [b.getAttribute("aria-label")] : []));
    expect(picked()).toEqual(["10月30日 周五，游玩 1 小时 35 分钟，今天"]);
    click(weekDay("10月28日"));
    expect(picked()).toEqual(["10月28日 周三，游玩 30 分钟"]);
    expect(weekDays().map((b) => b.getAttribute("aria-pressed"))).toEqual(["false", "false", "false", "false", "true", "false", "false"]);
    expect(text()).toContain("10月28日 · 周三");
    expect(text()).toContain("30 分钟");
    expect(text()).toContain("当天游玩的实例已被删除");

    click(weekDay("10月27日"));
    expect(picked()).toEqual(["10月27日 周二，未游玩"]);
    const detail = document.querySelector<HTMLElement>(`.${s.dayDetail}`) as HTMLElement;
    expect(detail.textContent).toContain("当天未游玩");
    expect(detail.textContent).toContain("当月常玩");
    // 时长写在名称下一行，不排在行尾与名称争宽度
    expect([...detail.querySelectorAll("button")].map((row) => [...row.querySelectorAll("span")].flatMap((el) => (el.children.length === 0 && el.textContent !== "" ? [el.textContent] : [])))).toEqual([
      ["生存", "3 小时 35 分钟"],
      ["创造", "55 分钟"],
    ]);
    click(buttonByLabel("打开「创造」"));
    expect(nav.route).toEqual({ page: "instance", id: "创造", tab: "overview" });
  });

  describe("游戏正在运行、时长还没入账", () => {
    const heroWhen = () => document.querySelector(`.${s.slotCard}[data-role="front"] .${s.heroWhen}`)?.textContent;
    const dayTime = () => document.querySelector(`.${s.dayDetail} .${s.dayTime}`)?.textContent;
    const dayDetail = () => document.querySelector(`.${s.dayDetail}`)?.textContent;
    let days: PlayDayDto[];

    beforeEach(() => {
      days = PLAY_DAYS.filter((d) => d.date !== "2026-10-30");
      ipc.overrides.set("play_stats", (args: IpcArgs) => {
        const range = args.range as { from: string; to: string };
        return { from: range.from, to: range.to, days, total_minutes: 205, instances: [] };
      });
      instances = [instanceDto("生存", { playtime_min: 2480, last_played_at: NOW - DAY })];
      bootOverrides(ipc, { instances });
      ipc.overrides.set("list_instances", () => instances);
    });

    const reattach = () => ipc.overrides.set("running_game", () => ({ games: [runningGameInfo({ version_id: "生存" })], broken_records: [] }));

    it("接回的一局：今天写正在游玩，别的日子照旧；退出后换成今天的时长，大卡恢复上次游玩", async () => {
      reattach();
      await mount();
      expect(heroWhen()).toBe("正在游玩");
      expect(dayTime()).toBe("正在游玩");
      expect(dayDetail()).toContain("结束后计入时长");
      expect(dayDetail()).toContain("当月常玩");
      expect(dayDetail()).not.toContain("当天未游玩");

      click(weekDay("10月27日"));
      expect(dayTime()).toBe("当天未游玩");
      expect(dayDetail()).not.toContain("结束后计入时长");
      click(weekDay("10月30日"));
      expect(dayTime()).toBe("正在游玩");

      days = [...days, day("2026-10-30", [["生存", 30]])];
      instances = instances.map((i) => ({ ...i, last_played_at: NOW - 2 * MINUTE }));
      act(() => emit(GAME_EXIT_EVENT, { session_id: "reattach-4242-133000000000000000", version_id: "生存", exit_code: 0, crashed: false, killed: false, duration_ms: 30 * MINUTE } satisfies GameExitEvent));
      await flush();
      expect(heroWhen()).toBe("上次 2 分钟前");
      expect(dayTime()).toBe("30 分钟");
      expect(dayDetail()).not.toContain("结束后计入时长");
    });

    it("一条游玩记录都没有时同样写正在游玩，不写暂无游玩记录", async () => {
      days = [];
      reattach();
      await mount();
      expect(dayTime()).toBe("正在游玩");
      expect(dayDetail()).toContain("结束后计入时长");
      expect(dayDetail()).not.toContain("暂无游玩记录");
      expect(text()).not.toContain("尚未开始");
    });

    it("还在加载时不算在玩，进入运行才换成正在游玩", async () => {
      const launch = deferred<{ pid: number }>();
      ipc.overrides.set("launch_game", () => launch.promise);
      await mount();
      act(() => void launcher.actions.launch("生存"));
      await flush();
      expect(launcher.state.sessions.map((x) => x.phase)).toEqual(["preparing"]);
      expect(heroWhen()).toBe("上次 昨天");
      expect(dayTime()).toBe("当天未游玩");

      launch.resolve({ pid: 4242 });
      await flush();
      expect(launcher.state.sessions.map((x) => x.phase)).toEqual(["running"]);
      expect(heroWhen()).toBe("正在游玩");
      expect(dayTime()).toBe("正在游玩");
    });

    it("今天已有记录：照旧写已入账的时长；大卡只有在跑的那个实例写正在游玩", async () => {
      days = PLAY_DAYS;
      instances = [...instances, instanceDto("创造", { playtime_min: 60, last_played_at: NOW - 2 * DAY })];
      reattach();
      await mount();
      expect(dayTime()).toBe("1 小时 35 分钟");
      expect(dayDetail()).not.toContain("结束后计入时长");
      expect(heroWhen()).toBe("正在游玩");

      click(buttonByLabel("切换到「创造」（第 2/2 个）"));
      await flush();
      expect(heroWhen()).toBe("上次 2 天前");
    });
  });

  it("近 7 天花期：今天是月初时点上个月的那天，日历选中它并翻到上个月", async () => {
    vi.setSystemTime(new Date(2026, 10, 2, 15, 0, 0));
    await mount();
    expect(weekDays().map((b) => b.getAttribute("aria-label")?.split(" ")[0])).toEqual(["10月27日", "10月28日", "10月29日", "10月30日", "10月31日", "11月1日", "11月2日"]);
    expect(text()).toContain("11月2日 · 周一");
    click(weekDay("10月28日"));
    expect(text()).toContain("2026年10月 · 5 天 · 共 5 小时");
    expect(text()).toContain("10月28日 · 周三");
    expect(weekDay("10月28日").hasAttribute("data-picked")).toBe(true);
  });

  it("近 7 天花期：七个日位从左到右排到今天，档位按当天分钟数取、各档边界与日历一致，没玩的日子是圆点、不写时长", async () => {
    const days = [
      day("2026-10-25", [["生存", 1]]),
      day("2026-10-26", [["生存", 59]]),
      day("2026-10-27", [["生存", 60]]),
      day("2026-10-28", [["生存", 119]]),
      day("2026-10-29", [["生存", 120]]),
      day("2026-10-30", [["生存", 200]]),
    ];
    ipc.overrides.set("play_stats", (args: IpcArgs) => {
      const range = args.range as { from: string; to: string };
      return { from: range.from, to: range.to, days, total_minutes: 559, instances: [] };
    });
    await mount();
    const week = weekDays();
    expect(week.map((b) => b.getAttribute("aria-label"))).toEqual([
      "10月24日 周六，无记录",
      "10月25日 周日，游玩 1 分钟",
      "10月26日 周一，游玩 59 分钟",
      "10月27日 周二，游玩 1 小时",
      "10月28日 周三，游玩 1 小时 59 分钟",
      "10月29日 周四，游玩 2 小时",
      "10月30日 周五，游玩 3 小时 20 分钟，今天",
    ]);
    expect(week.map(bloomLevel)).toEqual([0, 1, 1, 2, 2, 3, 4]);
    expect(week.map(dayValue)).toEqual(["", "1m", "59m", "1h", "1.9h", "2h", "3.3h"]);
    for (const b of week) expect([...b.children].map((el) => el.className)).toEqual([s.weekValue, s.weekSlot, s.weekLabel]);
    expect(week.map((b) => b.hasAttribute("data-today"))).toEqual([false, false, false, false, false, false, true]);
    expect(week.map((b) => b.querySelector(`.${s.weekLabel}`)?.textContent)).toEqual(["六", "日", "一", "二", "三", "四", "今"]);
  });

  it("夜樱下日历格、图例与近 7 天的花期图形都按夜樱画，切回日樱一起换回来", async () => {
    ipc.overrides.set("set_appearance", (args: IpcArgs) => ({ mode: "night", accent: "sakura", petals: true, panorama: false, reduce_motion: false, cover_background: "texture", performance_mode: false, ui_scale: "100", log_wrap: false, ...(args.patch as object) }));
    await mount({ ...DEFAULT_APPEARANCE, mode: "night" });
    const modes = () => [...document.querySelectorAll<HTMLElement>("[data-level][data-mode]")].map((el) => el.dataset.mode);
    expect(modes()).toEqual(Array(13).fill("night"));
    expect(weekDays().map(bloomLevel)).toEqual([0, 0, 3, 0, 1, 1, 2]);

    await act(async () => {
      await appearance.setAppearance({ mode: "day" });
    });
    expect(appearance.resolvedMode).toBe("day");
    expect(modes()).toEqual(Array(13).fill("day"));
  });

  it("近 7 天花期：随机的时长下每个日位的档位都与日历的分档一致", async () => {
    const dates = ["2026-10-24", "2026-10-25", "2026-10-26", "2026-10-27", "2026-10-28", "2026-10-29", "2026-10-30"];
    const minutes = dates.map(() => (Math.random() < 0.25 ? 0 : 1 + Math.floor(Math.random() * 400)));
    const days = dates.flatMap((date, i) => (minutes[i] === 0 ? [] : [day(date, [["生存", minutes[i]]])]));
    ipc.overrides.set("play_stats", (args: IpcArgs) => {
      const range = args.range as { from: string; to: string };
      return { from: range.from, to: range.to, days, total_minutes: minutes.reduce((t, m) => t + m, 0), instances: [] };
    });
    await mount();
    expect(weekDays().map(bloomLevel), `分钟数 ${minutes.join(", ")}`).toEqual(minutes.map(heatLevel));
    expect(weekDays().map(dayValue), `分钟数 ${minutes.join(", ")}`).toEqual(minutes.map((m) => (m === 0 ? "" : barValue(m))));
  });

  it("悬停近 7 天里的一天：提示写出日期与时长", async () => {
    await mount();
    act(() => {
      weekDay("10月28日").dispatchEvent(new PointerEvent("pointerover", { bubbles: true }));
    });
    act(() => {
      vi.advanceTimersByTime(TOOLTIP_TIMING.delay);
    });
    const tip = document.querySelector("[role='tooltip']");
    if (tip === null) throw new Error("悬停后没有出现提示");
    expect(tip.textContent).toBe("10月28日 周三，游玩 30 分钟");
  });

  it("停在主页时重扫因数据格式被拒：问候卡累计时长与当日实例换成无法读取，淡出中的旧层留着最后一次的值，不按清空的列表重算", async () => {
    await mount();
    const greetCard = document.querySelector("h1")?.closest<HTMLElement>("[data-span]") as HTMLElement;
    const dayDetail = document.querySelector<HTMLElement>(`.${s.dayDetail}`);
    if (dayDetail === null) throw new Error("找不到当日详情");
    expect(greetCard.textContent).toContain("43 小时累计游玩");

    ipc.overrides.set("list_instances", () => {
      throw new IpcError("game_dir_data_too_new", "游戏目录的数据格式 3 比这一版认得的 2 新", { path: "D:\\Games\\.minecraft", found: 3, supported: 2, written_by: "1.1.0-dev.57", written_by_channel: "dev" });
    });
    await act(async () => {
      await expect(launcher.actions.refreshInstances()).rejects.toThrow("数据格式 3");
    });
    await flush();
    expect(launcher.state.status.instances.kind).toBe("error");
    expect(launcher.state.instances).toEqual([]);

    const leavingStats = [...greetCard.querySelectorAll<HTMLElement>("[inert]")].map((el) => el.textContent);
    expect(leavingStats.some((t) => t?.includes("43 小时累计游玩"))).toBe(true);
    expect(greetCard.textContent).toContain("无法读取实例列表");
    const leavingRows = [...dayDetail.querySelectorAll<HTMLElement>("[inert] [aria-label]")].map((el) => el.getAttribute("aria-label"));
    expect(leavingRows).toEqual(["打开「生存」"]);
    expect(dayDetail.textContent).toContain("无法读取实例列表");
    expect(dayDetail.textContent).not.toContain("当天游玩的实例已被删除");
    expect(text()).not.toContain("0 小时累计游玩");
  });

  it("游戏退出：游玩记录与大卡的存档重取，这一局新建的存档进信息行；单纯重扫实例列表不重取", async () => {
    await mount();
    const stats = callsOf(ipc, "play_stats").length;
    const content = callsOf(ipc, "list_instance_content").length;
    await act(async () => {
      await launcher.actions.refreshInstances();
    });
    await flush();
    expect(callsOf(ipc, "play_stats")).toHaveLength(stats);
    expect(callsOf(ipc, "list_instance_content")).toHaveLength(content);

    ipc.overrides.set("list_instance_content", () => ({
      resource_packs: [],
      shader_packs: [],
      worlds: [world("New World", { name: "海岛据点", last_played: NOW - 2 * MINUTE }), world("新家", { name: "山顶小屋", last_played: NOW })],
    }));
    act(() => emit(GAME_EXIT_EVENT, { session_id: "reattach-4242-133000000000000000", version_id: "生存", exit_code: 0, crashed: false, killed: false, duration_ms: 30 * MINUTE } satisfies GameExitEvent));
    await flush();
    expect(callsOf(ipc, "play_stats")).toHaveLength(stats + 1);
    expect(callsOf(ipc, "list_instance_content").slice(content)).toEqual([{ id: "生存" }]);
    expect(text()).toContain("存档「山顶小屋」");
  });

  it("游玩记录读不出但统计读得出：大卡与问候卡写无法读取，不写尚未游玩与 0 分钟", async () => {
    instances = instances.map((i) => ({ ...i, playtime_min: null, last_played_at: null, play_error: { kind: "play_records", path: "playtime.json", error: "EOF" } }));
    await mount();
    expect(text()).toContain("无法读取上次游玩时间");
    expect(text()).toContain("无法读取累计时长");
    expect(text()).not.toContain("尚未游玩");
    expect(text()).not.toContain("累计 0 分钟");
    const greetCard = document.querySelector("h1")?.closest<HTMLElement>("[data-span]") as HTMLElement;
    expect(greetCard.textContent).toContain("未知累计游玩");
  });

  it("游玩记录读取失败：日历原位报错，重试再请求一次", async () => {
    ipc.overrides.set("play_stats", () => {
      throw new IpcError("io", "playtime.json 读不出来");
    });
    await mount();
    expect(text().match(/游玩记录读取失败/g)).toHaveLength(1);
    expect(text()).toContain("playtime.json 读不出来");
    const before = callsOf(ipc, "play_stats").length;
    click(buttonByText("重试"));
    await flush();
    expect(callsOf(ipc, "play_stats")).toHaveLength(before + 1);
  });
});

describe("主页：资讯", () => {
  /** 在场的启动器资讯提示：退场中的那一条（包在带 inert 的层里淡出）不算。 */
  const liveNotes = () => [...document.querySelectorAll<HTMLElement>('[role="note"]')].filter((el) => el.closest("[inert]") === null);

  it("按发布时刻倒序列出，标签写类型", async () => {
    await mount();
    const titles = [...document.querySelectorAll<HTMLButtonElement>("button")].map((b) => b.textContent).filter((t) => t?.startsWith("Minecraft"));
    expect(titles).toEqual(["Minecraft 1.21.1", "Minecraft 26.3", "Minecraft Live 回顾"]);
    expect(text()).toContain("正式版");
    expect(text()).toContain("活动");
  });

  // List 的根规则清零外边距与内边距，与页面类同一特异性：上距写在 List 上时谁赢看样式表注入顺序，冷启动主页时被清掉，
  // 内容比骨架矮 10、整排跟着缩
  it("列表上方的留白落在包住列表的那一层上，不写在 List 自己身上", async () => {
    await mount();
    const list = buttonByText("Minecraft 1.21.1").closest("ul");
    if (list === null) throw new Error("资讯行不在列表里");
    expect(list.className).not.toMatch(/newsList/);
    expect(list.parentElement?.className).toMatch(/newsList/);
  });

  it("已有该版本的实例：主按钮打开它，先关弹窗再跳转", async () => {
    await mount();
    click(buttonByText("Minecraft 1.21.1"));
    await flush();
    const modal = dialog();
    expect(modal?.textContent).toContain("修复若干问题。");
    click(buttonByText("打开「生存」", modal as HTMLElement));
    await flush();
    expect(nav.route).toEqual({ page: "instance", id: "生存", tab: "overview" });
  });

  it("还没有该版本：主按钮带版本预设打开新建；没有对应版本的资讯只有「关闭」", async () => {
    await mount();
    click(buttonByText("Minecraft 26.3"));
    await flush();
    click(buttonByText("用 26.3 新建实例", dialog() as HTMLElement));
    expect(shell.createInstance).toEqual({ open: true, preset: { mcVersion: "26.3" } });
    act(() => shell.closeCreateInstance());
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    click(buttonByText("Minecraft Live 回顾"));
    await flush();
    const buttons = [...(dialog() as HTMLElement).querySelectorAll("button")].map((b) => b.textContent);
    expect(buttons).toEqual(["关闭"]);
  });

  it("拉取失败且没有缓存：原位错误态，重试再拉一次", async () => {
    ipc.overrides.set("list_news", () => {
      throw new IpcError("network_failed", "连接超时");
    });
    await mount();
    expect(text()).toContain("暂时无法获取资讯");
    expect(text()).toContain("连接超时");
    const before = callsOf(ipc, "list_news").length;
    // 首挂不跳过退避，点了「重试」才要后端立即重取
    expect(callsOf(ipc, "list_news")).toEqual(Array.from({ length: before }, () => ({ retry: false })));
    click(buttonByText("重试"));
    await flush();
    expect(callsOf(ipc, "list_news")).toHaveLength(before + 1);
    expect(callsOf(ipc, "list_news")[before]).toEqual({ retry: true });
  });

  it("只有启动器资讯没拉下来：官方资讯照常列出，底部轻提示原因，重试再拉一次；拉下来后提示消失", async () => {
    let launcherError: { code: string; message: string; detail?: unknown } | null = { code: "network_failed", message: "GitHub 限流", detail: { url: "https://api.github.com/x", status: 403 } };
    ipc.overrides.set("list_news", () => ({ items: NEWS, fetched_at: NOW, offline: false, launcher_error: launcherError }));
    await mount();
    expect(text()).toContain("Minecraft 1.21.1");
    // 整张卡没有切成错误态：没有「暂时无法获取资讯」，「暂时无法获取落樱资讯」只出现在启动器资讯的提示里一次
    expect(text()).not.toContain("暂时无法获取资讯");
    expect(text().split(`暂时无法获取${APP_NAME}资讯`)).toHaveLength(2);
    expect(text()).not.toContain("离线中");
    const note = document.querySelector<HTMLElement>('[role="note"]');
    if (note === null) throw new Error("没有启动器资讯的提示");
    expect(note.textContent).toBe(`暂时无法获取${APP_NAME}资讯：GitHub 限流（403）重试`);
    const before = callsOf(ipc, "list_news").length;
    launcherError = null;
    click(buttonByText("重试", note));
    await flush();
    expect(callsOf(ipc, "list_news")).toHaveLength(before + 1);
    expect(callsOf(ipc, "list_news")[before]).toEqual({ retry: true });
    // 提示退场：淡出期间它还在文档里，但已经 inert、不在场
    expect(liveNotes()).toEqual([]);
    expect(note.closest("[inert]")).not.toBeNull();
    expect(text()).toContain("Minecraft 1.21.1");
  });

  // 官方资讯的磁盘缓存还新鲜（不算离线），启动器资讯没有缓存又取不到：只有 launcher_error，没有 offline
  it("断网时只有启动器资讯没拉下来：恢复联网自动重取一次，拉下来后提示消失", async () => {
    let reachable = false;
    ipc.overrides.set("list_news", () => ({
      items: NEWS,
      fetched_at: NOW,
      offline: false,
      launcher_error: reachable ? null : { code: "network_failed", message: "dns lookup failed", detail: { url: "https://api.github.com/x" } },
    }));
    vi.spyOn(navigator, "onLine", "get").mockReturnValue(false);
    await mount();
    expect(document.querySelector('[role="note"]')?.textContent).toContain(`暂时无法获取${APP_NAME}资讯`);
    expect(callsOf(ipc, "list_news")).toHaveLength(1);

    reachable = true;
    setOnline(true);
    await flush();
    // 恢复联网的那次重取跳过后端退避，否则退避期内拿回来的仍是断网时那次失败
    expect(callsOf(ipc, "list_news")).toEqual([{ retry: false }, { retry: true }]);
    expect(liveNotes()).toEqual([]);
    expect(text()).not.toContain("离线中");
  });

  it("后端给的是缓存：副标题注明离线中", async () => {
    ipc.overrides.set("list_news", () => ({ items: NEWS, fetched_at: NOW - DAY, offline: true, launcher_error: null }));
    await mount();
    expect(text()).toContain("游戏更新与官方活动 · 离线中");
  });

  it("断网又没有缓存：说「需要联网获取」而不是拉取失败；恢复联网自动重取一次", async () => {
    let reachable = false;
    ipc.overrides.set("list_news", () => {
      if (!reachable) throw new IpcError("network_failed", "dns lookup failed");
      return { items: NEWS, fetched_at: NOW, offline: false, launcher_error: null };
    });
    vi.spyOn(navigator, "onLine", "get").mockReturnValue(false);
    await mount();
    expect(text()).toContain("需要联网获取");
    expect(text()).not.toContain("暂时无法获取资讯");
    expect(callsOf(ipc, "list_news")).toHaveLength(1);

    reachable = true;
    setOnline(true);
    await flush();
    expect(callsOf(ipc, "list_news")).toEqual([{ retry: false }, { retry: true }]);
    expect(text()).not.toContain("需要联网获取");
    expect(text()).toContain("Minecraft 1.21.1");
    expect(text()).not.toContain("游戏更新与官方活动 · 离线中");
  });

  it("拿到的是新内容、之后才断网：内容留着，副标题注明离线中；恢复联网不重取", async () => {
    await mount();
    expect(text()).not.toContain("离线中");
    setOnline(false);
    expect(text()).toContain("游戏更新与官方活动 · 离线中");
    expect(text()).toContain("Minecraft 1.21.1");
    setOnline(true);
    await flush();
    expect(text()).not.toContain("离线中");
    expect(callsOf(ipc, "list_news")).toHaveLength(1);
  });
});

describe("主页：固定的服务器", () => {
  async function openEditor(name: string) {
    await openMenu(buttonByLabel(HOME_COPY.serverMore(name)));
    click(menuItem(HOME_COPY.editServer));
    await flush();
    const form = dialog();
    if (form === null) throw new Error("编辑服务器的弹窗没有打开");
    expect(form.textContent).toContain(HOME_COPY.editServerTitle);
    const [nameInput, address] = form.querySelectorAll("input");
    return { form, nameInput, address, save: buttonByText(HOME_COPY.saveServer, form) };
  }

  it("编辑预填名称与地址，保存一次保留顺序和实例，并刷新新地址的测速", async () => {
    const other = { name: "Local", address: "localhost", instance: null };
    pinned = [other, { name: "Play", address: "play.example", instance: "A" }];
    await mount();
    const { form, nameInput, address, save } = await openEditor("Play");
    expect([nameInput.value, address.value]).toEqual(["Play", "play.example"]);
    typeInto(nameInput, "  New  ");
    typeInto(address, " new.example:25570 ");
    const before = callsOf(ipc, "ping_servers").length;
    click(save);
    await flush();
    expect(callsOf(ipc, "set_pinned_servers")).toEqual([{ servers: [other, { name: "New", address: "new.example:25570", instance: "A" }] }]);
    expect(form.closest("[inert]")).not.toBeNull();
    expect(callsOf(ipc, "ping_servers")).toHaveLength(before + 1);
    expect(document.querySelector('[data-server-row="new.example:25570"]:not([inert])')?.textContent).toContain(HOME_COPY.unreachable);
  });

  it("编辑拒绝空地址和其他已固定的地址，允许原地址改名与名称留空", async () => {
    const other = { name: "Other", address: "other.example", instance: "B" };
    pinned = [{ name: "Play", address: "play.example", instance: null }, other];
    await mount();
    const { form, nameInput, address, save } = await openEditor("Play");
    typeInto(address, " ");
    expect(save.getAttribute("aria-disabled")).toBe("true");
    expect(form.textContent).toContain(HOME_COPY.addressRequired);
    for (const conflict of [" OTHER.example ", "other.example:25565"]) {
      typeInto(address, conflict);
      expect(address.getAttribute("aria-invalid")).toBe("true");
      expect(form.textContent).toContain(HOME_COPY.addressDuplicate);
      expect(save.getAttribute("aria-disabled")).toBe("true");
      click(save);
    }
    expect(callsOf(ipc, "set_pinned_servers")).toHaveLength(0);
    typeInto(address, "play.example");
    typeInto(nameInput, "  ");
    click(save);
    await flush();
    expect(callsOf(ipc, "set_pinned_servers")).toEqual([{ servers: [{ name: "", address: "play.example", instance: null }, other] }]);
  });

  it("名称就是地址的服务器：名称框留空，只改地址保存后名称交给后端按新地址补", async () => {
    pinned = [{ name: "old.example:25570", address: "old.example:25570", instance: "A" }];
    await mount();
    const { nameInput, address, save } = await openEditor("old.example:25570");
    expect([nameInput.value, address.value]).toEqual(["", "old.example:25570"]);
    typeInto(address, "new.example");
    click(save);
    await flush();
    expect(callsOf(ipc, "set_pinned_servers")).toEqual([{ servers: [{ name: "", address: "new.example", instance: "A" }] }]);
  });

  it("地址被后端拒绝时保留输入，修正后可以重试", async () => {
    pinned = [{ name: "Play", address: "play.example", instance: null }];
    const write = ipc.overrides.get("set_pinned_servers");
    if (write === undefined) throw new Error("未登记固定服务器的模拟写入");
    ipc.overrides.set("set_pinned_servers", () => {
      throw new IpcError("invalid_argument", "Invalid port");
    });
    await mount();
    const { form, nameInput, address, save } = await openEditor("Play");
    typeInto(nameInput, "New");
    typeInto(address, "play.example:99999");
    click(save);
    await flush();
    expect(form.closest("[inert]")).toBeNull();
    expect([nameInput.value, address.value]).toEqual(["New", "play.example:99999"]);
    expect(launcher.state.toasts.map((t) => [t.tone, t.body])).toEqual([["error", "Invalid port"]]);
    ipc.overrides.set("set_pinned_servers", write);
    typeInto(address, "play.example");
    click(save);
    await flush();
    expect(pinned).toEqual([{ name: "New", address: "play.example", instance: null }]);
    expect(form.closest("[inert]")).not.toBeNull();
  });

  it("上下移动只交换相邻两台，首项不能上移，末项不能下移", async () => {
    const a = { name: "A", address: "a.example", instance: "one" };
    const b = { name: "B", address: "b.example", instance: null };
    const c = { name: "C", address: "c.example", instance: "three" };
    pinned = [a, b, c];
    await mount();
    const order = () => [...document.querySelectorAll("[data-server-row]:not([inert])")].map((row) => row.getAttribute("data-server-row"));
    await openMenu(buttonByLabel(HOME_COPY.serverMore("A")));
    expect(menuItem(HOME_COPY.moveUp).getAttribute("aria-disabled")).toBe("true");
    click(menuItem(HOME_COPY.moveDown));
    await flush();
    expect(order()).toEqual([b.address, a.address, c.address]);
    await openMenu(buttonByLabel(HOME_COPY.serverMore("C")));
    expect(menuItem(HOME_COPY.moveDown).getAttribute("aria-disabled")).toBe("true");
    click(menuItem(HOME_COPY.moveUp));
    await flush();
    expect(order()).toEqual([b.address, c.address, a.address]);
    expect(callsOf(ipc, "set_pinned_servers")).toEqual([{ servers: [b, a, c] }, { servers: [b, c, a] }]);
  });

  // 这张卡在 compact 与 wide 两档最窄：只有在线时的延迟数字可以省，连不上与测速中都得写出来
  it.each([
    ["compact", 960],
    ["wide", 1440],
  ])("%s 档：延迟数字改由信号格的名称与提示说出来，「无法连接」写在上次在线人数的上一行", async (_tier, width) => {
    vi.stubGlobal("innerWidth", width);
    pinned = [
      { name: "晨星", address: "play.example", instance: null },
      { name: "本地", address: "localhost", instance: null },
    ];
    await mount();
    const rowOf = (address: string) => {
      const found = document.querySelector<HTMLElement>(`[data-server-row="${address}"]`);
      if (found === null) throw new Error(`没有 ${address} 这一行`);
      return found;
    };
    const online = rowOf("play.example");
    expect(online.textContent).not.toContain("38 ms");
    const signal = online.querySelector('[role="img"][aria-label="延迟 38 ms"]');
    if (signal === null) throw new Error("信号格没有说明延迟的名称");
    act(() => {
      signal.dispatchEvent(new PointerEvent("pointerover", { bubbles: true }));
    });
    act(() => {
      vi.advanceTimersByTime(TOOLTIP_TIMING.delay);
    });
    expect(document.querySelector("[role='tooltip']")?.textContent).toBe("延迟 38 ms");

    const unreachable = rowOf("localhost");
    expect(unreachable.querySelector(`.${s.ping}`)?.textContent).toBe("无法连接");
    expect(unreachable.querySelector(`.${s.ping} + .${s.serverLastSeen}`)?.textContent).toBe("2 小时前 1.2\u00a0万\u00a0人在线");
    expect(unreachable.querySelector(`.${s.signal}`)).toBeNull();
  });

  it("compact 档：还在测速的行照样写「测速中」", async () => {
    vi.stubGlobal("innerWidth", 960);
    ipc.overrides.set("ping_servers", () => new Promise(() => {}));
    await mount();
    expect(document.querySelector(`[data-server-row="play.example"] .${s.ping}`)?.textContent).toBe("测速中");
  });

  it("名称行悬停给出名称与版本全文；没有版本时只给名称", async () => {
    pinned = [
      { name: "晨星", address: "play.example", instance: null },
      { name: "本地", address: "localhost", instance: null },
    ];
    await mount();
    expect([...document.querySelectorAll<HTMLElement>(`.${s.serverName}`)].map((el) => el.title)).toEqual(["晨星 · Paper 1.21.4", "本地"]);
  });

  it("服务器说明与在线人数悬停给出全文", async () => {
    await mount();
    const row = document.querySelector<HTMLElement>('[data-server-row="play.example"]');
    expect(row?.querySelector<HTMLElement>(`.${s.serverMotd}`)?.title).toBe("第六周目开荒中");
    expect(row?.querySelector<HTMLElement>(`.${s.serverOnline}`)?.title).toBe("127/500 在线");
  });

  it("行写在线人数与延迟；加号从多人列表里固定，更多菜单取消固定", async () => {
    vi.stubGlobal("innerWidth", 1200);
    await mount();
    expect(text()).toContain("1 个 · 在线人数与延迟");
    expect(text()).toContain("127/500 在线");
    expect(text()).toContain("38 ms");
    await openMenu(buttonByLabel("固定服务器"));
    expect(menuItems().map((el) => el.textContent)).toEqual(["本地localhost", "输入地址…"]);
    click(menuItem("本地"));
    await flush();
    expect(callsOf(ipc, "set_pinned_servers").at(-1)).toEqual({
      servers: [
        { name: "晨星", address: "play.example", instance: null },
        { name: "本地", address: "localhost", instance: null },
      ],
    });
    expect(text()).toContain("2 个 · 在线人数与延迟");
    expect(text()).toContain("无法连接");
    expect(text()).toContain("2 小时前 1.2\u00a0万\u00a0人在线");

    await openMenu(buttonByLabel("晨星 的更多操作"));
    click(menuItem("取消固定"));
    await flush();
    expect(callsOf(ipc, "set_pinned_servers").at(-1)).toEqual({ servers: [{ name: "本地", address: "localhost", instance: null }] });
  });

  it("取消固定：焦点在这一行时交给加号，不随退场的行掉回 body", async () => {
    await mount();
    const more = buttonByLabel("晨星 的更多操作");
    act(() => more.focus());
    await openMenu(more);
    click(menuItem("取消固定"));
    await flush();
    expect(callsOf(ipc, "set_pinned_servers").at(-1)).toEqual({ servers: [] });
    expect(document.activeElement).toBe(buttonByLabel("固定服务器"));
  });

  it("取消固定失败：行还在，焦点留给它的「更多」", async () => {
    await mount();
    ipc.overrides.set("set_pinned_servers", () => {
      throw new Error("写不进去");
    });
    const more = buttonByLabel("晨星 的更多操作");
    act(() => more.focus());
    await openMenu(more);
    click(menuItem("取消固定"));
    await flush();
    expect(document.activeElement).toBe(buttonByLabel("晨星 的更多操作"));
  });

  it("全部已固定时加号菜单只有一条禁用说明，「输入地址…」照常可用", async () => {
    pinned = [
      { name: "晨星", address: "play.example", instance: null },
      { name: "本地", address: "localhost", instance: null },
    ];
    await mount();
    await openMenu(buttonByLabel("固定服务器"));
    expect(menuItems().map((el) => el.textContent)).toEqual(["所有服务器都已固定", "输入地址…"]);
    expect(menuItems()[0].getAttribute("aria-disabled")).toBe("true");
    expect(menuItems()[1].hasAttribute("aria-disabled")).toBe(false);
  });

  it("多人列表为空也能输入地址固定：名称留空交给后端用地址代替，地址去掉首尾空白；固定后关掉弹窗", async () => {
    ipc.overrides.set("list_known_servers", () => []);
    await mount();
    await openMenu(buttonByLabel("固定服务器"));
    expect(menuItems().map((el) => el.textContent)).toEqual(["多人游戏列表中暂无服务器", "输入地址…"]);
    click(menuItem("输入地址…"));
    await flush();
    const form = dialog();
    if (form === null) throw new Error("输入地址的弹窗没有打开");
    const pinButton = buttonByText("固定", form);
    // 没填地址时主按钮带原因禁用
    expect(pinButton.getAttribute("aria-disabled")).toBe("true");
    const [, address] = [...form.querySelectorAll<HTMLInputElement>("input")];
    typeInto(address, "  friend.example:25566 ");
    click(buttonByText("固定", form));
    await flush();
    expect(callsOf(ipc, "set_pinned_servers").at(-1)).toEqual({
      servers: [
        { name: "晨星", address: "play.example", instance: null },
        { name: "", address: "friend.example:25566", instance: null },
      ],
    });
    expect(form.closest("[inert]")).not.toBeNull();
  });

  it("先后打开过输入地址、全部服务器与编辑三个弹窗：React 不报重复的 key", async () => {
    const many: KnownServerDto[] = Array.from({ length: MENU_MAX_ACTIONS + 2 }, (_, i) => ({ name: `服${i + 1}`, address: `s${i + 1}.example`, pinned: false }));
    ipc.overrides.set("list_known_servers", () => many);
    const consoleError = vi.spyOn(console, "error");
    await mount();
    for (const label of ["输入地址…", `全部 ${many.length} 台服务器`]) {
      await openMenu(buttonByLabel("固定服务器"));
      click(menuItem(label));
      await flush();
      const opened = dialog();
      if (opened === null) throw new Error(`「${label}」的弹窗没有打开`);
      act(() => {
        document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
      });
      await flush();
      expect(opened.closest("[inert]")).not.toBeNull();
    }
    await openEditor("晨星");
    expect(consoleError.mock.calls.filter(([message]) => String(message).includes("same key"))).toEqual([]);
  });

  it("多人列表里没固定的超过菜单上限：菜单列前几台加「全部 N 台服务器…」，弹窗里每台都能固定，固定一台少一台", async () => {
    const total = MENU_MAX_ACTIONS + 2;
    const inlineCount = MENU_MAX_ACTIONS - 2;
    const many: KnownServerDto[] = Array.from({ length: total }, (_, i) => ({ name: `服${i + 1}`, address: `s${i + 1}.example`, pinned: false }));
    ipc.overrides.set("list_known_servers", () => many.map((k) => ({ ...k, pinned: pinned.some((p) => p.address === k.address) })));
    await mount();
    await openMenu(buttonByLabel("固定服务器"));
    const labels = menuItems().map((el) => el.textContent);
    expect(labels).toHaveLength(MENU_MAX_ACTIONS);
    expect(labels.slice(0, inlineCount)).toEqual(many.slice(0, inlineCount).map((k) => `${k.name}${k.address}`));
    expect(labels.slice(inlineCount)).toEqual([`全部 ${total} 台服务器…`, "输入地址…"]);

    click(menuItem(`全部 ${total} 台服务器`));
    await flush();
    const picker = () => {
      const el = dialog();
      if (el === null || !el.textContent?.includes("从游戏的多人服务器列表中选择")) throw new Error("服务器挑选弹窗没有打开");
      return el;
    };
    // 刚固定的那一行还在淡出，已经标了 inert，不算列表的行
    const pickRows = () => [...picker().querySelectorAll<HTMLButtonElement>('li:not([inert]) > button[aria-label^="固定 "]')];
    expect(pickRows().map((b) => b.getAttribute("aria-label"))).toEqual(many.map((k) => `固定 ${k.name}`));

    click(pickRows()[total - 1]);
    await flush();
    expect(callsOf(ipc, "set_pinned_servers").at(-1)).toEqual({
      servers: [
        { name: "晨星", address: "play.example", instance: null },
        { name: `服${total}`, address: `s${total}.example`, instance: null },
      ],
    });
    // 弹窗不自动关闭：刚固定的这台从列表里消失，其余照常可选
    expect(pickRows()).toHaveLength(total - 1);
    expect(pickRows().some((b) => b.getAttribute("aria-label") === `固定 服${total}`)).toBe(false);

    click(buttonByText("关闭", picker()));
    await flush();
    await openMenu(buttonByLabel("固定服务器"));
    expect(menuItems().at(-2)?.textContent).toBe(`全部 ${total - 1} 台服务器…`);
  });

  // 固定的那一行连同焦点一起从列表里拿掉：焦点不能掉到 body，连续固定多台时停在原位置附近
  it("挑选弹窗：键盘固定一台后焦点移到同一位置的下一行，最后一行移到上一行，列表空了移到「关闭」", async () => {
    const total = MENU_MAX_ACTIONS + 1;
    const many: KnownServerDto[] = Array.from({ length: total }, (_, i) => ({ name: `服${i + 1}`, address: `s${i + 1}.example`, pinned: false }));
    ipc.overrides.set("list_known_servers", () => many.map((k) => ({ ...k, pinned: pinned.some((p) => p.address === k.address) })));
    await mount();
    await openMenu(buttonByLabel("固定服务器"));
    click(menuItem(`全部 ${total} 台服务器`));
    await flush();
    const picker = dialog() as HTMLElement;
    // 挑空时整个列表连同最后一行淡出，那一层带 inert：里面的行同样不算
    const rows = () => [...picker.querySelectorAll<HTMLButtonElement>('li > button[aria-label^="固定 "]')].filter((b) => b.closest("[inert]") === null);
    const focused = () => document.activeElement?.getAttribute("aria-label") ?? document.activeElement?.textContent;
    const pickFocused = async () => {
      const el = document.activeElement;
      if (!(el instanceof HTMLButtonElement) || !picker.contains(el)) throw new Error(`焦点不在挑选弹窗的行上：${String(el?.tagName)}`);
      click(el);
      await flush();
    };

    act(() => rows()[2].focus());
    await pickFocused();
    expect(rows()).toHaveLength(total - 1);
    expect(focused()).toBe("固定 服4");

    act(() => rows()[total - 2].focus());
    expect(focused()).toBe(`固定 服${total}`);
    await pickFocused();
    expect(focused()).toBe(`固定 服${total - 1}`);

    act(() => rows()[0].focus());
    for (let left = rows().length; left > 0; left--) await pickFocused();
    expect(rows()).toHaveLength(0);
    expect(picker.textContent).toContain("所有服务器都已固定");
    // 挑空时列表连同最后一行原地淡出（不可交互），不是同一帧换成空状态
    const leftover = picker.querySelector<HTMLElement>('li > button[aria-label^="固定 "]');
    expect(leftover).not.toBeNull();
    expect(leftover?.closest("[inert]")).not.toBeNull();
    expect(document.activeElement).toBe(buttonByText("关闭", picker));
    expect(pinned).toHaveLength(total + 1);
  });

  it("挑选弹窗：同一行连点两下只固定一次；固定失败报错后这一行回到列表里，可以再点", async () => {
    const total = MENU_MAX_ACTIONS + 2;
    const many: KnownServerDto[] = Array.from({ length: total }, (_, i) => ({ name: `服${i + 1}`, address: `s${i + 1}.example`, pinned: false }));
    ipc.overrides.set("list_known_servers", () => many.map((k) => ({ ...k, pinned: pinned.some((p) => p.address === k.address) })));
    let failNext = false;
    ipc.overrides.set("set_pinned_servers", (args: IpcArgs) => {
      if (failNext) {
        failNext = false;
        throw new IpcError("io", "servers.dat 写不进去");
      }
      pinned = args.servers as PinnedServerDto[];
      return pinned;
    });
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    await mount();
    await openMenu(buttonByLabel("固定服务器"));
    click(menuItem(`全部 ${total} 台服务器`));
    await flush();
    const pickRow = (name: string) => (dialog() as HTMLElement).querySelector<HTMLButtonElement>(`li:not([inert]) > button[aria-label="固定 ${name}"]`);

    const row = pickRow("服3") as HTMLButtonElement;
    click(row);
    click(row);
    await flush();
    expect(callsOf(ipc, "set_pinned_servers")).toHaveLength(1);
    expect(pinned.map((p) => p.address)).toEqual(["play.example", "s3.example"]);
    expect(pickRow("服3")).toBeNull();

    failNext = true;
    click(pickRow("服5") as HTMLButtonElement);
    expect(pickRow("服5")).toBeNull();
    await flush();
    expect(launcher.state.toasts.map((t) => [t.tone, t.body])).toEqual([["error", "servers.dat 写不进去"]]);
    expect(pickRow("服5")).not.toBeNull();
    click(pickRow("服5") as HTMLButtonElement);
    await flush();
    expect(pinned.map((p) => p.address)).toEqual(["play.example", "s3.example", "s5.example"]);
  });

  it("复制地址：写剪贴板并原位显示「已复制」，2 秒后复原，不弹通知", async () => {
    await mount();
    await openMenu(buttonByLabel("晨星 的更多操作"));
    click(menuItem("复制地址"));
    await flush();
    expect(writeText).toHaveBeenCalledWith("play.example");
    await openMenu(buttonByLabel("晨星 的更多操作"));
    expect(menuItem("已复制").textContent).toBe("已复制play.example");
    expect(launcher.state.toasts).toEqual([]);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2000);
    });
    expect(menuItems().some((el) => el.textContent?.startsWith("复制地址"))).toBe(true);
  });

  it("复制地址被剪贴板拒绝：只弹一次「复制失败」带原因，菜单项不换成「已复制」", async () => {
    writeText.mockImplementation(async () => {
      throw new Error("Document is not focused.");
    });
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    await mount();
    await openMenu(buttonByLabel("晨星 的更多操作"));
    click(menuItem("复制地址"));
    await flush();
    expect(launcher.state.toasts.map((t) => [t.tone, t.title, t.body])).toEqual([["error", "复制失败", "Document is not focused."]]);
    await openMenu(buttonByLabel("晨星 的更多操作"));
    expect(menuItem("复制地址").textContent).toBe("复制地址play.example");
  });

  it("主页可见时每 60 秒重测一次", async () => {
    await mount();
    const before = callsOf(ipc, "ping_servers").length;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(60_000);
    });
    expect(callsOf(ipc, "ping_servers")).toHaveLength(before + 1);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(60_000);
    });
    expect(callsOf(ipc, "ping_servers")).toHaveLength(before + 2);
  });

  it("窗口隐藏期间不重测；隐藏跨过了重测周期时，还原立即补测一次，之后周期照常", async () => {
    await mount();
    const before = callsOf(ipc, "ping_servers").length;
    setPageVisibility("hidden");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3 * 60_000);
    });
    expect(callsOf(ipc, "ping_servers")).toHaveLength(before);

    setPageVisibility("visible");
    await flush();
    expect(callsOf(ipc, "ping_servers")).toHaveLength(before + 1);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(60_000);
    });
    expect(callsOf(ipc, "ping_servers")).toHaveLength(before + 2);
  });

  it("隐藏没跨过重测周期：还原不多测，下一个周期到点才测", async () => {
    await mount();
    const before = callsOf(ipc, "ping_servers").length;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10_000);
    });
    setPageVisibility("hidden");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(30_000);
    });
    setPageVisibility("visible");
    await flush();
    expect(callsOf(ipc, "ping_servers")).toHaveLength(before);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(20_000);
    });
    expect(callsOf(ipc, "ping_servers")).toHaveLength(before + 1);
  });

  it("补测只补一次：还原后再隐藏、再还原，没有新跨过周期就不再测", async () => {
    await mount();
    const before = callsOf(ipc, "ping_servers").length;
    setPageVisibility("hidden");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(60_000);
    });
    setPageVisibility("visible");
    await flush();
    expect(callsOf(ipc, "ping_servers")).toHaveLength(before + 1);

    setPageVisibility("hidden");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1_000);
    });
    setPageVisibility("visible");
    await flush();
    expect(callsOf(ipc, "ping_servers")).toHaveLength(before + 1);
  });

  // 单台测速分不出本机断网与服务器宕机：本机离线时整张卡说明本机离线，不把每台都标成无法连接
  it("断网：整卡注明本机离线并暂停测速，每台都不下连通结论，在线人数取上次的结果；恢复联网立即重测一次", async () => {
    pinned = [
      { name: "晨星", address: "play.example", instance: null },
      { name: "本地", address: "localhost", instance: null },
    ];
    vi.stubGlobal("innerWidth", 1200);
    await mount();
    const signals = () => [...document.querySelectorAll<HTMLElement>("[data-quality], [data-state]")].filter((el) => el.className.includes("signal")).map((el) => el.dataset.state);
    expect(text()).toContain("38 ms");
    expect(text()).toContain("无法连接");
    expect(signals()).toEqual(["online", "unreachable"]);
    const before = callsOf(ipc, "ping_servers").length;

    setOnline(false);
    expect(text()).toContain("2 个 · 在线人数与延迟 · 本机离线");
    expect(text()).not.toContain("无法连接");
    expect(text()).not.toContain("38 ms");
    expect(signals()).toEqual(["paused", "paused"]);
    expect(document.querySelectorAll("[data-on]")).toHaveLength(0);
    expect(text()).toContain("127/500 在线");
    expect(text()).toContain("2 小时前 1.2\u00a0万\u00a0人在线");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3 * 60_000);
    });
    expect(callsOf(ipc, "ping_servers")).toHaveLength(before);

    setOnline(true);
    await flush();
    expect(callsOf(ipc, "ping_servers")).toHaveLength(before + 1);
    expect(text()).toContain("2 个 · 在线人数与延迟");
    expect(text()).not.toContain("本机离线");
    expect(text()).toContain("38 ms");
    expect(text()).toContain("无法连接");
    expect(signals()).toEqual(["online", "unreachable"]);
    // 周期重测接着恢复
    await act(async () => {
      await vi.advanceTimersByTimeAsync(60_000);
    });
    expect(callsOf(ipc, "ping_servers")).toHaveLength(before + 2);
  });

  it("断网时进主页测到的全是无法连接：恢复联网重测回来之前每台写「测速中」，不把断网期间的结果当结论", async () => {
    vi.stubGlobal("innerWidth", 1200);
    let reachable = false;
    ipc.overrides.set("ping_servers", () => {
      if (!reachable) return pinned.map((p) => ({ ...ping(p.address), reachable: false, latency_ms: null, online: null, max: null, error: "网络不可达" }));
      return new Promise<ServerStatusDto[]>((resolve) => setTimeout(() => resolve(pinned.map((p) => ping(p.address))), 2_000));
    });
    vi.spyOn(navigator, "onLine", "get").mockReturnValue(false);
    await mount();
    const signals = () => [...document.querySelectorAll<HTMLElement>("[data-state]")].filter((el) => el.className.includes("signal")).map((el) => el.dataset.state);
    expect(text()).toContain("1 个 · 在线人数与延迟 · 本机离线");
    expect(signals()).toEqual(["paused"]);

    reachable = true;
    setOnline(true);
    await flush();
    expect(callsOf(ipc, "ping_servers")).toHaveLength(2);
    expect(text()).not.toContain("本机离线");
    expect(text()).not.toContain("无法连接");
    expect(text()).toContain("测速中");
    expect(signals()).toEqual(["pending"]);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2_000);
    });
    expect(text()).toContain("38 ms");
    expect(text()).not.toContain("测速中");
    expect(signals()).toEqual(["online"]);
  });

  // 结果晚到时行若从一行长成三行，下面的行与提示会被逐行挤下去
  it("测速结果晚到：行先给 MOTD 与在线人数留好位置（加载中），结果到了在同一处换上", async () => {
    ipc.overrides.set("ping_servers", () => new Promise<ServerStatusDto[]>((resolve) => setTimeout(() => resolve(pinned.map((p) => ping(p.address))), 2_000)));
    await mount();
    const row = document.querySelector<HTMLElement>('[data-server-row="play.example"]');
    if (row === null) throw new Error("找不到晨星这一行");
    expect(row.querySelector('[aria-busy="true"]')).not.toBeNull();
    expect(row.textContent).not.toContain("127/500 在线");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2_000);
    });
    expect(document.querySelector('[data-server-row="play.example"]')).toBe(row);
    expect(row.querySelector('[aria-busy="true"]')).toBeNull();
    expect(row.textContent).toContain("第六周目开荒中");
    expect(row.textContent).toContain("127/500 在线");
  });

  it("固定列表晚到：卡头先占住副标题一行，台数到了填进同一行；列表区先是隐身占位的骨架", async () => {
    let release: () => void = () => {
      throw new Error("固定列表的读取还没发出");
    };
    ipc.overrides.set("list_pinned_servers", () => new Promise<PinnedServerDto[]>((resolve) => (release = () => resolve(pinned))));
    await mount();
    const header = [...document.querySelectorAll("h2")].find((h) => h.textContent === "固定的服务器")?.parentElement;
    if (header === undefined || header === null) throw new Error("找不到服务器卡的卡头");
    expect(header.querySelector("[data-reserve]")).not.toBeNull();
    const card = header.closest<HTMLElement>("[data-pad]") as HTMLElement;
    expect(card.querySelector('[aria-busy="true"] [aria-hidden="true"][data-pending]')).not.toBeNull();
    await act(async () => {
      release();
      await settle();
    });
    expect(header.querySelector("[data-reserve]")).toBeNull();
    expect(header.textContent).toContain("1 个 · 在线人数与延迟");
  });

  it("固定列表读取失败：卡头照样占住副标题一行，不比加载中矮；重试读到后台数填进同一行", async () => {
    let failing = true;
    ipc.overrides.set("list_pinned_servers", () => {
      if (failing) throw new IpcError("io_failed", "servers.dat 读不出来");
      return pinned;
    });
    await mount();
    const header = [...document.querySelectorAll("h2")].find((h) => h.textContent === "固定的服务器")?.parentElement;
    if (header === undefined || header === null) throw new Error("找不到服务器卡的卡头");
    const card = header.closest<HTMLElement>("[data-pad]") as HTMLElement;
    expect(card.textContent).toContain("无法读取固定的服务器");
    expect(header.querySelector("[data-reserve]")).not.toBeNull();

    failing = false;
    click(buttonByText("重试", card));
    await flush();
    expect(header.querySelector("[data-reserve]")).toBeNull();
    expect(header.textContent).toContain("1 个 · 在线人数与延迟");
  });

  it("取消固定最后一台：列表连同最后一行原地淡出（带 inert），空状态在同一处淡入", async () => {
    await mount();
    await openMenu(buttonByLabel("晨星 的更多操作"));
    click(menuItem("取消固定"));
    await flush();
    const row = document.querySelector<HTMLElement>('[data-server-row="play.example"]');
    expect(row).not.toBeNull();
    expect(row?.closest("[inert]")).not.toBeNull();
    expect(text()).toContain("暂无固定的服务器");
  });

  it("整批测速失败后重测：重测途中提示留着、「重试」标着忙；重测成功提示退场", async () => {
    let failing = true;
    let release: () => void = () => {
      throw new Error("重测还没发出");
    };
    ipc.overrides.set("ping_servers", () => {
      if (failing) throw new IpcError("invalid_argument", "地址不合法");
      return new Promise<ServerStatusDto[]>((resolve) => (release = () => resolve(pinned.map((p) => ping(p.address)))));
    });
    await mount();
    const liveCallouts = () => [...document.querySelectorAll<HTMLElement>('[data-tone="danger"]')].filter((el) => el.closest("[inert]") === null);
    expect(liveCallouts()).toHaveLength(1);
    // 失败了就不再等结果：行里不留一直转的骨架
    expect(document.querySelector('[data-server-row="play.example"] [aria-busy="true"]')).toBeNull();

    failing = false;
    click(buttonByText("重试", liveCallouts()[0]));
    await flush();
    expect(liveCallouts()).toHaveLength(1);
    expect(liveCallouts()[0].textContent).toContain("地址不合法");
    expect(buttonByText("重试", liveCallouts()[0]).getAttribute("aria-busy")).toBe("true");

    await act(async () => {
      release();
      await settle();
    });
    expect(liveCallouts()).toHaveLength(0);
    expect(text()).toContain("127/500 在线");
  });

  it("没有固定服务器：紧凑空状态", async () => {
    pinned = [];
    await mount();
    expect(text()).toContain("暂无固定的服务器");
    expect(text()).toContain("将常用的服务器固定在此处");
  });

  it("无法测量延迟：危险提示写出后端给的完整原因，不截成两行", async () => {
    const reason = "服务器地址 play.example:99999 不合法：端口必须是 1 到 65535 之间的整数，冒号后面只能写数字，IPv6 地址要用方括号括起来再写端口";
    ipc.overrides.set("ping_servers", () => {
      throw new IpcError("invalid_argument", reason);
    });
    await mount();
    const callouts = [...document.querySelectorAll<HTMLElement>('[data-tone="danger"]')];
    expect(callouts).toHaveLength(1);
    // jsdom 不排版，截不截成两行只能看文字容器上的 data-full；原因是后端原文，截掉后半句就看不出该怎么改地址
    const body = callouts[0].querySelector<HTMLElement>("[data-full]");
    expect(body?.getAttribute("data-full")).toBe("true");
    expect(body?.textContent).toBe(`无法测量延迟：${reason}`);
  });
});

describe("主页：固定服务器的「加入」", () => {
  const SERVER = { kind: "multiplayer", address: "play.example" } as const;

  beforeEach(() => {
    // 红石是 1.20 之前的版本，只能加入服务器、不能进存档，照样能加入；空岛的版本两样都不支持，不该出现在实例选择里
    instances = instances.map((i) =>
      i.id === "红石" ? { ...i, quick_play: { singleplayer: false, multiplayer: true } } : i.id === "空岛" ? { ...i, quick_play: { singleplayer: false, multiplayer: false } } : i,
    );
    ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
    ipc.overrides.set("set_pinned_server_instance", (args: IpcArgs) => {
      pinned = pinned.map((p) => (p.address === args.address ? { ...p, instance: args.instance as string | null } : p));
      return pinned;
    });
  });

  const joinButton = () => buttonByText("加入");
  /** 正在退场的面板还在文档里，取未在退场的那一个。 */
  const picker = (labelPrefix = "选择用于加入") => {
    const el = [...document.querySelectorAll<HTMLElement>('[role="dialog"]:not([data-exiting])')].find((d) => d.getAttribute("aria-label")?.startsWith(labelPrefix));
    return el === undefined ? null : el;
  };
  const shortcutPicker = () => picker("选择「晨星」快捷方式");
  const radios = (root: HTMLElement) => [...root.querySelectorAll<HTMLElement>('[role="radio"]')];
  const commandIndex = (cmd: string) => ipc.calls.findIndex((c) => c.cmd === cmd);

  it("记住的实例可用：点「加入」直接以它启动并进服，不弹实例选择", async () => {
    pinned = [{ name: "晨星", address: "play.example", instance: "创造" }];
    await mount();
    click(joinButton());
    await flush();
    expect(picker()).toBeNull();
    const calls = callsOf(ipc, "launch_game");
    expect(calls).toHaveLength(1);
    expect(calls[0].versionId).toBe("创造");
    expect(calls[0].quickPlay).toEqual(SERVER);
    expect(callsOf(ipc, "set_pinned_server_instance")).toHaveLength(0);
  });

  it("创建桌面快捷方式：用「加入」记住的实例，名称写成「实例名 - 服务器名」，不弹实例选择", async () => {
    pinned = [{ name: "晨星", address: "play.example", instance: "创造" }];
    ipc.overrides.set("create_desktop_shortcut", () => "C:\\Users\\Player\\Desktop\\创造 - 晨星.lnk");
    await mount();
    await openMenu(buttonByLabel("晨星 的更多操作"));
    click(menuItem("创建桌面快捷方式"));
    await flush();
    expect(picker()).toBeNull();
    expect(callsOf(ipc, "create_desktop_shortcut")).toEqual([{ versionId: "创造", quickPlay: SERVER, name: "创造 - 晨星" }]);
    expect(callsOf(ipc, "launch_game")).toHaveLength(0);
  });

  it("创建桌面快捷方式：还没选加入用的实例时先在面板里选，标题与读屏名称说快捷方式，确认键是建快捷方式、不问记不记住，不启动也不保存选择", async () => {
    ipc.overrides.set("create_desktop_shortcut", () => "C:\\Users\\Player\\Desktop\\创造 - 晨星.lnk");
    await mount();
    await openMenu(buttonByLabel("晨星 的更多操作"));
    click(menuItem("创建桌面快捷方式"));
    await flush();
    expect(picker()).toBeNull();
    const panel = shortcutPicker();
    if (panel === null) throw new Error("没有弹出实例选择");
    expect(panel.getAttribute("aria-label")).toBe("选择「晨星」快捷方式使用的实例");
    expect(panel.textContent).toContain("选择快捷方式使用的实例");
    expect(panel.textContent).not.toContain("选择加入用的实例");
    expect(panel.querySelector('[role="radiogroup"]')?.getAttribute("aria-label")).toBe("选择快捷方式使用的实例");
    expect(panel.querySelector('[role="checkbox"]')).toBeNull();
    click(radios(panel)[1]);
    click(buttonByText("创建快捷方式", panel));
    await flush();
    expect(callsOf(ipc, "create_desktop_shortcut")).toEqual([{ versionId: "创造", quickPlay: SERVER, name: "创造 - 晨星" }]);
    expect(callsOf(ipc, "launch_game")).toHaveLength(0);
    expect(callsOf(ipc, "set_pinned_server_instance")).toHaveLength(0);
    expect(shortcutPicker()).toBeNull();
  });

  it("没记住：弹出锚在「加入」上的实例选择，只列能加入的实例（按上次游玩倒序），默认选中当前实例", async () => {
    await mount();
    click(joinButton());
    await flush();
    const panel = picker();
    if (panel === null) throw new Error("没有弹出实例选择");
    expect(panel.getAttribute("aria-label")).toBe("选择用于加入「晨星」的实例");
    expect(panel.textContent).toContain("选择加入用的实例");
    const options = radios(panel);
    const eligible = instances.filter((i) => i.status === "ready" && i.quick_play !== null && i.quick_play.multiplayer);
    expect(options).toHaveLength(eligible.length);
    expect(options.map((o) => o.textContent)).toEqual(["生存· 1.21.1 Fabric", "创造· 1.20.1", "红石· 1.19.2"]);
    expect(options.some((o) => o.textContent?.includes("空岛"))).toBe(false);
    expect(options.map((o) => o.getAttribute("aria-checked"))).toEqual(["true", "false", "false"]);
    const remember = panel.querySelector<HTMLElement>('[role="checkbox"]');
    expect(remember?.getAttribute("aria-checked")).toBe("false");
    expect(callsOf(ipc, "launch_game")).toHaveLength(0);
  });

  it("没记住时「加入」是实例选择的锚点：读屏能知道它弹出对话框、此刻是否展开、展开的是哪一个", async () => {
    await mount();
    const button = joinButton();
    expect(button.getAttribute("aria-haspopup")).toBe("dialog");
    expect(button.getAttribute("aria-expanded")).toBe("false");
    expect(button.hasAttribute("aria-controls")).toBe(false);
    click(button);
    await flush();
    const panel = picker();
    if (panel === null) throw new Error("没有弹出实例选择");
    expect(button.getAttribute("aria-expanded")).toBe("true");
    expect(panel.id).not.toBe("");
    expect(button.getAttribute("aria-controls")).toBe(panel.id);
  });

  it("实例选择开着时再点「加入」：收起面板，不重新打开，也不启动", async () => {
    await mount();
    const button = joinButton();
    click(button);
    await flush();
    const panel = picker();
    if (panel === null) throw new Error("没有弹出实例选择");
    click(radios(panel)[1]);
    click(button);
    await flush();
    expect(picker()).toBeNull();
    expect(button.getAttribute("aria-expanded")).toBe("false");
    expect(callsOf(ipc, "launch_game")).toHaveLength(0);
  });

  it("记住的实例可用时「加入」直接启动，不标弹出对话框", async () => {
    pinned = [{ name: "晨星", address: "play.example", instance: "创造" }];
    await mount();
    const button = joinButton();
    expect(button.hasAttribute("aria-haspopup")).toBe(false);
    expect(button.hasAttribute("aria-expanded")).toBe(false);
  });

  it("选定并勾选「记住此选择」：先保存选择（一次，参数为地址与实例）再启动，之后菜单里出现「更换加入用的实例」", async () => {
    await mount();
    click(joinButton());
    await flush();
    const panel = picker();
    if (panel === null) throw new Error("没有弹出实例选择");
    click(radios(panel)[2]);
    const remember = panel.querySelector<HTMLElement>('[role="checkbox"]');
    if (remember === null) throw new Error("没有「记住此选择」");
    click(remember);
    click(buttonByText("加入服务器", panel));
    await flush();
    expect(callsOf(ipc, "set_pinned_server_instance")).toEqual([{ address: "play.example", instance: "红石" }]);
    expect(commandIndex("set_pinned_server_instance")).toBeLessThan(commandIndex("launch_game"));
    const calls = callsOf(ipc, "launch_game");
    expect(calls.map((a) => [a.versionId, a.quickPlay])).toEqual([["红石", SERVER]]);
    expect(picker()).toBeNull();

    await openMenu(buttonByLabel("晨星 的更多操作"));
    expect(menuItems().map((el) => el.textContent)).toEqual(["复制地址play.example", HOME_COPY.editServer, "更换加入用的实例红石", "不再记住实例", "创建桌面快捷方式", "取消固定"]);
  });

  it("不勾选「记住」：不保存，直接以选定的实例启动", async () => {
    await mount();
    click(joinButton());
    await flush();
    const panel = picker();
    if (panel === null) throw new Error("没有弹出实例选择");
    click(radios(panel)[1]);
    click(buttonByText("加入服务器", panel));
    await flush();
    expect(callsOf(ipc, "set_pinned_server_instance")).toHaveLength(0);
    expect(callsOf(ipc, "launch_game").map((a) => [a.versionId, a.quickPlay])).toEqual([["创造", SERVER]]);
  });

  it("保存选择失败：报「加入用的实例未保存」加原因，并且不启动", async () => {
    ipc.overrides.set("set_pinned_server_instance", () => {
      throw new IpcError("config_write_failed", "配置写入失败");
    });
    await mount();
    click(joinButton());
    await flush();
    const panel = picker();
    if (panel === null) throw new Error("没有弹出实例选择");
    const remember = panel.querySelector<HTMLElement>('[role="checkbox"]');
    if (remember === null) throw new Error("没有「记住此选择」");
    click(remember);
    click(buttonByText("加入服务器", panel));
    await flush();
    expect(callsOf(ipc, "set_pinned_server_instance")).toHaveLength(1);
    expect(callsOf(ipc, "launch_game")).toHaveLength(0);
    expect(launcher.state.toasts.filter((t) => t.tone === "error").map((t) => [t.title, t.body])).toEqual([["加入用的实例未保存", "配置写入失败"]]);
  });

  it("记住的实例已经不在：按没记住处理，点「加入」弹实例选择", async () => {
    pinned = [{ name: "晨星", address: "play.example", instance: "已删除" }];
    await mount();
    click(joinButton());
    await flush();
    expect(picker()).not.toBeNull();
    expect(callsOf(ipc, "launch_game")).toHaveLength(0);
  });

  it("记住的实例已经不在：菜单不写已不存在的 id，说清楚它不在了；点了打开实例选择且默认勾选记住，选定后绑定换成新实例", async () => {
    pinned = [{ name: "晨星", address: "play.example", instance: "已删除" }];
    await mount();
    await openMenu(buttonByLabel("晨星 的更多操作"));
    expect(menuItems().map((el) => el.textContent)).toEqual(["复制地址play.example", HOME_COPY.editServer, "重新选择实例原实例已不存在", "不再记住实例", "创建桌面快捷方式", "取消固定"]);
    click(menuItem("重新选择实例"));
    await flush();
    const panel = picker();
    if (panel === null) throw new Error("没有弹出实例选择");
    expect(panel.querySelector('[role="checkbox"]')?.getAttribute("aria-checked")).toBe("true");
    click(buttonByText("加入服务器", panel));
    await flush();
    expect(callsOf(ipc, "set_pinned_server_instance")).toEqual([{ address: "play.example", instance: "生存" }]);
    expect(callsOf(ipc, "launch_game").map((a) => [a.versionId, a.quickPlay])).toEqual([["生存", SERVER]]);

    await openMenu(buttonByLabel("晨星 的更多操作"));
    expect(menuItems().map((el) => el.textContent)).toEqual(["复制地址play.example", HOME_COPY.editServer, "更换加入用的实例生存", "不再记住实例", "创建桌面快捷方式", "取消固定"]);
  });

  it("实例列表没读出来：手里的列表是空的，不能断定记住的实例不在了，菜单照旧写它的名字", async () => {
    pinned = [{ name: "晨星", address: "play.example", instance: "生存" }];
    ipc.overrides.set("list_instances", () => {
      throw new IpcError("config_read_failed", "读不出实例列表");
    });
    await mount();
    await openMenu(buttonByLabel("晨星 的更多操作"));
    expect(menuItems().map((el) => el.textContent)).toEqual(["复制地址play.example", HOME_COPY.editServer, "更换加入用的实例生存", "不再记住实例", "创建桌面快捷方式", "取消固定"]);
  });

  it("记住的实例损坏或版本不支持：它还在列表里，菜单照旧写它的名字，不说它不在了", async () => {
    pinned = [{ name: "晨星", address: "play.example", instance: "空岛" }];
    await mount();
    await openMenu(buttonByLabel("晨星 的更多操作"));
    expect(menuItems().map((el) => el.textContent)).toEqual(["复制地址play.example", HOME_COPY.editServer, "更换加入用的实例空岛", "不再记住实例", "创建桌面快捷方式", "取消固定"]);
  });

  it("记住的实例正在运行：「加入」aria-disabled 并写明原因，点了不启动；换成记住隔离的另一个实例时照常以它进服，两局并存", async () => {
    pinned = [{ name: "晨星", address: "play.example", instance: "创造" }];
    instances = instances.map((i) => (i.id === "生存" ? { ...i, isolated: true } : i));
    await mount();
    await act(async () => {
      await launcher.actions.launch("创造");
    });
    await flush();
    const join = joinButton();
    expect(join.getAttribute("aria-disabled")).toBe("true");
    act(() => {
      join.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tipId = join.getAttribute("aria-describedby");
    if (tipId === null) throw new Error("「加入」悬停后没有关联提示气泡");
    expect(document.getElementById(tipId)?.textContent).toContain("「创造」正在运行");
    click(join);
    await flush();
    expect(callsOf(ipc, "launch_game").map((a) => a.versionId)).toEqual(["创造"]);

    // 换成记住生存：创造仍在运行，生存隔离、账户是离线的，点「加入」直接以生存进服
    pinned = [{ name: "晨星", address: "play.example", instance: "生存" }];
    await act(async () => {
      await launcher.actions.setPinnedServerInstance("play.example", "生存");
    });
    await flush();
    click(joinButton());
    await flush();
    expect(launcher.state.launchPrompt).toBeNull();
    expect(callsOf(ipc, "launch_game").map((a) => [a.versionId, a.quickPlay])).toEqual([
      ["创造", null],
      ["生存", SERVER],
    ]);
    expect(launcher.state.sessions.map((s) => [s.instanceId, s.phase])).toEqual([
      ["创造", "running"],
      ["生存", "running"],
    ]);
  });

  it("两局同时在跑：记住的实例是其中任一局时「加入」都带原因禁用，记住别的隔离实例的照常可点", async () => {
    pinned = [
      { name: "晨星", address: "play.example", instance: "创造" },
      { name: "本地", address: "localhost", instance: "生存" },
      { name: "红石服", address: "redstone.example", instance: "红石" },
    ];
    instances = instances.map((i) => (i.id === "红石" ? { ...i, isolated: true } : i));
    ipc.overrides.set("running_game", () => ({
      games: [
        runningGameInfo({ session_id: "reattach-4242-133000000000000000", version_id: "生存", pid: 4242 }),
        runningGameInfo({ session_id: "reattach-5151-133000000000000001", version_id: "创造", pid: 5151 }),
      ],
      broken_records: [],
    }));
    await mount();
    expect(launcher.state.sessions.map((s) => [s.instanceId, s.phase])).toEqual([
      ["生存", "running"],
      ["创造", "running"],
    ]);
    const joinOf = (address: string) => {
      const row = document.querySelector(`[data-server-row="${address}"]`);
      if (row === null) throw new Error(`找不到服务器行 ${address}`);
      return buttonByText("加入", row);
    };
    expect(["play.example", "localhost", "redstone.example"].map((address) => joinOf(address).getAttribute("aria-disabled"))).toEqual(["true", "true", null]);
    click(joinOf("play.example"));
    click(joinOf("localhost"));
    await flush();
    expect(callsOf(ipc, "launch_game")).toHaveLength(0);
  });

  it("记住的实例在备份或恢复存档：「加入」aria-disabled 并写明原因，点了不启动", async () => {
    pinned = [{ name: "晨星", address: "play.example", instance: "创造" }];
    instances = instances.map((i) => (i.id === "创造" ? { ...i, activity: "backing_up" } : i));
    await mount();
    const join = joinButton();
    expect(join.getAttribute("aria-disabled")).toBe("true");
    act(() => {
      join.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tipId = join.getAttribute("aria-describedby");
    if (tipId === null) throw new Error("「加入」悬停后没有关联提示气泡");
    expect(document.getElementById(tipId)?.textContent).toBe("「创造」正在处理存档，完成后才能加入");
    click(join);
    await flush();
    expect(callsOf(ipc, "launch_game")).toHaveLength(0);
    expect(picker()).toBeNull();
  });

  it("别的实例在运行、记住的实例与它共用游戏目录（都不隔离）：「加入」aria-disabled，原因与启动入口同一句，点了不启动", async () => {
    pinned = [{ name: "晨星", address: "play.example", instance: "红石" }];
    await mount();
    await act(async () => {
      await launcher.actions.launch("创造");
    });
    await flush();
    const join = joinButton();
    expect(join.getAttribute("aria-disabled")).toBe("true");
    act(() => {
      join.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tipId = join.getAttribute("aria-describedby");
    if (tipId === null) throw new Error("「加入」悬停后没有关联提示气泡");
    expect(document.getElementById(tipId)?.textContent).toBe("「创造」正在运行，与此实例共用游戏目录。请为其中一个实例开启隔离后再同时运行");
    click(join);
    await flush();
    expect(callsOf(ipc, "launch_game").map((a) => a.versionId)).toEqual(["创造"]);
    expect(picker()).toBeNull();
  });

  it("记住的实例正在移动到其他游戏目录：「加入」aria-disabled，原因与启动入口同一句，点了不启动", async () => {
    pinned = [{ name: "晨星", address: "play.example", instance: "创造" }];
    instances = instances.map((i) => (i.id === "创造" ? { ...i, activity: "moving" } : i));
    await mount();
    const join = joinButton();
    expect(join.getAttribute("aria-disabled")).toBe("true");
    act(() => {
      join.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tipId = join.getAttribute("aria-describedby");
    if (tipId === null) throw new Error("「加入」悬停后没有关联提示气泡");
    expect(document.getElementById(tipId)?.textContent).toBe("实例正在移动到其他游戏目录，完成后才能启动");
    click(join);
    await flush();
    expect(callsOf(ipc, "launch_game")).toHaveLength(0);
    expect(picker()).toBeNull();
  });

  it("实例选择里选中的正是运行中的实例：「加入服务器」aria-disabled 并写明原因，点了既不保存也不启动；换一个隔离的实例就能加入", async () => {
    instances = instances.map((i) => (i.id === "创造" ? { ...i, isolated: true } : i));
    await mount();
    await act(async () => {
      await launcher.actions.launch("生存");
    });
    await flush();
    click(joinButton());
    await flush();
    const panel = picker();
    if (panel === null) throw new Error("没有弹出实例选择");
    // 默认选中当前实例，也就是正在运行的生存
    expect(radios(panel).map((o) => o.getAttribute("aria-checked"))).toEqual(["true", "false", "false"]);
    const remember = panel.querySelector<HTMLElement>('[role="checkbox"]');
    if (remember === null) throw new Error("没有「记住此选择」");
    click(remember);
    const submit = buttonByText("加入服务器", panel);
    expect(submit.getAttribute("aria-disabled")).toBe("true");
    act(() => {
      submit.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tipId = submit.getAttribute("aria-describedby");
    if (tipId === null) throw new Error("「加入服务器」悬停后没有关联提示气泡");
    expect(document.getElementById(tipId)?.textContent).toContain("「生存」正在运行");
    click(submit);
    await flush();
    expect(callsOf(ipc, "set_pinned_server_instance")).toHaveLength(0);
    expect(callsOf(ipc, "launch_game").map((a) => a.versionId)).toEqual(["生存"]);
    expect(picker()).not.toBeNull();

    click(radios(panel)[1]);
    const enabled = buttonByText("加入服务器", panel);
    expect(enabled.getAttribute("aria-disabled")).toBeNull();
    click(enabled);
    await flush();
    expect(callsOf(ipc, "set_pinned_server_instance")).toEqual([{ address: "play.example", instance: "创造" }]);
    expect(launcher.state.launchPrompt).toBeNull();
    expect(callsOf(ipc, "launch_game").map((a) => [a.versionId, a.quickPlay])).toEqual([
      ["生存", null],
      ["创造", SERVER],
    ]);
    expect(launcher.state.sessions.map((s) => [s.instanceId, s.phase])).toEqual([
      ["生存", "running"],
      ["创造", "running"],
    ]);
  });

  it("实例选择里选中的实例正在移动到其他游戏目录：照常列出，「加入服务器」带同一句原因禁用，点了既不保存也不启动；换一个实例就能加入", async () => {
    instances = instances.map((i) => (i.id === "生存" ? { ...i, activity: "moving" } : i));
    await mount();
    click(joinButton());
    await flush();
    const panel = picker();
    if (panel === null) throw new Error("没有弹出实例选择");
    expect(radios(panel).map((o) => o.getAttribute("aria-checked"))).toEqual(["true", "false", "false"]);
    const remember = panel.querySelector<HTMLElement>('[role="checkbox"]');
    if (remember === null) throw new Error("没有「记住此选择」");
    click(remember);
    const submit = buttonByText("加入服务器", panel);
    expect(submit.getAttribute("aria-disabled")).toBe("true");
    act(() => {
      submit.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tipId = submit.getAttribute("aria-describedby");
    if (tipId === null) throw new Error("「加入服务器」悬停后没有关联提示气泡");
    expect(document.getElementById(tipId)?.textContent).toBe("实例正在移动到其他游戏目录，完成后才能启动");
    click(submit);
    await flush();
    expect(callsOf(ipc, "set_pinned_server_instance")).toHaveLength(0);
    expect(callsOf(ipc, "launch_game")).toHaveLength(0);

    click(radios(panel)[1]);
    const enabled = buttonByText("加入服务器", panel);
    expect(enabled.getAttribute("aria-disabled")).toBeNull();
    click(enabled);
    await flush();
    expect(callsOf(ipc, "set_pinned_server_instance")).toEqual([{ address: "play.example", instance: "创造" }]);
    expect(callsOf(ipc, "launch_game").map((a) => [a.versionId, a.quickPlay])).toEqual([["创造", SERVER]]);
  });

  it("「不再记住实例」清掉绑定；「更换加入用的实例」打开实例选择且默认勾选记住", async () => {
    pinned = [{ name: "晨星", address: "play.example", instance: "生存" }];
    await mount();
    await openMenu(buttonByLabel("晨星 的更多操作"));
    click(menuItem("更换加入用的实例"));
    await flush();
    const panel = picker();
    if (panel === null) throw new Error("没有弹出实例选择");
    expect(panel.querySelector('[role="checkbox"]')?.getAttribute("aria-checked")).toBe("true");
    act(() => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    await flush();

    await openMenu(buttonByLabel("晨星 的更多操作"));
    click(menuItem("不再记住实例"));
    await flush();
    expect(callsOf(ipc, "set_pinned_server_instance")).toEqual([{ address: "play.example", instance: null }]);
    await openMenu(buttonByLabel("晨星 的更多操作"));
    expect(menuItems().map((el) => el.textContent)).toEqual(["复制地址play.example", HOME_COPY.editServer, "创建桌面快捷方式", "取消固定"]);
  });

  it("只有一个能加入的实例：不给单选组，直接写明用它", async () => {
    instances = instances.map((i) => (i.id === "生存" ? i : { ...i, quick_play: { singleplayer: false, multiplayer: false } }));
    await mount();
    click(joinButton());
    await flush();
    const panel = picker();
    if (panel === null) throw new Error("没有弹出实例选择");
    expect(radios(panel)).toHaveLength(0);
    expect(panel.textContent).toContain("生存· 1.21.1 Fabric");
    click(buttonByText("加入服务器", panel));
    await flush();
    expect(callsOf(ipc, "launch_game").map((a) => [a.versionId, a.quickPlay])).toEqual([["生存", SERVER]]);
  });

  it("七个以上能加入的实例：改用下拉选择，当前实例不在其中时默认最近玩过的", async () => {
    instances = Array.from({ length: 8 }, (_, i) => instanceDto(`实例${i + 1}`, { last_played_at: NOW - (8 - i) * HOUR }));
    await mount();
    click(joinButton());
    await flush();
    const panel = picker();
    if (panel === null) throw new Error("没有弹出实例选择");
    expect(radios(panel)).toHaveLength(0);
    expect(panel.querySelector('[role="combobox"]')?.textContent).toContain("实例8");
    click(buttonByText("加入服务器", panel));
    await flush();
    expect(callsOf(ipc, "launch_game").map((a) => [a.versionId, a.quickPlay])).toEqual([["实例8", SERVER]]);
  });

  it("暂无可加入服务器的实例：实例选择换成紧凑空状态，不给复选框与主按钮", async () => {
    instances = instances.map((i) => ({ ...i, quick_play: { singleplayer: false, multiplayer: false } }));
    await mount();
    click(joinButton());
    await flush();
    const panel = picker();
    if (panel === null) throw new Error("没有弹出实例选择");
    expect(panel.textContent).toContain("暂无可加入服务器的实例");
    expect(panel.textContent).toContain("请新建 1.6 及以上版本的实例后加入。");
    expect(panel.querySelector('[role="checkbox"]')).toBeNull();
    expect(radios(panel)).toHaveLength(0);
    expect([...panel.querySelectorAll("button")].some((b) => b.textContent === "加入服务器")).toBe(false);
  });

  it("为建快捷方式选实例、一个能用的实例都没有：空状态说快捷方式，不说加入，也不给建快捷方式的主按钮", async () => {
    instances = instances.map((i) => ({ ...i, quick_play: { singleplayer: false, multiplayer: false } }));
    await mount();
    await openMenu(buttonByLabel("晨星 的更多操作"));
    click(menuItem("创建桌面快捷方式"));
    await flush();
    const panel = shortcutPicker();
    if (panel === null) throw new Error("没有弹出实例选择");
    expect(panel.textContent).toBe("暂无可供快捷方式使用的实例请新建 1.6 及以上版本的实例后创建快捷方式。");
    expect([...panel.querySelectorAll("button")].some((b) => b.textContent === "创建快捷方式")).toBe(false);
    expect(callsOf(ipc, "create_desktop_shortcut")).toHaveLength(0);
  });
});

describe("主页：账户皮肤", () => {
  it("取到真皮肤时立绘能拖动转身，仍在「管理账户」按钮里", async () => {
    ipc.overrides.set("skin_info", () => ({ kind: "remote", sha1: "ab".repeat(20), model: "wide", hat: true }));
    vi.stubGlobal("fetch", vi.fn(async () => ({ ok: true, status: 200, blob: async () => new Blob(["skin"]) })));
    vi.stubGlobal("createImageBitmap", vi.fn(async () => ({ width: 64, height: 64 })));
    await mount();
    await flush();
    const figure = document.querySelector<HTMLElement>('[data-sk-art="skin"]');
    expect(figure?.dataset.art).toBe("skin");
    expect(figure?.querySelector('canvas[data-tauri-drag-region="false"]')).not.toBeNull();
    expect(figure?.closest("button")?.getAttribute("aria-label")).toBe("管理账户");
  });

  it("皮肤查询失败：照常画人偶立绘，不弹通知，原因写进控制台", async () => {
    const failure = new IpcError("io", "账户文件读不出来");
    ipc.overrides.set("skin_info", () => {
      throw failure;
    });
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    await mount();
    expect(document.querySelector('[data-sk-art="skin"]')?.getAttribute("data-art")).toBe("mannequin");
    expect(launcher.state.toasts).toEqual([]);
    const skinWarnings = warn.mock.calls.filter(([message]) => String(message).includes("皮肤"));
    expect(skinWarnings).toHaveLength(1);
    expect(skinWarnings[0][1]).toBeInstanceOf(IpcError);
    expect((skinWarnings[0][1] as IpcError).message).toBe("账户文件读不出来");
  });

  it("刷新账户后皮肤信息重取失败：立绘沿用上次读到的皮肤，不退回人偶，原因写进控制台", async () => {
    const account = accountDto();
    ipc.overrides.set("skin_info", () => ({ kind: "remote", sha1: "cd".repeat(20), model: "wide", hat: true }));
    ipc.overrides.set("refresh_account", () => account);
    vi.stubGlobal("fetch", vi.fn(async () => ({ ok: true, status: 200, blob: async () => new Blob(["skin"]) })));
    vi.stubGlobal("createImageBitmap", vi.fn(async () => ({ width: 64, height: 64 })));
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    await mount();
    await flush();
    const art = () => document.querySelector<HTMLElement>('[data-sk-art="skin"]')?.dataset.art;
    expect(art()).toBe("skin");
    const skinCalls = callsOf(ipc, "skin_info").length;

    ipc.overrides.set("skin_info", () => {
      throw new IpcError("io", "账户文件读不出来");
    });
    await act(async () => {
      await launcher.actions.refreshAccount(account.uuid);
    });
    await flush();
    expect(callsOf(ipc, "skin_info").slice(skinCalls)).toEqual([{ accountUuid: account.uuid }]);
    expect(art()).toBe("skin");
    // 这一次以失败落定（不是还停在重取中），提示写的是实际画出来的样子
    const skinWarnings = warn.mock.calls.filter(([message]) => String(message).includes("皮肤")).map(([message]) => message);
    expect(skinWarnings).toEqual(["[home] 当前账户的皮肤信息读不出来，立绘沿用上次读到的皮肤"]);
  });

  it("切换到皮肤信息还没读到的账户：立绘留着上一位的皮肤，读到「没有皮肤」才换成人偶", async () => {
    const first = accountDto();
    const second = accountDto({ uuid: "00000000-0000-0000-0000-00000000a002", name: "Alex" });
    let current = first;
    bootOverrides(ipc, { accounts: [first, second], instances, config: configDto({ selected_version: "生存" }) });
    ipc.overrides.set("list_instances", () => instances);
    ipc.overrides.set("current_account", () => current);
    ipc.overrides.set("set_current_account", (args: IpcArgs) => {
      current = args.uuid === second.uuid ? second : first;
      return null;
    });
    const secondSkin = deferred<null>();
    ipc.overrides.set("skin_info", (args: IpcArgs) => (args.accountUuid === second.uuid ? secondSkin.promise : { kind: "remote", sha1: "ef".repeat(20), model: "wide", hat: true }));
    vi.stubGlobal("fetch", vi.fn(async () => ({ ok: true, status: 200, blob: async () => new Blob(["skin"]) })));
    vi.stubGlobal("createImageBitmap", vi.fn(async () => ({ width: 64, height: 64 })));
    await mount();
    await flush();
    const art = () => document.querySelector<HTMLElement>('[data-sk-art="skin"]')?.dataset.art;
    expect(art()).toBe("skin");

    await act(async () => {
      await launcher.actions.selectAccount(second.uuid);
    });
    await flush();
    expect(document.querySelector("h1")?.textContent).toContain("Alex");
    expect(art()).toBe("skin");
    secondSkin.resolve(null);
    await flush();
    expect(art()).toBe("mannequin");
  });
});
