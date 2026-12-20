import { beforeEach, describe, expect, it, vi } from "vitest";
import { mockGameDir } from "./mock/handlers/config";
import { invoke } from "./bridge";
import { IpcError } from "./errors";
import { listHistory, rollback, rollbackChecks } from "./history";
import { resetMocks } from "./mock";
import { installMod, type PlatformId } from "./discover";
import { clearMockEventListeners, subscribeMockEvent } from "./mock/events";
import { acquireMockInstance } from "./mock/handlers/instances";
import {
  MOCK_MOD_INSTANCE,
  mockInstance,
  mockModFileCount,
  setMockChangelog,
  setMockModFileBusy,
  setMockVersionChannel,
  setMockVersionDelisted,
  setMockVersionDependencies,
  setMockVersionListTruncated,
} from "./mock/handlers/mods";
import { beginMockTask, endMockTask } from "./mock/handlers/tasks";
import {
  addLocalMods,
  checkUpdates,
  isModFileBusy,
  installedSources,
  listMods,
  matchInstances,
  modDependencyReport,
  modUpdateChangelog,
  modVersionList,
  planDependencyRepair,
  planInstall,
  removeMod,
  setModEnabled,
  starterMods,
  setModsEnabled,
  setModUpdateHold,
  updateMod,
  type ModDependency,
  type ModLoader,
  type PlannedItem,
  type UpdateHold,
} from "./mods";
import { CORE_EVENT, cancelTask } from "./tasks";
import { deleteInstance, listInstances, renameInstance } from "./instances";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

beforeEach(() => {
  resetMocks();
  clearMockEventListeners();
});

const failure = (p: Promise<unknown>): Promise<IpcError> => p.then(
  () => {
    throw new Error("期望失败却成功了");
  },
  (e: unknown) => e as IpcError,
);

/** 只看版本、不关心截断的断言用。 */
const versionsOf = async (platform: PlatformId, projectId: string, gameVersions: string[], loaders: ModLoader[]) =>
  (await modVersionList(platform, projectId, gameVersions, loaders, null)).versions;

describe("实例 Mod 列表", () => {
  it("按文件名排序，卷宗 join 出来源与图标，来源不明的为 null", async () => {
    const mods = await listMods(MOCK_MOD_INSTANCE);
    expect(mods.map((m) => m.file_name)).toEqual(["AANobbMI-0.5.3.jar", "P7dR8mSH-0.92.2.jar", "gvQqBUqZ-0.11.2.jar.disabled", "handmade-1.0.jar"]);
    const [sodium, fabricApi, lithium, handmade] = mods;
    expect(sodium.source).toEqual({
      platform: "modrinth",
      project_id: "AANobbMI",
      version_id: "sodium-053",
      version_number: "0.5.3",
      title: "Sodium",
      dependency_of: null,
      // 种子里装上之后没再动过：装进实例的时刻就是文件修改时刻（秒）
      installed_at: 1_788_220_800,
      update_hold: null,
    });
    expect(sodium.modified_ms).toBe(1_788_220_800_000);
    expect(lithium.source?.installed_at).toBe(1_789_948_800);
    expect(sodium.icon_url).toBe("https://cdn.modrinth.com/data/AANobbMI/icon.png");
    expect(fabricApi.source?.dependency_of).toBe("AANobbMI");
    // 禁用态按启用态名字与卷宗 join。
    expect(lithium.enabled).toBe(false);
    expect(lithium.source?.title).toBe("Lithium");
    expect(handmade.source).toBeNull();
    expect(handmade.icon_url).toBeNull();
    expect(handmade.metadata?.mod_id).toBe("handmade");
  });

  it("未安装的实例报 version_not_installed", async () => {
    const error = await failure(listMods("ghost"));
    expect(error).toMatchObject({ code: "version_not_installed", message: "本地未安装版本 ghost", detail: { id: "ghost" } });
    // 版本 JSON 损坏的实例与后端一样按未安装处理。
    expect(await failure(listMods("没装完"))).toMatchObject({ code: "version_not_installed" });
  });

  it("实例以实例 mock 为准：列表里有、没种过 Mod 的实例是空 mods 目录，删掉后报未安装", async () => {
    expect(await listMods("1.21.1-Fabric")).toEqual([]);
    await deleteInstance("1.21.1-Fabric");
    expect(await failure(listMods("1.21.1-Fabric"))).toMatchObject({ code: "version_not_installed" });
  });

  it("实例列表的 mod_count 与 list_mods 数的是同一份文件：每个就绪实例都对得上，启停、移除、改名后依旧", async () => {
    const counts = async (): Promise<[string, number | null, number][]> => {
      const ready = (await listInstances()).filter((i) => i.status === "ready");
      return Promise.all(ready.map(async (i): Promise<[string, number | null, number]> => [i.id, i.mod_count, (await listMods(i.id)).length]));
    };
    for (const [id, listed, files] of await counts()) expect(listed, id).toBe(files);
    expect((await counts()).find(([id]) => id === "樱花生存")?.[1]).toBe(12);
    expect((await counts()).find(([id]) => id === "RLCraft")?.[1]).toBe(182);

    await setModEnabled(MOCK_MOD_INSTANCE, "handmade-1.0.jar", false);
    await removeMod(MOCK_MOD_INSTANCE, "AANobbMI-0.5.3.jar");
    await renameInstance("樱花生存", "樱花生存二周目");
    const after = await counts();
    for (const [id, listed, files] of after) expect(listed, id).toBe(files);
    // 停用的仍算一个 Mod，移除的不算；改名后 Mod 跟着实例走。
    expect(after.find(([id]) => id === MOCK_MOD_INSTANCE)?.[1]).toBe(3);
    expect(after.find(([id]) => id === "樱花生存二周目")?.[1]).toBe(12);

    // 删掉后 Mod 一侧的状态一并忘掉，同名新实例不会凭空带着旧 Mod。
    await deleteInstance("樱花生存二周目");
    expect(mockModFileCount("樱花生存二周目")).toBe(0);
  });

  it("添加本地 jar：逐项给结果，加成的算进列表、Mod 数与安装历史；同名与非 jar 只拒那一项，扩展名大写落盘改小写", async () => {
    const before = mockModFileCount(MOCK_MOD_INSTANCE);
    const results = await addLocalMods(MOCK_MOD_INSTANCE, ["D:\\dl\\extra.jar", "D:\\dl\\handmade-1.0.jar", "D:\\dl\\Shout.JAR", "D:\\dl\\notes.txt"]);
    expect(results).toEqual([
      { status: "ok", source: "D:\\dl\\extra.jar", file_name: "extra.jar" },
      {
        status: "error",
        source: "D:\\dl\\handmade-1.0.jar",
        error: {
          code: "local_mod_refused",
          message: "mods 目录中已有 handmade-1.0.jar。请先移除该文件再添加",
          detail: { path: "D:\\dl\\handmade-1.0.jar", reason: "name_taken", file_name: "handmade-1.0.jar" },
        },
      },
      { status: "ok", source: "D:\\dl\\Shout.JAR", file_name: "Shout.jar" },
      { status: "error", source: "D:\\dl\\notes.txt", error: { code: "local_mod_refused", message: "notes.txt 不是 .jar 文件", detail: { path: "D:\\dl\\notes.txt", reason: "not_jar", file_name: "notes.txt" } } },
    ]);
    expect(mockModFileCount(MOCK_MOD_INSTANCE)).toBe(before + 2);
    const listed = await listMods(MOCK_MOD_INSTANCE);
    expect(listed.find((m) => m.file_name === "extra.jar")?.source).toBeNull();
    expect((await listHistory(MOCK_MOD_INSTANCE)).at(-1)).toMatchObject({ kind: "install", files: ["extra.jar", "Shout.jar"] });
  });

  it("添加本地 jar 的入参与后端同文：空数组、空路径在占住实例之前拒绝", async () => {
    expect(await failure(addLocalMods(MOCK_MOD_INSTANCE, []))).toMatchObject({ code: "invalid_argument", message: "paths 不能为空" });
    expect(await failure(addLocalMods(MOCK_MOD_INSTANCE, ["D:\\a.jar", " "]))).toMatchObject({ code: "invalid_argument", message: "paths 中有空路径" });
  });

  it("启停改文件名并返回新路径；已是目标状态不动；文件不在如实报错", async () => {
    const path = await setModEnabled(MOCK_MOD_INSTANCE, "gvQqBUqZ-0.11.2.jar.disabled", true);
    expect(path.endsWith("\\1.20.1-Fabric\\mods\\gvQqBUqZ-0.11.2.jar")).toBe(true);
    expect((await listMods(MOCK_MOD_INSTANCE))[2]).toMatchObject({ file_name: "gvQqBUqZ-0.11.2.jar", enabled: true });

    const same = await setModEnabled(MOCK_MOD_INSTANCE, "handmade-1.0.jar", true);
    expect(same.endsWith("\\mods\\handmade-1.0.jar")).toBe(true);
    expect((await listMods(MOCK_MOD_INSTANCE))[3].enabled).toBe(true);
    expect(await failure(setModEnabled(MOCK_MOD_INSTANCE, "ghost.jar", false))).toMatchObject({ code: "mod_platform_failed" });
  });
});

