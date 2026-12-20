// @vitest-environment jsdom
// @module-tag heavy-page

import { act } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { resetMocks } from "../../ipc/mock";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider, useNav } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider } from "../../state/launcher";
import { DEFAULT_UI_SHAPE, UiShapeProvider } from "../../state/ui-shape";
import { render, stubMatchMedia, stubResizeObserver, waitForFrames } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { resetRecorder } from "../../test/launcher";
import { RemoteImageProvider } from "../../ui/remote-image";
import ResourcesPage from "./index";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

function Harness({ initialTab }: { initialTab?: "screenshots" | "resourcepacks" | "shaders" }) {
  const { route } = useNav();
  const tab = route.page === "resources" ? route.tab : initialTab;
  return (
    <>
      <ResourcesPage route={{ page: "resources", tab }} />
      <OverlayRoot />
    </>
  );
}

function mountPage(initialTab?: "screenshots" | "resourcepacks" | "shaders") {
  return render(
    <AppearanceProvider initial={{ ...DEFAULT_APPEARANCE, reduceMotion: true, petals: false }}>
      <UiShapeProvider initial={DEFAULT_UI_SHAPE}>
        <RemoteImageProvider resolve={(url) => Promise.resolve(url)}>
          <LauncherProvider>
            <ShellProvider>
              <Harness initialTab={initialTab} />
            </ShellProvider>
          </LauncherProvider>
        </RemoteImageProvider>
      </UiShapeProvider>
    </AppearanceProvider>,
  );
}

function buttonWithText(label: string): HTMLButtonElement {
  const btn = [...document.querySelectorAll("button")].find((el) => !el.closest("[inert]") && el.textContent?.trim() === label);
  if (btn === undefined) throw new Error(`找不到按钮：${label}`);
  return btn;
}

describe("资源库主页面", () => {
  beforeEach(() => {
    stubMatchMedia(false);
    stubResizeObserver();
    stubCanvas();
    vi.stubGlobal(
      "IntersectionObserver",
      class {
        observe() {}
        unobserve() {}
        disconnect() {}
      },
    );
    resetMocks();
    resetRecorder(ipc);
  });

  it("默认显示跨实例截图时间轴与共用截图文件夹开关，并支持切换共用截图配置", async () => {
    mountPage("screenshots");
    await waitForFrames(() => {
      expect(document.querySelector("#resources-title")?.textContent).toBe("资源库");
      expect(document.body.textContent).toContain("隔离实例共用截图文件夹");
      expect(document.body.textContent).toContain("2026-12-18_19.30.00.png");
    });

    const toggle = document.querySelector<HTMLElement>('[role="switch"]');
    expect(toggle).not.toBeNull();
    expect(toggle!.getAttribute("aria-checked")).toBe("false");
    act(() => {
      toggle!.click();
    });
    await waitForFrames(() => {
      expect(toggle!.getAttribute("aria-checked")).toBe("true");
    });
    expect(ipc.calls.some((c) => c.cmd === "update_config")).toBe(true);
  });

  it("切换到资源包页签，列出共享池与各实例条目并支持管理挂载实例弹窗", async () => {
    mountPage("resourcepacks");
    await waitForFrames(() => {
      expect(document.body.textContent).toContain("Stay_True_1.21.zip");
      expect(document.body.textContent).toContain("已共享");
      expect(document.body.textContent).toContain("Faithful 32x.zip");
    });

    const manageBtn = buttonWithText("管理挂载…");
    act(() => {
      manageBtn.click();
    });
    await waitForFrames(() => {
      expect(document.querySelector('[role="dialog"]:not([inert])')).not.toBeNull();
      expect(document.body.textContent).toContain("挂载到实例");
    });

    const saveBtn = buttonWithText("保存挂载");
    act(() => {
      saveBtn.click();
    });
    await waitForFrames(() => {
      expect(document.querySelector('[role="dialog"]:not([inert])')).toBeNull();
    });
  });

  it("切换到光影页签，显示跨实例光影列表与转入共享池操作", async () => {
    mountPage("shaders");
    await waitForFrames(() => {
      expect(document.body.textContent).toContain("BSL_v8.2.09.zip");
      expect(document.body.textContent).toContain("ComplementaryReimagined_r5.3.zip");
    });

    const promoteBtn = buttonWithText("加入共享…");
    act(() => {
      promoteBtn.click();
    });
    await waitForFrames(() => {
      expect(document.querySelector('[role="dialog"]:not([inert])')).not.toBeNull();
      expect(document.body.textContent).toContain("加入共享池");
    });
  });
});
