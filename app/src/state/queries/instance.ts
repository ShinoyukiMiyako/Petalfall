// 实例详情各模块的按需查询。key 以「<领域>:<实例 id>」命名，动作完成后按前缀失效（见 store 的各动作）。

import { useRef } from "react";
import { instanceSettingsFromDto, type InstanceSettings } from "../../domain/adapt";
import { lastCrash, lastLaunchLog, launchLog, listLaunchLogs, type CrashReportDto, type LaunchLogDto, type LaunchSessionDto } from "../../ipc/diagnostics";
import { listHistory, rollbackChecks, type HistoryEvent, type RollbackCheck } from "../../ipc/history";
import { getInstanceSettings, getLaunchHooks, listInstanceContent, previewInstanceMove, type InstanceContentDto, type IsolationOverride, type LaunchHooksDto, type MovePreviewDto } from "../../ipc/instances";
import { previewModpackExport, type ModpackExportPreviewDto } from "../../ipc/modpack";
import { checkPackUpdates, listPacks, type InstancePacksDto, type PackUpdatesDto } from "../../ipc/packs";
import { checkUpdates, listMods, modDependencyReport, modUpdateChangelog, type InstalledMod, type ModChangelog, type ModDependencyReport, type ModUpdatesDto } from "../../ipc/mods";
import { previewIsolationSwitch, type IsolationMoveDto } from "../../ipc/worlds";
import { invalidate, resources, useResource, type ResourceResult } from "../resource";
import { wordedMovePreview, wordedRollbackCheck } from "../worded-reasons";

export type { CrashClueDto, CrashReportDto, CrashSuspectDto, LaunchLogDto, LaunchSessionDto } from "../../ipc/diagnostics";
export type { HistoryEvent, RollbackCheck } from "../../ipc/history";
export type { EnvVarDto, InstanceContentDto, LaunchHooksDto, MoveBlockerDto, MovePreviewDto, PackDto, ResourcePackDto, ShaderPackDto, WorldDto } from "../../ipc/instances";
export type { IsolationMoveDto } from "../../ipc/worlds";
export type { DependencyIssue, DependencyRepairPlan, InstalledMod, ModChangelog, ModDependencyNode, ModDependencyReport, ModMetadata, ModSource, ModUpdatesDto, RepairTarget, UnresolvedRequirement, UpdateCandidate, UpdateHold } from "../../ipc/mods";
/** 补装计划只在点「安装缺少的前置」时联网算一次，结果直接交给确认框，不进资源缓存。 */
export { planDependencyRepair } from "../../ipc/mods";
/** 日志页的「打开日志文件」：路径由后端按实例与开始时刻解析，不进资源缓存。 */
export { revealLaunchLog } from "../../ipc/diagnostics";
export type { CheckedPackDto, InstancePacksDto, ListedResourcePackDto, ListedShaderPackDto, PackKindDto, PackOriginDto, PackUpdatesDto } from "../../ipc/packs";
export { EXPORT_EXTRAS } from "../../ipc/modpack";
export type { ExportBundledModDto, ExportExtra, ExportExtraStatDto, ModpackExportOptions, ModpackExportPreviewDto } from "../../ipc/modpack";

/** key 为 null 时不请求：实例还没装好（占位项）或调用方暂时不需要。 */
function key(prefix: string, id: string | null, suffix?: string): string | null {
  if (id === null) return null;
  return suffix === undefined ? `${prefix}:${id}` : `${prefix}:${id}:${suffix}`;
}

/**
 * 重读回来内容没变就沿用手上那一份：Mod 页的乐观开关与改名记录都绑在列表的身份上，切页和回到前台的重读
 * 大多什么都没变，换一份新数组会让它们提前作废，进行中的开关闪回去。
 */
async function readMods(id: string): Promise<InstalledMod[]> {
  const fresh = await listMods(id);
  const held = resources.snapshot(`mods:${id}`).data as InstalledMod[] | undefined;
  return held !== undefined && JSON.stringify(held) === JSON.stringify(fresh) ? held : fresh;
}

