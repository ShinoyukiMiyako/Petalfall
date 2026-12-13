// @vitest-environment jsdom
// 实例页「资源」标签：整页挂上实例详情，经替身 IPC 断言资源包的显示顺序、发给后端的加载顺序、光影只启用一个、
// 设置文件不在时的说明，以及拖进窗口的 .zip 交给添加命令。
import { act, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { TOAST_COPY } from "../../copy/flows";
import { GAME_EXIT_EVENT } from "../../ipc/launch";
import type { InstancePacksDto, ListedResourcePackDto, ListedShaderPackDto } from "../../ipc/packs";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider, useNav, type NavApi } from "../../shell/shell";
import { WindowPortProvider, browserWindowPort, type WindowDropEvent, type WindowPort } from "../../shell/window";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../state/launcher";
import { routeKey } from "../../state/route";
import { render, stubMatchMedia, stubResizeObserver } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, callsOf, emit, instanceDto, resetRecorder, settle } from "../../test/launcher";
import { MORE_MENU_LABEL } from "../../ui/MoreMenu";
import { RemoteImageProvider } from "../../ui/remote-image";
import { RESOURCES_COPY } from "./copy";
import InstancePage from "./index";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const ID = "樱花生存";

let nav: NavApi;
let launcher: LauncherApi;
let dropHandlers: ((event: WindowDropEvent) => void)[];
let port: WindowPort;
let packs: InstancePacksDto;

function Probe() {
  nav = useNav();
  launcher = useLauncher();
  return null;
}

function Routed() {
  const { route } = useNav();
  return route.page === "instance" ? <InstancePage key={routeKey(route)} route={route} /> : null;
}

function Providers({ children }: { children: ReactNode }) {
  return (
    <WindowPortProvider port={port}>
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
    </WindowPortProvider>
  );
}

const flush = () =>
  act(async () => {
    await settle(20);
  });

async function open() {
  render(
    <Providers>
      <Probe />
      <Routed />
    </Providers>,
  );
  await flush();
  act(() => nav.go({ page: "instance", id: ID, tab: "resources" }));
  await flush();
}

function resource(fileName: string, loadOrder: number | null): ListedResourcePackDto {
  return { file_name: fileName, is_dir: false, size_bytes: 1024, modified_at: null, description: null, icon: null, load_order: loadOrder };
}

function shader(fileName: string, active: boolean): ListedShaderPackDto {
  return { file_name: fileName, is_dir: false, size_bytes: 1024, modified_at: null, description: null, icon: null, active };
}

function list(label: string): HTMLElement {
  const found = document.querySelector<HTMLElement>(`ul[aria-label="${label}"]`);
  if (found === null) throw new Error(`没有列表 ${label}`);
  return found;
}

/** 列表里按显示顺序的行标题。 */
const rowNames = (label: string) => [...list(label).querySelectorAll(":scope > li")].map((li) => li.querySelector('[class*="title"]')?.textContent);

function control(name: string, root: ParentNode = document): HTMLElement {
  const found = [...root.querySelectorAll<HTMLElement>("button, [role='menuitem']")].find((el) => el.getAttribute("aria-label") === name || el.textContent === name);
  if (found === undefined) throw new Error(`找不到控件 ${name}`);
  return found;
}

function rowOf(label: string, fileName: string): HTMLElement {
  const row = [...list(label).querySelectorAll<HTMLElement>(":scope > li")].find((li) => li.querySelector('[class*="title"]')?.textContent === fileName);
  if (row === undefined) throw new Error(`${label} 里没有 ${fileName}`);
  return row;
}

async function click(el: HTMLElement) {
  act(() => el.click());
  await flush();
}

