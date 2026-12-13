// @vitest-environment jsdom
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AUTO_FOLLOW_COPY, PACK_LINK_COPY } from "../../../copy/pack-follow";
import { THIRD_PARTY_COPY } from "../../../copy/third-party";
import { formatCount, formatDate } from "../../../domain/format";
import { IpcError } from "../../../ipc/errors";
import type { PackLinkPreviewDto } from "../../../ipc/pack-gate";
import { resources } from "../../../state/resource";
import type { DiscoverSubscribe } from "../../../state/route";
import { OverlayProvider, OverlayRoot } from "../../../shell/overlay";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../../test/dom";
import type { IpcRecorder } from "../../../test/fake-bridge";
import { callsOf, resetRecorder, settle } from "../../../test/launcher";
import { SubscribeFacts } from "./SubscribeFacts";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../../ipc/bridge", async (orig) => (await import("../../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const BASE_SUBSCRIBE: DiscoverSubscribe = {
  url: "https://modrinth.com/modpack/fabulously-optimized",
  versionId: null,
  packHash: null,
  follow: "auto",
};

function makePreview(overrides: Partial<PackLinkPreviewDto> = {}): PackLinkPreviewDto {
  return {
    platform: "modrinth",
    project_id: "1KVo5zza",
    slug: "fabulously-optimized",
    resolved_from_slug: false,
    version_id: null,
    version_label: null,
    pack_hash_prefix: null,
    pack_hash_matches: null,
    title: "Fabulously Optimized",
    author: "robotkoer",
    members: ["robotkoer", "coauthor"],
    organization: "Fabulously Org",
    created_at: "2024-06-15T00:00:00Z",
    downloads: 256_000,
    page_url: "https://modrinth.com/modpack/fabulously-optimized",
    input_url: "https://modrinth.com/modpack/fabulously-optimized",
    ...overrides,
  };
}

let view: Rendered | undefined;

const flush = () =>
  act(async () => {
    await settle();
  });

async function mountFacts(subscribe: DiscoverSubscribe | null) {
  view = render(
    <OverlayProvider>
      <SubscribeFacts subscribe={subscribe} />
      <OverlayRoot />
    </OverlayProvider>,
  );
  await flush();
}

beforeEach(() => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  resources.clear();
  stubMatchMedia(false);
  stubResizeObserver();
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.useRealTimers();
  resources.clear();
});

describe("SubscribeFacts：订阅核对面板", () => {
  it("非订阅上下文（null）时不渲染也不发请求", async () => {
    await mountFacts(null);
    expect(document.body.textContent).toBe("");
    expect(callsOf(ipc, "resolve_pack_link")).toEqual([]);
  });

  it("展示工程 ID、创建日期、下载量、作者、团队成员、所属组织与完整网址", async () => {
    const preview = makePreview();
    ipc.overrides.set("resolve_pack_link", () => preview);
    await mountFacts(BASE_SUBSCRIBE);

    const text = document.body.textContent ?? "";
    expect(text).toContain(PACK_LINK_COPY.factsTitle);
    expect(text).toContain("1KVo5zza");
    expect(text).toContain(formatDate(Date.parse("2024-06-15T00:00:00Z")));
    expect(text).toContain(formatCount(256_000));
    expect(text).toContain("robotkoer");
    expect(text).toContain("coauthor");
    expect(text).toContain("Fabulously Org");
    expect(text).toContain("https://modrinth.com/modpack/fabulously-optimized");
    // 工程链接的跟随方式交给安装面板的复选框说，这里不写
    expect(text).not.toContain(PACK_LINK_COPY.followAutoNote);
    expect(text).not.toContain(PACK_LINK_COPY.followPromptNote);
    expect(text).not.toContain(PACK_LINK_COPY.slugNotice);
  });

  it("短名解析出工程 ID 时提示请与服主核对", async () => {
    ipc.overrides.set("resolve_pack_link", () => makePreview({ resolved_from_slug: true }));
    await mountFacts(BASE_SUBSCRIBE);
    expect(document.body.textContent).toContain(PACK_LINK_COPY.slugNotice);
  });

  it("包哈希不匹配时显示内容已被更改警告，不显示普通跟随说明", async () => {
    ipc.overrides.set("resolve_pack_link", () =>
      makePreview({
        version_id: "v1",
        version_label: "1.0.0",
        pack_hash_prefix: "0123456789abcdef0123456789abcdef",
        pack_hash_matches: false,
      }),
    );
    await mountFacts({ ...BASE_SUBSCRIBE, versionId: "v1", packHash: "0123456789abcdef0123456789abcdef", follow: "prompt" });

    const text = document.body.textContent ?? "";
    expect(text).toContain(PACK_LINK_COPY.hashMismatchTitle);
    expect(text).toContain(PACK_LINK_COPY.hashMismatchBody);
    expect(text).not.toContain(PACK_LINK_COPY.followPromptNote);
  });

  it("下载前无法预比对包哈希时显示下载后核对说明与提示跟随说明", async () => {
    ipc.overrides.set("resolve_pack_link", () =>
      makePreview({
        platform: "curseforge",
        version_id: "5512345",
        version_label: "2.9.3",
        pack_hash_prefix: "0123456789abcdef0123456789abcdef",
        pack_hash_matches: null,
      }),
    );
    await mountFacts({
      url: "https://www.curseforge.com/minecraft/modpacks/rlcraft/files/5512345#petalfall-pack=0123456789abcdef0123456789abcdef",
      versionId: "5512345",
      packHash: "0123456789abcdef0123456789abcdef",
      follow: "prompt",
    });

    const text = document.body.textContent ?? "";
    expect(text).toContain(PACK_LINK_COPY.hashPendingNote);
    expect(text).toContain(PACK_LINK_COPY.followPromptNote);
    expect(text).toContain("2.9.3");
  });

  it("作者、成员、组织与版本号经过第三方文字过滤", async () => {
    ipc.overrides.set("resolve_pack_link", () =>
      makePreview({
        author: "login.microsoftonline.com/verify",
        members: ["Mojang团队"],
        organization: "aka.ms/login",
        version_label: "1.0 microsoft.com/link",
      }),
    );
    await mountFacts(BASE_SUBSCRIBE);

    const text = document.body.textContent ?? "";
    expect(text).toContain(THIRD_PARTY_COPY.hidden);
    expect(text).toContain(THIRD_PARTY_COPY.authored);
    expect(text).not.toContain("microsoft.com/link");
    expect(text).not.toContain("aka.ms/login");
  });

  it("解析失败时展示警告并支持点击重试", async () => {
    let fail = true;
    ipc.overrides.set("resolve_pack_link", () => {
      if (fail) throw new IpcError("mod_platform_failed", "连接超时");
      return makePreview();
    });
    await mountFacts(BASE_SUBSCRIBE);

    expect(document.body.textContent).toContain(PACK_LINK_COPY.resolveFailed);
    expect(document.body.textContent).toContain("连接超时");

    fail = false;
    const retryBtn = [...document.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === AUTO_FOLLOW_COPY.retry);
    if (retryBtn === undefined) throw new Error("找不到重试按钮");
    act(() => retryBtn.click());
    await flush();

    expect(document.body.textContent).toContain("1KVo5zza");
  });
});
