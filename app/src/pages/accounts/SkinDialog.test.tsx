// @vitest-environment jsdom
// @module-tag heavy-page
// 「皮肤与披风」弹窗：从账户页聚光卡打开，选图（或拖入）做成草稿与预览、选体型，上传与恢复默认的各种结局，
// 成功通知上的「换回上一张」，以及限流之后的冷却。
// 系统选择文件对话框按发现页的写法桩掉，窗口拖放经替身窗口端口发；换皮肤的四条命令都由用例改写，
// 不落到假后端（它按自己的账户表校验）。
import { visualElementStore } from "framer-motion";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import type { AccountDto } from "../../ipc/accounts";
import { IpcError } from "../../ipc/errors";
import type { PreviousSkinDto, SkinChangeDto, SkinChangeNote, SkinDraftDto, SkinUploadOptionsDto } from "../../ipc/skins";
import { APP_NAME } from "../../lib/app-info";
import { NO_ART, setArtStatus } from "../../mc/art";
import { clearArtCache } from "../../mc/useArt";
import { OverlayRoot } from "../../shell/overlay";
import { pickFile } from "../../shell/platform";
import { ShellProvider, useShell, type ShellApi } from "../../shell/shell";
import { WindowPortProvider, browserWindowPort, type WindowDropEvent, type WindowPort } from "../../shell/window";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../state/launcher";
import type { Toast } from "../../state/toasts";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { accountDto, bootOverrides, callsOf, deferred, resetRecorder, settle } from "../../test/launcher";
import { SKIN_COPY } from "./copy";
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
let shell: ShellApi;
let accounts: AccountDto[];
let currentUuid: string;
let net: { onLine: boolean; clipboard: { writeText: ReturnType<typeof vi.fn> }; userAgent: string };
/** 取图请求的地址，按先后。 */
let fetched: string[];
let dropHandlers: ((event: WindowDropEvent) => void)[];
let port: WindowPort;

function Probe() {
  launcher = useLauncher();
  shell = useShell();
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
    <WindowPortProvider port={port}>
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
/** 开着的弹窗：退场中的那一层带 data-exiting，不算。 */
const liveDialogs = () => [...document.querySelectorAll<HTMLElement>('[role="dialog"]')].filter((d) => d.closest("[data-exiting]") === null);

function dialogTitled(title: string): HTMLElement {
  const found = liveDialogs().find((d) => d.querySelector("h2")?.textContent === title);
  if (found === undefined) throw new Error(`没有开着的弹窗「${title}」，现有：${liveDialogs().map((d) => d.querySelector("h2")?.textContent).join("、")}`);
  return found;
}
const skinDialog = () => dialogTitled(SKIN_COPY.title);
const skinDialogOpen = () => liveDialogs().some((d) => d.querySelector("h2")?.textContent === SKIN_COPY.title);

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
  await click(buttonIn(spot(), SKIN_COPY.entry));
  return skinDialog();
}

/** 选一张图：系统对话框给出 path，后端按 prepare 的结果回草稿或报错。 */
async function choose(path: string, prepare: () => SkinDraftDto) {
  vi.mocked(pickFile).mockResolvedValueOnce(path);
  ipc.overrides.set("prepare_skin_file", () => prepare());
  await click(buttonIn(skinDialog(), "选择图片"));
}

