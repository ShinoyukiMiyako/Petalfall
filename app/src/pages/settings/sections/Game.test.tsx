// @vitest-environment jsdom
// @module-tag heavy-page
// 设置页「游戏」分区的加载与增删：内存卡按真实结构占位、内存提醒的进出、其他文件夹不放推测高度的骨架、目录行的进出。
// jsdom 不做布局、没有 Web Animations，让位在这里不跑；断言的是加载门的阶段、占位的结构、退场标记（inert）
// 与挂载那一刻的入场样式，以及骨架与内存滑杆等高的样式约定。
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { act } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../../art/illustrations/test-canvas";
import { LOADING_DELAY_MS } from "../../../domain/limits";
import type { GameDirectoryDto } from "../../../ipc/config";
import { IpcError } from "../../../ipc/errors";
import type { InstanceDto, TemplateInfoDto } from "../../../ipc/instances";
import { mockInvoke, resetMocks } from "../../../ipc/mock";
import type { MemoryAdviceDto } from "../../../ipc/system";
import { OverlayRoot } from "../../../shell/overlay";
import { ShellProvider, useNav, type NavApi } from "../../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../../state/appearance";
import { LauncherProvider } from "../../../state/launcher";
import { invalidate } from "../../../state/resource";
import { render, stepFrames, stubMatchMedia, stubResizeObserver } from "../../../test/dom";
import type { IpcRecorder } from "../../../test/fake-bridge";
import { callsOf, deferred, memoryAdviceDto, resetRecorder, settle } from "../../../test/launcher";
import { SETTINGS_COMMANDS, SettingsCommandsProvider, type SettingsCommands } from "../commands";
import { LAUNCH_DEFAULTS_COPY as launchCopy } from "../copy";
import SettingsPage from "../index";
import { resetLaunchDrafts } from "../launch-drafts";
import s from "../settings.module.css";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../../ipc/bridge", async (orig) => (await import("../../../test/fake-bridge")).fakeBridge(await orig(), ipc));

let nav: NavApi;
let removed: string[];

const commands: SettingsCommands = {
  ...SETTINGS_COMMANDS,
  removeGameDirectory: async (path) => {
    removed.push(path);
  },
};

function Harness() {
  nav = useNav();
  return nav.route.page === "settings" ? <SettingsPage route={nav.route} /> : null;
}

const flush = () =>
  act(async () => {
    await settle(20);
  });

const wait = (ms: number) =>
  act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });

/** reduced 为真时按外观里打开了「减少动画」渲染（外观层据此设根部的 MotionConfig）。 */
async function mountGame(reduced = false, section: "game" | "storage" = "game") {
  render(
    <AppearanceProvider initial={{ ...DEFAULT_APPEARANCE, reduceMotion: reduced }}>
      <LauncherProvider>
        <ShellProvider>
          <SettingsCommandsProvider value={commands}>
            <Harness />
          </SettingsCommandsProvider>
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>,
  );
  await flush();
  act(() => nav.go({ page: "settings", section }));
  await flush();
}

/** 按卡头标题找卡片。 */
function card(title: string): HTMLElement {
  const heading = [...document.querySelectorAll("h2, h3")].find((h) => h.textContent === title);
  const found = heading?.closest<HTMLElement>("[data-pad]");
  if (found === undefined || found === null) throw new Error(`找不到卡片「${title}」`);
  return found;
}

function toggle(label: string): HTMLButtonElement {
  const found = [...document.querySelectorAll<HTMLButtonElement>('[role="switch"]')].find((el) => el.getAttribute("aria-label") === label);
  if (found === undefined) throw new Error(`找不到开关「${label}」`);
  return found;
}

function buttonIn(root: HTMLElement, label: string): HTMLButtonElement {
  const found = [...root.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.trim() === label);
  if (found === undefined) throw new Error(`找不到按钮「${label}」`);
  return found;
}

const click = async (el: HTMLElement) => {
  act(() => el.click());
  await flush();
};

/** 在场的元素：退场中的（inert）还在文档里淡出，假定时器下走不完，不算。 */
const live = <E extends Element>(root: ParentNode, selector: string): E[] => [...root.querySelectorAll<E>(selector)].filter((el) => el.closest("[inert]") === null);

beforeEach(() => {
  vi.useFakeTimers();
  resetMocks();
  resetRecorder(ipc);
  resetLaunchDrafts();
  stubResizeObserver();
  stubMatchMedia(false);
  stubCanvas();
  removed = [];
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
  vi.spyOn(console, "info").mockImplementation(() => undefined);
});

describe("游戏 · 卡片之间的让位", () => {
  it("游戏与存储与目录分区的卡片都直接排在载入门的分区卡片栈里：一张变高时由那一层的让位把下面的卡片滑过去，分区不再自己包一层", async () => {
    await mountGame(false, "game");
    const gameCards = ["内存", "版本隔离", "新实例", "默认窗口与全屏", "全局默认启动参数"].map(card);
    const gameStack = gameCards[0].parentElement;
    if (gameStack === null) throw new Error("内存卡片没有父元素");
    expect(gameStack.classList.contains(s.sectionFlow)).toBe(true);
    expect([...gameStack.children]).toEqual(gameCards);

    act(() => nav.go({ page: "settings", section: "storage" }));
    await flush();
    const storageCards = ["游戏目录", "依赖版本", "磁盘占用", "存档备份"].map(card);
    const storageStack = storageCards[0].parentElement;
    if (storageStack === null) throw new Error("游戏目录卡片没有父元素");
    expect(storageStack.classList.contains(s.sectionFlow)).toBe(true);
    expect([...storageStack.children]).toEqual(storageCards);
  });
});

