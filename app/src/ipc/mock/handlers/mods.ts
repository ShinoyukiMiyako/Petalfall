// Mod 领域的假后端：实例内的 Mod 列表、启停、移除、更新检查与更新，发现页的版本列表、落位矩阵、安装计划与装 Mod。
// 工程与版本读共用的工程目录（ipc/mock/catalog），与发现页搜得到的是同一批工程。
// 变更历史（history.ts）读写的是这里的同一份实例状态：安装、移除与更新要在历史里留痕，两边不能各存一份。
// 判定规则与后端同一口径：缺元数据的维度不算不匹配，加载器先于 MC 版本判，新旧按发布时间比。

import { IpcError } from "../../errors";
import type { HistoryEvent } from "../../history";
import type {
  BridgeMatch,
  CompatibilityWire,
  DependencyIssue,
  DependencyRepairPlan,
  InstallPlan,
  InstalledCopy,
  InstalledMod,
  InstalledSource,
  InstanceMatchWire,
  InstanceSources,
  LocalModResult,
  MatchState,
  MissingDependenciesOutcomeDto,
  ModDependencyReport,
  ModLoader,
  ModMetadata,
  ModUpdateOutcomeDto,
  ModChangelog,
  ModDependency,
  ModToggleResult,
  ModUpdatesDto,
  ModVersionInfo,
  ModVersionList,
  OptionalDependency,
  PlannedItem,
  ReleaseChannel,
  SkipNoteDto,
  StarterGroup,
  StarterLoader,
  StarterModsDto,
  UnresolvedReason,
  UpdateCandidate,
  UpdateHold,
} from "../../mods";
import type { InstallableResourceType, ModInstallOutcomeDto, PlatformId } from "../../discover";
import { CORE_EVENT } from "../../tasks";
import { byCodeUnit, findMockSource, newestFirst, sourceVersions, type MockProject, type MockSource } from "../catalog";
import { emitMockEvent } from "../events";
import type { MockArgs, MockHandlers, MockPersist } from "../types";
import { ensureMockGameDir } from "./config";
import { argReader, cloneMockPackFiles, eventOwner, forgetMockPackFiles, mockContentDir, mockPackFiles, mockPresentPacks, mockVersionDir, parsePlatform as parsePlatformArg, renameMockPackFiles, runMockTask, simulateDownload, type MockPackFile } from "./discover";
import { acquireMockInstance, mockInstanceFacts, mockInstanceIds, withMockInstance } from "./instances";
import { beginMockTask, endMockTask, isMockTaskCancelled } from "./tasks";

const DISABLED_SUFFIX = ".disabled";
const BACKUP_SUFFIX = ".old";

/** 种子里带 Mod 的那个实例。 */
export const MOCK_MOD_INSTANCE = "1.20.1-Fabric";

interface DiskFile {
  file_name: string;
  size: number;
  modified_ms: number;
  metadata: ModMetadata | null;
}

interface LedgerRow {
  file_name: string;
  platform: PlatformId;
  project_id: string;
  version_id: string;
  version_number: string | null;
  title: string | null;
  icon_url: string | null;
  dependency_of: string | null;
  /** 装进实例的时刻，UNIX 秒；顶替旧版本时沿用旧行的值。 */
  installed_at: number;
  update_hold: UpdateHold | null;
}

export interface MockInstance {
  mc_version: string | null;
  /** 实例已装加载器的小写名。 */
  loaders: string[];
  /** mods 目录里的全部文件，含 `.disabled` 与 `.old`。 */
  files: DiskFile[];
  ledger: LedgerRow[];
  history: HistoryEvent[];
}

function metadata(modId: string, name: string, ver: string, minecraft = "~1.20.1", requires: string[] = []): ModMetadata {
  return {
    mod_id: modId,
    name,
    version: ver,
    description: null,
    authors: [],
    depends: ["fabricloader", "minecraft", ...requires],
    minecraft_version: minecraft,
    icon: `assets/${modId}/icon.png`,
    loader: "fabric",
    format: "fabric",
  };
}

/**
 * 种子实例的卷宗行：都是从 Modrinth 装的，图标地址是当时平台给的那张（目录本身不带图，假后端不托管图片）。
 * 装进实例的时刻取那个文件的修改时刻：种子里的文件装上之后都没再动过。
 */
function ledgerRow(file: DiskFile, projectId: string, versionId: string, versionNumber: string, dependencyOf: string | null): LedgerRow {
  const fileName = ledgerKey(file.file_name);
  const found = findMockSource("modrinth", projectId);
  if (found === undefined) throw new Error(`mock 种子引用了目录里没有的工程 ${projectId}`);
  if (!found.source.versions.some((v) => v.info.version_id === versionId)) throw new Error(`mock 种子引用了目录里没有的版本 ${versionId}`);
  return {
    file_name: fileName,
    platform: "modrinth",
    project_id: projectId,
    version_id: versionId,
    version_number: versionNumber,
    title: found.project.title,
    icon_url: `https://cdn.modrinth.com/data/${projectId}/icon.png`,
    dependency_of: dependencyOf,
    installed_at: Math.floor(file.modified_ms / 1000),
    update_hold: null,
  };
}

function seedInstances(): Map<string, MockInstance> {
  const day = 86_400_000;
  const base = Date.UTC(2026, 9, 1);
  // 卷宗记 Fabric API 随 Sodium 带入，Sodium 的描述文件也就得声明它，依赖体检才不把它当成孤儿前置。
  const sodium: DiskFile = { file_name: "AANobbMI-0.5.3.jar", size: 1_048_576, modified_ms: base - 30 * day, metadata: metadata("sodium", "Sodium", "0.5.3", "~1.20.1", ["fabric-api"]) };
  const fabricApi: DiskFile = { file_name: "P7dR8mSH-0.92.2.jar", size: 2_097_152, modified_ms: base - 30 * day, metadata: metadata("fabric-api", "Fabric API", "0.92.2") };
  const lithium: DiskFile = { file_name: "gvQqBUqZ-0.11.2.jar.disabled", size: 524_288, modified_ms: base - 10 * day, metadata: metadata("lithium", "Lithium", "0.11.2") };
  return new Map<string, MockInstance>([
    [
      MOCK_MOD_INSTANCE,
      {
        mc_version: "1.20.1",
        loaders: ["fabric"],
        files: [sodium, fabricApi, lithium, { file_name: "handmade-1.0.jar", size: 4_096, modified_ms: base - day, metadata: metadata("handmade", "Handmade", "1.0") }],
        ledger: [
          ledgerRow(sodium, "AANobbMI", "sodium-053", "0.5.3", null),
          ledgerRow(fabricApi, "P7dR8mSH", "fapi-0922", "0.92.2", "AANobbMI"),
          ledgerRow(lithium, "gvQqBUqZ", "lith-060", "0.11.2", null),
        ],
        history: [{ kind: "install", id: "1790000000-001", at: 1_790_000_000, files: ["AANobbMI-0.5.3.jar", "P7dR8mSH-0.92.2.jar"] }],
      },
    ],
    ["1.20.1-Forge", { mc_version: "1.20.1", loaders: ["forge"], files: [], ledger: [], history: [] }],
    ["1.21", { mc_version: "1.21", loaders: [], files: [], ledger: [], history: [] }],
    [
      "樱花生存",
      {
        mc_version: "1.21.1",
        loaders: ["fabric"],
        files: SAKURA_MODS.map(([modId, name, ver]) => ({
          file_name: `${modId}-${ver}.jar`,
          size: 786_432,
          modified_ms: base - 12 * day,
          metadata: metadata(modId, name, ver, "~1.21.1"),
        })),
        ledger: [],
        history: [],
      },
    ],
    [
      "RLCraft",
      {
        mc_version: "1.12.2",
        loaders: ["forge"],
        // 老 Forge 整合包的 jar 多数没有能解析的元数据，按读不出元数据的文件种。
        files: Array.from({ length: RLCRAFT_MOD_COUNT }, (_, i) => ({
          file_name: `rlcraft-mod-${String(i + 1).padStart(3, "0")}.jar`,
          size: 262_144,
          modified_ms: base - 90 * day,
          metadata: null,
        })),
        ledger: [],
        history: [],
      },
    ],
  ]);
}

/** 樱花生存实例里本地放进去的 Mod：[mod id, 名称, 版本]。 */
const SAKURA_MODS: readonly (readonly [string, string, string])[] = [
  ["sodium", "Sodium", "0.6.5"],
  ["lithium", "Lithium", "0.14.3"],
  ["iris", "Iris", "1.8.1"],
  ["fabric-api", "Fabric API", "0.107.0"],
  ["modmenu", "Mod Menu", "11.0.3"],
  ["indium", "Indium", "1.0.35"],
  ["entityculling", "Entity Culling", "1.7.2"],
  ["ferritecore", "FerriteCore", "7.0.2"],
  ["krypton", "Krypton", "0.2.8"],
  ["lambdynlights", "LambDynamicLights", "3.1.2"],
  ["appleskin", "AppleSkin", "3.0.5"],
  ["jei", "Just Enough Items", "19.21.0"],
];
const RLCRAFT_MOD_COUNT = 182;

let instances = seedInstances();

// ---- 与 history.ts 共用的工具 ----

/** 实例是否存在以实例 mock 为准；这里只保存 Mod 一侧的状态，没种过数据的实例按空 mods 目录起步。 */
/** 能加载光影包的 Mod 的 mod_id，与后端 `SHADER_LOADER_MOD_IDS` 同一份。 */
const SHADER_LOADER_MOD_IDS: ReadonlySet<string> = new Set(["iris", "oculus", "optifabric"]);

/**
 * 与后端同一口径：版本带着 OptiFine，或启用着能加载光影的 Mod；Forge 与 NeoForge 会加载 mods 里的 OptiFine，也算，Fabric 不加载它。
 * 假后端读不出 jar 的内容，OptiFine 只按描述文件里的 mod_id 认。
 */
