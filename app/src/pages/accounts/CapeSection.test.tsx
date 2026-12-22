// @vitest-environment jsdom
// @module-tag heavy-page
// 「皮肤与披风」弹窗的披风区：从账户页聚光卡打开弹窗，正版列出拥有的披风并点选切换、隐藏；外置登录按服务器是否允许
// 置灰或给出选图、上传、清除；各种结局的通知与分流，以及与换皮肤共用的限流冷却。
// 披风的五条命令经 vi.mock 桩掉 ipc/capes（不落到假后端），其余命令走可改写的替身桥；系统选择文件对话框照皮肤弹窗的写法桩掉。
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import type { AccountDto } from "../../ipc/accounts";
import type { CapeChangeDto, CapeDraftDto, OwnedCapeDto } from "../../ipc/capes";
import { IpcError } from "../../ipc/errors";
import type { SkinUploadOptionsDto } from "../../ipc/skins";
import { APP_NAME } from "../../lib/app-info";
import { NO_ART, setArtStatus } from "../../mc/art";
import { clearArtCache } from "../../mc/useArt";
import { OverlayRoot } from "../../shell/overlay";
import { pickFile } from "../../shell/platform";
import { ShellProvider } from "../../shell/shell";
import { WindowPortProvider, browserWindowPort } from "../../shell/window";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../state/launcher";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { accountDto, bootOverrides, callsOf, deferred, resetRecorder, settle } from "../../test/launcher";
import { capeFileProblem } from "./CapeSection";
import { SKIN_COPY } from "./copy";
import AccountsPage from "./index";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));
vi.mock("../../shell/platform", async (orig) => {
  const actual = await orig<typeof import("../../shell/platform")>();
  return { ...actual, pickFile: vi.fn(actual.pickFile) };
});
const capes = vi.hoisted(() => ({
  listOwnedCapes: vi.fn<(accountUuid: string) => Promise<OwnedCapeDto[]>>(),
  setCape: vi.fn<(accountUuid: string, capeId: string | null) => Promise<CapeChangeDto>>(),
  prepareCapeFile: vi.fn<(path: string) => Promise<CapeDraftDto>>(),
  uploadCape: vi.fn<(accountUuid: string, draftKey: string) => Promise<CapeChangeDto>>(),
  resetCape: vi.fn<(accountUuid: string) => Promise<CapeChangeDto>>(),
}));
vi.mock("../../ipc/capes", () => capes);

const NOW = new Date(2026, 11, 2, 12, 0, 0).getTime();
const HOUR = 3_600_000;

const hanami = accountDto({ uuid: "6a1f0c0e4b5d4c3e9f2a7b8c9d0e1f20", name: "Hanami", account_type: "microsoft", added_at: NOW - 24 * HOUR, last_verified_at: NOW - HOUR });
const kumo = accountDto({
  uuid: "c4d5e6f7a8b94c0d8e1f2a3b4c5d6e7f",
  name: "Kumo",
  account_type: "authlib_injector",
  auth_server: "Example Skin",
  server_url: "https://skin.example/api/yggdrasil/",
  username: "kumo@example.com",
  added_at: NOW - 24 * HOUR,
  last_verified_at: NOW - HOUR,
});

const MIGRATOR_PREVIEW = "aa".repeat(20);
const MIGRATOR: OwnedCapeDto = { id: "11111111-2222-3333-4444-555555555555", alias: "Migrator", active: true, preview: { sha1: MIGRATOR_PREVIEW } };
const VANILLA: OwnedCapeDto = { id: "66666666-7777-8888-9999-000000000000", alias: null, active: false, preview: null };
const DONE: CapeChangeDto = { notes: [] };
const DRAFT: CapeDraftDto = { key: "0123456789abcdef0123456789abcdef01234567" };
const PATH = "C:\\Capes\\kumo.png";

let view: Rendered | undefined;
let launcher: LauncherApi;
let accounts: AccountDto[];
let currentUuid: string;
let net: { onLine: boolean; clipboard: { writeText: ReturnType<typeof vi.fn> }; userAgent: string };
let fetched: string[];
/** 假后端此刻拥有的披风：切换成功后用例按需改它，列表重读时读到的就是新的。 */
let owned: OwnedCapeDto[];

function Probe() {
  launcher = useLauncher();
  return null;
}

