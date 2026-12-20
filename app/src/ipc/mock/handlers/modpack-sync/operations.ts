import type { InstallPhase } from "../../../../domain/types";
import { IpcError } from "../../../errors";
import { DISTRIBUTION_BLOCKED, type BlockedFileDto, type PackLoader } from "../../../modpack";
import type { ModpackHistoryEntryDto, ModpackSyncOutcomeDto } from "../../../modpack-sync";
import { PACK_REVOKED } from "../../../pack-gate";
import type { SignedStatusDto } from "../../../pack-signed";
import { byCodeUnit } from "../../catalog";
import type { MockSyncFile } from "../../modpack-sync-fixtures";
import type { MockArgs } from "../../types";
import { ensureMockGameDir, tauriArgError } from "../config";
import { argReader, runMockTask } from "../discover";
import { acquireMockInstanceWithBases, mockInheritanceChain, mockInstanceModpack, phase, type MockChainHold } from "../instances";
import { fakeBatch, fakeGroupedBatch, idleStep, loaderTail, paceTick, paceWait, runtimeFiles, walkIdle } from "../modpack";
import { mockSignedPlanDigest, mockSignedStatus, mockSignedVersionId, parseMockSignedVersionId } from "../pack-signed-card";
import {
  requireReady,
  signedBindingOf,
  modpackOf,
  failAt,
  takePlanChanged,
  ensureState,
  faultIs,
  type MockSignedRelease,
  states,
  keyOf,
  ensurePackState,
  pendingError,
  instanceDto,
  sameRuntime,
  runtimeOf,
  sumSizes,
  unreachableFor,
  invalidArgument,
  type SyncState,
  nextId,
} from "./state";
import {
  parseChoices,
  findSyncVersionFor,
  checkedPlan,
  writes,
  appliedVersion,
  releaseRuntime,
  releaseLedger,
  rollbackTarget,
  unreachable,
  listed,
  lowerSet,
  policyOf,
} from "./plan";
import { updateJournal, completePending, differing, ledgerIndex, signedUpdateJournal, rollbackJournal, revertPending, record } from "./journal";

/** 落地那一步（不看取消）等几拍：浏览器预览里看得见这一步。 */
const APPLY_TICKS = 2;

const MOCK_UPDATE_BLOCKED_FILES: readonly BlockedFileDto[] = [
  {
    project_id: 900101,
    file_id: 5001001,
    file_name: "cf-restricted-update.jar",
    web_url: "https://www.curseforge.com/minecraft/mc-mods/cf-restricted-update/files/5001001",
    destination: "mods/cf-restricted-update.jar",
    sha1: "b".repeat(40),
    fingerprint: 0,
    size: 4096,
  },
];

/** 实例此刻的继承链，加上要换上的那一版的原版（与导入一样只占原版那一层）。 */
function basesFor(id: string, minecraft: readonly string[]): string[] {
  return [...mockInheritanceChain(id), ...minecraft];
}

/**
 * 更新的步骤表，与后端同一口径：没换游戏版本与加载器时只下整合包文件（modpack_sync_fetch）；换了的，整合包文件与游戏本体、
 * 加载器合成一批同时下（downloads），Forge、NeoForge 下完再排队、跑处理器。
 */
function updateSteps(runtimeChanged: boolean, loader: PackLoader | null): InstallPhase[] {
  if (!runtimeChanged) return ["modpack_sync_plan", "modpack_sync_fetch", "modpack_sync_apply"];
  return ["modpack_sync_plan", "downloads", ...loaderTail(loader), "modpack_sync_apply"];
}

/** 步骤表里拿文件的那一步，紧跟在算计划之后。 */
function fetchStepOf(steps: readonly InstallPhase[]): "modpack_sync_fetch" | "downloads" {
  const key = steps[1];
  if (key !== "modpack_sync_fetch" && key !== "downloads") throw new Error(`更新的步骤表 ${steps.join()} 第二步不是拿文件`);
  return key;
}

