// @vitest-environment jsdom
// @module-tag heavy-page
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas, type CanvasStub } from "../../art/illustrations/test-canvas";
import { fallbackDrawn, mannequinFigure } from "../../art/skin/test-mannequin";
import type { AccountDto } from "../../ipc/accounts";
import { ART_DOWNLOAD_EVENT, type ArtStatusDto } from "../../ipc/art";
import { IpcError } from "../../ipc/errors";
import { NO_ART, setArtStatus } from "../../mc/art";
import { setBlockCatalog } from "../../mc/catalog";
import { clearArtCache } from "../../mc/useArt";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider } from "../../shell/shell";
import { consumeOpenSkinDialog, requestOpenSkinDialog } from "../../state/account-intent";
import { getArtDownloadState } from "../../state/art-download";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../state/launcher";
import { useSkinInfo } from "../../state/queries/home";
import { sessionOf } from "../../state/selectors";
import { render, stepFrames, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { accountDto, bootOverrides, callsOf, configDto, deferred, emit, instanceDto, resetRecorder, runningGameInfo, settle } from "../../test/launcher";
import { CAPE_COPY, SKIN_COPY } from "./copy";
import AccountsPage from "./index";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const NOW = new Date(2026, 9, 31, 12, 0, 0).getTime();
/** 假时钟会接管 setImmediate；等未处理的拒绝上报要用真的那一个。 */
const realSetImmediate = setImmediate;
const HOUR = 3_600_000;
const DAY = 24 * HOUR;

const hanami = accountDto({
  uuid: "6a1f0c0e4b5d4c3e9f2a7b8c9d0e1f20",
  name: "Hanami",
  account_type: "microsoft",
  added_at: NOW - 3 * DAY,
  last_verified_at: NOW - HOUR,
});
const steve = accountDto({ uuid: "0f3c5a7e9b1d4f6a8c2e4a6b8d0f2a4c", name: "Steve", account_type: "offline" });
const yozakura = accountDto({
  uuid: "b7c2d3e4f5a64b7c8d9e0f1a2b3c4d5e",
  name: "Yozakura",
  account_type: "authlib_injector",
  auth_server: "Example Skin",
  server_url: "https://skin.example/api/yggdrasil/",
  username: "yozakura@example.com",
  status: "expired",
  last_verified_at: NOW - 9 * DAY,
});

let view: Rendered | undefined;
let launcher: LauncherApi;
let accounts: AccountDto[];
let currentUuid: string | null;
let net: { onLine: boolean; clipboard: { writeText: ReturnType<typeof vi.fn> }; userAgent: string };
let canvas: CanvasStub;

function Probe() {
  launcher = useLauncher();
  return null;
}

/** 账户表由测试持有：写命令改它，读命令照它返回，和后端一样「改完再读」。 */
function useAccounts(list: AccountDto[], current: string | null) {
  accounts = list;
  currentUuid = current;
  bootOverrides(ipc, { accounts: list });
  ipc.overrides.set("list_accounts", () => accounts);
  ipc.overrides.set("current_account", () => accounts.find((a) => a.uuid === currentUuid) ?? null);
  ipc.overrides.set("set_current_account", (args) => {
    currentUuid = args.uuid as string;
    return null;
  });
  ipc.overrides.set("remove_account", (args) => {
    accounts = accounts.filter((a) => a.uuid !== args.uuid);
    if (currentUuid === args.uuid) currentUuid = accounts.length > 0 ? accounts[0].uuid : null;
    return null;
  });
}

const flush = () =>
  act(async () => {
    await settle();
  });

async function mount() {
  view = render(
    <LauncherProvider>
      <ShellProvider>
        <Probe />
        <AccountsPage route={{ page: "accounts" }} />
        <OverlayRoot />
      </ShellProvider>
    </LauncherProvider>,
  );
  await flush();
}

const page = () => view?.container as HTMLElement;
/** 页面上还在的文字：退场中（inert）的块已经让出位置、正在淡出，不算。 */
function liveText(): string | null {
  const clone = page().cloneNode(true) as HTMLElement;
  for (const leaving of clone.querySelectorAll("[inert]")) leaving.remove();
  return clone.textContent;
}
const subtitle = () => page().querySelector("header p")?.textContent;
const spotlightName = () => page().querySelector("section h2")?.textContent;
/** 不在退场中的元素：退场的卡、横幅还在 DOM 里淡出，但已经带上 inert。 */
const live = <T extends Element>(elements: Iterable<T>) => [...elements].filter((el) => el.closest("[inert]") === null);
const cardNames = () =>
  live(page().querySelectorAll("h3"))
    .map((h) => h.textContent)
    .filter((t) => t !== "添加账户");

function buttonIn(root: ParentNode, text: string): HTMLButtonElement {
  const el = live(root.querySelectorAll<HTMLButtonElement>("button")).find((b) => b.textContent === text);
  if (el === undefined) throw new Error(`找不到按钮 ${text}`);
  return el;
}

function cardOf(name: string): HTMLElement {
  const heading = live(page().querySelectorAll("h3")).find((h) => h.textContent === name);
  if (heading === undefined) throw new Error(`找不到账户卡 ${name}`);
  return heading.closest("[data-pad]") as HTMLElement;
}

/** 加载占位的状态：pending 占着位置但不可见，shown 骨架可见，null 已换成内容。 */
function skeletonState(): "pending" | "shown" | null {
  const loading = page().querySelector('div[aria-busy="true"]');
  if (loading === null) return null;
  const bones = loading.querySelector(':scope > [aria-hidden="true"]');
  if (bones === null) throw new Error("加载中却没有骨架占位");
  return bones.hasAttribute("data-pending") ? "pending" : "shown";
}

/** 账户网格的格子（增删动画包在每张卡外面的那一层），按顺序；退场中的也在里面。 */
function gridCells(): HTMLElement[] {
  const add = [...page().querySelectorAll("h3")].find((h) => h.textContent === "添加账户");
  if (add === undefined) throw new Error("找不到添加卡");
  const grid = add.parentElement?.parentElement?.parentElement;
  if (grid === null || grid === undefined) throw new Error("添加卡不在网格里");
  return [...grid.children] as HTMLElement[];
}

const click = async (el: Element) => {
  act(() => {
    el.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 }));
  });
  await flush();
};

