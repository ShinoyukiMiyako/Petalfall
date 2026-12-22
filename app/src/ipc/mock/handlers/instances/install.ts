import { IpcError } from "../../../errors";
import {
  LOADER_CHOICES,
  type IncompleteDto,
  type InstallResultDto,
  type InstanceDto,
  type LoaderChoice,
  type LoaderVersionDto,
  type ManifestWire,
  type OptiFineBuildDto,
  type ManifestVersionDto,
  type RepairRefusalDto,
  type RepairResultDto,
  type VersionRequirementsDto,
} from "../../../instances";
import type { InstallPhase } from "../../../../domain/types";
import { emitMockEvent } from "../../events";
import type { MockArgs, MockHandlers } from "../../types";
import { ensureMockGameDir, followMockSelection } from "../config";
import { forgetMockLaunchRecords } from "../launch";
import { forgetMockPinnedInstance } from "../system";
import { beginMockTask, endMockTask, isMockTaskCancelled, untilMockTaskResumed } from "../tasks";
import { MB, DAY, type MockInstance, defaultSettings, emptyContent, instances, readyDto, pins, replaceInstances, replacePins } from "./state";
import { invalid, str, optStr, checkMockName, acquire, requireInstance, acquireMockInstanceWithBases, mockInheritanceChain } from "./access";
import { mockRepairRefusal } from "./records";
import { useTemplateArg, applyTemplate, templateStage } from "./settings";

// ipc/ 只能以类型方式引用别的模块，事件名与上限在这里按后端各写一份。
const CORE_EVENT = "petalfall://core-event";

/** 假安装、假补全每一步之间的间隔，测试用假时钟按它推进。 */
export const MOCK_STEP_MS = 300;
/** 假安装的步数（每步推一次进度）。 */
export const MOCK_INSTALL_STEPS = 5;

const LOADER_NAMES: Record<LoaderChoice, string> = {
  fabric: "Fabric",
  quilt: "Quilt",
  forge: "Forge",
  neoforge: "NeoForge",
};

interface ManifestSeed {
  id: string;
  type: string;
  loaders: LoaderChoice[];
  java: number;
  /** null：版本 JSON 有一项没标大小，与后端给不出体积时一致。 */
  downloadBytes: number | null;
}

const MANIFEST: ManifestSeed[] = [
  { id: "1.21.1", type: "release", loaders: ["fabric", "quilt", "forge", "neoforge"], java: 21, downloadBytes: 712 * MB },
  { id: "1.21", type: "release", loaders: ["fabric", "quilt", "forge", "neoforge"], java: 21, downloadBytes: 706 * MB },
  { id: "24w14a", type: "snapshot", loaders: ["fabric"], java: 21, downloadBytes: 698 * MB },
  { id: "1.20.1", type: "release", loaders: ["fabric", "quilt", "forge", "neoforge"], java: 17, downloadBytes: 655 * MB },
  { id: "1.12.2", type: "release", loaders: ["forge"], java: 8, downloadBytes: 238 * MB },
  { id: "1.5.2", type: "release", loaders: [], java: 8, downloadBytes: null },
];

const LOADER_VERSIONS: Partial<Record<`${LoaderChoice}:${string}`, LoaderVersionDto[]>> = {
  "fabric:1.21.1": [
    { version: "0.16.10", stable: true },
    { version: "0.16.9", stable: true },
    { version: "0.16.8-beta", stable: false },
  ],
  "fabric:1.21": [
    { version: "0.16.10", stable: true },
    { version: "0.15.11", stable: true },
  ],
  "fabric:24w14a": [{ version: "0.16.10", stable: true }],
  "fabric:1.20.1": [{ version: "0.16.10", stable: true }],
  "quilt:1.21.1": [
    { version: "0.27.1", stable: true },
    { version: "0.27.2-beta.1", stable: false },
  ],
  "quilt:1.21": [{ version: "0.27.1", stable: true }],
  "quilt:1.20.1": [{ version: "0.27.1", stable: true }],
  "forge:1.21.1": [
    { version: "52.0.20", stable: true },
    { version: "52.0.2", stable: true },
  ],
  "forge:1.21": [{ version: "51.0.33", stable: true }],
  "forge:1.20.1": [
    { version: "47.3.0", stable: true },
    { version: "47.2.0", stable: true },
  ],
  "forge:1.12.2": [{ version: "14.23.5.2860", stable: true }],
  "neoforge:1.21.1": [
    { version: "21.1.77", stable: true },
    { version: "21.1.9-beta", stable: false },
  ],
  "neoforge:1.21": [
    { version: "21.0.167", stable: true },
    { version: "21.0.10-beta", stable: false },
  ],
  "neoforge:1.20.1": [{ version: "47.1.106", stable: true }],
};

