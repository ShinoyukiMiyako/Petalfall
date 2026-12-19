import { describe, expect, it } from "vitest";
import { groupShotsByDay, screenshotFromDto, shotColumns, shotGridRows, type Screenshot } from "./screenshots";

const KEY = "0123456789abcdef0123456789abcdef01234567";

function shot(name: string, at: Date): Screenshot {
  return screenshotFromDto({ file_name: name, size_bytes: 1, taken_at: at.getTime(), key: KEY, width: 1920, height: 1080 });
}

describe("截图按天分组与网格的行", () => {
  const shots = [
    shot("c.png", new Date(2026, 11, 14, 23, 59)),
    shot("b.png", new Date(2026, 11, 14, 0, 1)),
    shot("a.png", new Date(2026, 11, 13, 23, 58)),
  ];

  it("按本地日期分组，组与组内保持新的在前", () => {
    const days = groupShotsByDay(shots);
    expect(days.map((d) => [new Date(d.day).getDate(), d.shots.map((s) => s.fileName)])).toEqual([
      [14, ["c.png", "b.png"]],
      [13, ["a.png"]],
    ]);
  });

  it("每天一行标题，下面按列数排；first 是这一行第一张在整个列表里的序号", () => {
    const rows = shotGridRows(groupShotsByDay(shots), 1);
    expect(rows.map((r) => (r.kind === "day" ? `day:${r.count}` : `tiles:${r.first}:${r.shots.map((s) => s.fileName).join(",")}`))).toEqual([
      "day:2",
      "tiles:0:c.png",
      "tiles:1:b.png",
      "day:1",
      "tiles:2:a.png",
    ]);
  });

  it("列数按最小格宽算，至少 1 列、至多给定列数，格宽扣掉间距后均分", () => {
    expect(shotColumns(892, 180, 6)).toEqual({ columns: 4, tileWidth: 217 });
    expect(shotColumns(100, 180, 6)).toEqual({ columns: 1, tileWidth: 100 });
    expect(shotColumns(4000, 180, 6).columns).toBe(6);
  });

  it("读不出尺寸的截图没有宽高", () => {
    expect(screenshotFromDto({ file_name: "x.png", size_bytes: 1, taken_at: 0, key: KEY, width: null, height: null }).size).toBeNull();
  });
});
