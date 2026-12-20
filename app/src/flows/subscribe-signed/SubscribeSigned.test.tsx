// @vitest-environment jsdom
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { INSTANCE_NAME_ERROR } from "../../copy/flows";
import { SIGNED_SYNC_NOTICE_COPY } from "../../copy/pack-gate";
import { THIRD_PARTY_COPY } from "../../copy/third-party";
import { IpcError } from "../../ipc/errors";
import { APP_NAME } from "../../lib/app-info";
import { updateConfig } from "../../ipc/config";
import { getSignedStatus, PACK_SIGNED_ERROR, previewSignedSubscription, resubscribeSigned, subscribeSigned, type SignedPreviewDto, type SignedResubscribePreviewDto, type SignedStatusDto } from "../../ipc/pack-signed";
import { mockGameDir } from "../../ipc/mock/handlers/config";
import { mockInstanceIds } from "../../ipc/mock/handlers/instances";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider, useNav, type NavApi } from "../../shell/shell";
import { LauncherProvider, useLauncherSelector } from "../../state/launcher";
import { resources } from "../../state/resource";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, callsOf, configDto, deferred, instanceDto, resetRecorder, settle } from "../../test/launcher";
import { SUBSCRIBE_SIGNED_COPY } from "./copy";
import {
  buildSummaryModel,
  canConfirmSubscribe,
  initialSelection,
  isSignedSubscriptionLink,
  lacksSignerKey,
  restrictedFilesForSelection,
  signersDiffer,
  toggleGroup,
  toggleServer,
  validateSubscribeName,
} from "./model";
import { ResubscribeSigned } from "./ResubscribeSigned";
import { SubscribeSigned } from "./SubscribeSigned";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const KEY_A = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
const KEY_B = "RWQ8m1vT6fK2dP9zL4xR7sN0jB5cH8wY3qA1eF6gM2kU9pV4tC7dX0nS";
const HTTPS_LINK = `https://pack.lotus.example.org/manifest.json#petalfall-key=${KEY_A}`;
const HTTP_LAN_LINK = `http://192.168.1.25:8080/manifest.json#petalfall-key=${KEY_A}`;
const NEW_LINK = `https://new.lotus.example.org/manifest.json#petalfall-key=${KEY_B}`;

function makePreview(overrides: Partial<SignedPreviewDto> = {}): SignedPreviewDto {
  return {
    digest: "a".repeat(64),
    manifest_url: "https://pack.lotus.example.org/manifest.json",
    signer: { key: KEY_A, key_id: "fb62912b2048b9c3", fingerprint: "7a1f 92c4 0e5d 3b81" },
    pack: {
      id: "lotus-survival",
      name: "莲花生存",
      summary: "轻量联机整合包",
      homepage: "https://lotus.example.org",
    },
    release: {
      epoch: 1,
      serial: 8,
      version: "1.4.0",
      published_at: "2026-12-01T12:00:00Z",
      notes: "新增冬季装饰",
      valid_until: null,
      expired: false,
    },
    minecraft: "1.21.1",
    loader: { kind: "fabric", version: "0.16.10" },
    hosts: [{ host: "pack.lotus.example.org", encrypted: true, lan: false, role: "manifest" }],
    platform_files: { count: 32, bytes: 64_000_000 },
    owner_files: {
      count: 3,
      bytes: 4_100_000,
      jars: [
        { path: "mods/lotus-core-1.0.jar", size: 2_000_000, group: null },
        { path: "mods/lotus-cosmetics-0.2.jar", size: 1_500_000, group: "cosmetics" },
      ],
    },
    platform_checked: true,
    restricted_files: 0,
    groups: [
      { id: "cosmetics", name: "外观装饰", summary: "自定义装饰", default: true, files: 2, bytes: 2_400_000, restricted_files: 0 },
      { id: "shaders", name: "推荐光影", summary: "可选光影", default: false, files: 1, bytes: 3_200_000, restricted_files: 0 },
    ],
    servers: [
      { name: "主服", address: "play.lotus.example.org" },
      { name: "建筑服", address: "build.lotus.example.org:25566" },
    ],
    recommended: { memory_mb: 6144, java_major: 21 },
    suggested_name: "莲花生存",
    ...overrides,
  };
}

/** 带受限的 CurseForge 文件的预览：组外与两个可选组（cosmetics 默认勾选、shaders 默认不勾）各有几个。 */
function restrictedPreview(counts: { ungrouped: number; cosmetics: number; shaders: number }): SignedPreviewDto {
  const [cosmetics, shaders] = makePreview().groups;
  return makePreview({
    restricted_files: counts.ungrouped,
    groups: [
      { ...cosmetics, restricted_files: counts.cosmetics },
      { ...shaders, restricted_files: counts.shaders },
    ],
  });
}

let view: Rendered | undefined;
let nav: NavApi;

function Probe() {
  nav = useNav();
  return null;
}

let instanceIds: readonly string[] = [];

/** 记下状态层此刻的实例列表（含排队任务的占位项）。 */
function InstanceIdsProbe() {
  instanceIds = useLauncherSelector((s) => s.instances.map((inst) => inst.id), (a, b) => a.join("\n") === b.join("\n"));
  return null;
}

