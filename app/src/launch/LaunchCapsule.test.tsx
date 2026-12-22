// @vitest-environment jsdom
// @module-tag heavy-page
// 启动胶囊的焦点：键盘按了面上的按钮，换上的新面接住焦点，不随旧面一起丢到 body；
// 按钮在进行中变成不可用时保持可聚焦，焦点留在按钮上。以及换面时的组装与文字槽。
import { frameData } from "framer-motion";
import { act, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { stubCanvas } from "../art/illustrations/test-canvas";
import { ACTION_ERROR, CONFIRM_COPY, INSTANCE_IN_USE_COPY, LAUNCH_COPY, SESSION_COPY } from "../copy/flows";
import { PACK_CHECK_COPY } from "../copy/pack-follow";
import { STOPPED_LINGER_MS } from "../domain/limits";
import { IpcError } from "../ipc/errors";
import type { InstanceDto } from "../ipc/instances";
import { GAME_EXIT_EVENT, LAUNCH_PHASE_EVENT } from "../ipc/launch";
import { LauncherProvider, useLauncher, type LauncherApi } from "../state/launcher";
import { sessionOf } from "../state/selectors";
import type { SessionState } from "../state/session";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../test/dom";
import type { IpcRecorder } from "../test/fake-bridge";
import { emulateFocusFixup } from "../test/focus-fixup";
import { bootOverrides, callsOf, cancelledError, deferred, emit, instanceDto, resetRecorder, settle } from "../test/launcher";
import { CONFIRM_CANCEL_LABEL } from "../ui/ConfirmDialog";
import { OverlayRoot } from "../shell/overlay";
import { ShellProvider } from "../shell/shell";
import { assemblyExitMs } from "../art/iso/AssemblingBlock";
import { assembly, capsuleSwap, fade } from "../lib/motion";
import { feedSpeed, publishSpeed, SPEED_REFRESH_MS, startSpeed } from "../lib/progress-display";
import { capsuleLayoutKey, faceKey, faceSwap, fillOf, holdFor, LaunchCapsule, TEXT_SLOTS } from "./LaunchCapsule";
import { sessionPhaseLabel } from "./launchView";
import { useLaunch, type LaunchEntry } from "./useLaunch";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

const launchOverride = vi.hoisted(() => ({ current: null as ((orig: LaunchEntry) => LaunchEntry) | null }));
vi.mock("./useLaunch", async (orig) => {
  const mod = await orig<typeof import("./useLaunch")>();
  return {
    ...mod,
    useLaunch: (instanceId: string) => {
      const entry = mod.useLaunch(instanceId);
      return launchOverride.current === null ? entry : launchOverride.current(entry);
    },
  };
});

// 面上的按钮图标没有自己的状态，按图标名计数，数的就是面（连同胶囊）的渲染次数；方块自己的组装节拍不算在里面。计数外壳直接调用原组件函数
const iconRenders = vi.hoisted(() => new Map<string, number>());
vi.mock("../art/Icon", async (orig) => {
  const mod = await orig<typeof import("../art/Icon")>();
  return {
    ...mod,
    Icon: (props: Parameters<typeof mod.Icon>[0]) => {
      iconRenders.set(props.name, (iconRenders.get(props.name) ?? 0) + 1);
      return mod.Icon(props);
    },
  };
});

let view: Rendered | undefined;
let launcher: LauncherApi;
/** 另挂一枚同实例的胶囊：模拟胶囊随换页在别处重新挂载。 */
let showSecond: (on: boolean) => void = () => {
  throw new Error("Host 还没挂载");
};
/** 交给第一枚胶囊的 onMorphStart；用例自己装，收尾清掉。 */
let morphStart: ((startedAt: number) => void) | undefined;
/** 另挂一个实例的胶囊与它的启动入口：看一局的加载或运行怎么挡住别的实例的入口。 */
let showOther: (id: string | null) => void = () => {
  throw new Error("Host 还没挂载");
};
/** 另一个实例的启动入口最近一次渲染时的禁用原因。胶囊只在就绪面上画它，失败、已结束的会话视图下从入口直接读。 */
let otherBlocked: string | null = null;

function BlockedProbe({ instanceId }: { instanceId: string }) {
  otherBlocked = useLaunch(instanceId).blocked;
  return null;
}

function Host() {
  launcher = useLauncher();
  const [second, setSecond] = useState(false);
  const [other, setOther] = useState<string | null>(null);
  showSecond = setSecond;
  showOther = setOther;
  return (
    <>
      <button type="button">别处</button>
      {launcher.state.instances.some((i) => i.id === "生存") && <LaunchCapsule instanceId="生存" onMorphStart={morphStart} />}
      {second && (
        <div data-testid="second">
          <LaunchCapsule instanceId="生存" />
        </div>
      )}
      {other !== null && (
        <div data-testid="other">
          <LaunchCapsule instanceId={other} />
          <BlockedProbe instanceId={other} />
        </div>
      )}
    </>
  );
}

const flush = () =>
  act(async () => {
    await settle();
  });

const buttonByText = (text: string) => {
  const el = [...document.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === text);
  if (el === undefined) throw new Error(`找不到按钮 ${text}`);
  return el;
};
/** 按浏览器对原生按钮的键盘激活：Enter 的 keydown 没被 preventDefault 就派发 click（jsdom 不做这一步）。 */
const pressEnter = (el: HTMLElement) =>
  act(() => {
    if (el.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))) el.click();
  });

const cancelButton = () => {
  const el = document.querySelector<HTMLButtonElement>(`button[aria-label="${LAUNCH_COPY.cancel}"]`);
  if (el === null) throw new Error("找不到取消启动按钮");
  return el;
};

