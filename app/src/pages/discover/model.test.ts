import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { searchResources } from "../../ipc/discover";
import { CATEGORY_NAME, curseForgeSkipText } from "./copy";
import { entry, result, summary } from "./fixtures";
import {
  allPlatformsFailed,
  appendHits,
  CATEGORY_GROUPS,
  categoryDisplay,
  clearCategories,
  clearFilters,
  collapsedCategories,
  conditionParts,
  curseForgeSkipNote,
  DEFAULT_FILTERS,
  DISCOVER_KINDS,
  dropStaleZh,
  fitCandidates,
  hasConditions,
  hitKey,
  HOT_CATEGORIES,
  installedCount,
  instancesFromPack,
  liveFitInstance,
  PAGE_SIZE,
  parsePlatformTime,
  partialFailure,
  pickChoice,
  popoverFilterCount,
  projectOrigins,
  resetPopoverFilters,
  resourceKindOf,
  routeFilters,
  routeOfFilters,
  routeSignature,
  searchArgsOf,
  searchKey,
  stalledPage,
  toggleCategory,
  withFitInstance,
  withGameVersion,
  withKind,
  withLoader,
  withZhChoice,
  zhChoiceOf,
  type DiscoverFilters,
} from "./model";

const LABELS = {
  loaderName: { vanilla: "原版", fabric: "Fabric", quilt: "Quilt", forge: "Forge", neoforge: "NeoForge" },
  platformName: { modrinth: "Modrinth", curseforge: "CurseForge" },
} as const;

/** 可复现的伪随机：同一个种子给出同一串数。 */
function prng(seed: number): () => number {
  let s = seed >>> 0;
  return () => {
    s = (s * 1664525 + 1013904223) >>> 0;
    return s / 0x100000000;
  };
}

describe("分类显示名", () => {
  // Modrinth /v2/tag/category 的响应原样；服务器目录的分类不在发现页的搜索范围里，详情也打不开那类工程
  const tags = JSON.parse(readFileSync(new URL("../../../../crates/petalfall-modplatform/tests/fixtures/modrinth-tag-category.json", import.meta.url), "utf8")) as { name: string; project_type: string; header: string }[];
  const reachable = tags.filter((t) => t.project_type !== "minecraft_java_server");

  it("Mod、整合包、资源包、光影的全部分类都有中文名，表里也没有接口之外的键", () => {
    expect(reachable.map((t) => t.project_type).filter((p, i, all) => all.indexOf(p) === i).sort()).toEqual(["mod", "modpack", "resourcepack", "shader"]);
    expect(reachable.filter((t) => categoryDisplay(t.name) === null).map((t) => `${t.project_type}/${t.name}`)).toEqual([]);
    expect(Object.keys(CATEGORY_NAME).sort()).toEqual([...new Set(reachable.map((t) => t.name))].sort());
  });

  it("显示名不漏英文原文：要么含中文，要么是分辨率这种本身不用翻译的写法", () => {
    expect(Object.entries(CATEGORY_NAME).filter(([, name]) => !/[㐀-鿿]/.test(name) && !/^\d+x$/.test(name))).toEqual([]);
  });

  it("资源详情里见过的分类写成中文，同一个键在各类型下只有一个名字", () => {
    expect(["equipment", "game-mechanics", "entities", "tweaks", "colored-lighting", "bloom", "low"].map(categoryDisplay)).toEqual(["装备", "游戏机制", "实体", "微调", "彩色光照", "泛光", "低负载"]);
    expect(["potato", "screenshot", "8x-", "512x+", "16x"].map(categoryDisplay)).toEqual(["低配友好", "截图向", "8x 及以下", "512x 及以上", "16x"]);
  });

  it("不认识的分类没有显示名：平台新加的键、加载器标签、CurseForge 的英文分类名、对象原型上的名字", () => {
    expect(["brand-new-tag", "datapack", "Technology", "Armor, Tools, and Weapons", "", "constructor", "__proto__"].map(categoryDisplay)).toEqual([null, null, null, null, null, null, null]);
  });

  it("热门分类与详情标签用同一份中文名，每种类型固定 7 枚；地图没有分类可选", () => {
    for (const [kind, list] of Object.entries(HOT_CATEGORIES)) {
      expect(list, kind).toHaveLength(kind === "world" ? 0 : 7);
      for (const c of list) expect(c.label).toBe(categoryDisplay(c.key));
    }
    expect(CATEGORY_GROUPS.world).toEqual([]);
    expect(HOT_CATEGORIES.mod.map((c) => c.label)).toEqual(["优化", "科技", "魔法", "冒险", "装饰", "实用", "世界生成"]);
    expect(HOT_CATEGORIES.modpack.map((c) => c.label)).toEqual(["冒险", "科技", "魔法", "轻量", "任务", "多人", "优化"]);
    expect(HOT_CATEGORIES.resourcepack.map((c) => c.label)).toEqual(["原版风", "简约", "写实", "主题", "界面", "字体", "音效"]);
    expect(HOT_CATEGORIES.shader.map((c) => c.label)).toEqual(["原版风", "写实", "半写实", "卡通", "幻想", "低配友好", "截图向"]);
  });

  it("展开后列出该类型在 Modrinth 上的全部分类，按标签表的分组，一个不多、一个不少；数据包与「全部」沿用 Mod 的", () => {
    const tagsOf = (projectType: string, header?: string) =>
      reachable.filter((t) => t.project_type === projectType && (header === undefined || t.header === header)).map((t) => t.name).sort();
    const keysOf = (kind: keyof typeof CATEGORY_GROUPS, id?: string) =>
      CATEGORY_GROUPS[kind].filter((g) => id === undefined || g.id === id).flatMap((g) => g.categories.map((c) => c.key)).sort();
    for (const kind of ["all", "mod", "datapack"] as const) expect(keysOf(kind)).toEqual(tagsOf("mod"));
    expect(keysOf("modpack")).toEqual(tagsOf("modpack"));
    expect(keysOf("resourcepack", "style")).toEqual(tagsOf("resourcepack", "categories"));
    expect(keysOf("resourcepack", "content")).toEqual(tagsOf("resourcepack", "features"));
    expect(keysOf("resourcepack", "resolution")).toEqual(tagsOf("resourcepack", "resolutions"));
    expect(keysOf("shader", "style")).toEqual(tagsOf("shader", "categories"));
    expect(keysOf("shader", "features")).toEqual(tagsOf("shader", "features"));
    expect(keysOf("shader", "performance")).toEqual(tagsOf("shader", "performance impact"));
    expect(keysOf("resourcepack")).toEqual(tagsOf("resourcepack"));
    expect(keysOf("shader")).toEqual(tagsOf("shader"));
    // 分辨率与性能档按档位排
    expect(CATEGORY_GROUPS.resourcepack[2].categories.map((c) => c.label)).toEqual(["8x 及以下", "16x", "32x", "48x", "64x", "128x", "256x", "512x 及以上"]);
    expect(CATEGORY_GROUPS.shader[2].categories.map((c) => c.label)).toEqual(["低配友好", "低负载", "中负载", "高负载", "截图向"]);
  });

  it("热门分类在展开后排在第一组最前、顺序不变：展开时它们原地不动", () => {
    for (const kind of ["all", "mod", "datapack", "modpack"] as const) {
      expect(CATEGORY_GROUPS[kind][0].categories.slice(0, 7)).toEqual(HOT_CATEGORIES[kind]);
    }
    for (const kind of ["resourcepack", "shader"] as const) {
      const flat = CATEGORY_GROUPS[kind].flatMap((g) => g.categories.map((c) => c.key));
      for (const c of HOT_CATEGORIES[kind]) expect(flat).toContain(c.key);
    }
  });
});