describe("移除", () => {
  it("删文件、摘卷宗、在历史末尾追加一条移除事件", async () => {
    const before = await listHistory(MOCK_MOD_INSTANCE);
    await removeMod(MOCK_MOD_INSTANCE, "AANobbMI-0.5.3.jar");

    const names = (await listMods(MOCK_MOD_INSTANCE)).map((m) => m.file_name);
    expect(names).not.toContain("AANobbMI-0.5.3.jar");
    expect(names).toHaveLength(3);
    const history = await listHistory(MOCK_MOD_INSTANCE);
    expect(history).toHaveLength(before.length + 1);
    expect(history[history.length - 1]).toMatchObject({ kind: "remove", files: ["AANobbMI-0.5.3.jar"] });
    expect((await rollbackChecks(MOCK_MOD_INSTANCE)).at(-1)).toEqual({
      event_id: history[history.length - 1].id,
      can_rollback: false,
      reason: { kind: "remove" },
    });
    // 卷宗条目已摘：同工程在落位矩阵里不再是「已安装」。
    const matrix = await matchInstances("modrinth", "AANobbMI", "mod", null);
    expect(matrix.find((m) => m.version_id === MOCK_MOD_INSTANCE)?.state).toBe("compatible");
  });

  it("全部实例的已装来源一次取齐：禁用态也算，移除后随之消失", async () => {
    const sourcesOf = async (id: string) => {
      const row = (await installedSources()).find((r) => r.version_id === id);
      if (row === undefined || row.status !== "ready") throw new Error(`${id} 没有读出已装来源`);
      return row.sources.map((s) => `${s.platform}:${s.project_id}`);
    };
    const all = await installedSources();
    // 覆盖实例 mock 里全部可用的实例（损坏的不在其中），按实例 id 排序。
    expect(all.map((r) => r.version_id)).toEqual(["1.20.1-Fabric", "1.20.1-Forge", "1.21", "1.21.1", "1.21.1-Fabric", "RLCraft", "樱花生存"]);
    expect(all.every((r) => r.status === "ready")).toBe(true);
    // 种子里 Lithium 是禁用态，仍算装着；没有卷宗来源的手动 Mod 不出现。
    expect(await sourcesOf(MOCK_MOD_INSTANCE)).toEqual(["modrinth:AANobbMI", "modrinth:P7dR8mSH", "modrinth:gvQqBUqZ"]);
    expect(await sourcesOf("樱花生存")).toEqual([]);

    await removeMod(MOCK_MOD_INSTANCE, "AANobbMI-0.5.3.jar");
    expect(await sourcesOf(MOCK_MOD_INSTANCE)).toEqual(["modrinth:P7dR8mSH", "modrinth:gvQqBUqZ"]);
  });

  it("空名报 invalid_argument，非模组文件名与不存在的文件报 io 且不记历史", async () => {
    expect(await failure(removeMod(MOCK_MOD_INSTANCE, " "))).toMatchObject({ code: "invalid_argument", message: "file_name 不能为空" });
    const notMod = await failure(removeMod(MOCK_MOD_INSTANCE, "config.toml"));
    expect(notMod.code).toBe("io");
    expect(notMod.detail).toEqual({ causes: ["config.toml 不是 mods 目录里的 Mod 文件名"] });
    const gone = await failure(removeMod(MOCK_MOD_INSTANCE, "ghost.jar"));
    expect(gone.detail).toEqual({ causes: ["mods 目录里没有 ghost.jar，可能已被移除"] });
    expect(await listHistory(MOCK_MOD_INSTANCE)).toHaveLength(1);
  });

  it("文件被游戏占用时以 mod_file_busy 拒绝，什么都不改", async () => {
    setMockModFileBusy(MOCK_MOD_INSTANCE, "AANobbMI-0.5.3.jar", true);
    const error = await failure(removeMod(MOCK_MOD_INSTANCE, "AANobbMI-0.5.3.jar"));
    expect(isModFileBusy(error)).toBe(true);
    expect((error.detail as { path: string }).path.endsWith("\\mods\\AANobbMI-0.5.3.jar")).toBe(true);
    expect(await listMods(MOCK_MOD_INSTANCE)).toHaveLength(4);
    expect(isModFileBusy(new IpcError("io", "x"))).toBe(false);
  });
});

