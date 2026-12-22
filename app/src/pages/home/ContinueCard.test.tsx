// @vitest-environment jsdom
// @module-tag heavy-page
// 「继续游玩」大卡（卡槽实心滑替）：读取出错后的原地重试、默认固定显示最晚启动实例、卡槽内实心圆角卡隔缝连续滑替、
// 右侧纵向刻度轨点选与键盘翻卡（含减少动画回退）、单实例不拦滚轮、截图底图回落，以及启动胶囊变宽时「实例详情」的同刻让位。
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { LAUNCH_COPY } from "../../copy/flows";
import { LOADING_DELAY_MS } from "../../domain/limits";
import type { InstanceDto } from "../../ipc/instances";
import { IpcError } from "../../ipc/errors";
import type { ScreenshotDto } from "../../ipc/screenshots";
import { HERO_SLOT_GAP } from "../../lib/motion";
import type { PlayDayDto } from "../../state/queries/home";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider, useNav, useShell, type NavApi, type ShellApi } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../state/launcher";
import { DEFAULT_UI_SHAPE, UiShapeProvider } from "../../state/ui-shape";
import { fakeAnimate, render, setRect, stepFrames, stubMatchMedia, stubResizeObserver, type ResizeObserverStub, type StubAnimation } from "../../test/dom";
import type { IpcArgs, IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, callsOf, configDto, instanceDto, resetRecorder, settle } from "../../test/launcher";
import { clearRetainedRemoteImages, RemoteImageProvider } from "../../ui/remote-image";
import { HERO_PREWARM_DELAY_MS } from "./ContinueCard";
import { HOME_COPY } from "./copy";
import HomePage from "./index";
import s from "./home.module.css";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
/** 2026-10-30 是星期五，下午三点。 */
const NOW = new Date(2026, 9, 30, 15, 0, 0).getTime();

const PLAY_DAYS: PlayDayDto[] = [{ date: "2026-10-30", minutes: 95, instances: [{ version_id: "生存", minutes: 95 }] }];

let launcher: LauncherApi;
let shell: ShellApi;
let nav: NavApi;
let sizes: ResizeObserverStub;
let instances: InstanceDto[];
/** 实例列表这一次读取怎么回：用例中途换成挂起的读取，控制重试的结果什么时候回来。 */
let listInstances: () => Promise<InstanceDto[]>;

function Probe() {
  launcher = useLauncher();
  shell = useShell();
  nav = useNav();
  return null;
}

const flush = () =>
  act(async () => {
    await settle();
  });

const advance = (ms: number) =>
  act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

async function mount(appearance = DEFAULT_APPEARANCE) {
  render(
    <AppearanceProvider initial={appearance}>
      <UiShapeProvider initial={DEFAULT_UI_SHAPE}>
        <LauncherProvider>
          <ShellProvider>
            <RemoteImageProvider resolve={async (url) => url}>
              <Probe />
              <HomePage route={{ page: "home" }} />
            </RemoteImageProvider>
            <OverlayRoot />
          </ShellProvider>
        </LauncherProvider>
      </UiShapeProvider>
    </AppearanceProvider>,
  );
  await flush();
}

beforeEach(() => {
  vi.useFakeTimers({ now: NOW });
  resetRecorder(ipc);
  sizes = stubResizeObserver();
  stubMatchMedia(false);
  stubCanvas();
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  instances = [instanceDto("生存", { mc_version: "1.21.1", playtime_min: 2480, last_played_at: NOW - 2 * MINUTE, world_count: 0 })];
  listInstances = () => Promise.reject(new IpcError("io", "versions 目录读不出来"));
  bootOverrides(ipc, { instances, config: configDto({ selected_version: "生存" }) });
  ipc.overrides.set("list_instances", () => listInstances());
  ipc.overrides.set("list_screenshots", () => []);
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("skin_info", () => null);
  ipc.overrides.set("play_stats", (args: IpcArgs) => {
    const range = args.range as { from: string; to: string };
    return { from: range.from, to: range.to, days: PLAY_DAYS, total_minutes: 95, instances: [] };
  });
  ipc.overrides.set("list_news", () => ({ items: [], fetched_at: NOW, offline: false, launcher_error: null }));
  ipc.overrides.set("list_pinned_servers", () => []);
  ipc.overrides.set("list_known_servers", () => []);
  ipc.overrides.set("ping_servers", () => []);
});

