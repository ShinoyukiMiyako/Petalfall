// @vitest-environment jsdom
// @module-tag heavy-page
// 实例页「资源」标签：整页挂上实例详情，经替身 IPC 断言资源包的显示顺序、发给后端的加载顺序、光影只启用一个、
// 设置文件不在时的说明，以及拖进窗口的 .zip 交给添加命令。
import { act, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { INSTANCE_TAB_LABEL, TASK_TEXT, TOAST_COPY } from "../../copy/flows";
import { GAME_EXIT_EVENT } from "../../ipc/launch";
import type { ModVersionInfo } from "../../ipc/mods";
import type { InstancePacksDto, ListedResourcePackDto, ListedShaderPackDto, PackOriginDto, PackUpdatesDto } from "../../ipc/packs";
import { OverlayRoot } from "../../shell/overlay";
import { pickFiles } from "../../shell/platform";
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
import { DATA_PACK_COPY, OVERVIEW_COPY, PAGE_COPY, RESOURCES_COPY } from "./copy";
import InstancePage from "./index";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));
// 系统选择文件对话框的替身：用例按需给出选中的文件
vi.mock("../../shell/platform", async (orig) => {
  const actual = await orig<typeof import("../../shell/platform")>();
  return { ...actual, pickFiles: vi.fn(actual.pickFiles) };
});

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

