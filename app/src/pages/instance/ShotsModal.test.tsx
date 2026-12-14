// @vitest-environment jsdom
// @module-tag heavy-page
// 截图窗口的键盘与焦点：大图的左右方向键只在查看区上生效，打开大图时焦点落在查看区上。
import { MotionGlobalConfig } from "framer-motion";
import { act, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import type { ScreenshotDto } from "../../ipc/screenshots";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider } from "../../state/launcher";
import { resources } from "../../state/resource";
import { keydown, render, stubMatchMedia, stubResizeObserver } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, instanceDto, resetRecorder, settle } from "../../test/launcher";
import { RemoteImageProvider } from "../../ui/remote-image";
import { ShotsModal, type ShotsModalStart } from "./ShotsModal";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const ID = "樱花生存";
const NOW = new Date(2026, 11, 14, 21, 40, 0).getTime();
const MINUTE = 60_000;

let shots: ScreenshotDto[];

/** 同一天里每分钟一张，新的在前。 */
function seed(count: number): ScreenshotDto[] {
  return Array.from({ length: count }, (_, i) => ({
    file_name: `shot-${i}.png`,
    size_bytes: 2_000_000,
    taken_at: NOW - i * MINUTE,
    key: String(i).padStart(40, "0"),
    width: 1920,
    height: 1080,
  }));
}

function Providers({ children }: { children: ReactNode }) {
  return (
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <LauncherProvider>
        <ShellProvider>
          <RemoteImageProvider resolve={(url) => Promise.resolve(url)}>
            {children}
            <OverlayRoot />
          </RemoteImageProvider>
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>
  );
}

const flush = () =>
  act(async () => {
    await settle(20);
  });

async function openModal(start: ShotsModalStart) {
  render(
    <Providers>
      <ShotsModal instanceId={ID} queryId={ID} start={start} open onClose={() => undefined} />
    </Providers>,
  );
  await flush();
}

function dialog(): HTMLElement {
  const el = document.querySelector<HTMLElement>('[role="dialog"]');
  if (el === null) throw new Error("没有打开的对话框");
  return el;
}

/** 大图的副标题：「第几张 / 共几张 · 尺寸 · 大小」。 */
function subtitle(): string {
  const id = dialog().getAttribute("aria-describedby");
  const el = id === null ? null : document.getElementById(id);
  if (el === null || el.textContent === null) throw new Error("弹窗没有副标题");
  return el.textContent;
}

function button(text: string): HTMLButtonElement {
  const found = [...dialog().querySelectorAll<HTMLButtonElement>("button")].find((b) => b.getAttribute("aria-label") === text || b.textContent?.trim() === text);
  if (found === undefined) throw new Error(`弹窗里没有按钮「${text}」`);
  return found;
}

function focused(): HTMLElement {
  const el = document.activeElement;
  if (!(el instanceof HTMLElement)) throw new Error("焦点不在 HTML 元素上");
  return el;
}

beforeEach(() => {
  MotionGlobalConfig.skipAnimations = true;
  vi.useFakeTimers({ now: NOW });
  resetRecorder(ipc);
  resources.clear();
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
  shots = seed(3);
  bootOverrides(ipc, { instances: [instanceDto(ID)] });
  ipc.overrides.set("list_screenshots", () => shots.map((s) => ({ ...s })));
});

afterEach(() => {
  MotionGlobalConfig.skipAnimations = false;
  resources.clear();
  vi.unstubAllGlobals();
});

describe("截图窗口：大图", () => {
  it("打开大图时焦点落在查看区上，左右方向键在这里前后翻；焦点在底栏按钮上或带修饰键时不翻", async () => {
    await openModal({ kind: "view", fileName: "shot-1.png" });
    expect(subtitle()).toMatch(/^2 \/ 3 · /);
    const viewer = focused();
    expect(viewer).not.toBe(dialog());
    expect(dialog().contains(viewer)).toBe(true);

    keydown(viewer, "ArrowRight");
    await flush();
    expect(subtitle()).toMatch(/^3 \/ 3 · /);
    // 翻页不重挂查看区，焦点还在原处，接着按还能翻
    expect(focused()).toBe(viewer);

    keydown(button("打开所在文件夹"), "ArrowLeft");
    await flush();
    expect(subtitle()).toMatch(/^3 \/ 3 · /);

    keydown(viewer, "ArrowLeft", { altKey: true });
    await flush();
    expect(subtitle()).toMatch(/^3 \/ 3 · /);

    keydown(viewer, "ArrowLeft");
    await flush();
    expect(subtitle()).toMatch(/^2 \/ 3 · /);
  });
});
