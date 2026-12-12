// @vitest-environment jsdom
// @module-tag heavy-page
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import type { GameDirectoryDto } from "../../ipc/config";
import type { InstanceDto } from "../../ipc/instances";
import type { ModpackUpdateCheckDto } from "../../ipc/modpack";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider } from "../../state/launcher";
import { modpackUpdateKey } from "../../state/queries/modpack-follow";
import { resources } from "../../state/resource";
import { DEFAULT_UI_SHAPE, UiShapeProvider } from "../../state/ui-shape";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, callsOf, instanceDto, resetRecorder, settle } from "../../test/launcher";
import { MODPACK_CARD_COPY } from "../instance/modpack/copy";
import LibraryPage from "./index";
import styles from "./library.module.css";
import { resetLibraryView } from "./view-state";

// jsdom 没有 requestAnimationFrame：动画库加载时取不到就不推进帧，标签的弹入停在第一帧。补一个走假定时器的版本
vi.hoisted(() => {
  globalThis.requestAnimationFrame = (callback: FrameRequestCallback) => setTimeout(() => callback(performance.now()), 16) as unknown as number;
  globalThis.cancelAnimationFrame = (handle: number) => clearTimeout(handle);
});
const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const NOW = Date.UTC(2026, 11, 2, 12);

/** 从 Modrinth 装来的整合包实例。 */
const modrinthPack = (id: string, overrides: Partial<InstanceDto> = {}) =>
  instanceDto(id, {
    loaders: [{ kind: "fabric", version: "0.16.10" }],
    modpack: { platform: "modrinth", project_id: "1KVo5zza", version_id: "v6-1-0", name: "Fabulously Optimized", version: "6.1.0" },
    created_at: NOW - 3_600_000,
    ...overrides,
  });

const newer: ModpackUpdateCheckDto = {
  kind: "checked",
  checked_at_ms: NOW,
  newer: {
    version_id: "v6-2-0",
    version_number: "6.2.0",
    name: "Fabulously Optimized 6.2.0",
    release_channel: "release",
    date_published: "2026-11-30T00:00:00Z",
    game_versions: ["1.21.1"],
    loaders: ["fabric"],
  },
  other_line: null,
  current_listed: true,
};
const upToDate: ModpackUpdateCheckDto = { kind: "checked", checked_at_ms: NOW, newer: null, other_line: null, current_listed: true };

let view: Rendered | undefined;

async function mount(instances: InstanceDto[]) {
  bootOverrides(ipc, { instances });
  ipc.overrides.set("list_instances", () => instances);
  view = render(
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <UiShapeProvider initial={DEFAULT_UI_SHAPE}>
        <LauncherProvider>
          <ShellProvider>
            <LibraryPage />
            <OverlayRoot />
          </ShellProvider>
        </LauncherProvider>
      </UiShapeProvider>
    </AppearanceProvider>,
  );
  await flush();
}

const flush = () =>
  act(async () => {
    await settle();
  });

/** 实例页查到过的结果：经同一个 key 读进资源缓存，读完没有订阅者，与离开实例页之后一样。 */
const known = (id: string, result: ModpackUpdateCheckDto) => act(() => resources.read(modpackUpdateKey(id), () => Promise.resolve(result)));

/** 这张卡卡面顶行里各个标签的文字。 */
function marks(name: string): (string | null)[] {
  const card = [...document.querySelectorAll("article")].find((a) => a.querySelector(`button[aria-label^="打开「${name}」"]`) !== null);
  if (card === undefined) throw new Error(`找不到实例「${name}」的卡片`);
  const top = card.querySelector(`.${styles.coverTop}`);
  if (top === null) throw new Error(`实例「${name}」的卡片没有顶行`);
  return [...top.querySelectorAll(`.${styles.markTag}`)].map((t) => t.textContent);
}

beforeEach(() => {
  vi.useFakeTimers({ now: NOW });
  resetRecorder(ipc);
  resetLibraryView();
  stubMatchMedia(false);
  stubResizeObserver();
  stubCanvas();
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("list_game_directories", (): GameDirectoryDto[] => [{ name: "默认目录", path: "D:\\Games\\Launcher\\.minecraft", is_current: true, available: true, version_count: 0 }]);
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  act(() => {
    vi.advanceTimersByTime(200);
  });
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("实例库卡片：整合包有新版本的标签", () => {
  it("实例页查到过有新版本：卡面顶行标出「有新版本」，实例库自己一次检查也不发", async () => {
    await known("樱花整合包", newer);
    await mount([modrinthPack("樱花整合包"), modrinthPack("没打开过的")]);
    expect(marks("樱花整合包")).toEqual([MODPACK_CARD_COPY.newerTag]);
    expect(marks("没打开过的")).toEqual([]);
    expect(callsOf(ipc, "check_modpack_update")).toEqual([]);
  });

  it("实例库开着时那次检查才回来（看完实例页马上返回）：标签随即弹出", async () => {
    await mount([modrinthPack("樱花整合包")]);
    expect(marks("樱花整合包")).toEqual([]);
    await known("樱花整合包", newer);
    expect(marks("樱花整合包")).toEqual([MODPACK_CARD_COPY.newerTag]);
    const slot = document.querySelector<HTMLElement>(`.${styles.markSlot}`);
    expect(slot?.style.transform).toContain("scale(0.6)");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(slot?.style.opacity).toBe("1");
  });

  it("没有结果、已是最新、当前版本查不到时都不标；损坏的实例即使查到过有新版本也不标；整页不发检查", async () => {
    await known("已是最新", upToDate);
    await known("查不到", { kind: "current_missing", checked_at_ms: NOW });
    await known("坏掉的", newer);
    await mount([
      modrinthPack("没打开过的"),
      modrinthPack("已是最新"),
      modrinthPack("查不到"),
      modrinthPack("坏掉的", { status: "broken", broken_reason: { kind: "missing_json" }, mc_version: null }),
    ]);
    for (const name of ["没打开过的", "已是最新", "查不到", "坏掉的"]) expect(marks(name)).toEqual([]);
    expect(callsOf(ipc, "check_modpack_update")).toEqual([]);
  });
});