const stageIn = (slot: "current" | "next") => skinDialog().querySelector<HTMLElement>(`[data-slot="${slot}"]`) as HTMLElement;
/** 这一格里的立绘，退场中的不算；没有时为 null。 */
const findFigure = (slot: "current" | "next") => [...stageIn(slot).querySelectorAll<HTMLElement>('[data-sk-art="skin"]')].find((el) => el.closest("[inert]") === null) ?? null;
function figureIn(slot: "current" | "next"): HTMLElement {
  const figure = findFigure(slot);
  if (figure === null) throw new Error(`${slot} 这一格里没有立绘`);
  return figure;
}
/** 新皮肤这一格是空状态：没有立绘，写着怎么放图片，「选择图片」就在格里。 */
function expectNextEmpty() {
  expect(findFigure("next")).toBeNull();
  expect(stageIn("next").hasAttribute("data-empty")).toBe(true);
  expect(stageIn("next").textContent).toContain("拖入皮肤图片，或选择图片");
  expect(stageIn("next").contains(buttonIn(skinDialog(), "选择图片"))).toBe(true);
}
const radios = () => [...skinDialog().querySelectorAll<HTMLButtonElement>('[role="radio"]')].map((r) => [r.textContent, r.getAttribute("aria-checked"), r.disabled]);
const pickLine = () => skinDialog().querySelector("p[aria-live]")?.textContent;
/** 披风区的标题：它之前的都属于皮肤区。 */
const capeHeading = () => [...skinDialog().querySelectorAll("h3")].find((h) => h.textContent === "披风") as HTMLElement;
/** 几个元素在文档里是否依次排开。 */
const inOrder = (...els: Element[]) => els.every((el, i) => i === 0 || (els[i - 1].compareDocumentPosition(el) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0);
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
  dropHandlers = [];
  port = {
    ...browserWindowPort(),
    onDrop: async (handler) => {
      dropHandlers.push(handler);
      return () => {
        dropHandlers = dropHandlers.filter((h) => h !== handler);
      };
    },
  };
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
  it("打开时问后端能传什么；没选图时右边是空状态、体型不可选，上传说明要先选图", async () => {
    await mount();
    const dialog = await openFromSpotlight();
    expect(callsOf(ipc, "skin_upload_options")).toEqual([{ accountUuid: hanami.uuid }]);
    expect(dialog.textContent).toContain("Hanami");
    expect(dialog.textContent).toContain("上传的图片将发送到 Mojang 的服务器，所有玩家都能看到。");
    expect(radios()).toEqual([
      ["宽臂（Steve）", "true", true],
      ["细臂（Alex）", "false", true],
    ]);
    const upload = buttonIn(dialog, "上传皮肤");
    expect(upload.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(upload)).toBe("请先选择图片");
    expect(figureIn("current").dataset.art).toBe("mannequin");
    expectNextEmpty();
    expect(pickLine()).toBe("支持 64x64 或 64x32 的 PNG 图片");
    expect(fetched.filter((url) => url.includes("/draft/"))).toEqual([]);
  });

  it("上传须知排在体型与上传按钮之间，上传与恢复默认都在披风区之前；关闭是披风区之后唯一的提交区按钮", async () => {
    await mount();
    const dialog = await openFromSpotlight();
    const notice = [...dialog.querySelectorAll("p")].find((p) => p.textContent?.startsWith("上传的图片将发送到 Mojang 的服务器")) as HTMLElement;
    const model = dialog.querySelector('[role="radiogroup"]') as HTMLElement;
    const upload = buttonIn(dialog, "上传皮肤");
    const reset = buttonIn(dialog, "恢复默认皮肤");
    expect(inOrder(model, notice, upload, reset, capeHeading(), buttonIn(dialog, "关闭"))).toBe(true);
    const last = [...dialog.querySelectorAll("button")].filter((b) => inOrder(capeHeading(), b) && b.closest("section") === null);
    expect(last.map((b) => b.textContent)).toEqual(["关闭"]);
  });

  it("选图后后端做成草稿：右边的立绘按草稿键经材质协议取图，体型取建议值；上传交的是草稿键与体型", async () => {
    ipc.overrides.set("upload_skin", () => CHANGED);
    await mount();
    await openFromSpotlight();
    await choose(PATH, () => MODERN);
    expect(callsOf(ipc, "prepare_skin_file")).toEqual([{ path: PATH }]);
    expect(fetched).toContain(`http://petalfall-tex.localhost/draft/${KEY}.png`);
    expect([figureIn("current").dataset.art, figureIn("next").dataset.art]).toEqual(["mannequin", "skin"]);
    expect(stageIn("next").hasAttribute("data-empty")).toBe(false);
    expect(radios()).toEqual([
      ["宽臂（Steve）", "false", false],
      ["细臂（Alex）", "true", false],
    ]);
    await click(skinDialog().querySelectorAll<HTMLButtonElement>('[role="radio"]')[0]);
    await click(buttonIn(skinDialog(), "上传皮肤"));
    expect(callsOf(ipc, "upload_skin")).toEqual([{ accountUuid: hanami.uuid, draftKey: KEY, model: "wide" }]);
  });

  it("「选择图片」换位置时焦点跟过去：选好后到立绘下面那一行，下一张不能用时回到空状态里", async () => {
    await mount();
    await openFromSpotlight();
    buttonIn(skinDialog(), "选择图片").focus();
    await choose(PATH, () => MODERN);
    const inRow = buttonIn(skinDialog(), "选择图片");
    expect(stageIn("next").contains(inRow)).toBe(false);
    expect(document.activeElement).toBe(inRow);
    await choose(PATH, () => {
      throw new IpcError("invalid_argument", "后端原文", { field: "path", reason: "decode_failed" });
    });
    expectNextEmpty();
    expect(document.activeElement).toBe(buttonIn(skinDialog(), "选择图片"));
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
    expectNextEmpty();
    expect(buttonIn(skinDialog(), "上传皮肤").getAttribute("aria-disabled")).toBe("true");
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
    await click(buttonIn(skinDialog(), "上传皮肤"));
    expect(buttonIn(skinDialog(), "上传皮肤").getAttribute("aria-busy")).toBe("true");
    expect(buttonIn(spot(), SKIN_COPY.entry).getAttribute("aria-busy")).toBe("true");
    reply.resolve(CHANGED);
    await flush();
    expect(skinDialogOpen()).toBe(false);
    expect(toasts()).toEqual([["success", "皮肤已更换", "游戏中需重新进入世界或服务器后才能显示新皮肤"]]);
    expect(callsOf(ipc, "skin_info").slice(skinReads)).toContainEqual({ accountUuid: hanami.uuid });
    expect(buttonIn(spot(), SKIN_COPY.entry).hasAttribute("aria-busy")).toBe(false);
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
    expect(toasts()).toEqual([["success", "已恢复默认皮肤", "游戏中需重新进入世界或服务器后才能显示"]]);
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
    await click(buttonIn(skinDialog(), "上传皮肤"));
    expect(skinDialogOpen()).toBe(false);
    expect(callsOf(ipc, "list_accounts").length).toBeGreaterThan(reads);
    expect(buttonIn(spot(), "重新登录")).toBeDefined();
    expect(() => buttonIn(spot(), SKIN_COPY.entry)).toThrow();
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
    await click(buttonIn(skinDialog(), "上传皮肤"));
    expect(skinDialogOpen()).toBe(false);
    expect(launcher.state.toasts.map((t) => [t.tone, t.title, t.action])).toEqual([["error", title, { label: "打开设置", to: { page: "settings", section: "general" } }]]);
  });

  it("其他失败留在弹窗里：上传按钮下方写动作与原文，可复制错误信息；草稿与体型不动，可以直接再传", async () => {
    let rejected = true;
    ipc.overrides.set("upload_skin", () => {
      if (rejected) throw new IpcError("TextureRejected", "皮肤服务拒绝了这次更换（HTTP 400）：Invalid skin", { status: 400, error: null, error_message: "Invalid skin" });
      return CHANGED;
    });
    await mount();
    await openFromSpotlight();
    await choose(PATH, () => MODERN);
    await click(buttonIn(skinDialog(), "上传皮肤"));
    const alert = skinDialog().querySelector<HTMLElement>('[role="alert"]') as HTMLElement;
    expect(alert.textContent).toContain("无法更换皮肤");
    expect(alert.textContent).toContain("皮肤服务拒绝了这次更换（HTTP 400）：Invalid skin");
    expect(inOrder(buttonIn(skinDialog(), "上传皮肤"), alert, capeHeading())).toBe(true);
    expect(launcher.state.toasts).toEqual([]);
    await click(buttonIn(alert, "复制错误信息"));
    expect(net.clipboard.writeText.mock.calls[0][0]).toMatch(/^IpcError\(TextureRejected\): 皮肤服务拒绝了这次更换（HTTP 400）：Invalid skin\n详情：/);
    expect(figureIn("next").dataset.art).toBe("skin");
    rejected = false;
    await click(buttonIn(skinDialog(), "上传皮肤"));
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
    await click(buttonIn(skinDialog(), "上传皮肤"));
    act(() => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    await flush();
    expect(skinDialogOpen()).toBe(false);
    reply.reject(new IpcError("ServiceUnavailable", "登录服务暂时不可用（更换皮肤：HTTP 503）", { step: "更换皮肤", status: 503 }));
    await flush();
    expect(toasts()).toEqual([["error", "无法更换皮肤", "皮肤服务暂时不可用，请稍后重试"]]);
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
    expect(buttonIn(dialog, "上传皮肤").getAttribute("aria-disabled")).toBe("true");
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
    expect(buttonIn(skinDialog(), "上传皮肤").getAttribute("aria-disabled")).toBe("true");
    fails = false;
    await click(buttonIn(skinDialog(), "重试"));
    await click(buttonIn(skinDialog(), "上传皮肤"));
    expect(callsOf(ipc, "upload_skin")).toEqual([{ accountUuid: kumo.uuid, draftKey: KEY, model: "slim" }]);
  });
});

