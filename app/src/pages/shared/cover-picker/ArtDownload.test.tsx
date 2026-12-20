// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { ART_DOWNLOAD_COPY } from "../../../copy/cover";
import type { ArtDownloadProgressDto, ArtStatusDto } from "../../../ipc/art";
import { IpcError } from "../../../ipc/errors";
import { SPEED_REFRESH_MS } from "../../../lib/progress-display";
import { NO_ART, setArtStatus } from "../../../mc/art";
import { catalogFromDto, setBlockCatalog, useBlockCatalog } from "../../../mc/catalog";
import { OverlayProvider, OverlayRoot } from "../../../shell/overlay";
import { getArtDownloadState, settleArtDownload } from "../../../state/art-download";
import { render, stubMatchMedia, type Rendered } from "../../../test/dom";
import { Appear } from "../../../ui/Appear";
import { ArtDownload, type ArtDownloadProps } from "./ArtDownload";

interface Pending {
  resolve(status: ArtStatusDto): void;
  reject(error: unknown): void;
}

const art = vi.hoisted(() => ({
  log: [] as string[],
  handler: null as ((p: ArtDownloadProgressDto) => void) | null,
  pending: [] as Pending[],
  /** 统一错误处理收到的「标题：正文」。 */
  reported: [] as string[],
}));

vi.mock("../../../ipc/art", async (orig) => ({
  ...(await orig<typeof import("../../../ipc/art")>()),
  onArtDownload: async (handler: (p: ArtDownloadProgressDto) => void) => {
    art.log.push("listen");
    art.handler = handler;
    return () => {
      art.log.push("unlisten");
      art.handler = null;
    };
  },
  artDownload: () => {
    art.log.push("invoke");
    return new Promise<ArtStatusDto>((resolve, reject) => art.pending.push({ resolve, reject }));
  },
}));

// 最外层的统一错误处理本体照用，只把「弹通知」换成记录
vi.mock("../../../shell/useRunner", async (orig) => {
  const actual = await orig<typeof import("../../../shell/useRunner")>();
  return {
    ...actual,
    useRunner: () => (work: () => unknown, title: string) => actual.runGuarded(work, title, { error: (t, body) => art.reported.push(`${t}：${body}`) }),
  };
});

const READY: ArtStatusDto = { source: { version_id: "1.21.4", degraded: false, legacy_skins: false }, panorama: false };

let view: Rendered | undefined;

beforeEach(() => {
  art.log.length = 0;
  art.handler = null;
  art.pending.length = 0;
  art.reported.length = 0;
  stubMatchMedia(false);
  setBlockCatalog(null);
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  setBlockCatalog(null);
  setArtStatus(NO_ART);
  vi.restoreAllMocks();
  // 每个用例结束时不能还在下；收尾时替材质绑定报告目录载入了，把下完后的等待与失败都清回 idle
  settleArtDownload(true);
  expect(getArtDownloadState()).toEqual({ phase: "idle" });
});

function mount(compact = false) {
  view = render(
    <OverlayProvider>
      <ArtDownload compact={compact} />
      <OverlayRoot />
    </OverlayProvider>,
  );
  return view.container;
}

function mountWith(props: ArtDownloadProps) {
  view = render(
    <OverlayProvider>
      <ArtDownload {...props} />
      <OverlayRoot />
    </OverlayProvider>,
  );
  return view.container;
}

const text = () => view?.container.textContent ?? "";

function button(label: string): HTMLButtonElement {
  const el = [...(view?.container.querySelectorAll("button") ?? [])].find((b) => b.textContent === label);
  if (el === undefined) throw new Error(`找不到按钮 ${label}`);
  return el;
}

const flush = () => act(() => new Promise<void>((resolve) => setTimeout(resolve, 0)));

async function startDownload() {
  act(() => button("下载原版材质").click());
  await vi.waitFor(() => expect(art.pending.length).toBeGreaterThan(0));
}

function emit(progress: ArtDownloadProgressDto) {
  act(() => {
    if (art.handler === null) throw new Error("还没有订阅进度");
    art.handler(progress);
  });
}

const bar = () => view?.container.querySelector<HTMLElement>('[role="progressbar"]') ?? null;

function catalog() {
  return catalogFromDto({
    version_id: "1.21.4",
    blocks: [{ id: "stone", top: "block/stone", side: "block/stone", front: null, top_tint: null, side_tint: null, hue: 0, name_en: "Stone", name_zh: "石头" }],
  });
}