describe("更新检查与更新", () => {
  it("只报本实例 MC 版本与加载器下真正更新的版本，按文件名排序；查过的文件按启用态文件名列全", async () => {
    const { checked, candidates: found } = await checkUpdates(MOCK_MOD_INSTANCE);
    // 没有更新的、停用的、没有来源的也算查过
    expect(checked).toEqual(["AANobbMI-0.5.3.jar", "P7dR8mSH-0.92.2.jar", "gvQqBUqZ-0.11.2.jar", "handmade-1.0.jar"]);
    expect(found.map((c) => [c.file_name, c.current_version_id, c.latest.version_id])).toEqual([
      ["AANobbMI-0.5.3.jar", "sodium-053", "sodium-060"],
      ["P7dR8mSH-0.92.2.jar", "fapi-0922", "fapi-0927"],
    ]);
    expect(found[0]).toMatchObject({ title: "Sodium", current_version_number: "0.5.3", latest: { version_number: "0.6.0" } });
    // 原版实例没有加载器，一个都不查。
    expect(await checkUpdates("1.21")).toEqual({ checked: [], candidates: [] });
  });

  it("更新留 .old 备份并记更新事件；可回滚，回滚后旧版与卷宗身份复原", async () => {
    const stages: string[] = [];
    subscribeMockEvent(CORE_EVENT, (payload) => stages.push((payload as { message: string }).message));

    const outcome = await updateMod("task-u1", mockGameDir(), MOCK_MOD_INSTANCE, "AANobbMI-0.5.3.jar", "sodium-060");
    expect(outcome).toMatchObject({ file_name: "AANobbMI-0.6.0.jar", platform: "modrinth" });
    // 这一版带着可选前置 Mod Menu：可选的不算没照办，不进结果
    expect(outcome.skipped).toEqual([]);
    expect(stages[0]).toBe("准备将 AANobbMI-0.5.3.jar 更新到版本 sodium-060");

    const names = (await listMods(MOCK_MOD_INSTANCE)).map((m) => m.file_name);
    expect(names).toContain("AANobbMI-0.6.0.jar");
    expect(names).not.toContain("AANobbMI-0.5.3.jar");

    const history = await listHistory(MOCK_MOD_INSTANCE);
    const update = history[history.length - 1];
    expect(update).toMatchObject({
      kind: "update",
      file_name: "AANobbMI-0.6.0.jar",
      old_file: "AANobbMI-0.5.3.jar",
      from_version: "sodium-053",
      to_version: "sodium-060",
      title: "Sodium",
      from_version_number: "0.5.3",
      to_version_number: "0.6.0",
    });
    expect((await rollbackChecks(MOCK_MOD_INSTANCE)).at(-1)).toEqual({ event_id: update.id, can_rollback: true, reason: null });
    // 前置已装着：不重复安装，只有这一条更新事件。
    expect(history.filter((e) => e.kind === "install")).toHaveLength(1);

    await rollback(MOCK_MOD_INSTANCE, update.id);
    const restored = await listMods(MOCK_MOD_INSTANCE);
    expect(restored[0]).toMatchObject({ file_name: "AANobbMI-0.5.3.jar", source: { version_id: "sodium-053", version_number: "0.5.3" } });
    const checks = await rollbackChecks(MOCK_MOD_INSTANCE);
    expect(checks.find((c) => c.event_id === update.id)).toEqual({ event_id: update.id, can_rollback: false, reason: { kind: "reverted" } });
    const twice = await failure(rollback(MOCK_MOD_INSTANCE, update.id));
    expect(twice.detail).toEqual({ causes: [`事件 ${update.id} 已回滚，不能重复回滚`] });
  });

  it("新版本要的必需前置找不到适配版本：说明随结果带回，确认计划的出参不多这个键", async () => {
    await installMod("task-forge", mockGameDir(), "1.20.1-Forge", "modrinth", "AANobbMI", "sodium-053");
    const outcome = await updateMod("task-forge-up", mockGameDir(), "1.20.1-Forge", "AANobbMI-0.5.3.jar", "sodium-060");
    expect(outcome.file_name).toBe("AANobbMI-0.6.0.jar");
    expect(outcome.skipped).toEqual([{ kind: "no_compatible_version", project: "Fabric API" }]);
    expect(Object.keys(await planInstall("1.20.1-Forge", "modrinth", "AANobbMI", "sodium-060", [])).sort()).toEqual(["items", "optional", "skipped"]);
  });

  it("停用的 Mod 更新后仍停用：落盘与返回都带 .disabled，卷宗与历史按启用态文件名记账", async () => {
    await setModEnabled(MOCK_MOD_INSTANCE, "AANobbMI-0.5.3.jar", false);
    const outcome = await updateMod("task-off", mockGameDir(), MOCK_MOD_INSTANCE, "AANobbMI-0.5.3.jar.disabled", "sodium-060");
    expect(outcome.file_name).toBe("AANobbMI-0.6.0.jar.disabled");
    expect(outcome.path.endsWith("\\mods\\AANobbMI-0.6.0.jar.disabled")).toBe(true);

    const row = (await listMods(MOCK_MOD_INSTANCE)).find((m) => m.file_name === "AANobbMI-0.6.0.jar.disabled");
    expect(row).toMatchObject({ enabled: false, source: { version_id: "sodium-060", version_number: "0.6.0" } });
    expect((await listMods(MOCK_MOD_INSTANCE)).map((m) => m.file_name)).not.toContain("AANobbMI-0.6.0.jar");
    expect((await listHistory(MOCK_MOD_INSTANCE)).at(-1)).toMatchObject({ kind: "update", file_name: "AANobbMI-0.6.0.jar", old_file: "AANobbMI-0.5.3.jar" });
  });

  it("启用着的 Mod 更新后仍启用，从发现页重装停用的 Mod 也沿用停用态", async () => {
    expect((await updateMod("task-on", mockGameDir(), MOCK_MOD_INSTANCE, "AANobbMI-0.5.3.jar", "sodium-060")).file_name).toBe("AANobbMI-0.6.0.jar");
    await setModEnabled(MOCK_MOD_INSTANCE, "P7dR8mSH-0.92.2.jar", false);
    const again = await installMod("task-reinstall", mockGameDir(), MOCK_MOD_INSTANCE, "modrinth", "P7dR8mSH", "fapi-0927");
    expect(again.file_name).toBe("P7dR8mSH-0.92.7.jar.disabled");
  });

  it("参数非法先于登记任务拒绝；任务 id 冲突与取消和后端同码", async () => {
    expect(await failure(updateMod("task-u2", mockGameDir(), MOCK_MOD_INSTANCE, "AANobbMI-0.5.3.jar", ""))).toMatchObject({
      code: "invalid_argument",
      message: "mod_version_id 不能为空",
    });
    beginMockTask("task-u3");
    expect(await failure(updateMod("task-u3", mockGameDir(), MOCK_MOD_INSTANCE, "AANobbMI-0.5.3.jar", "sodium-060"))).toMatchObject({ code: "task_conflict" });
    endMockTask("task-u3");

    const pending = updateMod("task-u4", mockGameDir(), MOCK_MOD_INSTANCE, "AANobbMI-0.5.3.jar", "sodium-060");
    expect(await cancelTask("task-u4")).toBe(true);
    expect(await failure(pending)).toMatchObject({ code: "cancelled" });
    // 取消后一个文件都没动。
    expect((await listMods(MOCK_MOD_INSTANCE)).map((m) => m.file_name)).toContain("AANobbMI-0.5.3.jar");
  });

  it("全部更新的一项：update_mod 把调用时给的 step 标在每条事件上；单独调用的事件不带这个键", async () => {
    const events: Record<string, unknown>[] = [];
    subscribeMockEvent(CORE_EVENT, (payload) => events.push(payload as Record<string, unknown>));
    await updateMod("task-one", mockGameDir(), MOCK_MOD_INSTANCE, "P7dR8mSH-0.92.2.jar", "fapi-0927");
    await updateMod("task-all", mockGameDir(), MOCK_MOD_INSTANCE, "AANobbMI-0.5.3.jar", "sodium-060", 0);
    expect(events.map((e) => [e.task_id, "step" in e, e.step, e.message])).toEqual([
      ["task-one", false, undefined, "准备将 P7dR8mSH-0.92.2.jar 更新到版本 fapi-0927"],
      ["task-one", false, undefined, "Mod P7dR8mSH-0.92.7.jar 已安装"],
      ["task-all", true, 0, "准备将 AANobbMI-0.5.3.jar 更新到版本 sodium-060"],
      ["task-all", true, 0, "Mod AANobbMI-0.6.0.jar 已安装"],
    ]);
    expect(await failure(updateMod("task-bad", mockGameDir(), MOCK_MOD_INSTANCE, "P7dR8mSH-0.92.7.jar", "fapi-0927", -1))).toMatchObject({
      code: "unknown",
      message: "invalid args `step` for command `update_mod`: expected u32",
    });
  });

  it("来源不明的文件不能更新；被占用时报 mod_file_busy", async () => {
    const unknown = await failure(updateMod("task-u5", mockGameDir(), MOCK_MOD_INSTANCE, "handmade-1.0.jar", "x"));
    expect(unknown.detail).toEqual({ causes: ["handmade-1.0.jar 没有平台来源记录，无法自动更新。请先检查更新以识别此文件"] });
    setMockModFileBusy(MOCK_MOD_INSTANCE, "AANobbMI-0.5.3.jar", true);
    expect(await failure(updateMod("task-u6", mockGameDir(), MOCK_MOD_INSTANCE, "AANobbMI-0.5.3.jar", "sodium-060"))).toMatchObject({ code: "mod_file_busy" });
  });
});

