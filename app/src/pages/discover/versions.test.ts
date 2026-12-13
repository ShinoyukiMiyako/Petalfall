import { describe, expect, it } from "vitest";
import { preselectedLoader, type GameVersion } from "../../domain/game-versions";
import type { ModVersionInfo } from "../../state/queries/discover";
import { modVersion, summary } from "./fixtures";
import { uniqueName } from "./names";
import { fitsAnyInstance, fitsInstance, gameVersionSummary, homeForMod, sortGameVersions } from "./versions";

const RELEASES = ["1.21.1", "1.21", "1.20.6", "1.20.4", "1.20.1", "1.19.2"];

describe("版本行的游戏版本摘要", () => {
  it("在正式版清单里连成一段时写「旧 – 新」，单个版本只写它", () => {
    expect(gameVersionSummary(["1.20.4", "1.21", "1.20.6", "1.21.1"], RELEASES)).toBe("1.20.4 – 1.21.1");
    expect(gameVersionSummary(["1.20.1"], RELEASES)).toBe("1.20.1");
    expect(gameVersionSummary(["1.20.1", "1.20.1"], RELEASES)).toBe("1.20.1");
  });

  it("不连续时按新到旧列前 3 个，超过 3 个写总数", () => {
    expect(gameVersionSummary(["1.19.2", "1.21.1"], RELEASES)).toBe("1.21.1、1.19.2");
    expect(gameVersionSummary(["1.19.2", "1.20.1", "1.20.6", "1.21.1"], RELEASES)).toBe("1.21.1、1.20.6、1.20.1 等 4 个");
  });

  it("含清单外的版本（快照）或清单未到时按平台顺序列出；没有版本为空串", () => {
    expect(gameVersionSummary(["24w14a", "1.21"], RELEASES)).toBe("24w14a、1.21");
    expect(gameVersionSummary(["1.21", "1.20.6"], null)).toBe("1.21、1.20.6");
    expect(gameVersionSummary([], RELEASES)).toBe("");
  });
});

