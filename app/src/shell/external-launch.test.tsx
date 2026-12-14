// @vitest-environment jsdom
// 快捷方式的启动请求放在后端等着取：首次启动向导没走完时不取，走完后取走并启动；之后每来一次通知再取。
// 办不了的以通知说明，参数认不出时标题说是快捷方式的问题。
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SHORTCUT_COPY } from "../copy/shortcut";
import { EXTERNAL_LAUNCH_EVENT, type ExternalLaunchDto } from "../ipc/shortcuts";
import { LauncherProvider } from "../state/launcher";
import { LauncherStore } from "../state/store";
import { render } from "../test/dom";
import type { IpcRecorder } from "../test/fake-bridge";
import { bootOverrides, callsOf, configDto, emit, resetRecorder, settle } from "../test/launcher";
import { useExternalLaunches } from "./external-launch";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

let pending: ExternalLaunchDto[];
let store: LauncherStore;

function Host() {
  useExternalLaunches();
  return null;
}

async function mount(firstRun: boolean): Promise<void> {
  bootOverrides(ipc, { firstRun });
  ipc.overrides.set("take_external_launches", () => pending.splice(0));
  ipc.overrides.set("launch_game", () => ({ pid: 1 }));
  store = new LauncherStore();
  render(
    <LauncherProvider store={store}>
      <Host />
    </LauncherProvider>,
  );
  await settle();
}

beforeEach(() => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  pending = [];
});
afterEach(() => {
  vi.useRealTimers();
});

describe("从快捷方式来的启动请求", () => {
  it("首次启动向导走完之前不取；走完后取走并照常启动", async () => {
    pending = [{ kind: "instance", version_id: "生存", game_dir: configDto().game_dir, quick_play: null }];
    await mount(true);
    expect(callsOf(ipc, "take_external_launches")).toEqual([]);

    ipc.overrides.set("complete_first_run", () => null);
    await store.actions.completeFirstRun(configDto().game_dir, []);
    await settle();
    expect(callsOf(ipc, "take_external_launches")).toHaveLength(1);
    expect(callsOf(ipc, "launch_game")).toMatchObject([{ versionId: "生存", quickPlay: null }]);
  });

  it("已经开着时每来一次通知再取；参数认不出的以通知说明，不启动", async () => {
    await mount(false);
    expect(callsOf(ipc, "take_external_launches")).toHaveLength(1);

    pending = [{ kind: "invalid" }];
    emit(EXTERNAL_LAUNCH_EVENT, null);
    await settle();
    expect(callsOf(ipc, "take_external_launches")).toHaveLength(2);
    expect(callsOf(ipc, "launch_game")).toEqual([]);
    expect(store.getState().toasts).toMatchObject([{ tone: "error", title: SHORTCUT_COPY.launchError, body: SHORTCUT_COPY.invalid }]);
  });
});