async function open(tab: "resources" | "overview" = "resources") {
  render(
    <Providers>
      <Probe />
      <Routed />
    </Providers>,
  );
  await flush();
  act(() => nav.go({ page: "instance", id: ID, tab }));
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

/** 正在退场的（inert）不算：「检查更新」换成「全部更新」时旧的那个还在原处淡出。 */
function control(name: string, root: ParentNode = document): HTMLElement {
  const found = [...root.querySelectorAll<HTMLElement>("button, [role='menuitem']")].find(
    (el) => el.closest("[inert]") === null && (el.getAttribute("aria-label") === name || el.textContent === name),
  );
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
  ipc.overrides.set("list_instance_content", () => ({ worlds: [], resource_packs: [], shader_packs: [] }));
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

describe("存档数据包", () => {
  it("无存档时说明如何创建，发现页仍会选中本实例和数据包分类", async () => {
    await open();
    expect(document.body.textContent).toContain(RESOURCES_COPY.noWorldsBody);
    await click(control(RESOURCES_COPY.findDataPacks));
    expect(nav.route).toMatchObject({ page: "discover", kind: "datapack", forInstance: ID });
  });

  it("按最近游玩排序，展开后用同名存档各自的文件夹打开管理弹窗", async () => {
    const worlds = Array.from({ length: 6 }, (_, index) => ({
      dir_name: `save-${index}`, name: "Island", level_status: "ok", level_error: null, mode: "survival",
      last_played: 1000 + index, game_version: null, size_bytes: 1024, modified_at: null,
    }));
    ipc.overrides.set("list_instance_content", () => ({ worlds, resource_packs: [], shader_packs: [] }));
    ipc.overrides.set("list_data_packs", () => ({ recorded: true, packs: [] }));
    await open();
    expect(callsOf(ipc, "list_instance_content")).toEqual([{ id: ID }]);
    const rows = list(RESOURCES_COPY.dataPackTitle);
    expect(rows.children).toHaveLength(5);
    expect(rows.firstElementChild?.textContent).toContain("save-5");
    expect(rows.textContent).not.toContain("save-0");
    expect(callsOf(ipc, "list_data_packs")).toEqual([]);

    await click(control(OVERVIEW_COPY.expandWorlds(1)));
    expect(rows.children).toHaveLength(6);
    await click(control(RESOURCES_COPY.manageDataPacksLabel("save-0"), rows));
    expect(callsOf(ipc, "list_data_packs")).toEqual([{ id: ID, world: "save-0" }]);
    expect(document.querySelector('[role="dialog"]:not([inert]) h2')?.textContent).toBe(DATA_PACK_COPY.modalTitle("Island"));
  });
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

describe("来源与更新", () => {
  const version = (id: string, number: string, fileName: string): ModVersionInfo => ({
    version_id: id,
    project_id: "faithful",
    platform: "modrinth",
    name: number,
    version_number: number,
    release_channel: "release",
    game_versions: ["1.21.1"],
    loaders: [],
    file_name: fileName,
    file_size: 1024,
    sha1: null,
    download_url: null,
    date_published: "",
    dependencies: [],
  });
  /** 认出的来源；检查时启用着没有由 checkResult 照那一刻的列表补上。 */
  type Found = Omit<PackOriginDto, "enabled">;
  const origins: Found[] = [
    { kind: "resource_pack", file_name: "A.zip", platform: "modrinth", project_id: "faithful", title: "Faithful 32x", current: version("v1", "1.0", "A.zip"), latest: version("v2", "2.0", "A-2.zip"), keeps_current: false },
    { kind: "shader", file_name: "BSL.zip", platform: "modrinth", project_id: "bsl", title: "BSL", current: version("s1", "8.2", "BSL.zip"), latest: null, keeps_current: false },
  ];

  /** 后端查的是检查那一刻文件夹里的 .zip：查过的文件与各份启用着没有照此刻的列表给，认出来源的是 found。 */
  const checkResult = (found: Found[]): PackUpdatesDto => ({
    checked: [
      ...packs.resource_packs.filter((p) => !p.is_dir).map((p) => ({ kind: "resource_pack" as const, file_name: p.file_name })),
      ...packs.shader_packs.filter((p) => !p.is_dir).map((p) => ({ kind: "shader" as const, file_name: p.file_name })),
    ],
    origins: found.map((o) => ({
      ...structuredClone(o),
      enabled:
        o.kind === "resource_pack"
          ? packs.resource_packs.some((p) => p.file_name === o.file_name && p.load_order !== null)
          : packs.shader_packs.some((p) => p.file_name === o.file_name && p.active),
    })),
  });

  /** 标题里跟着「可更新到」时按文件名开头认行。 */
  function rowStarting(label: string, fileName: string): HTMLElement {
    const row = [...list(label).querySelectorAll<HTMLElement>(":scope > li")].find((li) => li.querySelector('[class*="title"]')?.textContent?.startsWith(fileName));
    if (row === undefined) throw new Error(`${label} 里没有 ${fileName}`);
    return row;
  }

  beforeEach(() => {
    ipc.overrides.set("check_pack_updates", () => checkResult(origins));
    // 任务一直装着：排上之后这一行的「更新」转圈
    ipc.overrides.set("install_resource", () => new Promise(() => undefined));
  });

  it("有新版本的行标出版本、标签挂「N 更新」，卡头换成全部更新；更新排的是发现页同一条安装任务", async () => {
    await open();
    expect(rowStarting(RESOURCES_COPY.resourceTitle, "A.zip").textContent).toContain(RESOURCES_COPY.updateTo("2.0"));
    expect(rowStarting(RESOURCES_COPY.shaderTitle, "BSL.zip").textContent).not.toContain(RESOURCES_COPY.update);
    const tab = [...document.querySelectorAll('[role="tab"]')].find((t) => t.textContent?.startsWith(INSTANCE_TAB_LABEL.resources));
    expect(tab?.textContent).toContain(PAGE_COPY.updatesBadge(1));
    expect(control(RESOURCES_COPY.updateAll(1))).toBeDefined();
    expect(control(RESOURCES_COPY.checkUpdates)).toBeDefined();

    await click(control(RESOURCES_COPY.updateLabel("A.zip")));
    expect(callsOf(ipc, "install_resource")).toEqual([
      expect.objectContaining({ versionId: ID, resourceType: "resource_pack", world: null, platform: "modrinth", projectId: "faithful", fileVersionId: "v2" }),
    ]);
    expect(launcher.state.tasks.map((t) => t.title)).toEqual([TASK_TEXT.updateTitle("Faithful 32x")]);
    expect(control(RESOURCES_COPY.updateLabel("A.zip")).getAttribute("aria-busy")).toBe("true");

    // 已在排队的不再排
    await click(control(RESOURCES_COPY.updateAll(1)));
    expect(callsOf(ipc, "install_resource")).toHaveLength(1);
  });

  it("焦点在「检查更新」上时查到更新：焦点交给换上来的「全部更新」，不掉回页面开头", async () => {
    ipc.overrides.set("check_pack_updates", () => checkResult([]));
    await open();
    const check = control(RESOURCES_COPY.checkUpdates);
    check.focus();
    ipc.overrides.set("check_pack_updates", () => checkResult(origins));
    await click(check);
    expect(document.activeElement).toBe(control(RESOURCES_COPY.updateAll(1)));
  });

  it("工程只有一份、又是共用目录的别的实例在用的：行上写可另装，点「另装」先确认再排安装；不算更新，不进全部更新与标签计数", async () => {
    ipc.overrides.set("check_pack_updates", () => checkResult([{ ...origins[0], keeps_current: true }, origins[1]]));
    await open();
    const row = rowStarting(RESOURCES_COPY.resourceTitle, "A.zip");
    expect(row.textContent).toContain(RESOURCES_COPY.alongsideTo("2.0"));
    expect(row.textContent).not.toContain(RESOURCES_COPY.updateTo("2.0"));
    const tab = [...document.querySelectorAll('[role="tab"]')].find((t) => t.textContent?.startsWith(INSTANCE_TAB_LABEL.resources));
    expect(tab?.textContent).not.toContain(PAGE_COPY.updatesBadge(1));
    // 两张卡的卡头都还是「检查更新」
    expect([...document.querySelectorAll("button")].filter((el) => el.getAttribute("aria-label") === RESOURCES_COPY.checkUpdates)).toHaveLength(2);

    await click(control(RESOURCES_COPY.alongsideLabel("A.zip")));
    expect(callsOf(ipc, "install_resource")).toEqual([]);
    const dialog = document.querySelector<HTMLElement>('[role="dialog"]');
    if (dialog === null) throw new Error("没有弹出确认");
    expect(dialog.textContent).toContain(RESOURCES_COPY.alongsideTitle("Faithful 32x", "2.0"));
    expect(dialog.textContent).toContain(RESOURCES_COPY.alongsideBody("A.zip"));
    await click(control(RESOURCES_COPY.alongsideConfirm, dialog));
    expect(callsOf(ipc, "install_resource")).toEqual([
      expect.objectContaining({ versionId: ID, resourceType: "resource_pack", platform: "modrinth", projectId: "faithful", fileVersionId: "v2" }),
    ]);
  });

  it("切回这一页时列表里多出上次检查时没有的文件：再查一次来源；文件没变时不重查", async () => {
    // 切回来之后列表等第一帧画出来才重读：推过一帧
    const away = async () => {
      act(() => nav.replace({ page: "instance", id: ID, tab: "overview" }));
      await flush();
      act(() => nav.replace({ page: "instance", id: ID, tab: "resources" }));
      await act(async () => {
        await vi.advanceTimersByTimeAsync(50);
        await settle(20);
      });
    };
    await open();
    expect(callsOf(ipc, "check_pack_updates")).toHaveLength(1);
    await away();
    expect(callsOf(ipc, "check_pack_updates")).toHaveLength(1);

    // 在资源管理器里放进 D.zip：重读出的列表里有它，上次的检查没有查过它
    packs.resource_packs = [...packs.resource_packs, resource("D.zip", null)];
    const stayTrue: Found = { kind: "resource_pack", file_name: "D.zip", platform: "modrinth", project_id: "stay-true", title: "Stay True", current: version("d1", "1.0", "D.zip"), latest: version("d2", "3.0", "D-3.zip"), keeps_current: false };
    ipc.overrides.set("check_pack_updates", () => checkResult([...origins, stayTrue]));
    await away();
    expect(callsOf(ipc, "check_pack_updates")).toHaveLength(2);
    expect(rowStarting(RESOURCES_COPY.resourceTitle, "D.zip").textContent).toContain(RESOURCES_COPY.updateTo("3.0"));
  });

  it("同一工程并排放着几份：启停换了其中启用着的就再查一次，「更新」跟着新结果挪到会被换下的行；别的包启停不重查", async () => {
    // C.zip 与 A.zip 是同一工程的另一份文件，没启用：更新换下的是启用着的 A.zip，后端只在它上面报
    const lite: Found = { kind: "resource_pack", file_name: "C.zip", platform: "modrinth", project_id: "faithful", title: "Faithful 32x", current: version("v0", "0.9", "C.zip"), latest: null, keeps_current: false };
    ipc.overrides.set("check_pack_updates", () => checkResult([...origins, lite]));
    await open();
    expect(callsOf(ipc, "check_pack_updates")).toHaveLength(1);
    expect(rowStarting(RESOURCES_COPY.resourceTitle, "C.zip").textContent).not.toContain(RESOURCES_COPY.updateTo("2.0"));

    await click(control(RESOURCES_COPY.toggleLabel("B.zip", true)));
    expect(callsOf(ipc, "check_pack_updates")).toHaveLength(1);

    // 两份都启用着时更新两份都换下，后端两份都报
    ipc.overrides.set("check_pack_updates", () => checkResult([...origins, { ...lite, latest: origins[0].latest }]));
    await click(control(RESOURCES_COPY.toggleLabel("C.zip", false)));
    expect(callsOf(ipc, "check_pack_updates")).toHaveLength(2);
    expect(rowStarting(RESOURCES_COPY.resourceTitle, "C.zip").textContent).toContain(RESOURCES_COPY.updateTo("2.0"));
    expect(control(RESOURCES_COPY.updateLabel("C.zip"))).toBeDefined();
    // 两行换下的是同一批、排的是同一条任务：卡头与标签都按工程计
    expect(control(RESOURCES_COPY.updateAll(1))).toBeDefined();
    const tab = [...document.querySelectorAll('[role="tab"]')].find((t) => t.textContent?.startsWith(INSTANCE_TAB_LABEL.resources));
    expect(tab?.textContent).toContain(PAGE_COPY.updatesBadge(1));
    await click(control(RESOURCES_COPY.updateAll(1)));
    expect(callsOf(ipc, "install_resource")).toHaveLength(1);
  });

  it("打开实例页后还没进过这一页、期间在游戏里换了并排几份里启用的那份：第一次进这一页就再查一次，「更新」挪到会被换下的行", async () => {
    // 检查时启用着 A.zip：更新报在它上面
    const lite: Found = { kind: "resource_pack", file_name: "C.zip", platform: "modrinth", project_id: "faithful", title: "Faithful 32x", current: version("v0", "0.9", "C.zip"), latest: null, keeps_current: false };
    ipc.overrides.set("check_pack_updates", () => checkResult([...origins, lite]));
    await open("overview");
    expect(callsOf(ipc, "check_pack_updates")).toHaveLength(1);

    // 在游戏里停用 A.zip、启用 C.zip：此刻更新换下的是 C.zip
    packs.resource_packs = [resource("A.zip", null), resource("B.zip", 2), resource("C.zip", 1)];
    ipc.overrides.set("check_pack_updates", () => checkResult([{ ...origins[0], latest: null }, origins[1], { ...lite, latest: origins[0].latest }]));
    act(() => nav.replace({ page: "instance", id: ID, tab: "resources" }));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(50);
      await settle(20);
    });
    expect(callsOf(ipc, "check_pack_updates")).toHaveLength(2);
    expect(rowStarting(RESOURCES_COPY.resourceTitle, "C.zip").textContent).toContain(RESOURCES_COPY.updateTo("2.0"));
    // A.zip 行上的标签正在淡出（退场中的那层带 inert），不算
    const stale = rowStarting(RESOURCES_COPY.resourceTitle, "A.zip").cloneNode(true) as HTMLElement;
    for (const gone of stale.querySelectorAll("[inert]")) gone.remove();
    expect(stale.textContent).not.toContain(RESOURCES_COPY.updateTo("2.0"));
  });

  it("列表没重读、检查之后游戏里又换了并排几份里启用的那份：为这份列表只重查一次，不一直查下去", async () => {
    const lite: Found = { kind: "resource_pack", file_name: "C.zip", platform: "modrinth", project_id: "faithful", title: "Faithful 32x", current: version("v0", "0.9", "C.zip"), latest: null, keeps_current: false };
    ipc.overrides.set("check_pack_updates", () => checkResult([...origins, lite]));
    await open();
    expect(callsOf(ipc, "check_pack_updates")).toHaveLength(1);

    // 游戏里换成 C.zip，列表不重读；之后的检查都照盘上的启用状态给，与这份列表对不上
    packs.resource_packs = [resource("A.zip", null), resource("B.zip", 2), resource("C.zip", 1)];
    await click(control(RESOURCES_COPY.checkUpdates));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(50);
      await settle(20);
    });
    expect(callsOf(ipc, "check_pack_updates")).toHaveLength(3);
  });

  it("离开这一页期间列表缓存被丢掉（这个实例的一局退出）：切回来读到的第一份列表里有新文件，同样再查一次来源", async () => {
    await open();
    expect(callsOf(ipc, "check_pack_updates")).toHaveLength(1);
    act(() => nav.replace({ page: "instance", id: ID, tab: "overview" }));
    await flush();
    // 游戏退出让实例内容失效：没人在看的资源列表直接丢掉，来源检查不失效
    await act(async () => {
      emit(GAME_EXIT_EVENT, { session_id: "launch-here", version_id: ID, exit_code: 0, crashed: false, killed: false, duration_ms: 60_000 });
      await settle(20);
    });
    packs.resource_packs = [...packs.resource_packs, resource("D.zip", null)];
    const stayTrue: Found = { kind: "resource_pack", file_name: "D.zip", platform: "modrinth", project_id: "stay-true", title: "Stay True", current: version("d1", "1.0", "D.zip"), latest: version("d2", "3.0", "D-3.zip"), keeps_current: false };
    ipc.overrides.set("check_pack_updates", () => checkResult([...origins, stayTrue]));
    act(() => nav.replace({ page: "instance", id: ID, tab: "resources" }));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(50);
      await settle(20);
    });
    expect(callsOf(ipc, "check_pack_updates")).toHaveLength(2);
    expect(rowStarting(RESOURCES_COPY.resourceTitle, "D.zip").textContent).toContain(RESOURCES_COPY.updateTo("3.0"));
  });

  it("打开实例页后还没进过这一页、期间放进了新文件：第一次读到的列表里就有它，同样再查一次来源", async () => {
    await open("overview");
    expect(callsOf(ipc, "check_pack_updates")).toHaveLength(1);
    packs.resource_packs = [...packs.resource_packs, resource("D.zip", null)];
    const stayTrue: Found = { kind: "resource_pack", file_name: "D.zip", platform: "modrinth", project_id: "stay-true", title: "Stay True", current: version("d1", "1.0", "D.zip"), latest: version("d2", "3.0", "D-3.zip"), keeps_current: false };
    ipc.overrides.set("check_pack_updates", () => checkResult([...origins, stayTrue]));
    act(() => nav.replace({ page: "instance", id: ID, tab: "resources" }));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(50);
      await settle(20);
    });
    expect(callsOf(ipc, "check_pack_updates")).toHaveLength(2);
    expect(rowStarting(RESOURCES_COPY.resourceTitle, "D.zip").textContent).toContain(RESOURCES_COPY.updateTo("3.0"));
  });

  it("重查回来仍不在查过之列的文件不再为它重查", async () => {
    packs.resource_packs = [...packs.resource_packs, resource("E.zip", null)];
    // 后端读不出 E.zip 的名字，从不在查过之列
    ipc.overrides.set("check_pack_updates", () => {
      const result = checkResult(origins);
      return { ...result, checked: result.checked.filter((c) => c.file_name !== "E.zip") };
    });
    await open();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(50);
      await settle(20);
    });
    expect(callsOf(ipc, "check_pack_updates")).toHaveLength(2);
  });

  it("查看详情到发现页打开这个工程并选好当前实例；认不出来源的带原因禁用", async () => {
    await open();
    await click(control(MORE_MENU_LABEL, rowStarting(RESOURCES_COPY.resourceTitle, "B.zip")));
    const unknown = control(RESOURCES_COPY.viewDetails);
    expect(unknown.getAttribute("aria-disabled")).toBe("true");
    await click(unknown);
    expect(nav.route.page).toBe("instance");

    // 前一个菜单点了禁用项不收起，取刚打开的这一个里的
    await click(control(MORE_MENU_LABEL, rowStarting(RESOURCES_COPY.shaderTitle, "BSL.zip")));
    const items = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].filter((el) => el.textContent === RESOURCES_COPY.viewDetails);
    await click(items[items.length - 1]);
    expect(nav.route).toEqual({ page: "discover", kind: "shader", forInstance: ID, open: { platform: "modrinth", projectId: "bsl" } });
  });
});