describe("游戏 · 内存卡的加载", () => {
  it("估算没到：卡头副标题占住一行、开关照常可用，说明与滑杆先放不可见的占位；300 ms 后占位露面，到了之后同一刻换成内容", async () => {
    const advice = deferred<MemoryAdviceDto>();
    ipc.overrides.set("memory_advice", () => advice.promise);
    await mountGame();
    const memory = card("内存");
    expect(memory.querySelector("[data-reserve]")).not.toBeNull();
    expect(toggle("自动分配").disabled).toBe(false);
    expect(memory.querySelector('input[type="range"]')).toBeNull();
    // 说明与滑杆两处占位都在、都还不可见：数据很快回来时界面不闪，也不是先 0 高再撑开
    expect(memory.querySelectorAll('[aria-busy="true"]')).toHaveLength(2);
    expect(memory.querySelectorAll("[data-pending]")).toHaveLength(2);
    expect(memory.querySelector(`.${s.memorySkeleton}`)).not.toBeNull();

    await wait(LOADING_DELAY_MS);
    expect(memory.querySelectorAll("[data-pending]")).toHaveLength(0);
    expect(memory.querySelectorAll('[aria-busy="true"]')).toHaveLength(2);

    // 数据在骨架露面后马上到：骨架至少停满 300 ms，期间卡头与说明也不提前换
    await act(async () => {
      advice.resolve(memoryAdviceDto({ total_mb: 16384, available_mb: 9000, recommended_mb: 4096 }));
      await settle(20);
    });
    expect(memory.querySelector('input[type="range"]')).toBeNull();
    expect(memory.querySelector("[data-reserve]")).not.toBeNull();

    await wait(LOADING_DELAY_MS);
    expect(memory.querySelector('input[type="range"]')).not.toBeNull();
    expect(memory.querySelector("[data-reserve]")).toBeNull();
    expect(memory.textContent).toContain("本机共 16 GB，此处为所有实例的默认值");
    expect(memory.textContent).toContain("按每个实例的 Mod 数量与整合包推荐值估算。暂无当前实例，按原版估算，建议 4 GB");
    expect(memory.querySelector('[aria-busy="true"]')).toBeNull();
  });

  it("读不到估算：副标题与说明的占位收起，滑杆的位置换成可重试的错误，开关禁用", async () => {
    ipc.overrides.set("memory_advice", () => {
      throw new Error("查询内存失败");
    });
    await mountGame();
    const memory = card("内存");
    expect(memory.querySelector("[data-reserve]")).toBeNull();
    expect(memory.querySelector('[data-tone="danger"]')?.textContent).toContain("无法读取本机内存信息查询内存失败");
    expect(toggle("自动分配").disabled).toBe(true);
    expect(memory.querySelector('[aria-busy="true"]')).toBeNull();
    // 说明块里的操作是文字之后的幽灵小按钮，不是自成一块的次按钮
    const retry = buttonIn(memory, "重试");
    expect([retry.dataset.variant, retry.dataset.size]).toEqual(["ghost", "sm"]);
    ipc.overrides.delete("memory_advice");
    await click(retry);
    expect(callsOf(ipc, "memory_advice")).toHaveLength(2);
    expect(memory.querySelector('[data-tone="danger"]')).toBeNull();
    expect(memory.querySelector('input[type="range"]')).not.toBeNull();
  });

  describe("当前实例", () => {
    /** 把 mock 里第一个实例设成当前实例；installing 为真时列表里它正在安装、按 id 估算会因缺版本 JSON 报错。 */
    async function selectFirst(installing: boolean): Promise<string> {
      const [target] = await mockInvoke<InstanceDto[]>("list_instances");
      await mockInvoke("update_config", { selectedVersion: target.id });
      ipc.overrides.set("list_instances", async () => {
        const listed = await mockInvoke<InstanceDto[]>("list_instances");
        return installing ? listed.map((i) => (i.id === target.id ? { ...i, activity: "installing" } : i)) : listed;
      });
      ipc.overrides.set("memory_advice", (args) => {
        if (installing && args.versionId === target.id) throw new IpcError("instance_failed", `实例 ${target.id} 的版本 JSON 不可用：缺少版本 JSON`);
        return mockInvoke("memory_advice", args);
      });
      return target.id;
    }

    it("就绪：按它的 id 估算", async () => {
      const id = await selectFirst(false);
      await mountGame();
      expect(callsOf(ipc, "memory_advice").map((a) => a.versionId)).toEqual([id]);
      expect(card("内存").querySelector('input[type="range"]')).not.toBeNull();
    });

    it("还在安装：不按它的 id 估算（版本 JSON 还没写好），改要不带 id 的原版估算，卡片不报读取失败", async () => {
      await selectFirst(true);
      await mountGame();
      const memory = card("内存");
      expect(callsOf(ipc, "memory_advice").map((a) => a.versionId)).toEqual([undefined]);
      expect(memory.querySelector('[data-tone="danger"]')).toBeNull();
      expect(memory.querySelector('input[type="range"]')).not.toBeNull();
    });
  });
});

