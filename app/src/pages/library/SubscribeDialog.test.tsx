// @vitest-environment jsdom
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { PACK_LINK_COPY } from "../../copy/pack-follow";
import { THIRD_PARTY_COPY } from "../../copy/third-party";
import { IpcError } from "../../ipc/errors";
import type { InstanceDto } from "../../ipc/instances";
import { PACK_LINK_INVALID, type PackLinkPreviewDto } from "../../ipc/pack-gate";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider, useNav, type NavApi } from "../../shell/shell";
import { LauncherProvider } from "../../state/launcher";
import { resetPackGate, useAutoFollowRequest } from "../../state/pack-gate";
import { resetPackLinkRequests, useModpackVersionRequest, type ModpackVersionRequest } from "../../state/queries/pack-link";
import { resources } from "../../state/resource";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, callsOf, instanceDto, resetRecorder, settle } from "../../test/launcher";
import { SubscribeDialog } from "./SubscribeDialog";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const PACK_HASH = "0123456789abcdef0123456789abcdef";

function makePreview(overrides: Partial<PackLinkPreviewDto> = {}): PackLinkPreviewDto {
  return {
    platform: "modrinth",
    project_id: "1KVo5zza",
    slug: "fabulously-optimized",
    resolved_from_slug: true,
    version_id: null,
    version_label: null,
    pack_hash_prefix: null,
    pack_hash_matches: null,
    title: "Fabulously Optimized",
    author: "robotkoer",
    members: ["robotkoer"],
    organization: null,
    created_at: "2022-01-01T00:00:00Z",
    downloads: 120_000,
    page_url: "https://modrinth.com/modpack/fabulously-optimized",
    input_url: "https://modrinth.com/modpack/fabulously-optimized",
    ...overrides,
  };
}

let view: Rendered | undefined;
let nav: NavApi;
let autoFollowMap: Record<string, boolean> = {};
let versionReqMap: Record<string, ModpackVersionRequest | null> = {};

function Probe({ watchIds }: { watchIds: readonly string[] }) {
  nav = useNav();
  for (const id of watchIds) {
    // 固定测试用数组，顺序不变
    // eslint-disable-next-line react-hooks/rules-of-hooks
    autoFollowMap[id] = useAutoFollowRequest(id);
    // eslint-disable-next-line react-hooks/rules-of-hooks
    versionReqMap[id] = useModpackVersionRequest(id);
  }
  return null;
}

const flush = () =>
  act(async () => {
    await settle();
  });

function setInput(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  if (!setter) throw new Error("jsdom 缺少 input.value 的 setter");
  act(() => {
    setter.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

function click(el: Element) {
  act(() => {
    el.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 }));
  });
}

function dialog(): HTMLElement {
  const el = document.querySelector<HTMLElement>('[role="dialog"]');
  if (el === null) throw new Error("订阅弹窗未打开");
  return el;
}

function buttonByText(label: string): HTMLButtonElement {
  const found = [...dialog().querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === label);
  if (found === undefined) throw new Error(`找不到按钮「${label}」`);
  return found;
}

function urlInput(): HTMLInputElement {
  const input = dialog().querySelector<HTMLInputElement>("input");
  if (input === null) throw new Error("找不到链接输入框");
  return input;
}

async function mountDialog(opts: {
  open?: boolean;
  initialUrl?: string | null;
  instances?: InstanceDto[];
  onClose?: () => void;
  onSignedLink?: (url: string) => void;
  watchIds?: readonly string[];
} = {}) {
  const instances = opts.instances ?? [];
  bootOverrides(ipc, { instances, pins: [] });
  ipc.overrides.set("list_instances", () => instances);
  const onClose = opts.onClose ?? vi.fn();
  const watchIds = opts.watchIds ?? instances.map((i) => i.id);
  view = render(
    <LauncherProvider>
      <ShellProvider>
        <Probe watchIds={watchIds} />
        <SubscribeDialog open={opts.open ?? true} initialUrl={opts.initialUrl ?? null} onClose={onClose} onSignedLink={opts.onSignedLink} />
        <OverlayRoot />
      </ShellProvider>
    </LauncherProvider>,
  );
  await flush();
  return { onClose };
}

beforeEach(() => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  resources.clear();
  resetPackGate();
  resetPackLinkRequests();
  autoFollowMap = {};
  versionReqMap = {};
  stubMatchMedia(false);
  stubResizeObserver();
  stubCanvas();
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.useRealTimers();
  resources.clear();
  resetPackGate();
  resetPackLinkRequests();
});

