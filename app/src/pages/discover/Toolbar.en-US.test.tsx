// @vitest-environment jsdom
// 英文的分类名比中文长：各尺寸档收起时放几枚热门分类。jsdom 不做布局，这里只核对枚数。
import { beforeEach, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { OverlayProvider } from "../../shell/overlay";
import type { Tier } from "../../shell/tier";
import { render, stubMatchMedia, stubResizeObserver } from "../../test/dom";
import { DEFAULT_FILTERS } from "./model";
import { SearchHero } from "./Toolbar";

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