function hasShaderLoader(id: string, instance: MockInstance): boolean {
  const facts = mockInstanceFacts(id);
  if (facts !== null && facts.loaders.includes("optifine")) return true;
  const loadsOptifine = instance.loaders.includes("forge") || instance.loaders.includes("neoforge");
  return instance.files.some(
    (f) =>
      !f.file_name.endsWith(DISABLED_SUFFIX) &&
      f.file_name.endsWith(".jar") &&
      f.metadata !== null &&
      (SHADER_LOADER_MOD_IDS.has(f.metadata.mod_id) || (loadsOptifine && f.metadata.mod_id === "optifine")),
  );
}

export function mockInstance(versionId: unknown): MockInstance {
  const id = requireString(versionId, "versionId");
  const facts = mockInstanceFacts(id);
  if (facts === null) throw new IpcError("version_not_installed", `本地未安装版本 ${id}`, { id });
  const known = instances.get(id);
  if (known) return known;
  const fresh: MockInstance = { mc_version: facts.mc_version, loaders: facts.loaders.filter(isModLoader), files: [], ledger: [], history: [] };
  instances.set(id, fresh);
  return fresh;
}

export function mockModsDir(versionId: string): string {
  return `${mockContentDir(versionId)}\\mods`;
}

/** 版本目录元数据子目录中的历史文件。 */
export function mockHistoryPath(versionId: string): string {
  return `${mockVersionDir(versionId)}\\.petalfall\\history.json`;
}

/** 与后端 refuse 的形状一致：正文是「文件 IO 失败: 路径」，中文原因在原因链里。 */
export function refuse(path: string, reason: string): IpcError {
  return new IpcError("io", `文件 IO 失败: ${path.replaceAll("/", "\\")}`, { causes: [reason] });
}

export function requireString(value: unknown, name: string): string {
  if (typeof value !== "string") throw new Error(`mock 命令缺少字符串参数 ${name}`);
  return value;
}

export function requireNonEmpty(value: unknown, name: string): string {
  const text = requireString(value, name);
  if (text.trim() === "") throw new IpcError("invalid_argument", `${snake(name)} 不能为空`);
  return text;
}

function snake(name: string): string {
  return name.replace(/[A-Z]/g, (c) => `_${c.toLowerCase()}`);
}

/** 与后端同一个秒 + 三位序号的事件 id。 */
export function nextEventId(history: HistoryEvent[], at: number): string {
  const prefix = `${at}-`;
  const seqs = history.map((e) => e.id).filter((id) => id.startsWith(prefix)).map((id) => Number(id.slice(prefix.length))).filter(Number.isInteger);
  const next = seqs.length === 0 ? 1 : Math.max(...seqs) + 1;
  return `${at}-${String(next).padStart(3, "0")}`;
}

export function nowSeconds(): number {
  return Math.floor(Date.now() / 1000);
}

export function ledgerKey(fileName: string): string {
  return fileName.endsWith(DISABLED_SUFFIX) ? fileName.slice(0, -DISABLED_SUFFIX.length) : fileName;
}

export function hasFile(instance: MockInstance, fileName: string): boolean {
  return instance.files.some((f) => f.file_name === fileName);
}

/** 启用态或禁用态都算在。 */
export function present(instance: MockInstance, key: string): boolean {
  return hasFile(instance, key) || hasFile(instance, `${key}${DISABLED_SUFFIX}`);
}

export { BACKUP_SUFFIX, DISABLED_SUFFIX };

// ---- 判定 ----

const MOD_LOADERS: Readonly<Record<ModLoader, true>> = { fabric: true, quilt: true, forge: true, neoforge: true, liteloader: true };

function isModLoader(name: string): name is ModLoader {
  return name in MOD_LOADERS;
}

/**
 * 装着这些加载器的实例能跑哪些加载器的 Mod，与后端 compat.rs 的 runnable_loaders 同一条规则：Quilt 借 Fabric，
 * 1.20.1 的 NeoForge 借 Forge，被借的那一家实例自己装着时不算借。不照做的话，预览里搜得到的版本在落位时判成装不上。
 */
function runnableKinds(kinds: readonly ModLoader[], mcVersion: string | null): ModLoader[] {
  const runnable = [...kinds];
  if (kinds.includes("quilt") && !kinds.includes("fabric")) runnable.push("fabric");
  if (kinds.includes("neoforge") && !kinds.includes("forge") && mcVersion === "1.20.1") runnable.push("forge");
  return runnable;
}

function classify(v: ModVersionInfo, mcVersion: string | null, instanceLoaders: string[]): CompatibilityWire {
  const kinds = instanceLoaders.filter(isModLoader);
  if (v.loaders.length > 0) {
    if (kinds.length === 0) return { kind: "mismatch", reason: { kind: "no_mod_loader" } };
    const runnable = runnableKinds(kinds, mcVersion);
    if (!v.loaders.some((l) => runnable.includes(l))) {
      return { kind: "mismatch", reason: { kind: "loader_mismatch", needed: v.loaders, installed: kinds } };
    }
  }
  const game = classifyGameVersion(v, mcVersion);
  if (game.kind === "match" && v.loaders.length === 0) return { kind: "unknown", reason: { kind: "loaders_unlisted" } };
  return game;
}

/** 只看游戏版本一维：资源包、光影、数据包由游戏本体读取，与 Mod 加载器无关（与后端同一口径）。 */
function classifyGameVersion(v: ModVersionInfo, mcVersion: string | null): CompatibilityWire {
  if (mcVersion === null) return { kind: "unknown", reason: { kind: "instance_version_unknown" } };
  if (v.game_versions.length === 0) return { kind: "unknown", reason: { kind: "game_versions_unlisted" } };
  if (!v.game_versions.includes(mcVersion)) return { kind: "mismatch", reason: { kind: "game_version_mismatch", mc_version: mcVersion } };
  return { kind: "match" };
}

function judge(type: InstallableResourceType, v: ModVersionInfo, instance: MockInstance): CompatibilityWire {
  return type === "mod" ? classify(v, instance.mc_version, instance.loaders) : classifyGameVersion(v, instance.mc_version);
}

/** 整合包与插件不装进已有实例，没有落位矩阵。 */
function parseMatchType(value: unknown): InstallableResourceType {
  const raw = requireString(value, "resourceType");
  switch (raw) {
    case "mod":
    case "resource_pack":
    case "shader":
    case "data_pack":
    case "world":
      return raw;
    case "modpack":
    case "plugin":
      throw new IpcError("invalid_argument", `安装目标无效：${raw} 不安装到已有实例，没有落位矩阵`);
    default:
      throw new IpcError("invalid_argument", `未知资源类型 ${raw}`);
  }
}

export function pickBest(type: InstallableResourceType, versions: ModVersionInfo[], instance: MockInstance): [CompatibilityWire, ModVersionInfo | null] {
  let unknown: [CompatibilityWire, ModVersionInfo] | null = null;
  let firstReason: CompatibilityWire | null = null;
  for (const v of newestFirst(versions)) {
    const c = judge(type, v, instance);
    if (c.kind === "match") return [c, v];
    if (c.kind === "unknown" && unknown === null) unknown = [c, v];
    if (c.kind === "mismatch" && firstReason === null) firstReason = c;
  }
  if (unknown) return unknown;
  return [firstReason ?? { kind: "mismatch", reason: { kind: "no_versions" } }, null];
}

const TIER: Record<MatchState, number> = { compatible: 0, maybe: 1, installed: 2, incompatible: 3 };

/** Connector 的 mod id，与后端 `CONNECTOR_MOD_IDS` 同一份：Forge 1.20.1 上是 connectormod，NeoForge 各版是 connector。 */
const CONNECTOR_MOD_IDS: ReadonlySet<string> = new Set(["connectormod", "connector"]);

/** Connector 发布过的版本线。后端按 Connector 在 Modrinth 上的版本列表判，假目录里没有 Connector 这个工程，按它实际发布过的写死。 */
const MOCK_CONNECTOR_LINES: readonly { loader: ModLoader; mc: string }[] = [
  { loader: "forge", mc: "1.20.1" },
  { loader: "neoforge", mc: "1.21.1" },
];

/**
 * 与后端同一口径：只给 Modrinth 上的 Mod，原生构建一份都用不上（best 为空）、实例是 Forge 或 NeoForge、Connector 有这条版本线、
 * 工程有这个 MC 版本的 Fabric 构建时，给出经桥接要装的那一份。假后端的安装计划不会带上 Connector 与 Forgified Fabric API。
 */
function mockBridge(platform: PlatformId, type: InstallableResourceType, versions: ModVersionInfo[], instance: MockInstance, best: ModVersionInfo | null): BridgeMatch | null {
  if (platform !== "modrinth" || type !== "mod" || best !== null || instance.mc_version === null) return null;
  const mc = instance.mc_version;
  const kinds = instance.loaders.filter(isModLoader);
  if (kinds.includes("fabric") || kinds.includes("quilt")) return null;
  const native = kinds.includes("neoforge") ? "neoforge" : kinds.includes("forge") ? "forge" : null;
  if (native === null || !MOCK_CONNECTOR_LINES.some((line) => line.loader === native && line.mc === mc)) return null;
  const fabric = newestFirst(versions).find((v) => v.loaders.includes("fabric") && !v.loaders.includes(native) && v.game_versions.includes(mc));
  if (fabric === undefined) return null;
  const connectorInstalled = instance.files.some((f) => !f.file_name.endsWith(DISABLED_SUFFIX) && f.metadata !== null && CONNECTOR_MOD_IDS.has(f.metadata.mod_id));
  return { version: fabric, connector_installed: connectorInstalled };
}

// ---- 目录查询 ----

