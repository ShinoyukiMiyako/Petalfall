import type { InstanceModpackDto } from "../../../instances";
import type { ModpackUpdateCheckDto, ModpackVersionBriefDto } from "../../../modpack";
import type {
  DelistSignalDto,
  FollowLevel,
  ManagedModDto,
  ModpackBackupUsageDto,
  ModpackHistoryEntryDto,
  ModpackSyncStatusDto,
  ModpackVersionDto,
  PauseReason,
} from "../../../modpack-sync";
import type { SignedStatusDto } from "../../../pack-signed";
import { byCodeUnit } from "../../catalog";
import type { MockArgs } from "../../types";
import { argReader } from "../discover";
import { mockInstanceModpack, requireMockInstanceId, withMockInstance } from "../instances";
import { DISABLED_SUFFIX, ledgerKey, mockInstance, replaceMockPackMods } from "../mods";
import { mockSignedVersionId, recordMockSignedNotes } from "../pack-signed-card";
import {
  unreachableFor,
  faultIs,
  modpackOf,
  ensureState,
  runtimeOf,
  type SyncState,
  freshState,
  type LedgerEntry,
  states,
  keyOf,
  requireReady,
  signedBindingOf,
  peekState,
  sum,
  requirePlatform,
  invalidArgument,
  ensurePackState,
  pendingError,
  type MockSignedRelease,
  type PackSide,
  sumSizes,
  HISTORY_MAX,
} from "./state";
import {
  unreachable,
  syncVersionsFor,
  fetchable,
  CHANNEL_RANK,
  listed,
  onLine,
  findSyncVersionFor,
  entryOf,
  diskView,
  rollbackTarget,
  isModPath,
  baseName,
  diskName,
  currentRef,
  keyFaultError,
  projectVersions,
  buildPlan,
  NO_CHOICES,
  releaseLedger,
  releaseRuntime,
} from "./plan";
import { updateJournal, differing, ledgerIndex } from "./journal";

// ---------------------------------------------------------------- 新版本检查（handlers/modpack 的 check_modpack_update 调）

/**
 * 与后端同一口径：只看平台状态为 listed、发布类型被当前版本放行、发布时刻晚于当前版本的；同一条线上最新的报 newer，
 * 别的线上最新的报 other_line。当前版本不在列表里时按 id 直查一次，取得到是作者收起（current_listed 为 false），
 * 取不到是撤下：记下架信号与暂停。整个工程没了同样按撤下处理。
 */
export function checkMockModpackUpdate(id: string, projectId: string, currentId: string): ModpackUpdateCheckDto {
  if (unreachableFor("check")) throw unreachable();
  const now = Date.now();
  if (faultIs("key_missing")) return { kind: "unreachable", checked_at_ms: now, reason: "key_missing" };
  if (faultIs("key_rejected")) return { kind: "unreachable", checked_at_ms: now, reason: "key_rejected" };
  if (faultIs("platform_malware")) return { kind: "platform_malware", checked_at_ms: now, version_id: currentId };
  const modpack = modpackOf(id);
  const state = ensureState(id, modpack);
  const versions = syncVersionsFor(projectId);
  if (versions === undefined) {
    markDelisted(state, { kind: "project", version_id: currentId, seen_at: now });
    return { kind: "current_missing", checked_at_ms: now, version_id: currentId };
  }
  const current = versions.find((v) => v.brief.version_id === currentId && fetchable(v, currentId));
  if (current === undefined) {
    markDelisted(state, { kind: "version", version_id: currentId, seen_at: now });
    return { kind: "current_missing", checked_at_ms: now, version_id: currentId };
  }
  // 又查得到了：之前记下的撤下信号不再成立；暂停只显示，本步没有恢复入口，留着
  state.delisted = null;
  if (faultIs("content_changed") && !state.modified_versions.includes(currentId)) state.modified_versions.push(currentId);
  const runtime = runtimeOf(id);
  const rank = CHANNEL_RANK[current.brief.release_channel];
  let newer: ModpackVersionBriefDto | null = null;
  let otherLine: ModpackVersionBriefDto | null = null;
  for (const candidate of versions) {
    const brief = candidate.brief;
    if (!listed(candidate, currentId, state) || brief.date_published <= current.brief.date_published || CHANNEL_RANK[brief.release_channel] > rank) continue;
    if (onLine(runtime, brief)) {
      if (newer === null || brief.date_published > newer.date_published) newer = brief;
    } else if (otherLine === null || brief.date_published > otherLine.date_published) {
      otherLine = brief;
    }
  }
  return { kind: "checked", checked_at_ms: now, newer, other_line: otherLine, current_listed: listed(current, currentId, state) };
}

