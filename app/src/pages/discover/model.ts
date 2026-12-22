// 发现页的筛选模型：界面上的筛选状态、它与后端搜索参数的换算、条件说明、分页累积。纯函数，测试直接驱动。

import type { InstanceSummary } from "../../domain/adapt";
import { runnableLoaders } from "../../domain/runnable-loaders";
import type { LoaderKind, Platform, ResourceKind } from "../../domain/types";
import type { LoaderChoice } from "../../state/queries/catalog";
import type { DiscoverableType, InstanceSources, ResourceType, SearchArgs, SearchEntry, SearchResultDto, SortField, ZhCandidate, ZhChoice } from "../../state/queries/discover";
import type { DiscoverKind, RouteOf } from "../../state/route";
import { CATEGORY_NAME, type CategoryGroupId, type CategoryKey } from "./copy";

/** 每页 24 条：2 / 3 / 4 列的公倍数，末行不留半排。 */
export const PAGE_SIZE = 24;
/** 一次会话最多累积 20 页；再往下翻的人需要的是更准的关键词。 */
export const MAX_RESULTS = 480;
/** 滚到距列表底这么远时预取下一页。 */
export const PREFETCH_MARGIN_PX = 600;

export const DISCOVER_KINDS: readonly DiscoverKind[] = ["all", "mod", "modpack", "resourcepack", "shader", "datapack", "world"];

export const SORT_FIELDS: readonly SortField[] = ["relevance", "downloads", "follows", "newest", "updated"];

export const FILTER_LOADERS: readonly LoaderChoice[] = ["fabric", "forge", "neoforge", "quilt"];

const KIND_TYPES: Readonly<Record<DiscoverKind, DiscoverableType[]>> = {
  all: [],
  mod: ["mod"],
  modpack: ["modpack"],
  resourcepack: ["resource_pack"],
  shader: ["shader"],
  datapack: ["data_pack"],
  world: ["world"],
};

/** 「全部」对应空数组：后端把空数组当作两个平台都有的那几类，不含地图。 */
export function resourceTypesOf(kind: DiscoverKind): DiscoverableType[] {
  return KIND_TYPES[kind];
}

/** 只有一个平台有的类型固定搜那个平台，其余为 null。Modrinth 没有地图。 */
export function onlyPlatform(kind: DiscoverKind): Platform | null {
  return kind === "world" ? "curseforge" : null;
}

/** 这一次搜索生效的平台。玩家在浮层里选的那一项留在筛选里，换回别的类型时照旧生效。 */
function effectivePlatform(filters: DiscoverFilters): Platform | null {
  const only = onlyPlatform(filters.kind);
  return only === null ? filters.platform : only;
}

/** 后端资源类型到界面资源类别。plugin 不在发现页的搜索范围里，出现即契约被破坏。 */
export function resourceKindOf(type: ResourceType): ResourceKind {
  switch (type) {
    case "mod":
      return "mod";
    case "modpack":
      return "modpack";
    case "resource_pack":
      return "resourcepack";
    case "shader":
      return "shader";
    case "data_pack":
      return "datapack";
    case "world":
      return "world";
    case "plugin":
      throw new Error("发现页不搜索服务端插件，却收到了 plugin 类型的结果");
  }
}

export interface CategoryChip {
  key: string;
  label: string;
}

const chips = (keys: readonly CategoryKey[]): CategoryChip[] => keys.map((key) => ({ key, label: CATEGORY_NAME[key] }));

const COMMON_HOT: readonly CategoryKey[] = ["optimization", "technology", "magic", "adventure", "decoration", "utility", "worldgen"];
const MODPACK_HOT: readonly CategoryKey[] = ["adventure", "technology", "magic", "lightweight", "quests", "multiplayer", "optimization"];
const RESOURCEPACK_HOT: readonly CategoryKey[] = ["vanilla-like", "simplistic", "realistic", "themed", "gui", "fonts", "audio"];
const SHADER_HOT: readonly CategoryKey[] = ["vanilla-like", "realistic", "semi-realistic", "cartoon", "fantasy", "potato", "screenshot"];

