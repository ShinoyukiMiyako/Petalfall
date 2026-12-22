import { IpcError } from "../../../errors";
import type {
  AllWorldBackupsDto,
  BackupResultDto,
  ExportResultDto,
  FolderTarget,
  InstanceActivity,
  InstanceSettingsDto,
  RecoverableWorldDto,
  RecoverableWorldsDto,
  RestoreResultDto,
  SourceWorldBackupsDto,
  WorldBackupDto,
  WorldBackupListDto,
  WorldDto,
  WorldSourceDto,
} from "../../../instances";
import type { InstallPhase } from "../../../../domain/types";
import type { MockArgs, MockHandlers } from "../../types";
import { ensureMockGameDir, mockGameDir, mockWorldBackupSettings } from "../config";
import { beginMockTask, endMockTask } from "../tasks";
import { SHARED_BACKUPS, type MockInstance, backups, GIB, instances, backupEntry, unreadableIndexes } from "./state";
import { str, isSafeId, invalid, isolatedOf, requireInstance, holds, busyError, acquire, withMockInstance, optStr } from "./access";
import { versionJsonUnusable } from "./records";
import { fakeDownload, stage, phase } from "./install";

const FOLDER_TARGETS: readonly FolderTarget[] = [
  "game_dir",
  "data_dir",
  "launcher_logs",
  "downloads_dir",
  "instance",
  "mods",
  "saves",
  "resourcepacks",
  "shaderpacks",
  "logs",
  "session_logs",
  "screenshots",
  "world",
  "world_datapacks",
];

/** 后端的备份根（<游戏目录>/.petalfall/backups），按模拟配置的当前游戏目录拼出；ipc/ 引用不到元数据目录名常量，mock 按后端的布局写一份。 */
function mockBackupsRoot(): string {
  return `${mockGameDir().replace(/[\\/]+$/, "")}\\.petalfall\\backups`;
}

/** 作用域 scope 下存档 world 的备份目录，与后端的备份目录同一布局。 */
function scopeDir(scope: string, world: string): string {
  return scope === SHARED_BACKUPS ? `${mockBackupsRoot()}\\shared\\${world}` : `${instanceBackupsDir(scope)}\\${world}`;
}

/** 隔离实例 id 名下的备份目录。 */
export function instanceBackupsDir(id: string): string {
  return `${mockBackupsRoot()}\\instances\\${id}`;
}

// ---------------------------------------------------------------- 存档备份（与后端 world_backup 门面同一套规则）

/** 存档文件夹名与实例 id 同一套路径安全规则；不过报 invalid_argument，detail.field 为 world。 */
function worldArg(args: MockArgs): string {
  const world = str(args, "world");
  checkMockWorldName(world);
  return world;
}

/** 存档文件夹名的路径安全检查，同 worldArg；参数是一组存档时逐个过。 */
export function checkMockWorldName(world: string): void {
  if (!isSafeId(world)) throw invalid("world", "unsafe", `存档文件夹名不合法：${JSON.stringify(world)}`);
}

function requireWorld(instance: MockInstance, world: string): WorldDto {
  const found = instance.content.worlds.find((w) => w.dir_name === world);
  if (found === undefined) throw new IpcError("world_not_found", `未找到实例 ${instance.dto.id} 中的存档 ${world}`, { version_id: instance.dto.id, world });
  return found;
}

/** 这个实例的备份记在哪一层：共用存档的几个实例看到同一份。 */
function backupScope(id: string): string {
  return isolatedOf(requireInstance(id)) ? id : SHARED_BACKUPS;
}

function scopedBackups(scope: string, world: string): WorldBackupDto[] {
  const book = backups[scope];
  if (book === undefined) return [];
  const list = book[world];
  return list === undefined ? [] : list;
}

function setScopedBackups(scope: string, world: string, list: WorldBackupDto[]): void {
  const book = backups[scope] === undefined ? {} : backups[scope];
  if (list.length === 0) delete book[world];
  else book[world] = list;
  if (Object.keys(book).length === 0) delete backups[scope];
  else backups[scope] = book;
}

function worldBackups(id: string, world: string): WorldBackupDto[] {
  return scopedBackups(backupScope(id), world);
}

function setWorldBackups(id: string, world: string, list: WorldBackupDto[]): void {
  setScopedBackups(backupScope(id), world, list);
}

/** 与后端 merge_scope_dir 一致：把旧名字下的备份并进新名字下，新名字下原有的留着。 */
export function mergeScope(from: string, to: string): void {
  const book = backups[from];
  if (book === undefined) return;
  for (const [world, list] of Object.entries(book)) setScopedBackups(to, world, [...scopedBackups(to, world), ...list]);
  delete backups[from];
}

