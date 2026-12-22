import { describe, expect, it } from "vitest";
import { unreadableHint } from "../../copy/instance-state";
import { LIBRARY_COPY } from "./copy";

describe("修复横幅的正文（英文）", () => {
  it("修得好的列成一句，单复数分开写；后面的修不好的各成一句，句间空一格", () => {
    const lost = "The version JSON is missing.";
    expect(LIBRARY_COPY.repairBody(["RLCraft"], [])).toBe("“RLCraft” is missing game files and can be launched once they're downloaded.");
    expect(
      LIBRARY_COPY.repairBody(
        ["A", "B", "C"],
        [
          { name: "Old 1", reason: lost, exit: "delete" },
          { name: "Broken", reason: "The version JSON is damaged.", exit: "delete" },
          { name: "Old 2", reason: lost, exit: "delete" },
        ],
      ),
    ).toBe(
      "“A”, “B”, and “C” are missing game files and can be launched once they're downloaded. " +
        "“Old 1” and “Old 2” can't be repaired by downloading missing files: The version JSON is missing. " +
        "“Broken” can't be repaired by downloading missing files: The version JSON is damaged.",
    );
  });

  it("读不出来的各说各的原因，怎么恢复只在末尾说一次", () => {
    const line = (name: string, pending: boolean) => ({ name, reason: "Access denied.", exit: "rescan" as const, pending });
    expect(LIBRARY_COPY.repairBody([], [line("A", false), line("B", true), line("C", false)])).toBe(
      `“A” can't be launched for now: Access denied. “C” can't be launched for now: Access denied. ${unreadableHint(false)} ` +
        `“B” can't be launched for now: Access denied. ${unreadableHint(true)}`,
    );
  });
});

describe("按数量与筛选换写法（英文）", () => {
  it("标题与副标题的单复数，含 0 个", () => {
    expect([LIBRARY_COPY.repairTitle(1), LIBRARY_COPY.repairTitle(2)]).toEqual(["1 instance needs repair", "2 instances need repair"]);
    expect(LIBRARY_COPY.unrepairableTitle(1)).toBe("1 instance can't be repaired by downloading missing files");
    expect(LIBRARY_COPY.subtitle(1, 0, null)).toBe("1 instance · 0 pinned · total playtime unavailable");
    expect(LIBRARY_COPY.subtitle(2, null, null)).toBe("2 instances · total playtime unavailable");
  });

  it("没有搜到时带上筛着的加载器", () => {
    expect(LIBRARY_COPY.noMatchQuery("abc", null)).toBe("No instances match “abc”.");
    expect(LIBRARY_COPY.noMatchQuery("abc", "fabric")).toBe("No Fabric instances match “abc”.");
  });
});
