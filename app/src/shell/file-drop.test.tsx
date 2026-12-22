// @vitest-environment jsdom
// @module-tag heavy-page
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TOAST_COPY } from "../copy/flows";
import { DROP_COPY, LOCAL_FILE_COPY, SHELL_ACTION_ERROR } from "../copy/shell";
import type { LocalFileDto } from "../ipc/local-files";
import { LauncherProvider, useLauncher, type LauncherApi } from "../state/launcher";
import { render, stubResizeObserver, type Rendered } from "../test/dom";
import type { IpcRecorder } from "../test/fake-bridge";
import { bootOverrides, instanceDto, resetRecorder, settle } from "../test/launcher";
import { DropHint } from "./DropHint";
import { fileExtension, importableFiles, isFileOfKind } from "./file-drop";
import { OverlayRoot } from "./overlay";
import { ShellProvider, useNav, useShell, type NavApi, type ShellApi } from "./shell";
import { WindowPortProvider, browserWindowPort, type WindowDropEvent, type WindowPort } from "./window";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

let view: Rendered | undefined;
let nav: NavApi;
let shell: ShellApi;
let launcher: LauncherApi;
let dropHandlers: ((event: WindowDropEvent) => void)[];
let port: WindowPort;

function Probe() {
  nav = useNav();
  shell = useShell();
  launcher = useLauncher();
  return <DropHint hint={shell.fileDropHint} />;
}

async function mount() {
  view = render(
    <WindowPortProvider port={port}>
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    </WindowPortProvider>,
  );
  await act(async () => {
    await settle();
  });
}

/** 模拟系统的一次拖放事件。 */
const fire = (event: WindowDropEvent) =>
  act(() => {
    for (const handler of [...dropHandlers]) handler(event);
  });

/** 松开文件，并等外壳按内容认完种类、分流完。 */
const drop = (paths: string[]) =>
  act(async () => {
    for (const handler of [...dropHandlers]) handler({ type: "drop", content: { kind: "files", paths } });
    await settle();
  });

const hintText = () => document.querySelector('[role="status"][data-hint]')?.textContent;

const PACK = "D:\\Downloads\\All the Mods 10.mrpack";
const CF_PACK = "C:\\Users\\a\\Desktop\\RLCraft.ZIP";
const JAR = "D:\\Downloads\\sodium.jar";
const JAR_B = "D:\\Downloads\\Lithium.JAR";

beforeEach(() => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  stubResizeObserver();
  bootOverrides(ipc);
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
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
});
afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.useRealTimers();
});

describe("文件种类判定", () => {
  it("扩展名取最后一段文件名的最后一个点之后，不分大小写；没有扩展名或以点开头为空", () => {
    expect(fileExtension(PACK)).toBe("mrpack");
    expect(fileExtension(CF_PACK)).toBe("zip");
    expect(fileExtension("/home/a/pack.tar.gz")).toBe("gz");
    expect(fileExtension("D:\\a.b\\README")).toBe("");
    expect(fileExtension("D:\\packs\\.zip")).toBe("");
  });

  it("按内容分流的只有 .mrpack 与 .zip；一次拖进多个文件按原顺序全部留下", () => {
    expect(isFileOfKind(PACK, "modpack")).toBe(true);
    expect(isFileOfKind(CF_PACK, "modpack")).toBe(true);
    expect(isFileOfKind("D:\\mods\\sodium.jar", "modpack")).toBe(false);
    expect(importableFiles(["D:\\a.png", CF_PACK, PACK])).toEqual([CF_PACK, PACK]);
    expect(importableFiles(["D:\\a.png", "D:\\b.jar"])).toEqual([]);
    expect(importableFiles([])).toEqual([]);
  });
});