/**
 * 每种类型固定 7 枚热门分类，常驻在搜索框下面；键是 Modrinth 的分类名，CurseForge 的对应由后端换算。
 * 地图只在 CurseForge 上有，没有能换算过去的分类：一枚都不列，那一排整个不出现。
 */
export const HOT_CATEGORIES: Readonly<Record<DiscoverKind, readonly CategoryChip[]>> = {
  all: chips(COMMON_HOT),
  mod: chips(COMMON_HOT),
  datapack: chips(COMMON_HOT),
  modpack: chips(MODPACK_HOT),
  resourcepack: chips(RESOURCEPACK_HOT),
  shader: chips(SHADER_HOT),
  world: [],
};

/** 展开后的一组分类，照 Modrinth 标签表的分组：资源包分风格、内容与分辨率，光影分风格、特性与性能档，其余类型只有一组。 */
export interface CategoryGroup {
  id: CategoryGroupId;
  categories: readonly CategoryChip[];
}

// 热门的几枚排在各组最前、顺序与常驻那一排相同：展开时它们原地不动，其余的接在后面出现。
// 分辨率与性能档按档位高低排，不按名字
const COMMON_GROUPS: readonly CategoryGroup[] = [
  {
    id: "all",
    categories: chips([...COMMON_HOT, "food", "equipment", "mobs", "storage", "transportation", "library", "game-mechanics", "management", "economy", "social", "minigame", "cursed"]),
  },
];

/**
 * 每种类型在 Modrinth 上的全部分类，点「更多」展开时列出。数据包沿用 Mod 的分类；「全部」也用 Mod 的这一套，
 * 与它的热门分类一致（整合包、资源包、光影特有的分类到各自的类型下选）。
 */
export const CATEGORY_GROUPS: Readonly<Record<DiscoverKind, readonly CategoryGroup[]>> = {
  all: COMMON_GROUPS,
  mod: COMMON_GROUPS,
  datapack: COMMON_GROUPS,
  modpack: [{ id: "all", categories: chips([...MODPACK_HOT, "kitchen-sink", "combat", "challenging"]) }],
  resourcepack: [
    { id: "style", categories: chips(["vanilla-like", "simplistic", "realistic", "themed", "modded", "tweaks", "utility", "decoration", "combat", "cursed"]) },
    { id: "content", categories: chips(["gui", "fonts", "audio", "blocks", "items", "entities", "equipment", "environment", "models", "locale", "core-shaders"]) },
    { id: "resolution", categories: chips(["8x-", "16x", "32x", "48x", "64x", "128x", "256x", "512x+"]) },
  ],
  shader: [
    { id: "style", categories: chips(["vanilla-like", "realistic", "semi-realistic", "cartoon", "fantasy", "cursed"]) },
    { id: "features", categories: chips(["shadows", "reflections", "colored-lighting", "path-tracing", "pbr", "bloom", "atmosphere", "foliage"]) },
    { id: "performance", categories: chips(["potato", "low", "medium", "high", "screenshot"]) },
  ],
  world: [],
};

/** 一种类型的全部分类键，按展开后的先后。已选分类按它排序：同一组分类不论点选的先后，搜索参数与说明行都一样。 */
function catalogKeys(kind: DiscoverKind): string[] {
  return CATEGORY_GROUPS[kind].flatMap((g) => g.categories.map((c) => c.key));
}

export function categoryLabel(kind: DiscoverKind, key: string): string {
  for (const group of CATEGORY_GROUPS[kind]) {
    const found = group.categories.find((c) => c.key === key);
    if (found !== undefined) return found.label;
  }
  throw new Error(`分类 ${key} 不在「${kind}」的分类里`);
}

/**
 * 收起时那一排：热门分类，再接上选中却没排进来的分类（按展开后的先后），收起了也看得到选了什么。
 * hotCount 给窄窗口用：一行放不下全部热门分类时只放前几枚，其余的点「更多」展开后可选。不传为全部。
 */
