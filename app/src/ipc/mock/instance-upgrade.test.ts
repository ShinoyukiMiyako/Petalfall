// 假后端的「升级游戏版本」：预检的逐个 Mod 结论与拦截项、执行的参数校验、互斥、步骤与盘面、失败与取消的退回，以及回滚升级。
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { getUpgradeRecord, previewInstanceUpgrade, revertInstanceUpgrade, upgradeInstance, type MigrationChoiceArg, type UpgradeOutcomeDto, type UpgradeTargetArg } from "../clone-upgrade";
import { installMod } from "../discover";
import { IpcError } from "../errors";
import { listHistory, rollback } from "../history";
import { deleteInstance, getInstanceSettings, listInstanceContent, listInstances, listWorldBackups, renameInstance, type LoaderChoice } from "../instances";
import { addLocalMods, listMods, removeMod, setModEnabled, updateMod } from "../mods";
import { CORE_EVENT } from "../tasks";
import { resetMocks } from ".";
import { clearMockEventListeners, subscribeMockEvent } from "./events";
import { mockGameDir } from "./handlers/config";
import { setMockMigrationLookupFailure } from "./handlers/instance-upgrade";
import { acquireMockInstance, addMockInstance, addMockWorld, MOCK_INSTALL_STEPS, MOCK_STEP_MS, setMockInstanceVersion, setMockIsolation } from "./handlers/instances";
import { handlers as taskHandlers } from "./handlers/tasks";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

const MB = 1_048_576;
const T0 = 1_720_000_000_000;
/** 种子里装着 Fabric 0.15.11 与几个 Modrinth 来源 Mod 的隔离实例。 */
const FABRIC = "1.20.1-Fabric";
const FABRIC_FROM = { mc_version: "1.20.1", loader: "fabric", loader_version: "0.15.11", optifine: null } as const;
const FABRIC_MODS = ["AANobbMI-0.5.3.jar", "P7dR8mSH-0.92.2.jar", "gvQqBUqZ-0.11.2.jar.disabled", "handmade-1.0.jar"];
const TO_FABRIC_1_21_1: UpgradeTargetArg = { mc_version: "1.21.1", loader: "fabric", loader_version: null };
/** 一段假进度推完要的时间。 */
const PROGRESS_MS = MOCK_STEP_MS * MOCK_INSTALL_STEPS;

