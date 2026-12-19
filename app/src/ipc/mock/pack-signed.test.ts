// 自托管签名整合包订阅的假后端：订阅成功的实例带两条早先的更新记录，都留着服主为那一版写的更新说明；就地更新的状态、
// 更新与回到上一版认签名档的版本 id，落地之后绑定跟着结算。
import { beforeEach, expect, it, vi } from "vitest";
import { IpcError } from "../errors";
import { listInstances } from "../instances";
import { modpackSyncStatus, modpackUpdateHistory, rollbackModpack, updateModpack } from "../modpack-sync";
import { packGateCheck } from "../pack-gate";
import { getSignedStatus, previewSignedSubscription, resumeSignedUpdates, setSignedGroups, subscribeSigned } from "../pack-signed";
import { resetMocks } from ".";
import { mockGameDir } from "./handlers/config";
import { mockSignedStatus, setMockSignedStatus } from "./handlers/pack-signed-card";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

const LINK = "https://pack.lotus.example.org/manifest.json#petalfall-key=RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";

let sequence = 0;
const nextTask = (label: string) => `${label}-${++sequence}`;

beforeEach(() => {
  resetMocks();
});

async function subscribe(): Promise<string> {
  const preview = await previewSignedSubscription(LINK);
  const { instance_id } = await subscribeSigned({ taskId: nextTask("sub"), gameDir: mockGameDir(), link: LINK, digest: preview.digest, name: null, groups: ["cosmetics"], pinServers: [], mode: "auto" });
  return instance_id;
}

/** 照界面的做法：启动前检查（联网）排出更新，用它交出的版本与摘要哈希入队；确认卡上的确认键原样交回。 */
async function updateFromGate(id: string, confirmed: string[] = []) {
  const verdict = await packGateCheck(id, "full");
  if (verdict.kind !== "update" && verdict.kind !== "confirm") throw new Error(`启动前检查没有排更新：${verdict.kind}`);
  return updateModpack({ taskId: nextTask("update"), gameDir: mockGameDir(), id, versionId: verdict.version_id, planDigest: verdict.plan_digest, confirmed });
}

async function rollbackToTarget(id: string) {
  const target = (await modpackSyncStatus(id)).rollback_target;
  if (target === null) throw new Error("没有可以回到的上一版");
  return rollbackModpack({ taskId: nextTask("rollback"), gameDir: mockGameDir(), id, backupId: target.backup_id, allowUnlisted: true });
}

async function loaderOf(id: string): Promise<string | null> {
  const found = (await listInstances()).find((i) => i.id === id);
  if (found === undefined) throw new Error(`实例 ${id} 不在列表里`);
  const fabric = found.loaders.find((l) => l.kind === "fabric");
  return fabric === undefined ? null : fabric.version;
}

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

it("订阅后的更新记录新的在前，较新的一条更新到订阅的这一版并带它的更新说明", async () => {
  const preview = await previewSignedSubscription(LINK);
  const { instance_id } = await subscribeSigned({ taskId: "t-sub", gameDir: mockGameDir(), link: LINK, digest: preview.digest, name: null, groups: ["cosmetics"], pinServers: [], mode: "auto" });
  const history = await modpackUpdateHistory(instance_id);
  expect(history.map((e) => [e.kind, e.from?.version_number, e.to.version_id, e.to.version_number])).toEqual([
    ["update", "1.4.1", "signed-1-12", "1.4.2"],
    ["update", "1.4.0", "signed-1-11", "1.4.1"],
  ]);
  expect(history[0].update_notes).toBe(preview.release.notes);
  expect(history[1].update_notes).toBe("修复联机时刷怪笼不刷怪的问题\n\n新手礼包增加一组火把");
  expect(history[0].at).toBeGreaterThan(history[1].at);
});

it("订阅后的整合包状态：当前是订阅的这一版，跟随级别为自动，上一版留着备份可以回去", async () => {
  const id = await subscribe();
  const status = await modpackSyncStatus(id);
  expect(status).toMatchObject({
    ledger: "import",
    platform: null,
    project_id: null,
    current: { version_id: "signed-1-12", version_number: "1.4.2" },
    minecraft: "1.21.1",
    loader: { kind: "fabric", version: "0.16.10" },
    level: "auto",
    paused: null,
    pending: null,
    rollback_target: { backup_id: "signed-seed-12-pack", version: { version_id: "signed-1-11", version_number: "1.4.1" } },
  });
  expect(status.backups.pack.map((b) => [b.backup_id, b.bytes])).toEqual([["signed-seed-12-pack", 1_090_000]]);
  expect((await modpackUpdateHistory(id))[0].backup_ids).toEqual(["signed-seed-12-pack"]);
});