describe("游戏 · 内存提醒的进出", () => {
  it("开着自动分配被封顶到物理内存总量时有封顶提示，滑杆停在最大值、带着警示条；关掉后两条原地淡出（inert），超过空闲内存的提示作为后到的一项淡入", async () => {
    // 8 GB 的机器需要 13 GB：自动分配封到物理内存总量 8 GB，滑杆停在最大值、在超过一半的警示区里，占用说明变警示色、下方有警示条。
    // 手动的最大内存 4 GB 正好一半、不在警示区里，又超过空闲的 3 GB：关掉自动分配后滑杆退出警示区，只剩超过空闲内存的提示
    await mockInvoke("update_config", { memory: { max_mb: 4096, min_mb: null, auto: true } });
    ipc.overrides.set("memory_advice", () =>
      memoryAdviceDto({ total_mb: 8192, available_mb: 3072, need_mb: 13312, recommended_mb: 8192, limit: { mb: 8192, reason: "physical" } }),
    );
    await mountGame();
    const memory = card("内存");
    // 提醒是带 role="alert" 的提示条；进入警示区时滑杆本身与占用说明也带警示色（data-tone），不算提醒，另行断言
    const alerts = () => live<HTMLElement>(memory, '[role="alert"][data-tone="warn"]');
    const notices = () => alerts().map((el) => el.textContent);
    const slider = () => memory.querySelector<HTMLInputElement>('input[type="range"]');
    const CAP = "需要 13 GB，本机最多可分配 8 GB（物理内存总量），内存可能不足。";
    const SLIDER_WARN = "超过物理内存一半，系统与浏览器可能因内存不足而卡顿";
    expect(slider()?.value).toBe("8192");
    expect(memory.querySelector("[data-warn]")?.querySelector('p[data-tone="warn"]')?.textContent).toBe("占系统内存 100%（共 8 GB） · 当前空闲 3 GB");
    expect(notices()).toEqual([SLIDER_WARN, CAP]);
    // 封顶提示随估算晚到才出现，入场停在起点、等画出第一帧才起步；起步之前就撤掉的还看不见，不播退场、随即移除。
    // 要看它关掉自动分配后原地淡出，先推几帧让它起步
    await stepFrames(3);
    const capped = alerts().find((el) => el.textContent === CAP)?.parentElement;
    if (capped === undefined || capped === null) throw new Error("封顶提示没有包裹层");
    expect(Number(capped.style.opacity)).toBeGreaterThan(0);

    await click(toggle("自动分配"));
    expect(slider()?.value).toBe("4096");
    expect(memory.querySelector("[data-warn]")).toBeNull();
    const leaving = [...memory.querySelectorAll<HTMLElement>("[inert]")];
    expect(leaving.map((el) => el.textContent)).toEqual([SLIDER_WARN, CAP]);
    expect(notices()).toEqual(["分配给游戏的 4 GB 已超过当前空闲内存 3 GB。浏览器、语音软件等开启过多时容易卡顿。"]);
    const entering = alerts()[0].parentElement;
    expect(entering?.style.opacity).toBe("0");
  });
});