describe("窗口级拖放：外壳自己处理", () => {
  it("拖进 .mrpack 显示不预设种类的放置提示；松开后不问后端，导航到发现页并带上文件路径，提示收起", async () => {
    await mount();
    expect(dropHandlers).toHaveLength(1);
    fire({ type: "enter", content: { kind: "files", paths: [PACK] } });
    expect(shell.fileDropHint).toBe("import");
    expect(hintText()).toBe(DROP_COPY.importHint);
    await drop(["D:\\notes.txt", PACK]);
    expect(nav.route).toEqual({ page: "discover", importFile: PACK });
    expect(ipc.calls.some((c) => c.cmd === "identify_local_file")).toBe(false);
    expect(shell.fileDropHint).toBeNull();
    expect(nav.canBack).toBe(true);
  });

  it("拖出窗口：提示收起，不导航", async () => {
    await mount();
    fire({ type: "enter", content: { kind: "files", paths: [CF_PACK] } });
    fire({ type: "leave" });
    expect(shell.fileDropHint).toBeNull();
    expect(nav.route).toEqual({ page: "home" });
  });

  it("拖进的不是整合包：不显示提示；松开后不导航，弹一条只认哪两种文件的提醒", async () => {
    await mount();
    fire({ type: "enter", content: { kind: "files", paths: ["D:\\shots\\sakura.png"] } });
    expect(shell.fileDropHint).toBeNull();
    fire({ type: "drop", content: { kind: "files", paths: ["D:\\shots\\sakura.png"] } });
    expect(nav.route).toEqual({ page: "home" });
    expect(launcher.state.toasts.map((t) => [t.tone, t.title, t.body])).toEqual([["warning", DROP_COPY.notImportable.title, DROP_COPY.notImportable.body]]);
  });

  it.each([
    ["选中的实例带加载器：放进它，不是列表里的第一个", "Forge", "Forge"],
    ["选中的是原版：放进第一个带加载器的", "Vanilla", "Fabric"],
  ])("没有页面收 .jar 时拖进 .jar：提示添加 Mod，松开后导航到实例页。%s", async (_, selected, target) => {
    bootOverrides(ipc, {
      instances: [
        instanceDto("Vanilla"),
        instanceDto("Fabric", { loaders: [{ kind: "fabric", version: "0.16.10" }] }),
        instanceDto("Forge", { loaders: [{ kind: "forge", version: "52.0.1" }] }),
      ],
    });
    await mount();
    await act(async () => {
      await launcher.actions.selectInstance(selected);
      await settle();
    });
    fire({ type: "enter", content: { kind: "files", paths: [JAR] } });
    expect(shell.fileDropHint).toBe("mods");
    fire({ type: "drop", content: { kind: "files", paths: [JAR, JAR_B] } });
    expect(nav.route).toEqual({
      page: "instance",
      id: target,
      tab: "mods",
      place: { kind: "mods", paths: [JAR, JAR_B] },
    });
    expect(launcher.state.toasts).toEqual([]);
  });

  it("没有页面收 .jar 时 .jar 和整合包一起拖进来：照常导入整合包，写明有几个 .jar 没有添加", async () => {
    await mount();
    fire({ type: "enter", content: { kind: "files", paths: [JAR, PACK] } });
    expect(shell.fileDropHint).toBe("import");
    await drop([JAR, PACK, JAR_B]);
    expect(nav.route).toEqual({ page: "discover", importFile: PACK });
    expect(launcher.state.toasts.map((t) => [t.tone, t.title, t.body])).toEqual([["warning", DROP_COPY.jarsSkipped(2), DROP_COPY.jarsSkippedBody]]);
  });

  it("没有页面收 .jar 时 .jar 和资源包一起拖进来：资源包照常问放进哪个实例，写明 .jar 没有添加", async () => {
    ipc.overrides.set("identify_local_file", () => ({ kind: "resource_pack", folder: null }));
    await mount();
    await drop([JAR, "D:\\Downloads\\Faithful.zip"]);
    expect(nav.route).toMatchObject({ page: "instance", tab: "resources", place: { kind: "packs", files: [{ path: "D:\\Downloads\\Faithful.zip", kind: "resource_pack" }] } });
    expect(launcher.state.toasts.map((t) => [t.tone, t.title, t.body])).toEqual([["warning", DROP_COPY.jarsSkipped(1), DROP_COPY.jarsSkippedBody]]);
  });

  it("有浮层打开时外壳不处理：不提示、不导航、不提醒", async () => {
    await mount();
    act(() => shell.openPalette());
    fire({ type: "enter", content: { kind: "files", paths: [PACK] } });
    expect(shell.fileDropHint).toBeNull();
    fire({ type: "drop", content: { kind: "files", paths: [PACK] } });
    expect(nav.route).toEqual({ page: "home" });
    expect(launcher.state.toasts).toEqual([]);
  });

  it("首次启动向导期间外壳不处理", async () => {
    bootOverrides(ipc, { firstRun: true });
    await mount();
    expect(launcher.state.firstRun).toBe(true);
    fire({ type: "enter", content: { kind: "files", paths: [PACK] } });
    fire({ type: "drop", content: { kind: "files", paths: [PACK] } });
    expect(shell.fileDropHint).toBeNull();
    expect(nav.route).toEqual({ page: "home" });
  });
});