/** BMCLAPI 收录的 OptiFine 正式版，新的在前；loader 与 min 是它声明支持的加载器与需要的最低版本。 */
const OPTIFINE_BUILDS: Partial<Record<string, { edition: string; loader: LoaderChoice; min: string }[]>> = {
  "26.3": [{ edition: "HD_U_K3", loader: "neoforge", min: "26.3.0.119" }],
  "1.21.1": [{ edition: "HD_U_J1", loader: "forge", min: "52.0.16" }],
  "1.20.1": [
    { edition: "HD_U_I6", loader: "forge", min: "47.2.18" },
    { edition: "HD_U_I5", loader: "forge", min: "47.0.35" },
  ],
  "1.12.2": [{ edition: "HD_U_G5", loader: "forge", min: "14.23.5.2847" }],
};

/** 点分数字版本号逐段比较，只给假后端比加载器版本用。 */
function compareDotted(a: string, b: string): number {
  const left = a.split(".").map(Number);
  const right = b.split(".").map(Number);
  for (let i = 0; i < Math.max(left.length, right.length); i++) {
    const diff = (left[i] ?? 0) - (right[i] ?? 0);
    if (diff !== 0) return diff;
  }
  return 0;
}

function mockOptiFineBuilds(mcVersion: string, loader: LoaderChoice | null, loaderVersion: string | null): OptiFineBuildDto[] {
  return (OPTIFINE_BUILDS[mcVersion] ?? []).map((build) => ({
    edition: build.edition,
    loader_fit: loader === null || loaderVersion === null ? null : build.loader !== loader ? "unsupported" : compareDotted(loaderVersion, build.min) >= 0 ? "fits" : "needs_newer",
  }));
}

function loaderChoice(raw: string): LoaderChoice {
  const choice = LOADER_CHOICES.find((c) => c === raw);
  if (choice === undefined) throw invalid("loader", "unknown", `未知加载器 ${raw}（支持 fabric/quilt/forge/neoforge）`);
  return choice;
}

function parseLoader(raw: string | null): LoaderChoice | null {
  return raw === null ? null : loaderChoice(raw);
}

export function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

export function stage(taskId: string, message: string): void {
  emitMockEvent(CORE_EVENT, { kind: "stage", task_id: taskId, message });
}

/**
 * 与后端 install_plan 同一份步骤表：本体、库、资源、natives、Java 与加载器自带的文件在「下载所需文件」一步里一起下；
 * Forge / NeoForge 下完排到队（同一时刻只装一个）再跑处理器，装好后照合并后的版本 JSON 再校验一遍。
 * 单独安装的 OptiFine 下完打补丁再校验；与 Forge、NeoForge 一起安装的在校验之后放进 mods。
 */
export function mockInstallPlan(loader: LoaderChoice | null, useTemplate: boolean, optifine = false): InstallPhase[] {
  const plan: InstallPhase[] = ["metadata", "downloads"];
  if (loader === "forge" || loader === "neoforge") plan.push("loader_queue", "loader_processors", "verify");
  else if (loader === null && optifine) plan.push("optifine_patch", "verify");
  if (loader !== null && optifine) plan.push("optifine_download");
  if (useTemplate) plan.push("template");
  return plan;
}