function markDelisted(state: SyncState, signal: DelistSignalDto): void {
  state.delisted = signal;
  state.paused = "delisted";
}

// ---------------------------------------------------------------- 导入时建账（handlers/modpack 的 install_modpack 调）

/**
 * 导入成功的新实例建整合包记录。Modrinth 上夹具里有的版本按那一版的文件清单记；别的来源没有清单，按落进 mods/ 的文件记。
 * 同名实例留下的旧状态一并丢掉：新实例不继承它。
 */
export function recordMockModpackImport(id: string, modpack: InstanceModpackDto): void {
  const state = freshState(modpack);
  const fixture =
    modpack.platform !== null && modpack.project_id !== null && modpack.version_id !== null ? findSyncVersionFor(modpack.project_id, modpack.version_id) : undefined;
  const entries =
    fixture === undefined
      ? mockInstance(id).files.map((f): LedgerEntry => {
          const path = `mods/${ledgerKey(f.file_name)}`;
          return { path, size: f.size, hash: `${path}#import`, provenance: "platform", project_id: null, title: null, kept_away: false };
        })
      : fixture.files.map((f) => entryOf(f, false));
  state.ledger = { origin: "import", entries };
  states.set(keyOf(id), state);
}

// ---------------------------------------------------------------- 命令

/**
 * 签名整合包的状态，与后端同一口径：版本取账本记着的那一版，没有账本时按绑定上已应用的那一版；跟随级别固定为自动，暂停看
 * 绑定；游戏版本与加载器只在有账本时才给。
 */
function signedSyncStatus(id: string, binding: SignedStatusDto): ModpackSyncStatusDto {
  const known = states.get(keyOf(id));
  const state = known === undefined ? freshState({ platform: null }) : known;
  const book = state.signed;
  const runtime = state.ledger === null ? null : runtimeOf(id);
  const applied = binding.applied_serial === null ? null : { version_id: mockSignedVersionId(binding.epoch, binding.applied_serial), version_number: null, name: null, published_at: null };
  return {
    ...localStatus(id, state),
    platform: null,
    project_id: null,
    current: book === null ? applied : book.current,
    minecraft: runtime === null ? null : runtime.minecraft,
    loader: runtime === null ? null : runtime.loader,
    pack_sha512_known: false,
    level: "auto",
    delay_24h: false,
    paused: binding.paused ? "rollback" : null,
    delisted: null,
    modified_versions: [],
  };
}

/** 两种整合包共用的本机部分：账本来历、未完成的操作、备份与回滚目标、来自整合包的 Mod。 */
function localStatus(id: string, state: SyncState): Pick<ModpackSyncStatusDto, "ledger" | "pending" | "backups" | "rollback_target" | "managed_mods"> {
  const disk = diskView(id, state);
  const target = rollbackTarget(state);
  const managed: ManagedModDto[] =
    state.pending !== null || state.ledger === null
      ? []
      : state.ledger.entries
          .filter((e) => isModPath(e.path) && !e.kept_away && disk.mods.has(e.path.toLowerCase()))
          .map((e) => {
            const key = e.path.toLowerCase();
            return { path: e.path, file_name: baseName(e.path), disabled: (diskName(disk, key) as string).endsWith(DISABLED_SUFFIX), modified: disk.modified.has(key), project_id: e.project_id };
          });
  return {
    ledger: state.ledger === null ? null : state.ledger.origin,
    pending: state.pending === null ? null : { kind: state.pending.kind, from: state.pending.from, to: state.pending.to, created_at: state.pending.created_at },
    backups: usageOf(state),
    rollback_target: target === null ? null : { backup_id: target.backup_id, version: target.version },
    managed_mods: managed,
  };
}

export function syncStatus(args: MockArgs): ModpackSyncStatusDto {
  const id = argReader("modpack_sync_status", args).string("id");
  requireReady(id);
  const binding = signedBindingOf(id);
  if (binding !== null) return signedSyncStatus(id, binding);
  const modpack = modpackOf(id);
  const state = peekState(id, modpack);
  const runtime = runtimeOf(id);
  return {
    ...localStatus(id, state),
    platform: modpack.platform,
    project_id: modpack.project_id,
    current: currentRef(modpack),
    minecraft: runtime.minecraft,
    loader: runtime.loader,
    pack_sha512_known: state.ledger !== null && state.ledger.origin === "import",
    level: state.level,
    delay_24h: state.delay_24h ?? false,
    paused: state.paused,
    delisted: state.delisted,
    modified_versions: [...state.modified_versions],
  };
}

