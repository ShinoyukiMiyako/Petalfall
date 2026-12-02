// 升级游戏版本的假后端：预检、升级（长任务）、升级记录与回滚升级。
//
// 实例、Mod 与历史的状态分别归 instances、mods 两个 mock 所有，这里只经它们导出的函数与处理函数读写同一份；
// 升级记录只在本模块内记着（后端写在实例的元数据目录里），不跨刷新保留。
// Mod 的结论按 mods mock 的工程目录现算，规则与后端同序：没有来源的无法识别，目标是原版的一律未适配，
// 已装版本在目标的版本列表里的保持不变，挑得出新版本的更新（平台没标加载器或游戏版本的标为未核实），工程已下架或列表为空的未适配，
// 其余查询失败。

import type {
  ClonePreviewDto,
  MigrationChoiceArg,
  ModFailureDto,
  ModMigrationDto,
  ModMigrationItemDto,
  RecordedBackupDto,
  RevertOutcomeDto,
  UpgradeBlockerDto,
  UpgradeOutcomeDto,
  UpgradePreviewDto,
  UpgradeRecordDto,
  UpgradeStageDto,
  UpgradeTargetArg,
} from "../../clone-upgrade";
import { INSTANCE_UPGRADE_BLOCKED_ERROR_CODE, UPGRADE_NOT_REVERTIBLE_ERROR_CODE } from "../../clone-upgrade";
import type { PlatformId } from "../../discover";
import { IpcError } from "../../errors";
import type { HistoryEvent, RollbackCheck } from "../../history";
import { LOADER_CHOICES, type InstallSpecDto, type InstanceContentDto, type InstanceDto, type LoaderChoice, type LoaderVersionDto, type ManifestDto } from "../../instances";
import type { InstalledMod, ModLoader, ModToggleResult, ModUpdateOutcomeDto, ModVersionInfo, ModVersionList, ReleaseChannel } from "../../mods";
import { CORE_EVENT } from "../../tasks";
import type { InstallPhase } from "../../../domain/types";
import { emitMockEvent } from "../events";
import type { MockArgs, MockHandlers } from "../types";
import { ensureMockGameDir } from "./config";
import { argReader } from "./discover";
import { handlers as historyHandlers } from "./history";
import {
  acquireMockInstance,
  handlers as instancesHandlers,
  MOCK_INSTALL_STEPS,
  MOCK_STEP_MS,
  mockClonePreview,
  mockInheritanceChain,
  mockInstanceIds,
  mockInstanceSpec,
  mockInstanceWorlds,
  phase,
  requireMockInstanceId,
  setMockInstanceVersion,
  type MockInstanceHold,
} from "./instances";
import { DISABLED_SUFFIX, hasFile, handlers as modsHandlers, ledgerKey, mockInstance as modsOf } from "./mods";
import { beginMockTask, endMockTask, isMockTaskCancelled } from "./tasks";

const PREVIEW_COMMAND = "preview_instance_upgrade";
const UPGRADE_COMMAND = "upgrade_instance";

const LOADER_NAMES: Record<LoaderChoice, string> = { fabric: "Fabric", quilt: "Quilt", forge: "Forge", neoforge: "NeoForge" };

/** 与后端挑版本同一条底线：从最稳定的通道挑起。 */
const CHANNEL_ORDER: readonly ReleaseChannel[] = ["release", "beta", "alpha"];

/** 有这几种拦截项时读不出当前装的是什么，不查 Mod（后端同样省掉这次联网）。 */
const SKIPS_MOD_LOOKUP: ReadonlySet<UpgradeBlockerDto["kind"]> = new Set(["not_ready", "current_unknown", "external_loader"]);

interface MockUpgradeRecord {
  startedAt: number;
  from: InstallSpecDto;
  to: InstallSpecDto;
  stage: UpgradeStageDto;
  /** 开工前历史里的事件条数：之后追加的才是这次升级的。 */
  historyMark: number;
  /** 这次升级写进历史的事件 id（更新，以及随更新装进来的依赖）。 */
  events: string[];
  /** 更新成了的 Mod，新文件名。 */
  migrated: string[];
  /** 这次停用的 Mod，停用后的磁盘文件名。 */
  disabled: string[];
  worldBackups: RecordedBackupDto[];
}

