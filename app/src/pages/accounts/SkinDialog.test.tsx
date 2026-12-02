// @vitest-environment jsdom
// @module-tag heavy-page
// 「更换皮肤」弹窗：从账户页聚光卡打开，选图做成草稿与预览、选体型，上传与恢复默认的各种结局。
// 系统选择文件对话框按发现页的写法桩掉；换皮肤的四条命令都由用例改写，不落到假后端（它按自己的账户表校验）。
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import type { AccountDto } from "../../ipc/accounts";
import { IpcError } from "../../ipc/errors";
import type { SkinChangeDto, SkinDraftDto, SkinUploadOptionsDto } from "../../ipc/skins";
import { APP_NAME } from "../../lib/app-info";
import { NO_ART, setArtStatus } from "../../mc/art";
import { clearArtCache } from "../../mc/useArt";
import { OverlayRoot } from "../../shell/overlay";
import { pickFile } from "../../shell/platform";
import { ShellProvider } from "../../shell/shell";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../state/launcher";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { accountDto, bootOverrides, callsOf, deferred, resetRecorder, settle } from "../../test/launcher";
import AccountsPage from "./index";
import { skinFileProblem } from "./SkinDialog";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));
// 系统选择文件对话框只在 Tauri 里有：默认照真实实现在测试里拒绝，用例改成返回选中的文件
vi.mock("../../shell/platform", async (orig) => {
  const actual = await orig<typeof import("../../shell/platform")>();
  return { ...actual, pickFile: vi.fn(actual.pickFile) };
});

const NOW = new Date(2026, 9, 31, 12, 0, 0).getTime();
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

const KEY = "0123456789abcdef0123456789abcdef01234567";
const PATH = "C:\\Skins\\hanami.png";
const MODERN: SkinDraftDto = { key: KEY, format: "modern", suggested_model: "slim", hat: true };
const CHANGED: SkinChangeDto = { skin: { kind: "remote", sha1: "89abcdef0123456789abcdef0123456789abcdef", model: "slim", hat: true }, previous: { kind: "default" }, notes: [] };

let view: Rendered | undefined;
let launcher: LauncherApi;
let accounts: AccountDto[];
let currentUuid: string;
let net: { onLine: boolean; clipboard: { writeText: ReturnType<typeof vi.fn> }; userAgent: string };
/** 取图请求的地址，按先后。 */
let fetched: string[];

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
const spot = () => page().querySelector("section") as HTMLElement;
/** 开着的弹窗：退场中的那一层带 data-exiting，不算。 */
const liveDialogs = () => [...document.querySelectorAll<HTMLElement>('[role="dialog"]')].filter((d) => d.closest("[data-exiting]") === null);

function dialogTitled(title: string): HTMLElement {
  const found = liveDialogs().find((d) => d.querySelector("h2")?.textContent === title);
  if (found === undefined) throw new Error(`没有开着的弹窗「${title}」，现有：${liveDialogs().map((d) => d.querySelector("h2")?.textContent).join("、")}`);
  return found;
}
const skinDialog = () => dialogTitled("更换皮肤");
const skinDialogOpen = () => liveDialogs().some((d) => d.querySelector("h2")?.textContent === "更换皮肤");

function buttonIn(root: ParentNode, text: string): HTMLButtonElement {
  const el = [...root.querySelectorAll<HTMLButtonElement>("button")].filter((b) => b.closest("[inert]") === null).find((b) => b.textContent === text);
  if (el === undefined) throw new Error(`找不到按钮 ${text}`);
  return el;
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
  if (tipId === null) throw new Error(`「${el.textContent}」悬停后没有关联提示气泡`);
  return document.getElementById(tipId)?.textContent;
}

async function openFromSpotlight() {
  await click(buttonIn(spot(), "更换皮肤"));
  return skinDialog();
}

/** 选一张图：系统对话框给出 path，后端按 prepare 的结果回草稿或报错。 */
async function choose(path: string, prepare: () => SkinDraftDto) {
  vi.mocked(pickFile).mockResolvedValueOnce(path);
  ipc.overrides.set("prepare_skin_file", () => prepare());
  await click(buttonIn(skinDialog(), "选择图片"));
}