function backupNotFound(id: string, world: string, file: string): IpcError {
  return new IpcError("world_backup_not_found", `未找到实例 ${id} 中存档 ${world} 的备份 ${file}`, { id, world, file });
}

/** 毫秒撞名时加 1 毫秒，与后端一致。 */
function freshBackupTime(id: string, world: string): number {
  const taken = new Set(worldBackups(id, world).map((b) => b.created_at));
  let at = Date.now();
  while (taken.has(at)) at += 1;
  return at;
}

/**
 * 与后端 plan_prune 一致：先按每个存档保留最近 keep_per_world 份自动备份，再在全部备份超过总量上限时从全局最旧的
 * 自动备份删起；手动备份从不删，刚写成的那一份（keep）不参与第二步。返回删掉的份数。
 */
function pruneBackups(keep: { scope: string; world: string; file: string }): number {
  const policy = mockWorldBackupSettings();
  const limit = policy.max_total_gb * GIB;
  let pruned = 0;
  for (const [scope, book] of Object.entries(backups)) {
    for (const [world, list] of Object.entries(book)) {
      const autos = list.filter((b) => b.kind === "auto").sort((a, b) => b.created_at - a.created_at);
      const doomed = new Set(autos.slice(policy.keep_per_world).map((b) => b.file));
      if (doomed.size === 0) continue;
      pruned += doomed.size;
      setScopedBackups(
        scope,
        world,
        list.filter((b) => !doomed.has(b.file)),
      );
    }
  }
  const all = Object.entries(backups).flatMap(([scope, book]) => Object.entries(book).flatMap(([world, list]) => list.map((entry) => ({ scope, world, entry }))));
  let total = all.reduce((sum, b) => sum + b.entry.size_bytes, 0);
  const candidates = all
    .filter((b) => b.entry.kind === "auto" && !(b.scope === keep.scope && b.world === keep.world && b.entry.file === keep.file))
    .sort((a, b) => a.entry.created_at - b.entry.created_at);
  for (const c of candidates) {
    if (total <= limit) break;
    setScopedBackups(
      c.scope,
      c.world,
      scopedBackups(c.scope, c.world).filter((b) => b.file !== c.entry.file),
    );
    total -= c.entry.size_bytes;
    pruned += 1;
  }
  return pruned;
}

function backupDir(instance: MockInstance, world: string): { scope: WorldBackupListDto["scope"]; dir: string } {
  // 与后端一样按隔离生效值分作用域：不隔离的实例共用 .minecraft/saves，备份也放在共用的那一层
  return isolatedOf(instance) ? { scope: "instance", dir: scopeDir(instance.dto.id, world) } : { scope: "shared", dir: scopeDir(SHARED_BACKUPS, world) };
}

/** 实例上占着 wanted 里哪一件事；都没有为 null。 */
function heldActivity(instance: MockInstance, wanted: readonly InstanceActivity[]): InstanceActivity | null {
  const held = holds.get(instance.dto.id.toLowerCase());
  const hit = held === undefined ? undefined : held.find((h) => wanted.includes(h.activity));
  return hit === undefined ? null : hit.activity;
}

const GAME_ACTIVITIES: readonly InstanceActivity[] = ["launching", "running"];

/**
 * 与后端 ensure_shared_world_free 一致：实例锁只管自己，共用存档要另查别的实例的游戏。逐个看在启动或运行的各个实例，
 * 不能看到第一局就停：先遇到的那一局隔离时，后面还可能有共用存档的。任一与它同为不隔离的实例正开着游戏，就可能正打开着
 * 这份共用存档，报 instance_busy，detail 为遇到的第一个这样的实例与它的启动或运行。
 */
function ensureSharedWorldFree(id: string): void {
  const key = id.toLowerCase();
  for (const other of instances) {
    if (other.dto.id.toLowerCase() === key) continue;
    const game = heldActivity(other, GAME_ACTIVITIES);
    if (game === null) continue;
    if (!isolatedOf(requireInstance(id)) && !isolatedOf(other)) throw busyError(other.dto.id, game);
  }
}

/**
 * 与后端 ensure_game_closed 一致：换资源包、光影、数据包的旧文件之前，本实例或共用同一个工作目录的另一个不隔离实例在启动、
 * 运行时报 instance_busy。
 */
