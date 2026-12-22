// @vitest-environment jsdom
// 崩溃页「排查是哪个 Mod」卡跑在假后端上：开始到结论、停止、渲染时已有进行中的排查、别处挡路时置灰、各种结论、
// 停用后落回原实例与撤销，以及原版实例与手动崩溃不出这张卡。
import { act, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { startCrashBisect } from "../../ipc/crash-bisect";
import type { CrashClueDto, CrashReportDto } from "../../ipc/diagnostics";
import { mockInvoke, resetMocks } from "../../ipc/mock";
import { releaseMockBisectTrial, setMockBisectHold, setMockBisectScript } from "../../ipc/mock/handlers/crash-bisect";
import { MOCK_MOD_INSTANCE } from "../../ipc/mock/handlers/mods";
import type { InstalledMod } from "../../ipc/mods";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider, useNav, type NavApi } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { bisectOutcomeOf, disposeCrashBisect, getCrashBisectState } from "../../state/crash-bisect";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../state/launcher";
import { routeKey } from "../../state/route";
import { sessionOf } from "../../state/selectors";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { callsOf, deferred, resetRecorder, settle } from "../../test/launcher";
import { RemoteImageProvider } from "../../ui/remote-image";
import InstancePage from "./index";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

/** mock 种子里带 Mod 的 Fabric 实例：启用的 jar 是 Sodium、Fabric API 与一个手工放进去的，另有停用着的 Lithium。 */
const FABRIC = MOCK_MOD_INSTANCE;
const SODIUM = "AANobbMI-0.5.3.jar";
const FABRIC_API = "P7dR8mSH-0.92.2.jar";
const SAKURA = "樱花生存";
const NOW = new Date(2026, 9, 31, 12, 0, 0).getTime();
const TITLE = "排查是哪个 Mod";

let view: Rendered | undefined;
let nav: NavApi;
let launcher: LauncherApi;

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

async function pass(ms: number) {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
  await flush();
}

async function open(id = FABRIC) {
  view = render(
    <Providers>
      <Probe />
      <Routed />
    </Providers>,
  );
  await flush();
  act(() => nav.go({ page: "instance", id, tab: "crash" }));
  await flush();
}

function clue(category: CrashClueDto["category"]): CrashClueDto {
  return { category, summary: "", advice: "", detail: null, matched: "", line: 1, context: [], source: "session_log" };
}

/** 一分钟前、启动两分钟后崩掉的一份报告；各实例都给它。 */
function crashReport(overrides: Partial<CrashReportDto> = {}): CrashReportDto {
  return {
    at: NOW - 60_000,
    exit_code: 1,
    session_started_at: NOW - 3 * 60_000,
    log_path: null,
    diagnoses: [clue("mixin_failure")],
    suspects: [],
    java: null,
    max_memory_mb: null,
    warnings: [],
    exit_code_note: null,
    scanned_files: [],
    ...overrides,
  };
}

function textOf(node: Node): string {
  const t = node.textContent;
  if (t === null) throw new Error("节点没有文本内容");
  return t;
}

/** 去掉退场中（inert）的节点之后的文字。 */
function liveText(el: HTMLElement): string {
  const clone = el.cloneNode(true) as HTMLElement;
  for (const gone of clone.querySelectorAll("[inert]")) gone.remove();
  return textOf(clone);
}

/** 排查卡；不在页面上为 null。 */
function maybeCard(): HTMLElement | null {
  const heading = [...document.querySelectorAll("h3")].find((h) => h.textContent === TITLE);
  if (heading === undefined) return null;
  const card = heading.closest<HTMLElement>("[data-pad]");
  if (card === null) throw new Error("排查卡标题不在卡片里");
  return card;
}

function card(): HTMLElement {
  const found = maybeCard();
  if (found === null) throw new Error("页面上没有排查卡");
  return found;
}

const cardText = () => liveText(card());

