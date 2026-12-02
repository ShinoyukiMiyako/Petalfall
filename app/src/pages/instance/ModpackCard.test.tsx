// @vitest-environment jsdom
// @module-tag heavy-page
import { act, type ReactNode } from "react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import type { ProjectDetail } from "../../ipc/discover";
import { IpcError } from "../../ipc/errors";
import type { InstanceModpackDto, InstanceSettingsDto, TemplateInfoDto } from "../../ipc/instances";
import type { ModpackUpdateCheckDto, ModpackVersionBriefDto } from "../../ipc/modpack";
import type { ModpackSyncStatusDto } from "../../ipc/modpack-sync";
import { setBlockCatalog } from "../../mc/catalog";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider, useNav, type NavApi } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../state/launcher";
import { invalidate } from "../../state/resource";
import { routeKey } from "../../state/route";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, callsOf, configDto, deferred, instanceDto, memoryAdviceDto, resetRecorder, settle } from "../../test/launcher";
import { RemoteImageProvider } from "../../ui/remote-image";
import InstancePage from "./index";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const ID = "樱花整合包";
const PROJECT_ID = "AANobbMI";
const PAGE_URL = "https://modrinth.com/modpack/fabulously-optimized";
const MODRINTH_PACK: InstanceModpackDto = { platform: "modrinth", project_id: PROJECT_ID, version_id: "v500", name: "Fabulously Optimized", version: "5.0.0" };
const FIVE_MINUTES_MS = 5 * 60_000;

let view: Rendered | undefined;
let nav: NavApi;
let launcher: LauncherApi;

const NO_TEMPLATE: TemplateInfoDto = { present: false, files: [], source_instance: null, saved_at: null, enabled: true };

const SETTINGS: InstanceSettingsDto = {
  description: null,
  cover: "grass_block",
  cover_image: null,
  background: "follow",
  background_image: null,
  isolation: "follow_global",
  memory_mb: null,
  java: "auto",
  jvm_args: "",
  resolution: { width: 854, height: 480 },
  fullscreen: false,
};

