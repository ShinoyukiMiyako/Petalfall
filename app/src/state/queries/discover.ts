// 发现与安装：搜索、详情、版本、落位矩阵与安装计划，以及本地整合包预览。
// 搜索的防抖与分页累积归页面：这里一组参数就是一页，换参数即换 key。

import { useMemo } from "react";
import { compatReasonText } from "../../copy/compat-reasons";
import { skipNoteText } from "../../copy/dep-notes";
import type { Platform } from "../../domain/types";
import { projectDetail, searchResources, type InstallableResourceType, type ProjectDetail, type SearchArgs, type SearchResultDto } from "../../ipc/discover";
import { previewModpack, summarizePlatformModpack, type ModpackPreviewDto, type ModpackSummaryDto } from "../../ipc/modpack";
import { installedSources, matchInstances, modVersionList, planInstall, type InstallPlan as InstallPlanDto, type InstanceMatch, type InstanceMatchWire, type InstanceSources, type ModLoader, type ModVersionInfo, type ModVersionList } from "../../ipc/mods";
import { useResource, type ResourceResult } from "../resource";

export type {
  BodyFormat,
  DependencyProject,
  DiscoverableType,
  HitSource,
  InstallableResourceType,
  PlatformCursor,
  ProjectDetail,
  ResourceType,
  SearchArgs,
  SearchCursor,
  SearchEntry,
  SearchResultDto,
  SkippedPlatform,
  SkipReason,
  SortField,
  ZhCandidate,
  ZhChoice,
  ZhKind,
  ZhName,
  ZhOutcome,
  ZhQuery,
} from "../../ipc/discover";
export type { LeftOutDto, ModpackPreviewDto, ModpackSource, ModpackSummaryDto, PackFormat, PackLoader } from "../../ipc/modpack";
export { blockedFilesOf } from "../../ipc/modpack";
export type { Compatibility, InstalledCopy, InstalledSource, InstanceMatch, InstanceMatchWire, InstanceSources, MatchState, ModDependency, ModLoader, ModVersionInfo, ModVersionList, OptionalDependency, PlannedItem } from "../../ipc/mods";

/** search:<参数 JSON>；args 为 null 时不请求（关键词还在防抖中）。 */
export function useSearch(args: SearchArgs | null): ResourceResult<SearchResultDto> {
  return useResource(args === null ? null : `search:${JSON.stringify(args)}`, () => {
    if (args === null) throw new Error("未启用的查询不应发出请求");
    return searchResources(args);
  });
}

/** project:<platform>:<projectId>。 */
export function useProjectDetail(platform: Platform, projectId: string | null): ResourceResult<ProjectDetail> {
  return useResource(projectId === null ? null : `project:${platform}:${projectId}`, () => {
    if (projectId === null) throw new Error("未启用的查询不应发出请求");
    return projectDetail(platform, projectId);
  });
}

/**
 * mod-versions:<platform>:<projectId>:<过滤 JSON>；两个过滤维度传空数组表示不过滤，resourceType 为 null 时不按资源种类筛。
 * truncated 时界面要说明列表不全。
 */
export function useModVersions(platform: Platform, projectId: string, gameVersions: string[], loaders: ModLoader[], resourceType: InstallableResourceType | null): ResourceResult<ModVersionList> {
  return useResource(`mod-versions:${platform}:${projectId}:${JSON.stringify([gameVersions, loaders, resourceType])}`, () =>
    modVersionList(platform, projectId, gameVersions, loaders, resourceType),
  );
}

/** 整份截断的版本列表并上按游戏版本补拉的几份：按版本 id 去重，排序与后端同一口径（没给发布时间的排最后，其余新的在前）。 */
function mergeVersionLists(all: ModVersionList, byGame: readonly ModVersionList[]): ModVersionList {
  const seen = new Set(all.versions.map((v) => v.version_id));
  const versions = [...all.versions];
  for (const list of byGame) {
    for (const v of list.versions) {
      if (seen.has(v.version_id)) continue;
      seen.add(v.version_id);
      versions.push(v);
    }
  }
  const undated = (v: ModVersionInfo) => (v.date_published === "" ? 1 : 0);
  versions.sort((a, b) => undated(a) - undated(b) || (a.date_published < b.date_published ? 1 : a.date_published > b.date_published ? -1 : 0));
  return { versions, truncated: all.truncated };
}

/**
 * 详情页的版本列表：不按游戏版本与加载器过滤的整份。CurseForge 上文件太多、整份被截断时，再按 mcVersions（各实例的游戏版本）逐个补拉、并进来：
 * 落位矩阵挑候选时就是这样补的，不补的话矩阵判为可安装的较早版本在版本标签与选版本列表里都找不到。补过仍标截断，别的游戏版本的
 * 老文件还是不全。补拉的结果到达前按加载中报，列表不先显示缺了的那份再补上。
 * resourceType 是要装成的资源种类：平台标明是别种资源的版本不列，与落位矩阵自动挑版本同一口径，界面上选不到别种资源的文件；
 * 整合包为 null，不按种类筛。
 */