/** 卡上文字含 label 的那个在场按钮（退场中的不算）。 */
function cardButton(label: string): HTMLButtonElement {
  const found = [...card().querySelectorAll<HTMLButtonElement>("button")].filter((b) => b.closest("[inert]") === null && textOf(b).includes(label));
  if (found.length !== 1) throw new Error(`排查卡上含「${label}」的按钮有 ${found.length} 个`);
  return found[0];
}

function hasCardButton(label: string): boolean {
  return [...card().querySelectorAll<HTMLButtonElement>("button")].some((b) => b.closest("[inert]") === null && textOf(b).includes(label));
}

function dialog(): HTMLElement {
  const el = [...document.querySelectorAll<HTMLElement>('[role="dialog"]')].find((d) => d.closest("[inert]") === null);
  if (el === undefined) throw new Error("没有打开的对话框");
  return el;
}

function dialogButton(label: string): HTMLButtonElement {
  const found = [...dialog().querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === label);
  if (found === undefined) throw new Error(`对话框里没有「${label}」`);
  return found;
}

function click(el: HTMLElement) {
  act(() => el.click());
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
  const reason = document.getElementById(tipId)?.textContent;
  act(() => {
    el.dispatchEvent(new PointerEvent("pointerout", { bubbles: true, relatedTarget: document.body }));
  });
  return reason;
}

/** 点「开始排查」并在确认框里确认。 */
async function startFromCard() {
  click(cardButton("开始排查"));
  await flush();
  expect(textOf(dialog())).toContain("排查在实例的副本上进行，原实例的文件不会改动。");
  click(dialogButton("开始排查"));
  await flush();
}

/** 放行停在运行中的这一轮：假后端每 10 ms 看一次放行。 */
async function releaseTrial() {
  releaseMockBisectTrial();
  await pass(20);
}

