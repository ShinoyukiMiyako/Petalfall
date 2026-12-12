import { expect, it } from "vitest";
import { blockDisplayName, type CatalogBlock } from "./catalog";

const furnace: CatalogBlock = {
  id: "furnace",
  top: "block/furnace_top",
  side: "block/furnace_side",
  front: "block/furnace_front",
  topTint: null,
  sideTint: null,
  hue: 0,
  nameEn: "Furnace",
  nameZh: "熔炉",
};

it("英文界面的方块名用英文名；没有英文名时用 id，不显示中文名", () => {
  expect(blockDisplayName(furnace)).toBe("Furnace");
  expect(blockDisplayName({ ...furnace, nameEn: null })).toBe("furnace");
});