describe("批量启停", () => {
  const SODIUM = "AANobbMI-0.5.3.jar";
  const FABRIC_API = "P7dR8mSH-0.92.2.jar";
  const HANDMADE = "handmade-1.0.jar";
  const states = async () => (await listMods(MOCK_MOD_INSTANCE)).map((m) => [m.file_name, m.enabled]);

  it("三个文件其中一个被占用：其余两个照常停用，被占用的那项报 mod_file_busy 且文件不动，结果顺序同入参", async () => {
    setMockModFileBusy(MOCK_MOD_INSTANCE, FABRIC_API, true);
    const results = await setModsEnabled(MOCK_MOD_INSTANCE, [SODIUM, FABRIC_API, HANDMADE], false);

    expect(results.map((r) => [r.status, r.file_name])).toEqual([
      ["ok", SODIUM],
      ["error", FABRIC_API],
      ["ok", HANDMADE],
    ]);
    const [first, busy, third] = results;
    if (first.status !== "ok" || busy.status !== "error" || third.status !== "ok") throw new Error("结果的状态与断言不符");
    expect(first.path).toBe(`D:\\Games\\Launcher\\.minecraft\\versions\\${MOCK_MOD_INSTANCE}\\mods\\${SODIUM}.disabled`);
    expect(third.path).toBe(`D:\\Games\\Launcher\\.minecraft\\versions\\${MOCK_MOD_INSTANCE}\\mods\\${HANDMADE}.disabled`);
    expect(busy.error.code).toBe("mod_file_busy");
    expect(busy.error.detail).toEqual({ path: `D:\\Games\\Launcher\\.minecraft\\versions\\${MOCK_MOD_INSTANCE}\\mods\\${FABRIC_API}` });
    expect(await states()).toEqual([
      [`${SODIUM}.disabled`, false],
      [FABRIC_API, true],
      ["gvQqBUqZ-0.11.2.jar.disabled", false],
      [`${HANDMADE}.disabled`, false],
    ]);
  });

  it("已是目标状态的原样返回；名字不合法、文件不在的那一项各自报错，不影响别的文件", async () => {
    const results = await setModsEnabled(MOCK_MOD_INSTANCE, ["gvQqBUqZ-0.11.2.jar.disabled", HANDMADE, "config.toml", "ghost.jar.disabled"], true);
    expect(results.map((r) => (r.status === "ok" ? ["ok", r.path.split("\\").pop()] : ["error", r.error.code]))).toEqual([
      ["ok", "gvQqBUqZ-0.11.2.jar"],
      ["ok", HANDMADE],
      ["error", "io"],
      ["error", "mod_platform_failed"],
    ]);
    const invalid = results[2];
    if (invalid.status !== "error") throw new Error("非模组文件名应当报错");
    expect(invalid.error.detail).toEqual({ causes: ["config.toml 不是 mods 目录里的 Mod 文件名"] });
    expect(await states()).toEqual([
      [SODIUM, true],
      [FABRIC_API, true],
      ["gvQqBUqZ-0.11.2.jar", true],
      [HANDMADE, true],
    ]);
  });

  it("停用的目标名已被同名副本占着：那一项报 mod_state_conflict，正文与后端原文相同，两份文件都不动", async () => {
    mockInstance(MOCK_MOD_INSTANCE).files.push({ file_name: `${SODIUM}.disabled`, size: 1, modified_ms: 0, metadata: null });
    const [conflict] = await setModsEnabled(MOCK_MOD_INSTANCE, [SODIUM], false);
    if (conflict.status !== "error") throw new Error("目标文件已存在时应当报错");
    expect(conflict.error).toMatchObject({
      code: "mod_state_conflict",
      message: `Mod 启用状态切换失败：目标文件已存在 D:\\Games\\Launcher\\.minecraft\\versions\\${MOCK_MOD_INSTANCE}\\mods\\${SODIUM}.disabled`,
    });
    expect((await states()).filter(([name]) => String(name).startsWith(SODIUM))).toEqual([
      [SODIUM, true],
      [`${SODIUM}.disabled`, false],
    ]);
  });

  it("参数非法整次拒绝、一个文件都不动；实例在补全时整次以 instance_busy 拒绝", async () => {
    expect(await failure(setModsEnabled(MOCK_MOD_INSTANCE, [], false))).toMatchObject({ code: "invalid_argument", message: "file_names 不能为空" });
    expect(await failure(setModsEnabled(MOCK_MOD_INSTANCE, [SODIUM, " "], false))).toMatchObject({ code: "invalid_argument", message: "file_names 中有空文件名" });
    expect(await failure(setModsEnabled(MOCK_MOD_INSTANCE, [SODIUM, HANDMADE, SODIUM], false))).toMatchObject({
      code: "invalid_argument",
      message: `file_names 中有重复的 ${SODIUM}`,
    });
    const repairing = acquireMockInstance(MOCK_MOD_INSTANCE, "repairing");
    try {
      expect(await failure(setModsEnabled(MOCK_MOD_INSTANCE, [SODIUM], false))).toMatchObject({ code: "instance_busy", detail: { activity: "repairing" } });
    } finally {
      repairing.release();
    }
    expect((await states()).filter(([, enabled]) => !enabled)).toEqual([["gvQqBUqZ-0.11.2.jar.disabled", false]]);
  });
});

describe("忽略与锁定更新", () => {
  const SODIUM = "AANobbMI-0.5.3.jar";
  const updatable = async () => (await checkUpdates(MOCK_MOD_INSTANCE)).candidates.map((c) => [c.file_name, c.latest.version_id]);
  const holdOf = async (fileName: string) => (await listMods(MOCK_MOD_INSTANCE)).find((m) => m.file_name === fileName)?.source?.update_hold;

  it("忽略后检查更新不再含这一项，列表出参带上设置；恢复后重新出现", async () => {
    expect(await updatable()).toEqual([
      [SODIUM, "sodium-060"],
      ["P7dR8mSH-0.92.2.jar", "fapi-0927"],
    ]);
    await setModUpdateHold(MOCK_MOD_INSTANCE, SODIUM, { kind: "ignored" });
    expect(await holdOf(SODIUM)).toEqual({ kind: "ignored" });
    expect(await updatable()).toEqual([["P7dR8mSH-0.92.2.jar", "fapi-0927"]]);

    await setModUpdateHold(MOCK_MOD_INSTANCE, SODIUM, null);
    expect(await holdOf(SODIUM)).toBeNull();
    expect(await updatable()).toEqual([
      [SODIUM, "sodium-060"],
      ["P7dR8mSH-0.92.2.jar", "fapi-0927"],
    ]);
  });

  it("不带 hold 键与后端的 Option 缺省一样，按恢复检查处理", async () => {
    await setModUpdateHold(MOCK_MOD_INSTANCE, SODIUM, { kind: "ignored" });
    await invoke("set_mod_update_hold", { versionId: MOCK_MOD_INSTANCE, fileName: SODIUM });
    expect(await holdOf(SODIUM)).toBeNull();
    expect((await updatable()).map(([file]) => file)).toContain(SODIUM);
  });

  it("锁定版本是上限：锁在当前版本不报更新，锁在较新的版本报到它为止，锁的版本不在列表里不报", async () => {
    const pin = (version_id: string): UpdateHold => ({ kind: "pinned", version_id });
    await setModUpdateHold(MOCK_MOD_INSTANCE, SODIUM, pin("sodium-053"));
    expect(await updatable()).toEqual([["P7dR8mSH-0.92.2.jar", "fapi-0927"]]);
    await setModUpdateHold(MOCK_MOD_INSTANCE, SODIUM, pin("sodium-060"));
    expect(await updatable()).toEqual([
      [SODIUM, "sodium-060"],
      ["P7dR8mSH-0.92.2.jar", "fapi-0927"],
    ]);
    // sodium-121 只支持 1.21.1，不在这个实例能用的版本里
    await setModUpdateHold(MOCK_MOD_INSTANCE, SODIUM, pin("sodium-121"));
    expect(await updatable()).toEqual([["P7dR8mSH-0.92.2.jar", "fapi-0927"]]);
  });

  it("更新后新文件沿用装进实例的时刻与更新检查设置；禁用态文件名也能设置", async () => {
    await setModUpdateHold(MOCK_MOD_INSTANCE, SODIUM, { kind: "pinned", version_id: "sodium-060" });
    await updateMod("task-hold", mockGameDir(), MOCK_MOD_INSTANCE, SODIUM, "sodium-060");
    const updated = (await listMods(MOCK_MOD_INSTANCE)).find((m) => m.file_name === "AANobbMI-0.6.0.jar");
    expect(updated?.source).toMatchObject({ version_id: "sodium-060", installed_at: 1_788_220_800, update_hold: { kind: "pinned", version_id: "sodium-060" } });

    await setModUpdateHold(MOCK_MOD_INSTANCE, "gvQqBUqZ-0.11.2.jar.disabled", { kind: "ignored" });
    expect(await holdOf("gvQqBUqZ-0.11.2.jar.disabled")).toEqual({ kind: "ignored" });
  });

  it("新装的 Mod 装进实例的时刻是落位那一刻，设置为空", async () => {
    const before = Math.floor(Date.now() / 1000);
    await installMod("t-fresh", mockGameDir(), "1.21.1-Fabric", "modrinth", "YL57xq9U", "iris-181");
    const after = Math.floor(Date.now() / 1000);
    const iris = (await listMods("1.21.1-Fabric")).find((m) => m.source?.project_id === "YL57xq9U");
    if (iris === undefined || iris.source === null) throw new Error("Iris 没装上");
    expect(iris.source.installed_at).toBeGreaterThanOrEqual(before);
    expect(iris.source.installed_at).toBeLessThanOrEqual(after);
    expect(iris.source.update_hold).toBeNull();
  });

  it("参数与对象如实报错：空名、认不出的设置、空的锁定版本、没有来源、文件不在", async () => {
    expect(await failure(setModUpdateHold(MOCK_MOD_INSTANCE, " ", null))).toMatchObject({ code: "invalid_argument", message: "file_name 不能为空" });
    const frozen = { kind: "frozen" } as unknown as UpdateHold;
    expect(await failure(setModUpdateHold(MOCK_MOD_INSTANCE, SODIUM, frozen))).toMatchObject({ code: "invalid_argument", message: '未知的更新设置 {"kind":"frozen"}' });
    expect(await failure(setModUpdateHold(MOCK_MOD_INSTANCE, SODIUM, { kind: "pinned", version_id: "  " }))).toMatchObject({
      code: "invalid_argument",
      message: "hold.version_id 不能为空",
    });
    const local = await failure(setModUpdateHold(MOCK_MOD_INSTANCE, "handmade-1.0.jar", { kind: "ignored" }));
    expect(local).toMatchObject({ code: "io", detail: { causes: ["handmade-1.0.jar 没有平台来源记录，无法设置更新检查"] } });
    const gone = await failure(setModUpdateHold(MOCK_MOD_INSTANCE, "ghost.jar", { kind: "ignored" }));
    expect(gone).toMatchObject({ code: "io", detail: { causes: ["mods 目录里没有 ghost.jar，可能已被移除"] } });
    expect(await holdOf(SODIUM)).toBeNull();
  });
});