describe("能不能装进实例", () => {
  const fabric = summary("生存", { mcVersion: "1.21.1", loader: "fabric" });
  const vanilla = summary("原版", { mcVersion: "1.21.1", loader: "vanilla" });

  it("Mod 要游戏版本与加载器都对上，平台没标注的维度视为不限", () => {
    expect(fitsInstance(modVersion("a"), fabric, "mod")).toBe(true);
    expect(fitsInstance(modVersion("a", { loaders: ["forge"] }), fabric, "mod")).toBe(false);
    expect(fitsInstance(modVersion("a", { game_versions: ["1.20.1"] }), fabric, "mod")).toBe(false);
    expect(fitsInstance(modVersion("a", { loaders: [], game_versions: [] }), fabric, "mod")).toBe(true);
    expect(fitsInstance(modVersion("a"), vanilla, "mod")).toBe(false);
  });

  it("资源包、光影、数据包只看游戏版本", () => {
    const forgeOnly = modVersion("a", { loaders: ["forge"] });
    expect(fitsInstance(forgeOnly, vanilla, "resource_pack")).toBe(true);
    expect(fitsInstance(forgeOnly, fabric, "shader")).toBe(true);
    expect(fitsInstance(modVersion("a", { game_versions: ["1.19.2"] }), vanilla, "data_pack")).toBe(false);
  });

  it("不是就绪实例或认不出版本的实例一律不算", () => {
    expect(fitsInstance(modVersion("a"), summary("x", { status: "installing" }), "mod")).toBe(false);
    expect(fitsInstance(modVersion("a", { game_versions: [] }), summary("x", { mcVersion: null }), "resource_pack")).toBe(false);
    expect(fitsAnyInstance(modVersion("a", { loaders: ["quilt"] }), [fabric, vanilla], "mod")).toBe(false);
    expect(fitsAnyInstance(modVersion("a", { loaders: ["quilt", "fabric"] }), [vanilla, fabric], "mod")).toBe(true);
    expect(fitsAnyInstance(modVersion("a"), [], "mod")).toBe(false);
  });

  it("只标被借那一家的版本：Quilt 实例收 Fabric 的，1.20.1 的 NeoForge 实例收 Forge 的，别的组合照旧不收", () => {
    const quilt = summary("织布", { mcVersion: "1.21.1", loader: "quilt" });
    const neo = summary("整合", { mcVersion: "1.20.1", loader: "neoforge" });
    const neo1202 = summary("新整合", { mcVersion: "1.20.2", loader: "neoforge" });
    const forge = summary("锻造", { mcVersion: "1.20.1", loader: "forge" });
    const on1201 = (loaders: ModVersionInfo["loaders"]) => modVersion("b", { loaders, game_versions: ["1.20.1"] });

    expect(fitsInstance(modVersion("a", { loaders: ["fabric"] }), quilt, "mod")).toBe(true);
    expect(fitsInstance(modVersion("a", { loaders: ["quilt"] }), quilt, "mod")).toBe(true);
    expect(fitsInstance(modVersion("a", { loaders: ["forge"] }), quilt, "mod")).toBe(false);
    expect(fitsInstance(modVersion("a", { loaders: ["quilt"] }), fabric, "mod")).toBe(false);

    expect(fitsInstance(on1201(["forge"]), neo, "mod")).toBe(true);
    expect(fitsInstance(on1201(["neoforge"]), neo, "mod")).toBe(true);
    expect(fitsInstance(on1201(["fabric"]), neo, "mod")).toBe(false);
    expect(fitsInstance(on1201(["neoforge"]), forge, "mod")).toBe(false);
    expect(fitsInstance(modVersion("b", { loaders: ["forge"], game_versions: ["1.20.2"] }), neo1202, "mod")).toBe(false);
    expect(fitsInstance(modVersion("b", { loaders: ["forge"], game_versions: ["1.21.1"] }), summary("最新", { mcVersion: "1.21.1", loader: "neoforge" }), "mod")).toBe(false);

    expect(fitsAnyInstance(on1201(["forge"]), [neo1202, quilt], "mod")).toBe(false);
    expect(fitsAnyInstance(on1201(["forge"]), [neo1202, neo], "mod")).toBe(true);
  });

  it("整合包导入后按自己声明的加载器新建实例、不装进这个实例：只比实例自己的那一家，不借", () => {
    const quilt = summary("织布", { mcVersion: "1.21.1", loader: "quilt" });
    const neo = summary("整合", { mcVersion: "1.20.1", loader: "neoforge" });
    const pack = (loaders: ModVersionInfo["loaders"]) => modVersion("p", { loaders, game_versions: ["1.20.1", "1.21.1"] });

    expect(fitsInstance(pack(["forge"]), neo, "modpack")).toBe(false);
    expect(fitsInstance(pack(["fabric"]), quilt, "modpack")).toBe(false);
    expect(fitsInstance(pack(["neoforge"]), neo, "modpack")).toBe(true);
    expect(fitsInstance(pack(["quilt"]), quilt, "modpack")).toBe(true);
    expect(fitsInstance(pack(["fabric", "quilt"]), quilt, "modpack")).toBe(true);
    expect(fitsInstance(pack(["fabric"]), fabric, "modpack")).toBe(true);
    expect(fitsInstance(pack(["fabric"]), vanilla, "modpack")).toBe(false);
    expect(fitsInstance(pack([]), neo, "modpack")).toBe(true);
    expect(fitsAnyInstance(pack(["forge"]), [quilt, neo], "modpack")).toBe(false);
    expect(fitsAnyInstance(pack(["fabric"]), [neo, quilt], "modpack")).toBe(false);
    // 同一份版本当 Mod 判照样借
    expect(fitsInstance(pack(["forge"]), neo, "mod")).toBe(true);
    expect(fitsInstance(pack(["fabric"]), quilt, "mod")).toBe(true);
  });
});

