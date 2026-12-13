// @vitest-environment jsdom
// @module-tag heavy-page
// 设置页常规分区：「界面」卡只在可选的语言不止一种时出现、语言的选择与写入、换了语言之后的重新加载，以及分区按片订阅（游戏运行时每批日志都换一次状态，设置行不该跟着重渲染）。
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../../art/illustrations/test-canvas";
import { UI_LANGUAGES, type ConfigDto, type UiLanguage } from "../../../ipc/config";
import { IpcError } from "../../../ipc/errors";
import type { RepairResultDto } from "../../../ipc/instances";
import { GAME_LOG_EVENT } from "../../../ipc/launch";
import type { UpdateDto, UpdaterInfoDto } from "../../../ipc/system";
import { APP_NAME } from "../../../lib/app-info";
import { OverlayRoot } from "../../../shell/overlay";
import { ShellProvider, useNav, type NavApi } from "../../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../../state/appearance";
import { LauncherProvider, useLauncher, useLauncherSelector, type LauncherApi } from "../../../state/launcher";
import { sessionById } from "../../../state/selectors";
import { useUpdater, type UpdaterApi } from "../../../state/updater/useUpdater";
import { focusByKeyboard, render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../../test/dom";
import type { IpcArgs, IpcRecorder } from "../../../test/fake-bridge";
import { bootOverrides, callsOf, configDto, deferred, emit, instanceDto, resetRecorder, settle } from "../../../test/launcher";
import SettingsPage from "../index";
import { InterfaceCard } from "./General";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../../ipc/bridge", async (orig) => (await import("../../../test/fake-bridge")).fakeBridge(await orig(), ipc));

// 此刻挂着让位的容器：jsdom 不做布局，让位本身在这里测不了，只核对挂在了哪一行；挂载照常交给真实现
const reflowing = vi.hoisted(() => new Set<Element>());
vi.mock("../../../lib/reflow", async (orig) => {
  const real = await orig<typeof import("../../../lib/reflow")>();
  const { useCallback } = await import("react");
  return {
    ...real,
    useReflow: <T extends HTMLElement>(spring?: Parameters<typeof real.useReflow>[0]) => {
      const ref = real.useReflow<T>(spring);
      return useCallback(
        (el: T | null) => {
          if (el === null) return;
          reflowing.add(el);
          const stop = ref(el);
          return () => {
            reflowing.delete(el);
            if (typeof stop === "function") stop();
          };
        },
        [ref],
      );
    },
  };
});

// jsdom 的 location.reload 不能替换：整个界面的重新加载只记次数，能不能重新加载照真实现判
const reloadUi = vi.hoisted(() => vi.fn<() => void>());
vi.mock("../../../state/ui-reload", async (orig) => ({ ...(await orig<typeof import("../../../state/ui-reload")>()), reloadUi }));

const renders = vi.hoisted(() => ({ SettingRow: 0 }));

// 设置行换成计数外壳：分区里的每个设置行组件只要重渲染，都会带着新的 props 重渲染它的 SettingRow。
vi.mock("../../../ui/SettingRow", async (orig) => {
  const mod = await orig<typeof import("../../../ui/SettingRow")>();
  return {
    ...mod,
    SettingRow: (props: Parameters<typeof mod.SettingRow>[0]) => {
      renders.SettingRow += 1;
      return mod.SettingRow(props);
    },
  };
});

const ZH_DESC = "界面、通知与崩溃诊断使用的语言";
const RELOAD_NOTE = "更改将在重新加载界面后生效";

let view: Rendered | undefined;
let nav: NavApi;
let launcher: LauncherApi;
let updater: UpdaterApi;
let config: ConfigDto;

// 整份订阅放在与页面平级的探针里：放进页面的父级会让整页随每次状态变化重渲染，数不出分区自己的订阅
function Probe() {
  launcher = useLauncher();
  return null;
}

function Harness() {
  nav = useNav();
  return nav.route.page === "settings" ? <SettingsPage route={nav.route} /> : null;
}

const flush = () =>
  act(async () => {
    await settle(20);
  });

async function mountGeneral() {
  view = render(
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          <Harness />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>,
  );
  await flush();
  act(() => nav.go({ page: "settings", section: "general" }));
  await flush();
}

/** 「界面」卡里的语言行要读设置，设置读到之后再挂。 */
function InterfaceCardHarness({ languages }: { languages: readonly UiLanguage[] }) {
  const loaded = useLauncherSelector((state) => state.settings !== null);
  return loaded ? <InterfaceCard languages={languages} /> : null;
}

function UpdaterProbe() {
  updater = useUpdater();
  return null;
}

/** 只挂「界面」卡，可选的语言由用例给。 */
async function mountInterfaceCard(languages: readonly UiLanguage[]) {
  view = render(
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          <UpdaterProbe />
          <InterfaceCardHarness languages={languages} />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>,
  );
  await flush();
}

const all = <E extends Element = HTMLElement>(selector: string): E[] => [...document.querySelectorAll<E>(selector)];

const languageTriggers = () => all<HTMLButtonElement>('button[aria-haspopup="listbox"]').filter((b) => b.getAttribute("aria-label") === "语言");

function languageTrigger(): HTMLButtonElement {
  const [found] = languageTriggers();
  if (found === undefined) throw new Error("找不到语言下拉");
  return found;
}

/** 常规分区里逐张卡片的标题。 */
const cardTitles = () => all('[role="region"][aria-label="常规"] h3').map((h) => h.textContent);

/** 语言所在的卡片：卡片标题「界面」。 */
function interfaceCard(): HTMLElement {
  const heading = all("h2, h3").find((h) => h.textContent === "界面");
  const card = heading?.closest<HTMLElement>('[class*="card"]');
  if (card === undefined || card === null) throw new Error("找不到「界面」卡片");
  return card;
}

/** 界面卡片里写着这句说明的元素所标的语言；没有任何祖先标语言时为 null。 */
function descLang(text: string): string | null {
  const el = [...interfaceCard().querySelectorAll<HTMLElement>("*")].find((e) => e.textContent === text && [...e.children].every((c) => c.textContent !== text));
  if (el === undefined) throw new Error(`界面卡片里没有这句说明：${text}`);
  const tagged = el.closest("[lang]");
  return tagged === null ? null : tagged.getAttribute("lang");
}

const click = async (el: HTMLElement) => {
  act(() => el.click());
  await flush();
};

/** 打开着的下拉里的选项（退场动画中的不算：假定时器下动画不会走完，上一次的列表会留在文档里）。 */
const openOptions = () => all('[role="option"]').filter((o) => o.closest("[data-exiting]") === null);

/** 在语言下拉里选自称为 name 的那一项。 */
async function chooseLanguage(name: string) {
  await click(languageTrigger());
  const option = openOptions().find((o) => o.textContent?.startsWith(name));
  if (option === undefined) throw new Error(`语言下拉里没有「${name}」`);
  await click(option);
}

function reloadButton(): HTMLButtonElement {
  const found = [...interfaceCard().querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === "重新加载");
  if (found === undefined) throw new Error("「界面」卡里没有「重新加载」");
  return found;
}

/** 「重新加载」不可用的原因：键盘聚焦后在提示里写出。 */
async function blockedReason(): Promise<string | null | undefined> {
  expect(reloadButton().getAttribute("aria-disabled")).toBe("true");
  focusByKeyboard(reloadButton());
  await act(async () => {
    await vi.advanceTimersByTimeAsync(1000);
  });
  return document.querySelector('[role="tooltip"]')?.textContent;
}

beforeEach(() => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  stubResizeObserver();
  stubMatchMedia(false);
  stubCanvas();
  renders.SettingRow = 0;
  reloadUi.mockClear();
  config = configDto();
  bootOverrides(ipc, { instances: [instanceDto("生存"), instanceDto("创造")] });
  ipc.overrides.set("get_config", () => config);
  ipc.overrides.set("update_config", (args: IpcArgs) => {
    if (args.language !== undefined) config = { ...config, language: args.language as ConfigDto["language"] };
    if (args.afterLaunch !== undefined) config = { ...config, after_launch: args.afterLaunch as ConfigDto["after_launch"] };
    return null;
  });
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  vi.spyOn(console, "error").mockImplementation(() => undefined);
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  document.documentElement.removeAttribute("data-sk-mode");
  document.documentElement.removeAttribute("data-sk-accent");
  vi.useRealTimers();
});

