import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { mockGameDir } from "./mock/handlers/config";
import { installMod, installResource, projectDetail, searchResources, type SearchArgs } from "./discover";
import { IpcError } from "./errors";
import { listInstanceContent } from "./instances";
import { resetMocks } from "./mock";
import { clearMockEventListeners } from "./mock/events";
import { acquireMockInstance, recordMockPack } from "./mock/handlers/instances";
import { CORE_EVENT, cancelTask, type CoreEvent } from "./tasks";
import { listen } from "./bridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

const base: SearchArgs = {
  query: null,
  resourceTypes: [],
  categories: [],
  platform: null,
  loaders: [],
  gameVersions: [],
  sort: "relevance",
  limit: 20,
  cursor: null,
  zh: "auto",
};

beforeEach(() => {
  vi.clearAllMocks();
  resetMocks();
  clearMockEventListeners();
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("Tauri 里参数键与 Rust 形参一致", () => {
  beforeEach(() => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
  });

  it("搜索、详情、装资源三条命令的参数原样传出", async () => {
    for (let i = 0; i < 3; i++) vi.mocked(tauriInvoke).mockResolvedValueOnce(null);
    await searchResources({ ...base, resourceTypes: ["shader"], categories: ["realistic"], platform: "modrinth" });
    await projectDetail("curseforge", "238222");
    await installResource({
      gameDir: "D:\\Games\\.minecraft",
      taskId: "t-rp",
      versionId: "生存",
      resourceType: "data_pack",
      world: "新的世界",
      platform: "modrinth",
      projectId: "8oi3bsk5",
      fileVersionId: "v1",
    });
    expect(vi.mocked(tauriInvoke).mock.calls).toEqual([
      [
        "search_resources",
        {
          query: null,
          resourceTypes: ["shader"],
          categories: ["realistic"],
          platform: "modrinth",
          loaders: [],
          gameVersions: [],
          sort: "relevance",
          limit: 20,
          cursor: null,
          zh: "auto",
        },
      ],
      ["project_detail", { platform: "curseforge", projectId: "238222" }],
      [
        "install_resource",
        { taskId: "t-rp", gameDir: "D:\\Games\\.minecraft", versionId: "生存", resourceType: "data_pack", world: "新的世界", platform: "modrinth", projectId: "8oi3bsk5", fileVersionId: "v1" },
      ],
    ]);
  });
});

describe("发现 mock", () => {
  it("类型留空即全部可搜类型；合并卡下载量为两个平台之和并列出两个来源", async () => {
    const all = await searchResources(base);
    expect(new Set(all.hits.map((h) => h.resource_type))).toEqual(new Set(["mod", "modpack", "resource_pack", "shader", "data_pack"]));
    expect(all.total).toBe(all.hits.length);
    expect(all.next_cursor).toBeNull();
    const sodium = all.hits.find((h) => h.title === "Sodium");
    expect(sodium?.downloads).toBe(98_000_000 + 41_000_000);
    expect(sodium?.sources.map((s) => s.platform)).toEqual(["modrinth", "curseforge"]);
    expect(sodium?.platform).toBe("modrinth");
  });

  it("按类型、分类、平台与加载器筛选；只搜一个平台时另一个平台记为 filtered", async () => {
    const shaders = await searchResources({ ...base, resourceTypes: ["shader", "resource_pack"] });
    expect(shaders.hits.map((h) => h.title)).toEqual(["Faithful 32x", "Complementary Shaders - Reimagined"]);

    const optimization = await searchResources({ ...base, categories: ["optimization"] });
    expect(optimization.hits.map((h) => h.title)).toEqual(["Sodium", "Lithium", "Fabulously Optimized"]);
    // 几个分类同时满足
    expect((await searchResources({ ...base, categories: ["decoration"] })).hits.map((h) => h.title)).toEqual(["Iris Shaders", "Create"]);
    expect((await searchResources({ ...base, categories: ["decoration", "utility"] })).hits.map((h) => h.title)).toEqual(["Iris Shaders"]);

    // 只搜 CurseForge：合并卡只剩 CurseForge 那一份，卡面与数字都按它算
    const curseforge = await searchResources({ ...base, resourceTypes: ["mod"], platform: "curseforge" });
    expect(curseforge.hits.map((h) => [h.title, h.platform, h.project_id, h.downloads])).toEqual([
      ["Sodium", "curseforge", "394468", 41_000_000],
      ["Fabric API", "curseforge", "306612", 230_000_000],
      ["Just Enough Items", "curseforge", "238222", 380_000_000],
    ]);
    expect(curseforge.hits[0].sources.map((s) => s.platform)).toEqual(["curseforge"]);
    expect(curseforge.skipped).toEqual([{ platform: "modrinth", reason: "filtered", categories: [] }]);

    const forge = await searchResources({ ...base, loaders: ["forge"] });
    expect(forge.hits.map((h) => h.title)).toEqual(["Create", "Just Enough Items", "RLCraft"]);

    const keyword = await searchResources({ ...base, query: "  光影 " });
    expect(keyword.hits.map((h) => h.title)).toEqual(["Iris Shaders", "Complementary Shaders - Reimagined"]);
  });

  it("地图要单独选才搜得到，只发往 CurseForge", async () => {
    const all = await searchResources({ ...base, limit: 50 });
    expect(all.hits.filter((h) => h.resource_type === "world")).toEqual([]);
    const maps = await searchResources({ ...base, resourceTypes: ["world"], platform: null, limit: 50 });
    expect(maps.hits.map((h) => h.title)).toContain("SkyBlock");
    for (const hit of maps.hits) expect(hit.sources.map((s) => s.platform), hit.title).toEqual(["curseforge"]);
    expect(maps.skipped).toEqual([{ platform: "modrinth", reason: "filtered", categories: [] }]);
  });

  it("装地图导入成新存档，出参给文件夹名；再装一次另起一个名字，不覆盖原来的", async () => {
    const map = { gameDir: mockGameDir(), versionId: "樱花生存", resourceType: "world", world: null, platform: "curseforge", projectId: "292331", fileVersionId: "6418803" } as const;
    const before = (await listInstanceContent("樱花生存")).worlds.map((w) => w.dir_name);
    const first = await installResource({ ...map, taskId: "t-map1" });
    const second = await installResource({ ...map, taskId: "t-map2" });
    expect(first).toMatchObject({ resource_type: "world", file_name: "SkyBlock", world: null, replaced: [], active: null });
    expect(second.file_name).not.toBe("SkyBlock");
    const after = (await listInstanceContent("樱花生存")).worlds.map((w) => w.dir_name);
    expect(after.filter((dir) => !before.includes(dir)).sort()).toEqual(["SkyBlock", second.file_name].sort());
  });

  it("选了 CurseForge 没有对应的分类时不搜 CurseForge，记 category_unmapped 并按查询顺序列出这几个键", async () => {
    // 带分类时 CurseForge 只按第一种类型换算：整合包下 optimization 没有对应，lightweight 有
    const modpacks = await searchResources({ ...base, resourceTypes: ["modpack"], categories: ["lightweight", "optimization"] });
    expect(modpacks.skipped).toEqual([{ platform: "curseforge", reason: "category_unmapped", categories: ["optimization"] }]);
    expect(modpacks.hits.map((h) => [h.title, h.downloads, h.sources.map((s) => s.platform)])).toEqual([["Fabulously Optimized", 7_400_000, ["modrinth"]]]);

    // 全部类型时按 Mod 换算：optimization 在 Mod 下有对应，Mod 的合并卡照常带两个平台；CurseForge 只搜 Mod，
    // 整合包的合并卡只剩 Modrinth 那一份
    const all = await searchResources({ ...base, categories: ["optimization"] });
    expect(all.skipped).toEqual([]);
    const optimized = [
      ["Sodium", 98_000_000 + 41_000_000, ["modrinth", "curseforge"]],
      ["Lithium", 45_000_000, ["modrinth"]],
      ["Fabulously Optimized", 7_400_000, ["modrinth"]],
    ];
    expect(all.hits.map((h) => [h.title, h.downloads, h.sources.map((s) => s.platform)])).toEqual(optimized);
    // 显式选了几种类型时同样只按第一种类型搜 CurseForge
    const modFirst = await searchResources({ ...base, resourceTypes: ["mod", "modpack"], categories: ["optimization"] });
    expect(modFirst.hits.map((h) => [h.title, h.downloads, h.sources.map((s) => s.platform)])).toEqual(optimized);
    // 别的类型才有的键在 Mod 下同样换算不到
    expect((await searchResources({ ...base, categories: ["decoration", "utility", "lightweight"] })).skipped).toEqual([
      { platform: "curseforge", reason: "category_unmapped", categories: ["decoration", "lightweight"] },
    ]);

    // 只搜 CurseForge 时 Modrinth 先记 filtered，CurseForge 再按分类跳过：两边都没搜，没有结果
    const onlyCurseForge = await searchResources({ ...base, resourceTypes: ["modpack"], categories: ["optimization"], platform: "curseforge" });
    expect(onlyCurseForge.skipped).toEqual([
      { platform: "modrinth", reason: "filtered", categories: [] },
      { platform: "curseforge", reason: "category_unmapped", categories: ["optimization"] },
    ]);
    expect(onlyCurseForge.hits).toEqual([]);

    // 只搜 Modrinth 时 CurseForge 本来就不参与，只记 filtered
    expect((await searchResources({ ...base, resourceTypes: ["modpack"], categories: ["optimization"], platform: "modrinth" })).skipped).toEqual([
      { platform: "curseforge", reason: "filtered", categories: [] },
    ]);
  });

  it("按下载量降序；翻页游标原样回传直到 null", async () => {
    const first = await searchResources({ ...base, sort: "downloads", limit: 3 });
    const downloads = first.hits.map((h) => h.downloads);
    expect(downloads).toEqual([...downloads].sort((a, b) => b - a));
    expect(first.next_cursor).not.toBeNull();
    const seen = [...first.hits];
    let cursor = first.next_cursor;
    while (cursor !== null) {
      const page = await searchResources({ ...base, sort: "downloads", limit: 3, cursor });
      seen.push(...page.hits);
      cursor = page.next_cursor;
    }
    expect(seen).toHaveLength(first.total);
    expect(new Set(seen.map((h) => h.project_id)).size).toBe(first.total);
  });

  it("非法参数与后端一样整体报 invalid_argument", async () => {
    for (const bad of [
      { ...base, limit: 0 },
      { ...base, limit: 51 },
      { ...base, categories: ["Optimization"] },
      { ...base, categories: ["utility", "a b"] },
      { ...base, gameVersions: [" "] },
      { ...base, resourceTypes: ["save" as never] },
      { ...base, platform: "curse_forge" as never },
      { ...base, sort: "hot" as never },
    ]) {
      const error = await searchResources(bad).catch((e: unknown) => e);
      expect(error, JSON.stringify(bad)).toBeInstanceOf(IpcError);
      expect((error as IpcError).code).toBe("invalid_argument");
    }
    const missing = await searchResources({ ...base, limit: undefined as never }).catch((e: unknown) => e);
    expect(missing).toMatchObject({ code: "unknown" });
  });

  it("详情按平台取各自那份数据；不存在的工程报 mod_platform_failed", async () => {
    const modrinth = await projectDetail("modrinth", "AANobbMI");
    expect(modrinth).toMatchObject({ title: "Sodium", body_format: "markdown", downloads: 98_000_000, distribution_allowed: true });
    const curseforge = await projectDetail("curseforge", "394468");
    expect(curseforge).toMatchObject({ project_id: "394468", body_format: "html", downloads: 41_000_000, follows: null });
    // 最新版本取目录里发布最晚的那个；安装直接用版本视图里的直链建下载任务，mock 也得带上
    expect(modrinth.latest_version).toMatchObject({ version_id: "sodium-121", version_number: "0.6.5", file_name: "AANobbMI-0.6.5.jar" });
    expect(modrinth.latest_version?.download_url).toBe("https://cdn.modrinth.com/data/AANobbMI/versions/sodium-121/AANobbMI-0.6.5.jar");
    expect(curseforge.latest_version?.download_url).toBe("https://edge.forgecdn.net/files/5626/431/394468-0.6.5.jar");
    // 必需前置取最新版本声明的，前置本身也在目录里
    expect(modrinth.dependencies).toEqual([{ platform: "modrinth", project_id: "P7dR8mSH", title: "Fabric API", icon_url: null, author: "modmuss50", latest_version: "0.115.0" }]);
    expect(curseforge.dependencies).toEqual([]);
    const missing = await projectDetail("modrinth", "nope").catch((e: unknown) => e);
    expect(missing).toMatchObject({ code: "mod_platform_failed" });
  });

  it("装同一工程的新版本时换掉旧文件：游戏运行中报 instance_busy、什么都不动，只新增的照常；数据包只换那个存档里的", async () => {
    const id = "1.21.1-Fabric";
    const pack = { gameDir: mockGameDir(), versionId: id, resourceType: "resource_pack" as const, world: null, platform: "modrinth" as const, projectId: "faithful-32x" };
    const data = { ...pack, resourceType: "data_pack" as const, projectId: "8oi3bsk5" };
    const packs = async () => (await listInstanceContent(id)).resource_packs.map((p) => p.file_name);
    await installResource({ ...pack, taskId: "t-old", fileVersionId: "f32-1201" });

    const game = acquireMockInstance(id, "running");
    const refused = await installResource({ ...pack, taskId: "t-busy", fileVersionId: "f32-1211" }).catch((e: unknown) => e);
    expect(refused).toMatchObject({ code: "instance_busy", detail: { id, activity: "running" } });
    expect(await packs()).toEqual(["faithful-32x-1.20.1-r5.zip"]);
    expect(await installResource({ ...data, taskId: "t-dp1", world: "生存", fileVersionId: "tl-243" })).toMatchObject({ replaced: [], active: null });
    game.release();

    expect(await installResource({ ...pack, taskId: "t-new", fileVersionId: "f32-1211" })).toMatchObject({ replaced: ["faithful-32x-1.20.1-r5.zip"], active: false });
    expect(await packs()).toEqual(["faithful-32x-1.21.1-r2.zip"]);
    expect(await installResource({ ...data, taskId: "t-dp2", world: "新的世界", fileVersionId: "tl-254" })).toMatchObject({ replaced: [] });
    expect(await installResource({ ...data, taskId: "t-dp3", world: "生存", fileVersionId: "tl-254" })).toMatchObject({ replaced: ["8oi3bsk5-2.4.3.zip"] });
  });

  it("换下启用着的旧文件时，新文件接着启用、顺序不变", async () => {
    recordMockPack("樱花生存", "resource_pack", "Faithful 33x.zip", 1024, ["Faithful 32x.zip"]);
    recordMockPack("樱花生存", "shader", "ComplementaryReimagined_r5.4.zip", 1024, ["ComplementaryReimagined_r5.3.zip"]);
    const content = await listInstanceContent("樱花生存");
    expect(content.resource_packs.map((p) => p.file_name)).not.toContain("Faithful 32x.zip");
    expect(content.resource_packs.find((p) => p.file_name === "Faithful 33x.zip")?.load_order).toBe(1);
    expect(content.shader_packs.filter((p) => p.active).map((p) => p.file_name)).toEqual(["ComplementaryReimagined_r5.4.zip"]);
  });

  it("资源落进各自目录，数据包进指定存档；事件都带本任务 id", async () => {
    const events: CoreEvent[] = [];
    const off = await listen<CoreEvent>(CORE_EVENT, (e) => events.push(e));
    const shader = await installResource({
      gameDir: mockGameDir(),
      taskId: "t-sh",
      versionId: "1.21.1-Fabric",
      resourceType: "shader",
      world: null,
      platform: "modrinth",
      projectId: "HVnmMxH1",
      fileVersionId: "cr-r53",
    });
    expect(shader).toEqual({
      file_name: "HVnmMxH1-r5.3.zip",
      path: "D:\\Games\\Launcher\\.minecraft\\versions\\1.21.1-Fabric\\shaderpacks\\HVnmMxH1-r5.3.zip",
      platform: "modrinth",
      resource_type: "shader",
      world: null,
      replaced: [],
      active: false,
    });
    const datapack = await installResource({
      gameDir: mockGameDir(),
      taskId: "t-dp",
      versionId: "1.21.1-Fabric",
      resourceType: "data_pack",
      world: "新的世界",
      platform: "modrinth",
      projectId: "8oi3bsk5",
      fileVersionId: "tl-254",
    });
    expect(datapack.path).toBe("D:\\Games\\Launcher\\.minecraft\\versions\\1.21.1-Fabric\\saves\\新的世界\\datapacks\\8oi3bsk5-2.5.4.zip");
    expect(datapack.world).toBe("新的世界");
    const pack = await installResource({
      gameDir: mockGameDir(),
      taskId: "t-rp",
      versionId: "1.21.1-Fabric",
      resourceType: "resource_pack",
      world: null,
      platform: "modrinth",
      projectId: "faithful-32x",
      fileVersionId: "f32-1211",
    });
    // 资源包与光影记进实例内容（实例页的列表看得到）；新装的没在游戏里启用。数据包在存档里，不进这两份列表
    const content = await listInstanceContent("1.21.1-Fabric");
    expect(content.shader_packs.map((p) => [p.file_name, p.size_bytes, p.active])).toEqual([["HVnmMxH1-r5.3.zip", 3_145_728, false]]);
    expect(content.resource_packs.map((p) => [p.file_name, p.size_bytes, p.load_order])).toEqual([[pack.file_name, 8_388_608, null]]);
    off();
    expect(events.length).toBeGreaterThan(0);
    expect(new Set(events.map((e) => e.task_id))).toEqual(new Set(["t-sh", "t-dp", "t-rp"]));
    const last = events.filter((e) => e.kind === "download" && e.task_id === "t-sh").pop();
    expect(last).toMatchObject({ finished: 1, bytes: 3_145_728, total_bytes: 3_145_728 });
  });

  it("安装目标不成立时报对应的码", async () => {
    const args = { taskId: "t", versionId: "1.21.1-Fabric", platform: "modrinth" as const, projectId: "8oi3bsk5", fileVersionId: "v" };
    const noWorld = await installResource({ gameDir: mockGameDir(), ...args, resourceType: "data_pack", world: null }).catch((e: unknown) => e);
    expect(noWorld).toMatchObject({ code: "invalid_argument" });
    const strayWorld = await installResource({ gameDir: mockGameDir(), ...args, resourceType: "shader", world: "生存" }).catch((e: unknown) => e);
    expect(strayWorld).toMatchObject({ code: "invalid_argument" });
    const unknownWorld = await installResource({ gameDir: mockGameDir(), ...args, resourceType: "data_pack", world: "不存在" }).catch((e: unknown) => e);
    expect(unknownWorld).toMatchObject({ code: "world_not_found", detail: { version_id: "1.21.1-Fabric", world: "不存在" } });
    const modpack = await installResource({ gameDir: mockGameDir(), ...args, resourceType: "modpack" as never, world: null }).catch((e: unknown) => e);
    expect(modpack).toMatchObject({ code: "invalid_argument" });
    // Mod 只能经 install_mod：直接下进 mods/ 会绕过卷宗、历史与占用探测。
    const mod = await installResource({ gameDir: mockGameDir(), ...args, resourceType: "mod", world: null }).catch((e: unknown) => e);
    expect(mod).toMatchObject({ code: "invalid_argument" });
    // 实例以实例 mock 为准：不存在与损坏的实例都报未安装。
    const ghost = await installResource({ gameDir: mockGameDir(), ...args, versionId: "ghost", resourceType: "shader", world: null }).catch((e: unknown) => e);
    expect(ghost).toMatchObject({ code: "version_not_installed", detail: { id: "ghost" } });
    const broken = await installMod("t-b", mockGameDir(), "没装完", "modrinth", "AANobbMI", "v").catch((e: unknown) => e);
    expect(broken).toMatchObject({ code: "version_not_installed", detail: { id: "没装完" } });
    // 平台上没有这个版本：与后端解析文件时一样报 mod_version_not_found
    const noVersion = await installResource({ gameDir: mockGameDir(), ...args, resourceType: "data_pack", world: "新的世界", fileVersionId: "nope" }).catch((e: unknown) => e);
    expect(noVersion).toMatchObject({ code: "mod_version_not_found" });
  });

  it("组合任务的一项：install_mod 把调用时给的 step 标在每条事件上，单独调用的事件不带这个键", async () => {
    const events: CoreEvent[] = [];
    const off = await listen<CoreEvent>(CORE_EVENT, (e) => events.push(e));
    // 两项先后共用一个 taskId，第 0 项也照写
    await installMod("t-all", mockGameDir(), "1.21.1-Fabric", "modrinth", "gvQqBUqZ", "lith-0143", 0);
    await installMod("t-all", mockGameDir(), "1.21.1-Fabric", "modrinth", "mOgUt4GM", "mm-11", 1);
    await installMod("t-one", mockGameDir(), "1.21.1-Fabric", "modrinth", "P7dR8mSH", "fapi-0115");
    off();
    const all = events.filter((e) => e.task_id === "t-all");
    const steps = all.map((e) => e.step);
    expect(new Set(steps)).toEqual(new Set([0, 1]));
    expect(steps.indexOf(1)).toBe(steps.lastIndexOf(0) + 1);
    const finished = (step: number) => all.filter((e) => e.kind === "download" && e.step === step).pop();
    expect(finished(0)).toMatchObject({ finished: 1, bytes: 786_432, total_bytes: 786_432 });
    expect(finished(1)).toMatchObject({ finished: 1, bytes: 262_144, total_bytes: 262_144 });
    const single = events.filter((e) => e.task_id === "t-one");
    expect(single.some((e) => e.kind === "download")).toBe(true);
    expect(single.filter((e) => "step" in e)).toEqual([]);
  });

  it("step 不是 u32 时按 Tauri 的参数错误整条拒绝", async () => {
    for (const step of [-1, 1.5, 2 ** 32]) {
      const err = await installMod("t-bad", mockGameDir(), "1.21.1-Fabric", "modrinth", "gvQqBUqZ", "lith-0143", step).catch((e: unknown) => e);
      expect(err).toMatchObject({ code: "unknown", message: "invalid args `step` for command `install_mod`: expected u32" });
    }
    // 边界：u32 的最大值照收
    expect((await installMod("t-max", mockGameDir(), "1.21.1-Fabric", "modrinth", "gvQqBUqZ", "lith-0143", 2 ** 32 - 1)).file_name).toBe("gvQqBUqZ-0.14.3.jar");
  });

  it("下载途中取消以 cancelled 结束，任务随之注销", async () => {
    const args = {
      taskId: "t-cancel",
      gameDir: mockGameDir(),
      versionId: "1.21.1-Fabric",
      resourceType: "resource_pack" as const,
      world: null,
      platform: "modrinth" as const,
      projectId: "faithful-32x",
      fileVersionId: "f32-1211",
    };
    const running = installResource(args).catch((e: unknown) => e);
    expect(await cancelTask("t-cancel")).toBe(true);
    expect(await running).toMatchObject({ code: "cancelled" });
    expect(await cancelTask("t-cancel")).toBe(false);
    expect((await installResource({ ...args, taskId: "t-retry" })).file_name).toBe("faithful-32x-1.21.1-r2.zip");
  });
});