describe("更换皮肤弹窗：拖放", () => {
  const fire = (event: WindowDropEvent) =>
    act(async () => {
      for (const handler of [...dropHandlers]) handler(event);
      await settle();
    });
  const files = (...paths: string[]) => ({ kind: "files" as const, paths });
  const warnings = () => launcher.state.toasts.filter((t) => t.tone === "warning").map((t) => t.title);

  it("开着时独占窗口拖放：拖动经过时新皮肤一格高亮，松开取第一张 PNG 做成草稿", async () => {
    await mount();
    await openFromSpotlight();
    ipc.overrides.set("prepare_skin_file", () => MODERN);
    const content = files("C:\\Skins\\notes.txt", PATH, "C:\\Skins\\other.png");
    await fire({ type: "enter", content });
    expect(stageIn("next").hasAttribute("data-over")).toBe(true);
    await fire({ type: "leave" });
    expect(stageIn("next").hasAttribute("data-over")).toBe(false);
    await fire({ type: "enter", content });
    await fire({ type: "drop", content });
    expect(stageIn("next").hasAttribute("data-over")).toBe(false);
    expect(callsOf(ipc, "prepare_skin_file")).toEqual([{ path: PATH }]);
    expect(fetched).toContain(`http://petalfall-tex.localhost/draft/${KEY}.png`);
    expect(figureIn("next").dataset.art).toBe("skin");
    expect(radios()).toEqual([
      ["宽臂（Steve）", "false", false],
      ["细臂（Alex）", "true", false],
    ]);
    expect(warnings()).toEqual([]);
  });

  it("拖进来的没有 PNG：不去做草稿，上一张草稿也不留，写明只支持 PNG 图片", async () => {
    await mount();
    await openFromSpotlight();
    await choose(PATH, () => MODERN);
    await fire({ type: "drop", content: files("C:\\Skins\\photo.jpg", "C:\\Skins\\skin.webp") });
    expect(callsOf(ipc, "prepare_skin_file")).toEqual([{ path: PATH }]);
    expect(pickLine()).toBe("只支持 PNG 图片");
    expectNextEmpty();
    expect(buttonIn(skinDialog(), "上传皮肤").getAttribute("aria-disabled")).toBe("true");
  });

  it("服务器不允许从本应用上传：拖进来的图片不理，也不高亮", async () => {
    useAccounts([hanami, kumo], kumo.uuid);
    ipc.overrides.set("skin_upload_options", (): SkinUploadOptionsDto => ({ skin: false, cape: false }));
    ipc.overrides.set("prepare_skin_file", () => MODERN);
    await mount();
    await openFromSpotlight();
    await fire({ type: "enter", content: files(PATH) });
    expect(stageIn("next").hasAttribute("data-over")).toBe(false);
    await fire({ type: "drop", content: files(PATH) });
    expect(callsOf(ipc, "prepare_skin_file")).toEqual([]);
    expect(pickLine()).toBe("支持 64x64 或 64x32 的 PNG 图片");
  });

  it("账户页本身不收拖放；弹窗关闭后交还给外壳", async () => {
    ipc.overrides.set("prepare_skin_file", () => MODERN);
    await mount();
    await fire({ type: "drop", content: files(PATH) });
    expect(warnings()).toEqual(["无法导入拖入的文件"]);
    act(() => launcher.actions.dismissToast(launcher.state.toasts[0].id));
    await openFromSpotlight();
    await click(buttonIn(skinDialog(), "关闭"));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(skinDialogOpen()).toBe(false);
    await fire({ type: "drop", content: files(PATH) });
    expect(callsOf(ipc, "prepare_skin_file")).toEqual([]);
    expect(warnings()).toEqual(["无法导入拖入的文件"]);
  });
});

