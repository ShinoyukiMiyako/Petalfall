// @vitest-environment jsdom
// 英文的分类名与标签比中文长：各尺寸档收起时放几枚热门分类、工具条何时收紧。jsdom 不做布局，这里只核对枚数与收紧与否。
import { beforeEach, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { OverlayProvider } from "../../shell/overlay";
import type { Tier } from "../../shell/tier";
import { render, stubMatchMedia, stubResizeObserver } from "../../test/dom";
import { DEFAULT_FILTERS } from "./model";
import { SearchHero, Toolbar } from "./Toolbar";

const shell = vi.hoisted(() => ({ tier: "regular" as Tier }));
vi.mock("../../shell/shell", async (orig) => ({ ...(await orig<typeof import("../../shell/shell")>()), useShell: () => shell }));

beforeEach(() => {
  stubCanvas();
  stubMatchMedia(false);
  stubResizeObserver();
});

it.each<[Tier, string[]]>([
  ["compact", ["Optimization", "Technology", "Magic"]],
  ["regular", ["Optimization", "Technology", "Magic", "Adventure"]],
  ["wide", ["Optimization", "Technology", "Magic", "Adventure", "Decoration", "Utility", "Worldgen"]],
])("%s 档收起时放得进一行的热门分类", (tier, labels) => {
  shell.tier = tier;
  render(
    <OverlayProvider>
      <SearchHero filters={DEFAULT_FILTERS} onFilters={vi.fn()} onQuery={vi.fn()} onSubmit={vi.fn()} onImport={vi.fn()} inputRef={null} titleId="title" />
    </OverlayProvider>,
  );
  const chips = document.querySelectorAll('[role="group"][aria-label="Popular categories"] button[aria-pressed]');
  expect([...chips].map((b) => b.textContent)).toEqual(labels);
});

it.each<[Tier, string, boolean]>([
  ["compact", "", true],
  ["regular", "Filters", false],
  ["wide", "Filters", false],
])("%s 档的工具条：只有紧凑档收紧、筛选按钮撤下文字，名称不变", (tier, text, tight) => {
  shell.tier = tier;
  render(
    <OverlayProvider>
      <Toolbar tabsId="kinds" filters={DEFAULT_FILTERS} onKind={vi.fn()} onFit={vi.fn()} onFilters={vi.fn()} fitCandidates={[]} />
    </OverlayProvider>,
  );
  const filter = document.querySelector('button[aria-label="Filters"]');
  expect(filter?.textContent).toBe(text);
  expect(filter?.closest("[data-tight]") !== null).toBe(tight);
});
