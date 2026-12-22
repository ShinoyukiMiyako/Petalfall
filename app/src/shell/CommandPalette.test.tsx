// @vitest-environment jsdom
// @module-tag heavy-page
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { stubCanvas } from "../art/illustrations/test-canvas";
import { LAUNCH_COPY, PAGE_LABEL, SETTINGS_SECTION_LABEL } from "../copy/flows";
import { PACK_CHECK_COPY } from "../copy/pack-follow";
import { fade } from "../lib/motion";
import { REFLOW_PAUSED_ATTR } from "../lib/reflow";
import type { Appearance } from "../domain/types";
import { IpcError } from "../ipc/errors";
import type { ConfigDto } from "../ipc/config";
import { mockInvoke, resetMocks } from "../ipc/mock";
import type { InstanceDto } from "../ipc/instances";
import { GAME_EXIT_EVENT, type GameExitEvent } from "../ipc/launch";
import type { LaunchEntry } from "../launch/useLaunch";
import { consumeOpenSkinDialog } from "../state/account-intent";
import { DEFAULT_APPEARANCE, AppearanceProvider } from "../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../state/launcher";
import { activeAccount } from "../state/selectors";
import { startSession } from "../state/session";
import { fakeAnimate, keydown, render, stubMatchMedia, stubMediaQueries, stubResizeObserver, type Rendered } from "../test/dom";
import type { IpcRecorder } from "../test/fake-bridge";
import { accountDto, bootOverrides, callsOf, emit, instanceDto, resetRecorder, settle } from "../test/launcher";
import { ChromeProvider, type ChromeApi } from "./chrome";
import { CommandPalette, currentInstanceEntries, currentInstanceId } from "./CommandPalette";
import { PALETTE_COPY } from "../copy/shell";
import { OverlayRoot } from "./overlay";
import { pickFile } from "./platform";
import { ShellProvider, useNav, useShell, type NavApi, type ShellApi } from "./shell";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

vi.mock("./platform", async (orig) => {
  const actual = await orig<typeof import("./platform")>();
  return { ...actual, pickFile: vi.fn(actual.pickFile) };
});

const launchOverride = vi.hoisted(() => ({ current: null as ((orig: LaunchEntry) => LaunchEntry) | null }));
vi.mock("../launch/useLaunch", async (orig) => {
  const mod = await orig<typeof import("../launch/useLaunch")>();
  return {
    ...mod,
    useLaunch: (instanceId: string) => {
      const entry = mod.useLaunch(instanceId);
      return launchOverride.current === null ? entry : launchOverride.current(entry);
    },
  };
});

// 挂了让位的容器。jsdom 不做布局，让位本身在这里不动，只记下谁挂了它
const reflowed = vi.hoisted(() => new Set<Element>());
vi.mock("../lib/reflow", async (orig) => {
  const mod = await orig<typeof import("../lib/reflow")>();
  const { useCallback } = await import("react");
  return {
    ...mod,
    useReflow: <T extends HTMLElement>(spring: Parameters<typeof mod.useReflow>[0] = "settle") => {
      const real = mod.useReflow<T>(spring);
      return useCallback(
        (el: T | null) => {
          if (el !== null) reflowed.add(el);
          return real(el);
        },
        [real],
      );
    },
  };
});

let view: Rendered | undefined;
let config: ConfigDto;
let nav: NavApi;
let shell: ShellApi;
let launcher: LauncherApi;
const chrome: ChromeApi = { scrollContentToTop: vi.fn(), focusContent: vi.fn() };

function Probe() {
  nav = useNav();
  shell = useShell();
  launcher = useLauncher();
  return null;
}

const flush = () =>
  act(async () => {
    await settle();
  });

async function mount(appearance: Appearance = DEFAULT_APPEARANCE) {
  view = render(
    <AppearanceProvider initial={appearance}>
      <LauncherProvider>
        <ShellProvider>
          <ChromeProvider value={chrome}>
            <Probe />
            <button type="button" id="before">
              之前的焦点
            </button>
            <CommandPalette />
            <OverlayRoot />
          </ChromeProvider>
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>,
  );
  await flush();
}

const input = () => {
  const el = document.querySelector<HTMLInputElement>("[role='combobox']");
  if (el === null) throw new Error("命令面板没有打开");
  return el;
};

