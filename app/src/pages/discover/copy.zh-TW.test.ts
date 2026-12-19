// 繁体界面上按类型挑句子的地方。
import { expect, it } from "vitest";
import { SEARCH_COPY, ZH_COPY } from "./copy";
import { gameVersionSummary } from "./versions";
import { showsZhName } from "./zh-names";

it("繁体界面保留平台原名，中文查询说明用繁体文案并保留候选名", () => {
  expect(showsZhName()).toBe(false);
  expect(ZH_COPY.searchedAs(ZH_COPY.nameWithEn("机械动力", "Create"))).toBe("已用「机械动力（Create）」搜尋");
  expect(ZH_COPY.pick(ZH_COPY.nameWithEn("钠", null))).toBe("用「钠」搜尋");
});

it("空结果的标题按类型各是一句，「全部」读作「資源」", () => {
  expect(SEARCH_COPY.emptyWithQuery("鈉", "mod")).toBe("找不到與「鈉」相關的模組");
  expect(SEARCH_COPY.emptyWithQuery("鈉", "all")).toBe("找不到與「鈉」相關的資源");
  expect(SEARCH_COPY.emptyNoQuery("datapack")).toBe("沒有符合條件的資料包");
  expect(SEARCH_COPY.emptyNoQuery("all")).toBe("沒有符合條件的資源");
});

it("版本行的摘要写总数，用顿号分隔", () => {
  expect(gameVersionSummary(["1.19.2", "1.20.1", "1.20.6", "1.21.1"], null)).toBe("1.19.2、1.20.1、1.20.6 等 4 個");
});