export function collapsedCategories(kind: DiscoverKind, selected: readonly string[], hotCount?: number): CategoryChip[] {
  const hot = HOT_CATEGORIES[kind].slice(0, hotCount);
  const hotKeys = new Set(hot.map((c) => c.key));
  const extra = selected.filter((key) => !hotKeys.has(key)).map((key) => ({ key, label: categoryLabel(kind, key) }));
  return [...hot, ...extra];
}

/** 详情标签行的分类名。平台新加的分类与 CurseForge 的英文分类名没有中文名，为 null，界面上不显示：标签行不夹英文原文。 */
export function categoryDisplay(key: string): string | null {
  return Object.hasOwn(CATEGORY_NAME, key) ? CATEGORY_NAME[key as CategoryKey] : null;
}

/** 加载器筛选只对 Mod 与整合包有意义；资源包、光影、数据包、地图不分加载器。 */
export function loaderFilterApplies(kind: DiscoverKind): boolean {
  return kind === "all" || kind === "mod" || kind === "modpack";
}

export interface DiscoverFilters {
  /** 搜索框里的文字（未防抖）。 */
  query: string;
  kind: DiscoverKind;
  /** 选中的分类键，要同时满足；按展开后的先后排，空为不限。 */
  categories: string[];
  platform: Platform | null;
  gameVersion: string | null;
  showSnapshots: boolean;
  loader: LoaderChoice | null;
  sort: SortField;
  /** 「适配实例」：选中时版本与加载器筛选取这个实例的值。 */
  fitInstance: string | null;
  /** 说明条上对中文查询的改选；没改选过为 null，按 auto。 */
  zh: ZhSelection | null;
}

/**
 * 对中文查询的改选，连同它针对的那次搜索（生效的关键词与类型）。记关键词而不是在输入时清掉：搜索框里的字
 * 要防抖之后才生效，输入当下就清的话，旧关键词会先按 auto 再搜一遍。
 */
export interface ZhSelection {
  query: string;
  kind: DiscoverKind;
  choice: ZhChoice;
}

export const DEFAULT_FILTERS: DiscoverFilters = {
  query: "",
  kind: "all",
  categories: [],
  platform: null,
  gameVersion: null,
  showSnapshots: false,
  loader: null,
  sort: "relevance",
  fitInstance: null,
  zh: null,
};

/** 切换类型：已选分类不在新类型的分类里就清掉，在的保留。 */
export function withKind(filters: DiscoverFilters, kind: DiscoverKind): DiscoverFilters {
  return { ...filters, kind, categories: catalogKeys(kind).filter((key) => filters.categories.includes(key)) };
}

/** 点一下选中、再点一次取消；可同时选几个，搜索时同时满足。 */
export function toggleCategory(filters: DiscoverFilters, key: string): DiscoverFilters {
  const keys = catalogKeys(filters.kind);
  if (!keys.includes(key)) throw new Error(`分类 ${key} 不在「${filters.kind}」的分类里`);
  const on = filters.categories.includes(key);
  return { ...filters, categories: keys.filter((k) => (k === key ? !on : filters.categories.includes(k))) };
}

/** 分类旁的「清除」：只清分类，不动别的条件。 */
export function clearCategories(filters: DiscoverFilters): DiscoverFilters {
  return { ...filters, categories: [] };
}

/** 适配实例写进筛选的加载器：原版实例没有加载器，为不限。选中时与核对它是否还成立时同一种取法。 */
function fitLoaderOf(instance: InstanceSummary): LoaderChoice | null {
  return instance.loader === "vanilla" ? null : instance.loader;
}

/** 选中适配实例 = 版本与加载器取它的值；原版实例没有加载器，加载器筛选回到不限。 */
export function withFitInstance(filters: DiscoverFilters, instance: InstanceSummary | null): DiscoverFilters {
  if (instance === null) return { ...filters, fitInstance: null };
  if (instance.mcVersion === null) throw new Error(`实例 ${instance.id} 认不出游戏版本，不能作为适配实例`);
  return { ...filters, fitInstance: instance.id, gameVersion: instance.mcVersion, loader: fitLoaderOf(instance) };
}