function useAccounts(list: AccountDto[], current: string) {
  accounts = list;
  currentUuid = current;
  bootOverrides(ipc, { accounts: list });
  ipc.overrides.set("list_accounts", () => accounts);
  ipc.overrides.set("current_account", () => accounts.find((a) => a.uuid === currentUuid) ?? null);
}

const flush = () =>
  act(async () => {
    await settle();
  });

async function mount() {
  view = render(
    <WindowPortProvider port={browserWindowPort()}>
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          <AccountsPage route={{ page: "accounts" }} />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    </WindowPortProvider>,
  );
  await flush();
}

const page = () => view?.container as HTMLElement;
const spot = () => page().querySelector("section") as HTMLElement;
const liveDialogs = () => [...document.querySelectorAll<HTMLElement>('[role="dialog"]')].filter((d) => d.closest("[data-exiting]") === null);

function dialogTitled(title: string): HTMLElement {
  const found = liveDialogs().find((d) => d.querySelector("h2")?.textContent === title);
  if (found === undefined) throw new Error(`没有开着的弹窗「${title}」，现有：${liveDialogs().map((d) => d.querySelector("h2")?.textContent).join("、")}`);
  return found;
}
const skinDialog = () => dialogTitled(SKIN_COPY.title);
const skinDialogOpen = () => liveDialogs().some((d) => d.querySelector("h2")?.textContent === SKIN_COPY.title);

/** 弹窗里的披风区：标题为「披风」的那一块。 */
function capeArea(): HTMLElement {
  const found = [...skinDialog().querySelectorAll<HTMLElement>("section")].find((s) => s.querySelector("h3")?.textContent === "披风");
  if (found === undefined) throw new Error("弹窗里没有披风区");
  return found;
}

function buttonIn(root: ParentNode, text: string): HTMLButtonElement {
  const el = [...root.querySelectorAll<HTMLButtonElement>("button")].filter((b) => b.closest("[inert]") === null).find((b) => b.textContent === text);
  if (el === undefined) throw new Error(`找不到按钮 ${text}`);
  return el;
}

/** 去掉只给眼睛看的部分（角上的「当前」、小图、加载指示）后的文字，即读屏读到的名称。 */
function spokenText(el: HTMLElement): string {
  const clone = el.cloneNode(true) as HTMLElement;
  clone.querySelectorAll('[aria-hidden="true"]').forEach((node) => node.remove());
  return clone.textContent ?? "";
}

const tileButtons = () => [...capeArea().querySelectorAll<HTMLButtonElement>("ul button")];
const tiles = () => tileButtons().map((b) => [spokenText(b), b.getAttribute("aria-current")]);
function tile(label: string): HTMLButtonElement {
  const found = tileButtons().find((b) => spokenText(b) === label);
  if (found === undefined) throw new Error(`披风列表里没有「${label}」，现有：${tiles().map(([text]) => text).join("、")}`);
  return found;
}

const click = async (el: Element) => {
  act(() => {
    el.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 }));
  });
  await flush();
};

/** 悬停后关联的提示气泡里的原因。 */
async function reasonOf(el: HTMLElement): Promise<string | null | undefined> {
  act(() => {
    el.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
  });
  await act(async () => {
    await vi.advanceTimersByTimeAsync(1000);
  });
  const tipId = el.getAttribute("aria-describedby");
  if (tipId === null) throw new Error(`「${spokenText(el)}」悬停后没有关联提示气泡`);
  return document.getElementById(tipId)?.textContent;
}

async function openFromSpotlight() {
  await click(buttonIn(spot(), SKIN_COPY.entry));
  return skinDialog();
}

const toasts = () => launcher.state.toasts.map((t) => [t.tone, t.title, t.body]);

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(NOW);
  resetRecorder(ipc);
  stubResizeObserver();
  stubMatchMedia(false);
  stubCanvas();
  net = { onLine: true, clipboard: { writeText: vi.fn(() => Promise.resolve()) }, userAgent: "Windows" };
  vi.stubGlobal("navigator", net);
  fetched = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) => {
      fetched.push(url);
      return { ok: true, status: 200, blob: async () => new Blob([url]) };
    }),
  );
  vi.stubGlobal("createImageBitmap", vi.fn(async () => ({ width: 64, height: 32 })));
  vi.mocked(pickFile).mockReset();
  useAccounts([hanami, kumo], hanami.uuid);
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("skin_info", () => null);
  ipc.overrides.set("skin_upload_options", (): SkinUploadOptionsDto => ({ skin: true, cape: false }));
  owned = [MIGRATOR, VANILLA];
  for (const fn of Object.values(capes)) fn.mockReset();
  capes.listOwnedCapes.mockImplementation(async () => owned);
  capes.setCape.mockImplementation(async () => DONE);
  capes.prepareCapeFile.mockImplementation(async () => DRAFT);
  capes.uploadCape.mockImplementation(async () => DONE);
  capes.resetCape.mockImplementation(async () => DONE);
});