beforeEach(async () => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  stubResizeObserver();
  stubMatchMedia(false);
  stubCanvas();
  bootOverrides(ipc, { instances: [instanceDto("生存")], pins: [] });
  // 启动一直不返回：会话停在加载阶段，胶囊停在加载面
  ipc.overrides.set("launch_game", () => new Promise(() => undefined));
  view = render(
    <LauncherProvider>
      <ShellProvider>
        <Host />
        <OverlayRoot />
      </ShellProvider>
    </LauncherProvider>,
  );
  await flush();
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  morphStart = undefined;
  otherBlocked = null;
  launchOverride.current = null;
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("启动胶囊换面时的焦点", () => {
  it("焦点在「启动」上按下：换成加载面后焦点落到「取消启动」", async () => {
    const go = buttonByText(LAUNCH_COPY.launch);
    act(() => go.focus());
    act(() => go.click());
    await flush();
    expect(launcher.state.sessions.map((s) => s.instanceId)).toEqual(["生存"]);
    expect(document.activeElement).toBe(cancelButton());
  });

  it("焦点在「取消启动」上按下：正在结束期间焦点留在按钮上，按钮读出不可用且不再响应", async () => {
    onTestFinished(emulateFocusFixup());
    ipc.overrides.set("cancel_task", () => new Promise(() => undefined));
    act(() => {
      void launcher.actions.launch("生存");
    });
    await flush();
    const cancel = cancelButton();
    act(() => cancel.focus());
    act(() => cancel.click());
    await flush();
    const session = sessionOf(launcher.state, "生存");
    if (session === null) throw new Error("没有会话");
    expect(callsOf(ipc, "cancel_task")).toEqual([{ taskId: session.taskId }]);
    expect(cancel.isConnected).toBe(true);
    expect(cancel.disabled).toBe(false);
    expect(cancel.getAttribute("aria-disabled")).toBe("true");
    expect(document.activeElement).toBe(cancel);
    pressEnter(cancel);
    await flush();
    expect(callsOf(ipc, "cancel_task")).toHaveLength(1);
  });

  it("焦点在「取消启动」上、加载面坐定换成运行面：坐定期间焦点留在胶囊里，换面后交给「结束游戏」", async () => {
    onTestFinished(emulateFocusFixup());
    const started = deferred<{ pid: number }>();
    ipc.overrides.set("launch_game", () => started.promise);
    const go = buttonByText(LAUNCH_COPY.launch);
    act(() => go.focus());
    act(() => go.click());
    await flush();
    const cancel = cancelButton();
    expect(document.activeElement).toBe(cancel);

    await act(async () => {
      started.resolve({ pid: 4242 });
      await settle();
    });
    expect(sessionOf(launcher.state, "生存")?.phase).toBe("running");
    // 旧面留住演完坐定：取消启动此时不可用，但焦点不丢
    expect(cancel.isConnected).toBe(true);
    expect(cancel.getAttribute("aria-disabled")).toBe("true");
    expect(document.activeElement).toBe(cancel);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(2000);
    });
    expect(document.activeElement).toBe(buttonByText(LAUNCH_COPY.stopGame));
  });

  it("焦点在「取消启动」上、取消成功换成没有按钮的已结束面：焦点交给胶囊本身，不随旧面丢到 body", async () => {
    const launched = deferred<{ pid: number }>();
    ipc.overrides.set("launch_game", () => launched.promise);
    act(() => {
      void launcher.actions.launch("生存");
    });
    await flush();
    const cancel = cancelButton();
    act(() => cancel.focus());
    act(() => cancel.click());
    await act(async () => {
      launched.reject(cancelledError());
      await settle();
    });
    expect(sessionOf(launcher.state, "生存")?.phase).toBe("stopped");
    // 拆散的动画留住旧面一小会儿（最长是三面都落了的时候），之后换成已结束面；已结束面停留的计时还没到
    await act(async () => {
      await vi.advanceTimersByTimeAsync(assemblyExitMs("disassemble", 3) + 20);
    });
    const stopped = document.querySelector<HTMLElement>('[data-face="stopped:cancelled"]');
    if (stopped === null) throw new Error("没有换成已结束面");
    expect(stopped.querySelector("button")).toBeNull();
    // 旧面此刻还在演退场，演完即被移除：焦点留在它的按钮上就会随之落回 body，所以换面这一刻就交给胶囊
    const capsule = document.querySelector<HTMLElement>(`[role="group"][aria-label="${LAUNCH_COPY.group("生存")}"]`);
    if (capsule === null) throw new Error("找不到启动胶囊");
    expect(document.activeElement).toBe(capsule);
    expect(capsule.tabIndex).toBe(-1);

    // 已结束面停留到期、回到可启动的面：焦点仍在胶囊里，交给「启动游戏」
    await act(async () => {
      await vi.advanceTimersByTimeAsync(STOPPED_LINGER_MS);
    });
    expect(launcher.state.sessions).toEqual([]);
    expect(document.activeElement).toBe(buttonByText(LAUNCH_COPY.launch));
  });

  it("焦点不在胶囊里时换面不抢焦点", async () => {
    const elsewhere = buttonByText("别处");
    act(() => elsewhere.focus());
    act(() => {
      void launcher.actions.launch("生存");
    });
    await flush();
    expect(cancelButton().isConnected).toBe(true);
    expect(document.activeElement).toBe(elsewhere);
  });
});

describe("就绪面的带原因禁用", () => {
  const refreshWith = async (activity: "backing_up" | null) => {
    ipc.overrides.set("list_instances", () => [instanceDto("生存", { activity })]);
    await act(async () => {
      await launcher.actions.refreshInstances();
      await settle();
    });
  };

  it("存档备份开始又结束：聚焦着的「启动」不换节点，焦点留着；备份期间读出不可用，点击不启动", async () => {
    const go = buttonByText(LAUNCH_COPY.launch);
    act(() => go.focus());

    await refreshWith("backing_up");
    expect(buttonByText(LAUNCH_COPY.launch)).toBe(go);
    expect(document.activeElement).toBe(go);
    expect(go.getAttribute("aria-disabled")).toBe("true");
    pressEnter(go);
    await flush();
    expect(callsOf(ipc, "launch_game")).toHaveLength(0);

    await refreshWith(null);
    expect(buttonByText(LAUNCH_COPY.launch)).toBe(go);
    expect(document.activeElement).toBe(go);
    expect(go.getAttribute("aria-disabled")).toBeNull();
    pressEnter(go);
    await flush();
    expect(callsOf(ipc, "launch_game")).toHaveLength(1);
  });
});

