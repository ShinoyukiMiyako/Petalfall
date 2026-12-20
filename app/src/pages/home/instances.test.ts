import { describe, expect, it } from "vitest";
import {
  HERO_TAG_LIMIT,
  WHEEL_IDLE_MS,
  WHEEL_NOTCH_PX,
  WHEEL_STEP_PX,
  continueTarget,
  createWheelAccumulator,
  heroDeckInstances,
  heroTags,
  latestWorld,
  recencyOf,
  sortByRecency,
  wheelStep,
  worldName,
  wrapDeckIndex,
} from "./instances";
import { summary, world } from "./test-data";

describe("新近度与排序", () => {
  it("玩过按上次游玩，没玩过按创建时刻，两者都没有排最后", () => {
    expect(recencyOf(summary("a", { lastPlayedAt: 50, createdAt: 900 }))).toBe(50);
    expect(recencyOf(summary("b", { createdAt: 900 }))).toBe(900);
    const sorted = sortByRecency([
      summary("未知", { createdAt: null }),
      summary("旧", { lastPlayedAt: 100 }),
      summary("新建", { createdAt: 300 }),
      summary("刚玩", { lastPlayedAt: 500 }),
    ]);
    expect(sorted.map((i) => i.id)).toEqual(["刚玩", "新建", "旧", "未知"]);
  });
});

describe("继续游玩大卡的实例序列与默认目标", () => {
  const list = [
    summary("旧", { lastPlayedAt: 100, createdAt: 50 }),
    summary("近", { lastPlayedAt: 900, createdAt: 200 }),
    summary("刚建未启动", { createdAt: 1500, lastPlayedAt: null }),
  ];

  it("固定以最晚启动过的实例排在首位；启动过的实例排在尚未启动过的新建实例前面", () => {
    expect(heroDeckInstances(list).map((i) => i.id)).toEqual(["近", "旧", "刚建未启动"]);
    expect(continueTarget(list)?.id).toBe("近");
  });

  it("本次运行里新启动的局（尚未退出写盘）立即跃升为榜首", () => {
    const starts = new Map<string, number>([["旧", 2000]]);
    expect(heroDeckInstances(list, starts).map((i) => i.id)).toEqual(["旧", "近", "刚建未启动"]);
    expect(continueTarget(list, starts)?.id).toBe("旧");
  });

  it("所有实例都未启动过时按创建时间倒序兜底；一个实例都没有为 null", () => {
    const unplayed = [summary("先建", { createdAt: 100 }), summary("后建", { createdAt: 400 })];
    expect(heroDeckInstances(unplayed).map((i) => i.id)).toEqual(["后建", "先建"]);
    expect(continueTarget(unplayed)?.id).toBe("后建");
    expect(continueTarget([])).toBeNull();
  });
});

describe("继续游玩大卡的滚轮步进与循环下标", () => {
  it("离散鼠标滚轮（按行模式，或像素模式下单格 >= WHEEL_NOTCH_PX）：每一格立即切一张，连续快速拨动不丢格", () => {
    const acc = createWheelAccumulator();
    expect(wheelStep({ deltaX: 0, deltaY: WHEEL_NOTCH_PX, deltaMode: 0 }, acc, 0)).toBe(1);
    expect(wheelStep({ deltaX: 0, deltaY: 100, deltaMode: 0 }, acc, 20)).toBe(1);
    expect(wheelStep({ deltaX: 0, deltaY: 120, deltaMode: 0 }, acc, 40)).toBe(1);
    expect(wheelStep({ deltaX: 0, deltaY: -100, deltaMode: 0 }, acc, 60)).toBe(-1);
    expect(wheelStep({ deltaX: 0, deltaY: 3, deltaMode: 1 }, acc, 80)).toBe(1);
    expect(wheelStep({ deltaX: 0, deltaY: -1, deltaMode: 1 }, acc, 95)).toBe(-1);
  });

  it("触控板连续滑动：累加满 WHEEL_STEP_PX 切一张并清掉余量，收尾小惯性不误切第二张", () => {
    const acc = createWheelAccumulator();
    const chunk = Math.ceil(WHEEL_STEP_PX / 3);
    expect(wheelStep({ deltaX: 0, deltaY: chunk, deltaMode: 0 }, acc, 0)).toBe(0);
    expect(wheelStep({ deltaX: 0, deltaY: chunk, deltaMode: 0 }, acc, 16)).toBe(0);
    expect(wheelStep({ deltaX: 0, deltaY: chunk, deltaMode: 0 }, acc, 32)).toBe(1);
    // 松手后的惯性尾巴不足阈值，不切第二张
    expect(wheelStep({ deltaX: 0, deltaY: 18, deltaMode: 0 }, acc, 48)).toBe(0);
    expect(wheelStep({ deltaX: 0, deltaY: 12, deltaMode: 0 }, acc, 64)).toBe(0);
  });

  it("反向滑动或停顿超过 WHEEL_IDLE_MS：立即清掉旧方向余量，反向第一轮满阈值即响应", () => {
    const acc = createWheelAccumulator();
    expect(wheelStep({ deltaX: 0, deltaY: 40, deltaMode: 0 }, acc, 0)).toBe(0);
    // 反向滑动不必先抵消之前的 +40
    expect(wheelStep({ deltaX: 0, deltaY: -30, deltaMode: 0 }, acc, 16)).toBe(0);
    expect(wheelStep({ deltaX: 0, deltaY: -30, deltaMode: 0 }, acc, 32)).toBe(-1);

    // 停顿超时后旧余量作废
    expect(wheelStep({ deltaX: 0, deltaY: 40, deltaMode: 0 }, acc, 50)).toBe(0);
    expect(wheelStep({ deltaX: 0, deltaY: 30, deltaMode: 0 }, acc, 50 + WHEEL_IDLE_MS + 10)).toBe(0);
    expect(wheelStep({ deltaX: 0, deltaY: 30, deltaMode: 0 }, acc, 50 + WHEEL_IDLE_MS + 26)).toBe(1);
  });

  it("横向滚轮或双指横滑同样折算成步进；零位移返回 0", () => {
    const acc = createWheelAccumulator();
    expect(wheelStep({ deltaX: 0, deltaY: 0, deltaMode: 0 }, acc, 0)).toBe(0);
    expect(wheelStep({ deltaX: 100, deltaY: 0, deltaMode: 0 }, acc, 10)).toBe(1);
    expect(wheelStep({ deltaX: -100, deltaY: 0, deltaMode: 0 }, acc, 20)).toBe(-1);
  });

  it("循环下标在首尾两端平滑回绕", () => {
    expect(wrapDeckIndex(0, 1, 5)).toBe(1);
    expect(wrapDeckIndex(4, 1, 5)).toBe(0);
    expect(wrapDeckIndex(0, -1, 5)).toBe(4);
    expect(wrapDeckIndex(2, -3, 5)).toBe(4);
    expect(wrapDeckIndex(0, 1, 0)).toBe(0);
  });
});

