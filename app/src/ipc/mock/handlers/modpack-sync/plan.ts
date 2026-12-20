import { IpcError } from "../../../errors";
import type { InstanceModpackDto } from "../../../instances";
import { PACK_FILE_UNAVAILABLE, type ModpackVersionBriefDto } from "../../../modpack";
import type {
  BackfillDto,
  ConfirmReasonDto,
  GateRule,
  ModpackPlanDto,
  PackLineDto,
  PackVersionRefDto,
  PlanChoicesDto,
  PlanLineDto,
  PlanModDto,
} from "../../../modpack-sync";
import type { ReleaseChannel } from "../../../mods";
import { byCodeUnit } from "../../catalog";
import { findMockSyncVersion, FO_PROJECT_ID, mockStableHex, mockSyncVersions, type MockSyncFile, type MockSyncVersion } from "../../modpack-sync-fixtures";
import type { MockArgs } from "../../types";
import { tauriArgError } from "../config";
import { argReader, runMockTask } from "../discover";
import { acquireMockInstance } from "../instances";
import { idleStep } from "../modpack";
import { DISABLED_SUFFIX, ledgerKey, mockInstance } from "../mods";
import {
  type SyncState,
  modpackOf,
  type MockSignedRelease,
  type Runtime,
  type Ledger,
  faultIs,
  type PackBackup,
  fault,
  type LedgerEntry,
  runtimeOf,
  sumSizes,
  requireReady,
  peekState,
  pendingError,
  requirePlatform,
  instanceDto,
  unreachableFor,
} from "./state";

/** 与后端的大下载阈值一致（1 GiB）。 */
const LARGE_DOWNLOAD_BYTES = 1 << 30;

/** CurseForge 版本的 Fabulously Optimized 工程号（与 catalog.ts 同一条）。 */
export const FO_CF_PROJECT_ID = "396246";

const CF_VERSION_MAP: readonly { from: string; id: string; date: string }[] = [
  { from: "fo-641", id: "5880001", date: "2026-10-25T06:00:00Z" },
  { from: "fo-650", id: "5880002", date: "2026-11-20T06:00:00Z" },
  { from: "fo-651", id: "5880003", date: "2026-11-24T06:00:00Z" },
];

const CF_VERSIONS: readonly MockSyncVersion[] = CF_VERSION_MAP.map(({ from, id, date }) => {
  const base = findMockSyncVersion(FO_PROJECT_ID, from);
  if (base === undefined) throw new Error(`夹具缺少基础版本 ${from}`);
  return {
    ...base,
    brief: { ...base.brief, version_id: id, date_published: date },
    sha512: mockStableHex(`cf-pack:${id}`, 128),
  };
});

export function syncVersionsFor(projectId: string): readonly MockSyncVersion[] | undefined {
  if (projectId === FO_CF_PROJECT_ID) return CF_VERSIONS;
  return mockSyncVersions(projectId);
}

export function findSyncVersionFor(projectId: string, versionId: string): MockSyncVersion | undefined {
  const versions = syncVersionsFor(projectId);
  return versions === undefined ? undefined : versions.find((v) => v.brief.version_id === versionId);
}

/** 要落地的操作开工时实例的整合包版本：签名整合包取账本记着的那一版，平台整合包取整合包记录。 */
export function appliedVersion(id: string, state: SyncState): PackVersionRefDto {
  return state.signed !== null ? state.signed.current : requireCurrent(modpackOf(id));
}

export function releaseRuntime(release: MockSignedRelease): Runtime {
  return { minecraft: release.minecraft, loader: release.loader === null ? null : { ...release.loader } };
}

/** 照服主那一版写下的整合包记录：签名整合包的账本与订阅一样算导入来的。 */
export function releaseLedger(release: MockSignedRelease): Ledger {
  return { origin: "import", entries: release.files.map((f) => entryOf(f, false)) };
}

export function keyFaultError(): IpcError | null {
  if (faultIs("key_missing")) return new IpcError("curseforge_key_missing", "缺少 CurseForge API 密钥");
  if (faultIs("key_rejected")) return new IpcError("curseforge_key_rejected", "CurseForge 拒绝了当前 API 密钥");
  return null;
}

export function unreachable(): IpcError {
  return new IpcError("mod_platform_failed", "Modrinth 请求失败: 无法连接到服务器", { network: "connect", causes: ["无法连接到 api.modrinth.com"] });
}

