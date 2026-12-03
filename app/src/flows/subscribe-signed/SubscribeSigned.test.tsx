// @vitest-environment jsdom
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { THIRD_PARTY_COPY } from "../../copy/third-party";
import { IpcError } from "../../ipc/errors";
import { getSignedStatus, PACK_SIGNED_ERROR, resubscribeSigned, subscribeSigned, type SignedPreviewDto, type SignedResubscribePreviewDto, type SignedStatusDto } from "../../ipc/pack-signed";
import { mockGameDir } from "../../ipc/mock/handlers/config";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider, useNav, type NavApi } from "../../shell/shell";
import { LauncherProvider } from "../../state/launcher";
import { resources } from "../../state/resource";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, callsOf, deferred, instanceDto, resetRecorder, settle } from "../../test/launcher";
import { SUBSCRIBE_SIGNED_COPY } from "./copy";
import {
  buildSummaryModel,
  canConfirmSubscribe,
  initialSelection,
  isSignedSubscriptionLink,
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
    groups: [
      { id: "cosmetics", name: "外观装饰", summary: "自定义装饰", default: true, files: 2, bytes: 2_400_000 },
      { id: "shaders", name: "推荐光影", summary: "可选光影", default: false, files: 1, bytes: 3_200_000 },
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

let view: Rendered | undefined;
let nav: NavApi;

function Probe() {
  nav = useNav();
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

function dialog(): HTMLElement {
  const el = document.querySelector<HTMLElement>('[role="dialog"]');
  if (el === null) throw new Error("弹窗未打开");
  return el;
}

function buttonByText(label: string): HTMLButtonElement {
  const found = [...dialog().querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.includes(label));
  if (found === undefined) throw new Error(`找不到按钮「${label}」`);
  return found;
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
});

describe("SubscribeSigned 首次订阅确认页", () => {
  async function mountSubscribe(link: string | null = HTTPS_LINK, opts: { onClose?: () => void; onSubscribed?: (id: string) => void } = {}) {
    const onClose = opts.onClose ?? vi.fn();
    view = render(
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          <SubscribeSigned open link={link} onClose={onClose} onSubscribed={opts.onSubscribed} />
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

  it("HTTP 与局域网场景照实标出「不加密」「局域网」与完整不加密警告；未核对 Modrinth 与过期同时提示", async () => {
    const preview = makePreview({
      manifest_url: "http://192.168.1.25:8080/manifest.json",
      hosts: [{ host: "192.168.1.25", encrypted: false, lan: true, role: "manifest" }],
      platform_checked: false,
      platform_files: { count: 0, bytes: 0 },
      release: { ...makePreview().release, expired: true, valid_until: "2026-01-01T00:00:00Z" },
    });
    ipc.overrides.set("preview_signed_subscription", () => preview);
    await mountSubscribe(HTTP_LAN_LINK);

    const text = dialog().textContent ?? "";
    expect(text).toContain(SUBSCRIBE_SIGNED_COPY.hostUnencryptedTag);
    expect(text).toContain(SUBSCRIBE_SIGNED_COPY.hostLanTag);
    expect(text).toContain(SUBSCRIBE_SIGNED_COPY.unencryptedWarning);
    expect(text).toContain(SUBSCRIBE_SIGNED_COPY.platformUncheckedWarning);
    expect(text).toContain("2026-01-01T00:00:00Z");
  });

  it("确认订阅按当前勾选提交 subscribe_signed，完成后刷新实例并跳转至新实例", async () => {
    const preview = makePreview();
    const list = [instanceDto("现有实例")];
    ipc.overrides.set("list_instances", () => list);
    ipc.overrides.set("preview_signed_subscription", () => preview);
    ipc.overrides.set("subscribe_signed", () => {
      list.push(instanceDto("莲花生存", { signed_pack: true }));
      return { instance_id: "莲花生存" };
    });
    const { onClose } = await mountSubscribe();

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
      link: HTTPS_LINK,
      digest: preview.digest,
      name: "莲花生存",
      groups: ["cosmetics", "shaders"],
      pinServers: [0],
      mode: "ask",
    });
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(nav.route).toEqual({ page: "instance", id: "莲花生存", tab: "overview" });
  });

  it("实例名与现有实例重名时禁用确认按钮；提交遇到预览过期时给出重新获取预览按钮", async () => {
    const preview = makePreview({ suggested_name: "现有实例" });
    ipc.overrides.set("preview_signed_subscription", () => preview);
    await mountSubscribe();

    const submit = buttonByText(SUBSCRIBE_SIGNED_COPY.confirmSubscribe);
    expect(submit.getAttribute("aria-disabled")).toBe("true");

    const nameInput = dialog().querySelector<HTMLInputElement>("input");
    if (nameInput === null) throw new Error("找不到实例名称输入框");
    setInput(nameInput, "新莲花服");
    expect(buttonByText(SUBSCRIBE_SIGNED_COPY.confirmSubscribe).getAttribute("aria-disabled")).toBeNull();

    ipc.overrides.set("subscribe_signed", () => {
      throw new IpcError(PACK_SIGNED_ERROR.previewStale, "清单已变化");
    });
    click(buttonByText(SUBSCRIBE_SIGNED_COPY.confirmSubscribe));
    await flush();

    expect(dialog().textContent).toContain(SUBSCRIBE_SIGNED_COPY.staleHint);
    expect(buttonByText(SUBSCRIBE_SIGNED_COPY.reloadPreview)).toBeTruthy();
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

  it("预览过期后重拉预览期间清空旧预览并隐藏确认按钮，防止重复提交过期 digest；带固定服务器订阅后失效 servers 缓存；过滤版本号/主页/清单地址第三方文字", async () => {
    const firstPreview = makePreview({
      digest: "digest-old",
      manifest_url: "https://aka.ms/login/manifest.json",
      pack: { id: "lotus", name: "莲花生存", summary: null, homepage: "https://login.live.com/home" },
      release: { ...makePreview().release, version: "Microsoft 1.2\u202E" },
    });
    const reloadDeferred = deferred<SignedPreviewDto>();
    let previewCalls = 0;
    ipc.overrides.set("preview_signed_subscription", () => {
      previewCalls += 1;
      return previewCalls === 1 ? firstPreview : reloadDeferred.promise;
    });
    ipc.overrides.set("subscribe_signed", () => {
      throw new IpcError(PACK_SIGNED_ERROR.previewStale, "清单已变化");
    });

    await mountSubscribe();
    // 第三方文字过滤：manifest_url、homepage、release.version 均已过滤
    const initialText = dialog().textContent ?? "";
    expect(initialText).not.toContain("aka.ms");
    expect(initialText).not.toContain("login.live.com");
    expect(initialText).not.toContain("Microsoft");
    expect(initialText).not.toContain("\u202E");

    // 触发 stale 并点击重新获取预览：加载中清空旧预览，主确认按钮不再可点
    click(buttonByText(SUBSCRIBE_SIGNED_COPY.confirmSubscribe));
    await flush();
    click(buttonByText(SUBSCRIBE_SIGNED_COPY.reloadPreview));
    await flush();
    expect([...dialog().querySelectorAll("button")].find((b) => b.textContent?.includes(SUBSCRIBE_SIGNED_COPY.confirmSubscribe))).toBeUndefined();

    // 新预览到达后提交带 pinServers 的订阅，同步失效 servers 资源缓存
    const freshPreview = makePreview({ digest: "digest-new" });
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
    reloadDeferred.resolve(freshPreview);
    await flush();
    click(buttonByText(SUBSCRIBE_SIGNED_COPY.confirmSubscribe));
    await flush();
    stopServers();

    expect(callsOf(ipc, "subscribe_signed").at(-1)).toMatchObject({ digest: "digest-new" });
    expect(serverFetches).toBeGreaterThan(beforePin);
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