describe("装得了这个 Mod 的新实例", () => {
  const game = (id: string, type: GameVersion["type"], loaders: GameVersion["loaders"]): GameVersion => ({ id, type, releasedAt: 0, loaders });
  const ALL: GameVersion["loaders"] = ["fabric", "quilt", "forge", "neoforge"];
  const GAMES = [game("24w14a", "snapshot", ["fabric"]), game("1.21.1", "release", ALL), game("1.20.1", "release", ALL), game("1.12.2", "release", ["forge"])];

  it("Mod 适配玩家正在用的实例的游戏版本时就用它，加载器只列这个版本上的", () => {
    const versions = [modVersion("a", { game_versions: ["1.21.1"], loaders: ["neoforge"] }), modVersion("b", { game_versions: ["1.20.1"], loaders: ["forge", "fabric"] })];
    expect(homeForMod(versions, GAMES, "1.20.1")).toEqual({ mcVersion: "1.20.1", loaders: ["forge", "fabric"] });
  });

  it("不适配时取正式发布的 Mod 版本适配的最新正式版；只有测试版的 Mod 与快照适配时才放宽", () => {
    const versions = [modVersion("a", { game_versions: ["1.21.1"], loaders: ["fabric"], release_channel: "beta" }), modVersion("b", { game_versions: ["1.20.1"], loaders: ["fabric"] })];
    expect(homeForMod(versions, GAMES, "1.19.2")).toEqual({ mcVersion: "1.20.1", loaders: ["fabric"] });
    expect(homeForMod([modVersion("c", { game_versions: ["24w14a"], loaders: ["fabric"], release_channel: "alpha" })], GAMES, null)).toEqual({ mcVersion: "24w14a", loaders: ["fabric"] });
  });

  it("标的加载器在那个游戏版本上装不了、或一个都没标时挑不出", () => {
    expect(homeForMod([modVersion("a", { game_versions: ["1.12.2"], loaders: ["fabric"] })], GAMES, null)).toBeNull();
    expect(homeForMod([modVersion("a", { game_versions: ["1.21.1"], loaders: [] })], GAMES, null)).toBeNull();
  });

  it("预选的加载器：Fabric 在前，NeoForge 排在 Forge 前面，只有 1.20.1 上反过来", () => {
    expect(preselectedLoader(GAMES[1], ["forge", "neoforge"])).toBe("neoforge");
    expect(preselectedLoader(GAMES[2], ["forge", "neoforge"])).toBe("forge");
    expect(preselectedLoader(GAMES[2], ["quilt", "fabric"])).toBe("fabric");
    expect(preselectedLoader(GAMES[3], "any")).toBe("forge");
    expect(preselectedLoader(GAMES[3], ["fabric"])).toBeNull();
  });
});

describe("支持版本的排序", () => {
  it("按清单从新到旧，清单外的保持平台顺序放在后面并去重", () => {
    expect(sortGameVersions(["1.19.2", "24w14a", "1.21", "1.19.2", "1.21.1", "23w01b"], RELEASES)).toEqual(["1.21.1", "1.21", "1.19.2", "24w14a", "23w01b"]);
    expect(sortGameVersions(["1.20.1", "1.21"], null)).toEqual(["1.20.1", "1.21"]);
  });
});

describe("新实例的默认名", () => {
  it("不重名时原样；重名时依次追加序号，比较不分大小写", () => {
    expect(uniqueName("All the Mods", [])).toBe("All the Mods");
    expect(uniqueName("All the Mods", ["all the mods"])).toBe("All the Mods 2");
    expect(uniqueName("ATM", ["ATM", "atm 2", "ATM 3"])).toBe("ATM 4");
  });

  it("随机占用：结果总是不与任何现有名称撞车（不分大小写），且序号取最小可用值", () => {
    let seed = 7;
    const rand = () => {
      seed = (seed * 1103515245 + 12345) % 2147483648;
      return seed / 2147483648;
    };
    for (let round = 0; round < 40; round++) {
      const existing = ["Pack", ...Array.from({ length: Math.floor(rand() * 8) }, () => `pack ${2 + Math.floor(rand() * 8)}`)];
      const name = uniqueName("Pack", existing);
      const taken = new Set(existing.map((e) => e.toLowerCase()));
      expect(taken.has(name.toLowerCase())).toBe(false);
      const n = Number(name.slice("Pack ".length));
      for (let k = 2; k < n; k++) expect(taken.has(`pack ${k}`)).toBe(true);
    }
  });
});
