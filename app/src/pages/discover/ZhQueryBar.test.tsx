// @vitest-environment jsdom
import { act } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { OverlayProvider, OverlayRoot } from "../../shell/overlay";
import type { ZhCandidate, ZhChoice, ZhQuery } from "../../state/queries/discover";
import { render, type Rendered } from "../../test/dom";
import { ZhQueryBar, zhQueryKey } from "./ZhQueryBar";

const CREATE: ZhCandidate = { kind: "mod", mcmod_id: 2021, zh: "机械动力", en: "Create" };
const STEAM: ZhCandidate = { kind: "mod", mcmod_id: 6022, zh: "机械动力：蒸汽与铁路", en: "Create: Steam 'n' Rails" };
const PACK: ZhCandidate = { kind: "modpack", mcmod_id: 1520, zh: "机械动力整合", en: null };

let view: Rendered | undefined;
afterEach(() => {
  view?.unmount();
  view = undefined;
});

function mount(zh: ZhQuery) {
  const onChoose = vi.fn<(choice: ZhChoice) => void>();
  view = render(
    <OverlayProvider>
      <ZhQueryBar zh={zh} onChoose={onChoose} />
      <OverlayRoot />
    </OverlayProvider>,
  );
  return { container: view.container, onChoose };
}

/** 按钮的读屏名：另给了 aria-label 时是它，否则是按钮上的字。 */
function accessibleName(button: HTMLButtonElement): string | null {
  const label = button.getAttribute("aria-label");
  return label === null ? button.textContent : label;
}

const buttonNames = (root: Element) => [...root.querySelectorAll("button")].map(accessibleName);

function button(root: Element, name: string): HTMLButtonElement {
  const found = [...root.querySelectorAll("button")].find((b) => accessibleName(b) === name);
  if (found === undefined) throw new Error(`找不到按钮 ${name}`);
  return found;
}

describe("中文查询的说明条", () => {
  it("按第 1 名改写：写明按哪个候选搜的，列出其他候选（按钮上写名字，读屏读完整动作）与「按原文搜索」", () => {
    const { container } = mount({ input: "机械动力", sent: "Create", outcome: "auto", used: CREATE, others: [STEAM, PACK] });
    expect(container.textContent).toContain("已按「机械动力（Create）」搜索");
    expect(container.textContent).toContain("其他候选");
    expect([...container.querySelectorAll("button")].map((b) => b.textContent)).toEqual(["机械动力：蒸汽与铁路（Create: Steam 'n' Rails）", "机械动力整合", "按原文搜索"]);
    expect(buttonNames(container)).toEqual(["按「机械动力：蒸汽与铁路（Create: Steam 'n' Rails）」搜索", "按「机械动力整合」搜索", "按原文搜索"]);
  });

  it("点候选改按它搜（pick:种类:条目号），点「按原文搜索」改按原文", () => {
    const { container, onChoose } = mount({ input: "机械动力", sent: "Create", outcome: "auto", used: CREATE, others: [STEAM, PACK] });
    act(() => button(container, "按「机械动力整合」搜索").click());
    act(() => button(container, "按「机械动力：蒸汽与铁路（Create: Steam 'n' Rails）」搜索").click());
    act(() => button(container, "按原文搜索").click());
    expect(onChoose.mock.calls).toEqual([["pick:modpack:1520"], ["pick:mod:6022"], ["raw"]]);
  });

  it("按指定的候选改写：与按第 1 名同一种写法；没有其他候选时只剩「按原文搜索」", () => {
    const { container } = mount({ input: "蒸汽与铁路", sent: "Create: Steam 'n' Rails", outcome: "picked", used: STEAM, others: [] });
    expect(container.textContent).toContain("已按「机械动力：蒸汽与铁路（Create: Steam 'n' Rails）」搜索");
    expect(container.textContent).not.toContain("其他候选");
    expect(buttonNames(container)).toEqual(["按原文搜索"]);
  });

  it("按原文：写「已按原文搜索」，照样列出候选，不再给「按原文搜索」", () => {
    const { container, onChoose } = mount({ input: "机械动力", sent: "机械动力", outcome: "raw", used: null, others: [CREATE, STEAM] });
    expect(container.textContent).toContain("已按原文搜索");
    expect(container.textContent).toContain("其他候选");
    expect(buttonNames(container)).toEqual(["按「机械动力（Create）」搜索", "按「机械动力：蒸汽与铁路（Create: Steam 'n' Rails）」搜索"]);
    act(() => button(container, "按「机械动力（Create）」搜索").click());
    expect(onChoose.mock.calls).toEqual([["pick:mod:2021"]]);
  });

  it("对照表里没有：只说明已按原文搜索、建议改用英文名，没有按钮", () => {
    const { container } = mount({ input: "末影龙", sent: "末影龙", outcome: "no_match", used: null, others: [] });
    expect(container.textContent).toBe("内置对照表中未找到此中文名，已按原文搜索。请尝试使用英文名。");
    expect(container.querySelectorAll("button")).toHaveLength(0);
  });

  it("身份随处理方式与实际按的候选变，只换其他候选时不变", () => {
    const auto: ZhQuery = { input: "机械动力", sent: "Create", outcome: "auto", used: CREATE, others: [STEAM] };
    expect(zhQueryKey({ ...auto, others: [] })).toBe(zhQueryKey(auto));
    expect(zhQueryKey({ ...auto, outcome: "picked" })).not.toBe(zhQueryKey(auto));
    expect(zhQueryKey({ ...auto, used: STEAM })).not.toBe(zhQueryKey(auto));
    expect(zhQueryKey({ ...auto, outcome: "raw", used: null })).not.toBe(zhQueryKey(auto));
  });
});