beforeEach(() => {
  vi.useFakeTimers();
  resetRecorder(ipc);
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
  dropHandlers = [];
  port = {
    ...browserWindowPort(),
    onDrop: async (handler) => {
      dropHandlers.push(handler);
      return () => {
        dropHandlers = dropHandlers.filter((h) => h !== handler);
      };
    },
  };
  bootOverrides(ipc, { instances: [instanceDto(ID, { loaders: [{ kind: "fabric", version: "0.16.10" }] })] });
  packs = {
    resource_packs: [resource("A.zip", 1), resource("B.zip", 2), resource("C.zip", null)],
    shader_packs: [shader("BSL.zip", true), shader("Complementary.zip", false)],
    resource_settings: true,
    shader_settings: true,
  };
  // 后端照写进去的设置重读：启用列表按加载顺序记位置，光影只留一个
  ipc.overrides.set("list_packs", () => structuredClone(packs));
  ipc.overrides.set("set_resource_packs", (args) => {
    const enabled = args.enabled as string[];
    packs.resource_packs = packs.resource_packs.map((p) => ({ ...p, load_order: enabled.includes(p.file_name) ? enabled.indexOf(p.file_name) + 1 : null }));
    return null;
  });
  ipc.overrides.set("select_shader", (args) => {
    packs.shader_packs = packs.shader_packs.map((p) => ({ ...p, active: p.file_name === args.fileName }));
    return null;
  });
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("资源包", () => {
  it("启用的按优先级在前、未启用的在后；启用一个排到最上面，上移后发给后端的是反过来的加载顺序", async () => {
    await open();
    expect(rowNames(RESOURCES_COPY.resourceTitle)).toEqual(["B.zip", "A.zip", "C.zip"]);

    await click(control(RESOURCES_COPY.toggleLabel("C.zip", false)));
    expect(callsOf(ipc, "set_resource_packs").at(-1)).toEqual({ id: ID, enabled: ["A.zip", "B.zip", "C.zip"] });
    expect(rowNames(RESOURCES_COPY.resourceTitle)).toEqual(["C.zip", "B.zip", "A.zip"]);

    await click(control(MORE_MENU_LABEL, rowOf(RESOURCES_COPY.resourceTitle, "A.zip")));
    await click(control(RESOURCES_COPY.moveUp));
    expect(callsOf(ipc, "set_resource_packs").at(-1)).toEqual({ id: ID, enabled: ["B.zip", "A.zip", "C.zip"] });
    expect(rowNames(RESOURCES_COPY.resourceTitle)).toEqual(["C.zip", "A.zip", "B.zip"]);

    await click(control(RESOURCES_COPY.toggleLabel("B.zip", true)));
    expect(callsOf(ipc, "set_resource_packs").at(-1)).toEqual({ id: ID, enabled: ["A.zip", "C.zip"] });
    expect(rowNames(RESOURCES_COPY.resourceTitle)).toEqual(["C.zip", "A.zip", "B.zip"]);
  });

  it("游戏还没写出 options.txt：开关带原因不可用，卡底写明要先启动一次", async () => {
    packs.resource_settings = false;
    await open();
    const toggle = control(RESOURCES_COPY.toggleLabel("C.zip", false));
    expect(toggle.getAttribute("aria-disabled")).toBe("true");
    await click(toggle);
    expect(callsOf(ipc, "set_resource_packs")).toEqual([]);
    expect(document.body.textContent).toContain(RESOURCES_COPY.resourceSettingsMissing);
  });

  it("共用工作目录的另一个实例退出游戏：列表照盘上重读，再启停时不拿旧列表盖掉游戏里的改动", async () => {
    bootOverrides(ipc, { instances: [instanceDto(ID, { loaders: [{ kind: "fabric", version: "0.16.10" }] }), instanceDto("创造")] });
    await open();
    expect(rowNames(RESOURCES_COPY.resourceTitle)).toEqual(["B.zip", "A.zip", "C.zip"]);

    // 「创造」那一局在游戏里启用了 C.zip，退出时写回两个实例共用的 options.txt
    packs.resource_packs = packs.resource_packs.map((p) => (p.file_name === "C.zip" ? { ...p, load_order: 3 } : p));
    await act(async () => {
      emit(GAME_EXIT_EVENT, { session_id: "launch-elsewhere", version_id: "创造", exit_code: 0, crashed: false, killed: false, duration_ms: 60_000 });
      await settle(20);
    });
    expect(rowNames(RESOURCES_COPY.resourceTitle)).toEqual(["C.zip", "B.zip", "A.zip"]);

    await click(control(RESOURCES_COPY.toggleLabel("A.zip", true)));
    expect(callsOf(ipc, "set_resource_packs").at(-1)).toEqual({ id: ID, enabled: ["B.zip", "C.zip"] });
  });
});

describe("光影", () => {
  it("同一时刻只启用一个：打开另一个即换过去，关掉当前的即关闭光影", async () => {
    await open();
    await click(control(RESOURCES_COPY.toggleLabel("Complementary.zip", false)));
    expect(callsOf(ipc, "select_shader").at(-1)).toEqual({ id: ID, fileName: "Complementary.zip" });
    expect(control(RESOURCES_COPY.toggleLabel("BSL.zip", false)).getAttribute("aria-checked")).toBe("false");

    await click(control(RESOURCES_COPY.toggleLabel("Complementary.zip", true)));
    expect(callsOf(ipc, "select_shader").at(-1)).toEqual({ id: ID, fileName: null });
  });
});

it("停在资源标签时拖进窗口的 .zip 交给添加命令，按结果给通知", async () => {
  ipc.overrides.set("add_local_packs", (args) => (args.paths as string[]).map((source) => ({ status: "ok", source, file_name: source.split("\\").at(-1), kind: "resource_pack" })));
  await open();
  await act(async () => {
    for (const handler of [...dropHandlers]) handler({ type: "drop", content: { kind: "files", paths: ["D:\\下载\\Faithful.zip", "D:\\下载\\notes.txt"] } });
    await settle(20);
  });
  expect(callsOf(ipc, "add_local_packs")).toEqual([{ id: ID, paths: ["D:\\下载\\Faithful.zip"] }]);
  expect(launcher.state.toasts.map((t) => [t.tone, t.title])).toContainEqual(["success", TOAST_COPY.packAdded("Faithful.zip")]);
});