describe("设置页常规分区：界面语言", () => {
  it("三种语言都能选：「界面」卡排在启动与高级之间", async () => {
    await mountGeneral();
    expect(cardTitles()).toEqual(["启动", "界面", "高级"]);
    expect(languageTriggers()).toHaveLength(1);
  });

  it("可选的只有一种时没得选，这张卡不出现", async () => {
    await mountInterfaceCard(["zh-CN"]);
    expect(languageTriggers()).toEqual([]);
    expect(document.body.textContent).not.toContain(ZH_DESC);
  });

  it("配置里存着早先选的 English：下拉选中它，不改写存的 en-US", async () => {
    config = configDto({ language: "en-US" });
    await mountGeneral();
    expect(languageTrigger().textContent).toBe("English");
    expect(callsOf(ipc, "update_config")).toEqual([]);
    expect(config.language).toBe("en-US");
  });

  it("可选的语言有三种时出现「界面」卡：下拉按自称列出三种、当前的简体中文选中，选另一种照常写进配置", async () => {
    await mountInterfaceCard(UI_LANGUAGES);
    const card = interfaceCard();
    expect(languageTriggers()).toHaveLength(1);
    expect(card.contains(languageTrigger())).toBe(true);
    expect(languageTrigger().textContent).toBe("简体中文");
    expect(descLang(ZH_DESC)).toBe("zh-CN");
    expect(card.textContent).not.toContain(RELOAD_NOTE);

    await click(languageTrigger());
    const options = openOptions();
    expect(options.map((o) => ({ text: o.textContent, selected: o.getAttribute("aria-selected") }))).toEqual([
      { text: "简体中文zh-CN", selected: "true" },
      { text: "Englishen-US", selected: "false" },
      { text: "繁體中文zh-TW", selected: "false" },
    ]);
    await click(options[1]);
    expect(callsOf(ipc, "update_config")).toEqual([{ language: "en-US" }]);
    expect(config.language).toBe("en-US");
  });

  it("换了语言：说明换成那门语言自己的话，行下写明重新加载后生效，按「重新加载」就重新加载界面", async () => {
    await mountInterfaceCard(UI_LANGUAGES);
    await chooseLanguage("繁體中文");
    expect(languageTrigger().textContent).toBe("繁體中文");
    expect(descLang("介面、通知與崩潰診斷所使用的語言")).toBe("zh-TW");
    expect(interfaceCard().textContent).toContain(RELOAD_NOTE);
    expect(reloadUi).not.toHaveBeenCalled();
    await click(reloadButton());
    expect(reloadUi).toHaveBeenCalledTimes(1);
  });

  it("换回界面正在用的语言：不用重新加载，那一行退场", async () => {
    config = configDto({ language: "en-US" });
    await mountInterfaceCard(UI_LANGUAGES);
    expect(reloadButton().closest("[inert]")).toBeNull();
    await chooseLanguage("简体中文");
    expect(config.language).toBe("zh-CN");
    expect(reloadButton().closest("[inert]")).not.toBeNull();
  });

  it("写入失败：选项回到原来的语言，不出现重新加载", async () => {
    ipc.overrides.set("update_config", () => Promise.reject(new IpcError("config_failed", "写不进去")));
    await mountInterfaceCard(UI_LANGUAGES);
    await chooseLanguage("English");
    expect(languageTrigger().textContent).toBe("简体中文");
    expect(interfaceCard().textContent).not.toContain(RELOAD_NOTE);
    expect(launcher.state.toasts.map((x) => x.title)).toEqual(["无法保存「语言」"]);
  });

  it("下载任务进行中：「重新加载」不可用并写明原因，点了不重新加载；任务结束后可用", async () => {
    const repairing = deferred<RepairResultDto>();
    ipc.overrides.set("repair_instance", () => repairing.promise);
    config = configDto({ language: "en-US" });
    await mountInterfaceCard(UI_LANGUAGES);
    await act(async () => {
      await launcher.actions.repairInstance("生存");
      await settle();
    });
    expect(await blockedReason()).toBe("下载任务进行中，暂时无法重新加载");
    await click(reloadButton());
    expect(reloadUi).not.toHaveBeenCalled();

    await act(async () => {
      repairing.resolve({ reinstalled: false, libraries: 0, assets: 0, natives: 0, missing_assets: undefined });
      await settle(20);
    });
    await click(reloadButton());
    expect(reloadUi).toHaveBeenCalledTimes(1);
  });

  it("游戏运行中：「重新加载」不可用，原因是游戏", async () => {
    ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
    config = configDto({ language: "en-US" });
    await mountInterfaceCard(UI_LANGUAGES);
    await act(async () => {
      await launcher.actions.launch("创造");
      await settle();
    });
    expect(await blockedReason()).toBe("游戏运行中，暂时无法重新加载");
    await click(reloadButton());
    expect(reloadUi).not.toHaveBeenCalled();
  });

  it("启动器更新下载中：「重新加载」不可用，原因是更新；下载完可用", async () => {
    const update: UpdateDto = { version: "0.2.0", current_version: "0.1.0", notes: null, date: null, channel: "stable", switch: false };
    const info: UpdaterInfoDto = {
      current_version: "0.1.0",
      supported: true,
      unsupported_reason: null,
      package_channel: "stable",
      preference: "stable",
      relation: "same",
      available: update,
      channel_heads: [],
      refused: [],
      downloaded_version: null,
      downloaded_channel: null,
      downloaded_intent: null,
      install_on_exit: false,
      switch: null,
    };
    const downloading = deferred<UpdateDto>();
    ipc.overrides.set("updater_info", () => info);
    ipc.overrides.set("download_update", () => downloading.promise);
    config = configDto({ language: "en-US" });
    await mountInterfaceCard(UI_LANGUAGES);
    act(() => void updater.download());
    await flush();
    expect(await blockedReason()).toBe(`${APP_NAME}更新进行中，暂时无法重新加载`);
    await click(reloadButton());
    expect(reloadUi).not.toHaveBeenCalled();

    ipc.overrides.set("updater_info", () => ({ ...info, downloaded_version: "0.2.0", downloaded_channel: "stable", downloaded_intent: "update" }));
    await act(async () => {
      downloading.resolve(update);
      await settle(20);
    });
    await click(reloadButton());
    expect(reloadUi).toHaveBeenCalledTimes(1);
  });
});