function type(value: string) {
  const el = input();
  act(() => {
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    if (setter === undefined) throw new Error("取不到 value 的 setter");
    setter.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

const options = () => [...document.querySelectorAll<HTMLElement>("[role='option']")];
const activeLabel = () => document.querySelector("[role='option'][aria-selected='true']")?.textContent;

beforeEach(async () => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  resetMocks();
  config = await mockInvoke<ConfigDto>("get_config");
  stubResizeObserver();
  stubMatchMedia(false);
  stubCanvas();
  bootOverrides(ipc, {
    config,
    accounts: [accountDto(), accountDto({ uuid: "00000000-0000-0000-0000-00000000a002", name: "Alex" })],
    instances: [instanceDto("生存", { last_played_at: 100 }), instanceDto("创造", { last_played_at: 900 }), instanceDto("空岛")],
  });
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("set_current_account", () => null);
  vi.mocked(chrome.focusContent).mockClear();
  vi.mocked(chrome.scrollContentToTop).mockClear();
  reflowed.clear();
});
afterEach(() => {
  view?.unmount();
  view = undefined;
  launchOverride.current = null;
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("命令面板", () => {
  it("空查询：实例按最近游玩排在最前，没有资源组", async () => {
    await mount();
    act(() => shell.openPalette());
    await flush();
    expect(document.activeElement).toBe(input());
    const labels = options().map((o) => o.textContent);
    expect(labels.slice(0, 3).map((l) => l?.split(/1\.21\.1|当前实例/)[0])).toEqual(["创造", "生存", "空岛"]);
    expect(labels.some((l) => l?.startsWith("在发现中搜索"))).toBe(false);
  });

  it("空查询：组标题写「最近游玩」；实例多于 5 个时组末给出总数并通往实例库，输入后标题恢复、入口收起", async () => {
    const names = ["甲", "乙", "丙", "丁", "戊", "己", "庚"];
    bootOverrides(ipc, { config, accounts: [accountDto()], instances: names.map((name, i) => instanceDto(name, { last_played_at: 100 + i })) });
    await mount();
    act(() => shell.openPalette());
    await flush();
    const first = () => {
      const group = document.querySelector<HTMLElement>("[role='listbox'] [role='group']");
      if (group === null) throw new Error("结果列表里没有分组");
      return { label: group.getAttribute("aria-label"), rows: [...group.querySelectorAll<HTMLElement>("[role='option']")] };
    };
    expect(first().label).toBe(PALETTE_COPY.recentInstances);
    expect(first().rows).toHaveLength(6);
    expect(first().rows[0].textContent?.startsWith("庚")).toBe(true);
    expect(first().rows[5].textContent).toBe(PALETTE_COPY.viewAllInstances(7));

    type("甲");
    expect(first().label).toBe(PALETTE_COPY.groups.instance);
    expect(first().rows.map((row) => row.textContent?.startsWith("甲"))).toEqual([true]);

    type("");
    act(() => first().rows[5].click());
    await flush();
    expect(nav.route).toEqual({ page: "library" });
  });

  it("实例不多于 5 个时已全部列出，不给去看全部的入口", async () => {
    const names = ["甲", "乙", "丙", "丁", "戊"];
    bootOverrides(ipc, { config, accounts: [accountDto()], instances: names.map((name, i) => instanceDto(name, { last_played_at: 100 + i })) });
    await mount();
    act(() => shell.openPalette());
    await flush();
    expect(options().map((o) => o.textContent)).not.toContain(PALETTE_COPY.viewAllInstances(5));
  });

  it.each<[string, "screenshots" | "resourcepacks" | "shaders"]>([
    ["截图", "screenshots"],
    ["resourcepacks", "resourcepacks"],
    ["guangying", "shaders"],
    ["shaders", "shaders"],
  ])("资源库按检索词直达页签 %s", async (query, tab) => {
    await mount();
    act(() => shell.openPalette(query));
    await flush();
    expect(activeLabel()?.startsWith(PALETTE_COPY.resourceTabs[tab])).toBe(true);
    expect(options().map((option) => option.textContent)).toContain(PAGE_LABEL.resources);
    keydown(input(), "Enter");
    expect(nav.route).toEqual({ page: "resources", tab });
  });

  it("搜索「原版」列出原版实例，不列版本 JSON 缺失、加载器未识别的", async () => {
    const broken = instanceDto("旧电脑拷来的", { status: "broken", broken_reason: { kind: "missing_json" }, unrepairable: { kind: "no_record", rename_to: null }, mc_version: null });
    bootOverrides(ipc, { config, accounts: [accountDto()], instances: [instanceDto("空岛"), broken] });
    await mount();
    act(() => shell.openPalette("原版"));
    await flush();
    const listed = (name: string) => options().some((o) => o.textContent?.startsWith(name));
    expect(listed("空岛")).toBe(true);
    expect(listed("旧电脑拷来的")).toBe(false);
    type("旧电脑");
    expect(listed("旧电脑拷来的")).toBe(true);
  });

  it("资源库的拼音和首字母命中总入口", async () => {
    await mount();
    act(() => shell.openPalette("ziyuanku"));
    await flush();
    expect(activeLabel()).toBe(PAGE_LABEL.resources);
    type("zyk");
    keydown(input(), "Enter");
    expect(nav.route).toEqual({ page: "resources" });
  });

  it.each([
    { section: "general", queries: ["语言", "client_id"] },
    { section: "download", queries: ["代理", "镜像", "限速", "CurseForge"] },
    { section: "java", queries: ["独显", "runtime"] },
    { section: "game", queries: ["内存", "memory", "版本隔离", "isolation", "环境变量", "分辨率", "全屏", "JVM 参数", "JVM"] },
    { section: "storage", queries: ["游戏目录", "存档备份", "磁盘占用", "清理缓存", "依赖版本", "storage", "cache", "backup", "huancun", "快取", "备份", "缓存"] },
    { section: "appearance", queries: ["主题", "强调色", "界面缩放", "动画", "zhuti"] },
    { section: "plugins", queries: ["开发者模式", "plugin index"] },
    { section: "about", queries: ["诊断包", "许可证", "更新通道"] },
  ] as const)("按卡片关键词跳转设置分区 $section", async ({ section, queries }) => {
    await mount();
    act(() => shell.openPalette());
    await flush();
    for (const query of queries) {
      type(query);
      expect(activeLabel(), query).toBe(PALETTE_COPY.settingsSection(SETTINGS_SECTION_LABEL[section]));
    }
    keydown(input(), "Enter");
    expect(nav.route).toEqual({ page: "settings", section });
  });

  it.each([null, "D:/pack.mrpack"])("选择本地整合包，取消时留在原页 %s", async (path) => {
    vi.mocked(pickFile).mockResolvedValueOnce(path);
    await mount();
    act(() => shell.openPalette("mrpack"));
    await flush();
    expect(activeLabel()).toBe(PALETTE_COPY.importModpack);
    keydown(input(), "Enter");
    await flush();
    expect(pickFile).toHaveBeenCalledWith(expect.objectContaining({ filter: expect.objectContaining({ extensions: ["mrpack", "zip"] }) }));
    expect(nav.route).toEqual(path === null ? { page: "home" } : { page: "discover", kind: "modpack", importFile: path });
  });

  it("在实例库内也能打开空白订阅框", async () => {
    await mount();
    act(() => nav.go({ page: "library" }));
    act(() => shell.openPalette("subscribe"));
    await flush();
    expect(activeLabel()).toBe(PALETTE_COPY.subscribeModpack);
    keydown(input(), "Enter");
    expect(nav.route).toEqual({ page: "library", subscribe: "" });
  });

  it("在线正版账户可直达换肤弹窗", async () => {
    const account = accountDto({ account_type: "microsoft" });
    bootOverrides(ipc, { config, accounts: [account] });
    await mount();
    act(() => shell.openPalette("cape"));
    await flush();
    expect(activeLabel()?.startsWith(PALETTE_COPY.changeSkin)).toBe(true);
    keydown(input(), "Enter");
    expect(consumeOpenSkinDialog()).toBe(account.uuid);
    expect(nav.route).toEqual({ page: "accounts" });
  });

  it("离线账户没有换肤操作", async () => {
    await mount();
    act(() => shell.openPalette("cape"));
    await flush();
    expect(activeLabel()).toBe(PALETTE_COPY.searchDiscover("cape"));
  });

  it("输入查询后高亮回到第一项；↑ 从第一项循环到最后一项「在发现中搜索」", async () => {
    await mount();
    act(() => shell.openPalette());
    await flush();
    type("生存");
    expect(activeLabel()?.startsWith("生存")).toBe(true);
    keydown(input(), "ArrowUp");
    expect(activeLabel()).toBe(PALETTE_COPY.searchDiscover("生存"));
  });

  it("Enter 执行导航：面板关闭，路由切过去，焦点交给内容区", async () => {
    await mount();
    act(() => shell.openPalette("空岛"));
    await flush();
    keydown(input(), "Enter");
    await flush();
    expect(shell.palette.open).toBe(false);
    expect(nav.route).toEqual({ page: "instance", id: "空岛", tab: "overview" });
    expect(chrome.focusContent).toHaveBeenCalledTimes(1);
  });

  it("切换账户：调用切换并弹成功通知，不导航", async () => {
    await mount();
    act(() => shell.openPalette("alex"));
    await flush();
    expect(activeLabel()?.startsWith(PALETTE_COPY.switchAccount("Alex"))).toBe(true);
    keydown(input(), "Enter");
    await flush();
    expect(callsOf(ipc, "set_current_account")).toEqual([{ uuid: "00000000-0000-0000-0000-00000000a002" }]);
    expect(nav.route).toEqual({ page: "home" });
    expect(chrome.focusContent).not.toHaveBeenCalled();
  });

  it("构建里没有微软登录 client_id：「添加微软账户」写明原因，执行后去设置的常规分区，不发起登录", async () => {
    ipc.overrides.set("get_config", () => ({ ...config, has_client_id: false, microsoft_login_available: false }));
    await mount();
    act(() => shell.openPalette("weiruan"));
    await flush();
    expect(activeLabel()).toBe(`${PALETTE_COPY.addMicrosoft}此版本未内置微软登录，在设置中填入 client_id 后可用`);
    keydown(input(), "Enter");
    await flush();
    expect(nav.route).toEqual({ page: "settings", section: "general" });
    expect(callsOf(ipc, "microsoft_login")).toEqual([]);
  });

  it("明暗跟随系统时按眼前画的那一档给出切换：系统深色就给「切换到日樱」，执行后写成日樱、不再跟随", async () => {
    const media = stubMediaQueries({ "(prefers-reduced-motion: reduce)": false, "(prefers-color-scheme: dark)": true });
    ipc.overrides.set("set_appearance", (args) => ({ mode: "system", accent: "sakura", petals: true, panorama: false, reduce_motion: false, cover_background: "texture", performance_mode: false, ui_scale: "100", log_wrap: false, ...(args.patch as object) }));
    await mount({ ...DEFAULT_APPEARANCE, mode: "system" });
    act(() => shell.openPalette("zhuti"));
    await flush();
    expect(activeLabel()).toBe(PALETTE_COPY.settingsSection(SETTINGS_SECTION_LABEL.appearance));
    keydown(input(), "ArrowDown");
    expect(activeLabel()?.startsWith(PALETTE_COPY.toDay)).toBe(true);
    keydown(input(), "Enter");
    await flush();
    expect(callsOf(ipc, "set_appearance")).toEqual([{ patch: { mode: "day" } }]);
    expect(document.documentElement.getAttribute("data-sk-mode")).toBe("day");
    media["(prefers-color-scheme: dark)"].set(false);
    media["(prefers-color-scheme: dark)"].set(true);
    expect(document.documentElement.getAttribute("data-sk-mode")).toBe("day");
  });

  it.each<[string, InstanceDto["unrepairable"], boolean]>([
    ["补全修得好：给出「修复并启动」", null, true],
    ["补全修不好：不出现「修复并启动」", { kind: "no_record", rename_to: null }, false],
  ])("当前实例损坏，%s", async (_name, unrepairable, offered) => {
    ipc.overrides.set("list_instances", () => [instanceDto("生存", { status: "broken", broken_reason: { kind: "missing_json" }, unrepairable, mc_version: null }), instanceDto("创造")]);
    ipc.overrides.set("get_config", () => ({ ...config, selected_version: "生存" }));
    await mount();
    act(() => shell.openPalette("生存"));
    await flush();
    expect(options().some((o) => o.textContent?.startsWith(LAUNCH_COPY.repairAndLaunch))).toBe(offered);
  });

  it.each<[string, Partial<InstanceDto> | null, boolean]>([
    ["实例照旧完好：照常给出启动", null, true],
    ["实例被重扫成无法通过补全修复：不给启动", { status: "broken", broken_reason: { kind: "missing_json" }, unrepairable: { kind: "no_record", rename_to: null }, mc_version: null }, false],
    ["实例被重扫成整合包没导入完：不给启动", { incomplete: { kind: "modpack", outcome: "pending", started_at: 1_699_000_000_000, spec: null, error: null } }, false],
    ["实例被重扫成修得好的损坏、没有被挡住：照常给出启动", { status: "broken", broken_reason: { kind: "missing_json" } }, true],
    ["实例被重扫成修得好的损坏、它依赖的实例正在运行：不给启动", { status: "broken", broken_reason: { kind: "missing_json" }, base_busy: { id: "创造", activity: "running" } }, false],
    ["实例被重扫成修得好的损坏、后端正在改动它的 Mod：不给启动", { status: "broken", broken_reason: { kind: "missing_json" }, activity: "modifying" }, false],
  ])("当前实例启动失败后，%s", async (_name, rescanned, offered) => {
    ipc.overrides.set("launch_game", () => {
      throw new IpcError("files_offline", "还缺文件", { count: 3 });
    });
    await mount();
    await act(async () => {
      await launcher.actions.launch("生存");
      await settle();
    });
    expect(launcher.state.sessions).toMatchObject([{ instanceId: "生存", phase: "failed" }]);
    if (rescanned !== null) {
      ipc.overrides.set("list_instances", () => [instanceDto("生存", { last_played_at: 100, ...rescanned }), instanceDto("创造", { last_played_at: 900 }), instanceDto("空岛")]);
      await act(async () => {
        await launcher.actions.refreshInstances();
        await settle();
      });
    }
    act(() => shell.openPalette());
    await flush();
    expect(options().some((o) => o.textContent?.startsWith(LAUNCH_COPY.group("生存")))).toBe(offered);
  });

  it("当前实例启动失败后点了修复实例、补全进行中：不给启动，失败会话仍在", async () => {
    ipc.overrides.set("launch_game", () => {
      throw new IpcError("version_broken", "无法读取版本 JSON");
    });
    // 补全一直不返回：实例停在安装中
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    await mount();
    await act(async () => {
      await launcher.actions.launch("生存");
      await settle();
    });
    const target = launcher.actions.failureFix(launcher.state.sessions[0].taskId, "repair");
    if (!("run" in target)) throw new Error("修复实例应是命令类修复动作");
    await act(async () => {
      await target.run();
      await settle();
    });
    expect(callsOf(ipc, "repair_instance")).toHaveLength(1);
    expect(launcher.state.instances.find((i) => i.id === "生存")?.status).toBe("installing");
    expect(launcher.state.sessions).toMatchObject([{ instanceId: "生存", phase: "failed" }]);
    act(() => shell.openPalette());
    await flush();
    const labels = options().map((o) => o.textContent);
    expect(labels.some((l) => l?.startsWith(LAUNCH_COPY.group("生存")))).toBe(false);
    // 「生存」确实是当前实例：不是因为面板没有当前实例才不给
    expect(labels.some((l) => l !== null && l.startsWith("生存") && l.includes(PALETTE_COPY.currentHint))).toBe(true);
  });

  it("两局并存：当前实例取当前那一局，崩溃之后才开的一局进入运行后排在没收起的崩溃卡前面，不看选中的实例", async () => {
    ipc.overrides.set("launch_game", () => ({ pid: 1 }));
    ipc.overrides.set("last_crash", () => null);
    await mount();
    await act(async () => {
      await launcher.actions.launch("生存");
      await settle();
    });
    const crashed = launcher.state.sessions[0];
    act(() => emit(GAME_EXIT_EVENT, { session_id: crashed.taskId, version_id: "生存", exit_code: 1, crashed: true, killed: false, duration_ms: 1000 } satisfies GameExitEvent));
    await flush();
    await act(async () => {
      await launcher.actions.launch("创造");
      await settle();
    });
    expect(launcher.state.sessions.map((s) => [s.instanceId, s.phase])).toEqual([
      ["生存", "crashed"],
      ["创造", "running"],
    ]);
    // 选中崩溃的那个实例：当前实例仍取当前那一局，不跟着选中的走
    await act(async () => {
      await launcher.actions.selectInstance("生存");
      await settle();
    });
    expect(launcher.state.selectedInstanceId).toBe("生存");
    act(() => shell.openPalette());
    await flush();
    const current = options()
      .map((o) => o.textContent)
      .filter((l) => l !== null && l.includes(PALETTE_COPY.currentHint));
    expect(current).toHaveLength(1);
    expect(current[0]?.startsWith("创造")).toBe(true);
  });

  it("Tab 不把焦点带出输入框；Esc 关闭并把焦点还给打开前的元素", async () => {
    await mount();
    const before = document.getElementById("before");
    if (before === null) throw new Error("缺少起始焦点");
    act(() => before.focus());
    act(() => shell.openPalette());
    await flush();
    const tab = keydown(input(), "Tab");
    expect(tab.defaultPrevented).toBe(true);
    keydown(input(), "Escape");
    await flush();
    expect(shell.palette.open).toBe(false);
    expect(document.activeElement).toBe(before);
  });
});

describe("命令面板的开合与后台变化", () => {
  /** 面板层：关闭后退场动画播完前仍挂着，带 data-exiting。假定时器下帧跟着假时钟走，这里的 flush 只推进 0 ms，一帧也不来，退场一直停在半路。 */
  const panels = () => [...document.querySelectorAll<HTMLElement>("[role='dialog']")].map((panel) => ({ panel, exiting: panel.closest("[data-exiting]") !== null }));
  const livePanel = () => {
    const live = panels().filter((p) => !p.exiting);
    if (live.length !== 1) throw new Error(`应当恰好有一个在场的面板，实为 ${live.length} 个`);
    return live[0].panel;
  };
  const optionLabels = (panel: HTMLElement) => [...panel.querySelectorAll<HTMLElement>("[role='option']")].map((o) => o.textContent);
  const liveInput = () => {
    const el = livePanel().querySelector<HTMLInputElement>("[role='combobox']");
    if (el === null) throw new Error("在场的面板里没有输入框");
    return el;
  };

  it("退场途中重新打开：新面板从这次的查询与第一项开始，旧面板照常退场", async () => {
    await mount();
    act(() => shell.openPalette());
    await flush();
    type("生存");
    keydown(input(), "ArrowDown");
    act(() => shell.closePalette());
    act(() => shell.openPalette("空岛"));
    await flush();

    expect(panels().map((p) => p.exiting)).toEqual([true, false]);
    expect(liveInput().value).toBe("空岛");
    expect(livePanel().querySelector("[role='option'][aria-selected='true']")?.textContent?.startsWith("空岛")).toBe(true);
  });

  it("执行后淡出的那一段，条目不跟着状态变：切换账户后退场中的面板仍是执行时的样子", async () => {
    const alex = accountDto({ uuid: "00000000-0000-0000-0000-00000000a002", name: "Alex" });
    ipc.overrides.set("set_current_account", () => {
      ipc.overrides.set("current_account", () => alex);
      return null;
    });
    await mount();
    act(() => shell.openPalette("alex"));
    await flush();
    const before = optionLabels(livePanel());
    expect(before[0]?.startsWith(PALETTE_COPY.switchAccount("Alex"))).toBe(true);

    keydown(input(), "Enter");
    await flush();
    // 状态确实已经换到 Alex：没冻结的话「切换到 Alex」这一条此刻已不在列表里
    expect(activeAccount(launcher.state)?.name).toBe("Alex");
    const [leaving] = panels();
    expect(leaving.exiting).toBe(true);
    expect(optionLabels(leaving.panel)).toEqual(before);
  });

  it("退场途中当前实例变了：淡出中的面板不整块重挂，条目照旧，也不把焦点抢回它的输入框", async () => {
    await mount();
    expect(launcher.state.selectedInstanceId).toBeNull();
    const before = document.getElementById("before");
    if (before === null) throw new Error("缺少起始焦点");
    act(() => before.focus());
    act(() => shell.openPalette("生存"));
    await flush();
    const field = liveInput();
    const shown = optionLabels(livePanel());
    act(() => shell.closePalette());
    expect(document.activeElement).toBe(before);

    // 当前实例从没有变成「生存」：没冻结的话面板换成另一棵子树重挂，「生存」这一条的提示也会变成「当前实例」
    await act(async () => {
      await launcher.actions.selectInstance("生存");
    });
    await flush();
    expect(launcher.state.selectedInstanceId).toBe("生存");
    const [leaving] = panels();
    expect(leaving.exiting).toBe(true);
    expect(leaving.panel.querySelector("[role='combobox']")).toBe(field);
    expect(optionLabels(leaving.panel)).toEqual(shown);
    expect(document.activeElement).toBe(before);
  });

  it("高亮项滚进可见区只在高亮或查询变了时量：后台数据更新引起的重渲染不碰列表", async () => {
    await mount();
    act(() => shell.openPalette());
    await flush();
    const list = livePanel().querySelector<HTMLElement>("[role='listbox']");
    if (list === null) throw new Error("面板里没有结果列表");
    const lookups = vi.spyOn(list, "querySelector");

    ipc.overrides.set("list_instances", () => [instanceDto("生存", { last_played_at: 100 }), instanceDto("创造", { last_played_at: 900 }), instanceDto("空岛"), instanceDto("后来的")]);
    await act(async () => {
      await launcher.actions.reload("instances");
    });
    await flush();
    expect(options().some((o) => o.textContent?.startsWith("后来的"))).toBe(true);
    expect(lookups).not.toHaveBeenCalled();

    keydown(input(), "ArrowDown");
    expect(lookups).toHaveBeenCalledTimes(1);
    type("空");
    expect(lookups).toHaveBeenCalledTimes(2);
  });

  it("面板开着时后台插进新实例：高亮留在原来那一条上，不按下标落到别的条目", async () => {
    await mount();
    act(() => shell.openPalette());
    await flush();
    keydown(input(), "ArrowDown");
    expect(activeLabel()?.startsWith("生存")).toBe(true);

    ipc.overrides.set("list_instances", () => [instanceDto("生存", { last_played_at: 100 }), instanceDto("创造", { last_played_at: 900 }), instanceDto("空岛"), instanceDto("新装的", { last_played_at: 1000 })]);
    await act(async () => {
      await launcher.actions.reload("instances");
    });
    await flush();
    expect(options()[0].textContent?.startsWith("新装的")).toBe(true);
    expect(activeLabel()?.startsWith("生存")).toBe(true);

    // 高亮的那一条没了：按原来的下标落位
    ipc.overrides.set("list_instances", () => [instanceDto("创造", { last_played_at: 900 }), instanceDto("空岛"), instanceDto("新装的", { last_played_at: 1000 })]);
    await act(async () => {
      await launcher.actions.reload("instances");
    });
    await flush();
    expect(activeLabel()?.startsWith("空岛")).toBe(true);
  });

  it("跳到当前所在的页：不导航，把内容区滚回顶部", async () => {
    await mount();
    expect(nav.route).toEqual({ page: "home" });
    act(() => shell.openPalette("主页"));
    await flush();
    expect(activeLabel()).toBe("主页");
    keydown(input(), "Enter");
    await flush();
    expect(nav.route).toEqual({ page: "home" });
    expect(nav.canBack).toBe(false);
    expect(chrome.scrollContentToTop).toHaveBeenCalledTimes(1);

    // 别的页照常导航，不滚动（上一个面板可能还在退场，按键发给在场的那个）
    act(() => shell.openPalette("实例库"));
    await flush();
    keydown(liveInput(), "Enter");
    await flush();
    expect(nav.route).toEqual({ page: "library" });
    expect(chrome.scrollContentToTop).toHaveBeenCalledTimes(1);
  });
});

describe("命令面板的结果列表：后台变化让位，键入过滤整批换上", () => {
  const listbox = () => {
    const el = document.querySelector<HTMLElement>("[role='listbox']");
    if (el === null) throw new Error("命令面板没有结果列表");
    return el;
  };
  const groups = () => [...listbox().querySelectorAll<HTMLElement>("[role='group']")];
  const withInstances = (...names: [string, number | null][]) => names.map(([name, at]) => instanceDto(name, { last_played_at: at }));

  /** 开始记录列表里让位暂停开关的增删。返回取结果的函数：每个元素依次的旧值，打开时是 null，去掉时是 ""。 */
  function watchPauses() {
    const records: MutationRecord[] = [];
    const watcher = new MutationObserver((batch) => records.push(...batch));
    watcher.observe(listbox(), { subtree: true, attributes: true, attributeFilter: [REFLOW_PAUSED_ATTR], attributeOldValue: true });
    onTestFinished(() => watcher.disconnect());
    return () => {
      records.push(...watcher.takeRecords());
      const toggles = new Map<Node, (string | null)[]>();
      for (const record of records) {
        const seen = toggles.get(record.target);
        if (seen === undefined) toggles.set(record.target, [record.oldValue]);
        else seen.push(record.oldValue);
      }
      return toggles;
    };
  }

  /** 后到的行或组淡入走 Web Animations。jsdom 没有：给 div 装一个只记录调用的（不碰 Element.prototype，framer-motion 照旧走 JS）。 */
  function recordFades() {
    const played: { el: Element; frames: Keyframe[]; options: KeyframeAnimationOptions }[] = [];
    Object.defineProperty(HTMLDivElement.prototype, "animate", {
      configurable: true,
      writable: true,
      value: fakeAnimate((el, frames, options) => played.push({ el, frames, options })),
    });
    onTestFinished(() => {
      Reflect.deleteProperty(HTMLDivElement.prototype, "animate");
    });
    return () => played.filter((p) => listbox().contains(p.el));
  }

  const reload = async (instances: ReturnType<typeof withInstances>) => {
    ipc.overrides.set("list_instances", () => instances);
    await act(async () => {
      await launcher.actions.reload("instances");
    });
    await flush();
  };

  it("结果列表与每一组都挂了让位", async () => {
    await mount();
    act(() => shell.openPalette());
    await flush();
    expect(reflowed.has(listbox())).toBe(true);
    expect(groups().length).toBeGreaterThan(1);
    for (const group of groups()) expect(reflowed.has(group)).toBe(true);
  });

  it("键入过滤：列表与在场的各组在这一次提交里开过让位暂停又去掉，结果整批换上，不逐行淡入", async () => {
    const fades = recordFades();
    await mount();
    act(() => shell.openPalette());
    await flush();
    const pauses = watchPauses();

    type("生");
    const toggles = pauses();
    expect(toggles.get(listbox())).toEqual([null, ""]);
    expect(groups().length).toBeGreaterThan(0);
    for (const group of groups()) expect(toggles.get(group)).toEqual([null, ""]);
    expect(listbox().hasAttribute(REFLOW_PAUSED_ATTR)).toBe(false);
    expect(fades()).toEqual([]);
  });

  it("面板开着时后台插进新实例：不暂停让位，插进来的那一行原地淡入，其余行不动", async () => {
    const fades = recordFades();
    await mount();
    act(() => shell.openPalette());
    await flush();
    const pauses = watchPauses();

    await reload(withInstances(["生存", 100], ["创造", 900], ["空岛", null], ["新装的", 1000]));
    expect(options()[0].textContent?.startsWith("新装的")).toBe(true);
    expect(pauses().size).toBe(0);
    const played = fades();
    expect(played.map((p) => [p.el.getAttribute("role"), p.el.textContent?.startsWith("新装的")])).toEqual([["option", true]]);
    expect(played[0].frames).toEqual([{ opacity: 0 }, { opacity: 1 }]);
    // 走的是淡入补间：时长与曲线照搬 fade.in
    expect(played[0].options.duration).toBe(fade.in.duration * 1000);
    expect(played[0].options.easing).toContain(fade.in.ease.join(", "));
  });

  it("整组后到（冷启动时实例列表晚到）：整组淡入，组里的行不再各自淡入", async () => {
    ipc.overrides.set("list_instances", () => []);
    const fades = recordFades();
    await mount();
    act(() => shell.openPalette());
    await flush();
    expect(groups().map((g) => g.getAttribute("aria-label"))).not.toContain(PALETTE_COPY.recentInstances);

    await reload(withInstances(["生存", 100], ["创造", 900]));
    const played = fades();
    expect(played.map((p) => [p.el.getAttribute("role"), p.el.getAttribute("aria-label")])).toEqual([["group", PALETTE_COPY.recentInstances]]);
  });
});

describe("启动前整合包检查中的命令面板条目", () => {
  it("当前实例检查更新时给出跳过并启动与取消检查，不给出普通启动项", async () => {
    ipc.overrides.set("get_config", () => ({ ...config, selected_version: "生存" }));
    const skipCheck = vi.fn();
    const cancelCheck = vi.fn();
    launchOverride.current = (entry) =>
      entry.instance.id === "生存" ? { ...entry, view: { kind: "checking", since: 1000 }, skipCheck, cancelCheck } : entry;
    await mount();

    act(() => shell.openPalette());
    await flush();
    const labels = options().map((o) => o.textContent);
    expect(labels.some((l) => l?.startsWith(LAUNCH_COPY.group("生存")))).toBe(false);
    expect(labels).toContain(`${PACK_CHECK_COPY.skipInstance("生存")}${PACK_CHECK_COPY.shortStatus}`);
    expect(labels).toContain(`${PACK_CHECK_COPY.cancelInstance("生存")}${PACK_CHECK_COPY.shortStatus}`);

    type("tiaoguo");
    expect(activeLabel()).toBe(`${PACK_CHECK_COPY.skipInstance("生存")}${PACK_CHECK_COPY.shortStatus}`);
    keydown(input(), "Enter");
    await flush();
    expect(shell.palette.open).toBe(false);
    expect(skipCheck).toHaveBeenCalledTimes(1);

    act(() => shell.openPalette("quxiao"));
    await flush();
    const live = [...document.querySelectorAll<HTMLElement>("[role='dialog']")].find((el) => el.closest("[data-exiting]") === null);
    if (live === undefined) throw new Error("没有在场的命令面板");
    const liveInput = live.querySelector<HTMLInputElement>("[role='combobox']");
    if (liveInput === null) throw new Error("在场的命令面板缺少输入框");
    expect(live.querySelector("[role='option'][aria-selected='true']")?.textContent).toBe(
      `${PACK_CHECK_COPY.cancelInstance("生存")}${PACK_CHECK_COPY.shortStatus}`,
    );
    keydown(liveInput, "Enter");
    await flush();
    expect(cancelCheck).toHaveBeenCalledTimes(1);
  });

  it("currentInstanceId 在无会话时优先取正在检查的实例，有活动会话时仍以会话为先", async () => {
    await mount();
    const base = launcher.state;
    expect(currentInstanceId({ ...base, selectedInstanceId: "创造", packChecks: { 生存: { quickPlay: null, startedAt: 200, token: 1 } } })).toBe("生存");
    expect(
      currentInstanceId({
        ...base,
        selectedInstanceId: null,
        packChecks: {
          生存: { quickPlay: null, startedAt: 100, token: 1 },
          空岛: { quickPlay: null, startedAt: 300, token: 2 },
        },
      }),
    ).toBe("空岛");
    const session = startSession("创造", "launch-1", { uuid: "u", name: "Steve", kind: "microsoft" }, 500, null);
    expect(
      currentInstanceId({
        ...base,
        selectedInstanceId: "生存",
        sessions: [session],
        packChecks: { 生存: { quickPlay: null, startedAt: 600, token: 3 } },
      }),
    ).toBe("创造");
  });

  it("currentInstanceEntries 在 checking 视图下产出跳过与取消两条动作", async () => {
    await mount();
    const inst = launcher.state.instances.find((i) => i.id === "生存");
    if (inst === undefined) throw new Error("缺少生存实例");
    const skipCheck = vi.fn();
    const cancelCheck = vi.fn();
    const entries = currentInstanceEntries({
      instance: inst,
      view: { kind: "checking", since: 1000 },
      stopping: false,
      failure: null,
      blocked: null,
      repairBlocked: null,
      hint: null,
      launch: vi.fn(),
      cancel: vi.fn(),
      stop: vi.fn(),
      dismiss: vi.fn(),
      openCrash: vi.fn(),
      openLogs: vi.fn(),
      fix: vi.fn(),
      skipCheck,
      cancelCheck,
    });
    expect(entries.map((e) => [e.id, e.label, e.hint, e.navigates])).toEqual([
      ["current:skip-check", PACK_CHECK_COPY.skipInstance("生存"), PACK_CHECK_COPY.shortStatus, false],
      ["current:cancel-check", PACK_CHECK_COPY.cancelInstance("生存"), PACK_CHECK_COPY.shortStatus, false],
    ]);
    entries[0].run();
    entries[1].run();
    expect(skipCheck).toHaveBeenCalledTimes(1);
    expect(cancelCheck).toHaveBeenCalledTimes(1);
  });
});