describe("SubscribeDialog：链接解析与路由跳转", () => {
  it("无同工程实例时，工程链接直接带自动跟随上下文跳转发现页详情并关闭弹窗", async () => {
    const preview = makePreview();
    ipc.overrides.set("resolve_pack_link", () => preview);
    const { onClose } = await mountDialog();

    setInput(urlInput(), "  https://modrinth.com/modpack/fabulously-optimized  ");
    click(buttonByText(PACK_LINK_COPY.submit));
    await flush();

    expect(callsOf(ipc, "resolve_pack_link")).toEqual([{ url: "https://modrinth.com/modpack/fabulously-optimized" }]);
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(nav.route).toEqual({
      page: "discover",
      kind: "modpack",
      open: { platform: "modrinth", projectId: "1KVo5zza" },
      subscribe: {
        url: "https://modrinth.com/modpack/fabulously-optimized",
        versionId: null,
        packHash: null,
        follow: "auto",
      },
    });
  });

  it("版本链接带包哈希片段时，带 prompt 跟随与 packHash 跳转发现页详情", async () => {
    const url = `https://www.curseforge.com/minecraft/modpacks/rlcraft/files/5512345#petalfall-pack=${PACK_HASH}`;
    const preview = makePreview({
      platform: "curseforge",
      project_id: "285109",
      slug: "rlcraft",
      version_id: "5512345",
      version_label: "2.9.3",
      pack_hash_prefix: PACK_HASH,
      pack_hash_matches: null,
      title: "RLCraft",
      page_url: "https://www.curseforge.com/minecraft/modpacks/rlcraft",
      input_url: url,
    });
    ipc.overrides.set("resolve_pack_link", () => preview);
    const { onClose } = await mountDialog({ initialUrl: url });

    expect(urlInput().value).toBe(url);
    click(buttonByText(PACK_LINK_COPY.submit));
    await flush();

    expect(onClose).toHaveBeenCalledTimes(1);
    expect(nav.route).toEqual({
      page: "discover",
      kind: "modpack",
      open: { platform: "curseforge", projectId: "285109" },
      subscribe: {
        url,
        versionId: "5512345",
        packHash: PACK_HASH,
        follow: "prompt",
      },
    });
  });

  it("进阶档签名链接（#petalfall-key=）提供 onSignedLink 时直接分流至签名确认页，不走平台解析", async () => {
    const signedUrl = "https://pack.lotus.example.org/manifest.json#petalfall-key=RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
    const onSignedLink = vi.fn();
    const { onClose } = await mountDialog({ onSignedLink });

    setInput(urlInput(), `  ${signedUrl}  `);
    click(buttonByText(PACK_LINK_COPY.submit));
    await flush();

    expect(callsOf(ipc, "resolve_pack_link")).toEqual([]);
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(onSignedLink).toHaveBeenCalledWith(signedUrl);
  });

  it("未提供 onSignedLink 时，signed_subscription 仍提示需要更高版本，不跳转", async () => {
    ipc.overrides.set("resolve_pack_link", () => {
      throw new IpcError(PACK_LINK_INVALID, "signed", { url: "https://modrinth.com/modpack/a#petalfall-key=abc", reason: "signed_subscription" });
    });
    const { onClose } = await mountDialog();

    setInput(urlInput(), "https://modrinth.com/modpack/a#petalfall-key=abc");
    click(buttonByText(PACK_LINK_COPY.submit));
    await flush();

    expect(dialog().textContent).toContain(PACK_LINK_COPY.error.signed_subscription);
    expect(onClose).not.toHaveBeenCalled();
  });

  it("服务器整合包订阅链接缺了 #petalfall-key= 时走平台解析，按 unknown_host 提示补全链接的办法，不转签名确认页", async () => {
    const truncated = "https://pack.lotus.example.org/manifest.json";
    ipc.overrides.set("resolve_pack_link", () => {
      throw new IpcError(PACK_LINK_INVALID, "unknown host", { url: truncated, reason: "unknown_host" });
    });
    const onSignedLink = vi.fn();
    const { onClose } = await mountDialog({ onSignedLink });

    setInput(urlInput(), truncated);
    click(buttonByText(PACK_LINK_COPY.submit));
    await flush();

    expect(callsOf(ipc, "resolve_pack_link")).toEqual([{ url: truncated }]);
    expect(onSignedLink).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
    const text = dialog().textContent;
    expect(text).toContain(PACK_LINK_COPY.error.unknown_host);
    // 同一句也会给无关网址看，所以平台链接与服务器订阅链接两种都要说到
    expect(text).toContain("Modrinth 与 CurseForge 的整合包链接");
    expect(text).toContain("末尾带有 #petalfall-key=… 的服务器整合包订阅链接");
    expect(text).toContain("请向服主索取完整链接");
  });

  it("拖进来的订阅链接缺了 #petalfall-key= 时，弹窗一打开就给出与粘贴后相同的提示，改动输入后不再标错", async () => {
    await mountDialog({ initialUrl: "http://192.168.1.5:8080/packs/manifest.json" });

    expect(urlInput().value).toBe("http://192.168.1.5:8080/packs/manifest.json");
    expect(dialog().textContent).toContain(PACK_LINK_COPY.error.unknown_host);
    expect(urlInput().getAttribute("aria-invalid")).toBe("true");
    expect(callsOf(ipc, "resolve_pack_link")).toEqual([]);

    setInput(urlInput(), "https://modrinth.com/modpack/fabulously-optimized");
    expect(urlInput().getAttribute("aria-invalid")).not.toBe("true");
  });

  it("拖进来的平台链接只填进输入框，不带提示", async () => {
    await mountDialog({ initialUrl: "https://modrinth.com/modpack/fabulously-optimized" });

    expect(urlInput().value).toBe("https://modrinth.com/modpack/fabulously-optimized");
    expect(dialog().textContent).not.toContain(PACK_LINK_COPY.error.unknown_host);
  });

  it("链接输入框的占位示例列出两个平台与服务器整合包订阅链接的样式", async () => {
    await mountDialog();
    expect(urlInput().placeholder).toBe("https://modrinth.com/…、https://www.curseforge.com/… 或 …#petalfall-key=…");
  });

  it("其他链接无效原因与非链接网络错误分别给出对应提示", async () => {
    ipc.overrides.set("resolve_pack_link", () => {
      throw new IpcError(PACK_LINK_INVALID, "not modpack", { url: "https://modrinth.com/mod/sodium", reason: "not_modpack" });
    });
    await mountDialog();

    setInput(urlInput(), "https://modrinth.com/mod/sodium");
    click(buttonByText(PACK_LINK_COPY.submit));
    await flush();
    expect(dialog().textContent).toContain(PACK_LINK_COPY.error.not_modpack);

    ipc.overrides.set("resolve_pack_link", () => {
      throw new IpcError("mod_platform_failed", "平台暂时不可达");
    });
    setInput(urlInput(), "https://modrinth.com/modpack/fo");
    click(buttonByText(PACK_LINK_COPY.submit));
    await flush();
    expect(dialog().textContent).toContain(PACK_LINK_COPY.resolveFailed);
    expect(dialog().textContent).toContain("平台暂时不可达");
  });
});