export function useModVersionsCovering(platform: Platform, projectId: string, mcVersions: readonly string[], resourceType: InstallableResourceType | null): ResourceResult<ModVersionList> {
  const all = useModVersions(platform, projectId, [], [], resourceType);
  const supplement = all.status === "ready" && all.data.truncated && mcVersions.length > 0;
  const byGame = useResource(supplement ? `mod-versions-by-game:${platform}:${projectId}:${JSON.stringify([mcVersions, resourceType])}` : null, () =>
    Promise.all(mcVersions.map((mc) => modVersionList(platform, projectId, [mc], [], resourceType))),
  );
  const base = all.status === "ready" ? all.data : null;
  const pages = byGame.status === "ready" ? byGame.data : null;
  // 合并的结果要随两份数据不变而不变：下游按数据的引用判断换没换
  const merged = useMemo(() => (base === null || pages === null ? null : mergeVersionLists(base, pages)), [base, pages]);
  if (!supplement) return all;
  const { reload, refresh } = byGame;
  switch (byGame.status) {
    case "loading":
      return { status: "loading", data: undefined, error: null, refreshing: false, reload, refresh };
    case "error":
      return { status: "error", data: undefined, error: byGame.error, refreshing: false, reload, refresh };
    case "ready":
      if (merged === null) throw new Error("补拉的版本列表已到，合并结果却是空的");
      return { status: "ready", data: merged, error: null, refreshing: all.refreshing || byGame.refreshing, reload, refresh };
  }
}

/** 兼容判定的原因写成当前语言的一句。 */
function matchFromWire(match: InstanceMatchWire): InstanceMatch {
  const { compatibility } = match;
  return { ...match, compatibility: compatibility.kind === "match" ? compatibility : { kind: compatibility.kind, reason: compatReasonText(compatibility.reason) } };
}

/**
 * match:<platform>:<projectId>:<类型>:<版本或 auto> —— 全部实例的落位矩阵；任一实例的 Mod 或资源变化后整个前缀失效，
 * 实例增删时页面按需 reload。类型决定判定口径（资源包、光影、数据包不看加载器）。
 */
export function useInstanceMatches(
  platform: Platform,
  projectId: string,
  resourceType: InstallableResourceType,
  modVersionId: string | null,
): ResourceResult<InstanceMatch[]> {
  return useResource(`match:${platform}:${projectId}:${resourceType}:${modVersionId === null ? "auto" : modVersionId}`, async () =>
    (await matchInstances(platform, projectId, resourceType, modVersionId)).map(matchFromWire),
  );
}

/**
 * installed-sources:<实例 id 列表 JSON> —— 全部实例已装 Mod 的平台来源，一条命令取齐（发现页「已安装到 n 个实例」）。
 * 实例增删、改名时 key 随 id 列表变；Mod 装上、移除、更新、回滚后由 store 按前缀失效。instanceIds 为 null 时不请求。
 */
export function useInstalledSources(instanceIds: readonly string[] | null): ResourceResult<InstanceSources[]> {
  return useResource(instanceIds === null ? null : `installed-sources:${JSON.stringify(instanceIds)}`, () => installedSources());
}

/** 安装计划；跳过的依赖已按界面语言写成句子，一条一句。 */
export type InstallPlan = Omit<InstallPlanDto, "skipped"> & { skipped: string[] };

/**
 * plan:<实例>:<platform>:<projectId>:<版本>:<勾选的可选前置 JSON> —— 一起装的前置与已满足项。
 * 勾选的可选前置排序后进 key：勾选的先后不同，计划是同一份。
 */
export function useInstallPlan(instanceId: string | null, platform: Platform, projectId: string, modVersionId: string | null, optional: readonly string[]): ResourceResult<InstallPlan> {
  const key = instanceId === null || modVersionId === null ? null : `plan:${instanceId}:${platform}:${projectId}:${modVersionId}:${JSON.stringify([...optional].sort())}`;
  return useResource(key, async () => {
    if (instanceId === null || modVersionId === null) throw new Error("未启用的查询不应发出请求");
    const plan = await planInstall(instanceId, platform, projectId, modVersionId, optional);
    return { ...plan, skipped: plan.skipped.map(skipNoteText) };
  });
}

/** modpack-preview:<path> —— 本地整合包文件的预览。 */
export function useModpackPreview(path: string | null): ResourceResult<ModpackPreviewDto> {
  return useResource(path === null ? null : `modpack-preview:${path}`, () => {
    if (path === null) throw new Error("未启用的查询不应发出请求");
    return previewModpack(path);
  });
}

export const MODPACK_SUMMARY_RESOURCE = "modpack-summary";

/**
 * modpack-summary:<platform>:<projectId>:<versionId> —— 平台整合包的 Mod 数与下载字节，只读远端 zip 的目录与清单、不下载整包。
 * versionId 为 null 时不请求（还没选定版本）。
 */
export function useModpackSummary(platform: Platform, projectId: string, versionId: string | null): ResourceResult<ModpackSummaryDto> {
  return useResource(versionId === null ? null : `${MODPACK_SUMMARY_RESOURCE}:${platform}:${projectId}:${versionId}`, () => {
    if (versionId === null) throw new Error("未启用的查询不应发出请求");
    return summarizePlatformModpack(platform, projectId, versionId);
  });
}
