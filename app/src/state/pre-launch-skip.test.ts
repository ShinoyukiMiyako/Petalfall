// @vitest-environment jsdom
// 失败卡上的「本次跳过」：启动前命令执行失败后，状态容器带 skipPreLaunch 重新启动这一局。
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { ACTION_ERROR } from "../copy/flows";
import { IpcError } from "../ipc/errors";
import { resetMocks } from "../ipc/mock";
import { failNextMockLaunch } from "../ipc/mock/handlers/launch";
import type { IpcRecorder } from "../test/fake-bridge";
import { accountDto, bootOverrides, callsOf, instanceDto, resetRecorder, startedStore } from "../test/launcher";
import type { FailureFixTarget, LauncherStore } from "./store";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

const T0 = 1_720_000_000_000;
/** 假后端种子里验证正常的微软账户（复位后仍在）。 */
const HANAMI = "6a1f0c0e4b5d4c3e9f2a7b8c9d0e1f20";

function runnable(target: FailureFixTarget): { run: () => Promise<void>; errorTitle: string } {
  if (!("run" in target)) throw new Error("这个修复动作应是要执行的命令，不是导航");
  return target;
}

/** 用例里建的状态容器：断言失败时也要在收尾时停掉，联网状态只能接一个容器，不停会连累后面的用例。 */
let started: LauncherStore | null = null;

const skipArgs = () => callsOf(ipc, "launch_game").map((args) => args.skipPreLaunch);

describe("启动前命令失败后的「本次跳过」", () => {
  // 桥第一次动态引入假后端要真实时间，假定时器推不动：趁还是真定时器时经桥本身走一条命令预热
  beforeAll(async () => {
    resetRecorder(ipc);
    const bridge = await import("../ipc/bridge");
    await bridge.invoke("is_first_run");
  });

  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(T0);
    resetRecorder(ipc);
    resetMocks();
  });
  afterEach(() => {
    started?.stop();
    started = null;
    vi.useRealTimers();
  });

  it("失败通知的第一个按钮是「本次跳过」；选它后同一账户带 skipPreLaunch 重新启动并进入运行", async () => {
    bootOverrides(ipc, { accounts: [accountDto({ uuid: HANAMI, name: "Hanami_Walker", account_type: "microsoft", last_verified_at: T0 })], instances: [instanceDto("生存")] });
    started = await startedStore();
    const store = started;
    failNextMockLaunch("pre_launch_failed", { exit_code: 2 });
    await store.actions.launch("生存");
    expect(store.getState().sessions).toMatchObject([{ phase: "failed", accountUuid: HANAMI, failure: { code: "pre_launch_failed", params: { exit_code: 2 } } }]);
    expect(store.getState().toasts.filter((t) => t.tone === "error").map((t) => [t.title, t.body, t.action?.label])).toEqual([
      ["「生存」启动失败", "启动前命令执行失败", "本次跳过"],
    ]);

    const failed = store.getState().sessions[0].taskId;
    const target = runnable(store.actions.failureFix(failed, "skip_pre_launch_once"));
    expect(target.errorTitle).toBe(ACTION_ERROR.launch("生存"));
    await target.run();
    expect(skipArgs()).toEqual([false, true]);
    expect(callsOf(ipc, "launch_game")[1]).toMatchObject({ accountUuid: HANAMI, offlineFallback: false });
    expect(store.getState().sessions).toMatchObject([{ instanceId: "生存", phase: "running", accountUuid: HANAMI, failure: null }]);
  });
  it("同一账户正被另一局用着：「本次跳过」先弹同号确认，确认后这一局照样不执行启动前命令", async () => {
    bootOverrides(ipc, {
      accounts: [accountDto({ uuid: HANAMI, name: "Hanami_Walker", account_type: "microsoft", last_verified_at: T0 })],
      instances: [instanceDto("生存", { isolated: true }), instanceDto("创造", { isolated: true })],
    });
    // 启动前命令只在「生存」不跳过时失败；其余照常拉起
    ipc.overrides.set("launch_game", (args) => {
      if (args.versionId === "生存" && args.skipPreLaunch !== true) throw new IpcError("pre_launch_failed", "启动前命令以退出码 1 结束", { exit_code: 1 });
      return { pid: 1, offline: false };
    });
    started = await startedStore();
    const store = started;
    await store.actions.launch("创造");
    await store.actions.launch("生存");
    await store.actions.resolveLaunchPrompt(true);
    const failed = store.getState().sessions.find((s) => s.instanceId === "生存");
    expect(failed).toMatchObject({ phase: "failed", failure: { code: "pre_launch_failed" } });
    if (failed === undefined) throw new Error("「生存」应停在失败卡上");

    await runnable(store.actions.failureFix(failed.taskId, "skip_pre_launch_once")).run();
    expect(store.getState().launchPrompt).toEqual({ instanceId: "生存", sharedWith: "创造", accountName: "Hanami_Walker", quickPlay: null, skipPreLaunch: true });
    await store.actions.resolveLaunchPrompt(true);
    expect(callsOf(ipc, "launch_game").map((args) => [args.versionId, args.skipPreLaunch])).toEqual([
      ["创造", false],
      ["生存", false],
      ["生存", true],
    ]);
    expect(store.getState().sessions.find((s) => s.instanceId === "生存")).toMatchObject({ phase: "running", failure: null });
  });
});