describe("搜索参数", () => {
  it("首页参数：关键词去空白，空白关键词为 null，每页 24 条，游标为 null", () => {
    expect(searchArgsOf(DEFAULT_FILTERS, "  sodium  ", [])).toEqual({
      query: "sodium",
      resourceTypes: [],
      categories: [],
      platform: null,
      loaders: [],
      gameVersions: [],
      sort: "relevance",
      limit: PAGE_SIZE,
      cursor: null,
      zh: "auto",
    });
    expect(searchArgsOf(DEFAULT_FILTERS, "   ", []).query).toBeNull();
    expect(PAGE_SIZE).toBe(24);
  });

  it("类型换成后端资源类型；加载器只对全部、Mod、整合包生效", () => {
    const base: DiscoverFilters = { ...DEFAULT_FILTERS, loader: "forge", gameVersion: "1.20.1", platform: "curseforge", categories: ["vanilla-like"] };
    expect(searchArgsOf({ ...base, kind: "mod" }, "", []).loaders).toEqual(["forge"]);
    expect(searchArgsOf({ ...base, kind: "modpack" }, "", []).resourceTypes).toEqual(["modpack"]);
    const shader = searchArgsOf({ ...base, kind: "shader" }, "", []);
    expect(shader.resourceTypes).toEqual(["shader"]);
    expect(shader.loaders).toEqual([]);
    expect(shader.gameVersions).toEqual(["1.20.1"]);
    expect(shader.platform).toBe("curseforge");
    expect(searchArgsOf({ ...base, kind: "resourcepack" }, "", []).resourceTypes).toEqual(["resource_pack"]);
    expect(searchArgsOf({ ...base, kind: "datapack" }, "", []).resourceTypes).toEqual(["data_pack"]);
  });

  it("地图固定搜 CurseForge、不带加载器；浮层里选过的平台留着，换回别的类型照旧生效", () => {
    const f: DiscoverFilters = { ...DEFAULT_FILTERS, kind: "world", platform: "modrinth", loader: "fabric", gameVersion: "1.21.1" };
    const args = searchArgsOf(f, "", []);
    expect(args).toMatchObject({ resourceTypes: ["world"], platform: "curseforge", loaders: [], gameVersions: ["1.21.1"] });
    expect(searchArgsOf({ ...DEFAULT_FILTERS, kind: "world" }, "", []).platform).toBe("curseforge");
    expect(searchArgsOf({ ...f, kind: "mod" }, "", []).platform).toBe("modrinth");
    expect(resourceKindOf("world")).toBe("world");
  });

  it("展开后列出的每一枚分类单独选中时都能搜：分类键过得了搜索命令的校验，分辨率档 512x+ 也在内", async () => {
    const keys = DISCOVER_KINDS.flatMap((kind) => CATEGORY_GROUPS[kind].flatMap((g) => g.categories.map((c) => ({ kind, key: c.key }))));
    expect(keys).toContainEqual({ kind: "resourcepack", key: "512x+" });
    for (const { kind, key } of keys) {
      const args = searchArgsOf(toggleCategory({ ...DEFAULT_FILTERS, kind }, key), "", []);
      await expect(searchResources(args), `${kind} / ${key}`).resolves.toMatchObject({ errors: [] });
    }
  });

  describe("适配实例时下推实例能跑的全部加载器", () => {
    const neo = summary("整合", { mcVersion: "1.20.1", loader: "neoforge" });
    const neoNew = summary("新整合", { mcVersion: "1.21.1", loader: "neoforge" });
    const quilt = summary("织布", { mcVersion: "1.20.4", loader: "quilt" });
    const candidates = [neo, neoNew, quilt];
    const fitMods = (instance: typeof neo) => withFitInstance({ ...DEFAULT_FILTERS, kind: "mod" }, instance);

    it("自己装的在前、借来的在后：1.20.1 的 NeoForge 带上 Forge，Quilt 带上 Fabric，1.21.1 的 NeoForge 不借", () => {
      expect(searchArgsOf(fitMods(neo), "jei", candidates)).toEqual({
        query: "jei",
        resourceTypes: ["mod"],
        categories: [],
        platform: null,
        loaders: ["neoforge", "forge"],
        gameVersions: ["1.20.1"],
        sort: "relevance",
        limit: PAGE_SIZE,
        cursor: null,
        zh: "auto",
      });
      expect(searchArgsOf(fitMods(quilt), "", candidates).loaders).toEqual(["quilt", "fabric"]);
      expect(searchArgsOf(fitMods(neoNew), "", candidates).loaders).toEqual(["neoforge"]);
      expect(searchArgsOf(withFitInstance(DEFAULT_FILTERS, neo), "", candidates).loaders).toEqual(["neoforge", "forge"]);
    });

    it("整合包导入后按自己声明的加载器新建实例、不装进适配实例：「整合包」下只下推实例自己的那一家，「全部」混着 Mod 照样借", () => {
      const fitPacks = (instance: typeof neo) => withFitInstance({ ...DEFAULT_FILTERS, kind: "modpack" }, instance);
      expect(searchArgsOf(fitPacks(neo), "", candidates)).toMatchObject({ resourceTypes: ["modpack"], loaders: ["neoforge"], gameVersions: ["1.20.1"] });
      expect(searchArgsOf(fitPacks(quilt), "", candidates)).toMatchObject({ resourceTypes: ["modpack"], loaders: ["quilt"], gameVersions: ["1.20.4"] });
      expect(searchArgsOf(fitPacks(neoNew), "", candidates).loaders).toEqual(["neoforge"]);
      // 说明行写的与下推的是同一家
      expect(conditionParts(fitPacks(neo), LABELS)).toEqual(["1.20.1", "NeoForge"]);
      expect(searchArgsOf(withFitInstance(DEFAULT_FILTERS, quilt), "", candidates).loaders).toEqual(["quilt", "fabric"]);
      // 适配不变、只换类型：切回 Mod 或全部借用随之恢复，再切到整合包又只剩自己的那一家
      expect(searchArgsOf(withKind(fitPacks(neo), "mod"), "", candidates).loaders).toEqual(["neoforge", "forge"]);
      expect(searchArgsOf(withKind(fitPacks(quilt), "all"), "", candidates).loaders).toEqual(["quilt", "fabric"]);
      expect(searchArgsOf(withKind(fitMods(neo), "modpack"), "", candidates).loaders).toEqual(["neoforge"]);
    });

    it("资源包、光影、数据包与加载器无关，适配实例时照样不下推加载器", () => {
      for (const kind of ["resourcepack", "shader", "datapack"] as const) {
        const args = searchArgsOf(withFitInstance({ ...DEFAULT_FILTERS, kind }, neo), "", candidates);
        expect([args.loaders, args.gameVersions]).toEqual([[], ["1.20.1"]]);
      }
    });

    it("手动选加载器、没有适配实例时只下推选的那一家，同样是 1.20.1 也不借", () => {
      const manual: DiscoverFilters = { ...DEFAULT_FILTERS, kind: "mod", loader: "neoforge", gameVersion: "1.20.1" };
      expect(searchArgsOf(manual, "", candidates).loaders).toEqual(["neoforge"]);
      expect(searchArgsOf({ ...manual, loader: "quilt" }, "", candidates).loaders).toEqual(["quilt"]);
    });

    it("从适配实例改成手动选加载器或版本、取消适配后，借来的那家不再下推", () => {
      expect(searchArgsOf(withLoader(fitMods(neo), "neoforge"), "", candidates).loaders).toEqual(["neoforge"]);
      expect(searchArgsOf(withGameVersion(fitMods(neo), "1.20.1"), "", candidates).loaders).toEqual(["neoforge"]);
      expect(searchArgsOf(withFitInstance(fitMods(quilt), null), "", candidates).loaders).toEqual(["quilt"]);
      expect(searchArgsOf(resetPopoverFilters(fitMods(neo)), "", candidates).loaders).toEqual([]);
      expect(searchArgsOf(clearFilters(fitMods(neo)), "", candidates).loaders).toEqual([]);
    });

    it("适配实例这一刻不在候选里（刚被删、开始重装）：照筛选里的加载器搜，不借", () => {
      expect(searchArgsOf(fitMods(neo), "", [neoNew, quilt]).loaders).toEqual(["neoforge"]);
      expect(searchArgsOf(fitMods(quilt), "", []).loaders).toEqual(["quilt"]);
    });

    it("同一个 id 的实例换了加载器或游戏版本、与筛选里选中那一刻的对不上：照筛选里的加载器搜，不按实时的实例借", () => {
      // 按实时的实例算分别会是 ["forge"]、["fabric"]、["neoforge", "forge"]
      expect(searchArgsOf(fitMods(neo), "", [summary("整合", { mcVersion: "1.20.1", loader: "forge" })])).toMatchObject({ loaders: ["neoforge"], gameVersions: ["1.20.1"] });
      expect(searchArgsOf(fitMods(quilt), "", [summary("织布", { mcVersion: "1.20.4", loader: "fabric" })])).toMatchObject({ loaders: ["quilt"], gameVersions: ["1.20.4"] });
      expect(searchArgsOf(fitMods(neoNew), "", [summary("新整合", { mcVersion: "1.20.1", loader: "neoforge" })])).toMatchObject({ loaders: ["neoforge"], gameVersions: ["1.21.1"] });
      // 「全部」同理
      expect(searchArgsOf(withFitInstance(DEFAULT_FILTERS, quilt), "", [summary("织布", { mcVersion: "1.20.4", loader: "fabric" })]).loaders).toEqual(["quilt"]);
    });

    it("适配实例还成立：还在候选里，加载器与游戏版本都和选中那一刻一致；原版实例按加载器不限比", () => {
      expect(liveFitInstance(fitMods(neo), candidates)).toBe(neo);
      expect(liveFitInstance(fitMods(quilt), candidates)).toBe(quilt);
      expect(liveFitInstance(fitMods(neo), [summary("整合", { mcVersion: "1.20.1", loader: "forge" })])).toBeNull();
      expect(liveFitInstance(fitMods(neo), [summary("整合", { mcVersion: "1.21.1", loader: "neoforge" })])).toBeNull();
      expect(liveFitInstance(fitMods(neo), [neoNew, quilt])).toBeNull();
      const vanilla = summary("原版", { mcVersion: "1.21", loader: "vanilla" });
      expect(liveFitInstance(fitMods(vanilla), [vanilla])).toBe(vanilla);
      expect(liveFitInstance(fitMods(vanilla), [summary("原版", { mcVersion: "1.21", loader: "fabric" })])).toBeNull();
      expect(liveFitInstance(fitMods(vanilla), [summary("原版", { mcVersion: "1.21.1", loader: "vanilla" })])).toBeNull();
      // 没选适配，手动选的版本与加载器恰好和某个实例一样也不算
      expect(liveFitInstance({ ...DEFAULT_FILTERS, kind: "mod", loader: "neoforge", gameVersion: "1.20.1" }, candidates)).toBeNull();
    });

    it("浮层、说明行与条件数只认实例自己的加载器，借来的不列出、不计数", () => {
      const fit = fitMods(neo);
      expect(fit.loader).toBe("neoforge");
      expect(conditionParts(fit, LABELS)).toEqual(["1.20.1", "NeoForge"]);
      expect(popoverFilterCount(fit)).toBe(2);
      expect(conditionParts(fitMods(quilt), LABELS)).toEqual(["1.20.4", "Quilt"]);
    });
  });

  it("缓存 key 与状态层的 search: 前缀写法一致", () => {
    const args = searchArgsOf(DEFAULT_FILTERS, "iris", []);
    expect(searchKey(args)).toBe(`search:${JSON.stringify(args)}`);
  });
});