const flush = () =>
  act(async () => {
    await settle();
  });

function click(el: Element) {
  act(() => {
    el.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 }));
  });
}

function setInput(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  if (!setter) throw new Error("jsdom 缺少 input.value 的 setter");
  act(() => {
    setter.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

/** 开着的弹窗：退场中的那一层带 data-exiting，不算。 */
const liveDialogs = () => [...document.querySelectorAll<HTMLElement>('[role="dialog"]')].filter((d) => d.closest("[data-exiting]") === null);
const titleOf = (d: HTMLElement) => d.querySelector("h2")?.textContent ?? "";

function dialogTitled(title: string): HTMLElement | undefined {
  return liveDialogs().find((d) => titleOf(d) === title);
}

/** 订阅确认页或重新订阅页本身；叠在上面的确认框不算。 */
function dialog(): HTMLElement {
  const el = dialogTitled(SUBSCRIBE_SIGNED_COPY.title) ?? dialogTitled(SUBSCRIBE_SIGNED_COPY.resubscribeTitle);
  if (el === undefined) throw new Error(`弹窗未打开，现有：${liveDialogs().map(titleOf).join("、")}`);
  return el;
}

function restrictedConfirmDialog(): HTMLElement {
  const el = dialogTitled(SUBSCRIBE_SIGNED_COPY.restrictedConfirm.title);
  if (el === undefined) throw new Error(`确认框未打开，现有：${liveDialogs().map(titleOf).join("、")}`);
  return el;
}

function buttonIn(root: HTMLElement, label: string): HTMLButtonElement {
  const found = [...root.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.includes(label));
  if (found === undefined) throw new Error(`找不到按钮「${label}」`);
  return found;
}

function buttonByText(label: string): HTMLButtonElement {
  return buttonIn(dialog(), label);
}

beforeEach(() => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  stubMatchMedia(false);
  stubResizeObserver();
  stubCanvas();
  bootOverrides(ipc, { instances: [instanceDto("现有实例")], pins: [] });
  ipc.overrides.set("list_instances", () => [instanceDto("现有实例")]);
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.useRealTimers();
});

describe("subscribe-signed/model 纯函数", () => {
  it("链接识别：仅命中片段中带 petalfall-key= 的链接，平台包哈希片段不误判", () => {
    expect(isSignedSubscriptionLink(HTTPS_LINK)).toBe(true);
    expect(isSignedSubscriptionLink(HTTP_LAN_LINK)).toBe(true);
    expect(isSignedSubscriptionLink(`https://a.example/m.json#foo=1&petalfall-key=${KEY_A}`)).toBe(true);
    expect(isSignedSubscriptionLink("https://modrinth.com/modpack/fo#petalfall-pack=01234567")).toBe(false);
    expect(isSignedSubscriptionLink("https://pack.example.org/manifest.json")).toBe(false);
    expect(isSignedSubscriptionLink("")).toBe(false);
  });

  it("缺密钥的订阅链接：http 或 https、路径以 .json 结尾且没有 petalfall-key=；普通网页与平台链接不算", () => {
    expect(lacksSignerKey("https://pack.example.org/manifest.json")).toBe(true);
    expect(lacksSignerKey("http://192.168.1.25:8080/packs/Pack.JSON?v=3#petalfall-ke")).toBe(true);
    expect(lacksSignerKey(HTTPS_LINK)).toBe(false);
    expect(lacksSignerKey("https://modrinth.com/modpack/fo#petalfall-pack=01234567")).toBe(false);
    expect(lacksSignerKey("https://example.org/page?file=manifest.json")).toBe(false);
    expect(lacksSignerKey("ftp://example.org/manifest.json")).toBe(false);
    expect(lacksSignerKey("manifest.json")).toBe(false);
  });

  it("默认勾选与切换：可选组按 default 预选，服务器默认全选，更新模式默认自动", () => {
    const preview = makePreview();
    const sel = initialSelection(preview);
    expect(sel).toEqual({
      name: "莲花生存",
      groups: ["cosmetics"],
      pinServers: [0, 1],
      mode: "auto",
    });
    expect(toggleGroup(sel.groups, "shaders")).toEqual(["cosmetics", "shaders"]);
    expect(toggleGroup(sel.groups, "cosmetics")).toEqual([]);
    expect(toggleServer(sel.pinServers, 0)).toEqual([1]);
    expect(toggleServer([1], 0)).toEqual([0, 1]);
  });

  it("摘要派生与名称校验：正确计算主机标记、文件总数、加载器文案与重名拦截", () => {
    const httpPreview = makePreview({
      hosts: [{ host: "192.168.1.25", encrypted: false, lan: true, role: "manifest" }],
      loader: null,
      release: { ...makePreview().release, version: null, serial: 5 },
    });
    const summary = buildSummaryModel(httpPreview);
    expect(summary.hasUnencryptedHost).toBe(true);
    expect(summary.hasLanHost).toBe(true);
    expect(summary.totalFiles).toBe(35);
    expect(summary.totalBytes).toBe(68_100_000);
    expect(summary.loaderLabel).toBe("原版");
    expect(summary.releaseLabel).toBe("#5");
    expect(summary.groupNameById.get("cosmetics")).toBe("外观装饰");

    expect(validateSubscribeName("现有实例", ["现有实例"])).not.toBeNull();
    expect(validateSubscribeName(" 现有实例 ", ["现有实例"])).not.toBeNull();
    expect(validateSubscribeName("新实例", ["现有实例"])).toBeNull();
    expect(canConfirmSubscribe(httpPreview, null, false, "D:/Games/.minecraft")).toBe(true);
    expect(canConfirmSubscribe(httpPreview, null, false, "D:/Games/.minecraft", true)).toBe(false);
    expect(canConfirmSubscribe(httpPreview, "已存在同名实例", false, "D:/Games/.minecraft")).toBe(false);
    expect(canConfirmSubscribe(httpPreview, null, false, null)).toBe(false);

    expect(signersDiffer(httpPreview.signer, { ...httpPreview.signer })).toBe(false);
    expect(signersDiffer(httpPreview.signer, { key: KEY_B, key_id: "1234", fingerprint: "3c8e 19b0 d4a2 6f57" })).toBe(true);
  });

  it("受限的 CurseForge 文件计数：组外的全算，可选组只算勾选的，不认识的组号不计", () => {
    const preview = restrictedPreview({ ungrouped: 2, cosmetics: 1, shaders: 4 });
    expect(restrictedFilesForSelection(preview, [])).toBe(2);
    expect(restrictedFilesForSelection(preview, ["cosmetics"])).toBe(3);
    expect(restrictedFilesForSelection(preview, ["shaders"])).toBe(6);
    expect(restrictedFilesForSelection(preview, ["cosmetics", "shaders"])).toBe(7);
    expect(restrictedFilesForSelection(preview, ["cosmetics", "unknown"])).toBe(3);
    expect(restrictedFilesForSelection(makePreview(), ["cosmetics", "shaders"])).toBe(0);
  });
});

describe("SubscribeSigned 首次订阅确认页", () => {
  async function mountSubscribe(link: string | null = HTTPS_LINK, opts: { onClose?: () => void } = {}) {
    const onClose = opts.onClose ?? vi.fn();
    view = render(
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          <InstanceIdsProbe />
          <SubscribeSigned open link={link} onClose={onClose} />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>,
    );
    await flush();
    return { onClose };
  }

  it("完整展示名称说明、签名者指纹、主机、文件来源、逐个自供 jar、推荐值与固定风险提示，且无不再询问选项", async () => {
    const preview = makePreview({
      pack: { id: "lotus", name: "微软官方莲花服", summary: "联机专用", homepage: "https://lotus.example.org" },
    });
    ipc.overrides.set("preview_signed_subscription", () => preview);
    await mountSubscribe();

    const text = dialog().textContent ?? "";
    expect(text).toContain(SUBSCRIBE_SIGNED_COPY.ownerAuthoredNote);
    expect(text).toContain(THIRD_PARTY_COPY.authored);
    expect(text).toContain("7a1f 92c4 0e5d 3b81");
    expect(text).toContain("pack.lotus.example.org");
    expect(text).toContain("1.21.1");
    expect(text).toContain("Fabric 0.16.10");
    expect(text).toContain("6 GB");
    expect(text).toContain("Java 21");
    expect(text).toContain("mods/lotus-core-1.0.jar");
    expect(text).toContain("mods/lotus-cosmetics-0.2.jar");
    expect(text).toContain(SUBSCRIBE_SIGNED_COPY.trustWarning);
    expect(text).not.toContain("以后不再询问");
    expect(text).not.toContain("不再提示");
  });

  it("这一版的更新说明全文可见：超过一行的长度不截断，换行保留", async () => {
    const longLine = "调整了刷怪笼的掉落与经验，平衡了下界要塞的战利品，修复了多人联机时偶发的区块加载停顿，并补全了任务书的说明文字。";
    const notes = `${longLine}\n\n- 新增冬季装饰`;
    ipc.overrides.set("preview_signed_subscription", () => makePreview({ release: { ...makePreview().release, notes } }));
    await mountSubscribe();

    const shown = dialog().querySelector("[data-update-notes]");
    expect(shown?.textContent).toContain(SIGNED_SYNC_NOTICE_COPY.notesTitle);
    expect(shown?.querySelector("p")?.textContent).toBe(notes);
  });

  it("后端已遮的冒充字样在确认页显示为全角「＊」，名称与说明各自跟上原因标签", async () => {
    const preview = makePreview({
      pack: { id: "lotus", name: "＊＊官方莲花服", summary: "＊＊联机专用", homepage: "https://lotus.example.org" },
      servers: [{ name: "＊＊＊＊＊＊＊＊＊ ＊＊主服", address: "play.lotus.example.org" }],
    });
    ipc.overrides.set("preview_signed_subscription", () => preview);
    await mountSubscribe();

    const text = dialog().textContent ?? "";
    expect(text).toContain("＊＊官方莲花服");
    expect(text).not.toContain("**");
    const labels = [...dialog().querySelectorAll('[data-tone="warn"][data-size="sm"]')].map((tag) => [tag.closest("[data-third-party]")?.textContent, tag.textContent]);
    expect(labels).toEqual([
      ["＊＊官方莲花服作者写的名称", "作者写的名称"],
      ["＊＊联机专用作者写的说明", "作者写的说明"],
      ["＊＊＊＊＊＊＊＊＊ ＊＊主服作者写的名称", "作者写的名称"],
    ]);
  });

  it("HTTP 与局域网场景照实标出「不加密」「局域网」与完整不加密警告；未核对 Modrinth 与过期同时提示", async () => {
    const preview = makePreview({
      manifest_url: "http://192.168.1.25:8080/manifest.json",
      hosts: [{ host: "192.168.1.25", encrypted: false, lan: true, role: "manifest" }],
      platform_checked: false,
      platform_files: { count: 0, bytes: 0 },
      release: { ...makePreview().release, expired: true, valid_until: "2026-01-01T12:00:00Z" },
    });
    ipc.overrides.set("preview_signed_subscription", () => preview);
    await mountSubscribe(HTTP_LAN_LINK);

    const text = dialog().textContent ?? "";
    expect(text).toContain(SUBSCRIBE_SIGNED_COPY.hostUnencryptedTag);
    expect(text).toContain(SUBSCRIBE_SIGNED_COPY.hostLanTag);
    expect(text).toContain(SUBSCRIBE_SIGNED_COPY.unencryptedWarning);
    expect(text).toContain(SUBSCRIBE_SIGNED_COPY.platformUncheckedWarning);
    expect(text).toContain("此整合包清单已于 2026年1月1日 超过有效期");
    expect(text).not.toContain("2026-01-01T");
  });

  it("确认订阅按当前勾选排进下载任务并关窗，不等订阅做完、不跳页；任务完成后实例按盘上留在列表里", async () => {
    const preview = makePreview();
    const list = [instanceDto("现有实例")];
    ipc.overrides.set("list_instances", () => list);
    ipc.overrides.set("preview_signed_subscription", () => preview);
    const running = deferred<{ instance_id: string }>();
    ipc.overrides.set("subscribe_signed", () => running.promise);
    ipc.overrides.set("set_sidebar_pins", (args) => args.pins);
    const { onClose } = await mountSubscribe();
    const routeBefore = nav.route;

    // 取消勾选第二个服务器（下标 1），改选「每次先问」
    const checkboxes = [...dialog().querySelectorAll<HTMLButtonElement>('[role="checkbox"]')];
    expect(checkboxes).toHaveLength(4); // 2 组 + 2 服务器
    expect(checkboxes[0].getAttribute("aria-checked")).toBe("true");
    expect(checkboxes[1].getAttribute("aria-checked")).toBe("false");
    click(checkboxes[1]); // 勾选 shaders
    click(checkboxes[3]); // 取消勾选第二个服务器

    const askRadio = [...dialog().querySelectorAll<HTMLElement>('[role="radio"]')].find((el) =>
      el.textContent?.includes(SUBSCRIBE_SIGNED_COPY.modeAskTitle),
    );
    if (askRadio === undefined) throw new Error("找不到「每次先问」单选块");
    click(askRadio);

    click(buttonByText(SUBSCRIBE_SIGNED_COPY.confirmSubscribe));
    await flush();

    const calls = callsOf(ipc, "subscribe_signed");
    expect(calls).toHaveLength(1);
    expect(calls[0]).toMatchObject({
      taskId: expect.any(String),
      gameDir: expect.any(String),
      link: HTTPS_LINK,
      digest: preview.digest,
      name: "莲花生存",
      groups: ["cosmetics", "shaders"],
      pinServers: [0],
      mode: "ask",
    });
    // 后端还在订阅：弹窗已关，占位实例已在列表里，页面不动
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(nav.route).toEqual(routeBefore);
    expect(instanceIds).toContain("莲花生存");

    list.push(instanceDto("莲花生存", { signed_pack: true }));
    running.resolve({ instance_id: "莲花生存" });
    await flush();
    // 落地照导入的规矩：侧栏有空位就固定，实例按重扫结果留在列表里
    expect(callsOf(ipc, "set_sidebar_pins").at(-1)).toEqual({ pins: ["莲花生存"] });
    expect(instanceIds).toContain("莲花生存");
    expect(nav.route).toEqual(routeBefore);
  });

  it("实例名与现有实例重名时禁用确认按钮；入队后订阅自己的占位实例进了列表，名称框不报重名", async () => {
    const preview = makePreview({ suggested_name: "现有实例" });
    ipc.overrides.set("preview_signed_subscription", () => preview);
    ipc.overrides.set("subscribe_signed", () => deferred<{ instance_id: string }>().promise);
    await mountSubscribe();

    const submit = buttonByText(SUBSCRIBE_SIGNED_COPY.confirmSubscribe);
    expect(submit.getAttribute("aria-disabled")).toBe("true");
    expect(dialog().textContent).toContain(INSTANCE_NAME_ERROR.duplicate);

    const nameInput = dialog().querySelector<HTMLInputElement>("input");
    if (nameInput === null) throw new Error("找不到实例名称输入框");
    setInput(nameInput, "新莲花服");
    expect(buttonByText(SUBSCRIBE_SIGNED_COPY.confirmSubscribe).getAttribute("aria-disabled")).toBeNull();
    // 等原先那条重名提示的退场放完
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(dialog().textContent).not.toContain(INSTANCE_NAME_ERROR.duplicate);

    click(buttonByText(SUBSCRIBE_SIGNED_COPY.confirmSubscribe));
    await flush();

    // onClose 是桩，弹窗还开着：这时列表里已有同名的占位实例，校验不能再按列表报重名
    expect(callsOf(ipc, "subscribe_signed")).toHaveLength(1);
    expect(instanceIds).toContain("新莲花服");
    expect(dialog().textContent).not.toContain(INSTANCE_NAME_ERROR.duplicate);
  });

  it("获取预览失败时显示错误并支持重试", async () => {
    let attempts = 0;
    ipc.overrides.set("preview_signed_subscription", () => {
      attempts += 1;
      if (attempts === 1) throw new IpcError(PACK_SIGNED_ERROR.manifestUnreachable, "连接超时");
      return makePreview();
    });
    await mountSubscribe();

    expect(dialog().textContent).toContain(SUBSCRIBE_SIGNED_COPY.previewFailedTitle);
    expect(dialog().textContent).toContain("连接超时");

    click(buttonByText(SUBSCRIBE_SIGNED_COPY.retryPreview));
    await flush();

    expect(attempts).toBe(2);
    expect(dialog().textContent).toContain("7a1f 92c4 0e5d 3b81");
  });

  it("带固定服务器的订阅任务完成后失效 servers 缓存；过滤版本号/主页/清单地址第三方文字", async () => {
    const preview = makePreview({
      digest: "digest-new",
      manifest_url: "https://aka.ms/login/manifest.json",
      pack: { id: "lotus", name: "莲花生存", summary: null, homepage: "https://login.live.com/home" },
      release: { ...makePreview().release, version: "Microsoft 1.2\u202E" },
    });
    ipc.overrides.set("preview_signed_subscription", () => preview);

    await mountSubscribe();
    // 第三方文字过滤：manifest_url、homepage、release.version 均已过滤
    const initialText = dialog().textContent ?? "";
    expect(initialText).not.toContain("aka.ms");
    expect(initialText).not.toContain("login.live.com");
    expect(initialText).not.toContain("Microsoft");
    expect(initialText).not.toContain("\u202E");

    // 带 pinServers 的订阅任务做完，后端已并进固定服务器：servers 资源缓存随之失效
    let serverFetches = 0;
    const stopServers = resources.subscribe(
      "servers",
      async () => {
        serverFetches += 1;
        return [];
      },
      () => undefined,
    );
    await flush();
    const beforePin = serverFetches;

    ipc.overrides.set("subscribe_signed", () => ({ instance_id: "莲花生存" }));
    click(buttonByText(SUBSCRIBE_SIGNED_COPY.confirmSubscribe));
    await flush();
    stopServers();

    expect(callsOf(ipc, "subscribe_signed").at(-1)).toMatchObject({ digest: "digest-new", pinServers: [0, 1] });
    expect(serverFetches).toBeGreaterThan(beforePin);
  });

  describe("所选内容有受限的 CurseForge 文件", () => {
    const cmdIndex = (cmd: string) => ipc.calls.findIndex((c) => c.cmd === cmd);

    it("设置关着时点确认订阅先弹确认框，标题与正文为原文且数量按组外加勾选组计；取消后不写设置也不订阅", async () => {
      ipc.overrides.set("preview_signed_subscription", () => restrictedPreview({ ungrouped: 2, cosmetics: 1, shaders: 4 }));
      ipc.overrides.set("subscribe_signed", () => ({ instance_id: "莲花生存" }));
      const { onClose } = await mountSubscribe();

      click(buttonByText(SUBSCRIBE_SIGNED_COPY.confirmSubscribe));
      await flush();

      const box = restrictedConfirmDialog();
      expect(titleOf(box)).toBe("此整合包依赖一项下载设置");
      expect(box.textContent).toContain(
        `此整合包有 3 个文件的作者不允许启动器直接下载，下载这些文件依赖「设置 · 下载」中的「自动下载受限的 CurseForge 文件」，此设置目前未开启。开启后，${APP_NAME}将按文件编号生成地址直接下载。是否开启并继续订阅？`,
      );
      expect(buttonIn(box, "开启并订阅")).toBeTruthy();

      click(buttonIn(box, SUBSCRIBE_SIGNED_COPY.cancel));
      await flush();

      expect(dialogTitled(SUBSCRIBE_SIGNED_COPY.restrictedConfirm.title)).toBeUndefined();
      expect(callsOf(ipc, "update_config")).toHaveLength(0);
      expect(callsOf(ipc, "subscribe_signed")).toHaveLength(0);
      expect(onClose).not.toHaveBeenCalled();
      expect(buttonByText(SUBSCRIBE_SIGNED_COPY.confirmSubscribe).getAttribute("aria-disabled")).toBeNull();
    });

    it("同意后先开启设置再订阅，入队后照常关窗", async () => {
      const list = [instanceDto("现有实例")];
      ipc.overrides.set("list_instances", () => list);
      ipc.overrides.set("preview_signed_subscription", () => restrictedPreview({ ungrouped: 2, cosmetics: 0, shaders: 0 }));
      ipc.overrides.set("subscribe_signed", () => {
        list.push(instanceDto("莲花生存", { signed_pack: true }));
        return { instance_id: "莲花生存" };
      });
      const { onClose } = await mountSubscribe();

      click(buttonByText(SUBSCRIBE_SIGNED_COPY.confirmSubscribe));
      await flush();
      expect(restrictedConfirmDialog().textContent).toContain("此整合包有 2 个文件");
      click(buttonIn(restrictedConfirmDialog(), SUBSCRIBE_SIGNED_COPY.restrictedConfirm.confirm));
      await flush();

      expect(callsOf(ipc, "update_config")).toEqual([{ downloadRestrictedCurseforgeFiles: true }]);
      expect(callsOf(ipc, "subscribe_signed")).toHaveLength(1);
      expect(cmdIndex("update_config")).toBeGreaterThanOrEqual(0);
      expect(cmdIndex("update_config")).toBeLessThan(cmdIndex("subscribe_signed"));
      expect(onClose).toHaveBeenCalledTimes(1);
    });

    it("设置已开启时不弹确认框，直接订阅且不写设置", async () => {
      bootOverrides(ipc, {
        instances: [instanceDto("现有实例")],
        pins: [],
        config: configDto({ download_restricted_curseforge_files: true }),
      });
      ipc.overrides.set("preview_signed_subscription", () => restrictedPreview({ ungrouped: 2, cosmetics: 1, shaders: 0 }));
      ipc.overrides.set("subscribe_signed", () => ({ instance_id: "莲花生存" }));
      await mountSubscribe();

      click(buttonByText(SUBSCRIBE_SIGNED_COPY.confirmSubscribe));
      await flush();

      expect(dialogTitled(SUBSCRIBE_SIGNED_COPY.restrictedConfirm.title)).toBeUndefined();
      expect(callsOf(ipc, "update_config")).toHaveLength(0);
      expect(callsOf(ipc, "subscribe_signed")).toHaveLength(1);
    });

    it("受限的 CurseForge 文件只在可选组里时，勾选该组才弹确认框，不勾选则直接订阅", async () => {
      ipc.overrides.set("preview_signed_subscription", () => restrictedPreview({ ungrouped: 0, cosmetics: 0, shaders: 2 }));
      ipc.overrides.set("subscribe_signed", () => ({ instance_id: "莲花生存" }));
      await mountSubscribe();

      const shadersBox = () => [...dialog().querySelectorAll<HTMLButtonElement>('[role="checkbox"]')][1];
      click(shadersBox());
      expect(shadersBox().getAttribute("aria-checked")).toBe("true");
      click(buttonByText(SUBSCRIBE_SIGNED_COPY.confirmSubscribe));
      await flush();
      expect(restrictedConfirmDialog().textContent).toContain("此整合包有 2 个文件");
      click(buttonIn(restrictedConfirmDialog(), SUBSCRIBE_SIGNED_COPY.cancel));
      await flush();
      expect(callsOf(ipc, "subscribe_signed")).toHaveLength(0);

      click(shadersBox());
      expect(shadersBox().getAttribute("aria-checked")).toBe("false");
      click(buttonByText(SUBSCRIBE_SIGNED_COPY.confirmSubscribe));
      await flush();

      expect(dialogTitled(SUBSCRIBE_SIGNED_COPY.restrictedConfirm.title)).toBeUndefined();
      expect(callsOf(ipc, "update_config")).toHaveLength(0);
      expect(callsOf(ipc, "subscribe_signed")).toHaveLength(1);
      expect(callsOf(ipc, "subscribe_signed")[0]).toMatchObject({ groups: ["cosmetics"] });
    });

    it("开启设置失败时错误显示在提交错误区，不订阅", async () => {
      ipc.overrides.set("preview_signed_subscription", () => restrictedPreview({ ungrouped: 1, cosmetics: 0, shaders: 0 }));
      ipc.overrides.set("update_config", () => {
        throw new IpcError("config_write_failed", "无法写入配置文件");
      });
      ipc.overrides.set("subscribe_signed", () => ({ instance_id: "莲花生存" }));
      const { onClose } = await mountSubscribe();

      click(buttonByText(SUBSCRIBE_SIGNED_COPY.confirmSubscribe));
      await flush();
      click(buttonIn(restrictedConfirmDialog(), SUBSCRIBE_SIGNED_COPY.restrictedConfirm.confirm));
      await flush();

      expect(callsOf(ipc, "update_config")).toEqual([{ downloadRestrictedCurseforgeFiles: true }]);
      expect(callsOf(ipc, "subscribe_signed")).toHaveLength(0);
      const errorTitle = [...dialog().querySelectorAll("span")].find((s) => s.textContent === SUBSCRIBE_SIGNED_COPY.subscribeFailedTitle);
      if (errorTitle === undefined) throw new Error("提交错误区未出现");
      expect(errorTitle.parentElement?.textContent).toContain("无法写入配置文件");
      expect(onClose).not.toHaveBeenCalled();
      expect(buttonByText(SUBSCRIBE_SIGNED_COPY.confirmSubscribe).getAttribute("aria-disabled")).toBeNull();
    });
  });
});

describe("ResubscribeSigned 使用新链接重新订阅", () => {
  async function mountResubscribe(opts: { onClose?: () => void; onCompleted?: (status: SignedStatusDto) => void } = {}) {
    const onClose = opts.onClose ?? vi.fn();
    const onCompleted = opts.onCompleted ?? vi.fn();
    view = render(
      <LauncherProvider>
        <ShellProvider>
          <ResubscribeSigned instanceId="现有实例" open onClose={onClose} onCompleted={onCompleted} />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>,
    );
    await flush();
    return { onClose, onCompleted };
  }

  it("粘贴非签名链接时拦下；获取新清单后并排对比旧与新签名者，确认后回调 onCompleted 并关闭", async () => {
    const resubPreview: SignedResubscribePreviewDto = {
      old_signer: { key: KEY_A, key_id: "old01", fingerprint: "7a1f 92c4 0e5d 3b81" },
      old_manifest_url: "https://old.lotus.example.org/manifest.json",
      next: makePreview({
        manifest_url: "https://new.lotus.example.org/manifest.json",
        signer: { key: KEY_B, key_id: "new02", fingerprint: "3c8e 19b0 d4a2 6f57" },
      }),
    };
    const nextStatus: SignedStatusDto = {
      manifest_url: resubPreview.next.manifest_url,
      signer: resubPreview.next.signer,
      epoch: 2,
      mode: "auto",
      paused: false,
      applied_serial: 8,
      seen_serial: 8,
      seen_version: "1.4.0",
      groups: resubPreview.next.groups,
      selected_groups: ["cosmetics"],
      state: "ok",
      checked_at: 1_700_000_000_000,
      update_notes: null,
    };
    ipc.overrides.set("preview_signed_resubscribe", () => resubPreview);
    ipc.overrides.set("resubscribe_signed", () => nextStatus);
    const { onClose, onCompleted } = await mountResubscribe();

    const input = dialog().querySelector<HTMLInputElement>("input");
    if (input === null) throw new Error("找不到新链接输入框");
    setInput(input, "https://example.org/manifest.json");
    click(buttonByText(SUBSCRIBE_SIGNED_COPY.resubscribeNext));
    await flush();
    expect(dialog().textContent).toContain(SUBSCRIBE_SIGNED_COPY.resubscribeNotSignedError);
    expect(callsOf(ipc, "preview_signed_resubscribe")).toHaveLength(0);

    setInput(input, NEW_LINK);
    click(buttonByText(SUBSCRIBE_SIGNED_COPY.resubscribeNext));
    await flush();

    expect(callsOf(ipc, "preview_signed_resubscribe")).toEqual([{ id: "现有实例", link: NEW_LINK }]);
    const oldCard = dialog().querySelector<HTMLElement>('[data-testid="old-signer-card"]');
    const newCard = dialog().querySelector<HTMLElement>('[data-testid="new-signer-card"]');
    expect(oldCard?.textContent).toContain("7a1f 92c4 0e5d 3b81");
    expect(oldCard?.textContent).toContain("https://old.lotus.example.org/manifest.json");
    expect(newCard?.textContent).toContain("3c8e 19b0 d4a2 6f57");
    expect(newCard?.textContent).toContain(SUBSCRIBE_SIGNED_COPY.signerChangedTag);
    expect(dialog().textContent).toContain(SUBSCRIBE_SIGNED_COPY.trustWarning);
    expect(dialog().textContent).toContain(SUBSCRIBE_SIGNED_COPY.resubscribeKeepNote);

    click(buttonByText(SUBSCRIBE_SIGNED_COPY.confirmResubscribe));
    await flush();

    expect(callsOf(ipc, "resubscribe_signed")).toEqual([{ id: "现有实例", link: NEW_LINK, digest: resubPreview.next.digest }]);
    expect(onCompleted).toHaveBeenCalledWith(nextStatus);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("重新订阅遇预览过期后重拉期间清空旧预览并阻止旧 digest 重提，且过滤新旧清单地址", async () => {
    const oldPreview: SignedResubscribePreviewDto = {
      old_signer: { key: KEY_A, key_id: "old01", fingerprint: "7a1f 92c4 0e5d 3b81" },
      old_manifest_url: "https://aka.ms/login/old.json",
      next: makePreview({
        digest: "resub-old",
        manifest_url: "https://login.live.com/new.json",
        signer: { key: KEY_B, key_id: "new02", fingerprint: "3c8e 19b0 d4a2 6f57" },
      }),
    };
    const reloadDeferred = deferred<SignedResubscribePreviewDto>();
    let calls = 0;
    ipc.overrides.set("preview_signed_resubscribe", () => {
      calls += 1;
      return calls === 1 ? oldPreview : reloadDeferred.promise;
    });
    ipc.overrides.set("resubscribe_signed", () => {
      throw new IpcError(PACK_SIGNED_ERROR.previewStale, "已过期");
    });

    await mountResubscribe();
    const input = dialog().querySelector<HTMLInputElement>("input")!;
    setInput(input, NEW_LINK);
    click(buttonByText(SUBSCRIBE_SIGNED_COPY.resubscribeNext));
    await flush();

    // 过滤新旧 manifest_url 中的可疑地址
    expect(dialog().textContent).not.toContain("aka.ms");
    expect(dialog().textContent).not.toContain("login.live.com");

    click(buttonByText(SUBSCRIBE_SIGNED_COPY.confirmResubscribe));
    await flush();
    click(buttonByText(SUBSCRIBE_SIGNED_COPY.reloadPreview));
    await flush();

    // 重拉期间已清空旧 preview，确认重新订阅按钮不存在，无法再次提交旧 digest
    expect([...dialog().querySelectorAll("button")].find((b) => b.textContent?.includes(SUBSCRIBE_SIGNED_COPY.confirmResubscribe))).toBeUndefined();
    reloadDeferred.resolve({ ...oldPreview, next: makePreview({ digest: "resub-new" }) });
    await flush();
  });

  it("假后端联动：subscribe_signed 与 resubscribe_signed 同步写入 get_signed_status", async () => {
    // 清除单测 overrides，直接走真实假后端
    ipc.overrides.clear();
    const preview = await (await import("../../ipc/pack-signed")).previewSignedSubscription(HTTPS_LINK);
    const created = await subscribeSigned({
      taskId: "mock-sub-1",
      gameDir: mockGameDir(),
      link: HTTPS_LINK,
      digest: preview.digest,
      name: "联调签名实例",
      groups: ["cosmetics"],
      pinServers: [],
      mode: "ask",
    });
    const statusAfterSub = await getSignedStatus(created.instance_id);
    expect(statusAfterSub).not.toBeNull();
    expect(statusAfterSub?.mode).toBe("ask");
    expect(statusAfterSub?.selected_groups).toEqual(["cosmetics"]);
    expect(statusAfterSub?.signer.fingerprint).toBe(preview.signer.fingerprint);

    const resubPrev = await (await import("../../ipc/pack-signed")).previewSignedResubscribe(created.instance_id, NEW_LINK);
    const updated = await resubscribeSigned(created.instance_id, NEW_LINK, resubPrev.next.digest);
    const statusAfterResub = await getSignedStatus(created.instance_id);
    expect(statusAfterResub?.signer.fingerprint).toBe(updated.signer.fingerprint);
    expect(statusAfterResub?.manifest_url).toBe(updated.manifest_url);
  });
});

describe("假后端：带受限的 CurseForge 文件的订阅", () => {
  const RESTRICTED_LINK = `https://restricted.lotus.example.org/manifest.json#petalfall-key=${KEY_A}`;

  it("链接含 restricted 时预览带计数；设置关着而所选内容有这类文件时报 signed_restricted_files_disabled 且不建实例，开启后可订阅", async () => {
    ipc.overrides.clear();
    const plain = await previewSignedSubscription(HTTPS_LINK);
    expect(plain.restricted_files).toBe(0);
    expect(plain.groups.map((g) => g.restricted_files)).toEqual([0, 0]);

    const preview = await previewSignedSubscription(RESTRICTED_LINK);
    expect(preview.restricted_files).toBe(2);
    expect(preview.groups.map((g) => [g.id, g.restricted_files])).toEqual([
      ["cosmetics", 0],
      ["shaders", 1],
    ]);

    const args = (name: string, groups: string[]) => ({
      taskId: `mock-restricted-${name}`,
      gameDir: mockGameDir(),
      link: RESTRICTED_LINK,
      digest: preview.digest,
      name,
      groups,
      pinServers: [],
      mode: "auto" as const,
    });
    await expect(subscribeSigned(args("受限订阅一", ["cosmetics"]))).rejects.toMatchObject({
      code: PACK_SIGNED_ERROR.restrictedFilesDisabled,
      detail: { count: 2 },
    });
    await expect(subscribeSigned(args("受限订阅一", ["cosmetics", "shaders"]))).rejects.toMatchObject({
      code: PACK_SIGNED_ERROR.restrictedFilesDisabled,
      detail: { count: 3 },
    });
    expect(mockInstanceIds()).not.toContain("受限订阅一");

    await updateConfig({ downloadRestrictedCurseforgeFiles: true });
    try {
      const created = await subscribeSigned(args("受限订阅二", ["cosmetics", "shaders"]));
      expect(created.instance_id).toBe("受限订阅二");
      expect(mockInstanceIds()).toContain("受限订阅二");
    } finally {
      await updateConfig({ downloadRestrictedCurseforgeFiles: false });
    }
  });
});
