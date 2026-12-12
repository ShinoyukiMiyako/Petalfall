import { expect, it } from "vitest";
import { thirdPartyPlain } from "./third-party-text";

it("繁体界面的纯文字写法：隐藏的换成繁体说法，冒充字样遮去并标明是作者写的名称", () => {
  expect(thirdPartyPlain("aka.ms/x", "version")).toBe("已隱藏可疑內容");
  expect(thirdPartyPlain("已隐藏可疑内容", "project_name")).toBe("已隱藏可疑內容");
  expect(thirdPartyPlain("Mojang Pack", "project_name")).toBe("＊＊＊＊＊＊ Pack（作者寫的名稱）");
});