function parsePlatform(value: unknown): PlatformId {
  if (value === "modrinth" || value === "curseforge") return value;
  throw new IpcError("invalid_argument", `未知资源平台 ${String(value)}`);
}

function project(platform: PlatformId, projectId: string): { project: MockProject; source: MockSource } {
  const found = findMockSource(platform, projectId);
  if (found === undefined) throw new IpcError("mod_platform_failed", `${platform} 请求失败: HTTP 404`, { status: 404 });
  return found;
}

function projectVersions(platform: PlatformId, projectId: string): ModVersionInfo[] {
  return sourceVersions(project(platform, projectId).source)
    .filter((v) => !isDelisted(platform, projectId, v.version_id))
    .map((v) => withDependencies(withChannel(v)));
}

function findVersion(platform: PlatformId, projectId: string, versionId: string): ModVersionInfo {
  const found = findMockSource(platform, projectId)?.source.versions.find((v) => v.info.version_id === versionId);
  if (found === undefined || isDelisted(platform, projectId, versionId)) {
    throw new IpcError("mod_version_not_found", `平台 ${platform === "modrinth" ? "Modrinth" : "CurseForge"} 上工程 ${projectId} 未找到版本 ${versionId}`);
  }
  return withDependencies(withChannel(found.info));
}

const channelOverrides = new Map<string, ReleaseChannel>();

/**
 * 测试与演示用：把某个版本改标成别的发布通道。种子目录里的版本全是正式版，按通道过滤更新候选的规则只能这样造出来；
 * 版本列表、更新检查、安装计划读到的都是改标后的值。
 */
export function setMockVersionChannel(platform: PlatformId, versionId: string, channel: ReleaseChannel): void {
  channelOverrides.set(`${platform}:${versionId}`, channel);
}

function withChannel(v: ModVersionInfo): ModVersionInfo {
  const channel = channelOverrides.get(`${v.platform}:${v.version_id}`);
  return channel === undefined ? v : { ...v, release_channel: channel };
}

const dependencyOverrides = new Map<string, ModDependency[]>();

/**
 * 测试与演示用：改写某个版本声明的依赖。种子目录里的可选前置只有 Sodium 声明的 Mod Menu，Mod Menu 自己又不带前置，
 * 「勾选的可选前置带出它的必需前置」「可选前置被别处的必需声明带进计划」这类关系只能这样造出来；
 * 版本列表与安装计划读到的都是改写后的值。
 */
export function setMockVersionDependencies(platform: PlatformId, versionId: string, dependencies: ModDependency[]): void {
  dependencyOverrides.set(`${platform}:${versionId}`, dependencies);
}

function withDependencies(v: ModVersionInfo): ModVersionInfo {
  const dependencies = dependencyOverrides.get(`${v.platform}:${v.version_id}`);
  return dependencies === undefined ? v : { ...v, dependencies };
}

function matchesFilters(v: ModVersionInfo, gameVersions: string[], loaders: ModLoader[]): boolean {
  const gameOk = gameVersions.length === 0 || v.game_versions.length === 0 || v.game_versions.some((g) => gameVersions.includes(g));
  const loaderOk = loaders.length === 0 || v.loaders.length === 0 || v.loaders.some((l) => loaders.includes(l));
  return gameOk && loaderOk;
}

// ---- 计划与落位 ----

function installedExact(instance: MockInstance, v: ModVersionInfo): boolean {
  return instance.ledger.some((r) => r.platform === v.platform && r.project_id === v.project_id && r.version_id === v.version_id && present(instance, r.file_name));
}

function installedAny(instance: MockInstance, platform: PlatformId, projectId: string): LedgerRow | undefined {
  return instance.ledger.find((r) => r.platform === platform && r.project_id === projectId && present(instance, r.file_name));
}

/** unmet 与后端同一口径：skipped 里说必需前置的那几条，只随更新结果带回，确认计划的出参没有这个键。 */
interface MockPlan extends InstallPlan {
  unmet: SkipNoteDto[];
}

/** selected 是玩家勾选的可选前置（工程标识）；对不上任何一条可选声明的不起作用。 */
function plan(instance: MockInstance, root: ModVersionInfo, selected: readonly string[]): MockPlan {
  const items: PlannedItem[] = [];
  const optional: OptionalDependency[] = [];
  const skipped: SkipNoteDto[] = [];
  const unmet: SkipNoteDto[] = [];
  const skipRequired = (note: SkipNoteDto) => {
    skipped.push(note);
    unmet.push(note);
  };
  const visited = new Set([root.project_id]);
  const titleOf = (id: string): string | null => {
    const found = findMockSource(root.platform, id);
    return found === undefined ? null : found.project.title;
  };
  // 取不到标题时留着工程标识
  const name = (id: string): string => titleOf(id) ?? id;
  const nameOrNull = (id: string | null): string | null => (id === null ? null : name(id));
  // 必需前置与勾选了的可选前置共用这一段：已展开过的不再进计划，装着的沿用，否则择优；没有可用版本时记说明、不出计划项
  const resolve = (owner: ModVersionInfo, projectId: string): PlannedItem[] => {
    if (visited.has(projectId)) return [];
    visited.add(projectId);
    const kept = installedAny(instance, owner.platform, projectId);
    if (kept) {
      // 装着的那一版在平台上没了也算已满足，只按卷宗列出，与后端一致
      return [
        isDelisted(kept.platform, kept.project_id, kept.version_id)
          ? plannedFromLedger(kept, owner.project_id)
          : plannedFromPlatform(findVersion(owner.platform, projectId, kept.version_id), owner.project_id, true),
      ];
    }
    const candidates = projectVersions(owner.platform, projectId);
    const chosen = newestFirst(candidates).find((c) => classify(c, instance.mc_version, instance.loaders).kind !== "mismatch");
    if (chosen) return [plannedFromPlatform(chosen, owner.project_id, false)];
    skipRequired({ kind: "no_compatible_version", project: name(projectId) });
    return [];
  };
  const stack: PlannedItem[] = [plannedFromPlatform(root, null, installedExact(instance, root))];
  for (let item = stack.pop(); item !== undefined; item = stack.pop()) {
    const v = item.version;
    const children: PlannedItem[] = [];
    for (const dep of v.dependencies) {
      if (dep.kind === "optional") {
        if (dep.project_id === null) skipped.push({ kind: "optional" });
        // 已在计划里或实例里已装着的不列出，也不记说明
        else if (!visited.has(dep.project_id) && installedAny(instance, v.platform, dep.project_id) === undefined) {
          const id = dep.project_id;
          if (!optional.some((o) => o.project_id === id)) optional.push({ project_id: id, title: titleOf(id), declared_by: v.project_id });
          if (selected.includes(id)) children.push(...resolve(v, id));
        }
      } else if (dep.kind === "incompatible") skipped.push({ kind: "incompatible", file_name: v.file_name, project: nameOrNull(dep.project_id) });
      else if (dep.kind === "embedded") skipped.push({ kind: "embedded", file_name: v.file_name, project: nameOrNull(dep.project_id) });
      else if (dep.kind === "tool") skipped.push({ kind: "tool", project: nameOrNull(dep.project_id) });
      else if (dep.project_id === null) skipRequired({ kind: "missing_project_id", file_name: v.file_name });
      else children.push(...resolve(v, dep.project_id));
    }
    stack.push(...children.reverse());
    items.push(item);
  }
  // 没勾选、列出之后又被别的项的必需声明带进计划的，不再让玩家勾选
  const listed = optional.filter((o) => selected.includes(o.project_id) || !visited.has(o.project_id));
  return { items, optional: listed, skipped, unmet };
}

// 目录不带图（假后端不托管图片），平台给的计划项图标为空
function plannedFromPlatform(v: ModVersionInfo, requiredBy: string | null, satisfied: boolean): PlannedItem {
  return { version: v, title: project(v.platform, v.project_id).project.title, icon_url: null, required_by: requiredBy, already_satisfied: satisfied };
}

/** 已装、平台上已下架的前置：版本信息只有卷宗记着的那些，平台才有的字段空着；工程还在时名字取平台的。 */
function plannedFromLedger(row: LedgerRow, requiredBy: string): PlannedItem {
  const listed = findMockSource(row.platform, row.project_id);
  return {
    version: {
      version_id: row.version_id,
      project_id: row.project_id,
      platform: row.platform,
      name: row.file_name,
      version_number: row.version_number === null ? row.version_id : row.version_number,
      release_channel: "release",
      game_versions: [],
      loaders: [],
      file_name: row.file_name,
      file_size: null,
      // 假后端的卷宗不记 sha1
      sha1: null,
      download_url: null,
      date_published: "",
      dependencies: [],
    },
    title: listed === undefined ? row.title : listed.project.title,
    icon_url: listed === undefined ? row.icon_url : null,
    required_by: requiredBy,
    already_satisfied: true,
    delisted: true,
  };
}

function busyCheck(versionId: string, fileName: string): void {
  if (busyFiles.has(`${versionId}/${fileName}`)) {
    const path = `${mockModsDir(versionId)}\\${fileName}`;
    throw new IpcError("mod_file_busy", `${fileName} 正被其他程序占用（游戏可能正在运行）。请结束游戏后重试`, { path });
  }
}

const busyFiles = new Set<string>();

/** 测试与演示用：把某个 Mod 文件标成「正被游戏占用」，之后改动它的命令以 mod_file_busy 拒绝。 */
export function setMockModFileBusy(versionId: string, fileName: string, busy: boolean): void {
  if (busy) busyFiles.add(`${versionId}/${fileName}`);
  else busyFiles.delete(`${versionId}/${fileName}`);
}

const truncatedListings = new Set<string>();

/**
 * 测试与演示用：让某工程不过滤的版本列表标成截断（后端在 CurseForge 文件翻到页数上限还没完时这样标）。
 * 种子目录里的工程没有那么多版本，只能这样造出这种状态。
 */
