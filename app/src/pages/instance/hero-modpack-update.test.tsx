// @vitest-environment jsdom
// @module-tag heavy-page
// 实例详情头图的「有新版本」标签：打开页面时由头图发起整合包的新版本检查，查到同一条版本线上的新版本才亮；
// 已是最新、只有别的版本线上有新版本、检查失败时不亮；不检查的实例（CurseForge、本地文件、非整合包）一次都不问。
// 「版本已撤下」「版本已标记为恶意」标签：每个标签页下都亮，重查失败时照留。
import { act, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { IpcError } from "../../ipc/errors";
import type { InstanceDto, InstanceModpackDto, InstanceSettingsDto } from "../../ipc/instances";
import type { ModpackUpdateCheckDto, ModpackVersionBriefDto } from "../../ipc/modpack";
import type { FollowLevel, ModpackSyncStatusDto } from "../../ipc/modpack-sync";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider, useNav, type NavApi } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider } from "../../state/launcher";
import { modpackUpdateKey } from "../../state/queries/modpack-follow";
import { resources } from "../../state/resource";
import { routeKey, type InstanceTab } from "../../state/route";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, callsOf, instanceDto, memoryAdviceDto, resetRecorder, settle } from "../../test/launcher";
import { RemoteImageProvider } from "../../ui/remote-image";
import { HERO_COPY } from "./copy";
import InstancePage from "./index";
import { MODPACK_CARD_COPY } from "./modpack/copy";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const ID = "优化整合包";
const NOW = new Date(2026, 11, 2, 12, 0, 0).getTime();
const SETTINGS: InstanceSettingsDto = {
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
};
const MODRINTH_PACK: InstanceModpackDto = { platform: "modrinth", project_id: "1KVo5zza", version_id: "fo-620", name: "Fabulously Optimized", version: "6.2.0" };
/** 检查要先读到跟随级别；用例默认「提示」。 */
let followLevel: FollowLevel;
let delisted: ModpackSyncStatusDto["delisted"];
function syncStatus(): ModpackSyncStatusDto {
  return {
    ledger: "import",
    platform: "modrinth",
    project_id: "1KVo5zza",
    current: { version_id: "fo-620", version_number: "6.2.0", name: "Fabulously Optimized 6.2.0", published_at: "2026-10-01T08:00:00Z" },
    minecraft: "1.21.1",
    loader: { kind: "fabric", version: "0.16.10" },
    pack_sha512_known: true,
    level: followLevel,
    paused: null,
    delisted,
    modified_versions: [],
    pending: null,
    backups: { pack: [], player_bytes: 0, total_bytes: 0 },
    rollback_target: null,
    managed_mods: [],
  };
}

function brief(versionNumber: string, gameVersion: string): ModpackVersionBriefDto {
  return {
    version_id: `fo-${versionNumber}`,
    version_number: versionNumber,
    name: `Fabulously Optimized ${versionNumber}`,
    release_channel: "release",
    date_published: "2026-11-30T08:00:00Z",
    game_versions: [gameVersion],
    loaders: ["fabric"],
  };
}

let view: Rendered | undefined;
let nav: NavApi;
let instance: InstanceDto;
/** check_modpack_update 依次给出的结局：Error 实例按失败抛出，其余原样作为返回值。 */
let outcomes: (ModpackUpdateCheckDto | Error)[];

function Probe() {
  nav = useNav();
  return null;
}

