// 英文界面上按类型、数量挑句子的地方。
import { expect, it } from "vitest";
import { CARD_COPY, DETAIL_COPY, IMPORT_COPY, INSTALL_COPY, MODPACK_COPY, SEARCH_COPY, ZH_COPY } from "./copy";
import { gameVersionSummary } from "./versions";
import { showsZhName } from "./zh-names";

it("英文界面保留平台原名，中文查询说明仍列出中英文候选名", () => {
  expect(showsZhName()).toBe(false);
  expect(ZH_COPY.searchedAs(ZH_COPY.nameWithEn("机械动力", "Create"))).toBe("Searched for “机械动力 (Create)”");
  expect(ZH_COPY.pick(ZH_COPY.nameWithEn("钠", null))).toBe("Search for “钠”");
});

it("空结果的标题按类型各是一句，「全部」不写成某一类", () => {
  expect(SEARCH_COPY.emptyWithQuery("sodium", "mod")).toBe("No mods found for “sodium”");
  expect(SEARCH_COPY.emptyWithQuery("sodium", "all")).toBe("No results for “sodium”");
  expect(SEARCH_COPY.emptyNoQuery("shader")).toBe("No shader packs match these filters");
  expect(SEARCH_COPY.emptyNoQuery("all")).toBe("Nothing matches these filters");
});

it("数量按单复数写，0 用复数", () => {
  expect(INSTALL_COPY.footSelected(1, 0, null)).toBe("1 instance selected · 0 files to download");
  expect(INSTALL_COPY.footSelected(3, 1, 2048)).toBe("3 instances selected · 1 file to download · About 2.0 KB");
  expect(MODPACK_COPY.footNote("1.21.1", "Fabric", 1)).toBe("1.21.1 · Fabric · 1 mod");
  expect(MODPACK_COPY.duplicate(1, "ATM10")).toBe("There's already 1 instance from this modpack (“ATM10”). Installing again will create a separate new instance.");
  expect(MODPACK_COPY.duplicate(2, "ATM10")).toBe("There are already 2 instances from this modpack, including “ATM10”. Installing again will create a separate new instance.");
  expect(IMPORT_COPY.blockedNotice(1)).toBe("1 file needs to be downloaded manually from the CurseForge website before importing.");
});

it("版本行的摘要写出没列出的还有几个，读屏名与列举都用英文标点", () => {
  expect(gameVersionSummary(["1.19.2", "1.20.1", "1.20.6", "1.21.1", "1.18.2"], null)).toBe("1.19.2, 1.20.1, 1.20.6, and 2 more");
  expect(gameVersionSummary(["1.19.2", "1.21.1"], null)).toBe("1.19.2, 1.21.1");
  expect(DETAIL_COPY.loaderList(["Fabric", "Quilt"])).toBe("Fabric, Quilt");
  expect(CARD_COPY.loaders(["Fabric", "Quilt"])).toBe("Supports Fabric, Quilt");
  expect(CARD_COPY.loadersMore("Fabric", 3)).toBe("Fabric and 2 more");
  expect(INSTALL_COPY.targetLabel("Survival", INSTALL_COPY.verdict.maybe, INSTALL_COPY.viaConnector)).toBe("Survival, Might work, Runs through Sinytra Connector and might not work properly");
});