export function setMockVersionListTruncated(platform: PlatformId, projectId: string, truncated: boolean): void {
  if (truncated) truncatedListings.add(`${platform}:${projectId}`);
  else truncatedListings.delete(`${platform}:${projectId}`);
}

const delistedVersions = new Set<string>();

function isDelisted(platform: PlatformId, projectId: string, versionId: string): boolean {
  return delistedVersions.has(`${platform}:${projectId}:${versionId}`);
}

/**
 * 测试与演示用：让某个版本从平台上下架。单版本查询报 mod_version_not_found，版本列表里也不再有它；
 * 已装在实例里的那份文件与卷宗不动。种子目录是固定的，只能这样造出「已装的版本在平台上没了」。
 */
export function setMockVersionDelisted(platform: PlatformId, projectId: string, versionId: string, delisted: boolean): void {
  if (delisted) delistedVersions.add(`${platform}:${projectId}:${versionId}`);
  else delistedVersions.delete(`${platform}:${projectId}:${versionId}`);
}

export function assertNotBusy(versionId: string, fileNames: string[]): void {
  for (const name of fileNames) busyCheck(versionId, name);
}

function modFileName(args: MockArgs, versionId: string): string {
  return checkedModFileName(requireNonEmpty(args.fileName, "fileName"), versionId);
}

function checkedModFileName(fileName: string, versionId: string): string {
  if (fileName.includes("/") || fileName.includes("\\") || !ledgerKey(fileName).endsWith(".jar")) {
    throw refuse(`${mockModsDir(versionId)}\\${fileName}`, `${fileName} 不是 mods 目录里的 Mod 文件名`);
  }
  return fileName;
}

/** 已经占住实例之后的单个文件启停，单个与批量共用；返回改名后的路径。 */
function toggleModFile(id: string, instance: MockInstance, fileName: string, enabled: boolean): string {
  busyCheck(id, fileName);
  const key = ledgerKey(fileName);
  const target = enabled ? key : `${key}${DISABLED_SUFFIX}`;
  // 与后端一致：已是目标状态就原样返回，不动文件。
  if (target === fileName) return `${mockModsDir(id)}\\${fileName}`;
  const targetPath = `${mockModsDir(id)}\\${target}`;
  if (hasFile(instance, target)) throw new IpcError("mod_state_conflict", `Mod 启用状态切换失败：目标文件已存在 ${targetPath}`);
  const file = instance.files.find((f) => f.file_name === fileName);
  if (!file) throw new IpcError("mod_platform_failed", `文件 IO 失败: ${targetPath}`);
  file.file_name = target;
  return targetPath;
}

/** 批量启停的文件名：参数校验与后端同文，先于占住实例。 */
function batchFileNames(value: unknown): string[] {
  if (!Array.isArray(value)) throw new Error("set_mods_enabled 缺少数组参数 fileNames");
  const names = value.map((n) => requireString(n, "fileNames[]"));
  if (names.length === 0) throw new IpcError("invalid_argument", "file_names 不能为空");
  if (names.some((n) => n.trim() === "")) throw new IpcError("invalid_argument", "file_names 中有空文件名");
  const seen = new Set<string>();
  for (const name of names) {
    if (seen.has(name)) throw new IpcError("invalid_argument", `file_names 中有重复的 ${name}`);
    seen.add(name);
  }
  return names;
}

/** 添加本地 jar 的路径：参数校验与后端同文，先于占住实例。 */
function localModPaths(value: unknown): string[] {
  if (!Array.isArray(value)) throw new Error("add_local_mods 缺少数组参数 paths");
  const paths = value.map((p) => requireString(p, "paths[]"));
  if (paths.length === 0) throw new IpcError("invalid_argument", "paths 不能为空");
  if (paths.some((p) => p.trim() === "")) throw new IpcError("invalid_argument", "paths 中有空路径");
  return paths;
}

/** 已经占住实例之后的单个本地 jar：与后端一样按文件名与 mod_id 查重，返回落盘的文件名。假后端读不到真文件，mod_id 取文件名去掉扩展名。 */
function addLocalFile(instance: MockInstance, source: string): string {
  const name = source.slice(source.lastIndexOf("\\") + 1);
  const refused = (message: string, reason: Record<string, string>) => new IpcError("local_mod_refused", message, { path: source, ...reason });
  if (!name.toLowerCase().endsWith(".jar")) throw refused(`${name} 不是 .jar 文件`, { reason: "not_jar", file_name: name });
  const stem = name.slice(0, -".jar".length);
  const fileName = `${stem}.jar`;
  if (present(instance, fileName)) throw refused(`mods 目录中已有 ${fileName}。请先移除该文件再添加`, { reason: "name_taken", file_name: fileName });
  const twin = instance.files.find((f) => f.metadata !== null && f.metadata.mod_id === stem);
  if (twin !== undefined) throw refused(`实例中已有同一个 Mod（${twin.file_name}）。请先移除该 Mod 再添加`, { reason: "mod_installed", existing: twin.file_name });
  instance.files.push({ file_name: fileName, size: 4_096, modified_ms: Date.now(), metadata: metadata(stem, stem, "1.0") });
  return fileName;
}

/**
 * 更新检查设置：null 为恢复检查；形状与后端核心类型的 serde 名一致，认不出的原样写进报错。
 * 后端形参是 Option，Tauri 对缺省的键给 None，所以不带 hold 与显式传 null 一样都是恢复检查。
 */
function parseUpdateHold(args: MockArgs): UpdateHold | null {
  const raw = args.hold;
  if (raw === undefined || raw === null) return null;
  const unknown = () => new IpcError("invalid_argument", `未知的更新设置 ${JSON.stringify(raw)}`);
  if (typeof raw !== "object" || raw === undefined || !("kind" in raw)) throw unknown();
  if (raw.kind === "ignored") return { kind: "ignored" };
  if (raw.kind !== "pinned" || !("version_id" in raw) || typeof raw.version_id !== "string") throw unknown();
  if (raw.version_id.trim() === "") throw new IpcError("invalid_argument", "hold.version_id 不能为空");
  return { kind: "pinned", version_id: raw.version_id };
}

function sameHold(a: UpdateHold | null, b: UpdateHold | null): boolean {
  if (a === null || b === null) return a === b;
  if (a.kind === "ignored" || b.kind === "ignored") return a.kind === b.kind;
  return a.version_id === b.version_id;
}

/** 与后端 UpdateHold::after_switch 一致：更新、回滚把 Mod 从 from 换到 to 时，锁在 from 上的锁定跟到 to，别的设置照旧。 */
export function holdAfterSwitch(hold: UpdateHold | null, from: string, to: string): UpdateHold | null {
  return hold !== null && hold.kind === "pinned" && hold.version_id === from ? { kind: "pinned", version_id: to } : hold;
}

const changelogOverrides = new Map<string, string | null>();

/** 测试与演示用：登记某个平台版本的更新日志原文（null 表示平台没写）；没登记的版本给一段固定的合成内容。 */
export function setMockChangelog(platform: PlatformId, versionId: string, body: string | null): void {
  changelogOverrides.set(`${platform}:${versionId}`, body);
}

/** 与后端一样：平台给空串或纯空白也算没写。 */
function changelogBody(v: ModVersionInfo): string | null {
  const key = `${v.platform}:${v.version_id}`;
  const body = changelogOverrides.has(key) ? changelogOverrides.get(key) : syntheticChangelog(v);
  if (body === undefined) throw new Error(`mock 更新日志登记表里 ${key} 的值丢了`);
  return body === null || body.trim() === "" ? null : body;
}

function syntheticChangelog(v: ModVersionInfo): string {
  if (v.platform === "modrinth") return `## ${v.version_number}\n\n- 修复与新版加载器的兼容问题\n- 降低区块加载时的内存占用\n`;
  return `<p>${v.version_number} 更新内容</p><ul><li>修复与新版加载器的兼容问题</li><li>降低区块加载时的内存占用</li></ul>`;
}

/** mods 目录里算作 Mod 的文件：.jar 与停用的 .jar.disabled，更新留下的 .old 备份不算，口径同后端 count_mod_files。 */
function modFiles(instance: MockInstance): DiskFile[] {
  return instance.files.filter((f) => ledgerKey(f.file_name).endsWith(".jar"));
}

/** 实例列表的 mod_count：与 list_mods 用同一个过滤数同一份文件表。没种过 Mod 的实例为空目录。 */
export function mockModFileCount(versionId: string): number {
  const known = instances.get(versionId);
  return known === undefined ? 0 : modFiles(known).length;
}

/** 实例改名时 Mod 与资源包这一侧的状态跟着走（后端的 mods、resourcepacks 等目录就在实例目录里）。 */
export function renameMockMods(from: string, to: string): void {
  renameMockPackFiles(from, to);
  const known = instances.get(from);
  if (known === undefined) return;
  instances.delete(from);
  instances.set(to, known);
}

/**
 * 复制实例时 Mod 与资源包这一侧的状态（文件、卷宗、历史与装过的资源包、光影、数据包）整份复制一份给新实例，两边此后各改各的
 * （后端的 mods、resourcepacks 等目录与元数据目录随实例目录整份复制）。源实例从没被读过 Mod 时没有记录，新实例同样按空 mods
 * 目录起步。
 */
export function cloneMockMods(from: string, to: string): void {
  cloneMockPackFiles(from, to);
  const known = instances.get(from);
  if (known === undefined) return;
  instances.set(to, structuredClone(known));
}

/** 实例删除时一并忘掉 Mod 与资源包这一侧的状态，免得同名新实例凭空带着旧 Mod。 */
export function forgetMockMods(versionId: string): void {
  forgetMockPackFiles(versionId);
  instances.delete(versionId);
}