describe("游戏 · 其他文件夹", () => {
  const CURRENT = "D:\\Games\\Launcher\\.minecraft";
  const dir = (name: string, path: string, isCurrent = false): GameDirectoryDto => ({ name, path, is_current: isCurrent, available: true, version_count: 0 });

  it("目录还在读时不放推测高度的骨架；首次探测期间「重新探测」照样转圈，探测完停下", async () => {
    const dirs = deferred<GameDirectoryDto[]>();
    const found = deferred<{ name: string; path: string }[]>();
    ipc.overrides.set("list_game_directories", () => dirs.promise);
    ipc.overrides.set("discover_game_directories", () => found.promise);
    await mountGame(false, "storage");
    const games = card("游戏目录");
    await wait(LOADING_DELAY_MS * 2);
    expect(games.querySelector('[class*="skeleton"]')).toBeNull();
    expect(games.querySelector("ul")).toBeNull();
    expect(buttonIn(games, "重新探测").getAttribute("aria-busy")).toBe("true");

    await act(async () => {
      dirs.resolve([dir("默认目录", CURRENT, true), dir("HMCL", "D:\\HMCL\\.minecraft")]);
      found.resolve([]);
      await settle(20);
    });
    expect(buttonIn(games, "重新探测").getAttribute("aria-busy")).toBeNull();
    // 列表是读到之后才出现的一块：自己淡入，不是同帧插进来
    const list = games.querySelector("ul");
    expect(list?.parentElement?.style.opacity).toBe("0");
    expect(live(games, "li").map((li) => li.textContent)).toEqual([expect.stringContaining("HMCL")]);
  });

  it("目录列表无法读取：说明块写出原因，重试是文字之后的幽灵小按钮，点了重读一次，读到后列出目录", async () => {
    ipc.overrides.set("list_game_directories", () => {
      throw new Error("拒绝访问 game_dirs.json");
    });
    ipc.overrides.set("discover_game_directories", () => []);
    await mountGame(false, "storage");
    const games = card("游戏目录");
    const alert = live<HTMLElement>(games, '[data-tone="danger"]');
    expect(alert.map((el) => el.textContent)).toEqual(["无法读取游戏目录列表拒绝访问 game_dirs.json重试"]);
    const retry = buttonIn(alert[0], "重试");
    expect([retry.dataset.variant, retry.dataset.size]).toEqual(["ghost", "sm"]);

    ipc.overrides.set("list_game_directories", () => [dir("默认目录", CURRENT, true), dir("HMCL", "D:\\HMCL\\.minecraft")]);
    const before = callsOf(ipc, "list_game_directories").length;
    await click(retry);
    expect(callsOf(ipc, "list_game_directories")).toHaveLength(before + 1);
    expect(live(games, '[data-tone="danger"]')).toEqual([]);
    expect(live(games, "li").map((li) => li.textContent)).toEqual([expect.stringContaining("HMCL")]);
  });

  it("探测结果晚到：「发现未记录的文件夹」整块作为后到的一项淡入；登记过的与当前目录不算", async () => {
    const found = deferred<{ name: string; path: string }[]>();
    ipc.overrides.set("list_game_directories", () => [dir("默认目录", CURRENT, true), dir("HMCL", "D:\\HMCL\\.minecraft")]);
    ipc.overrides.set("discover_game_directories", () => found.promise);
    await mountGame(false, "storage");
    const games = card("游戏目录");
    expect(games.textContent).not.toContain("发现未记录的文件夹");
    await act(async () => {
      found.resolve([
        { name: "PCL", path: "D:\\PCL\\.minecraft" },
        { name: "HMCL", path: "D:\\HMCL\\.minecraft" },
        { name: "当前", path: CURRENT },
      ]);
      await settle(20);
    });
    const block = games.querySelector<HTMLElement>(`.${s.discovered}`);
    if (block === null) throw new Error("没有出现「发现未记录的文件夹」");
    expect(block.parentElement?.style.opacity).toBe("0");
    expect([...block.querySelectorAll("li")].map((li) => li.textContent)).toEqual(["PCLD:\\PCL\\.minecraft添加"]);
  });

  it("移除一个其他文件夹：那一行原地淡出并标 inert，剩下的行照常在场", async () => {
    let dirs = [dir("默认目录", CURRENT, true), dir("HMCL", "D:\\HMCL\\.minecraft"), dir("PCL", "D:\\PCL\\.minecraft")];
    ipc.overrides.set("list_game_directories", () => dirs);
    ipc.overrides.set("discover_game_directories", () => []);
    await mountGame(false, "storage");
    const games = card("游戏目录");
    const rows = () => live<HTMLLIElement>(games, "li").map((li) => li.querySelector(`.${s.dirName}`)?.textContent);
    expect(rows()).toEqual(["HMCL", "PCL"]);

    dirs = dirs.filter((d) => d.name !== "HMCL");
    const hmcl = [...games.querySelectorAll<HTMLLIElement>("li")].find((li) => li.textContent?.includes("HMCL"));
    if (hmcl === undefined) throw new Error("没有 HMCL 那一行");
    await click(buttonIn(hmcl, "移除"));
    expect(removed).toEqual(["D:\\HMCL\\.minecraft"]);
    expect(hmcl.isConnected).toBe(true);
    expect(hmcl.hasAttribute("inert")).toBe(true);
    expect(rows()).toEqual(["PCL"]);
  });

  describe("之后登记进来的行自己播入场，列表挂上时就在的行不单独入场", () => {
    /** 列表已经挂着时再登记一个目录，返回原有那一行与新来的那一行（挂载那一刻的样式）。 */
    async function addLater(reduced: boolean) {
      let dirs = [dir("默认目录", CURRENT, true), dir("HMCL", "D:\\HMCL\\.minecraft")];
      ipc.overrides.set("list_game_directories", () => dirs);
      ipc.overrides.set("discover_game_directories", () => []);
      await mountGame(reduced, "storage");
      const games = card("游戏目录");
      const row = (name: string) => {
        const found = live<HTMLLIElement>(games, "li").find((li) => li.querySelector(`.${s.dirName}`)?.textContent === name);
        if (found === undefined) throw new Error(`没有「${name}」那一行`);
        return found;
      };
      dirs = [...dirs, dir("PCL", "D:\\PCL\\.minecraft")];
      await act(async () => {
        invalidate("game-dirs");
        await settle(20);
      });
      return { kept: row("HMCL"), added: row("PCL") };
    }

    it("平常：新行淡入并从 0.98 落到位", async () => {
      const { kept, added } = await addLater(false);
      // 不播入场的行直接以终态挂上
      expect(kept.style.opacity).toBe("1");
      expect(added.style.opacity).toBe("0");
      expect(added.style.transform).toBe("scale(0.98)");
    });

    it("减少动画：新行只淡入，不缩放（缩放在减少动画下一步到位，退场会先缩一下再淡出）", async () => {
      const { kept, added } = await addLater(true);
      expect(kept.style.opacity).toBe("1");
      expect(added.style.opacity).toBe("0");
      expect(added.style.transform).toBe("");
    });
  });
});

