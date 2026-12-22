// @vitest-environment jsdom
// 依赖状态容器派生结果的选择器：用真实的状态容器走一遍任务结束与落地重扫，核对选择器与「清除已结束」实际清掉的对得上。
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { InstanceSummary } from "../domain/adapt";
import type { Task } from "../domain/types";
import { CANCELLED_ERROR_CODE, IpcError } from "../ipc/errors";
import type { InstanceDto } from "../ipc/instances";
import type { IpcRecorder } from "../test/fake-bridge";
import { bootOverrides, deferred, instanceDto, resetRecorder, settle, startedStore, type Deferred } from "../test/launcher";
import { activeInstallTask, activeSession, activeSessions, anyGameActive, clearableFinishedCount, focusSession, gameDirInUse, installTask, launchAdmission, loadingSession, sameAdmission, sessionById, sessionOf, unusedCleanupBusy } from "./selectors";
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
  const settings = { description: null, cover: null, cover_image: null, background: "follow", background_image: null, isolation: "follow_global", memory_mb: null, java: "auto", jvm_args: "", resolution: { width: 854, height: 480 }, fullscreen: false, window_follows_global: null };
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
    java.resolve({ component: "java-runtime-delta", version: { major: 21, minor: 0, security: 1, patch: 0, build: 1, raw: "21.0.1" }, java_executable: "C:/java21.exe" });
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

  it("零局：查哪个实例都没有会话，没有活动的局，也没有当前那一局", () => {
    expect(all([])).toEqual({ sessionOf: [null, null], activeSession: [null, null], activeSessions: [], anyGameActive: false, loadingSession: null, focusSession: null });
    expect(sessionById({ sessions: [] }, "launch-1")).toBeNull();
  });

  it("一局在加载：它是这个实例的会话、活动的局、加载中的局与当前那一局，交回的是表里的原对象", () => {
    const a = loading("A", "launch-a");
    const got = all([a]);
    expect(got).toEqual({ sessionOf: [a, null], activeSession: [a, null], activeSessions: [a], anyGameActive: true, loadingSession: a, focusSession: a });
    expect(got.sessionOf[0]).toBe(a);
    expect(got.focusSession).toBe(a);
    expect(sessionById({ sessions: [a] }, "launch-a")).toBe(a);
    expect(sessionById({ sessions: [a] }, "launch-b")).toBeNull();
  });

  it("一局已崩溃：仍是这个实例的会话，但不算活动的局，当前那一局照样是它", () => {
    const a = crashedAt(running("A", "launch-a"), T0 + 5000);
    expect(all([a])).toEqual({ sessionOf: [a, null], activeSession: [null, null], activeSessions: [], anyGameActive: false, loadingSession: null, focusSession: a });
  });

  it("A 崩溃后才启动 B：B 加载中与进入运行后，当前那一局都是 B，A 的崩溃卡不抢回来", () => {
    const a = crashedAt(running("A", "launch-a"), T0 + 5000);
    const b = loading("B", "launch-b", T0 + 6000);
    expect(all([a, b])).toEqual({ sessionOf: [a, b], activeSession: [null, b], activeSessions: [b], anyGameActive: true, loadingSession: b, focusSession: b });
    const bRunning = sessionLaunched(b, "launch-b", T0 + 8000);
    expect(all([a, bRunning])).toMatchObject({ activeSessions: [bRunning], loadingSession: null, focusSession: bRunning });
  });

  it("B 开局之后 A 才崩溃：当前那一局是 A 的崩溃卡，排在运行中的 B 前面", () => {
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

  describe("启动准入", () => {
    /** 实例列表里的一项，只换 id 与隔离生效值。 */
    const inst = (id: string, isolated: boolean | null): InstanceSummary => ({ ...store.getState().instances[0], id, name: id, isolated });
    /** 各实例的隔离生效值，按给出的先后排成实例列表。 */
    const admissionOf = (sessions: SessionState[], isolation: Record<string, boolean | null>, target: string) => {
      const instances = Object.entries(isolation).map(([id, isolated]) => inst(id, isolated));
      const self = instances.find((i) => i.id === target);
      if (self === undefined) throw new Error(`实例列表里没有 ${target}`);
      return launchAdmission({ sessions, instances }, self);
    };

    it("零局：谁都能启动", () => {
      expect(admissionOf([], { A: false, B: true }, "A")).toBeNull();
      expect(admissionOf([], { A: false, B: true }, "B")).toBeNull();
    });

    it("一局在加载：别的实例不论隔离与否都被它挡住，加载优先于工作目录；它自己有活动会话为 null", () => {
      const a = loading("A", "launch-a");
      const isolation = { A: false, B: false, C: true, D: null };
      expect(admissionOf([a], isolation, "B")).toEqual({ kind: "loading", by: "A" });
      expect(admissionOf([a], isolation, "C")).toEqual({ kind: "loading", by: "A" });
      expect(admissionOf([a], isolation, "D")).toEqual({ kind: "loading", by: "A" });
      expect(admissionOf([a], isolation, "A")).toBeNull();
    });

    it("一局在运行：两个都不隔离才挡，挡的是工作目录；任一方隔离或隔离读不出都放行", () => {
      const a = running("A", "launch-a");
      expect(admissionOf([a], { A: false, B: false }, "B")).toEqual({ kind: "working_dir", by: "A" });
      expect(admissionOf([a], { A: false, B: true }, "B")).toBeNull();
      expect(admissionOf([a], { A: true, B: false }, "B")).toBeNull();
      expect(admissionOf([a], { A: false, B: null }, "B")).toBeNull();
      expect(admissionOf([a], { A: null, B: false }, "B")).toBeNull();
      expect(admissionOf([a], { A: false, B: false }, "A")).toBeNull();
    });

    it("两局在运行：挡路的是与它共用工作目录的那一局；都不隔离时取先开的", () => {
      const a = running("A", "launch-a");
      const b = running("B", "launch-b", T0 + 2000);
      expect(admissionOf([a, b], { A: true, B: false, C: false }, "C")).toEqual({ kind: "working_dir", by: "B" });
      expect(admissionOf([a, b], { A: true, B: false, C: true }, "C")).toBeNull();
      expect(admissionOf([a, b], { A: false, B: false, C: false }, "C")).toEqual({ kind: "working_dir", by: "A" });
    });

    it("一局在运行、另一局在加载：先报加载", () => {
      const a = running("A", "launch-a");
      const b = loading("B", "launch-b", T0 + 2000);
      expect(admissionOf([a, b], { A: false, B: true, C: false }, "C")).toEqual({ kind: "loading", by: "B" });
    });

    it("在跑的局不在实例列表里（接回的、来自别的游戏目录）时不判工作目录；已结束的局不算", () => {
      expect(admissionOf([running("X", "reattach-1-1")], { C: false }, "C")).toBeNull();
      expect(admissionOf([crashedAt(running("A", "launch-a"), T0 + 5000)], { A: false, C: false }, "C")).toBeNull();
    });

    it("相等比较：种类与挡路的实例都相同才相等", () => {
      expect(sameAdmission(null, null)).toBe(true);
      expect(sameAdmission(null, { kind: "loading", by: "A" })).toBe(false);
      expect(sameAdmission({ kind: "loading", by: "A" }, null)).toBe(false);
      expect(sameAdmission({ kind: "loading", by: "A" }, { kind: "loading", by: "A" })).toBe(true);
      expect(sameAdmission({ kind: "loading", by: "A" }, { kind: "working_dir", by: "A" })).toBe(false);
      expect(sameAdmission({ kind: "working_dir", by: "A" }, { kind: "working_dir", by: "B" })).toBe(false);
    });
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

describe("能否清理不再使用的文件", () => {
  const task = (id: string, command: string, kind: Task["kind"], status: Task["status"], instanceId: string | null = "生存"): Task => ({
    ...newTask({ gameDir: "D:/Games/.minecraft", id, kind, title: command, detail: "", instanceId, spec: { command, args: { id: "生存" } } }, 1_720_000_000_000),
    status,
  });
  const busyWith = (tasks: Task[], sessions: SessionState[] = []) => unusedCleanupBusy({ ...store.getState(), tasks, sessions });

  it("Java 下载、装 Mod、备份存档与导出整合包在跑或排着时照样能清理", () => {
    const tasks = [
      task("t1", "install_java", "java", "running", null),
      task("t2", "install_mods", "mod", "paused"),
      task("t3", "backup_world", "world_backup", "running"),
      task("t4", "export_modpack", "modpack_export", "queued"),
      task("t5", "export_world_backup_archive", "world_backup", "running", null),
    ];
    expect(busyWith(tasks)).toBe(false);
  });

  it("新建、移动或复制实例排着或在跑时不能清理，已结束的不算", () => {
    expect(busyWith([task("t1", "install_version", "game", "queued")])).toBe(true);
    expect(busyWith([task("t1", "move_instance", "instance_move", "running")])).toBe(true);
    expect(busyWith([task("t1", "clone_instance", "instance_clone", "running")])).toBe(true);
    expect(busyWith([task("t1", "install_version", "game", "failed")])).toBe(false);
  });

  it("有游戏在运行时不能清理", () => {
    const game = sessionLaunched(startSession("生存", "launch-a", { uuid: "u-1", name: "Steve", kind: "microsoft" }, 1_720_000_000_000, null), "launch-a", 1_720_000_001_000);
    expect(busyWith([], [game])).toBe(true);
  });
});

describe("能否切换游戏目录", () => {
  const task = (id: string, command: string, kind: Task["kind"], status: Task["status"], instanceId: string | null = "生存"): Task => ({
    ...newTask({ gameDir: "D:/Games/.minecraft", id, kind, title: command, detail: "", instanceId, spec: { command, args: { id: "生存" } } }, 1_720_000_000_000),
    status,
  });
  const busyWith = (tasks: Task[], sessions: SessionState[] = []) => gameDirInUse({ ...store.getState(), tasks, sessions });

  it("Java 下载、更新与另存为在跑或排着时照样能切换", () => {
    const tasks = [task("t1", "install_java", "java", "running", null), task("t2", "update_java", "java", "queued", null), task("t3", "save_resource_file", "mod", "paused", null)];
    expect(busyWith(tasks)).toBe(false);
  });

  it("装 Mod、备份存档或新建实例排着、在跑或暂停时不能切换，已结束的不算", () => {
    expect(busyWith([task("t1", "install_mods", "mod", "paused")])).toBe(true);
    expect(busyWith([task("t1", "backup_world", "world_backup", "running")])).toBe(true);
    expect(busyWith([task("t1", "install_version", "game", "queued")])).toBe(true);
    expect(busyWith([task("t1", "install_version", "game", "failed"), task("t2", "install_mods", "mod", "done")])).toBe(false);
  });

  it("有游戏在运行时不能切换", () => {
    const game = sessionLaunched(startSession("生存", "launch-a", { uuid: "u-1", name: "Steve", kind: "microsoft" }, 1_720_000_000_000, null), "launch-a", 1_720_000_001_000);
    expect(busyWith([], [game])).toBe(true);
  });
});