describe("筛选状态的变换", () => {
  it("切类型：已选分类不在新类型的分类里就清掉，在的保留并按新类型的先后排", () => {
    const picked = toggleCategory(toggleCategory(toggleCategory(DEFAULT_FILTERS, "food"), "adventure"), "cursed");
    expect(withKind(picked, "modpack").categories).toEqual(["adventure"]);
    expect(withKind(picked, "datapack").categories).toEqual(["adventure", "food", "cursed"]);
    const shader = withKind(picked, "shader");
    expect([shader.kind, shader.categories]).toEqual(["shader", ["cursed"]]);
    expect(withKind(toggleCategory({ ...DEFAULT_FILTERS, kind: "resourcepack" }, "16x"), "shader").categories).toEqual([]);
  });

  it("分类可以选几个、再点一次取消；选的先后不影响结果；不在该类型分类里的直接报错", () => {
    const on = toggleCategory(DEFAULT_FILTERS, "magic");
    expect(on.categories).toEqual(["magic"]);
    expect(toggleCategory(on, "magic").categories).toEqual([]);
    // 按展开后的先后排：先选「存储」再选「科技」与反过来一样
    const two = toggleCategory(toggleCategory(DEFAULT_FILTERS, "storage"), "technology");
    expect(two.categories).toEqual(["technology", "storage"]);
    expect(toggleCategory(toggleCategory(DEFAULT_FILTERS, "technology"), "storage").categories).toEqual(two.categories);
    expect(toggleCategory(two, "technology").categories).toEqual(["storage"]);
    // 热门之外的分类也能选；别的类型才有的分类不行
    expect(toggleCategory({ ...DEFAULT_FILTERS, kind: "resourcepack" }, "64x").categories).toEqual(["64x"]);
    expect(() => toggleCategory(DEFAULT_FILTERS, "fonts")).toThrow(/fonts/);
  });

  it("「清除分类」只清分类，别的条件都不动", () => {
    const busy: DiscoverFilters = { ...DEFAULT_FILTERS, kind: "mod", categories: ["technology", "storage"], gameVersion: "1.20.1", platform: "modrinth" };
    expect(clearCategories(busy)).toEqual({ ...busy, categories: [] });
  });

  it("收起时那一排：热门分类在前，选中却不在热门里的接在后面，按展开后的先后", () => {
    const labels = (kind: Parameters<typeof collapsedCategories>[0], selected: string[]) => collapsedCategories(kind, selected).map((c) => c.label);
    expect(labels("mod", [])).toEqual(["优化", "科技", "魔法", "冒险", "装饰", "实用", "世界生成"]);
    expect(labels("mod", ["technology", "food", "cursed"])).toEqual(["优化", "科技", "魔法", "冒险", "装饰", "实用", "世界生成", "食物", "猎奇"]);
    expect(labels("shader", ["realistic", "shadows", "low"])).toEqual(["原版风", "写实", "半写实", "卡通", "幻想", "低配友好", "截图向", "阴影", "低负载"]);
  });

  it("窄窗口只放前几枚热门分类：排不进来的热门分类选中后也接在后面，不会选了却看不到", () => {
    expect(collapsedCategories("mod", [], 5).map((c) => c.label)).toEqual(["优化", "科技", "魔法", "冒险", "装饰"]);
    expect(collapsedCategories("mod", ["technology", "utility", "food"], 5).map((c) => c.label)).toEqual(["优化", "科技", "魔法", "冒险", "装饰", "实用", "食物"]);
  });

  it("选适配实例带入版本与加载器；原版实例加载器回到不限；认不出版本的实例不能选", () => {
    const fabric = withFitInstance(DEFAULT_FILTERS, summary("生存", { mcVersion: "1.20.4", loader: "quilt" }));
    expect([fabric.fitInstance, fabric.gameVersion, fabric.loader]).toEqual(["生存", "1.20.4", "quilt"]);
    const vanilla = withFitInstance(fabric, summary("原版", { mcVersion: "1.21", loader: "vanilla" }));
    expect([vanilla.fitInstance, vanilla.gameVersion, vanilla.loader]).toEqual(["原版", "1.21", null]);
    expect(() => withFitInstance(DEFAULT_FILTERS, summary("坏", { mcVersion: null }))).toThrow(/坏/);
    expect(withFitInstance(fabric, null).fitInstance).toBeNull();
  });

  it("手动改版本或加载器：适配实例回到不限，其余条件保留", () => {
    const fit = withFitInstance(DEFAULT_FILTERS, summary("生存"));
    const v = withGameVersion(fit, "1.19.2");
    expect([v.fitInstance, v.gameVersion, v.loader]).toEqual([null, "1.19.2", "fabric"]);
    const l = withLoader(fit, "neoforge");
    expect([l.fitInstance, l.gameVersion, l.loader]).toEqual([null, "1.21.1", "neoforge"]);
  });

  it("浮层重置只清浮层三项与适配；清除筛选另外清分类，都不动关键词、类型与排序", () => {
    const busy: DiscoverFilters = {
      ...DEFAULT_FILTERS,
      query: "地图",
      kind: "mod",
      categories: ["utility", "storage"],
      platform: "modrinth",
      gameVersion: "1.21.1",
      loader: "forge",
      sort: "downloads",
      fitInstance: "生存",
    };
    const reset = resetPopoverFilters(busy);
    expect(reset).toEqual({ ...busy, platform: null, gameVersion: null, loader: null, fitInstance: null });
    expect(clearFilters(busy)).toEqual({ ...reset, categories: [] });
    expect(hasConditions({ ...DEFAULT_FILTERS, categories: ["food"] })).toBe(true);
    expect(hasConditions(clearFilters(busy))).toBe(false);
    expect(hasConditions(busy)).toBe(true);
  });

  it("筛选按钮的条件数：资源包类型下加载器不算", () => {
    const f: DiscoverFilters = { ...DEFAULT_FILTERS, platform: "modrinth", gameVersion: "1.21.1", loader: "fabric" };
    expect(popoverFilterCount(f)).toBe(3);
    expect(popoverFilterCount({ ...f, kind: "resourcepack" })).toBe(2);
    expect(popoverFilterCount(DEFAULT_FILTERS)).toBe(0);
  });

  it("地图自带的平台不算条件，结果说明行照样写出 CurseForge", () => {
    const f: DiscoverFilters = { ...DEFAULT_FILTERS, kind: "world", platform: "modrinth", gameVersion: "1.21.1" };
    expect(popoverFilterCount(f)).toBe(1);
    expect(hasConditions({ ...f, gameVersion: null })).toBe(false);
    expect(conditionParts(f, LABELS)).toEqual(["1.21.1", "CurseForge"]);
  });

  it("结果说明行按「版本 · 加载器 · 分类 · 平台」排列，几个分类各占一段", () => {
    const f: DiscoverFilters = { ...DEFAULT_FILTERS, kind: "mod", platform: "curseforge", gameVersion: "1.20.1", loader: "forge", categories: ["technology", "storage"] };
    expect(conditionParts(f, LABELS)).toEqual(["1.20.1", "Forge", "科技", "存储", "CurseForge"]);
    expect(conditionParts({ ...f, kind: "shader", categories: [] }, LABELS)).toEqual(["1.20.1", "CurseForge"]);
    expect(conditionParts(DEFAULT_FILTERS, LABELS)).toEqual([]);
  });
});