function usageOf(state: SyncState): ModpackBackupUsageDto {
  const pack = state.backups.map((b) => ({ backup_id: b.backup_id, version: b.version, bytes: b.bytes, created_at: b.created_at }));
  const playerBytes = sum(state.player.map((p) => p.bytes));
  return { pack, player_bytes: playerBytes, total_bytes: sum(pack.map((p) => p.bytes)) + playerBytes };
}

export function listVersions(args: MockArgs): ModpackVersionDto[] {
  const id = argReader("list_modpack_versions", args).string("id");
  requireReady(id);
  const { modpack, projectId, versionId } = requirePlatform(id);
  const keyError = keyFaultError();
  if (keyError !== null) throw keyError;
  if (unreachableFor("versions")) throw unreachable();
  const versions = projectVersions(projectId);
  const state = peekState(id, modpack);
  const runtime = runtimeOf(id);
  const current = versions.find((v) => v.brief.version_id === versionId);
  return versions
    .filter((v) => listed(v, versionId, state))
    .sort((a, b) => byCodeUnit(b.brief.date_published, a.brief.date_published))
    .map((v) => ({
      version: v.brief,
      same_line: onLine(runtime, v.brief),
      current: v.brief.version_id === versionId,
      newer: current !== undefined && v.brief.date_published > current.brief.date_published,
      modified_after_publish: state.modified_versions.includes(v.brief.version_id),
    }));
}

export function updateHistory(args: MockArgs): ModpackHistoryEntryDto[] {
  const id = argReader("modpack_update_history", args).string("id");
  requireMockInstanceId(id);
  const state = states.get(keyOf(id));
  return state === undefined ? [] : state.history;
}

const BACKUP_CLEARS = ["pack", "player", "all"] as const;

export function clearBackups(args: MockArgs): ModpackBackupUsageDto {
  const read = argReader("clear_modpack_backups", args);
  const id = read.string("id");
  const which = read.string("which");
  if (!(BACKUP_CLEARS as readonly string[]).includes(which)) throw invalidArgument("which", which, `无法识别的备份类别 ${which}`);
  return withMockInstance(id, "modifying", () => {
    requireReady(id);
    const state = ensurePackState(id);
    // 应用日志的移出位置就在备份区里，清掉就撤不回去了
    if (state.pending !== null) throw pendingError(id, state.pending);
    if (which !== "player") state.backups = [];
    if (which !== "pack") state.player = [];
    return usageOf(state);
  });
}

export function setFollowLevel(args: MockArgs): null {
  const read = argReader("set_modpack_follow_level", args);
  const id = read.string("id");
  const level = read.string("level");
  if (level !== "none" && level !== "prompt") throw invalidArgument("level", level, `跟随级别不能设为 ${level}`);
  return withMockInstance(id, "modifying", () => {
    requireReady(id);
    const modpack = modpackOf(id);
    // 本地文件导入的没有平台可查，只能不跟随
    if (modpack.platform === null && level !== "none") throw invalidArgument("level", level, `跟随级别不能设为 ${level}`);
    const state = ensureState(id, modpack);
    state.level = level;
    // 与真后端一致：「提示」级别下暂停不起作用，选「提示」即恢复跟随；「不跟随」保留暂停
    if (level === "prompt") state.paused = null;
    return null;
  });
}

/** 模拟后端没有平台可问：本地文件导入的实例一律按平台上没有处理，什么都不写。 */
export function identifyOrigin(args: MockArgs): boolean {
  const read = argReader("identify_modpack_origin", args);
  requireReady(read.string("id"));
  return false;
}

// ---------------------------------------------------------------- 测试与开发用的造数据入口

export interface MockModpackSeed {
  level?: FollowLevel;
  delay24h?: boolean;
  paused?: PauseReason | null;
  delisted?: DelistSignalDto | null;
  modifiedVersions?: string[];
  /** null：丢掉整合包记录，当作升级前导入、还没补账的老实例。 */
  ledger?: null;
  /** 玩家在盘上改过的落点。 */
  modified?: string[];
  /** 盘上已经没有的落点；mods/ 下的 jar 同时从 Mod 领域的文件表里删掉。 */
  missing?: string[];
  /** 一次停在替换文件那一步的更新：目标版本 id，以及继续完成或回到中断前时对不上的文件。 */
  pending?: { to: string; unlinked?: string[] };
}

