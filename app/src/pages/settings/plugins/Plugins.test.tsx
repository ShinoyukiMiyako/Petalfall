// @vitest-environment jsdom
// @module-tag heavy-page
// 设置页「插件」分区：按构建通道出现与否、系统与开发者模式开关对各卡片的影响、安装预览的固定警示与组合提示、详情里的启用、
// 权限、设置项、移除与待确认更新、旁加载与开发者工具。没改写的命令落到假后端，假后端按真实后端的判定顺序与错误码实现。
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { stubCanvas } from "../../../art/illustrations/test-canvas";
import { PLUGIN_COPY } from "../../../copy/plugins";
import { mockInvoke, resetMocks } from "../../../ipc/mock";
import type { PluginInstallPreviewDto, PluginOverviewDto, PluginSummaryDto } from "../../../ipc/plugins";
import { OverlayRoot } from "../../../shell/overlay";
import { ShellProvider, useNav, type NavApi } from "../../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../../state/launcher";
import type { SettingsSection } from "../../../state/route";
import { render, setRect, stubMatchMedia, stubResizeObserver, type Rendered } from "../../../test/dom";
import type { IpcArgs, IpcRecorder } from "../../../test/fake-bridge";
import { callsOf, resetRecorder, settle } from "../../../test/launcher";
import { KEY_COMMIT_DELAY_MS, SLIDER_THUMB } from "../../../ui/Slider";
import { PickFolderProvider, type PickFolder } from "../../discover/platform";
import SettingsPage from "../index";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../../ipc/bridge", async (orig) => (await import("../../../test/fake-bridge")).fakeBridge(await orig(), ipc));
// 系统选择文件对话框只在 Tauri 里有：「从文件安装」的用例改成返回选中的文件
vi.mock("../../../shell/platform", async (orig) => {
  const actual = await orig<typeof import("../../../shell/platform")>();
  return { ...actual, pickFile: vi.fn(actual.pickFile) };
});

const BOARD = "net.example.server-board";
const BOARD_NAME = "服务器公告板";

let view: Rendered | undefined;
let nav: NavApi;
let launcher: LauncherApi;
let folders: string[];

const pickFolder: PickFolder = async () => {
  const next = folders.shift();
  return next === undefined ? null : next;
};

function Harness() {
  nav = useNav();
  return nav.route.page === "settings" ? <SettingsPage route={nav.route} /> : null;
}

// 整份订阅放在与页面平级的探针里：通知只进状态，这里不挂通知栏
function Probe() {
  launcher = useLauncher();
  return null;
}

const toastTitles = () => launcher.state.toasts.map((toast) => `${toast.tone}:${toast.title}`);

const flush = () =>
  act(async () => {
    await settle(20);
  });

async function mount(section: SettingsSection = "plugins") {
  view = render(
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          <PickFolderProvider value={pickFolder}>
            <Harness />
          </PickFolderProvider>
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>,
  );
  await flush();
  act(() => nav.go({ page: "settings", section }));
  await flush();
}

function all<E extends Element = HTMLElement>(selector: string): E[] {
  return [...document.querySelectorAll<E>(selector)];
}

/** 不在退场中的元素：假定时器下退场动画走不完，退场的节点带 inert 留在文档里。 */
function live<E extends Element = HTMLElement>(selector: string): E[] {
  return all<E>(selector).filter((el) => el.closest("[inert]") === null && el.closest("[data-exiting]") === null);
}

const OPEN_DIALOG = '[data-sk-modal-layer]:not([data-exiting]) [role="dialog"]';

/** 最上层开着的弹窗。 */
function dialog(): HTMLElement {
  const open = live(OPEN_DIALOG);
  const top = open.at(-1);
  if (top === undefined) throw new Error("没有开着的弹窗");
  return top;
}

const dialogTitle = () => dialog().querySelector("h2")?.textContent;

/** 按钮上看得见的文字：文案槽（LabelSlot）里叠着全部候选，看得见的只有标着 data-current 的那条。 */
const shownText = (b: Element) => (b.querySelector("[data-align] > [data-current]") ?? b).textContent?.trim();

function button(name: string, root: ParentNode = document): HTMLButtonElement {
  const found = [...root.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.closest("[inert]") === null && (b.getAttribute("aria-label") === name || shownText(b) === name));
  if (found === undefined) throw new Error(`找不到按钮「${name}」`);
  return found;
}

function toggle(name: string, root: ParentNode = document): HTMLButtonElement {
  const found = [...root.querySelectorAll<HTMLButtonElement>('button[role="switch"]')].find((b) => b.getAttribute("aria-label") === name);
  if (found === undefined) throw new Error(`找不到开关「${name}」`);
  return found;
}

/** 分区内容里逐张卡片的标题。 */
const cardTitles = () => all('[role="region"][aria-label="插件"] h3').filter((h) => h.closest('[role="dialog"]') === null).map((h) => h.textContent);

const text = () => document.body.textContent;

const click = async (el: HTMLElement) => {
  act(() => el.click());
  await flush();
};