it("从本地添加：一次选中的几个 .zip 一起交给添加命令", async () => {
  ipc.overrides.set("add_local_packs", (args) => (args.paths as string[]).map((source) => ({ status: "ok", source, file_name: source.split("\\").at(-1), kind: "resource_pack" })));
  vi.mocked(pickFiles).mockClear();
  vi.mocked(pickFiles).mockResolvedValueOnce(["D:\\下载\\Faithful.zip", "D:\\下载\\Stay True.zip"]);
  await open();
  await click(control(RESOURCES_COPY.addResource));
  await click(control(RESOURCES_COPY.addZip));
  expect(vi.mocked(pickFiles)).toHaveBeenCalledTimes(1);
  expect(callsOf(ipc, "add_local_packs")).toEqual([{ id: ID, paths: ["D:\\下载\\Faithful.zip", "D:\\下载\\Stay True.zip"] }]);
});

it("实例被任务占着时，「添加光影」菜单里从本地添加带原因禁用，去发现页照常可用", async () => {
  bootOverrides(ipc, { instances: [instanceDto(ID, { loaders: [{ kind: "fabric", version: "0.16.10" }], activity: "renaming" })] });
  vi.mocked(pickFiles).mockClear();
  await open();
  await click(control(RESOURCES_COPY.addShader));
  expect(control(RESOURCES_COPY.addZip).getAttribute("aria-disabled")).toBe("true");
  expect(control(RESOURCES_COPY.addFolder).getAttribute("aria-disabled")).toBe("true");
  await click(control(RESOURCES_COPY.addZip));
  expect(vi.mocked(pickFiles)).not.toHaveBeenCalled();
  await click(control(RESOURCES_COPY.findShader));
  expect(nav.route).toEqual({ page: "discover", kind: "shader", forInstance: ID });
});

it("停在资源标签时拖进窗口、认出是资源包的 .zip 交给添加命令，按结果给通知", async () => {
  ipc.overrides.set("identify_local_file", () => ({ kind: "resource_pack", folder: null }));
  ipc.overrides.set("add_local_packs",(args) => (args.paths as string[]).map((source) => ({ status: "ok", source, file_name: source.split("\\").at(-1), kind: "resource_pack" })));
  await open();
  await act(async () => {
    for (const handler of [...dropHandlers]) handler({ type: "drop", content: { kind: "files", paths: ["D:\\下载\\Faithful.zip", "D:\\下载\\notes.txt"] } });
    await settle(20);
  });
  expect(callsOf(ipc, "add_local_packs")).toEqual([{ id: ID, paths: ["D:\\下载\\Faithful.zip"] }]);
  expect(launcher.state.toasts.map((t) => [t.tone, t.title])).toContainEqual(["success", TOAST_COPY.packAdded("Faithful.zip")]);
});