describe("被别的实例当作基底时的启动", () => {
  const refreshWith = async (over: { activity: "inherited" | null; used_by: string | null }) => {
    ipc.overrides.set("list_instances", () => [instanceDto("生存", over)]);
    await act(async () => {
      await launcher.actions.refreshInstances();
      await settle();
    });
  };

  it("「启动」保持可聚焦、读出不可用，点击不启动，提示写明是谁在用；放开后不换节点", async () => {
    const go = buttonByText(LAUNCH_COPY.launch);
    act(() => go.focus());

    await refreshWith({ activity: "inherited", used_by: "Fabric 1.20.1" });
    expect(buttonByText(LAUNCH_COPY.launch)).toBe(go);
    expect(go.getAttribute("aria-disabled")).toBe("true");
    act(() => {
      go.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tipId = go.getAttribute("aria-describedby");
    if (tipId === null) throw new Error("悬停后没有关联提示气泡");
    expect(document.getElementById(tipId)?.textContent).toBe(INSTANCE_IN_USE_COPY.launch("Fabric 1.20.1"));
    pressEnter(go);
    await flush();
    expect(callsOf(ipc, "launch_game")).toHaveLength(0);

    await refreshWith({ activity: null, used_by: null });
    expect(buttonByText(LAUNCH_COPY.launch)).toBe(go);
    expect(go.getAttribute("aria-disabled")).toBeNull();
    pressEnter(go);
    await flush();
    expect(callsOf(ipc, "launch_game")).toHaveLength(1);
  });
});

describe("损坏面的带原因禁用", () => {
  const refreshWith = async (over: { activity?: "backing_up" | "modifying" | "inherited" | null; used_by?: string | null; modpack_incomplete?: boolean; unrepairable?: InstanceDto["unrepairable"] }) => {
    ipc.overrides.set("list_instances", () => [instanceDto("生存", { status: "broken", broken_reason: { kind: "missing_json" }, activity: null, ...over })]);
    await act(async () => {
      await launcher.actions.refreshInstances();
      await settle();
    });
  };
  const repair = () => buttonByText(LAUNCH_COPY.repairAndLaunch);

  it.each([
    ["正在备份", { activity: "backing_up" as const }],
    ["正在改动", { activity: "modifying" as const }],
    ["被别的实例当作基底", { activity: "inherited" as const, used_by: "Fabric 1.20.1" }],
  ])("%s：「修复并启动」保持可聚焦、读出不可用，点击不排补全；放开后不换节点，点了才排", async (_name, over) => {
    await refreshWith({});
    const go = repair();
    act(() => go.focus());
    await refreshWith(over);
    expect(repair()).toBe(go);
    expect(document.activeElement).toBe(go);
    expect(go.getAttribute("aria-disabled")).toBe("true");
    pressEnter(go);
    await flush();
    expect(launcher.state.tasks).toEqual([]);

    await refreshWith({});
    expect(repair()).toBe(go);
    expect(go.getAttribute("aria-disabled")).toBeNull();
    pressEnter(go);
    await flush();
    expect(launcher.state.tasks.map((t) => t.spec.command)).toEqual(["repair_instance"]);
  });

  it.each([
    ["没被占着", null],
    ["同时正在备份（修不好排在被占着之前说）", "backing_up" as const],
  ])("补全修不好、%s：「修复并启动」保持可聚焦、读出不可用，提示是后端给的原因，点了不发补全", async (_name, activity) => {
    const reason = "缺少版本 JSON，且未记录原先安装的内容";
    await refreshWith({ activity, unrepairable: { kind: "no_record", rename_to: null } });
    const go = repair();
    act(() => go.focus());
    expect(document.activeElement).toBe(go);
    expect(go.getAttribute("aria-disabled")).toBe("true");
    act(() => {
      go.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tipId = go.getAttribute("aria-describedby");
    if (tipId === null) throw new Error("悬停后没有关联提示气泡");
    expect(document.getElementById(tipId)?.textContent).toBe(reason);
    const errorsBefore = launcher.state.toasts.filter((t) => t.tone === "error");
    pressEnter(go);
    await flush();
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
    expect(launcher.state.tasks).toEqual([]);
    // 点击漏到状态容器的话，启动拦截同样不排补全，却会报一条错：没有新的错误通知才说明点击在入口就被拦下了
    expect(launcher.state.toasts.filter((t) => t.tone === "error")).toEqual(errorsBefore);
  });
});

describe("失败面的「修复实例」", () => {
  it("版本文件不完整、失败后重扫出实例无法通过补全修复：点了不发补全，按补全的标题报出后端给的原因", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    const reason = "缺少版本 JSON，且未记录原先安装的内容";
    ipc.overrides.set("launch_game", () => {
      throw new IpcError("version_broken", "无法读取版本 JSON");
    });
    await act(async () => {
      await launcher.actions.launch("生存");
      await settle();
    });
    ipc.overrides.set("list_instances", () => [instanceDto("生存", { status: "broken", broken_reason: { kind: "missing_json" }, unrepairable: { kind: "no_record", rename_to: null }, mc_version: null })]);
    await act(async () => {
      await launcher.actions.refreshInstances();
      await settle();
    });
    expect(sessionOf(launcher.state, "生存")).toMatchObject({ phase: "failed", failure: { code: "version_broken" } });
    act(() => buttonByText("修复实例").click());
    await flush();
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
    expect(launcher.state.tasks).toEqual([]);
    expect(launcher.state.toasts.map((t) => [t.tone, t.title, t.body])).toContainEqual(["error", ACTION_ERROR.repair, reason]);
  });
});

/** 打开着的确认框：关闭后在退场动画期间仍挂着，带 data-exiting 的不算。 */
const openDialogs = () => [...document.querySelectorAll<HTMLElement>('[role="dialog"]')].filter((el) => el.closest("[data-exiting]") === null);

const dialogButton = (text: string) => {
  const [dialog] = openDialogs();
  if (dialog === undefined) throw new Error("确认框没有打开");
  const el = [...dialog.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === text);
  if (el === undefined) throw new Error(`确认框里找不到按钮 ${text}`);
  return el;
};

describe("运行面「结束游戏」", () => {
  async function runningCapsule() {
    ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
    // 结束一直不返回：入口停在「正在结束」
    ipc.overrides.set("stop_game", () => new Promise(() => undefined));
    await act(async () => {
      await launcher.actions.launch("生存");
      await settle();
    });
    // 加载面坐定后才换成运行面
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2000);
    });
    expect(sessionOf(launcher.state, "生存")?.phase).toBe("running");
    return buttonByText(LAUNCH_COPY.stopGame);
  }

  it("确认结束后焦点回到按钮并留在按钮上：正在结束期间读出不可用，再按不重复弹确认", async () => {
    onTestFinished(emulateFocusFixup());
    const stop = await runningCapsule();
    act(() => stop.focus());
    act(() => stop.click());
    await flush();
    act(() => dialogButton(CONFIRM_COPY.stopGame("生存").confirmLabel).click());
    await flush();

    const session = sessionOf(launcher.state, "生存");
    if (session === null) throw new Error("没有会话");
    expect(callsOf(ipc, "stop_game")).toEqual([{ sessionId: session.taskId }]);
    expect(stop.isConnected).toBe(true);
    expect(stop.textContent).toBe(LAUNCH_COPY.stopGame);
    expect(stop.disabled).toBe(false);
    expect(stop.getAttribute("aria-disabled")).toBe("true");
    expect(stop.getAttribute("aria-busy")).toBe("true");
    expect(document.activeElement).toBe(stop);
    expect(openDialogs()).toHaveLength(0);

    pressEnter(stop);
    act(() => stop.click());
    await flush();
    expect(openDialogs()).toHaveLength(0);
    expect(callsOf(ipc, "stop_game")).toHaveLength(1);
    expect(document.activeElement).toBe(stop);
  });

  it("计时按这一局进入运行的时刻满整秒时跳：运行面晚于进入运行才画出来，时长也不比真实的慢一拍", async () => {
    await runningCapsule();
    const session = sessionOf(launcher.state, "生存");
    if (session === null || session.runningSince === null) throw new Error("运行中的会话应有起点");
    const since = session.runningSince;
    for (let i = 0; i < 20; i++) {
      await act(async () => {
        await vi.advanceTimersByTimeAsync(100);
      });
      expect(document.body.textContent).toContain(LAUNCH_COPY.runningTitle(Date.now() - since));
    }
  });

  it("确认框取消：焦点回到按钮，按钮照常可用", async () => {
    onTestFinished(emulateFocusFixup());
    const stop = await runningCapsule();
    act(() => stop.focus());
    act(() => stop.click());
    await flush();
    act(() => dialogButton(CONFIRM_CANCEL_LABEL).click());
    await flush();
    expect(callsOf(ipc, "stop_game")).toHaveLength(0);
    expect(document.activeElement).toBe(stop);
    expect(stop.getAttribute("aria-disabled")).toBeNull();
    expect(stop.getAttribute("aria-busy")).toBeNull();
  });
});