afterEach(() => {
  clearRetainedRemoteImages();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

/** 「继续游玩」这张卡：加载区的根在卡里，往上找到卡片。 */
function continueCard(): HTMLElement {
  const card = document.querySelector(`.${s.heroLoadable}`)?.closest<HTMLElement>("[data-span]");
  if (card === null || card === undefined) throw new Error("找不到继续游玩大卡");
  return card;
}

/** 卡里在场的各面：退场中的那一面（自己或所在的内容层带 inert）不算。 */
const liveFaces = (card: HTMLElement) => [...card.querySelectorAll<HTMLElement>(`.${s.heroLayer}`)].filter((el) => el.closest("[inert]") === null);

function retryButton(face: HTMLElement): HTMLButtonElement {
  const button = [...face.querySelectorAll("button")].find((b) => b.textContent?.trim() === "重试");
  if (button === undefined) throw new Error("错误面上没有「重试」");
  return button;
}

/** 挂载时读取就失败，点一次重试，这次读取挂起：返回卡片、错误面与控制这次读取的句柄。 */
async function retryAfterFailure() {
  await mount();
  expect(launcher.state.status.instances.kind).toBe("error");
  const card = continueCard();
  const [face] = liveFaces(card);
  if (face === undefined) throw new Error("实例列表读取失败，大卡却没有原位报错");
  expect(face.textContent).toContain("versions 目录读不出来");

  const retry = deferred<InstanceDto[]>();
  listInstances = () => retry.promise;
  act(() => {
    retryButton(face).dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 }));
  });
  return { card, face, retry };
}

describe("继续游玩大卡：读取出错后重试", () => {
  it("重试途中错误面留在原处、重试按钮转圈，不退回骨架；又失败时同一面原位换上新的原因", async () => {
    const { card, face, retry } = await retryAfterFailure();
    await flush();
    expect(launcher.state.status.instances.kind).toBe("loading");
    expect(liveFaces(card)).toEqual([face]);
    expect(card.querySelector('div[aria-busy="true"]')).toBeNull();
    expect(retryButton(face).getAttribute("aria-busy")).toBe("true");

    await advance(LOADING_DELAY_MS * 2);
    expect(liveFaces(card)).toEqual([face]);
    expect(card.querySelector('div[aria-busy="true"]')).toBeNull();
    expect(card.querySelector(`[aria-hidden="true"] > .${s.heroFrame}`)).toBeNull();
    expect(retryButton(face).getAttribute("aria-busy")).toBe("true");

    retry.reject(new IpcError("io", "versions 目录还是读不出来"));
    await flush();
    expect(launcher.state.status.instances.kind).toBe("error");
    expect(liveFaces(card)).toEqual([face]);
    expect(face.textContent).toContain("versions 目录还是读不出来");
    expect(retryButton(face).hasAttribute("aria-busy")).toBe(false);
  });

  it("重试读到实例：错误面原地淡出（带 inert），实例大卡在同一张卡里淡入", async () => {
    const { card, face, retry } = await retryAfterFailure();
    await flush();
    retry.resolve(instances);
    await flush();
    expect(launcher.state.status.instances.kind).toBe("ready");
    expect(continueCard()).toBe(card);
    expect(face.closest("[inert]")).not.toBeNull();
    const live = liveFaces(card);
    expect(live).toHaveLength(1);
    const hero = live[0];
    expect(hero.querySelector("h2")?.textContent).toBe("生存");
    expect(hero.style.opacity).toBe("0");
    expect(card.querySelector('div[aria-busy="true"]')).toBeNull();
  });
});

