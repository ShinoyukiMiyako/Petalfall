// @vitest-environment jsdom
// @module-tag heavy-page
import { act } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../art/illustrations/test-canvas";
import type { ConfigDto } from "../ipc/config";
import type { JavaUpdateOutcomeDto } from "../ipc/java";
import { GAME_EXIT_EVENT } from "../ipc/launch";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../state/launcher";
import { render, stubMatchMedia, stubResizeObserver } from "../test/dom";
import type { IpcRecorder } from "../test/fake-bridge";
import { bootOverrides, callsOf, configDto, deferred, emit, resetRecorder, runningGameInfo, settle, type BootData } from "../test/launcher";
import { JAVA_UPDATE_DELAY_MS, JAVA_UPDATE_INTERVAL_MS } from "./java-auto-update";
import { OverlayRoot } from "./overlay";
import { ShellProvider } from "./shell";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

let launcher: LauncherApi;
let outcome: JavaUpdateOutcomeDto;

function Probe() {
  launcher = useLauncher();
  return null;
}

async function mount(data: BootData = {}) {
  bootOverrides(ipc, data);
  render(
    <AppearanceProvider initial={{ ...DEFAULT_APPEARANCE, petals: false }}>
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>,
  );
  await act(async () => {
    await settle();
  });
}

const advance = (ms: number) =>
  act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
    await settle();
  });

const checks = () => callsOf(ipc, "check_java_updates").length;
const updatedMajors = () => callsOf(ipc, "update_java").map((args) => args.requiredMajor);
// 启动器自己的更新检查也在跑，会弹它的通知：只看 Java 的
const toastTitles = () => launcher.state.toasts.map((t) => t.title).filter((title) => title.includes("Java"));
const withAutoDownload = (on: boolean): ConfigDto => configDto({ auto_download_java: on });

beforeEach(() => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  stubResizeObserver();
  stubMatchMedia(false);
  stubCanvas();
  vi.spyOn(console, "info").mockImplementation(() => undefined);
  ipc.overrides.set("check_java_updates", () => [
    { major: 17, installed: "17.0.8", latest: "17.0.15" },
    { major: 21, installed: "21.0.5", latest: "21.0.7" },
  ]);
  outcome = { status: "updated", from: "21.0.5", to: "21.0.7" };
  ipc.overrides.set("update_java", (args) => (args.requiredMajor === 21 ? outcome : { status: "updated", from: "17.0.8", to: "17.0.15" }));
});

describe("托管 Java 的后台自动更新", () => {
  it("开着「自动下载 Java」：启动 1 分钟后查一次，有新版本的主版本各排一个更新任务；之后每 12 小时再查", async () => {
    await mount({ config: withAutoDownload(true) });
    await advance(JAVA_UPDATE_DELAY_MS - 1);
    expect(checks()).toBe(0);
    await advance(1);
    expect(checks()).toBe(1);
    expect(updatedMajors()).toEqual([17, 21]);
    expect(launcher.state.tasks.map((t) => [t.title, t.status])).toEqual([
      ["更新 Java 17", "done"],
      ["更新 Java 21", "done"],
    ]);
    expect(toastTitles()).toEqual(["Java 17 已更新到 17.0.15", "Java 21 已更新到 21.0.7"]);

    await advance(JAVA_UPDATE_INTERVAL_MS - 1);
    expect(checks()).toBe(1);
    await advance(1);
    expect(checks()).toBe(2);
  });

  it("关着「自动下载 Java」时不检查，也不联网", async () => {
    await mount({ config: withAutoDownload(false) });
    await advance(JAVA_UPDATE_DELAY_MS + JAVA_UPDATE_INTERVAL_MS);
    expect(checks()).toBe(0);
  });

  it("首次启动向导期间不查", async () => {
    await mount({ config: withAutoDownload(true), firstRun: true });
    await advance(JAVA_UPDATE_DELAY_MS + JAVA_UPDATE_INTERVAL_MS);
    expect(checks()).toBe(0);
  });

  it("到点时有游戏在跑就先不查，游戏全部退出后再查并排上", async () => {
    const game = runningGameInfo();
    await mount({ config: withAutoDownload(true), runningGame: { games: [game], broken_records: [] } });
    await advance(JAVA_UPDATE_DELAY_MS);
    expect(checks()).toBe(0);

    act(() => emit(GAME_EXIT_EVENT, { session_id: game.session_id, version_id: game.version_id, exit_code: 0, crashed: false, killed: false, duration_ms: 1000 }));
    await advance(0);
    expect(checks()).toBe(1);
    expect(updatedMajors()).toEqual([17, 21]);
  });

  it("后台排的更新已是最新版本时不通知；上一轮的还没做完时这一轮不重复排、不提示重复", async () => {
    ipc.overrides.set("check_java_updates", () => [{ major: 21, installed: "21.0.5", latest: "21.0.7" }]);
    outcome = { status: "current", version: "21.0.7" };
    await mount({ config: withAutoDownload(true) });
    await advance(JAVA_UPDATE_DELAY_MS);
    expect(launcher.state.tasks.map((t) => [t.detail, t.status])).toEqual([["Mojang 21.0.7 · 已是最新版本", "done"]]);
    expect(toastTitles()).toEqual([]);

    const pending = deferred<JavaUpdateOutcomeDto>();
    ipc.overrides.set("update_java", () => pending.promise);
    await advance(JAVA_UPDATE_INTERVAL_MS);
    expect(updatedMajors()).toEqual([21, 21]);
    await advance(JAVA_UPDATE_INTERVAL_MS);
    expect(checks()).toBe(3);
    expect(updatedMajors()).toEqual([21, 21]);
    expect(toastTitles()).toEqual([]);
  });
});