it("回到上一版：换回 1.4.1 与它的加载器，记一条回滚，绑定暂停自动更新；恢复后从启动前检查排的更新回到 1.4.2", async () => {
  const id = await subscribe();
  const back = await rollbackToTarget(id);
  expect(back).toMatchObject({ instance_id: id, version: { version_id: "signed-1-11", version_number: "1.4.1" }, loader_changed: true });
  expect(await loaderOf(id)).toBe("0.16.9");
  expect(await modpackSyncStatus(id)).toMatchObject({ current: { version_id: "signed-1-11" }, loader: { kind: "fabric", version: "0.16.9" }, paused: "rollback" });
  expect(await getSignedStatus(id)).toMatchObject({ applied_serial: 11, seen_serial: 12, paused: true, state: "paused" });
  const [rolled] = await modpackUpdateHistory(id);
  expect(rolled).toMatchObject({ kind: "rollback", from: { version_number: "1.4.2" }, to: { version_number: "1.4.1" } });
  expect(rolled.added.map((m) => m.path)).toEqual(["mods/sodium-fabric-0.6.4.jar"]);
  expect(rolled.removed.map((m) => m.path)).toEqual(["mods/lotus-cosmetics-0.4.jar", "mods/sodium-fabric-0.6.5.jar"]);

  expect((await resumeSignedUpdates(id)).state).toBe("update_available");
  const forward = await updateFromGate(id);
  expect(forward).toMatchObject({ version: { version_id: "signed-1-12", version_number: "1.4.2" }, loader_changed: true });
  expect(await loaderOf(id)).toBe("0.16.10");
  expect(await getSignedStatus(id)).toMatchObject({ applied_serial: 12, paused: false, state: "ok" });
  const status = await modpackSyncStatus(id);
  expect(status).toMatchObject({ current: { version_id: "signed-1-12" }, paused: null, rollback_target: { version: { version_id: "signed-1-11" } } });
  const [updated] = await modpackUpdateHistory(id);
  expect(updated).toMatchObject({ kind: "update", from: { version_number: "1.4.1" }, to: { version_number: "1.4.2" }, backup_ids: [status.rollback_target?.backup_id] });
  expect(updated.update_notes).toBe((await previewSignedSubscription(LINK)).release.notes);
  // 已是最新：启动前检查放行，不再排更新
  expect(await packGateCheck(id, "full")).toMatchObject({ kind: "proceed" });
});

it("改选可选组后的更新：版本不变，可选组落定、卡回到正常，记录不带更新说明", async () => {
  const id = await subscribe();
  expect((await setSignedGroups(id, ["cosmetics", "shaders"])).state).toBe("groups_pending");
  expect(await updateFromGate(id)).toMatchObject({ version: { version_id: "signed-1-12" }, loader_changed: false });
  expect(await getSignedStatus(id)).toMatchObject({ applied_serial: 12, selected_groups: ["cosmetics", "shaders"], state: "ok" });
  const [entry] = await modpackUpdateHistory(id);
  expect(entry).toMatchObject({ kind: "update", from: { version_id: "signed-1-12" }, to: { version_id: "signed-1-12" }, added: [], removed: [], update_notes: null });
});

it("迁址的那一版确认新主机后更新：换用新的清单地址，卡不再是迁址", async () => {
  const id = await subscribe();
  const binding = mockSignedStatus(id);
  if (binding === null) throw new Error("订阅后应有绑定");
  setMockSignedStatus(id, { ...binding, state: "moved" });
  await updateFromGate(id, ["signed_new_hosts"]);
  expect(await getSignedStatus(id)).toMatchObject({ manifest_url: "https://new.lotus.example.org/manifest.json", state: "ok" });
});

it("摘要哈希不是启动前检查交出的那份报 plan_changed，目标不是绑定上见过的那一版报 version_unavailable，实例都不动", async () => {
  const id = await subscribe();
  const update = (versionId: string, planDigest: string) => updateModpack({ taskId: nextTask("update"), gameDir: mockGameDir(), id, versionId, planDigest, confirmed: [] });
  const changed = await rejection(update("signed-1-12", "stale"));
  expect(changed.code).toBe("modpack_sync_plan_changed");
  expect(changed.detail).toEqual({ digest: "signed-digest-12", unconfirmed: [] });
  const unavailable = await rejection(update("signed-1-13", "signed-digest-13"));
  expect(unavailable.code).toBe("modpack_sync_version_unavailable");
  expect(await modpackUpdateHistory(id)).toHaveLength(2);
  expect(await modpackSyncStatus(id)).toMatchObject({ current: { version_id: "signed-1-12" }, pending: null });
});