export function ensureMockGameClosed(id: string): void {
  const game = heldActivity(requireInstance(id), GAME_ACTIVITIES);
  if (game !== null) throw busyError(id, game);
  ensureSharedWorldFree(id);
}

/**
 * 与后端 ensure_shared_worlds_settled 一致，方向与上面相反：另一个也不隔离的实例正在备份、恢复或导出共用存档，或在
 * 升级前把共用存档复制进自己的目录时，这个实例的游戏一起来就可能打开同一份存档，启动报 instance_busy，detail 为那个
 * 实例与它占着的 backing_up 或 upgrading。启动 mock 占住实例之后、登记任务之前调用。
 */
export function ensureMockSharedWorldsSettled(id: string): void {
  const key = id.toLowerCase();
  const others = instances.filter((other) => other.dto.id.toLowerCase() !== key && heldActivity(other, ["backing_up", "upgrading"]) !== null);
  // 没有别的实例在备份时不看自己的存档作用域：每次启动都会经过这里
  if (others.length === 0) return;
  if (isolatedOf(requireInstance(id))) return;
  const shared = others.find((other) => !isolatedOf(other));
  if (shared === undefined) return;
  const activity = heldActivity(shared, ["backing_up", "upgrading"]);
  if (activity === null) throw new Error(`mock 实例 ${shared.dto.id} 刚筛出来却没占着备份或升级`);
  throw busyError(shared.dto.id, activity);
}

/** 存档正被导出整合包整份读走的实例（原样 id，同一实例可有多份），与后端互斥表里那份记录同一口径。 */
const savesReaders: string[] = [];
/** 正往存档里装数据包的实例，同上。 */
const savesWriters: string[] = [];

function markSaves(marked: string[], id: string): () => void {
  marked.push(id);
  let released = false;
  return () => {
    if (released) return;
    released = true;
    marked.splice(marked.indexOf(id), 1);
  };
}

/** 记下实例的存档正被整份读走（导出整合包勾了存档），返回撤销函数；与后端一样先记下、再查备份与恢复。 */
export function markMockSavesRead(id: string): () => void {
  return markSaves(savesReaders, id);
}

/** 记下实例正往存档里写（装数据包），返回撤销函数；与后端一样先记下、再查备份、恢复与读存档的导出。 */
export function markMockSavesWritten(id: string): () => void {
  return markSaves(savesWriters, id);
}

/** 与后端 saves_holder 一致：marked 里和实例 id 用同一份存档的那个实例，它自己或同为不隔离的实例。 */
function savesHolder(id: string, marked: readonly string[]): string | undefined {
  // 没有记录时不看自己的存档作用域：每次恢复、备份都会经过这里
  if (marked.length === 0) return undefined;
  const key = id.toLowerCase();
  const own = marked.find((other) => other.toLowerCase() === key);
  if (own !== undefined) return own;
  if (isolatedOf(requireInstance(id))) return undefined;
  return marked.find((other) => !isolatedOf(requireInstance(other)));
}

/** 导出整合包与装数据包对外都是「改动中」，所以 activity 报 modifying，正文写明在做什么。 */
function savesBusy(id: string, message: string): IpcError {
  return new IpcError("instance_busy", message, { id, activity: "modifying" });
}

/** 与后端同序：恢复要替换存档，本实例或共用这份存档的另一个不隔离实例正在导出带存档的整合包时报 instance_busy。 */
function ensureSavesNotRead(id: string): void {
  const reader = savesHolder(id, savesReaders);
  if (reader !== undefined) throw savesBusy(reader, `实例 ${reader} 正在导出带存档的整合包，请稍后重试`);
}

/** 备份、恢复、导出存档与带存档的导出整合包：本实例或共用这份存档的实例正在装数据包时报 instance_busy。 */
function ensureSavesNotWritten(id: string): void {
  const writer = savesHolder(id, savesWriters);
  if (writer !== undefined) throw savesBusy(writer, `实例 ${writer} 正在安装数据包或地图，请稍后重试`);
}

/** 与后端 ensure_saves_settled_for_reading 一致：导出整合包要把存档整份读走，存档会变的时候报 instance_busy。 */
export function ensureMockSavesSettledForReading(id: string): void {
  const own = heldActivity(requireInstance(id), ["launching", "running", "backing_up"]);
  if (own !== null) throw busyError(id, own);
  ensureSharedWorldFree(id);
  ensureMockSharedWorldsSettled(id);
  ensureSavesNotWritten(id);
}