/** 走拿文件那一步：只有整合包文件时单独一批；换了游戏版本或加载器时与游戏本体、加载器合成一批，下完再走加载器余下的几步。 */
async function fetchFiles(taskId: string, steps: readonly InstallPhase[], loader: PackLoader | null, files: { files: number; bytes: number }): Promise<void> {
  if (fetchStepOf(steps) === "modpack_sync_fetch") {
    await fakeBatch(taskId, files);
    return;
  }
  // 更新这条命令里这是头一批下载
  await fakeGroupedBatch(taskId, 0, files, runtimeFiles(loader));
  for (const key of loaderTail(loader)) await walkIdle(taskId, steps, key);
}

export function updateModpack(args: MockArgs): Promise<ModpackSyncOutcomeDto> {
  const read = argReader("update_modpack", args);
  const taskId = read.string("taskId");
  const id = read.string("id");
  const versionId = read.string("versionId");
  const planDigest = read.string("planDigest");
  const confirmed = read.strings("confirmed");
  const choices = parseChoices("update_modpack", args.choices);
  ensureMockGameDir(args, "update_modpack");
  let hold: MockChainHold | null = null;
  return runMockTask(taskId, async () => {
    requireReady(id);
    const binding = signedBindingOf(id);
    if (binding !== null) {
      const target = signedTarget(id, binding, versionId);
      hold = acquireMockInstanceWithBases(id, "installing", basesFor(id, [target.minecraft]));
      return updateSigned(taskId, id, binding, target, planDigest);
    }
    const modpack = modpackOf(id);
    const target = modpack.project_id === null ? undefined : findSyncVersionFor(modpack.project_id, versionId);
    hold = acquireMockInstanceWithBases(id, "installing", basesFor(id, target === undefined ? [] : [target.minecraft]));
    const prelude: InstallPhase[] = ["modpack_sync_plan", "modpack_sync_fetch", "modpack_sync_apply"];
    phase(taskId, prelude, "modpack_sync_plan");
    failAt("modpack_sync_plan");
    await idleStep(taskId);
    // 开工时照计划命令重算一次：哈希不同或有没确认的理由就不更新，交回新的哈希让界面重新取计划
    const plan = checkedPlan(id, versionId, choices, takePlanChanged() ? "changed" : "");
    const unconfirmed = plan.dto.reasons.map((r) => r.key).filter((key) => !confirmed.includes(key));
    if (plan.dto.digest !== planDigest || unconfirmed.length > 0) {
      throw new IpcError("modpack_sync_plan_changed", "要更新的内容与确认时不同，请重新查看后再确认", { digest: plan.dto.digest, unconfirmed });
    }
    const state = ensureState(id, modpack);
    // 补账得出的记录在开工时先存下，与后端一致
    if (plan.backfilled) state.ledger = plan.ledgerBefore;
    const needed = plan.dto.pack_bytes + plan.dto.download_bytes;
    if (faultIs("disk_space")) {
      const available = Math.floor(needed / 4);
      throw new IpcError("modpack_sync_disk_space", `磁盘空间不足：需要 ${needed} 字节，可用 ${available} 字节`, { needed, available });
    }
    const steps = updateSteps(plan.dto.line.change !== "same", plan.target.loader);
    const fetch = fetchStepOf(steps);
    phase(taskId, steps, fetch);
    failAt(fetch);
    if (faultIs("distribution_blocked")) {
      throw new IpcError(DISTRIBUTION_BLOCKED, `有 ${MOCK_UPDATE_BLOCKED_FILES.length} 个文件需要到 CurseForge 网页手动下载`, {
        files: MOCK_UPDATE_BLOCKED_FILES.map((file) => ({ ...file })),
      });
    }
    const downloads = plan.items.filter((i) => writes(i) && (i.desired as MockSyncFile).provenance === "platform").length;
    await fetchFiles(taskId, steps, plan.target.loader, { files: downloads + 1, bytes: needed });
    phase(taskId, steps, "modpack_sync_apply");
    // 从这里起应用日志已经写下：不再理会取消，中途出错留下未完成
    const pending = updateJournal(id, state, plan);
    state.pending = pending;
    failAt("modpack_sync_apply");
    if (faultIs("interrupt")) throw new IpcError("io", `文件 IO 失败: ${id}/mods`, { causes: ["进程在替换文件时被结束"] });
    for (let tick = 0; tick < APPLY_TICKS; tick++) await paceWait();
    return completePending(id, state, pending, false);
  }).finally(() => {
    if (hold !== null) hold.release();
  });
}