/** 实例 id -> 最近一次升级的记录。复制实例时不随复制，与后端不复制 upgrade.json 一致。 */
const records = new Map<string, MockUpgradeRecord>();

/** 「平台:工程 id」-> 查询失败的原因，测试与演示用。 */
const lookupFailures = new Map<string, string>();

/** 测试与演示用：之后预检查这个工程在目标上的版本时失败，原因为 reason；reason 为 null 时恢复正常。 */
export function setMockMigrationLookupFailure(platform: PlatformId, projectId: string, reason: string | null): void {
  const key = `${platform}:${projectId}`;
  if (reason === null) lookupFailures.delete(key);
  else lookupFailures.set(key, reason);
}

/** 实例改名时升级记录跟着走（后端的记录在实例目录里）。 */
export function renameMockUpgradeRecord(from: string, to: string): void {
  const record = records.get(from);
  if (record === undefined) return;
  records.delete(from);
  records.set(to, record);
}

/** 实例删除时一并忘掉升级记录，免得同名新实例凭空带着旧记录。 */
export function forgetMockUpgradeRecord(id: string): void {
  records.delete(id);
}

// ---------------------------------------------------------------- 参数

/** 与 Tauri 反序列化失败同形：code 为 unknown，正文是 Tauri 的英文原文。 */
function argError(cmd: string, key: string, expected: string): IpcError {
  return new IpcError("unknown", `invalid args \`${key}\` for command \`${cmd}\`: expected ${expected}`);
}

function invalid(field: string, reason: string, message: string): IpcError {
  return new IpcError("invalid_argument", message, { field, reason });
}

function optionalString(cmd: string, raw: Record<string, unknown>, key: string): string | null {
  const value = raw[key];
  if (value === null || value === undefined) return null;
  if (typeof value !== "string") throw argError(cmd, "target", `${key} to be a string or null`);
  return value;
}

/** 与后端 upgrade_target 一致：加载器键不认识报 invalid_argument，Forge / NeoForge 没给加载器版本照新建的口径报 loader_version_not_found。 */
function upgradeTarget(cmd: string, raw: unknown): UpgradeTargetArg {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) throw argError(cmd, "target", "struct UpgradeTargetArg");
  const fields = raw as Record<string, unknown>;
  const mcVersion = fields.mc_version;
  if (typeof mcVersion !== "string") throw argError(cmd, "target", "mc_version to be a string");
  const loaderKey = optionalString(cmd, fields, "loader");
  const loaderVersion = optionalString(cmd, fields, "loader_version");
  let loader: LoaderChoice | null = null;
  if (loaderKey !== null) {
    const known = LOADER_CHOICES.find((choice) => choice === loaderKey);
    if (known === undefined) throw invalid("loader", "unknown", `未知加载器 ${loaderKey}（支持 fabric/quilt/forge/neoforge）`);
    loader = known;
  }
  if ((loader === "forge" || loader === "neoforge") && loaderVersion === null) {
    throw new IpcError("loader_version_not_found", `${LOADER_NAMES[loader]} 暂无适用于 ${mcVersion} 的可用 loader 版本`);
  }
  return { mc_version: mcVersion, loader, loader_version: loaderVersion };
}

function migrationChoices(raw: unknown): MigrationChoiceArg[] {
  const expected = "a sequence of MigrationChoiceArg";
  if (!Array.isArray(raw)) throw argError(UPGRADE_COMMAND, "migrations", expected);
  return raw.map((item: unknown): MigrationChoiceArg => {
    if (typeof item !== "object" || item === null) throw argError(UPGRADE_COMMAND, "migrations", expected);
    const fields = item as Record<string, unknown>;
    if (typeof fields.file_name !== "string" || typeof fields.mod_version_id !== "string") throw argError(UPGRADE_COMMAND, "migrations", expected);
    return { file_name: fields.file_name, mod_version_id: fields.mod_version_id };
  });
}