describe("设置页常规分区：游戏启动后关闭与自动备份", () => {
  const NOTE = `「游戏启动后」已设为「关闭${APP_NAME}」，游戏退出时不自动备份存档`;
  // 退场中的提醒行带 inert：假定时器下淡出走不完，节点会留在文档里，不算在页面上
  const page = () => {
    const copy = document.body.cloneNode(true) as HTMLElement;
    for (const leaving of copy.querySelectorAll("[inert]")) leaving.remove();
    return copy.textContent;
  };
  const noteHost = () => {
    const note = [...document.querySelectorAll<HTMLElement>("span")].find((el) => el.textContent === NOTE);
    if (note === undefined || note.parentElement === null) throw new Error("没有提醒行");
    return note.parentElement;
  };
  const radio = (label: string) => {
    const found = [...document.querySelectorAll<HTMLElement>('[role="radio"]')].find((el) => el.textContent === label);
    if (found === undefined) throw new Error(`找不到选项「${label}」`);
    return found;
  };
  const choose = async (label: string) => {
    act(() => radio(label).click());
    await flush();
  };

  it("选最小化：说明写进程起来后，不写游戏窗口出现后（拿到进程就最小化，这时窗口还没出来）", async () => {
    await mountGeneral();
    await choose("最小化");
    expect(page()).toContain("游戏进程启动后最小化到任务栏，游戏退出后还原窗口");
    expect(page()).not.toContain("游戏窗口出现后");
  });

  it("开着自动备份时选关闭：设置下方写明不会备份，换回别的选项这行就没了", async () => {
    await mountGeneral();
    expect(page()).not.toContain(NOTE);
    await choose(`关闭${APP_NAME}`);
    expect(page()).toContain(NOTE);
    await choose("最小化");
    expect(page()).not.toContain(NOTE);
  });

  it("提醒行出现时淡入并从略小处落到位，换走时退场期间不可交互", async () => {
    await mountGeneral();
    act(() => radio(`关闭${APP_NAME}`).click());
    expect([noteHost().style.opacity, noteHost().style.transform]).toEqual(["0", "scale(0.98)"]);
    await flush();
    const host = noteHost();
    await choose("最小化");
    expect(host.hasAttribute("inert")).toBe(true);
  });

  it("配置里本来就是关闭：打开设置页就有这行，跟着页面入场，不单独淡入", async () => {
    config = configDto({ after_launch: "close" });
    await mountGeneral();
    expect(page()).toContain(NOTE);
    expect(noteHost().style.opacity).toBe("1");
  });

  it("自动备份关着时选关闭：没有要提醒的", async () => {
    config = configDto({ after_launch: "close", world_backup: { auto: false, keep_per_world: 5, max_total_gb: 20 } });
    await mountGeneral();
    expect(page()).not.toContain(NOTE);
  });

  it("「游戏启动后」的说明随选项变高变矮：这一行开着让位，刚点的分段控件从旧位置滑到新位置，不随竖向居中一帧挪开；说明不变的下一行不开", async () => {
    await mountGeneral();
    /** 标题为 title 的设置行：行 > 标题说明列 > 标题。 */
    const row = (title: string) => {
      const heading = [...document.querySelectorAll<HTMLElement>('[id$="-title"]')].find((el) => el.textContent === title);
      const found = heading?.parentElement?.parentElement;
      if (found === undefined || found === null) throw new Error(`找不到设置行「${title}」`);
      return found;
    };
    const afterLaunch = row("游戏启动后");
    expect(afterLaunch.querySelector('[role="radiogroup"]')?.getAttribute("aria-label")).toBe("游戏启动后");
    expect(reflowing.has(afterLaunch)).toBe(true);
    expect(reflowing.has(row("游戏语言跟随系统语言"))).toBe(false);
    expect(reflowing.has(row("跳过首次无障碍引导"))).toBe(false);
    // 换到会多出提醒行的选项后让位仍挂在同一行上
    await choose(`关闭${APP_NAME}`);
    expect(page()).toContain(NOTE);
    expect(reflowing.has(row("游戏启动后"))).toBe(true);
  });
});