describe("SubscribeDialog：已有同工程实例二选一", () => {
  const existingOne = () =>
    instanceDto("优化服", {
      modpack: { platform: "modrinth", project_id: "1KVo5zza", version_id: "v1", name: "FO", version: "1.0.0" },
    });

  it("工程链接选「让现有实例跟随」会发起自动跟随确认请求并跳转该实例页", async () => {
    ipc.overrides.set("resolve_pack_link", () => makePreview({ title: "微软官方整合包" }));
    const { onClose } = await mountDialog({ instances: [existingOne()] });

    setInput(urlInput(), "https://modrinth.com/modpack/fabulously-optimized");
    click(buttonByText(PACK_LINK_COPY.submit));
    await flush();

    expect(dialog().textContent).toContain(PACK_LINK_COPY.existingTitle);
    expect(dialog().textContent).toContain(PACK_LINK_COPY.existingBody("优化服"));
    // 第三方标题里的冒充字样经过过滤并带作者标注
    expect(dialog().textContent).toContain(THIRD_PARTY_COPY.authored);

    click(buttonByText(PACK_LINK_COPY.followExisting));
    await flush();

    expect(onClose).toHaveBeenCalledTimes(1);
    expect(autoFollowMap["优化服"]).toBe(true);
    expect(versionReqMap["优化服"]).toBeNull();
    expect(nav.route).toEqual({ page: "instance", id: "优化服", tab: "overview" });
  });

  it("版本链接选「让现有实例跟随」会记录预选版本并跳转实例页，不发起自动跟随确认", async () => {
    const url = `https://modrinth.com/modpack/1KVo5zza/version/v2#petalfall-pack=${PACK_HASH}`;
    ipc.overrides.set("resolve_pack_link", () =>
      makePreview({
        version_id: "v2",
        version_label: "2.0.0",
        pack_hash_prefix: PACK_HASH,
        pack_hash_matches: true,
        input_url: url,
      }),
    );
    const { onClose } = await mountDialog({ instances: [existingOne()] });

    setInput(urlInput(), url);
    click(buttonByText(PACK_LINK_COPY.submit));
    await flush();

    click(buttonByText(PACK_LINK_COPY.followExisting));
    await flush();

    expect(onClose).toHaveBeenCalledTimes(1);
    expect(autoFollowMap["优化服"]).toBe(false);
    expect(versionReqMap["优化服"]).toEqual({ versionId: "v2", versionLabel: "2.0.0", packHash: PACK_HASH });
    expect(nav.route).toEqual({ page: "instance", id: "优化服", tab: "overview" });
  });

  it("已有同工程实例时选「另建一个」带订阅上下文跳转发现页详情", async () => {
    ipc.overrides.set("resolve_pack_link", () => makePreview());
    const { onClose } = await mountDialog({ instances: [existingOne()] });

    setInput(urlInput(), "https://modrinth.com/modpack/fabulously-optimized");
    click(buttonByText(PACK_LINK_COPY.submit));
    await flush();

    click(buttonByText(PACK_LINK_COPY.createNew));
    await flush();

    expect(onClose).toHaveBeenCalledTimes(1);
    expect(nav.route).toEqual({
      page: "discover",
      kind: "modpack",
      open: { platform: "modrinth", projectId: "1KVo5zza" },
      subscribe: {
        url: "https://modrinth.com/modpack/fabulously-optimized",
        versionId: null,
        packHash: null,
        follow: "auto",
      },
    });
  });

  it("多个同工程实例时列出选择框，跟随选中的实例", async () => {
    const instances = [
      existingOne(),
      instanceDto("优化服二号", {
        modpack: { platform: "modrinth", project_id: "1KVo5zza", version_id: "v1", name: "FO", version: "1.0.0" },
      }),
    ];
    ipc.overrides.set("resolve_pack_link", () => makePreview());
    await mountDialog({ instances });

    setInput(urlInput(), "https://modrinth.com/modpack/fabulously-optimized");
    click(buttonByText(PACK_LINK_COPY.submit));
    await flush();

    expect(dialog().textContent).toContain(PACK_LINK_COPY.existingMultiBody(2));
    const trigger = dialog().querySelector<HTMLButtonElement>(`[aria-label="${PACK_LINK_COPY.existingSelectLabel}"]`);
    if (trigger === null) throw new Error("找不到现有实例下拉框");
    click(trigger);
    await flush();
    const secondOption = [...document.querySelectorAll<HTMLElement>('[role="option"]')].find((el) => el.textContent?.includes("优化服二号"));
    if (secondOption === undefined) throw new Error("找不到「优化服二号」选项");
    click(secondOption);
    await flush();

    click(buttonByText(PACK_LINK_COPY.followExisting));
    await flush();

    expect(autoFollowMap["优化服二号"]).toBe(true);
    expect(autoFollowMap["优化服"]).toBe(false);
    expect(nav.route).toEqual({ page: "instance", id: "优化服二号", tab: "overview" });
  });

  it("已有同工程实例且包哈希不匹配时，展示篡改告警并禁用「让现有实例跟随」", async () => {
    const url = `https://modrinth.com/modpack/1KVo5zza/version/v2#petalfall-pack=${PACK_HASH}`;
    ipc.overrides.set("resolve_pack_link", () =>
      makePreview({
        version_id: "v2",
        version_label: "2.0.0",
        pack_hash_prefix: PACK_HASH,
        pack_hash_matches: false,
        input_url: url,
      }),
    );
    const { onClose } = await mountDialog({ instances: [existingOne()] });

    setInput(urlInput(), url);
    click(buttonByText(PACK_LINK_COPY.submit));
    await flush();

    expect(dialog().textContent).toContain(PACK_LINK_COPY.hashMismatchTitle);
    expect(dialog().textContent).toContain(PACK_LINK_COPY.hashMismatchBody);
    const followBtn = buttonByText(PACK_LINK_COPY.followExisting);
    expect(followBtn.disabled).toBe(true);

    click(followBtn);
    await flush();
    expect(onClose).not.toHaveBeenCalled();
    expect(versionReqMap["优化服"]).toBeNull();
    expect(autoFollowMap["优化服"]).toBe(false);
  });

  it("已有同工程实例且包哈希待核对（如 CurseForge）时，在二选一界面展示核对说明", async () => {
    const cfInst = instanceDto("探险服", {
      modpack: { platform: "curseforge", project_id: "285109", version_id: "5510000", name: "RLCraft", version: "2.9.2" },
    });
    const url = `https://www.curseforge.com/minecraft/modpacks/rlcraft/files/5512345#petalfall-pack=${PACK_HASH}`;
    ipc.overrides.set("resolve_pack_link", () =>
      makePreview({
        platform: "curseforge",
        project_id: "285109",
        slug: "rlcraft",
        version_id: "5512345",
        version_label: "2.9.3",
        pack_hash_prefix: PACK_HASH,
        pack_hash_matches: null,
        title: "RLCraft",
        page_url: "https://www.curseforge.com/minecraft/modpacks/rlcraft",
        input_url: url,
      }),
    );
    await mountDialog({ instances: [cfInst] });

    setInput(urlInput(), url);
    click(buttonByText(PACK_LINK_COPY.submit));
    await flush();

    expect(dialog().textContent).toContain(PACK_LINK_COPY.hashPendingExistingNote);
    expect(buttonByText(PACK_LINK_COPY.followExisting).disabled).toBe(false);
  });
});
