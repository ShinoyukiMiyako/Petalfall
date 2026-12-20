// 假后端的「复制实例」：预检的数字与拦截项、执行的步骤事件、互斥、名字校验、取消，以及复制后两个实例各自的盘面。
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cloneInstance, previewInstanceClone, type CloneOutcomeDto } from "../clone-upgrade";
import { getConfig } from "../config";
import { IpcError } from "../errors";
import { listHistory } from "../history";
import { getInstanceSettings, installVersion, listInstanceContent, listInstances, listWorldBackups, renameInstance } from "../instances";
import { installResource } from "../discover";
import { listMods, matchInstances, setModEnabled } from "../mods";
import { cancelTask, CORE_EVENT } from "../tasks";
import { resetMocks } from ".";
import { clearMockEventListeners, subscribeMockEvent } from "./events";
import { acquireMockInstance, MOCK_INSTALL_STEPS, MOCK_STEP_MS } from "./handlers/instances";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

const MB = 1_048_576;
const GIB = 1024 * MB;
/** 种子数据里玩过、装着 Fabric 与几个带平台来源的 Mod 的实例。 */
const FABRIC = "1.20.1-Fabric";
const COPY = "1.20.1-Fabric 副本";
const PLAN = ["clone_copy", "clone_commit"];
/** 「复制实例文件」一步推几次进度；之后「创建新实例」再等一拍。 */
const COPY_MS = MOCK_STEP_MS * MOCK_INSTALL_STEPS;

let gameDir: string;

beforeEach(async () => {
  resetMocks();
  clearMockEventListeners();
  gameDir = (await getConfig()).game_dir;
});

afterEach(() => {
  vi.useRealTimers();
});

async function rejection(promise: Promise<unknown>): Promise<IpcError> {
  const error = await promise.then(
    () => {
      throw new Error("本应失败却成功了");
    },
    (e: unknown) => e,
  );
  expect(error).toBeInstanceOf(IpcError);
  return error as IpcError;
}

/** 记下一个任务的步骤事件与每批下载里最后一条快照的总量。 */
function recordEvents(taskId: string): { phases: { plan: string[]; index: number }[]; totals: { files: number; bytes: number }[] } {
  const phases: { plan: string[]; index: number }[] = [];
  const totals: { files: number; bytes: number }[] = [];
  subscribeMockEvent(CORE_EVENT, (raw) => {
    const e = raw as { kind: string; task_id: string; plan?: string[]; index?: number; total?: number; total_bytes?: number; finished?: number };
    if (e.task_id !== taskId) return;
    if (e.kind === "phase" && e.plan !== undefined && e.index !== undefined) phases.push({ plan: e.plan, index: e.index });
    if (e.kind === "download" && e.finished === e.total && e.total !== undefined && e.total_bytes !== undefined) totals.push({ files: e.total, bytes: e.total_bytes });
  });
  return { phases, totals };
}

async function activityOf(id: string): Promise<string | null | undefined> {
  return (await listInstances()).find((i) => i.id === id)?.activity;
}

/** 在假时钟下把一次复制跑完；已经开着假时钟时沿用它。 */
async function cloned(taskId: string, id: string, newName: string): Promise<CloneOutcomeDto> {
  if (!vi.isFakeTimers()) vi.useFakeTimers();
  const pending = cloneInstance(taskId, gameDir, id, newName);
  await vi.advanceTimersByTimeAsync(COPY_MS + MOCK_STEP_MS);
  return pending;
}

describe("预检", () => {
  it("隔离的实例：大小与文件数取实例的数据，剩余空间取游戏目录所在盘，没有拦截项", async () => {
    expect(await previewInstanceClone("樱花生存")).toEqual({ id: "樱花生存", bytes: 420 * MB, files: 1830, available_bytes: 120 * GIB, isolated: true, blockers: [] });
  });

  it("不隔离的实例照实报 isolated: false，照样能复制", async () => {
    expect(await previewInstanceClone("1.21")).toMatchObject({ isolated: false, blockers: [] });
  });

  it("没装完、版本 JSON 读不出来：not_ready，原因与实例列表同一份", async () => {
    expect((await previewInstanceClone("没装完")).blockers).toEqual([{ kind: "not_ready", reason: { kind: "missing_json" } }]);
    const unreadable = (await listInstances()).find((i) => i.id === "网盘同步的")?.broken_reason;
    expect(unreadable).toMatchObject({ kind: "unreadable" });
    expect((await previewInstanceClone("网盘同步的")).blockers).toEqual([{ kind: "not_ready", reason: unreadable }]);
  });

  it("实例不在：version_not_installed", async () => {
    const error = await rejection(previewInstanceClone("不存在"));
    expect([error.code, error.detail]).toEqual(["version_not_installed", { id: "不存在" }]);
  });
});