afterEach(() => {
  setArtStatus(NO_ART);
  clearArtCache();
  vi.unstubAllGlobals();
});

describe("披风区：正版账户", () => {
  it("列出拥有的披风与「不显示披风」：当前那件标为当前，没有名字的写「未命名披风」，小图按缓存键经 /cape/ 取", async () => {
    await mount();
    await openFromSpotlight();
    expect(capes.listOwnedCapes.mock.calls).toEqual([[hanami.uuid]]);
    expect(tiles()).toEqual([
      ["Migrator", "true"],
      ["未命名披风", null],
      ["不显示披风", null],
    ]);
    expect(fetched).toContain(`http://petalfall-tex.localhost/cape/${MIGRATOR_PREVIEW}.png`);
    // 正版不能从这里上传披风，没有选图与上传
    expect(capeArea().textContent).not.toContain("上传披风");
    expect(capeArea().textContent).toContain("选择后立即生效");
  });

  it("点另一件：连点两下也只发一次；进行中那一项转着、别的不能点；换好后皮肤与列表重读、当前标记挪过去，弹通知，弹窗留着", async () => {
    const reply = deferred<CapeChangeDto>();
    capes.setCape.mockImplementation(() => reply.promise);
    await mount();
    await openFromSpotlight();
    const skinReads = callsOf(ipc, "skin_info").length;
    await click(tile("未命名披风"));
    await click(tile("未命名披风"));
    expect(capes.setCape.mock.calls).toEqual([[hanami.uuid, VANILLA.id]]);
    expect(tile("未命名披风").getAttribute("aria-busy")).toBe("true");
    expect(tile("Migrator").getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(tile("不显示披风"))).toBe("正在更换披风…");

    // 换好了、列表还在重读：点的那一项接着转，当前标记还没挪
    const relist = deferred<OwnedCapeDto[]>();
    capes.listOwnedCapes.mockImplementation(() => relist.promise);
    reply.resolve(DONE);
    await flush();
    expect(capes.listOwnedCapes).toHaveBeenCalledTimes(2);
    expect(callsOf(ipc, "skin_info").slice(skinReads)).toContainEqual({ accountUuid: hanami.uuid });
    expect(tile("未命名披风").getAttribute("aria-busy")).toBe("true");
    expect(tile("Migrator").getAttribute("aria-current")).toBe("true");

    relist.resolve([{ ...MIGRATOR, active: false }, { ...VANILLA, active: true }]);
    await flush();
    expect(tiles()).toEqual([
      ["Migrator", null],
      ["未命名披风", "true"],
      ["不显示披风", null],
    ]);
    expect(tile("未命名披风").hasAttribute("aria-busy")).toBe(false);
    expect(toasts()).toEqual([["success", "披风已更换", "游戏中需重新进入世界或服务器后才能显示新披风"]]);
    expect(skinDialogOpen()).toBe(true);
  });

  it("每次打开弹窗都向服务器现查：关掉再打开时重读一次，列表换成服务器此刻的样子", async () => {
    await mount();
    await openFromSpotlight();
    await click(buttonIn(skinDialog(), "关闭"));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(skinDialogOpen()).toBe(false);
    owned = [{ ...MIGRATOR, active: false }, VANILLA];
    await openFromSpotlight();
    expect(capes.listOwnedCapes).toHaveBeenCalledTimes(2);
    expect(tiles()).toEqual([
      ["Migrator", null],
      ["未命名披风", null],
      ["不显示披风", "true"],
    ]);
  });

  it("点当前那一件不发请求", async () => {
    await mount();
    await openFromSpotlight();
    await click(tile("Migrator"));
    expect(capes.setCape).not.toHaveBeenCalled();
  });

  it("「不显示披风」传 null；读回的档案仍有披风时另弹一条说明", async () => {
    capes.setCape.mockImplementation(async () => ({ notes: ["stale"] }));
    await mount();
    await openFromSpotlight();
    await click(tile("不显示披风"));
    expect(capes.setCape.mock.calls).toEqual([[hanami.uuid, null]]);
    expect(toasts()).toEqual([
      ["success", "已不显示披风", "游戏中需重新进入世界或服务器后才能生效"],
      ["info", "更改可能稍后才显示", "服务器已接受此次更改，读回的档案仍是之前的披风。请稍后刷新账户信息"],
    ]);
  });

  it("账户在等回音期间被删：改弹说明", async () => {
    capes.setCape.mockImplementation(async () => ({ notes: ["account_removed"] }));
    await mount();
    await openFromSpotlight();
    await click(tile("未命名披风"));
    expect(toasts()).toEqual([["info", "披风已更换", "服务器上的更换已生效。账户 Hanami 已在更换期间删除"]]);
  });

  it("一件披风都没有：只写一句说明，没有「不显示披风」", async () => {
    owned = [];
    await mount();
    await openFromSpotlight();
    expect(capeArea().textContent).toContain("此账户暂无披风");
    expect(capeArea().textContent).not.toContain("选择后立即生效");
    expect(tileButtons()).toEqual([]);
  });

  it("读列表遇到服务器故障：说的是皮肤服务，不是登录服务；重试后列出", async () => {
    let fails = true;
    capes.listOwnedCapes.mockImplementation(async () => {
      if (fails) throw new IpcError("ServiceUnavailable", "登录服务暂时不可用（获取游戏档案：HTTP 503）", { step: "获取游戏档案", status: 503 });
      return owned;
    });
    await mount();
    await openFromSpotlight();
    expect(capeArea().textContent).toContain("无法读取此账户的披风");
    expect(capeArea().textContent).toContain("皮肤服务暂时不可用，请稍后重试");
    expect(capeArea().textContent).not.toContain("登录服务");
    fails = false;
    await click(buttonIn(capeArea(), "重试"));
    expect(tiles().map(([text]) => text)).toEqual(["Migrator", "未命名披风", "不显示披风"]);
  });

  it("其他失败写在披风区下方，可复制错误信息；弹窗留着", async () => {
    capes.setCape.mockImplementation(async () => {
      throw new IpcError("TextureRejected", "皮肤服务拒绝了这次更换（HTTP 400）：profile does not own cape", { status: 400, error: null, error_message: "profile does not own cape" });
    });
    await mount();
    await openFromSpotlight();
    await click(tile("未命名披风"));
    const alert = capeArea().querySelector<HTMLElement>('[role="alert"]') as HTMLElement;
    expect(alert.textContent).toContain("无法更换披风");
    expect(alert.textContent).toContain("profile does not own cape");
    expect(launcher.state.toasts).toEqual([]);
    await click(buttonIn(alert, "复制错误信息"));
    expect(net.clipboard.writeText.mock.calls[0][0]).toMatch(/^IpcError\(TextureRejected\): /);
    expect(skinDialogOpen()).toBe(true);
  });

  it("闸内续期判定要重新登录：弹窗关掉、重读账户列表，不弹通知", async () => {
    capes.setCape.mockImplementation(async () => {
      accounts = accounts.map((a) => (a.uuid === hanami.uuid ? { ...a, status: "expired" } : a));
      throw new IpcError("ReloginRequired", "登录凭据已失效，请重新登录");
    });
    await mount();
    await openFromSpotlight();
    const reads = callsOf(ipc, "list_accounts").length;
    await click(tile("未命名披风"));
    expect(skinDialogOpen()).toBe(false);
    expect(callsOf(ipc, "list_accounts").length).toBeGreaterThan(reads);
    expect(buttonIn(spot(), "重新登录")).toBeDefined();
    expect(launcher.state.toasts).toEqual([]);
  });

  it("AppNotApproved：弹窗关掉，弹带「打开设置」的错误通知", async () => {
    capes.setCape.mockImplementation(async () => {
      throw new IpcError("AppNotApproved", "后端原文");
    });
    await mount();
    await openFromSpotlight();
    await click(tile("不显示披风"));
    expect(skinDialogOpen()).toBe(false);
    expect(launcher.state.toasts.map((t) => [t.tone, t.title, t.action])).toEqual([["error", "登录应用未获批准", { label: "打开设置", to: { page: "settings", section: "general" } }]]);
  });

  it("限流：披风与皮肤的写操作都到期前不可用、写剩余秒数；到期后照常切换", async () => {
    let limited = true;
    capes.setCape.mockImplementation(async () => {
      if (limited) throw new IpcError("RateLimited", "更换披风的请求过于频繁，服务器暂时拒绝，请稍后重试", { step: "更换披风", retry_after: 90 });
      return DONE;
    });
    await mount();
    const dialog = await openFromSpotlight();
    await click(tile("未命名披风"));
    expect(capeArea().querySelector('[role="alert"]')?.textContent).toContain("更换披风的请求过于频繁");
    // 每次悬停看原因要等 1 秒提示气泡才出来，倒计时随之走一秒
    expect(await reasonOf(tile("不显示披风"))).toBe("请求过于频繁，请在 89 秒后重试");
    expect(await reasonOf(buttonIn(dialog, "恢复默认皮肤"))).toBe("请求过于频繁，请在 88 秒后重试");
    await click(tile("未命名披风"));
    expect(capes.setCape).toHaveBeenCalledTimes(1);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(88_000);
    });
    expect(tile("未命名披风").hasAttribute("aria-disabled")).toBe(false);
    limited = false;
    // 换成功一次即清掉冷却，后面的用例不受影响
    await click(tile("未命名披风"));
    expect(capes.setCape).toHaveBeenCalledTimes(2);
    expect(buttonIn(dialog, "恢复默认皮肤").hasAttribute("aria-disabled")).toBe(false);
  });
});