describe("更新候选按发布通道过滤", () => {
  const sodium = async () => (await checkUpdates(MOCK_MOD_INSTANCE)).candidates.find((c) => c.file_name === "AANobbMI-0.5.3.jar");

  it("当前是正式版、候选只有测试版：不报", async () => {
    setMockVersionChannel("modrinth", "sodium-060", "beta");
    expect(await sodium()).toBeUndefined();
  });

  it("当前是测试版：同为测试版的更新照报，预览版不报", async () => {
    setMockVersionChannel("modrinth", "sodium-053", "beta");
    setMockVersionChannel("modrinth", "sodium-060", "beta");
    const found = await sodium();
    expect(found?.latest).toMatchObject({ version_id: "sodium-060", release_channel: "beta" });
    setMockVersionChannel("modrinth", "sodium-060", "alpha");
    expect(await sodium()).toBeUndefined();
  });

  it("当前是预览版：正式版也报", async () => {
    setMockVersionChannel("modrinth", "sodium-053", "alpha");
    expect((await sodium())?.latest).toMatchObject({ version_id: "sodium-060", release_channel: "release" });
  });
});

describe("更新日志", () => {
  const SODIUM = "AANobbMI-0.5.3.jar";

  it("Modrinth 的版本给 Markdown：没登记时是固定的合成内容，登记了给原文，空白算没写", async () => {
    expect(await modUpdateChangelog(MOCK_MOD_INSTANCE, SODIUM, "sodium-060")).toEqual({
      version_id: "sodium-060",
      format: "markdown",
      body: "## 0.6.0\n\n- 修复与新版加载器的兼容问题\n- 降低区块加载时的内存占用\n",
    });
    setMockChangelog("modrinth", "sodium-060", "- 修好了夜视闪烁");
    expect(await modUpdateChangelog(MOCK_MOD_INSTANCE, SODIUM, "sodium-060")).toEqual({ version_id: "sodium-060", format: "markdown", body: "- 修好了夜视闪烁" });
    setMockChangelog("modrinth", "sodium-060", " \n ");
    expect((await modUpdateChangelog(MOCK_MOD_INSTANCE, SODIUM, "sodium-060")).body).toBeNull();
    setMockChangelog("modrinth", "sodium-060", null);
    expect((await modUpdateChangelog(MOCK_MOD_INSTANCE, SODIUM, "sodium-060")).body).toBeNull();
  });

  it("CurseForge 的文件给 HTML；补全进行中照样能读（只读，不占实例）", async () => {
    await installMod("t-cf", mockGameDir(), MOCK_MOD_INSTANCE, "curseforge", "394468", "4957843");
    const repairing = acquireMockInstance(MOCK_MOD_INSTANCE, "repairing");
    try {
      expect(await modUpdateChangelog(MOCK_MOD_INSTANCE, "394468-0.5.3.jar", "4957843")).toEqual({
        version_id: "4957843",
        format: "html",
        body: "<p>0.5.3 更新内容</p><ul><li>修复与新版加载器的兼容问题</li><li>降低区块加载时的内存占用</li></ul>",
      });
      setMockChangelog("curseforge", "4957843", "<p>Fixed crash</p>");
      expect((await modUpdateChangelog(MOCK_MOD_INSTANCE, "394468-0.5.3.jar", "4957843")).body).toBe("<p>Fixed crash</p>");
    } finally {
      repairing.release();
    }
  });

  it("没有来源记录报 io，平台上没有的版本报 mod_version_not_found 并带上平台、工程与版本", async () => {
    expect(await failure(modUpdateChangelog(MOCK_MOD_INSTANCE, "handmade-1.0.jar", "x"))).toMatchObject({
      code: "io",
      detail: { causes: ["handmade-1.0.jar 没有平台来源记录，无法获取更新日志"] },
    });
    expect(await failure(modUpdateChangelog(MOCK_MOD_INSTANCE, SODIUM, "nope"))).toMatchObject({
      code: "mod_version_not_found",
      detail: { platform: "Modrinth", project_id: "AANobbMI", version_id: "nope" },
    });
    expect(await failure(modUpdateChangelog(MOCK_MOD_INSTANCE, SODIUM, ""))).toMatchObject({ code: "invalid_argument", message: "mod_version_id 不能为空" });
    expect(await failure(modUpdateChangelog("ghost", SODIUM, "sodium-060"))).toMatchObject({ code: "version_not_installed" });
  });
});