describe("别的实例也有会话时：入口只动自己这一局", () => {
  const runToRunning = async (id: string) => {
    await act(async () => {
      await launcher.actions.launch(id);
      await settle();
    });
    // 加载面坐定后才换成运行面
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2000);
    });
    const session = sessionOf(launcher.state, id);
    if (session === null || session.phase !== "running") throw new Error(`${id} 没有进入运行`);
    return session;
  };
  const crash = async (session: SessionState) => {
    act(() => emit(GAME_EXIT_EVENT, { session_id: session.taskId, version_id: session.instanceId, exit_code: 1, crashed: true, killed: false, duration_ms: 1000 }));
    await flush();
  };
  const phases = () => launcher.state.sessions.map((s) => [s.instanceId, s.phase]);

  beforeEach(async () => {
    ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
    ipc.overrides.set("last_crash", () => null);
    ipc.overrides.set("list_instances", () => [instanceDto("生存"), instanceDto("创造")]);
    await act(async () => {
      await launcher.actions.refreshInstances();
      await settle();
    });
  });

  it("创造停在崩溃卡上、生存在跑：生存胶囊上确认结束，结束的是生存这一局，创造的崩溃卡还在", async () => {
    ipc.overrides.set("stop_game", () => new Promise(() => undefined));
    await crash(await runToRunning("创造"));
    const survival = await runToRunning("生存");
    expect(phases()).toEqual([
      ["创造", "crashed"],
      ["生存", "running"],
    ]);
    act(() => buttonByText(LAUNCH_COPY.stopGame).click());
    await flush();
    act(() => dialogButton(CONFIRM_COPY.stopGame("生存").confirmLabel).click());
    await flush();
    expect(callsOf(ipc, "stop_game")).toEqual([{ sessionId: survival.taskId }]);
    expect(phases()).toEqual([
      ["创造", "crashed"],
      ["生存", "running"],
    ]);
  });

  it("生存停在崩溃卡上、创造在跑：生存胶囊上点收起只拿掉生存那一条，创造照常运行", async () => {
    await crash(await runToRunning("生存"));
    await runToRunning("创造");
    const dismiss = document.querySelector<HTMLButtonElement>(`button[aria-label="${LAUNCH_COPY.dismiss}"]`);
    if (dismiss === null) throw new Error("崩溃面上没有收起按钮");
    act(() => dismiss.click());
    await flush();
    expect(phases()).toEqual([["创造", "running"]]);
    expect(buttonByText(LAUNCH_COPY.launch).isConnected).toBe(true);
  });
});

describe("别的局挡住启动时：入口带原因禁用，那一局的取消与结束照常", () => {
  const capsuleOf = (id: string) => {
    const el = document.querySelector<HTMLElement>(`[role="group"][aria-label="${LAUNCH_COPY.group(id)}"]`);
    if (el === null) throw new Error(`找不到「${id}」的启动胶囊`);
    return el;
  };
  const buttonIn = (root: HTMLElement, text: string) => {
    const el = [...root.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === text);
    if (el === undefined) throw new Error(`找不到按钮 ${text}`);
    return el;
  };
  /** 悬停后关联的提示气泡里的字。 */
  const tipOf = async (el: HTMLElement) => {
    act(() => {
      el.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tipId = el.getAttribute("aria-describedby");
    if (tipId === null) throw new Error("悬停后没有关联提示气泡");
    return document.getElementById(tipId)?.textContent;
  };
  const errorToasts = () => launcher.state.toasts.filter((t) => t.tone === "error");

  beforeEach(async () => {
    // 两个实例都不隔离，工作目录都是游戏目录
    ipc.overrides.set("list_instances", () => [instanceDto("生存"), instanceDto("创造")]);
    await act(async () => {
      await launcher.actions.refreshInstances();
      await settle();
    });
    act(() => showOther("创造"));
    await flush();
  });

  it("生存在加载：创造的「启动」保持可聚焦、读出不可用，提示写明生存正在启动，点了不启动；生存取消后放开且不换节点", async () => {
    const launched = deferred<{ pid: number }>();
    ipc.overrides.set("launch_game", () => launched.promise);
    ipc.overrides.set("cancel_task", () => {
      launched.reject(cancelledError());
      return null;
    });
    const go = buttonIn(capsuleOf("创造"), LAUNCH_COPY.launch);
    expect(go.getAttribute("aria-disabled")).toBeNull();
    act(() => {
      void launcher.actions.launch("生存");
    });
    await flush();

    expect(buttonIn(capsuleOf("创造"), LAUNCH_COPY.launch)).toBe(go);
    expect(go.getAttribute("aria-disabled")).toBe("true");
    expect(await tipOf(go)).toBe(LAUNCH_COPY.admission({ kind: "loading", by: "生存" }));
    const errorsBefore = errorToasts();
    pressEnter(go);
    await flush();
    expect(callsOf(ipc, "launch_game")).toEqual([expect.objectContaining({ versionId: "生存" })]);
    expect(launcher.state.launchPrompt).toBeNull();
    expect(errorToasts()).toEqual(errorsBefore);

    // 挡路的只是创造的启动：生存的取消照常可用，点了取消的是生存这一局
    const session = sessionOf(launcher.state, "生存");
    if (session === null) throw new Error("没有会话");
    const cancel = cancelButton();
    expect(cancel.getAttribute("aria-disabled")).toBeNull();
    act(() => cancel.click());
    await flush();
    expect(callsOf(ipc, "cancel_task")).toEqual([{ taskId: session.taskId }]);
    expect(sessionOf(launcher.state, "生存")?.phase).toBe("stopped");
    expect(buttonIn(capsuleOf("创造"), LAUNCH_COPY.launch)).toBe(go);
    expect(go.getAttribute("aria-disabled")).toBeNull();
  });

  it("生存在跑、与创造共用游戏目录：创造的「启动」写明共用工作目录与出路；生存的「结束游戏」照常", async () => {
    ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
    ipc.overrides.set("stop_game", () => new Promise(() => undefined));
    await act(async () => {
      await launcher.actions.launch("生存");
      await settle();
    });
    // 加载面坐定后才换成运行面
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2000);
    });
    const session = sessionOf(launcher.state, "生存");
    if (session === null || session.phase !== "running") throw new Error("生存没有进入运行");

    const go = buttonIn(capsuleOf("创造"), LAUNCH_COPY.launch);
    expect(go.getAttribute("aria-disabled")).toBe("true");
    expect(await tipOf(go)).toBe(LAUNCH_COPY.admission({ kind: "working_dir", by: "生存" }));

    const stop = buttonIn(capsuleOf("生存"), LAUNCH_COPY.stopGame);
    expect(stop.getAttribute("aria-disabled")).toBeNull();
    act(() => stop.click());
    await flush();
    act(() => dialogButton(CONFIRM_COPY.stopGame("生存").confirmLabel).click());
    await flush();
    expect(callsOf(ipc, "stop_game")).toEqual([{ sessionId: session.taskId }]);
  });

  it("创造停在失败卡上时生存开始加载：创造的「重新启动」同样带准入的原因，生存取消后放开", async () => {
    const survival = deferred<{ pid: number }>();
    ipc.overrides.set("launch_game", (args) => {
      if (args.versionId === "创造") throw new IpcError("disk_full", "磁盘空间不足", { drive: "C:", needed_bytes: 1_073_741_824 });
      return survival.promise;
    });
    await act(async () => {
      await launcher.actions.launch("创造");
      await settle();
    });
    expect(sessionOf(launcher.state, "创造")).toMatchObject({ phase: "failed", failure: { code: "disk_full" } });
    expect(otherBlocked).toBeNull();

    act(() => {
      void launcher.actions.launch("生存");
    });
    await flush();
    expect(sessionOf(launcher.state, "创造")?.phase).toBe("failed");
    expect(otherBlocked).toBe(LAUNCH_COPY.admission({ kind: "loading", by: "生存" }));

    await act(async () => {
      survival.reject(cancelledError());
      await settle();
    });
    expect(sessionOf(launcher.state, "生存")?.phase).toBe("stopped");
    expect(otherBlocked).toBeNull();
  });

  it("生存在加载、创造是修得好的损坏实例：创造的「修复并启动」带准入的原因禁用，点了不排补全也不报错；生存取消后放开，点了才排补全", async () => {
    ipc.overrides.set("list_instances", () => [instanceDto("生存"), instanceDto("创造", { status: "broken", broken_reason: { kind: "missing_json" } })]);
    await act(async () => {
      await launcher.actions.refreshInstances();
      await settle();
    });
    const launched = deferred<{ pid: number }>();
    ipc.overrides.set("launch_game", () => launched.promise);
    ipc.overrides.set("cancel_task", () => {
      launched.reject(cancelledError());
      return null;
    });
    const repair = buttonIn(capsuleOf("创造"), LAUNCH_COPY.repairAndLaunch);
    expect(repair.getAttribute("aria-disabled")).toBeNull();
    act(() => {
      void launcher.actions.launch("生存");
    });
    await flush();

    expect(buttonIn(capsuleOf("创造"), LAUNCH_COPY.repairAndLaunch)).toBe(repair);
    expect(repair.getAttribute("aria-disabled")).toBe("true");
    expect(await tipOf(repair)).toBe(LAUNCH_COPY.admission({ kind: "loading", by: "生存" }));
    const errorsBefore = errorToasts();
    pressEnter(repair);
    await flush();
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
    expect(launcher.state.tasks).toEqual([]);
    expect(errorToasts()).toEqual(errorsBefore);

    act(() => cancelButton().click());
    await flush();
    expect(sessionOf(launcher.state, "生存")?.phase).toBe("stopped");
    expect(buttonIn(capsuleOf("创造"), LAUNCH_COPY.repairAndLaunch)).toBe(repair);
    expect(repair.getAttribute("aria-disabled")).toBeNull();
    pressEnter(repair);
    await flush();
    expect(launcher.state.tasks.map((t) => t.spec.command)).toEqual(["repair_instance"]);
  });
});