describe("更换皮肤弹窗：换好之后的通知", () => {
  const PREV = "fedcba9876543210fedcba9876543210fedcba98";
  const changedWith = (previous: PreviousSkinDto, notes: SkinChangeNote[] = []): SkinChangeDto => ({ ...CHANGED, previous, notes });

  /** 上传一次，后端依次回 replies 里的结果（通知里的「换回上一张」也走 upload_skin）。 */
  async function uploadWith(...replies: (SkinChangeDto | Error)[]) {
    ipc.overrides.set("upload_skin", () => {
      const next = replies.shift();
      if (next === undefined) throw new Error("upload_skin 调用次数超出用例安排");
      if (next instanceof Error) throw next;
      return next;
    });
    await mount();
    await openFromSpotlight();
    await choose(PATH, () => MODERN);
    await click(buttonIn(skinDialog(), "上传皮肤"));
    expect(skinDialogOpen()).toBe(false);
  }

  function onlyToast(): Toast {
    const items = launcher.state.toasts;
    if (items.length !== 1) throw new Error(`应只有一条通知，现有：${items.map((t) => t.title).join("、")}`);
    return items[0];
  }

  /** 照通知条上点动作：先关掉这一条，再经外层统一错误处理执行。 */
  const runAction = (toast: Toast) =>
    act(async () => {
      shell.runToastAction(toast);
      await settle();
    });

  it("之前是一张皮肤：通知带「换回上一张」，按那张的键与体型再传一次；换回之后的通知又能换回来", async () => {
    await uploadWith(changedWith({ kind: "skin", key: PREV, model: "wide" }), changedWith({ kind: "skin", key: KEY, model: "slim" }));
    const first = onlyToast();
    expect([first.tone, first.title, first.action?.label]).toEqual(["success", "皮肤已更换", "换回上一张"]);
    await runAction(first);
    expect(callsOf(ipc, "upload_skin")).toEqual([
      { accountUuid: hanami.uuid, draftKey: KEY, model: "slim" },
      { accountUuid: hanami.uuid, draftKey: PREV, model: "wide" },
    ]);
    const second = onlyToast();
    expect(second.id).not.toBe(first.id);
    expect([second.tone, second.title, second.action?.label]).toEqual(["success", "皮肤已更换", "换回上一张"]);
  });

  it("之前是默认皮肤：动作是「恢复默认」，不再二次确认，直接恢复默认", async () => {
    ipc.overrides.set("reset_skin", () => changedWith({ kind: "skin", key: KEY, model: "slim" }));
    await uploadWith(changedWith({ kind: "default" }));
    const toast = onlyToast();
    expect(toast.action?.label).toBe("恢复默认");
    await runAction(toast);
    expect(liveDialogs()).toEqual([]);
    expect(callsOf(ipc, "reset_skin")).toEqual([{ accountUuid: hanami.uuid }]);
    const after = onlyToast();
    expect([after.tone, after.title, after.action?.label]).toEqual(["success", "已恢复默认皮肤", "换回上一张"]);
  });

  it("旧皮肤取不到：成功通知不带动作", async () => {
    await uploadWith(changedWith({ kind: "unavailable" }));
    const toast = onlyToast();
    expect([toast.tone, toast.title, toast.action]).toEqual(["success", "皮肤已更换", undefined]);
  });

  it("换回失败：外层按「无法换回上一张皮肤」报错", async () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    await uploadWith(changedWith({ kind: "skin", key: PREV, model: "wide" }), new IpcError("ServiceUnavailable", "登录服务暂时不可用（更换皮肤：HTTP 503）", { step: "更换皮肤", status: 503 }));
    await runAction(onlyToast());
    expect(toasts()).toEqual([["error", "无法换回上一张皮肤", "皮肤服务暂时不可用，请稍后重试"]]);
    expect(error).toHaveBeenCalledTimes(1);
  });

  it("账户在等回音期间被删：改弹说明，不带动作", async () => {
    await uploadWith({ skin: null, previous: { kind: "skin", key: PREV, model: "wide" }, notes: ["account_removed"] });
    const toast = onlyToast();
    expect([toast.tone, toast.title, toast.body, toast.action]).toEqual(["info", "皮肤已更换", "服务器上的更换已生效。账户 Hanami 已在更换期间删除", undefined]);
  });

  it("读回的档案仍是之前的皮肤：成功通知之外另弹一条说明", async () => {
    await uploadWith(changedWith({ kind: "default" }, ["stale"]));
    expect(toasts()).toEqual([
      ["success", "皮肤已更换", "游戏中需重新进入世界或服务器后才能显示新皮肤"],
      ["info", "新皮肤可能稍后才显示", "服务器已接受此次更换，读回的档案仍是之前的皮肤。请稍后刷新账户信息"],
    ]);
  });
});

