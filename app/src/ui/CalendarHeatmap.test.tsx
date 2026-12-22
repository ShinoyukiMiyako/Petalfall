// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { MotionConfig } from "framer-motion";
import { act, useState, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import data from "../art/blossom-branch.json";
import type { BloomMode } from "../art/illustrations/BloomStage";
import { stubCanvas, type CanvasStub } from "../art/illustrations/test-canvas";
import { TOOLTIP_TIMING } from "../lib/motion";
import { OverlayProvider, OverlayRoot } from "../shell/overlay";
import { focusByKeyboard, keydown, render as renderBare, stubMatchMedia, waitForFrames, type Rendered } from "../test/dom";
import { addDays, addMonths, CALENDAR_WEEKS, CalendarHeatmap, calendarDayLabel, daysInMonth, heatLevel, shiftMonthKeepDay, weekdayIndex } from "./CalendarHeatmap";
import styles from "./CalendarHeatmap.module.css";
import { resetTooltipState } from "./Tooltip";

/** 日格与图例带悬停提示，要有浮层根才画得出来。 */
function render(ui: ReactNode): Rendered {
  const inOverlay = (children: ReactNode) => (
    <OverlayProvider>
      {children}
      <OverlayRoot />
    </OverlayProvider>
  );
  const rendered = renderBare(inOverlay(ui));
  return { ...rendered, rerender: (next) => rendered.rerender(inOverlay(next)) };
}

let view: Rendered | undefined;
let canvases: CanvasStub;
// 花期图形画在 canvas 上、按设备像素比取格：jsdom 两样都没有
beforeEach(() => {
  // 预热时刻是全站共享的模块状态，前一个用例留下的不能带进来
  resetTooltipState();
  stubMatchMedia(false);
  canvases = stubCanvas();
});
afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.unstubAllGlobals();
});

describe("热力分档", () => {
  it.each([
    [0, 0],
    [0.5, 1],
    [1, 1],
    [59, 1],
    [59.9, 1],
    [60, 2],
    [119, 2],
    [120, 3],
    [199, 3],
    [199.9, 3],
    [200, 4],
    [100_000, 4],
  ])("%s 分钟为第 %i 档", (minutes, level) => {
    expect(heatLevel(minutes)).toBe(level);
  });

  it.each([-1, Number.NaN, Number.POSITIVE_INFINITY])("%s 分钟抛错", (minutes) => {
    expect(() => heatLevel(minutes)).toThrow(/非负有限数/);
  });
});

describe("日期运算", () => {
  it("周一为 0：2026-10-30 是周五，2026-10-01 是周四", () => {
    expect(weekdayIndex("2026-10-30")).toBe(4);
    expect(weekdayIndex("2026-10-01")).toBe(3);
    expect(weekdayIndex("2026-11-01")).toBe(6);
  });

  it("跨月、跨年、闰年", () => {
    expect(addDays("2026-10-31", 1)).toBe("2026-11-01");
    expect(addDays("2026-01-01", -1)).toBe("2025-12-31");
    expect(addDays("2024-02-28", 1)).toBe("2024-02-29");
    expect(addMonths("2026-12", 1)).toBe("2027-01");
    expect(addMonths("2026-01", -1)).toBe("2025-12");
    expect(daysInMonth(2026, 2)).toBe(28);
    expect(daysInMonth(2024, 2)).toBe(29);
  });

  it("翻月保持同一天，没有这一天落到月末", () => {
    expect(shiftMonthKeepDay("2026-03-31", -1)).toBe("2026-02-28");
    expect(shiftMonthKeepDay("2024-03-31", -1)).toBe("2024-02-29");
    expect(shiftMonthKeepDay("2026-10-15", 1)).toBe("2026-11-15");
  });

  it("非法日期键抛错", () => {
    expect(() => addDays("2026-02-30", 1)).toThrow(/不存在的日期/);
    expect(() => addDays("2026/10/01", 1)).toThrow(/YYYY-MM-DD/);
  });

  it("单格名称写日期、星期、时长；没有记录与今天另说明", () => {
    expect(calendarDayLabel("2026-10-30", 135, true)).toBe("10月30日 周五，游玩 2 小时 15 分钟，今天");
    expect(calendarDayLabel("2026-10-29", 0, false)).toBe("10月29日 周四，未游玩");
    expect(calendarDayLabel("2026-10-31", undefined, false)).toBe("10月31日 周六，无记录");
  });
});

