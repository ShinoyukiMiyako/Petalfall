// @vitest-environment jsdom
// 移动到其他游戏目录：头图菜单入口的锁定、弹窗的目录列表与选文件夹、预检的展示与拦截、确认入队，以及完成后离开详情页。
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { MotionGlobalConfig } from "framer-motion";
import { act, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { formatBytes } from "../../domain/format";
import type { GameDirectoryDto } from "../../ipc/config";
import { IpcError } from "../../ipc/errors";
import type { InstanceDto, MoveBlockerDto, MoveOutcomeDto, MovePreviewDto } from "../../ipc/instances";
import { APP_NAME } from "../../lib/app-info";
import { heldView } from "../../lib/loading-gate";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider, useNav, type NavApi } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../state/launcher";
import { routeKey } from "../../state/route";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, callsOf, deferred, instanceDto, resetRecorder, settle, type Deferred } from "../../test/launcher";
import { RemoteImageProvider } from "../../ui/remote-image";
import { PickFolderProvider, type PickFolder } from "../discover/platform";
import InstancePage from "./index";
import { moveSubmitReason } from "./MoveInstanceModal";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const ID = "樱花生存";
const NOW = new Date(2026, 9, 31, 12, 0, 0).getTime();
const MB = 1_048_576;
const GIB = 1024 * MB;
const CURRENT = "D:\\Games\\.minecraft";
const HMCL = "D:\\HMCL\\.minecraft";
const MENU_LABEL = "移动到其他游戏目录…";

let view: Rendered | undefined;
let nav: NavApi;
let launcher: LauncherApi;
let instances: InstanceDto[];
let dirs: GameDirectoryDto[];
let previews: Map<string, Deferred<MovePreviewDto>>;
let pickFolder: ReturnType<typeof vi.fn<PickFolder>>;