/** 签名整合包更新的目标：只能是绑定上见过的那一版，没有见过的（没经假后端订阅）或不是它报 version_unavailable，与后端一致。 */
function signedTarget(id: string, binding: SignedStatusDto, versionId: string): MockSignedRelease {
  const known = states.get(keyOf(id));
  const book = known === undefined ? null : known.signed;
  const seenId = binding.seen_serial === null ? null : mockSignedVersionId(binding.epoch, binding.seen_serial);
  if (book === null || versionId !== seenId || book.seen.version.version_id !== versionId) {
    throw new IpcError("modpack_sync_version_unavailable", `平台上取不到版本 ${versionId}`, { version_id: versionId });
  }
  return book.seen;
}

/**
 * 签名整合包的更新：步骤与平台整合包相同，不算计划，摘要哈希对不上启动前检查交出的那份即报 plan_changed。换了游戏版本或
 * 加载器版本时游戏本体与加载器的文件同整合包文件一起下；更新说明只在目标比已应用的那一版新时才有，与后端一致。
 */
async function updateSigned(taskId: string, id: string, binding: SignedStatusDto, target: MockSignedRelease, planDigest: string): Promise<ModpackSyncOutcomeDto> {
  const prelude: InstallPhase[] = ["modpack_sync_plan", "modpack_sync_fetch", "modpack_sync_apply"];
  phase(taskId, prelude, "modpack_sync_plan");
  failAt("modpack_sync_plan");
  await idleStep(taskId);
  const state = ensurePackState(id);
  if (state.pending !== null) throw pendingError(id, state.pending);
  if (instanceDto(id).isolated === false) {
    throw new IpcError("modpack_sync_isolation_off", `实例 ${id} 未开启版本隔离，就地更新会改到别的实例共用的文件，已停止`, { id });
  }
  const parsed = parseMockSignedVersionId(target.version.version_id);
  if (parsed === null) throw new Error(`mock 签名整合包的版本 id ${target.version.version_id} 不是 signed-<期号>-<序号>`);
  const digest = mockSignedPlanDigest(parsed.serial);
  if (planDigest !== digest) throw new IpcError("modpack_sync_plan_changed", "要更新的内容与确认时不同，请重新查看后再确认", { digest, unconfirmed: [] });
  const current = appliedVersion(id, state);
  const runtime = releaseRuntime(target);
  const steps = updateSteps(!sameRuntime(runtimeOf(id), runtime), runtime.loader);
  const fetch = fetchStepOf(steps);
  phase(taskId, steps, fetch);
  failAt(fetch);
  const fetched = differing(ledgerIndex(releaseLedger(target)), ledgerIndex(state.ledger)).map(([, e]) => e);
  await fetchFiles(taskId, steps, runtime.loader, { files: fetched.length + 1, bytes: sumSizes(fetched) });
  phase(taskId, steps, "modpack_sync_apply");
  // 从这里起应用日志已经写下：不再理会取消，中途出错留下未完成
  const newer = binding.applied_serial === null || parsed.serial > binding.applied_serial;
  const pending = signedUpdateJournal(id, state, current, target, newer ? target.notes : null);
  state.pending = pending;
  failAt("modpack_sync_apply");
  if (faultIs("interrupt")) throw new IpcError("io", `文件 IO 失败: ${id}/mods`, { causes: ["进程在替换文件时被结束"] });
  for (let tick = 0; tick < APPLY_TICKS; tick++) await paceWait();
  return completePending(id, state, pending, false);
}

function parseAllowUnlisted(raw: unknown): boolean {
  if (raw === undefined || raw === null) return false;
  if (typeof raw !== "boolean") throw tauriArgError("rollback_modpack", "allowUnlisted", "expected a boolean");
  return raw;
}