describe("游戏 · 新实例默认设置管理", () => {
  function instancePicker(root: HTMLElement): HTMLButtonElement {
    const found = [...root.querySelectorAll<HTMLButtonElement>('[role="combobox"]')].find(
      (el) => el.getAttribute("aria-label") === "来源实例",
    );
    if (found === undefined) throw new Error("找不到实例选择下拉框");
    return found;
  }

  /** 卡片里的设置行按标题取：行是标题上两层的那个元素（文字列之外是整行）。 */
  function rowOf(root: HTMLElement, title: string): HTMLElement {
    const heading = [...root.querySelectorAll<HTMLElement>("span")].find((el) => el.textContent === title && el.id.endsWith("-title"));
    const row = heading?.parentElement?.parentElement;
    if (row === null || row === undefined) throw new Error(`找不到设置行「${title}」`);
    return row;
  }

  async function pickInstance(root: HTMLElement, label: string) {
    await click(instancePicker(root));
    const option = [...document.querySelectorAll<HTMLElement>('[role="option"]')].find((el) => el.textContent === label);
    if (option === undefined) throw new Error(`下拉列表中没有实例「${label}」`);
    await click(option);
  }

  it("「当前默认设置」一行只有状态与「清除」，下拉、「保存为默认」与「应用到其他实例…」都在「来源实例」一行", async () => {
    await mountGame();
    const newInst = card("新实例");
    const controls = (row: HTMLElement) => [...row.querySelectorAll("button")].map((b) => b.getAttribute("aria-label") ?? b.textContent?.trim());
    const status = rowOf(newInst, "当前默认设置");
    expect(status.textContent).toBe("当前默认设置暂无默认设置清除");
    expect(controls(status)).toEqual(["清除"]);

    const source = rowOf(newInst, "来源实例");
    expect(source.textContent).toContain("从所选实例提取游戏设置，保存为默认设置或应用到其他实例。");
    expect(controls(source)).toEqual(["来源实例", "保存为默认", "应用到其他实例…"]);

    // 换来源不改状态一行：选中的实例不会被当成已保存的默认设置
    await pickInstance(newInst, "1.21");
    expect(instancePicker(newInst).textContent).toBe("1.21");
    expect(status.textContent).toBe("当前默认设置暂无默认设置清除");
  });

  it("全局选择实例保存为默认设置、展示来源与已含文件，清除后恢复空状态并将焦点从「清除」移交到「保存为默认」", async () => {
    await mountGame();
    const newInst = card("新实例");
    expect(rowOf(newInst, "当前默认设置").textContent).toContain("暂无默认设置");

    const clear = buttonIn(newInst, "清除");
    const save = buttonIn(newInst, "保存为默认");
    const slot = clear.closest<HTMLElement>(`.${s.templateClearSlot}`);
    if (slot === null) throw new Error("「清除」不在常驻占位槽里");
    expect(slot.hasAttribute("inert")).toBe(true);
    expect(slot.hasAttribute("data-hidden")).toBe(true);

    // 选择游玩过的实例「1.21」并保存为默认设置
    await pickInstance(newInst, "1.21");
    expect(instancePicker(newInst).textContent).toBe("1.21");
    await click(save);
    expect(callsOf(ipc, "save_instance_as_template")).toEqual([{ id: "1.21" }]);
    expect(newInst.textContent).toContain("取自「1.21」，");
    expect(newInst.textContent).toContain("保存");
    expect(newInst.textContent).toContain("包含文件：options.txt、servers.dat");
    expect(slot.hasAttribute("inert")).toBe(false);
    expect(slot.hasAttribute("data-hidden")).toBe(false);

    // 焦点在「清除」上时点击清除：按钮仍挂在槽里占宽，进入 inert 隐藏态，焦点平滑移交到「保存为默认」
    act(() => clear.focus());
    expect(document.activeElement).toBe(clear);
    await click(clear);
    expect(callsOf(ipc, "clear_template")).toHaveLength(1);
    expect(newInst.contains(clear)).toBe(true);
    expect(slot.hasAttribute("inert")).toBe(true);
    expect(slot.hasAttribute("data-hidden")).toBe(true);
    expect(rowOf(newInst, "当前默认设置").textContent).toContain("暂无默认设置");
    expect(document.activeElement).toBe(save);
  });

  it("来源实例为空（手放进数据目录的文件）时写出数据目录来源并列出实际文件；默认选中按 source_instance 回退，过滤安装中的实例", async () => {
    const listed = await mockInvoke<InstanceDto[]>("list_instances");
    // 第一个实例正在安装（应被过滤），第二个与第三个就绪
    const [first, second, third] = listed;
    ipc.overrides.set("list_instances", () =>
      listed.map((i) => (i.id === first.id ? { ...i, activity: "installing" } : i)),
    );
    let currentTemplate: TemplateInfoDto = {
      present: true,
      files: [
        { name: "options.txt", size: 2048 },
        { name: "servers.dat", size: 512 },
        { name: "optionsof.txt", size: 1024 },
      ],
      source_instance: third.id,
      saved_at: Date.now() - 180_000,
      enabled: true,
    };
    ipc.overrides.set("template_info", () => currentTemplate);

    await mountGame();
    const newInst = card("新实例");
    // 默认选中优先取 source_instance（third.id）
    expect(instancePicker(newInst).textContent).toBe(third.id);
    expect(newInst.textContent).toContain(`取自「${third.id}」，3 分钟前保存`);
    expect(newInst.textContent).toContain("包含文件：options.txt、servers.dat、optionsof.txt");

    // 打开下拉：正在安装的 first.id 不在列表中
    await click(instancePicker(newInst));
    const optionNames = [...document.querySelectorAll<HTMLElement>('[role="option"]')].map((el) => el.textContent);
    expect(optionNames).not.toContain(first.id);
    expect(optionNames).toContain(second.id);
    expect(optionNames).toContain(third.id);
    await click(instancePicker(newInst));

    // 换成手放进数据目录的无来源模板
    currentTemplate = {
      present: true,
      files: [{ name: "options.txt", size: 1024 }],
      source_instance: null,
      saved_at: null,
      enabled: true,
    };
    await act(async () => {
      invalidate("template");
      await settle(20);
    });
    expect(newInst.textContent).toContain("已保存默认设置文件（来自数据目录）");
    expect(newInst.textContent).toContain("包含文件：options.txt");
  });

  it("空实例列表与全部实例安装中时：下拉框与「保存为默认」均禁用并给出清晰说明，点击不触发保存", async () => {
    ipc.overrides.set("list_instances", () => []);
    await mountGame();
    const newInst = card("新实例");
    const picker = instancePicker(newInst);
    const save = buttonIn(newInst, "保存为默认");

    expect(picker.disabled).toBe(true);
    expect(picker.textContent).toBe("暂无可用实例");
    expect(save.getAttribute("aria-disabled")).toBe("true");
    expect(rowOf(newInst, "来源实例").textContent).toContain("当前游戏目录中暂无实例，新建或导入并启动一次游戏后即可提取。");

    await click(save);
    expect(callsOf(ipc, "save_instance_as_template")).toEqual([]);
  });

  it("目标实例正处于移动或改名忙碌态时「保存为默认」软禁用；默认设置读取出错时展示原因并可重试恢复", async () => {
    const listed = await mockInvoke<InstanceDto[]>("list_instances");
    const [target] = listed;
    await mockInvoke("update_config", { selectedVersion: target.id });
    ipc.overrides.set("list_instances", () => listed.map((i) => (i.id === target.id ? { ...i, activity: "moving" } : i)));
    ipc.overrides.set("template_info", () => {
      throw new Error("模板目录拒绝访问");
    });

    await mountGame();
    const newInst = card("新实例");
    expect(newInst.textContent).toContain("无法读取默认设置");
    expect(newInst.textContent).toContain("模板目录拒绝访问");

    const save = buttonIn(newInst, "保存为默认");
    expect(instancePicker(newInst).textContent).toBe(target.id);
    expect(save.getAttribute("aria-disabled")).toBe("true");
    await click(save);
    expect(callsOf(ipc, "save_instance_as_template")).toEqual([]);

    ipc.overrides.delete("template_info");
    const retry = buttonIn(newInst, "重试");
    expect([retry.dataset.variant, retry.dataset.size]).toEqual(["ghost", "sm"]);
    await click(retry);
    expect(rowOf(newInst, "当前默认设置").textContent).toContain("暂无默认设置");
  });

  it("默认设置慢加载：300 ms 内保持不可见占位，超时后显示两行骨架，到达后同一刻切换为内容", async () => {
    const pending = deferred<TemplateInfoDto>();
    ipc.overrides.set("template_info", () => pending.promise);
    await mountGame();
    const newInst = card("新实例");
    expect(newInst.querySelectorAll('[aria-busy="true"]')).toHaveLength(1);
    expect(newInst.querySelectorAll("[data-pending]")).toHaveLength(1);

    await wait(LOADING_DELAY_MS);
    expect(newInst.querySelectorAll("[data-pending]")).toHaveLength(0);
    expect(newInst.querySelectorAll('[aria-busy="true"]')).toHaveLength(1);

    await act(async () => {
      pending.resolve({ present: false, files: [], source_instance: null, saved_at: null, enabled: true });
      await settle(20);
    });
    await wait(LOADING_DELAY_MS);
    expect(newInst.querySelector('[aria-busy="true"]')).toBeNull();
    expect(rowOf(newInst, "当前默认设置").textContent).toContain("暂无默认设置");
  });
});