describe("设置页常规分区：按片订阅", () => {
  it("游戏运行中 20 批日志：四个设置行一次都不重渲染；改了「游戏启动后」之后才重渲染", async () => {
    ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
    await mountGeneral();
    expect(all('[role="radiogroup"]').map((g) => g.getAttribute("aria-label"))).toEqual(["游戏启动后"]);
    await act(async () => {
      await launcher.actions.launch("创造");
      await settle();
    });
    expect(launcher.state.sessions).toEqual([expect.objectContaining({ instanceId: "创造", phase: "running" })]);
    const [{ taskId: sessionId }] = launcher.state.sessions;
    const before = renders.SettingRow;
    for (let i = 1; i <= 20; i++) {
      act(() => {
        emit(GAME_LOG_EVENT, { session_id: sessionId, version_id: "创造", lines: [{ level: "info", source: "game", text: `第 ${i} 行` }] });
      });
    }
    expect(sessionById(launcher.state, sessionId)?.logs).toHaveLength(20);
    expect(renders.SettingRow).toBe(before);

    // 经状态层改：「游戏启动后」一行订阅着这一项，计数确实数得到重渲染
    await act(async () => {
      await launcher.actions.updateSettings({ afterLaunch: "minimize" });
      await settle();
    });
    expect(renders.SettingRow).toBeGreaterThan(before);
  });
});
