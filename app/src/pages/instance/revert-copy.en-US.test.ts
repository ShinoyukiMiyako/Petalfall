import { expect, it } from "vitest";
import { recordedVersion, REVERT_COPY } from "./revert-copy";

it("确认框的几句英文写成一段时句间空一格，加载器没有版本号时只写名字", () => {
  const from = recordedVersion({ mc_version: "1.20.1", loader: "fabric", loader_version: "0.15.0", optifine: null });
  const to = recordedVersion({ mc_version: "1.21", loader: "fabric", loader_version: null, optifine: null });
  expect(REVERT_COPY.paragraph([REVERT_COPY.restore(from, to), REVERT_COPY.modsRolledBack(1), REVERT_COPY.modsReenabled(2)])).toBe(
    "The game version and loader will change from 1.21 · Fabric back to 1.20.1 · Fabric 0.15.0. The update to 1 mod will be rolled back. 2 mods disabled during the upgrade will be enabled again.",
  );
});
