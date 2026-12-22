// @vitest-environment jsdom
import { MotionGlobalConfig } from "framer-motion";
import { act, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AUTO_FOLLOW_COPY } from "../../../copy/pack-follow";
import { PACK_SOURCE_COPY } from "../../../copy/pack-source";
import { IpcError } from "../../../ipc/errors";
import type { AutoFollowPreviewDto } from "../../../ipc/pack-gate";
import { OverlayRoot } from "../../../shell/overlay";
import { ShellProvider } from "../../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../../state/launcher";
import { requestAutoFollow, resetPackGate, useAutoFollowRequest } from "../../../state/pack-gate";
import type { FollowLevel, PauseReason } from "../../../state/queries/modpack";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../../test/dom";
import type { IpcRecorder } from "../../../test/fake-bridge";
import { bootOverrides, callsOf, configDto, instanceDto, resetRecorder, settle } from "../../../test/launcher";
import { MODPACK_CARD_COPY } from "../modpack/copy";
import { FollowControls } from "./FollowControls";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../../ipc/bridge", async (orig) => (await import("../../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const ID = "FO 生存";
const LOCK = "实例正在运行，无法修改设置";

let view: Rendered | undefined;
let launcher: LauncherApi;
let pendingRequest = false;

function previewDto(): AutoFollowPreviewDto {
  return {
    platform: "modrinth",
    project_id: "1KVo5zza",
    title: "Fabulously Optimized",
    author: "robotkoer",
    members: ["robotkoer"],
    organization: null,
    created_at: "2025-03-15T12:00:00Z",
    downloads: 100_000,
    page_url: "https://modrinth.com/modpack/fabulously-optimized",
    unlisted: false,
    current_version_label: "6.4.1",
    target_version_label: "6.5.0",
    line: { minecraft: "1.21.1", loader: "fabric" },
    platform_files: 40,
    bundled_files: 2,
    ask_first: [],
    digest: "digest-ctrl-1",
  };
}

function Probe() {
  launcher = useLauncher();
  pendingRequest = useAutoFollowRequest(ID);
  return null;
}

function Providers({ children }: { children: ReactNode }) {
  return (
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          {children}
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>
  );
}

const flush = () =>
  act(async () => {
    await settle(20);
  });

async function mount(props: { level?: FollowLevel; paused?: PauseReason | null; delistedNoted?: boolean; delay24h?: boolean; lock?: string } = {}) {
  view = render(
    <Providers>
      <FollowControls
        instanceId={ID}
        level={props.level ?? "prompt"}
        paused={props.paused ?? null}
        delistedNoted={props.delistedNoted}
        delay24h={props.delay24h}
        lock={props.lock}
      />
    </Providers>,
  );
  await flush();
}

function selectTrigger(): HTMLButtonElement {
  const el = document.querySelector<HTMLButtonElement>(`[role="combobox"][aria-label="${MODPACK_CARD_COPY.followLabel}"]`);
  if (el === null) throw new Error("找不到跟随级别下拉");
  return el;
}

function option(label: string): HTMLElement {
  const found = [...document.querySelectorAll<HTMLElement>('[data-side]:not([data-exiting]) [role="option"]')].find((el) =>
    el.textContent?.startsWith(label),
  );
  if (found === undefined) throw new Error(`找不到选项「${label}」`);
  return found;
}

function openDialog(): HTMLElement | null {
  return document.querySelector<HTMLElement>('[data-sk-modal-layer]:not([data-exiting]) [role="dialog"]');
}

function buttonIn(root: ParentNode, name: string): HTMLButtonElement {
  const found = [...root.querySelectorAll<HTMLButtonElement>("button")].find(
    (b) => b.getAttribute("aria-label") === name || b.textContent?.trim() === name,
  );
  if (found === undefined) throw new Error(`找不到按钮「${name}」`);
  return found;
}

async function click(el: HTMLElement) {
  act(() => el.click());
  await flush();
}