describe("窗口级拖放：外置登录服务器链接", () => {
  const SERVER = "https://littleskin.cn/api/yggdrasil";
  const link = { kind: "auth_server", url: SERVER } as const;

  it("拖进链接显示「松开以添加外置登录服务器」；松开后打开外置登录弹窗并带上地址，提示收起，不导航", async () => {
    await mount();
    fire({ type: "enter", content: link });
    expect(shell.fileDropHint).toBe("auth_server");
    expect(hintText()).toBe(DROP_COPY.authServerHint);
    await act(async () => {
      for (const handler of [...dropHandlers]) handler({ type: "drop", content: link });
      await settle();
    });
    expect(shell.fileDropHint).toBeNull();
    expect(launcher.state.login).toEqual({ kind: "authlib", intent: { kind: "manual" }, prefill: null, dropped: SERVER });
    expect(nav.route).toEqual({ page: "home" });
  });

  it("拖出窗口：提示收起，不打开弹窗", async () => {
    await mount();
    fire({ type: "enter", content: link });
    fire({ type: "leave" });
    expect(shell.fileDropHint).toBeNull();
    expect(launcher.state.login).toBeNull();
  });

  it("有浮层打开或在首次启动向导里：不提示，松开也不打开弹窗", async () => {
    await mount();
    act(() => shell.openPalette());
    fire({ type: "enter", content: link });
    expect(shell.fileDropHint).toBeNull();
    fire({ type: "drop", content: link });
    expect(launcher.state.login).toBeNull();
    view?.unmount();

    bootOverrides(ipc, { firstRun: true });
    await mount();
    fire({ type: "enter", content: link });
    fire({ type: "drop", content: link });
    expect(shell.fileDropHint).toBeNull();
    expect(launcher.state.login).toBeNull();
  });

  it("登记了接收方（导入弹窗的投放区）：链接不交给它，外壳也不处理", async () => {
    await mount();
    const target = { onEnter: vi.fn(), onLeave: vi.fn(), onDrop: vi.fn() };
    act(() => void shell.registerFileDrop(target));
    fire({ type: "enter", content: link });
    fire({ type: "drop", content: link });
    expect(target.onEnter).not.toHaveBeenCalled();
    expect(target.onDrop).not.toHaveBeenCalled();
    expect(shell.fileDropHint).toBeNull();
    expect(launcher.state.login).toBeNull();
  });
});

describe("窗口级拖放：平台整合包链接", () => {
  const PACK_URL = "https://modrinth.com/modpack/fabulously-optimized/version/5.0.0#petalfall-pack=0123456789abcdef0123456789abcdef";
  const link = { kind: "pack_link", url: PACK_URL } as const;

  it("拖进链接显示「松开以订阅整合包」；松开后导航到实例库并预填订阅链接，提示收起", async () => {
    await mount();
    fire({ type: "enter", content: link });
    expect(shell.fileDropHint).toBe("pack_link");
    expect(hintText()).toBe(DROP_COPY.packLinkHint);
    fire({ type: "drop", content: link });
    expect(shell.fileDropHint).toBeNull();
    expect(nav.route).toEqual({ page: "library", subscribe: PACK_URL });
    expect(nav.canBack).toBe(true);
  });

  it("拖入带 #petalfall-key= 的自托管签名整合包链接（含 http）同样提示订阅并路由至实例库分流", async () => {
    const signedUrl = "http://192.168.1.25:8080/manifest.json#petalfall-key=RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
    const signedLink = { kind: "pack_link", url: signedUrl } as const;
    await mount();
    fire({ type: "enter", content: signedLink });
    expect(shell.fileDropHint).toBe("pack_link");
    expect(hintText()).toBe(DROP_COPY.packLinkHint);
    fire({ type: "drop", content: signedLink });
    expect(shell.fileDropHint).toBeNull();
    expect(nav.route).toEqual({ page: "library", subscribe: signedUrl });
  });

  it("拖出窗口：提示收起，不导航", async () => {
    await mount();
    fire({ type: "enter", content: link });
    fire({ type: "leave" });
    expect(shell.fileDropHint).toBeNull();
    expect(nav.route).toEqual({ page: "home" });
  });

  it("有浮层打开或在首次启动向导里：不提示，松开也不导航", async () => {
    await mount();
    act(() => shell.openPalette());
    fire({ type: "enter", content: link });
    expect(shell.fileDropHint).toBeNull();
    fire({ type: "drop", content: link });
    expect(nav.route).toEqual({ page: "home" });
    view?.unmount();

    bootOverrides(ipc, { firstRun: true });
    await mount();
    fire({ type: "enter", content: link });
    fire({ type: "drop", content: link });
    expect(shell.fileDropHint).toBeNull();
    expect(nav.route).toEqual({ page: "home" });
  });

  it("登记了独占接收方（导入弹窗的投放区）：链接不交给它，外壳也不导航", async () => {
    await mount();
    const target = { onEnter: vi.fn(), onLeave: vi.fn(), onDrop: vi.fn() };
    act(() => void shell.registerFileDrop(target));
    fire({ type: "enter", content: link });
    fire({ type: "drop", content: link });
    expect(target.onEnter).not.toHaveBeenCalled();
    expect(target.onDrop).not.toHaveBeenCalled();
    expect(shell.fileDropHint).toBeNull();
    expect(nav.route).toEqual({ page: "home" });
  });
});