describe("下载页：版本列表、落位矩阵与安装计划", () => {
  it("版本列表按发布时间倒序，缺元数据的维度放行；非法入参与未知工程如实报错", async () => {
    const all = await versionsOf("modrinth", "AANobbMI", [], []);
    expect(all.map((v) => v.version_id)).toEqual(["sodium-121", "sodium-060", "sodium-053"]);
    const filtered = await versionsOf("modrinth", "AANobbMI", ["1.20.1"], ["fabric"]);
    expect(filtered.map((v) => v.version_id)).toEqual(["sodium-060", "sodium-053"]);
    // Mod Menu 的版本没标加载器：缺失不是证据，照样列出。
    expect(await versionsOf("modrinth", "mOgUt4GM", ["1.20.1"], ["forge"])).toHaveLength(1);
    expect(await failure(versionsOf("modrinth", "AANobbMI", [], ["optifine" as never]))).toMatchObject({ code: "invalid_argument" });
    expect(await failure(versionsOf("curseforge", "AANobbMI", [], []))).toMatchObject({ code: "mod_platform_failed" });
  });

  it("版本列表的出参带 truncated：不过滤的列表翻不完时为 true，带过滤的照常为 false", async () => {
    expect(await modVersionList("modrinth", "AANobbMI", [], [], null)).toEqual({
      versions: await versionsOf("modrinth", "AANobbMI", [], []),
      truncated: false,
    });
    setMockVersionListTruncated("modrinth", "AANobbMI", true);
    const truncated = await modVersionList("modrinth", "AANobbMI", [], [], null);
    expect(truncated.truncated).toBe(true);
    expect(truncated.versions.map((v) => v.version_id)).toEqual(["sodium-121", "sodium-060", "sodium-053"]);
    expect((await modVersionList("modrinth", "AANobbMI", ["1.20.1"], [], null)).truncated).toBe(false);
    expect((await modVersionList("modrinth", "mOgUt4GM", [], [], null)).truncated).toBe(false);
  });

  it("矩阵四态按档位排序，不兼容带原因，已装带出已装版本", async () => {
    const matrix = await matchInstances("modrinth", "AANobbMI", "mod", null);
    // 矩阵覆盖实例 mock 里全部可用的实例（损坏的「没装完」不在其中）。
    expect(matrix.map((m) => [m.version_id, m.state])).toEqual([
      ["1.21.1-Fabric", "compatible"],
      ["樱花生存", "compatible"],
      ["1.20.1-Fabric", "installed"],
      ["1.20.1-Forge", "incompatible"],
      ["1.21", "incompatible"],
      ["1.21.1", "incompatible"],
      ["RLCraft", "incompatible"],
    ]);
    expect(matrix[0].best_version?.version_id).toBe("sodium-121");
    expect(matrix[2].installed).toEqual({ file_name: "AANobbMI-0.5.3.jar", version_id: "sodium-053", version_number: "0.5.3", world: null });
    expect(matrix[2].best_version?.version_id).toBe("sodium-060");
    expect(matrix[3].compatibility).toEqual({ kind: "mismatch", reason: { kind: "loader_mismatch", needed: ["fabric", "neoforge"], installed: ["forge"] } });
    expect(matrix[4].compatibility).toEqual({ kind: "mismatch", reason: { kind: "no_mod_loader" } });
    expect(matrix[4].best_version).toBeNull();
    expect(matrix[6].compatibility).toEqual({ kind: "mismatch", reason: { kind: "loader_mismatch", needed: ["fabric", "neoforge"], installed: ["forge"] } });

    // 1.20.1 的 Fabric 实例只认 1.20.1 的版本：只有 1.21.1 版本的工程判为不支持这个 MC 版本
    const create = await matchInstances("modrinth", "LNytGWDc", "mod", "create-604");
    expect(create.find((m) => m.version_id === "1.21.1-Fabric")?.compatibility).toEqual({ kind: "mismatch", reason: { kind: "loader_mismatch", needed: ["neoforge"], installed: ["fabric"] } });
    const lithium = await matchInstances("modrinth", "gvQqBUqZ", "mod", "lith-0143");
    expect(lithium.find((m) => m.version_id === "1.20.1-Fabric")?.compatibility).toEqual({ kind: "mismatch", reason: { kind: "game_version_mismatch", mc_version: "1.20.1" } });

    // 指定版本：整个矩阵只按它判。
    const pinned = await matchInstances("modrinth", "mOgUt4GM", "mod", "mm-7");
    expect(pinned.map((m) => [m.version_id, m.state, m.compatibility.kind])).toEqual([
      ["1.20.1-Fabric", "maybe", "unknown"],
      ["1.20.1-Forge", "maybe", "unknown"],
      ["1.21", "incompatible", "mismatch"],
      ["1.21.1", "incompatible", "mismatch"],
      ["1.21.1-Fabric", "incompatible", "mismatch"],
      ["RLCraft", "incompatible", "mismatch"],
      ["樱花生存", "incompatible", "mismatch"],
    ]);
    expect(pinned[2].compatibility).toEqual({ kind: "mismatch", reason: { kind: "game_version_mismatch", mc_version: "1.21" } });
  });

  it("计划列出必需前置并跳过已装的；找不到适配版本的前置进跳过说明", async () => {
    const plan = await planInstall(MOCK_MOD_INSTANCE, "modrinth", "AANobbMI", "sodium-060", []);
    expect(plan.items.map((i) => [i.version.version_id, i.required_by, i.already_satisfied, i.title])).toEqual([
      ["sodium-060", null, false, "Sodium"],
      // 实例里已有 Fabric API（旧版）：沿用，不擅自升级。
      ["fapi-0922", "AANobbMI", true, "Fabric API"],
    ]);
    // 可选前置 Mod Menu 列出来等玩家勾选，不再是一句跳过说明
    expect(plan.optional).toEqual([{ project_id: "mOgUt4GM", title: "Mod Menu", declared_by: "AANobbMI" }]);
    expect(plan.skipped).toEqual([]);

    const forge = await planInstall("1.20.1-Forge", "modrinth", "AANobbMI", "sodium-060", []);
    expect(forge.items).toHaveLength(1);
    expect(forge.skipped).toEqual([{ kind: "no_compatible_version", project: "Fabric API" }]);

    const same = await planInstall(MOCK_MOD_INSTANCE, "modrinth", "gvQqBUqZ", "lith-060", []);
    expect(same.items[0].already_satisfied).toBe(true);
    expect(await failure(planInstall(MOCK_MOD_INSTANCE, "modrinth", "AANobbMI", "nope", []))).toMatchObject({ code: "mod_version_not_found" });
  });

  it("已装的前置在平台上下架后仍算已满足：计划照常列出并标明，装 Mod 继续，不换版本", async () => {
    setMockVersionDelisted("modrinth", "P7dR8mSH", "fapi-0922", true);
    const plan = await planInstall(MOCK_MOD_INSTANCE, "modrinth", "AANobbMI", "sodium-060", []);
    expect(plan.items).toHaveLength(2);
    expect(plan.items[0].delisted).toBeUndefined();
    expect("delisted" in plan.items[0]).toBe(false);
    expect(plan.items[1]).toMatchObject({ title: "Fabric API", required_by: "AANobbMI", already_satisfied: true, delisted: true });
    expect(plan.items[1].version).toMatchObject({
      platform: "modrinth",
      project_id: "P7dR8mSH",
      version_id: "fapi-0922",
      version_number: "0.92.2",
      file_name: "P7dR8mSH-0.92.2.jar",
      file_size: null,
      download_url: null,
      dependencies: [],
    });
    expect(plan.skipped).toEqual([]);

    expect((await installMod("t-delisted", mockGameDir(), MOCK_MOD_INSTANCE, "modrinth", "AANobbMI", "sodium-060")).file_name).toBe("AANobbMI-0.6.0.jar");
    // 只落下主项，下架的 Fabric API 原样留着、卷宗记录不变。
    const mods = await listMods(MOCK_MOD_INSTANCE);
    expect(mods.map((m) => [m.file_name, m.source?.version_id])).toEqual([
      ["AANobbMI-0.6.0.jar", "sodium-060"],
      ["P7dR8mSH-0.92.2.jar", "fapi-0922"],
      ["gvQqBUqZ-0.11.2.jar.disabled", "lith-060"],
      ["handmade-1.0.jar", undefined],
    ]);

    // 平台上还在的时候照旧取平台给的版本信息，不带这个标记。
    setMockVersionDelisted("modrinth", "P7dR8mSH", "fapi-0922", false);
    const listed = await planInstall(MOCK_MOD_INSTANCE, "modrinth", "AANobbMI", "sodium-060", []);
    expect(listed.items[1].delisted).toBeUndefined();
    expect(listed.items[1].version.file_size).not.toBeNull();
  });
});

