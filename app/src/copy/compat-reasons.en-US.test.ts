import { expect, it } from "vitest";
import { compatReasonText } from "./compat-reasons";

it("落位判定的原因：要的几种加载器任有其一即可，实例装着的几种都列出", () => {
  expect(compatReasonText({ kind: "loader_mismatch", needed: ["fabric"], installed: ["forge"] })).toBe("Requires Fabric, but this instance uses Forge");
  expect(compatReasonText({ kind: "loader_mismatch", needed: ["fabric", "quilt"], installed: ["forge", "neoforge"] })).toBe("Requires Fabric or Quilt, but this instance uses Forge and NeoForge");
  expect(compatReasonText({ kind: "game_version_mismatch", mc_version: "1.20.1" })).toBe("Doesn't support Minecraft 1.20.1");
});