/** 与后端 ensure_saves_free_for_writing 一致：备份、恢复或读存档的导出进行中不能往存档里写。 */
export function ensureMockSavesFreeForWriting(id: string): void {
  if (heldActivity(requireInstance(id), ["backing_up"]) !== null) throw busyError(id, "backing_up");
  ensureMockSharedWorldsSettled(id);
  ensureSavesNotRead(id);
}

/** 与后端 ensure_saves_free_for_launch 一致：别的不隔离实例在备份，或存档正被打进整合包时不能启动。 */
export function ensureMockSavesFreeForLaunch(id: string): void {
  ensureMockSharedWorldsSettled(id);
  ensureSavesNotRead(id);
}

/**
 * 备份、恢复、导出共用的长任务外壳：先占住实例（启动、运行中报 instance_busy），共用存档再查别的实例的游戏，
 * 恢复再查有没有导出在读存档，最后登记任务，结束（含失败）放开。打包与解压按文件数推进度，期间被取消即以 cancelled 拒绝。
 */
async function worldTask<T>(taskId: string, id: string, replacesSaves: boolean, work: () => Promise<T>): Promise<T> {
  const release = occupyMockSaves(id, replacesSaves);
  try {
    beginMockTask(taskId);
  } catch (error) {
    release();
    throw error;
  }
  try {
    return await work();
  } finally {
    endMockTask(taskId);
    release();
  }
}

/** 以「备份」占住实例去动它的存档，与后端 occupy_saves 同序；返回放开的函数。被拒时什么都不占。 */
export function occupyMockSaves(id: string, replacesSaves: boolean): () => void {
  const release = acquire(id, "backing_up");
  try {
    ensureSharedWorldFree(id);
    if (replacesSaves) ensureSavesNotRead(id);
    ensureSavesNotWritten(id);
  } catch (error) {
    release();
    throw error;
  }
  return release;
}

/** 与后端 ensure_shared_saves_readable 一致：已占住的实例要从共用存档里复制时，同 occupyMockSaves 只读的那几条。 */
export function ensureMockSharedSavesReadable(id: string): void {
  ensureSharedWorldFree(id);
  ensureSavesNotWritten(id);
}

/** 改实例的隔离设置，返回原来的值；升级前转成隔离与退回时用。 */
export function setMockIsolation(id: string, isolation: InstanceSettingsDto["isolation"]): InstanceSettingsDto["isolation"] {
  const instance = requireInstance(id);
  const previous = instance.settings.isolation;
  instance.settings = { ...instance.settings, isolation };
  return previous;
}

/** 导入、复制存档的长任务外壳，同备份（见 worldTask）。 */
export const mockWorldTask = worldTask;

/** 实例的存档列表；改动经 setMockWorlds 写回。 */
export function mockWorldsOf(id: string): readonly WorldDto[] {
  return requireInstance(id).content.worlds;
}

export function setMockWorlds(id: string, worlds: WorldDto[]): void {
  requireInstance(id).content.worlds = worlds;
}

/** 实例里的存档；不在报 world_not_found，与后端同形。 */
export function requireMockWorld(id: string, world: string): WorldDto {
  return requireWorld(requireInstance(id), world);
}

/** 打包、解压与复制的假进度，按体积推。 */
export const mockFakePack = fakePack;

/** 存档打成 zip 后的大小：mock 按存档体积的九成算。 */
function packedSize(world: WorldDto): number {
  return Math.round(world.size_bytes * 0.9);
}

/** 打包或解压的假进度：24 个文件，按 MOCK_STEP_MS 推进。 */
function fakePack(taskId: string, bytes: number): Promise<void> {
  return fakeDownload(taskId, 24, Math.max(1, Math.round(bytes / 24)));
}

async function backupWorld(args: MockArgs): Promise<BackupResultDto> {
  const taskId = str(args, "taskId");
  const id = str(args, "id");
  const world = worldArg(args);
  ensureMockGameDir(args, "backup_world");
  return worldTask(taskId, id, false, async () => {
    const instance = requireInstance(id);
    const found = requireWorld(instance, world);
    ensureBackupIndexReadable(backupScope(id), world);
    stage(taskId, `正在打包「${world}」`);
    await fakePack(taskId, packedSize(found));
    return recordManualBackup(instance, found);
  });
}