describe("继续游玩卡槽：实心卡隔缝滑替、纵向刻度轨与滚轮切换", () => {
  beforeEach(() => {
    instances = [
      instanceDto("较早", { mc_version: "1.20.1", playtime_min: 60, last_played_at: NOW - 3 * HOUR, world_count: 0 }),
      instanceDto("最新", { mc_version: "1.21.1", playtime_min: 2480, last_played_at: NOW - 2 * MINUTE, world_count: 0 }),
      instanceDto("最早", { mc_version: "1.19.2", playtime_min: 15, last_played_at: NOW - 8 * HOUR, world_count: 0 }),
    ];
    // 配置里的 selected_version 停在旧实例上，卡槽仍固定以最晚启动的「最新」开场
    bootOverrides(ipc, { instances, config: configDto({ selected_version: "最早" }) });
    listInstances = () => Promise.resolve(instances);
    ipc.overrides.set("list_instances", () => listInstances());
  });

  function dispatchWheel(target: Element, deltaY: number, extra: WheelEventInit = {}): boolean {
    const event = new WheelEvent("wheel", { deltaY, deltaMode: 0, bubbles: true, cancelable: true, ...extra });
    let notCancelled = true;
    act(() => {
      notCancelled = target.dispatchEvent(event);
    });
    return !notCancelled;
  }

  function stageOf(card: HTMLElement): HTMLElement {
    const stage = card.querySelector<HTMLElement>(`.${s.heroFrame}`);
    if (stage === null) throw new Error("卡槽舞台不在");
    return stage;
  }

  const slotCards = (card: HTMLElement) => [...card.querySelectorAll<HTMLElement>(`.${s.slotCard}`)];
  function frontOf(card: HTMLElement): HTMLElement {
    const fronts = [...card.querySelectorAll<HTMLElement>(`.${s.slotCard}[data-role="front"]`)];
    if (fronts.length !== 1) throw new Error(`当前目标卡应有 1 张，实际 ${fronts.length} 张`);
    return fronts[0];
  }
  const titleOf = (card: HTMLElement) => frontOf(card).querySelector("h2")?.textContent;
  const badgeOf = (card: HTMLElement) => frontOf(card).querySelector(`.${s.deckBadge}`)?.textContent;
  const railDots = (card: HTMLElement) => [...card.querySelectorAll<HTMLButtonElement>(`.${s.slotDot}`)];

  it("忽略过期的 selected_version 以最晚启动的实例开场；外框保持端正裁切，静止时只挂载当前一张实心卡并配右侧纵向刻度轨", async () => {
    await mount();
    const card = continueCard();
    expect(card.classList.contains(s.slotStage)).toBe(true);
    expect(card.hasAttribute("data-clip")).toBe(true);
    const stage = stageOf(card);
    expect(stage.getAttribute("role")).toBe("group");
    expect(stage.getAttribute("aria-label")).toBe(HOME_COPY.deckLabel);

    expect(titleOf(card)).toBe("最新");
    expect(badgeOf(card)).toBe("1/3");
    expect([...card.querySelectorAll("button")].some((b) => b.textContent?.includes("换一个"))).toBe(false);
    expect(slotCards(card)).toHaveLength(1);
    const front = frontOf(card);
    expect(front.querySelector(`:scope > .${s.slotClip} > .${s.heroCover}`)).not.toBeNull();
    expect(front.querySelector(`:scope > .${s.slotClip} > .${s.heroFace}`)).not.toBeNull();
    // 底纹花瓣全部落在左侧标题区（卡面左 55%，viewBox 宽 320 里的 176）以外，不夹进实例名的字母之间
    const petals = [...front.querySelectorAll<SVGElement>(`.${s.heroCover} svg[data-glyph]`)].map((p) => Number(p.style.getPropertyValue("--px")));
    expect(petals).toHaveLength(4);
    expect(Math.min(...petals)).toBeGreaterThanOrEqual(176);
    expect(railDots(card)).toHaveLength(3);
    expect(railDots(card)[0].getAttribute("aria-current")).toBe("true");
    expect(callsOf(ipc, "list_screenshots").map((args) => args.id)).toEqual(["最新"]);
  });

  it("向下拨一格：拦下页面滚动、不写回配置；旧卡带 inert 向上滑出，新卡全程不透明隔着卡缝从下方滑入，落定后收掉离屏旧卡", async () => {
    await mount();
    const card = continueCard();
    const stage = stageOf(card);
    setRect(stage, { left: 0, top: 0, width: 760, height: 280 });
    const oldFront = frontOf(card);

    expect(dispatchWheel(stage, 100)).toBe(true);
    expect(callsOf(ipc, "update_config")).toEqual([]);
    expect(titleOf(card)).toBe("较早");
    expect(badgeOf(card)).toBe("2/3");
    expect(railDots(card)[1].getAttribute("aria-current")).toBe("true");

    // 切换途中两张实心卡同时在轨：旧卡带 inert 不可交互，新卡从下方 +(height + HERO_SLOT_GAP) 起步且不透明
    expect(slotCards(card)).toHaveLength(2);
    expect(oldFront.dataset.role).toBe("leaving");
    expect(oldFront.hasAttribute("inert")).toBe(true);
    const incoming = frontOf(card);
    expect(incoming.style.opacity).toBe("1");
    expect(incoming.style.transform).toContain(`translateY(${272 + HERO_SLOT_GAP}px)`);

    // 推进帧循环直至临界阻尼弹簧落定：两张卡在轨道上全程保持 100% 不透明，落定后离屏旧卡卸载
    await stepFrames(60);
    await flush();
    expect(slotCards(card)).toHaveLength(1);
    expect(frontOf(card)).toBe(incoming);
    expect(titleOf(card)).toBe("较早");
  });

  it("向上拨一格与半途反拨：上一张从上方卡缝滑入，半路反拨直接复用在轨同一个卡片节点折返", async () => {
    await mount();
    const card = continueCard();
    const stage = stageOf(card);
    const first = frontOf(card);

    dispatchWheel(stage, -100);
    const prevCard = frontOf(card);
    expect(titleOf(card)).toBe("最早");
    expect(badgeOf(card)).toBe("3/3");
    expect(prevCard.style.transform).toContain(`translateY(-${272 + HERO_SLOT_GAP}px)`);

    // 半途还没落定就反拨回来：原卡仍在轨道上，直接复用同一个 DOM 节点折返
    await stepFrames(3);
    dispatchWheel(stage, 100);
    expect(frontOf(card)).toBe(first);
    expect(first.hasAttribute("inert")).toBe(false);
    expect(titleOf(card)).toBe("最新");
  });

  it("点击右侧纵向刻度直达对应实例；舞台聚焦时方向键与 Home/End 翻卡，焦点在卡内按钮上时不误触", async () => {
    await mount();
    const card = continueCard();
    const stage = stageOf(card);

    act(() => {
      railDots(card)[2].click();
    });
    expect(titleOf(card)).toBe("最早");
    expect(badgeOf(card)).toBe("3/3");

    act(() => {
      stage.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    });
    expect(titleOf(card)).toBe("最新");

    const details = [...frontOf(card).querySelectorAll("button")].find((b) => b.textContent?.includes(HOME_COPY.details)) as HTMLButtonElement;
    act(() => {
      details.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    });
    expect(titleOf(card)).toBe("最新");

    act(() => {
      stage.dispatchEvent(new KeyboardEvent("keydown", { key: "End", bubbles: true, cancelable: true }));
    });
    expect(titleOf(card)).toBe("最早");
    act(() => {
      stage.dispatchEvent(new KeyboardEvent("keydown", { key: "Home", bubbles: true, cancelable: true }));
    });
    expect(titleOf(card)).toBe("最新");
  });

  it("拖进来的文件默认放进画面上的实例：切卡后跟着换，不改当前选中的实例、不写回配置；它收不了 Mod 时 .jar 放进能收的", async () => {
    instances = [instances[0], instances[1], instanceDto("最早", { last_played_at: NOW - 8 * HOUR, world_count: 0, loaders: [{ kind: "fabric", version: "0.16.10" }] })];
    await mount();
    const card = continueCard();
    const placed = (place: Parameters<ShellApi["placeLocalFiles"]>[0]) => {
      act(() => shell.placeLocalFiles(place));
      const route = nav.route;
      act(() => nav.go({ page: "home" }));
      return route.page === "instance" ? route.id : route.page;
    };
    const packs = { kind: "packs", files: [{ path: "D:\\a.zip", kind: "resource_pack" }] } as const;

    expect(titleOf(card)).toBe("最新");
    expect(placed(packs)).toBe("最新");
    act(() => railDots(card)[1].click());
    expect(titleOf(card)).toBe("较早");
    expect(placed(packs)).toBe("较早");
    expect(placed({ kind: "world", file: "D:\\w.zip" })).toBe("较早");
    expect(placed({ kind: "mods", paths: ["D:\\a.jar"] })).toBe("最早");

    expect(launcher.state.selectedInstanceId).toBe("最早");
    expect(callsOf(ipc, "update_config")).toEqual([]);
  });

  it("减少动画开启时：切换过程无任何纵向位移与缩放，只做纯透明度交叉淡化", async () => {
    await mount({ ...DEFAULT_APPEARANCE, reduceMotion: true });
    const card = continueCard();
    const stage = stageOf(card);

    dispatchWheel(stage, 100);
    const incoming = frontOf(card);
    expect(titleOf(card)).toBe("较早");
    expect(incoming.style.opacity).toBe("0");
    expect(["", "none"]).toContain(incoming.style.transform);
  });

  it("只有一个实例时：只画一张卡，不显示序号与纵向刻度轨，不拦截滚轮且舞台不拿焦点", async () => {
    instances = [instances[1]];
    await mount();
    const card = continueCard();
    const stage = stageOf(card);
    expect(slotCards(card)).toHaveLength(1);
    expect(card.querySelector(`.${s.deckBadge}`)).toBeNull();
    expect(card.querySelector(`.${s.slotRail}`)).toBeNull();
    expect(stage.hasAttribute("role")).toBe(false);
    expect(stage.hasAttribute("tabindex")).toBe(false);
    expect(dispatchWheel(stage, 100)).toBe(false);
  });

  it("跟随默认背景时：首屏先查当前实例，闲时后台自动预热有截图的实例并常驻保活；滚入滚出复用同一卡片节点与位图，无截图实例离屏仍按需卸载", async () => {
    const shot: ScreenshotDto = {
      file_name: "2026-10-30_14.55.00.png",
      size_bytes: 2_000_000,
      taken_at: NOW - 5 * MINUTE,
      key: "a".repeat(40),
      width: 1920,
      height: 1080,
    };
    ipc.overrides.set("list_screenshots", (args: IpcArgs) => (args.id === "较早" ? [shot] : []));
    const fetchSpy = vi.fn(async () => ({ ok: true, status: 200, blob: async () => new Blob(["png"]) }));
    const decodedBitmaps: { width: number; height: number; close: ReturnType<typeof vi.fn> }[] = [];
    const decodeSpy = vi.fn(async (_src: unknown, options?: ImageBitmapOptions) => {
      const bmp = { width: options?.resizeWidth ?? 1920, height: options?.resizeHeight ?? 1080, close: vi.fn() };
      decodedBitmaps.push(bmp);
      return bmp;
    });
    vi.stubGlobal("fetch", fetchSpy);
    vi.stubGlobal("createImageBitmap", decodeSpy);

    await mount();
    const card = continueCard();
    const stage = stageOf(card);
    const coverFirst = frontOf(card).querySelector<HTMLElement>(`.${s.heroCover}`) as HTMLElement;
    expect(coverFirst.dataset.source).toBe("art");
    // 首屏挂载当帧不抢占读取其余实例的截图
    expect(callsOf(ipc, "list_screenshots").map((args) => args.id)).toEqual(["最新"]);

    // 推进到后台闲时预热：查出「较早」有截图即提前挂上 data-role="resident" 离屏常驻层并完成解码，「最早」无截图不常驻
    await advance(HERO_PREWARM_DELAY_MS);
    await flush();
    expect(callsOf(ipc, "list_screenshots").map((args) => args.id)).toEqual(["最新", "较早", "最早"]);
    const residentBefore = card.querySelector<HTMLElement>(`.${s.slotCard}[data-role="resident"]`);
    if (residentBefore === null) throw new Error("有截图的实例应在后台预热为常驻卡片");
    expect(residentBefore.querySelector("h2")?.textContent).toBe("较早");
    expect(residentBefore.hasAttribute("inert")).toBe(true);
    expect(residentBefore.style.opacity).toBe("0");
    expect(slotCards(card)).toHaveLength(2);

    const coverResident = residentBefore.querySelector<HTMLElement>(`.${s.heroCover}`) as HTMLElement;
    sizes.resize(coverResident, 720);
    await flush();
    expect(coverResident.dataset.source).toBe("remote");
    const fetchesAfterPrewarm = fetchSpy.mock.calls.length;
    const decodesAfterPrewarm = decodeSpy.mock.calls.length;
    const retainedBitmap = decodedBitmaps.at(-1);
    expect(fetchesAfterPrewarm).toBe(1);
    expect(retainedBitmap?.close).not.toHaveBeenCalled();

    // 滚入「较早」：直接将同一常驻 DOM 节点原地升为 front，不再发请求、不再重解码
    dispatchWheel(stage, 100);
    expect(frontOf(card)).toBe(residentBefore);
    expect(residentBefore.dataset.role).toBe("front");
    expect(residentBefore.hasAttribute("inert")).toBe(false);
    await stepFrames(60);
    await flush();
    // 「最新」无截图，滑出落定后照常卸载，场上只剩当前显示中的「较早」1 张卡
    expect(slotCards(card)).toHaveLength(1);
    expect(fetchSpy).toHaveBeenCalledTimes(fetchesAfterPrewarm);
    expect(decodeSpy).toHaveBeenCalledTimes(decodesAfterPrewarm);

    // 再滚出「较早」去「最早」：落定后「较早」不卸载、不关闭常驻位图，退回 resident 保活；再次滚回「较早」依然零重取零重解
    dispatchWheel(stage, 100);
    await stepFrames(60);
    await flush();
    expect(titleOf(card)).toBe("最早");
    expect(slotCards(card)).toHaveLength(2);
    expect(residentBefore.isConnected).toBe(true);
    expect(residentBefore.dataset.role).toBe("resident");
    expect(residentBefore.style.opacity).toBe("0");
    expect(retainedBitmap?.close).not.toHaveBeenCalled();

    dispatchWheel(stage, -100);
    expect(frontOf(card)).toBe(residentBefore);
    await stepFrames(60);
    await flush();
    expect(fetchSpy).toHaveBeenCalledTimes(fetchesAfterPrewarm);
    expect(decodeSpy).toHaveBeenCalledTimes(decodesAfterPrewarm);
    expect(retainedBitmap?.close).not.toHaveBeenCalled();
  });
});

