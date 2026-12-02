// @vitest-environment jsdom
// 依赖状态容器派生结果的选择器：用真实的状态容器走一遍任务结束与落地重扫，核对选择器与「清除已结束」实际清掉的对得上。
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Task } from "../domain/types";
import { CANCELLED_ERROR_CODE, IpcError } from "../ipc/errors";
import type { InstanceDto } from "../ipc/instances";
import type { IpcRecorder } from "../test/fake-bridge";
import { bootOverrides, deferred, instanceDto, resetRecorder, settle, startedStore, type Deferred } from "../test/launcher";
import { activeInstallTask, activeSession, activeSessions, anyGameActive, clearableFinishedCount, focusSession, installTask, loadingSession, sessionById, sessionOf } from "./selectors";
import { applyPhase, sessionExited, sessionFailed, sessionLaunched, startSession, type SessionState } from "./session";
import type { LauncherStore } from "./store";
import { isFinishedTask, newTask } from "./tasks";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

let instances: InstanceDto[];
let store: LauncherStore;
/** 非 null 时实例列表的下一次请求挂在它上面：落地重扫停在半路。 */
let scan: Deferred<InstanceDto[]> | null;

beforeEach(async () => {
  vi.useFakeTimers();
  vi.setSystemTime(1_720_000_000_000);
  resetRecorder(ipc);
  instances = [instanceDto("生存"), instanceDto("创造")];
  scan = null;
  bootOverrides(ipc);
  ipc.overrides.set("list_instances", () => (scan === null ? instances : scan.promise));
  ipc.overrides.set("set_sidebar_pins", (args) => args.pins);
  // 新建实例装好时要写封面：实例设置按传入的原样存下
  const settings = { description: null, cover: null, cover_image: null, background: "follow", background_image: null, isolation: "follow_global", memory_mb: null, java: "auto", jvm_args: "", resolution: { width: 854, height: 480 }, fullscreen: false };
  ipc.overrides.set("get_instance_settings", () => settings);
  ipc.overrides.set("set_instance_settings", (args) => args.settings);
  store = await startedStore();
});
afterEach(() => {
  store.stop();
  vi.useRealTimers();
});

const finished = () => store.getState().tasks.filter(isFinishedTask).length;
const clearable = () => clearableFinishedCount(store.getState());

/** 清掉已结束的之后，任务表里还剩几条已结束的。 */
function leftAfterClear(): number {
  store.actions.clearFinishedTasks();
  return finished();
}

