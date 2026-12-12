// @vitest-environment jsdom
// @module-tag heavy-page
// 完成视图：三种安装各说各的话，提权时绝不给打开，打开由用户触发。

import { MotionConfig } from "framer-motion";
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas, stubPetalTokens } from "../../art/petals/test-canvas";
import { OverlayProvider, OverlayRoot } from "../../shell/overlay";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { InstallMode } from "../contract";
import { COPY, type SetupCopy } from "../copy";
import { FrameChromeProvider, type FrameChrome } from "../Frame";
import { InShell } from "./test-chrome";
import { Done, type DoneProps } from "./Done";

const VERSION = "0.2.0";
const zh = COPY.zh;

let view: Rendered | null = null;

function chromeOf(copy: SetupCopy): FrameChrome {
  return { copy: copy.frame, version: VERSION, canClose: true, canOpenLegal: true, reduced: false, onMinimize: () => undefined, onClose: () => undefined, onOpenLegal: () => undefined };
}

function done(overrides: Partial<DoneProps> = {}) {
  const copy = overrides.copy ?? zh;
  return (
    <MotionConfig reducedMotion="always">
      <OverlayProvider>
        <FrameChromeProvider value={chromeOf(copy)}>
          <InShell>
            <Done copy={copy} mode="fresh" switching={null} switchedFrom={null} version={VERSION} keptData={false} elevated={false} opening={false} onOpen={() => undefined} onClose={() => undefined} {...overrides} />
          </InShell>
          <OverlayRoot />
        </FrameChromeProvider>
      </OverlayProvider>
    </MotionConfig>
  );
}

const heading = () => document.querySelector("h1")?.textContent;
const lead = () => document.querySelector("h1")?.nextElementSibling?.textContent;
const buttonNamed = (name: string) => [...document.querySelectorAll("button")].find((b) => b.textContent === name);

function button(name: string): HTMLButtonElement {
  const found = buttonNamed(name);
  if (found === undefined) throw new Error(`没有名为 ${name} 的按钮`);
  return found;
}

beforeEach(() => {
  stubCanvas();
  stubPetalTokens();
  stubResizeObserver();
  stubMatchMedia(false);
});

afterEach(() => {
  view?.unmount();
  view = null;
  vi.unstubAllGlobals();
});

describe("文案", () => {
  it.each([
    ["fresh", "安装完成"],
    ["upgrade", "已升级到 0.2.0"],
    ["repair", "重新安装完成"],
  ] as const)("%s 的标题是「%s」", (mode: InstallMode, title) => {
    view = render(done({ mode }));
    expect(heading()).toBe(title);
  });

  // 装回的是更早的版本：原来那个通道里新加的设置项可能回到默认值，不说设置都还在
  it("换到更慢的通道说换到哪个通道，说明照「换到」页说新加的设置项可能回到默认", () => {
    view = render(done({ mode: "switch", switching: "beta", switchedFrom: "dev", keptData: true }));
    expect(heading()).toBe("已切换到测试版 0.2.0");
    expect(lead()).toBe("账户与游戏文件保持不变。预览版中新增的设置项，在测试版中更改设置后可能重置为默认值。");
  });

  // 在「换到」页上确认的升级：计划是 upgrade，标题照样说换到；装上的是更新的版本，设置都还在
  it("换到更快的通道说换到哪个通道，说明照常说设置都还在", () => {
    view = render(done({ mode: "upgrade", switching: "dev", keptData: true }));
    expect(heading()).toBe("已切换到预览版 0.2.0");
    expect(lead()).toBe(zh.done.kept);
  });

  it("英文系统的换通道标题与说明", () => {
    view = render(done({ copy: COPY.en, mode: "switch", switching: "stable", switchedFrom: "beta", keptData: true }));
    expect(heading()).toBe("Switched to Stable 0.2.0");
    expect(lead()).toBe("Your accounts, and game files are kept. Settings added in Beta may return to their defaults once you change settings in Stable.");
  });

  it("标题前有成功徽记：挂上时从透明处出来，读屏不念，标题文字照旧", () => {
    view = render(done({ mode: "upgrade" }));
    const mark = document.querySelector<HTMLElement>("h1 [aria-hidden='true']");
    expect(mark?.querySelector("svg")).not.toBeNull();
    expect(mark?.style.opacity).toBe("0");
    expect(heading()).toBe("已升级到 0.2.0");
  });

  it("英文系统走英文表", () => {
    view = render(done({ copy: COPY.en, mode: "upgrade", keptData: true }));
    expect(heading()).toBe("Updated to 0.2.0");
    expect(lead()).toBe("Your settings, accounts, and game files are untouched.");
  });

  it("全新安装预告首次向导", () => {
    view = render(done({ keptData: false }));
    expect(lead()).toBe(zh.done.firstRun);
  });

  it("保留了数据时说数据还在，不提首次向导", () => {
    view = render(done({ keptData: true }));
    expect(lead()).toBe("设置、账户与游戏文件均已保留。");
  });
});

describe("打开", () => {
  it("主按钮是打开，一进来就有焦点，Enter 直接生效", () => {
    view = render(done());
    const open = button(zh.done.open);
    expect(open.dataset.variant).toBe("primary");
    expect(document.activeElement).toBe(open);
  });

  it("不自动打开", () => {
    const onOpen = vi.fn();
    view = render(done({ onOpen }));
    expect(onOpen).not.toHaveBeenCalled();
  });

  it("点了才打开", () => {
    const onOpen = vi.fn();
    view = render(done({ onOpen }));
    act(() => button(zh.done.open).click());
    expect(onOpen).toHaveBeenCalledTimes(1);
  });

  it("打开途中转加载，再点不会起第二次", () => {
    const onOpen = vi.fn();
    view = render(done({ onOpen, opening: true }));
    const open = button(zh.done.open);
    expect(open.getAttribute("aria-busy")).toBe("true");
    act(() => open.click());
    expect(onOpen).not.toHaveBeenCalled();
  });

  it("关闭只关闭，不打开", () => {
    const onOpen = vi.fn();
    const onClose = vi.fn();
    view = render(done({ onOpen, onClose }));
    act(() => button(zh.done.close).click());
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(onOpen).not.toHaveBeenCalled();
  });
});

describe("提权运行", () => {
  it("不给打开，提示从开始菜单打开", () => {
    view = render(done({ elevated: true }));
    expect(buttonNamed(zh.done.open)).toBeUndefined();
    expect(document.querySelector("main")?.textContent).toContain(zh.done.elevated);
  });

  it("平时没有这条提示", () => {
    view = render(done({ elevated: false }));
    expect(document.querySelector("main")?.textContent).not.toContain(zh.done.elevated);
  });

  it("该说的说明照常在", () => {
    view = render(done({ elevated: true, keptData: true }));
    expect(lead()).toBe(zh.done.kept);
  });

  it("焦点落在唯一的关闭上，Enter 能退出", () => {
    const onClose = vi.fn();
    view = render(done({ elevated: true, onClose }));
    const close = button(zh.done.close);
    expect(document.activeElement).toBe(close);
    act(() => close.click());
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