function ensureSignerNotRevoked(id: string): void {
  if (mockSignedStatus(id)?.state === "signer_revoked") {
    throw new IpcError(PACK_REVOKED, `实例 ${id} 关联的整合包签名密钥已被吊销`, { id, scope: "signer" });
  }
}

export function rollbackModpack(args: MockArgs): Promise<ModpackSyncOutcomeDto> {
  const read = argReader("rollback_modpack", args);
  const taskId = read.string("taskId");
  const id = read.string("id");
  const backupId = read.string("backupId");
  const allowUnlisted = parseAllowUnlisted(args.allowUnlisted);
  ensureMockGameDir(args, "rollback_modpack");
  let hold: MockChainHold | null = null;
  return runMockTask(taskId, async () => {
    requireReady(id);
    const modpack = mockInstanceModpack(id);
    const state = ensurePackState(id);
    const backup = rollbackTarget(state);
    hold = acquireMockInstanceWithBases(id, "installing", basesFor(id, backup === null ? [] : [backup.side.runtime.minecraft]));
    if (state.pending !== null) throw pendingError(id, state.pending);
    if (backup === null || backup.backup_id !== backupId) throw new IpcError("modpack_sync_no_backup", "没有可以回到的上一版");
    ensureSignerNotRevoked(id);
    // 勾了「仍然回到此版本」就不再向平台核对，离线也能回去；签名整合包没有平台可核对，与后端一样不核对
    if (modpack !== null && !allowUnlisted) {
      if (unreachableFor("versions")) throw unreachable();
      const versionId = backup.version.version_id;
      const found = modpack.project_id === null ? undefined : findSyncVersionFor(modpack.project_id, versionId);
      if (found === undefined || !listed(found, modpack.version_id, state)) {
        throw new IpcError("modpack_sync_rollback_unlisted", "上一版已不在平台的版本列表中，回到这一版之前需要确认", { version_id: versionId });
      }
    }
    await paceTick(taskId);
    const steps: InstallPhase[] = ["modpack_sync_restore"];
    phase(taskId, steps, "modpack_sync_restore");
    const pending = rollbackJournal(id, state, backup);
    state.pending = pending;
    failAt("modpack_sync_restore");
    for (let tick = 0; tick < APPLY_TICKS; tick++) await paceWait();
    return completePending(id, state, pending, false);
  }).finally(() => {
    if (hold !== null) hold.release();
  });
}

export function finishModpackUpdate(args: MockArgs): Promise<ModpackSyncOutcomeDto> {
  const read = argReader("finish_modpack_update", args);
  const taskId = read.string("taskId");
  const id = read.string("id");
  const mode = read.string("mode");
  if (mode !== "complete" && mode !== "revert") throw invalidArgument("mode", mode, `无法识别的处理方式 ${mode}`);
  ensureMockGameDir(args, "finish_modpack_update");
  let hold: MockChainHold | null = null;
  return runMockTask(taskId, async () => {
    requireReady(id);
    const state = ensurePackState(id);
    const pending = state.pending;
    const ends = pending === null ? [] : [pending.before.side.runtime.minecraft, pending.after.side.runtime.minecraft];
    hold = acquireMockInstanceWithBases(id, "installing", basesFor(id, ends));
    if (pending === null) throw new IpcError("modpack_sync_nothing_pending", `实例 ${id} 没有未完成的更新`, { id });
    if (mode === "complete") ensureSignerNotRevoked(id);
    // 日志从一开始就在：全程不看取消
    const steps: InstallPhase[] = ["modpack_sync_resume"];
    phase(taskId, steps, "modpack_sync_resume");
    failAt("modpack_sync_resume");
    for (let tick = 0; tick < APPLY_TICKS; tick++) await paceWait();
    return mode === "complete" ? completePending(id, state, pending, true) : revertPending(id, state, pending);
  }).finally(() => {
    if (hold !== null) hold.release();
  });
}

/**
 * 此刻可以改用整合包版本的配置：曾在某次更新里保留下来、仍在整合包记录里（不是保持不要）、盘上仍是玩家改过的 soft 落点。
 * 假后端的记录在保留时已记成新版，「盘上与整合包当前那份不同」就是还在 modified 里。
 */
