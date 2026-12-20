import type { HistoryModDto, ModpackHistoryEntryDto, ModpackSyncOutcomeDto, PackVersionRefDto, PlanModDto } from "../../../modpack-sync";
import { byCodeUnit } from "../../catalog";
import type { MockSyncFile } from "../../modpack-sync-fixtures";
import { setMockInstanceModpack, setMockInstanceVersion } from "../instances";
import { ledgerKey, mockInstance, replaceMockPackMods } from "../mods";
import { parseMockSignedVersionId, settleMockSignedApply } from "../pack-signed-card";
import {
  type SyncState,
  type Books,
  type Ledger,
  type LedgerEntry,
  type PendingApply,
  nextId,
  type PackSide,
  type PackBackup,
  sumSizes,
  type PlayerBackup,
  type MockSignedRelease,
  runtimeOf,
  modpackOf,
  HISTORY_MAX,
  type Runtime,
  sameRuntime,
} from "./state";
import {
  isModPath,
  type DiskView,
  diskName,
  type MockPlan,
  diskView,
  writes,
  entryOf,
  baseName,
  refOf,
  isScriptPath,
  releaseLedger,
  releaseRuntime,
  appliedVersion,
  lowerSet,
} from "./plan";

/** pack 类备份留几份。 */
const PACK_BACKUPS_KEPT = 2;

function booksOf(state: SyncState): Books {
  return { backups: [...state.backups], player: [...state.player], paused: state.paused };
}

function modKeysOf(ledger: Ledger | null): string[] {
  return ledger === null ? [] : ledger.entries.filter((e) => isModPath(e.path)).map((e) => e.path.toLowerCase());
}

/** 盘上这些落点的文件名（不在盘上的略过）。 */
function namesOnDisk(disk: DiskView, keys: Iterable<string>): string[] {
  const names: string[] = [];
  for (const key of new Set(keys)) {
    const name = diskName(disk, key);
    if (name !== null) names.push(name);
  }
  return names.sort(byCodeUnit);
}

function historyModOf(file: PlanModDto | LedgerEntry): HistoryModDto {
  return { path: file.path, project_id: file.project_id, title: file.title, provenance: file.provenance };
}

/** 一次更新的未完成：两端的整份状态、做完时的备份与暂停、要写的更新记录。 */
export function updateJournal(id: string, state: SyncState, plan: MockPlan): PendingApply {
  const now = Date.now();
  const updateId = nextId("update");
  const disk = diskView(id, state);
  const modKeys = plan.items.filter((i) => isModPath(i.key)).map((i) => i.key);
  const before: PackSide = {
    version: plan.from,
    runtime: plan.runtime,
    ledger: plan.ledgerBefore,
    modified: [...state.modified],
    missing: [...state.missing],
    mods: namesOnDisk(disk, modKeys),
  };
  const entries: LedgerEntry[] = [];
  const afterMods: string[] = [];
  const touched = new Set<string>();
  for (const item of plan.items) {
    const d = item.desired;
    const l = item.entry;
    if (writes(item)) {
      entries.push(entryOf(d as MockSyncFile, false));
      touched.add(item.key);
    } else if (item.action === "keep") {
      // 保留下来的配置以新版为基线，盘上照旧与记录不同；保持不要的照旧不在盘上
      if (l !== null) entries.push({ ...l, hash: (d as MockSyncFile).hash, size: (d as MockSyncFile).size });
      else if (item.softKept) entries.push(entryOf(d as MockSyncFile, false));
    } else if ((item.action === "none" || item.action === "skip") && l !== null) {
      entries.push(l);
    } else if (item.action === "remove" || item.action === "unlink" || item.action === "drop") {
      touched.add(item.key);
    }
    if (!isModPath(item.key)) continue;
    if (item.action === "add") afterMods.push(baseName((d as MockSyncFile).path));
    else if (item.action !== "remove" && item.action !== "drop" && item.onDiskAs !== null) afterMods.push(item.onDiskAs);
  }
  const after: PackSide = {
    version: refOf(plan.target),
    runtime: { minecraft: plan.target.minecraft, loader: { ...plan.target.loader } },
    ledger: { origin: plan.ledgerBefore.origin, entries },
    modified: state.modified.filter((k) => !touched.has(k)),
    missing: state.missing.filter((k) => !touched.has(k)),
    mods: afterMods.sort(byCodeUnit),
  };
  const packStash = plan.items.filter((i) => (i.action === "replace_pack" || i.action === "remove") && i.entry !== null).map((i) => i.entry as LedgerEntry);
  const playerStash = plan.items.filter((i) => i.action === "replace_player").map((i) => (i.entry !== null ? i.entry : (i.desired as MockSyncFile)));
  const packBackup: PackBackup = { backup_id: `${updateId}-pack`, version: plan.from, bytes: sumSizes(packStash), created_at: now, side: before };
  // 玩家改过的文件单放一份，没换下玩家的文件就不生成
  const playerBackup: PlayerBackup | null =
    playerStash.length === 0 ? null : { backup_id: `${updateId}-player`, pack_backup_id: packBackup.backup_id, bytes: sumSizes(playerStash), created_at: now };
  const downgrade = plan.dto.reasons.some((r) => r.kind === "downgrade");
  const books: Books = {
    backups: [packBackup, ...state.backups].slice(0, PACK_BACKUPS_KEPT),
    player: playerBackup === null ? [...state.player] : [playerBackup, ...state.player],
    paused: downgrade ? "downgrade" : state.paused,
  };
  const dto = plan.dto;
  const entry: ModpackHistoryEntryDto = {
    id: updateId,
    at: now,
    kind: "update",
    from: plan.from,
    to: dto.target,
    minecraft_from: plan.runtime.minecraft,
    minecraft_to: plan.target.minecraft,
    loader_from: plan.runtime.loader,
    loader_to: { ...plan.target.loader },
    added: dto.added.map(historyModOf),
    updated: dto.updated.map(historyModOf),
    removed: dto.removed.map(historyModOf),
    bundled_changed: [...dto.bundled_changed],
    scripts_changed: dto.scripts_changed,
    player_backed_up: [...dto.player_replaced],
    soft_kept: [...dto.soft_kept],
    not_placed: [...dto.not_placed],
    unlinked: [],
    disabled_maybe_reenabled: [...dto.disabled_maybe_reenabled],
    backup_ids: playerBackup === null ? [packBackup.backup_id] : [packBackup.backup_id, playerBackup.backup_id],
    update_notes: null,
  };
  return { kind: "update", from: plan.from, to: dto.target, created_at: now, before: { side: before, books: booksOf(state) }, after: { side: after, books }, entry, unlinked: [] };
}