describe("执行", () => {
  it("依次推两步，复制一步报一批进度；期间源实例记为复制中、改名报 instance_busy，新名字已被占住", async () => {
    vi.useFakeTimers();
    const events = recordEvents("t-clone");
    const pending = cloneInstance("t-clone", gameDir, FABRIC, COPY);
    await vi.advanceTimersByTimeAsync(MOCK_STEP_MS);
    expect(await activityOf(FABRIC)).toBe("cloning");
    const busy = await rejection(renameInstance(FABRIC, "换个名"));
    expect([busy.code, busy.detail, busy.message]).toEqual(["instance_busy", { id: FABRIC, activity: "cloning" }, `实例 ${FABRIC} 正在复制，请稍后重试`]);
    const taken = await rejection(installVersion("t-install", gameDir, "1.21.1", null, null, COPY));
    expect([taken.code, taken.detail]).toEqual(["instance_busy", { id: COPY, activity: "installing" }]);
    await vi.advanceTimersByTimeAsync(COPY_MS);
    expect(await pending).toEqual({ id: FABRIC, new_id: COPY, bytes: 96 * MB, files: 410 });
    expect(events.phases).toEqual([
      { plan: PLAN, index: 0 },
      { plan: PLAN, index: 1 },
    ]);
    expect(events.totals).toEqual([{ files: 410, bytes: 96 * MB }]);
    expect([await activityOf(FABRIC), await activityOf(COPY)]).toEqual([null, null]);
  });

  it("新实例带着源的版本、加载器与设置，创建时间是复制完成的时刻；游玩记录不随复制", async () => {
    vi.useFakeTimers();
    const start = Date.now();
    await cloned("t-clone", FABRIC, COPY);
    const list = await listInstances();
    const source = list.find((i) => i.id === FABRIC);
    const copy = list.find((i) => i.id === COPY);
    if (source === undefined || copy === undefined) throw new Error("源实例或副本不在列表里");
    expect([copy.status, copy.mc_version, copy.loaders]).toEqual(["ready", "1.20.1", [{ kind: "fabric", version: "0.15.11" }]]);
    expect(copy.created_at).toBe(start + COPY_MS + MOCK_STEP_MS);
    expect(await getInstanceSettings(COPY)).toEqual(await getInstanceSettings(FABRIC));
    expect(source.playtime_min).toBeGreaterThan(0);
    expect([copy.playtime_min, copy.last_played_at]).toEqual([0, null]);
  });

  it("Mod、卷宗与历史整份随复制；此后两个实例各改各的", async () => {
    await cloned("t-clone", FABRIC, COPY);
    const sourceMods = await listMods(FABRIC);
    expect(sourceMods.map((m) => m.file_name).sort()).toEqual(["AANobbMI-0.5.3.jar", "P7dR8mSH-0.92.2.jar", "gvQqBUqZ-0.11.2.jar.disabled", "handmade-1.0.jar"]);
    // 除了路径换到副本的 mods 目录下，逐项一致
    const copyMods = await listMods(COPY);
    expect(copyMods.map((m) => ({ ...m, path: m.path.replace(`\\${COPY}\\`, `\\${FABRIC}\\`) }))).toEqual(sourceMods);
    expect(copyMods.every((m) => m.path.includes(`\\versions\\${COPY}\\mods\\`))).toBe(true);
    expect(await listHistory(COPY)).toEqual(await listHistory(FABRIC));
    expect(await listHistory(COPY)).toHaveLength(1);

    expect(await setModEnabled(COPY, "AANobbMI-0.5.3.jar", false)).toContain(`\\versions\\${COPY}\\mods\\AANobbMI-0.5.3.jar.disabled`);
    expect((await listMods(COPY)).map((m) => m.file_name)).toContain("AANobbMI-0.5.3.jar.disabled");
    expect((await listMods(FABRIC)).map((m) => m.file_name)).toContain("AANobbMI-0.5.3.jar");
    expect((await listMods(FABRIC)).map((m) => m.file_name)).not.toContain("AANobbMI-0.5.3.jar.disabled");
  });

  it("装过的资源包随复制，落位矩阵在副本上认得出装着的版本；此后两边各装各的", async () => {
    await installResource({ gameDir, versionId: FABRIC, world: null, taskId: "t-rp", resourceType: "resource_pack", platform: "modrinth", projectId: "faithful-32x", fileVersionId: "f32-1201" });
    await cloned("t-clone", FABRIC, COPY);
    vi.useRealTimers();
    const installed = async (instance: string, platform: "modrinth" | "curseforge", projectId: string, type: "resource_pack" | "shader") =>
      (await matchInstances(platform, projectId, type, null)).find((m) => m.version_id === instance)?.installed?.version_id;
    expect([await installed(FABRIC, "modrinth", "faithful-32x", "resource_pack"), await installed(COPY, "modrinth", "faithful-32x", "resource_pack")]).toEqual(["f32-1201", "f32-1201"]);
    await installResource({ gameDir, versionId: COPY, world: null, taskId: "t-sh", resourceType: "shader", platform: "curseforge", projectId: "627557", fileVersionId: "5701234" });
    expect([await installed(FABRIC, "curseforge", "627557", "shader"), await installed(COPY, "curseforge", "627557", "shader")]).toEqual([undefined, "5701234"]);
  });

  it("存档随复制，存档备份不随复制", async () => {
    await cloned("t-clone", "樱花生存", "樱花生存 副本");
    expect((await listInstanceContent("樱花生存 副本")).worlds).toEqual((await listInstanceContent("樱花生存")).worlds);
    expect((await listWorldBackups("樱花生存 副本", "New World")).backups).toEqual([]);
    expect((await listWorldBackups("樱花生存", "New World")).backups).toHaveLength(3);
  });

  it("源实例在运行：instance_busy，不登记任务、不建新实例", async () => {
    const game = acquireMockInstance(FABRIC, "running");
    const error = await rejection(cloneInstance("t-busy", gameDir, FABRIC, COPY));
    expect([error.code, error.detail]).toEqual(["instance_busy", { id: FABRIC, activity: "running" }]);
    expect((await listInstances()).map((i) => i.id)).not.toContain(COPY);
    game.release();
    // 同一个任务 id 没有被登记过：放开后照样能用它复制
    expect((await cloned("t-busy", FABRIC, COPY)).new_id).toBe(COPY);
  });

  it("新名字不合规、不分大小写与已有实例（含源自己）重名：invalid_argument，detail 带规则；占住的都已放开", async () => {
    const illegal = await rejection(cloneInstance("t-a", gameDir, FABRIC, "a/b"));
    expect([illegal.code, illegal.detail]).toEqual(["invalid_argument", { field: "name", rule: "illegal_char", name: "a/b" }]);
    const duplicate = await rejection(cloneInstance("t-b", gameDir, FABRIC, "樱花生存"));
    expect(duplicate.detail).toEqual({ field: "name", rule: "duplicate", name: "樱花生存" });
    const self = await rejection(cloneInstance("t-c", gameDir, FABRIC, "1.20.1-fabric"));
    expect(self.detail).toEqual({ field: "name", rule: "duplicate", name: "1.20.1-fabric" });
    expect(await activityOf(FABRIC)).toBeNull();
    expect(await renameInstance(FABRIC, "改过名")).toEqual({ id: "改过名" });
  });

  it("重新预检有拦截项：instance_clone_blocked，detail.blocker 是第一项，消息写清原因", async () => {
    const error = await rejection(cloneInstance("t-blocked", gameDir, "没装完", "没装完 副本"));
    expect([error.code, error.detail, error.message]).toEqual([
      "instance_clone_blocked",
      { id: "没装完", blocker: { kind: "not_ready", reason: { kind: "missing_json" } } },
      "无法复制实例「没装完」：实例需要先修复：缺少版本 JSON",
    ]);
    expect((await listInstances()).map((i) => i.id)).not.toContain("没装完 副本");
  });

  it("源实例不在：version_not_installed", async () => {
    expect((await rejection(cloneInstance("t-gone", gameDir, "不存在", "新的"))).code).toBe("version_not_installed");
  });

  it("发起后切换过游戏目录：game_dir_changed，源实例没被占住", async () => {
    const error = await rejection(cloneInstance("t-dir", "E:\\别处\\.minecraft", FABRIC, COPY));
    expect([error.code, error.detail]).toEqual(["game_dir_changed", { expected: "E:\\别处\\.minecraft", current: gameDir }]);
    expect(await activityOf(FABRIC)).toBeNull();
  });

  it("复制途中取消：以 cancelled 拒绝，没有新实例，占用都已放开；进入「创建新实例」后再取消不再生效", async () => {
    vi.useFakeTimers();
    const first = rejection(cloneInstance("t-cancel", gameDir, FABRIC, COPY));
    await vi.advanceTimersByTimeAsync(2 * MOCK_STEP_MS);
    expect(await cancelTask("t-cancel")).toBe(true);
    await vi.advanceTimersByTimeAsync(MOCK_STEP_MS);
    expect((await first).code).toBe("cancelled");
    expect((await listInstances()).map((i) => i.id)).not.toContain(COPY);
    expect(await activityOf(FABRIC)).toBeNull();
    expect(await listMods(FABRIC)).toHaveLength(4);

    const events = recordEvents("t-late");
    const second = cloneInstance("t-late", gameDir, FABRIC, COPY);
    await vi.advanceTimersByTimeAsync(COPY_MS);
    expect(events.phases.at(-1)).toEqual({ plan: PLAN, index: 1 });
    expect(await cancelTask("t-late")).toBe(true);
    await vi.advanceTimersByTimeAsync(MOCK_STEP_MS);
    expect((await second).new_id).toBe(COPY);
    expect((await listInstances()).map((i) => i.id)).toContain(COPY);
  });
});