/** 打开 root 里的更多菜单；当前账户在聚光卡与账户卡上各有一个，按所在区域区分。 */
async function openMenu(label: string, root: ParentNode = document) {
  const trigger = root.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`);
  if (trigger === null) throw new Error(`找不到菜单按钮 ${label}`);
  act(() => trigger.focus());
  await click(trigger);
}

async function chooseMenuItem(text: string) {
  const item = [...document.querySelectorAll<HTMLElement>(':not([data-exiting]) > [role="menu"] [role="menuitem"]')].find((i) => i.textContent?.startsWith(text));
  if (item === undefined) throw new Error(`菜单里找不到 ${text}`);
  await click(item);
}

const menuLabels = () => [...document.querySelectorAll(':not([data-exiting]) > [role="menu"] [role="menuitem"]')].map((i) => i.textContent);
const dialog = () => document.querySelector<HTMLElement>('[role="alertdialog"], [role="dialog"]');
const toastTitles = () => launcher.state.toasts.map((t) => `${t.tone}:${t.title}`);

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(NOW);
  resetRecorder(ipc);
  stubResizeObserver();
  stubMatchMedia(false);
  canvas = stubCanvas();
  net = { onLine: true, clipboard: { writeText: vi.fn(() => Promise.resolve()) }, userAgent: "Windows" };
  vi.stubGlobal("navigator", net);
  useAccounts([hanami, steve], hanami.uuid);
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("skin_info", () => null);
});

afterEach(() => {
  setArtStatus(NO_ART);
  clearArtCache();
  vi.unstubAllGlobals();
});

describe("账户页：当前账户与列表", () => {
  it("聚光卡写出当前账户的类型、分段 UUID 与验证信息，账户卡按后端顺序排列", async () => {
    await mount();
    expect(subtitle()).toBe("2 个账户 · 启动游戏时使用「Hanami」");
    expect(spotlightName()).toBe("Hanami");
    const spot = page().querySelector("section") as HTMLElement;
    const kind = spot.querySelector("p[data-tone]") as HTMLElement;
    expect([kind.textContent, kind.dataset.tone]).toEqual(["微软账户 · 正版已验证", "ok"]);
    expect(spot.querySelector("code")?.textContent).toBe("6a1f0c0e-4b5d-4c3e-9f2a-7b8c9d0e1f20");
    expect([...spot.querySelectorAll("dl > div")].map((d) => [d.querySelector("dt")?.textContent, d.querySelector("dd")?.textContent])).toEqual([
      ["上次验证", "1 小时前"],
      ["添加日期", "2026年10月28日"],
    ]);
    expect(cardNames()).toEqual(["Hanami", "Steve"]);
    expect(cardOf("Hanami").textContent).toContain("使用中");
    expect(cardOf("Hanami").hasAttribute("data-selected")).toBe(true);
    expect(cardOf("Steve").hasAttribute("data-selected")).toBe(false);
    expect(buttonIn(cardOf("Steve"), "切换到此账户")).toBeDefined();
  });

  it("离线账户的聚光卡只有更多菜单，没有上次验证", async () => {
    useAccounts([steve], steve.uuid);
    await mount();
    const spot = page().querySelector("section") as HTMLElement;
    expect(spot.querySelector("p[data-tone]")?.textContent).toBe("离线账户 · 不经过验证，只用于单人与离线服务器");
    expect([...spot.querySelectorAll("dt")].map((d) => d.textContent)).toEqual(["添加日期"]);
    expect([...spot.querySelectorAll("button")].map((b) => b.textContent)).not.toContain("刷新账户信息");
  });

  it("切换账户：调用 set_current_account，聚光卡与选中描边随之移动，不弹通知", async () => {
    await mount();
    await click(buttonIn(cardOf("Steve"), "切换到此账户"));
    expect(callsOf(ipc, "set_current_account")).toEqual([{ uuid: steve.uuid }]);
    expect(spotlightName()).toBe("Steve");
    expect(cardOf("Steve").hasAttribute("data-selected")).toBe(true);
    expect(cardOf("Hanami").hasAttribute("data-selected")).toBe(false);
    expect(launcher.state.toasts).toEqual([]);
  });

  it("切换账户：两张卡的底部原位交叉淡化，换下来的那一行淡出，换上去的那一行从透明落位", async () => {
    await mount();
    const rows = (name: string) => [...cardOf(name).querySelectorAll<HTMLElement>('[class*="footRow"]')];
    const [steveBefore] = rows("Steve");
    const [hanamiBefore] = rows("Hanami");
    await click(buttonIn(cardOf("Steve"), "切换到此账户"));
    expect(steveBefore.hasAttribute("inert")).toBe(true);
    expect(hanamiBefore.hasAttribute("inert")).toBe(true);
    const steveNow = rows("Steve").find((row) => !row.hasAttribute("inert")) as HTMLElement;
    const hanamiNow = rows("Hanami").find((row) => !row.hasAttribute("inert")) as HTMLElement;
    expect([steveNow.textContent, steveNow.style.opacity]).toEqual(["使用中", "0"]);
    expect([hanamiNow.textContent, hanamiNow.style.opacity]).toEqual(["切换到此账户", "0"]);
  });

  it("切换账户：聚光卡与信息列都还是原来的节点，信息列原地换人、从下方 6px 淡入；进页时的信息列不另播", async () => {
    await mount();
    const spot = page().querySelector("section") as HTMLElement;
    const info = () => spot.querySelector("h2")?.closest('[class*="spotInfo"]') as HTMLElement;
    const before = info();
    await stepFrames(2);
    expect([before.style.opacity, before.style.transform]).toEqual(["", ""]);
    await click(buttonIn(cardOf("Steve"), "切换到此账户"));
    expect(page().querySelector("section")).toBe(spot);
    expect(info()).toBe(before);
    expect(before.querySelector("h2")?.textContent).toBe("Steve");
    // 第一帧画出来时已经走了这一帧的时长：从透明、下方 6px 起步，还在半路
    await stepFrames(1);
    const opacity = Number(before.style.opacity);
    const shift = Number(/^translateY\(([\d.]+)px\)$/.exec(before.style.transform)?.[1]);
    expect([opacity > 0 && opacity < 0.6, shift > 4 && shift <= 6]).toEqual([true, true]);
    await stepFrames(40);
    expect([before.style.opacity, before.style.transform]).toEqual(["1", "none"]);
  });

  it("从聚光卡的更多菜单删除当前账户：下一个账户顶上来时信息列不重挂，焦点留在同一个更多菜单触发器上", async () => {
    await mount();
    const spot = page().querySelector("section") as HTMLElement;
    const trigger = spot.querySelector<HTMLButtonElement>('button[aria-label="Hanami 的更多操作"]') as HTMLButtonElement;
    await openMenu("Hanami 的更多操作", spot);
    await chooseMenuItem("删除账户");
    await click(buttonIn(dialog() as HTMLElement, "删除账户"));
    expect(spotlightName()).toBe("Steve");
    expect([trigger.isConnected, trigger.getAttribute("aria-label")]).toEqual([true, "Steve 的更多操作"]);
    expect(document.activeElement).toBe(trigger);
  });

  it("切换账户：聚光卡的复制按钮不带着上一位的「已复制」", async () => {
    await mount();
    const spot = page().querySelector("section") as HTMLElement;
    await click(spot.querySelector('button[aria-label="复制 UUID"]') as HTMLButtonElement);
    expect(spot.querySelector('button[aria-label="已复制"]')).not.toBeNull();
    await click(buttonIn(cardOf("Steve"), "切换到此账户"));
    expect(spotlightName()).toBe("Steve");
    expect([spot.querySelector('button[aria-label="已复制"]'), spot.querySelector('button[aria-label="复制 UUID"]') !== null]).toEqual([null, true]);
  });

  it("当前账户卡的菜单没有「设为当前账户」，其余账户卡的这一项与切换按钮等效", async () => {
    await mount();
    await openMenu("Hanami 的更多操作", cardOf("Hanami"));
    expect(menuLabels()).toEqual(["刷新账户信息", SKIN_COPY.entry, "复制 UUID", "删除账户"]);
    await chooseMenuItem("复制 UUID");
    await openMenu("Steve 的更多操作");
    expect(menuLabels()).toEqual(["设为当前账户", "复制 UUID", "删除账户"]);
    await chooseMenuItem("设为当前账户");
    expect(callsOf(ipc, "set_current_account")).toEqual([{ uuid: steve.uuid }]);
  });
});

describe("账户页：皮肤", () => {
  it("聚光卡与账户卡用全身立绘（聚光卡 6 倍 96 x 192，账户卡 4 倍 64 x 128）；没有材质源时离线账户的默认皮肤取不到图，画人偶", async () => {
    await mount();
    const figures = [...page().querySelectorAll<HTMLElement>('[data-sk-art="skin"]')];
    expect(figures.map((f) => [f.style.width, f.style.height])).toEqual([
      ["96px", "192px"],
      ["64px", "128px"],
      ["64px", "128px"],
    ]);
    const steveFigure = cardOf("Steve").querySelector('[data-sk-art="skin"]');
    expect(steveFigure?.getAttribute("data-art")).toBe("mannequin");
    // 离线账户同样问一次后端；后端按 UUID 给它进游戏后显示的原版默认皮肤，这里没有材质源，默认皮肤的图取不到，所以画人偶
    expect(callsOf(ipc, "skin_info")).toContainEqual({ accountUuid: steve.uuid });
  });

  it("取到真皮肤时只有聚光卡的立绘能拖动转身，账户卡是静态的", async () => {
    ipc.overrides.set("skin_info", () => ({ kind: "remote", sha1: "ab".repeat(20), model: "wide", hat: true }));
    vi.stubGlobal("fetch", vi.fn(async () => ({ ok: true, status: 200, blob: async () => new Blob(["skin"]) })));
    vi.stubGlobal("createImageBitmap", vi.fn(async () => ({ width: 64, height: 64 })));
    await mount();
    await flush();
    const figures = [...page().querySelectorAll<HTMLElement>('[data-sk-art="skin"]')];
    expect(figures.map((f) => f.dataset.art)).toEqual(["skin", "skin", "skin"]);
    expect(figures.map((f) => f.querySelector('canvas[data-tauri-drag-region="false"]') !== null)).toEqual([true, false, false]);
  });

  describe("正版账户拿不到远程皮肤", () => {
    // 后端给 Hanami（UUID 哈希 593896604）的默认皮肤：18 款里的宽臂 noor
    const FALLBACK = { kind: "default", path: "entity/player/wide/noor", model: "wide" } as const;
    const REAL = { kind: "remote", sha1: "cd".repeat(20), model: "slim", hat: true } as const;
    const MODERN_SOURCE = { source: { version_id: "1.21.4", degraded: false, legacy_skins: false }, panorama: false };
    let drawn: string[];
    // 有材质源时页面上别的点缀（方块面）也会取图，只看皮肤的
    const skins = () => drawn.filter((url) => url.includes("/art/entity/") || url.includes("/skin/"));
    const spotFigure = () => (page().querySelector("section") as HTMLElement).querySelector<HTMLElement>('[data-sk-art="skin"]');

    beforeEach(() => {
      drawn = [];
      ipc.overrides.set("skin_info", (args) => (args.accountUuid === hanami.uuid ? FALLBACK : null));
      vi.stubGlobal("fetch", vi.fn(async (url: string) => ({ ok: true, status: 200, blob: async () => new Blob([url]) })));
      vi.stubGlobal(
        "createImageBitmap",
        vi.fn(async (blob: Blob) => {
          drawn.push(await blob.text());
          return { width: 64, height: 64 };
        }),
      );
    });

    it("立绘画后端给的默认皮肤，图从本机原版材质读；刷新后档案里有了真实皮肤，换成真实皮肤", async () => {
      ipc.overrides.set("art_status", () => MODERN_SOURCE);
      ipc.overrides.set("refresh_account", () => ({ ...hanami, last_verified_at: NOW }));
      await mount();
      await flush();
      expect(spotFigure()?.dataset.art).toBe("skin");
      expect(skins()).toEqual(["http://petalfall-tex.localhost/art/entity/player/wide/noor.png?v=1.21.4"]);

      ipc.overrides.set("skin_info", (args) => (args.accountUuid === hanami.uuid ? REAL : null));
      await click(buttonIn(page().querySelector("section") as HTMLElement, "刷新账户信息"));
      await flush();
      expect(spotFigure()?.dataset.art).toBe("skin");
      expect(skins()).toEqual(["http://petalfall-tex.localhost/art/entity/player/wide/noor.png?v=1.21.4", `http://petalfall-tex.localhost/skin/${REAL.sha1}.png`]);
    });

    it("本机没有任何原版材质时默认皮肤的图读不到，才画人偶，也不发取图请求", async () => {
      await mount();
      await flush();
      expect(spotFigure()?.dataset.art).toBe("mannequin");
      expect(drawn).toEqual([]);
      // 聚光卡与两张账户卡画的都是各自账户色相的人偶，不是空白
      const [spot, ...cards] = [...page().querySelectorAll<HTMLElement>('[data-sk-art="skin"]')];
      expect(fallbackDrawn(canvas, spot)).toBe(mannequinFigure(hanami.uuid, "wide", 6));
      expect(cards.map((card) => fallbackDrawn(canvas, card))).toEqual([mannequinFigure(hanami.uuid, "wide", 4), mannequinFigure(steve.uuid, "wide", 4)]);
    });
  });

  it("切换到皮肤信息还没读到的账户：聚光卡舞台留着上一位的立绘，读到「没有皮肤」才换成人偶", async () => {
    const steveSkin = deferred<null>();
    ipc.overrides.set("skin_info", (args) => (args.accountUuid === steve.uuid ? steveSkin.promise : { kind: "remote", sha1: "ab".repeat(20), model: "wide", hat: true }));
    vi.stubGlobal("fetch", vi.fn(async () => ({ ok: true, status: 200, blob: async () => new Blob(["skin"]) })));
    vi.stubGlobal("createImageBitmap", vi.fn(async () => ({ width: 64, height: 64 })));
    await mount();
    await flush();
    const spotFigure = () => (page().querySelector("section") as HTMLElement).querySelector<HTMLElement>('[data-sk-art="skin"]');
    expect(spotFigure()?.dataset.art).toBe("skin");
    await click(buttonIn(cardOf("Steve"), "切换到此账户"));
    expect(spotlightName()).toBe("Steve");
    expect(spotFigure()?.dataset.art).toBe("skin");
    steveSkin.resolve(null);
    await flush();
    expect(spotFigure()?.dataset.art).toBe("mannequin");
  });

  it("皮肤查询失败：舞台照常画人偶立绘，不弹通知，原因写进控制台", async () => {
    ipc.overrides.set("skin_info", () => {
      throw new IpcError("io", "账户文件读不出来");
    });
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    await mount();
    const figures = [...page().querySelectorAll('[data-sk-art="skin"]')];
    // 聚光卡一个，两张账户卡各一个
    expect(figures.map((f) => f.getAttribute("data-art"))).toEqual(["mannequin", "mannequin", "mannequin"]);
    expect(launcher.state.toasts).toEqual([]);
    expect(warn.mock.calls.some(([message]) => String(message).includes("皮肤信息读不出来"))).toBe(true);
  });

  it("刷新账户后皮肤信息重取失败：沿用上次读到的皮肤，不退回人偶，也不重取材质；原因写进控制台", async () => {
    ipc.overrides.set("skin_info", () => ({ kind: "remote", sha1: "ab".repeat(20), model: "wide", hat: true }));
    ipc.overrides.set("refresh_account", () => ({ ...hanami, last_verified_at: NOW }));
    const texture = vi.fn(async () => ({ ok: true, status: 200, blob: async () => new Blob(["skin"]) }));
    vi.stubGlobal("fetch", texture);
    vi.stubGlobal("createImageBitmap", vi.fn(async () => ({ width: 64, height: 64 })));
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    await mount();
    await flush();
    const arts = () => [...page().querySelectorAll<HTMLElement>('[data-sk-art="skin"]')].map((f) => f.dataset.art);
    expect(arts()).toEqual(["skin", "skin", "skin"]);
    const skinCalls = callsOf(ipc, "skin_info").length;
    const textureCalls = texture.mock.calls.length;

    ipc.overrides.set("skin_info", () => {
      throw new IpcError("io", "账户文件读不出来");
    });
    await click(buttonIn(page().querySelector("section") as HTMLElement, "刷新账户信息"));
    await flush();
    expect(callsOf(ipc, "skin_info").slice(skinCalls)).toEqual([{ accountUuid: hanami.uuid }]);
    expect(arts()).toEqual(["skin", "skin", "skin"]);
    expect(texture.mock.calls.length).toBe(textureCalls);
    // 这一次以失败落定（不是还停在重取中）：聚光卡与 Hanami 的账户卡各在控制台留一条，写的是实际画出来的样子
    const skinWarnings = warn.mock.calls.filter(([message]) => String(message).includes("皮肤信息读不出来")).map(([message]) => message);
    expect(skinWarnings).toEqual(["[accounts] Hanami 的皮肤信息读不出来，沿用上次读到的皮肤", "[accounts] Hanami 的皮肤信息读不出来，沿用上次读到的皮肤"]);
    expect(toastTitles()).toEqual(["success:账户信息已更新"]);
  });

  it("已知没有皮肤的账户刷新后重取失败：仍是人偶，不弹错误通知", async () => {
    ipc.overrides.set("refresh_account", () => ({ ...hanami, last_verified_at: NOW }));
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    await mount();
    const arts = () => [...page().querySelectorAll<HTMLElement>('[data-sk-art="skin"]')].map((f) => f.dataset.art);
    expect(arts()).toEqual(["mannequin", "mannequin", "mannequin"]);

    ipc.overrides.set("skin_info", () => {
      throw new IpcError("io", "账户文件读不出来");
    });
    await click(buttonIn(page().querySelector("section") as HTMLElement, "刷新账户信息"));
    await flush();
    const skinWarnings = warn.mock.calls.filter(([message]) => String(message).includes("皮肤信息读不出来")).map(([message]) => message);
    expect(skinWarnings).toEqual(["[accounts] Hanami 的皮肤信息读不出来，显示人偶", "[accounts] Hanami 的皮肤信息读不出来，显示人偶"]);
    expect(arts()).toEqual(["mannequin", "mannequin", "mannequin"]);
    expect(toastTitles()).toEqual(["success:账户信息已更新"]);
  });
});