describe("更换皮肤弹窗：限流冷却", () => {
  it.each([
    [90, 89, 88],
    [null, 119, 118],
  ])("RateLimited（retry_after %s）：上传与恢复默认到期前不可用，原因写剩余秒数并逐秒刷新，弹窗不逐秒量布局；到期恢复", async (retryAfter, first, second) => {
    let limited = true;
    ipc.overrides.set("upload_skin", () => {
      if (limited) throw new IpcError("RateLimited", "更换皮肤的请求过于频繁，服务器暂时拒绝，请稍后重试", { step: "更换皮肤", retry_after: retryAfter });
      return CHANGED;
    });
    await mount();
    await openFromSpotlight();
    await choose(PATH, () => MODERN);
    await click(buttonIn(skinDialog(), "上传皮肤"));
    const dialog = skinDialog();
    expect(dialog.querySelector('[role="alert"]')?.textContent).toContain("更换皮肤的请求过于频繁，服务器暂时拒绝，请稍后重试");
    const layoutKey = () => visualElementStore.get(dialog)?.projection?.options.layoutDependency;
    const key = layoutKey();
    expect(typeof key).toBe("string");
    // 每次悬停看原因要等 1 秒提示气泡才出来，倒计时随之走一秒
    expect(await reasonOf(buttonIn(dialog, "上传皮肤"))).toBe(`请求过于频繁，请在 ${first} 秒后重试`);
    expect(await reasonOf(buttonIn(dialog, "恢复默认皮肤"))).toBe(`请求过于频繁，请在 ${second} 秒后重试`);
    expect(layoutKey()).toBe(key);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(second * 1000 - 1);
    });
    expect(buttonIn(dialog, "上传皮肤").getAttribute("aria-disabled")).toBe("true");
    expect(buttonIn(dialog, "恢复默认皮肤").getAttribute("aria-disabled")).toBe("true");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    expect(buttonIn(dialog, "上传皮肤").hasAttribute("aria-disabled")).toBe(false);
    expect(buttonIn(dialog, "恢复默认皮肤").hasAttribute("aria-disabled")).toBe(false);
    limited = false;
    await click(buttonIn(dialog, "上传皮肤"));
    expect(callsOf(ipc, "upload_skin")).toHaveLength(2);
    expect(skinDialogOpen()).toBe(false);
  });

  it("冷却跟着账户走：关掉弹窗再打开仍要等到期，到期后照常上传", async () => {
    let limited = true;
    ipc.overrides.set("upload_skin", () => {
      if (limited) throw new IpcError("RateLimited", "更换皮肤的请求过于频繁，服务器暂时拒绝，请稍后重试", { step: "更换皮肤", retry_after: 90 });
      return CHANGED;
    });
    await mount();
    await openFromSpotlight();
    await choose(PATH, () => MODERN);
    await click(buttonIn(skinDialog(), "上传皮肤"));
    await click(buttonIn(skinDialog(), "关闭"));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(skinDialogOpen()).toBe(false);

    const reopened = await openFromSpotlight();
    expect(await reasonOf(buttonIn(reopened, "恢复默认皮肤"))).toBe("请求过于频繁，请在 88 秒后重试");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(88_000);
    });
    expect(buttonIn(reopened, "恢复默认皮肤").hasAttribute("aria-disabled")).toBe(false);
    limited = false;
    await choose(PATH, () => MODERN);
    await click(buttonIn(reopened, "上传皮肤"));
    expect(callsOf(ipc, "upload_skin")).toHaveLength(2);
    expect(skinDialogOpen()).toBe(false);
  });
});