beforeEach(() => {
  MotionGlobalConfig.skipAnimations = true;
  vi.useFakeTimers();
  resetRecorder(ipc);
  resetPackGate();
  pendingRequest = false;
  stubMatchMedia(false);
  stubResizeObserver();
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
  vi.spyOn(console, "info").mockImplementation(() => undefined);
  const instances = [instanceDto(ID, { isolated: true })];
  bootOverrides(ipc, { instances, config: configDto() });
  ipc.overrides.set("set_modpack_follow_level", () => null);
  ipc.overrides.set("auto_follow_preview", () => previewDto());
  ipc.overrides.set("enable_auto_follow", () => null);
  ipc.overrides.set("set_auto_follow_delay", () => null);
});

afterEach(() => {
  MotionGlobalConfig.skipAnimations = false;
  view?.unmount();
  view = undefined;
  resetPackGate();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("FollowControls", () => {
  it("选择「自动」时打开确认页而不直接改级别；确认后调用 enable_auto_follow", async () => {
    await mount({ level: "prompt" });
    expect(document.querySelector('[role="switch"]')).toBeNull();

    await click(selectTrigger());
    await click(option(MODPACK_CARD_COPY.follow.auto));

    expect(callsOf(ipc, "set_modpack_follow_level")).toEqual([]);
    const dlg = openDialog();
    expect(dlg).not.toBeNull();
    expect(selectTrigger().textContent).toBe(MODPACK_CARD_COPY.follow.prompt);

    await click(buttonIn(dlg!, AUTO_FOLLOW_COPY.confirm));
    expect(callsOf(ipc, "enable_auto_follow")).toEqual([{ id: ID, digest: "digest-ctrl-1", delay24h: false }]);
    expect(openDialog()).toBeNull();
  });

  it("离开「自动」切回「提示」或「不跟随」：直接走 set_modpack_follow_level，失败时退回原值", async () => {
    await mount({ level: "auto" });
    await click(selectTrigger());
    await click(option(MODPACK_CARD_COPY.follow.prompt));
    expect(openDialog()).toBeNull();
    expect(callsOf(ipc, "set_modpack_follow_level")).toEqual([{ id: ID, level: "prompt" }]);

    ipc.overrides.set("set_modpack_follow_level", () => {
      throw new IpcError("io", "无法写入订阅文件");
    });
    await click(selectTrigger());
    await click(option(MODPACK_CARD_COPY.follow.none));
    expect(selectTrigger().textContent).toBe(MODPACK_CARD_COPY.follow.auto);
    expect(launcher.state.toasts).toContainEqual(
      expect.objectContaining({ tone: "error", title: MODPACK_CARD_COPY.actionError.follow, body: "无法写入订阅文件" }),
    );
  });

  it("「自动」级别显示 24 小时延迟开关：切换调 set_auto_follow_delay，失败回退并提示", async () => {
    await mount({ level: "auto", delay24h: false });
    const toggle = document.querySelector<HTMLButtonElement>('[role="switch"]');
    if (toggle === null) throw new Error("找不到 24 小时延迟开关");
    expect(toggle.getAttribute("aria-checked")).toBe("false");
    expect(toggle.textContent).toContain(AUTO_FOLLOW_COPY.delay24hToggle);

    await click(toggle);
    expect(callsOf(ipc, "set_auto_follow_delay")).toEqual([{ id: ID, delay24h: true }]);
    expect(toggle.getAttribute("aria-checked")).toBe("true");

    ipc.overrides.set("set_auto_follow_delay", () => {
      throw new IpcError("io", "磁盘只读");
    });
    await click(toggle);
    expect(toggle.getAttribute("aria-checked")).toBe("true");
    expect(launcher.state.toasts).toContainEqual(
      expect.objectContaining({ tone: "error", title: AUTO_FOLLOW_COPY.delaySaveFailed, body: "磁盘只读" }),
    );
  });

  it("「自动」级别暂停时显示原因与「恢复自动更新」，点击后打开确认页；「不跟随」时不显示暂停行", async () => {
    await mount({ level: "auto", paused: "rollback" });
    const pausedRow = document.querySelector<HTMLElement>('[data-follow-paused="rollback"]');
    expect(pausedRow?.textContent).toContain(MODPACK_CARD_COPY.pausedReason.rollback);
    expect(pausedRow?.textContent).not.toContain(MODPACK_CARD_COPY.resumeFollow);
    await click(buttonIn(pausedRow!, AUTO_FOLLOW_COPY.resumeAuto));
    expect(openDialog()).not.toBeNull();

    view?.unmount();
    await mount({ level: "none", paused: "rollback" });
    expect(document.querySelector("[data-follow-paused]")).toBeNull();
  });

  it("因撤下而暂停：另有提示写明撤下时这一行只留标题与恢复按钮，别的暂停原因照写", async () => {
    const row = () => document.querySelector("[data-follow-paused]")?.textContent;
    await mount({ paused: "delisted" });
    expect(row()).toBe(`${MODPACK_CARD_COPY.pausedTitle}${PACK_SOURCE_COPY.pausedDelisted("modrinth")}${MODPACK_CARD_COPY.resumeFollow}`);

    view?.unmount();
    await mount({ paused: "delisted", delistedNoted: true });
    expect(row()).toBe(`${MODPACK_CARD_COPY.pausedTitle}${MODPACK_CARD_COPY.resumeFollow}`);

    view?.unmount();
    await mount({ paused: "rollback", delistedNoted: true });
    expect(row()).toBe(`${MODPACK_CARD_COPY.pausedTitle}${MODPACK_CARD_COPY.pausedReason.rollback}${MODPACK_CARD_COPY.resumeFollow}`);
  });

  it("「提示」级别暂停时显示「恢复跟随」：点击只把级别再设为「提示」以清掉暂停，不打开确认页，失败时提示", async () => {
    await mount({ level: "prompt", paused: "rollback" });
    const pausedRow = document.querySelector<HTMLElement>('[data-follow-paused="rollback"]');
    expect(pausedRow?.textContent).toContain(MODPACK_CARD_COPY.resumeFollow);
    expect(pausedRow?.textContent).not.toContain(AUTO_FOLLOW_COPY.resumeAuto);

    await click(buttonIn(pausedRow!, MODPACK_CARD_COPY.resumeFollow));
    expect(callsOf(ipc, "set_modpack_follow_level")).toEqual([{ id: ID, level: "prompt" }]);
    expect(callsOf(ipc, "enable_auto_follow")).toEqual([]);
    expect(openDialog()).toBeNull();
    expect(selectTrigger().textContent).toBe(MODPACK_CARD_COPY.follow.prompt);

    ipc.overrides.set("set_modpack_follow_level", () => {
      throw new IpcError("io", "无法写入订阅文件");
    });
    await click(buttonIn(pausedRow!, MODPACK_CARD_COPY.resumeFollow));
    expect(launcher.state.toasts).toContainEqual(
      expect.objectContaining({ tone: "error", title: MODPACK_CARD_COPY.actionError.resumeFollow, body: "无法写入订阅文件" }),
    );
  });

  it("useAutoFollowRequest 为真时自动打开确认页并清除请求", async () => {
    await mount({ level: "prompt" });
    expect(openDialog()).toBeNull();

    act(() => {
      requestAutoFollow(ID);
    });
    await flush();

    expect(openDialog()).not.toBeNull();
    expect(pendingRequest).toBe(false);
  });

  it("实例锁住时下拉、延迟开关与恢复按钮均不可操作", async () => {
    await mount({ level: "auto", paused: "team_changed", lock: LOCK });
    expect(selectTrigger().disabled).toBe(true);
    const toggle = document.querySelector<HTMLButtonElement>('[role="switch"]');
    expect(toggle?.getAttribute("aria-disabled")).toBe("true");
    const resume = buttonIn(document, AUTO_FOLLOW_COPY.resumeAuto);
    expect(resume.getAttribute("aria-disabled")).toBe("true");

    await click(resume);
    expect(openDialog()).toBeNull();
    await click(toggle!);
    expect(callsOf(ipc, "set_auto_follow_delay")).toEqual([]);

    view?.unmount();
    await mount({ level: "prompt", paused: "team_changed", lock: LOCK });
    expect(buttonIn(document, MODPACK_CARD_COPY.resumeFollow).getAttribute("aria-disabled")).toBe("true");
  });
});