beforeEach(() => {
  vi.useFakeTimers({ now: NOW });
  resetRecorder(ipc);
  resetMocks();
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
  ipc.overrides.set("last_crash", () => crashReport());
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  disposeCrashBisect();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("排查卡：出现的条件", () => {
  it("原版实例不出这张卡", async () => {
    await open("1.21");
    expect(document.body.textContent).toContain("找到 1 条线索");
    expect(maybeCard()).toBeNull();
  });

  it("手动触发的崩溃仍保留排查卡供其他问题排查", async () => {
    ipc.overrides.set("last_crash", () => crashReport({ diagnoses: [{ ...clue("manual_debug_crash"), source: "crash_report" }] }));
    await open();
    expect(document.body.textContent).toContain("此崩溃由按住 F3+C 十秒手动触发");
    expect(maybeCard()).not.toBeNull();
  });
});

describe("排查卡：开始到结论", () => {
  it("开始前写预计轮数；确认后经过复制与各轮，得出结论，名字按原实例的 Mod 列表对出", async () => {
    setMockBisectHold(true);
    await open();
    expect(cardText()).toContain("已启用 3 个 Mod，预计约 7 轮");
    // 启动两分钟后崩溃，不提存档
    expect(cardText()).not.toContain("可能是进入存档后才出现的问题");

    await startFromCard();
    expect(callsOf(ipc, "start_crash_bisect")).toEqual([{ taskId: expect.stringMatching(/^bisect-[0-9a-z]+-\d+$/), versionId: FABRIC }]);
    expect(cardText()).toContain("第 1 轮 · 复现确认");
    expect(cardText()).toContain("启用 3 个 Mod · 嫌疑范围 3 个 · 游戏正在运行");
    expect(hasCardButton("停止排查")).toBe(true);

    await releaseTrial();
    expect(cardText()).toContain("第 2 轮 · 全部停用");
    expect(cardText()).toContain("已完成 1 轮");
    setMockBisectHold(false);
    await releaseTrial();

    expect(cardText()).toContain("找到 1 个引起崩溃的 Mod");
    expect(cardText()).toContain("停用以下 Mod 后复跑，游戏不再崩溃。");
    const culprits = card().querySelector<HTMLElement>('section[aria-label="引起崩溃的 Mod"]');
    if (culprits === null) throw new Error("没有元凶名单");
    expect(liveText(culprits)).toBe(`引起崩溃的 ModSodium${SODIUM}`);
    expect(hasCardButton("停用这些 Mod")).toBe(true);
    // 各轮记录折叠着，展开后逐轮列出
    expect(cardText()).not.toContain("第 5 轮");
    click(cardButton("各轮记录 · 5 轮"));
    await flush();
    expect(cardText()).toContain("第 1 轮复现确认启用 3 个复现00:41Mixin 注入失败");
    expect(cardText()).toContain("第 5 轮复跑确认启用 2 个通过01:41无线索");
    expect(cardText()).toContain("试跑日志D:\\Games\\Launcher\\.minecraft\\.petalfall\\bisect\\trials");
  });

  it("结论跨页面保留：离开崩溃页再回来照样是结论；重新排查时先丢掉旧结论", async () => {
    await open();
    await startFromCard();
    expect(cardText()).toContain("找到 1 个引起崩溃的 Mod");
    act(() => nav.go({ page: "instance", id: FABRIC, tab: "overview" }));
    await flush();
    act(() => nav.go({ page: "instance", id: FABRIC, tab: "crash" }));
    await flush();
    expect(cardText()).toContain("找到 1 个引起崩溃的 Mod");

    setMockBisectHold(true);
    click(cardButton("重新排查"));
    await flush();
    click(dialogButton("开始排查"));
    await flush();
    expect(cardText()).not.toContain("找到 1 个引起崩溃的 Mod");
    expect(cardText()).toContain("第 1 轮 · 复现确认");
  });

  it("停止：按钮换成「正在停止…」，后端删掉副本后回到开始前", async () => {
    setMockBisectHold(true);
    await open();
    await startFromCard();
    const stop = cardButton("停止排查");
    click(stop);
    await flush();
    expect(callsOf(ipc, "cancel_task")).toHaveLength(1);
    expect(stop.getAttribute("aria-busy")).toBe("true");
    expect(stop.querySelector("[data-current]")?.textContent).toBe("正在停止…");

    await pass(20);
    expect(hasCardButton("开始排查")).toBe(true);
    expect(cardText()).not.toContain("第 1 轮");
  });

  it("渲染时已有进行中的排查：直接画进度，开始按钮不出现", async () => {
    setMockBisectHold(true);
    const earlier = startCrashBisect("bisect-earlier-1", FABRIC);
    await flush();
    await open();
    expect(cardText()).toContain("第 1 轮 · 复现确认");
    expect(hasCardButton("开始排查")).toBe(false);
    setMockBisectHold(false);
    await releaseTrial();
    await earlier;
    expect(cardText()).toContain("找到 1 个引起崩溃的 Mod");
  });
});

describe("排查卡：别处挡路时置灰", () => {
  it("别的实例在排查：开始按钮置灰并写明是哪个实例", async () => {
    setMockBisectHold(true);
    void startCrashBisect("bisect-other-1", SAKURA);
    await flush();
    await open();
    const start = cardButton("开始排查");
    expect(start.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(start)).toBe(`「${SAKURA}」正在排查崩溃，同一时间只能进行一次排查`);
  });

  it("此实例的游戏在运行：置灰，游戏退出后才能排查", async () => {
    ipc.overrides.set("launch_game", () => ({ pid: 42 }));
    await open();
    await act(async () => {
      await launcher.actions.launch(FABRIC);
      await settle(20);
    });
    expect(sessionOf(launcher.state, FABRIC)?.phase).toBe("running");
    const start = cardButton("开始排查");
    expect(start.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(start)).toBe("此实例正在运行，游戏退出后才能排查");
  });

  it("别的实例正在启动：置灰，启动完成后才能排查", async () => {
    const pending = deferred<{ pid: number }>();
    ipc.overrides.set("launch_game", () => pending.promise);
    await open();
    await act(async () => {
      void launcher.actions.launch(SAKURA);
      await settle(20);
    });
    const start = cardButton("开始排查");
    expect(start.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(start)).toBe(`「${SAKURA}」正在启动，启动完成后才能排查`);
  });

  it("别的实例正在运行：同时只放一局，置灰，游戏退出后才能排查", async () => {
    ipc.overrides.set("launch_game", () => ({ pid: 42 }));
    await open();
    await act(async () => {
      await launcher.actions.launch(SAKURA);
      await settle(20);
    });
    expect(sessionOf(launcher.state, SAKURA)?.phase).toBe("running");
    const start = cardButton("开始排查");
    expect(start.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(start)).toBe(`「${SAKURA}」正在运行，游戏退出后才能排查`);
  });

  it("没有已启用的 Mod：置灰，不出预计轮数", async () => {
    ipc.overrides.set("list_mods", async (args) => {
      const list = await mockInvoke<InstalledMod[]>("list_mods", args);
      return list.map((m) => ({ ...m, enabled: false, file_name: m.file_name.endsWith(".disabled") ? m.file_name : `${m.file_name}.disabled` }));
    });
    await open();
    expect(cardText()).not.toContain("预计约");
    expect(await reasonOf(cardButton("开始排查"))).toBe("此实例没有已启用的 Mod");
  });
});

describe("排查卡：各种结论", () => {
  it("找到但复跑没通过：列出名单与依赖它们的 Mod，不给一键停用，带去 Mod 页", async () => {
    setMockBisectScript({
      conclusion: { kind: "found", culprits: [FABRIC_API], disable: [FABRIC_API, SODIUM], verified: false },
      trials: [
        { kind: "baseline", verdict: "reproduced", enabled_count: 3, categories: ["mixin_failure"] },
        { kind: "no_mods", verdict: "passed", enabled_count: 0, categories: [] },
        { kind: "verify", verdict: "reproduced", enabled_count: 1, categories: ["mixin_failure"] },
      ],
    });
    await open();
    await startFromCard();
    expect(cardText()).toContain("停用以下 Mod 后复跑仍未通过，结论可能有误。请到 Mod 页逐个停用排查。");
    const dependents = card().querySelector<HTMLElement>('section[aria-label="依赖它们的 Mod，将一并停用"]');
    if (dependents === null) throw new Error("没有依赖方名单");
    expect(liveText(dependents)).toContain("Sodium");
    expect(hasCardButton("停用这些 Mod")).toBe(false);
    click(cardButton("前往 Mod 页"));
    await flush();
    expect(nav.route).toMatchObject({ page: "instance", id: FABRIC, tab: "mods" });
  });

  it("缩小到若干个：列出嫌疑范围；试跑中出现过内存不足时加提醒", async () => {
    setMockBisectScript({
      conclusion: { kind: "narrowed", suspects: [SODIUM, FABRIC_API] },
      trials: [{ kind: "baseline", verdict: "reproduced", enabled_count: 3, categories: ["out_of_memory"] }],
    });
    await open();
    await startFromCard();
    expect(cardText()).toContain("嫌疑范围已缩小到 2 个 Mod");
    expect(cardText()).toContain("此类崩溃在停用任意较大的 Mod 后都可能暂时消失，请先按线索调整内存。");
    const suspects = card().querySelector<HTMLElement>('section[aria-label="嫌疑范围"]');
    if (suspects === null) throw new Error("没有嫌疑名单");
    expect(liveText(suspects)).toContain("Sodium");
    expect(liveText(suspects)).toContain("Fabric API");
    expect(hasCardButton("停用这些 Mod")).toBe(false);
  });

  it("与 Mod 无关、没复现、窗口被关：各一段说明，没有内存提醒", async () => {
    setMockBisectScript({ conclusion: { kind: "not_mod_related" }, trials: [{ kind: "baseline", verdict: "reproduced", enabled_count: 3, categories: [] }] });
    await open();
    await startFromCard();
    expect(cardText()).toContain("停用全部 Mod 后仍然崩溃。请按左侧的线索检查显卡驱动、Java 与内存。");
    expect(cardText()).not.toContain("内存不足");

    setMockBisectScript({ conclusion: { kind: "not_reproduced" }, trials: [{ kind: "baseline", verdict: "passed", enabled_count: 3, categories: [] }] });
    click(cardButton("重新排查"));
    await flush();
    click(dialogButton("开始排查"));
    await flush();
    expect(cardText()).toContain("副本中未复现崩溃");

    setMockBisectScript({ conclusion: { kind: "window_closed" }, trials: [] });
    click(cardButton("重新排查"));
    await flush();
    click(dialogButton("开始排查"));
    await flush();
    expect(cardText()).toContain("试跑中的游戏窗口被关闭，排查停在此处。");
  });

  it("失败：写出后端原文并给重试与关闭", async () => {
    setMockBisectScript({
      conclusion: { kind: "not_reproduced" },
      trials: [],
      failWith: { code: "bisect_no_space", message: "磁盘空间不足：排查需复制约 2048 MB，C:\\Games\\.minecraft 所在磁盘剩余 1024 MB", detail: { path: "C:\\Games\\.minecraft", needed: 1, available: 0 } },
    });
    await open();
    await startFromCard();
    expect(cardText()).toContain("排查失败");
    expect(cardText()).toContain("磁盘空间不足：排查需复制约 2048 MB");
    expect(hasCardButton("重试")).toBe(true);
    click(cardButton("关闭"));
    await flush();
    expect(hasCardButton("开始排查")).toBe(true);
    expect(cardText()).not.toContain("排查失败");
  });

  it("上次崩溃发生在启动 5 分钟后：开始前提醒排查只能复现启动阶段的崩溃", async () => {
    ipc.overrides.set("last_crash", () => crashReport({ session_started_at: NOW - 30 * 60_000 }));
    await open();
    expect(cardText()).toContain("本次崩溃发生在启动 5 分钟后，可能是进入存档后才出现的问题。排查只能复现启动阶段的崩溃。");
  });
});

describe("排查卡：按游戏目录区分", () => {
  /** mock 里另一个可切换过去的游戏目录；mock 的实例不分目录，切过去照样有同名的 FABRIC。 */
  const OTHER = "D:\\HMCL\\.minecraft";

  function currentGameDir(): string {
    const settings = launcher.state.settings;
    if (settings === null) throw new Error("设置还没读到");
    return settings.gameDir;
  }

  async function switchTo(dir: string) {
    await act(() => launcher.actions.setGameDirectory(dir));
    await flush();
    act(() => nav.go({ page: "instance", id: FABRIC, tab: "crash" }));
    await flush();
  }

  it("切换游戏目录后，那边的同名实例看不到这里的结论、不给停用；切回来结论照样在", async () => {
    await open();
    const origin = currentGameDir();
    await startFromCard();
    expect(cardText()).toContain("找到 1 个引起崩溃的 Mod");

    await switchTo(OTHER);
    expect(cardText()).not.toContain("找到 1 个引起崩溃的 Mod");
    expect(hasCardButton("停用这些 Mod")).toBe(false);
    expect(hasCardButton("开始排查")).toBe(true);

    await switchTo(origin);
    expect(cardText()).toContain("找到 1 个引起崩溃的 Mod");
    expect(hasCardButton("停用这些 Mod")).toBe(true);
  });

  it("排查进行中切到别的游戏目录：那边同名实例的卡不画进度，开始按钮置灰并写明是其他游戏目录", async () => {
    setMockBisectHold(true);
    await open();
    await startFromCard();
    expect(cardText()).toContain("第 1 轮 · 复现确认");

    await switchTo(OTHER);
    expect(cardText()).not.toContain("第 1 轮");
    expect(hasCardButton("停止排查")).toBe(false);
    const start = cardButton("开始排查");
    expect(start.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(start)).toBe(`其他游戏目录中的「${FABRIC}」正在排查崩溃，同一时间只能进行一次排查`);
  });

  it("删除实例后丢掉它的结论，之后再建同名实例不会挂上", async () => {
    await open();
    const dir = currentGameDir();
    await startFromCard();
    expect(bisectOutcomeOf(getCrashBisectState(), dir, FABRIC)).toMatchObject({ kind: "finished" });

    await act(() => launcher.actions.deleteInstance(FABRIC, 0));
    await flush();
    expect(bisectOutcomeOf(getCrashBisectState(), dir, FABRIC)).toBeUndefined();
  });
});

describe("排查卡：停用后落回原实例", () => {
  it("确认后停用原实例里对应的文件，完成后给撤销；撤销按改名后的文件名启用回来", async () => {
    await open();
    await startFromCard();
    click(cardButton("停用这些 Mod"));
    await flush();
    expect(textOf(dialog())).toContain("将停用：Sodium。");
    click(dialogButton("停用"));
    await flush();
    expect(callsOf(ipc, "set_mods_enabled")).toEqual([{ versionId: FABRIC, fileNames: [SODIUM], enabled: false }]);
    const afterDisable = await mockInvoke<InstalledMod[]>("list_mods", { versionId: FABRIC });
    expect(afterDisable.find((m) => m.file_name.startsWith("AANobbMI"))).toMatchObject({ file_name: `${SODIUM}.disabled`, enabled: false });
    expect(cardText()).toContain("已停用 1 个 Mod，下次启动生效");

    click(cardButton("撤销"));
    await flush();
    expect(callsOf(ipc, "set_mods_enabled").at(-1)).toEqual({ versionId: FABRIC, fileNames: [`${SODIUM}.disabled`], enabled: true });
    const afterUndo = await mockInvoke<InstalledMod[]>("list_mods", { versionId: FABRIC });
    expect(afterUndo.find((m) => m.file_name.startsWith("AANobbMI"))).toMatchObject({ file_name: SODIUM, enabled: true });
    expect(hasCardButton("停用这些 Mod")).toBe(true);
  });

  it("名单里有已在别处停用的：只记真正停用了的，撤销也只启用回这些，玩家自己停用的不碰", async () => {
    setMockBisectScript({
      conclusion: { kind: "found", culprits: [SODIUM], disable: [FABRIC_API, SODIUM], verified: true },
      trials: [
        { kind: "baseline", verdict: "reproduced", enabled_count: 3, categories: ["mixin_failure"] },
        { kind: "verify", verdict: "passed", enabled_count: 1, categories: [] },
      ],
    });
    await open();
    await startFromCard();
    // 得出结论后，玩家先在「日志指向的 Mod」卡上关掉了 Sodium
    await mockInvoke("set_mods_enabled", { versionId: FABRIC, fileNames: [SODIUM], enabled: false });

    click(cardButton("停用这些 Mod"));
    await flush();
    click(dialogButton("停用"));
    await flush();
    expect(callsOf(ipc, "set_mods_enabled")).toEqual([{ versionId: FABRIC, fileNames: [FABRIC_API, SODIUM], enabled: false }]);
    expect(cardText()).toContain("已停用 1 个 Mod，下次启动生效");

    click(cardButton("撤销"));
    await flush();
    expect(callsOf(ipc, "set_mods_enabled").at(-1)).toEqual({ versionId: FABRIC, fileNames: [`${FABRIC_API}.disabled`], enabled: true });
    const afterUndo = await mockInvoke<InstalledMod[]>("list_mods", { versionId: FABRIC });
    expect(afterUndo.find((m) => m.file_name.startsWith("P7dR8mSH"))).toMatchObject({ file_name: FABRIC_API, enabled: true });
    expect(afterUndo.find((m) => m.file_name.startsWith("AANobbMI"))).toMatchObject({ file_name: `${SODIUM}.disabled`, enabled: false });
    expect(hasCardButton("停用这些 Mod")).toBe(true);
  });

  it("名单里的文件一个都没停用成：不进完成态，不给撤销", async () => {
    await open();
    await startFromCard();
    await mockInvoke("set_mods_enabled", { versionId: FABRIC, fileNames: [SODIUM], enabled: false });

    click(cardButton("停用这些 Mod"));
    await flush();
    click(dialogButton("停用"));
    await flush();
    expect(callsOf(ipc, "set_mods_enabled")).toHaveLength(1);
    expect(cardText()).not.toContain("已停用");
    expect(hasCardButton("撤销")).toBe(false);
    expect(hasCardButton("停用这些 Mod")).toBe(true);
  });
});