const DATA = new Map<string, number>([
  ["2026-10-01", 0],
  ["2026-10-02", 30],
  ["2026-10-03", 90],
  ["2026-10-04", 150],
  ["2026-10-05", 240],
  ["2026-10-29", 45],
  ["2026-10-30", 135],
  ["2026-11-02", 10],
]);

function Harness({ onSelect, onMonthChange, max = "2026-11", mode = "day" }: { onSelect?: (d: string) => void; onMonthChange?: (m: string) => void; max?: string; mode?: BloomMode }) {
  const [month, setMonth] = useState("2026-10");
  const [selected, setSelected] = useState<string | null>("2026-10-30");
  return (
    <CalendarHeatmap
      month={month}
      minutes={DATA}
      today="2026-10-30"
      selected={selected}
      onSelect={(d) => {
        setSelected(d);
        onSelect?.(d);
      }}
      onMonthChange={(m) => {
        setMonth(m);
        onMonthChange?.(m);
      }}
      minMonth="2026-09"
      maxMonth={max}
      mode={mode}
    />
  );
}

const day = (date: string) => {
  const el = document.querySelector<HTMLButtonElement>(`button[data-date="${date}"]`);
  if (!el) throw new Error(`没有 ${date} 这一格`);
  return el;
};

/** 日格里的花期图形；日格自己也带 data-level，querySelector 只在后代里找，拿到的是图形。 */
const bloomOf = (date: string) => day(date).querySelector<HTMLElement>("[data-level]");