/**
 * 适配实例此刻还成立时给出它，否则为 null。筛选里的版本与加载器是选中那一刻从实例抄下来的，说明行、浮层与条件数都照它写：
 * 实例不在候选里（刚被删、开始重装），或同一个 id 的实例换了加载器、游戏版本（换了游戏目录后恰好同名、被别的启动器原地改装），
 * 抄下来的就不再代表这个实例，再按实时的实例借加载器，搜的就和说明行写的不是一回事。
 */
export function liveFitInstance(filters: DiscoverFilters, candidates: readonly InstanceSummary[]): InstanceSummary | null {
  if (filters.fitInstance === null) return null;
  const fit = candidates.find((i) => i.id === filters.fitInstance);
  if (fit === undefined) return null;
  return fitLoaderOf(fit) === filters.loader && fit.mcVersion === filters.gameVersion ? fit : null;
}

/** 手动改了版本或加载器：适配实例回到不限。 */
export function withGameVersion(filters: DiscoverFilters, gameVersion: string | null): DiscoverFilters {
  return { ...filters, gameVersion, fitInstance: null };
}

export function withLoader(filters: DiscoverFilters, loader: LoaderChoice | null): DiscoverFilters {
  return { ...filters, loader, fitInstance: null };
}

/** 筛选浮层的「重置」：只清浮层里的三项。 */
export function resetPopoverFilters(filters: DiscoverFilters): DiscoverFilters {
  return { ...filters, platform: null, gameVersion: null, loader: null, fitInstance: null };
}

/** 结果说明行的「清除筛选」：清分类、浮层与适配实例，不清搜索词，不动类型与排序。 */
export function clearFilters(filters: DiscoverFilters): DiscoverFilters {
  return clearCategories(resetPopoverFilters(filters));
}

/** 筛选按钮后缀的条件数：只数浮层里生效的条件。类型自带的平台清不掉，不算一个条件。 */
export function popoverFilterCount(filters: DiscoverFilters): number {
  let n = 0;
  if (filters.platform !== null && onlyPlatform(filters.kind) === null) n++;
  if (filters.gameVersion !== null) n++;
  if (filters.loader !== null && loaderFilterApplies(filters.kind)) n++;
  return n;
}

export function hasConditions(filters: DiscoverFilters): boolean {
  return filters.categories.length > 0 || filters.fitInstance !== null || popoverFilterCount(filters) > 0;
}

/**
 * 下推给平台的加载器。选了适配实例时按这个实例现算它能跑的全部加载器，借来的那一家一并下推：只标 forge、只标 fabric
 * 的 Mod 在平台那一步就会被筛掉，详情里判得再准也搜不到。借来的不进筛选状态，浮层、说明行与条件数只认实例自己的那一家。
 *
 * 借用说的是实例的加载器能加载另一家写的 Mod。整合包导入后按它自己声明的加载器新建实例，不装进适配实例，「整合包」下不借。
 * 「全部」里 Mod 与整合包混在一起，平台只收一份加载器条件，照 Mod 借：「全部」是默认类型，不借就把只标被借那一家、却装得进
 * 适配实例的 Mod 在平台那一步筛掉，正是借用要解决的问题；代价是结果里混进只标被借那一家的整合包，它们的版本在详情里
 * 不算适配（fitsInstance 对整合包不借），不会被默认当成「可安装到已有实例」。
 */
function searchLoaders(filters: DiscoverFilters, candidates: readonly InstanceSummary[]): LoaderChoice[] {
  if (filters.loader === null || !loaderFilterApplies(filters.kind)) return [];
  if (filters.kind === "modpack") return [filters.loader];
  const fit = liveFitInstance(filters, candidates);
  // 适配实例这一刻已不成立（不在候选里，或加载器、游戏版本与筛选里的对不上）：页面在同一次渲染里就把适配清掉，
  // 这一次照筛选里的加载器搜、不借
  if (fit === null) return [filters.loader];
  return runnableLoaders(fit.loader, fit.mcVersion);
}

/** 改选针对的正是这一次生效的关键词与类型。 */
function zhSelectionApplies(selection: ZhSelection, filters: DiscoverFilters, query: string): boolean {
  return selection.query === query.trim() && selection.kind === filters.kind;
}