/** 与后端 upgrade_instance_with 同序：更新的文件名重复、停用的重复、两边相交都报 invalid_argument，detail.field 指明哪一组。 */
function checkChoices(migrations: readonly MigrationChoiceArg[], disable: readonly string[]): void {
  const migrating = new Set<string>();
  for (const choice of migrations) {
    if (migrating.has(choice.file_name)) throw invalid("migrations", "duplicate", `migrations 中有重复的文件名 ${choice.file_name}`);
    migrating.add(choice.file_name);
  }
  const disabling = new Set<string>();
  for (const name of disable) {
    if (disabling.has(name)) throw invalid("disable", "duplicate", `disable 中有重复的文件名 ${name}`);
    disabling.add(name);
    if (migrating.has(name)) throw invalid("disable", "overlap", `${name} 不能同时更新与停用`);
  }
}

// ---------------------------------------------------------------- 拦截项与当前版本

/** 实例列表里这一项；调用前已确认实例存在。 */
function listedInstance(id: string): InstanceDto {
  const found = (instancesHandlers.list_instances({}) as InstanceDto[]).find((i) => i.id === id);
  if (found === undefined) throw new Error(`mock 实例 ${id} 不在实例列表里`);
  return found;
}

/** 正以它为基底的实例，与 instances mock 删除、改名时查的同一份。 */
function dependentsOf(id: string): string[] {
  return mockInstanceIds().filter((other) => other !== id && mockInheritanceChain(other)[0] === id);
}

/** 当前装的是什么，与后端 current_install_spec 同一口径：外部加载器与读不出的版本号给拦截项。 */
function currentOf(dto: InstanceDto): { spec: InstallSpecDto } | { blocker: UpgradeBlockerDto } {
  if (dto.mc_version === null) {
    if (dto.broken_reason === null) throw new Error(`mock 实例 ${dto.id} 读不出游戏版本却没有损坏原因`);
    return { blocker: { kind: "current_unknown", reason: dto.broken_reason } };
  }
  const external = dto.loaders.find((l) => l.kind === "optifine" || l.kind === "liteloader");
  if (external !== undefined) return { blocker: { kind: "external_loader", name: external.kind === "optifine" ? "OptiFine" : "LiteLoader" } };
  for (const loader of dto.loaders) {
    const known = LOADER_CHOICES.find((choice) => choice === loader.kind);
    if (known !== undefined && loader.version === null) return { blocker: { kind: "current_unknown", reason: `无法读取 ${LOADER_NAMES[known]} 的版本号` } };
  }
  return { spec: mockInstanceSpec(dto.id) };
}

/** 目标给了加载器版本才比三项；原版没有加载器版本，比游戏版本即可。 */
function sameAsCurrent(current: InstallSpecDto, target: UpgradeTargetArg): boolean {
  if (target.loader === null) return current.loader === null && current.mc_version === target.mc_version;
  if (target.loader_version === null) return false;
  return current.mc_version === target.mc_version && current.loader === target.loader && current.loader_version === target.loader_version;
}

interface Judgement {
  current: InstallSpecDto | null;
  isolated: boolean;
  blockers: UpgradeBlockerDto[];
}

/**
 * 不联网的拦截项，与后端同序：未就绪、未隔离、被依赖、外部加载器或读不出当前版本、与当前相同。未就绪与隔离取复制预检的结论，
 * 与复制同一口径。实例不存在由 mockClonePreview 报 version_not_installed。
 */
function judge(id: string, target: UpgradeTargetArg, clone: ClonePreviewDto): Judgement {
  const blockers: UpgradeBlockerDto[] = [];
  const notReady = clone.blockers.find((b) => b.kind === "not_ready");
  if (notReady !== undefined) blockers.push({ kind: "not_ready", reason: notReady.reason });
  if (!clone.isolated) blockers.push({ kind: "not_isolated" });
  const dependents = dependentsOf(id);
  if (dependents.length > 0) blockers.push({ kind: "has_dependents", dependents });
  const current = currentOf(listedInstance(id));
  if ("blocker" in current) {
    blockers.push(current.blocker);
    return { current: null, isolated: clone.isolated, blockers };
  }
  if (sameAsCurrent(current.spec, target)) blockers.push({ kind: "same_as_current" });
  return { current: current.spec, isolated: clone.isolated, blockers };
}