const figureIn = (slot: "current" | "next") => skinDialog().querySelector<HTMLElement>(`[data-slot="${slot}"] [data-sk-art="skin"]`) as HTMLElement;
const radios = () => [...skinDialog().querySelectorAll<HTMLButtonElement>('[role="radio"]')].map((r) => [r.textContent, r.getAttribute("aria-checked"), r.disabled]);
const pickLine = () => skinDialog().querySelector("p[aria-live]")?.textContent;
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
  vi.stubGlobal("createImageBitmap", vi.fn(async () => ({ width: 64, height: 64 })));
  vi.mocked(pickFile).mockReset();
  useAccounts([hanami, kumo], hanami.uuid);
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("skin_info", () => null);
  ipc.overrides.set("skin_upload_options", (): SkinUploadOptionsDto => ({ skin: true, cape: false }));
});

afterEach(() => {
  setArtStatus(NO_ART);
  clearArtCache();
  vi.unstubAllGlobals();
});

describe("更换皮肤弹窗：选图与预览", () => {
  it("打开时问后端能传什么；没选图时右边仍是当前皮肤、体型不可选，上传说明要先选图", async () => {
    await mount();
    const dialog = await openFromSpotlight();
    expect(callsOf(ipc, "skin_upload_options")).toEqual([{ accountUuid: hanami.uuid }]);
    expect(dialog.textContent).toContain("Hanami");
    expect(dialog.textContent).toContain("上传的图片将发送到 Mojang 的服务器，所有玩家都能看到。");
    expect(radios()).toEqual([
      ["宽臂（Steve）", "true", true],
      ["细臂（Alex）", "false", true],
    ]);
    const upload = buttonIn(dialog, "上传");
    expect(upload.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(upload)).toBe("请先选择图片");
    expect(pickLine()).toBe("请选择一张 64x64 或 64x32 的 PNG 图片");
    expect(fetched.filter((url) => url.includes("/draft/"))).toEqual([]);
  });

  it("选图后后端做成草稿：右边的立绘按草稿键经材质协议取图，体型取建议值；上传交的是草稿键与体型", async () => {
    ipc.overrides.set("upload_skin", () => CHANGED);
    await mount();
    await openFromSpotlight();
    await choose(PATH, () => MODERN);
    expect(callsOf(ipc, "prepare_skin_file")).toEqual([{ path: PATH }]);
    expect(fetched).toContain(`http://petalfall-tex.localhost/draft/${KEY}.png`);
    expect([figureIn("current").dataset.art, figureIn("next").dataset.art]).toEqual(["mannequin", "skin"]);
    expect(radios()).toEqual([
      ["宽臂（Steve）", "false", false],
      ["细臂（Alex）", "true", false],
    ]);
    await click(skinDialog().querySelectorAll<HTMLButtonElement>('[role="radio"]')[0]);
    await click(buttonIn(skinDialog(), "上传"));
    expect(callsOf(ipc, "upload_skin")).toEqual([{ accountUuid: hanami.uuid, draftKey: KEY, model: "wide" }]);
  });

  it("64x32 的旧格式：细臂不可选，写明原因", async () => {
    await mount();
    await openFromSpotlight();
    await choose("C:\\Skins\\old.png", () => ({ key: KEY, format: "legacy", suggested_model: "wide", hat: false }));
    expect(radios()).toEqual([
      ["宽臂（Steve）", "true", false],
      ["细臂（Alex）", "false", true],
    ]);
    expect(skinDialog().textContent).toContain("64x32 的旧格式皮肤只支持宽臂");
  });

  it.each([
    [{ reason: "unreadable" }, "无法读取图片，请确认文件存在且未被占用"],
    [{ reason: "too_large" }, "图片超过 1 MB，不是有效的皮肤文件"],
    [{ reason: "unsupported_format" }, "只支持 PNG 图片"],
    [{ reason: "bad_size", width: 128, height: 128 }, "图片尺寸为 128x128，皮肤只支持 64x64 或 64x32"],
    [{ reason: "decode_failed" }, "无法解码图片，文件可能已损坏"],
  ])("图片不能用（%o）：原因写在选择区下方，不弹通知，仍不能上传", async (detail, text) => {
    await mount();
    await openFromSpotlight();
    await choose(PATH, () => MODERN);
    await choose(PATH, () => {
      throw new IpcError("invalid_argument", "后端原文", { field: "path", ...detail });
    });
    expect(pickLine()).toBe(text);
    expect(launcher.state.toasts).toEqual([]);
    expect(figureIn("next").dataset.art).toBe("mannequin");
    expect(buttonIn(skinDialog(), "上传").getAttribute("aria-disabled")).toBe("true");
  });

  it("图片原因只认 path 上的那几种；别的参数错误与别的码交给外层", () => {
    expect(skinFileProblem(new IpcError("invalid_argument", "x", { field: "path", reason: "not_absolute" }))).toBeNull();
    expect(skinFileProblem(new IpcError("invalid_argument", "x", { field: "draftKey", reason: "unknown_draft" }))).toBeNull();
    expect(skinFileProblem(new IpcError("internal", "x", { reason: "encode_failed" }))).toBeNull();
    expect(() => skinFileProblem(new IpcError("invalid_argument", "x", { field: "path", reason: "bad_size" }))).toThrow("bad_size 的 detail 缺少宽高");
  });
});