/** mods:<id> —— 启停、移除、更新、回滚后失效；玩家也会在启动器外改 mods 目录，切到 Mod 页与窗口回到前台时重读。 */
export function useInstanceMods(id: string | null): ResourceResult<InstalledMod[]> {
  return useResource(key("mods", id), () => readMods(need(id)));
}

/** mods:<id>:deps —— 依赖体检；随 mods:<id> 前缀一起失效。Mod 页重读列表时要一并 refresh。 */
export function useModDependencies(id: string | null): ResourceResult<ModDependencyReport> {
  return useResource(key("mods", id, "deps"), () => modDependencyReport(need(id)));
}

/** content:<id> —— 资源包、光影、存档；装资源包、光影、数据包后与游戏退出后失效。 */
export function useInstanceContent(id: string | null): ResourceResult<InstanceContentDto> {
  return useResource(key("content", id), () => listInstanceContent(need(id)));
}

/** content:<id>:packs —— 资源标签的资源包与光影，带说明与图标；与 content:<id> 同时失效。 */
export function useInstancePacks(id: string | null): ResourceResult<InstancePacksDto> {
  return useResource(key("content", id, "packs"), () => listPacks(need(id)));
}

/** 切换隔离预览的键前缀：随 content:<id> 一起失效；弹窗每次打开前也让它失效，不拿上次打开时读到的。 */
export function isolationMoveKey(id: string): string {
  return `content:${id}:isolation`;
}

function isolationMoveEntry(id: string, isolation: IsolationOverride): string {
  return `${isolationMoveKey(id)}:${isolation}`;
}

/** content:<id>:isolation:<isolation> —— 把隔离设置改成 isolation 时工作目录怎么换，原位置有哪些存档与游戏设置；不换为 null。 */
export function useIsolationMove(id: string | null, isolation: IsolationOverride): ResourceResult<IsolationMoveDto | null> {
  return useResource(id === null ? null : isolationMoveEntry(id, isolation), () => previewIsolationSwitch(need(id), isolation));
}

/** 命令式读同一份预览：设置页先读它决定直接切换还是弹窗，弹窗随后订阅到的就是这一份，不再读第二遍。 */
export function readIsolationMove(id: string, isolation: IsolationOverride): Promise<IsolationMoveDto | null> {
  return resources.read(isolationMoveEntry(id, isolation), () => previewIsolationSwitch(id, isolation));
}

/** settings:<id> —— updateInstanceSettings 后失效。 */
export function useInstanceSettings(id: string | null): ResourceResult<InstanceSettings> {
  return useResource(key("settings", id), async () => instanceSettingsFromDto(await getInstanceSettings(need(id))));
}

/** settings:<id>:hooks —— 启动前后命令与环境变量；updateLaunchHooks 后失效，也随 settings:<id> 一起失效。 */
export function useLaunchHooks(id: string | null): ResourceResult<LaunchHooksDto> {
  return useResource(key("settings", id, "hooks"), () => getLaunchHooks(need(id)));
}

/** history:<id> —— 事件按时间正序。 */
export function useHistory(id: string | null): ResourceResult<HistoryEvent[]> {
  return useResource(key("history", id), () => listHistory(need(id)));
}

/** history:<id>:checks —— 与 useHistory 逐条对齐，决定回滚按钮可用与原因。 */
export function useRollbackChecks(id: string | null): ResourceResult<RollbackCheck[]> {
  return useResource(key("history", id, "checks"), async () => (await rollbackChecks(need(id))).map(wordedRollbackCheck));
}

/** crash:<id> —— 最近一次崩溃报告；没有崩溃过为 null。下一次崩溃时失效。 */
export function useLastCrash(id: string | null): ResourceResult<CrashReportDto | null> {
  return useResource(key("crash", id), () => lastCrash(need(id)));
}

/** log:<id> —— 最近一次启动的日志；游戏退出时失效。 */
export function useLastLaunchLog(id: string | null): ResourceResult<LaunchLogDto | null> {
  return useResource(key("log", id), () => lastLaunchLog(need(id)));
}