/** 只补全、不重装时的步骤表，与后端 repair_instance 的 Complete 一致。 */
const MOCK_COMPLETE_PLAN: readonly InstallPhase[] = ["downloads"];

export function phase(taskId: string, plan: readonly InstallPhase[], key: InstallPhase): void {
  const index = plan.indexOf(key);
  if (index === -1) throw new Error(`步骤 ${key} 不在这次的步骤表 ${plan.join()} 里`);
  emitMockEvent(CORE_EVENT, { kind: "phase", task_id: taskId, plan: [...plan], index });
}

/** 假后端只在「下载所需文件」那一步真的推下载进度，之后各步（模板除外，它跟着套模板报）接着报出来，进度条照样按步走。 */
export function phasesAfterDownloads(taskId: string, plan: readonly InstallPhase[]): void {
  for (const key of plan.slice(plan.indexOf("downloads") + 1)) if (key !== "template") phase(taskId, plan, key);
}

/** 合并下载里先后认下的一份文件，如先认下的库与 Mod、后加上的资源。 */
export interface MockDownloadPart {
  files: number;
  bytes: number;
}

/** 合并下载在一次命令里的批次号：安装只有「下载所需文件」这一批。 */
export const MOCK_DOWNLOAD_BATCH = 0;

/**
 * 一批合并的假下载：各份文件按顺序在进度推进途中认下，总量随之变大，总时长与 fakeDownload 一样。
 * 与后端一样每条快照带同一个批次号，前端靠它把总量变大的快照认作同一批。
 */
export async function fakeGroupedDownload(taskId: string, parts: readonly MockDownloadPart[]): Promise<void> {
  if (parts.length === 0) throw new Error("合并下载至少要有一份文件");
  const allFiles = parts.reduce((sum, p) => sum + p.files, 0);
  const allBytes = parts.reduce((sum, p) => sum + p.bytes, 0);
  for (let step = 1; step <= MOCK_INSTALL_STEPS; step++) {
    await sleep(MOCK_STEP_MS);
    await untilMockTaskResumed(taskId);
    if (isMockTaskCancelled(taskId)) throw new IpcError("cancelled", "已取消");
    const known = parts.slice(0, 1 + Math.floor(((step - 1) * parts.length) / MOCK_INSTALL_STEPS));
    const total = known.reduce((sum, p) => sum + p.files, 0);
    const totalBytes = known.reduce((sum, p) => sum + p.bytes, 0);
    const bytes = Math.min(totalBytes, Math.round((allBytes * step) / MOCK_INSTALL_STEPS));
    emitMockEvent(CORE_EVENT, {
      kind: "download",
      task_id: taskId,
      batch: MOCK_DOWNLOAD_BATCH,
      total,
      finished: Math.min(total, Math.round((allFiles * step) / MOCK_INSTALL_STEPS)),
      bytes,
      total_bytes: totalBytes,
      transferred: bytes,
      speed: Math.round(allBytes / ((MOCK_INSTALL_STEPS * MOCK_STEP_MS) / 1000)),
    });
  }
}

/** 先认下库再加上资源的一批：files 个文件、每个 bytesPerFile 字节，约七成是库。 */
export function mockLibrariesThenAssets(files: number, bytesPerFile: number): MockDownloadPart[] {
  const libraries = Math.round(files * 0.7);
  return [
    { files: libraries, bytes: libraries * bytesPerFile },
    { files: files - libraries, bytes: (files - libraries) * bytesPerFile },
  ];
}