describe("「清除已结束」能清掉的个数", () => {
  it("新建装好、落地重扫还没回来：这条已完成的不计（清除留着它）；重扫回来后计上，清除也清得掉", async () => {
    const install = deferred<{ id: string }>();
    ipc.overrides.set("install_version", () => install.promise);
    await store.actions.createInstance({ name: "新世界", mcVersion: "1.21.1", loader: "fabric", loaderVersion: "0.16.10", cover: "grass" });
    await settle();
    scan = deferred<InstanceDto[]>();
    install.resolve({ id: "新世界" });
    await settle();
    expect(store.getState().tasks.map((t) => t.status)).toEqual(["done"]);
    expect(finished()).toBe(1);
    expect(clearable()).toBe(0);
    expect(leftAfterClear()).toBe(1);
    expect(clearable()).toBe(0);

    instances = [...instances, instanceDto("新世界")];
    scan.resolve(instances);
    scan = null;
    await settle();
    expect(store.getState().instances.find((i) => i.id === "新世界")).toMatchObject({ status: "ready" });
    expect(clearable()).toBe(1);
    expect(leftAfterClear()).toBe(0);
    expect(clearable()).toBe(0);
  });

  it("补全成功、落地重扫还没回来：不计；重扫回来后计上", async () => {
    const repair = deferred<unknown>();
    ipc.overrides.set("repair_instance", () => repair.promise);
    await store.actions.repairInstance("生存");
    await settle();
    scan = deferred<InstanceDto[]>();
    repair.resolve({ reinstalled: false, libraries: 3, assets: 0, natives: 0 });
    await settle();
    expect(store.getState().tasks.map((t) => [t.status, t.spec.command])).toEqual([["done", "repair_instance"]]);
    expect(clearable()).toBe(0);
    expect(leftAfterClear()).toBe(1);

    scan.resolve(instances);
    scan = null;
    await settle();
    expect(clearable()).toBe(1);
    expect(leftAfterClear()).toBe(0);
  });

  it("新建失败、落地重扫还没回来：清除留着它，也就不计；重扫回来后计上，清除也清得掉", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    const install = deferred<{ id: string }>();
    ipc.overrides.set("install_version", () => install.promise);
    await store.actions.createInstance({ name: "新世界", mcVersion: "1.21.1", loader: "fabric", loaderVersion: "0.16.10", cover: "grass" });
    await settle();
    scan = deferred<InstanceDto[]>();
    install.reject(new IpcError("network_failed", "连接超时"));
    await settle();
    expect(store.getState().tasks.map((t) => t.status)).toEqual(["failed"]);
    expect(clearable()).toBe(0);
    expect(leftAfterClear()).toBe(1);
    expect(clearable()).toBe(0);

    scan.resolve(instances);
    scan = null;
    await settle();
    expect(clearable()).toBe(1);
    expect(leftAfterClear()).toBe(0);
  });

  it("导入被取消、落地重扫还没回来：同样不计；重扫回来后计上", async () => {
    const run = deferred<unknown>();
    ipc.overrides.set("install_modpack", () => run.promise);
    await store.actions.installModpack({
      source: { kind: "local", path: "D:/包.mrpack" },
      name: "整合包",
      packName: "樱落",
      packVersion: "1.0.0",
      modCount: 3,
      cover: null,
      excludedOptional: [],
      mcVersion: "1.21.1",
      loader: "fabric",
      loaderVersion: "0.16.5",
    } as never);
    await settle();
    scan = deferred<InstanceDto[]>();
    run.reject(new IpcError(CANCELLED_ERROR_CODE, "已取消"));
    await settle();
    expect(store.getState().tasks.map((t) => t.status)).toEqual(["cancelled"]);
    expect(clearable()).toBe(0);
    expect(leftAfterClear()).toBe(1);

    scan.resolve(instances);
    scan = null;
    await settle();
    expect(clearable()).toBe(1);
    expect(leftAfterClear()).toBe(0);
  });

  it("补全失败不落地：结束那一刻就计上，清除清得掉", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    const repair = deferred<unknown>();
    ipc.overrides.set("repair_instance", () => repair.promise);
    await store.actions.repairInstance("生存");
    await settle();
    scan = deferred<InstanceDto[]>();
    repair.reject(new IpcError("network_failed", "连接超时"));
    await settle();
    expect(store.getState().tasks.map((t) => t.status)).toEqual(["failed"]);
    expect(clearable()).toBe(1);
    expect(leftAfterClear()).toBe(0);
  });

  it("落地中的那条与别的已结束任务并存：只扣掉落地中的那一条，排队与进行中的不计", async () => {
    const java = deferred<unknown>();
    ipc.overrides.set("install_java", () => java.promise);
    await store.actions.installJava(21);
    await settle();
    java.resolve({ component: "java-runtime-delta", version: { major: 21, minor: 0, security: 1, build: 1, raw: "21.0.1" }, java_executable: "C:/java21.exe" });
    await settle();
    const repair = deferred<unknown>();
    ipc.overrides.set("repair_instance", () => repair.promise);
    await store.actions.repairInstance("生存");
    await settle();
    // 进行中的补全不算已结束
    expect(clearable()).toBe(1);

    scan = deferred<InstanceDto[]>();
    repair.resolve({ reinstalled: false, libraries: 3, assets: 0, natives: 0 });
    await settle();
    expect(finished()).toBe(2);
    expect(clearable()).toBe(1);
    expect(leftAfterClear()).toBe(1);
    expect(clearable()).toBe(0);
  });
});