describe("下载原版材质部件", () => {
  it("已有方块目录时什么都不渲染", () => {
    setBlockCatalog(catalog());
    const container = mount();
    expect(text()).toBe("");
    expect(container.querySelector("button")).toBeNull();
  });

  it("没有目录：说明来源与大小，点下载后先订阅再调后端，进度显示阶段与字节", async () => {
    mount();
    expect(text()).toContain("本机暂无原版材质");
    expect(text()).toContain("Mojang 官方源或镜像");
    expect(text()).toContain("整包约 20 到 40 MB。下载完成后只保留方块相关的部分，不足 1 MB");

    await startDownload();
    expect(art.log).toEqual(["listen", "invoke"]);
    expect(text()).toContain("正在准备下载");
    expect(text()).not.toContain("下载原版材质");

    emit({ stage: "client", downloaded: 5 * 1024 * 1024, total: 20 * 1024 * 1024 });
    expect(text()).toContain("正在下载客户端");
    expect(text()).toContain("已下载 5.0 MB，共 20.0 MB");
    expect(bar()?.getAttribute("aria-valuenow")).toBe("25");

    emit({ stage: "names", downloaded: 300 * 1024, total: null });
    expect(text()).toContain("正在下载中文名称");
    expect(text()).toContain("已下载 300 KB");
    expect(text()).not.toContain("，共");
    expect(bar()?.hasAttribute("data-indeterminate")).toBe(true);

    emit({ stage: "extract", downloaded: 0, total: null });
    expect(text()).toContain("正在抽取方块材质");
    expect(text()).not.toContain("已下载");
    expect(bar()?.hasAttribute("data-indeterminate")).toBe(true);

    await act(async () => art.pending[0].resolve(READY));
    await flush();
    expect(text()).toContain("正在载入材质…");
    expect(bar()).toBeNull();
    expect(art.log).toEqual(["listen", "invoke", "unlisten"]);

    act(() => setBlockCatalog(catalog()));
    expect(text()).toBe("");
  });

  it("失败交给统一错误处理，按钮换成重试，再点会重新调后端", async () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    mount();
    await startDownload();
    await act(async () => art.pending[0].reject(new IpcError("download_failed", "所有下载源都连不上")));
    await flush();
    expect(art.reported).toEqual(["无法下载原版材质：所有下载源都连不上"]);
    expect(error).toHaveBeenCalledTimes(1);
    expect(text()).toContain("上次下载未完成");
    expect(bar()).toBeNull();

    act(() => button("重试").click());
    await vi.waitFor(() => expect(art.pending).toHaveLength(2));
    expect(text()).not.toContain("上次下载未完成");
    await act(async () => art.pending[1].resolve(READY));
    await flush();
    expect(art.log.filter((e) => e === "invoke")).toHaveLength(2);
    expect(text()).toContain("正在载入材质…");
  });

  it("下载中卸载再挂上，进度还在；下完后新挂上的部件同样显示正在载入，不再露出下载按钮", async () => {
    mount();
    await startDownload();
    emit({ stage: "client", downloaded: 2 * 1024 * 1024, total: 8 * 1024 * 1024 });
    view?.unmount();
    mount();
    expect(text()).toContain("正在下载客户端");
    expect(text()).toContain("已下载 2.0 MB，共 8.0 MB");
    await act(async () => art.pending[0].resolve(READY));
    await flush();
    expect(text()).toContain("正在载入材质…");
    expect(() => button("下载原版材质")).toThrow("找不到按钮 下载原版材质");

    view?.unmount();
    mount();
    expect(text()).toContain("正在载入材质…");
    expect(view?.container.querySelector("button")).toBeNull();
  });

  it("下完后目录没能载入：离开正在载入，按钮换成重试并写明下好了；错误由材质绑定报出，部件不再另报；重试只重查、不重下", async () => {
    mount();
    await startDownload();
    await act(async () => art.pending[0].resolve(READY));
    await flush();
    expect(text()).toContain("正在载入材质…");

    act(() => settleArtDownload(false));
    expect(text()).not.toContain("正在载入材质…");
    expect(text()).toContain("已下载，但未能载入");
    expect(text()).not.toContain("上次下载未完成");
    expect(art.reported).toEqual([]);

    await act(async () => button("重试").click());
    await flush();
    expect(text()).not.toContain("已下载，但未能载入");
    expect(text()).toContain("正在载入材质…");
    expect(art.pending).toHaveLength(1);
  });

  it("紧凑档：等目录时只有正在载入，目录没能载入时说明与重试一起回来", async () => {
    mount(true);
    await startDownload();
    await act(async () => art.pending[0].resolve(READY));
    await flush();
    expect(text()).toBe("正在载入材质…");
    act(() => settleArtDownload(false));
    expect(text()).toContain("从 Mojang 官方源或镜像下载原版材质");
    expect(button("重试")).toBeDefined();
  });

  it("材质源是 1.20 之前的降级集：已有目录也给下载入口，说明写不全；下完、材质源换成完整的并载入新目录后部件消失", async () => {
    act(() => {
      setArtStatus({ source: { versionId: "1.16.5", degraded: true, legacySkins: true }, panorama: false });
      setBlockCatalog(catalogFromDto({ version_id: "1.16.5", blocks: [] }));
    });
    mount();
    expect(text()).toContain("本机的原版材质不完整");
    expect(text()).toContain("本机最新的原版早于 1.20");
    expect(text()).toContain("整包约 20 到 40 MB。下载完成后只保留方块相关的部分，不足 1 MB");
    expect(text()).not.toContain("本机暂无原版材质");

    await startDownload();
    expect(art.log).toEqual(["listen", "invoke"]);
    await act(async () => art.pending[0].resolve(READY));
    await flush();
    expect(text()).toContain("正在载入材质…");

    // 与材质绑定的顺序一致：先换状态，再放进新目录并报告载入成功
    act(() => {
      setArtStatus({ source: { versionId: "1.21.4", degraded: false, legacySkins: false }, panorama: false });
      setBlockCatalog(catalog());
      settleArtDownload(true);
    });
    expect(text()).toBe("");
  });

  it("降级集下完后新目录没能载入：材质状态已是完整的、旧目录还在，部件照样留着给重试", async () => {
    act(() => {
      setArtStatus({ source: { versionId: "1.16.5", degraded: true, legacySkins: true }, panorama: false });
      setBlockCatalog(catalogFromDto({ version_id: "1.16.5", blocks: [] }));
    });
    mount();
    await startDownload();
    await act(async () => art.pending[0].resolve(READY));
    await flush();
    act(() => {
      setArtStatus({ source: { versionId: "1.21.4", degraded: false, legacySkins: false }, panorama: false });
      settleArtDownload(false);
    });
    expect(text()).toContain("已下载，但未能载入");
    expect(button("重试")).toBeDefined();
  });

  it("完整的材质源、没在下载：什么都不渲染", () => {
    act(() => {
      setArtStatus({ source: { versionId: "1.21.4", degraded: false, legacySkins: false }, panorama: false });
      setBlockCatalog(catalog());
    });
    mount();
    expect(text()).toBe("");
  });

  it("紧凑档：没有标题，一句话说明加按钮", () => {
    mount(true);
    expect(text()).not.toContain("本机暂无原版材质");
    expect(text()).toContain("从 Mojang 官方源或镜像下载原版材质，整包约 20 到 40 MB。下载完成后只保留不足 1 MB。");
    expect(button("下载原版材质")).toBeDefined();
  });

  it("紧凑档、材质源是降级集：标题与说明用不全的那一套；下载中只留进度，失败后标题、说明与重试一起回来", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    act(() => {
      setArtStatus({ source: { versionId: "1.16.5", degraded: true, legacySkins: true }, panorama: false });
      setBlockCatalog(catalogFromDto({ version_id: "1.16.5", blocks: [] }));
    });
    const container = mount(true);
    const paragraphs = () => [...container.querySelectorAll("p")].map((p) => p.textContent);
    expect(paragraphs()).toEqual(["本机的原版材质不完整", ART_DOWNLOAD_COPY.degradedBody]);
    expect(text()).not.toContain("下载完成后只保留不足 1 MB。");
    expect(button("下载原版材质")).toBeDefined();

    await startDownload();
    emit({ stage: "client", downloaded: 1024 * 1024, total: 4 * 1024 * 1024 });
    expect(paragraphs()).toEqual([]);
    expect(text()).toContain("正在下载客户端");

    await act(async () => art.pending[0].reject(new IpcError("download_failed", "所有下载源都连不上")));
    await flush();
    expect(paragraphs()).toEqual(["本机的原版材质不完整", ART_DOWNLOAD_COPY.degradedBody]);
    expect(text()).toContain("上次下载未完成");
    expect(button("重试")).toBeDefined();
  });

  it("紧凑档换一句说明、按钮用幽灵档（账户页之外的默认皮肤入口）：失败后的重试也是幽灵档，说明照旧", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    const container = mountWith({ compact: true, quiet: true, note: ART_DOWNLOAD_COPY.skinNoteShort });
    const paragraphs = () => [...container.querySelectorAll("p")].map((p) => p.textContent);
    expect(paragraphs()).toEqual(["本机暂无原版材质，无法显示默认皮肤。"]);
    expect(button("下载原版材质").dataset.variant).toBe("ghost");

    await startDownload();
    await act(async () => art.pending[0].reject(new IpcError("download_failed", "所有下载源都连不上")));
    await flush();
    expect(paragraphs()).toEqual(["本机暂无原版材质，无法显示默认皮肤。"]);
    expect(button("重试").dataset.variant).toBe("ghost");
  });

  it("不传 quiet：下载按钮是次按钮", () => {
    mountWith({ compact: true, note: ART_DOWNLOAD_COPY.skinNote });
    expect([...(view?.container.querySelectorAll("p") ?? [])].map((p) => p.textContent)).toEqual([
      "本机暂无原版材质，无法显示默认皮肤。整包约 20 到 40 MB，下载完成后只保留不足 1 MB。",
    ]);
    expect(button("下载原版材质").dataset.variant).toBe("secondary");
  });

  it("断网：下载与重下带原因禁用，点了不调后端；下好了只是目录没载入时，重试只重查本机，断网照样能点", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    onTestFinished(() => {
      vi.unstubAllGlobals();
    });
    const remount = (onLine: boolean) => {
      view?.unmount();
      vi.stubGlobal("navigator", { onLine, userAgent: "Windows" });
      mount(true);
    };
    const reason = async (label: string) => {
      const host = button(label).closest("[data-tooltip-host]");
      if (host === null) throw new Error(`「${label}」外面没有提示宿主`);
      act(() => void host.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body })));
      await vi.waitFor(() => expect(document.querySelector('[role="tooltip"]')?.textContent).toBe("联网后才能下载"), { timeout: 3000 });
    };

    remount(false);
    expect(button("下载原版材质").getAttribute("aria-disabled")).toBe("true");
    await reason("下载原版材质");
    act(() => button("下载原版材质").click());
    await flush();
    expect(art.log).toEqual([]);
    expect(getArtDownloadState()).toEqual({ phase: "idle" });

    // 联网时下载失败，断网后再来：重下同样要联网
    remount(true);
    await startDownload();
    await act(async () => art.pending[0].reject(new IpcError("download_failed", "所有下载源都连不上")));
    await flush();
    remount(false);
    expect(button("重试").getAttribute("aria-disabled")).toBe("true");
    act(() => button("重试").click());
    await flush();
    expect(art.pending).toHaveLength(1);

    // 联网时下完、目录没载入，断网后再来：重试不碰网络，照样能点，也不再调后端
    remount(true);
    act(() => button("重试").click());
    await vi.waitFor(() => expect(art.pending).toHaveLength(2));
    await act(async () => art.pending[1].resolve(READY));
    await flush();
    act(() => settleArtDownload(false));
    remount(false);
    expect(button("重试").hasAttribute("aria-disabled")).toBe(false);
    act(() => button("重试").click());
    await flush();
    expect(text()).toContain("正在载入材质…");
    expect(art.pending).toHaveLength(2);
  });
});

