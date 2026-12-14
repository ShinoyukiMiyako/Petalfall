import { describe, expect, it } from "vitest";
import { javaVersionText, RUNTIME_SKELETON_DEFAULT, RUNTIME_SKELETON_MAX, runtimeSkeletonTiles } from "./java-model";

describe("运行时的版本号", () => {
  it("Java 8 及更早的写成 8u51，与托管 Java 更新一行的写法一致", () => {
    expect(javaVersionText({ major: 8, minor: 0, security: 0, patch: 0, build: 51, raw: "1.8.0_51" })).toBe("8u51");
    expect(javaVersionText({ major: 7, minor: 0, security: 0, patch: 0, build: 80, raw: "1.7.0_80" })).toBe("7u80");
  });

  it("9 起照 java -version 答的原样", () => {
    expect(javaVersionText({ major: 21, minor: 0, security: 13, patch: 1, build: 1, raw: "21.0.13.1" })).toBe("21.0.13.1");
    expect(javaVersionText({ major: 17, minor: 0, security: 8, patch: 0, build: 7, raw: "17.0.8" })).toBe("17.0.8");
  });
});

describe("运行时列表骨架的块数", () => {
  it("本次会话还没扫过：按常见的 2 个画", () => {
    expect(runtimeSkeletonTiles(null)).toBe(2);
    expect(RUNTIME_SKELETON_DEFAULT).toBe(2);
  });

  it("扫过：上次扫到几个画几个，没扫到时只剩「自动选择」", () => {
    expect(runtimeSkeletonTiles(0)).toBe(0);
    expect(runtimeSkeletonTiles(1)).toBe(1);
    expect(runtimeSkeletonTiles(5)).toBe(5);
  });

  it("多于骨架列表的上限时只画到上限，再多的位置留空", () => {
    expect(RUNTIME_SKELETON_MAX).toBe(6);
    expect(runtimeSkeletonTiles(6)).toBe(6);
    expect(runtimeSkeletonTiles(7)).toBe(6);
    expect(runtimeSkeletonTiles(40)).toBe(6);
  });

  it("个数不是非负整数时报错，不悄悄画成别的", () => {
    expect(() => runtimeSkeletonTiles(-1)).toThrow("运行时个数必须是非负整数，收到 -1");
    expect(() => runtimeSkeletonTiles(2.5)).toThrow("运行时个数必须是非负整数，收到 2.5");
  });
});