describe("窗口级拖放：登记了接收方", () => {
  it("最后登记的接收方独占全部事件，外壳不提示也不导航；注销后外壳恢复处理", async () => {
    await mount();
    const outer = { onEnter: vi.fn(), onLeave: vi.fn(), onDrop: vi.fn() };
    const inner = { onEnter: vi.fn(), onLeave: vi.fn(), onDrop: vi.fn() };
    let offOuter = () => {};
    let offInner = () => {};
    act(() => {
      offOuter = shell.registerFileDrop(outer);
      offInner = shell.registerFileDrop(inner);
    });
    fire({ type: "enter", content: { kind: "files", paths: [PACK] } });
    fire({ type: "leave" });
    fire({ type: "drop", content: { kind: "files", paths: ["D:\\a.jar", PACK] } });
    expect(inner.onEnter.mock.calls).toEqual([[[PACK]]]);
    expect(inner.onLeave).toHaveBeenCalledTimes(1);
    expect(inner.onDrop.mock.calls).toEqual([[["D:\\a.jar", PACK]]]);
    expect(outer.onEnter).not.toHaveBeenCalled();
    expect(outer.onDrop).not.toHaveBeenCalled();
    expect(shell.fileDropHint).toBeNull();
    expect(nav.route).toEqual({ page: "home" });

    act(() => offInner());
    fire({ type: "drop", content: { kind: "files", paths: [PACK] } });
    expect(outer.onDrop.mock.calls).toEqual([[[PACK]]]);
    act(() => offOuter());
    await drop([PACK]);
    expect(nav.route).toEqual({ page: "discover", importFile: PACK });
  });

  it("接收方没给 onEnter / onLeave 时只收松开", async () => {
    await mount();
    const onDrop = vi.fn();
    act(() => void shell.registerFileDrop({ onDrop }));
    fire({ type: "enter", content: { kind: "files", paths: [PACK] } });
    fire({ type: "leave" });
    fire({ type: "drop", content: { kind: "files", paths: [PACK] } });
    expect(onDrop).toHaveBeenCalledTimes(1);
  });
});