function adoptableOf(state: SyncState): string[] {
  if (state.pending !== null || state.ledger === null) return [];
  const kept = lowerSet(state.history.flatMap((e) => e.soft_kept));
  const modified = lowerSet(state.modified);
  const missing = lowerSet(state.missing);
  return state.ledger.entries
    .filter((e) => {
      const key = e.path.toLowerCase();
      return !e.kept_away && policyOf(e.path) === "soft" && kept.has(key) && modified.has(key) && !missing.has(key);
    })
    .map((e) => e.path)
    .sort(byCodeUnit);
}

export function adoptableFiles(args: MockArgs): string[] {
  const id = argReader("modpack_adoptable_files", args).string("id");
  requireReady(id);
  const state = states.get(keyOf(id));
  return state === undefined ? [] : adoptableOf(state);
}

export function adoptModpackFiles(args: MockArgs): Promise<ModpackSyncOutcomeDto> {
  const read = argReader("adopt_modpack_files", args);
  const taskId = read.string("taskId");
  const id = read.string("id");
  const paths = read.strings("paths");
  if (paths.length === 0) throw new IpcError("invalid_argument", "paths 不能为空");
  ensureMockGameDir(args, "adopt_modpack_files");
  let hold: MockChainHold | null = null;
  return runMockTask(taskId, async () => {
    requireReady(id);
    const state = ensurePackState(id);
    hold = acquireMockInstanceWithBases(id, "installing", basesFor(id, []));
    if (state.pending !== null) throw pendingError(id, state.pending);
    const keys = lowerSet(paths);
    const offered = lowerSet(adoptableOf(state));
    if ([...keys].some((key) => !offered.has(key))) {
      throw new IpcError("modpack_sync_adopt_unavailable", "无法取得所选配置在整合包当前版本中的内容，请重新打开更新记录后再选择，或先更新整合包");
    }
    const ledger = state.ledger;
    if (ledger === null) throw new Error("可改用的配置不为空时整合包记录一定在");
    const current = appliedVersion(id, state);
    const entries = ledger.entries.filter((e) => keys.has(e.path.toLowerCase()));
    const bytes = sumSizes(entries);
    const steps: InstallPhase[] = ["modpack_sync_adopt", "modpack_sync_apply"];
    phase(taskId, steps, "modpack_sync_adopt");
    await fakeBatch(taskId, { files: entries.length, bytes });
    phase(taskId, steps, "modpack_sync_apply");
    for (let tick = 0; tick < APPLY_TICKS; tick++) await paceWait();
    // 盘上换成整合包那份；玩家那份进玩家备份，挂在此刻的回滚目标上，回到上一版时随它一起放回
    state.modified = state.modified.filter((key) => !keys.has(key));
    const now = Date.now();
    const backupId = nextId("adopt-player");
    const target = rollbackTarget(state);
    if (target !== null) state.player = [{ backup_id: backupId, pack_backup_id: target.backup_id, bytes, created_at: now }, ...state.player];
    const runtime = runtimeOf(id);
    const entry: ModpackHistoryEntryDto = {
      id: nextId("adopt"),
      at: now,
      kind: "adopt",
      from: current,
      to: current,
      minecraft_from: runtime.minecraft,
      minecraft_to: runtime.minecraft,
      loader_from: runtime.loader,
      loader_to: runtime.loader,
      added: [],
      updated: [],
      removed: [],
      bundled_changed: [],
      scripts_changed: 0,
      player_backed_up: entries.map((e) => e.path),
      soft_kept: [],
      not_placed: [],
      unlinked: [],
      disabled_maybe_reenabled: [],
      backup_ids: target === null ? [] : [backupId],
      update_notes: null,
    };
    record(state, entry);
    return { instance_id: id, version: current, history_id: entry.id, loader_changed: false, backup_ids: [...entry.backup_ids], unlinked: [] };
  }).finally(() => {
    if (hold !== null) hold.release();
  });
}