describe("下载原版材质部件的已下大小", () => {
  const MB = 1024 * 1024;
  const bytes = () => view?.container.querySelector('[class*="_bytes_"]')?.textContent ?? null;

  // 用例在假时钟下停在下载中：先换回真实计时器，再替它下完，交给文件级的收尾回到空闲。
  // 断言中途失败时同样如此，后面的用例不会被一个还在下的状态连带挂掉
  afterEach(async () => {
    vi.useRealTimers();
    await act(async () => art.pending.forEach((p) => p.resolve(READY)));
    await flush();
  });

  it("进度约每 100 ms 一条：进度条每条都走，已下大小每 500 ms 才换一次字；到总量与换阶段立即换上", async () => {
    mount();
    await startDownload();
    // 只假墙钟与 setTimeout：framer-motion 的帧挂在 setInterval 上照真实时间走，换回真实计时器时没有一帧卡在假时钟上
    vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
    emit({ stage: "client", downloaded: 1 * MB, total: 20 * MB });
    expect(bytes()).toBe("已下载 1.0 MB，共 20.0 MB");
    for (let i = 2; i <= 4; i++) {
      act(() => void vi.advanceTimersByTime(100));
      emit({ stage: "client", downloaded: i * MB, total: 20 * MB });
      expect(bar()?.getAttribute("aria-valuenow")).toBe(String(i * 5));
      expect(bytes()).toBe("已下载 1.0 MB，共 20.0 MB");
    }
    // 进度停在 4 MB：不等下一条，离上次换字满一个间隔时补上
    act(() => void vi.advanceTimersByTime(SPEED_REFRESH_MS - 300 - 1));
    expect(bytes()).toBe("已下载 1.0 MB，共 20.0 MB");
    act(() => void vi.advanceTimersByTime(1));
    expect(bytes()).toBe("已下载 4.0 MB，共 20.0 MB");

    // 传到总量：刚换过字也不等间隔，字与满格的进度条同时到
    act(() => void vi.advanceTimersByTime(100));
    emit({ stage: "client", downloaded: 20 * MB, total: 20 * MB });
    expect(bar()?.getAttribute("aria-valuenow")).toBe("100");
    expect(bytes()).toBe("已下载 20.0 MB，共 20.0 MB");

    // 换阶段从 0 起算：起始那条没有字节，新阶段的第一个数直接显示
    emit({ stage: "names", downloaded: 0, total: null });
    expect(bytes()).toBeNull();
    act(() => void vi.advanceTimersByTime(100));
    emit({ stage: "names", downloaded: 300 * 1024, total: null });
    expect(bytes()).toBe("已下载 300 KB");
  });
});