/** 写进一份手动备份并按保留策略清理，与后端 backup_world 以手动方式写成之后的那一段一致。 */
function recordManualBackup(instance: MockInstance, found: WorldDto): BackupResultDto {
  const id = instance.dto.id;
  const entry = backupEntry(freshBackupTime(id, found.dir_name), "manual", packedSize(found), found.name);
  setWorldBackups(id, found.dir_name, [...worldBackups(id, found.dir_name), entry]);
  // 与后端一致：自动备份关着时不清理，手动备份不借机删以前的自动备份
  const pruned = mockWorldBackupSettings().auto ? pruneBackups({ scope: backupScope(id), world: found.dir_name, file: entry.file }) : 0;
  return { backup: entry, pruned };
}

/**
 * 升级前的存档备份：不占实例（升级已占着），只把一份手动备份记进备份表并按保留策略清理，打包的假进度由调用方推。
 * 存档不在报 world_not_found，与后端同一处。
 */
export function recordMockManualBackup(id: string, world: string): WorldBackupDto {
  const instance = requireInstance(id);
  return recordManualBackup(instance, requireWorld(instance, world)).backup;
}

/**
 * 与后端 auto_backup_after_session 一致：这一局进过的存档各写一份自动备份，写完按保留策略清理，返回备份成了的存档。
 * 存档这时已经不在的不算。启动 mock 在游戏退出后调用，占用由它持有到这里返回。
 */
export function autoBackupMockWorlds(id: string, worlds: readonly string[]): string[] {
  if (worlds.length === 0) return [];
  const instance = requireInstance(id);
  return worlds.filter((world) => {
    const found = instance.content.worlds.find((w) => w.dir_name === world);
    if (found === undefined) return false;
    const entry = backupEntry(freshBackupTime(id, world), "auto", packedSize(found), found.name);
    setWorldBackups(id, world, [...worldBackups(id, world), entry]);
    pruneBackups({ scope: backupScope(id), world, file: entry.file });
    return true;
  });
}

/** 与后端同一份步骤表：每次恢复都按这三步报全，现在的存档不在时换上那一步也照报。 */
const RESTORE_PLAN: readonly InstallPhase[] = ["restore_verify", "restore_extract", "restore_commit"];

/** 存档的来源：缺省为 null（替换本实例的存档），给了就要是列表交出的那两种形状之一。 */
function sourceArg(args: MockArgs): WorldSourceDto | null {
  const raw = args.source;
  if (raw === undefined || raw === null) return null;
  const source = raw as Record<string, unknown>;
  if (source.scope === "shared") return { scope: "shared" };
  if (source.scope === "instance" && typeof source.id === "string") {
    if (!isSafeId(source.id)) throw invalid("id", "unsafe_id", `实例 id 不合法：${JSON.stringify(source.id)}`, { id: source.id });
    return { scope: "instance", id: source.id };
  }
  throw invalid("source", "unknown", `无法识别的存档来源：${JSON.stringify(raw)}`);
}

function backupIndexUnreadable(scope: string, world: string): boolean {
  return unreadableIndexes.some((u) => u.scope === scope && u.world === world);
}

function ensureBackupIndexReadable(scope: string, world: string): void {
  if (backupIndexUnreadable(scope, world)) throw backupIndexInvalid(scopeDir(scope, world));
}

/** 与后端 read_backup_index 读到解析不了的清单时同形：码 json_file_invalid，detail.path 是备份目录下的清单文件。 */
function backupIndexInvalid(dir: string): IpcError {
  const path = `${dir}\\index.json`;
  return new IpcError("json_file_invalid", `无法解析存档备份清单 ${path}：expected value at line 1 column 1`, { path });
}

/**
 * 与后端 recoverable_worlds 一致：本实例那份存档里文件夹已不在的在前，别的实例（含已删除的）与共用存档的在后，两组各按最近一份备份从新到旧。
 * 清单无法解析的存档不列出，各实例看到的都是同一份 unreadable。
 */
function recoverableWorlds(id: string): RecoverableWorldsDto {
  const instance = requireInstance(id);
  const own = backupScope(id).toLowerCase();
  const worlds: RecoverableWorldDto[] = [];
  for (const [scope, book] of Object.entries(backups)) {
    for (const [world, list] of Object.entries(book)) {
      if (backupIndexUnreadable(scope, world)) continue;
      const missing = scope.toLowerCase() === own;
      if (list.length === 0 || (missing && instance.content.worlds.some((w) => w.dir_name === world))) continue;
      const sorted = [...list].sort((a, b) => b.created_at - a.created_at);
      const shared = scope === SHARED_BACKUPS;
      worlds.push({
        world,
        source: shared ? { scope: "shared" } : { scope: "instance", id: scope },
        missing,
        instance_deleted: !shared && !instances.some((i) => i.dto.id.toLowerCase() === scope.toLowerCase()),
        backups: sorted,
        total_bytes: sorted.reduce((sum, b) => sum + b.size_bytes, 0),
      });
    }
  }
  worlds.sort((a, b) => Number(b.missing) - Number(a.missing) || b.backups[0].created_at - a.backups[0].created_at);
  return { worlds, unreadable: unreadableIndexes.map((u) => scopeDir(u.scope, u.world)) };
}