describe("游戏 · 要点保存的启动参数与窗口尺寸", () => {
  const argsCard = () => card(launchCopy.launch);
  const windowCard = () => card(launchCopy.window);
  const marked = (root: HTMLElement) => root.textContent?.includes("未保存") === true;
  const saveDisabled = (root: HTMLElement, label: string) => buttonIn(root, label).getAttribute("aria-disabled") === "true";

  function field(label: string): HTMLInputElement | HTMLTextAreaElement {
    const found = [...document.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>("input, textarea")].find((el) => el.getAttribute("aria-label") === label);
    if (found === undefined) throw new Error(`找不到输入框「${label}」`);
    return found;
  }

  function type(label: string, value: string) {
    const input = field(label);
    const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), "value")?.set;
    if (setter === undefined) throw new Error("输入框没有赋值方法");
    act(() => {
      setter.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
  }

  async function pressEnter(label: string) {
    act(() => {
      field(label).dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    await flush();
  }

  const sizeSelect = () => {
    const found = windowCard().querySelector<HTMLButtonElement>(`button[aria-label="${launchCopy.size}"]`);
    if (found === null) throw new Error("找不到窗口尺寸下拉框");
    return found;
  };

  /** 窗口卡里还在的宽高输入框的值；退场中的不算。 */
  const sizeFields = () => [...windowCard().querySelectorAll<HTMLInputElement>("input")].filter((el) => el.closest("[inert]") === null).map((el) => el.value);

  async function pickSize(label: string) {
    await click(sizeSelect());
    const option = [...document.querySelectorAll<HTMLElement>('[role="option"]')].find((el) => el.closest("[data-exiting]") === null && el.textContent?.trim() === label);
    if (option === undefined) throw new Error(`找不到窗口尺寸「${label}」`);
    await click(option);
  }

  async function goTo(route: Parameters<NavApi["go"]>[0]) {
    act(() => nav.go(route));
    await flush();
  }

  /** 标签淡出走完。 */
  const settleMark = () => stepFrames(30);

  it("副标题说明有内容要保存后才生效，其他分区仍写更改立即生效", async () => {
    await mountGame();
    expect(document.querySelector("header p")?.textContent).toBe("游戏 · 多数更改立即生效，标有「未保存」的内容需保存后生效");
    await goTo({ page: "settings", section: "storage" });
    expect(document.querySelector("header p")?.textContent).toMatch(/ · 更改立即生效$/);
  });

  it("JVM 参数：没有改动时不能保存；改了之后换分区再回来，内容与标签都在；保存写入解析后的参数，标签消失", async () => {
    await mountGame();
    expect([marked(argsCard()), saveDisabled(argsCard(), launchCopy.saveArgs)]).toEqual([false, true]);

    type(launchCopy.jvm, '-Xms1G "-Da=one two"');
    expect([marked(argsCard()), saveDisabled(argsCard(), launchCopy.saveArgs)]).toEqual([true, false]);
    expect(marked(windowCard())).toBe(false);

    await goTo({ page: "settings", section: "storage" });
    await goTo({ page: "settings", section: "game" });
    expect(field(launchCopy.jvm).value).toBe('-Xms1G "-Da=one two"');
    expect(marked(argsCard())).toBe(true);

    await click(buttonIn(argsCard(), launchCopy.saveArgs));
    await settleMark();
    expect(callsOf(ipc, "update_config")).toEqual([{ globalJvmArgs: ["-Xms1G", "-Da=one two"] }]);
    expect([marked(argsCard()), saveDisabled(argsCard(), launchCopy.saveArgs)]).toEqual([false, true]);

    // 只把空格换成换行，解析出来的参数不变
    type(launchCopy.jvm, '-Xms1G\n"-Da=one two"\n');
    expect([marked(argsCard()), saveDisabled(argsCard(), launchCopy.saveArgs)]).toEqual([false, true]);
  });

  it("JVM 参数：引号没配对时算未保存、不能保存；重置后回到已保存的值，换分区再回来也不再出现", async () => {
    await mountGame();
    type(launchCopy.jvm, '"-Da=one');
    expect([marked(argsCard()), saveDisabled(argsCard(), launchCopy.saveArgs)]).toEqual([true, true]);

    await click(buttonIn(argsCard(), launchCopy.reset));
    await settleMark();
    expect([field(launchCopy.jvm).value, marked(argsCard())]).toEqual(["", false]);

    await goTo({ page: "settings", section: "storage" });
    await goTo({ page: "settings", section: "game" });
    expect([field(launchCopy.jvm).value, marked(argsCard())]).toEqual(["", false]);
    expect(callsOf(ipc, "update_config")).toEqual([]);
  });

  it("JVM 参数：写了 -Xmx 就说明会覆盖全部实例的内存设置，后面的引号还没配对时照旧；只写 -Xms 或删掉后不提示", async () => {
    await mountGame();
    const warned = () => [...argsCard().querySelectorAll<HTMLElement>('[data-tone="warn"]')].some((el) => el.closest("[inert]") === null && el.textContent === "此处的 -Xmx 将覆盖上方与全部实例的内存设置");
    const seen = ["-Xms1G", "-Xms1G -Xmx8G", '-Xmx8G "-Da=one', '"-Xmx8G"', '"-Da=use -Xmx8G"', ""].map((value) => {
      type(launchCopy.jvm, value);
      return warned();
    });
    expect(seen).toEqual([false, true, true, true, false, false]);
  });

  it("窗口尺寸：不指定与选了预设时没有宽高输入与保存按钮，选自定义才出现", async () => {
    await mountGame();
    expect([sizeSelect().textContent?.trim(), sizeFields()]).toEqual([launchCopy.unspecified, []]);
    expect(windowCard().textContent).not.toContain(launchCopy.saveSize);

    await pickSize("1600 × 900");
    expect([sizeSelect().textContent?.trim(), sizeFields()]).toEqual(["1600 × 900", []]);
    expect(callsOf(ipc, "update_config")).toEqual([{ defaultResolution: { width: 1600, height: 900 } }]);

    await pickSize(launchCopy.custom);
    expect([sizeSelect().textContent?.trim(), sizeFields()]).toEqual([launchCopy.custom, ["1600", "900"]]);
    expect(windowCard().textContent).toContain(launchCopy.saveSize);

    await pickSize(launchCopy.unspecified);
    expect([sizeSelect().textContent?.trim(), sizeFields()]).toEqual([launchCopy.unspecified, []]);
    expect(callsOf(ipc, "update_config")).toHaveLength(2);
  });

  it("窗口尺寸：手填的值存下后正好是预设，输入收起，焦点交给下拉", async () => {
    await mountGame();
    await pickSize(launchCopy.custom);
    type(launchCopy.width, "1920");
    type(launchCopy.height, "1080");
    act(() => field(launchCopy.height).focus());
    await pressEnter(launchCopy.height);
    expect(callsOf(ipc, "update_config")).toEqual([{ defaultResolution: { width: 1920, height: 1080 } }]);
    expect([sizeSelect().textContent?.trim(), sizeFields()]).toEqual(["1920 × 1080", []]);
    expect(document.activeElement).toBe(sizeSelect());
  });

  it("窗口尺寸：选了自定义就算未保存，离开设置页再回来仍在；按 Enter 保存后标签消失，没有改动时按 Enter 不写入", async () => {
    await mountGame();
    expect(marked(windowCard())).toBe(false);

    await pickSize(launchCopy.custom);
    expect([marked(windowCard()), saveDisabled(windowCard(), launchCopy.saveSize)]).toEqual([true, false]);
    type(launchCopy.width, "1000");

    await goTo({ page: "home" });
    expect(document.querySelector("textarea")).toBeNull();
    await goTo({ page: "settings", section: "game" });
    expect([field(launchCopy.width).value, field(launchCopy.height).value, sizeSelect().textContent?.trim()]).toEqual(["1000", "720", launchCopy.custom]);
    expect(marked(windowCard())).toBe(true);

    await pressEnter(launchCopy.width);
    await settleMark();
    expect(callsOf(ipc, "update_config")).toEqual([{ defaultResolution: { width: 1000, height: 720 } }]);
    expect([marked(windowCard()), saveDisabled(windowCard(), launchCopy.saveSize)]).toEqual([false, true]);

    await pressEnter(launchCopy.width);
    expect(callsOf(ipc, "update_config")).toHaveLength(1);
  });

  it("窗口尺寸：改到一半选了预设，草稿丢掉，写入的是预设", async () => {
    await mountGame();
    await pickSize(launchCopy.custom);
    type(launchCopy.width, "1000");
    await pickSize("1920 × 1080");
    await settleMark();
    expect(callsOf(ipc, "update_config")).toEqual([{ defaultResolution: { width: 1920, height: 1080 } }]);
    expect([sizeSelect().textContent?.trim(), sizeFields(), marked(windowCard())]).toEqual(["1920 × 1080", [], false]);
  });

  it("保存失败：两张卡的草稿与标签都留着，可以再存", async () => {
    await mountGame();
    ipc.overrides.set("update_config", () => {
      throw new IpcError("io", "配置写入失败");
    });
    await pickSize(launchCopy.custom);
    type(launchCopy.width, "1000");
    type(launchCopy.jvm, "-Xms1G");
    await click(buttonIn(windowCard(), launchCopy.saveSize));
    await click(buttonIn(argsCard(), launchCopy.saveArgs));
    await settleMark();
    expect([field(launchCopy.width).value, marked(windowCard()), saveDisabled(windowCard(), launchCopy.saveSize)]).toEqual(["1000", true, false]);
    expect([field(launchCopy.jvm).value, marked(argsCard()), saveDisabled(argsCard(), launchCopy.saveArgs)]).toEqual(["-Xms1G", true, false]);
  });
});

describe("游戏 · 样式约定", () => {
  const strip = (css: string) => css.replace(/\/\*[\s\S]*?\*\//g, "");
  // jsdom 环境里 import.meta.url 不是 file: 地址，按本文件所在目录拼路径
  const read = (path: string) => strip(readFileSync(join(dirname(fileURLToPath(import.meta.url)), path), "utf8"));
  const settingsCss = read("../settings.module.css");
  const sliderCss = read("../../../ui/Slider.module.css");
  const memorySliderCss = read("../../../ui/MemorySlider.module.css");
  const tokensCss = read("../../../styles/tokens.css");

  function decl(css: string, selector: string, property: string): string {
    const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const block = new RegExp(`(^|\\n)${escaped}\\s*\\{([^}]*)\\}`).exec(css);
    if (block === null) throw new Error(`样式表里没有 ${selector}`);
    const found = new RegExp(`(^|[;\\s])${property}\\s*:\\s*([^;]+);`).exec(block[2]);
    if (found === null) throw new Error(`${selector} 没有写 ${property}`);
    return found[2].trim();
  }

  /** 把 var(--sk-…) 换成令牌在 :root 上的取值。 */
  function resolve(value: string): string {
    return value.replace(/var\((--sk-[a-z0-9-]+)\)/g, (_, name: string) => {
      const found = new RegExp(`${name}\\s*:\\s*([^;]+);`).exec(tokensCss);
      if (found === null) throw new Error(`令牌表里没有 ${name}`);
      return found[1].trim();
    });
  }

  it("内存滑杆的占位与滑杆等高：命中区、刻度行、占用说明的上距与行高逐项对得上", () => {
    expect(decl(settingsCss, ".memorySkeletonTrack", "height")).toBe(decl(sliderCss, ".control", "height"));
    expect(resolve(decl(settingsCss, ".memorySkeletonTrack", "margin-bottom"))).toBe(decl(sliderCss, ".marks", "height"));
    expect(resolve(decl(settingsCss, ".memorySkeletonUsage", "margin-top"))).toBe(resolve(decl(memorySliderCss, ".usage", "margin")).split(" ")[0]);
    expect(decl(settingsCss, ".memorySkeletonUsage", "line-height")).toBe(decl(memorySliderCss, ".usage", "line-height"));
  });

  it("目录行之间的分隔线只画在在场的行之间：退场中的行（inert）不算", () => {
    expect(settingsCss).toContain(".dirRow:not([inert]) ~ .dirRow:not([inert])");
    expect(settingsCss).not.toMatch(/\.dirRow\s*\+\s*\.dirRow/);
    expect(decl(settingsCss, ".dirList", "position")).toBe("relative");
  });

  it("新实例默认设置的状态槽常驻至少两行高，来源一句单行截断实例名而不折行", () => {
    expect(decl(settingsCss, ".templateStatus", "min-height")).toBe("calc(var(--sk-lh-small) * 2)");
    expect(decl(settingsCss, ".templateSource", "display")).toBe("flex");
    expect(decl(settingsCss, ".templateSource", "white-space")).toBe("nowrap");
    expect(decl(settingsCss, ".templateSourceName", "text-overflow")).toBe("ellipsis");
  });
});