/** 直接改一个实例的就地更新状态（包括构造中断在替换阶段的未完成状态）。实例要已经装好、带整合包记录。 */
export function seedMockModpackState(id: string, seed: MockModpackSeed): void {
  requireReady(id);
  const state = ensurePackState(id);
  if (seed.level !== undefined) state.level = seed.level;
  if (seed.delay24h !== undefined) state.delay_24h = seed.delay24h;
  if (seed.paused !== undefined) state.paused = seed.paused;
  if (seed.delisted !== undefined) state.delisted = seed.delisted;
  if (seed.modifiedVersions !== undefined) state.modified_versions = [...seed.modifiedVersions];
  if (seed.ledger === null) state.ledger = null;
  if (seed.modified !== undefined) state.modified = [...new Set([...state.modified, ...seed.modified.map((p) => p.toLowerCase())])];
  if (seed.missing !== undefined) {
    const disk = diskView(id, state);
    const gone = seed.missing.filter((p) => isModPath(p)).map((p) => {
      const name = diskName(disk, p.toLowerCase());
      if (name === null) throw new Error(`mock 实例 ${id} 的 mods 里本来就没有 ${p}`);
      return name;
    });
    if (gone.length > 0) {
      const runtime = runtimeOf(id);
      replaceMockPackMods(id, { add: [], remove: gone, mcVersion: runtime.minecraft, loaders: runtime.loader === null ? [] : [runtime.loader.kind] });
    }
    const others = seed.missing.filter((p) => !isModPath(p)).map((p) => p.toLowerCase());
    state.missing = [...new Set([...state.missing, ...others])];
  }
  if (seed.pending !== undefined) {
    if (state.pending !== null) throw new Error(`mock 实例 ${id} 已有未完成的整合包操作`);
    const { modpack, projectId } = requirePlatform(id);
    const target = findSyncVersionFor(projectId, seed.pending.to);
    if (target === undefined) throw new Error(`夹具里没有版本 ${seed.pending.to}`);
    const plan = buildPlan(id, state, modpack, target, NO_CHOICES, "");
    if (plan.backfilled) state.ledger = plan.ledgerBefore;
    const pending = updateJournal(id, state, plan);
    state.pending = { ...pending, unlinked: seed.pending.unlinked === undefined ? [] : [...seed.pending.unlinked] };
  }
}

/**
 * 订阅自托管签名整合包之后种下就地更新的状态：账本记着订阅的这一版，它也是绑定上见过的那一版；上一版换下的文件留在一份
 * pack 类备份里，「回到上一版」才有目标。同名实例留下的旧状态一并丢掉。
 */
export function seedMockSignedSync(id: string, seed: { current: MockSignedRelease; previous: MockSignedRelease; backupId: string; backedUpAt: number }): void {
  requireReady(id);
  const { current, previous } = seed;
  const state = freshState({ platform: null });
  const previousLedger = releaseLedger(previous);
  state.ledger = releaseLedger(current);
  const side: PackSide = { version: previous.version, runtime: releaseRuntime(previous), ledger: previousLedger, modified: [], missing: [], mods: [] };
  const replaced = differing(ledgerIndex(previousLedger), ledgerIndex(state.ledger)).map(([, e]) => e);
  state.backups = [{ backup_id: seed.backupId, version: previous.version, bytes: sumSizes(replaced), created_at: seed.backedUpAt, side }];
  state.signed = { current: current.version, seen: current };
  recordMockSignedNotes(id, current.notes);
  states.set(keyOf(id), state);
}

/** 给实例种几条更新记录（新的在前），排在已有的记录前面。自托管签名整合包订阅之前的更新记录只能这样来。 */
export function seedMockModpackHistory(id: string, entries: readonly ModpackHistoryEntryDto[]): void {
  requireMockInstanceId(id);
  const known = states.get(keyOf(id));
  const modpack = mockInstanceModpack(id);
  const state = known === undefined ? freshState({ platform: modpack === null ? null : modpack.platform }) : known;
  state.history = [...structuredClone(entries), ...state.history].slice(0, HISTORY_MAX);
  states.set(keyOf(id), state);
}

/** 同步来自 pack-gate 假后端的自动跟随与 24 小时延迟设置。 */
export function syncMockAutoFollowState(id: string, patch: { level?: FollowLevel; delay24h?: boolean; clearPause?: boolean }): void {
  const modpack = mockInstanceModpack(id);
  if (modpack === null) return;
  const state = ensureState(id, modpack);
  if (patch.level !== undefined) state.level = patch.level;
  if (patch.delay24h !== undefined) state.delay_24h = patch.delay24h;
  if (patch.clearPause) state.paused = null;
}