/**
 * 与后端 recover_world 一致：把来源名下的一份备份恢复成实例 id 的新存档，从不替换已有的存档，撞上同名的按游戏的写法另起
 * 「world (1)」。来源是别的实例时以改动占住它（挡开改名、删除、移动，不挡它的游戏）。
 */
function recoverWorld(taskId: string, id: string, source: WorldSourceDto, world: string, file: string): Promise<RestoreResultDto> {
  const scope = source.scope === "shared" ? SHARED_BACKUPS : source.id;
  return worldTask(taskId, id, true, async () => {
    const release = source.scope === "instance" && source.id.toLowerCase() !== id.toLowerCase() ? acquire(source.id, "modifying") : null;
    try {
      const instance = requireInstance(id);
      ensureBackupIndexReadable(scope, world);
      const entry = scopedBackups(scope, world).find((b) => b.file === file);
      if (entry === undefined) throw backupNotFound(source.scope === "shared" ? id : source.id, world, file);
      phase(taskId, RESTORE_PLAN, "restore_verify");
      stage(taskId, "正在校验备份");
      phase(taskId, RESTORE_PLAN, "restore_extract");
      stage(taskId, "正在解压备份");
      await fakePack(taskId, entry.size_bytes);
      phase(taskId, RESTORE_PLAN, "restore_commit");
      const taken = (name: string) => instance.content.worlds.some((w) => w.dir_name.toLowerCase() === name.toLowerCase());
      let placed = world;
      for (let n = 1; taken(placed); n += 1) placed = `${world} (${n})`;
      const restored: WorldDto = {
        dir_name: placed,
        level_status: "ok",
        level_error: null,
        name: entry.level_name,
        mode: null,
        last_played: entry.created_at,
        game_version: null,
        size_bytes: Math.round(entry.size_bytes / 0.9),
        modified_at: Date.now(),
      };
      instance.content.worlds = [...instance.content.worlds, restored];
      return { world: placed, previous_in_recycle_bin: false };
    } finally {
      release?.();
    }
  });
}

async function restoreWorldBackup(args: MockArgs): Promise<RestoreResultDto> {
  const taskId = str(args, "taskId");
  const id = str(args, "id");
  const world = worldArg(args);
  const file = str(args, "file");
  const source = sourceArg(args);
  ensureMockGameDir(args, "restore_world_backup");
  if (source !== null) return recoverWorld(taskId, id, source, world, file);
  return worldTask(taskId, id, true, async () => {
    const instance = requireInstance(id);
    ensureBackupIndexReadable(backupScope(id), world);
    const entry = worldBackups(id, world).find((b) => b.file === file);
    if (entry === undefined) throw backupNotFound(id, world, file);
    phase(taskId, RESTORE_PLAN, "restore_verify");
    stage(taskId, "正在校验备份");
    phase(taskId, RESTORE_PLAN, "restore_extract");
    stage(taskId, "正在解压备份");
    await fakePack(taskId, entry.size_bytes);
    const existing = instance.content.worlds.find((w) => w.dir_name === world);
    phase(taskId, RESTORE_PLAN, "restore_commit");
    if (existing !== undefined) stage(taskId, "正在将当前存档移至回收站");
    const restored: WorldDto = {
      dir_name: world,
      level_status: "ok",
      level_error: null,
      name: entry.level_name,
      mode: existing === undefined ? null : existing.mode,
      last_played: entry.created_at,
      game_version: null,
      size_bytes: Math.round(entry.size_bytes / 0.9),
      modified_at: Date.now(),
    };
    instance.content.worlds = [...instance.content.worlds.filter((w) => w.dir_name !== world), restored];
    return { world, previous_in_recycle_bin: existing !== undefined };
  });
}