describe("换面与文字", () => {
  const placedIn = (root: ParentNode) => {
    const block = root.querySelector<HTMLElement>('[data-face="loading"] [data-placed]');
    if (block === null) throw new Error("加载面上没有组装中的方块");
    return block.dataset.placed;
  };

  it("点「启动」换上加载面：方块从一面未落起，firstDropMs 后落下左面；之后才挂载的胶囊直接显示已落的面", async () => {
    act(() => buttonByText(LAUNCH_COPY.launch).click());
    await flush();
    expect(placedIn(document)).toBe("0");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(assembly.firstDropMs);
    });
    expect(placedIn(document)).toBe("1");

    act(() => showSecond(true));
    const second = document.querySelector('[data-testid="second"]');
    if (second === null) throw new Error("第二枚胶囊没有挂载");
    expect(placedIn(second)).toBe("1");
  });

  it("加载面刚换上就进入运行：等首落延迟与落位间隔把三面落齐、坐定之后，再停一拍才换到运行面", async () => {
    const started = deferred<{ pid: number }>();
    ipc.overrides.set("launch_game", () => started.promise);
    act(() => buttonByText(LAUNCH_COPY.launch).click());
    await flush();
    expect(placedIn(document)).toBe("0");
    await act(async () => {
      started.resolve({ pid: 4242 });
      await settle();
    });
    expect(sessionOf(launcher.state, "生存")?.phase).toBe("running");
    // 方块每落一面要提交一次才排下一面：按 10 ms 一步推进，每一步的重渲染都在 act 收尾时提交
    const advanceInSteps = async (ms: number) => {
      for (let passed = 0; passed < ms; passed += 10) {
        await act(async () => {
          await vi.advanceTimersByTimeAsync(Math.min(10, ms - passed));
        });
      }
    };
    // 首落之后三面隔着落位间隔落齐，最后一面落下后再过坐定延迟才坐定：这期间一直是加载面
    await advanceInSteps(assembly.firstDropMs + 2 * assembly.stepGapMs + assembly.seatDelayMs);
    expect(placedIn(document)).toBe("3");
    expect(document.querySelector('[data-face="running"]')).toBeNull();
    await advanceInSteps(capsuleSwap.holdMs.afterSeat);
    expect(document.querySelector('[data-face="running"]')).not.toBeNull();
  });

  /** 一行文字槽里看得见的那段与占宽的候选。 */
  const slotOf = (line: Element) => {
    const children = [...line.children];
    return {
      shown: children.filter((c) => c.getAttribute("aria-hidden") !== "true").map((c) => c.textContent),
      reserve: children.filter((c) => c.getAttribute("aria-hidden") === "true").map((c) => c.textContent),
    };
  };

  it("阶段播报区挂在胶囊里、用全局视觉隐藏类，写的是会话阶段", async () => {
    act(() => {
      void launcher.actions.launch("生存");
    });
    await flush();
    const session = sessionOf(launcher.state, "生存");
    if (session === null) throw new Error("没有会话");
    const live = [...document.querySelectorAll<HTMLElement>("[aria-live='polite']")].filter((el) => el.closest('[role="group"]') !== null);
    expect(live.map((el) => [el.className, el.textContent])).toEqual([["sk-sr-only", sessionPhaseLabel(session)]]);
  });

  it("加载面的标题、副行与百分比都按候选里最宽的一条占位，进度怎么走胶囊都不变宽", async () => {
    act(() => {
      void launcher.actions.launch("生存");
    });
    await flush();
    const lines = [...document.querySelectorAll('[data-face="loading"] [data-slot]')].map(slotOf);
    expect(lines).toEqual([
      { shown: ["验证账户"], reserve: [...TEXT_SLOTS.loadingTitle] },
      { shown: ["准备中"], reserve: [...TEXT_SLOTS.loadingSub] },
      { shown: [expect.stringMatching(/^\d+%$/)], reserve: ["99%"] },
    ]);
  });

  // 只断言交接的那一刻：同一文件里前面的用例换下假时钟时 framer-motion 的帧循环还排着帧，之后的动画在这里不再推进，
  // 退场演完被移除这一步在 LaunchCapsule.frames.test.tsx 里走真实时间断言
  it("阶段名换行：旧行不原地换字，与新行在同一格里交接", async () => {
    act(() => {
      void launcher.actions.launch("生存");
    });
    await flush();
    const session = sessionOf(launcher.state, "生存");
    if (session === null) throw new Error("没有会话");
    const titleLine = () => {
      const line = document.querySelector('[data-face="loading"] [data-slot]');
      if (line === null) throw new Error("加载面没有标题槽");
      return line;
    };
    act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "preparing", stage_index: 1 }));
    await flush();
    expect(slotOf(titleLine()).shown).toEqual(["验证账户", "检查 Java"]);
    // 新行从下方入场，起点是 lineSwap 的 enter
    const entering = [...titleLine().children].find((c) => c.textContent === "检查 Java") as HTMLElement;
    expect(entering.style.opacity).toBe("0");
    expect(entering.style.transform).toBe("translateY(4px)");
  });

  it("下载阶段的速度走显示节流：不随每次上报跳字，满一个刷新间隔才换成平均后的值；文件数照常跟随", async () => {
    act(() => {
      void launcher.actions.launch("生存");
    });
    await flush();
    const session = sessionOf(launcher.state, "生存");
    if (session === null) throw new Error("没有会话");
    const MB = 1024 * 1024;
    const report = (finished: number, speed: number) =>
      act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "downloading", stage_index: 4, download: { finished, total: 10, bytes: 0, total_bytes: null, speed } }));
    const sub = () => {
      const line = document.querySelectorAll('[data-face="loading"] [data-slot]')[1];
      if (line === undefined) throw new Error("加载面没有副行");
      return slotOf(line).shown;
    };
    const t0 = Date.now();
    // 第一次报上来的速度直接写，不从 0 爬上来
    report(1, MB);
    expect(sub()).toEqual([SESSION_COPY.downloadProgress(1, 10, MB)]);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(100);
    });
    report(2, 5 * MB);
    // 文件数跟着走，速度还是上一次换上的
    expect(sub()).toEqual([SESSION_COPY.downloadProgress(2, 10, MB)]);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(SPEED_REFRESH_MS - 100);
    });
    const averaged = publishSpeed(feedSpeed(startSpeed(MB, t0), 5 * MB, t0 + 100), t0 + SPEED_REFRESH_MS).shown;
    expect(sub()).toEqual([SESSION_COPY.downloadProgress(2, 10, averaged)]);
    // 平均后的值不是这一刻的瞬时速度
    expect(SESSION_COPY.downloadProgress(2, 10, averaged)).not.toBe(SESSION_COPY.downloadProgress(2, 10, 5 * MB));
  });

  it("下载阶段速度到点补字只重画副行那一段：胶囊与加载面（取消键等）不跟着重渲染", async () => {
    act(() => {
      void launcher.actions.launch("生存");
    });
    await flush();
    const session = sessionOf(launcher.state, "生存");
    if (session === null) throw new Error("没有会话");
    const MB = 1024 * 1024;
    const report = (finished: number, speed: number) =>
      act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "downloading", stage_index: 4, download: { finished, total: 10, bytes: 0, total_bytes: null, speed } }));
    const sub = () => {
      const line = document.querySelectorAll('[data-face="loading"] [data-slot]')[1];
      if (line === undefined) throw new Error("加载面没有副行");
      return slotOf(line).shown;
    };
    const t0 = Date.now();
    // 第一次报上来的速度直接写；同一刻再报一个快得多的，字先停在上一拍
    report(1, MB);
    report(2, 5 * MB);
    expect(sub()).toEqual([SESSION_COPY.downloadProgress(2, 10, MB)]);
    // 这一局的头一条阶段事件让状态容器在后台重扫实例列表，结果晚几个微任务才落地、胶囊跟着重渲染一次；等它落地再开始数，
    // 下面推进时钟时数到的才只是速度到点补字
    await flush();
    const before = iconRenders.get("x");
    if (before === undefined) throw new Error("加载面的取消键没有画过");

    await act(async () => {
      await vi.advanceTimersByTimeAsync(SPEED_REFRESH_MS);
    });
    const averaged = publishSpeed(feedSpeed(startSpeed(MB, t0), 5 * MB, t0), t0 + SPEED_REFRESH_MS).shown;
    expect(sub()).toEqual([SESSION_COPY.downloadProgress(2, 10, averaged)]);
    expect(iconRenders.get("x")).toBe(before);
    // 对照：进度上报让整枚胶囊重渲染，取消键的图标跟着画一次，计数确实看得见面的重渲染
    report(3, 5 * MB);
    expect(iconRenders.get("x")).toBeGreaterThan(before);
  });

  it("崩溃线索读出来之前副行就在（空着），读出来后只在这一行里换上字", async () => {
    ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
    const report = deferred<null>();
    ipc.overrides.set("last_crash", () => report.promise);
    await act(async () => {
      await launcher.actions.launch("生存");
      await settle();
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2000);
    });
    const session = sessionOf(launcher.state, "生存");
    if (session === null) throw new Error("没有会话");
    act(() => emit(GAME_EXIT_EVENT, { session_id: session.taskId, version_id: "生存", exit_code: 1, crashed: true, killed: false, duration_ms: 1000 }));
    await flush();
    expect(sessionOf(launcher.state, "生存")?.phase).toBe("crashed");
    const subLine = () => {
      const line = document.querySelector('[data-face="crashed"] [data-slot]');
      if (line === null) throw new Error("崩溃面没有常驻的副行");
      return line;
    };
    expect(slotOf(subLine())).toEqual({ shown: [], reserve: [...TEXT_SLOTS.crashSub] });

    await act(async () => {
      report.resolve(null);
      await settle();
    });
    expect(slotOf(subLine()).shown).toEqual([SESSION_COPY.noClue]);
  });

  it("坐定后换到运行面：进度填充留下来淡出，光晕从透明淡入，不在换面那一帧硬切", async () => {
    ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
    await act(async () => {
      await launcher.actions.launch("生存");
      await settle();
    });
    expect(document.querySelector("[data-fill]")).not.toBeNull();
    expect(document.querySelector("[data-glow]")).toBeNull();
    for (let i = 0; i < 200 && document.querySelector('[data-face="running"]') === null; i++) {
      await act(async () => {
        await vi.advanceTimersByTimeAsync(10);
      });
    }
    expect(document.querySelector('[data-face="running"]')).not.toBeNull();
    expect(document.querySelector("[data-fill]")).not.toBeNull();
    expect(document.querySelector<HTMLElement>("[data-glow]")?.style.opacity).toBe("0");
  });

  it("新面晚一拍入场让旧面先走；减少动画时这一拍归零", () => {
    const show = faceSwap.show;
    if (typeof show !== "function") throw new Error("show 应按减少动画生效值取过渡");
    const delayOf = (reduced: boolean) => {
      const target = show(reduced, {}, {});
      if (typeof target === "string" || target.transition === undefined) throw new Error("show 缺少过渡");
      const transition = target.transition as { delay?: number; opacity: { delay?: number } };
      return { all: transition.delay, opacity: transition.opacity.delay };
    };
    expect(delayOf(false)).toEqual({ all: capsuleSwap.faceEnterDelay, opacity: capsuleSwap.faceEnterDelay });
    expect(delayOf(true)).toEqual({ all: 0, opacity: 0 });
  });

  it("减少动画时换面只交叉淡化：新面不从下方来，旧面不先跳 6px 再淡出", () => {
    const { enter, leave } = faceSwap;
    if (typeof enter !== "function" || typeof leave !== "function") throw new Error("enter 与 leave 应按减少动画生效值取");
    expect(enter(true, {}, {})).toEqual({ opacity: 0 });
    expect(leave(true, {}, {})).toEqual({ opacity: 0, transition: fade.out });
    expect(enter(false, {}, {})).toEqual({ opacity: 0, y: 6 });
    expect(leave(false, {}, {})).toEqual({ opacity: 0, y: -6, transition: fade.out });
  });
});