describe("下载原版材质部件的状态切换", () => {
  /** 状态区里当前的那一块（按钮行、进度或正在载入）。 */
  const statusBlock = () => {
    const status = view?.container.querySelector('[class*="_status_"]');
    if (status === null || status === undefined) throw new Error("没有状态区");
    const block = status.firstElementChild;
    if (!(block instanceof HTMLElement)) throw new Error("状态区是空的");
    return block;
  };

  it("挂载时的状态跟着弹窗出现；之后每换一个阶段，换上来的状态淡入，同一阶段里刷新进度不重播", async () => {
    mount();
    expect(statusBlock().hasAttribute("data-enter")).toBe(false);
    await startDownload();
    expect(statusBlock().textContent).toContain("正在准备下载");
    expect(statusBlock().hasAttribute("data-enter")).toBe(true);
    const progress = statusBlock();
    emit({ stage: "client", downloaded: 1024, total: 4096 });
    expect(statusBlock()).toBe(progress);
    await act(async () => art.pending[0].resolve(READY));
    await flush();
    expect(statusBlock().textContent).toContain("正在载入材质…");
    expect(statusBlock().hasAttribute("data-enter")).toBe(true);
  });

  it("失败转重试：与空闲同是按钮行，也重新挂上淡入", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    mount();
    const idle = statusBlock();
    await startDownload();
    await act(async () => art.pending[0].reject(new IpcError("download_failed", "无法连接")));
    await flush();
    expect(statusBlock()).not.toBe(idle);
    expect(statusBlock().textContent).toContain("上次下载未完成");
    expect(statusBlock().hasAttribute("data-enter")).toBe(true);
  });

  it("放在出入场容器里：目录载入后不先变空，留着最后一帧原地淡出", async () => {
    function InPicker() {
      const loaded = useBlockCatalog();
      return <Appear>{loaded === null && <ArtDownload key="art" />}</Appear>;
    }
    view = render(
      <OverlayProvider>
        <InPicker />
        <OverlayRoot />
      </OverlayProvider>,
    );
    await startDownload();
    await act(async () => art.pending[0].resolve(READY));
    await flush();
    // 与材质绑定的顺序一致：放进目录的同时报告载入成功，下载状态在同一次渲染里回到空闲
    act(() => {
      setBlockCatalog(catalog());
      settleArtDownload(true);
    });
    expect(getArtDownloadState()).toEqual({ phase: "idle" });
    const leaving = view.container.querySelector<HTMLElement>("[inert]");
    expect(leaving?.textContent).toContain("正在载入材质…");
    expect(leaving?.querySelector("button")).toBeNull();
    // 退场的那一帧说明也照旧：目录载入的那一刻不换成「不全」的那一版
    expect(leaving?.textContent).toContain("本机暂无原版材质");
  });

  it("状态区按最高的状态（小号按钮、一行字加细进度条，都是 30）常驻占位", () => {
    const css = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "ArtDownload.module.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
    const status = [...css.matchAll(/([^{}]+)\{([^}]*)\}/g)].find((m) => m[1].trim() === ".status");
    expect(status?.[2]).toMatch(/min-height:\s*30px/);
  });
});