describe("更换皮肤弹窗：两格布局", () => {
  // jsdom 环境里的全局 URL 是 jsdom 的，readFileSync 不认，按路径读
  const css = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "SkinDialog.module.css"), "utf8")
    .replace(/\r\n/g, "\n")
    .replace(/\/\*[\s\S]*?\*\//g, "");

  /** 选择器恰好是 selector 的那条规则的声明（属性 -> 值）；没有这条规则时报错。 */
  function declarations(selector: string): Record<string, string> {
    for (const rule of css.matchAll(/([^{}]+)\{([^}]*)\}/g)) {
      if (!rule[1].split(",").map((s) => s.trim()).includes(selector)) continue;
      const out: Record<string, string> = {};
      for (const part of rule[2].split(";")) {
        const colon = part.indexOf(":");
        if (colon >= 0) out[part.slice(0, colon).trim()] = part.slice(colon + 1).trim().replace(/\s+/g, " ");
      }
      return out;
    }
    throw new Error(`样式表里没有 ${selector} 这条规则`);
  }

  it.each([
    ["窄档", 960, ["80px", "160px"]],
    ["默认窗口", 1120, ["96px", "192px"]],
  ])("%s：两格左右并排，新皮肤的立绘按档位取大小", async (_name, width, size) => {
    vi.stubGlobal("innerWidth", width);
    await mount();
    await openFromSpotlight();
    await choose(PATH, () => MODERN);
    const grid = stageIn("current").parentElement as HTMLElement;
    expect(grid.className).toContain("stages");
    expect(stageIn("next").parentElement).toBe(grid);
    expect(declarations(".stages")["grid-template-columns"]).toBe("minmax(0, 2fr) minmax(0, 3fr)");
    // 没有按档位改排法的规则
    expect(css).not.toContain("data-sk-tier");
    expect([figureIn("next").style.width, figureIn("next").style.height]).toEqual(size);
    expect([figureIn("current").style.width, figureIn("current").style.height]).toEqual(["64px", "128px"]);
  });
});