async function exportWorld(args: MockArgs): Promise<ExportResultDto> {
  const taskId = str(args, "taskId");
  const id = str(args, "id");
  const world = worldArg(args);
  const dest = str(args, "dest");
  if (!/^([A-Za-z]:[\\/]|\\\\)/.test(dest)) throw invalid("dest", "not_absolute", `导出位置须是绝对路径：${dest}`);
  if (!dest.toLowerCase().endsWith(".zip")) throw invalid("dest", "not_zip", `导出文件须是 .zip：${dest}`);
  ensureMockGameDir(args, "export_world");
  const result = await worldTask(taskId, id, false, async () => {
    const instance = requireInstance(id);
    const found = requireWorld(instance, world);
    stage(taskId, `正在打包「${world}」`);
    await fakePack(taskId, packedSize(found));
    return { path: dest, size_bytes: packedSize(found) };
  });
  recordMockExport(result.path);
  return result;
}

/** 复制的是打好的包，不碰存档：来源是实例时只以「改动」占住它，来源是共用存档时什么都不占。 */
async function exportWorldBackupArchive(args: MockArgs): Promise<ExportResultDto> {
  const taskId = str(args, "taskId");
  const source = sourceArg(args);
  if (source === null) throw invalid("source", "missing", "缺少存档来源");
  const world = worldArg(args);
  const file = str(args, "file");
  const dest = str(args, "destination");
  if (!/^([A-Za-z]:[\\/]|\\\\)/.test(dest)) throw invalid("dest", "not_absolute", `导出位置须是绝对路径：${dest}`);
  if (!dest.toLowerCase().endsWith(".zip")) throw invalid("dest", "not_zip", `导出文件须是 .zip：${dest}`);
  ensureMockGameDir(args, "export_world_backup_archive");
  const scope = source.scope === "shared" ? SHARED_BACKUPS : source.id;
  const release = source.scope === "shared" ? () => undefined : acquire(source.id, "modifying");
  try {
    beginMockTask(taskId);
    try {
      ensureBackupIndexReadable(scope, world);
      const found = scopedBackups(scope, world).find((b) => b.file === file);
      if (found === undefined) throw backupNotFound(scope, world, file);
      await fakePack(taskId, found.size_bytes);
      recordMockExport(dest);
      return { path: dest, size_bytes: found.size_bytes };
    } finally {
      endMockTask(taskId);
    }
  } finally {
    release();
  }
}

/**
 * 在资源管理器里选中过的路径，按调用先后。浏览器里没有资源管理器，测试据此断言「打开所在文件夹」选中的是哪个文件。
 * 导出的是同一个数组，reset 只清空不换引用，测试模块里早先拿到的引用一直有效。
 */
export const mockRevealedPaths: string[] = [];

/** 这次运行里导出存档、整合包与诊断包写成的文件；与后端一样，「打开所在文件夹」只放行这些与备份区里的路径。 */
const exportedFiles = new Set<string>();

export function recordMockExport(path: string): void {
  exportedFiles.add(path);
}

/** 浏览器里没有真实路径：拆开分隔符、折叠 . 与 ..，再看是否落在备份根之下，与后端按真实路径比的结论一致。 */
function insideMockBackups(path: string): boolean {
  const parts: string[] = [];
  for (const part of path.split(/[\\/]+/)) {
    if (part === "" || part === ".") continue;
    if (part === "..") parts.pop();
    else parts.push(part.toLowerCase());
  }
  return mockBackupsRoot()
    .toLowerCase()
    .split(/[\\/]+/)
    .filter((part) => part !== "")
    .every((part, index) => parts[index] === part);
}

function revealInFolder(args: MockArgs): void {
  const path = str(args, "path");
  if (!/^([A-Za-z]:[\\/]|\\\\)/.test(path)) throw invalid("path", "relative", `要定位的路径必须是绝对路径：${path}`);
  if (!exportedFiles.has(path) && !insideMockBackups(path)) throw invalid("path", "not_launcher_output", `只能定位启动器生成的文件：${path}`);
  mockRevealedPaths.push(path);
}

export function resetWorldAccess(): void {
  savesReaders.length = 0;
  savesWriters.length = 0;
  mockRevealedPaths.length = 0;
  exportedFiles.clear();
}