/** 这一次搜索对中文查询的选择：改选过、且关键词与类型都没变时用改选的，否则 auto。query 为防抖后的关键词。 */
export function zhChoiceOf(filters: DiscoverFilters, query: string): ZhChoice {
  return filters.zh !== null && zhSelectionApplies(filters.zh, filters, query) ? filters.zh.choice : "auto";
}

/** 说明条上改选候选或改按原文：记在此刻生效的关键词与类型上。 */
export function withZhChoice(filters: DiscoverFilters, query: string, choice: ZhChoice): DiscoverFilters {
  return { ...filters, zh: { query: query.trim(), kind: filters.kind, choice } };
}

/**
 * 生效的关键词或类型变了：改选不再适用，清掉，之后改回原来的关键词也从 auto 开始。没有可清的时原样返回同一个对象，
 * 页面据此判断要不要更新。
 */
export function dropStaleZh(filters: DiscoverFilters, query: string): DiscoverFilters {
  return filters.zh === null || zhSelectionApplies(filters.zh, filters, query) ? filters : { ...filters, zh: null };
}

/** 改按某个候选搜。 */
export function pickChoice(candidate: Pick<ZhCandidate, "kind" | "mcmod_id">): ZhChoice {
  return `pick:${candidate.kind}:${candidate.mcmod_id}`;
}

/** 一页搜索的参数。query 为防抖后的关键词；首页 cursor 为 null。candidates 是能当适配实例的实例（fitCandidates）。 */
export function searchArgsOf(filters: DiscoverFilters, query: string, candidates: readonly InstanceSummary[]): SearchArgs {
  const trimmed = query.trim();
  return {
    query: trimmed === "" ? null : trimmed,
    resourceTypes: resourceTypesOf(filters.kind),
    categories: [...filters.categories],
    platform: effectivePlatform(filters),
    loaders: searchLoaders(filters, candidates),
    gameVersions: filters.gameVersion === null ? [] : [filters.gameVersion],
    sort: filters.sort,
    limit: PAGE_SIZE,
    cursor: null,
    zh: zhChoiceOf(filters, query),
  };
}

/** 查询缓存的 key 与状态层的 useSearch 同一写法，「重试」据此让这一页失效。 */
export function searchKey(args: SearchArgs): string {
  return `search:${JSON.stringify(args)}`;
}

export interface ConditionLabels {
  loaderName: Readonly<Record<LoaderKind, string>>;
  platformName: Readonly<Record<Platform, string>>;
}

/** 结果说明行里的生效条件，按「版本 · 加载器 · 分类 · 平台」排列，几个分类各占一段。 */
export function conditionParts(filters: DiscoverFilters, labels: ConditionLabels): string[] {
  const parts: string[] = [];
  if (filters.gameVersion !== null) parts.push(filters.gameVersion);
  if (filters.loader !== null && loaderFilterApplies(filters.kind)) parts.push(labels.loaderName[filters.loader]);
  for (const key of filters.categories) parts.push(categoryLabel(filters.kind, key));
  const platform = effectivePlatform(filters);
  if (platform !== null) parts.push(labels.platformName[platform]);
  return parts;
}

/** 合并卡与单平台卡的身份：顶层平台 + 工程 id。 */
export function hitKey(entry: Pick<SearchEntry, "platform" | "project_id">): string {
  return `${entry.platform}:${entry.project_id}`;
}

/**
 * 把新一页接到已有结果后面。偏移量翻页在两次请求之间排名可能变动，同一工程会在相邻两页各出现一次，
 * 后到的那条丢掉；后端合并卡吸收的条目已经不在 hits 里。
 */
export function appendHits(existing: readonly SearchEntry[], page: readonly SearchEntry[]): SearchEntry[] {
  const seen = new Set(existing.map(hitKey));
  const out = [...existing];
  for (const entry of page) {
    const key = hitKey(entry);
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(entry);
  }
  return out;
}

