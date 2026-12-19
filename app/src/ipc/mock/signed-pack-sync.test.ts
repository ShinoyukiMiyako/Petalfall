import { beforeEach, expect, it, vi } from "vitest";
import {
  adoptModpackFiles,
  clearModpackBackups,
  finishModpackUpdate,
  modpackAdoptableFiles,
  modpackSyncStatus,
  modpackUpdateHistory,
  rollbackModpack,
  updateModpack,
} from "../modpack-sync";
import { packGateCheck } from "../pack-gate";
import { getSignedStatus, previewSignedSubscription, resumeSignedUpdates, setSignedGroups, setSignedMode, subscribeSigned, unsubscribeSigned } from "../pack-signed";
import { resetMocks } from ".";
import { mockGameDir } from "./handlers/config";
import { seedMockModpackHistory, seedMockModpackState, seedMockSignedSync, setMockModpackFault } from "./handlers/modpack-sync";
import { makeMockSignedStatus, mockPendingGroups, MOCK_SIGNED_SIGNER, persist, reset as resetCard, setMockSignedStatus } from "./handlers/pack-signed-card";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

const link = `https://pack.lotus.example.org/manifest.json#petalfall-key=${MOCK_SIGNED_SIGNER.key}`;

beforeEach(() => {
  resetMocks();
});

async function subscribe() {
  const { digest, release } = await previewSignedSubscription(link);
  const { instance_id: id } = await subscribeSigned({ taskId: "sub", gameDir: mockGameDir(), link, digest, name: null, groups: ["cosmetics"], pinServers: [], mode: "ask" });
  if (release.notes === null) throw new Error("签名整合包夹具应有更新说明");
  return { id, notes: release.notes };
}

function rollback(id: string) {
  return rollbackModpack({ taskId: "rollback", gameDir: mockGameDir(), id, backupId: "signed-seed-12-pack", allowUnlisted: true });
}

async function binding(id: string) {
  const status = await getSignedStatus(id);
  if (status === null) throw new Error(`实例 ${id} 应有签名整合包绑定`);
  return status;
}

it("刷新后保留绑定、已应用的可选组和暂停时隐藏的说明，恢复更新后先问卡与整合包卡显示同一份说明", async () => {
  const { id, notes } = await subscribe();
  expect((await binding(id)).update_notes).toBeNull();
  await setSignedGroups(id, ["shaders"]);
  await rollback(id);
  const paused = await binding(id);
  expect(paused).toMatchObject({ state: "paused", paused: true, applied_serial: 11, seen_serial: 12, update_notes: null });

  const saved: unknown = JSON.parse(JSON.stringify(persist.snapshot()));
  resetCard();
  expect(await getSignedStatus(id)).toBeNull();
  persist.restore(saved);
  const restored = await binding(id);
  expect(restored).toEqual(paused);
  expect(mockPendingGroups(restored, id)).toEqual({ added: ["推荐光影"], removed: ["外观装饰"] });
  expect(await modpackSyncStatus(id)).toMatchObject({ paused: "rollback", current: { version_id: "signed-1-11" } });

  expect(await resumeSignedUpdates(id)).toMatchObject({ paused: false, state: "update_available", update_notes: notes });
  const gate = await packGateCheck(id, "full");
  expect(gate).toMatchObject({ kind: "confirm", signed: { update_notes: notes } });
  if (gate.kind !== "confirm") throw new Error("先问模式应要求确认");
  await updateModpack({ taskId: "update", gameDir: mockGameDir(), id, versionId: gate.version_id, planDigest: gate.plan_digest, confirmed: [] });
  expect(await binding(id)).toMatchObject({ state: "ok", applied_serial: 12, update_notes: null });
});

it("回到上一版后保持先问仍暂停，切换到自动更新恢复最新清单的说明", async () => {
  const { id, notes } = await subscribe();
  await rollback(id);
  expect(await setSignedMode(id, "ask")).toMatchObject({ paused: true, update_notes: null });
  expect(await setSignedMode(id, "auto")).toMatchObject({ mode: "auto", paused: false, state: "update_available", update_notes: notes });
  expect((await binding(id)).update_notes).toBe(notes);
});