export const backupHandlers = {
  backup_world: backupWorld,

  list_world_backups: (args): WorldBackupListDto => {
    const id = str(args, "id");
    const world = worldArg(args);
    const instance = requireInstance(id);
    const dir = backupDir(instance, world);
    ensureBackupIndexReadable(backupScope(id), world);
    // 存档文件夹已经不在时照常列出它留下的备份，与后端一致
    const list = [...worldBackups(id, world)].sort((a, b) => b.created_at - a.created_at);
    return { world, ...dir, backups: list, total_bytes: list.reduce((sum, b) => sum + b.size_bytes, 0) };
  },

  list_recoverable_worlds: (args) => recoverableWorlds(str(args, "id")),

  list_all_world_backups: (): AllWorldBackupsDto => {
    const worlds: SourceWorldBackupsDto[] = [];
    for (const [scope, book] of Object.entries(backups)) {
      for (const [world, list] of Object.entries(book)) {
        if (backupIndexUnreadable(scope, world) || list.length === 0) continue;
        const sorted = [...list].sort((a, b) => b.created_at - a.created_at);
        const shared = scope === SHARED_BACKUPS;
        worlds.push({
          world,
          source: shared ? { scope: "shared" } : { scope: "instance", id: scope },
          source_exists: shared || instances.some((i) => i.dto.id.toLowerCase() === scope.toLowerCase()),
          backups: sorted,
          total_bytes: sorted.reduce((sum, b) => sum + b.size_bytes, 0),
        });
      }
    }
    worlds.sort((a, b) => b.backups[0].created_at - a.backups[0].created_at);
    return {
      backups_dir: mockBackupsRoot(),
      worlds,
      unreadable: unreadableIndexes.map((u) => scopeDir(u.scope, u.world)),
    };
  },

  open_world_backups_dir: (): void => undefined,

  export_world_backup_archive: exportWorldBackupArchive,

  delete_source_world_backup: (args): void => {
    const source = sourceArg(args);
    if (source === null) throw invalid("source", "missing", "缺少存档来源");
    const world = worldArg(args);
    const file = str(args, "file");
    const scope = source.scope === "shared" ? SHARED_BACKUPS : source.id;
    const runDelete = () => {
      ensureBackupIndexReadable(scope, world);
      const list = scopedBackups(scope, world);
      if (!list.some((b) => b.file === file)) throw backupNotFound(scope, world, file);
      setScopedBackups(
        scope,
        world,
        list.filter((b) => b.file !== file),
      );
    };
    if (source.scope === "instance") {
      const guard = acquire(source.id, "modifying");
      try {
        runDelete();
      } finally {
        guard();
      }
      return;
    }
    runDelete();
  },

  restore_world_backup: restoreWorldBackup,

  // 删一份备份只动备份目录，游戏运行中照常可以删
  delete_world_backup: (args) => {
    const id = str(args, "id");
    const world = worldArg(args);
    const file = str(args, "file");
    // 与后端同序：先校验入参，再占住实例（改名、删除、新建、补全进行中报 instance_busy；与运行中的游戏、备份兼容）
    return withMockInstance(id, "modifying", () => {
      ensureBackupIndexReadable(backupScope(id), world);
      const list = worldBackups(id, world);
      if (!list.some((b) => b.file === file)) throw backupNotFound(id, world, file);
      setWorldBackups(
        id,
        world,
        list.filter((b) => b.file !== file),
      );
    });
  },

  export_world: exportWorld,
} satisfies MockHandlers;

export const folderHandlers = {
  reveal_in_folder: (args) => revealInFolder(args),
  open_folder: (args) => {
    const target = str(args, "target");
    const id = optStr(args, "id");
    const world = optStr(args, "world");
    if (!(FOLDER_TARGETS as readonly string[]).includes(target)) throw invalid("target", "unknown", `无法识别的文件夹类型 ${target}`);
    if (target === "game_dir" || target === "data_dir" || target === "launcher_logs" || target === "downloads_dir") return;
    if (id === null) throw invalid("id", "missing", `打开 ${target} 需要实例 id`);
    if (target === "world" || target === "world_datapacks") {
      if (world === null) throw invalid("world", "missing", "打开存档需要存档文件夹名");
      if (!isSafeId(world)) throw invalid("world", "unsafe", `存档文件夹名不合法：${JSON.stringify(world)}`);
    }
    const resolve = () => {
      const instance = requireInstance(id);
      // 工作目录要从版本 JSON 推出来，版本 JSON 坏了的实例只能打开实例目录本身。
      if (target !== "instance" && instance.dto.status === "broken") throw versionJsonUnusable(instance);
      if ((target === "world" || target === "world_datapacks") && !instance.content.worlds.some((w) => w.dir_name === world)) {
        throw invalid("world", "world_missing", `存档 ${world} 不存在`, { world });
      }
    };
    // 工作目录下的子目录不存在时后端会先建出来，建目录期间占住实例，免得改名、删除进行中按旧路径建出空目录。
    // 浏览器里没有文件管理器可开，校验通过即视为已打开。
    if (target === "instance" || target === "world") resolve();
    else withMockInstance(id, "modifying", resolve);
  },
} satisfies MockHandlers;
