// @vitest-environment jsdom
import { act, useState } from "react";
import { describe, expect, it } from "vitest";
import { render } from "../../../test/dom";
import { WorldPicker, type WorldPickerItem } from "./WorldPicker";

const MB = 1024 * 1024;
const ITEMS: WorldPickerItem[] = [
  { key: "w1", name: "空岛生存", sizeBytes: 12 * MB, lastPlayed: Date.now() - 2 * 86_400_000 },
  { key: "w2", name: "跑酷地图", sizeBytes: 4 * MB, lastPlayed: null },
];

function Harness({ initial }: { initial: string[] }) {
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set(initial));
  return <WorldPicker items={ITEMS} picked={picked} onChange={setPicked} />;
}

const box = (name: string) => {
  const found = [...document.querySelectorAll<HTMLElement>('[role="checkbox"]')].find((el) => el.getAttribute("aria-label") === name || el.textContent === name);
  if (found === undefined) throw new Error(`没有复选框「${name}」`);
  return found;
};

describe("勾选要带走的存档", () => {
  it("每行写名称、最近游玩与大小，没进过的写尚未进入", () => {
    render(<Harness initial={["w1"]} />);
    const rows = [...document.querySelectorAll("li")].map((li) => li.textContent);
    expect(rows[0]).toContain("空岛生存");
    expect(rows[0]).toContain("最近游玩：2 天前");
    expect(rows[0]).toContain("12.0 MB");
    expect(rows[1]).toContain("尚未进入");
    expect(document.body.textContent).toContain("已勾选 1/2");
  });

  it("全选框按勾选数显示半选；点它在全选与全不选之间切换", () => {
    render(<Harness initial={["w1"]} />);
    expect(box("全选").getAttribute("aria-checked")).toBe("mixed");
    act(() => box("全选").click());
    expect(box("全选").getAttribute("aria-checked")).toBe("true");
    expect(box("选择 跑酷地图").getAttribute("aria-checked")).toBe("true");
    act(() => box("全选").click());
    expect(box("全选").getAttribute("aria-checked")).toBe("false");
    expect(document.body.textContent).toContain("已勾选 0/2");
    act(() => box("选择 跑酷地图").click());
    expect(box("选择 跑酷地图").getAttribute("aria-checked")).toBe("true");
    expect(box("选择 空岛生存").getAttribute("aria-checked")).toBe("false");
  });
});