describe("安装中面：整合包的更新与回滚换说法", () => {
  const PACK = { instanceId: "生存", packName: "Fabulously Optimized" };
  const starts: [string, string, () => Promise<void>, (pct: string) => string][] = [
    [
      "更新",
      "update_modpack",
      () =>
        launcher.actions.updateModpack({
          ...PACK,
          fromVersion: "6.4.1",
          target: { versionId: "fo-650", versionNumber: "6.5.0" },
          planDigest: "digest-1",
          confirmed: [],
          choices: { restore_missing: [], keep_missing: [], adopt_pack: [] },
        }),
      LAUNCH_COPY.updatingTitle,
    ],
    ["回滚", "rollback_modpack", () => launcher.actions.rollbackModpack({ ...PACK, fromVersion: "6.5.0", toVersion: "6.4.1", backupId: "bk-641", allowUnlisted: false }), LAUNCH_COPY.rollingBackTitle],
    ["继续完成中断的更新", "finish_modpack_update", () => launcher.actions.finishModpackUpdate({ ...PACK, mode: "complete", pendingKind: "update", pendingFrom: "6.4.1", pendingTo: "6.5.0" }), LAUNCH_COPY.updatingTitle],
    ["回到中断前的版本", "finish_modpack_update", () => launcher.actions.finishModpackUpdate({ ...PACK, mode: "revert", pendingKind: "update", pendingFrom: "6.4.1", pendingTo: "6.5.0" }), LAUNCH_COPY.rollingBackTitle],
    [
      "中断的改用配置回到中断前",
      "finish_modpack_update",
      () => launcher.actions.finishModpackUpdate({ ...PACK, mode: "revert", pendingKind: "adopt", pendingFrom: "6.4.1", pendingTo: "6.4.1" }),
      LAUNCH_COPY.restoringConfigTitle,
    ],
    ["继续完成中断的回滚", "finish_modpack_update", () => launcher.actions.finishModpackUpdate({ ...PACK, mode: "complete", pendingKind: "rollback", pendingFrom: "6.5.0", pendingTo: "6.4.1" }), LAUNCH_COPY.rollingBackTitle],
    ["中断的回滚回到中断前", "finish_modpack_update", () => launcher.actions.finishModpackUpdate({ ...PACK, mode: "revert", pendingKind: "rollback", pendingFrom: "6.5.0", pendingTo: "6.4.1" }), LAUNCH_COPY.updatingTitle],
    ["不知道中断的是哪种操作", "finish_modpack_update", () => launcher.actions.finishModpackUpdate({ ...PACK, mode: "complete", pendingKind: "unknown", pendingFrom: null, pendingTo: "6.5.0" }), LAUNCH_COPY.processingTitle],
    ["补全（照旧）", "repair_instance", () => launcher.actions.repairInstance("生存"), LAUNCH_COPY.installingTitle],
  ];

  it.each(starts)("%s在跑：标题按任务写，标题槽按各种说法与已暂停的满格、等待安装占宽", async (_name, command, start, title) => {
    ipc.overrides.set(command, () => new Promise(() => undefined));
    await act(async () => {
      await start();
      await settle();
    });
    expect(launcher.state.tasks.map((t) => [t.spec.command, t.status])).toEqual([[command, "running"]]);
    const line = document.querySelector('[data-face="installing"] [data-slot]');
    if (line === null) throw new Error("安装中面没有标题槽");
    const children = [...line.children];
    expect(children.filter((c) => c.getAttribute("aria-hidden") !== "true").map((c) => c.textContent)).toEqual([title("0%")]);
    expect(children.filter((c) => c.getAttribute("aria-hidden") === "true").map((c) => c.textContent)).toEqual([
      LAUNCH_COPY.installingTitle("100%"),
      LAUNCH_COPY.updatingTitle("100%"),
      LAUNCH_COPY.rollingBackTitle("100%"),
      LAUNCH_COPY.restoringConfigTitle("100%"),
      LAUNCH_COPY.processingTitle("100%"),
      LAUNCH_COPY.pausedTitle("100%"),
      LAUNCH_COPY.queuedTitle,
    ]);
  });

  it("下载暂停着：标题写已暂停、进度填充换成 warn 色调，继续后换回原来的说法与 info 色调", async () => {
    ipc.overrides.set("update_modpack", () => new Promise(() => undefined));
    await act(async () => {
      await launcher.actions.updateModpack({
        ...PACK,
        fromVersion: "6.4.1",
        target: { versionId: "fo-650", versionNumber: "6.5.0" },
        planDigest: "digest-1",
        confirmed: [],
        choices: { restore_missing: [], keep_missing: [], adopt_pack: [] },
      });
      await settle();
    });
    const title = () => {
      const line = document.querySelector('[data-face="installing"] [data-slot]');
      if (line === null) throw new Error("安装中面没有标题槽");
      return [...line.children].filter((c) => c.getAttribute("aria-hidden") !== "true").map((c) => c.textContent);
    };
    const fillTones = () => [...document.querySelectorAll("[data-fill]")].filter((el) => el.closest("[inert]") === null).map((el) => el.getAttribute("data-fill"));
    const [task] = launcher.state.tasks;
    expect(fillTones()).toEqual(["info"]);
    await act(async () => {
      await launcher.actions.pauseTask(task.id);
      await settle();
    });
    expect(title()).toEqual(["已暂停 0%"]);
    expect(fillTones()).toEqual(["warn"]);
    await act(async () => {
      await launcher.actions.resumeTask(task.id);
      await settle();
    });
    expect(title()).toEqual([LAUNCH_COPY.updatingTitle("0%")]);
    expect(fillTones()).toEqual(["info"]);
  });
});