/**
 * 资源包、光影、数据包没有卷宗，与后端一样拿装着的文件对工程的版本列表：同名且大小对得上才认作那个版本。
 * 数据包看全部存档，几个存档都有时取存档名排在最前的那个。
 */
function installedPack(versionId: string, type: "resource_pack" | "shader", known: readonly ModVersionInfo[]): InstalledCopy | null {
  for (const file of mockPresentPacks(versionId, type)) {
    const version = known.find((v) => v.file_name === file.file_name && (v.file_size === null || v.file_size === file.size));
    if (version !== undefined) return { file_name: file.file_name, version_id: version.version_id, version_number: version.version_number, world: null };
  }
  return null;
}

/** 数据包按存档各认各的：每个存档取认得出的里面发布最新的那个，按存档文件夹名排序，与后端 find_data_packs 一致。 */
function installedWorldPacks(versionId: string, known: readonly ModVersionInfo[]): InstalledCopy[] {
  const files = mockPackFiles(versionId).filter((f) => f.type === "data_pack");
  const worlds = [...new Set(files.map(packWorld))].sort(byCodeUnit);
  return worlds.flatMap((world) => {
    const here = files.filter((f) => f.world === world);
    const version = known.find((v) => here.some((f) => f.file_name === v.file_name && (v.file_size === null || v.file_size === f.size)));
    return version === undefined ? [] : [{ file_name: version.file_name, version_id: version.version_id, version_number: version.version_number, world }];
  });
}

function packWorld(file: MockPackFile): string {
  if (file.world === null) throw new Error(`mock 里的数据包 ${file.file_name} 没有记装在哪个存档`);
  return file.world;
}

function listMods(versionId: string, instance: MockInstance): InstalledMod[] {
  return modFiles(instance)
    .sort((a, b) => byCodeUnit(a.file_name, b.file_name))
    .map((f) => {
      const row = instance.ledger.find((r) => r.file_name === ledgerKey(f.file_name));
      return {
        path: `${mockModsDir(versionId)}\\${f.file_name}`,
        file_name: f.file_name,
        enabled: !f.file_name.endsWith(DISABLED_SUFFIX),
        size: f.size,
        modified_ms: f.modified_ms,
        metadata: f.metadata,
        icon_url: row ? row.icon_url : null,
        source: row
          ? {
              platform: row.platform,
              project_id: row.project_id,
              version_id: row.version_id,
              version_number: row.version_number,
              title: row.title,
              dependency_of: row.dependency_of,
              installed_at: row.installed_at,
              update_hold: row.update_hold,
            }
          : null,
      };
    });
}

/** 加载器与游戏自己提供的 id：不当成要另装的前置，不算重复。与后端依赖体检同一张表。 */
const PLATFORM_IDS: ReadonlySet<string> = new Set(["minecraft", "java", "fabricloader", "quilt_loader", "forge", "neoforge", "fml", "javafml", "mixinextras"]);

/**
 * 依赖体检，口径同后端：id 不分大小写，平台 id 与自己提供的不算前置；缺前置只看已启用的要求方，关系图启用停用都进。
 * 种子的元数据只有 mod_id 与 depends，没有 provides、内嵌与版本约束，所以只产出缺前置与重复，不产出版本不符。
 */
function dependencyReport(instance: MockInstance): ModDependencyReport {
  const files = modFiles(instance).sort((a, b) => byCodeUnit(a.file_name, b.file_name));
  const enabled = (f: DiskFile): boolean => !f.file_name.endsWith(DISABLED_SUFFIX);
  const sorted = (names: Iterable<string>): string[] => [...names].sort(byCodeUnit);
  const providersOf = (id: string): DiskFile[] => files.filter((f) => f.metadata !== null && f.metadata.mod_id.toLowerCase() === id);

  const requires = files.map(() => new Set<string>());
  const requiredBy = new Map<string, Set<string>>();
  const missing = new Map<string, { requiredBy: Set<string>; disabled: Set<string> }>();
  files.forEach((f, i) => {
    if (f.metadata === null) return;
    const own = f.metadata.mod_id.toLowerCase();
    for (const id of new Set(f.metadata.depends.map((d) => d.toLowerCase()))) {
      if (PLATFORM_IDS.has(id) || id === own) continue;
      const found = providersOf(id);
      for (const p of found) {
        requires[i].add(p.file_name);
        requiredBy.set(p.file_name, (requiredBy.get(p.file_name) ?? new Set<string>()).add(f.file_name));
      }
      if (!enabled(f) || found.some(enabled)) continue;
      const entry = missing.get(id) ?? { requiredBy: new Set<string>(), disabled: new Set<string>() };
      entry.requiredBy.add(f.file_name);
      for (const p of found) entry.disabled.add(p.file_name);
      missing.set(id, entry);
    }
  });

  const topLevel = new Map<string, string[]>();
  for (const f of files) {
    if (f.metadata === null || !enabled(f)) continue;
    const id = f.metadata.mod_id.toLowerCase();
    if (!PLATFORM_IDS.has(id)) topLevel.set(id, [...(topLevel.get(id) ?? []), f.file_name]);
  }

  const byId = <T>(map: Map<string, T>): [string, T][] => [...map.entries()].sort(([a], [b]) => byCodeUnit(a, b));
  const issues: DependencyIssue[] = [
    ...byId(missing).map(([id, entry]): DependencyIssue => ({ kind: "missing", id, required_by: sorted(entry.requiredBy), disabled_providers: sorted(entry.disabled) })),
    ...byId(topLevel)
      .filter(([, owners]) => owners.length >= 2)
      .map(([id, owners]): DependencyIssue => ({ kind: "duplicate", id, files: sorted(owners) })),
  ];

  const nodes = files.map((f, i) => {
    const row = instance.ledger.find((r) => r.file_name === ledgerKey(f.file_name));
    return {
      file_name: f.file_name,
      enabled: enabled(f),
      mod_id: f.metadata === null ? null : f.metadata.mod_id,
      requires: sorted(requires[i]),
      required_by: sorted(requiredBy.get(f.file_name) ?? []),
      dependency_of: row ? row.dependency_of : null,
    };
  });
  const orphans = sorted(nodes.filter((n) => n.mod_id !== null && n.dependency_of !== null && n.required_by.length === 0).map((n) => n.file_name));
  return { nodes, issues, orphans };
}

/**
 * 缺前置的补装计划，口径同后端：只收提供方全都不在的缺前置，要求方按卷宗行的平台版本重跑一次安装计划（主项已满足），
 * 剩下没装的就是要补的前置。同一平台版本的要求方只算一次，前置按平台与工程去重，装不了的按 id 与原因合成一条。
 * 假后端没有 CurseForge key 的概念，不产出 curseforge_key_missing。
 */
function dependencyRepairPlan(instance: MockInstance): DependencyRepairPlan {
  const wanted = new Map<string, Set<string>>();
  for (const issue of dependencyReport(instance).issues) {
    if (issue.kind !== "missing" || issue.disabled_providers.length > 0) continue;
    for (const file of issue.required_by) wanted.set(file, (wanted.get(file) ?? new Set<string>()).add(issue.id));
  }
  const result: DependencyRepairPlan = { targets: [], items: [], skipped: [], unresolved: [] };
  const unresolved = (ids: ReadonlySet<string>, reason: UnresolvedReason, files: readonly string[]): void => {
    for (const id of [...ids].sort(byCodeUnit)) {
      const known = result.unresolved.find((u) => u.id === id && u.reason === reason);
      if (known) known.required_by.push(...files);
      else result.unresolved.push({ id, required_by: [...files], reason });
    }
  };

  const groups: { row: LedgerRow; files: string[]; ids: Set<string> }[] = [];
  for (const [file, ids] of [...wanted.entries()].sort(([a], [b]) => byCodeUnit(a, b))) {
    const row = instance.ledger.find((r) => r.file_name === ledgerKey(file));
    if (row === undefined) {
      unresolved(ids, "local_dependent", [file]);
      continue;
    }
    const group = groups.find((g) => g.row.platform === row.platform && g.row.project_id === row.project_id && g.row.version_id === row.version_id);
    if (group === undefined) groups.push({ row, files: [file], ids: new Set(ids) });
    else {
      group.files.push(file);
      for (const id of ids) group.ids.add(id);
    }
  }

  for (const { row, files, ids } of groups) {
    let root: ModVersionInfo;
    try {
      root = findVersion(row.platform, row.project_id, row.version_id);
    } catch (error) {
      if (!(error instanceof IpcError) || error.code !== "mod_version_not_found") throw error;
      unresolved(ids, "version_gone", files);
      continue;
    }
    const planned = plan(instance, root, []);
    for (const note of planned.unmet) if (!result.skipped.some((known) => JSON.stringify(known) === JSON.stringify(note))) result.skipped.push(note);
    const pending = planned.items.filter((i) => !i.already_satisfied && i.required_by !== null);
    if (pending.length === 0) {
      unresolved(ids, "not_declared", files);
      continue;
    }
    let bytes: number | null = 0;
    for (const item of pending) bytes = bytes === null || item.version.file_size === null ? null : bytes + item.version.file_size;
    result.targets.push({ platform: row.platform, project_id: row.project_id, version_id: row.version_id, file_name: files[0], title: planned.items[0].title, download_bytes: bytes });
    for (const item of pending) {
      if (!result.items.some((known) => known.version.platform === item.version.platform && known.version.project_id === item.version.project_id)) result.items.push(item);
    }
  }

  for (const requirement of result.unresolved) requirement.required_by = [...new Set(requirement.required_by)].sort(byCodeUnit);
  result.unresolved.sort((a, b) => byCodeUnit(a.id, b.id));
  return result;
}

/** 通道的稳定程度：正式版 0、测试版 1、预览版 2。 */
const CHANNEL_RANK: Readonly<Record<ReleaseChannel, number>> = { release: 0, beta: 1, alpha: 2 };