function Probe() {
  nav = useNav();
  launcher = useLauncher();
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

/** 以这份整合包记录建实例，打开它的概览页。 */
async function openOverview(modpack: InstanceModpackDto) {
  const instances = [instanceDto(ID, { loaders: [{ kind: "fabric", version: "0.16.10" }], modpack })];
  bootOverrides(ipc, { instances, config: configDto() });
  ipc.overrides.set("list_instances", () => instances);
  view = render(
    <Providers>
      <Probe />
      <Routed />
    </Providers>,
  );
  await flush();
  act(() => nav.go({ page: "instance", id: ID, tab: "overview" }));
  await flush();
}

function textOf(node: Node): string {
  const t = node.textContent;
  if (t === null) throw new Error("节点没有文本内容");
  return t;
}

/** 整合包卡（标题为「整合包」的那张卡片）。 */
function card(): HTMLElement {
  const heading = [...document.querySelectorAll("h3")].find((h) => h.textContent === "整合包");
  const found = heading?.closest<HTMLElement>('[class*="card"]');
  if (found === undefined || found === null) throw new Error("找不到整合包卡");
  return found;
}

/** 卡里某个键对应的值。 */
function kv(label: string): string {
  const key = [...card().querySelectorAll("dt")].find((dt) => dt.textContent === label);
  const value = key?.nextElementSibling;
  if (value === undefined || value === null) throw new Error(`整合包卡里没有「${label}」这一行`);
  return textOf(value);
}

function kvLabels(): string[] {
  return [...card().querySelectorAll("dt")].map(textOf);
}

/** 「更新」下面的补充行，按先后。 */
function notes(): string[] {
  return [...card().querySelectorAll("p")].map(textOf);
}

function checkButton(): HTMLButtonElement | null {
  return card().querySelector<HTMLButtonElement>('button[aria-label="检查更新"], button[aria-label="正在检查更新…"]');
}

function buttonByText(name: string): HTMLButtonElement | undefined {
  return [...card().querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === name);
}

async function click(el: HTMLElement) {
  act(() => el.click());
  await flush();
}

function version(overrides: Partial<ModpackVersionBriefDto>): ModpackVersionBriefDto {
  return {
    version_id: "v501",
    version_number: "5.0.1",
    name: "Fabulously Optimized 5.0.1",
    release_channel: "release",
    date_published: "2026-11-30T00:00:00Z",
    game_versions: ["1.21.1"],
    loaders: ["fabric"],
    ...overrides,
  };
}

/** 五分钟前查过的一次结果。 */
function checked(newer: ModpackVersionBriefDto | null, otherLine: ModpackVersionBriefDto | null): ModpackUpdateCheckDto {
  return { kind: "checked", checked_at_ms: Date.now() - FIVE_MINUTES_MS, newer, other_line: otherLine, current_listed: true };
}

function projectDetailDto(pageUrl: string | null): ProjectDetail {
  return {
    platform: "modrinth",
    project_id: PROJECT_ID,
    slug: "fabulously-optimized",
    title: "Fabulously Optimized",
    summary: "",
    body: "",
    body_format: "markdown",
    author: null,
    downloads: 0,
    follows: null,
    icon_url: null,
    gallery: [],
    hue: null,
    categories: [],
    resource_type: "modpack",
    loaders: ["fabric"],
    game_versions: ["1.21.1"],
    date_published: null,
    date_modified: null,
    page_url: pageUrl,
    source_url: null,
    issues_url: null,
    wiki_url: null,
    latest_version: null,
    dependencies: [],
    distribution_allowed: true,
  };
}

beforeAll(async () => {
  await import("../../ipc/mock");
});

beforeEach(() => {
  vi.useFakeTimers();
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
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
  vi.spyOn(console, "info").mockImplementation(() => undefined);
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("get_instance_settings", () => SETTINGS);
  ipc.overrides.set("list_mods", () => []);
  ipc.overrides.set("check_updates", () => []);
  ipc.overrides.set("list_instance_content", () => ({ resource_packs: [], shader_packs: [], worlds: [] }));
  ipc.overrides.set("detect_java", () => []);
  ipc.overrides.set("memory_advice", () => memoryAdviceDto({ version_id: ID }));
  ipc.overrides.set("last_crash", () => null);
  ipc.overrides.set("last_launch_log", () => null);
  ipc.overrides.set("list_history", () => []);
  ipc.overrides.set("rollback_checks", () => []);
  ipc.overrides.set("template_info", () => NO_TEMPLATE);
  // 新版本检查要先读到跟随级别
  ipc.overrides.set("modpack_sync_status", (): ModpackSyncStatusDto => ({
    ledger: "import",
    platform: "modrinth",
    project_id: PROJECT_ID,
    current: { version_id: "v500", version_number: "5.0.0", name: "Fabulously Optimized 5.0.0", published_at: "2026-10-01T08:00:00Z" },
    minecraft: "1.21.1",
    loader: { kind: "fabric", version: "0.16.10" },
    pack_sha512_known: true,
    level: "prompt",
    paused: null,
    delisted: null,
    modified_versions: [],
    pending: null,
    backups: { pack: [], player_bytes: 0, total_bytes: 0 },
    rollback_target: null,
    managed_mods: [],
  }));
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  setBlockCatalog(null);
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("概览页的整合包卡", () => {
  it("有新版本：写出新版本号与上次检查的时刻，来源与名称版本照整合包记录写", async () => {
    ipc.overrides.set("check_modpack_update", () => checked(version({}), null));
    await openOverview(MODRINTH_PACK);
    expect(kvLabels()).toEqual(["来源", "名称与版本", "更新"]);
    expect(kv("来源")).toBe("Modrinth");
    expect(kv("名称与版本")).toBe("Fabulously Optimized 5.0.0");
    expect(kv("更新")).toBe("有新版本 5.0.1");
    expect(notes()).toEqual(["上次检查：5 分钟前"]);
    expect(callsOf(ipc, "check_modpack_update")).toEqual([{ versionId: ID }]);
  });

  it("已是最新：同一条线上没有更新的版本", async () => {
    ipc.overrides.set("check_modpack_update", () => checked(null, null));
    await openOverview(MODRINTH_PACK);
    expect(kv("更新")).toBe("已是最新版本");
    expect(notes()).toEqual(["上次检查：5 分钟前"]);
  });

  it("另一条版本线上有更新的版本：多写一行，线写成第一个游戏版本加加载器名", async () => {
    const other = version({ version_id: "v600", version_number: "6.0.0", game_versions: ["1.21.4", "1.21.5"], loaders: ["quilt", "fabric"] });
    ipc.overrides.set("check_modpack_update", () => checked(null, other));
    await openOverview(MODRINTH_PACK);
    expect(kv("更新")).toBe("已是最新版本");
    expect(notes()).toEqual(["此整合包有面向 1.21.4 Quilt 的版本", "上次检查：5 分钟前"]);
  });

  it("当前版本在平台上查不到", async () => {
    ipc.overrides.set("check_modpack_update", (): ModpackUpdateCheckDto => ({ kind: "current_missing", checked_at_ms: Date.now() - FIVE_MINUTES_MS }));
    await openOverview(MODRINTH_PACK);
    expect(kv("更新")).toBe("在 Modrinth 上未找到当前版本");
    expect(notes()).toEqual(["上次检查：5 分钟前"]);
  });

  it("网络层失败：写未能连接，不写上次检查的时刻", async () => {
    ipc.overrides.set("check_modpack_update", () => {
      throw new IpcError("mod_platform_failed", "无法连接到 api.modrinth.com", { network: "connect" });
    });
    await openOverview(MODRINTH_PACK);
    expect(kv("更新")).toBe("上次检查未能连接到 Modrinth");
    expect(notes()).toEqual([]);
  });

  it("其他错误照原文写", async () => {
    ipc.overrides.set("check_modpack_update", () => {
      throw new IpcError("mod_platform_failed", "Modrinth 返回的版本列表无法解析");
    });
    await openOverview(MODRINTH_PACK);
    expect(kv("更新")).toBe("Modrinth 返回的版本列表无法解析");
    expect(notes()).toEqual([]);
  });

  it("后端按盘上的记录回报不检查：不留「更新」这一行", async () => {
    ipc.overrides.set("check_modpack_update", (): ModpackUpdateCheckDto => ({ kind: "not_checked" }));
    await openOverview(MODRINTH_PACK);
    expect(kvLabels()).toEqual(["来源", "名称与版本"]);
    expect(notes()).toEqual([]);
  });

  it("CurseForge 整合包：写明不检查，不发检查，没有「检查更新」，仍可在平台上查看", async () => {
    await openOverview({ platform: "curseforge", project_id: "925200", version_id: "6001234", name: "All the Mods 10", version: "2.40" });
    expect(kv("来源")).toBe("CurseForge");
    expect(kv("名称与版本")).toBe("All the Mods 10 2.40");
    expect(kv("更新")).toBe("CurseForge 整合包不检查更新");
    expect(checkButton()).toBeNull();
    expect(buttonByText("在 CurseForge 上查看")).toBeDefined();
    expect(notes()).toEqual([]);
    expect(callsOf(ipc, "check_modpack_update")).toEqual([]);
  });

  it("本地文件导入的整合包：写明不检查，不发检查，没有平台上的页面可看", async () => {
    await openOverview({ platform: null, project_id: null, version_id: null, name: "自制整合包", version: "1.0" });
    expect(kv("来源")).toBe("本地文件");
    expect(kv("更新")).toBe("从本地文件导入，不检查更新");
    expect(card().querySelectorAll("button")).toHaveLength(0);
    expect(callsOf(ipc, "check_modpack_update")).toEqual([]);
  });

  it("「检查更新」再查一次：取数中置灰、换成「正在检查更新…」，结果回来后改写状态", async () => {
    const results = [checked(null, null)];
    const second = deferred<ModpackUpdateCheckDto>();
    ipc.overrides.set("check_modpack_update", () => {
      const first = results.shift();
      return first === undefined ? second.promise : first;
    });
    await openOverview(MODRINTH_PACK);
    expect(kv("更新")).toBe("已是最新版本");
    const button = checkButton();
    if (button === null) throw new Error("没有「检查更新」");
    expect(button.getAttribute("aria-label")).toBe("检查更新");

    await click(button);
    expect(callsOf(ipc, "check_modpack_update")).toEqual([{ versionId: ID }, { versionId: ID }]);
    expect(button.getAttribute("aria-label")).toBe("正在检查更新…");
    expect(button.getAttribute("aria-disabled")).toBe("true");
    // 现查期间照旧显示上一次的结果
    expect(kv("更新")).toBe("已是最新版本");

    await act(async () => {
      second.resolve({ kind: "checked", checked_at_ms: Date.now(), newer: version({ version_number: "5.1.0" }), other_line: null, current_listed: true });
      await settle(20);
    });
    expect(kv("更新")).toBe("有新版本 5.1.0");
    expect(notes()).toEqual(["上次检查：1 秒前"]);
    expect(button.getAttribute("aria-label")).toBe("检查更新");
    expect(button.getAttribute("aria-disabled")).toBeNull();
  });

  it("「在 Modrinth 上查看」以工程详情里的网址打开；详情里没有网址时报无法打开", async () => {
    ipc.overrides.set("check_modpack_update", () => checked(null, null));
    ipc.overrides.set("project_detail", () => projectDetailDto(PAGE_URL));
    ipc.overrides.set("plugin:opener|open_url", () => undefined);
    await openOverview(MODRINTH_PACK);
    const open = buttonByText("在 Modrinth 上查看");
    if (open === undefined) throw new Error("没有「在 Modrinth 上查看」");
    // 只在点按钮时才取工程详情
    expect(callsOf(ipc, "project_detail")).toEqual([]);

    await click(open);
    expect(callsOf(ipc, "project_detail")).toEqual([{ platform: "modrinth", projectId: PROJECT_ID }]);
    expect(callsOf(ipc, "plugin:opener|open_url")).toEqual([{ url: PAGE_URL }]);

    // 换一份没有网址的详情：先让缓存里的那份失效
    act(() => invalidate(`project:modrinth:${PROJECT_ID}`));
    ipc.overrides.set("project_detail", () => projectDetailDto(null));
    await click(open);
    expect(callsOf(ipc, "plugin:opener|open_url")).toHaveLength(1);
    expect(launcher.state.toasts.map((t) => t.title)).toContain("无法打开整合包的平台页面");
  });
});
