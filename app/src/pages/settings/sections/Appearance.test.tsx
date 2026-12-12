// @vitest-environment jsdom
// @module-tag heavy-page
// 设置页「外观」分区的性能模式与界面缩放：两项各自写出的补丁、性能模式对 <html> 属性与相关说明的影响、
// 界面缩放被后端拒绝时的回滚与通知。
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../../art/illustrations/test-canvas";
import { IpcError } from "../../../ipc/errors";
import { mockInvoke, resetMocks } from "../../../ipc/mock";
import { OverlayRoot } from "../../../shell/overlay";
import { ShellProvider, useNav, type NavApi } from "../../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE, LITE_ATTR } from "../../../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../../state/launcher";
import { render, stubMatchMedia, stubResizeObserver } from "../../../test/dom";
import type { IpcRecorder } from "../../../test/fake-bridge";
import { callsOf, resetRecorder, settle } from "../../../test/launcher";
import { SETTINGS_COMMANDS, SettingsCommandsProvider } from "../commands";
import SettingsPage from "../index";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../../ipc/bridge", async (orig) => (await import("../../../test/fake-bridge")).fakeBridge(await orig(), ipc));

let nav: NavApi;
let launcher: LauncherApi;

function Harness() {
  nav = useNav();
  launcher = useLauncher();
  return nav.route.page === "settings" ? <SettingsPage route={nav.route} /> : null;
}

const flush = () =>
  act(async () => {
    await settle(20);
  });

/** reduceMotion 为真时按外观里已打开「减少动画」渲染；假后端同步写上，之后的写入确认回来的才是同一份外观。 */
async function mountAppearance(reduceMotion = false) {
  if (reduceMotion) await mockInvoke("set_appearance", { patch: { reduce_motion: true } });
  render(
    <AppearanceProvider initial={{ ...DEFAULT_APPEARANCE, reduceMotion }}>
      <LauncherProvider>
        <ShellProvider>
          <SettingsCommandsProvider value={SETTINGS_COMMANDS}>
            <Harness />
          </SettingsCommandsProvider>
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>,
  );
  await flush();
  act(() => nav.go({ page: "settings", section: "appearance" }));
  await flush();
}

function toggle(label: string): HTMLButtonElement {
  const found = [...document.querySelectorAll<HTMLButtonElement>('[role="switch"]')].find((el) => el.getAttribute("aria-label") === label);
  if (found === undefined) throw new Error(`找不到开关「${label}」`);
  return found;
}

/** 开关所在的设置行。 */
function rowOf(label: string): HTMLElement {
  const row = toggle(label).closest<HTMLElement>('[class*="row"]');
  if (row === null) throw new Error(`开关「${label}」不在设置行里`);
  return row;
}

const descriptionOf = (label: string) => rowOf(label).querySelector('[class*="description"]')?.textContent;
const tagsOf = (label: string) => [...rowOf(label).querySelectorAll('[data-tone="info"]')].map((t) => t.textContent);

/** 「界面缩放」分段控件里各档的文字与选中状态。 */
const scaleOptions = () =>
  [...document.querySelectorAll<HTMLButtonElement>('[role="radiogroup"][aria-label="界面缩放"] [role="radio"]')].map((r) => [r.textContent, r.getAttribute("aria-checked")]);

function scaleOption(label: string): HTMLButtonElement {
  const found = [...document.querySelectorAll<HTMLButtonElement>('[role="radiogroup"][aria-label="界面缩放"] [role="radio"]')].find((r) => r.textContent === label);
  if (found === undefined) throw new Error(`找不到缩放档「${label}」`);
  return found;
}

const click = async (el: HTMLElement) => {
  act(() => el.click());
  await flush();
};

const root = document.documentElement;
const PETALS_DESC = "主页背景少量像素花瓣缓慢飘落，鼠标经过时轻轻避让";
const PETALS_REDUCED = "「减少动画」已开启，花瓣改为静止的散落画面，不再飘动";
const PETALS_PERFORMANCE = "「性能模式」已开启，花瓣改为静止的散落画面，不再飘动";

beforeEach(() => {
  vi.useFakeTimers();
  resetMocks();
  resetRecorder(ipc);
  stubResizeObserver();
  stubMatchMedia(false);
  stubCanvas();
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
  vi.spyOn(console, "info").mockImplementation(() => undefined);
});

