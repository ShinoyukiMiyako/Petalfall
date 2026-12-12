import { describe, expect, it } from "vitest";
import { COVER_TEXTURES } from "../mc/whitelist";
import { coverLabel, LOADER_NAME, updateChannelLabel } from "./common";

describe("繁体界面的公共叫法", () => {
  it("白名单里的每块封面都有繁体名，按游戏官方的台湾译名；白名单外的 id 抛错", () => {
    const labels = COVER_TEXTURES.map((c) => coverLabel(c.id));
    expect(new Set(labels).size).toBe(16);
    expect(coverLabel("netherrack")).toBe("地獄石");
    expect(coverLabel("grass_block")).toBe("草地");
    expect(() => coverLabel("stone")).toThrow("封面 stone");
  });

  it("后端通道名换成界面上的叫法，dev 是預覽版", () => {
    expect((["dev", "beta", "stable"] as const).map(updateChannelLabel)).toEqual(["預覽版", "測試版", "正式版"]);
  });

  it("加载器名称只有原版要翻，其余是专名", () => {
    expect(LOADER_NAME).toEqual({ vanilla: "原版", fabric: "Fabric", quilt: "Quilt", forge: "Forge", neoforge: "NeoForge" });
  });
});