it("迁址时恢复该实例的说明，另一实例、换版或退订后重新绑定不会沿用旧说明", async () => {
  const moved = makeMockSignedStatus({ state: "moved", paused: true, applied_serial: 11 });
  setMockSignedStatus("Lotus", { ...moved, update_notes: "迁址说明" });
  setMockSignedStatus("Other", moved);
  expect((await binding("lotus")).update_notes).toBeNull();
  expect(await resumeSignedUpdates("LOTUS")).toMatchObject({ state: "moved", update_notes: "迁址说明" });
  expect((await resumeSignedUpdates("Other")).update_notes).toBeNull();
  setMockSignedStatus("lotus", { ...moved, seen_serial: 13 });
  expect((await resumeSignedUpdates("lotus")).update_notes).toBeNull();
  setMockSignedStatus("lotus", { ...moved, update_notes: "重新订阅前" });
  await unsubscribeSigned("lotus", false);
  expect(await getSignedStatus("lotus")).toBeNull();
  setMockSignedStatus("lotus", moved);
  expect((await resumeSignedUpdates("lotus")).update_notes).toBeNull();
});

it("签名整合包可改用配置，记录沿用当前签名版本，玩家备份与整合包备份可分别清理", async () => {
  const { id, notes } = await subscribe();
  const [latest, previous] = await modpackUpdateHistory(id);
  const path = "config/lotus.toml";
  if (latest.minecraft_to === null) throw new Error("订阅记录应带游戏版本");
  const runtime = { minecraft: latest.minecraft_to, loader: latest.loader_to };
  seedMockSignedSync(id, {
    current: { ...runtime, version: latest.to, notes, files: [{ path, size: 256, hash: "lotus#2", provenance: "bundled", title: null, project_id: null }] },
    previous: { ...runtime, version: previous.to, notes: previous.update_notes, files: [] },
    backupId: "config-pack",
    backedUpAt: latest.at,
  });
  seedMockModpackHistory(id, [{ ...latest, soft_kept: [path] }]);
  seedMockModpackState(id, { modified: [path] });
  expect(await modpackAdoptableFiles(id)).toEqual([path]);
  const result = await adoptModpackFiles({ taskId: "adopt", gameDir: mockGameDir(), id, paths: [path] });
  expect(result.version).toMatchObject({ version_id: "signed-1-12", version_number: "1.4.2" });
  expect((await modpackUpdateHistory(id))[0]).toMatchObject({ kind: "adopt", from: latest.to, to: latest.to, player_backed_up: [path] });
  expect(await modpackAdoptableFiles(id)).toEqual([]);
  expect((await modpackSyncStatus(id)).backups.player_bytes).toBe(256);
  expect(await clearModpackBackups(id, "player")).toMatchObject({ player_bytes: 0, pack: [{ backup_id: "config-pack" }] });
  expect(await clearModpackBackups(id, "pack")).toEqual({ pack: [], player_bytes: 0, total_bytes: 0 });
  expect((await modpackSyncStatus(id)).rollback_target).toBeNull();
});

function revoked(id: string) {
  return { code: "pack_revoked", message: `实例 ${id} 关联的整合包签名密钥已被吊销`, detail: { id, scope: "signer" } };
}

it("签名密钥吊销后即使允许回到已下架版本也拒绝回滚，不改动账本", async () => {
  const { id } = await subscribe();
  setMockSignedStatus(id, { ...await binding(id), state: "signer_revoked" });
  const before = await modpackSyncStatus(id);
  await expect(rollback(id)).rejects.toMatchObject(revoked(id));
  expect(await modpackSyncStatus(id)).toEqual(before);
  expect(await modpackUpdateHistory(id)).toHaveLength(2);
});

it("回滚中断时提示整合包操作未完成，吊销后禁止继续完成但允许撤回", async () => {
  const { id } = await subscribe();
  setMockModpackFault({ kind: "fail_step", step: "modpack_sync_restore", code: "io", message: "回滚中断" });
  await expect(rollback(id)).rejects.toMatchObject({ code: "io" });
  setMockModpackFault(null);
  await expect(clearModpackBackups(id, "all")).rejects.toMatchObject({
    code: "modpack_sync_pending",
    message: `实例 ${id} 上次的整合包操作没有完成，请在实例页的整合包卡上继续完成，或回到中断前的版本`,
    detail: { id, to_version: "signed-1-11" },
  });

  setMockSignedStatus(id, { ...await binding(id), state: "signer_revoked" });
  const gameDir = mockGameDir();
  await expect(finishModpackUpdate({ taskId: "complete", gameDir, id, mode: "complete" })).rejects.toMatchObject(revoked(id));
  expect((await modpackSyncStatus(id)).pending).toMatchObject({ kind: "rollback", to: { version_id: "signed-1-11" } });
  const reverted = await finishModpackUpdate({ taskId: "revert", gameDir, id, mode: "revert" });
  expect(reverted.version.version_id).toBe("signed-1-12");
  expect((await modpackSyncStatus(id)).pending).toBeNull();
  expect((await modpackUpdateHistory(id))[0].kind).toBe("revert");
});
