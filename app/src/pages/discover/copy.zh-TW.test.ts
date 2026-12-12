// 繁体界面上按类型挑句子的地方。
import { expect, it } from "vitest";
import { SEARCH_COPY } from "./copy";
import { gameVersionSummary } from "./versions";

it("空结果的标题按类型各是一句，「全部」读作「資源」", () => {
  expect(SEARCH_COPY.emptyWithQuery("鈉", "mod")).toBe("找不到與「鈉」相關的模組");
  expect(SEARCH_COPY.emptyWithQuery("鈉", "all")).toBe("找不到與「鈉」相關的資源");
  expect(SEARCH_COPY.emptyNoQuery("datapack")).toBe("沒有符合條件的資料包");
  expect(SEARCH_COPY.emptyNoQuery("all")).toBe("沒有符合條件的資源");
});

it("版本行的摘要写总数，用顿号分隔", () => {
  expect(gameVersionSummary(["1.19.2", "1.20.1", "1.20.6", "1.21.1"], null)).toBe("1.19.2、1.20.1、1.20.6 等 4 個");
});