describe("账户页：下载原版材质", () => {
  // 后端给 Hanami（UUID 哈希 593896604）的默认皮肤：18 款里的宽臂 noor
  const FALLBACK = { kind: "default", path: "entity/player/wide/noor", model: "wide" } as const;
  // 账户自己的皮肤：走 /skin/，不经材质源
  const REMOTE = { kind: "remote", sha1: "ab".repeat(20), model: "wide", hat: true } as const;
  const SKIN_URL = `http://petalfall-tex.localhost/skin/${"ab".repeat(20)}.png`;
  const MODERN: ArtStatusDto = { source: { version_id: "1.21.4", degraded: false, legacy_skins: false }, panorama: false };
  const NOTE = "本机暂无原版材质，无法显示默认皮肤。整包约 20 到 40 MB，下载完成后只保留不足 1 MB。";
  const NOOR = "http://petalfall-tex.localhost/art/entity/player/wide/noor.png?v=1.21.4";
  let drawn: string[];
  // 有材质源时页面上别的点缀（封面方块）也会取图，只看皮肤的
  const skins = () => drawn.filter((url) => url.includes("/art/entity/"));
  /** 「全部账户」之后的那张卡（页面上只有它是中号内边距）；退场中（inert）的不算。 */
  const entry = () => live(page().querySelectorAll<HTMLElement>('[data-pad="md"]')).at(0);
  const spotFigure = () => (page().querySelector("section") as HTMLElement).querySelector<HTMLElement>('[data-sk-art="skin"]');

  beforeEach(() => {
    drawn = [];
    ipc.overrides.set("skin_info", (args) => (args.accountUuid === hanami.uuid ? FALLBACK : null));
    // 下完后材质绑定接着载入方块目录，载入了下载状态才回到空闲
    ipc.overrides.set("art_blocks", () => ({ version_id: "1.21.4", blocks: [] }));
    vi.stubGlobal("fetch", vi.fn(async (url: string) => ({ ok: true, status: 200, blob: async () => new Blob([url]) })));
    vi.stubGlobal(
      "createImageBitmap",
      vi.fn(async (blob: Blob) => {
        drawn.push(await blob.text());
        return { width: 64, height: 64 };
      }),
    );
  });

  afterEach(() => {
    setBlockCatalog(null);
    // 下载状态全应用只有一份：每条用例都要走完，留在下载中会带进下一条
    expect(getArtDownloadState()).toEqual({ phase: "idle" });
  });

  it("本机没有材质源：「全部账户」之后一行说明加次按钮，立绘是人偶", async () => {
    await mount();
    await flush();
    const card = entry();
    if (card === undefined) throw new Error("没有下载原版材质的那一行");
    expect([...card.querySelectorAll("p")].map((p) => p.textContent)).toEqual([NOTE]);
    const download = buttonIn(card, "下载原版材质");
    expect([download.dataset.variant, download.dataset.size, download.getAttribute("aria-disabled")]).toEqual(["secondary", "sm", null]);
    // 聚光卡、「全部账户」分区、这一行，依次往下排
    const [spot, all] = [...page().querySelectorAll("section")].filter((s) => s.querySelector("h2") !== null || s.textContent?.startsWith("全部账户") === true);
    expect(spot.querySelector("h2")?.textContent).toBe("Hanami");
    expect(all.textContent?.startsWith("全部账户")).toBe(true);
    expect([spot.compareDocumentPosition(all) & Node.DOCUMENT_POSITION_FOLLOWING, all.compareDocumentPosition(card) & Node.DOCUMENT_POSITION_FOLLOWING]).toEqual([
      Node.DOCUMENT_POSITION_FOLLOWING,
      Node.DOCUMENT_POSITION_FOLLOWING,
    ]);
    expect(spotFigure()?.dataset.art).toBe("mannequin");
    expect(drawn).toEqual([]);
  });

  it("本机有材质源：不放这一行，立绘直接画默认皮肤", async () => {
    ipc.overrides.set("art_status", () => MODERN);
    await mount();
    await flush();
    expect(entry()).toBeUndefined();
    expect(live(page().querySelectorAll("button")).some((b) => b.textContent === "下载原版材质")).toBe(false);
    expect(spotFigure()?.dataset.art).toBe("skin");
    expect(skins()).toEqual([NOOR]);
  });

  it("还没有账户：空状态里没有立绘，不放这一行", async () => {
    useAccounts([], null);
    await mount();
    expect(liveText()).toContain("暂无账户");
    expect(entry()).toBeUndefined();
  });

  it("画的账户都有自己的远程皮肤：本机没有材质源也不放这一行，立绘照常画远程皮肤", async () => {
    ipc.overrides.set("skin_info", () => REMOTE);
    await mount();
    await flush();
    expect(entry()).toBeUndefined();
    expect(live(page().querySelectorAll("button")).some((b) => b.textContent === "下载原版材质")).toBe(false);
    expect(spotFigure()?.dataset.art).toBe("skin");
    // 两个账户同一张皮肤，取图缓存只取一次
    expect(drawn).toEqual([SKIN_URL]);
  });

  it("画的账户都选不出默认皮肤（画人偶）：下了材质也画不出来，不放这一行", async () => {
    ipc.overrides.set("skin_info", () => null);
    await mount();
    await flush();
    expect(entry()).toBeUndefined();
    expect(spotFigure()?.dataset.art).toBe("mannequin");
  });

  it("当前账户画远程皮肤、另一张账户卡画默认皮肤：照样放这一行", async () => {
    ipc.overrides.set("skin_info", (args) => (args.accountUuid === hanami.uuid ? REMOTE : FALLBACK));
    await mount();
    await flush();
    const card = entry();
    if (card === undefined) throw new Error("没有下载原版材质的那一行");
    expect([...card.querySelectorAll("p")].map((p) => p.textContent)).toEqual([NOTE]);
    expect(spotFigure()?.dataset.art).toBe("skin");
  });

  it("点下载：连点两下也只发一次 art_download，这一行换成进度；下完后立绘在原节点上换上默认皮肤，这一行退场", async () => {
    const download = deferred<ArtStatusDto>();
    ipc.overrides.set("art_download", () => download.promise);
    await mount();
    await flush();
    const figure = spotFigure();
    expect(figure?.dataset.art).toBe("mannequin");

    const button = buttonIn(entry() as HTMLElement, "下载原版材质");
    act(() => {
      button.click();
      button.click();
    });
    await flush();
    expect(callsOf(ipc, "art_download")).toEqual([{}]);
    act(() => emit(ART_DOWNLOAD_EVENT, { stage: "client", downloaded: 6 * 1024 * 1024, total: 24 * 1024 * 1024 }));
    await flush();
    expect(entry()?.textContent).toContain("正在下载客户端");
    expect(entry()?.querySelector('[role="progressbar"]')).not.toBeNull();

    // 后端下完时已经换了材质源：之后再查的状态都是下载来的版本
    ipc.overrides.set("art_status", () => MODERN);
    await act(async () => {
      download.resolve(MODERN);
      await settle(20);
    });
    await flush();
    expect(spotFigure()).toBe(figure);
    expect(figure?.dataset.art).toBe("skin");
    expect(skins()).toEqual([NOOR]);
    expect(entry()).toBeUndefined();
    expect(callsOf(ipc, "art_download")).toHaveLength(1);
  });

  it("断网：下载按钮带原因禁用，悬停写明联网后才能下载，点了不发 art_download", async () => {
    net.onLine = false;
    await mount();
    const button = buttonIn(entry() as HTMLElement, "下载原版材质");
    expect(button.getAttribute("aria-disabled")).toBe("true");
    const host = button.closest("[data-tooltip-host]");
    if (host === null) throw new Error("下载按钮外面没有提示宿主");
    act(() => {
      host.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(document.querySelector('[role="tooltip"]')?.textContent).toBe("联网后才能下载");
    await click(button);
    expect(callsOf(ipc, "art_download")).toEqual([]);
    expect(getArtDownloadState()).toEqual({ phase: "idle" });
  });
});

describe("账户页：删除", () => {
  it("删除当前微软账户：确认正文写清切到谁与要重新登录，确认后删除并由状态层通知", async () => {
    await mount();
    await openMenu("Hanami 的更多操作", page().querySelector("section") as HTMLElement);
    await chooseMenuItem("删除账户");
    const box = dialog() as HTMLElement;
    expect(box.querySelector("h2")?.textContent).toBe("删除账户 Hanami？");
    expect(box.textContent).toContain("将只移除登录信息，不影响任何存档。删除后将切换到 Steve。再次使用时需要重新登录。");
    await click(buttonIn(box, "删除账户"));
    expect(callsOf(ipc, "remove_account")).toEqual([{ uuid: hanami.uuid }]);
    expect(spotlightName()).toBe("Steve");
    expect(cardNames()).toEqual(["Steve"]);
    expect(toastTitles()).toEqual(["info:已删除账户 Hanami"]);
  });

  it("取消确认不删除", async () => {
    await mount();
    await openMenu("Steve 的更多操作");
    await chooseMenuItem("删除账户");
    const box = dialog() as HTMLElement;
    expect(box.textContent).toContain("将只移除登录信息，不影响任何存档。");
    expect(box.textContent).not.toContain("删除后将切换到");
    await click(buttonIn(box, "取消"));
    expect(callsOf(ipc, "remove_account")).toEqual([]);
    expect(cardNames()).toEqual(["Hanami", "Steve"]);
  });

  it("游戏正在用这个账户：确认正文说明正在运行的游戏不受影响", async () => {
    const launched = deferred<{ pid: number }>();
    ipc.overrides.set("list_instances", () => [instanceDto("生存")]);
    ipc.overrides.set("launch_game", () => launched.promise);
    await mount();
    act(() => {
      void launcher.actions.launch("生存");
    });
    await flush();
    expect(sessionOf(launcher.state, "生存")?.accountUuid).toBe(hanami.uuid);
    await openMenu("Hanami 的更多操作", cardOf("Hanami"));
    await chooseMenuItem("删除账户");
    expect(dialog()?.textContent).toContain("再次使用时需要重新登录。正在运行的游戏不受影响。");
  });

  it("两局各用一个账户：删除其中任一个都说明正在运行的游戏不受影响，没在用的账户不说", async () => {
    useAccounts([hanami, steve, yozakura], hanami.uuid);
    const account = (a: AccountDto) => ({ uuid: a.uuid, name: a.name, account_type: a.account_type });
    ipc.overrides.set("running_game", () => ({
      games: [
        runningGameInfo({ session_id: "reattach-4242-133000000000000000", version_id: "生存", pid: 4242, account: account(hanami) }),
        runningGameInfo({ session_id: "reattach-5151-133000000000000001", version_id: "创造", pid: 5151, account: account(steve) }),
      ],
      broken_records: [],
    }));
    await mount();
    expect(launcher.state.sessions.map((s) => [s.instanceId, s.phase, s.accountUuid])).toEqual([
      ["生存", "running", hanami.uuid],
      ["创造", "running", steve.uuid],
    ]);
    for (const name of ["Hanami", "Steve"]) {
      await openMenu(`${name} 的更多操作`, cardOf(name));
      await chooseMenuItem("删除账户");
      expect(dialog()?.textContent).toContain("正在运行的游戏不受影响。");
      await click(buttonIn(dialog() as HTMLElement, "取消"));
    }
    await openMenu("Yozakura 的更多操作", cardOf("Yozakura"));
    await chooseMenuItem("删除账户");
    expect(dialog()?.textContent).not.toContain("正在运行的游戏不受影响");
  });

  it("删除最后一个账户后回到空状态：聚光卡淡出让位、空状态淡入，「全部账户」分区还是原来那块", async () => {
    useAccounts([steve], steve.uuid);
    await mount();
    const allAccounts = () => live(page().querySelectorAll("section")).find((s) => s.textContent?.startsWith("全部账户"));
    const section = allAccounts();
    const spot = page().querySelector("section") as HTMLElement;
    await openMenu("Steve 的更多操作");
    await chooseMenuItem("删除账户");
    const box = dialog() as HTMLElement;
    expect(box.textContent).toContain("这是最后一个账户，删除后需要重新添加才能启动游戏。");
    await click(buttonIn(box, "删除账户"));
    expect(subtitle()).toBe("暂无可用的账户");
    expect(liveText()).toContain("暂无账户");
    expect(spot.closest("[inert]")).not.toBeNull();
    const empty = [...page().querySelectorAll("h2")].find((h) => h.textContent === "暂无账户")?.closest("[data-pad]")?.parentElement as HTMLElement;
    expect([empty.style.opacity, empty.style.transform]).toEqual(["0", "scale(0.98)"]);
    expect(allAccounts()).toBe(section);
  });
});

describe("账户页：账户网格的增删", () => {
  it("删除一张卡：它原地淡出并带上 inert，其余卡与添加卡还是原来的节点，由网格让位滑过去", async () => {
    await mount();
    const [hanamiCell, steveCell, addCell] = gridCells();
    await openMenu("Steve 的更多操作");
    await chooseMenuItem("删除账户");
    await click(buttonIn(dialog() as HTMLElement, "删除账户"));
    expect(cardNames()).toEqual(["Hanami"]);
    expect(steveCell.hasAttribute("inert")).toBe(true);
    expect(gridCells().filter((cell) => !cell.hasAttribute("inert"))).toEqual([hanamiCell, addCell]);
  });

  it("新增一个账户：新卡从透明与 0.98 落位，原有的卡与添加卡不重挂、不重播", async () => {
    const alex = accountDto({ uuid: "3c4d5e6f7a8b4c9d8e7f6a5b4c3d2e1f", name: "Alex", account_type: "offline" });
    ipc.overrides.set("create_offline_account", () => {
      accounts = [...accounts, alex];
      return alex;
    });
    await mount();
    const before = gridCells();
    await act(async () => {
      await launcher.actions.addOfflineAccount("Alex");
    });
    await flush();
    expect(cardNames()).toEqual(["Hanami", "Steve", "Alex"]);
    const cells = gridCells();
    expect([cells[0], cells[1], cells[3]]).toEqual(before);
    expect(cells[2].textContent).toContain("Alex");
    expect([cells[2].style.opacity, cells[2].style.transform]).toEqual(["0", "scale(0.98)"]);
    // 挂载时就在的卡跟着页面入场走，格子自己一开始就是成品，不另播
    expect(before.map((cell) => cell.style.opacity)).toEqual(["1", "1", "1"]);
  });
});

describe("账户页：凭据失效、刷新与重新登录", () => {
  it("当前外置账户失效：类型行警示，重新登录是主按钮，页头添加微软账户降为次按钮", async () => {
    useAccounts([hanami, yozakura], yozakura.uuid);
    await mount();
    const spot = page().querySelector("section") as HTMLElement;
    const kind = spot.querySelector("p[data-tone]") as HTMLElement;
    expect([kind.textContent, kind.dataset.tone]).toEqual(["外置登录 · Example Skin · 需要重新登录", "warn"]);
    expect(buttonIn(spot, "重新登录").dataset.variant).toBe("primary");
    expect(buttonIn(page().querySelector("header") as HTMLElement, "添加微软账户").dataset.variant).toBe("secondary");
    expect(cardOf("Yozakura").textContent).toContain("使用中需要重新登录");
    await click(buttonIn(spot, "重新登录"));
    expect(launcher.state.login).toEqual({
      kind: "authlib",
      intent: { kind: "manual" },
      prefill: { serverUrl: "https://skin.example/api/yggdrasil/", serverName: "Example Skin", username: "yozakura@example.com" },
      dropped: null,
    });
  });

  it("非当前的失效账户：卡片底部给重新登录，菜单里不给必然失败的刷新", async () => {
    useAccounts([hanami, yozakura], hanami.uuid);
    await mount();
    expect(buttonIn(page().querySelector("header") as HTMLElement, "添加微软账户").dataset.variant).toBe("primary");
    expect(buttonIn(cardOf("Yozakura"), "重新登录")).toBeDefined();
    await openMenu("Yozakura 的更多操作");
    expect(menuLabels()).toEqual(["设为当前账户", "复制 UUID", "删除账户"]);
  });

  it("刷新账户信息：进行中按钮忙碌，成功后弹「账户信息已更新」并重新取皮肤", async () => {
    const refreshed = deferred<AccountDto>();
    ipc.overrides.set("refresh_account", () => refreshed.promise);
    await mount();
    const skinCalls = callsOf(ipc, "skin_info").length;
    const spot = page().querySelector("section") as HTMLElement;
    await click(buttonIn(spot, "刷新账户信息"));
    expect(callsOf(ipc, "refresh_account")).toEqual([{ uuid: hanami.uuid }]);
    expect(buttonIn(spot, "刷新账户信息").getAttribute("aria-busy")).toBe("true");
    refreshed.resolve({ ...hanami, last_verified_at: NOW });
    await flush();
    expect(buttonIn(spot, "刷新账户信息").hasAttribute("aria-busy")).toBe(false);
    expect(toastTitles()).toEqual(["success:账户信息已更新"]);
    expect(callsOf(ipc, "skin_info").slice(skinCalls)).toEqual([{ accountUuid: hanami.uuid }]);
  });

  it("刷新进行中再从账户卡菜单点刷新：不发第二次刷新，聚光卡按钮一直忙到这一次落定，只弹一次成功", async () => {
    const refreshed = deferred<AccountDto>();
    ipc.overrides.set("refresh_account", () => refreshed.promise);
    await mount();
    const spot = page().querySelector("section") as HTMLElement;
    await click(buttonIn(spot, "刷新账户信息"));
    await openMenu("Hanami 的更多操作", cardOf("Hanami"));
    const item = [...document.querySelectorAll<HTMLElement>(':not([data-exiting]) > [role="menu"] [role="menuitem"]')].find((i) => i.textContent === "刷新账户信息");
    if (item === undefined) throw new Error("账户卡菜单里没有刷新账户信息");
    expect(item.getAttribute("aria-disabled")).toBe("true");
    await click(item);
    expect(callsOf(ipc, "refresh_account")).toEqual([{ uuid: hanami.uuid }]);
    expect(buttonIn(spot, "刷新账户信息").getAttribute("aria-busy")).toBe("true");
    refreshed.resolve({ ...hanami, last_verified_at: NOW });
    await flush();
    expect(buttonIn(spot, "刷新账户信息").hasAttribute("aria-busy")).toBe(false);
    expect(toastTitles()).toEqual(["success:账户信息已更新"]);
  });

  it("刷新失败：错误通知带后端原文，按钮恢复", async () => {
    ipc.overrides.set("refresh_account", () => {
      throw new IpcError("Http", "无法连接到 api.minecraftservices.com");
    });
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    await mount();
    const spot = page().querySelector("section") as HTMLElement;
    await click(buttonIn(spot, "刷新账户信息"));
    expect(launcher.state.toasts.map((t) => [t.tone, t.title, t.body])).toEqual([["error", "无法刷新账户", "无法连接到 api.minecraftservices.com"]]);
    expect(buttonIn(spot, "刷新账户信息").hasAttribute("aria-busy")).toBe(false);
    expect(error).toHaveBeenCalledTimes(1);
  });

  it("当前微软账户失效时重新登录走设备码登录", async () => {
    useAccounts([{ ...hanami, status: "expired" }, steve], hanami.uuid);
    const login = deferred<AccountDto>();
    ipc.overrides.set("microsoft_login", () => login.promise);
    await mount();
    await click(buttonIn(page().querySelector("section") as HTMLElement, "重新登录"));
    expect(callsOf(ipc, "microsoft_login")).toEqual([{}]);
    expect(launcher.state.login?.kind).toBe("microsoft");
  });
});

describe("账户页：添加", () => {
  it("页头主按钮开设备码登录，「添加其他账户」菜单开离线与外置登录", async () => {
    ipc.overrides.set("microsoft_login", () => new Promise(() => undefined));
    await mount();
    const header = page().querySelector("header") as HTMLElement;
    await click(buttonIn(header, "添加微软账户"));
    expect(launcher.state.login?.kind).toBe("microsoft");
    await act(async () => {
      await launcher.actions.closeLogin();
    });
    const other = buttonIn(header, "添加其他账户");
    act(() => other.focus());
    await click(other);
    await chooseMenuItem("外置登录");
    expect(launcher.state.login).toEqual({ kind: "authlib", intent: { kind: "manual" }, prefill: null, dropped: null });
  });

  it("添加卡的三行分别打开三种登录", async () => {
    await mount();
    const add = [...page().querySelectorAll("h3")].find((h) => h.textContent === "添加账户")?.parentElement as HTMLElement;
    const rows = [...add.querySelectorAll<HTMLButtonElement>("li > button")];
    expect(rows.map((r) => r.textContent)).toEqual([
      "微软账户正版验证，可进入所有在线服务器",
      "离线账户无需联网，适用于单人游戏与离线服务器",
      "外置登录LittleSkin 等第三方认证服务器",
    ]);
    await click(rows[1]);
    expect(launcher.state.login).toEqual({ kind: "offline", intent: { kind: "manual" } });
  });

  it("没有账户：空状态替代聚光卡，下方只剩添加卡", async () => {
    useAccounts([], null);
    await mount();
    expect(subtitle()).toBe("暂无可用的账户");
    expect(page().querySelector("h2")?.textContent).toBe("暂无账户");
    expect(page().textContent).toContain("启动游戏需要一个账户。正版玩家请添加微软账户，单人游戏或离线服务器可使用离线账户。");
    expect(page().textContent).toContain("全部账户0 个");
    expect(cardNames()).toEqual([]);
    await click(buttonIn(page(), "添加离线账户"));
    expect(launcher.state.login).toEqual({ kind: "offline", intent: { kind: "manual" } });
  });
});

describe("账户页：复制 UUID", () => {
  it("菜单复制写入分段后的 UUID，成功不弹通知", async () => {
    await mount();
    await openMenu("Steve 的更多操作");
    await chooseMenuItem("复制 UUID");
    expect(net.clipboard.writeText).toHaveBeenCalledWith("0f3c5a7e-9b1d-4f6a-8c2e-4a6b8d0f2a4c");
    expect(launcher.state.toasts).toEqual([]);
  });

  it("剪贴板被拒绝：弹「复制失败」，正文为错误原文", async () => {
    net.clipboard.writeText.mockImplementation(() => Promise.reject(new Error("Document is not focused.")));
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    await mount();
    await openMenu("Steve 的更多操作");
    await chooseMenuItem("复制 UUID");
    expect(launcher.state.toasts.map((t) => [t.tone, t.title, t.body])).toEqual([["error", "复制失败", "Document is not focused."]]);
  });

  it("聚光卡的复制按钮遇到剪贴板被拒绝：只报一次「复制失败」，按钮不显示「已复制」，也不留下未处理的拒绝", async () => {
    net.clipboard.writeText.mockImplementation(() => Promise.reject(new Error("Document is not focused.")));
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    const unhandled = vi.fn();
    process.on("unhandledRejection", unhandled);
    try {
      await mount();
      const spot = page().querySelector("section") as HTMLElement;
      await click(spot.querySelector('button[aria-label="复制 UUID"]') as HTMLButtonElement);
      await flush();
      expect(net.clipboard.writeText).toHaveBeenCalledTimes(1);
      expect(spot.querySelector('button[aria-label="已复制"]')).toBeNull();
      expect(launcher.state.toasts.map((t) => [t.tone, t.title, t.body])).toEqual([["error", "复制失败", "Document is not focused."]]);
      // 未处理的拒绝在下一轮事件循环才上报
      await act(async () => {
        await vi.advanceTimersByTimeAsync(0);
        await new Promise<void>((resolve) => realSetImmediate(resolve));
      });
      expect(unhandled).not.toHaveBeenCalled();
    } finally {
      process.off("unhandledRejection", unhandled);
    }
  });

  it("聚光卡的复制按钮原位换成「已复制」，2000 ms 后复原", async () => {
    await mount();
    const spot = page().querySelector("section") as HTMLElement;
    const copy = spot.querySelector<HTMLButtonElement>('button[aria-label="复制 UUID"]') as HTMLButtonElement;
    await click(copy);
    expect(net.clipboard.writeText).toHaveBeenCalledWith("6a1f0c0e-4b5d-4c3e-9f2a-7b8c9d0e1f20");
    expect(spot.querySelector('button[aria-label="已复制"]')).not.toBeNull();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2000);
    });
    expect(spot.querySelector('button[aria-label="复制 UUID"]')).not.toBeNull();
    expect(launcher.state.toasts).toEqual([]);
  });
});