/** 夹具里没有的工程：平台那边是 404。 */
export function projectVersions(projectId: string): readonly MockSyncVersion[] {
  const versions = syncVersionsFor(projectId);
  if (versions === undefined) throw new IpcError("mod_platform_failed", "平台请求失败: HTTP 404", { status: 404 });
  return versions;
}

export function refOf(version: MockSyncVersion): PackVersionRefDto {
  return { version_id: version.brief.version_id, version_number: version.brief.version_number, name: version.brief.name, published_at: version.brief.date_published };
}

/** 实例此刻的整合包版本：版本号取整合包记录，名称与发布时刻取版本表（不在表里的不知道）。 */
export function currentRef(modpack: InstanceModpackDto): PackVersionRefDto | null {
  if (modpack.version_id === null) return null;
  const known = modpack.project_id === null ? undefined : findSyncVersionFor(modpack.project_id, modpack.version_id);
  return {
    version_id: modpack.version_id,
    version_number: modpack.version,
    name: known === undefined ? null : known.brief.name,
    published_at: known === undefined ? null : known.brief.date_published,
  };
}

function requireCurrent(modpack: InstanceModpackDto): PackVersionRefDto {
  const current = currentRef(modpack);
  if (current === null) throw new Error(`mock 整合包 ${modpack.name} 的记录缺版本 id`);
  return current;
}

/** 回到上一版的目标：最新的那份 pack 类备份。 */
export function rollbackTarget(state: SyncState): PackBackup | null {
  const newest = state.backups[0];
  return newest === undefined ? null : newest;
}

/** 平台版本列表里有没有它（叠上故障）。 */
export function listed(version: MockSyncVersion, currentId: string | null, state: SyncState): boolean {
  const id = version.brief.version_id;
  if (version.status !== "listed") return false;
  if (id === currentId && (faultIs("hidden") || takenDown("current"))) return false;
  const previous = rollbackTarget(state);
  return !(previous !== null && id === previous.version.version_id && takenDown("previous"));
}

/** 按 id 直查还取得到（作者收起的也取得到，撤下的取不到）。 */
export function fetchable(version: MockSyncVersion, currentId: string | null): boolean {
  return !(version.brief.version_id === currentId && takenDown("current"));
}

function takenDown(target: "current" | "previous"): boolean {
  return fault !== null && fault.kind === "taken_down" && fault.target === target;
}

/** 候选在不在实例这条版本线上：作者没贴的那一维不拿来排除，实例没有加载器时贴了加载器的算别的线（与后端一致）。 */
export function onLine(runtime: Runtime, brief: ModpackVersionBriefDto): boolean {
  const game = brief.game_versions.length === 0 || brief.game_versions.includes(runtime.minecraft);
  const loader = runtime.loader === null ? brief.loaders.length === 0 : brief.loaders.length === 0 || brief.loaders.includes(runtime.loader.kind);
  return game && loader;
}

export const CHANNEL_RANK: Readonly<Record<ReleaseChannel, number>> = { release: 0, beta: 1, alpha: 2 };

export function entryOf(file: MockSyncFile, keptAway: boolean): LedgerEntry {
  return { path: file.path, size: file.size, hash: file.hash, provenance: file.provenance, project_id: file.project_id, title: file.title, kept_away: keptAway };
}

// ---------------------------------------------------------------- 落点规则（与后端的 policy 同一张表）

type Policy = "managed" | "soft" | "seed" | "other";