/** 当前装着 current 通道的版本时能不能推 candidate：同级或更稳定才推，正式版不会被推成测试版。 */
function admits(current: ReleaseChannel, candidate: ReleaseChannel): boolean {
  return CHANNEL_RANK[candidate] <= CHANNEL_RANK[current];
}

/**
 * 只按单份构建的发布时间挑，是后端挑选规则的简化：不模拟后端在借着别家跑的实例上对同一发布的判定（同一发布里给被借那一家
 * 传的另一份构建不算更新），版本列表也只按实例自己装的加载器筛，不含借来的。versions 已按发布时间倒序；当前版本不在列表里
 * 就无从证明更新。锁定的版本以它的发布时间为上限，锁定版本不在列表里不报。
 */
function pickUpdate(versions: readonly ModVersionInfo[], currentId: string, hold: UpdateHold | null): ModVersionInfo | null {
  const current = versions.find((v) => v.version_id === currentId);
  if (current === undefined) return null;
  if (hold !== null && hold.kind === "ignored") return null;
  let ceiling: string | null = null;
  if (hold !== null && hold.kind === "pinned") {
    const pinned = versions.find((v) => v.version_id === hold.version_id);
    if (pinned === undefined) return null;
    ceiling = pinned.date_published;
  }
  const picked = versions.find(
    (v) =>
      v.version_id !== currentId &&
      admits(current.release_channel, v.release_channel) &&
      v.date_published !== "" &&
      v.date_published > current.date_published &&
      (ceiling === null || v.date_published <= ceiling),
  );
  return picked === undefined ? null : picked;
}

/** 与后端一样：查过的是检查那一刻 mods 目录里的 .jar（按启用态文件名），没有 Mod 加载器或认不出游戏版本时什么都不查。 */
function checkUpdates(instance: MockInstance): ModUpdatesDto {
  const kinds = instance.loaders.filter(isModLoader);
  const mc = instance.mc_version;
  if (kinds.length === 0 || mc === null) return { checked: [], candidates: [] };
  const keys = [...new Set(instance.files.filter((f) => ledgerKey(f.file_name).endsWith(".jar")).map((f) => ledgerKey(f.file_name)))].sort();
  const found: UpdateCandidate[] = [];
  for (const key of keys) {
    const row = instance.ledger.find((r) => r.file_name === key);
    // 忽略更新与锁在当前版本上的 Mod 连版本列表都不去取
    const hold = row === undefined ? null : row.update_hold;
    if (!row || (hold !== null && (hold.kind === "ignored" || hold.version_id === row.version_id))) continue;
    const versions = newestFirst(projectVersions(row.platform, row.project_id)).filter((v) => matchesFilters(v, [mc], kinds));
    const latest = pickUpdate(versions, row.version_id, row.update_hold);
    if (latest === null) continue;
    found.push({ file_name: key, title: row.title, current_version_id: row.version_id, current_version_number: row.version_number, latest });
  }
  return { checked: keys, candidates: found };
}

/** 落位：同工程的旧文件改名为 `.old`，新文件放进来，卷宗换身份，历史记事件。 */
function place(instance: MockInstance, items: PlannedItem[]): void {
  const at = nowSeconds();
  const fresh: string[] = [];
  for (const item of items.filter((i) => !i.already_satisfied)) {
    const v = item.version;
    const previous = instance.ledger.find((r) => r.platform === v.platform && r.project_id === v.project_id && present(instance, r.file_name));
    const target = v.file_name;
    if (previous && previous.file_name !== target && present(instance, target)) {
      throw refuse(target, `mods 目录中已有文件 ${target}，该文件不属于本次更新的 ${previous.file_name}。为避免覆盖，已中止安装`);
    }
    let wasDisabled = false;
    if (previous) {
      // 启用态与禁用态都认：被玩家禁用过的旧版同样改名成备份，不留一份没人管的禁用副本。
      const old = instance.files.find((f) => ledgerKey(f.file_name) === previous.file_name);
      if (!old) throw new Error(`mock 状态不一致：卷宗里的 ${previous.file_name} 不在文件表里`);
      wasDisabled = old.file_name.endsWith(DISABLED_SUFFIX);
      old.file_name = `${previous.file_name}${BACKUP_SUFFIX}`;
      instance.ledger = instance.ledger.filter((r) => r.file_name !== previous.file_name);
    }
    if (v.file_size === null) throw new Error(`mock 目录里的版本 ${v.version_id} 缺少 file_size`);
    // 启用状态跟着 Mod 走，停用的旧版换下来新版也停用；卷宗与历史仍按启用态文件名记账，与后端一致
    instance.files.push({ file_name: wasDisabled ? `${target}${DISABLED_SUFFIX}` : target, size: v.file_size, modified_ms: Date.now(), metadata: null });
    // 换版本还是同一个 Mod：装进实例的时刻与更新检查设置跟着走，锁在原版本上的锁定改锁换上的版本
    instance.ledger.push({
      file_name: target,
      platform: v.platform,
      project_id: v.project_id,
      version_id: v.version_id,
      version_number: v.version_number,
      title: item.title,
      icon_url: item.icon_url,
      dependency_of: item.required_by,
      installed_at: previous ? previous.installed_at : at,
      update_hold: previous ? holdAfterSwitch(previous.update_hold, previous.version_id, v.version_id) : null,
    });
    if (previous) {
      instance.history.push({
        kind: "update",
        id: nextEventId(instance.history, at),
        at,
        file_name: target,
        old_file: previous.file_name,
        from_version: previous.version_id,
        to_version: v.version_id,
        title: item.title,
        from_version_number: previous.version_number,
        to_version_number: v.version_number,
      });
    } else {
      fresh.push(target);
    }
  }
  if (fresh.length > 0) instance.history.push({ kind: "install", id: nextEventId(instance.history, at), at, files: fresh });
}

/** 卷宗文件名在磁盘上的真实名字：停用态多一个后缀，返回给前端的落盘结果用它。 */
function diskName(instance: MockInstance, key: string): string {
  const file = instance.files.find((f) => ledgerKey(f.file_name) === key);
  if (!file) throw new Error(`mock 状态不一致：${key} 不在文件表里`);
  return file.file_name;
}

function stage(taskId: string, step: number | null, message: string): void {
  emitMockEvent(CORE_EVENT, { kind: "stage", ...eventOwner(taskId, step), message });
}

/**
 * 与后端 install_mod 同一条管线：按计划装上主项与缺的必需前置，卷宗登记来源，历史记一条安装事件。
 * 假后端的文件没有 Mod 标识，认不出别处来的同一个 Mod，所以不看 asDependency，kept 恒为空。
 */
function installMod(args: MockArgs): Promise<ModInstallOutcomeDto> {
  const read = argReader("install_mod", args);
  const taskId = read.string("taskId");
  const step = read.nullableInteger("step");
  const versionId = read.string("versionId");
  const platform = parsePlatformArg(read.string("platform"));
  const projectId = read.string("projectId");
  const modVersionId = read.string("modVersionId");
  ensureMockGameDir(args, "install_mod");
  const hold = acquireMockInstance(versionId, "modifying");
  return runMockTask(taskId, async () => {
    const instance = mockInstance(versionId);
    stage(taskId, step, `准备从 ${platform === "modrinth" ? "Modrinth" : "CurseForge"} 安装 Mod 到 ${versionId}`);
    const result = plan(instance, findVersion(platform, projectId, modVersionId), []);
    const pending = result.items.filter((i) => !i.already_satisfied);
    const bytes = pending.reduce((sum, i) => {
      if (i.version.file_size === null) throw new Error(`mock 目录里的版本 ${i.version.version_id} 缺少 file_size`);
      return sum + i.version.file_size;
    }, 0);
    const main = result.items[0].version;
    if (pending.length > 0) await simulateDownload(taskId, main.file_name, bytes, step);
    assertNotBusy(versionId, pending.map((i) => i.version.file_name));
    place(instance, result.items);
    stage(taskId, step, `Mod ${main.file_name} 已安装`);
    const onDisk = diskName(instance, main.file_name);
    return { file_name: onDisk, path: `${mockModsDir(versionId)}\\${onDisk}`, platform: main.platform, skipped: result.unmet, kept: [] };
  }).finally(() => hold.release());
}

/** 与后端 install_missing_dependencies 同一口径：要求方仍装着这一版才补它缺的前置，主项不动；已不是这一版时什么都不装，只回一条说明。 */
function installMissingDependencies(args: MockArgs): Promise<MissingDependenciesOutcomeDto> {
  const read = argReader("install_missing_dependencies", args);
  const taskId = read.string("taskId");
  const step = read.nullableInteger("step");
  const versionId = read.string("versionId");
  const platform = parsePlatformArg(read.string("platform"));
  const projectId = read.string("projectId");
  const modVersionId = read.string("modVersionId");
  ensureMockGameDir(args, "install_missing_dependencies");
  const hold = acquireMockInstance(versionId, "modifying");
  return runMockTask(taskId, async () => {
    const instance = mockInstance(versionId);
    const result = plan(instance, findVersion(platform, projectId, modVersionId), []);
    const root = result.items[0];
    if (!root.already_satisfied) {
      const name = root.title === null ? root.version.file_name : root.title;
      const changed: SkipNoteDto = { kind: "requirer_changed", name };
      return { skipped: [changed] };
    }
    const pending = result.items.filter((i) => !i.already_satisfied);
    const bytes = pending.reduce((sum, i) => {
      if (i.version.file_size === null) throw new Error(`mock 目录里的版本 ${i.version.version_id} 缺少 file_size`);
      return sum + i.version.file_size;
    }, 0);
    if (pending.length > 0) await simulateDownload(taskId, root.version.file_name, bytes, step);
    assertNotBusy(versionId, pending.map((i) => i.version.file_name));
    place(instance, result.items);
    return { skipped: result.unmet };
  }).finally(() => hold.release());
}