describe("形变起步的回调", () => {
  /**
   * jsdom 不做布局：胶囊的外框按展开与否给两种宽度（就绪 148、展开 312，同高 56）。
   * 布局动画在提交前后各量一次外框，据此认出它变宽了、起一段形变。
   */
  function sizedCapsule(): HTMLElement {
    const capsule = document.querySelector<HTMLElement>(`[role="group"][aria-label="${LAUNCH_COPY.group("生存")}"]`);
    if (capsule === null) throw new Error("找不到启动胶囊");
    capsule.getBoundingClientRect = () => {
      const width = capsule.hasAttribute("data-expanded") ? 312 : 148;
      return { left: 0, top: 0, right: width, bottom: 56, width, height: 56, x: 0, y: 0, toJSON: () => ({}) } as DOMRect;
    };
    return capsule;
  }

  it("换面变宽：形变在提交后的微任务里起步，onMorphStart 就在这时调用、只调一次，不等下一帧；只改数字与阶段名的重渲染不调", async () => {
    let calls = 0;
    morphStart = () => {
      calls += 1;
    };
    sizedCapsule();
    act(() => buttonByText(LAUNCH_COPY.launch).click());
    expect(document.querySelector('[data-face="loading"]')).not.toBeNull();
    // 提交后的微任务里冲刷布局：一帧都没走
    await act(async () => {
      await Promise.resolve();
    });
    expect(calls).toBe(1);

    const session = sessionOf(launcher.state, "生存");
    if (session === null) throw new Error("没有会话");
    act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "preparing", stage_index: 1 }));
    act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "downloading", stage_index: 4, download: { finished: 3, total: 100, bytes: 0, total_bytes: null, speed: 1024 } }));
    await flush();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(200);
    });
    expect(calls).toBe(1);
  });

  it("onMorphStart 收到形变的起步时刻：framer-motion 冲刷布局时写下的帧时间，不是回调这一刻另读的 performance.now()", async () => {
    // 每读一次时钟往前走一点：回调里另读的时刻必定晚于冲刷时写下的帧时间，两者分得开
    let clock = 5000 + Math.random() * 1000;
    const now = vi.spyOn(performance, "now").mockImplementation(() => (clock += 0.3 + Math.random()));
    const seen: { startedAt: number; timestamp: number; processing: boolean; readAfter: number }[] = [];
    morphStart = (startedAt) => {
      seen.push({ startedAt, timestamp: frameData.timestamp, processing: frameData.isProcessing, readAfter: performance.now() });
    };
    // 形变起步、回调记下两个时刻就换回假时钟上的 performance.now：卸载后形变仍按自己的时长放完，用例收尾排空帧循环时
    // 还按这个读一次只走一点的时钟算，几百帧也放不完
    try {
      sizedCapsule();
      act(() => buttonByText(LAUNCH_COPY.launch).click());
      await act(async () => {
        await Promise.resolve();
      });
    } finally {
      now.mockRestore();
    }
    expect(seen).toHaveLength(1);
    const [call] = seen;
    // 回调在 framer 处理这一帧的途中：形变的 startTime 取的就是这时的帧时间
    expect(call.processing).toBe(true);
    expect(call.startedAt).toBe(call.timestamp);
    expect(call.startedAt).toBeLessThan(call.readAfter);
  });
});