/** log:<id>:sessions —— 保留着的各局，新的在前；随 log:<id> 前缀在开局（后端建好这一局的日志之后）、启动失败与游戏退出时失效。 */
export function useLaunchSessions(id: string | null): ResourceResult<LaunchSessionDto[]> {
  return useResource(key("log", id, "sessions"), () => listLaunchLogs(need(id)));
}

/**
 * log:<id>:<开始时刻> —— 以前的某一局；startedAt 为 null 时不请求。归档的日志不再变，缓存着的一份一直可用；
 * 那一局被轮换淘汰时读回 null。
 */
export function useEarlierLaunchLog(id: string | null, startedAt: number | null): ResourceResult<LaunchLogDto | null> {
  return useResource(startedAt === null ? null : key("log", id, String(startedAt)), () => {
    if (startedAt === null) throw new Error("未启用的查询不应发出请求");
    return launchLog(need(id), startedAt);
  });
}

/** mod-updates:<id> —— 平台上有新版本的 Mod，连同查过哪些文件；装、更新、移除 Mod 后失效。 */
export function useModUpdates(id: string | null): ResourceResult<ModUpdatesDto> {
  return useResource(key("mod-updates", id), () => checkUpdates(need(id)));
}

/**
 * pack-updates:<id> —— 资源包与光影的平台来源与可更新到的版本，连同查过哪些文件；装、更新、移除、添加资源包或光影后失效（不隔离时连同共用
 * 文件夹的实例）。启停与排序不改文件，不失效：这一查要算全部包的哈希、问平台。
 */
export function usePackUpdates(id: string | null): ResourceResult<PackUpdatesDto> {
  return useResource(key("pack-updates", id), () => checkPackUpdates(need(id)));
}

/**
 * export-preview:<id> —— 导出前的盘面。Mod 与配置随时可能在别处改过，挂载者（导出弹窗）每次挂上都先丢掉旧结果再订阅，
 * 读到的总是这一刻的文件；挂载期间实例 id 变了（改名）也按新 id 重读。
 */
export function useModpackExportPreview(id: string | null): ResourceResult<ModpackExportPreviewDto> {
  const k = key("export-preview", id);
  // 在订阅之前同步丢弃：放进 effect 的话首帧就会先读到缓存里上一次打开时的结果
  const fresh = useRef<string | null>(null);
  if (k !== null && fresh.current !== k) {
    fresh.current = k;
    invalidate(k);
  }
  return useResource(k, () => previewModpackExport(need(id)));
}

/**
 * move-preview:<id>:<目标路径> —— 移到别的游戏目录前的预检。盘面与目标盘的剩余空间随时会变，挂载者（移动弹窗）每选一次目标
 * 都先丢掉旧结果再订阅，选回之前看过的目标也重读；target 为 null（还没选目标）时不请求。
 */
export function useInstanceMovePreview(id: string, target: string | null): ResourceResult<MovePreviewDto> {
  const k = target === null ? null : key("move-preview", id, target);
  const fresh = useRef<string | null>(null);
  if (k !== null && fresh.current !== k) {
    fresh.current = k;
    invalidate(k);
  }
  return useResource(k, async () => wordedMovePreview(await previewInstanceMove(id, need(target))));
}

/**
 * mod-changelog:<id>:<文件名>|<版本 id> —— 某个可更新版本的更新日志。enabled 为 false 时不请求：展开才取，
 * 打开更新预览不为每一项都去问平台。平台上的日志不随本地改动变，不随 Mod 变动失效。
 */
export function useModChangelog(id: string | null, fileName: string, modVersionId: string, enabled: boolean): ResourceResult<ModChangelog> {
  return useResource(enabled ? key("mod-changelog", id, `${fileName}|${modVersionId}`) : null, () => modUpdateChangelog(need(id), fileName, modVersionId));
}

function need(id: string | null): string {
  if (id === null) throw new Error("未启用的查询不应发出请求");
  return id;
}