function previewDto(target: string, over: Partial<MovePreviewDto> = {}): MovePreviewDto {
  return {
    id: ID,
    source: CURRENT,
    target,
    target_name: "HMCL",
    target_registered: true,
    same_volume: true,
    instance_bytes: 420 * MB,
    instance_files: 1830,
    backup_bytes: 500 * MB,
    backup_count: 3,
    dependency_files: 186,
    dependency_bytes: 94 * MB,
    bases_to_copy: [],
    reused_bases: [],
    missing_in_source: 0,
    required_bytes: 94 * MB,
    available_bytes: 120 * GIB,
    isolated: true,
    blockers: [],
    ...over,
  };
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
            <PickFolderProvider value={pickFolder}>
              {children}
              <OverlayRoot />
            </PickFolderProvider>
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

async function openMove() {
  click(button("更多操作"));
  click(menuItem(MENU_LABEL));
  await flush();
}

function options(): HTMLElement[] {
  return [...dialog().querySelectorAll<HTMLElement>('[role="option"]')];
}

function option(title: string): HTMLElement {
  const found = options().find((el) => textOf(el).startsWith(title));
  if (found === undefined) throw new Error(`目录列表里没有「${title}」`);
  return found;
}

/** 摘要里某一行的键；预检骨架（aria-hidden）里同名的键不算。 */
function kvKey(label: string): HTMLElement {
  const key = [...dialog().querySelectorAll<HTMLElement>("dt")].find((dt) => textOf(dt) === label && dt.closest('[aria-hidden="true"]') === null);
  if (key === undefined) throw new Error(`没有「${label}」一行`);
  return key;
}

/** 摘要里某一行的值。 */
function kv(label: string): string {
  const value = kvKey(label).nextElementSibling;
  if (value === null) throw new Error(`「${label}」一行没有值`);
  return textOf(value);
}

/** 预检结果那一块（摘要、说明块与提醒行的容器）。 */
function previewBlock(): HTMLElement {
  const block = kvKey("实例").closest("dl")?.parentElement?.parentElement;
  if (block === null || block === undefined) throw new Error("没有预检结果");
  return block;
}

/** 预检骨架：键照常写出，值是骨架，包在不可见的等待层或亮出的骨架层里。 */
function previewSkeleton(): HTMLElement | null {
  const key = [...dialog().querySelectorAll<HTMLElement>("dt")].find((dt) => textOf(dt) === "实例" && dt.closest('[aria-hidden="true"]') !== null);
  const layer = key?.closest<HTMLElement>('[aria-hidden="true"]');
  return layer === undefined ? null : layer;
}

/** 「正在检查」的读屏播报区：随预检区预先挂着、套全局的视觉隐藏类，不在骨架那层对读屏隐藏的子树里。 */
function checkStatus(): HTMLElement {
  const found = dialog().querySelector<HTMLElement>('section[aria-live] > .sk-sr-only[role="status"]');
  if (found === null) throw new Error("预检区没有播报区");
  expect(found.getAttribute("role")).toBe("status");
  expect(found.closest('[aria-hidden="true"]')).toBeNull();
  return found;
}

/** 让某个目标的预检回来。 */
async function answer(target: string, dto: MovePreviewDto) {
  const pending = previews.get(target);
  if (pending === undefined) throw new Error(`没有对 ${target} 发过预检`);
  pending.resolve(dto);
  await flush();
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
  dirs = [
    { name: "默认目录", path: CURRENT, is_current: true, available: true, version_count: 2 },
    { name: "HMCL", path: HMCL, is_current: false, available: true, version_count: 12 },
    { name: "移动硬盘", path: "F:\\拔掉了\\.minecraft", is_current: false, available: false, version_count: null },
  ];
  previews = new Map();
  pickFolder = vi.fn<PickFolder>(() => Promise.resolve(null));
  bootOverrides(ipc, { instances, pins: [ID] });
  ipc.overrides.set("list_instances", () => instances);
  ipc.overrides.set("list_game_directories", () => dirs);
  ipc.overrides.set("preview_instance_move", (args) => {
    const pending = deferred<MovePreviewDto>();
    previews.set(String(args.target), pending);
    return pending.promise;
  });
  ipc.overrides.set("move_instance", () => new Promise(() => undefined));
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

describe("移动到其他游戏目录：入口", () => {
  it("头图菜单在「导出整合包」之后有这一项；只有一个游戏目录时照样能打开，可以去选文件夹", async () => {
    dirs = [dirs[0]];
    await openPage();
    click(button("更多操作"));
    const labels = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].map(textOf);
    expect(labels.slice(labels.indexOf("导出整合包…"), labels.indexOf("导出整合包…") + 2)).toEqual(["导出整合包…", MENU_LABEL]);
    expect(menuItem(MENU_LABEL).getAttribute("aria-disabled")).toBeNull();
    click(menuItem(MENU_LABEL));
    await flush();
    expect(textOf(dialog())).toContain("尚未记录其他游戏目录。请选择一个文件夹作为目标。");
    expect(options()).toEqual([]);
    expect(button("选择其他文件夹…", dialog()).getAttribute("aria-disabled")).toBeNull();
  });

  it("游戏在运行时禁用，原因放进提示气泡", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, activity: "running" } : i));
    await openPage();
    click(button("更多操作"));
    const item = menuItem(MENU_LABEL);
    expect(item.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(item)).toBe("游戏正在运行，结束后才能移动");
  });

  it("后端报着正在移动时禁用并在头图上标出；排着的移动任务同样挡住", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, activity: "moving" } : i));
    await openPage();
    expect(textOf(document.querySelector("section") as HTMLElement)).toContain("正在移动到其他游戏目录…");
    click(button("更多操作"));
    expect(await reasonOf(menuItem(MENU_LABEL))).toBe("实例正在移动到其他游戏目录");
  });

  it("前端排着这个实例的移动任务：入口禁用，原因与后端报的一致", async () => {
    await openPage();
    await act(async () => {
      await launcher.actions.moveInstance(ID, CURRENT, HMCL, "HMCL");
    });
    await flush();
    click(button("更多操作"));
    const item = menuItem(MENU_LABEL);
    expect(item.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(item)).toBe("实例正在移动到其他游戏目录");
  });
});