describe("披风区：外置登录账户", () => {
  beforeEach(() => {
    useAccounts([hanami, kumo], kumo.uuid);
  });

  it("服务器不允许上传披风：整区置灰，写明服务器名；选图、上传、清除都带原因不可用，不查拥有的披风", async () => {
    ipc.overrides.set("skin_upload_options", (): SkinUploadOptionsDto => ({ skin: true, cape: false }));
    await mount();
    await openFromSpotlight();
    const area = capeArea();
    expect(area.textContent).toContain(`Example Skin 不允许从${APP_NAME}上传披风，请在该服务器的网站上更换`);
    for (const label of ["选择图片", "上传披风", "清除披风"]) {
      const button = buttonIn(area, label);
      expect(button.getAttribute("aria-disabled")).toBe("true");
      expect(await reasonOf(button)).toBe(`Example Skin 不允许从${APP_NAME}上传披风`);
    }
    expect(capes.listOwnedCapes).not.toHaveBeenCalled();
  });

  it("允许时：选图做成草稿、小图经 /draft/ 取，上传交草稿键；换好后皮肤重读、草稿清掉，弹通知，弹窗留着", async () => {
    ipc.overrides.set("skin_upload_options", (): SkinUploadOptionsDto => ({ skin: true, cape: true }));
    await mount();
    await openFromSpotlight();
    const upload = buttonIn(capeArea(), "上传披风");
    expect(await reasonOf(upload)).toBe("请先选择图片");
    expect(capeArea().textContent).toContain("请选择一张 64x32 的 PNG 图片");
    // 外置登录选图之后还要点「上传披风」，不是选了就生效
    expect(capeArea().textContent).not.toContain("选择后立即生效");

    vi.mocked(pickFile).mockResolvedValueOnce(PATH);
    await click(buttonIn(capeArea(), "选择图片"));
    expect(vi.mocked(pickFile).mock.calls).toEqual([[{ title: "选择披风图片", filter: { name: "PNG 图片", extensions: ["png"] } }]]);
    expect(capes.prepareCapeFile.mock.calls).toEqual([[PATH]]);
    expect(fetched).toContain(`http://petalfall-tex.localhost/draft/${DRAFT.key}.png`);
    expect(capeArea().querySelector('[role="img"]')?.getAttribute("aria-label")).toBe("新披风");

    const skinReads = callsOf(ipc, "skin_info").length;
    await click(buttonIn(capeArea(), "上传披风"));
    expect(capes.uploadCape.mock.calls).toEqual([[kumo.uuid, DRAFT.key]]);
    expect(callsOf(ipc, "skin_info").slice(skinReads)).toContainEqual({ accountUuid: kumo.uuid });
    expect(toasts()).toEqual([["success", "披风已更换", "游戏中需重新进入世界或服务器后才能显示新披风"]]);
    expect(capeArea().querySelector('[role="img"]')).toBeNull();
    expect(skinDialogOpen()).toBe(true);
  });

  it("上传途中做好了一张新草稿：上传成功只清掉传上去的那张，新草稿留着、可以接着上传", async () => {
    ipc.overrides.set("skin_upload_options", (): SkinUploadOptionsDto => ({ skin: true, cape: true }));
    const next: CapeDraftDto = { key: "89abcdef0123456789abcdef0123456789abcdef" };
    await mount();
    await openFromSpotlight();
    vi.mocked(pickFile).mockResolvedValueOnce(PATH);
    await click(buttonIn(capeArea(), "选择图片"));

    // 第二张还在做草稿时点了上传：传的是第一张
    const preparing = deferred<CapeDraftDto>();
    capes.prepareCapeFile.mockImplementationOnce(() => preparing.promise);
    vi.mocked(pickFile).mockResolvedValueOnce("C:\\Capes\\next.png");
    await click(buttonIn(capeArea(), "选择图片"));
    const reply = deferred<CapeChangeDto>();
    capes.uploadCape.mockImplementationOnce(() => reply.promise);
    await click(buttonIn(capeArea(), "上传披风"));
    expect(capes.uploadCape.mock.calls).toEqual([[kumo.uuid, DRAFT.key]]);

    preparing.resolve(next);
    await flush();
    expect(fetched).toContain(`http://petalfall-tex.localhost/draft/${next.key}.png`);
    reply.resolve(DONE);
    await flush();
    expect(toasts()).toEqual([["success", "披风已更换", "游戏中需重新进入世界或服务器后才能显示新披风"]]);
    expect(capeArea().querySelector('[role="img"]')?.getAttribute("aria-label")).toBe("新披风");

    await click(buttonIn(capeArea(), "上传披风"));
    expect(capes.uploadCape.mock.calls).toEqual([
      [kumo.uuid, DRAFT.key],
      [kumo.uuid, next.key],
    ]);
  });

  it("图片不能用：原因写在选择按钮旁，不弹通知，仍不能上传", async () => {
    ipc.overrides.set("skin_upload_options", (): SkinUploadOptionsDto => ({ skin: true, cape: true }));
    capes.prepareCapeFile.mockImplementation(async () => {
      throw new IpcError("invalid_argument", "后端原文", { field: "path", reason: "bad_size", width: 64, height: 64 });
    });
    await mount();
    await openFromSpotlight();
    vi.mocked(pickFile).mockResolvedValueOnce(PATH);
    await click(buttonIn(capeArea(), "选择图片"));
    expect(capeArea().querySelector("p[aria-live]")?.textContent).toBe("图片尺寸为 64x64，披风只支持 64x32");
    expect(launcher.state.toasts).toEqual([]);
    expect(buttonIn(capeArea(), "上传披风").getAttribute("aria-disabled")).toBe("true");
  });

  it("清除披风先二次确认：取消不发请求，确认后发一次，弹通知", async () => {
    ipc.overrides.set("skin_upload_options", (): SkinUploadOptionsDto => ({ skin: true, cape: true }));
    await mount();
    await openFromSpotlight();
    await click(buttonIn(capeArea(), "清除披风"));
    const ask = dialogTitled("清除披风？");
    expect(ask.textContent).toContain("清除后游戏中将不再显示披风。");
    await click(buttonIn(ask, "取消"));
    expect(capes.resetCape).not.toHaveBeenCalled();
    await click(buttonIn(capeArea(), "清除披风"));
    await click(buttonIn(dialogTitled("清除披风？"), "清除披风"));
    expect(capes.resetCape.mock.calls).toEqual([[kumo.uuid]]);
    expect(toasts()).toEqual([["success", "披风已清除", "游戏中需重新进入世界或服务器后才能生效"]]);
    expect(skinDialogOpen()).toBe(true);
  });
});

describe("披风图片的原因", () => {
  it("只认 path 上的那几种，尺寸按披风说；别的参数错误交给外层", () => {
    expect(capeFileProblem(new IpcError("invalid_argument", "x", { field: "path", reason: "too_large" }))).toBe("图片超过 1 MB，不是有效的披风文件");
    expect(capeFileProblem(new IpcError("invalid_argument", "x", { field: "path", reason: "bad_size", width: 22, height: 17 }))).toBe("图片尺寸为 22x17，披风只支持 64x32");
    expect(capeFileProblem(new IpcError("invalid_argument", "x", { field: "draftKey", reason: "bad_size", width: 64, height: 64 }))).toBeNull();
  });
});