describe("账户页：断网、加载与读取失败", () => {
  it("断网：横幅出现，微软与外置登录入口置灰，离线账户照常可加；恢复后横幅消失", async () => {
    net.onLine = false;
    await mount();
    expect(page().textContent).toContain("无网络连接");
    const header = page().querySelector("header") as HTMLElement;
    await click(buttonIn(header, "添加微软账户"));
    expect(buttonIn(header, "添加微软账户").getAttribute("aria-disabled")).toBe("true");
    expect(launcher.state.login).toBeNull();
    expect(buttonIn(page().querySelector("section") as HTMLElement, "刷新账户信息").getAttribute("aria-disabled")).toBe("true");
    const add = [...page().querySelectorAll("h3")].find((h) => h.textContent === "添加账户")?.parentElement as HTMLElement;
    const rows = [...add.querySelectorAll<HTMLButtonElement>("li > button")];
    expect(rows.map((r) => [r.textContent, r.disabled])).toEqual([
      ["微软账户联网后才能登录", true],
      ["离线账户无需联网，适用于单人游戏与离线服务器", false],
      ["外置登录联网后才能登录", true],
    ]);
    await click(rows[1]);
    expect(launcher.state.login?.kind).toBe("offline");
    net.onLine = true;
    act(() => {
      window.dispatchEvent(new Event("online"));
    });
    expect(liveText()).not.toContain("无网络连接");
  });

  it("停留期间断网：横幅从略小处淡入，恢复联网时淡出并让出位置，下面的内容由页面让位接住", async () => {
    await mount();
    const root = page().firstElementChild as HTMLElement;
    act(() => {
      net.onLine = false;
      window.dispatchEvent(new Event("offline"));
    });
    const banner = [...root.children].find((child) => child.textContent?.includes("无网络连接")) as HTMLElement;
    // 横幅是页面的直接子项（页面的让位只认直接子项），挂上的那一刻从透明、0.98 起
    expect(banner.style.opacity).toBe("0");
    expect(banner.style.transform).toContain("scale(0.98)");
    act(() => {
      net.onLine = true;
      window.dispatchEvent(new Event("online"));
    });
    expect(liveText()).not.toContain("无网络连接");
    expect(banner.hasAttribute("inert")).toBe(true);
  });

  it("构建里没有微软登录 client_id：标题栏按钮与添加卡的微软一行置灰，原因写明去设置里填，点了不发起；其余照常", async () => {
    ipc.overrides.set("get_config", () => configDto({ has_client_id: false, microsoft_login_available: false }));
    await mount();
    const header = page().querySelector("header") as HTMLElement;
    const microsoft = buttonIn(header, "添加微软账户");
    expect(microsoft.getAttribute("aria-disabled")).toBe("true");
    act(() => {
      microsoft.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tipId = microsoft.getAttribute("aria-describedby");
    expect(tipId === null ? null : document.getElementById(tipId)?.textContent).toBe("此版本未内置微软登录，在设置中填入 client_id 后可用");
    await click(microsoft);
    expect(launcher.state.login).toBeNull();

    const add = [...page().querySelectorAll("h3")].find((h) => h.textContent === "添加账户")?.parentElement as HTMLElement;
    const rows = [...add.querySelectorAll<HTMLButtonElement>("li > button")];
    expect(rows.map((r) => [r.textContent, r.disabled])).toEqual([
      ["微软账户此版本未内置微软登录，在设置中填入 client_id 后可用", true],
      ["离线账户无需联网，适用于单人游戏与离线服务器", false],
      ["外置登录LittleSkin 等第三方认证服务器", false],
    ]);
    await click(rows[0]);
    expect(callsOf(ipc, "microsoft_login")).toEqual([]);
    await click(rows[1]);
    expect(launcher.state.login?.kind).toBe("offline");
  });

  it("断网：菜单里的刷新与外置登录只写标签并禁用，原因放进悬停的提示气泡；点了不发起", async () => {
    net.onLine = false;
    await mount();
    const menuItems = () => [...document.querySelectorAll<HTMLElement>(':not([data-exiting]) > [role="menu"] [role="menuitem"]')];
    const reasonOf = async (item: HTMLElement) => {
      act(() => {
        item.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1000);
      });
      const tipId = item.getAttribute("aria-describedby");
      if (tipId === null) throw new Error(`「${item.textContent}」悬停后没有关联提示气泡`);
      return document.getElementById(tipId)?.textContent;
    };

    await openMenu("Hanami 的更多操作", cardOf("Hanami"));
    expect(menuLabels()).toEqual(["刷新账户信息", SKIN_COPY.entry, "复制 UUID", "删除账户"]);
    const refresh = menuItems()[0];
    expect(refresh.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(refresh)).toBe("联网后才能登录");
    await click(refresh);
    expect(callsOf(ipc, "refresh_account")).toEqual([]);
    const skin = menuItems()[1];
    expect(skin.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(skin)).toBe("联网后才能更换皮肤");
    await click(skin);
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    act(() => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    await flush();

    const other = buttonIn(page().querySelector("header") as HTMLElement, "添加其他账户");
    act(() => other.focus());
    await click(other);
    expect(menuLabels()).toEqual(["离线账户", "外置登录"]);
    const authlib = menuItems()[1];
    expect(authlib.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(authlib)).toBe("联网后才能登录");
    await click(authlib);
    expect(launcher.state.login).toBeNull();
  });

  it("加载超过 300 ms 才出现骨架，出现后至少保持 300 ms；等待期骨架占位但不可见，副标题先占一行", async () => {
    const list = deferred<AccountDto[]>();
    ipc.overrides.set("list_accounts", () => list.promise);
    await mount();
    const line = page().querySelector("header p");
    expect([skeletonState(), spotlightName(), line?.textContent]).toEqual(["pending", undefined, ""]);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(skeletonState()).toBe("shown");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(50);
    });
    list.resolve([hanami, steve]);
    await flush();
    // 数据在骨架出现 50 ms 后就到了，骨架仍要满 300 ms
    expect([skeletonState(), spotlightName()]).toEqual(["shown", undefined]);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(250);
    });
    expect([skeletonState(), spotlightName()]).toEqual([null, "Hanami"]);
    // 副标题是同一行填上文字，页头没有长出新的一行
    expect(page().querySelector("header p")).toBe(line);
    expect(line?.textContent).toBe("2 个账户 · 启动游戏时使用「Hanami」");
  });

  it("骨架照真实结构画：聚光卡的舞台、名称行、验证与添加日期一行和动作，分区标题一行，两张账户卡加添加卡", async () => {
    ipc.overrides.set("list_accounts", () => new Promise(() => undefined));
    await mount();
    const bones = page().querySelector('div[aria-busy="true"] > [aria-hidden="true"]') as HTMLElement;
    expect(bones.querySelectorAll('[data-variant="spot"]')).toHaveLength(1);
    expect(["nameRow", "facts", "spotActions"].map((name) => bones.querySelectorAll(`[class*="${name}"]`).length)).toEqual([1, 1, 1]);
    expect(bones.querySelectorAll('[class*="sectionBone"]')).toHaveLength(1);
    expect(bones.querySelectorAll('[data-variant="card"]')).toHaveLength(2);
    expect(bones.querySelectorAll('[class*="cardFoot"]')).toHaveLength(2);
    expect(bones.querySelectorAll('[class*="addCard"]')).toHaveLength(1);
    // 骨架不带标题与按钮：淡出期间它还在 DOM 里，不能被当成真内容找到
    expect(bones.querySelectorAll("h1, h2, h3, section, button")).toHaveLength(0);
  });

  it("读了 10 s 还没读完：骨架下方补一行「比平时慢」，读完随骨架一起收起", async () => {
    const list = deferred<AccountDto[]>();
    ipc.overrides.set("list_accounts", () => list.promise);
    await mount();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(skeletonState()).toBe("shown");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(9_699);
    });
    expect(page().textContent).not.toContain("比平时慢一些，仍在加载…");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    // 骨架在读屏里是隐藏的，说明不能放在骨架里
    const hint = [...page().querySelectorAll("p")].find((p) => p.textContent === "比平时慢一些，仍在加载…");
    expect(hint?.closest('[aria-hidden="true"]')).toBeNull();
    list.resolve([hanami]);
    await flush();
    expect(liveText()).not.toContain("比平时慢一些，仍在加载…");
    expect(spotlightName()).toBe("Hanami");
  });

  it("300 ms 内读完不出现骨架：等待期只占位，读完内容淡入", async () => {
    const list = deferred<AccountDto[]>();
    ipc.overrides.set("list_accounts", () => list.promise);
    await mount();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(200);
    });
    expect(skeletonState()).toBe("pending");
    list.resolve([hanami]);
    await flush();
    expect(skeletonState()).toBeNull();
    expect(spotlightName()).toBe("Hanami");
    // 等过加载才挂上的正文整体淡入一次，里面的区块不再按页面序号各自入场
    const spot = page().querySelector("section") as HTMLElement;
    expect(spot.hasAttribute("data-entrance")).toBe(false);
    const content = page().querySelector('[class*="loadable"] > :not([aria-hidden])') as HTMLElement;
    expect(content.style.opacity).toBe("0");
  });

  /** 进页之前就读过的皮肤信息（主页问候卡这类地方读过）。 */
  function SkinRead({ uuid }: { uuid: string }) {
    useSkinInfo(uuid);
    return null;
  }

  /**
   * 账户与皮肤信息早已读到之后才进页：先只挂状态容器读完数据，再挂上页面，页面挂载那一刻正文就在。
   * 皮肤都是默认皮肤，本文件默认又没有材质源：页面挂载那一刻就知道要放下载原版材质那一行。
   */
  async function enterWithAccountsRead() {
    ipc.overrides.set("skin_info", () => ({ kind: "default", path: "entity/player/wide/noor", model: "wide" }));
    const tree = (withPage: boolean) => (
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          {accounts.map((account) => (
            <SkinRead key={account.uuid} uuid={account.uuid} />
          ))}
          {withPage && <AccountsPage route={{ page: "accounts" }} />}
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    );
    view = render(tree(false));
    await flush();
    view.rerender(tree(true));
  }

  /** 页面里参与错开入场的元素：[标签, 入场序号]，按文档顺序。 */
  const entrances = () => [...page().querySelectorAll("[data-entrance]")].map((el) => [el.tagName.toLowerCase(), el.getAttribute("data-entrance")]);

  it("进页时账户早已读到：空的横幅槽不占序号，聚光卡与分区紧接着页头往下编号，错开入场", async () => {
    await enterWithAccountsRead();
    // 分区之后那一行下载原版材质（div）也领一个号
    expect(entrances()).toEqual([
      ["header", "0"],
      ["section", "1"],
      ["section", "2"],
      ["div", "3"],
    ]);
    expect(spotlightName()).toBe("Hanami");
  });

  it("进页时账户早已读到且断网：横幅占页头之后的 1 号，聚光卡与分区往后顺一位", async () => {
    net.onLine = false;
    await enterWithAccountsRead();
    const banner = [...page().querySelectorAll<HTMLElement>("[data-entrance]")].find((el) => el.textContent?.includes("无网络连接"));
    expect(banner?.getAttribute("data-entrance")).toBe("1");
    expect(entrances()).toEqual([
      ["header", "0"],
      ["div", "1"],
      ["section", "2"],
      ["section", "3"],
      ["div", "4"],
    ]);
    expect(spotlightName()).toBe("Hanami");
  });

  it("无法读取账户列表：错误卡给出原文，点重试重新读取", async () => {
    let fail = true;
    ipc.overrides.set("list_accounts", () => {
      if (fail) throw new IpcError("io", "accounts.json 读取失败：拒绝访问");
      return accounts;
    });
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    await mount();
    expect(page().textContent).toContain("无法读取账户列表");
    expect(page().textContent).toContain("accounts.json 读取失败：拒绝访问");
    expect(spotlightName()).toBeUndefined();
    fail = false;
    await click(buttonIn(page(), "重试"));
    expect(callsOf(ipc, "list_accounts").length).toBe(2);
    expect(spotlightName()).toBe("Hanami");
    expect(liveText()).not.toContain("无法读取账户列表");
  });

  it("读取失败后点重试成功：「全部账户」分区与聚光卡一样从透明与 0.98 落位，不同帧硬切出现，也不另领页面入场序号", async () => {
    let fail = true;
    ipc.overrides.set("list_accounts", () => {
      if (fail) throw new IpcError("io", "accounts.json 读取失败：拒绝访问");
      return accounts;
    });
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    await mount();
    fail = false;
    await click(buttonIn(page(), "重试"));
    const [spot, section] = live(page().querySelectorAll("section"));
    expect([spot.querySelector("h2")?.textContent, section.textContent?.startsWith("全部账户")]).toEqual(["Hanami", true]);
    const enter = (el: HTMLElement) => [el.parentElement?.style.opacity, el.parentElement?.style.transform, el.hasAttribute("data-entrance")];
    expect(enter(spot)).toEqual(["0", "scale(0.98)", false]);
    expect(enter(section)).toEqual(["0", "scale(0.98)", false]);
  });

  it("点重试：错误卡留在原处、重试按钮转圈，等多久都不换成骨架；又失败时同一张卡原位换上新原文", async () => {
    let attempt = 0;
    const second = deferred<AccountDto[]>();
    ipc.overrides.set("list_accounts", () => {
      attempt += 1;
      if (attempt === 1) throw new IpcError("io", "accounts.json 读取失败：拒绝访问");
      return second.promise;
    });
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    await mount();
    const errorCard = () => live(page().querySelectorAll('[data-pad="lg"]')).find((card) => card.textContent?.includes("无法读取账户列表"));
    const before = errorCard();
    expect(before).toBeDefined();
    await click(buttonIn(page(), "重试"));
    expect(buttonIn(page(), "重试").getAttribute("aria-busy")).toBe("true");
    expect(skeletonState()).toBeNull();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1_000);
    });
    expect([errorCard(), skeletonState(), subtitle()]).toEqual([before, null, ""]);
    second.reject(new IpcError("io", "accounts.json 被另一个程序占用"));
    await flush();
    expect(errorCard()).toBe(before);
    expect(before?.textContent).toContain("accounts.json 被另一个程序占用");
    expect(buttonIn(page(), "重试").hasAttribute("aria-busy")).toBe(false);
  });
});

