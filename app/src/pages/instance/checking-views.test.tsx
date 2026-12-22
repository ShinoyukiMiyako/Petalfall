// @vitest-environment jsdom
// 实例详情页（头图、概览横幅与存档直达、崩溃页、页级标签）接入启动前检查视图的测试。
import { act, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { PACK_CHECK_COPY } from "../../copy/pack-follow";
import { instanceFromDto, type InstanceSummary } from "../../domain/adapt";
import type { LaunchView } from "../../launch/launchView";
import type { LaunchEntry } from "../../launch/useLaunch";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider } from "../../state/launcher";
import type { CrashReportDto, InstanceContentDto, ModUpdatesDto } from "../../state/queries/instance";
import type { ResourceResult } from "../../state/resource";
import { render, stubMatchMedia, stubResizeObserver } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, instanceDto, resetRecorder, settle } from "../../test/launcher";
import { RemoteImageProvider } from "../../ui/remote-image";
import { CrashTab } from "./CrashTab";
import { Hero } from "./Hero";
import { OverviewTab } from "./OverviewTab";
import type { InstanceOps } from "./ops";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const mockLaunch = vi.hoisted(() => ({ current: null as LaunchEntry | null }));
vi.mock("../../launch/useLaunch", () => ({
  useLaunch: () => {
    if (mockLaunch.current === null) throw new Error("测试未配置 useLaunch 返回值");
    return mockLaunch.current;
  },
}));
vi.mock("../../launch/LaunchCapsule", () => ({
  LaunchCapsule: ({ instanceId }: { instanceId: string }) => <div data-capsule={instanceId} />,
}));

const NOW = new Date(2026, 11, 2, 12, 0, 0).getTime();
const INST_DTO = instanceDto("整合包实例", {
  loaders: [{ kind: "fabric", version: "0.16.10" }],
  modpack: { platform: "modrinth", project_id: "fo", version_id: "v1", name: "Fabulously Optimized", version: "6.4.1" },
  last_played_at: NOW - 3600_000,
  world_count: 1,
});
const INST: InstanceSummary = instanceFromDto(INST_DTO, { pins: [], busyTaskInstanceIds: new Set() });

