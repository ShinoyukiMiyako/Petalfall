// @vitest-environment jsdom
// 复制实例弹窗：从头图菜单打开、默认名与重名顺延、预检的摘要与提示、拦截项与锁的禁用原因、提交入队复制任务。
import { MotionGlobalConfig } from "framer-motion";
import { act, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { clonePreviewFromWire } from "../../domain/blockers";
import { formatBytes } from "../../domain/format";
import type { ClonePreviewWire } from "../../ipc/clone-upgrade";
import { IpcError } from "../../ipc/errors";
import { loadNameCharset, type InstanceDto } from "../../ipc/instances";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider, useNav, type NavApi } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../state/launcher";
import { routeKey } from "../../state/route";
import { keydown, render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, callsOf, deferred, instanceDto, resetRecorder, settle, type Deferred } from "../../test/launcher";
import { RemoteImageProvider } from "../../ui/remote-image";
import { cloneSubmitReason, defaultCloneName } from "./CloneInstanceModal";
import InstancePage from "./index";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const ID = "樱花生存";
const NOW = new Date(2026, 9, 31, 12, 0, 0).getTime();
const MB = 1_048_576;
const GIB = 1024 * MB;
const MENU_LABEL = "复制实例…";
const EXCLUDED = "游玩记录、存档备份与启动日志不会复制。";
const NOT_ISOLATED = "此实例未启用版本隔离，副本将与原实例共用 Mod 与存档。";

let view: Rendered | undefined;
let nav: NavApi;
let launcher: LauncherApi;
let instances: InstanceDto[];
let previews: Deferred<ClonePreviewWire>[];

function previewDto(over: Partial<ClonePreviewWire> = {}): ClonePreviewWire {
  return { id: ID, bytes: 420 * MB, files: 1830, available_bytes: 120 * GIB, isolated: true, blockers: [], ...over };
}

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

async function openPage() {
  view = render(
    <Providers>
      <Probe />
      <Routed />
    </Providers>,
  );
  await flush();
  act(() => nav.go({ page: "instance", id: ID, tab: "overview" }));
  await flush();
}

function textOf(node: Node): string {
  const t = node.textContent;
  if (t === null) throw new Error("节点没有文本内容");
  return t;
}

function dialog(): HTMLElement {
  const el = document.querySelector<HTMLElement>('[role="dialog"]');
  if (el === null) throw new Error("没有打开的对话框");
  return el;
}

function button(name: string, root: ParentNode = document): HTMLButtonElement {
  const found = [...root.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.getAttribute("aria-label") === name || b.textContent === name);
  if (found === undefined) throw new Error(`找不到按钮 ${name}`);
  return found;
}

function click(el: HTMLElement) {
  act(() => el.click());
}

function menuItem(label: string): HTMLElement {
  const found = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((el) => textOf(el) === label);
  if (found === undefined) throw new Error(`菜单里没有「${label}」`);
  return found;
}

/** 悬停后关联的提示气泡写着什么：禁用原因放在气泡里。 */
async function reasonOf(el: HTMLElement): Promise<string | null | undefined> {
  act(() => {
    el.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
  });
  await act(async () => {
    await vi.advanceTimersByTimeAsync(1000);
  });
  const tipId = el.getAttribute("aria-describedby");
  if (tipId === null) throw new Error(`「${textOf(el)}」悬停后没有关联提示气泡`);
  return document.getElementById(tipId)?.textContent;
}

async function openClone() {
  click(button("更多操作"));
  click(menuItem(MENU_LABEL));
  await flush();
}

function nameInput(): HTMLInputElement {
  const input = dialog().querySelector<HTMLInputElement>("input");
  if (input === null) throw new Error("弹窗里没有名称输入框");
  return input;
}

