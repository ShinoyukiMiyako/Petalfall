// @vitest-environment jsdom
// @module-tag heavy-page
import { act, useState } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { TOAST_COPY } from "../../copy/flows";
import { DropHint } from "../../shell/DropHint";
import { useFileDrop } from "../../shell/file-drop";
import { browserWindowPort, type WindowDropEvent, type WindowPort } from "../../shell/window";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider } from "../../shell/shell";
import { LauncherProvider } from "../../state/launcher";
import { render, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, callsOf, instanceDto, resetRecorder, settle, startedStore } from "../../test/launcher";
import { PLACE_COPY } from "./place-copy";
import { PlaceFilesModal } from "./PlaceFilesModal";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const paths = ["D:/dl/alpha.jar", "D:/dl/beta.JAR"];
const vanilla = instanceDto("Vanilla");
const fabric = instanceDto("Fabric", { loaders: [{ kind: "fabric", version: "0.16.10" }] });
const forge = instanceDto("Forge", { loaders: [{ kind: "forge", version: "52.0.1" }] });
let view: Rendered | undefined;

beforeEach(() => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  stubResizeObserver();
});

afterEach(() => {
  view?.unmount();
  view = undefined;
});

async function mount(home: string, instances = [vanilla, fabric, forge]) {
  bootOverrides(ipc, { instances });
  ipc.overrides.set("add_local_mods", () => paths.map((source) => ({ status: "ok", source, file_name: source.substring(source.lastIndexOf("/") + 1) })));
  const store = await startedStore();
  const onClose = vi.fn();
  view = render(
    <LauncherProvider store={store}>
      <ShellProvider>
        <PlaceFilesModal home={home} request={{ kind: "mods", paths }} onClose={onClose} />
        <OverlayRoot />
      </ShellProvider>
    </LauncherProvider>,
  );
  await act(async () => await settle());
  return { store, onClose };
}

async function click(selector: string, label?: string) {
  const el = [...document.querySelectorAll<HTMLElement>(selector)].find((node) => label === undefined || node.textContent === label);
  if (el === undefined) throw new Error(`未找到 ${selector} ${label}`);
  await act(async () => {
    el.click();
    await settle();
  });
}

it("窗口没有页面接管时提示添加，松开后仅将 jar 文件交给实例选择器", async () => {
  bootOverrides(ipc, { instances: [fabric] });
  const events = new Set<(event: WindowDropEvent) => void>();
  const port: WindowPort = {
    ...browserWindowPort(),
    onDrop: async (handler) => {
      events.add(handler);
      return () => events.delete(handler);
    },
  };
  const rejectJars = vi.fn();
  function DropTarget() {
    const [jars, placeJars] = useState<string[]>([]);
    const { hint } = useFileDrop(port, {
      blocked: () => false,
      canPlaceJars: () => true,
      placeJars,
      go: vi.fn(),
      openFiles: vi.fn(),
      rejectUnsupported: vi.fn(),
      rejectJars,
      rejectLockedJars: vi.fn(),
      skipJars: vi.fn(),
      openAuthServer: vi.fn(),
      reportError: vi.fn(),
    });
    return (
      <>
        <DropHint hint={hint} />
        {jars.length > 0 && <PlaceFilesModal request={{ kind: "mods", paths: jars }} home={fabric.id} onClose={() => placeJars([])} />}
      </>
    );
  }
  view = render(
    <LauncherProvider>
      <ShellProvider>
        <DropTarget />
        <OverlayRoot />
      </ShellProvider>
    </LauncherProvider>,
  );
  await act(async () => await settle());
  const fire = (type: "enter" | "drop") => act(() => {
    for (const handler of events) handler({ type, content: { kind: "files", paths: [paths[0], "skip.txt", paths[1]] } });
  });
  fire("enter");
  expect(document.querySelector('[role="status"][data-hint="mods"]')).not.toBeNull();
  fire("drop");
  const list = document.querySelector('[role="dialog"]')?.textContent;
  expect(list).toContain("alpha.jar");
  expect(list).toContain("beta.JAR");
  expect(list).not.toContain("skip.txt");
  expect(rejectJars).not.toHaveBeenCalled();
});

it("当前实例有加载器时优先选中，确认后按拖入顺序添加、刷新实例并通知", async () => {
  const { store, onClose } = await mount(forge.id);
  expect(document.querySelector('[role="combobox"]')?.textContent).toContain(forge.id);
  const dialog = document.querySelector('[role="dialog"]');
  expect(dialog?.textContent).toContain("alpha.jar");
  expect(dialog?.textContent).toContain("beta.JAR");
  const before = callsOf(ipc, "list_instances").length;
  await click("button", PLACE_COPY.add);
  expect(callsOf(ipc, "add_local_mods")).toEqual([{ versionId: forge.id, paths }]);
  expect(callsOf(ipc, "list_instances")).toHaveLength(before + 1);
  expect(store.getState().toasts).toContainEqual(expect.objectContaining({ tone: "success", title: TOAST_COPY.modsAdded(2) }));
  expect(onClose).toHaveBeenCalledTimes(1);
});

it("原版默认改选第一个带加载器的实例，可切换目标", async () => {
  await mount(vanilla.id);
  expect(document.querySelector('[role="combobox"]')?.textContent).toContain(fabric.id);
  await click('[role="combobox"]');
  const options = [...document.querySelectorAll<HTMLElement>('[role="option"]')];
  expect(options).toHaveLength(2);
  expect(options[1].textContent).toContain(forge.id);
  act(() => options[1].click());
  await click("button", PLACE_COPY.add);
  expect(callsOf(ipc, "add_local_mods")).toEqual([{ versionId: forge.id, paths }]);
});

it("没有加载器实例时保留文件列表，只能取消", async () => {
  const { onClose } = await mount(vanilla.id, [vanilla]);
  const dialog = document.querySelector('[role="dialog"]');
  expect(dialog?.textContent).toContain(PLACE_COPY.noModTargets);
  expect(dialog?.textContent).toContain("alpha.jar");
  expect(document.querySelector('[role="combobox"]')).toBeNull();
  await click("button", PLACE_COPY.cancel);
  expect(onClose).toHaveBeenCalledTimes(1);
  expect(callsOf(ipc, "add_local_mods")).toEqual([]);
});