function typeInto(el: HTMLTextAreaElement, value: string) {
  const descriptor = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value");
  if (descriptor === undefined || descriptor.set === undefined) throw new Error("取不到 value 的 setter");
  const setter = descriptor.set;
  act(() => {
    setter.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

async function enableSystem(developerMode = false): Promise<void> {
  await mockInvoke("set_plugin_system", { enabled: true, developerMode });
}

async function installBoard(): Promise<void> {
  const preview = await mockInvoke<PluginInstallPreviewDto>("preview_plugin_install", { source: { kind: "index", id: BOARD, version: "1.2.0" } });
  await mockInvoke("install_plugin", { token: preview.token });
}

async function openDetail(name: string): Promise<void> {
  await click(button(`查看插件「${name}」`));
  expect(dialogTitle()).toBe(name);
}

/** 假后端里装好的公告板概览，按用例改几项后经 plugin_overview 交给分区。 */
async function boardOverview(patch: (plugin: PluginSummaryDto) => PluginSummaryDto, overviewPatch: Partial<PluginOverviewDto> = {}): Promise<PluginOverviewDto> {
  await enableSystem();
  await installBoard();
  const base = await mockInvoke<PluginOverviewDto>("plugin_overview");
  return { ...base, ...overviewPatch, plugins: base.plugins.map(patch) };
}

beforeEach(() => {
  vi.useFakeTimers();
  resetMocks();
  resetRecorder(ipc);
  stubResizeObserver();
  stubMatchMedia(false);
  stubCanvas();
  folders = [];
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  // jsdom 没有 createImageBitmap：带图标的插件取图失败、回落到通用图标时记一条 warn
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.useRealTimers();
});

describe("插件分区：按构建出现", () => {
  it.each(["beta", "stable"] as const)("%s 通道：导航里没有「插件」，路由指到它时按常规显示，也不读插件概览", async (channel) => {
    vi.stubGlobal("__PETALFALL_BUILD__", { version: "1.0.0", channel, builtAt: "2026-12-01T00:00:00.000Z" });
    onTestFinished(() => void vi.unstubAllGlobals());
    await mount("plugins");
    const items = all<HTMLButtonElement>('nav[aria-label="设置分区"] button').map((b) => b.textContent);
    expect(items.some((label) => label?.startsWith("插件"))).toBe(false);
    expect(all('[role="region"][aria-label="常规"]')).toHaveLength(1);
    expect(callsOf(ipc, "plugin_overview")).toEqual([]);
  });

  it("预览版：导航里有「插件」，分区写明插件系统只在预览版中提供", async () => {
    vi.stubGlobal("__PETALFALL_BUILD__", { version: "1.0.0-dev.70", channel: "preview", builtAt: "2026-12-01T00:00:00.000Z" });
    onTestFinished(() => void vi.unstubAllGlobals());
    await mount("plugins");
    expect(all<HTMLButtonElement>('nav[aria-label="设置分区"] button').some((b) => b.textContent?.startsWith("插件"))).toBe(true);
    expect(text()).toContain("插件系统仅在预览版中提供，测试版与正式版不运行插件");
  });

  it("后端不含插件系统时照实写明，不给任何开关", async () => {
    ipc.overrides.set("plugin_overview", async () => ({ ...(await mockInvoke<PluginOverviewDto>("plugin_overview")), available: false }));
    await mount();
    expect(text()).toContain("此构建不含插件系统");
    expect(all('button[role="switch"]')).toEqual([]);
  });
});

describe("插件分区：系统与开发者模式", () => {
  it("系统关着时只有开关与已安装两张卡，没有索引与开发者工具；开启后出现插件索引", async () => {
    await mount();
    expect(cardTitles()).toEqual(["插件系统", "已安装的插件"]);
    expect(text()).toContain("插件系统已关闭，以下插件均不运行");
    expect(callsOf(ipc, "plugin_index")).toEqual([]);
    await click(toggle("启用插件"));
    expect(callsOf(ipc, "set_plugin_system")).toEqual([{ enabled: true }]);
    expect(cardTitles()).toEqual(["插件系统", "已安装的插件", "插件索引"]);
    expect(callsOf(ipc, "plugin_index")).toEqual([{ refresh: false }]);
  });

  it("每次打开分区都向后端要一次索引（是否重取由后端按缓存时刻定）；「刷新」跳过缓存，拿回的索引直接显示、不再多问一次", async () => {
    await enableSystem();
    await mount();
    expect(callsOf(ipc, "plugin_index")).toEqual([{ refresh: false }]);
    act(() => nav.replace({ page: "settings", section: "general" }));
    await flush();
    act(() => nav.replace({ page: "settings", section: "plugins" }));
    await flush();
    expect(callsOf(ipc, "plugin_index")).toEqual([{ refresh: false }, { refresh: false }]);
    const index = await mockInvoke<{ entries: { id: string; description: string }[] }>("plugin_index", { refresh: false });
    ipc.overrides.set("plugin_index", (args) =>
      args.refresh === true ? { ...index, entries: index.entries.map((entry) => (entry.id === BOARD ? { ...entry, description: "重取后的简介" } : entry)) } : index,
    );
    await click(button("刷新"));
    expect(callsOf(ipc, "plugin_index")).toEqual([{ refresh: false }, { refresh: false }, { refresh: true }]);
    expect(all("li").find((li) => li.textContent?.startsWith(BOARD_NAME))?.textContent).toContain("重取后的简介");
  });

  it("开发者模式关时没有旁加载入口与开发者工具；开启后才有", async () => {
    await enableSystem();
    await mount();
    expect(cardTitles()).not.toContain("开发者工具");
    expect(text()).not.toContain("从文件安装");
    expect(text()).not.toContain("加载文件夹");
    expect(text()).not.toContain("界面校验");
    await click(toggle("开发者模式"));
    expect(callsOf(ipc, "set_plugin_system")).toEqual([{ developerMode: true }]);
    expect(cardTitles()).toEqual(["插件系统", "已安装的插件", "插件索引", "开发者工具"]);
    expect(text()).toContain("从文件安装");
    expect(text()).toContain("加载文件夹");
    expect(text()).toContain("界面校验");
  });

  it("远程停用：横幅写明，索引、开发者工具与详情都不出现，列表照常列出但点不开", async () => {
    const overview = await boardOverview((plugin) => ({ ...plugin, status: "runtime_off" }), { runtime_off: true, developer_mode: true });
    ipc.overrides.set("plugin_overview", () => overview);
    await mount();
    expect(text()).toContain("插件运行时已被远程停用");
    expect(text()).toContain("所有插件暂停运行");
    expect(cardTitles()).toEqual(["插件系统", "已安装的插件"]);
    expect(text()).toContain(BOARD_NAME);
    expect(() => button(`查看插件「${BOARD_NAME}」`)).toThrow();
  });

  it("登记表无法解析、已改名留存时在已安装卡里写明", async () => {
    ipc.overrides.set("plugin_overview", async () => ({ ...(await mockInvoke<PluginOverviewDto>("plugin_overview")), registry_recovered: true }));
    await mount();
    expect(text()).toContain("无法解析插件登记表");
    expect(text()).toContain("原文件已改名保留，当前按空的登记表运行。已安装的插件需要重新安装。");
  });
});

describe("插件分区：从索引安装", () => {
  it("预览弹窗写固定警示、组合提示，通配主机标出范围；确认后安装、列表多出一行", async () => {
    await enableSystem();
    await mount();
    await click(button(`安装「${BOARD_NAME}」`));
    expect(callsOf(ipc, "preview_plugin_install")).toEqual([{ source: { kind: "index", id: BOARD, version: "1.2.0" } }]);
    const preview = dialog();
    expect(dialogTitle()).toBe(BOARD_NAME);
    expect(preview.textContent).toContain(PLUGIN_COPY.installWarning);
    expect(preview.textContent).toContain("可将读取到的内容发送到上述地址");
    expect(preview.textContent).toContain("已签名 · 发布者 3f2a 9c1e 77b0 4d58 a1c3 0e6f 92bd 5a07");
    const rows = [...preview.querySelectorAll<HTMLElement>('ul[aria-label="安装后此插件将获得以下权限"] > li')];
    expect(rows.map((row) => row.firstElementChild?.textContent)).toEqual([
      "可连接 status.example.net",
      "可查看实例名称、游戏版本、加载器与 Mod 列表",
      "可发出通知",
      "点击后可用浏览器打开 *.example.net 的网页含所有子域名",
    ]);
    // 只有通配主机那一项高亮，并写明覆盖哪些子域名
    expect(rows.filter((row) => row.dataset.wide !== undefined).map((row) => row.textContent)).toEqual([
      "点击后可用浏览器打开 *.example.net 的网页含所有子域名作者说明：打开服务器网站上的公告全文包括 example.net 下的所有子域名",
    ]);

    await click(button("安装", preview));
    expect(callsOf(ipc, "install_plugin")).toHaveLength(1);
    expect(live(OPEN_DIALOG)).toEqual([]);
    expect(button(`查看插件「${BOARD_NAME}」`).closest("li")?.textContent).toContain("版本 1.2.0 · 插件索引 · 发布者 3f2a 9c1e 77b0 4d58 a1c3 0e6f 92bd 5a07");
    expect(toastTitles()).toEqual([`success:插件「${BOARD_NAME}」已安装完成`]);
  });

  it("没有读类权限的插件不写组合提示", async () => {
    await enableSystem();
    await mount();
    await click(button("安装「Mod 清单导出」"));
    expect(dialog().textContent).not.toContain("可将读取到的内容发送到上述地址");
    expect(dialog().textContent).toContain(PLUGIN_COPY.installWarning);
  });

  it("索引里一个版本都够不着的条目标「需要更新版本」，不给安装", async () => {
    const index = await (async () => {
      await enableSystem();
      return mockInvoke<{ updated_at: number; stale: boolean; entries: { id: string; latest: unknown; needs_newer_launcher: boolean }[] }>("plugin_index", { refresh: false });
    })();
    ipc.overrides.set("plugin_index", () => ({ ...index, entries: index.entries.map((entry) => (entry.id === BOARD ? { ...entry, latest: null, needs_newer_launcher: true } : entry)) }));
    await mount();
    const row = all("li").find((li) => li.textContent?.startsWith(BOARD_NAME));
    expect(row?.textContent).toContain("需要更新版本的");
    expect(() => button(`安装「${BOARD_NAME}」`)).toThrow();
  });

  it("已装版本高于索引最新版本、发布者换钥或已被标为恶意插件时，索引行不渲染更新按钮", async () => {
    const overview = await boardOverview((plugin) => ({ ...plugin, version: "2.0.0" }));
    const baseIndex = await mockInvoke<{ updated_at: number; stale: boolean; entries: { id: string; publisher_fingerprint: string; installed_version: string | null; latest: { version: string; api: number; published_at: number; size: number } | null }[] }>(
      "plugin_index",
      { refresh: false },
    );

    // 场景 1：已装 2.0.0 高于索引 1.2.0 -> 标「已安装」，不给更新按钮
    ipc.overrides.set("plugin_overview", () => overview);
    ipc.overrides.set("plugin_index", () => ({
      ...baseIndex,
      entries: baseIndex.entries.map((entry) => (entry.id === BOARD ? { ...entry, installed_version: "2.0.0" } : entry)),
    }));
    await mount();
    const indexList = document.querySelector('ul[aria-label="插件索引"]');
    const row = [...(indexList?.querySelectorAll("li") ?? [])].find((li) => li.textContent?.startsWith(BOARD_NAME));
    expect(row?.textContent).toContain("已安装");
    expect(() => button(`更新「${BOARD_NAME}」`)).toThrow();

    // 场景 2：换钥且索引有新版 -> 标「发布者已更换」，不给更新按钮
    const { invalidatePluginIndex, invalidatePluginOverview } = await import("../../../state/queries/plugins");
    ipc.overrides.set("plugin_overview", () => ({ ...overview, plugins: overview.plugins.map((p) => ({ ...p, version: "1.0.0" })) }));
    ipc.overrides.set("plugin_index", () => ({
      ...baseIndex,
      entries: baseIndex.entries.map((entry) =>
        entry.id === BOARD ? { ...entry, installed_version: "1.0.0", publisher_fingerprint: "0000 1111 2222 3333 4444 5555 6666 7777" } : entry,
      ),
    }));
    act(() => {
      invalidatePluginOverview();
      invalidatePluginIndex();
    });
    await flush();
    const keyRow = [...(document.querySelector('ul[aria-label="插件索引"]')?.querySelectorAll("li") ?? [])].find((li) => li.textContent?.startsWith(BOARD_NAME));
    expect(keyRow?.textContent).toContain("发布者已更换");
    expect(() => button(`更新「${BOARD_NAME}」`)).toThrow();

    // 场景 3：恶意插件且索引有新版 -> 标「恶意插件」，不给更新按钮
    ipc.overrides.set("plugin_overview", () => ({
      ...overview,
      plugins: overview.plugins.map((p) => ({ ...p, version: "1.0.0", status: "revoked_malicious" })),
    }));
    ipc.overrides.set("plugin_index", () => ({
      ...baseIndex,
      entries: baseIndex.entries.map((entry) => (entry.id === BOARD ? { ...entry, installed_version: "1.0.0" } : entry)),
    }));
    act(() => {
      invalidatePluginOverview();
      invalidatePluginIndex();
    });
    await flush();
    const malRow = [...(document.querySelector('ul[aria-label="插件索引"]')?.querySelectorAll("li") ?? [])].find((li) => li.textContent?.startsWith(BOARD_NAME));
    expect(malRow?.textContent).toContain("恶意插件");
    expect(() => button(`更新「${BOARD_NAME}」`)).toThrow();
  });

  it("安装预览进行中时禁用其余安装按钮并互斥，不允许并发点击偷换弹窗", async () => {
    await enableSystem(true);
    let resolveFirst!: (value: PluginInstallPreviewDto) => void;
    const firstPending = new Promise<PluginInstallPreviewDto>((resolve) => {
      resolveFirst = resolve;
    });
    const firstResult = await mockInvoke<PluginInstallPreviewDto>("preview_plugin_install", { source: { kind: "index", id: BOARD, version: "1.2.0" } });
    ipc.overrides.set("preview_plugin_install", () => firstPending);

    await mount();
    const boardBtn = button(`安装「${BOARD_NAME}」`);
    const exportBtn = button("安装「Mod 清单导出」");
    const fileBtn = button("选择文件");

    act(() => {
      boardBtn.click();
      exportBtn.click();
    });
    await flush();

    expect(callsOf(ipc, "preview_plugin_install")).toHaveLength(1);
    expect(exportBtn.disabled).toBe(true);
    expect(fileBtn.disabled).toBe(true);

    resolveFirst(firstResult);
    await flush();

    expect(dialogTitle()).toBe(BOARD_NAME);
    expect(callsOf(ipc, "preview_plugin_install")).toHaveLength(1);
  });

  it("关闭插件系统时立即清空已打开弹窗与在途预览，重新开启后不会复活旧弹窗", async () => {
    await enableSystem();
    let resolvePreview!: (value: PluginInstallPreviewDto) => void;
    const pendingPreview = new Promise<PluginInstallPreviewDto>((resolve) => {
      resolvePreview = resolve;
    });
    const previewData = await mockInvoke<PluginInstallPreviewDto>("preview_plugin_install", { source: { kind: "index", id: BOARD, version: "1.2.0" } });
    ipc.overrides.set("preview_plugin_install", () => pendingPreview);

    await mount();
    await click(button(`安装「${BOARD_NAME}」`));
    expect(callsOf(ipc, "preview_plugin_install")).toHaveLength(1);

    // 预览在途时关闭插件系统，随后旧预览返回，再重新开启系统：不应复活旧预览弹窗
    await click(toggle("启用插件"));
    resolvePreview(previewData);
    await flush();
    await click(toggle("启用插件"));
    expect(live(OPEN_DIALOG)).toEqual([]);

    // 弹窗已打开时关闭插件系统（通过远程停用或开关），重新开启后也不应复活
    ipc.overrides.delete("preview_plugin_install");
    await click(button(`安装「${BOARD_NAME}」`));
    expect(dialogTitle()).toBe(BOARD_NAME);

    // 通过关闭按钮外的系统开关状态变化模拟停用再重开
    const offOverview = { ...(await mockInvoke<PluginOverviewDto>("plugin_overview")), system_enabled: false };
    const onOverview = { ...offOverview, system_enabled: true };
    ipc.overrides.set("plugin_overview", () => offOverview);
    await mockInvoke("set_plugin_system", { enabled: false });
    const { invalidatePluginOverview } = await import("../../../state/queries/plugins");
    act(() => invalidatePluginOverview());
    await flush();
    expect(live(OPEN_DIALOG)).toEqual([]);

    ipc.overrides.set("plugin_overview", () => onOverview);
    act(() => invalidatePluginOverview());
    await flush();
    expect(live(OPEN_DIALOG)).toEqual([]);
  });
});

describe("插件分区：详情", () => {
  it("恶意插件的启用开关拨不动，列出它曾获得的权限，不再给权限开关", async () => {
    const overview = await boardOverview((plugin) => ({ ...plugin, enabled: true, status: "revoked_malicious" }));
    ipc.overrides.set("plugin_overview", () => overview);
    await mount();
    await openDetail(BOARD_NAME);
    const enable = toggle("启用", dialog());
    expect(enable.getAttribute("aria-checked")).toBe("false");
    expect(enable.getAttribute("aria-disabled")).toBe("true");
    await click(enable);
    expect(callsOf(ipc, "set_plugin_enabled")).toEqual([]);
    const past = dialog().querySelector('ul[aria-label="此插件曾获得以下权限："]');
    expect([...(past?.querySelectorAll("li") ?? [])].map((li) => li.textContent)).toEqual([
      "可连接 status.example.net",
      "可查看实例名称、游戏版本、加载器与 Mod 列表",
      "可发出通知",
      "点击后可用浏览器打开 *.example.net 的网页",
    ]);
    expect(() => toggle("可发出通知", dialog())).toThrow();
  });

  it("恶意插件详情隐藏回滚按钮、待确认更新、更新提示与可编辑设置表单，仅保留状态提示与移除入口", async () => {
    const overview = await boardOverview((plugin) => ({
      ...plugin,
      enabled: true,
      status: "revoked_malicious",
      previous_version: "1.1.0",
      update_available: "1.4.0",
      pending_update: {
        version: "1.3.0",
        added_permissions: [{ key: "network:api.example.net", kind: "network", host: "api.example.net", reason: "读取排行榜", granted: false, wide: false }],
      },
    }));
    ipc.overrides.set("plugin_overview", () => overview);
    await mount();

    const rowText = button(`查看插件「${BOARD_NAME}」`).closest("li")?.textContent;
    expect(rowText).toContain("恶意插件");
    expect(rowText).not.toContain("待确认更新");
    expect(rowText).not.toContain("有新版本");

    await openDetail(BOARD_NAME);
    expect(dialog().textContent).toContain("此插件已被维护者标记为恶意插件并停用");
    expect(button("移除", dialog())).toBeDefined();
    expect(() => button("回滚到 1.1.0", dialog())).toThrow();
    expect(() => button("同意并更新", dialog())).toThrow();
    expect(() => button("更新", dialog())).toThrow();
    expect(() => toggle("公告更新时通知", dialog())).toThrow();
    expect(() => button("服务器线路", dialog())).toThrow();

    // 没有 pending_update 但有 update_available 时也隐藏更新提示与按钮
    ipc.overrides.set("plugin_overview", () => ({
      ...overview,
      plugins: overview.plugins.map((p) => ({ ...p, pending_update: null })),
    }));
    const { invalidatePluginOverview } = await import("../../../state/queries/plugins");
    act(() => invalidatePluginOverview());
    await flush();
    expect(dialog().textContent).not.toContain("有新版本 1.4.0");
    expect(() => button("更新", dialog())).toThrow();
  });

  it("因已知缺陷停用的插件重新启用前先弹确认，取消不写入，确认后才启用", async () => {
    const overview = await boardOverview((plugin) => ({ ...plugin, enabled: false, status: "revoked_defect" }));
    ipc.overrides.set("plugin_overview", () => overview);
    await mount();
    await openDetail(BOARD_NAME);

    const enable = toggle("启用", dialog());
    expect(enable.getAttribute("aria-checked")).toBe("false");
    await click(enable);
    expect(dialogTitle()).toBe(`重新启用插件「${BOARD_NAME}」？`);
    expect(dialog().textContent).toContain("已知缺陷");
    expect(callsOf(ipc, "set_plugin_enabled")).toEqual([]);

    await click(button("取消", dialog()));
    expect(dialogTitle()).toBe(BOARD_NAME);
    expect(callsOf(ipc, "set_plugin_enabled")).toEqual([]);
    expect(toggle("启用", dialog()).getAttribute("aria-checked")).toBe("false");

    await click(toggle("启用", dialog()));
    await click(button("重新启用", dialog()));
    expect(callsOf(ipc, "set_plugin_enabled")).toEqual([{ id: BOARD, enabled: true }]);
  });

  it("启用开关停用插件；逐项收回权限，读类权限收回后组合提示随之消失", async () => {
    await enableSystem();
    await installBoard();
    await mount();
    await openDetail(BOARD_NAME);
    expect(dialog().textContent).toContain("可将读取到的内容发送到上述地址");

    await click(toggle("启用", dialog()));
    expect(callsOf(ipc, "set_plugin_enabled")).toEqual([{ id: BOARD, enabled: false }]);

    await click(toggle("可发出通知", dialog()));
    await click(toggle("可查看实例名称、游戏版本、加载器与 Mod 列表", dialog()));
    expect(callsOf(ipc, "set_plugin_permission")).toEqual([
      { id: BOARD, permission: "notify", granted: false },
      { id: BOARD, permission: "instances.read", granted: false },
    ]);
    expect(toggle("可发出通知", dialog()).getAttribute("aria-checked")).toBe("false");
    expect(dialog().textContent).not.toContain("可将读取到的内容发送到上述地址");

    // 重新授予
    await click(toggle("可发出通知", dialog()));
    expect(callsOf(ipc, "set_plugin_permission").at(-1)).toEqual({ id: BOARD, permission: "notify", granted: true });
  });

  it("设置表单写回的值类型与清单声明一致：开关写布尔、单选写选项值、数值写数字", async () => {
    await enableSystem();
    await installBoard();
    await mount();
    await openDetail(BOARD_NAME);

    await click(toggle("公告更新时通知", dialog()));
    await click(button("服务器线路", dialog()));
    const option = live('[role="option"]').find((o) => o.textContent?.startsWith("海外"));
    if (option === undefined) throw new Error("没有展开服务器线路");
    await click(option);
    const slider = dialog().querySelector<HTMLInputElement>('input[type="range"][aria-label="刷新间隔（分钟）"]');
    if (slider === null) throw new Error("没有刷新间隔滑杆");
    act(() => void slider.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true })));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(KEY_COMMIT_DELAY_MS);
    });
    await flush();

    const writes = callsOf(ipc, "set_plugin_setting");
    expect(writes).toEqual([
      { id: BOARD, key: "notify-on-update", value: false },
      { id: BOARD, key: "region", value: "global" },
      { id: BOARD, key: "refresh-minutes", value: 20 },
    ]);
    expect(writes.map((args: IpcArgs) => typeof args.value)).toEqual(["boolean", "string", "number"]);
    expect(await mockInvoke<PluginOverviewDto>("plugin_overview").then((o) => o.plugins[0].settings_values)).toEqual({ "notify-on-update": false, region: "global", "refresh-minutes": 20 });
  });

  it("单选设置项存的值已不在新清单选项里时安全回退到默认值，不崩页", async () => {
    const overview = await boardOverview((plugin) => ({
      ...plugin,
      settings_values: { ...plugin.settings_values, region: "removed-region" },
    }));
    ipc.overrides.set("plugin_overview", () => overview);
    await mount();
    await openDetail(BOARD_NAME);
    expect(button("服务器线路", dialog()).textContent).toContain("中国大陆");
  });

  it("数值设置项标题为空白时用键名兜底无障碍名，不崩页", async () => {
    const overview = await boardOverview((plugin) => ({
      ...plugin,
      settings: plugin.settings.map((setting) => (setting.type === "number" ? { ...setting, title: "   " } : setting)),
    }));
    ipc.overrides.set("plugin_overview", () => overview);
    await mount();
    await openDetail(BOARD_NAME);
    const slider = dialog().querySelector<HTMLInputElement>('input[type="range"][aria-label="refresh-minutes"]');
    expect(slider).not.toBeNull();
    expect(slider?.value).toBe("15");
  });

  it("数值滑杆拖离原值再拖回起点松手后清除拖动状态，后续外部刷新不被遮蔽", async () => {
    Object.defineProperty(HTMLElement.prototype, "setPointerCapture", { configurable: true, value: () => undefined });
    onTestFinished(() => {
      delete (HTMLElement.prototype as { setPointerCapture?: unknown }).setPointerCapture;
    });
    const overview = await boardOverview((plugin) => ({ ...plugin }));
    ipc.overrides.set("plugin_overview", () => overview);
    await mount();
    await openDetail(BOARD_NAME);

    const slider = dialog().querySelector<HTMLInputElement>('input[type="range"][aria-label="刷新间隔（分钟）"]');
    if (slider === null) throw new Error("没有刷新间隔滑杆");
    const control = slider.parentElement as HTMLElement;
    // min=5, max=60, step=5：可用宽度 110px，每 1 单位 2px，值 v 位于 SLIDER_THUMB/2 + (v - 5) * 2
    setRect(control, { left: 0, top: 0, width: 110 + SLIDER_THUMB, height: 22 });
    const xOf = (v: number) => SLIDER_THUMB / 2 + (v - 5) * 2;
    const fire = (type: "pointerdown" | "pointermove" | "pointerup", clientX: number) => {
      act(() => {
        control.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, clientX, pointerId: 1, button: 0 }));
      });
    };

    expect(slider.value).toBe("15");
    fire("pointerdown", xOf(30));
    expect(slider.value).toBe("30");
    fire("pointermove", xOf(15));
    expect(slider.value).toBe("15");
    fire("pointerup", xOf(15));
    await flush();
    expect(callsOf(ipc, "set_plugin_setting")).toEqual([]);

    // 后端刷新将设置项改为 45：拖动状态已清除，控件应立刻显示 45
    ipc.overrides.set("plugin_overview", () => ({
      ...overview,
      plugins: overview.plugins.map((p) => ({ ...p, settings_values: { ...p.settings_values, "refresh-minutes": 45 } })),
    }));
    const { invalidatePluginOverview } = await import("../../../state/queries/plugins");
    act(() => invalidatePluginOverview());
    await flush();
    expect(slider.value).toBe("45");
  });

  it("移除先确认，确认后才调用、详情随之关闭", async () => {
    await enableSystem();
    await installBoard();
    await mount();
    await openDetail(BOARD_NAME);
    await click(button("移除", dialog()));
    expect(dialogTitle()).toBe(`移除插件「${BOARD_NAME}」？`);
    expect(dialog().textContent).toContain("将移除此插件及其全局数据。各实例中由此插件保存的数据保留在实例目录中。");
    await click(button("取消", dialog()));
    expect(callsOf(ipc, "uninstall_plugin")).toEqual([]);

    await click(button("移除", dialog()));
    await click(button("移除", dialog()));
    expect(callsOf(ipc, "uninstall_plugin")).toEqual([{ id: BOARD }]);
    expect(live(OPEN_DIALOG)).toEqual([]);
    expect(text()).toContain("暂无已安装的插件");
    expect(toastTitles()).toEqual([`success:插件「${BOARD_NAME}」已移除`]);
  });

  it("待确认的更新只列新增权限，「同意并更新」后切换", async () => {
    const overview = await boardOverview((plugin) => ({
      ...plugin,
      pending_update: {
        version: "1.3.0",
        added_permissions: [{ key: "network:api.example.net", kind: "network", host: "api.example.net", reason: "读取排行榜", granted: false, wide: false }],
      },
    }));
    ipc.overrides.set("plugin_overview", () => overview);
    ipc.overrides.set("accept_plugin_update", () => ({ ...overview.plugins[0], version: "1.3.0", pending_update: null }));
    await mount();
    expect(button(`查看插件「${BOARD_NAME}」`).closest("li")?.textContent).toContain("待确认更新");
    await openDetail(BOARD_NAME);
    const added = dialog().querySelector('ul[aria-label="新版本 1.3.0 需要更多权限"]');
    expect([...(added?.querySelectorAll("li") ?? [])].map((li) => li.textContent)).toEqual(["可连接 api.example.net作者说明：读取排行榜"]);
    await click(button("同意并更新", dialog()));
    expect(callsOf(ipc, "accept_plugin_update")).toEqual([{ id: BOARD }]);
    expect(toastTitles()).toEqual([`success:插件「${BOARD_NAME}」已更新到 1.3.0`]);
  });

  it("待确认更新的新增权限与已授予权限凑成读发组合时，在待确认区块展示外传提示", async () => {
    const overview = await boardOverview((plugin) => ({
      ...plugin,
      permissions: [{ key: "instances.read", kind: "instances.read", host: null, reason: "读取实例信息", granted: true, wide: false }],
      pending_update: {
        version: "1.3.0",
        added_permissions: [{ key: "network:api.example.net", kind: "network", host: "api.example.net", reason: "上报统计", granted: false, wide: false }],
      },
    }));
    ipc.overrides.set("plugin_overview", () => overview);
    await mount();
    await openDetail(BOARD_NAME);

    const pendingSection = dialog().querySelector('ul[aria-label="新版本 1.3.0 需要更多权限"]')?.closest("section");
    expect(pendingSection?.textContent).toContain("可将读取到的内容发送到上述地址");
  });

  it("索引里换了发布者钥：说明后续版本不会安装，不给更新入口", async () => {
    const overview = await boardOverview((plugin) => ({ ...plugin, update_available: "1.3.0" }));
    const index = await mockInvoke<{ updated_at: number; stale: boolean; entries: { id: string; publisher_fingerprint: string }[] }>("plugin_index", { refresh: false });
    ipc.overrides.set("plugin_overview", () => overview);
    ipc.overrides.set("plugin_index", () => ({ ...index, entries: index.entries.map((entry) => (entry.id === BOARD ? { ...entry, publisher_fingerprint: "0000 1111 2222 3333 4444 5555 6666 7777" } : entry)) }));
    await mount();
    await openDetail(BOARD_NAME);
    expect(dialog().textContent).toContain("插件索引中此插件的发布者密钥已更换");
    expect(dialog().textContent).toContain("作者需以新 id 重新上架");
    expect(() => button("更新", dialog())).toThrow();
  });

  it("固定了发布者钥的已签名插件包在索引换钥时同样展示换钥提示并隐藏更新按钮", async () => {
    const overview = await boardOverview((plugin) => ({ ...plugin, source: "package", update_available: "1.3.0" }));
    const index = await mockInvoke<{ updated_at: number; stale: boolean; entries: { id: string; publisher_fingerprint: string }[] }>("plugin_index", { refresh: false });
    ipc.overrides.set("plugin_overview", () => overview);
    ipc.overrides.set("plugin_index", () => ({ ...index, entries: index.entries.map((entry) => (entry.id === BOARD ? { ...entry, publisher_fingerprint: "0000 1111 2222 3333 4444 5555 6666 7777" } : entry)) }));
    await mount();
    await openDetail(BOARD_NAME);
    expect(dialog().textContent).toContain("插件索引中此插件的发布者密钥已更换");
    expect(() => button("更新", dialog())).toThrow();
  });

  it("有新版本时详情给「更新」，读到预览后详情换成预览弹窗", async () => {
    const overview = await boardOverview((plugin) => ({ ...plugin, update_available: "1.2.0" }));
    ipc.overrides.set("plugin_overview", () => overview);
    await mount();
    await openDetail(BOARD_NAME);
    expect(dialog().textContent).toContain("有新版本 1.2.0");
    await click(button("更新", dialog()));
    expect(callsOf(ipc, "preview_plugin_install")).toEqual([{ source: { kind: "index", id: BOARD, version: "1.2.0" } }]);
    expect(live(OPEN_DIALOG)).toHaveLength(1);
    expect(dialog().textContent).toContain(PLUGIN_COPY.installWarning);
  });
});