describe("中文查询的改选", () => {
  const searching: DiscoverFilters = { ...DEFAULT_FILTERS, query: "优化 ", kind: "mod" };
  const picked = withZhChoice(searching, " 优化 ", "pick:mod:2292");

  it("没改选过按 auto；改选记在生效的关键词（去空白）与类型上，随搜索参数发出", () => {
    expect(searchArgsOf(searching, "优化", []).zh).toBe("auto");
    expect(picked.zh).toEqual({ query: "优化", kind: "mod", choice: "pick:mod:2292" });
    expect(searchArgsOf(picked, "优化 ", []).zh).toBe("pick:mod:2292");
    expect(searchArgsOf(withZhChoice(searching, "优化", "raw"), "优化", []).zh).toBe("raw");
  });

  it("生效的关键词或类型变了回到 auto；分类、平台、版本、加载器、排序、清除筛选都不影响", () => {
    expect(zhChoiceOf(picked, "钠")).toBe("auto");
    expect(zhChoiceOf(withKind(picked, "modpack"), "优化")).toBe("auto");
    expect(zhChoiceOf(withKind(picked, "mod"), "优化")).toBe("pick:mod:2292");
    const filtered = toggleCategory(toggleCategory(picked, "magic"), "storage");
    const busy = withLoader(withGameVersion({ ...filtered, platform: "modrinth", sort: "downloads" }, "1.20.1"), "forge");
    expect(searchArgsOf(busy, "优化", [])).toMatchObject({ categories: ["magic", "storage"], zh: "pick:mod:2292" });
    expect(searchArgsOf(clearFilters(busy), "优化", [])).toMatchObject({ categories: [], zh: "pick:mod:2292" });
  });

  it("只在防抖之后的关键词变了才算：搜索框里还在输入时照旧按改选的搜", () => {
    expect(zhChoiceOf({ ...picked, query: "优化包" }, "优化")).toBe("pick:mod:2292");
  });

  it("改选不再适用时清掉，改回原来的关键词或类型也从 auto 开始；仍适用或没改选过时原样返回同一个对象", () => {
    expect(dropStaleZh(picked, "优化")).toBe(picked);
    expect(dropStaleZh(DEFAULT_FILTERS, "钠")).toBe(DEFAULT_FILTERS);
    const otherQuery = dropStaleZh(picked, "钠");
    expect(otherQuery).toEqual({ ...picked, zh: null });
    expect(zhChoiceOf(otherQuery, "优化")).toBe("auto");
    const otherKind = dropStaleZh(withKind(picked, "all"), "优化");
    expect(otherKind.zh).toBeNull();
    expect(zhChoiceOf(withKind(otherKind, "mod"), "优化")).toBe("auto");
  });

  it("候选对应的选择是 pick:种类:条目号", () => {
    expect(pickChoice({ kind: "mod", mcmod_id: 2021 })).toBe("pick:mod:2021");
    expect(pickChoice({ kind: "modpack", mcmod_id: 365 })).toBe("pick:modpack:365");
  });
});