/** 与后端 UpgradeBlocker 的 Display 同文。 */
function blockerText(blocker: UpgradeBlockerDto): string {
  switch (blocker.kind) {
    case "not_ready":
      return `实例需要先修复：${blocker.reason}`;
    case "not_isolated":
      return "实例未启用版本隔离，Mod 与存档和其他实例共用";
    case "has_dependents":
      return `被其他实例依赖：${blocker.dependents.join("、")}`;
    case "external_loader":
      return `已安装 ${blocker.name}，升级只支持 Fabric、Quilt、Forge 与 NeoForge`;
    case "current_unknown":
      return `无法读取当前的游戏版本或加载器：${blocker.reason}`;
    case "same_as_current":
      return "目标与当前版本相同";
  }
}

// ---------------------------------------------------------------- 逐个 Mod 的结论

/** 目标上能跑哪些加载器的 Mod，与后端 InstanceFacts::for_target 一致：Quilt 借 Fabric，1.20.1 的 NeoForge 借 Forge。 */
function targetLoaders(target: UpgradeTargetArg): ModLoader[] {
  if (target.loader === null) return [];
  if (target.loader === "quilt") return ["quilt", "fabric"];
  if (target.loader === "neoforge" && target.mc_version === "1.20.1") return ["neoforge", "forge"];
  return [target.loader];
}

/** 列表已按目标筛过、按发布时间倒序：从最稳定的通道挑最新的。不模拟后端在借着别家跑时偏向自家构建的那一步。 */
function pickLatest(versions: readonly ModVersionInfo[]): ModVersionInfo | null {
  for (const channel of CHANNEL_ORDER) {
    const hit = versions.find((v) => v.release_channel === channel);
    if (hit !== undefined) return hit;
  }
  return null;
}

/** 与后端 error_with_causes 同一种拼法：正文后接原因链，以全角冒号分隔。 */
function withCauses(error: IpcError): string {
  const detail = error.detail;
  if (typeof detail !== "object" || detail === null || !("causes" in detail) || !Array.isArray(detail.causes)) return error.message;
  return [error.message, ...detail.causes.map(String)].join("：");
}

/** 与后端 deps::project_gone 一致：工程 404 或版本已不在，按下架处理。 */
function projectGone(error: IpcError): boolean {
  if (error.code === "mod_version_not_found") return true;
  const detail = error.detail;
  return error.code === "mod_platform_failed" && typeof detail === "object" && detail !== null && "status" in detail && detail.status === 404;
}

function migrationOf(mod: InstalledMod, target: UpgradeTargetArg): ModMigrationDto {
  const source = mod.source;
  if (source === null) return { kind: "unidentified" };
  if (target.loader === null) return { kind: "unadapted" };
  const failure = lookupFailures.get(`${source.platform}:${source.project_id}`);
  if (failure !== undefined) return { kind: "lookup_failed", reason: failure };
  let list: ModVersionList;
  try {
    list = modsHandlers.list_mod_versions({ platform: source.platform, projectId: source.project_id, gameVersions: [target.mc_version], loaders: targetLoaders(target) }) as ModVersionList;
  } catch (error) {
    if (!(error instanceof IpcError)) throw error;
    return projectGone(error) ? { kind: "unadapted" } : { kind: "lookup_failed", reason: withCauses(error) };
  }
  if (list.versions.some((v) => v.version_id === source.version_id)) return { kind: "keep" };
  const picked = pickLatest(list.versions);
  // 筛过的列表里只剩匹配与说不准的：平台没标加载器或游戏版本的就是说不准，即后端 classify 不为 Match
  if (picked !== null) return { kind: "migrate", to: picked, unverified: picked.loaders.length === 0 || picked.game_versions.length === 0 };
  if (list.truncated) return { kind: "lookup_failed", reason: "平台上的版本过多，未能全部读取" };
  return { kind: "unadapted" };
}