describe("CalendarHeatmap", () => {
  it("网格结构：周一开始，2026 年 10 月前空 3 格、占 5 周，第 6 周整行空格补齐", () => {
    view = render(<Harness />);
    const grid = document.querySelector('[role="grid"]') as HTMLElement;
    expect(grid.getAttribute("aria-label")).toBe("2026 年 10 月游玩日历");
    const rowsEl = grid.querySelectorAll('[role="row"]');
    expect(rowsEl).toHaveLength(1 + CALENDAR_WEEKS);
    expect([...rowsEl[0].children].map((c) => c.textContent)).toEqual(["一", "二", "三", "四", "五", "六", "日"]);
    const firstWeek = [...rowsEl[1].children];
    expect(firstWeek.slice(0, 3).every((c) => c.querySelector("button") === null)).toBe(true);
    expect(firstWeek[3].querySelector("button")?.dataset.date).toBe("2026-10-01");
    expect([...rowsEl[6].children].map((c) => c.getAttribute("role"))).toEqual(Array(7).fill("gridcell"));
    expect(rowsEl[6].querySelector("button")).toBeNull();
    expect(grid.querySelectorAll("button[data-date]")).toHaveLength(31);
  });

  it("只占 4 周的二月也画满 6 周：翻月时日历高度不变", () => {
    const base = { minutes: new Map<string, number>(), today: "2021-02-10", selected: null, onSelect: () => undefined, onMonthChange: () => undefined, mode: "day" as const };
    view = render(<CalendarHeatmap {...base} month="2021-02" minMonth="2021-01" maxMonth="2021-03" />);
    const grid = document.querySelector('[role="grid"]') as HTMLElement;
    expect(grid.querySelectorAll('[role="row"]')).toHaveLength(1 + CALENDAR_WEEKS);
    expect(grid.querySelectorAll("button[data-date]")).toHaveLength(28);
    expect(grid.querySelectorAll('[role="gridcell"]')).toHaveLength(CALENDAR_WEEKS * 7);
  });

  it("挂载时日格不另外淡入；翻月后整块日格从透明淡入", () => {
    const onMonthChange = vi.fn();
    view = render(<Harness onMonthChange={onMonthChange} />);
    const weeks = () => document.querySelector<HTMLElement>('[role="rowgroup"]') as HTMLElement;
    expect(weeks().style.opacity).toBe("");
    act(() => day("2026-10-30").focus());
    keydown(day("2026-10-30"), "PageDown");
    expect(onMonthChange).toHaveBeenCalledWith("2026-11");
    expect(weeks().style.opacity).toBe("0");
    expect(document.activeElement).toBe(day("2026-11-30"));
  });

  it("翻月时日格从所去月份的那一侧滑进来：往后翻从右侧，往前翻从左侧；数据到达只淡入不横移；减少动画时翻月也只淡入", async () => {
    const base = { minutes: DATA, today: "2026-10-30", selected: null, onSelect: () => undefined, onMonthChange: () => undefined, minMonth: "2026-09", maxMonth: "2026-11", mode: "day" as const };
    const weeks = () => document.querySelector<HTMLElement>('[role="rowgroup"]') as HTMLElement;
    view = render(<CalendarHeatmap {...base} month="2026-10" />);
    view.rerender(<CalendarHeatmap {...base} month="2026-11" />);
    expect(weeks().style.transform).toBe("translateX(8px)");
    view.rerender(<CalendarHeatmap {...base} month="2026-09" />);
    expect(weeks().style.transform).toBe("translateX(-8px)");
    // 滑到原位，不停在起点
    await waitForFrames(() => expect(weeks().style.transform).toBe("none"));
    view.unmount();

    view = render(<CalendarHeatmap {...base} month="2026-10" minutes={new Map()} />);
    view.rerender(<CalendarHeatmap {...base} month="2026-10" />);
    expect(weeks().style.opacity).toBe("0");
    expect(weeks().style.transform).toBe("");
    view.unmount();

    view = render(
      <MotionConfig reducedMotion="always">
        <CalendarHeatmap {...base} month="2026-10" />
      </MotionConfig>,
    );
    view.rerender(
      <MotionConfig reducedMotion="always">
        <CalendarHeatmap {...base} month="2026-11" />
      </MotionConfig>,
    );
    expect(weeks().style.opacity).toBe("0");
    expect(weeks().style.transform).toBe("");
  });

  it("游玩数据从无到有（加载完成）时日格整块淡入一次，之后数据刷新不再淡入", async () => {
    const base = { today: "2026-10-30", selected: null, onSelect: () => undefined, onMonthChange: () => undefined, month: "2026-10", minMonth: "2026-09", maxMonth: "2026-11", mode: "day" as const };
    view = render(<CalendarHeatmap {...base} minutes={new Map()} />);
    const weeks = () => document.querySelector<HTMLElement>('[role="rowgroup"]') as HTMLElement;
    expect(weeks().style.opacity).toBe("");
    view.rerender(<CalendarHeatmap {...base} minutes={DATA} />);
    expect(weeks().style.opacity).toBe("0");
    expect(day("2026-10-02").dataset.level).toBe("1");
    await waitForFrames(() => expect(weeks().style.opacity).toBe("1"));
    view.rerender(<CalendarHeatmap {...base} minutes={new Map(DATA)} />);
    expect(weeks().style.opacity).toBe("1");
  });

  it("数据到达时键盘停在日格上：日格原地换内容，焦点不掉到 body", () => {
    const base = { today: "2026-10-30", selected: null, onSelect: () => undefined, onMonthChange: () => undefined, month: "2026-10", minMonth: "2026-09", maxMonth: "2026-11", mode: "day" as const };
    view = render(<CalendarHeatmap {...base} minutes={new Map()} />);
    const waiting = day("2026-10-15");
    act(() => waiting.focus());
    view.rerender(<CalendarHeatmap {...base} minutes={DATA} />);
    expect(document.activeElement).toBe(waiting);
    expect(day("2026-10-15")).toBe(waiting);
  });

  it("每格按分钟分档，没有记录的格为 none 且禁用", () => {
    view = render(<Harness />);
    expect(["01", "02", "03", "04", "05", "06"].map((d) => day(`2026-10-${d}`).dataset.level)).toEqual(["0", "1", "2", "3", "4", "none"]);
    expect(day("2026-10-06").getAttribute("aria-disabled")).toBe("true");
    expect(day("2026-10-02").hasAttribute("aria-disabled")).toBe(false);
  });

  it("有游玩的日子按档位放一枚花期图形，格宽 2 下四档的盒子都是 18 x 20；没玩与无记录的日子只留数字", () => {
    view = render(<Harness />);
    const shown = ["02", "03", "04", "05"].map((d) => {
      const bloom = bloomOf(`2026-10-${d}`);
      if (bloom === null) throw new Error(`10 月 ${d} 日没有花期图形`);
      return [bloom.dataset.level, bloom.style.width, bloom.style.height, bloom.getAttribute("aria-hidden")];
    });
    expect(shown).toEqual([
      ["1", "18px", "20px", "true"],
      ["2", "18px", "20px", "true"],
      ["3", "18px", "20px", "true"],
      ["4", "18px", "20px", "true"],
    ]);
    expect(day("2026-10-02").querySelectorAll("[data-level]")).toHaveLength(1);
    expect(bloomOf("2026-10-01")).toBeNull();
    expect(bloomOf("2026-10-06")).toBeNull();
    expect(day("2026-10-01").children).toHaveLength(0);
    expect(["01", "02", "05", "06"].map((d) => day(`2026-10-${d}`).textContent)).toEqual(["1", "2", "5", "6"]);
  });

  it("花期图形的档位跟着分钟分档走：分档边界上的分钟与随机分钟", () => {
    const edges: [number, string | undefined][] = [
      [0, undefined],
      [0.5, "1"],
      [59.9, "1"],
      [60, "2"],
      [119, "2"],
      [120, "3"],
      [199.9, "3"],
      [200, "4"],
      [100_000, "4"],
    ];
    const random = Array.from({ length: 20 }, () => Math.floor(Math.random() * 400));
    const all = [...edges.map(([m]) => m), ...random];
    const dateOf = (i: number) => `2026-10-${String(i + 1).padStart(2, "0")}`;
    const minutes = new Map(all.map((m, i) => [dateOf(i), m]));
    view = render(<CalendarHeatmap month="2026-10" minutes={minutes} today="2026-10-30" selected={null} onSelect={() => undefined} onMonthChange={() => undefined} minMonth="2026-10" maxMonth="2026-10" mode="day" />);
    edges.forEach(([m, level], i) => expect(bloomOf(dateOf(i))?.dataset.level, `${m} 分钟`).toBe(level));
    random.forEach((m, k) => {
      const level = heatLevel(m);
      expect(bloomOf(dateOf(edges.length + k))?.dataset.level, `${m} 分钟`).toBe(level === 0 ? undefined : String(level));
    });
  });

  it("图例是「少」、依次 1 到 4 档的花期图形、「多」，图形与日格里的同一尺寸", () => {
    view = render(<Harness />);
    const legend = document.querySelector<HTMLElement>(`.${styles.legend}`);
    if (legend === null) throw new Error("没有图例");
    const items = [...legend.children].map((el) => {
      const bloom = el.querySelector<HTMLElement>("[data-level]");
      return bloom === null ? el.textContent : `${bloom.dataset.level}:${bloom.style.width}x${bloom.style.height}`;
    });
    expect(items).toEqual(["少", "1:18pxx20px", "2:18pxx20px", "3:18pxx20px", "4:18pxx20px", "多"]);
    expect(legend.querySelectorAll('[data-level][aria-hidden="true"]')).toHaveLength(4);
    expect(legend.textContent).toBe("少多");
  });

  describe("悬停提示", () => {
    beforeEach(() => {
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
    });
    afterEach(() => {
      vi.useRealTimers();
    });

    /** 这个元素此刻关联着的气泡；上一个气泡可能还在淡出，不能直接取页面上的第一个。 */
    const bubbleOf = (el: Element) => {
      const id = el.getAttribute("aria-describedby");
      return id === null ? null : document.getElementById(id);
    };
    /** 悬停到这个元素上，等过出现的延迟，读出气泡里的字，再移开。 */
    const tipOf = (el: Element) => {
      act(() => {
        el.dispatchEvent(new PointerEvent("pointerover", { bubbles: true }));
      });
      act(() => {
        vi.advanceTimersByTime(TOOLTIP_TIMING.delay);
      });
      const shown = bubbleOf(el)?.textContent;
      act(() => {
        el.dispatchEvent(new PointerEvent("pointerout", { bubbles: true, relatedTarget: document.body }));
      });
      return shown;
    };

    it("日格写日期与时长，没玩与没有记录的日子分别写明；键盘停在日格上立即显示", () => {
      view = render(<Harness />);
      expect(tipOf(day("2026-10-05"))).toBe("10月5日 周一，游玩 4 小时");
      expect(tipOf(day("2026-10-01"))).toBe("10月1日 周四，未游玩");
      expect(tipOf(day("2026-10-06"))).toBe("10月6日 周二，无记录");
      focusByKeyboard(day("2026-10-30"));
      expect(bubbleOf(day("2026-10-30"))?.textContent).toBe("10月30日 周五，游玩 2 小时 15 分钟，今天");
    });

    it("游玩数据还没到时日格不提示，不把没读完说成「无记录」", () => {
      const base = { today: "2026-10-30", selected: null, onSelect: () => undefined, onMonthChange: () => undefined, month: "2026-10", minMonth: "2026-10", maxMonth: "2026-10", mode: "day" as const };
      view = render(<CalendarHeatmap {...base} minutes={new Map()} />);
      expect(tipOf(day("2026-10-05"))).toBeUndefined();
      view.rerender(<CalendarHeatmap {...base} minutes={DATA} />);
      expect(tipOf(day("2026-10-05"))).toBe("10月5日 周一，游玩 4 小时");
    });

    it("图例每一档写出时长范围，读屏名相同，范围的端点与分档一致", () => {
      view = render(<Harness />);
      const levels = [...document.querySelectorAll<HTMLElement>(`.${styles.legendLevel}`)];
      const ranges = ["不到 1 小时", "1 小时至 2 小时", "2 小时至 3 小时 20 分钟", "3 小时 20 分钟以上"];
      expect(levels.map((el) => el.getAttribute("aria-label"))).toEqual(ranges);
      expect(levels.map(tipOf)).toEqual(ranges);
      expect([59, 60, 119, 120, 199, 200].map(heatLevel)).toEqual([1, 2, 2, 3, 3, 4]);
    });

    it("气泡不接指针：盖住上一行的格子时，指针与点击照样落到那一格", () => {
      view = render(<Harness />);
      focusByKeyboard(day("2026-10-30"));
      expect(bubbleOf(day("2026-10-30"))?.dataset.passThrough).toBe("true");
      const tooltipCss = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "Tooltip.module.css"), "utf8");
      expect(tooltipCss).toMatch(/\.bubble\[data-pass-through\] \{\s*pointer-events: none;\s*\}/);
    });
  });

  it("日格与图例里的花期图形都按传入的明暗画；换成夜樱时每一枚原地换一张位图重贴，节点不换", () => {
    view = render(<Harness mode="day" />);
    // 只有花期图形带 data-mode：10 月有 6 天玩过（2 到 5 日、29 日、30 日），加图例 4 枚
    const stages = () => [...document.querySelectorAll<HTMLElement>("[data-mode]")];
    const before = stages();
    expect(before.map((el) => el.dataset.mode)).toEqual(Array(10).fill("day"));
    const sourceOf = (stage: HTMLElement) => canvases.draws.filter((d) => d.canvas === stage.querySelector("canvas")).at(-1)?.source;
    const daySources = before.map(sourceOf);
    expect(daySources.every((source) => source !== undefined)).toBe(true);
    const drawn = canvases.draws.length;

    view.rerender(<Harness mode="night" />);
    const after = stages();
    expect(after.map((el) => el.dataset.mode)).toEqual(Array(10).fill("night"));
    expect(after.every((el, i) => el === before[i])).toBe(true);
    expect(canvases.draws.length - drawn).toBe(10);
    after.forEach((stage, i) => expect(sourceOf(stage), `第 ${i + 1} 枚`).not.toBe(daySources[i]));
  });

  it("今天与选中的格子照样放花期图形，今天的标记与选中状态都还在，换选别的日子后跟着走", () => {
    view = render(<Harness />);
    const today = day("2026-10-30");
    expect(bloomOf("2026-10-30")?.dataset.level).toBe("3");
    expect(today.dataset.today).toBe("true");
    expect(today.dataset.selected).toBe("true");
    expect(today.getAttribute("aria-current")).toBe("date");
    expect(today.getAttribute("aria-label")).toBe("10月30日 周五，游玩 2 小时 15 分钟，今天");
    act(() => day("2026-10-05").click());
    expect(day("2026-10-05").dataset.selected).toBe("true");
    expect(day("2026-10-05").closest('[role="gridcell"]')?.getAttribute("aria-selected")).toBe("true");
    expect(bloomOf("2026-10-05")?.dataset.level).toBe("4");
    expect(today.dataset.selected).toBeUndefined();
    expect(today.dataset.today).toBe("true");
    expect(bloomOf("2026-10-30")?.dataset.level).toBe("3");
  });

  it("今天与选中：aria-current、aria-selected，Tab 停在选中格", () => {
    view = render(<Harness />);
    expect(day("2026-10-30").getAttribute("aria-current")).toBe("date");
    expect(day("2026-10-30").dataset.today).toBe("true");
    expect(day("2026-10-30").closest('[role="gridcell"]')?.getAttribute("aria-selected")).toBe("true");
    expect(day("2026-10-29").closest('[role="gridcell"]')?.getAttribute("aria-selected")).toBe("false");
    expect([...document.querySelectorAll<HTMLButtonElement>("button[data-date]")].filter((b) => b.tabIndex === 0).map((b) => b.dataset.date)).toEqual(["2026-10-30"]);
  });

  it("点有记录的格选中它；没有记录的格点击无效", () => {
    const onSelect = vi.fn();
    view = render(<Harness onSelect={onSelect} />);
    act(() => day("2026-10-31").click());
    expect(onSelect).not.toHaveBeenCalled();
    act(() => day("2026-10-03").click());
    expect(onSelect).toHaveBeenCalledWith("2026-10-03");
    expect(day("2026-10-03").dataset.selected).toBe("true");
  });

  it("方向键按天与按周移动，Home / End 到本周首尾但不越出当月", () => {
    view = render(<Harness />);
    act(() => day("2026-10-30").focus());
    keydown(day("2026-10-30"), "ArrowLeft");
    expect(document.activeElement).toBe(day("2026-10-29"));
    keydown(day("2026-10-29"), "ArrowUp");
    expect(document.activeElement).toBe(day("2026-10-22"));
    keydown(day("2026-10-22"), "Home");
    expect(document.activeElement).toBe(day("2026-10-19"));
    keydown(day("2026-10-19"), "End");
    expect(document.activeElement).toBe(day("2026-10-25"));
    act(() => day("2026-10-02").focus());
    keydown(day("2026-10-02"), "Home");
    expect(document.activeElement).toBe(day("2026-10-01"));
    expect(day("2026-10-01").tabIndex).toBe(0);
  });

  it("越过月界请求翻月，并在新月份里聚焦目标日", () => {
    const onMonthChange = vi.fn();
    view = render(<Harness onMonthChange={onMonthChange} />);
    act(() => day("2026-10-31").focus());
    const event = keydown(day("2026-10-31"), "ArrowRight");
    expect(event.defaultPrevented).toBe(true);
    expect(onMonthChange).toHaveBeenCalledWith("2026-11");
    expect(document.querySelector('[role="grid"]')?.getAttribute("aria-label")).toBe("2026 年 11 月游玩日历");
    expect(document.activeElement).toBe(day("2026-11-01"));
    keydown(day("2026-11-01"), "PageUp");
    expect(onMonthChange).toHaveBeenLastCalledWith("2026-10");
    expect(document.activeElement).toBe(day("2026-10-01"));
  });

  it("到了可翻范围的边界就不再翻", () => {
    const onMonthChange = vi.fn();
    view = render(<Harness onMonthChange={onMonthChange} max="2026-10" />);
    act(() => day("2026-10-30").focus());
    keydown(day("2026-10-30"), "PageDown");
    keydown(day("2026-10-30"), "ArrowDown");
    expect(onMonthChange).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(day("2026-10-30"));
  });

  it("月份超出范围、范围颠倒、数据里有非法值都抛错", () => {
    const base = { minutes: new Map<string, number>(), today: "2026-10-30", selected: null, onSelect: () => undefined, onMonthChange: () => undefined, mode: "day" as const };
    expect(() => render(<CalendarHeatmap {...base} month="2026-12" minMonth="2026-01" maxMonth="2026-10" />)).toThrow(/不在/);
    expect(() => render(<CalendarHeatmap {...base} month="2026-10" minMonth="2026-11" maxMonth="2026-10" />)).toThrow(/颠倒/);
    expect(() => render(<CalendarHeatmap {...base} minutes={new Map([["2026-10-01", -5]])} month="2026-10" minMonth="2026-01" maxMonth="2026-10" />)).toThrow(/非负/);
  });
});

