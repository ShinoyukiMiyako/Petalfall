// @vitest-environment jsdom
// @module-tag heavy-page
import { act } from "react";
import { beforeEach, expect, it, vi } from "vitest";
import { stubCanvas } from "../../../art/illustrations/test-canvas";
import type { InstanceDto } from "../../../ipc/instances";
import { mockInvoke, resetMocks } from "../../../ipc/mock";
import { OverlayRoot } from "../../../shell/overlay";
import { pickSaveFile } from "../../../shell/platform";
import { ShellProvider } from "../../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../../state/appearance";
import { LauncherProvider } from "../../../state/launcher";
import { render, stubMatchMedia, stubResizeObserver } from "../../../test/dom";
import type { IpcRecorder } from "../../../test/fake-bridge";
import { callsOf, instanceDto, resetRecorder, settle } from "../../../test/launcher";
import { ABOUT_COPY } from "../copy";
import SettingsPage from "../index";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../../ipc/bridge", async (orig) => (await import("../../../test/fake-bridge")).fakeBridge(await orig(), ipc));
vi.mock("../../../shell/platform", async (orig) => ({
  ...(await orig<typeof import("../../../shell/platform")>()),
  pickSaveFile: vi.fn(),
}));

const dest = "D:\\diagnostics.zip";
const picker = () => document.querySelector<HTMLButtonElement>(`[role="combobox"][aria-label="${ABOUT_COPY.diagnosticsScope}"]`);
const exportButton = () => [...document.querySelectorAll("button")].find((b) => b.textContent === ABOUT_COPY.exportDiagnostics);
const options = () => [...document.querySelectorAll<HTMLElement>('[role="option"]')].filter((o) => o.closest("[inert], [data-exiting]") === null);

beforeEach(() => {
  vi.useFakeTimers();
  resetMocks();
  resetRecorder(ipc);
  stubResizeObserver();
  stubMatchMedia(false);
  stubCanvas();
  vi.mocked(pickSaveFile).mockReset().mockResolvedValue(dest);
});

async function mount(instances: InstanceDto[]) {
  ipc.overrides.set("list_instances", () => instances);
  render(
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <LauncherProvider>
        <ShellProvider>
          <SettingsPage route={{ page: "settings", section: "about" }} />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>,
  );
  await act(async () => {
    await settle(20);
  });
}

async function click(control: HTMLElement | null | undefined) {
  if (!control) throw new Error("找不到诊断包控件");
  await act(async () => {
    control.click();
    await settle(20);
  });
}

// 即使已有当前实例，诊断信息也要手动选择才附带。用模拟后端认识的实例验证真实导出参数。
it(`${ABOUT_COPY.diagnosticsScope} · versionId = null → target.id → null`, async () => {
  const [current, target] = await mockInvoke<InstanceDto[]>("list_instances");
  await mockInvoke("update_config", { selectedVersion: current.id });
  await mount([current, target, instanceDto("pending", { activity: "installing" })]);
  expect(picker()?.textContent).toBe(ABOUT_COPY.launcherOnly);
  await click(picker());
  const targetLabel = ABOUT_COPY.includeInstance(target.id);
  expect(options().map((o) => o.textContent).sort()).toEqual([ABOUT_COPY.launcherOnly, ABOUT_COPY.includeInstance(current.id), targetLabel].sort());
  await click(options().find((o) => o.textContent === targetLabel));
  expect(picker()?.textContent).toBe(targetLabel);
  await click(exportButton());
  expect(pickSaveFile).toHaveBeenCalledWith(expect.objectContaining({ defaultPath: expect.stringContaining(`-diagnostics-${target.id}-`) }));
  expect(callsOf(ipc, "export_diagnostic_bundle")).toEqual([{ versionId: target.id, dest }]);

  await click(picker());
  await click(options().find((o) => o.textContent === ABOUT_COPY.launcherOnly));
  expect(picker()?.textContent).toBe(ABOUT_COPY.launcherOnly);
  await click(exportButton());
  expect(callsOf(ipc, "export_diagnostic_bundle")).toEqual([{ versionId: target.id, dest }, { versionId: null, dest }]);
});

// 没有可选实例时，原来的一键导出入口仍然可用。
it.each([
  { state: "empty", instances: [] },
  { state: "installing", instances: [instanceDto("pending", { activity: "installing" })] },
])("export_diagnostic_bundle: $state → versionId = null", async ({ instances }) => {
  await mount(instances);
  expect(picker()).toBeNull();
  await click(exportButton());
  expect(callsOf(ipc, "export_diagnostic_bundle")).toEqual([{ versionId: null, dest }]);
});