function typeInto(input: HTMLInputElement, value: string) {
  const descriptor = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  if (descriptor === undefined || descriptor.set === undefined) throw new Error("jsdom 的 input 没有 value 设置器");
  const set = descriptor.set;
  act(() => {
    set.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

/** 名称一栏下方的错误；没有错误为 null。 */
function nameError(): string | null {
  const id = nameInput().getAttribute("aria-describedby");
  if (id === null) throw new Error("名称输入框没有关联说明区");
  const message = document.getElementById(id);
  if (message === null) throw new Error("名称输入框的说明区不在页面上");
  return message.hasAttribute("data-error") ? textOf(message) : null;
}

/** 摘要里某一行的值；预检骨架（aria-hidden）里同名的键不算。 */
function kv(label: string): string {
  const key = [...dialog().querySelectorAll<HTMLElement>("dt")].find((dt) => textOf(dt) === label && dt.closest('[aria-hidden="true"]') === null);
  if (key === undefined) throw new Error(`没有「${label}」一行`);
  const value = key.nextElementSibling;
  if (value === null) throw new Error(`「${label}」一行没有值`);
  return textOf(value);
}

/** 让最近一次预检回来。 */
async function answer(dto: ClonePreviewWire) {
  const pending = previews.at(-1);
  if (pending === undefined) throw new Error("没有发过预检");
  pending.resolve(dto);
  await act(async () => {
    await vi.advanceTimersByTimeAsync(1000);
  });
}

beforeEach(() => {
  MotionGlobalConfig.skipAnimations = true;
  vi.useFakeTimers({ now: NOW });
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
  instances = [instanceDto(ID, { loaders: [{ kind: "fabric", version: "0.16.10" }], isolated: true }), instanceDto("创造")];
  previews = [];
  bootOverrides(ipc, { instances, pins: [ID] });
  ipc.overrides.set("list_instances", () => instances);
  ipc.overrides.set("preview_instance_clone", () => {
    const pending = deferred<ClonePreviewWire>();
    previews.push(pending);
    return pending.promise;
  });
  ipc.overrides.set("clone_instance", () => new Promise(() => undefined));
  ipc.overrides.set("move_instance", () => new Promise(() => undefined));
  ipc.overrides.set("get_upgrade_record", () => null);
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("get_instance_settings", () => ({
    description: null,
    cover: null,
    cover_image: null,
    background: "follow",
    background_image: null,
    isolation: "follow_global",
    memory_mb: null,
    java: "auto",
    jvm_args: "",
    resolution: { width: 854, height: 480 },
    fullscreen: false,
    window_follows_global: null,
  }));
  ipc.overrides.set("list_mods", () => []);
  ipc.overrides.set("check_updates", () => ({ checked: [], candidates: [] }));
  ipc.overrides.set("list_instance_content", () => ({ resource_packs: [], shader_packs: [], worlds: [] }));
  ipc.overrides.set("last_crash", () => null);
  ipc.overrides.set("last_launch_log", () => null);
});

afterEach(() => {
  MotionGlobalConfig.skipAnimations = false;
  view?.unmount();
  view = undefined;
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("复制实例：弹窗", () => {
  it("打开即预检；默认名为「<原名> 副本」；回来后写清要复制的量与可用空间，固定说明不复制的内容，主按钮可用", async () => {
    await openPage();
    await openClone();
    expect(textOf(dialog())).toContain("复制实例");
    expect(nameInput().value).toBe("樱花生存 副本");
    expect(nameError()).toBeNull();
    expect(callsOf(ipc, "preview_instance_clone")).toEqual([{ id: ID }]);
    expect(textOf(dialog())).toContain(EXCLUDED);
    // 预检没回来：不能复制
    expect(await reasonOf(button("复制", dialog()))).toBe("正在检查实例文件");

    await answer(previewDto());
    expect(kv("复制内容")).toBe(`${formatBytes(420 * MB)} · 1830 个文件`);
    expect(kv("可用空间")).toBe(formatBytes(120 * GIB));
    expect(textOf(dialog())).not.toContain(NOT_ISOLATED);
    expect(textOf(dialog())).not.toContain("当前无法复制");
    expect(button("复制", dialog()).getAttribute("aria-disabled")).toBeNull();
  });

  it("「<原名> 副本」已被占用：默认名顺延成「<原名> 副本 2」", async () => {
    instances = [...instances, instanceDto("樱花生存 副本")];
    await openPage();
    await openClone();
    expect(nameInput().value).toBe("樱花生存 副本 2");
  });

  it("未启用版本隔离：提示副本与原实例共用 Mod 与存档，照样可以复制", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, isolated: false } : i));
    await openPage();
    await openClone();
    await answer(previewDto({ isolated: false }));
    expect(textOf(dialog())).toContain(NOT_ISOLATED);
    expect(button("复制", dialog()).getAttribute("aria-disabled")).toBeNull();
  });

  it("有拦截项：逐条写原因，链接列出相对路径；主按钮禁用，原因取第一条", async () => {
    await openPage();
    await openClone();
    await answer(
      previewDto({
        blockers: [
          { kind: "insufficient_space", needed: 3 * GIB, available: GIB },
          { kind: "links", paths: ["mods/shared", "saves/世界"] },
        ],
      }),
    );
    const items = [...dialog().querySelectorAll('ul[aria-label="当前无法复制"] li')].map(textOf);
    expect(items).toEqual([`磁盘空间不足：需要 ${formatBytes(3 * GIB)}，可用 ${formatBytes(GIB)}`, "实例文件夹中有符号链接或目录联接，无法复制涉及的路径：mods/shared、saves/世界"]);
    const confirm = button("复制", dialog());
    expect(confirm.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(confirm)).toBe(`磁盘空间不足：需要 ${formatBytes(3 * GIB)}，可用 ${formatBytes(GIB)}`);
    click(confirm);
    await flush();
    expect(launcher.state.tasks.filter((t) => t.kind === "instance_clone")).toEqual([]);
  });

  it("名字有错：错误写在输入框下方，主按钮的原因是名字错误（先于拦截项）", async () => {
    await openPage();
    await openClone();
    await answer(previewDto({ blockers: [{ kind: "not_ready", reason: { kind: "missing_json" } }] }));
    typeInto(nameInput(), "创造");
    expect(nameError()).toBe("已存在同名实例，请使用其他名称");
    expect(await reasonOf(button("复制", dialog()))).toBe("已存在同名实例，请使用其他名称");
    typeInto(nameInput(), "  ");
    expect(nameError()).toBe("请输入实例名称");
    typeInto(nameInput(), "新家");
    expect(nameError()).toBeNull();
    expect(await reasonOf(button("复制", dialog()))).toBe("实例需要先修复：缺少版本 JSON");
  });

  it("打开期间实例被锁（排上了移动任务）：主按钮禁用，原因与菜单项同一条，填好的名字保留", async () => {
    await openPage();
    await openClone();
    await answer(previewDto());
    typeInto(nameInput(), "新家");
    await act(async () => {
      await launcher.actions.moveInstance(ID, "D:\\Games\\.minecraft", "D:\\HMCL\\.minecraft", "HMCL");
    });
    await flush();
    const confirm = button("复制", dialog());
    expect(confirm.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(confirm)).toBe("实例正在移动到其他游戏目录，完成后才能复制");
    expect(nameInput().value).toBe("新家");
  });

  it("预检失败：写出后端原文并给重试，重试再发一次预检；失败期间主按钮禁用", async () => {
    ipc.overrides.set("preview_instance_clone", () => {
      throw new IpcError("version_not_installed", "版本 樱花生存 不存在", { id: ID });
    });
    await openPage();
    await openClone();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(textOf(dialog())).toContain("无法检查实例文件：版本 樱花生存 不存在");
    expect(await reasonOf(button("复制", dialog()))).toBe("实例文件检查失败。请重试后再复制");
    click(button("重试", dialog()));
    await flush();
    expect(callsOf(ipc, "preview_instance_clone")).toHaveLength(2);
  });

  it("提交：去掉首尾空格的名字入队复制任务，关上弹窗并通知已开始复制", async () => {
    await openPage();
    await openClone();
    await answer(previewDto());
    typeInto(nameInput(), "  新家  ");
    click(button("复制", dialog()));
    await flush();
    const task = launcher.state.tasks.find((t) => t.kind === "instance_clone");
    if (task === undefined) throw new Error("没有入队复制任务");
    expect(task.instanceId).toBe(ID);
    expect(callsOf(ipc, "clone_instance")).toEqual([{ taskId: `${task.id}#1`, gameDir: task.gameDir, id: ID, newName: "新家" }]);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(launcher.state.toasts.map((t) => t.title)).toContain("已开始复制「樱花生存」");
  });

  it("在名称框里按回车与点「复制」相同；有禁用原因时回车不提交", async () => {
    await openPage();
    await openClone();
    act(() => {
      keydown(nameInput(), "Enter");
    });
    await flush();
    expect(launcher.state.tasks.filter((t) => t.kind === "instance_clone")).toEqual([]);
    await answer(previewDto());
    act(() => {
      keydown(nameInput(), "Enter");
    });
    await flush();
    expect(launcher.state.tasks.filter((t) => t.kind === "instance_clone").map((t) => t.instanceId)).toEqual([ID]);
    expect(callsOf(ipc, "clone_instance").map((a) => a.newName)).toEqual(["樱花生存 副本"]);
  });
});

describe("复制实例：主按钮的判定与默认名", () => {
  const ready = { status: "ready" as const, data: clonePreviewFromWire(previewDto()) };
  const blocked = { status: "ready" as const, data: clonePreviewFromWire(previewDto({ blockers: [{ kind: "links", paths: ["mods/a"] }, { kind: "insufficient_space", needed: 2, available: 1 }] })) };

  it("依次看实例的锁、名字、预检中、预检失败、第一条拦截项；都没有时可以复制", () => {
    expect(cloneSubmitReason("游戏正在运行，结束后才能复制", "请输入实例名称", blocked)).toBe("游戏正在运行，结束后才能复制");
    expect(cloneSubmitReason(undefined, "请输入实例名称", { status: "loading" })).toBe("请输入实例名称");
    expect(cloneSubmitReason(undefined, null, { status: "loading" })).toBe("正在检查实例文件");
    expect(cloneSubmitReason(undefined, null, { status: "error" })).toBe("实例文件检查失败。请重试后再复制");
    expect(cloneSubmitReason(undefined, null, blocked)).toBe("实例文件夹中有符号链接或目录联接，无法复制");
    expect(cloneSubmitReason(undefined, null, ready)).toBeUndefined();
  });

  it("默认名里 Java 读不了的字换掉：「副本」读不了时退到原名加序号", async () => {
    ipc.overrides.set("get_name_charset", () => "生存");
    await loadNameCharset();
    onTestFinished(async () => {
      ipc.overrides.set("get_name_charset", () => null);
      await loadNameCharset();
    });
    expect(defaultCloneName("生存", ["生存"])).toBe("生存 2");
  });

  it("默认名：「<原名> 副本」，重名时追加序号", () => {
    expect(defaultCloneName("生存", ["生存"])).toBe("生存 副本");
    expect(defaultCloneName("生存", ["生存", "生存 副本", "生存 副本 2"])).toBe("生存 副本 3");
  });
});