describe("CalendarHeatmap 样式", () => {
  const strip = (text: string) => text.replace(/\r\n/g, "\n").replace(/\/\*[\s\S]*?\*\//g, "");
  const css = strip(readFileSync(join(dirname(fileURLToPath(import.meta.url)), "CalendarHeatmap.module.css"), "utf8"));
  const rule = (selector: string) => {
    const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    // 换行前是逗号的是组合选择器的后半截，不当成独立的规则
    const match = new RegExp(`(?<!,)(?:^|\\n)${escaped} \\{([^}]*)\\}`).exec(css);
    if (match === null) throw new Error(`没有 ${selector} 规则`);
    return match[1];
  };

  it("可点的日格按下在悬停放大上收一档；减少动画时不缩放、降不透明度", () => {
    expect(rule('.day:hover:not([data-level="none"])')).toMatch(/scale: 1\.1;/);
    expect(rule('.day:active:not([data-level="none"])')).toMatch(/scale: 1\.03;/);
    expect(rule(':global([data-sk-reduced]) .day:active:not([data-level="none"])')).toMatch(/scale: none;\s*opacity: 0\.85;/);
  });

  it("日格不做颜色过渡：主题切换一帧换完", () => {
    expect(/transition: ([^;]+);/.exec(rule(".day"))?.[1]).toBe("scale var(--sk-spring-tap-dur) var(--sk-spring-tap)");
  });

  const decl = (body: string, property: string) => {
    const m = new RegExp(`(?:^|;|\\s)${property}\\s*:\\s*([^;]+)`).exec(body);
    if (m === null) throw new Error(`没有声明 ${property}`);
    return m[1].trim();
  };

  it("选中环画在常驻的 ::before 叠层上、只过渡透明度：日格自己选中时不加阴影与描边，无记录格的内描边也不被盖掉", () => {
    // 不落在伪元素上的选中规则（含与悬停、聚焦组合的）一条都不碰 box-shadow、outline、border
    const selectedOnDay = [...css.matchAll(/([^{}]+)\{([^}]*)\}/g)].filter((m) => m[1].split(",").some((sel) => sel.includes("[data-selected]") && !sel.includes("::")));
    for (const [, , body] of selectedOnDay) expect(body).not.toMatch(/box-shadow|outline|border/);

    const ring = rule(".day::before");
    expect(decl(ring, "position")).toBe("absolute");
    expect(decl(ring, "inset")).toBe("0");
    expect(decl(ring, "box-shadow")).toBe("0 0 0 2px var(--sk-surface), 0 0 0 4px var(--sk-accent-strong)");
    expect(decl(ring, "opacity")).toBe("0");
    expect(decl(ring, "transition")).toBe("opacity var(--sk-dur-hover) var(--sk-ease)");
    expect(decl(ring, "pointer-events")).toBe("none");
    expect(decl(rule(".day[data-selected]::before"), "opacity")).toBe("1");
  });

  it("选中格拿到键盘焦点：焦点环顶替选中环，叠层淡出，焦点环照旧画在日格自己身上", () => {
    expect(decl(rule(".day[data-selected]:focus-visible::before"), "opacity")).toBe("0");
    expect(decl(rule(".day:focus-visible"), "box-shadow")).toBe("var(--sk-focus)");
  });

  it("日格统一中性底：没有按档位换底色、字色的规则，日樱取 bg-2，夜樱取 bg-3", () => {
    expect(css).not.toMatch(/data-level="[0-4]"/);
    expect(css).not.toMatch(/--sk-heat-/);
    expect(css).not.toMatch(/--sk-accent-ink/);
    expect(decl(rule(".day"), "--day-bg")).toBe("var(--sk-bg-2)");
    expect(decl(rule(".day"), "color")).toBe("var(--sk-text-2)");
    expect(css).not.toMatch(/--day-ink/);
    expect(decl(rule(':global(:root[data-sk-mode="night"]) .day'), "--day-bg")).toBe("var(--sk-bg-3)");
  });

  const tokens = strip(readFileSync(join(dirname(fileURLToPath(import.meta.url)), "../styles/tokens.css"), "utf8"));
  const px = (value: string) => {
    const m = /^(\d+(?:\.\d+)?)px$/.exec(value);
    if (m === null) throw new Error(`不是像素值：${value}`);
    return Number(m[1]);
  };
  const tokenPx = (name: string) => {
    const m = new RegExp(`${name}:\\s*([^;]+);`).exec(tokens);
    if (m === null) throw new Error(`tokens.css 里没有 ${name}`);
    return px(m[1].trim());
  };

  it("日期数字贴左上角、用最小一档字号；今天的圆点在左下角与数字左缘对齐；花期图形的槽贴右下角", () => {
    const dayRule = rule(".day");
    expect(decl(dayRule, "place-items")).toBe("start");
    expect(decl(dayRule, "padding")).toBe("var(--day-pad-top) 0 0 var(--day-pad-left)");
    expect(decl(dayRule, "font-size")).toBe("var(--sk-fs-micro)");
    const sizes = [...tokens.split(":root[")[0].matchAll(/--sk-fs-[a-z0-9-]+:\s*([^;]+);/g)].map((m) => px(m[1].trim()));
    expect(sizes.length).toBeGreaterThan(5);
    expect(tokenPx("--sk-fs-micro")).toBe(Math.min(...sizes));

    const dot = rule(".day[data-today]::after");
    expect(decl(dot, "left")).toBe("var(--day-pad-left)");
    expect(decl(dot, "bottom")).toBe("3px");
    const slot = rule(".bloom");
    expect(decl(slot, "position")).toBe("absolute");
    expect(decl(slot, "right")).toBe("var(--day-bloom-inset)");
    expect(decl(slot, "bottom")).toBe("var(--day-bloom-inset)");
  });

  it("四档连同左上角的数字放得进日格：图形从 (15, 9) 起、离右缘下缘各 1px，有颜色的格子一格都不压到两位数字", () => {
    view = render(<Harness />);
    const calendar = rule(".calendar");
    const [width, height, inset, padTop, padLeft] = ["--day-width", "--day-height", "--day-bloom-inset", "--day-pad-top", "--day-pad-left"].map((p) => px(decl(calendar, p)));
    expect([width, height, inset, padTop, padLeft]).toEqual([34, 30, 1, 1, 3]);
    const fontSize = tokenPx("--sk-fs-micro");
    expect(fontSize).toBe(11);
    expect(decl(rule(".day"), "line-height")).toBe("1");
    // 数字的行框：行高 1，高等于字号；两位等宽数字按每位 0.6em 的上限估宽，合 x 3 到 16.2、y 1 到 12
    const digitRight = padLeft + 2 * 0.6 * fontSize;
    const digitBottom = padTop + fontSize;

    // 10 月 2 日到 5 日依次是第 1 到第 4 档
    const levels = [
      ["02", "1", "sprigStage1"],
      ["03", "2", "sprigStage2"],
      ["04", "3", "sprigStage3"],
      ["05", "4", "sprigStage4"],
    ] as const;
    for (const [d, level, sprite] of levels) {
      const where = `10 月 ${d} 日`;
      const bloom = bloomOf(`2026-10-${d}`);
      const slot = bloom?.parentElement;
      if (!bloom || !slot) throw new Error(`${where}没有花期图形`);
      expect(bloom.dataset.level, where).toBe(level);
      expect([slot.style.width, slot.style.height], where).toEqual(["18px", "20px"]);
      expect([bloom.style.width, bloom.style.height], where).toEqual(["18px", "20px"]);

      // 图形与槽一样大，槽里居中不再偏移，左上角就是槽的左上角
      const left = width - inset - px(slot.style.width) + (px(slot.style.width) - px(bloom.style.width)) / 2;
      const top = height - inset - px(slot.style.height) + (px(slot.style.height) - px(bloom.style.height)) / 2;
      const rows = data.sprites[sprite];
      const cell = px(bloom.style.width) / rows[0].length;
      expect([left, top, cell], where).toEqual([15, 9, 2]);
      expect([width - left - rows[0].length * cell, height - top - rows.length * cell], where).toEqual([1, 1]);

      rows.forEach((row, gy) =>
        [...row].forEach((ch, gx) => {
          if (ch === ".") return;
          const x = left + gx * cell;
          const y = top + gy * cell;
          expect(x >= digitRight || y >= digitBottom, `${where} (${gx}, ${gy}) 压到数字`).toBe(true);
        }),
      );
    }
  });
});
