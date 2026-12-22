// @vitest-environment jsdom
// @module-tag heavy-page
// 日志与历史标签的加载与换数据：控制台在会话结束、留底读回的交接里不闪骨架、不重挂；加载占位与控制台同一框架；
// 变更历史两份查询落定后一起换，新条目从入场起点出现。
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { act, type ReactNode } from "react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { DIAG_BUNDLE_COPY, SLOW_LOADING_HINT } from "../../copy/flows";
import type { LaunchLogDto, LaunchSessionDto } from "../../ipc/diagnostics";
import { clock, formatRelativeLabel } from "../../domain/format";
import { IpcError } from "../../ipc/errors";
import type { RollbackBlockDto } from "../../ipc/backend-reasons";
import type { HistoryEvent, RollbackCheck } from "../../ipc/history";
import type { InstanceSettingsDto } from "../../ipc/instances";
import { GAME_EXIT_EVENT, GAME_LOG_EVENT } from "../../ipc/launch";
import { APP_NAME_EN } from "../../lib/app-info";
import { pickSaveFile } from "../../shell/platform";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider, useNav, type NavApi } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../state/launcher";
import { resources } from "../../state/resource";
import { routeKey } from "../../state/route";
import { sessionOf } from "../../state/selectors";
import { keydown, render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, callsOf, configDto, deferred, emit, instanceDto, memoryAdviceDto, resetRecorder, settle, type Deferred } from "../../test/launcher";
import { RemoteImageProvider } from "../../ui/remote-image";
import { LOGS_COPY } from "./copy";
import InstancePage from "./index";
import styles from "./instance.module.css";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));
vi.mock("../../shell/platform", async (orig) => {
  const actual = await orig<typeof import("../../shell/platform")>();
  return { ...actual, pickSaveFile: vi.fn(actual.pickSaveFile) };
});
// 让位挂到了哪些容器上：jsdom 不做布局，让位本身在这里测不了，只核对它挂对了地方；挂载照常交给真实现
const reflowed = vi.hoisted(() => new Set<Element>());
vi.mock("../../lib/reflow", async (orig) => {
  const mod = await orig<typeof import("../../lib/reflow")>();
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

const css = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "instance.module.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");

/** 选择器恰好是 selector 的那条规则的声明块。 */
function rule(selector: string): string {
  for (const m of css.matchAll(/([^{}]+)\{([^}]*)\}/g)) if (m[1].trim() === selector) return m[2];
  throw new Error(`样式表里没有 ${selector}`);
}

const ID = "樱花生存";
const DAY = 24 * 3600 * 1000;
const NOW = new Date(2026, 9, 31, 12, 0, 0).getTime();

const SETTINGS: InstanceSettingsDto = {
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
};

let view: Rendered | undefined;
let nav: NavApi;
let launcher: LauncherApi;
let history: HistoryEvent[];
/** 非空时可回滚检查等它放行再回答：模拟两份查询先后到达。 */
let checksGate: Deferred<void> | null;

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
  act(() => {
    vi.advanceTimersByTime(ms);
  });
  await flush();
}

async function open() {
  view = render(
    <Providers>
      <Probe />
      <Routed />
    </Providers>,
  );
  await flush();
  act(() => nav.go({ page: "instance", id: ID, tab: "logs" }));
  await flush();
}

function textOf(node: Node): string {
  const t = node.textContent;
  if (t === null) throw new Error("节点没有文本内容");
  return t;
}

/** 标题为 title 的那张卡（卡头的标题是 h3）。 */
function card(title: string): HTMLElement {
  const heading = [...document.querySelectorAll("h3")].find((h) => h.textContent === title && h.closest("[inert]") === null && h.closest('[aria-hidden="true"]') === null);
  const found = heading?.closest<HTMLElement>("[data-pad]");
  if (found === undefined || found === null) throw new Error(`找不到「${title}」卡`);
  return found;
}

/** 控制台卡：加载占位里也有同名标题，按卡片根找，不按标题。 */
function consoleCard(): HTMLElement {
  const grid = document.querySelector<HTMLElement>('[role="tabpanel"] [data-pad]');
  if (grid === null) throw new Error("日志标签里没有卡片");
  return grid;
}

function logArea(): HTMLElement | null {
  return consoleCard().querySelector<HTMLElement>('[role="log"]');
}

function button(name: string): HTMLButtonElement {
  const found = [...document.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.getAttribute("aria-label") === name || b.textContent === name);
  if (found === undefined) throw new Error(`找不到按钮「${name}」`);
  return found;
}

/** 经状态层启动这个实例的一局，等它进入运行，交回会话 id。 */
async function play(id: string): Promise<string> {
  await act(async () => {
    await launcher.actions.launch(id);
    await settle(20);
  });
  const session = sessionOf(launcher.state, id);
  expect(session).toMatchObject({ instanceId: id, phase: "running" });
  if (session === null) throw new Error(`「${id}」启动后应有会话`);
  return session.taskId;
}

function launchLog(texts: readonly string[], startedAt: number): LaunchLogDto {
  return {
    path: "latest.log",
    started_at: startedAt,
    lines: texts.map((text, i) => ({ at: startedAt + i * 1000, level: "info", source: "game", text })),
    omitted: 0,
    ended: { at: startedAt + 60_000, outcome: "exited" },
  };
}

