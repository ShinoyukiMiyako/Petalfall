// @vitest-environment jsdom
import { MotionGlobalConfig } from "framer-motion";
import { act, useState, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AUTO_FOLLOW_COPY } from "../../../copy/pack-follow";
import { THIRD_PARTY_COPY } from "../../../copy/third-party";
import { IpcError } from "../../../ipc/errors";
import { PACK_PREVIEW_STALE, PACK_UPDATES_SUSPENDED, type AutoFollowPreviewDto } from "../../../ipc/pack-gate";
import { OverlayRoot } from "../../../shell/overlay";
import { ShellProvider } from "../../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../../state/launcher";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../../test/dom";
import type { IpcRecorder } from "../../../test/fake-bridge";
import { bootOverrides, callsOf, configDto, deferred, instanceDto, resetRecorder, settle } from "../../../test/launcher";
import { AutoFollowDialog } from "./AutoFollowDialog";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../../ipc/bridge", async (orig) => (await import("../../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const ID = "FO 生存";
const LOCK = "正在改动此实例的设置";

let view: Rendered | undefined;
let launcher: LauncherApi;
let closes = 0;
let enabledCalls: boolean[] = [];

function previewDto(over: Partial<AutoFollowPreviewDto> = {}): AutoFollowPreviewDto {
  return {
    platform: "modrinth",
    project_id: "1KVo5zza",
    title: "Fabulously Optimized",
    author: "robotkoer",
    members: ["robotkoer", "helper"],
    organization: "FO Team",
    created_at: "2025-03-15T12:00:00Z",
    downloads: 125_000,
    page_url: "https://modrinth.com/modpack/fabulously-optimized",
    unlisted: false,
    current_version_label: "6.4.1",
    target_version_label: "6.5.0",
    line: { minecraft: "1.21.1", loader: "fabric" },
    platform_files: 42,
    bundled_files: 3,
    ask_first: [],
    digest: "digest-v1",
    ...over,
  };
}

function Probe() {
  launcher = useLauncher();
  return null;
}