describe("移动到其他游戏目录：弹窗", () => {
  it("列出别的游戏目录（名字与路径），当前所在的不列，访问不到的禁用并写原因；没选目标时主按钮禁用", async () => {
    await openPage();
    await openMove();
    expect(options().map(textOf)).toEqual(["HMCL" + HMCL, "移动硬盘" + "F:\\拔掉了\\.minecraft · 当前无法访问此位置"]);
    expect(option("移动硬盘").getAttribute("aria-disabled")).toBe("true");
    expect(option("HMCL").getAttribute("aria-disabled")).toBeNull();
    const confirm = button("移动实例", dialog());
    expect(confirm.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(confirm)).toBe("请选择目标游戏目录");
    expect(callsOf(ipc, "preview_instance_move")).toEqual([]);
  });

  it("选中目标即预检：检查中给出加载态，回来后写清要搬的量、目标盘剩余与同盘直接移过去；确认后入队并关上弹窗", async () => {
    await openPage();
    await openMove();
    click(option("HMCL"));
    await flush();
    expect(callsOf(ipc, "preview_instance_move")).toEqual([{ id: ID, target: HMCL }]);
    // 加载态与结果同一个排布：摘要的键照常写出、值是骨架，说明块的位置写「正在检查」；等待期里占位但不可见
    const skeleton = previewSkeleton();
    if (skeleton === null) throw new Error("预检中没有骨架");
    expect([...skeleton.querySelectorAll("dt")].map(textOf)).toEqual(["实例", "存档备份", "补齐的共用文件", "需写入目标盘", "目标盘剩余"]);
    expect(textOf(skeleton)).toContain("正在检查目标位置…");
    expect(skeleton.hasAttribute("data-pending")).toBe(true);
    // 骨架对读屏隐藏，「正在检查」另由骨架外的播报区念：等待期先空着，与骨架同一时机写字
    const status = checkStatus();
    expect(status.textContent).toBe("");
    expect(await reasonOf(button("移动实例", dialog()))).toBe("正在检查目标位置");
    expect(skeleton.hasAttribute("data-pending")).toBe(false);
    expect(checkStatus()).toBe(status);
    expect(status.textContent).toBe("正在检查目标位置…");
    await answer(HMCL, previewDto(HMCL));
    expect(status.textContent).toBe("");
    expect(kv("实例")).toBe(`${formatBytes(420 * MB)} · 1830 个文件`);
    expect(kv("存档备份")).toBe(`3 份 · ${formatBytes(500 * MB)}`);
    expect(kv("补齐的共用文件")).toBe(`186 个 · ${formatBytes(94 * MB)}`);
    expect(kv("需写入目标盘")).toBe(formatBytes(94 * MB));
    expect(kv("目标盘剩余")).toBe(formatBytes(120 * GIB));
    expect(textOf(dialog())).toContain("两个游戏目录位于同一个盘，实例与存档备份将直接移动，无需额外占用空间。");
    // 实例固定在侧栏：说清移走后固定会去掉
    expect(textOf(dialog())).toContain("移动后该实例将从侧栏取消固定。");
    expect(textOf(dialog())).not.toContain("未开启版本隔离");

    const confirm = button("移动实例", dialog());
    expect(confirm.getAttribute("aria-disabled")).toBeNull();
    click(confirm);
    await flush();
    const task = launcher.state.tasks.find((t) => t.kind === "instance_move");
    if (task === undefined) throw new Error("没有入队移动任务");
    // source 取预检报的源目录（玩家确认的就是从这里移走），不取设置里的写法（D:/Games/.minecraft）
    expect(callsOf(ipc, "move_instance")).toEqual([{ taskId: `${task.id}#1`, id: ID, source: CURRENT, target: HMCL }]);
    expect(task.detail).toBe(`移至 HMCL · ${HMCL}`);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(launcher.state.toasts.map((t) => t.title)).toContain("已开始移动「樱花生存」");
  });

  it("跨盘：说明先复制、校验无误再永久删除原件；不隔离的实例另起一行说存档、Mod 和游戏设置不跟着走；要带的版本与原处缺的文件都列出", async () => {
    await openPage();
    await openMove();
    click(option("HMCL"));
    await flush();
    await answer(HMCL, previewDto(HMCL, { same_volume: false, isolated: false, bases_to_copy: ["1.21.1"], reused_bases: ["1.20.1"], missing_in_source: 12, required_bytes: 1100 * MB }));
    const body = textOf(dialog());
    expect(body).toContain("目标位于另一个盘：实例与存档备份将先复制到目标，逐个文件校验无误后，再永久删除原文件，不移至回收站。");
    expect(body).toContain("此实例未开启版本隔离。存档、Mod 与游戏设置位于原游戏目录根下，与其他实例共用，不随实例移动。");
    expect(body).toContain("原游戏目录中也缺少 12 个共用文件，移动后首次启动时将下载补齐。");
    // 不跟着走的那条与会永久删除原文件的说明排在摘要之前（矮窗口里主体不滚动也先看得到），其余提醒行仍在摘要之后
    const order = [...previewBlock().querySelectorAll<HTMLElement>(":scope > :not([inert])")].map((el) => (el.querySelector("dl") === null ? textOf(el) : "摘要"));
    expect(order).toEqual([
      "此实例未开启版本隔离。存档、Mod 与游戏设置位于原游戏目录根下，与其他实例共用，不随实例移动。",
      "目标位于另一个盘：实例与存档备份将先复制到目标，逐个文件校验无误后，再永久删除原文件，不移至回收站。",
      "摘要",
      "原游戏目录中也缺少 12 个共用文件，移动后首次启动时将下载补齐。",
      "移动后该实例将从侧栏取消固定。",
    ]);
    expect(kv("一并移动的版本")).toBe("1.21.1");
    expect(kv("目标中已有的版本")).toBe("1.20.1");
    expect(kv("需写入目标盘")).toBe(formatBytes(1100 * MB));
  });

  it("只有同名一条拦截：原因直接写在红色提示里、旁边是「重命名实例」，不另列一遍", async () => {
    await openPage();
    await openMove();
    click(option("HMCL"));
    await flush();
    await answer(HMCL, previewDto(HMCL, { blockers: [{ kind: "name_taken" }] }));
    const callouts = [...dialog().querySelectorAll<HTMLElement>('[data-tone="danger"]')];
    expect(callouts.map(textOf)).toEqual(["目标游戏目录中已存在同名版本，请先重命名此实例再移动重命名实例"]);
    expect(button("重命名实例", callouts[0])).toBeDefined();
    expect(dialog().querySelector('ul[aria-label="当前无法移动"]')).toBeNull();
    expect(textOf(dialog())).not.toContain("当前无法移动");
    expect(button("移动实例", dialog()).getAttribute("aria-disabled")).toBe("true");
  });

  it("有拦截时原因排在最前：说明块与逐条原因在前，不跟着走的提醒其次，摘要与缺文件的提醒在后", async () => {
    await openPage();
    await openMove();
    click(option("HMCL"));
    await flush();
    await answer(HMCL, previewDto(HMCL, { isolated: false, missing_in_source: 12, blockers: [{ kind: "name_taken" }, { kind: "insufficient_space", needed: 3 * GIB, available: GIB }] }));
    const order = [...previewBlock().querySelectorAll<HTMLElement>(":scope > :not([inert])")].map((el) => (el.querySelector("dl") === null ? textOf(el) : "摘要"));
    expect(order).toEqual([
      "当前无法移动重命名实例",
      `目标游戏目录中已存在同名版本，请先重命名此实例再移动目标磁盘空间不足：需要 ${formatBytes(3 * GIB)}，剩余 ${formatBytes(GIB)}`,
      "此实例未开启版本隔离。存档、Mod 与游戏设置位于原游戏目录根下，与其他实例共用，不随实例移动。",
      "摘要",
      "原游戏目录中也缺少 12 个共用文件，移动后首次启动时将下载补齐。",
    ]);
  });

  it("有几条拦截：红色提示只写「当前无法移动」、逐条列出原因、主按钮禁用；同名时给「重命名实例」，点了关上弹窗、在头图上就地改名", async () => {
    await openPage();
    await openMove();
    click(option("HMCL"));
    await flush();
    await answer(HMCL, previewDto(HMCL, { blockers: [{ kind: "name_taken" }, { kind: "insufficient_space", needed: 3 * GIB, available: GIB }] }));
    const items = [...dialog().querySelectorAll('ul[aria-label="当前无法移动"] li')].map(textOf);
    expect(items).toEqual(["目标游戏目录中已存在同名版本，请先重命名此实例再移动", `目标磁盘空间不足：需要 ${formatBytes(3 * GIB)}，剩余 ${formatBytes(GIB)}`]);
    expect([...dialog().querySelectorAll('[data-tone="danger"]')].map(textOf)).toEqual(["当前无法移动重命名实例"]);
    const confirm = button("移动实例", dialog());
    expect(confirm.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(confirm)).toBe("请先解决上方列出的问题");
    click(confirm);
    await flush();
    expect(callsOf(ipc, "move_instance")).toEqual([]);
    // 拦着的时候不说「直接移动」这类只有能移时才成立的话
    expect(textOf(dialog())).not.toContain("无需额外占用空间");

    click(button("重命名实例", dialog()));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(document.querySelector('input[aria-label="实例名称"]')).not.toBeNull();
  });

  it.each<[string, MoveBlockerDto, string]>([
    [
      "被更新的版本用过（知道是哪一版）",
      { kind: "data_too_new", path: HMCL, found: 2, supported: 1, written_by: "1.1.0-dev.57", written_by_channel: "dev" },
      "目标游戏目录已被预览版 1.1.0-dev.57 使用过，此版本无法移入",
    ],
    ["被更新的版本用过（版本不可信为空）", { kind: "data_too_new", path: HMCL, found: 2, supported: 1, written_by: null, written_by_channel: null }, `目标游戏目录已被更高版本的${APP_NAME}使用过，此版本无法移入`],
    ["记号读不懂", { kind: "data_format_unreadable", path: HMCL, reason: "expected value at line 1 column 1" }, "目标游戏目录中的格式记录无法解析（expected value at line 1 column 1）。为避免损坏目录中的实例，不移入该目录"],
  ])("目标的数据格式%s：红色提示写明原因、主按钮禁用；预检区照常写出摘要，不是预检失败", async (_case, blocker, reason) => {
    await openPage();
    await openMove();
    click(option("HMCL"));
    await flush();
    await answer(HMCL, previewDto(HMCL, { blockers: [blocker] }));
    // 预检本身成功：摘要照常摆出，预检失败那条「无法检查目标位置」与它的「重试」都不出现
    expect(kv("目标盘剩余")).toBe(formatBytes(120 * GIB));
    expect([...dialog().querySelectorAll('[data-tone="danger"]')].map(textOf)).toEqual([reason]);
    expect(textOf(dialog())).not.toContain("无法检查目标位置");
    expect([...dialog().querySelectorAll("button")].map(textOf)).not.toContain("重试");
    const confirm = button("移动实例", dialog());
    expect(confirm.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(confirm)).toBe("请先解决上方列出的问题");
    // 没有同名拦截项，不给「重命名实例」
    expect([...dialog().querySelectorAll("button")].map(textOf)).not.toContain("重命名实例");
  });

  it("选择其他文件夹：从当前游戏目录打开对话框；选的不在列表里就加一行并选中、按它预检，选的就是列表里的目录（大小写不同）则选中那一行", async () => {
    await openPage();
    await openMove();
    pickFolder.mockResolvedValueOnce("E:\\新家\\.minecraft");
    click(button("选择其他文件夹…", dialog()));
    await flush();
    expect(pickFolder).toHaveBeenCalledWith(CURRENT, "选择「樱花生存」的目标文件夹");
    const added = option("新家");
    expect(textOf(added)).toBe("新家" + "E:\\新家\\.minecraft · 移动后将添加到游戏目录列表");
    expect(added.getAttribute("aria-selected")).toBe("true");
    expect(callsOf(ipc, "preview_instance_move")).toEqual([{ id: ID, target: "E:\\新家\\.minecraft" }]);

    pickFolder.mockResolvedValueOnce("d:\\hmcl\\.minecraft\\");
    click(button("选择其他文件夹…", dialog()));
    await flush();
    expect(option("HMCL").getAttribute("aria-selected")).toBe("true");
    expect(options()).toHaveLength(3);
    expect(callsOf(ipc, "preview_instance_move").at(-1)).toEqual({ id: ID, target: HMCL });

    // 对话框被取消：什么都不变
    pickFolder.mockResolvedValueOnce(null);
    click(button("选择其他文件夹…", dialog()));
    await flush();
    expect(option("HMCL").getAttribute("aria-selected")).toBe("true");
    expect(callsOf(ipc, "preview_instance_move")).toHaveLength(2);
  });

  it("换目标：上一份结果原地摆着，不先塌成加载态；加载态该亮出时才压暗，新结果回来在同一处换上", async () => {
    const NEW_HOME = "E:\\新家\\.minecraft";
    await openPage();
    await openMove();
    click(option("HMCL"));
    await flush();
    await answer(HMCL, previewDto(HMCL));
    const block = previewBlock();
    expect(block.hasAttribute("data-stale")).toBe(false);

    pickFolder.mockResolvedValueOnce(NEW_HOME);
    click(button("选择其他文件夹…", dialog()));
    await flush();
    expect(callsOf(ipc, "preview_instance_move").at(-1)).toEqual({ id: ID, target: NEW_HOME });
    // 等待期：上一份结果原样摆着（同一个节点，没有换成骨架），不压暗；但已经不能拿它去确认，
    // 读屏那边从换目标那一刻起就标成在忙：摆着的是上一个目标的结果
    expect(previewBlock()).toBe(block);
    expect(block.isConnected).toBe(true);
    expect(kv("目标盘剩余")).toBe(formatBytes(120 * GIB));
    expect(block.hasAttribute("data-stale")).toBe(false);
    expect(block.getAttribute("aria-busy")).toBe("true");
    expect(checkStatus().textContent).toBe("");
    expect(await reasonOf(button("移动实例", dialog()))).toBe("正在检查目标位置");
    // 过了等待期还没回来：压暗并标成在忙，播报区念「正在检查」
    expect(block.hasAttribute("data-stale")).toBe(true);
    expect(block.getAttribute("aria-busy")).toBe("true");
    expect(checkStatus().textContent).toBe("正在检查目标位置…");

    await answer(NEW_HOME, previewDto(NEW_HOME, { same_volume: false, available_bytes: 30 * GIB }));
    expect(previewBlock()).toBe(block);
    expect(block.hasAttribute("data-stale")).toBe(false);
    expect(block.hasAttribute("aria-busy")).toBe(false);
    expect(kv("目标盘剩余")).toBe(formatBytes(30 * GIB));
    expect(textOf(block)).toContain("目标位于另一个盘");
    expect(button("移动实例", dialog()).getAttribute("aria-disabled")).toBeNull();
  });

  it("目录列表读取中：先占住一行目录与按钮的位置但不可见，过了等待期才亮出骨架，读到后换成列表", async () => {
    const listing = deferred<GameDirectoryDto[]>();
    ipc.overrides.set("list_game_directories", () => listing.promise);
    await openPage();
    await openMove();
    const targets = dialog().querySelector("section");
    const layer = targets?.querySelector('[aria-busy="true"] > [aria-hidden="true"]');
    if (layer === null || layer === undefined) throw new Error("目录列表读取中没有占位");
    expect(layer.hasAttribute("data-pending")).toBe(true);
    expect(layer.querySelectorAll("li")).toHaveLength(1);
    expect(options()).toEqual([]);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(layer.hasAttribute("data-pending")).toBe(false);
    listing.resolve(dirs);
    await flush();
    // 骨架亮出后至少停留一会儿，读到了也等满再换
    expect(options()).toEqual([]);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(options().map((o) => o.dataset.value)).toEqual([HMCL, "F:\\拔掉了\\.minecraft"]);
    expect(button("选择其他文件夹…", dialog()).getAttribute("aria-disabled")).toBeNull();
  });

  it("只记着当前目录时选了一个文件夹：说明退场（原地淡出、不可交互），换上列表，新的一行选中", async () => {
    dirs = [dirs[0]];
    await openPage();
    await openMove();
    const hint = [...dialog().querySelectorAll("p")].find((p) => textOf(p) === "尚未记录其他游戏目录。请选择一个文件夹作为目标。");
    if (hint === undefined) throw new Error("没有说明");
    expect(hint.parentElement?.hasAttribute("inert")).toBe(false);
    pickFolder.mockResolvedValueOnce("E:\\新家\\.minecraft");
    click(button("选择其他文件夹…", dialog()));
    await flush();
    expect(hint.parentElement?.hasAttribute("inert")).toBe(true);
    expect(options().map((o) => [o.dataset.value, o.getAttribute("aria-selected")])).toEqual([["E:\\新家\\.minecraft", "true"]]);
  });

  it("预检失败：写出后端原文并给重试，重试再发一次预检；失败期间主按钮禁用", async () => {
    ipc.overrides.set("preview_instance_move", () => {
      throw new IpcError("invalid_game_directory", "游戏目录 D:\\HMCL\\.minecraft 不可用：当前无法访问此位置", { path: HMCL, problem: "unavailable" });
    });
    await openPage();
    await openMove();
    click(option("HMCL"));
    await flush();
    expect(textOf(dialog())).toContain("无法检查目标位置：游戏目录 D:\\HMCL\\.minecraft 不可用：当前无法访问此位置");
    expect(await reasonOf(button("移动实例", dialog()))).toBe("目标位置检查失败。请重试后再移动");
    click(button("重试", dialog()));
    await flush();
    expect(callsOf(ipc, "preview_instance_move")).toHaveLength(2);
  });

  it("移动完成时正开着这个实例的详情：离开到实例库，通知带「切换过去」", async () => {
    const done = deferred<MoveOutcomeDto>();
    ipc.overrides.set("move_instance", () => done.promise);
    await openPage();
    await openMove();
    click(option("HMCL"));
    await flush();
    await answer(HMCL, previewDto(HMCL));
    click(button("移动实例", dialog()));
    await flush();
    expect(nav.route).toEqual({ page: "instance", id: ID, tab: "overview" });
    instances = instances.filter((i) => i.id !== ID);
    done.resolve({ id: ID, source: CURRENT, target: HMCL, target_name: "HMCL", registered: false, follow_ups: [] });
    await flush();
    expect(nav.route).toEqual({ page: "library" });
    const toast = launcher.state.toasts.find((t) => t.title === "已移至「HMCL」");
    expect(toast?.action?.label).toBe("切换过去");
  });
});