describe("安装计划里的可选前置", () => {
  const SODIUM = "AANobbMI-0.5.3.jar";
  const MOD_MENU = { project_id: "mOgUt4GM", title: "Mod Menu", declared_by: "AANobbMI" };
  const rows = (plan: { items: PlannedItem[] }) => plan.items.map((i) => [i.version.version_id, i.required_by, i.already_satisfied]);
  const dep = (project_id: string, kind: "required" | "optional"): ModDependency => ({ project_id, version_id: null, kind });

  it("没勾选时列在 optional 里、不进跳过说明，declared_by 是声明它的那一项", async () => {
    // 移走 Sodium 后装 Iris：Sodium 0.6.0 作为必需前置进计划，Mod Menu 是它声明的可选前置
    await removeMod(MOCK_MOD_INSTANCE, SODIUM);
    const plan = await planInstall(MOCK_MOD_INSTANCE, "modrinth", "YL57xq9U", "iris-171", []);
    expect(rows(plan)).toEqual([
      ["iris-171", null, false],
      ["sodium-060", "YL57xq9U", false],
      ["fapi-0922", "AANobbMI", true],
    ]);
    expect(plan.optional).toEqual([MOD_MENU]);
    expect(plan.skipped).toEqual([]);
  });

  it("勾选后与必需前置走同一条解析：进 items、记在声明它的那一项名下，并带出它自己的必需前置", async () => {
    setMockVersionDependencies("modrinth", "mm-7", [dep("uXXizFIs", "required")]);
    const plan = await planInstall(MOCK_MOD_INSTANCE, "modrinth", "AANobbMI", "sodium-060", ["mOgUt4GM"]);
    expect(plan.items.map((i) => [i.version.version_id, i.required_by, i.already_satisfied, i.title])).toEqual([
      ["sodium-060", null, false, "Sodium"],
      ["fapi-0922", "AANobbMI", true, "Fabric API"],
      ["mm-7", "AANobbMI", false, "Mod Menu"],
      ["fc-601", "mOgUt4GM", false, "FerriteCore"],
    ]);
    // 勾选了的仍列在 optional 里，玩家才能取消勾选
    expect(plan.optional).toEqual([MOD_MENU]);
    expect(plan.skipped).toEqual([]);
  });

  it("下一层的可选前置照样列出；上一层取消勾选后，留在集合里的下一层勾选不起作用", async () => {
    setMockVersionDependencies("modrinth", "mm-7", [dep("uXXizFIs", "optional")]);
    const both = await planInstall(MOCK_MOD_INSTANCE, "modrinth", "AANobbMI", "sodium-060", ["mOgUt4GM", "uXXizFIs"]);
    expect(rows(both)).toEqual([
      ["sodium-060", null, false],
      ["fapi-0922", "AANobbMI", true],
      ["mm-7", "AANobbMI", false],
      ["fc-601", "mOgUt4GM", false],
    ]);
    expect(both.optional).toEqual([MOD_MENU, { project_id: "uXXizFIs", title: "FerriteCore", declared_by: "mOgUt4GM" }]);

    const none = await planInstall(MOCK_MOD_INSTANCE, "modrinth", "AANobbMI", "sodium-060", []);
    expect(await planInstall(MOCK_MOD_INSTANCE, "modrinth", "AANobbMI", "sodium-060", ["uXXizFIs", "nope"])).toEqual(none);
    expect(none.optional).toEqual([MOD_MENU]);
  });

  it("实例里已装着的不列出，勾选了也不进计划", async () => {
    await installMod("t-mm", mockGameDir(), MOCK_MOD_INSTANCE, "modrinth", "mOgUt4GM", "mm-7");
    const plan = await planInstall(MOCK_MOD_INSTANCE, "modrinth", "AANobbMI", "sodium-060", []);
    expect(rows(plan)).toEqual([
      ["sodium-060", null, false],
      ["fapi-0922", "AANobbMI", true],
    ]);
    expect(plan.optional).toEqual([]);
    expect(plan.skipped).toEqual([]);
    expect(await planInstall(MOCK_MOD_INSTANCE, "modrinth", "AANobbMI", "sodium-060", ["mOgUt4GM"])).toEqual(plan);
  });

  it("被别处的必需声明带进计划的不列出：先进计划的不列，先列出、后被带进计划的也去掉", async () => {
    // 先进计划：Iris 自己就要 Mod Menu，展开到 Sodium 声明的可选 Mod Menu 时它已在计划里
    await removeMod(MOCK_MOD_INSTANCE, SODIUM);
    setMockVersionDependencies("modrinth", "iris-171", [dep("AANobbMI", "required"), dep("mOgUt4GM", "required")]);
    const iris = await planInstall(MOCK_MOD_INSTANCE, "modrinth", "YL57xq9U", "iris-171", []);
    expect(rows(iris)).toEqual([
      ["iris-171", null, false],
      ["sodium-060", "YL57xq9U", false],
      ["fapi-0922", "AANobbMI", true],
      ["mm-7", "YL57xq9U", false],
    ]);
    expect(iris.optional).toEqual([]);

    // 后进计划：Sodium 先声明可选的 Mod Menu，之后展开的 Fabric API 把它当必需前置带进来
    setMockVersionDependencies("modrinth", "fapi-0922", [dep("mOgUt4GM", "required")]);
    const sodium = await planInstall(MOCK_MOD_INSTANCE, "modrinth", "AANobbMI", "sodium-060", []);
    expect(rows(sodium)).toEqual([
      ["sodium-060", null, false],
      ["fapi-0922", "AANobbMI", true],
      ["mm-7", "P7dR8mSH", false],
    ]);
    expect(sodium.optional).toEqual([]);
    expect(sodium.skipped).toEqual([]);
  });

  it("勾选了却没有适配版本：说明照必需前置的写法进 skipped，它仍留在 optional 里", async () => {
    const bare = await planInstall("1.21", "modrinth", "AANobbMI", "sodium-060", []);
    expect(bare.skipped).toEqual([{ kind: "no_compatible_version", project: "Fabric API" }]);
    const picked = await planInstall("1.21", "modrinth", "AANobbMI", "sodium-060", ["mOgUt4GM"]);
    expect(rows(picked)).toEqual([["sodium-060", null, false]]);
    expect(picked.skipped).toEqual([{ kind: "no_compatible_version", project: "Fabric API" }, { kind: "no_compatible_version", project: "Mod Menu" }]);
    expect(picked.optional).toEqual([MOD_MENU]);
  });

  it("optional 缺失或不是字符串数组时与真机一样报参数反序列化错误", async () => {
    const args = { versionId: MOCK_MOD_INSTANCE, platform: "modrinth", projectId: "AANobbMI", modVersionId: "sodium-060" };
    const message = "invalid args `optional` for command `plan_install`: expected a sequence of strings";
    expect(await failure(invoke("plan_install", args))).toMatchObject({ code: "unknown", message });
    expect(await failure(invoke("plan_install", { ...args, optional: [1] }))).toMatchObject({ code: "unknown", message });
  });
});

describe("开局 Mod", () => {
  const ids = (list: { project_id: string }[]) => list.map((m) => m.project_id);

  it("1.21.1 Fabric：开局表五项全可装，按表的顺序、API 在前，每项挑出与实例完全匹配的版本", async () => {
    const result = await starterMods("fabric", "1.21.1");
    expect(result.loader).toBe("fabric");
    expect(result.mc_version).toBe("1.21.1");
    expect(result.available.map((m) => [m.group, m.project_id, m.name, m.version.version_id])).toEqual([
      ["api", "P7dR8mSH", "Fabric API", "fapi-0115"],
      ["performance", "AANobbMI", "Sodium", "sodium-121"],
      ["performance", "gvQqBUqZ", "Lithium", "lith-0143"],
      ["performance", "uXXizFIs", "FerriteCore", "fc-702-fabric"],
      ["performance", "nmDcB62a", "ModernFix", "mfix-5194-fabric"],
    ]);
    expect(result.missing).toEqual([]);
  });

  it("1.21.1 Quilt：只认标了 quilt 的版本，只有 Lithium 可装，其余按表的顺序进缺项", async () => {
    const result = await starterMods("quilt", "1.21.1");
    expect(ids(result.available)).toEqual(["gvQqBUqZ"]);
    expect(result.missing.map((m) => [m.group, m.project_id, m.name, m.reason])).toEqual([
      ["api", "qvIfYCYJ", "QFAPI", "no_version"],
      ["performance", "AANobbMI", "Sodium", "no_version"],
      ["performance", "uXXizFIs", "FerriteCore", "no_version"],
    ]);
  });

  it("NeoForge 四项都有 neoforge 版本；Forge 的两项 1.21.1 都缺；只有测试通道的版本也照样挑出", async () => {
    const neo = await starterMods("neoforge", "1.21.1");
    expect(neo.available.map((m) => m.version.version_id)).toEqual(["sodium-121", "lith-0143", "fc-702-neoforge", "mfix-5194-neoforge"]);
    expect(neo.available.every((m) => m.group === "performance")).toBe(true);

    const forge = await starterMods("forge", "1.21.1");
    expect(forge.available).toEqual([]);
    expect(forge.missing.map((m) => [m.project_id, m.reason])).toEqual([
      ["uXXizFIs", "no_version"],
      ["nmDcB62a", "no_version"],
    ]);
    expect(ids((await starterMods("forge", "1.20.1")).available)).toEqual(["uXXizFIs", "nmDcB62a"]);

    // QFAPI 在 1.21 上只发了内测版：没有更好的通道时取它，不当成缺项
    const qfapi = (await starterMods("quilt", "1.21")).available.find((m) => m.project_id === "qvIfYCYJ");
    expect(qfapi?.version).toMatchObject({ version_id: "qsl-1100", release_channel: "alpha" });
  });

  it("游戏版本去掉首尾空白后再查；LiteLoader、未知加载器与空版本号的 invalid_argument 带上契约里的 detail", async () => {
    expect((await starterMods("fabric", " 1.21.1 ")).mc_version).toBe("1.21.1");
    const lite = await failure(starterMods("liteloader" as never, "1.21.1"));
    expect([lite.code, lite.detail]).toEqual(["invalid_argument", { field: "loader", reason: "unsupported" }]);
    const unknown = await failure(starterMods("rift" as never, "1.21.1"));
    expect([unknown.code, unknown.detail]).toEqual(["invalid_argument", { field: "loader", reason: "unknown" }]);
    for (const blank of ["", "   "]) {
      const empty = await failure(starterMods("fabric", blank));
      expect([empty.code, empty.detail]).toEqual(["invalid_argument", { field: "mc_version", reason: "empty" }]);
    }
  });
});