export function ledgerIndex(ledger: Ledger | null): Map<string, LedgerEntry> {
  return new Map((ledger === null ? [] : ledger.entries).map((e) => [e.path.toLowerCase(), e]));
}

/** from 里换成 to 之后内容会变的落点：to 里没有，或两边内容不同。 */
export function differing(from: Map<string, LedgerEntry>, to: Map<string, LedgerEntry>): [string, LedgerEntry][] {
  return [...from.entries()].filter(([key, e]) => {
    const other = to.get(key);
    return other === undefined || other.hash !== e.hash;
  });
}

/** 整合包记录从 present 换成 incoming 时，更新记录里列的变更。 */
function ledgerChanges(
  present: Map<string, LedgerEntry>,
  incoming: Map<string, LedgerEntry>,
): Pick<ModpackHistoryEntryDto, "added" | "updated" | "removed" | "bundled_changed" | "scripts_changed"> {
  const arriving = differing(incoming, present);
  const arrivingMods = arriving.filter(([key]) => isModPath(key));
  return {
    added: arrivingMods.filter(([key]) => !present.has(key)).map(([, e]) => historyModOf(e)),
    updated: arrivingMods.filter(([key]) => present.has(key)).map(([, e]) => historyModOf(e)),
    removed: [...present.entries()].filter(([key]) => isModPath(key) && !incoming.has(key)).map(([, e]) => historyModOf(e)),
    bundled_changed: arriving.filter(([, e]) => e.provenance !== "platform").map(([, e]) => e.path),
    scripts_changed: arriving.filter(([key]) => isScriptPath(key)).length,
  };
}

/**
 * 签名整合包一次更新的未完成：换上服主那一版的整合包记录、游戏版本与加载器，此刻的状态进一份 pack 类备份。浏览器里没有
 * 磁盘，mods/ 里的文件不动。
 */