describe("分页累积", () => {
  it("后到的同一工程丢掉，先来的顺序不变", () => {
    const merged = appendHits([entry("A"), entry("B")], [entry("B"), entry("C"), entry("A", { platform: "curseforge" })]);
    expect(merged.map(hitKey)).toEqual(["modrinth:A", "modrinth:B", "modrinth:C", "curseforge:A"]);
  });

  it("随机页序列：结果没有重复，且每个键第一次出现的位置不变", () => {
    const rand = prng(20261031);
    for (let round = 0; round < 50; round++) {
      let acc: ReturnType<typeof entry>[] = [];
      const firstSeen: string[] = [];
      const pages = 1 + Math.floor(rand() * 6);
      for (let p = 0; p < pages; p++) {
        const size = Math.floor(rand() * 30);
        const page = Array.from({ length: size }, () => entry(`P${Math.floor(rand() * 40)}`, { platform: rand() < 0.5 ? "modrinth" : "curseforge" }));
        for (const e of page) if (!firstSeen.includes(hitKey(e))) firstSeen.push(hitKey(e));
        acc = appendHits(acc, page);
      }
      expect(acc.map(hitKey)).toEqual(firstSeen);
    }
  });

  it("原地踏步：有平台失败、下一页游标与请求的完全相同才算；没失败、到底了、游标动了一点都不算", () => {
    const cursor = {
      modrinth: { offset: 24, exhausted: true, total: 24, absorbed: [] },
      curseforge: { offset: 0, exhausted: false, total: null, absorbed: [] },
    };
    const request = { ...searchArgsOf(DEFAULT_FILTERS, "", []), cursor };
    const failed = [{ platform: "curseforge" as const, code: "mod_platform_failed", message: "503" }];
    expect(stalledPage(request, result([], { errors: failed, next_cursor: structuredClone(cursor) }))).toBe(true);
    expect(stalledPage(request, result([], { next_cursor: structuredClone(cursor) }))).toBe(false);
    expect(stalledPage(request, result([], { errors: failed, next_cursor: null }))).toBe(false);
    expect(stalledPage(request, result([], { errors: failed, next_cursor: { ...cursor, modrinth: { ...cursor.modrinth, offset: 25 } } }))).toBe(false);
    expect(stalledPage(request, result([], { errors: failed, next_cursor: { ...cursor, curseforge: { ...cursor.curseforge, absorbed: ["X"] } } }))).toBe(false);
    // 首页请求不带游标，给回的游标总是新的
    expect(stalledPage(searchArgsOf(DEFAULT_FILTERS, "", []), result([], { errors: failed, next_cursor: cursor }))).toBe(false);
  });
});

