// 整合包就地更新的假后端：导入建账、按夹具算检查与计划、更新与回到上一版落地之后实例的样子，以及每个故障注入点下
// 实例要么原样不动、要么留下未完成且能收尾。经 ipc/ 的封装调用，枚举校验与真实调用走同一条路。
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { IpcError } from "../errors";
import { getInstanceSettings, listInstances, renameInstance, setInstanceSettings } from "../instances";
import { launchGame } from "../launch";
import { checkModpackUpdate, installModpack } from "../modpack";
import {
  clearModpackBackups,
  finishModpackUpdate,
  listModpackVersions,
  modpackSyncStatus,
  modpackUpdateHistory,
  planModpackUpdate,
  rollbackModpack,
  setModpackFollowLevel,
  updateModpack,
  type ModpackPlanDto,
  type ModpackSyncOutcomeDto,
  type PlanChoicesDto,
} from "../modpack-sync";
import { listMods, removeMod } from "../mods";
import { enableAutoFollow, setAutoFollowDelay } from "../pack-gate";
import { cancelTask, onCoreEvent, type CoreEvent } from "../tasks";
import { resetMocks } from ".";
import { clearMockEventListeners } from "./events";
import { mockGameDir } from "./handlers/config";
import { setMockVersionDirData } from "./handlers/instances";
import { checkMockModpackUpdate, FO_CF_PROJECT_ID, persist, reset as resetSync, seedMockModpackState, setMockModpackFault } from "./handlers/modpack-sync";
import { FO_PROJECT_ID, mockPackModPath } from "./modpack-sync-fixtures";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

const FO = "Fabulously Optimized";
const NO_CHOICES: PlanChoicesDto = { restore_missing: [], keep_missing: [], adopt_pack: [] };
const modFile = (n: number) => mockPackModPath(n).slice("mods/".length);
/** 编号 from 到 to（含两端）的 Mod 文件名。 */
const modFiles = (from: number, to: number) => Array.from({ length: to - from + 1 }, (_, i) => modFile(from + i));

let sequence = 0;
const nextTask = (label: string) => `${label}-${++sequence}`;

beforeEach(async () => {
  resetMocks();
  clearMockEventListeners();
  await installModpack(nextTask("import"), mockGameDir(), { kind: "platform", platform: "modrinth", project_id: FO_PROJECT_ID, version_id: "fo-641" }, null, []);
});