afterEach(() => {
  for (const attr of ["data-sk-mode", "data-sk-accent", "data-sk-reduced", LITE_ATTR]) root.removeAttribute(attr);
  vi.useRealTimers();
});

describe("外观 · 性能模式", () => {
  it("开启写出 performance_mode 补丁，<html> 挂上性能模式与减少动画两个属性，「减少动画」行挂标签、花瓣说明点名性能模式；关闭后全部撤回", async () => {
    await mountAppearance();
    expect(toggle("性能模式").getAttribute("aria-checked")).toBe("false");
    expect(descriptionOf("性能模式")).toBe("减少动画，并关闭卡片与浮层的阴影和半透明效果");
    expect(tagsOf("减少动画")).toEqual([]);
    expect(descriptionOf("飘落花瓣")).toBe(PETALS_DESC);

    await click(toggle("性能模式"));
    expect(callsOf(ipc, "set_appearance")).toEqual([{ patch: { performance_mode: true } }]);
    expect(toggle("性能模式").getAttribute("aria-checked")).toBe("true");
    expect([root.hasAttribute(LITE_ATTR), root.hasAttribute("data-sk-reduced")]).toEqual([true, true]);
    expect(tagsOf("减少动画")).toEqual(["性能模式已开启"]);
    // 「减少动画」自己的开关不被性能模式带着改
    expect(toggle("减少动画").getAttribute("aria-checked")).toBe("false");
    expect(descriptionOf("飘落花瓣")).toBe(PETALS_PERFORMANCE);

    await click(toggle("性能模式"));
    expect(callsOf(ipc, "set_appearance")).toEqual([{ patch: { performance_mode: true } }, { patch: { performance_mode: false } }]);
    expect([root.hasAttribute(LITE_ATTR), root.hasAttribute("data-sk-reduced")]).toEqual([false, false]);
    expect(tagsOf("减少动画")).toEqual([]);
    expect(descriptionOf("飘落花瓣")).toBe(PETALS_DESC);
  });

  it("已开启「减少动画」时再开性能模式：花瓣说明换成性能模式那句，关掉性能模式回到减少动画那句", async () => {
    await mountAppearance(true);
    expect(descriptionOf("飘落花瓣")).toBe(PETALS_REDUCED);
    await click(toggle("性能模式"));
    expect(descriptionOf("飘落花瓣")).toBe(PETALS_PERFORMANCE);
    await click(toggle("性能模式"));
    expect(descriptionOf("飘落花瓣")).toBe(PETALS_REDUCED);
  });
});

describe("外观 · 界面缩放", () => {
  it("卡片排在「强调色」之后、「背景与动效」之前；默认选中 100%，选 125% 写出 ui_scale 补丁并选中该档", async () => {
    await mountAppearance();
    const headings = [...document.querySelectorAll('[role="region"] h3')].map((h) => h.textContent);
    expect(headings).toEqual(["明暗", "强调色", "界面缩放", "背景与动效"]);
    expect(scaleOptions()).toEqual([
      ["100%", "true"],
      ["110%", "false"],
      ["125%", "false"],
      ["150%", "false"],
    ]);

    await click(scaleOption("125%"));
    expect(callsOf(ipc, "set_appearance")).toEqual([{ patch: { ui_scale: "125" } }]);
    expect(scaleOption("125%").getAttribute("aria-checked")).toBe("true");
    expect(scaleOption("100%").getAttribute("aria-checked")).toBe("false");
  });

  it("后端以当前显示器放不下拒绝写入：分段控件回到 100%，error 通知标题点名「界面缩放」、正文为后端原文", async () => {
    const reason = "当前显示器的可用区域不足，无法按 125% 显示界面。请选择较小的缩放比例。";
    ipc.overrides.set("set_appearance", () => {
      throw new IpcError("invalid_argument", reason);
    });
    await mountAppearance();
    await click(scaleOption("125%"));
    expect(callsOf(ipc, "set_appearance")).toEqual([{ patch: { ui_scale: "125" } }]);
    expect(scaleOption("100%").getAttribute("aria-checked")).toBe("true");
    expect(scaleOption("125%").getAttribute("aria-checked")).toBe("false");
    expect(launcher.state.toasts.map((t) => ({ tone: t.tone, title: t.title, body: t.body }))).toContainEqual({ tone: "error", title: "无法保存「界面缩放」", body: reason });
  });
});