describe("窗口级拖放：页面收 .jar", () => {
  const jarTarget = (reason?: string) => ({ lockReason: vi.fn(() => reason), onDrop: vi.fn() });
  const toastsNow = () => launcher.state.toasts.map((t) => [t.tone, t.title, t.body]);

  it("拖进 .jar 提示松开以添加；松开只把 .jar 按原顺序交给页面，不导航也不提醒", async () => {
    await mount();
    const target = jarTarget();
    act(() => void shell.registerJarDrop(target));
    fire({ type: "enter", content: { kind: "files", paths: ["D:\\notes.txt", JAR] } });
    expect(shell.fileDropHint).toBe("mods");
    expect(hintText()).toBe(DROP_COPY.modsHint);
    fire({ type: "drop", content: { kind: "files", paths: [JAR, "D:\\notes.txt", JAR_B] } });
    expect(shell.fileDropHint).toBeNull();
    expect(target.onDrop.mock.calls).toEqual([[[JAR, JAR_B]]]);
    expect(nav.route).toEqual({ page: "home" });
    expect(toastsNow()).toEqual([]);
  });

  it("页面此刻收不了：不提示「松开以添加」，松开不交给页面，写明这条原因", async () => {
    await mount();
    const target = jarTarget("游戏正在运行，Mod 文件被占用");
    act(() => void shell.registerJarDrop(target));
    fire({ type: "enter", content: { kind: "files", paths: [JAR] } });
    expect(shell.fileDropHint).toBeNull();
    fire({ type: "drop", content: { kind: "files", paths: [JAR] } });
    expect(target.onDrop).not.toHaveBeenCalled();
    expect(toastsNow()).toEqual([["warning", DROP_COPY.modsLocked, "游戏正在运行，Mod 文件被占用"]]);
  });

  it("页面只收 .jar：整合包照常导入，别的文件照常提醒，服务器链接照常打开弹窗", async () => {
    await mount();
    const target = jarTarget();
    act(() => void shell.registerJarDrop(target));

    fire({ type: "enter", content: { kind: "files", paths: [PACK] } });
    expect(shell.fileDropHint).toBe("import");
    await drop([PACK]);
    expect(nav.route).toEqual({ page: "discover", importFile: PACK });

    fire({ type: "drop", content: { kind: "files", paths: ["D:\\notes.txt"] } });
    expect(toastsNow()).toEqual([["warning", DROP_COPY.notImportable.title, DROP_COPY.notImportable.body]]);

    await act(async () => {
      for (const handler of [...dropHandlers]) handler({ type: "drop", content: { kind: "auth_server", url: "https://littleskin.cn/api/yggdrasil" } });
      await settle();
    });
    expect(launcher.state.login).toMatchObject({ kind: "authlib", dropped: "https://littleskin.cn/api/yggdrasil" });
    expect(target.onDrop).not.toHaveBeenCalled();

    const packUrl = "https://www.curseforge.com/minecraft/modpacks/rlcraft/files/5512345";
    fire({ type: "enter", content: { kind: "pack_link", url: packUrl } });
    expect(shell.fileDropHint).toBe("pack_link");
    fire({ type: "drop", content: { kind: "pack_link", url: packUrl } });
    expect(nav.route).toEqual({ page: "library", subscribe: packUrl });
    expect(target.onDrop).not.toHaveBeenCalled();
  });

  it(".jar 和整合包一起拖到收 .jar 的页面：提示添加 Mod；松开后 .jar 交给页面，整合包照常导入", async () => {
    await mount();
    const target = jarTarget();
    act(() => void shell.registerJarDrop(target));
    fire({ type: "enter", content: { kind: "files", paths: [PACK, JAR] } });
    expect(shell.fileDropHint).toBe("mods");
    await drop([PACK, JAR]);
    expect(target.onDrop.mock.calls).toEqual([[[JAR]]]);
    expect(nav.route).toEqual({ page: "discover", importFile: PACK });
    expect(toastsNow()).toEqual([]);
  });

  it(".jar 和整合包一起拖到此刻收不了 .jar 的页面：按整合包提示导入；松开写明 .jar 为什么没加，整合包照常导入", async () => {
    await mount();
    const target = jarTarget("游戏正在运行，Mod 文件被占用");
    act(() => void shell.registerJarDrop(target));
    fire({ type: "enter", content: { kind: "files", paths: [JAR, PACK] } });
    expect(shell.fileDropHint).toBe("import");
    expect(hintText()).toBe(DROP_COPY.importHint);
    await drop([JAR, PACK]);
    expect(shell.fileDropHint).toBeNull();
    expect(target.onDrop).not.toHaveBeenCalled();
    expect(toastsNow()).toEqual([["warning", DROP_COPY.modsLocked, "游戏正在运行，Mod 文件被占用"]]);
    expect(nav.route).toEqual({ page: "discover", importFile: PACK });
  });

  it("有浮层打开或在首次启动向导里：不提示，松开也不交给页面", async () => {
    await mount();
    const target = jarTarget();
    act(() => void shell.registerJarDrop(target));
    act(() => shell.openPalette());
    fire({ type: "enter", content: { kind: "files", paths: [JAR] } });
    expect(shell.fileDropHint).toBeNull();
    fire({ type: "drop", content: { kind: "files", paths: [JAR] } });
    expect(target.onDrop).not.toHaveBeenCalled();
    expect(toastsNow()).toEqual([]);
    view?.unmount();

    bootOverrides(ipc, { firstRun: true });
    await mount();
    const wizard = jarTarget();
    act(() => void shell.registerJarDrop(wizard));
    fire({ type: "enter", content: { kind: "files", paths: [JAR] } });
    fire({ type: "drop", content: { kind: "files", paths: [JAR] } });
    expect(shell.fileDropHint).toBeNull();
    expect(wizard.onDrop).not.toHaveBeenCalled();
  });

  it("导入弹窗这类独占的接收方排在页面前面：文件交给它，页面收不到", async () => {
    await mount();
    const target = jarTarget();
    const exclusive = { onDrop: vi.fn() };
    act(() => {
      shell.registerJarDrop(target);
      shell.registerFileDrop(exclusive);
    });
    fire({ type: "drop", content: { kind: "files", paths: [JAR] } });
    expect(exclusive.onDrop.mock.calls).toEqual([[[JAR]]]);
    expect(target.onDrop).not.toHaveBeenCalled();
  });

  it("最后登记的页面收；注销后交回前一个，全部注销后回到外壳的说明", async () => {
    await mount();
    const outer = jarTarget();
    const inner = jarTarget();
    let offOuter = () => {};
    let offInner = () => {};
    act(() => {
      offOuter = shell.registerJarDrop(outer);
      offInner = shell.registerJarDrop(inner);
    });
    fire({ type: "drop", content: { kind: "files", paths: [JAR] } });
    expect(inner.onDrop).toHaveBeenCalledTimes(1);
    expect(outer.onDrop).not.toHaveBeenCalled();

    act(() => offInner());
    fire({ type: "drop", content: { kind: "files", paths: [JAR] } });
    expect(outer.onDrop).toHaveBeenCalledTimes(1);

    act(() => offOuter());
    fire({ type: "drop", content: { kind: "files", paths: [JAR] } });
    expect(inner.onDrop).toHaveBeenCalledTimes(1);
    expect(outer.onDrop).toHaveBeenCalledTimes(1);
    expect(nav.route).toEqual({
      page: "instance",
      id: expect.any(String),
      tab: "mods",
      place: { kind: "mods", paths: [JAR] },
    });
  });
});