describe("平台结果的说明", () => {
  it("只有一个平台失败、另一个照常返回时给出部分失败说明", () => {
    const r = result([entry("A")], { errors: [{ platform: "curseforge", code: "mod_platform_failed", message: "503" }] });
    expect(partialFailure(r)).toEqual({ failed: "curseforge", other: "modrinth", message: "503" });
    expect(allPlatformsFailed(r)).toBe(false);
  });

  it("一个失败、另一个没参与：算全部失败，不算部分失败", () => {
    const r = result([], { errors: [{ platform: "modrinth", code: "mod_platform_failed", message: "超时" }], skipped: [{ platform: "curseforge", reason: "key_missing", categories: [] }] });
    expect(partialFailure(r)).toBeNull();
    expect(allPlatformsFailed(r)).toBe(true);
  });

  it("两个都失败算全部失败；没有错误不算失败", () => {
    const both = result([], { errors: [{ platform: "modrinth", code: "mod_platform_failed", message: "x" }, { platform: "curseforge", code: "mod_platform_failed", message: "y" }] });
    expect(allPlatformsFailed(both)).toBe(true);
    expect(partialFailure(both)).toBeNull();
    expect(allPlatformsFailed(result([]))).toBe(false);
  });

  it("CurseForge 因分类换算不到或缺密钥没参与时说明，换算不到时写出是哪几个分类；用户只选 Modrinth 时不说明", () => {
    const skipped = (platform: "modrinth" | "curseforge", reason: "filtered" | "key_missing" | "category_unmapped", categories: string[] = []) =>
      result([], { skipped: [{ platform, reason, categories }] });
    expect(curseForgeSkipNote(skipped("curseforge", "category_unmapped", ["decoration", "64x"]))).toEqual({ reason: "category_unmapped", names: ["装饰", "64x"], modrinthOnly: true });
    expect(curseForgeSkipNote(skipped("curseforge", "key_missing"))).toEqual({ reason: "key_missing", modrinthOnly: true });
    expect(curseForgeSkipNote(skipped("curseforge", "filtered"))).toBeNull();
    expect(curseForgeSkipNote(skipped("modrinth", "filtered"))).toBeNull();
    // 后端说因分类没参与却没列出分类：契约被破坏，不写一句空的说明
    expect(() => curseForgeSkipNote(skipped("curseforge", "category_unmapped"))).toThrow(/哪几个分类/);
  });

  it("平台只选 CurseForge、它又没参与时 Modrinth 也被跳过：说明只写原因，不写「仅 Modrinth」", () => {
    const onlyCurseForge = (reason: "key_missing" | "category_unmapped", categories: string[] = []) =>
      result([], {
        skipped: [
          { platform: "modrinth", reason: "filtered", categories: [] },
          { platform: "curseforge", reason, categories },
        ],
      });
    const unmapped = curseForgeSkipNote(onlyCurseForge("category_unmapped", ["decoration"]));
    const keyMissing = curseForgeSkipNote(onlyCurseForge("key_missing"));
    expect([unmapped, keyMissing]).toEqual([
      { reason: "category_unmapped", names: ["装饰"], modrinthOnly: false },
      { reason: "key_missing", modrinthOnly: false },
    ]);
    if (unmapped === null || keyMissing === null) throw new Error("CurseForge 没有参与时应当有说明");
    expect([curseForgeSkipText(unmapped), curseForgeSkipText(keyMissing)]).toEqual(["CurseForge 无「装饰」分类", "未配置 CurseForge 密钥"]);
  });
});