function planMigration(id: string, target: UpgradeTargetArg): ModMigrationItemDto[] {
  const mods = modsHandlers.list_mods({ versionId: id }) as InstalledMod[];
  return mods.map((mod) => ({
    file_name: mod.file_name,
    enabled: mod.enabled,
    title: mod.source !== null && mod.source.title !== null ? mod.source.title : mod.metadata !== null ? mod.metadata.name : null,
    source: mod.source,
    migration: migrationOf(mod, target),
  }));
}

function previewUpgrade(args: MockArgs): UpgradePreviewDto {
  const id = argReader(PREVIEW_COMMAND, args).string("id");
  const target = upgradeTarget(PREVIEW_COMMAND, args.target);
  const clone = mockClonePreview(id);
  const judgement = judge(id, target, clone);
  const worlds = mockInstanceWorlds(id);
  let savesBytes = 0;
  if (worlds !== null) {
    const content = instancesHandlers.list_instance_content({ id }) as InstanceContentDto;
    savesBytes = content.worlds.reduce((sum, w) => sum + w.size_bytes, 0);
  }
  const skipMods = judgement.blockers.some((b) => SKIPS_MOD_LOOKUP.has(b.kind));
  return {
    id,
    current: judgement.current,
    target: { mc_version: target.mc_version, loader: target.loader, loader_version: target.loader_version },
    isolated: judgement.isolated,
    worlds: worlds === null ? [] : worlds,
    saves_bytes: savesBytes,
    mods: skipMods ? [] : planMigration(id, target),
    blockers: judgement.blockers,
    clone,
  };
}

// ---------------------------------------------------------------- 执行

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function cancelledError(): IpcError {
  return new IpcError("cancelled", "已取消");
}

/** 一段假进度：逐步推，期间被取消即以 cancelled 拒绝。 */
async function fakeProgress(taskId: string, files: number, bytesPerFile: number): Promise<void> {
  for (let step = 1; step <= MOCK_INSTALL_STEPS; step++) {
    await sleep(MOCK_STEP_MS);
    if (isMockTaskCancelled(taskId)) throw cancelledError();
    const finished = Math.round((files * step) / MOCK_INSTALL_STEPS);
    emitMockEvent(CORE_EVENT, {
      kind: "download",
      task_id: taskId,
      total: files,
      finished,
      bytes: finished * bytesPerFile,
      total_bytes: files * bytesPerFile,
      transferred: finished * bytesPerFile,
      speed: Math.round((files * bytesPerFile) / ((MOCK_INSTALL_STEPS * MOCK_STEP_MS) / 1000)),
    });
  }
}

/** 装加载器那几步，与 instances mock 新建实例（不套模板）的步骤表同一份。 */
function installPhases(loader: LoaderChoice | null): InstallPhase[] {
  if (loader === "fabric" || loader === "quilt") return ["metadata", "loader_profile", "libraries", "assets", "natives"];
  if (loader === "forge" || loader === "neoforge") {
    return ["metadata", "libraries", "assets", "natives", "loader_queue", "java", "loader_installer", "loader_libraries", "loader_processors", "verify"];
  }
  return ["metadata", "libraries", "assets", "natives"];
}

/**
 * 迁移与退回借 Mod、历史一侧的处理函数做事。后端只在命令层占一次锁、核心函数不再占，mock 的锁却在各处理函数里：
 * 它们以 modifying 占实例，而升级的占用与一切互斥，所以把升级那份临时转成 modifying 放它们进来，做完转回。
 */
async function asModifying<T>(hold: MockInstanceHold, work: () => T | Promise<T>): Promise<T> {
  hold.setActivity("modifying");
  try {
    return await work();
  } finally {
    hold.setActivity("upgrading");
  }
}

function toggleFailure(result: ModToggleResult): IpcError | null {
  return result.status === "error" ? new IpcError(result.error.code, result.error.message, result.error.detail) : null;
}

/**
 * 按目标装加载器：与新建实例同样的校验与假下载，返回实际装上的版本（Fabric、Quilt 没给版本时取推荐版）。
 * 假后端只在「本体与库」那一步推下载进度，之后的安装步骤接着报出来，进度条照样按步走。
 */