afterEach(() => {
  setMockModpackFault(null);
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

function plan(versionId: string, choices: PlanChoicesDto = NO_CHOICES): Promise<ModpackPlanDto> {
  return planModpackUpdate({ taskId: nextTask("plan"), id: FO, versionId, choices });
}

/** 照界面的做法：先取计划，确认全部理由，用它的摘要哈希入队。 */
async function update(versionId: string, choices: PlanChoicesDto = NO_CHOICES, taskId = nextTask("update")): Promise<ModpackSyncOutcomeDto> {
  const planned = await plan(versionId, choices);
  return updateModpack({ taskId, gameDir: mockGameDir(), id: FO, versionId, planDigest: planned.digest, confirmed: planned.reasons.map((r) => r.key), choices });
}

async function rollback(allowUnlisted = false): Promise<ModpackSyncOutcomeDto> {
  const target = (await modpackSyncStatus(FO)).rollback_target;
  if (target === null) throw new Error("没有可以回到的上一版");
  return rollbackModpack({ taskId: nextTask("rollback"), gameDir: mockGameDir(), id: FO, backupId: target.backup_id, allowUnlisted });
}

async function instance() {
  const found = (await listInstances()).find((i) => i.id === FO);
  if (found === undefined) throw new Error(`实例列表里没有 ${FO}`);
  return found;
}

/** 实例此刻的整份样子：用来断言「什么都没变」。 */
async function snapshot() {
  const inst = await instance();
  return {
    modpack: inst.modpack,
    mcVersion: inst.mc_version,
    loaders: inst.loaders,
    mods: (await listMods(FO)).map((m) => m.file_name),
    status: await modpackSyncStatus(FO),
    history: await modpackUpdateHistory(FO),
  };
}

const offline = (taskId: string) => ({ taskId, versionId: FO, accountUuid: null, offlineName: "Steve", offlineFallback: false, skipPreLaunch: false, quickPlay: null });

describe("导入建账与检查", () => {
  it("导入的 Modrinth 整合包带着整合包记录：跟随级别为提示，41 个 Mod 都标为来自整合包，没有备份", async () => {
    const status = await modpackSyncStatus(FO);
    expect(status).toMatchObject({ ledger: "import", platform: "modrinth", level: "prompt", pending: null, rollback_target: null, minecraft: "1.21.1", loader: { kind: "fabric", version: "0.16.9" } });
    expect(status.current).toEqual({ version_id: "fo-641", version_number: "6.4.1", name: "Fabulously Optimized 6.4.1", published_at: "2026-10-25T00:00:00Z" });
    expect(status.backups).toEqual({ pack: [], player_bytes: 0, total_bytes: 0 });
    expect(status.managed_mods.map((m) => m.file_name)).toEqual(modFiles(1, 41));
  });

  it("检查按版本表算：同一条线上最新的正式版是 6.5.1，另一条线是 7.0.0，测试版不推；当前版本在列表里", async () => {
    const check = await checkModpackUpdate(FO);
    if (check.kind !== "checked") throw new Error(`检查结果是 ${check.kind}`);
    expect([check.newer?.version_id, check.other_line?.version_id, check.current_listed]).toEqual(["fo-651", "fo-700", true]);
  });

  it("版本表只列平台上列出的版本，新到旧；标出当前、更新、是否同一条线", async () => {
    const versions = await listModpackVersions(FO);
    expect(versions.map((v) => [v.version.version_id, v.current, v.newer, v.same_line])).toEqual([
      ["fo-660-beta", false, true, true],
      ["fo-700", false, true, false],
      ["fo-651", false, true, true],
      ["fo-650", false, true, true],
      ["fo-641", true, false, true],
      ["fo-630", false, false, true],
      ["fo-5120", false, false, false],
    ]);
  });

  it("作者收起当前版本：检查报 current_listed 为 false，版本表里没有它", async () => {
    setMockModpackFault({ kind: "hidden" });
    const check = await checkModpackUpdate(FO);
    expect(check).toMatchObject({ kind: "checked", current_listed: false });
    expect((await listModpackVersions(FO)).some((v) => v.current)).toBe(false);
  });

  it("当前版本被撤下：检查报 current_missing，状态里记下架信号与暂停", async () => {
    setMockModpackFault({ kind: "taken_down", target: "current" });
    expect(await checkModpackUpdate(FO)).toMatchObject({ kind: "current_missing", version_id: "fo-641" });
    const status = await modpackSyncStatus(FO);
    expect([status.delisted?.kind, status.delisted?.version_id, status.paused]).toEqual(["version", "fo-641", "delisted"]);
  });

  it("当前版本发布后被改：检查记进 modified_versions，以它为目标的计划多一条理由", async () => {
    setMockModpackFault({ kind: "content_changed" });
    await checkModpackUpdate(FO);
    expect((await modpackSyncStatus(FO)).modified_versions).toEqual(["fo-641"]);
    expect((await plan("fo-641")).reasons.map((r) => r.key)).toEqual(["modified_after_publish"]);
  });

  it("离线：检查、版本表、计划各自报网络失败（detail.network 为 connect）", async () => {
    for (const command of ["check", "versions", "plan"] as const) {
      setMockModpackFault({ kind: "unreachable", command });
      const calls = { check: () => checkModpackUpdate(FO), versions: () => listModpackVersions(FO), plan: () => plan("fo-650") };
      expect((await rejection(calls[command]())).detail).toMatchObject({ network: "connect" });
    }
  });
});

describe("计划", () => {
  it("6.4.1 → 6.5.0：新增 1、更新 3、移除 1，加载器 0.16.9 → 0.16.10，没有要确认的理由；同一份输入同一个摘要哈希", async () => {
    const planned = await plan("fo-650");
    expect(planned.added.map((m) => m.file_name)).toEqual([modFile(42)]);
    expect(planned.updated.map((m) => m.file_name)).toEqual(modFiles(1, 3));
    expect(planned.removed.map((m) => [m.file_name, m.title])).toEqual([[modFile(41), "Enhanced Block Entities"]]);
    expect(planned.line).toEqual({ from: { minecraft: "1.21.1", loader: "fabric" }, to: { minecraft: "1.21.1", loader: "fabric" }, change: "loader_version", loader_from: "0.16.9", loader_to: "0.16.10" });
    expect(planned.bundled_changed).toEqual(["config/fabulously-optimized/defaults.json", "config/sodium-options.json", "config/yosbr/options.txt"]);
    expect([planned.reasons, planned.backfill, planned.from?.version_id, planned.target.version_id]).toEqual([[], null, "fo-641", "fo-650"]);
    expect((await plan("fo-650")).digest).toBe(planned.digest);
  });

  it("6.5.1 覆盖文件里自带 mods/ 下的 jar：要确认；换到 7.0.0 是换线；换回 6.3.0 是降级，列出变旧的 Mod", async () => {
    const jar = (await plan("fo-651")).reasons;
    expect(jar).toEqual([{ key: `content:${mockPackModPath(43)}`, kind: "content", path: mockPackModPath(43), rule: "mods_dir" }]);
    expect((await plan("fo-700")).reasons.map((r) => r.kind)).toEqual(["line_change"]);
    const older = await plan("fo-630");
    expect(older.reasons).toEqual([{ key: "downgrade", kind: "downgrade", older_mods: [modFile(4), modFile(5)] }]);
    expect(older.older.map((m) => m.file_name)).toEqual([modFile(4), modFile(5)]);
  });

  it("玩家改过的受管 Mod 换回整合包的，改过的配置保留；Mod 页删掉的受管 Mod 补回", async () => {
    seedMockModpackState(FO, { modified: [mockPackModPath(1), "config/sodium-options.json"] });
    await removeMod(FO, modFile(7));
    const planned = await plan("fo-650");
    expect([planned.player_replaced, planned.soft_kept]).toEqual([[mockPackModPath(1)], ["config/sodium-options.json"]]);
    expect(planned.added.map((m) => m.file_name)).toEqual([modFile(7), modFile(42)]);
  });

  it("老实例先补账：缺失的文件列出来，勾掉的不补回且摘要哈希随选择变；当时那一版取不回来时报 backfill_unavailable", async () => {
    seedMockModpackState(FO, { ledger: null, missing: [mockPackModPath(5), "config/iris.properties"], modified: ["config/yosbr/options.txt"] });
    expect((await modpackSyncStatus(FO)).ledger).toBeNull();
    const first = await plan("fo-650");
    expect(first.backfill).toMatchObject({ version: { version_id: "fo-641" }, missing: [mockPackModPath(5), "config/iris.properties"], modified: ["config/yosbr/options.txt"] });
    expect(first.added.map((m) => m.file_name)).toEqual([modFile(5), modFile(42)]);

    const keep: PlanChoicesDto = { ...NO_CHOICES, keep_missing: [mockPackModPath(5)] };
    const second = await plan("fo-650", keep);
    expect(second.digest).not.toBe(first.digest);
    expect(second.added.map((m) => m.file_name)).toEqual([modFile(42)]);
    await update("fo-650", keep);
    const status = await modpackSyncStatus(FO);
    expect(status.ledger).toBe("backfill");
    expect(status.managed_mods.map((m) => m.file_name)).not.toContain(modFile(5));
    // 保持不要的以后更新也不放回
    expect((await plan("fo-651")).added.map((m) => m.file_name)).not.toContain(modFile(5));

    seedMockModpackState(FO, { ledger: null });
    setMockModpackFault({ kind: "backfill_unavailable" });
    expect((await rejection(plan("fo-651"))).code).toBe("modpack_sync_backfill_unavailable");
  });

  it("关了版本隔离、平台取不到目标版本、核对不完整：计划各报各的码", async () => {
    setMockModpackFault({ kind: "version_unavailable" });
    expect((await rejection(plan("fo-650"))).code).toBe("modpack_sync_version_unavailable");
    setMockModpackFault({ kind: "unverified" });
    expect((await rejection(plan("fo-650"))).code).toBe("modpack_sync_unverified");
    setMockModpackFault(null);
    expect((await rejection(plan("fo-999"))).detail).toEqual({ version_id: "fo-999" });
    const settings = await getInstanceSettings(FO);
    // 整合包的 Mod 放在共用的 .minecraft 里，关掉隔离不被版本目录里的 Mod 强制隔离挡住
    setMockVersionDirData(FO, false);
    await setInstanceSettings(FO, { ...settings, isolation: "disabled" });
    expect((await rejection(plan("fo-650"))).code).toBe("modpack_sync_isolation_off");
  });
});

describe("更新与回到上一版", () => {
  it("更新到 6.5.0 再回到上一版：实例版本、加载器、Mod 文件、整合包记录、备份与更新记录都跟着换", async () => {
    const outcome = await update("fo-650");
    expect([outcome.version.version_id, outcome.loader_changed, outcome.unlinked]).toEqual(["fo-650", true, []]);
    const updated = await snapshot();
    expect([updated.modpack?.version_id, updated.modpack?.version, updated.loaders]).toEqual(["fo-650", "6.5.0", [{ kind: "fabric", version: "0.16.10" }]]);
    expect(updated.mods).toEqual([...modFiles(1, 40), modFile(42)]);
    expect(updated.status.rollback_target?.version.version_id).toBe("fo-641");
    expect(updated.status.backups.pack.map((b) => b.version.version_id)).toEqual(["fo-641"]);
    expect(updated.history.map((h) => [h.kind, h.from?.version_number, h.to.version_number, h.id])).toEqual([["update", "6.4.1", "6.5.0", outcome.history_id]]);

    const back = await rollback();
    expect(back.version.version_id).toBe("fo-641");
    const restored = await snapshot();
    expect([restored.modpack?.version_id, restored.loaders]).toEqual(["fo-641", [{ kind: "fabric", version: "0.16.9" }]]);
    expect(restored.mods).toEqual(modFiles(1, 41));
    expect(restored.status.paused).toBe("rollback");
    // 回去之后被放回的那份备份删掉，换下来的 6.5.0 进一份新备份
    expect(restored.status.backups.pack.map((b) => b.version.version_id)).toEqual(["fo-650"]);
    expect(restored.history.map((h) => h.kind)).toEqual(["rollback", "update"]);
    expect(restored.history[0]).toMatchObject({ added: [{ path: mockPackModPath(41) }], removed: [{ path: mockPackModPath(42) }] });
  });

  it("整合包旧文件只留两版；玩家改过的文件单放一份，回到上一版时一起放回", async () => {
    seedMockModpackState(FO, { modified: [mockPackModPath(2)] });
    await update("fo-650");
    const afterFirst = await modpackSyncStatus(FO);
    expect(afterFirst.backups.player_bytes).toBeGreaterThan(0);
    expect(afterFirst.managed_mods.find((m) => m.file_name === modFile(2))?.modified).toBe(false);

    await rollback();
    const rolled = await modpackSyncStatus(FO);
    expect(rolled.backups.player_bytes).toBe(0);
    expect(rolled.managed_mods.find((m) => m.file_name === modFile(2))?.modified).toBe(true);

    await update("fo-650");
    await update("fo-651");
    await update("fo-630");
    const status = await modpackSyncStatus(FO);
    expect(status.backups.pack.map((b) => b.version.version_id)).toEqual(["fo-651", "fo-650"]);
    expect(status.paused).toBe("downgrade");
  });

  it("上一版已不在版本列表里：不勾「仍然回到此版本」报 rollback_unlisted，勾了照常回去；备份 id 不对报 no_backup", async () => {
    await update("fo-650");
    setMockModpackFault({ kind: "taken_down", target: "previous" });
    expect((await rejection(rollback())).code).toBe("modpack_sync_rollback_unlisted");
    expect((await rejection(rollbackModpack({ taskId: nextTask("rollback"), gameDir: mockGameDir(), id: FO, backupId: "nope", allowUnlisted: true }))).code).toBe("modpack_sync_no_backup");
    expect((await rollback(true)).version.version_id).toBe("fo-641");
  });

  it("要确认的理由没确认、或开工时重算出不同的摘要哈希：报 plan_changed 并交回新哈希，实例不动", async () => {
    const before = await snapshot();
    const planned = await plan("fo-651");
    const unconfirmed = await rejection(updateModpack({ taskId: nextTask("update"), gameDir: mockGameDir(), id: FO, versionId: "fo-651", planDigest: planned.digest, confirmed: [], choices: NO_CHOICES }));
    expect([unconfirmed.code, unconfirmed.detail]).toEqual(["modpack_sync_plan_changed", { digest: planned.digest, unconfirmed: [`content:${mockPackModPath(43)}`] }]);

    setMockModpackFault({ kind: "plan_changed" });
    const changed = await rejection(update("fo-650"));
    expect(changed.code).toBe("modpack_sync_plan_changed");
    expect((changed.detail as { digest: string }).digest).not.toBe((await plan("fo-650")).digest);
    expect(await snapshot()).toEqual(before);
    // 这个故障只作用于下一次：重新取计划再更新就成
    expect((await update("fo-650")).version.version_id).toBe("fo-650");
  });

  it("替换文件之前的步骤失败：什么都没变、没有新记录；磁盘空间不足同样", async () => {
    const before = await snapshot();
    // fo-650 换了加载器版本，拿文件那一步是合并下载
    for (const step of ["modpack_sync_plan", "downloads"] as const) {
      setMockModpackFault({ kind: "fail_step", step, code: "io", message: `${step} 失败` });
      expect((await rejection(update("fo-650"))).message).toBe(`${step} 失败`);
      expect(await snapshot()).toEqual(before);
    }
    setMockModpackFault({ kind: "disk_space" });
    expect((await rejection(update("fo-650"))).code).toBe("modpack_sync_disk_space");
    expect(await snapshot()).toEqual(before);
  });

  it("在替换文件那一步失败：留下未完成，实例仍是旧版本，启动、计划与清备份都被拒", async () => {
    setMockModpackFault({ kind: "fail_step", step: "modpack_sync_apply", code: "io", message: "替换失败" });
    expect((await rejection(update("fo-650"))).message).toBe("替换失败");
    setMockModpackFault(null);
    const status = await modpackSyncStatus(FO);
    expect([status.pending?.kind, status.pending?.from?.version_id, status.pending?.to.version_id, status.managed_mods]).toEqual(["update", "fo-641", "fo-650", []]);
    expect((await instance()).modpack?.version_id).toBe("fo-641");
    const refused = await rejection(launchGame(offline(nextTask("launch"))));
    expect([refused.code, refused.detail]).toEqual(["modpack_sync_pending", { id: FO, to_version: "fo-650" }]);
    expect((await rejection(plan("fo-651"))).code).toBe("modpack_sync_pending");
    expect((await rejection(clearModpackBackups(FO, "all"))).code).toBe("modpack_sync_pending");
  });

  it("中断后继续完成：换上新版本，记一条 finish，未完成清掉", async () => {
    setMockModpackFault({ kind: "interrupt" });
    expect((await rejection(update("fo-650"))).code).toBe("io");
    setMockModpackFault(null);
    expect((await rejection(update("fo-650"))).code).toBe("modpack_sync_pending");

    const done = await finishModpackUpdate({ taskId: nextTask("finish"), gameDir: mockGameDir(), id: FO, mode: "complete" });
    expect(done.version.version_id).toBe("fo-650");
    const after = await snapshot();
    expect([after.status.pending, after.modpack?.version_id, after.mods]).toEqual([null, "fo-650", [...modFiles(1, 40), modFile(42)]]);
    expect(after.history.map((h) => [h.kind, h.from?.version_id, h.to.version_id])).toEqual([["finish", "fo-641", "fo-650"]]);
    expect(after.status.rollback_target?.version.version_id).toBe("fo-641");
  });

  it("中断后回到中断前的版本：实例与中断前一致，这次的备份丢掉，记一条 revert（从中断时的目标回到原版本）", async () => {
    const before = await snapshot();
    setMockModpackFault({ kind: "interrupt" });
    await rejection(update("fo-650"));
    setMockModpackFault(null);

    const reverted = await finishModpackUpdate({ taskId: nextTask("finish"), gameDir: mockGameDir(), id: FO, mode: "revert" });
    expect([reverted.version.version_id, reverted.loader_changed]).toEqual(["fo-641", false]);
    const after = await snapshot();
    expect([after.modpack, after.loaders, after.mods]).toEqual([before.modpack, before.loaders, before.mods]);
    expect([after.status.pending, after.status.rollback_target, after.status.backups.total_bytes]).toEqual([null, null, 0]);
    expect(after.history.map((h) => [h.kind, h.from?.version_id, h.to.version_id, h.added, h.updated, h.removed])).toEqual([["revert", "fo-650", "fo-641", [], [], []]]);
    expect((await rejection(finishModpackUpdate({ taskId: nextTask("finish"), gameDir: mockGameDir(), id: FO, mode: "revert" }))).code).toBe("modpack_sync_nothing_pending");
  });

  it("继续完成时对不上的文件不碰、移出整合包记录，出现在结果与记录里", async () => {
    seedMockModpackState(FO, { pending: { to: "fo-650", unlinked: ["config/iris.properties"] } });
    const done = await finishModpackUpdate({ taskId: nextTask("finish"), gameDir: mockGameDir(), id: FO, mode: "complete" });
    expect(done.unlinked).toEqual(["config/iris.properties"]);
    expect((await modpackUpdateHistory(FO))[0].unlinked).toEqual(["config/iris.properties"]);
  });

  it("换了加载器版本的更新：拿文件那一步是下载所需文件，整合包文件先排进同一批，随后加上游戏本体与加载器的文件", async () => {
    const taskId = nextTask("grouped");
    const events: CoreEvent[] = [];
    const stop = await onCoreEvent((event) => {
      if (event.task_id === taskId) events.push(event);
    });
    expect((await update("fo-650", NO_CHOICES, taskId)).version.version_id).toBe("fo-650");
    stop();
    const phases = events.filter((e): e is Extract<CoreEvent, { kind: "phase" }> => e.kind === "phase");
    expect(phases.map((p) => p.plan[p.index])).toEqual(["modpack_sync_plan", "downloads", "modpack_sync_apply"]);
    expect(phases.at(-1)?.plan).toEqual(["modpack_sync_plan", "downloads", "modpack_sync_apply"]);
    const downloads = events.filter((e): e is Extract<CoreEvent, { kind: "download" }> => e.kind === "download");
    expect(new Set(downloads.map((d) => d.batch))).toEqual(new Set([0]));
    const totals = [...new Set(downloads.map((d) => d.total))];
    expect(totals).toHaveLength(2);
    expect(totals[1]).toBeGreaterThan(totals[0]);
    expect(downloads.at(-1)).toMatchObject({ finished: totals[1] });
  });

  it("取消：替换文件之前的每一步都以 cancelled 结束、实例不动；进了替换文件那一步照常做完", async () => {
    const steps = ["modpack_sync_plan", "downloads", "modpack_sync_apply"];
    const before = await snapshot();
    for (const step of steps) {
      const taskId = nextTask(`cancel-${step}`);
      const stop = await onCoreEvent((event) => {
        if (event.kind === "phase" && event.task_id === taskId && event.plan[event.index] === step) void cancelTask(taskId);
      });
      const run = update("fo-650", NO_CHOICES, taskId);
      if (step === "modpack_sync_apply") {
        expect((await run).version.version_id).toBe("fo-650");
      } else {
        expect([step, (await rejection(run)).code]).toEqual([step, "cancelled"]);
        expect(await snapshot()).toEqual(before);
      }
      stop();
    }
  });
});

describe("跟随级别、清备份、随实例走与持久化", () => {
  it("跟随级别只收不跟随与提示；清除备份之后没有上一版可回", async () => {
    await setModpackFollowLevel(FO, "none");
    expect((await modpackSyncStatus(FO)).level).toBe("none");
    expect((await modpackSyncStatus(FO)).delay_24h).toBe(false);
    const refused = await rejection(setModpackFollowLevel(FO, "auto" as "none"));
    expect([refused.code, refused.detail]).toEqual(["invalid_argument", { field: "level", value: "auto" }]);

    // 「不跟随」保留暂停，设为「提示」即恢复跟随
    seedMockModpackState(FO, { paused: "rollback" });
    await setModpackFollowLevel(FO, "none");
    expect((await modpackSyncStatus(FO)).paused).toBe("rollback");
    await setModpackFollowLevel(FO, "prompt");
    expect(await modpackSyncStatus(FO)).toMatchObject({ level: "prompt", paused: null });

    await enableAutoFollow(FO, "mock-digest", true);
    expect(await modpackSyncStatus(FO)).toMatchObject({ level: "auto", delay_24h: true });
    await setAutoFollowDelay(FO, false);
    expect(await modpackSyncStatus(FO)).toMatchObject({ level: "auto", delay_24h: false });

    await update("fo-650");
    expect(await clearModpackBackups(FO, "all")).toEqual({ pack: [], player_bytes: 0, total_bytes: 0 });
    expect((await modpackSyncStatus(FO)).rollback_target).toBeNull();
  });

  it("改名后整合包记录与更新记录跟到新名字下，旧名字查不到", async () => {
    await update("fo-650");
    await renameInstance(FO, "FO 二周目");
    const status = await modpackSyncStatus("FO 二周目");
    expect([status.ledger, status.current?.version_id, status.managed_mods.length]).toEqual(["import", "fo-650", 41]);
    expect((await modpackUpdateHistory("FO 二周目")).map((h) => h.kind)).toEqual(["update"]);
    expect((await rejection(modpackSyncStatus(FO))).code).toBe("version_not_installed");
  });

  it("持久化往返：快照写出再装回，状态与更新记录不变", async () => {
    await update("fo-650");
    const before = await snapshot();
    const saved: unknown = JSON.parse(JSON.stringify(persist.snapshot()));
    resetSync();
    expect((await modpackSyncStatus(FO)).ledger).toBeNull();
    persist.restore(saved);
    expect(await snapshot()).toEqual(before);
  });
});

describe("CurseForge 场景与故障注入", () => {
  const CF_ID = "FO CurseForge";

  async function installCurseForge() {
    await installModpack(
      nextTask("import-cf"),
      mockGameDir(),
      { kind: "platform", platform: "curseforge", project_id: FO_CF_PROJECT_ID, version_id: "5880001" },
      CF_ID,
      [],
    );
  }

  it("CurseForge 整合包支持检查、版本列表、就地更新与回到上一版", async () => {
    await installCurseForge();
    const status = await modpackSyncStatus(CF_ID);
    expect(status).toMatchObject({ ledger: "import", platform: "curseforge", project_id: FO_CF_PROJECT_ID, level: "prompt" });
    expect(status.current?.version_id).toBe("5880001");

    const checked = checkMockModpackUpdate(CF_ID, FO_CF_PROJECT_ID, "5880001");
    if (checked.kind !== "checked") throw new Error(`检查结果是 ${checked.kind}`);
    expect(checked.newer?.version_id).toBe("5880003");

    const versions = await listModpackVersions(CF_ID);
    expect(versions.map((v) => v.version.version_id)).toEqual(["5880003", "5880002", "5880001"]);

    const planned = await planModpackUpdate({ taskId: nextTask("cf-plan"), id: CF_ID, versionId: "5880002", choices: NO_CHOICES });
    const updated = await updateModpack({
      taskId: nextTask("cf-update"),
      gameDir: mockGameDir(),
      id: CF_ID,
      versionId: "5880002",
      planDigest: planned.digest,
      confirmed: planned.reasons.map((r) => r.key),
      choices: NO_CHOICES,
    });
    expect(updated.version.version_id).toBe("5880002");

    const backup = (await modpackSyncStatus(CF_ID)).rollback_target;
    if (backup === null) throw new Error("没有可回滚的备份");
    const rolled = await rollbackModpack({ taskId: nextTask("cf-rollback"), gameDir: mockGameDir(), id: CF_ID, backupId: backup.backup_id });
    expect(rolled.version.version_id).toBe("5880001");
  });

  it("key 缺失与被拒、检出恶意、需要手动下载文件与引用文件不可用故障注入均返回约定结果", async () => {
    await installCurseForge();

    setMockModpackFault({ kind: "key_missing" });
    expect(checkMockModpackUpdate(CF_ID, FO_CF_PROJECT_ID, "5880001")).toMatchObject({ kind: "unreachable", reason: "key_missing" });
    expect((await rejection(listModpackVersions(CF_ID))).code).toBe("curseforge_key_missing");

    setMockModpackFault({ kind: "key_rejected" });
    expect(checkMockModpackUpdate(CF_ID, FO_CF_PROJECT_ID, "5880001")).toMatchObject({ kind: "unreachable", reason: "key_rejected" });
    expect((await rejection(planModpackUpdate({ taskId: nextTask("cf-plan"), id: CF_ID, versionId: "5880002", choices: NO_CHOICES }))).code).toBe("curseforge_key_rejected");

    setMockModpackFault({ kind: "platform_malware" });
    expect(checkMockModpackUpdate(CF_ID, FO_CF_PROJECT_ID, "5880001")).toMatchObject({ kind: "platform_malware", version_id: "5880001" });

    setMockModpackFault({ kind: "file_unavailable", state: "withdrawn" });
    const unavailable = await rejection(planModpackUpdate({ taskId: nextTask("cf-plan"), id: CF_ID, versionId: "5880002", choices: NO_CHOICES }));
    expect(unavailable.code).toBe("pack_file_unavailable");
    expect(unavailable.detail).toMatchObject({ platform: "curseforge", project_id: FO_CF_PROJECT_ID, file_id: "5880002", state: "withdrawn" });

    setMockModpackFault(null);
    const planned = await planModpackUpdate({ taskId: nextTask("cf-plan"), id: CF_ID, versionId: "5880002", choices: NO_CHOICES });
    setMockModpackFault({ kind: "distribution_blocked" });
    const blocked = await rejection(
      updateModpack({
        taskId: nextTask("cf-update-blocked"),
        gameDir: mockGameDir(),
        id: CF_ID,
        versionId: "5880002",
        planDigest: planned.digest,
        confirmed: planned.reasons.map((r) => r.key),
        choices: NO_CHOICES,
      }),
    );
    expect(blocked.code).toBe("distribution_blocked");
    expect((blocked.detail as { files: unknown[] }).files).toHaveLength(1);
  });
});