describe("已装入实例数", () => {
  const installed = new Map<string, ReadonlySet<string>>([
    ["生存", new Set(["modrinth:A", "curseforge:999"])],
    ["创造", new Set(["curseforge:999"])],
    ["空", new Set<string>()],
  ]);

  it("合并卡的任一来源装在实例里就算一个实例，同一实例不重复计", () => {
    const merged = entry("A", {
      sources: [
        { platform: "modrinth", project_id: "A", slug: null, page_url: null, downloads: 1, follows: 1 },
        { platform: "curseforge", project_id: "999", slug: null, page_url: null, downloads: 1, follows: null },
      ],
    });
    expect(installedCount(merged, installed)).toBe(2);
  });

  it("没有来源列表的单平台卡按自身键计；没装过为 0", () => {
    expect(installedCount(entry("A"), installed)).toBe(1);
    expect(installedCount(entry("Z"), installed)).toBe(0);
    expect(installedCount(entry("A"), new Map())).toBe(0);
  });
});

describe("来自整合包的实例", () => {
  const pack = (platform: "modrinth" | "curseforge" | null, projectId: string | null) => ({ platform, projectId, versionId: null, name: "包", version: null });
  const instances = [
    summary("甲", { modpack: pack("modrinth", "FO") }),
    summary("乙", { modpack: pack("curseforge", "396246") }),
    // 本地文件导入的实例没有平台来源，同名也不算
    summary("丙", { modpack: pack(null, null) }),
    summary("丁"),
    summary("戊", { modpack: pack("curseforge", "FO") }),
  ];

  it("合并卡两个平台的来源都认；平台与工程 id 都对上才算", () => {
    const merged = entry("FO", {
      resource_type: "modpack",
      sources: [
        { platform: "modrinth", project_id: "FO", slug: null, page_url: null, downloads: 1, follows: 1 },
        { platform: "curseforge", project_id: "396246", slug: null, page_url: null, downloads: 1, follows: null },
      ],
    });
    expect(instancesFromPack(projectOrigins(merged), instances).map((i) => i.id)).toEqual(["甲", "乙"]);
  });

  it("单平台卡只认自己；一个都没有时为空", () => {
    expect(projectOrigins(entry("FO", { resource_type: "modpack" }))).toEqual([{ platform: "modrinth", projectId: "FO" }]);
    expect(instancesFromPack(projectOrigins(entry("FO", { resource_type: "modpack" })), instances).map((i) => i.id)).toEqual(["甲"]);
    expect(instancesFromPack(projectOrigins(entry("BMC", { platform: "curseforge", resource_type: "modpack" })), instances)).toEqual([]);
    expect(instancesFromPack([], instances)).toEqual([]);
  });
});