/**
 * 这一页有平台失败、给回的下一页游标又与请求的一模一样：失败的平台游标原地不动，另一个平台已经到底，
 * 再接下一页只是把同一个请求再发一遍。游标原样回传、前端不解读内容，所以按序列化后的样子整体比较。
 */
export function stalledPage(request: SearchArgs, page: SearchResultDto): boolean {
  return page.errors.length > 0 && page.next_cursor !== null && JSON.stringify(page.next_cursor) === JSON.stringify(request.cursor);
}

export type PartialFailure = { failed: Platform; other: Platform; message: string };

/** 只有一个平台失败、另一个照常返回时的说明；两个都失败或都正常时为 null。 */
export function partialFailure(result: SearchResultDto): PartialFailure | null {
  if (result.errors.length !== 1) return null;
  const failed = result.errors[0].platform;
  const other: Platform = failed === "modrinth" ? "curseforge" : "modrinth";
  const otherSkipped = result.skipped.some((s) => s.platform === other);
  return otherSkipped ? null : { failed, other, message: result.errors[0].message };
}

/** 两个平台都没给出结果（都失败，或一个失败另一个没参与）。 */
export function allPlatformsFailed(result: SearchResultDto): boolean {
  if (result.errors.length === 0) return false;
  const failed = new Set(result.errors.map((e) => e.platform));
  const skipped = new Set(result.skipped.map((s) => s.platform));
  return (["modrinth", "curseforge"] as const).every((p) => failed.has(p) || skipped.has(p)) && result.hits.length === 0;
}

/** modrinthOnly：Modrinth 照常参与，结果只来自它。用户只选了 CurseForge 时 Modrinth 也没参与，结果是空的，说明里不能写「仅 Modrinth」。 */
export type CurseForgeSkip = { reason: "key_missing"; modrinthOnly: boolean } | { reason: "category_unmapped"; names: string[]; modrinthOnly: boolean };

/**
 * CurseForge 因换算不到分类或缺少密钥没有参与时的说明；用户自己只选 Modrinth（filtered）不说明。
 * 换算不到时给出是哪几个分类（显示名）：选了几个分类时，取消这几个就能把 CurseForge 的结果找回来。
 */
export function curseForgeSkipNote(result: SearchResultDto): CurseForgeSkip | null {
  const skip = result.skipped.find((s) => s.platform === "curseforge");
  if (skip === undefined || skip.reason === "filtered") return null;
  const modrinthOnly = !result.skipped.some((s) => s.platform === "modrinth");
  if (skip.reason === "key_missing") return { reason: "key_missing", modrinthOnly };
  if (skip.categories.length === 0) throw new Error("CurseForge 因分类没有参与搜索，却没有列出是哪几个分类");
  const names = skip.categories.map((key) => {
    // 键是这一页请求自己带上的分类，都有显示名；不按当前类型查：换类型之后、新结果到之前，旧的一页还在显示
    const name = categoryDisplay(key);
    if (name === null) throw new Error(`CurseForge 没有对应的分类 ${key} 不是发现页能选的分类`);
    return name;
  });
  return { reason: "category_unmapped", names, modrinthOnly };
}

/** 一个工程在各平台上的身份：合并卡有两个来源，单平台卡与从路由直接打开的只有自己。 */
export interface ProjectOrigin {
  platform: Platform;
  projectId: string;
}

export function projectOrigins(entry: { platform: Platform; project_id: string; sources: readonly { platform: Platform; project_id: string }[] }): ProjectOrigin[] {
  const sources = entry.sources.length > 0 ? entry.sources : [entry];
  return sources.map((s) => ({ platform: s.platform, projectId: s.project_id }));
}

/** 来自这个整合包的实例：实例记下的整合包平台与工程 id 对上任一来源；本地文件导入的实例没有平台来源，不算。 */
export function instancesFromPack(origins: readonly ProjectOrigin[], instances: readonly InstanceSummary[]): InstanceSummary[] {
  return instances.filter((i) => {
    const pack = i.modpack;
    return pack !== null && pack.platform !== null && origins.some((o) => o.platform === pack.platform && o.projectId === pack.projectId);
  });
}

