import { describe, expect, it } from "vitest";
import { unreadableHint } from "../../copy/instance-state";
import { LIBRARY_COPY, REPAIR_BODY_COPY } from "./copy";

describe("修复横幅的正文（英文）", () => {
  const { kind, summary, summaryOne, unrepairable, unreadable } = REPAIR_BODY_COPY;

  it("摘要按类写个数，只列一个时改写实例名", () => {
    expect(
      summary([
        { count: 1, kind: kind.repairable },
        { count: 2, kind: kind.lost },
        { count: 3, kind: kind.unreadable },
      ]),
    ).toBe("Missing files: 1 · No valid version JSON: 2 · Unreadable version JSON: 3");
    expect(summaryOne("RLCraft", kind.repairable)).toBe("“RLCraft”: Missing files");
  });

  it("明细：原因补上句号，后面的提示空一格再接", () => {
    expect(unrepairable("The version JSON is missing")).toBe("Can't be repaired by downloading missing files: The version JSON is missing.");
    expect(unreadable("Access denied", unreadableHint(false))).toBe(`Can't be launched for now: Access denied. ${unreadableHint(false)}`);
  });
});

describe("按数量与筛选换写法（英文）", () => {
  it("标题与副标题的单复数，含 0 个", () => {
    expect([LIBRARY_COPY.repairTitle(1), LIBRARY_COPY.repairTitle(2)]).toEqual(["1 instance needs repair", "2 instances need repair"]);
    expect(LIBRARY_COPY.partlyRepairableTitle(4, 1)).toBe("4 instances can't be launched, 1 can be repaired");
    expect(LIBRARY_COPY.unrepairableTitle(1)).toBe("1 instance can't be repaired by downloading missing files");
    expect(LIBRARY_COPY.subtitle(1, 0, null)).toBe("1 instance · 0 pinned · total playtime unavailable");
    expect(LIBRARY_COPY.subtitle(2, null, null)).toBe("2 instances · total playtime unavailable");
  });

  it("没有搜到时带上筛着的加载器", () => {
    expect(LIBRARY_COPY.noMatchQuery("abc", null)).toBe("No instances match “abc”.");
    expect(LIBRARY_COPY.noMatchQuery("abc", "fabric")).toBe("No Fabric instances match “abc”.");
  });
});
