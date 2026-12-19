// @vitest-environment jsdom
// 主页「最近游玩」条的启动前检查状态、取消按钮与入口提示测试。
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { LAUNCH_COPY } from "../../copy/flows";
import { PACK_CHECK_COPY } from "../../copy/pack-follow";
import { instanceFromDto, type InstanceSummary } from "../../domain/adapt";
import type { LaunchEntry } from "../../launch/useLaunch";
import { OverlayProvider, OverlayRoot } from "../../shell/overlay";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import type { LauncherState } from "../../state/store";
import { DEFAULT_UI_SHAPE, UiShapeProvider } from "../../state/ui-shape";
import { render, stubMatchMedia, stubResizeObserver } from "../../test/dom";
import { instanceDto } from "../../test/launcher";
import { RemoteImageProvider } from "../../ui/remote-image";
import { RecentStrip } from "./RecentStrip";

const NOW = new Date(2026, 11, 2, 15, 0, 0).getTime();
const HOUR = 60 * 60_000;

const CTX = { pins: [], busyTaskInstanceIds: new Set<string>() };
const CURRENT = instanceFromDto(instanceDto("生存", { last_played_at: NOW - HOUR, playtime_min: 120 }), CTX);
const CHECKING_INST = instanceFromDto(instanceDto("整合包A", { last_played_at: NOW - 2 * HOUR, playtime_min: 80 }), CTX);
const HINT_INST = instanceFromDto(instanceDto("整合包B", { last_played_at: NOW - 3 * HOUR, playtime_min: 40 }), CTX);
const HINT_TEXT = "当前版本已从平台撤下，2026-12-09 前不再提示";

const mockCtx = vi.hoisted(() => ({
  state: null as LauncherState | null,
  entries: new Map<string, LaunchEntry>(),
}));

vi.mock("../../state/launcher", () => ({
  useLauncherSelector: <T,>(selector: (state: LauncherState) => T) => {
    if (mockCtx.state === null) throw new Error("测试未配置 state");
    return selector(mockCtx.state);
  },
  useNow: () => NOW,
}));

vi.mock("../../launch/useLaunch", () => ({
  useLaunch: (id: string) => {
    const entry = mockCtx.entries.get(id);
    if (entry === undefined) throw new Error(`测试未配置 ${id} 的 useLaunch`);
    return entry;
  },
}));

vi.mock("../../launch/InstanceAvatar", () => ({
  InstanceAvatar: ({ instance }: { instance: InstanceSummary }) => <span data-avatar={instance.id} />,
}));

vi.mock("../../shell/shell", () => ({
  useNav: () => ({ go: vi.fn() }),
  useShell: () => ({ tier: "regular" as const }),
}));

function makeEntry(instance: InstanceSummary, overrides: Partial<LaunchEntry> = {}): LaunchEntry {
  return {
    instance,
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

function makeState(): LauncherState {
  return {
    instances: [CURRENT, CHECKING_INST, HINT_INST],
    sessions: [],
    tasks: [],
    packChecks: {
      [CHECKING_INST.id]: { quickPlay: null, startedAt: NOW, token: 1 },
    },
    packEntryHints: {
      [HINT_INST.id]: HINT_TEXT,
    },
    status: {
      settings: { kind: "ready" },
      accounts: { kind: "ready" },
      instances: { kind: "ready" },
      pins: { kind: "ready" },
      tasks: { kind: "ready" },
      firstRun: { kind: "ready" },
    },
  } as unknown as LauncherState;
}

beforeEach(() => {
  stubResizeObserver();
  stubMatchMedia(false);
  stubCanvas();
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
});

afterEach(() => {
  mockCtx.state = null;
  mockCtx.entries.clear();
  vi.unstubAllGlobals();
});

describe("最近游玩条：启动前检查与入口提示", () => {
  it("检查中的卡片显示检查状态与取消按钮；带入口提示的就绪卡片显示提示并保留启动按钮", () => {
    const cancelCheck = vi.fn();
    const launchHint = vi.fn();
    mockCtx.state = makeState();
    mockCtx.entries.set(CHECKING_INST.id, makeEntry(CHECKING_INST, { view: { kind: "checking", since: NOW }, cancelCheck }));
    mockCtx.entries.set(HINT_INST.id, makeEntry(HINT_INST, { view: { kind: "ready", admission: null }, hint: HINT_TEXT, launch: launchHint }));

    const view = render(
      <AppearanceProvider initial={DEFAULT_APPEARANCE}>
        <UiShapeProvider initial={DEFAULT_UI_SHAPE}>
          <RemoteImageProvider resolve={(url) => Promise.resolve(url)}>
            <OverlayProvider>
              <RecentStrip currentId={CURRENT.id} />
              <OverlayRoot />
            </OverlayProvider>
          </RemoteImageProvider>
        </UiShapeProvider>
      </AppearanceProvider>,
    );

    const status = document.querySelector<HTMLElement>('[role="status"]');
    if (status === null) throw new Error("缺少检查状态文字");
    expect(status.textContent).toBe(PACK_CHECK_COPY.checking);

    const cancelBtn = document.querySelector<HTMLButtonElement>(`button[aria-label="${PACK_CHECK_COPY.cancelInstance(CHECKING_INST.name)}"]`);
    if (cancelBtn === null) throw new Error("缺少取消检查按钮");
    expect(document.querySelector(`button[aria-label="${LAUNCH_COPY.group(CHECKING_INST.name)}"]`)).toBeNull();

    act(() => cancelBtn.click());
    expect(cancelCheck).toHaveBeenCalledTimes(1);

    const hintEl = document.querySelector<HTMLElement>(`[aria-label="${PACK_CHECK_COPY.hintLabel}：${HINT_TEXT}"]`);
    if (hintEl === null) throw new Error("缺少最近游玩卡的入口提示");
    expect(hintEl.textContent).toBe(HINT_TEXT);

    const launchBtn = document.querySelector<HTMLButtonElement>(`button[aria-label="${LAUNCH_COPY.group(HINT_INST.name)}"]`);
    if (launchBtn === null) throw new Error("带提示的就绪卡缺少启动按钮");
    act(() => launchBtn.click());
    expect(launchHint).toHaveBeenCalledTimes(1);

    view.unmount();
  });
});