/** 一段假下载：逐步推进度，暂停着就停在两步之间，期间被取消即以 cancelled 拒绝。 */
export async function fakeDownload(taskId: string, files: number, bytesPerFile: number): Promise<void> {
  for (let step = 1; step <= MOCK_INSTALL_STEPS; step++) {
    await sleep(MOCK_STEP_MS);
    await untilMockTaskResumed(taskId);
    if (isMockTaskCancelled(taskId)) throw new IpcError("cancelled", "已取消");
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

// ---------------------------------------------------------------- 命令

function manifestDto(): ManifestWire {
  const versions: ManifestVersionDto[] = MANIFEST.map((v, i) => ({
    id: v.id,
    release_type: v.type,
    release_time: new Date(Date.UTC(2024, 7, 8) - i * 90 * DAY).toISOString(),
    loaders: [...v.loaders],
  }));
  return {
    latest: { release: "1.21.1", snapshot: "24w14a" },
    versions,
    loader_errors: [],
    stale_since: null,
    fetch_error: null,
  };
}

async function installVersion(args: MockArgs): Promise<InstallResultDto> {
  const taskId = str(args, "taskId");
  const mcVersion = str(args, "id");
  const loader = parseLoader(optStr(args, "loader"));
  const loaderVersionArg = optStr(args, "loaderVersion");
  const name = str(args, "targetName");
  const useTemplate = useTemplateArg(args);
  const optifine = optStr(args, "optifine");
  if ((loader === "forge" || loader === "neoforge") && loaderVersionArg === null) {
    throw new IpcError("loader_version_not_found", `${LOADER_NAMES[loader]} 暂无适用于 ${mcVersion} 的可用 loader 版本`);
  }
  if (optifine !== null && (loader === "fabric" || loader === "quilt")) {
    throw new IpcError("install_failed", `OptiFine 无法与 ${LOADER_NAMES[loader]} 一起安装，只能单独安装或与 Forge、NeoForge 一起安装`);
  }
  if (optifine !== null) {
    const build = mockOptiFineBuilds(mcVersion, loader, loaderVersionArg).find((b) => b.edition === optifine);
    if (build === undefined) throw new IpcError("install_failed", `未找到适用于 Minecraft ${mcVersion} 的 OptiFine ${optifine}`);
    if (loader !== null && build.loader_fit !== "fits") throw new IpcError("install_failed", `OptiFine ${optifine} 不支持 ${LOADER_NAMES[loader]} ${String(loaderVersionArg)}`);
  }
  ensureMockGameDir(args, "install_version");
  checkMockName(name, null, null);
  const release = acquire(name, "installing");
  try {
    beginMockTask(taskId);
  } catch (error) {
    release();
    throw error;
  }
  const createdAt = Date.now();
  const incomplete: IncompleteDto = {
    kind: "install",
    outcome: "pending",
    started_at: createdAt,
    spec: { mc_version: mcVersion, loader, loader_version: loaderVersionArg, optifine },
    error: null,
  };
  const instance: MockInstance = {
    dto: {
      id: name,
      status: "broken",
      broken_reason: { kind: "missing_json" },
      mc_version: null,
      loaders: [],
      release_type: null,
      is_release: false,
      java_major: null,
      quick_play: null,
      settings_error: null,
      incomplete,
      created_at: createdAt,
    },
    settings: defaultSettings(),
    modpack: null,
    inheritsFrom: null,
    content: emptyContent(),
    sizeBytes: 0,
    fileCount: 0,
    coverFiles: [],
    misnamedJson: null,
    versionDirData: false,
  };
  instances.push(instance);
  // 与后端一样，名字下还留着的记录属于已经不在的同名旧实例（浏览器里刷新后游玩记录重新播种就会这样），新实例从零开始；
  // 会话日志与崩溃报告在后端存于实例目录，新目录里本来就没有。
  forgetMockLaunchRecords(name);
  const plan = mockInstallPlan(loader, useTemplate, optifine !== null);
  try {
    if (isMockTaskCancelled(taskId)) throw new IpcError("cancelled", "已取消");
    phase(taskId, plan, "metadata");
    stage(taskId, `查找原版 ${mcVersion}`);
    await sleep(MOCK_STEP_MS);
    const entry = MANIFEST.find((v) => v.id === mcVersion);
    if (!entry) throw new IpcError("install_failed", `installer jar 内缺少条目: 版本清单中的 ${mcVersion}`);
    let loaderVersion: string | null = null;
    if (loader) {
      const available = LOADER_VERSIONS[`${loader}:${mcVersion}`] ?? [];
      // 没给版本号时与后端一样取推荐版：最新稳定版，没有稳定版取最新的。
      const recommended = available.find((v) => v.stable) ?? available[0];
      loaderVersion = loaderVersionArg !== null ? loaderVersionArg : recommended ? recommended.version : null;
      if (loaderVersion === null || !available.some((v) => v.version === loaderVersion)) {
        throw new IpcError("loader_version_not_found", `${LOADER_NAMES[loader]} 暂无适用于 ${mcVersion} 的可用 loader 版本`);
      }
      stage(taskId, `获取 ${LOADER_NAMES[loader]} 加载器信息`);
    }
    stage(taskId, "补全库、资源与 natives");
    phase(taskId, plan, "downloads");
    await fakeGroupedDownload(taskId, mockLibrariesThenAssets(40, 512 * 1024));
    phasesAfterDownloads(taskId, plan);
    // 单独安装的 OptiFine 与加载器并列认出；与 Forge、NeoForge 一起安装的只是 mods 里的一个 Mod
    const loaders: InstanceDto["loaders"] =
      loader && loaderVersion ? [{ kind: loader, version: loaderVersion }] : optifine !== null ? [{ kind: "optifine", version: `${mcVersion}_${optifine}` }] : [];
    instance.dto = {
      ...readyDto(name, mcVersion, loaders, entry.java, createdAt),
      release_type: entry.type,
      is_release: entry.type === "release",
    };
    instance.sizeBytes = 40 * 512 * 1024;
    instance.fileCount = 40;
    // 与后端一样在补全之后、首次启动之前套模板：判断隔离要用到装好后才知道的版本类型
    if (useTemplate) phase(taskId, plan, "template");
    const templateOutcome = useTemplate ? applyTemplate(instance) : null;
    if (templateOutcome !== null) stage(taskId, templateStage(templateOutcome));
    stage(taskId, `实例 ${name} 安装完成：库 40 / 资源 0 / natives 0`);
    return {
      id: name,
      mc_version: mcVersion,
      loader: loader && loaderVersion ? { kind: loader, version: loaderVersion } : null,
      libraries: 40,
      assets: 0,
      natives: 0,
      template: templateOutcome,
    };
  } catch (error) {
    if (error instanceof IpcError && error.code === "cancelled") {
      replaceInstances(instances.filter((i) => i !== instance));
      // 与后端一样，目录删掉之后一并去掉配置里对这个名字的引用：新建入队时前端就把它设成了当前实例
      replacePins(pins.filter((pin) => pin !== name));
      forgetMockPinnedInstance(name);
      followMockSelection(name, null);
    } else if (error instanceof IpcError) {
      instance.dto.incomplete = { ...incomplete, outcome: "failed", error: { code: error.code, message: error.message } };
    }
    throw error;
  } finally {
    endMockTask(taskId);
    release();
  }
}

/** reinstallLoader 与后端的 Option<bool> 形参一致：缺省等于 false，给了就必须是布尔。 */
function reinstallLoaderArg(args: MockArgs): boolean {
  const value = args.reinstallLoader;
  if (value === undefined) return false;
  if (typeof value !== "boolean") throw invalid("reinstallLoader", "type", `reinstallLoader 应为布尔值：${JSON.stringify(value)}`);
  return value;
}

/** 补全或重新安装加载器被拒：reason 进 detail，message 是错误消息里接在后面的中文原文。 */
interface MockRefusal {
  reason: RepairRefusalDto;
  message: string;
}

const repairRefused = (id: string, refusal: MockRefusal): IpcError => new IpcError("instance_failed", `实例 ${id} 无法补全：${refusal.message}`, { id, reason: refusal.reason });

/** 能原样装回的加载器，与后端 reinstallable_optifine、reinstallable_loader 同一套判定：单独安装的 OptiFine 正式版装回同一版；装不回时给原因。 */
function reinstallableMockLoader(loaders: InstanceDto["loaders"]): { kind: LoaderChoice | "optifine"; version: string } | MockRefusal {
  const only = loaders.length === 1 ? loaders[0] : undefined;
  if (only !== undefined && only.kind === "optifine" && only.version !== null && /^[^_]+_HD_U_[A-Za-z0-9.]+$/.test(only.version)) return { kind: "optifine", version: only.version };
  const external = loaders.find((l) => l.kind === "optifine" || l.kind === "liteloader");
  if (external !== undefined) {
    const loader = external.kind === "optifine" ? "OptiFine" : "LiteLoader";
    return { reason: { kind: "external_loader", loader }, message: `已安装 ${loader}。重新安装只支持 Fabric、Quilt、Forge、NeoForge 与单独安装的 OptiFine 正式版，该加载器将丢失` };
  }
  const primary = (["neoforge", "forge", "fabric", "quilt"] as const).flatMap((kind) => {
    const found = loaders.find((l) => l.kind === kind);
    return found === undefined ? [] : [{ kind, version: found.version }];
  })[0];
  if (primary === undefined) return { reason: { kind: "no_loader" }, message: "未安装加载器，无需重新安装" };
  if (primary.version === null) {
    const loader = LOADER_NAMES[primary.kind];
    return { reason: { kind: "loader_version", loader }, message: `无法读取 ${loader} 的版本号，不能按原样重新安装` };
  }
  return { kind: primary.kind, version: primary.version };
}

/** 重新安装加载器要装回的内容，与后端 loader_reinstall_request 一致，定不出来时报同样的不可补全。 */
function mockLoaderReinstallSpec(instance: MockInstance): NonNullable<IncompleteDto["spec"]> {
  const { id, loaders, mc_version: mcVersion } = instance.dto;
  const loader = reinstallableMockLoader(loaders);
  if ("reason" in loader) throw repairRefused(id, loader);
  if (mcVersion === null) throw repairRefused(id, { reason: { kind: "game_version" }, message: "无法读取游戏版本号，不能按原样重新安装" });
  // 单独安装的 OptiFine 没有加载器，记下的是版本 JSON 里 `1.20.1_HD_U_I6` 的 `HD_U_I6` 一段
  if (loader.kind === "optifine") return { mc_version: mcVersion, loader: null, loader_version: null, optifine: loader.version.slice(loader.version.indexOf("_") + 1) };
  return { mc_version: mcVersion, loader: loader.kind, loader_version: loader.version, optifine: null };
}

async function repairInstance(args: MockArgs): Promise<RepairResultDto> {
  const taskId = str(args, "taskId");
  const id = str(args, "id");
  const reinstallLoader = reinstallLoaderArg(args);
  ensureMockGameDir(args, "repair_instance");
  const instance = requireInstance(id);
  // 与后端一样，补全期间连同继承链上的基底一起占住：补全要读写基底里的客户端 jar 与 natives。
  const repairHold = acquireMockInstanceWithBases(id, "repairing", mockInheritanceChain(id));
  const release = () => repairHold.release();
  try {
    beginMockTask(taskId);
  } catch (error) {
    release();
    throw error;
  }
  try {
    const refusal = mockRepairRefusal(instance);
    if (refusal !== null) throw repairRefused(id, { reason: { kind: "unrepairable", unrepairable: refusal.unrepairable, broken_reason: instance.dto.broken_reason }, message: refusal.message });
    const marked = instance.dto.incomplete?.kind === "install" ? instance.dto.incomplete.spec : null;
    // 与后端一样：上次补全败在加载器自带的库上时，不带参数的补全也走重装，否则只会原样失败；装不回的照旧补全
    const stuck = instance.dto.incomplete?.error?.code === "loader_library_missing" && !("reason" in reinstallableMockLoader(instance.dto.loaders));
    const spec = marked !== null ? marked : reinstallLoader || stuck ? mockLoaderReinstallSpec(instance) : null;
    const startedAt = Date.now();
    instance.dto.incomplete = spec
      ? { kind: "install", outcome: "pending", started_at: startedAt, spec, error: null }
      : { kind: "repair", outcome: "pending", started_at: startedAt, spec: null, error: null };
    stage(taskId, `补全实例 ${id} 的文件`);
    // 重装在后端就是走一遍新建（不套模板），步骤表也是新建那一份
    const plan = spec ? mockInstallPlan(spec.loader, false, spec.optifine !== null) : MOCK_COMPLETE_PLAN;
    for (const key of plan.slice(0, plan.indexOf("downloads") + 1)) phase(taskId, plan, key);
    try {
      await fakeGroupedDownload(taskId, mockLibrariesThenAssets(12, 256 * 1024));
    } catch (error) {
      if (error instanceof IpcError && instance.dto.incomplete) {
        const cancelled = error.code === "cancelled";
        instance.dto.incomplete = {
          ...instance.dto.incomplete,
          outcome: cancelled ? "cancelled" : "failed",
          error: cancelled ? null : { code: error.code, message: error.message },
        };
      }
      throw error;
    }
    phasesAfterDownloads(taskId, plan);
    if (spec) {
      const entry = MANIFEST.find((v) => v.id === spec.mc_version);
      if (!entry) {
        const error = new IpcError("install_failed", `installer jar 内缺少条目: 版本清单中的 ${spec.mc_version}`);
        instance.dto.incomplete = { kind: "install", outcome: "failed", started_at: startedAt, spec, error: { code: error.code, message: error.message } };
        throw error;
      }
      // 与新建一样：单独安装的 OptiFine 与加载器并列认出；与 Forge、NeoForge 一起安装的只是 mods 里的一个 Mod
      const loaders: InstanceDto["loaders"] =
        spec.loader && spec.loader_version
          ? [{ kind: spec.loader, version: spec.loader_version }]
          : spec.optifine !== null
            ? [{ kind: "optifine", version: `${spec.mc_version}_${spec.optifine}` }]
            : [];
      instance.dto = readyDto(id, spec.mc_version, loaders, entry.java, instance.dto.created_at);
    }
    instance.dto.incomplete = null;
    return { reinstalled: spec !== null, libraries: 12, assets: 0, natives: 0 };
  } finally {
    endMockTask(taskId);
    release();
  }
}

export const installHandlers = {
  install_version: installVersion,

  repair_instance: repairInstance,
} satisfies MockHandlers;

export const versionHandlers = {
  list_manifest: () => manifestDto(),

  list_optifine_builds: (args): OptiFineBuildDto[] => mockOptiFineBuilds(str(args, "mcVersion"), parseLoader(optStr(args, "loader")), optStr(args, "loaderVersion")),

  list_loader_versions: (args) => {
    const loader = loaderChoice(str(args, "loader"));
    const mcVersion = str(args, "mcVersion");
    // 表里没有即该加载器不支持这个版本：与后端一样返回空列表。
    return LOADER_VERSIONS[`${loader}:${mcVersion}`] ?? [];
  },

  required_java: (args) => {
    const mcVersion = str(args, "mcVersion");
    const entry = MANIFEST.find((v) => v.id === mcVersion);
    if (!entry) throw new IpcError("install_failed", `installer jar 内缺少条目: 版本清单中的 ${mcVersion}`);
    return entry.java;
  },

  version_requirements: (args): VersionRequirementsDto => {
    const mcVersion = str(args, "mcVersion");
    const entry = MANIFEST.find((v) => v.id === mcVersion);
    if (!entry) throw new IpcError("install_failed", `installer jar 内缺少条目: 版本清单中的 ${mcVersion}`);
    return { java_major: entry.java, download_bytes: entry.downloadBytes };
  },
} satisfies MockHandlers;