describe("平台时间", () => {
  it("null 与空串是没给，合法 ISO 给出毫秒，解析不了即抛出", () => {
    expect(parsePlatformTime(null)).toBeNull();
    expect(parsePlatformTime("")).toBeNull();
    expect(parsePlatformTime("2026-10-31T00:00:00Z")).toBe(Date.UTC(2026, 9, 31));
    expect(() => parsePlatformTime("昨天")).toThrow(/昨天/);
  });
});

describe("路由参数", () => {
  const instances = [
    summary("生存", { mcVersion: "1.20.1", loader: "forge" }),
    summary("安装中", { status: "installing" }),
    summary("占位", { placeholder: true }),
    summary("无版本", { mcVersion: null }),
  ];

  it("能当适配实例的只有就绪、认得出版本、不是占位项的实例", () => {
    expect(fitCandidates(instances).map((i) => i.id)).toEqual(["生存"]);
  });

  it("进页参数叠到当前筛选上：关键词、类型、适配实例", () => {
    const next = routeFilters({ ...DEFAULT_FILTERS, categories: ["magic", "storage"], sort: "newest" }, { page: "discover", query: "jei", kind: "mod", forInstance: "生存" }, instances);
    expect(next).toEqual({ ...DEFAULT_FILTERS, query: "jei", kind: "mod", categories: ["magic", "storage"], sort: "newest", fitInstance: "生存", gameVersion: "1.20.1", loader: "forge" });
  });

  it("forInstance 指向不能适配的实例时不设适配，其余参数照常生效", () => {
    for (const id of ["安装中", "占位", "无版本", "不存在"]) {
      const next = routeFilters(DEFAULT_FILTERS, { page: "discover", kind: "shader", forInstance: id }, instances);
      expect([next.kind, next.fitInstance, next.gameVersion]).toEqual(["shader", null, null]);
    }
  });

  it("没带参数的路由不改动筛选", () => {
    const current = { ...DEFAULT_FILTERS, query: "地图", kind: "datapack" as const };
    expect(routeFilters(current, { page: "discover" }, instances)).toBe(current);
  });

  it("写回路由只带生效的关键词与类型，空关键词与「全部」不写", () => {
    expect(routeOfFilters("all", "  ")).toEqual({ page: "discover" });
    expect(routeOfFilters("modpack", " 冒险 ")).toEqual({ page: "discover", query: "冒险", kind: "modpack" });
  });

  it("签名区分每个参数，写回的路由与带同样参数的外部路由签名相同", () => {
    const a = routeSignature({ page: "discover", query: "x" });
    expect(routeSignature(routeOfFilters("all", "x"))).toBe(a);
    expect(routeSignature({ page: "discover", query: "x", forInstance: "生存" })).not.toBe(a);
    expect(routeSignature({ page: "discover", query: "x", open: { platform: "modrinth", projectId: "A" } })).not.toBe(a);
    expect(routeSignature({ page: "discover", query: "x", kind: "mod" })).not.toBe(a);
    expect(routeSignature({ page: "discover", query: "x", importFile: "D:\\a.mrpack" })).not.toBe(a);
  });
});