// ---- 开局 Mod ----

interface StarterEntry {
  group: StarterGroup;
  projectId: string;
  name: string;
}

const api = (projectId: string, name: string): StarterEntry => ({ group: "api", projectId, name });
const perf = (projectId: string, name: string): StarterEntry => ({ group: "performance", projectId, name });

/** 与后端的开局表逐项一致：只列 Modrinth 工程级 loaders 里有这个加载器的项。 */
const STARTER_TABLE: Readonly<Record<StarterLoader, readonly StarterEntry[]>> = {
  fabric: [api("P7dR8mSH", "Fabric API"), perf("AANobbMI", "Sodium"), perf("gvQqBUqZ", "Lithium"), perf("uXXizFIs", "FerriteCore"), perf("nmDcB62a", "ModernFix")],
  quilt: [api("qvIfYCYJ", "QFAPI"), perf("AANobbMI", "Sodium"), perf("gvQqBUqZ", "Lithium"), perf("uXXizFIs", "FerriteCore")],
  neoforge: [perf("AANobbMI", "Sodium"), perf("gvQqBUqZ", "Lithium"), perf("uXXizFIs", "FerriteCore"), perf("nmDcB62a", "ModernFix")],
  forge: [perf("uXXizFIs", "FerriteCore"), perf("nmDcB62a", "ModernFix")],
};

function starterLoader(value: unknown): StarterLoader {
  const raw = requireString(value, "loader");
  if (raw === "fabric" || raw === "quilt" || raw === "forge" || raw === "neoforge") return raw;
  if (raw === "liteloader") throw new IpcError("invalid_argument", "LiteLoader 没有开局 Mod 组合", { field: "loader", reason: "unsupported" });
  throw new IpcError("invalid_argument", `未知加载器 ${raw}`, { field: "loader", reason: "unknown" });
}

/**
 * 只收标了实例自己那个加载器、判定为完全匹配的版本，再按发布通道挑最好那一档里最新的。比落位判定严一档，与后端的开局表
 * 同一口径：开局 Mod 是替玩家决定要装的，Quilt 实例不收只标了 fabric 的版本，1.20.1 的 NeoForge 也不收只标 forge 的。
 */
function starterPick(versions: ModVersionInfo[], mcVersion: string, loader: StarterLoader): ModVersionInfo | null {
  const matching = newestFirst(versions).filter((v) => v.loaders.includes(loader) && classify(v, mcVersion, [loader]).kind === "match");
  let best: ModVersionInfo | null = null;
  for (const v of matching) if (best === null || CHANNEL_RANK[v.release_channel] < CHANNEL_RANK[best.release_channel]) best = v;
  return best;
}

function starterMods(args: MockArgs): StarterModsDto {
  const loader = starterLoader(args.loader);
  const mcVersion = requireString(args.mcVersion, "mcVersion").trim();
  if (mcVersion === "") throw new IpcError("invalid_argument", "mc_version 不能为空", { field: "mc_version", reason: "empty" });
  const result: StarterModsDto = { loader, mc_version: mcVersion, available: [], missing: [] };
  for (const entry of STARTER_TABLE[loader]) {
    const head = { group: entry.group, project_id: entry.projectId, name: entry.name };
    const found = findMockSource("modrinth", entry.projectId);
    if (found === undefined) {
      result.missing.push({ ...head, reason: "not_found" });
      continue;
    }
    const version = starterPick(sourceVersions(found.source), mcVersion, loader);
    if (version === null) result.missing.push({ ...head, reason: "no_version" });
    else result.available.push({ ...head, version });
  }
  return result;
}

/**
 * 整合包导入后实例 mods/ 里的文件：整合包自己管理的 Mod 不进卷宗（来源以整合包为准），也没有能解析的元数据，
 * 只数得出文件数。与后端一样，导入的实例 list_mods 与 mod_count 都能看到它们。
 */
export function placeMockPackMods(versionId: string, mcVersion: string, loaders: string[], count: number, packSlug: string): void {
  if (instances.has(versionId)) throw new Error(`mock 实例 ${versionId} 的 Mod 状态已存在，整合包只能装进新实例`);
  instances.set(versionId, {
    mc_version: mcVersion,
    loaders: loaders.filter(isModLoader),
    files: Array.from({ length: count }, (_, i) => ({
      file_name: `${packSlug}-mod-${String(i + 1).padStart(3, "0")}.jar`,
      size: 262_144,
      modified_ms: Date.now(),
      metadata: null,
    })),
    ledger: [],
    history: [],
  });
}

/**
 * 整合包就地更新、回到上一版落地时换 mods/ 里由整合包管着的文件：remove 按盘上的写法（含 .disabled）删，add 按要落地的写法放；
 * 同时换上实例此刻的游戏版本与加载器（换线之后 Mod 的落位判定按新的来）。与导入一样不进卷宗、没有元数据；
 * 要删的不在、要放的已在都是调用方算错了，直接抛错。
 */
export function replaceMockPackMods(
  versionId: string,
  change: { add: readonly { file_name: string; size: number }[]; remove: readonly string[]; mcVersion: string; loaders: readonly string[] },
): void {
  const instance = mockInstance(versionId);
  for (const name of change.remove) {
    if (!hasFile(instance, name)) throw new Error(`mock 实例 ${versionId} 的 mods 里没有 ${name}`);
  }
  instance.files = instance.files.filter((f) => !change.remove.includes(f.file_name));
  const now = Date.now();
  for (const file of change.add) {
    if (hasFile(instance, file.file_name)) throw new Error(`mock 实例 ${versionId} 的 mods 里已有 ${file.file_name}`);
    instance.files.push({ file_name: file.file_name, size: file.size, modified_ms: now, metadata: null });
  }
  instance.mc_version = change.mcVersion;
  instance.loaders = change.loaders.filter(isModLoader);
}