describe("窗口级拖放：资源页收资源包与光影", () => {
  const RES = "D:\\Downloads\\Faithful 32x.zip";
  const SHADER = "D:\\Downloads\\Complementary.zip";
  const WRAPPED = "D:\\Downloads\\Wrapped.zip";
  const WORLD = "D:\\Downloads\\Skyblock.zip";
  const KINDS: Record<string, LocalFileDto> = {
    [RES]: { kind: "resource_pack", folder: null },
    [SHADER]: { kind: "shader", folder: null },
    [WRAPPED]: { kind: "resource_pack", folder: "Faithful 32x" },
    [WORLD]: { kind: "world", folder: null },
  };
  const packTarget = (reason?: string) => ({ lockReason: vi.fn(() => reason), onDrop: vi.fn() });
  const toastsNow = () => launcher.state.toasts.map((t) => [t.tone, t.title, t.body]);

  beforeEach(() => {
    ipc.overrides.set("identify_local_file", (args) => KINDS[args.path as string]);
  });

  it("认出的资源包与光影直接交给资源页，不问放进哪个实例；包在下一层文件夹里的写明原因；此刻收不了时按导入提示，松开只说明原因", async () => {
    await mount();
    const target = packTarget();
    const off = { current: () => {} };
    act(() => void (off.current = shell.registerPackDrop(target)));
    fire({ type: "enter", content: { kind: "files", paths: [RES, "D:\\notes.txt"] } });
    expect(shell.fileDropHint).toBe("packs");
    expect(hintText()).toBe(DROP_COPY.packsHint);
    await drop([RES, "D:\\notes.txt", WRAPPED, SHADER]);
    expect(target.onDrop.mock.calls).toEqual([[[RES, SHADER]]]);
    expect(nav.route).toEqual({ page: "home" });
    expect(toastsNow()).toEqual([["warning", DROP_COPY.refusedOne("Wrapped.zip"), LOCAL_FILE_COPY.wrappedResourcePackToast("Faithful 32x")]]);
    act(() => off.current());

    const locked = packTarget("游戏正在运行");
    act(() => void shell.registerPackDrop(locked));
    fire({ type: "enter", content: { kind: "files", paths: [RES] } });
    expect(shell.fileDropHint).toBe("import");
    await drop([RES]);
    expect(locked.onDrop).not.toHaveBeenCalled();
    expect(toastsNow().at(-1)).toEqual(["warning", DROP_COPY.packsLocked, "游戏正在运行"]);
  });

  it("资源页此刻收不了：拖动经过时不提示添加，.zip 单独拖或与 .mrpack 一起拖都提示「松开以导入」；松开后存档照常分流", async () => {
    await mount();
    const locked = packTarget("正在安装");
    act(() => void shell.registerPackDrop(locked));
    fire({ type: "enter", content: { kind: "files", paths: [WORLD] } });
    expect(shell.fileDropHint).toBe("import");
    expect(hintText()).toBe(DROP_COPY.importHint);
    fire({ type: "leave" });
    fire({ type: "enter", content: { kind: "files", paths: [RES, PACK] } });
    expect(shell.fileDropHint).toBe("import");
    expect(hintText()).toBe(DROP_COPY.importHint);
    fire({ type: "leave" });
    // 只有 .txt 这类不导入的文件时仍不提示
    fire({ type: "enter", content: { kind: "files", paths: ["D:\\notes.txt"] } });
    expect(shell.fileDropHint).toBeNull();
    fire({ type: "leave" });

    await drop([WORLD]);
    expect(nav.route).toEqual({ page: "instance", id: launcher.state.instances[0].id, tab: "overview", place: { kind: "world", file: WORLD } });
    expect(locked.onDrop).not.toHaveBeenCalled();
    expect(toastsNow()).toEqual([]);
  });

  it("不是包的 .zip 与 .mrpack 和别的页面一样分流：存档到概览问放进哪个实例，整合包到发现页导入", async () => {
    await mount();
    const target = packTarget();
    act(() => void shell.registerPackDrop(target));
    await drop([WORLD]);
    expect(nav.route).toEqual({ page: "instance", id: launcher.state.instances[0].id, tab: "overview", place: { kind: "world", file: WORLD } });
    await drop([PACK]);
    expect(nav.route).toEqual({ page: "discover", importFile: PACK });
    expect(target.onDrop).not.toHaveBeenCalled();
    expect(toastsNow()).toEqual([]);
  });

  it("整合包和资源包一起拖进来：和别的页面一样一个都不处理，写明各是哪种", async () => {
    await mount();
    const target = packTarget();
    act(() => void shell.registerPackDrop(target));
    await drop([PACK, RES]);
    expect(target.onDrop).not.toHaveBeenCalled();
    expect(nav.route).toEqual({ page: "home" });
    expect(toastsNow()).toEqual([["warning", DROP_COPY.mixedTitle, DROP_COPY.mixedBody([DROP_COPY.groupName.modpack, DROP_COPY.groupName.packs])]]);
  });
});

