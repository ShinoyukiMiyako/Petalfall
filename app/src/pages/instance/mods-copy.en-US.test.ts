// 英文表里按数目换写法的条目：单复数、0 个与名称列表的连接。
import { describe, expect, it } from "vitest";
import { DEPS_COPY, MODS_COPY, SETTINGS_COPY } from "./copy";

describe("单复数", () => {
  it("总数的单位：1 个用单数，0 个、多个与还没读到时用复数", () => {
    expect([1, 0, 3, null].map(MODS_COPY.totalUnit)).toEqual(["mod", "mods", "mods", "mods"]);
  });

  it("前置与 Mod 的个数写进标题", () => {
    expect(DEPS_COPY.missingTitle(1)).toBe("1 missing dependency");
    expect(DEPS_COPY.missingTitle(2)).toBe("2 missing dependencies");
    expect(DEPS_COPY.versionTitle(1)).toBe("1 dependency with the wrong version");
    expect(MODS_COPY.batchRemoveTitle(1)).toBe("Remove 1 mod?");
    expect(SETTINGS_COPY.deleteWorlds(1)).toBe("The instance will be moved to the Recycle Bin along with 1 world.");
    expect(SETTINGS_COPY.deleteWorlds(4)).toBe("The instance will be moved to the Recycle Bin along with 4 worlds.");
  });
});

describe("名称列表", () => {
  it("谓语跟着个数走，多个用 and 连接", () => {
    expect(MODS_COPY.removeDependents(["Sodium Extra"])).toBe("Sodium Extra depends on this mod and may fail to load without it.");
    expect(MODS_COPY.removeDependents(["Iris", "Indium", "Sodium Extra"])).toBe("Iris, Indium, and Sodium Extra depend on this mod and may fail to load without it.");
    expect(DEPS_COPY.disabledRow("fabric-api", ["Iris", "Sodium"], ["Fabric API"])).toBe("Iris and Sodium need fabric-api, but Fabric API is disabled");
  });
});

it("游戏运行中的那句接在删除说明后面，中间空一格", () => {
  expect(SETTINGS_COPY.deleteNoteRunning(SETTINGS_COPY.deleteNoWorlds)).toBe(
    "This instance has no worlds. The instance folder will be moved to the Recycle Bin. The game is running. Stop it first.",
  );
});