async function installTarget(taskId: string, plan: readonly InstallPhase[], target: UpgradeTargetArg): Promise<InstallSpecDto> {
  const steps = installPhases(target.loader);
  phase(taskId, plan, "metadata");
  await sleep(MOCK_STEP_MS);
  if (isMockTaskCancelled(taskId)) throw cancelledError();
  const manifest = instancesHandlers.list_manifest({}) as ManifestDto;
  if (!manifest.versions.some((v) => v.id === target.mc_version)) throw new IpcError("install_failed", `installer jar 内缺少条目: 版本清单中的 ${target.mc_version}`);
  let loaderVersion: string | null = null;
  if (target.loader !== null) {
    if (plan.includes("loader_profile")) phase(taskId, plan, "loader_profile");
    const available = instancesHandlers.list_loader_versions({ loader: target.loader, mcVersion: target.mc_version }) as LoaderVersionDto[];
    const stable = available.find((v) => v.stable);
    const recommended = stable !== undefined ? stable : available.length > 0 ? available[0] : null;
    loaderVersion = target.loader_version !== null ? target.loader_version : recommended === null ? null : recommended.version;
    if (loaderVersion === null || !available.some((v) => v.version === loaderVersion)) {
      throw new IpcError("loader_version_not_found", `${LOADER_NAMES[target.loader]} 暂无适用于 ${target.mc_version} 的可用 loader 版本`);
    }
  }
  phase(taskId, plan, "libraries");
  await fakeProgress(taskId, 40, 512 * 1024);
  for (const key of steps.slice(steps.indexOf("libraries") + 1)) phase(taskId, plan, key);
  return { mc_version: target.mc_version, loader: target.loader, loader_version: loaderVersion };
}

function revertedIds(history: readonly HistoryEvent[]): Set<string> {
  return new Set(history.flatMap((e) => (e.kind === "rollback" ? [e.reverted_event] : [])));
}

/**
 * 按记录把实例退回升级前，与后端 revert_with_record 同序：倒着处理这次的事件，还没回滚的更新逐条回滚，随更新装进来、
 * 仍在盘上的依赖移除；这次停用的、仍在盘上的重新启用；版本退回；删记录。中途失败时记录留着，再调一次接着做完。
 */
async function revertWithRecord(id: string, record: MockUpgradeRecord, hold: MockInstanceHold): Promise<RevertOutcomeDto> {
  const mods = modsOf(id);
  let rolledBack = 0;
  const removed: string[] = [];
  for (const eventId of [...record.events].reverse()) {
    const event = mods.history.find((e) => e.id === eventId);
    if (event === undefined) throw new Error(`mock：升级记录里的事件 ${eventId} 不在实例 ${id} 的历史里`);
    if (event.kind === "update") {
      if (revertedIds(mods.history).has(eventId)) continue;
      await asModifying(hold, () => historyHandlers.rollback({ versionId: id, eventId }));
      rolledBack += 1;
    } else if (event.kind === "install") {
      for (const file of event.files) {
        const onDisk = hasFile(mods, file) ? file : hasFile(mods, `${file}${DISABLED_SUFFIX}`) ? `${file}${DISABLED_SUFFIX}` : null;
        if (onDisk === null) continue;
        await asModifying(hold, () => modsHandlers.remove_mod({ versionId: id, fileName: onDisk }));
        removed.push(onDisk);
      }
    }
  }
  const toEnable = record.disabled.filter((name) => hasFile(mods, name));
  if (toEnable.length > 0) {
    const results = await asModifying(hold, () => modsHandlers.set_mods_enabled({ versionId: id, fileNames: toEnable, enabled: true }) as ModToggleResult[]);
    for (const result of results) {
      const failure = toggleFailure(result);
      if (failure !== null) throw failure;
    }
  }
  // 假安装在最后一刻才换版本：停在安装那一步时版本没动过，不去改它
  if (record.stage !== "installing") setMockInstanceVersion(id, record.from);
  records.delete(id);
  return { id, rolled_back: rolledBack, removed, enabled: toEnable.map(ledgerKey) };
}

