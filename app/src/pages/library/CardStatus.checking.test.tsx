// @vitest-environment jsdom
// 实例库卡片底栏的启动前检查视图与入口提示测试。
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { LAUNCH_COPY } from "../../copy/flows";
import { PACK_CHECK_COPY } from "../../copy/pack-follow";
import { instanceFromDto } from "../../domain/adapt";
import type { LaunchEntry } from "../../launch/useLaunch";
import { OverlayProvider, OverlayRoot } from "../../shell/overlay";
import { render, stubMatchMedia, stubResizeObserver } from "../../test/dom";
import { instanceDto } from "../../test/launcher";
import { CardStatus } from "./CardStatus";

const mockEntry = vi.hoisted(() => ({ current: null as LaunchEntry | null }));
vi.mock("../../launch/useLaunch", () => ({
  useLaunch: () => {
    if (mockEntry.current === null) throw new Error("测试未配置 useLaunch 返回值");
    return mockEntry.current;
  },
}));
vi.mock("../../shell/shell", () => ({
  useNav: () => ({ go: vi.fn() }),
}));
vi.mock("../instance/delete", () => ({
  useDeleteInstance: () => vi.fn(),
}));

const INST = instanceFromDto(instanceDto("整合包生存"), { pins: [], busyTaskInstanceIds: new Set() });

function makeEntry(overrides: Partial<LaunchEntry> = {}): LaunchEntry {
  return {
    instance: INST,
    view: { kind: "ready", admission: null },
    stopping: false,
    failure: null,
    blocked: null,
    repairBlocked: null,
    hint: null,
    launch: vi.fn(),
    cancel: vi.fn(),
    stop: vi.fn(),
    dismiss: vi.fn(),
    openCrash: vi.fn(),
    openLogs: vi.fn(),
    fix: vi.fn(),
    skipCheck: vi.fn(),
    cancelCheck: vi.fn(),
    ...overrides,
  };
}

function mount(entry: LaunchEntry) {
  mockEntry.current = entry;
  return render(
    <OverlayProvider>
      <CardStatus inst={INST} />
      <OverlayRoot />
    </OverlayProvider>,
  );
}

beforeEach(() => {
  stubResizeObserver();
  stubMatchMedia(false);
});

afterEach(() => {
  mockEntry.current = null;
  vi.unstubAllGlobals();
});

describe("卡片底栏：启动前检查与入口提示", () => {
  it("检查中：显示简短状态文字，点击跳过检查与取消分别调用对应回调", () => {
    const skipCheck = vi.fn();
    const cancelCheck = vi.fn();
    const view = mount(
      makeEntry({
        view: { kind: "checking", since: 1_700_000_000_000 },
        skipCheck,
        cancelCheck,
      }),
    );

    const face = document.querySelector<HTMLElement>('[data-view="checking"]:not([inert])');
    if (face === null) throw new Error("缺少 checking 面");
    const status = face.querySelector<HTMLElement>('[role="status"]');
    if (status === null) throw new Error("缺少检查状态节点");
    expect(status.textContent).toBe(PACK_CHECK_COPY.shortStatus);
    expect(status.getAttribute("title")).toBe(PACK_CHECK_COPY.checking);

    const skipButton = [...face.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === PACK_CHECK_COPY.skip);
    const cancelButton = face.querySelector<HTMLButtonElement>(`button[aria-label="${PACK_CHECK_COPY.cancel}"]`);
    if (skipButton === undefined || cancelButton === null) throw new Error("缺少跳过检查或取消按钮");

    act(() => skipButton.click());
    expect(skipCheck).toHaveBeenCalledTimes(1);
    expect(cancelCheck).not.toHaveBeenCalled();

    act(() => cancelButton.click());
    expect(cancelCheck).toHaveBeenCalledTimes(1);

    view.unmount();
  });

  it("就绪且无准入阻挡：显示入口提示并带完整 title 与无障碍标签", () => {
    const hint = "当前版本已从平台撤下，2026-12-09 前不再提示";
    const view = mount(makeEntry({ view: { kind: "ready", admission: null }, hint }));

    const face = document.querySelector<HTMLElement>('[data-view="ready"]:not([inert])');
    if (face === null) throw new Error("缺少 ready 面");
    const hintEl = face.querySelector<HTMLElement>(`[aria-label="${PACK_CHECK_COPY.hintLabel}：${hint}"]`);
    if (hintEl === null) throw new Error("缺少入口提示节点");
    expect(hintEl.textContent).toBe(hint);
    expect(hintEl.getAttribute("title")).toBe(hint);

    view.unmount();
  });

  it("就绪且被准入规则阻挡：优先显示准入原因，不与入口提示并排挤占", () => {
    const admission = { kind: "loading" as const, by: "创造" };
    const hint = "当前版本已从平台撤下，2026-12-09 前不再提示";
    const view = mount(makeEntry({ view: { kind: "ready", admission }, blocked: LAUNCH_COPY.admission(admission), hint }));

    const face = document.querySelector<HTMLElement>('[data-view="ready"]:not([inert])');
    if (face === null) throw new Error("缺少 ready 面");
    expect(face.textContent).toContain(LAUNCH_COPY.admission(admission));
    expect(face.textContent).not.toContain(hint);

    view.unmount();
  });
});