describe("依赖体检", () => {
  const SODIUM = "AANobbMI-0.5.3.jar";
  const FABRIC_API = "P7dR8mSH-0.92.2.jar";

  it("种子实例没有问题：节点与 list_mods 同序，Sodium 以 Fabric API 为前置，卷宗带入的 Fabric API 不是孤儿", async () => {
    const report = await modDependencyReport(MOCK_MOD_INSTANCE);
    expect(report.nodes.map((n) => n.file_name)).toEqual((await listMods(MOCK_MOD_INSTANCE)).map((m) => m.file_name));
    expect(report.issues).toEqual([]);
    expect(report.orphans).toEqual([]);
    expect(report.nodes.find((n) => n.file_name === SODIUM)).toEqual({
      file_name: SODIUM,
      enabled: true,
      mod_id: "sodium",
      requires: [FABRIC_API],
      required_by: [],
      dependency_of: null,
    });
    expect(report.nodes.find((n) => n.file_name === FABRIC_API)).toMatchObject({ required_by: [SODIUM], dependency_of: "AANobbMI" });
  });

  it("前置被移除时报缺并点名要求方；停用时一并给出停用的文件，关系图仍连着它", async () => {
    await setModEnabled(MOCK_MOD_INSTANCE, FABRIC_API, false);
    const parked = await modDependencyReport(MOCK_MOD_INSTANCE);
    expect(parked.issues).toEqual([{ kind: "missing", id: "fabric-api", required_by: [SODIUM], disabled_providers: [`${FABRIC_API}.disabled`] }]);
    expect(parked.nodes.find((n) => n.file_name === SODIUM)?.requires).toEqual([`${FABRIC_API}.disabled`]);

    await removeMod(MOCK_MOD_INSTANCE, `${FABRIC_API}.disabled`);
    const gone = await modDependencyReport(MOCK_MOD_INSTANCE);
    expect(gone.issues).toEqual([{ kind: "missing", id: "fabric-api", required_by: [SODIUM], disabled_providers: [] }]);
  });

  it("停用的要求方不报缺前置", async () => {
    await setModEnabled(MOCK_MOD_INSTANCE, SODIUM, false);
    await removeMod(MOCK_MOD_INSTANCE, FABRIC_API);
    expect((await modDependencyReport(MOCK_MOD_INSTANCE)).issues).toEqual([]);
  });

  it("要求方移除后，卷宗带入的前置成为孤儿", async () => {
    await removeMod(MOCK_MOD_INSTANCE, SODIUM);
    const report = await modDependencyReport(MOCK_MOD_INSTANCE);
    expect(report.orphans).toEqual([FABRIC_API]);
    expect(report.issues).toEqual([]);
  });

  it("同一个 mod id 两个已启用的文件报重复，其中一个停用就不报；平台 id 不算", async () => {
    const jar = (fileName: string, modId: string) => ({
      file_name: fileName,
      size: 1,
      modified_ms: 0,
      metadata: { mod_id: modId, name: null, version: "1.0.0", description: null, authors: [], depends: ["fabricloader"], minecraft_version: null, icon: null, loader: "fabric" as const, format: "fabric" as const },
    });
    mockInstance(MOCK_MOD_INSTANCE).files.push(jar("sodium-0.5.8.jar", "Sodium"), jar("mixinextras-a.jar", "mixinextras"), jar("mixinextras-b.jar", "mixinextras"));

    expect((await modDependencyReport(MOCK_MOD_INSTANCE)).issues).toEqual([{ kind: "duplicate", id: "sodium", files: [SODIUM, "sodium-0.5.8.jar"] }]);

    await setModEnabled(MOCK_MOD_INSTANCE, "sodium-0.5.8.jar", false);
    expect((await modDependencyReport(MOCK_MOD_INSTANCE)).issues).toEqual([]);
  });

  it("未安装的实例报 version_not_installed", async () => {
    expect(await failure(modDependencyReport("ghost"))).toMatchObject({ code: "version_not_installed" });
  });
});

describe("补装计划", () => {
  const SODIUM = "AANobbMI-0.5.3.jar";
  const FABRIC_API = "P7dR8mSH-0.92.2.jar";
  const LITHIUM = "gvQqBUqZ-0.11.2.jar";
  const metadataOf = (fileName: string) => {
    const file = mockInstance(MOCK_MOD_INSTANCE).files.find((f) => f.file_name === fileName);
    if (file === undefined || file.metadata === null) throw new Error(`种子里没有 ${fileName} 的元数据`);
    return file.metadata;
  };

  it("没有缺前置时计划为空", async () => {
    expect(await planDependencyRepair(MOCK_MOD_INSTANCE)).toEqual({ targets: [], items: [], skipped: [], unresolved: [] });
  });

  it("前置被移除：按要求方当前版本重跑安装计划，只给缺的前置，主项不进 items", async () => {
    await removeMod(MOCK_MOD_INSTANCE, FABRIC_API);
    const plan = await planDependencyRepair(MOCK_MOD_INSTANCE);
    expect(plan.targets).toEqual([
      { platform: "modrinth", project_id: "AANobbMI", version_id: "sodium-053", file_name: SODIUM, title: "Sodium", download_bytes: 2_097_152 },
    ]);
    expect(plan.items.map((i) => [i.version.project_id, i.version.version_id, i.required_by, i.already_satisfied])).toEqual([["P7dR8mSH", "fapi-0927", "AANobbMI", false]]);
    expect(plan.skipped).toEqual([]);
    expect(plan.unresolved).toEqual([]);
  });

  it("前置只是停用了：不进计划，该做的是启用它", async () => {
    await setModEnabled(MOCK_MOD_INSTANCE, FABRIC_API, false);
    expect(await planDependencyRepair(MOCK_MOD_INSTANCE)).toEqual({ targets: [], items: [], skipped: [], unresolved: [] });
  });

  it("装不了的按 id 与原因合成一条：本地文件进 local_dependent，平台版本没声明进 not_declared", async () => {
    metadataOf("handmade-1.0.jar").depends.push("cloth-config");
    await setModEnabled(MOCK_MOD_INSTANCE, `${LITHIUM}.disabled`, true);
    metadataOf(LITHIUM).depends.push("cloth-config");
    const plan = await planDependencyRepair(MOCK_MOD_INSTANCE);
    expect(plan.targets).toEqual([]);
    expect(plan.unresolved).toEqual([
      { id: "cloth-config", required_by: ["handmade-1.0.jar"], reason: "local_dependent" },
      { id: "cloth-config", required_by: [LITHIUM], reason: "not_declared" },
    ]);
  });

  it("要求方当前版本在平台上已下架进 version_gone", async () => {
    await removeMod(MOCK_MOD_INSTANCE, FABRIC_API);
    setMockVersionDelisted("modrinth", "AANobbMI", "sodium-053", true);
    expect(await planDependencyRepair(MOCK_MOD_INSTANCE)).toEqual({
      targets: [],
      items: [],
      skipped: [],
      unresolved: [{ id: "fabric-api", required_by: [SODIUM], reason: "version_gone" }],
    });
  });

  it("未安装的实例报 version_not_installed", async () => {
    expect(await failure(planDependencyRepair("ghost"))).toMatchObject({ code: "version_not_installed" });
  });
});