function Routed() {
  const { route } = useNav();
  return route.page === "instance" ? <InstancePage key={routeKey(route)} route={route} /> : null;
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

const flush = () =>
  act(async () => {
    await settle(20);
  });

async function open(tab: InstanceTab = "overview") {
  view = render(
    <Providers>
      <Probe />
      <Routed />
    </Providers>,
  );
  await flush();
  act(() => nav.go({ page: "instance", id: ID, tab }));
  await flush();
}

/** 头图文字列（眉题、名称与标签行）：概览的整合包卡也写「有新版本」，只在头图里找。 */
function heroText(): HTMLElement {
  const name = document.querySelector("h1");
  if (name === null || name.parentElement === null) throw new Error("页面上没有头图的名称");
  return name.parentElement;
}

/** 头图标签行里在场的「有新版本」标签。退场中的标签带 inert，不算。 */
function newerTags(): HTMLElement[] {
  return [...heroText().querySelectorAll<HTMLElement>("[data-tone]")].filter((el) => el.textContent === MODPACK_CARD_COPY.newerTag && el.closest("[inert]") === null);
}

/** 头图标签行里在场的危险色标签文字。 */
function dangerTags(): (string | null)[] {
  return [...heroText().querySelectorAll<HTMLElement>('[data-tone="danger"]')].filter((el) => el.closest("[inert]") === null).map((el) => el.textContent);
}

const checks = () => callsOf(ipc, "check_modpack_update");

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
  instance = instanceDto(ID, { loaders: [{ kind: "fabric", version: "0.16.10" }], modpack: MODRINTH_PACK });
  outcomes = [];
  followLevel = "prompt";
  delisted = null;
  bootOverrides(ipc, { instances: [instance] });
  ipc.overrides.set("list_instances", () => [instance]);
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("get_instance_settings", () => SETTINGS);
  ipc.overrides.set("list_mods", () => []);
  ipc.overrides.set("check_updates", () => ({ checked: [], candidates: [] }));
  ipc.overrides.set("list_instance_content", () => ({ resource_packs: [], shader_packs: [], worlds: [] }));
  ipc.overrides.set("memory_advice", () => memoryAdviceDto({ version_id: ID }));
  ipc.overrides.set("last_crash", () => null);
  ipc.overrides.set("last_launch_log", () => null);
  ipc.overrides.set("list_history", () => []);
  ipc.overrides.set("rollback_checks", () => []);
  ipc.overrides.set("modpack_sync_status", () => syncStatus());
  ipc.overrides.set("check_modpack_update", () => {
    const next = outcomes.shift();
    if (next === undefined) throw new Error("check_modpack_update 被调用的次数超出用例的预期");
    if (next instanceof Error) throw next;
    return next;
  });
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("头图的「有新版本」标签", () => {
  it.each<InstanceTab>(["overview", "mods"])("停在%s标签打开实例页：头图发起一次检查，查到同一条线上的新版本时亮出强调色标签", async (tab) => {
    outcomes = [{ kind: "checked", checked_at_ms: NOW, newer: brief("6.3.0", "1.21.1"), other_line: null, current_listed: true }];
    await open(tab);
    expect(checks()).toEqual([{ versionId: ID }]);
    const tags = newerTags();
    expect(tags).toHaveLength(1);
    expect(tags[0].getAttribute("data-tone")).toBe("accent");
  });

  it("已是最新：不亮标签", async () => {
    outcomes = [{ kind: "checked", checked_at_ms: NOW, newer: null, other_line: null, current_listed: true }];
    await open();
    expect(checks()).toEqual([{ versionId: ID }]);
    expect(newerTags()).toEqual([]);
  });

  it("只有别的版本线上有新版本：不亮标签", async () => {
    outcomes = [{ kind: "checked", checked_at_ms: NOW, newer: null, other_line: brief("7.0.0", "1.21.4"), current_listed: true }];
    await open();
    expect(checks()).toEqual([{ versionId: ID }]);
    expect(newerTags()).toEqual([]);
  });

  it("跟随级别为「不跟随」：打开实例页不发检查，不亮标签", async () => {
    followLevel = "none";
    await open();
    expect(callsOf(ipc, "modpack_sync_status").length).toBeGreaterThan(0);
    expect(checks()).toEqual([]);
    expect(newerTags()).toEqual([]);
  });

  it("当前版本在平台上查不到：不亮标签", async () => {
    outcomes = [{ kind: "current_missing", checked_at_ms: NOW }];
    await open();
    expect(checks()).toEqual([{ versionId: ID }]);
    expect(newerTags()).toEqual([]);
  });

  it.each([
    ["连不上平台", new IpcError("network_failed", "请求 Modrinth 失败：连接被拒绝", { network: "connect" })],
    ["平台回了错误", new IpcError("network_failed", "Modrinth 返回 HTTP 500")],
  ])("检查失败（%s）：不亮标签", async (_label, error) => {
    outcomes = [error];
    await open();
    expect(checks()).toEqual([{ versionId: ID }]);
    expect(newerTags()).toEqual([]);
  });

  it("上次查到新版本、这次重查失败：标签收起，不拿上一次的结论接着亮", async () => {
    outcomes = [
      { kind: "checked", checked_at_ms: NOW, newer: brief("6.3.0", "1.21.1"), other_line: null, current_listed: true },
      new IpcError("network_failed", "请求 Modrinth 失败：连接超时", { network: "timeout" }),
    ];
    await open();
    expect(newerTags()).toHaveLength(1);
    act(() => resources.reload(modpackUpdateKey(ID)));
    await flush();
    expect(checks()).toEqual([{ versionId: ID }, { versionId: ID }]);
    expect(newerTags()).toEqual([]);
  });

  it("CurseForge 整合包：打开实例页同样检查更新，查到同线新版本时亮出强调色标签", async () => {
    instance = { ...instance, modpack: { platform: "curseforge", project_id: "285109", version_id: "4", name: "RLCraft", version: "2.9.3" } };
    outcomes = [{ kind: "checked", checked_at_ms: NOW, newer: brief("2.9.4", "1.21.1"), other_line: null, current_listed: true }];
    await open();
    expect(checks()).toEqual([{ versionId: ID }]);
    const tags = newerTags();
    expect(tags).toHaveLength(1);
    expect(tags[0].getAttribute("data-tone")).toBe("accent");
  });

  it.each<[string, InstanceModpackDto | null]>([
    ["从本地文件导入的整合包", { platform: null, project_id: null, version_id: null, name: "空岛生存", version: null }],
    ["不是整合包的实例", null],
  ])("%s：一次都不检查，也不亮标签", async (_label, modpack) => {
    instance = { ...instance, modpack };
    await open();
    expect(heroText().textContent).toContain(ID);
    expect(checks()).toEqual([]);
    expect(newerTags()).toEqual([]);
  });
});

describe("头图的「版本已撤下」与「版本已标记为恶意」标签", () => {
  const signal = { kind: "version", version_id: "fo-620", seen_at: NOW } as const;

  it("检查时查不到当前版本并记下信号：标签亮出，不在概览页也亮", async () => {
    outcomes = [{ kind: "current_missing", checked_at_ms: NOW }];
    ipc.overrides.set("check_modpack_update", () => {
      delisted = signal;
      return outcomes.shift();
    });
    await open("mods");
    expect(checks()).toEqual([{ versionId: ID }]);
    expect(dangerTags()).toEqual([HERO_COPY.packTakenDown]);
  });

  it("「不跟随」的实例不发检查，之前记下的撤下信号照样亮标签", async () => {
    followLevel = "none";
    delisted = signal;
    await open();
    expect(checks()).toEqual([]);
    expect(dangerTags()).toEqual([HERO_COPY.packTakenDown]);
  });

  it("平台标记为恶意：只写恶意，重查失败时照留", async () => {
    delisted = signal;
    outcomes = [
      { kind: "platform_malware", checked_at_ms: NOW, version_id: "fo-620" },
      new IpcError("network_failed", "请求 Modrinth 失败：连接超时", { network: "timeout" }),
    ];
    await open();
    expect(dangerTags()).toEqual([HERO_COPY.packMalware]);
    act(() => resources.reload(modpackUpdateKey(ID)));
    await flush();
    expect(checks()).toHaveLength(2);
    expect(dangerTags()).toEqual([HERO_COPY.packMalware]);
  });

  it("当前版本仍在平台上：不亮", async () => {
    outcomes = [{ kind: "checked", checked_at_ms: NOW, newer: null, other_line: null, current_listed: true }];
    await open();
    expect(dangerTags()).toEqual([]);
  });
});
