import { describe, expect, it } from "vitest";
import type { GameVersion } from "../../domain/game-versions";
import { foldersCollide, LEVEL_NAME_MAX, levelNameError, newerWorldsWarning, sharesSaves } from "./world-ops-model";

// 清单从新到旧排
const VERSIONS: GameVersion[] = ["1.21.4", "1.21.1", "1.20.1"].map((id, i) => ({ id, type: "release", releasedAt: 1_700_000_000_000 - i, loaders: [] }));

describe("由更新的版本存过的提醒", () => {
  it("只有一个时点名并写出两个版本，几个时写个数", () => {
    expect(newerWorldsWarning(VERSIONS, [{ name: "空岛", gameVersion: "1.21.4" }], "1.21.1")).toBe("「空岛」由 1.21.4 保存，目标实例为 1.21.1。在较旧的版本中打开可能损坏存档。");
    expect(
      newerWorldsWarning(
        VERSIONS,
        [
          { name: "空岛", gameVersion: "1.21.4" },
          { name: "跑酷", gameVersion: "1.21.1" },
          { name: "旧图", gameVersion: "1.20.1" },
        ],
        "1.20.1",
      ),
    ).toBe("勾选的存档中有 2 个由比 1.20.1 更新的版本保存。在较旧的版本中打开可能损坏存档。");
  });

  it("同版本、更旧的版本、读不出版本或不在清单里的都不提醒", () => {
    expect(newerWorldsWarning(VERSIONS, [{ name: "甲", gameVersion: "1.21.1" }], "1.21.1")).toBeNull();
    expect(newerWorldsWarning(VERSIONS, [{ name: "甲", gameVersion: "1.20.1" }], "1.21.1")).toBeNull();
    expect(newerWorldsWarning(VERSIONS, [{ name: "甲", gameVersion: null }], "1.20.1")).toBeNull();
    expect(newerWorldsWarning(VERSIONS, [{ name: "甲", gameVersion: "25w01a" }], "1.20.1")).toBeNull();
    expect(newerWorldsWarning(VERSIONS, [{ name: "甲", gameVersion: "1.21.4" }], null)).toBeNull();
    expect(newerWorldsWarning([], [{ name: "甲", gameVersion: "1.21.4" }], "1.20.1")).toBeNull();
  });
});

describe("存档名", () => {
  it("空、超长、带控制字符各给一句；128 个码元以内可用", () => {
    expect(levelNameError("")).toBe("请输入存档名称");
    expect(levelNameError("a".repeat(LEVEL_NAME_MAX))).toBeNull();
    expect(levelNameError("a".repeat(LEVEL_NAME_MAX + 1))).toBe("存档名称最多 128 个字符");
    expect(levelNameError("第一行\n第二行")).toBe("存档名称中不能包含换行等控制字符");
    expect(levelNameError("制表\t符")).toBe("存档名称中不能包含换行等控制字符");
    expect(levelNameError("海岛据点 §a彩色")).toBeNull();
  });
});

describe("重名", () => {
  it("与已有存档不分大小写比文件夹名", () => {
    expect(foldersCollide(["New World"], ["new world", "w1"])).toBe(true);
    expect(foldersCollide(["Sky"], ["w1"])).toBe(false);
    expect(foldersCollide([], ["w1"])).toBe(false);
  });

  it("勾选的几个彼此同名（不分大小写）也算，目标里没有存档时同样提", () => {
    expect(foldersCollide(["world", "World"], [])).toBe(true);
    expect(foldersCollide(["world", "Sky"], ["w1"])).toBe(false);
  });
});

describe("共用存档", () => {
  it("两个实例都不隔离才算共用；任一方隔离或读不出隔离结果都不算", () => {
    expect(sharesSaves({ isolated: false }, { isolated: false })).toBe(true);
    expect(sharesSaves({ isolated: false }, { isolated: true })).toBe(false);
    expect(sharesSaves({ isolated: true }, { isolated: false })).toBe(false);
    expect(sharesSaves({ isolated: false }, { isolated: null })).toBe(false);
  });
});