describe("移动到其他游戏目录：预检区画什么", () => {
  const before = previewDto(HMCL);
  const after = previewDto("E:\\新家\\.minecraft", { available_bytes: 30 * GIB });

  it("还没有摆过结果：照加载门画加载态（忙由加载层自己标）", () => {
    expect(heldView("pending", { status: "loading" }, null)).toEqual({ view: "pending", shown: null, failed: false, stale: false, busy: false });
    expect(heldView("skeleton", { status: "loading" }, null)).toEqual({ view: "skeleton", shown: null, failed: false, stale: false, busy: false });
  });

  it("换了目标、新结果还没回来：等待期原样摆着上一份、只标在忙，加载态亮出后再压暗", () => {
    expect(heldView("pending", { status: "loading" }, before)).toEqual({ view: "content", shown: before, failed: false, stale: false, busy: true });
    expect(heldView("skeleton", { status: "loading" }, before)).toEqual({ view: "content", shown: before, failed: false, stale: true, busy: true });
  });

  it("新结果回来了但加载态还在最短停留里：仍摆着上一份；加载门放行后换上新的", () => {
    expect(heldView("skeleton", { status: "ready", data: after }, before)).toEqual({ view: "content", shown: before, failed: false, stale: true, busy: true });
    expect(heldView("content", { status: "ready", data: after }, before)).toEqual({ view: "content", shown: after, failed: false, stale: false, busy: false });
  });

  it("预检失败：加载门放行后换成失败，不再摆着上一份", () => {
    expect(heldView("content", { status: "error" }, before)).toEqual({ view: "content", shown: null, failed: true, stale: false, busy: false });
  });
});