describe("继续游玩大卡的信息标签", () => {
  const pack = { platform: "modrinth" as const, projectId: "1KVo5zza", versionId: "v6", name: "Fabulously Optimized", version: "6.2.0" };

  it("自建 Mod 实例：版本、加载器、Mod 数", () => {
    expect(heroTags(summary("生存", { loader: "fabric", loaderVersion: "0.16.9", modCount: 78 }))).toEqual([
      { kind: "version", mcVersion: "1.21.1" },
      { kind: "loader" },
      { kind: "mods", count: 78 },
    ]);
  });

  it("整合包实例：版本、加载器、整合包名与版本，四样都有时让出 Mod 数，不超过上限", () => {
    const tags = heroTags(summary("FO", { loader: "fabric", modCount: 92, modpack: pack }));
    expect(tags).toEqual([{ kind: "version", mcVersion: "1.21.1" }, { kind: "loader" }, { kind: "modpack", name: "Fabulously Optimized", version: "6.2.0" }]);
    expect(tags).toHaveLength(HERO_TAG_LIMIT);
  });

  it("版本识别不出时，整合包与 Mod 数都放得下；本地文件导入的整合包可以没有版本号", () => {
    expect(heroTags(summary("坏", { mcVersion: null, modCount: 3, modpack: { ...pack, platform: null, projectId: null, versionId: null, version: null } }))).toEqual([
      { kind: "loader" },
      { kind: "modpack", name: "Fabulously Optimized", version: null },
      { kind: "mods", count: 3 },
    ]);
  });

  it("Mod 数为 0 或数不出来时不挂", () => {
    expect(heroTags(summary("原版", { modCount: 0 }))).toEqual([{ kind: "version", mcVersion: "1.21.1" }, { kind: "loader" }]);
    expect(heroTags(summary("损坏", { modCount: null }))).toEqual([{ kind: "version", mcVersion: "1.21.1" }, { kind: "loader" }]);
  });
});

describe("信息行的存档", () => {
  it("取最后游玩时刻最新的存档", () => {
    const pick = latestWorld([world("一", { last_played: 100 }), world("二", { last_played: 300 }), world("三", { last_played: 200, modified_at: 999 })]);
    expect(pick?.dir_name).toBe("二");
  });

  it("都没有游玩时刻时按目录修改时刻；两者都没有为 null", () => {
    expect(latestWorld([world("一", { modified_at: 5 }), world("二", { modified_at: 9 })])?.dir_name).toBe("二");
    expect(latestWorld([world("一")])).toBeNull();
    expect(latestWorld([])).toBeNull();
  });

  it("显示名读不出时用目录名", () => {
    expect(worldName(world("New World", { name: "海岛据点" }))).toBe("海岛据点");
    expect(worldName(world("New World", { name: null }))).toBe("New World");
  });
});
