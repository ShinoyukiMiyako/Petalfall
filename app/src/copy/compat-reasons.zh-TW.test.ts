import { expect, it } from "vitest";
import { compatReasonText } from "./compat-reasons";

it("落位判定的原因", () => {
  expect(compatReasonText({ kind: "no_mod_loader" })).toBe("此實例未安裝模組載入器");
  expect(compatReasonText({ kind: "loader_mismatch", needed: ["fabric", "quilt"], installed: ["forge"] })).toBe("需要 Fabric/Quilt，此實例安裝的是 Forge");
});