describe(SKIN_COPY.entry, () => {
  const kumo = accountDto({
    uuid: "c4d5e6f7a8b94c0d8e1f2a3b4c5d6e7f",
    name: "Kumo",
    account_type: "authlib_injector",
    auth_server: "Example Skin",
    server_url: "https://skin.example/api/yggdrasil/",
    username: "kumo@example.com",
    last_verified_at: NOW - HOUR,
  });
  const spot = () => page().querySelector("section") as HTMLElement;
  const spotButtons = () => live(spot().querySelectorAll("button")).map((b) => b.textContent);
  const closeMenu = async () => {
    act(() => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    await flush();
  };
  const liveDialogs = () => [...document.querySelectorAll<HTMLElement>('[role="dialog"]')].filter((d) => d.closest("[data-exiting]") === null);

  beforeEach(() => {
    ipc.overrides.set("skin_upload_options", () => ({ skin: true, cape: true }));
  });

  // 跨页时先请求再挂载，同页时先挂载再请求，两条路径都只能打开一次。
  it.each([true, false])(`${SKIN_COPY.title} · mounted = %s`, async (mounted) => {
    useAccounts([hanami, kumo], kumo.uuid);
    if (!mounted) requestOpenSkinDialog(kumo.uuid);
    await mount();
    if (mounted) {
      act(() => requestOpenSkinDialog(kumo.uuid));
      await flush();
    }
    const dialogs = liveDialogs();
    expect(SKIN_COPY.entry).toContain(CAPE_COPY.title);
    expect(SKIN_COPY.title).toBe(SKIN_COPY.entry);
    expect(dialogs.map((box) => box.querySelector("h2")?.textContent)).toEqual([SKIN_COPY.title]);
    expect(dialogs[0].textContent).toContain(kumo.name);
    expect(callsOf(ipc, "skin_upload_options")).toEqual([{ accountUuid: kumo.uuid }]);
    expect(consumeOpenSkinDialog()).toBeNull();
  });

  it("登录有效的微软与外置登录账户：聚光卡动作区有次按钮，聚光卡与账户卡的更多菜单在「复制 UUID」前各一项", async () => {
    useAccounts([hanami, kumo, steve, yozakura], hanami.uuid);
    await mount();
    expect(spotButtons().filter((t) => t === "刷新账户信息" || t === SKIN_COPY.entry)).toEqual(["刷新账户信息", SKIN_COPY.entry]);
    await openMenu("Hanami 的更多操作", spot());
    expect(menuLabels()).toEqual([SKIN_COPY.entry, "复制 UUID", "删除账户"]);
    await closeMenu();
    await openMenu("Kumo 的更多操作", cardOf("Kumo"));
    expect(menuLabels()).toEqual(["设为当前账户", "刷新账户信息", SKIN_COPY.entry, "复制 UUID", "删除账户"]);
    await closeMenu();
    await openMenu("Steve 的更多操作", cardOf("Steve"));
    expect(menuLabels()).toEqual(["设为当前账户", "复制 UUID", "删除账户"]);
    await closeMenu();
    await openMenu("Yozakura 的更多操作", cardOf("Yozakura"));
    expect(menuLabels()).toEqual(["设为当前账户", "复制 UUID", "删除账户"]);
  });

  it.each([
    ["离线账户", steve],
    ["已失效的外置登录账户", yozakura],
  ])("当前账户是%s时聚光卡没有入口，更多菜单里也没有", async (_kind, account) => {
    useAccounts([account, hanami], account.uuid);
    await mount();
    expect(spotButtons()).not.toContain(SKIN_COPY.entry);
    await openMenu(`${account.name} 的更多操作`, spot());
    expect(menuLabels()).not.toContain(SKIN_COPY.entry);
  });

  it("断网：聚光卡的按钮置灰，悬停写明联网后才能更换皮肤，点了不打开弹窗", async () => {
    net.onLine = false;
    await mount();
    const entry = buttonIn(spot(), SKIN_COPY.entry);
    expect(entry.getAttribute("aria-disabled")).toBe("true");
    act(() => {
      entry.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tipId = entry.getAttribute("aria-describedby");
    expect(tipId === null ? null : document.getElementById(tipId)?.textContent).toBe("联网后才能更换皮肤");
    await click(entry);
    expect(liveDialogs()).toEqual([]);
    expect(callsOf(ipc, "skin_upload_options")).toEqual([]);
  });

  it("从账户卡菜单打开的是那张卡的账户的弹窗，不切换当前账户；这个账户被删时弹窗随之关掉", async () => {
    useAccounts([hanami, kumo], hanami.uuid);
    await mount();
    await openMenu("Kumo 的更多操作", cardOf("Kumo"));
    await chooseMenuItem(SKIN_COPY.entry);
    const [box] = liveDialogs();
    expect([box.querySelector("h2")?.textContent, box.textContent?.includes("Kumo")]).toEqual([SKIN_COPY.title, true]);
    expect(callsOf(ipc, "skin_upload_options")).toEqual([{ accountUuid: kumo.uuid }]);
    expect(callsOf(ipc, "set_current_account")).toEqual([]);
    expect(spotlightName()).toBe("Hanami");
    await act(async () => {
      await launcher.actions.removeAccount(kumo.uuid);
    });
    await flush();
    expect(liveDialogs()).toEqual([]);
    expect(spotlightName()).toBe("Hanami");
  });
});
