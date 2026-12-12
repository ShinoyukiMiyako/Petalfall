import { expect, it } from "vitest";
import { starterMissingLines } from "./copy";

it("开局 Mod 的缺项按原因分两行，名字用顿号连接；没有缺项时一行也不出", () => {
  expect(
    starterMissingLines(
      [
        { name: "Sodium", reason: "no_version" },
        { name: "Lithium", reason: "not_found" },
        { name: "FerriteCore", reason: "no_version" },
      ],
      "1.20.1",
    ),
  ).toEqual(["Sodium、FerriteCore 尚未支援 1.20.1，將不會安裝", "在 Modrinth 上找不到 Lithium，將不會安裝"]);
  expect(starterMissingLines([], "1.21.1")).toEqual([]);
});