function checksOf(events: readonly HistoryEvent[]): RollbackCheck<RollbackBlockDto>[] {
  const reverted = new Set(events.flatMap((e) => (e.kind === "rollback" ? [e.reverted_event] : [])));
  return events.map((e) => {
    const can = e.kind === "update" && !reverted.has(e.id);
    return { event_id: e.id, can_rollback: can, reason: can ? null : e.kind === "update" ? { kind: "reverted" } : { kind: e.kind } };
  });
}

beforeAll(async () => {
  await import("../../ipc/mock");
});

beforeEach(() => {
  vi.useFakeTimers({ now: NOW });
  resetRecorder(ipc);
  reflowed.clear();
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
  history = [
    { kind: "install", id: "100-000", at: Math.floor(NOW / 1000) - 3600, files: ["sodium-0.5.jar"] },
    {
      kind: "update",
      id: "200-000",
      at: Math.floor(NOW / 1000) - 60,
      file_name: "sodium.jar",
      old_file: "sodium-0.5.jar",
      from_version: "v05",
      to_version: "v06",
      title: "Sodium",
      from_version_number: "0.5.0",
      to_version_number: "0.6.0",
    },
  ];
  checksGate = null;
  bootOverrides(ipc, {
    instances: [instanceDto(ID, { loaders: [{ kind: "fabric", version: "0.16.10" }], mod_count: 0, last_played_at: NOW - DAY })],
    config: configDto({ memory: { max_mb: 4096, min_mb: null, auto: false } }),
  });
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
  ipc.overrides.set("get_instance_settings", () => SETTINGS);
  ipc.overrides.set("list_mods", () => []);
  ipc.overrides.set("check_updates", () => ({ checked: [], candidates: [] }));
  ipc.overrides.set("list_instance_content", () => ({ resource_packs: [], shader_packs: [], worlds: [] }));
  ipc.overrides.set("detect_java", () => []);
  ipc.overrides.set("memory_advice", () => memoryAdviceDto({ version_id: ID }));
  ipc.overrides.set("last_crash", () => null);
  ipc.overrides.set("last_launch_log", () => launchLog(["上一局的第一行", "上一局的第二行"], NOW - DAY));
  ipc.overrides.set("list_history", () => history);
  ipc.overrides.set("rollback_checks", () => {
    const answer = () => checksOf(history);
    return checksGate === null ? answer() : checksGate.promise.then(answer);
  });
  ipc.overrides.set("rollback", (args) => {
    history = [...history, { kind: "rollback", id: "300-000", at: Math.floor(Date.now() / 1000), reverted_event: String(args.eventId) }];
    return null;
  });
  ipc.overrides.set("open_folder", () => null);
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("日志控制台：导出诊断包", () => {
  /** 卡头右侧操作组里最靠右的那个按钮。 */
  const lastHeadAction = () => {
    const heading = [...consoleCard().querySelectorAll("h3")].find((h) => !h.classList.contains("sk-sr-only"));
    return [...(heading?.parentElement?.nextElementSibling?.querySelectorAll("button") ?? [])].at(-1);
  };

  it("使用当前实例生成默认文件名，导出期间防止重复操作，成功后提示保存路径", async () => {
    const dest = "D:/exports/logs.zip";
    const exported = deferred<{ path: string; size_bytes: number; skipped: string[] }>();
    ipc.overrides.set("export_diagnostic_bundle", () => exported.promise);
    vi.mocked(pickSaveFile).mockClear().mockResolvedValueOnce(dest);
    await open();
    const action = button(DIAG_BUNDLE_COPY.action);
    expect(logArea()).not.toBeNull();
    expect(lastHeadAction()).toBe(action);
    expect(action.textContent).toBe(DIAG_BUNDLE_COPY.action);
    click(action);
    await flush();
    expect(pickSaveFile).toHaveBeenCalledWith({
      title: DIAG_BUNDLE_COPY.dialogTitle,
      filter: { name: DIAG_BUNDLE_COPY.filter, extensions: ["zip"] },
      defaultPath: `${APP_NAME_EN}-diagnostics-${ID}-20261031-120000.zip`,
    });
    expect(action.getAttribute("aria-busy")).toBe("true");
    click(action);
    await flush();
    expect(pickSaveFile).toHaveBeenCalledTimes(1);
    expect(callsOf(ipc, "export_diagnostic_bundle")).toEqual([{ versionId: ID, dest }]);
    exported.resolve({ path: dest, size_bytes: 2048, skipped: [] });
    await flush();
    expect(action.getAttribute("aria-busy")).toBeNull();
    expect(launcher.state.toasts.map((t) => [t.tone, t.title, t.body])).toContainEqual(["success", DIAG_BUNDLE_COPY.exported(dest, 0).title, dest]);
  });

  it("暂无日志时也能选择诊断包保存位置，取消后不发起导出", async () => {
    ipc.overrides.set("last_launch_log", () => null);
    ipc.overrides.set("list_launch_logs", () => []);
    vi.mocked(pickSaveFile).mockClear().mockResolvedValueOnce(null);
    await open();
    expect(consoleCard().textContent).toContain(LOGS_COPY.emptyTitle);
    // 与有日志时同一个位置：都是卡头操作组的最右
    expect(lastHeadAction()).toBe(button(DIAG_BUNDLE_COPY.action));
    click(button(DIAG_BUNDLE_COPY.action));
    await flush();
    expect(pickSaveFile).toHaveBeenCalledTimes(1);
    expect(callsOf(ipc, "export_diagnostic_bundle")).toEqual([]);
  });
});

describe("日志控制台：记住自动换行", () => {
  const pressed = () => button("自动换行").getAttribute("aria-pressed");

  it("点开后写进外观偏好，离开日志页再回来仍是换行；再点一次写回不换行", async () => {
    await open();
    expect(pressed()).toBe("false");
    click(button("自动换行"));
    await flush();
    expect(pressed()).toBe("true");
    act(() => nav.go({ page: "home" }));
    await flush();
    act(() => nav.go({ page: "instance", id: ID, tab: "logs" }));
    await flush();
    expect(pressed()).toBe("true");
    click(button("自动换行"));
    await flush();
    expect(pressed()).toBe("false");
    expect(callsOf(ipc, "set_appearance")).toEqual([{ patch: { log_wrap: true } }, { patch: { log_wrap: false } }]);
  });

  it("没存住：按钮退回原样，并提示原因", async () => {
    ipc.overrides.set("set_appearance", () => {
      throw new IpcError("io", "磁盘空间不足");
    });
    await open();
    click(button("自动换行"));
    await flush();
    expect(pressed()).toBe("false");
    expect(launcher.state.toasts.map((t) => [t.tone, t.title])).toContainEqual(["error", "无法保存「自动换行」"]);
  });
});

describe("日志控制台：会话结束与留底的交接", () => {
  /** 启动这一局并推一行输出，交回会话 id。 */
  async function playAndExit(): Promise<string> {
    const sessionId = await play(ID);
    act(() => emit(GAME_LOG_EVENT, { session_id: sessionId, version_id: ID, lines: [{ level: "info", source: "game", text: "这一局的输出" }] }));
    await flush();
    return sessionId;
  }

  it("正常退出：一离开实时就去读留底；停留期满会话清空、留底还没回来时接着画这一局，控制台不重挂", async () => {
    await open();
    const area = logArea();
    if (area === null) throw new Error("控制台没有画出来");
    const sessionId = await playAndExit();
    const log = deferred<LaunchLogDto>();
    ipc.overrides.set("last_launch_log", () => log.promise);
    const before = callsOf(ipc, "last_launch_log").length;

    act(() => emit(GAME_EXIT_EVENT, { session_id: sessionId, version_id: ID, exit_code: 0, crashed: false, killed: false, duration_ms: 60_000 }));
    await flush();
    expect(callsOf(ipc, "last_launch_log")).toHaveLength(before + 1);

    await pass(2000);
    expect(launcher.state.sessions).toEqual([]);
    expect(consoleCard().querySelector('[aria-busy="true"]')).toBeNull();
    expect(logArea()).toBe(area);
    expect(textOf(consoleCard())).toContain("本次会话 · 已结束");

    log.resolve(launchLog(["这一局的输出"], NOW));
    await flush();
    expect(logArea()).toBe(area);
    expect(textOf(consoleCard())).toContain("最近一次启动 · ");
  });

  // jsdom 不做布局，控制台的虚拟列表画不出行：按级别筛选上的计数核对画的是哪一份日志
  it("别的实例那一局崩溃后还停着、本实例又开了一局：控制台只画本实例这一局的输出", async () => {
    const OTHER = "创造";
    ipc.overrides.set("list_instances", () => [instanceDto(ID, { loaders: [{ kind: "fabric", version: "0.16.10" }], mod_count: 0, last_played_at: NOW - DAY }), instanceDto(OTHER)]);
    await open();
    const other = await play(OTHER);
    const warn = (text: string) => ({ level: "warn", source: "game", text });
    act(() => emit(GAME_LOG_EVENT, { session_id: other, version_id: OTHER, lines: [warn("别的实例的第一行"), warn("别的实例的第二行"), warn("别的实例的第三行")] }));
    act(() => emit(GAME_EXIT_EVENT, { session_id: other, version_id: OTHER, exit_code: 1, crashed: true, killed: false, duration_ms: 60_000 }));
    await flush();
    expect(textOf(consoleCard())).toContain("最近一次启动 · ");
    expect(textOf(consoleCard())).toContain("全部2警告及以上0错误0");

    const mine = await play(ID);
    act(() => emit(GAME_LOG_EVENT, { session_id: mine, version_id: ID, lines: [{ level: "info", source: "game", text: "这一局的输出" }] }));
    await flush();
    expect(launcher.state.sessions.map((s) => [s.instanceId, s.phase])).toEqual([
      [OTHER, "crashed"],
      [ID, "running"],
    ]);
    expect(textOf(consoleCard())).toContain("实时 · ");
    expect(textOf(consoleCard())).toContain("全部1警告及以上0错误0");
  });
});

describe("日志控制台：对局选择、搜索与打开日志文件", () => {
  const EARLIER = NOW - 2 * DAY;
  const sessions: LaunchSessionDto[] = [
    { started_at: NOW - DAY, ended: { at: NOW - DAY + 60_000, outcome: "exited" }, latest: true },
    { started_at: EARLIER, ended: { at: EARLIER + 3_723_000, outcome: "crashed" }, latest: false },
    { started_at: NOW - 3 * DAY, ended: null, latest: false },
  ];
  beforeEach(() => {
    ipc.overrides.set("list_launch_logs", () => sessions);
    ipc.overrides.set("launch_log", (args) => ({
      ...launchLog(["前天那一局的输出"], Number(args.startedAt)),
      lines: [{ at: EARLIER, level: "error", source: "game", text: "前天那一局的报错" }],
      ended: { at: EARLIER + 3_723_000, outcome: "crashed" },
    }));
    ipc.overrides.set("reveal_launch_log", () => null);
  });
  const picker = () => consoleCard().querySelector<HTMLButtonElement>('[role="combobox"][aria-label="选择启动记录"]') as HTMLButtonElement;
  /** 打开着的列表里的选项：收起中的上一份列表带 inert，不算。 */
  const options = () => [...document.querySelectorAll<HTMLElement>('[role="option"]')].filter((o) => o.closest("[inert]") === null);
  async function pick(index: number) {
    click(picker());
    await flush();
    click(options()[index]);
    // 等列表收起的退场走完
    await pass(1000);
  }
  const label = (startedAt: number) => `${formatRelativeLabel(startedAt, NOW)} · ${clock(startedAt)}`;

  it("列出保留着的各局，新的在前：开始时间、时长与结局，没写下结局的写明未记录", async () => {
    await open();
    expect(textOf(picker())).toContain(label(NOW - DAY));
    click(picker());
    await flush();
    expect(options().map(textOf)).toEqual([
      `${label(NOW - DAY)}时长 01:00 · 正常退出`,
      `${label(EARLIER)}时长 1:02:03 · 已崩溃`,
      `${label(NOW - 3 * DAY)}未记录结束情况`,
    ]);
  });

  it("选以前的一局：读那一份，副标题写较早的启动与崩溃；打开日志文件定位的也是那一份，回到默认后定位最近一次", async () => {
    await open();
    click(button("打开日志文件"));
    await flush();
    expect(callsOf(ipc, "reveal_launch_log").at(-1)).toEqual({ versionId: ID, startedAt: null });

    await pick(1);
    expect(callsOf(ipc, "launch_log").at(-1)).toEqual({ versionId: ID, startedAt: EARLIER });
    expect(textOf(consoleCard())).toContain(`较早的启动 · ${formatRelativeLabel(EARLIER, NOW)} · 以崩溃结束`);
    expect(textOf(consoleCard())).toContain("全部1警告及以上1错误1");
    click(button("打开日志文件"));
    await flush();
    expect(callsOf(ipc, "reveal_launch_log").at(-1)).toEqual({ versionId: ID, startedAt: EARLIER });

    await pick(0);
    expect(textOf(consoleCard())).toContain("最近一次启动 · ");
    click(button("打开日志文件"));
    await flush();
    expect(callsOf(ipc, "reveal_launch_log").at(-1)).toEqual({ versionId: ID, startedAt: null });
  });

  it("那一局的日志已被轮换掉：定位时报无法打开文件夹，原因照后端的说法", async () => {
    await open();
    await pick(1);
    ipc.overrides.set("reveal_launch_log", () => {
      throw new IpcError("invalid_argument", "该次启动的日志已不再保留", { field: "started_at", reason: "launch_log_missing" });
    });
    click(button("打开日志文件"));
    await flush();
    expect(launcher.state.toasts.map((t) => [t.tone, t.title, t.body])).toContainEqual(["error", "无法打开文件夹", "该次启动的日志已不再保留"]);
  });

  it("看着以前的一局时开了新的一局：回到默认，看这一局的实时输出", async () => {
    await open();
    await pick(1);
    expect(textOf(consoleCard())).toContain("较早的启动 · ");
    await play(ID);
    expect(textOf(consoleCard())).toContain("实时 · ");
    expect(textOf(picker())).not.toContain(label(EARLIER));
  });

  it("开了新的一局、对局列表还没重读回来：默认项写这一局的开始时刻与进行中，列表里仍标着 latest 的上一局排进以前各局、选得到；读回来后这一局不重复列出", async () => {
    await open();
    expect(textOf(picker())).toContain(label(NOW - DAY));
    // 隔一段再开局，两局的钟点不同
    await pass(90 * 60_000);
    const relist = deferred<LaunchSessionDto[]>();
    ipc.overrides.set("list_launch_logs", () => relist.promise);
    await play(ID);
    act(() => resources.invalidate(`log:${ID}`));
    await flush();
    const session = sessionOf(launcher.state, ID);
    if (session === null) throw new Error("开局后应有会话");
    const start = session.startedAt;
    const now = Date.now();
    const at = (startedAt: number) => `${formatRelativeLabel(startedAt, now)} · ${clock(startedAt)}`;
    const listedOptions = [`${at(start)}进行中`, `${at(NOW - DAY)}时长 01:00 · 正常退出`, `${at(EARLIER)}时长 1:02:03 · 已崩溃`, `${at(NOW - 3 * DAY)}未记录结束情况`];
    expect(clock(start)).not.toBe(clock(NOW - DAY));
    expect(textOf(picker())).toBe(at(start));
    click(picker());
    await flush();
    expect(options().map(textOf)).toEqual(listedOptions);
    click(options()[1]);
    await pass(1000);
    expect(callsOf(ipc, "launch_log").at(-1)).toEqual({ versionId: ID, startedAt: NOW - DAY });
    expect(textOf(consoleCard())).toContain("较早的启动 · ");
    expect(textOf(picker())).toBe(at(NOW - DAY));

    // 后端在调启动之后才取这一局的开始时刻，比界面记下的晚一点
    relist.resolve([{ started_at: start + 37, ended: null, latest: true }, ...sessions.map((s) => ({ ...s, latest: false }))]);
    await flush();
    expect(textOf(picker())).toBe(at(NOW - DAY));
    click(picker());
    await flush();
    expect(options().map(textOf)).toEqual(listedOptions);
  });

  it("建日志前就启动失败：默认项写本次启动的时间与失败状态，仍标着 latest 的上一局可以单独选中", async () => {
    ipc.overrides.set("launch_game", () => {
      throw new IpcError("version_broken", "找不到启动入口", { reason: "missing_main_class" });
    });
    ipc.overrides.set("launch_log", () => launchLog(["上一局的第一行", "上一局的第二行"], NOW - DAY));
    await open();
    await act(async () => {
      await launcher.actions.launch(ID);
      await settle(20);
    });
    expect(sessionOf(launcher.state, ID)).toMatchObject({ phase: "failed", startedAt: NOW });
    expect(textOf(consoleCard())).toContain("本次会话 · 已结束");
    expect(textOf(picker())).toBe(label(NOW));
    click(picker());
    await flush();
    expect(options().map(textOf)).toEqual([
      `${label(NOW)}启动失败`,
      `${label(NOW - DAY)}时长 01:00 · 正常退出`,
      `${label(EARLIER)}时长 1:02:03 · 已崩溃`,
      `${label(NOW - 3 * DAY)}未记录结束情况`,
    ]);
    click(options()[1]);
    await pass(1000);
    expect(callsOf(ipc, "launch_log").at(-1)).toEqual({ versionId: ID, startedAt: NOW - DAY });
    expect(textOf(picker())).toBe(label(NOW - DAY));
    expect(textOf(consoleCard())).toContain("较早的启动 · ");
  });

  it("会话结束后按开始时刻匹配后端稍晚建的日志，默认项用会话的开始时间与日志记录的时长和结局", async () => {
    await open();
    const sessionId = await play(ID);
    const start = NOW + 37;
    ipc.overrides.set("list_launch_logs", () => [
      { started_at: start, ended: { at: start + 60_000, outcome: "exited" }, latest: true },
      ...sessions.map((s) => ({ ...s, latest: false })),
    ]);
    act(() => emit(GAME_EXIT_EVENT, { session_id: sessionId, version_id: ID, exit_code: 0, crashed: false, killed: false, duration_ms: 60_000 }));
    await flush();
    click(picker());
    await flush();
    expect(options().map(textOf)[0]).toBe(`${label(NOW)}时长 01:00 · 正常退出`);
    expect(options()).toHaveLength(4);
  });

  it("上一局没能归档且仍标着 latest：选中它后本局结束时仍可查看，会话收起后它才成为默认项", async () => {
    await open();
    await pass(90 * 60_000);
    const sessionId = await play(ID);
    // 后端没能把 latest.log 改名归档：重读回来的列表与开局前相同
    act(() => resources.invalidate(`log:${ID}`));
    await flush();
    const now = Date.now();
    const at = (startedAt: number) => `${formatRelativeLabel(startedAt, now)} · ${clock(startedAt)}`;
    click(picker());
    await flush();
    expect(options().map(textOf)[1]).toBe(`${at(NOW - DAY)}时长 01:00 · 正常退出`);
    click(options()[1]);
    await pass(1000);
    expect(callsOf(ipc, "launch_log").at(-1)).toEqual({ versionId: ID, startedAt: NOW - DAY });
    expect(textOf(consoleCard())).toContain("较早的启动 · ");

    act(() => emit(GAME_EXIT_EVENT, { session_id: sessionId, version_id: ID, exit_code: 0, crashed: false, killed: false, duration_ms: 60_000 }));
    await flush();
    expect(textOf(consoleCard())).toContain("较早的启动 · ");
    expect(textOf(picker())).toBe(at(NOW - DAY));
    act(() => launcher.actions.dismissSession(sessionId));
    await flush();
    expect(textOf(consoleCard())).toContain("最近一次启动 · ");
    expect(textOf(picker())).toBe(at(NOW - DAY));
    click(picker());
    await flush();
    expect(options().map(textOf)).toEqual([`${at(NOW - DAY)}时长 01:00 · 正常退出`, `${at(EARLIER)}时长 1:02:03 · 已崩溃`, `${at(NOW - 3 * DAY)}未记录结束情况`]);
  });

  it("latest.log 头部写坏、列表里没有它：默认视图报读不出，下拉框显示占位，排第一的那份归档按开始时刻读", async () => {
    ipc.overrides.set("last_launch_log", () => {
      throw new IpcError("internal", "会话日志 latest.log 第 0 行格式无效");
    });
    ipc.overrides.set("list_launch_logs", () => sessions.slice(1));
    await open();
    expect(textOf(consoleCard())).toContain("无法读取上次的日志");
    expect(textOf(picker())).toBe("选择启动记录");
    await pick(0);
    expect(callsOf(ipc, "launch_log").at(-1)).toEqual({ versionId: ID, startedAt: EARLIER });
    expect(textOf(consoleCard())).toContain(`较早的启动 · ${formatRelativeLabel(EARLIER, NOW)} · 以崩溃结束`);
  });

  it("latest.log 没建出来、以前各局还在：空状态不说没有启动记录，提示到下拉框里选，下拉框列出以前各局", async () => {
    ipc.overrides.set("last_launch_log", () => null);
    ipc.overrides.set("list_launch_logs", () => sessions.slice(1));
    await open();
    const shown = textOf(consoleCard());
    expect(shown).toContain("未找到最近一次启动的日志");
    expect(shown).toContain("可查看以前的启动记录");
    expect(shown).toContain("请在右上角的下拉列表中选择要查看的启动记录。");
    expect(shown).not.toContain("暂无启动记录");
    expect(shown).not.toContain("游戏启动后");
    click(picker());
    await flush();
    expect(options().map(textOf)).toEqual([`${label(EARLIER)}时长 1:02:03 · 已崩溃`, `${label(NOW - 3 * DAY)}未记录结束情况`]);
  });

  it("latest.log 没建出来、对局列表比它晚读回来：列表到之前接着占位，不先写暂无启动记录再换成提示到下拉框里选", async () => {
    const relist = deferred<LaunchSessionDto[]>();
    ipc.overrides.set("last_launch_log", () => null);
    ipc.overrides.set("list_launch_logs", () => relist.promise);
    await open();
    expect(callsOf(ipc, "last_launch_log")).toEqual([{ versionId: ID }]);
    const busy = () => consoleCard().querySelector('[aria-busy="true"]');
    expect(busy()).not.toBeNull();
    await pass(300);
    expect(busy()).not.toBeNull();
    expect(textOf(consoleCard())).not.toContain("暂无启动记录");

    relist.resolve(sessions.slice(1));
    await flush();
    await pass(300);
    expect(busy()).toBeNull();
    const shown = textOf(consoleCard());
    expect(shown).toContain("未找到最近一次启动的日志");
    expect(shown).toContain("可查看以前的启动记录");
    expect(shown).not.toContain("暂无启动记录");
  });

  it("一局都没有：空状态写暂无启动记录与开局后在此处显示输出，不带下拉框", async () => {
    ipc.overrides.set("last_launch_log", () => null);
    ipc.overrides.set("list_launch_logs", () => []);
    await open();
    const shown = textOf(consoleCard());
    expect(shown).toContain("暂无启动记录");
    expect(shown).toContain("游戏启动后，此处将实时滚动显示输出，并在游戏结束后保留完整日志。");
    expect(shown).not.toContain("可查看以前的启动记录");
    expect(picker()).toBeNull();
  });

  it("看着以前的一局时对局列表重读失败：沿用上一份列表，仍停在那一局", async () => {
    await open();
    await pick(1);
    ipc.overrides.set("list_launch_logs", () => {
      throw new IpcError("internal", "读不出会话日志目录");
    });
    act(() => resources.invalidate(`log:${ID}`));
    await flush();
    expect(textOf(consoleCard())).toContain(`较早的启动 · ${formatRelativeLabel(EARLIER, NOW)} · 以崩溃结束`);
    expect(textOf(picker())).toContain(label(EARLIER));
  });

  it("Ctrl+F 聚焦日志的搜索框；搜索词换一局也保留", async () => {
    await open();
    keydown(window, "f", { ctrlKey: true });
    const search = consoleCard().querySelector<HTMLInputElement>('input[aria-label="搜索日志"]');
    expect(document.activeElement).toBe(search);
    act(() => {
      const input = search as HTMLInputElement;
      const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
      set?.call(input, "报错");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await pick(1);
    expect(consoleCard().querySelector<HTMLInputElement>('input[aria-label="搜索日志"]')?.value).toBe("报错");
  });
});

describe("日志控制台：加载占位", () => {
  it("占位卡头的内边距与控制台卡头一致，上与左右同普通卡片：换成控制台时头部不动，标题与旁边的卡片齐平", () => {
    const paddingOf = (file: string, selector: string) => {
      const source = readFileSync(join(dirname(fileURLToPath(import.meta.url)), file), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
      const block = [...source.matchAll(/([^{}]+)\{([^}]*)\}/g)].find((m) => m[1].trim() === selector);
      if (block === undefined) throw new Error(`${file} 里没有 ${selector}`);
      return /padding:\s*([^;]+);/.exec(block[2])?.[1];
    };
    const head = "var(--sk-space-16) var(--sk-space-18) var(--sk-space-12)";
    expect(paddingOf("../../ui/LogConsole.module.css", ".header")).toBe(head);
    expect(paddingOf("instance.module.css", ".consoleSkeletonHead")).toBe(head);
    expect(paddingOf("instance.module.css", ".consolePad")).toBe("var(--sk-space-16) var(--sk-space-18)");
  });

  it("留底读得慢：卡片从一开始就是控制台的无内边距框架，副标题先占一行；骨架过加载门后换成控制台", async () => {
    const log = deferred<LaunchLogDto>();
    ipc.overrides.set("last_launch_log", () => log.promise);
    await open();
    const frame = consoleCard();
    expect(frame.dataset.pad).toBe("none");
    const layer = () => frame.querySelector<HTMLElement>('[aria-busy="true"] > [aria-hidden="true"]');
    expect(layer()?.hasAttribute("data-pending")).toBe(true);
    expect(layer()?.querySelector("[data-reserve]")).not.toBeNull();
    await pass(300);
    expect(layer()?.hasAttribute("data-pending")).toBe(false);

    log.resolve(launchLog(["上一局的第一行"], NOW - DAY));
    await flush();
    await pass(300);
    expect(consoleCard()).toBe(frame);
    expect(frame.dataset.pad).toBe("none");
    expect(frame.querySelector('[aria-busy="true"]')).toBeNull();
    expect(logArea()).not.toBeNull();
  });

  it("加载期间读屏仍读得到卡片标题：占位整层隐藏，占位外面另有一个同名标题；控制台到了只剩它自己的卡头", async () => {
    const log = deferred<LaunchLogDto>();
    ipc.overrides.set("last_launch_log", () => log.promise);
    await open();
    const headings = () => [...consoleCard().querySelectorAll("h3")].filter((h) => h.closest('[aria-hidden="true"]') === null && h.closest("[inert]") === null).map(textOf);
    expect(headings()).toEqual(["启动日志"]);
    // 占位外面的那个只给读屏：套全局的视觉隐藏类，不占卡头的位置
    expect([...consoleCard().querySelectorAll("h3")].filter((h) => h.closest('[aria-hidden="true"]') === null).map((h) => h.className)).toEqual(["sk-sr-only"]);
    await pass(300);
    expect(headings()).toEqual(["启动日志"]);

    log.resolve(launchLog(["上一局的第一行"], NOW - DAY));
    await flush();
    await pass(300);
    expect(logArea()).not.toBeNull();
    expect(headings()).toEqual(["启动日志"]);
  });

  it("读了 10 s 还没读完：两张卡的「比平时慢」都在占位外面，读屏读得到；读到后撤走", async () => {
    const log = deferred<LaunchLogDto>();
    const events = deferred<HistoryEvent[]>();
    ipc.overrides.set("last_launch_log", () => log.promise);
    ipc.overrides.set("list_history", () => events.promise);
    await open();
    const hints = (root: HTMLElement) => [...root.querySelectorAll("p")].filter((p) => p.textContent === SLOW_LOADING_HINT);
    expect(hints(consoleCard())).toEqual([]);
    expect(hints(card("变更历史"))).toEqual([]);

    await pass(10_000);
    for (const root of [consoleCard(), card("变更历史")]) {
      const found = hints(root);
      expect(found).toHaveLength(1);
      expect(found[0].closest('[aria-hidden="true"]')).toBeNull();
    }

    log.resolve(launchLog(["上一局的第一行"], NOW - DAY));
    events.resolve(history);
    await flush();
    await pass(300);
    expect(hints(consoleCard())).toEqual([]);
    expect(hints(card("变更历史"))).toEqual([]);
  });

  it("级别计数槽按四位定宽，来源组不带计数照默认", async () => {
    await open();
    const group = (label: string) => {
      const el = document.querySelector<HTMLElement>(`[role="radiogroup"][aria-label="${label}"]`);
      if (el === null) throw new Error(`找不到「${label}」`);
      return el;
    };
    expect(group("按级别筛选").style.getPropertyValue("--segment-count-digits")).toBe("4");
    expect(group("按来源筛选").style.getPropertyValue("--segment-count-digits")).toBe("2");
  });
});

describe("日志控制台：日志区的下角", () => {
  it("控制台贴着卡片下沿：日志区的下角圆角取卡片内沿的半径（卡片圆角扣掉 1px 描边），不越出卡片的圆角", async () => {
    await open();
    const area = logArea();
    if (area === null) throw new Error("控制台没有画出来");
    // 日志区自己读 --log-corner、不给时是直角（LogConsole 的用例钉着），这里钉住实例页给的值与挂的位置
    expect(area.closest(`.${styles.consoleBody}`)).not.toBeNull();
    expect(rule(".consoleBody")).toMatch(/--log-corner:\s*calc\(var\(--sk-r-lg\) - 1px\);/);
  });
});

describe("日志控制台：首屏高度", () => {
  const conf = JSON.parse(readFileSync(join(dirname(fileURLToPath(import.meta.url)), "../../../src-tauri/tauri.conf.json"), "utf8")) as {
    app: { windows: { label: string; minHeight: number }[] };
  };

  /** `name: max(下限px, 100vh - 偏移px)` 拆成下限与偏移。 */
  function byWindowHeight(decl: string, name: string): { floor: number; offset: number } {
    const found = new RegExp(`(?:^|[\\s;])${name}:\\s*max\\((\\d+)px,\\s*100vh - (\\d+)px\\);`).exec(decl);
    if (found === null) throw new Error(`没有按窗口高度给的 ${name}`);
    return { floor: Number(found[1]), offset: Number(found[2]) };
  }

  it("最小窗口高度下首屏也露出完整控制台：高度下限不超过最小窗口高减去偏移，两列时历史卡与它等高", () => {
    const main = conf.app.windows.find((w) => w.label === "main");
    if (main === undefined) throw new Error("tauri.conf.json 里没有主窗口");
    const card = byWindowHeight(rule(".console"), "height");
    expect(card.floor).toBeLessThanOrEqual(main.minHeight - card.offset);
    expect(byWindowHeight(rule(".historyCard"), "max-height")).toEqual(card);
  });
});

describe("变更历史：换数据", () => {
  /** 时间线上在场的条目：标题文字与挂载那一刻是否从入场起点（透明）开始。 */
  function timeline(): [string, boolean][] {
    return [...card("变更历史").querySelectorAll<HTMLElement>("ol > li")].map((li) => [textOf(li), li.style.opacity === "0"]);
  }

  it("加载中副标题先占一行，读到后填上文案", async () => {
    const events = deferred<HistoryEvent[]>();
    ipc.overrides.set("list_history", () => events.promise);
    await open();
    const header = card("变更历史");
    expect(header.querySelector("[data-reserve]")).not.toBeNull();
    events.resolve(history);
    await flush();
    await pass(300);
    expect(header.querySelector("[data-reserve]")).toBeNull();
    expect(textOf(header)).toContain("2 条记录 · 1 条可回滚");
  });

  it("骨架显出来之后才读不出：副标题那一行照旧占着，卡头不缩、错误块不上移；重试读到后文案填进同一行", async () => {
    const events = deferred<HistoryEvent[]>();
    ipc.overrides.set("list_history", () => events.promise);
    await open();
    await pass(300);
    const header = card("变更历史");
    expect(header.querySelector("[data-reserve]")).not.toBeNull();

    events.reject(new IpcError("io", "history.json 读不出来"));
    await flush();
    await pass(300);
    expect(textOf(header)).toContain("无法读取变更历史");
    expect(header.querySelector("[data-reserve]")).not.toBeNull();

    ipc.overrides.set("list_history", () => history);
    click(button("重试"));
    await flush();
    await pass(300);
    expect(header.querySelector("[data-reserve]")).toBeNull();
    expect(textOf(header)).toContain("2 条记录 · 1 条可回滚");
  });

  it("回滚后历史先到、可回滚检查后到：两份都落定之前时间线不动，之后新事件从入场起点出现，挂载时就在的不入场", async () => {
    await open();
    expect(timeline().map(([, entering]) => entering)).toEqual([false, false]);

    // 回滚动作自己先核对一次可回滚（这一次不等）；回滚落盘之后两份查询失效重取，检查那份被拦住
    const gate = deferred<void>();
    ipc.overrides.set("rollback", (args) => {
      history = [...history, { kind: "rollback", id: "300-000", at: Math.floor(Date.now() / 1000), reverted_event: String(args.eventId) }];
      checksGate = gate;
      return null;
    });
    click(button("回滚到 0.5.0"));
    await flush();
    expect(callsOf(ipc, "rollback")).toEqual([{ versionId: ID, eventId: "200-000" }]);
    expect(callsOf(ipc, "list_history").length).toBeGreaterThanOrEqual(2);
    expect(timeline()).toHaveLength(2);
    expect(textOf(card("变更历史"))).toContain("2 条记录 · 1 条可回滚");

    gate.resolve();
    await flush();
    const after = timeline();
    expect(after).toHaveLength(3);
    expect(after[0][1]).toBe(true);
    expect(after.slice(1).map(([, entering]) => entering)).toEqual([false, false]);
    expect(textOf(card("变更历史"))).toContain("3 条记录 · 0 条可回滚");
  });
});

describe("变更历史：「显示更早」与滚动区", () => {
  it("超过一页时「显示更早」与时间线同在一个让位容器里：顶上插进新事件时它跟着条目滑，不一帧跳下去", async () => {
    history = Array.from({ length: 31 }, (_, i) => ({ kind: "install" as const, id: `${100 + i}-000`, at: Math.floor(NOW / 1000) - 3600 - i, files: [`mod-${i}.jar`] }));
    await open();
    const more = button("显示更早的 1 条");
    const list = card("变更历史").querySelector<HTMLElement>("ol");
    if (list === null) throw new Error("时间线没有画出来");
    const scroller = list.parentElement;
    if (scroller === null) throw new Error("时间线没有滚动区");
    expect(scroller.contains(more)).toBe(true);
    expect(more.closest("ol")).toBeNull();
    expect(reflowed.has(list)).toBe(true);
    expect(reflowed.has(scroller)).toBe(true);
  });

  it("滚动条槽常驻并伸进卡片右内边距：时间线越过最大高度时条目不收窄，居中的「显示更早」不横移", () => {
    const decl = rule(".timelineScroll");
    expect(decl).toMatch(/overflow:\s*auto;/);
    expect(decl).toMatch(/scrollbar-gutter:\s*stable;/);
    expect(decl).toMatch(/margin-right:\s*calc\(-1 \* var\(--sk-scrollbar-size\)\);/);
  });
});

describe("变更历史：时间的聚焦环", () => {
  it("可聚焦的时间画 box-shadow 聚焦环并关掉兜底 outline：--sk-focus 是阴影列表，代进 outline 整条声明作废，键盘聚焦时什么都不画", () => {
    const decl = rule(".tlTime:focus-visible");
    expect(decl).toMatch(/box-shadow:\s*var\(--sk-focus\);/);
    expect(decl).toMatch(/outline:\s*none;/);
  });
});

function click(el: HTMLElement) {
  act(() => el.click());
}