describe("更换皮肤弹窗：结局", () => {
  it("上传成功：弹窗关掉，弹成功通知，这个账户的皮肤重新读取", async () => {
    const reply = deferred<SkinChangeDto>();
    ipc.overrides.set("upload_skin", () => reply.promise);
    await mount();
    await openFromSpotlight();
    await choose(PATH, () => MODERN);
    const skinReads = callsOf(ipc, "skin_info").length;
    await click(buttonIn(skinDialog(), "上传"));
    expect(buttonIn(skinDialog(), "上传").getAttribute("aria-busy")).toBe("true");
    expect(buttonIn(spot(), "更换皮肤").getAttribute("aria-busy")).toBe("true");
    reply.resolve(CHANGED);
    await flush();
    expect(skinDialogOpen()).toBe(false);
    expect(toasts()).toEqual([["success", "皮肤已更换", "游戏中需重新进入世界或服务器后才能显示新皮肤。"]]);
    expect(callsOf(ipc, "skin_info").slice(skinReads)).toContainEqual({ accountUuid: hanami.uuid });
    expect(buttonIn(spot(), "更换皮肤").hasAttribute("aria-busy")).toBe(false);
  });

  it("恢复默认先二次确认：取消不发请求，确认后发一次，弹成功通知", async () => {
    ipc.overrides.set("reset_skin", () => CHANGED);
    await mount();
    await openFromSpotlight();
    await click(buttonIn(skinDialog(), "恢复默认皮肤"));
    const ask = dialogTitled("恢复默认皮肤？");
    expect(ask.textContent).toContain("此账户的皮肤将恢复为默认皮肤。所有玩家都将看到这一变化。");
    await click(buttonIn(ask, "取消"));
    expect(callsOf(ipc, "reset_skin")).toEqual([]);
    expect(skinDialogOpen()).toBe(true);
    await click(buttonIn(skinDialog(), "恢复默认皮肤"));
    await click(buttonIn(dialogTitled("恢复默认皮肤？"), "恢复默认"));
    expect(callsOf(ipc, "reset_skin")).toEqual([{ accountUuid: hanami.uuid }]);
    expect(skinDialogOpen()).toBe(false);
    expect(toasts()).toEqual([["success", "已恢复默认皮肤", "游戏中需重新进入世界或服务器后才能显示。"]]);
  });

  it("闸内续期判定要重新登录：弹窗关掉、重读账户列表，聚光卡换成「重新登录」，不弹通知", async () => {
    ipc.overrides.set("upload_skin", () => {
      accounts = accounts.map((a) => (a.uuid === hanami.uuid ? { ...a, status: "expired" } : a));
      throw new IpcError("ReloginRequired", "登录凭据已失效，请重新登录");
    });
    await mount();
    await openFromSpotlight();
    await choose(PATH, () => MODERN);
    const reads = callsOf(ipc, "list_accounts").length;
    await click(buttonIn(skinDialog(), "上传"));
    expect(skinDialogOpen()).toBe(false);
    expect(callsOf(ipc, "list_accounts").length).toBeGreaterThan(reads);
    expect(buttonIn(spot(), "重新登录")).toBeDefined();
    expect(() => buttonIn(spot(), "更换皮肤")).toThrow();
    expect(launcher.state.toasts).toEqual([]);
  });

  it.each([
    ["AppNotApproved", "登录应用未获批准"],
    ["MsaClientIdMissing", "此版本未内置微软登录"],
  ])("%s：弹窗关掉，弹带「打开设置」的错误通知", async (code, title) => {
    ipc.overrides.set("upload_skin", () => {
      throw new IpcError(code, "后端原文");
    });
    await mount();
    await openFromSpotlight();
    await choose(PATH, () => MODERN);
    await click(buttonIn(skinDialog(), "上传"));
    expect(skinDialogOpen()).toBe(false);
    expect(launcher.state.toasts.map((t) => [t.tone, t.title, t.action])).toEqual([["error", title, { label: "打开设置", to: { page: "settings", section: "general" } }]]);
  });

  it("其他失败留在弹窗里：底栏上方写动作与原文，可复制错误信息；草稿与体型不动，可以直接再传", async () => {
    let rejected = true;
    ipc.overrides.set("upload_skin", () => {
      if (rejected) throw new IpcError("TextureRejected", "皮肤服务拒绝了这次更换（HTTP 400）：Invalid skin", { status: 400, error: null, error_message: "Invalid skin" });
      return CHANGED;
    });
    await mount();
    await openFromSpotlight();
    await choose(PATH, () => MODERN);
    await click(buttonIn(skinDialog(), "上传"));
    const alert = skinDialog().querySelector<HTMLElement>('[role="alert"]') as HTMLElement;
    expect(alert.textContent).toContain("无法更换皮肤");
    expect(alert.textContent).toContain("皮肤服务拒绝了这次更换（HTTP 400）：Invalid skin");
    expect(launcher.state.toasts).toEqual([]);
    await click(buttonIn(alert, "复制错误信息"));
    expect(net.clipboard.writeText.mock.calls[0][0]).toMatch(/^IpcError\(TextureRejected\): 皮肤服务拒绝了这次更换（HTTP 400）：Invalid skin\n详情：/);
    expect(figureIn("next").dataset.art).toBe("skin");
    rejected = false;
    await click(buttonIn(skinDialog(), "上传"));
    expect(callsOf(ipc, "upload_skin")).toEqual([
      { accountUuid: hanami.uuid, draftKey: KEY, model: "slim" },
      { accountUuid: hanami.uuid, draftKey: KEY, model: "slim" },
    ]);
    expect(skinDialogOpen()).toBe(false);
  });

  it("上传途中关掉弹窗：失败没有原位可写，交给外层弹错误通知", async () => {
    const reply = deferred<SkinChangeDto>();
    ipc.overrides.set("upload_skin", () => reply.promise);
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    await mount();
    await openFromSpotlight();
    await choose(PATH, () => MODERN);
    await click(buttonIn(skinDialog(), "上传"));
    act(() => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    await flush();
    expect(skinDialogOpen()).toBe(false);
    reply.reject(new IpcError("ServiceUnavailable", "皮肤服务暂时不可用"));
    await flush();
    expect(toasts()).toEqual([["error", "无法更换皮肤", "皮肤服务暂时不可用"]]);
    expect(error).toHaveBeenCalledTimes(1);
  });
});

describe("更换皮肤弹窗：外置登录账户", () => {
  it("服务器不允许从本应用上传：写明服务器名，选图、体型与上传置灰；恢复默认照常可用", async () => {
    useAccounts([hanami, kumo], kumo.uuid);
    ipc.overrides.set("skin_upload_options", (): SkinUploadOptionsDto => ({ skin: false, cape: false }));
    await mount();
    const dialog = await openFromSpotlight();
    expect(callsOf(ipc, "skin_upload_options")).toEqual([{ accountUuid: kumo.uuid }]);
    expect(dialog.textContent).toContain(`Example Skin 不允许从${APP_NAME}上传皮肤，请在该服务器的网站上更换`);
    expect(dialog.textContent).toContain("上传的图片将发送到 Example Skin，所有玩家都能看到。");
    const pick = buttonIn(dialog, "选择图片");
    expect(pick.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(pick)).toBe(`Example Skin 不允许从${APP_NAME}上传皮肤`);
    expect(radios().map(([, , disabled]) => disabled)).toEqual([true, true]);
    expect(buttonIn(dialog, "上传").getAttribute("aria-disabled")).toBe("true");
    expect(buttonIn(dialog, "恢复默认皮肤").hasAttribute("aria-disabled")).toBe(false);
  });

  it("读不到服务器设置：写明原因可重试，重试成功后可以上传", async () => {
    let fails = true;
    useAccounts([hanami, kumo], kumo.uuid);
    ipc.overrides.set("skin_upload_options", (): SkinUploadOptionsDto => {
      if (fails) throw new IpcError("Http", "无法连接到 skin.example");
      return { skin: true, cape: true };
    });
    ipc.overrides.set("upload_skin", () => CHANGED);
    await mount();
    await openFromSpotlight();
    expect(skinDialog().textContent).toContain("无法确认服务器是否允许上传皮肤");
    await choose(PATH, () => MODERN);
    expect(buttonIn(skinDialog(), "上传").getAttribute("aria-disabled")).toBe("true");
    fails = false;
    await click(buttonIn(skinDialog(), "重试"));
    await click(buttonIn(skinDialog(), "上传"));
    expect(callsOf(ipc, "upload_skin")).toEqual([{ accountUuid: kumo.uuid, draftKey: KEY, model: "slim" }]);
  });
});