/** 失败或取消：按记录退回，再报原来的错。 */
async function abandon(id: string, record: MockUpgradeRecord, hold: MockInstanceHold, error: unknown): Promise<never> {
  await revertWithRecord(id, record, hold);
  throw error;
}

async function upgradeInstance(args: MockArgs): Promise<UpgradeOutcomeDto> {
  const read = argReader(UPGRADE_COMMAND, args);
  const taskId = read.string("taskId");
  const id = read.string("id");
  const target = upgradeTarget(UPGRADE_COMMAND, args.target);
  const migrations = migrationChoices(args.migrations);
  const disable = read.strings("disable");
  const backupWorlds = args.backupWorlds;
  if (typeof backupWorlds !== "boolean") throw argError(UPGRADE_COMMAND, "backupWorlds", "a boolean");
  checkChoices(migrations, disable);
  ensureMockGameDir(args, UPGRADE_COMMAND);
  const gameDir = read.string("gameDir");
  const hold = acquireMockInstance(id, "upgrading");
  try {
    beginMockTask(taskId);
  } catch (error) {
    hold.release();
    throw error;
  }
  try {
    if (isMockTaskCancelled(taskId)) throw cancelledError();
    const judgement = judge(id, target, mockClonePreview(id));
    if (judgement.blockers.length > 0) {
      const blocker = judgement.blockers[0];
      throw new IpcError(INSTANCE_UPGRADE_BLOCKED_ERROR_CODE, `无法升级实例「${id}」：${blockerText(blocker)}`, { id, blocker });
    }
    const from = judgement.current;
    if (from === null) throw new Error(`mock：实例 ${id} 没有拦截项却读不出当前版本`);
    const worlds = backupWorlds ? mockInstanceWorlds(id) : [];
    if (worlds === null) throw new Error(`mock：实例 ${id} 没有拦截项却读不出存档`);
    const touchesMods = migrations.length > 0 || disable.length > 0;
    const plan: InstallPhase[] = [...(worlds.length > 0 ? (["upgrade_backup"] as const) : []), ...installPhases(target.loader), ...(touchesMods ? (["upgrade_mods"] as const) : [])];

    // 动手之前逐个备份存档；这一步被取消或失败时什么都还没改
    const backups: RecordedBackupDto[] = [];
    if (worlds.length > 0) {
      phase(taskId, plan, "upgrade_backup");
      for (const world of worlds) {
        await fakeProgress(taskId, 24, 256 * 1024);
        backups.push({ world, file: `${Date.now()}-manual.zip` });
      }
    }
    if (isMockTaskCancelled(taskId)) throw cancelledError();

    const mods = modsOf(id);
    // 开工即顶掉上一次的记录，与后端 begin_upgrade_record 一致：只有最近一次升级能整次回滚
    const record: MockUpgradeRecord = {
      startedAt: Date.now(),
      from,
      to: { mc_version: target.mc_version, loader: target.loader, loader_version: target.loader_version },
      stage: "installing",
      historyMark: mods.history.length,
      events: [],
      migrated: [],
      disabled: [],
      worldBackups: backups,
    };
    records.set(id, record);

    let to: InstallSpecDto;
    try {
      to = await installTarget(taskId, plan, target);
    } catch (error) {
      return await abandon(id, record, hold, error);
    }
    setMockInstanceVersion(id, to);
    record.to = to;
    record.stage = "migrating";

    const failed: ModFailureDto[] = [];
    if (touchesMods) {
      phase(taskId, plan, "upgrade_mods");
      for (const [index, choice] of migrations.entries()) {
        if (isMockTaskCancelled(taskId)) return await abandon(id, record, hold, cancelledError());
        try {
          const outcome = await asModifying(
            hold,
            () => modsHandlers.update_mod({ taskId: `${taskId}:mod:${index}`, gameDir, versionId: id, fileName: choice.file_name, modVersionId: choice.mod_version_id }) as Promise<ModUpdateOutcomeDto>,
          );
          record.migrated.push(outcome.file_name);
        } catch (error) {
          if (!(error instanceof IpcError)) return await abandon(id, record, hold, error);
          failed.push({ file_name: choice.file_name, reason: withCauses(error) });
        }
        record.events = mods.history.slice(record.historyMark).map((e) => e.id);
      }
      if (isMockTaskCancelled(taskId)) return await abandon(id, record, hold, cancelledError());
      // 已经停用着的不再记：回滚升级只重新启用这次停用的
      const toDisable = [...disable, ...failed.map((f) => f.file_name)].filter((name) => !name.endsWith(DISABLED_SUFFIX));
      if (toDisable.length > 0) {
        const results = await asModifying(hold, () => modsHandlers.set_mods_enabled({ versionId: id, fileNames: toDisable, enabled: false }) as ModToggleResult[]);
        for (const result of results) {
          const failure = toggleFailure(result);
          if (failure !== null) return await abandon(id, record, hold, failure);
        }
        record.disabled = toDisable.map((name) => `${name}${DISABLED_SUFFIX}`);
      }
    }
    record.stage = "done";
    return { id, from, to, backed_up: backups, migrated: [...record.migrated], disabled: [...record.disabled], failed };
  } finally {
    endMockTask(taskId);
    hold.release();
  }
}