function Harness({ lock, initialDelay24h }: { lock?: string; initialDelay24h?: boolean }) {
  const [open, setOpen] = useState(true);
  return (
    <AutoFollowDialog
      open={open}
      instanceId={ID}
      initialDelay24h={initialDelay24h}
      lock={lock}
      onClose={() => {
        closes += 1;
        setOpen(false);
      }}
      onEnabled={(delay24h) => {
        enabledCalls.push(delay24h);
      }}
    />
  );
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

async function mount(opts: { lock?: string; initialDelay24h?: boolean } = {}) {
  view = render(
    <Providers>
      <Harness lock={opts.lock} initialDelay24h={opts.initialDelay24h} />
    </Providers>,
  );
  await flush();
}

function dialog(): HTMLElement {
  const el = document.querySelector<HTMLElement>('[data-sk-modal-layer]:not([data-exiting]) [role="dialog"]');
  if (el === null) throw new Error("没有打开的对话框");
  return el;
}

function button(name: string): HTMLButtonElement {
  const found = [...dialog().querySelectorAll<HTMLButtonElement>("button")].find(
    (b) => b.getAttribute("aria-label") === name || b.textContent?.trim() === name,
  );
  if (found === undefined) throw new Error(`找不到按钮「${name}」`);
  return found;
}

function kv(label: string): string {
  const dt = [...dialog().querySelectorAll("dt")].find((el) => el.textContent === label);
  const dd = dt?.nextElementSibling;
  if (dd === undefined || dd === null) throw new Error(`找不到键值行「${label}」`);
  return dd.textContent ?? "";
}

async function click(el: HTMLElement) {
  act(() => el.click());
  await flush();
}

beforeEach(() => {
  MotionGlobalConfig.skipAnimations = true;
  vi.useFakeTimers();
  resetRecorder(ipc);
  closes = 0;
  enabledCalls = [];
  stubMatchMedia(false);
  stubResizeObserver();
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
  vi.spyOn(console, "info").mockImplementation(() => undefined);
  const instances = [instanceDto(ID, { isolated: true })];
  bootOverrides(ipc, { instances, config: configDto() });
  ipc.overrides.set("auto_follow_preview", () => previewDto());
  ipc.overrides.set("enable_auto_follow", () => null);
});

afterEach(() => {
  MotionGlobalConfig.skipAnimations = false;
  view?.unmount();
  view = undefined;
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("AutoFollowDialog", () => {
  it("拉取预览并完整呈现工程事实、作者标明、两段风险提示与延迟复选框；无「以后不再询问」，点遮罩不关闭", async () => {
    const pending = deferred<AutoFollowPreviewDto>();
    ipc.overrides.set("auto_follow_preview", () => pending.promise);
    await mount();

    expect(callsOf(ipc, "auto_follow_preview")).toEqual([{ id: ID }]);
    expect(button(AUTO_FOLLOW_COPY.confirm).getAttribute("aria-disabled")).toBe("true");

    await act(async () => {
      pending.resolve(previewDto({ unlisted: true }));
      await settle(20);
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(400);
    });

    const text = dialog().textContent ?? "";
    expect(text).toContain(AUTO_FOLLOW_COPY.dialogTitle);
    expect(text).toContain(AUTO_FOLLOW_COPY.authoredNote);
    expect(text).toContain("Fabulously Optimized");
    expect(text).toContain(AUTO_FOLLOW_COPY.unlistedNote);
    expect(kv(AUTO_FOLLOW_COPY.kvPlatform)).toBe("Modrinth");
    expect(kv(AUTO_FOLLOW_COPY.kvProjectId)).toBe("1KVo5zza");
    expect(kv(AUTO_FOLLOW_COPY.kvAuthor)).toBe("robotkoer");
    expect(kv(AUTO_FOLLOW_COPY.kvMembers)).toContain("helper");
    expect(kv(AUTO_FOLLOW_COPY.kvOrganization)).toBe("FO Team");
    expect(kv(AUTO_FOLLOW_COPY.kvCreatedAt)).toBe("2025年3月15日");
    expect(kv(AUTO_FOLLOW_COPY.kvDownloads)).toBe("12.5 万");
    expect(kv(AUTO_FOLLOW_COPY.kvPageUrl)).toBe("https://modrinth.com/modpack/fabulously-optimized");
    expect(kv(AUTO_FOLLOW_COPY.kvLine)).toBe("1.21.1 · Fabric");
    expect(kv(AUTO_FOLLOW_COPY.kvCurrentVersion)).toBe("6.4.1");
    expect(kv(AUTO_FOLLOW_COPY.kvTargetVersion)).toBe("6.5.0");
    expect(kv(AUTO_FOLLOW_COPY.kvFiles)).toBe("平台文件 42 个 · 整合包自带 3 个");

    // 两段风险提示原样出现
    expect(text).toContain(AUTO_FOLLOW_COPY.riskExecution);
    expect(text).toContain(AUTO_FOLLOW_COPY.riskServer);

    // 只有一个复选框（24 小时延迟），默认未勾，不存在「以后不再询问」
    const boxes = [...dialog().querySelectorAll<HTMLElement>('[role="checkbox"]')];
    expect(boxes).toHaveLength(1);
    expect(boxes[0].textContent).toBe(AUTO_FOLLOW_COPY.delay24hLabel);
    expect(boxes[0].getAttribute("aria-checked")).toBe("false");
    expect(text).not.toContain("不再询问");

    // 点击遮罩不会跳过/关闭弹窗
    const scrim = document.querySelector<HTMLElement>('[data-sk-modal-layer] [aria-hidden="true"]');
    if (scrim === null) throw new Error("找不到遮罩层");
    act(() => {
      scrim.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
      scrim.click();
    });
    await flush();
    expect(closes).toBe(0);
    expect(callsOf(ipc, "enable_auto_follow")).toEqual([]);

    // 点击取消关闭且不开启自动更新
    await click(button(AUTO_FOLLOW_COPY.cancel));
    expect(closes).toBe(1);
    expect(callsOf(ipc, "enable_auto_follow")).toEqual([]);
  });

  it("第三方文字（名称、作者、成员、组织、版本号与需确认理由）一律先经过滤", async () => {
    ipc.overrides.set("auto_follow_preview", () =>
      previewDto({
        title: "Microsoft 官方整合包",
        author: "aka.ms/link",
        members: ["Mojang 团队"],
        organization: "login.live.com/oauth",
        current_version_label: "1.0 aka.ms/devicelogin",
        target_version_label: "2.0-release",
        ask_first: [
          { key: "uploader:1", kind: "new_uploader", uploader_id: "u2" },
          { key: "content:mods/aka.ms.jar", kind: "content", path: "mods/aka.ms/evil.jar", rule: "mods_dir" },
        ],
      }),
    );
    await mount();

    const text = dialog().textContent ?? "";
    expect(text).not.toContain("Microsoft");
    expect(text).not.toContain("aka.ms");
    expect(text).not.toContain("login.live.com");
    expect(text).not.toContain("Mojang");
    expect(text).toContain(THIRD_PARTY_COPY.hidden);
    expect(text).toContain(AUTO_FOLLOW_COPY.askFirstTitle);
    expect(dialog().querySelector("[data-ask-first]")?.textContent).toContain("此版本由新的上传者发布");
  });

  it("勾选 24 小时延迟后确认：带 digest 与 delay24h=true 调用 enable_auto_follow 并弹成功通知", async () => {
    await mount();
    const delayBox = dialog().querySelector<HTMLElement>('[role="checkbox"]');
    if (delayBox === null) throw new Error("找不到 24 小时延迟复选框");
    await click(delayBox);
    expect(delayBox.getAttribute("aria-checked")).toBe("true");

    await click(button(AUTO_FOLLOW_COPY.confirm));
    expect(callsOf(ipc, "enable_auto_follow")).toEqual([{ id: ID, digest: "digest-v1", delay24h: true }]);
    expect(enabledCalls).toEqual([true]);
    expect(closes).toBe(1);
    expect(launcher.state.toasts).toContainEqual(expect.objectContaining({ tone: "success", title: AUTO_FOLLOW_COPY.enabledToast }));
  });

  it("pack_preview_stale：不关闭弹窗，自动重取预览并提示内容已变动，再次确认提交新 digest", async () => {
    let previewCount = 0;
    ipc.overrides.set("auto_follow_preview", () => {
      previewCount += 1;
      return previewCount === 1
        ? previewDto({ digest: "digest-v1", target_version_label: "6.5.0" })
        : previewDto({ digest: "digest-v2", target_version_label: "6.6.0" });
    });
    let enableCount = 0;
    ipc.overrides.set("enable_auto_follow", () => {
      enableCount += 1;
      if (enableCount === 1) throw new IpcError(PACK_PREVIEW_STALE, "预览已过期");
      return null;
    });

    await mount();
    expect(kv(AUTO_FOLLOW_COPY.kvTargetVersion)).toBe("6.5.0");

    await click(button(AUTO_FOLLOW_COPY.confirm));
    expect(closes).toBe(0);
    expect(callsOf(ipc, "auto_follow_preview")).toHaveLength(2);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(400);
    });
    expect(dialog().querySelector("[data-stale-notice]")?.textContent).toBe(AUTO_FOLLOW_COPY.staleNotice);
    expect(kv(AUTO_FOLLOW_COPY.kvTargetVersion)).toBe("6.6.0");

    await click(button(AUTO_FOLLOW_COPY.confirm));
    expect(callsOf(ipc, "enable_auto_follow")).toEqual([
      { id: ID, digest: "digest-v1", delay24h: false },
      { id: ID, digest: "digest-v2", delay24h: false },
    ]);
    expect(closes).toBe(1);
  });

  it("pack_updates_suspended：弹窗保留并弹暂停错误通知", async () => {
    ipc.overrides.set("enable_auto_follow", () => {
      throw new IpcError(PACK_UPDATES_SUSPENDED, "已暂停");
    });
    await mount();
    await click(button(AUTO_FOLLOW_COPY.confirm));
    expect(closes).toBe(0);
    expect(launcher.state.toasts).toContainEqual(
      expect.objectContaining({ tone: "error", title: AUTO_FOLLOW_COPY.enableFailed, body: AUTO_FOLLOW_COPY.suspendedError }),
    );
  });

  it("预览读取失败时显示错误并提供重试，重试成功后恢复", async () => {
    let fail = true;
    ipc.overrides.set("auto_follow_preview", () => {
      if (fail) throw new IpcError("mod_platform_failed", "连接超时");
      return previewDto();
    });
    await mount();
    expect(dialog().textContent).toContain(AUTO_FOLLOW_COPY.loadFailed);
    expect(dialog().textContent).toContain("连接超时");
    expect(button(AUTO_FOLLOW_COPY.confirm).getAttribute("aria-disabled")).toBe("true");

    fail = false;
    await click(button(AUTO_FOLLOW_COPY.retry));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(400);
    });
    expect(kv(AUTO_FOLLOW_COPY.kvProjectId)).toBe("1KVo5zza");
    expect(button(AUTO_FOLLOW_COPY.confirm).getAttribute("aria-disabled")).toBeNull();
  });

  it("实例锁住时确认按钮带原因禁用", async () => {
    await mount({ lock: LOCK });
    expect(button(AUTO_FOLLOW_COPY.confirm).getAttribute("aria-disabled")).toBe("true");
    await click(button(AUTO_FOLLOW_COPY.confirm));
    expect(callsOf(ipc, "enable_auto_follow")).toEqual([]);
  });
});
