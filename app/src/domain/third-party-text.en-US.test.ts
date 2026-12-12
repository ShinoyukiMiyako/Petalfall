import { expect, it } from "vitest";
import { thirdPartyPlain } from "./third-party-text";

it("英文界面的纯文字写法：隐藏的换成英文说法，冒充字样照样遮成「＊」并用半角括号标明是作者写的名称", () => {
  expect(thirdPartyPlain("aka.ms/x", "version")).toBe("Suspicious content hidden");
  expect(thirdPartyPlain("已隐藏可疑内容", "project_name")).toBe("Suspicious content hidden");
  expect(thirdPartyPlain("Mojang Pack", "project_name")).toBe("＊＊＊＊＊＊ Pack (named by the author)");
  expect(thirdPartyPlain("Fabulously Optimized", "project_name")).toBe("Fabulously Optimized");
});