export function signedUpdateJournal(id: string, state: SyncState, current: PackVersionRefDto, target: MockSignedRelease, notes: string | null): PendingApply {
  const now = Date.now();
  const updateId = nextId("update");
  const runtime = runtimeOf(id);
  const ledger = releaseLedger(target);
  const mods = namesOnDisk(diskView(id, state), [...modKeysOf(state.ledger), ...modKeysOf(ledger)]);
  const before: PackSide = { version: current, runtime, ledger: state.ledger, modified: [...state.modified], missing: [...state.missing], mods };
  const after: PackSide = { version: target.version, runtime: releaseRuntime(target), ledger, modified: [...state.modified], missing: [...state.missing], mods };
  const present = ledgerIndex(state.ledger);
  const incoming = ledgerIndex(ledger);
  const stashed = differing(present, incoming).map(([, e]) => e);
  const packBackup: PackBackup = { backup_id: `${updateId}-pack`, version: current, bytes: sumSizes(stashed), created_at: now, side: before };
  // 与结算绑定一致：签名整合包更新之后不再暂停
  const books: Books = { backups: [packBackup, ...state.backups].slice(0, PACK_BACKUPS_KEPT), player: [...state.player], paused: null };
  const entry: ModpackHistoryEntryDto = {
    id: updateId,
    at: now,
    kind: "update",
    from: current,
    to: target.version,
    minecraft_from: runtime.minecraft,
    minecraft_to: target.minecraft,
    loader_from: runtime.loader,
    loader_to: target.loader === null ? null : { ...target.loader },
    ...ledgerChanges(present, incoming),
    player_backed_up: [],
    soft_kept: [],
    not_placed: [],
    unlinked: [],
    disabled_maybe_reenabled: [],
    backup_ids: [packBackup.backup_id],
    update_notes: notes,
  };
  return { kind: "update", from: current, to: target.version, created_at: now, before: { side: before, books: booksOf(state) }, after: { side: after, books }, entry, unlinked: [] };
}

/** 回到上一版的未完成：此刻的状态进一份新的 pack 类备份，换上那份备份里的状态。 */
export function rollbackJournal(id: string, state: SyncState, backup: PackBackup): PendingApply {
  const now = Date.now();
  const rollbackId = nextId("rollback");
  const disk = diskView(id, state);
  const current = appliedVersion(id, state);
  const runtime = runtimeOf(id);
  const scope = [...modKeysOf(state.ledger), ...modKeysOf(backup.side.ledger), ...backup.side.mods.map((n) => `mods/${ledgerKey(n)}`.toLowerCase())];
  const side: PackSide = { version: current, runtime, ledger: state.ledger, modified: [...state.modified], missing: [...state.missing], mods: namesOnDisk(disk, scope) };
  const present = ledgerIndex(state.ledger);
  const restored = ledgerIndex(backup.side.ledger);
  const stashed = differing(present, restored).map(([, e]) => e);
  const fresh: PackBackup = { backup_id: `${rollbackId}-pack`, version: current, bytes: sumSizes(stashed), created_at: now, side };
  const books: Books = {
    backups: [fresh, ...state.backups.filter((b) => b.backup_id !== backup.backup_id)].slice(0, PACK_BACKUPS_KEPT),
    player: state.player.filter((p) => p.pack_backup_id !== backup.backup_id),
    paused: "rollback",
  };
  const entry: ModpackHistoryEntryDto = {
    id: rollbackId,
    at: now,
    kind: "rollback",
    from: current,
    to: backup.version,
    minecraft_from: runtime.minecraft,
    minecraft_to: backup.side.runtime.minecraft,
    loader_from: runtime.loader,
    loader_to: backup.side.runtime.loader,
    ...ledgerChanges(present, restored),
    player_backed_up: [],
    soft_kept: [],
    not_placed: [],
    unlinked: [],
    disabled_maybe_reenabled: [],
    backup_ids: [fresh.backup_id],
    update_notes: null,
  };
  return { kind: "rollback", from: current, to: backup.version, created_at: now, before: { side, books: booksOf(state) }, after: { side: backup.side, books }, entry, unlinked: [] };
}

/**
 * 把实例换成 side 那份状态：整合包记录与版本、mods/ 里相关的文件、整合包记录与盘上的两张表，连同账。签名整合包没有平台
 * 整合包记录，版本记进状态，游戏版本与加载器直接改实例。
 */