describe("启动前整合包检查面与入口提示", () => {
  const rerenderHost = () => {
    if (view === undefined) throw new Error("Host 还没挂载");
    view.rerender(
      <LauncherProvider>
        <ShellProvider>
          <Host />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>,
    );
  };

  it("checking 面画成「检查整合包更新」，带跳过检查与取消，播报检查状态，且不画进度填充", async () => {
    const skipCheck = vi.fn();
    const cancelCheck = vi.fn();
    launchOverride.current = (entry) =>
      entry.instance.id === "生存" ? { ...entry, view: { kind: "checking", since: 1_720_000_000_000 }, skipCheck, cancelCheck } : entry;
    rerenderHost();
    await flush();

    const capsule = document.querySelector<HTMLElement>(`[role="group"][aria-label="${LAUNCH_COPY.group("生存")}"]`);
    if (capsule === null) throw new Error("找不到启动胶囊");
    expect(capsule.hasAttribute("data-expanded")).toBe(true);
    expect(capsule.querySelector('[data-layer="loading"]')?.hasAttribute("data-active")).toBe(true);
    expect(capsule.querySelector("[data-fill]")).toBeNull();

    const face = capsule.querySelector<HTMLElement>('[data-face="checking"]');
    if (face === null) throw new Error("找不到检查中面");
    expect(face.textContent).toContain(PACK_CHECK_COPY.title);
    expect(capsule.querySelector('[aria-live="polite"]')?.textContent).toBe(PACK_CHECK_COPY.checking);

    const skip = buttonByText(PACK_CHECK_COPY.skip);
    const cancel = face.querySelector<HTMLButtonElement>(`button[aria-label="${PACK_CHECK_COPY.cancel}"]`);
    if (cancel === null) throw new Error("检查中面缺少取消按钮");
    act(() => skip.click());
    act(() => cancel.click());
    expect(skipCheck).toHaveBeenCalledTimes(1);
    expect(cancelCheck).toHaveBeenCalledTimes(1);
  });

  it("焦点在「启动」上切到 checking 后落到「跳过检查」，取消回到就绪后再交回「启动」", async () => {
    const go = buttonByText(LAUNCH_COPY.launch);
    act(() => go.focus());
    expect(document.activeElement).toBe(go);

    launchOverride.current = (entry) => (entry.instance.id === "生存" ? { ...entry, view: { kind: "checking", since: 1000 } } : entry);
    rerenderHost();
    expect(document.activeElement).toBe(buttonByText(PACK_CHECK_COPY.skip));

    launchOverride.current = null;
    rerenderHost();
    expect(document.activeElement).toBe(buttonByText(LAUNCH_COPY.launch));
  });

  it("checking 的面身份、布局依据与留面判定稳定", () => {
    const inst = launcher.state.instances.find((i) => i.id === "生存");
    if (inst === undefined) throw new Error("缺少生存实例");
    const early = { kind: "checking" as const, since: 1000 };
    const late = { kind: "checking" as const, since: 5000 };
    expect(faceKey(early)).toBe("checking");
    expect(capsuleLayoutKey(early, { instance: inst, failure: null }, "lg", false, false)).toBe(capsuleLayoutKey(late, { instance: inst, failure: null }, "lg", false, false));
    expect(capsuleLayoutKey(early, { instance: inst, failure: null }, "lg", false, false)).not.toBe(
      capsuleLayoutKey({ kind: "ready", admission: null }, { instance: inst, failure: null }, "lg", false, false),
    );
    expect(fillOf(early, false)).toBeNull();
    expect(holdFor(early, { kind: "ready", admission: null }, null, 0)).toBeNull();
  });

  it("hint 非空时在入口下方留出一行提示，清空后收起", () => {
    expect(document.querySelector(`[role="note"][aria-label="${PACK_CHECK_COPY.hintLabel}"]`)).toBeNull();

    const text = "当前版本已从平台撤下，2026-12-09 前不再提示";
    launchOverride.current = (entry) => (entry.instance.id === "生存" ? { ...entry, hint: text } : entry);
    rerenderHost();
    const note = document.querySelector<HTMLElement>(`[role="note"][aria-label="${PACK_CHECK_COPY.hintLabel}"]`);
    if (note === null) throw new Error("未在入口下方画出提示行");
    expect(note.textContent).toBe(text);

    launchOverride.current = null;
    rerenderHost();
    expect(document.querySelector(`[role="note"][aria-label="${PACK_CHECK_COPY.hintLabel}"]`)).toBeNull();
  });
});