beforeEach(() => {
  resetMocks();
  clearMockEventListeners();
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

async function fileNames(id: string): Promise<string[]> {
  return (await listMods(id)).map((m) => m.file_name);
}

async function listed(id: string): Promise<{ mc_version: string | null; loaders: unknown; activity: unknown }> {
  const found = (await listInstances()).find((i) => i.id === id);
  if (found === undefined) throw new Error(`实例列表里没有 ${id}`);
  return { mc_version: found.mc_version, loaders: found.loaders, activity: found.activity };
}

/** 记下一个任务的步骤事件。 */
function recordPhases(taskId: string): { plan: string[]; index: number }[] {
  const phases: { plan: string[]; index: number }[] = [];
  subscribeMockEvent(CORE_EVENT, (raw) => {
    const e = raw as { kind: string; task_id: string; plan?: string[]; index?: number };
    if (e.task_id === taskId && e.kind === "phase" && e.plan !== undefined && e.index !== undefined) phases.push({ plan: e.plan, index: e.index });
  });
  return phases;
}

/**
 * 在 FABRIC 上升级到 1.21.1 Fabric（推荐版），把假时钟推到它做完：默认更新 Sodium 与 Fabric API，没有来源的 handmade
 * 更新失败后被停用。要求已启用假定时器。
 */
async function upgradeFabric(taskId: string, extra: { migrations?: MigrationChoiceArg[]; backupWorlds?: boolean } = {}): Promise<UpgradeOutcomeDto> {
  const migrations =
    extra.migrations === undefined
      ? [
          { file_name: "AANobbMI-0.5.3.jar", mod_version_id: "sodium-121" },
          { file_name: "P7dR8mSH-0.92.2.jar", mod_version_id: "fapi-0115" },
          { file_name: "handmade-1.0.jar", mod_version_id: "hm-2" },
        ]
      : extra.migrations;
  // 推时钟期间就可能失败：先接住结局，推完再交出去，失败不会先算作没人处理的拒绝
  const settled = upgradeInstance(taskId, mockGameDir(), FABRIC, TO_FABRIC_1_21_1, migrations, [], extra.backupWorlds === true).then(
    (outcome) => ({ outcome }),
    (error: unknown) => ({ error }),
  );
  await vi.advanceTimersByTimeAsync(10 * PROGRESS_MS);
  const result = await settled;
  if ("error" in result) throw result.error;
  return result.outcome;
}

describe("预检", () => {
  it("逐个 Mod 给出结论：能更新的带目标版本，平台上没有适配版本的未适配，查询失败带原因，没有来源的无法识别", async () => {
    setMockMigrationLookupFailure("modrinth", "gvQqBUqZ", "Modrinth 请求失败: HTTP 503");
    const preview = await previewInstanceUpgrade(FABRIC, { mc_version: "1.21.1", loader: "neoforge", loader_version: "21.1.77" });
    expect([preview.id, preview.current, preview.target]).toEqual([FABRIC, FABRIC_FROM, { mc_version: "1.21.1", loader: "neoforge", loader_version: "21.1.77", optifine: null }]);
    expect([preview.isolated, preview.worlds, preview.saves_bytes, preview.blockers]).toEqual([true, [], 0, []]);
    expect(preview.mods.map((m) => [m.file_name, m.enabled, m.title, m.migration.kind])).toEqual([
      ["AANobbMI-0.5.3.jar", true, "Sodium", "migrate"],
      ["P7dR8mSH-0.92.2.jar", true, "Fabric API", "unadapted"],
      ["gvQqBUqZ-0.11.2.jar.disabled", false, "Lithium", "lookup_failed"],
      // 没有来源时标题取 jar 元数据里的名字
      ["handmade-1.0.jar", true, "Handmade", "unidentified"],
    ]);
    expect(preview.mods[0].migration).toMatchObject({ kind: "migrate", unverified: false, to: { version_id: "sodium-121", version_number: "0.6.5", loaders: ["fabric", "neoforge"] } });
    expect(preview.mods[0].source).toMatchObject({ platform: "modrinth", project_id: "AANobbMI", version_id: "sodium-053" });
    expect(preview.mods[2].migration).toEqual({ kind: "lookup_failed", reason: { kind: "error", error: { code: "mod_platform_failed", message: "Modrinth 请求失败: HTTP 503" } } });
    expect(preview.mods[3].source).toBeNull();
    // 先复制再升级时那一步的预检
    expect(preview.clone).toMatchObject({ id: FABRIC, bytes: 96 * MB, files: 410, isolated: true, blockers: [] });
  });

  it("已装版本在目标的版本列表里（Quilt 借 Fabric 的版本）时保持不变；查询失败的开关撤掉后照常判", async () => {
    setMockMigrationLookupFailure("modrinth", "gvQqBUqZ", "超时");
    setMockMigrationLookupFailure("modrinth", "gvQqBUqZ", null);
    const preview = await previewInstanceUpgrade(FABRIC, { mc_version: "1.20.1", loader: "quilt", loader_version: null });
    expect(preview.mods.map((m) => m.migration.kind)).toEqual(["keep", "keep", "keep", "unidentified"]);
    expect(preview.blockers).toEqual([]);
  });

  it("只换加载器版本：所有 Mod 保持不变，不查平台", async () => {
    setMockMigrationLookupFailure("modrinth", "gvQqBUqZ", "超时");
    const preview = await previewInstanceUpgrade(FABRIC, { mc_version: "1.20.1", loader: "fabric", loader_version: "0.16.10" });
    expect(preview.mods.map((m) => m.migration.kind)).toEqual(["keep", "keep", "keep", "keep"]);
    expect(preview.blockers).toEqual([]);
  });

  it("目标是原版：有来源的 Mod 一律未适配", async () => {
    const preview = await previewInstanceUpgrade(FABRIC, { mc_version: "1.20.1", loader: null, loader_version: null });
    expect(preview.mods.map((m) => m.migration.kind)).toEqual(["unadapted", "unadapted", "unadapted", "unidentified"]);
  });

  it("mods 里没有来源的 OptiFine：换了游戏版本时未适配，游戏版本不变时照旧无法识别，只换加载器版本时保持；别的 Mod 不标", async () => {
    await addLocalMods(FABRIC, ["D:\\dl\\optifine.jar"]);
    const kinds = async (target: UpgradeTargetArg) =>
      (await previewInstanceUpgrade(FABRIC, target)).mods.filter((m) => m.source === null).map((m) => [m.file_name, m.optifine, m.migration.kind]);
    expect(await kinds(TO_FABRIC_1_21_1)).toEqual([
      ["handmade-1.0.jar", false, "unidentified"],
      ["optifine.jar", true, "unadapted"],
    ]);
    expect(await kinds({ mc_version: "1.20.1", loader: "quilt", loader_version: null })).toEqual([
      ["handmade-1.0.jar", false, "unidentified"],
      ["optifine.jar", true, "unidentified"],
    ]);
    expect(await kinds({ mc_version: "1.20.1", loader: "fabric", loader_version: "0.16.10" })).toEqual([
      ["handmade-1.0.jar", false, "keep"],
      ["optifine.jar", true, "keep"],
    ]);
  });

  it("挑出的版本平台没标加载器时标为未核实；存档文件夹与总大小照实列出", async () => {
    await installMod("t-modmenu", mockGameDir(), "1.21.1-Fabric", "modrinth", "mOgUt4GM", "mm-11");
    const preview = await previewInstanceUpgrade("1.21.1-Fabric", { mc_version: "1.20.1", loader: "fabric", loader_version: null });
    expect(preview.mods.map((m) => [m.file_name, m.migration])).toEqual([["mOgUt4GM-11.0.3.jar", { kind: "migrate", to: expect.objectContaining({ version_id: "mm-7", loaders: [] }), unverified: true }]]);
    expect([preview.worlds, preview.saves_bytes]).toEqual([["新的世界", "生存"], 125 * MB]);
  });

  it("未隔离、与当前相同、被依赖：按后端的先后列全；目标没给加载器版本时不判相同", async () => {
    expect((await previewInstanceUpgrade("1.21", TO_FABRIC_1_21_1)).blockers).toEqual([{ kind: "not_isolated" }]);
    expect((await previewInstanceUpgrade("1.21", { mc_version: "1.21", loader: null, loader_version: null })).blockers).toEqual([{ kind: "not_isolated" }, { kind: "same_as_current" }]);
    expect((await previewInstanceUpgrade(FABRIC, { mc_version: "1.20.1", loader: "fabric", loader_version: "0.15.11" })).blockers).toEqual([{ kind: "same_as_current" }]);
    expect((await previewInstanceUpgrade(FABRIC, { mc_version: "1.20.1", loader: "fabric", loader_version: null })).blockers).toEqual([]);
    addMockInstance("新 Fabric", "1.21", { kind: "fabric", version: "0.16.10" }, null);
    expect((await previewInstanceUpgrade("1.21", TO_FABRIC_1_21_1)).blockers).toEqual([{ kind: "not_isolated" }, { kind: "has_dependents", dependents: ["新 Fabric"] }]);
  });

  it("读不出当前装的是什么：未就绪、外部加载器、加载器没有版本号各给拦截项，current 为 null，不查 Mod", async () => {
    const broken = await previewInstanceUpgrade("没装完", TO_FABRIC_1_21_1);
    expect([broken.current, broken.mods, broken.worlds, broken.blockers]).toEqual([
      null,
      [],
      [],
      [
        { kind: "not_ready", reason: { kind: "missing_json" } },
        { kind: "current_unknown", reason: { kind: "missing_json" } },
      ],
    ]);
    addMockInstance("带 OptiFine", "1.20.1", { kind: "optifine", version: "HD_U_I6" }, null);
    const optifine = await previewInstanceUpgrade("带 OptiFine", TO_FABRIC_1_21_1);
    expect([optifine.current, optifine.mods, optifine.blockers]).toEqual([null, [], [{ kind: "external_loader", name: "OptiFine" }]]);
    addMockInstance("缺版本号", "1.20.1", { kind: "fabric", version: null }, null);
    const unknown = await previewInstanceUpgrade("缺版本号", TO_FABRIC_1_21_1);
    expect([unknown.current, unknown.blockers]).toEqual([null, [{ kind: "current_unknown", reason: { kind: "loader_version", loader: "Fabric" } }]]);
  });

  it("目标不合法与实例不存在：加载器键不认识报 invalid_argument，Forge 没给版本报 loader_version_not_found", async () => {
    const unknownLoader = await rejection(previewInstanceUpgrade(FABRIC, { mc_version: "1.21.1", loader: "rift" as LoaderChoice, loader_version: null }));
    expect([unknownLoader.code, unknownLoader.detail]).toEqual(["invalid_argument", { field: "loader", reason: "unknown" }]);
    const forge = await rejection(previewInstanceUpgrade(FABRIC, { mc_version: "1.21.1", loader: "forge", loader_version: null }));
    expect([forge.code, forge.message]).toEqual(["loader_version_not_found", "Forge 暂无适用于 1.21.1 的可用 loader 版本"]);
    expect((await rejection(previewInstanceUpgrade("不存在", TO_FABRIC_1_21_1))).code).toBe("version_not_installed");
  });
});

describe("升级", () => {
  it("参数：更新的文件名重复、停用的重复、两边相交都以 invalid_argument 拒绝，什么都没动", async () => {
    const sodium = { file_name: "AANobbMI-0.5.3.jar", mod_version_id: "sodium-121" };
    const cases: [MigrationChoiceArg[], string[], { field: string; reason: string }][] = [
      [[sodium, { ...sodium, mod_version_id: "sodium-060" }], [], { field: "migrations", reason: "duplicate" }],
      [[], ["handmade-1.0.jar", "handmade-1.0.jar"], { field: "disable", reason: "duplicate" }],
      [[sodium], ["AANobbMI-0.5.3.jar"], { field: "disable", reason: "overlap" }],
    ];
    for (const [index, [migrations, disable, detail]] of cases.entries()) {
      const error = await rejection(upgradeInstance(`t-arg-${index}`, mockGameDir(), FABRIC, TO_FABRIC_1_21_1, migrations, disable, true));
      expect([error.code, error.detail]).toEqual(["invalid_argument", detail]);
    }
    expect(await listed(FABRIC)).toEqual({ mc_version: "1.20.1", loaders: [{ kind: "fabric", version: "0.15.11" }], activity: null });
    expect(await fileNames(FABRIC)).toEqual(FABRIC_MODS);
    expect(await getUpgradeRecord(FABRIC)).toBeNull();
  });

  it("互斥：游戏在运行时报 instance_busy；升级期间实例记为 upgrading，改动 Mod 被拒", async () => {
    const game = acquireMockInstance(FABRIC, "running");
    const busy = await rejection(upgradeInstance("t-busy", mockGameDir(), FABRIC, TO_FABRIC_1_21_1, [], [], true));
    expect([busy.code, busy.detail]).toEqual(["instance_busy", { id: FABRIC, activity: "running" }]);
    game.release();

    vi.useFakeTimers();
    const pending = upgradeInstance("t-held", mockGameDir(), FABRIC, TO_FABRIC_1_21_1, [], [], true);
    await vi.advanceTimersByTimeAsync(MOCK_STEP_MS);
    expect((await listed(FABRIC)).activity).toBe("upgrading");
    const refused = await rejection(setModEnabled(FABRIC, "handmade-1.0.jar", false));
    expect([refused.code, refused.message]).toEqual(["instance_busy", `实例 ${FABRIC} 正在升级游戏版本，请稍后重试`]);
    await vi.advanceTimersByTimeAsync(10 * PROGRESS_MS);
    await pending;
    expect((await listed(FABRIC)).activity).toBeNull();
  });

  it("开工前重新判拦截项：有的话以 instance_upgrade_blocked 拒绝，detail.blocker 是第一项，实例原样留着", async () => {
    const error = await rejection(upgradeInstance("t-blocked", mockGameDir(), "1.21", TO_FABRIC_1_21_1, [], [], true));
    expect(error.code).toBe("instance_upgrade_blocked");
    expect(error.detail).toEqual({ id: "1.21", blocker: { kind: "not_isolated" } });
    expect(error.message).toBe("无法升级实例「1.21」：实例未启用版本隔离，Mod 与存档和其他实例共用");
    expect(await listed("1.21")).toEqual({ mc_version: "1.21", loaders: [], activity: null });
  });

  it("就地升级：先备份存档，再装目标版本、逐个更新与停用 Mod；更新失败的停用并列出原因；记下一份 done 的升级记录", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(T0);
    addMockWorld(FABRIC, "存档一");
    const phases = recordPhases("t-ok");
    const outcome = await upgradeFabric("t-ok", { backupWorlds: true });
    const backedUpAt = T0 + PROGRESS_MS;
    expect(outcome).toEqual({
      id: FABRIC,
      from: FABRIC_FROM,
      to: { mc_version: "1.21.1", loader: "fabric", loader_version: "0.16.10", optifine: null },
      backed_up: [{ world: "存档一", file: `${backedUpAt}-manual.zip` }],
      migrated: ["AANobbMI-0.6.5.jar", "P7dR8mSH-0.115.0.jar"],
      disabled: ["handmade-1.0.jar.disabled"],
      failed: [
        {
          file_name: "handmade-1.0.jar",
          reason: "文件 IO 失败: C:/Games/.minecraft/versions/1.20.1-Fabric/mods/handmade-1.0.jar：handmade-1.0.jar 没有平台来源记录，无法自动更新。请先检查更新以识别此文件",
        },
      ],
    });
    const plan = ["upgrade_backup", "metadata", "loader_profile", "libraries", "assets", "natives", "upgrade_mods"];
    expect(phases).toEqual(plan.map((_, index) => ({ plan, index })));
    expect(await listed(FABRIC)).toEqual({ mc_version: "1.21.1", loaders: [{ kind: "fabric", version: "0.16.10" }], activity: null });
    expect(await fileNames(FABRIC)).toEqual(["AANobbMI-0.6.5.jar", "P7dR8mSH-0.115.0.jar", "gvQqBUqZ-0.11.2.jar.disabled", "handmade-1.0.jar.disabled"]);
    // 每个更新成了的 Mod 在历史里是一条更新事件
    const history = await listHistory(FABRIC);
    expect(history.slice(1).map((e) => [e.kind, e.kind === "update" ? e.to_version : null])).toEqual([
      ["update", "sodium-121"],
      ["update", "fapi-0115"],
    ]);
    expect(await getUpgradeRecord(FABRIC)).toEqual({
      started_at: backedUpAt,
      from: FABRIC_FROM,
      to: { mc_version: "1.21.1", loader: "fabric", loader_version: "0.16.10", optifine: null },
      stage: "done",
      migrated: 2,
      disabled: 1,
      world_backups: [{ world: "存档一", file: `${backedUpAt}-manual.zip` }],
    });
    // 升级前的备份与手动备份一样记进备份表，存档备份列表里看得到
    expect((await listWorldBackups(FABRIC, "存档一")).backups.map((b) => [b.file, b.kind])).toEqual([[`${backedUpAt}-manual.zip`, "manual"]]);
  });

  it("在副本上升级（不备份）且不动 Mod：步骤表只有安装那几步，Forge 按给定版本装", async () => {
    vi.useFakeTimers();
    addMockWorld(FABRIC, "存档一");
    const phases = recordPhases("t-forge");
    const pending = upgradeInstance("t-forge", mockGameDir(), FABRIC, { mc_version: "1.20.1", loader: "forge", loader_version: "47.3.0" }, [], [], false);
    await vi.advanceTimersByTimeAsync(10 * PROGRESS_MS);
    expect(await pending).toMatchObject({ to: { mc_version: "1.20.1", loader: "forge", loader_version: "47.3.0" }, backed_up: [], migrated: [], disabled: [], failed: [] });
    expect(phases.map((p) => p.plan[p.index])).toEqual(["metadata", "libraries", "assets", "natives", "loader_queue", "java", "loader_installer", "loader_libraries", "loader_processors", "verify"]);
    expect(await fileNames(FABRIC)).toEqual(FABRIC_MODS);
  });

  it("原版不隔离时带着存档装加载器：先复制选中的存档、开启隔离，不另做备份；装失败时存档与隔离都退回", async () => {
    vi.useFakeTimers();
    addMockInstance("原版", "1.21.1", null, null);
    setMockIsolation("原版", "follow_global");
    addMockWorld("原版", "家");
    addMockWorld("原版", "空岛");
    const phases = recordPhases("t-carry");
    const pending = upgradeInstance("t-carry", mockGameDir(), "原版", { mc_version: "1.21.1", loader: "fabric", loader_version: null }, [], [], false, ["家"]);
    await vi.advanceTimersByTimeAsync(10 * PROGRESS_MS);
    expect(await pending).toMatchObject({ from: { mc_version: "1.21.1", loader: null }, to: { mc_version: "1.21.1", loader: "fabric" }, backed_up: [] });
    expect(phases[0].plan[0]).toBe("upgrade_carry");
    expect(phases.map((p) => p.plan[p.index])).not.toContain("upgrade_backup");
    expect((await listInstanceContent("原版")).worlds.map((w) => w.dir_name)).toEqual(["家"]);
    expect((await getInstanceSettings("原版")).isolation).toBe("enabled");
    expect((await listInstances()).find((i) => i.id === "原版")?.isolated).toBe(true);

    addMockInstance("原版二", "1.19.4", null, null);
    setMockIsolation("原版二", "follow_global");
    addMockWorld("原版二", "旧世界");
    const failing = rejection(upgradeInstance("t-carry-fail", mockGameDir(), "原版二", { mc_version: "1.19.4", loader: "fabric", loader_version: null }, [], [], false, []));
    await vi.advanceTimersByTimeAsync(10 * PROGRESS_MS);
    expect((await failing).code).toBe("install_failed");
    expect((await listInstanceContent("原版二")).worlds.map((w) => w.dir_name)).toEqual(["旧世界"]);
    expect((await getInstanceSettings("原版二")).isolation).toBe("follow_global");
  });

  it("种子里的原版 1.21 装加载器：版本清单里有 1.21，装上 Fabric 推荐版", async () => {
    vi.useFakeTimers();
    const pending = upgradeInstance("t-vanilla-121", mockGameDir(), "1.21", { mc_version: "1.21", loader: "fabric", loader_version: null }, [], [], false, []);
    await vi.advanceTimersByTimeAsync(10 * PROGRESS_MS);
    expect(await pending).toMatchObject({ from: { mc_version: "1.21", loader: null }, to: { mc_version: "1.21", loader: "fabric", loader_version: "0.16.10" } });
    expect(await listed("1.21")).toEqual({ mc_version: "1.21", loaders: [{ kind: "fabric", version: "0.16.10" }], activity: null });
  });

  it("安装失败：报原来的错，版本与 Mod 都没动，不留升级记录", async () => {
    vi.useFakeTimers();
    const pending = rejection(upgradeInstance("t-fail", mockGameDir(), FABRIC, { mc_version: "1.19.4", loader: "fabric", loader_version: null }, [], ["handmade-1.0.jar"], true));
    await vi.advanceTimersByTimeAsync(10 * PROGRESS_MS);
    const error = await pending;
    expect([error.code, error.message]).toEqual(["install_failed", "installer jar 内缺少条目: 版本清单中的 1.19.4"]);
    expect(await listed(FABRIC)).toEqual({ mc_version: "1.20.1", loaders: [{ kind: "fabric", version: "0.15.11" }], activity: null });
    expect(await fileNames(FABRIC)).toEqual(FABRIC_MODS);
    expect(await getUpgradeRecord(FABRIC)).toBeNull();
  });

  it("安装途中取消：以 cancelled 拒绝，版本与 Mod 都没动，不留升级记录", async () => {
    vi.useFakeTimers();
    const pending = rejection(upgradeInstance("t-cancel", mockGameDir(), FABRIC, TO_FABRIC_1_21_1, [{ file_name: "AANobbMI-0.5.3.jar", mod_version_id: "sodium-121" }], [], false));
    await vi.advanceTimersByTimeAsync(MOCK_STEP_MS * 2);
    taskHandlers.cancel_task({ taskId: "t-cancel" });
    await vi.advanceTimersByTimeAsync(PROGRESS_MS);
    expect((await pending).code).toBe("cancelled");
    expect(await listed(FABRIC)).toEqual({ mc_version: "1.20.1", loaders: [{ kind: "fabric", version: "0.15.11" }], activity: null });
    expect(await fileNames(FABRIC)).toEqual(FABRIC_MODS);
    expect(await getUpgradeRecord(FABRIC)).toBeNull();
  });

  it("更新 Mod 途中取消：已更新的回滚、版本退回升级前，以 cancelled 拒绝", async () => {
    vi.useFakeTimers();
    // 第一个 Mod 落位的那一刻取消，第二个开工前看到
    subscribeMockEvent(CORE_EVENT, (raw) => {
      const e = raw as { kind: string; message?: string };
      if (e.kind === "stage" && e.message === "Mod AANobbMI-0.6.5.jar 已安装") taskHandlers.cancel_task({ taskId: "t-mid" });
    });
    const error = await rejection(upgradeFabric("t-mid"));
    expect(error.code).toBe("cancelled");
    expect(await listed(FABRIC)).toEqual({ mc_version: "1.20.1", loaders: [{ kind: "fabric", version: "0.15.11" }], activity: null });
    expect(await fileNames(FABRIC)).toEqual(FABRIC_MODS);
    expect((await listHistory(FABRIC)).slice(1).map((e) => e.kind)).toEqual(["update", "rollback"]);
    expect(await getUpgradeRecord(FABRIC)).toBeNull();
  });
});

describe("回滚升级", () => {
  it("退回游戏版本、回滚这次的更新、重新启用这次停用的 Mod，删掉记录；再回滚报没有可回滚的升级", async () => {
    vi.useFakeTimers();
    await upgradeFabric("t-up");
    vi.useRealTimers();
    expect(await revertInstanceUpgrade(FABRIC)).toEqual({ id: FABRIC, rolled_back: 2, removed: [], enabled: ["handmade-1.0.jar"] });
    expect(await listed(FABRIC)).toEqual({ mc_version: "1.20.1", loaders: [{ kind: "fabric", version: "0.15.11" }], activity: null });
    expect(await fileNames(FABRIC)).toEqual(FABRIC_MODS);
    expect(await getUpgradeRecord(FABRIC)).toBeNull();
    const again = await rejection(revertInstanceUpgrade(FABRIC));
    expect([again.code, again.message, again.detail]).toEqual(["upgrade_not_revertible", `无法回滚实例「${FABRIC}」的升级：此实例没有可回滚的升级`, { id: FABRIC, reason: "此实例没有可回滚的升级" }]);
  });

  it("随更新装进来的依赖被移除；已在历史里单条回滚过的更新跳过", async () => {
    await removeMod(FABRIC, "P7dR8mSH-0.92.2.jar");
    vi.useFakeTimers();
    await upgradeFabric("t-dep", { migrations: [{ file_name: "AANobbMI-0.5.3.jar", mod_version_id: "sodium-121" }] });
    vi.useRealTimers();
    expect(await fileNames(FABRIC)).toEqual(["AANobbMI-0.6.5.jar", "P7dR8mSH-0.115.0.jar", "gvQqBUqZ-0.11.2.jar.disabled", "handmade-1.0.jar"]);
    const update = (await listHistory(FABRIC)).find((e) => e.kind === "update");
    if (update === undefined) throw new Error("历史里没有这次的更新");
    await rollback(FABRIC, update.id);
    expect(await revertInstanceUpgrade(FABRIC)).toEqual({ id: FABRIC, rolled_back: 0, removed: ["P7dR8mSH-0.115.0.jar"], enabled: [] });
    expect(await fileNames(FABRIC)).toEqual(["AANobbMI-0.5.3.jar", "gvQqBUqZ-0.11.2.jar.disabled", "handmade-1.0.jar"]);
  });

  it("前提不满足时拒绝且什么都不动：升级后版本改过；这次更新的 Mod 之后又更新过；实例在忙", async () => {
    vi.useFakeTimers();
    await upgradeFabric("t-pre");
    vi.useRealTimers();
    const upgraded = { mc_version: "1.21.1", loader: "fabric", loader_version: "0.16.10", optifine: null } as const;

    setMockInstanceVersion(FABRIC, { mc_version: "1.21.1", loader: "fabric", loader_version: "0.16.9", optifine: null });
    const changed = await rejection(revertInstanceUpgrade(FABRIC));
    expect([changed.code, changed.detail]).toEqual(["upgrade_not_revertible", { id: FABRIC, reason: "升级之后游戏版本或加载器已改动，无法回滚" }]);
    setMockInstanceVersion(FABRIC, upgraded);

    await updateMod("t-again", mockGameDir(), FABRIC, "AANobbMI-0.6.5.jar", "sodium-060");
    const superseded = await rejection(revertInstanceUpgrade(FABRIC));
    expect(superseded.detail).toEqual({ id: FABRIC, reason: "「Sodium」在升级后又有改动，无法回滚" });

    const game = acquireMockInstance(FABRIC, "running");
    expect((await rejection(revertInstanceUpgrade(FABRIC))).detail).toEqual({ id: FABRIC, activity: "running" });
    game.release();
    expect(await getUpgradeRecord(FABRIC)).toMatchObject({ stage: "done", to: upgraded, migrated: 2, disabled: 1 });
  });

  it("升级记录随实例改名跟到新名字下；实例删除后，同名新建的实例不带旧记录", async () => {
    vi.useFakeTimers();
    await upgradeFabric("t-renamed");
    vi.useRealTimers();
    await renameInstance(FABRIC, "改过名");
    expect(await getUpgradeRecord("改过名")).toMatchObject({ stage: "done", from: FABRIC_FROM });
    await deleteInstance("改过名");
    addMockInstance("改过名", "1.21", null, null);
    expect(await getUpgradeRecord("改过名")).toBeNull();
    expect((await rejection(revertInstanceUpgrade("改过名"))).detail).toEqual({ id: "改过名", reason: "此实例没有可回滚的升级" });
  });

  it("没有升级过的实例记录为 null；实例不存在报 version_not_installed", async () => {
    expect(await getUpgradeRecord("樱花生存")).toBeNull();
    expect((await rejection(getUpgradeRecord("不存在"))).code).toBe("version_not_installed");
  });
});