describe("插件分区：开发者工具", () => {
  it("加载文件夹：选好文件夹后读预览，预览写明未签名与自动重新加载", async () => {
    await enableSystem(true);
    folders = ["D:\\dev\\hello"];
    await mount();
    await click(button("选择文件夹"));
    expect(callsOf(ipc, "preview_plugin_install")).toEqual([{ source: { kind: "folder", path: "D:\\dev\\hello" } }]);
    expect(dialogTitle()).toBe("示例插件");
    expect(dialog().textContent).toContain("未签名，未经审核。文件夹中的文件更改后，下次调用前自动重新加载");
    expect(dialog().textContent).toContain(PLUGIN_COPY.installWarning);
  });

  it("从文件安装：选择插件包后以 package 来源读预览；取消选择什么都不做", async () => {
    const { pickFile } = await import("../../../shell/platform");
    vi.mocked(pickFile).mockResolvedValueOnce(null).mockResolvedValueOnce("D:\\dev\\hello.pfplugin");
    await enableSystem(true);
    await mount();
    await click(button("选择文件"));
    expect(callsOf(ipc, "preview_plugin_install")).toEqual([]);
    await click(button("选择文件"));
    expect(callsOf(ipc, "preview_plugin_install")).toEqual([{ source: { kind: "package", path: "D:\\dev\\hello.pfplugin" } }]);
    expect(dialog().textContent).toContain("未签名，未经审核");
  });

  it("插件日志：等宽原样显示，「刷新」重读", async () => {
    await enableSystem(true);
    await installBoard();
    let reads = 0;
    ipc.overrides.set("plugin_log", () => {
      reads += 1;
      return { text: `[info] 第 ${reads} 次读取`, truncated: reads > 1 };
    });
    await mount();
    await click(button("查看"));
    expect(callsOf(ipc, "plugin_log")).toEqual([{ id: BOARD }]);
    expect(dialog().querySelector("pre")?.textContent).toBe("[info] 第 1 次读取");
    await click(button("刷新", dialog()));
    expect(dialog().querySelector("pre")?.textContent).toBe("[info] 第 2 次读取");
    expect(dialog().textContent).toContain("日志较长，只显示最后 256 KiB");
  });

  it("界面校验：列出问题；没有问题时写「界面描述有效」", async () => {
    await enableSystem(true);
    await mount();
    await click(button("打开"));
    const input = dialog().querySelector("textarea");
    if (input === null) throw new Error("没有界面描述输入框");
    typeInto(input, JSON.stringify({ type: "stack", children: [] }));
    await click(button("校验", dialog()));
    expect(callsOf(ipc, "validate_plugin_view")).toHaveLength(1);
    expect(dialog().textContent).toMatch(/发现 \d+ 处问题/);
    expect(dialog().textContent).not.toContain("界面描述有效");

    typeInto(input, JSON.stringify({ type: "text", text: "在线 12 人", role: "body", tone: "neutral", emphasis: false }));
    // 改了原文，旧结果不再对应，收起
    expect(dialog().textContent).not.toMatch(/发现 \d+ 处问题/);
    await click(button("校验", dialog()));
    expect(dialog().textContent).toContain("界面描述有效");
  });
});