describe("窗口级拖放：.zip 按内容分流", () => {
  const WORLD = "D:\\Downloads\\Skyblock.zip";
  const WORLD_B = "D:\\Downloads\\Parkour.zip";
  const RES = "D:\\Downloads\\Faithful 32x.zip";
  const SHADER = "D:\\Downloads\\Complementary.zip";
  const DATA = "D:\\Downloads\\Terralith.zip";
  const WRAPPED = "D:\\Downloads\\Wrapped.zip";
  const NOTES = "D:\\Downloads\\notes.zip";
  const BROKEN = "D:\\Downloads\\half.zip";
  const KINDS: Record<string, LocalFileDto> = {
    [CF_PACK]: { kind: "modpack", folder: null },
    [WORLD]: { kind: "world", folder: null },
    [WORLD_B]: { kind: "world", folder: null },
    [RES]: { kind: "resource_pack", folder: null },
    [SHADER]: { kind: "shader", folder: null },
    [DATA]: { kind: "data_pack", folder: null },
    [WRAPPED]: { kind: "resource_pack", folder: "Faithful 32x" },
    [NOTES]: { kind: "unknown", folder: null },
    [BROKEN]: { kind: "unreadable", folder: null },
  };
  const toastsNow = () => launcher.state.toasts.map((t) => [t.tone, t.title, t.body]);

  beforeEach(() => {
    ipc.overrides.set("identify_local_file", (args) => KINDS[args.path as string]);
  });

  it("整合包 .zip 导航到发现页导入", async () => {
    await mount();
    await drop([CF_PACK]);
    expect(ipc.calls.filter((c) => c.cmd === "identify_local_file").map((c) => c.args)).toEqual([{ path: CF_PACK }]);
    expect(nav.route).toEqual({ page: "discover", importFile: CF_PACK });
    expect(toastsNow()).toEqual([]);
  });

  it("存档到实例概览问放进哪个实例，资源包与光影一起到「资源」，数据包到概览；停在别处时默认第一个实例", async () => {
    await mount();
    const first = launcher.state.instances[0].id;
    await drop([WORLD]);
    expect(nav.route).toEqual({ page: "instance", id: first, tab: "overview", place: { kind: "world", file: WORLD } });

    await drop([RES, SHADER]);
    expect(nav.route).toEqual({
      page: "instance",
      id: first,
      tab: "resources",
      place: {
        kind: "packs",
        files: [
          { path: RES, kind: "resource_pack" },
          { path: SHADER, kind: "shader" },
        ],
      },
    });

    await drop([DATA]);
    expect(nav.route).toEqual({ page: "instance", id: first, tab: "overview", place: { kind: "data_packs", files: [DATA] } });
    expect(toastsNow()).toEqual([]);
  });

  it("停在某个实例页时默认放进它，原地换上请求，不多压一项历史", async () => {
    await mount();
    const other = launcher.state.instances[1].id;
    act(() => nav.go({ page: "instance", id: other, tab: "mods" }));
    await drop([RES]);
    expect(nav.route).toEqual({ page: "instance", id: other, tab: "resources", place: { kind: "packs", files: [{ path: RES, kind: "resource_pack" }] } });
    act(() => nav.back());
    expect(nav.route).toEqual({ page: "home" });
  });

  it("停在安装中的实例页：说明它正在安装，留在原处，不换到别的实例；几个存档一起拖入也不说打开了其中一个", async () => {
    bootOverrides(ipc, { instances: [instanceDto("安装中的", { activity: "installing" }), instanceDto("能放的")] });
    await mount();
    act(() => nav.go({ page: "instance", id: "安装中的", tab: "resources" }));
    const reason = "安装任务正在写入此实例的文件夹，完成后才能添加文件";
    await drop([RES, SHADER]);
    await drop([DATA]);
    await drop([WORLD, WORLD_B]);
    expect(nav.route).toEqual({ page: "instance", id: "安装中的", tab: "resources" });
    expect(toastsNow()).toEqual([
      ["warning", "当前无法添加资源包或光影", reason],
      ["warning", "当前无法添加数据包", reason],
      ["warning", "当前无法导入存档", reason],
    ]);

    // 离开它的页面后照常放进能放的实例
    act(() => nav.go({ page: "library" }));
    await drop([RES]);
    expect(nav.route).toMatchObject({ page: "instance", id: "能放的", tab: "resources", place: { kind: "packs" } });
  });

  it("没有能放的实例时说明要先新建实例，不导航", async () => {
    bootOverrides(ipc, { instances: [] });
    await mount();
    await drop([WORLD]);
    expect(nav.route).toEqual({ page: "home" });
    expect(toastsNow()).toEqual([["warning", DROP_COPY.noInstance.title, DROP_COPY.noInstance.body]]);
  });

  it("没有能放的实例时拖入 .jar 说的是同一条，正文列着 Mod", async () => {
    bootOverrides(ipc, { instances: [] });
    await mount();
    await drop([JAR]);
    expect(nav.route).toEqual({ page: "home" });
    expect(toastsNow()).toEqual([["warning", "暂无可用的实例", "Mod、存档、资源包、光影与数据包需要放入实例。请先新建实例"]]);
  });

  it("种类分属不止一处时一个都不处理，写明各是哪种", async () => {
    await mount();
    await drop([WORLD, CF_PACK, RES]);
    expect(nav.route).toEqual({ page: "home" });
    expect(toastsNow()).toEqual([["warning", DROP_COPY.mixedTitle, DROP_COPY.mixedBody([DROP_COPY.groupName.world, DROP_COPY.groupName.modpack, DROP_COPY.groupName.packs])]]);
  });

  it("几个存档只导入第一个，说明其余没有导入", async () => {
    await mount();
    await drop([WORLD, WORLD_B]);
    expect(nav.route).toMatchObject({ page: "instance", place: { kind: "world", file: WORLD } });
    expect(toastsNow()).toEqual([["info", DROP_COPY.oneAtATimeTitle, DROP_COPY.oneAtATimeBody("Skyblock.zip")]]);
  });

  it("认不出、读不了、包在下一层文件夹里的写明原因；同批能用的照常处理", async () => {
    await mount();
    await drop([NOTES]);
    expect(nav.route).toEqual({ page: "home" });
    expect(toastsNow()).toEqual([["warning", DROP_COPY.refusedOne("notes.zip"), LOCAL_FILE_COPY.unknown]]);

    await drop([WRAPPED, RES]);
    expect(nav.route).toMatchObject({ page: "instance", place: { kind: "packs", files: [{ path: RES, kind: "resource_pack" }] } });
    expect(toastsNow().at(-1)).toEqual(["warning", DROP_COPY.refusedOne("Wrapped.zip"), LOCAL_FILE_COPY.wrappedResourcePackToast("Faithful 32x")]);

    await drop([NOTES, BROKEN]);
    expect(toastsNow().at(-1)).toEqual(["warning", DROP_COPY.refusedSome(2), TOAST_COPY.mixedReasons]);
  });

  it("认种类失败经外层统一错误处理报告", async () => {
    ipc.overrides.set("identify_local_file", () => {
      throw new Error("拒绝访问");
    });
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    await mount();
    await drop([WORLD]);
    expect(nav.route).toEqual({ page: "home" });
    expect(launcher.state.toasts.map((t) => [t.tone, t.title, t.body])).toEqual([["error", SHELL_ACTION_ERROR.readDropped, "拒绝访问"]]);
  });
});

describe("订阅", () => {
  it("订阅失败经外层统一错误处理报告", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    port = { ...port, onDrop: () => Promise.reject(new Error("没有监听权限")) };
    await mount();
    expect(launcher.state.toasts.map((t) => [t.tone, t.body])).toEqual([["error", "没有监听权限"]]);
  });

  it("卸载即退订", async () => {
    await mount();
    expect(dropHandlers).toHaveLength(1);
    view?.unmount();
    view = undefined;
    expect(dropHandlers).toHaveLength(0);
  });
});