// ---------------------------------------------------------------- 记录与回滚

function notRevertible(id: string, reason: string): IpcError {
  return new IpcError(UPGRADE_NOT_REVERTIBLE_ERROR_CODE, `无法回滚实例「${id}」的升级：${reason}`, { id, reason });
}

function sameSpec(a: InstallSpecDto, b: InstallSpecDto): boolean {
  return a.mc_version === b.mc_version && a.loader === b.loader && a.loader_version === b.loader_version;
}

function recordDto(record: MockUpgradeRecord): UpgradeRecordDto {
  return {
    started_at: record.startedAt,
    from: record.from,
    to: record.to,
    stage: record.stage,
    migrated: record.migrated.length,
    disabled: record.disabled.length,
    world_backups: record.worldBackups,
  };
}

/** 与后端 revert_instance_upgrade 同序：先占住实例，再看有没有记录、升级之后版本动没动过、这次的更新还能不能逐条回滚。 */
async function revertUpgrade(args: MockArgs): Promise<RevertOutcomeDto> {
  const id = argReader("revert_instance_upgrade", args).string("id");
  const hold = acquireMockInstance(id, "upgrading");
  try {
    requireMockInstanceId(id);
    const record = records.get(id);
    if (record === undefined) throw notRevertible(id, "此实例没有可回滚的升级");
    // 升级途中断掉（记录没到 done）时不比：版本本来就停在半路
    if (record.stage === "done" && !sameSpec(mockInstanceSpec(id), record.to)) throw notRevertible(id, "升级之后游戏版本或加载器已改动，无法回滚");
    const history = modsOf(id).history;
    const reverted = revertedIds(history);
    const checks = historyHandlers.rollback_checks({ versionId: id }) as RollbackCheck[];
    for (const eventId of record.events) {
      const event = history.find((e) => e.id === eventId);
      if (event === undefined || event.kind !== "update" || reverted.has(eventId)) continue;
      const check = checks.find((c) => c.event_id === eventId);
      if (check === undefined) throw new Error(`mock：回滚检查里没有事件 ${eventId}`);
      if (!check.can_rollback) throw notRevertible(id, `「${event.title === null ? event.file_name : event.title}」在升级后又有改动，无法回滚`);
    }
    return await revertWithRecord(id, record, hold);
  } finally {
    hold.release();
  }
}

export const handlers: MockHandlers = {
  preview_instance_upgrade: previewUpgrade,
  upgrade_instance: upgradeInstance,
  get_upgrade_record: (args): UpgradeRecordDto | null => {
    const id = argReader("get_upgrade_record", args).string("id");
    requireMockInstanceId(id);
    const record = records.get(id);
    return record === undefined ? null : recordDto(record);
  },
  revert_instance_upgrade: revertUpgrade,
};

export function reset(): void {
  records.clear();
  lookupFailures.clear();
}