function makeEntry(overrides: Partial<LaunchEntry> = {}): LaunchEntry {
  return {
    instance: INST,
    view: { kind: "checking", since: NOW },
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

function makeOps(): InstanceOps {
  return {
    locks: { rename: null, delete: null, repair: null, mods: null, launch: null, move: null, clone: null, upgrade: null },
    work: null,
    busy: false,
    installing: false,
    nameError: () => null,
    nameNote: () => null,
    rename: async () => true,
    togglePin: vi.fn(),
    openFolder: vi.fn(),
    folderReason: () => undefined,
    settingsReason: undefined,
    exportReason: undefined,
    publishReason: undefined,
    exportSavesReason: undefined,
    moveReason: undefined,
    cloneReason: undefined,
    upgradeReason: undefined,
    addLoaderLockReason: undefined,
    repairReason: undefined,
    shortcutReason: undefined,
    createShortcut: vi.fn(),
    modpackUpdateReason: undefined,
    updateHoldReason: undefined,
    modsReason: undefined,
    repair: vi.fn(),
    reinstallLoader: vi.fn(),
    remove: vi.fn(),
  };
}

function Providers({ children }: { children: ReactNode }) {
  return (
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <LauncherProvider>
        <ShellProvider>
          <RemoteImageProvider resolve={(url) => Promise.resolve(url)}>
            {children}
            <OverlayRoot />
          </RemoteImageProvider>
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>
  );
}

beforeEach(() => {
  vi.useFakeTimers({ now: NOW });
  resetRecorder(ipc);
  stubMatchMedia(false);
  stubResizeObserver();
  stubCanvas();
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  bootOverrides(ipc, { instances: [INST_DTO] });
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("get_upgrade_record", () => null);
  ipc.overrides.set("check_modpack_update", () => ({ kind: "not_checked" }));
  ipc.overrides.set("modpack_sync_status", () => ({
    subscription: null,
    managed_mods: [],
    pending: null,
    backups: [],
    last_check: null,
  }));
  ipc.overrides.set("list_instance_content", () => ({
    resource_packs: [],
    shader_packs: [],
    worlds: [{ dir_name: "w1", level_status: "ok", level_error: null, name: "主世界", mode: "survival", last_played: NOW - 60_000, game_version: null, size_bytes: 1024, modified_at: null }],
  } satisfies InstanceContentDto));
  ipc.overrides.set("list_mods", () => []);
  ipc.overrides.set("get_instance_settings", () => ({
    description: null,
    cover: null,
    cover_image: null,
    background: "follow",
    background_image: null,
    isolation: "follow_global",
    memory_mb: null,
    java: "auto",
    jvm_args: "",
    resolution: { width: 854, height: 480 },
    fullscreen: false,
    window_follows_global: null,
  }));
  ipc.overrides.set("detect_java", () => []);
  ipc.overrides.set("memory_advice", () => ({
    version_id: INST.id,
    total_mb: 16384,
    available_mb: 8192,
    recommended_mb: 4096,
    min_mb: 2048,
    max_mb: 8192,
    basis: "modpack",
    mod_count: 10,
    pack_recommended_mb: 4096,
  }));
});

afterEach(() => {
  mockLaunch.current = null;
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const flush = () =>
  act(async () => {
    await settle(20);
  });

describe("实例详情页：启动前检查视图", () => {
  it("头图：checking 视图下显示「检查更新中」状态标签，就绪视图下不显示", async () => {
    const checking: LaunchView = { kind: "checking", since: NOW };
    const ready: LaunchView = { kind: "ready", admission: null };
    const rendered = render(
      <Providers>
        <Hero inst={INST} queryId={INST.id} ops={makeOps()} view={checking} crashActive={false} renaming={false} onRenamingChange={vi.fn()} />
      </Providers>,
    );
    await flush();
    expect(document.body.textContent).toContain(PACK_CHECK_COPY.shortStatus);
    rendered.unmount();

    const renderedReady = render(
      <Providers>
        <Hero inst={INST} queryId={INST.id} ops={makeOps()} view={ready} crashActive={false} renaming={false} onRenamingChange={vi.fn()} />
      </Providers>,
    );
    await flush();
    expect(document.body.textContent).not.toContain(PACK_CHECK_COPY.shortStatus);
    renderedReady.unmount();
  });

  it("概览：checking 视图显示检查横幅并支持跳过与取消；存档行「进入」按钮带原因禁用", async () => {
    const skipCheck = vi.fn();
    const cancelCheck = vi.fn();
    mockLaunch.current = makeEntry({ skipCheck, cancelCheck });
    const noCrash: ResourceResult<CrashReportDto | null> = { status: "ready", data: null, error: null, refreshing: false, reload: vi.fn(), refresh: vi.fn() };
    const noUpdates: ResourceResult<ModUpdatesDto> = { status: "ready", data: { checked: [], candidates: [] }, error: null, refreshing: false, reload: vi.fn(), refresh: vi.fn() };

    const rendered = render(
      <Providers>
        <OverviewTab
          inst={INST}
          queryId={INST.id}
          ops={makeOps()}
          view={{ kind: "checking", since: NOW }}
          crash={noCrash}
          crashAt={null}
          crashActive={false}
          updates={noUpdates}
          onTab={vi.fn()}
          openModpackHistory={false}
          onModpackHistoryOpened={vi.fn()}
        />
      </Providers>,
    );
    await flush();

    expect(document.body.textContent).toContain(PACK_CHECK_COPY.title);
    expect(document.body.textContent).toContain(PACK_CHECK_COPY.checking);

    const buttons = [...document.querySelectorAll<HTMLButtonElement>("button")];
    const skipBtn = buttons.find((b) => b.textContent === PACK_CHECK_COPY.skip);
    const cancelBtn = buttons.find((b) => b.textContent === PACK_CHECK_COPY.cancel);
    if (skipBtn === undefined || cancelBtn === undefined) throw new Error("概览检查横幅缺少跳过检查或取消按钮");

    act(() => skipBtn.click());
    expect(skipCheck).toHaveBeenCalledTimes(1);
    act(() => cancelBtn.click());
    expect(cancelCheck).toHaveBeenCalledTimes(1);

    const enterBtn = document.querySelector<HTMLButtonElement>('button[aria-label="进入「主世界」"]');
    if (enterBtn === null) throw new Error("缺少存档「进入」按钮");
    expect(enterBtn.getAttribute("aria-disabled")).toBe("true");
    act(() => {
      enterBtn.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tipId = enterBtn.getAttribute("aria-describedby");
    if (tipId === null) throw new Error("存档「进入」按钮悬停后没有原因提示气泡");
    expect(document.getElementById(tipId)?.textContent).toBe(`进入「主世界」${PACK_CHECK_COPY.busyReason}`);

    rendered.unmount();
  });

  it("崩溃页：checking 视图下摘要卡顶部显示正在检查整合包更新，不误显示过期提示", async () => {
    const report: CrashReportDto = {
      at: NOW - 60_000,
      exit_code: 1,
      session_started_at: NOW - 120_000,
      log_path: "D:/mc/logs/latest.log",
      diagnoses: [],
      suspects: [],
      java: { major: 21, path: "C:/jdk/bin/java.exe", is_64bit: true },
      max_memory_mb: 4096,
      warnings: [],
      exit_code_note: null,
      scanned_files: [],
    };
    const crashResult: ResourceResult<CrashReportDto | null> = { status: "ready", data: report, error: null, refreshing: false, reload: vi.fn(), refresh: vi.fn() };

    const rendered = render(
      <Providers>
        <CrashTab
          inst={INST}
          queryId={INST.id}
          ops={makeOps()}
          view={{ kind: "checking", since: NOW }}
          crash={crashResult}
          crashActive={true}
          onTab={vi.fn()}
          onRename={vi.fn()}
        />
      </Providers>,
    );
    await flush();

    expect(document.body.textContent).toContain(PACK_CHECK_COPY.checking);
    expect(document.body.textContent).not.toContain("此后已正常启动过");
    expect(document.body.textContent).not.toContain("游戏正在运行");

    rendered.unmount();
  });
});