describe("会话选择器", () => {
  const T0 = 1_720_000_000_000;
  const ACCOUNT = { uuid: "u-1", name: "Steve", kind: "microsoft" as const };
  const loading = (instanceId: string, taskId: string, at = T0): SessionState =>
    applyPhase(startSession(instanceId, taskId, ACCOUNT, at, null), { taskId, phase: "downloading", stageIndex: 4, download: null }, at);
  const running = (instanceId: string, taskId: string, at = T0): SessionState => sessionLaunched(startSession(instanceId, taskId, ACCOUNT, at, null), taskId, at + 1000);
  const crashedAt = (s: SessionState, at: number): SessionState => sessionExited(s, { versionId: s.instanceId, crashed: true, killed: false }, at);
  const all = (sessions: SessionState[]) => {
    const state = { sessions };
    return {
      sessionOf: ["A", "B"].map((id) => sessionOf(state, id)),
      activeSession: ["A", "B"].map((id) => activeSession(state, id)),
      activeSessions: activeSessions(state),
      anyGameActive: anyGameActive(state),
      loadingSession: loadingSession(state),
      focusSession: focusSession(state),
    };
  };

  it("零局：查哪个实例都没有会话，没有活动的局，收起时什么都不显示", () => {
    expect(all([])).toEqual({ sessionOf: [null, null], activeSession: [null, null], activeSessions: [], anyGameActive: false, loadingSession: null, focusSession: null });
    expect(sessionById({ sessions: [] }, "launch-1")).toBeNull();
  });

  it("一局在加载：它是这个实例的会话、活动的局、加载中的局与收起时显示的局，交回的是表里的原对象", () => {
    const a = loading("A", "launch-a");
    const got = all([a]);
    expect(got).toEqual({ sessionOf: [a, null], activeSession: [a, null], activeSessions: [a], anyGameActive: true, loadingSession: a, focusSession: a });
    expect(got.sessionOf[0]).toBe(a);
    expect(got.focusSession).toBe(a);
    expect(sessionById({ sessions: [a] }, "launch-a")).toBe(a);
    expect(sessionById({ sessions: [a] }, "launch-b")).toBeNull();
  });

  it("一局已崩溃：仍是这个实例的会话，但不算活动的局，收起时照样显示它", () => {
    const a = crashedAt(running("A", "launch-a"), T0 + 5000);
    expect(all([a])).toEqual({ sessionOf: [a, null], activeSession: [null, null], activeSessions: [], anyGameActive: false, loadingSession: null, focusSession: a });
  });

  it("A 崩溃后才启动 B：B 加载中与进入运行后，收起时都显示 B，A 的崩溃卡不抢回来", () => {
    const a = crashedAt(running("A", "launch-a"), T0 + 5000);
    const b = loading("B", "launch-b", T0 + 6000);
    expect(all([a, b])).toEqual({ sessionOf: [a, b], activeSession: [null, b], activeSessions: [b], anyGameActive: true, loadingSession: b, focusSession: b });
    const bRunning = sessionLaunched(b, "launch-b", T0 + 8000);
    expect(all([a, bRunning])).toMatchObject({ activeSessions: [bRunning], loadingSession: null, focusSession: bRunning });
  });

  it("B 开局之后 A 才崩溃：收起时显示 A 的崩溃卡，排在运行中的 B 前面", () => {
    const a = crashedAt(running("A", "reattach-1-1"), T0 + 5000);
    const b = running("B", "launch-b", T0 + 2000);
    expect(all([a, b])).toMatchObject({ activeSessions: [b], loadingSession: null, focusSession: a });
  });

  it("两局都崩溃：显示崩溃得晚的那一局，与列表先后无关", () => {
    const a = crashedAt(running("A", "launch-a"), T0 + 9000);
    const b = crashedAt(running("B", "launch-b"), T0 + 5000);
    expect(focusSession({ sessions: [a, b] })).toBe(a);
    expect(focusSession({ sessions: [b, a] })).toBe(a);
  });

  it("两局都在运行（接回的）：都是活动的局、按先后排；没有加载与崩溃时显示最后一条", () => {
    const a = running("A", "reattach-1-1");
    const b = running("B", "reattach-2-2");
    expect(all([a, b])).toEqual({ sessionOf: [a, b], activeSession: [a, b], activeSessions: [a, b], anyGameActive: true, loadingSession: null, focusSession: b });
  });

  it("A 启动失败、B 在运行：失败卡不算活动，也不抢在运行中的局前面", () => {
    const a = sessionFailed(loading("A", "launch-a"), "launch-a", { code: "java_missing", params: { major: 21 } }, T0 + 2000);
    const b = running("B", "launch-b");
    expect(all([a, b])).toEqual({ sessionOf: [a, b], activeSession: [null, b], activeSessions: [b], anyGameActive: true, loadingSession: null, focusSession: b });
  });
});

describe("实例上写整个目录的任务", () => {
  const task = (id: string, command: string, kind: Task["kind"], status: Task["status"]): Task => ({
    ...newTask({ gameDir: "D:/Games/.minecraft", id, kind, title: `${command} 生存`, detail: "", instanceId: "生存", spec: { command, args: { id: "生存" } } }, 1_720_000_000_000),
    status,
  });
  const withTasks = (tasks: Task[]) => ({ ...store.getState(), tasks });

  it("装 Mod 在跑、导出排在补全前面：取到补全，不取排在前面的装 Mod 与导出", () => {
    const mods = task("t1", "install_mods", "mod", "running");
    const exporting = task("t2", "export_modpack", "modpack_export", "queued");
    const repair = task("t3", "repair_instance", "repair", "queued");
    expect(activeInstallTask(withTasks([mods, exporting, repair]), "生存")).toBe(repair);
    expect(installTask(withTasks([mods, exporting, repair]), "生存")).toBe(repair);
    // 别的实例上的同名任务不算
    expect(activeInstallTask(withTasks([mods, exporting, repair]), "创造")).toBeNull();
  });

  it("只有装 Mod 与导出时为 null", () => {
    const mods = task("t1", "install_mods", "mod", "running");
    const exporting = task("t2", "export_modpack", "modpack_export", "queued");
    expect(activeInstallTask(withTasks([mods, exporting]), "生存")).toBeNull();
    expect(installTask(withTasks([mods, exporting]), "生存")).toBeNull();
  });

  it("只有已完成的补全：未完成的为 null，安装中对应的任务给出这个已完成的", () => {
    const repaired = task("t1", "repair_instance", "repair", "done");
    expect(activeInstallTask(withTasks([repaired]), "生存")).toBeNull();
    expect(installTask(withTasks([repaired]), "生存")).toBe(repaired);
  });
});