export const handlers: MockHandlers = {
  list_mods: (args) => {
    const id = requireString(args.versionId, "versionId");
    return listMods(id, mockInstance(id));
  },
  // 只读：不占实例，与 list_mods 一样
  mod_dependency_report: (args): ModDependencyReport => dependencyReport(mockInstance(requireString(args.versionId, "versionId"))),
  // 改动 Mod 与后端一样先校验参数、再占住实例（modifying）：与改名、删除、新建、补全互斥，与运行中的游戏兼容
  set_mod_enabled: (args) => {
    const id = requireString(args.versionId, "versionId");
    const fileName = modFileName(args, id);
    if (typeof args.enabled !== "boolean") throw new Error("set_mod_enabled 缺少布尔参数 enabled");
    const enabled = args.enabled;
    return withMockInstance(id, "modifying", () => toggleModFile(id, mockInstance(id), fileName, enabled));
  },
  // 逐个文件启停，一个失败不中断其余的；整次只在参数与实例互斥上拒绝
  set_mods_enabled: (args): ModToggleResult[] => {
    const id = requireString(args.versionId, "versionId");
    const fileNames = batchFileNames(args.fileNames);
    if (typeof args.enabled !== "boolean") throw new Error("set_mods_enabled 缺少布尔参数 enabled");
    const enabled = args.enabled;
    return withMockInstance(id, "modifying", () => {
      const instance = mockInstance(id);
      return fileNames.map((fileName): ModToggleResult => {
        try {
          return { status: "ok", file_name: fileName, path: toggleModFile(id, instance, checkedModFileName(fileName, id), enabled) };
        } catch (error) {
          if (!(error instanceof IpcError)) throw error;
          const detail = error.detail === undefined ? {} : { detail: error.detail };
          return { status: "error", file_name: fileName, error: { code: error.code, message: error.message, ...detail } };
        }
      });
    });
  },
  // 逐个文件添加，一个被拒不中断其余的；本地文件没有来源，不进卷宗，历史记一条安装事件
  add_local_mods: (args): LocalModResult[] => {
    const id = requireString(args.versionId, "versionId");
    const paths = localModPaths(args.paths);
    return withMockInstance(id, "modifying", () => {
      const instance = mockInstance(id);
      const results = paths.map((source): LocalModResult => {
        try {
          return { status: "ok", source, file_name: addLocalFile(instance, source) };
        } catch (error) {
          if (!(error instanceof IpcError)) throw error;
          return { status: "error", source, error: { code: error.code, message: error.message, detail: error.detail } };
        }
      });
      const files = results.flatMap((r) => (r.status === "ok" ? [r.file_name] : []));
      if (files.length > 0) {
        const at = nowSeconds();
        instance.history.push({ kind: "install", id: nextEventId(instance.history, at), at, files });
      }
      return results;
    });
  },
  // 只改卷宗不碰 jar：与运行中的游戏兼容，同样以 modifying 占住实例
  set_mod_update_hold: (args) => {
    const id = requireString(args.versionId, "versionId");
    const fileName = requireNonEmpty(args.fileName, "fileName");
    const hold = parseUpdateHold(args);
    withMockInstance(id, "modifying", () => {
      const instance = mockInstance(id);
      const path = `${mockModsDir(id)}\\${checkedModFileName(fileName, id)}`;
      const key = ledgerKey(fileName);
      if (!present(instance, key)) throw refuse(path, `mods 目录里没有 ${fileName}，可能已被移除`);
      const row = instance.ledger.find((r) => r.file_name === key);
      if (!row) throw refuse(path, `${fileName} 没有平台来源记录，无法设置更新检查`);
      if (!sameHold(row.update_hold, hold)) row.update_hold = hold;
    });
  },
  // 只读：不占实例，与 list_mods 一样
  mod_update_changelog: (args): ModChangelog => {
    const id = requireString(args.versionId, "versionId");
    const fileName = requireNonEmpty(args.fileName, "fileName");
    const modVersionId = requireNonEmpty(args.modVersionId, "modVersionId");
    const instance = mockInstance(id);
    const path = `${mockModsDir(id)}\\${checkedModFileName(fileName, id)}`;
    const row = instance.ledger.find((r) => r.file_name === ledgerKey(fileName));
    if (!row) throw refuse(path, `${fileName} 没有平台来源记录，无法获取更新日志`);
    const found = findMockSource(row.platform, row.project_id)?.source.versions.find((v) => v.info.version_id === modVersionId);
    if (found === undefined) {
      const platformName = row.platform === "modrinth" ? "Modrinth" : "CurseForge";
      // 与后端一致：detail.platform 是平台的显示名，不是 serde 名
      throw new IpcError("mod_version_not_found", `平台 ${platformName} 上工程 ${row.project_id} 未找到版本 ${modVersionId}`, {
        platform: platformName,
        project_id: row.project_id,
        version_id: modVersionId,
      });
    }
    return { version_id: modVersionId, format: row.platform === "modrinth" ? "markdown" : "html", body: changelogBody(found.info) };
  },
  remove_mod: (args) => {
    const id = requireString(args.versionId, "versionId");
    const fileName = modFileName(args, id);
    withMockInstance(id, "modifying", () => {
      const instance = mockInstance(id);
      if (!hasFile(instance, fileName)) throw refuse(`${mockModsDir(id)}\\${fileName}`, `mods 目录里没有 ${fileName}，可能已被移除`);
      busyCheck(id, fileName);
      instance.files = instance.files.filter((f) => f.file_name !== fileName);
      const key = ledgerKey(fileName);
      if (!present(instance, key)) instance.ledger = instance.ledger.filter((r) => r.file_name !== key);
      const at = nowSeconds();
      instance.history.push({ kind: "remove", id: nextEventId(instance.history, at), at, files: [fileName] });
    });
  },
  // 查更新会把反查到的身份回写卷宗，同样占住实例
  check_updates: (args) => {
    const id = requireString(args.versionId, "versionId");
    // 与后端一样，带了发起时的目录（重试「全部更新」前的预检）才核对
    if (args.gameDir !== undefined) ensureMockGameDir(args, "check_updates");
    return withMockInstance(id, "modifying", () => checkUpdates(mockInstance(id)));
  },
  update_mod: async (args): Promise<ModUpdateOutcomeDto | null> => {
    const taskId = requireString(args.taskId, "taskId");
    const step = argReader("update_mod", args).nullableInteger("step");
    const id = requireString(args.versionId, "versionId");
    const fileName = requireNonEmpty(args.fileName, "fileName");
    const modVersionId = requireNonEmpty(args.modVersionId, "modVersionId");
    ensureMockGameDir(args, "update_mod");
    const hold = acquireMockInstance(id, "modifying");
    try {
      beginMockTask(taskId);
    } catch (error) {
      hold.release();
      throw error;
    }
    try {
      const instance = mockInstance(id);
      // 作为组合任务的一项：旧文件已随前面某个 Mod 的更新换掉或已移除时跳过，与后端一致
      if (step !== null && !present(instance, ledgerKey(fileName))) return null;
      const row = instance.ledger.find((r) => r.file_name === ledgerKey(fileName));
      if (!row) throw refuse(`${mockModsDir(id)}\\${fileName}`, `${fileName} 没有平台来源记录，无法自动更新。请先检查更新以识别此文件`);
      stage(taskId, step, `准备将 ${fileName} 更新到版本 ${modVersionId}`);
      const result = plan(instance, findVersion(row.platform, row.project_id, modVersionId), []);
      // 真实后端在下载阶段观察取消；这里让出一次事件循环，给 cancel_task 留出到达的机会。
      await Promise.resolve();
      if (isMockTaskCancelled(taskId)) throw new IpcError("cancelled", "已取消");
      assertNotBusy(id, [row.file_name, `${row.file_name}${DISABLED_SUFFIX}`]);
      place(instance, result.items);
      const main = result.items[0].version;
      stage(taskId, step, `Mod ${main.file_name} 已安装`);
      const onDisk = diskName(instance, main.file_name);
      return { file_name: onDisk, path: `${mockModsDir(id)}\\${onDisk}`, platform: main.platform, skipped: result.unmet };
    } finally {
      endMockTask(taskId);
      hold.release();
    }
  },
  list_mod_versions: (args): ModVersionList => {
    const platform = parsePlatform(args.platform);
    const projectId = requireNonEmpty(args.projectId, "projectId");
    if (!Array.isArray(args.gameVersions) || !Array.isArray(args.loaders)) throw new Error("list_mod_versions 缺少数组参数 gameVersions / loaders");
    const gameVersions = args.gameVersions.map((g) => requireString(g, "gameVersions[]"));
    const loaders = args.loaders.map((l): ModLoader => {
      if (typeof l !== "string" || !isModLoader(l)) throw new IpcError("invalid_argument", `未知加载器 ${String(l)}`);
      return l;
    });
    const versions = newestFirst(projectVersions(platform, projectId)).filter((v) => matchesFilters(v, gameVersions, loaders));
    const unfiltered = gameVersions.length === 0 && loaders.length === 0;
    return { versions, truncated: unfiltered && truncatedListings.has(`${platform}:${projectId}`) };
  },
  match_instances: (args): InstanceMatchWire[] => {
    const platform = parsePlatform(args.platform);
    const projectId = requireNonEmpty(args.projectId, "projectId");
    const type = parseMatchType(args.resourceType);
    const pinned = args.modVersionId === null || args.modVersionId === undefined ? null : requireNonEmpty(args.modVersionId, "modVersionId");
    const versions = pinned === null ? projectVersions(platform, projectId) : [findVersion(platform, projectId, pinned)];
    // 资源包这类靠版本列表认盘上的文件；指定了版本也要整份列表，才认得出装着的是别的版本。
    const known = type === "mod" || pinned === null ? versions : projectVersions(platform, projectId);
    const ready = mockInstanceIds().filter((id) => mockInstanceFacts(id) !== null);
    const rows: InstanceMatchWire[] = ready.map((id) => {
      const instance = mockInstance(id);
      let compatibility: CompatibilityWire;
      let best: ModVersionInfo | null;
      if (pinned === null) [compatibility, best] = pickBest(type, versions, instance);
      else {
        compatibility = judge(type, versions[0], instance);
        best = compatibility.kind === "mismatch" ? null : versions[0];
      }
      let installed: InstalledCopy | null;
      let worldCopies: InstalledCopy[] | null = null;
      if (type === "mod") {
        const row = instance.ledger.find((r) => r.platform === platform && r.project_id === projectId && present(instance, r.file_name));
        installed = row ? { file_name: row.file_name, version_id: row.version_id, version_number: row.version_number, world: null } : null;
      } else if (type === "data_pack") {
        worldCopies = installedWorldPacks(id, newestFirst(known));
        installed = worldCopies.length === 0 ? null : worldCopies[0];
      } else if (type === "world") {
        // 导入后是普通存档，与后端一样认不出来自哪个工程
        installed = null;
      } else {
        installed = installedPack(id, type, newestFirst(known));
      }
      const state: MatchState = installed ? "installed" : compatibility.kind === "match" ? "compatible" : compatibility.kind === "unknown" ? "maybe" : "incompatible";
      return {
        version_id: id,
        mc_version: instance.mc_version,
        loaders: instance.loaders,
        state,
        compatibility,
        best_version: best,
        installed,
        world_copies: worldCopies,
        shader_loader: type === "shader" ? hasShaderLoader(id, instance) : null,
        bridge: mockBridge(platform, type, versions, instance, best),
      };
    });
    return rows.sort((a, b) => TIER[a.state] - TIER[b.state] || byCodeUnit(a.version_id, b.version_id));
  },
  install_mod: installMod,
  starter_mods: starterMods,
  installed_sources: (): InstanceSources[] =>
    mockInstanceIds()
      .filter((id) => mockInstanceFacts(id) !== null)
      .sort(byCodeUnit)
      .map((id) => {
        const instance = mockInstance(id);
        const sources: InstalledSource[] = [];
        for (const row of instance.ledger) {
          const duplicate = sources.some((s) => s.platform === row.platform && s.project_id === row.project_id);
          if (!duplicate && present(instance, row.file_name)) sources.push({ platform: row.platform, project_id: row.project_id });
        }
        return { status: "ready", version_id: id, sources };
      }),
  plan_install: (args): InstallPlan => {
    // 类型不对在真机上是 Tauri 的反序列化错误，先于命令体里的校验
    const selected = argReader("plan_install", args).strings("optional");
    const platform = parsePlatform(args.platform);
    const projectId = requireNonEmpty(args.projectId, "projectId");
    const modVersionId = requireNonEmpty(args.modVersionId, "modVersionId");
    const instance = mockInstance(args.versionId);
    const { items, optional, skipped } = plan(instance, findVersion(platform, projectId, modVersionId), selected);
    return { items, optional, skipped };
  },
  // 只读：不占实例，与 plan_install 一样
  plan_dependency_repair: (args): DependencyRepairPlan => dependencyRepairPlan(mockInstance(requireString(args.versionId, "versionId"))),
  install_missing_dependencies: installMissingDependencies,
};

export function reset(): void {
  instances = seedInstances();
  busyFiles.clear();
  truncatedListings.clear();
  delistedVersions.clear();
  channelOverrides.clear();
  dependencyOverrides.clear();
  changelogOverrides.clear();
}

// 工程目录是固定的种子，不存；被占用的文件只在一次命令里有意义，也不存。测试钩子登记的通道、依赖与更新日志同样不存。
// 版本 2：卷宗行加了装进实例的时刻与更新检查设置。
export const persist: MockPersist = {
  version: 2,
  snapshot: () => [...instances.entries()],
  restore: (data) => {
    instances = new Map(data as [string, MockInstance][]);
  },
};
