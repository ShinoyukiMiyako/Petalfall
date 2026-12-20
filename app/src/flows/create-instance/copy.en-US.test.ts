import { expect, it } from "vitest";
import { CREATE_COPY, starterMissingLines } from "./copy";

const s = CREATE_COPY.confirm.starter;

it("开局 Mod 的缺项按原因分两行，一项用单数、多项用复数，名字用逗号与 and 连接；没有缺项时一行也不出", () => {
  expect(starterMissingLines([{ name: "ModernFix", reason: "no_version" }], "1.21.1")).toEqual(["ModernFix isn't available for 1.21.1 yet and won't be installed"]);
  expect(
    starterMissingLines(
      [
        { name: "Sodium", reason: "no_version" },
        { name: "Lithium", reason: "not_found" },
        { name: "FerriteCore", reason: "no_version" },
        { name: "Krypton", reason: "no_version" },
      ],
      "1.20.1",
    ),
  ).toEqual(["Sodium, FerriteCore, and Krypton aren't available for 1.20.1 yet and won't be installed", "Lithium wasn't found on Modrinth and won't be installed"]);
  expect(starterMissingLines([], "1.21.1")).toEqual([]);
});

it("性能 Mod 的标签：0 项不带括号，1、2 项全写出，3 项及以上写前两个加余下的个数", () => {
  expect(s.performance([])).toBe("Install performance mods");
  expect(s.performance(["Sodium"])).toBe("Install performance mods (Sodium)");
  expect(s.performance(["Sodium", "Lithium"])).toBe("Install performance mods (Sodium and Lithium)");
  expect(s.performance(["Sodium", "Lithium", "FerriteCore", "ModernFix", "Krypton"])).toBe("Install performance mods (Sodium, Lithium, and 3 more)");
});

it("版本行以发布时刻开头，首字母大写", () => {
  const now = Date.UTC(2026, 9, 30, 12);
  expect([30, 72].map((hours) => CREATE_COPY.version.released(now - hours * 3600 * 1000, now))).toEqual(["Yesterday", "3 days ago"]);
});

it("个数与加载器的缺失说明按单复数写", () => {
  expect([0, 1, 12].map(CREATE_COPY.version.count)).toEqual(["0 versions", "1 version", "12 versions"]);
  expect(CREATE_COPY.loader.missing("26.2", ["forge"])).toBe("Forge isn't available for 26.2 yet. To use it, choose a different game version.");
  expect(CREATE_COPY.loader.missing("1.5.2", ["fabric", "quilt"])).toBe("Fabric and Quilt aren't available for 1.5.2 yet. To use them, choose a different game version.");
});