/**
 * 实例 id -> 已装 Mod 的「平台:工程 id」。只收 ids 里的实例（装好的、不是占位项），读不出来源的实例不收，按没装处理。
 * rows 为 undefined（还没读到）时为空表。
 */
export function installedBySource(rows: readonly InstanceSources[] | undefined, ids: readonly string[]): ReadonlyMap<string, ReadonlySet<string>> {
  const out = new Map<string, ReadonlySet<string>>();
  if (rows === undefined) return out;
  const wanted = new Set(ids);
  for (const row of rows) {
    if (row.status === "ready" && wanted.has(row.version_id)) out.set(row.version_id, new Set(row.sources.map((s) => `${s.platform}:${s.project_id}`)));
  }
  return out;
}

/** 已安装到几个实例：任一来源（合并卡有两个）出现在实例的已装 Mod 里就算。 */
export function installedCount(entry: SearchEntry, installed: ReadonlyMap<string, ReadonlySet<string>>): number {
  const keys = entry.sources.length > 0 ? entry.sources.map((s) => `${s.platform}:${s.project_id}`) : [hitKey(entry)];
  let n = 0;
  for (const projects of installed.values()) if (keys.some((k) => projects.has(k))) n++;
  return n;
}

/** 搜索卡的色相：条目自带色相优先，缺失时由项目 id 推出，同一资源在各处一致。 */
export function entryHue(hue: number | null, projectId: string, hueOf: (key: string) => number): number {
  return hue === null ? hueOf(projectId) : hue;
}

/** 平台给的 ISO 时间；null 或空串表示平台没给。给了却解析不了说明契约被破坏，直接抛出。 */
export function parsePlatformTime(value: string | null): number | null {
  if (value === null || value === "") return null;
  const ts = Date.parse(value);
  if (Number.isNaN(ts)) throw new Error(`平台返回了无法解析的时间：${value}`);
  return ts;
}

/** 各实例用到的游戏版本，去重后排好：版本列表被截断时按它们补拉，实例的先后变了仍是同一组。认不出游戏版本的实例不算。 */
export function instanceGameVersions(instances: readonly InstanceSummary[]): string[] {
  return [...new Set(instances.flatMap((i) => (i.mcVersion === null ? [] : [i.mcVersion])))].sort();
}

/** 能当「适配实例」的实例：就绪、认得出游戏版本、不是还没扫到目录的占位项。 */
export function fitCandidates(instances: readonly InstanceSummary[]): InstanceSummary[] {
  return instances.filter((i) => i.status === "ready" && i.mcVersion !== null && !i.placeholder);
}

/**
 * 把进页路由带来的参数叠到当前筛选上：关键词、类型、适配实例。
 * forInstance 指向的实例不能当适配实例（还在安装、损坏、认不出版本）时不设适配，其余参数照常生效。
 */
export function routeFilters(base: DiscoverFilters, route: RouteOf<"discover">, instances: readonly InstanceSummary[]): DiscoverFilters {
  let next = base;
  if (route.query !== undefined) next = { ...next, query: route.query };
  if (route.kind !== undefined) next = withKind(next, route.kind);
  if (route.forInstance !== undefined) {
    const id = route.forInstance;
    const fit = fitCandidates(instances).find((i) => i.id === id);
    if (fit !== undefined) next = withFitInstance(next, fit);
  }
  return next;
}

/** 页面写回路由的部分：生效的关键词与类型（「全部」与空关键词不写）。适配实例与详情不写回。 */
export function routeOfFilters(kind: DiscoverKind, committedQuery: string): RouteOf<"discover"> {
  const query = committedQuery.trim();
  return {
    page: "discover",
    ...(query === "" ? {} : { query }),
    ...(kind === "all" ? {} : { kind }),
  };
}

/** 判断路由参数是否变过：页面自己写回的路由与外部导航带来的路由都按它比较。 */
export function routeSignature(route: RouteOf<"discover">): string {
  return JSON.stringify([route.query, route.kind, route.forInstance, route.open === undefined ? null : [route.open.platform, route.open.projectId], route.importFile]);
}