const SEED_FILES = new Set(["options.txt", "optionsof.txt", "optionsshaders.txt", "servers.dat"]);
const EXECUTABLE_EXTS = new Set(["jar", "exe", "dll", "bat", "cmd", "com", "ps1", "psm1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "hta", "lnk", "url", "msi", "msp", "scr", "cpl", "reg", "pif"]);

function stripDisabled(path: string): string {
  return path.toLowerCase().endsWith(DISABLED_SUFFIX) ? path.slice(0, -DISABLED_SUFFIX.length) : path;
}

export function policyOf(path: string): Policy {
  const lower = path.toLowerCase();
  const slash = lower.indexOf("/");
  if (slash === -1) return SEED_FILES.has(lower) ? "seed" : "other";
  const top = lower.slice(0, slash);
  // tacz/ 只有直接放着的枪包受管：目录里其余的分不清是不是 TaCZ 自己写、会重写的，按其余路径只补不覆盖。
  if (top === "tacz") return !lower.slice(slash + 1).includes("/") && lower.endsWith(".zip") ? "managed" : "other";
  if (top === "mods" || top === "kubejs" || top === "scripts") return "managed";
  if (top === "config" || top === "defaultconfigs" || top === "resourcepacks" || top === "shaderpacks") return "soft";
  return "other";
}

/** 直接在 mods/ 下的 .jar（或 .jar.disabled）：摘要里数 Mod、Mod 页标记都按它。 */
export function isModPath(path: string): boolean {
  const lower = stripDisabled(path.toLowerCase());
  return lower.startsWith("mods/") && !lower.slice("mods/".length).includes("/") && lower.endsWith(".jar");
}

export function isScriptPath(path: string): boolean {
  const lower = path.toLowerCase();
  return lower.startsWith("kubejs/") || lower.startsWith("scripts/");
}

/** 只看落点的两条：mods/ 下任意深度，可执行扩展名（kubejs/、scripts/ 下的除外）。 */
function pathGate(path: string): GateRule | null {
  const lower = path.toLowerCase();
  if (lower.startsWith("mods/")) return "mods_dir";
  if (isScriptPath(lower)) return null;
  const name = stripDisabled(lower).split("/").pop();
  if (name === undefined) throw new Error("split 至少返回一段");
  const dot = name.lastIndexOf(".");
  return dot > 0 && EXECUTABLE_EXTS.has(name.slice(dot + 1)) ? "executable_ext" : null;
}

export function baseName(path: string): string {
  const name = path.split("/").pop();
  if (name === undefined) throw new Error("split 至少返回一段");
  return name;
}

// ---------------------------------------------------------------- 盘上

export interface DiskView {
  /** mods/ 顶层 jar 的落点（小写、启用态写法）→ 盘上的文件名。 */
  mods: Map<string, string>;
  modified: Set<string>;
  missing: Set<string>;
}

export function diskView(id: string, state: SyncState): DiskView {
  const mods = new Map<string, string>();
  for (const file of mockInstance(id).files) {
    const path = `mods/${ledgerKey(file.file_name)}`;
    if (isModPath(path)) mods.set(path.toLowerCase(), file.file_name);
  }
  return { mods, modified: new Set(state.modified), missing: new Set(state.missing) };
}

/** 落点此刻在不在盘上：Mod 看 Mod 领域的文件表，其余只知道记录里的那些（不在 missing 里即在）。 */
function onDisk(disk: DiskView, key: string, tracked: boolean): boolean {
  return isModPath(key) ? disk.mods.has(key) : tracked && !disk.missing.has(key);
}

export function diskName(disk: DiskView, key: string): string | null {
  const name = disk.mods.get(key);
  return name === undefined ? null : name;
}

// ---------------------------------------------------------------- 计划

type Action = "add" | "replace_pack" | "replace_player" | "remove" | "unlink" | "keep" | "skip" | "drop" | "none";

interface PlanItem {
  key: string;
  action: Action;
  /** keep 是玩家改过的配置保留下来。 */
  softKept: boolean;
  desired: MockSyncFile | null;
  entry: LedgerEntry | null;
  gate: GateRule | null;
  /** mods/ 顶层 jar 此刻在盘上的文件名，不在为 null。 */
  onDiskAs: string | null;
}

export interface MockPlan {
  dto: ModpackPlanDto;
  items: PlanItem[];
  /** 计划所依据的整合包记录（老实例为补账得出的）。 */
  ledgerBefore: Ledger;
  backfilled: boolean;
  target: MockSyncVersion;
  from: PackVersionRefDto;
  runtime: Runtime;
}

export const NO_CHOICES: PlanChoicesDto = { restore_missing: [], keep_missing: [], adopt_pack: [] };

export function lowerSet(paths: readonly string[]): Set<string> {
  return new Set(paths.map((p) => p.toLowerCase()));
}

/** 老实例第一次计划时按当前版本补账：盘上与那一版一致的记为没改过，不同的记为改过，盘上没有的列为缺失。 */
function backfill(disk: DiskView, current: MockSyncVersion, choices: PlanChoicesDto): { ledger: Ledger; report: BackfillDto } {
  const keep = lowerSet(choices.keep_missing);
  const report: BackfillDto = { version: refOf(current), unmodified: 0, modified: [], missing: [] };
  const entries = current.files.map((file) => {
    const key = file.path.toLowerCase();
    if (!onDisk(disk, key, true)) report.missing.push(file.path);
    else if (disk.modified.has(key)) report.modified.push(file.path);
    else report.unmodified += 1;
    return entryOf(file, keep.has(key));
  });
  return { ledger: { origin: "backfill", entries }, report };
}

/** 逐个落点合并整合包新版（D）、整合包记录（L）、盘上（K），口径照后端的三档策略表。 */
function planItems(ledger: Ledger, disk: DiskView, target: MockSyncVersion, choices: PlanChoicesDto): PlanItem[] {
  const desired = new Map(target.files.map((f) => [f.path.toLowerCase(), f]));
  const tracked = new Map(ledger.entries.map((e) => [e.path.toLowerCase(), e]));
  const adopt = lowerSet(choices.adopt_pack);
  const keys = [...new Set([...desired.keys(), ...tracked.keys()])].sort(byCodeUnit);
  return keys.map((key): PlanItem => {
    const dFound = desired.get(key);
    const lFound = tracked.get(key);
    const d = dFound === undefined ? null : dFound;
    const l = lFound === undefined ? null : lFound;
    const path = d !== null ? d.path : (l as LedgerEntry).path;
    const policy = policyOf(path);
    const present = onDisk(disk, key, l !== null);
    const changedOnDisk = present && disk.modified.has(key);
    let action: Action = "none";
    let softKept = false;
    if (d !== null && l === null) {
      if (!present) action = "add";
      else if (policy === "managed") action = "replace_player";
      else {
        action = "keep";
        softKept = policy === "soft";
      }
    } else if (d !== null && l !== null) {
      const packChanged = d.hash !== l.hash;
      if (l.kept_away) action = "keep";
      else if (!present) action = "add";
      else if (!changedOnDisk) action = packChanged && (policy === "managed" || policy === "soft") ? "replace_pack" : "none";
      else if (policy === "managed") action = "replace_player";
      else if (policy === "soft" && packChanged) {
        if (adopt.has(key)) action = "replace_player";
        else {
          action = "keep";
          softKept = true;
        }
      }
    } else if (l !== null) {
      if (!present) action = "drop";
      else if (changedOnDisk || policy === "seed" || policy === "other") action = "unlink";
      else action = "remove";
    }
    let gate: GateRule | null = null;
    if (d !== null && d.provenance !== "platform" && (action === "add" || action === "replace_pack" || action === "replace_player")) {
      gate = pathGate(d.path);
      // 其余路径里的可执行文件不放，不问
      if (policy === "other" && gate === "executable_ext") {
        action = "skip";
        gate = null;
      }
    }
    return { key, action, softKept, desired: d, entry: l, gate, onDiskAs: isModPath(key) ? diskName(disk, key) : null };
  });
}

export function writes(item: PlanItem): boolean {
  return item.action === "add" || item.action === "replace_pack" || item.action === "replace_player";
}

function planModOf(file: MockSyncFile | LedgerEntry): PlanModDto {
  return { path: file.path, file_name: baseName(file.path), project_id: file.project_id, title: file.title, provenance: file.provenance };
}

function lineOf(runtime: Runtime, target: MockSyncVersion): PlanLineDto {
  const from: PackLineDto = { minecraft: runtime.minecraft, loader: runtime.loader === null ? null : runtime.loader.kind };
  const to: PackLineDto = { minecraft: target.minecraft, loader: target.loader.kind };
  const loaderFrom = runtime.loader === null ? null : runtime.loader.version;
  let change: PlanLineDto["change"] = "same";
  if (from.minecraft !== to.minecraft || from.loader !== to.loader) change = "line";
  else if (loaderFrom !== target.loader.version) change = "loader_version";
  return { from, to, change, loader_from: loaderFrom, loader_to: target.loader.version };
}

function digestOf(target: MockSyncVersion, change: string, choices: PlanChoicesDto, items: readonly PlanItem[], salt: string): string {
  const sorted = (list: readonly string[]) => [...list].sort(byCodeUnit);
  const material = JSON.stringify([
    target.brief.version_id,
    target.sha512,
    change,
    sorted(choices.restore_missing),
    sorted(choices.keep_missing),
    sorted(choices.adopt_pack),
    items.map((i) => [i.key, i.action, i.onDiskAs]),
    salt,
  ]);
  return mockStableHex(material, 64);
}

/** 算一份计划：不做前置检查、不改状态。salt 不为空时摘要哈希随之改变（plan_changed 故障）。 */
export function buildPlan(id: string, state: SyncState, modpack: InstanceModpackDto, target: MockSyncVersion, choices: PlanChoicesDto, salt: string): MockPlan {
  const disk = diskView(id, state);
  const from = requireCurrent(modpack);
  const runtime = runtimeOf(id);
  let ledger = state.ledger;
  let report: BackfillDto | null = null;
  if (ledger === null) {
    const current = modpack.project_id === null ? undefined : findSyncVersionFor(modpack.project_id, from.version_id);
    if (faultIs("backfill_unavailable") || current === undefined) {
      throw new IpcError("modpack_sync_backfill_unavailable", `平台上已取不到当初导入的版本 ${from.version_id}，无法就地更新；可以重新导入为新实例`, { version_id: from.version_id });
    }
    const made = backfill(disk, current, choices);
    ledger = made.ledger;
    report = made.report;
  }
  const items = planItems(ledger, disk, target, choices);
  const count = (action: Action) => items.filter((i) => i.action === action).length;
  const modItems = items.filter((i) => isModPath(i.key));
  let added = modItems.filter((i) => i.action === "add").map((i) => planModOf(i.desired as MockSyncFile));
  const updated = modItems.filter((i) => i.action === "replace_pack" || i.action === "replace_player").map((i) => planModOf(i.desired as MockSyncFile));
  let removed = modItems.filter((i) => i.action === "remove" || i.action === "unlink").map((i) => planModOf(i.entry as LedgerEntry));
  // 换了文件名的同一个工程算更新，列新文件
  for (const mod of [...added]) {
    if (mod.project_id === null) continue;
    const old = removed.find((r) => r.project_id === mod.project_id);
    if (old === undefined) continue;
    updated.push(mod);
    added = added.filter((a) => a !== mod);
    removed = removed.filter((r) => r !== old);
  }
  removed = removed.filter((r) => modItems.some((i) => i.action === "remove" && i.entry !== null && i.entry.path === r.path));
  const downgrade = from.published_at !== null && target.brief.date_published < from.published_at;
  const older = downgrade ? updated.filter((m) => m.provenance === "platform") : [];
  // 只算平台上的远程文件；整合包自带的随包本体（pack_bytes）一起下
  const downloadBytes = sumSizes(items.filter((i) => writes(i) && (i.desired as MockSyncFile).provenance === "platform").map((i) => i.desired as MockSyncFile));
  const line = lineOf(runtime, target);
  const reasons: ConfirmReasonDto[] = [];
  for (const item of items) {
    if (item.gate !== null && writes(item)) reasons.push({ key: `content:${item.key}`, kind: "content", path: (item.desired as MockSyncFile).path, rule: item.gate });
  }
  const dropped = count("remove") + count("unlink");
  const tracked = ledger.entries.length;
  if (tracked > 0 && dropped * 2 > tracked) reasons.push({ key: "mass_delete", kind: "mass_delete", removed: dropped, tracked });
  if (downloadBytes > LARGE_DOWNLOAD_BYTES) reasons.push({ key: "large_download", kind: "large_download", bytes: downloadBytes });
  if (line.change === "line") reasons.push({ key: "line_change", kind: "line_change", from: line.from, to: line.to });
  if (downgrade) reasons.push({ key: "downgrade", kind: "downgrade", older_mods: older.map((m) => m.file_name) });
  if (state.modified_versions.includes(target.brief.version_id)) {
    reasons.push({ key: "modified_after_publish", kind: "modified_after_publish", version_id: target.brief.version_id });
  }
  const trackedKeys = new Set(ledger.entries.map((e) => e.path.toLowerCase()));
  const dto: ModpackPlanDto = {
    from,
    target: refOf(target),
    pack_sha512: target.sha512,
    pack_bytes: target.packBytes,
    digest: digestOf(target, line.change, choices, items, salt),
    line,
    download_bytes: downloadBytes,
    backfill: report,
    counts: {
      add: count("add"),
      update: count("replace_pack") + count("replace_player"),
      remove: count("remove"),
      unlink: count("unlink"),
      adopt: 0,
      keep: count("keep"),
      unchanged: count("none"),
    },
    added,
    updated,
    removed,
    older,
    bundled_changed: items.filter((i) => writes(i) && (i.desired as MockSyncFile).provenance !== "platform").map((i) => (i.desired as MockSyncFile).path),
    scripts_changed: items.filter((i) => writes(i) && isScriptPath(i.key)).length,
    player_replaced: items.filter((i) => i.action === "replace_player").map((i) => (i.desired as MockSyncFile).path),
    soft_kept: items.filter((i) => i.action === "keep" && i.softKept).map((i) => (i.desired as MockSyncFile).path),
    not_placed: items.filter((i) => i.action === "skip").map((i) => (i.desired as MockSyncFile).path),
    disabled_kept: modItems.filter((i) => (i.action === "replace_pack" || i.action === "none") && i.onDiskAs !== null && i.onDiskAs.endsWith(DISABLED_SUFFIX)).length,
    disabled_maybe_reenabled: [],
    extra_mods: [...disk.mods.keys()].filter((k) => !trackedKeys.has(k)).length,
    recently_delisted: state.delisted !== null,
    reasons,
  };
  return { dto, items, ledgerBefore: ledger, backfilled: report !== null, target, from, runtime };
}

/** 计划与更新开工时共用的前置检查与计算，次序与后端一致。 */
export function checkedPlan(id: string, versionId: string, choices: PlanChoicesDto, salt: string): MockPlan {
  requireReady(id);
  const modpack = modpackOf(id);
  const state = peekState(id, modpack);
  if (state.pending !== null) throw pendingError(id, state.pending);
  const { platform, projectId } = requirePlatform(id);
  if (instanceDto(id).isolated === false) {
    throw new IpcError("modpack_sync_isolation_off", `实例 ${id} 未开启版本隔离，就地更新会改到别的实例共用的文件，已停止`, { id });
  }
  const keyError = keyFaultError();
  if (keyError !== null) throw keyError;
  if (unreachableFor("plan")) throw unreachable();
  if (fault !== null && fault.kind === "file_unavailable") {
    throw new IpcError(PACK_FILE_UNAVAILABLE, `${platform} 上的文件 ${projectId}/${versionId} 已不可用（${fault.state}）`, {
      platform,
      project_id: projectId,
      file_id: versionId,
      state: fault.state,
    });
  }
  const target = findSyncVersionFor(projectId, versionId);
  if (faultIs("version_unavailable") || target === undefined || !fetchable(target, modpack.version_id)) {
    throw new IpcError("modpack_sync_version_unavailable", `平台上取不到版本 ${versionId}`, { version_id: versionId });
  }
  if (faultIs("unverified")) throw new IpcError("modpack_sync_unverified", "未能核对整合包自带文件的内容，这次不更新", { what: "整合包自带文件的内容" });
  return buildPlan(id, state, modpack, target, choices, salt);
}

// ---------------------------------------------------------------- 参数

export function parseChoices(cmd: string, raw: unknown): PlanChoicesDto {
  if (raw === undefined || raw === null) return { restore_missing: [], keep_missing: [], adopt_pack: [] };
  if (typeof raw !== "object" || Array.isArray(raw)) throw tauriArgError(cmd, "choices", "expected struct PlanChoices");
  const fields = raw as Record<string, unknown>;
  const list = (field: keyof PlanChoicesDto): string[] => {
    const value = fields[field];
    if (value === undefined) return [];
    if (!Array.isArray(value) || value.some((v) => typeof v !== "string")) throw tauriArgError(cmd, "choices", `invalid field \`${field}\``);
    return [...(value as string[])];
  };
  return { restore_missing: list("restore_missing"), keep_missing: list("keep_missing"), adopt_pack: list("adopt_pack") };
}

export function planModpackUpdate(args: MockArgs): Promise<ModpackPlanDto> {
  const read = argReader("plan_modpack_update", args);
  const taskId = read.string("taskId");
  const id = read.string("id");
  const versionId = read.string("versionId");
  const choices = parseChoices("plan_modpack_update", args.choices);
  // 与后端一样以 modifying 占住实例（与运行中的游戏兼容），登记任务只为能取消
  const hold = acquireMockInstance(id, "modifying");
  return runMockTask(taskId, async () => {
    await idleStep(taskId);
    return checkedPlan(id, versionId, choices, "").dto;
  }).finally(() => hold.release());
}