describe("移动到其他游戏目录：主按钮的判定", () => {
  const ready = { status: "ready" as const, data: previewDto(HMCL) };
  it("没选目标、预检中、预检失败、有拦截项依次挡住；都没有时才看实例此刻的锁", () => {
    expect(moveSubmitReason(null, ready, undefined)).toBe("请选择目标游戏目录");
    expect(moveSubmitReason(HMCL, { status: "loading" }, undefined)).toBe("正在检查目标位置");
    expect(moveSubmitReason(HMCL, { status: "error" }, undefined)).toBe("目标位置检查失败。请重试后再移动");
    expect(moveSubmitReason(HMCL, { status: "ready", data: previewDto(HMCL, { blockers: [{ kind: "pending" }] }) }, "游戏正在运行，结束后才能移动")).toBe("请先解决上方列出的问题");
    expect(moveSubmitReason(HMCL, ready, "游戏正在运行，结束后才能移动")).toBe("游戏正在运行，结束后才能移动");
    expect(moveSubmitReason(HMCL, ready, undefined)).toBeUndefined();
  });
});

describe("移动到其他游戏目录：样式", () => {
  const css = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "move.module.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");

  /** 选择器恰好是 selector 的那条规则的声明，空白压成一个空格；没有这条规则时报错。 */
  function declarations(selector: string): string {
    for (const rule of css.matchAll(/([^{}]+)\{([^}]*)\}/g)) {
      if (rule[1].trim() === selector) return rule[2].replace(/\s+/g, " ").trim();
    }
    throw new Error(`样式表里没有 ${selector} 的规则`);
  }

  it("换目标期间压暗上一份结果：透明度与全站重取压暗同一个令牌，压暗走退场时长，新结果换上时按入场时长淡回", () => {
    expect(declarations(".preview[data-stale]")).toContain("opacity: var(--sk-disabled);");
    expect(declarations(".preview[data-stale]")).toContain("transition: opacity var(--sk-dur-out) var(--sk-ease-in);");
    expect(declarations(".preview")).toContain("transition: opacity var(--sk-dur-in) var(--sk-ease-out);");
    expect(css).not.toContain("--sk-dur-hover");
  });
});