function applySide(id: string, state: SyncState, target: { side: PackSide; books: Books }): void {
  const { side, books } = target;
  const loader = side.runtime.loader;
  if (state.signed !== null) {
    state.signed = { ...state.signed, current: side.version };
    setMockInstanceVersion(id, { mc_version: side.runtime.minecraft, loader: loader === null ? null : loader.kind, loader_version: loader === null ? null : loader.version, optifine: null });
  } else {
    const modpack = modpackOf(id);
    setMockInstanceModpack(id, { ...modpack, version_id: side.version.version_id, version: side.version.version_number }, { mcVersion: side.runtime.minecraft, loader: loader === null ? null : { ...loader } });
  }
  const scope = new Set([...modKeysOf(state.ledger), ...modKeysOf(side.ledger), ...side.mods.map((n) => `mods/${ledgerKey(n)}`.toLowerCase())]);
  const files = mockInstance(id).files;
  const wanted = new Set(side.mods);
  const present = new Set(files.map((f) => f.file_name));
  const remove = files.filter((f) => scope.has(`mods/${ledgerKey(f.file_name)}`.toLowerCase()) && !wanted.has(f.file_name)).map((f) => f.file_name);
  const sizes = new Map((side.ledger === null ? [] : side.ledger.entries).map((e) => [e.path.toLowerCase(), e.size]));
  const add = side.mods
    .filter((name) => !present.has(name))
    .map((name) => {
      const size = sizes.get(`mods/${ledgerKey(name)}`.toLowerCase());
      if (size === undefined) throw new Error(`mock 整合包记录里没有 ${name} 的大小`);
      return { file_name: name, size };
    });
  replaceMockPackMods(id, { add, remove, mcVersion: side.runtime.minecraft, loaders: loader === null ? [] : [loader.kind] });
  state.ledger = side.ledger;
  state.modified = [...side.modified];
  state.missing = [...side.missing];
  state.backups = [...books.backups];
  state.player = [...books.player];
  state.paused = books.paused;
}

export function record(state: SyncState, entry: ModpackHistoryEntryDto): void {
  state.history = [entry, ...state.history].slice(0, HISTORY_MAX);
}

function outcomeOf(id: string, before: Runtime, side: PackSide, entry: ModpackHistoryEntryDto): ModpackSyncOutcomeDto {
  return {
    instance_id: id,
    version: side.version,
    history_id: entry.id,
    loader_changed: !sameRuntime(before, side.runtime),
    backup_ids: [...entry.backup_ids],
    unlinked: [...entry.unlinked],
  };
}

/** 两次核对都对不上的文件不碰，移出整合包记录。 */
function dropUnlinked(state: SyncState, unlinked: readonly string[]): void {
  if (unlinked.length === 0 || state.ledger === null) return;
  const keys = lowerSet(unlinked);
  state.ledger = { ...state.ledger, entries: state.ledger.entries.filter((e) => !keys.has(e.path.toLowerCase())) };
}

/**
 * 未完成的那次操作照原计划做完；finishing 为真时是玩家点了「继续完成」，记录的种类改为 finish。改用配置不换版本，
 * 与后端一样仍记作 adopt。
 */
export function completePending(id: string, state: SyncState, pending: PendingApply, finishing: boolean): ModpackSyncOutcomeDto {
  const before = runtimeOf(id);
  applySide(id, state, pending.after);
  dropUnlinked(state, pending.unlinked);
  const kind = pending.entry.kind === "adopt" ? "adopt" : "finish";
  const entry: ModpackHistoryEntryDto = finishing ? { ...pending.entry, id: nextId("finish"), at: Date.now(), kind, unlinked: [...pending.unlinked] } : pending.entry;
  record(state, entry);
  state.pending = null;
  if (state.signed !== null) {
    const applied = parseMockSignedVersionId(pending.to.version_id);
    if (applied === null) throw new Error(`mock 签名整合包的版本 id ${pending.to.version_id} 不是 signed-<期号>-<序号>`);
    settleMockSignedApply(id, applied.serial, pending.kind);
  }
  return outcomeOf(id, before, pending.after.side, entry);
}

/** 未完成的那次操作撤回：换回中断前的状态，这次的备份一并丢掉。 */
export function revertPending(id: string, state: SyncState, pending: PendingApply): ModpackSyncOutcomeDto {
  const before = runtimeOf(id);
  applySide(id, state, pending.before);
  dropUnlinked(state, pending.unlinked);
  const to = pending.before.side;
  const entry: ModpackHistoryEntryDto = {
    id: nextId("revert"),
    at: Date.now(),
    kind: "revert",
    from: pending.to,
    to: to.version,
    minecraft_from: pending.after.side.runtime.minecraft,
    minecraft_to: to.runtime.minecraft,
    loader_from: pending.after.side.runtime.loader,
    loader_to: to.runtime.loader,
    added: [],
    updated: [],
    removed: [],
    bundled_changed: [],
    scripts_changed: 0,
    player_backed_up: [],
    soft_kept: [],
    not_placed: [],
    unlinked: [...pending.unlinked],
    disabled_maybe_reenabled: [],
    backup_ids: [],
    update_notes: null,
  };
  record(state, entry);
  state.pending = null;
  return outcomeOf(id, before, to, entry);
}