describe("继续游玩大卡：胶囊变宽时「实例详情」让位", () => {
  const READY_WIDTH = 148;
  const GAP = 10;

  function buttonIn(root: ParentNode, text: string): HTMLButtonElement {
    const button = [...root.querySelectorAll("button")].find((b) => b.textContent?.includes(text));
    if (button === undefined) throw new Error(`找不到按钮「${text}」`);
    return button;
  }

  it("胶囊的形变一起步，让位就当场补跑、起步时刻钉在这一刻，不等尺寸观察；尺寸观察随后报到时不再起第二段", async () => {
    const expandedWidth = 200 + Math.round(Math.random() * 200);
    const resizeAfter = 1 + Math.round(Math.random() * 14);
    const played: { el: Element; frames: Keyframe[]; animation: StubAnimation }[] = [];
    Object.defineProperty(HTMLElement.prototype, "animate", {
      configurable: true,
      value: fakeAnimate((el, frames, _options, animation) => played.push({ el, frames, animation })),
    });
    onTestFinished(() => {
      delete (HTMLElement.prototype as { animate?: unknown }).animate;
    });
    listInstances = () => Promise.resolve(instances);
    ipc.overrides.set("launch_game", () => new Promise(() => undefined));
    await mount();

    const details = buttonIn(document, HOME_COPY.details);
    const row = details.closest<HTMLElement>(`.${s.heroActions}`);
    const capsule = row?.querySelector<HTMLElement>('[role="group"]');
    const host = details.parentElement;
    if (row === null || row === undefined || capsule === null || capsule === undefined || host === null) throw new Error("动作行里应有启动胶囊与「实例详情」");
    const width = () => (capsule.hasAttribute("data-expanded") ? expandedWidth : READY_WIDTH);
    capsule.getBoundingClientRect = () => {
      const w = width();
      return { left: 0, top: 0, right: w, bottom: 56, width: w, height: 56, x: 0, y: 0, toJSON: () => ({}) } as DOMRect;
    };
    vi.spyOn(HTMLElement.prototype, "offsetParent", "get").mockImplementation(function (this: HTMLElement) {
      return this === details ? row : null;
    });
    vi.spyOn(HTMLElement.prototype, "offsetLeft", "get").mockImplementation(function (this: HTMLElement) {
      return this === details ? width() + GAP : 0;
    });
    host.style.display = "contents";
    sizes.resize(row, 0);
    const slides = () => played.filter((p) => p.el === details);
    expect(slides()).toEqual([]);

    act(() => buttonIn(capsule, LAUNCH_COPY.launch).click());
    expect(capsule.hasAttribute("data-expanded")).toBe(true);
    const morphAt = performance.now();
    await act(async () => {
      await Promise.resolve();
    });
    expect(slides()).toHaveLength(1);
    const [slide] = slides();
    expect(String(slide.frames[0].translate)).toBe(`${READY_WIDTH - expandedWidth}px 0px`);
    expect([slide.animation.startTime, slide.animation.fill, slide.animation.playState]).toEqual([morphAt, "backwards", "running"]);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(resizeAfter);
    });
    sizes.resize(row, 0);
    expect(slides()).toHaveLength(1);
    expect(slide.animation.startTime).toBe(morphAt);
  });
});
