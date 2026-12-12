import { describe, expect, it } from "vitest";
import { COVER_TEXTURES } from "../mc/whitelist";
import { coverLabel, LOADER_NAME, updateChannelLabel } from "./common";

describe("英文界面的公共叫法", () => {
  it("白名单里的每块封面都有英文名，按游戏官方的写法；白名单外的 id 抛错", () => {
    const labels = COVER_TEXTURES.map((c) => coverLabel(c.id));
    expect(new Set(labels).size).toBe(16);
    expect(coverLabel("cherry_planks")).toBe("Cherry Planks");
    expect(coverLabel("amethyst_block")).toBe("Block of Amethyst");
    expect(() => coverLabel("stone")).toThrow("封面 stone");
  });

  it("后端通道名换成界面上的叫法，dev 是 Preview", () => {
    expect((["dev", "beta", "stable"] as const).map(updateChannelLabel)).toEqual(["Preview", "Beta", "Stable"]);
  });

  it("加载器名称只有原版要翻，其余是专名", () => {
    expect(LOADER_NAME).toEqual({ vanilla: "Vanilla", fabric: "Fabric", quilt: "Quilt", forge: "Forge", neoforge: "NeoForge" });
  });
});
