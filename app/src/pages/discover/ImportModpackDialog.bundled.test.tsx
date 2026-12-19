// @vitest-environment jsdom
// @module-tag heavy-page
// 覆盖层里随包自带的 jar：本地导入的确认步在「包内 Mod」之后单独成节，标明未经平台验证；平台整合包面板在清单下
// 多一行提醒，「查看」打开同样的清单。没有这类文件时两处都不出现。包里写着却不导入的内容同在确认步列出。
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider } from "../../shell/shell";
import { LauncherProvider } from "../../state/launcher";
import type { ModpackPreviewDto, ModpackSummaryDto, ModVersionList, ProjectDetail } from "../../state/queries/discover";
import type { ResourceResult } from "../../state/resource";
import { drainFrames, render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, resetRecorder, settle } from "../../test/launcher";
import { ModpackPanel } from "./detail/ModpackPanel";
import { modVersion } from "./fixtures";
import { ImportModpackDialog, importLayoutKey, type BundledJar, type ImportRequest } from "./ImportModpackDialog";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const NOTE = "这些文件随整合包提供，未经 Modrinth 或 CurseForge 验证。";
const JARS: BundledJar[] = [
  { path: "config/tools/Patcher.JAR", size: 2048, loaded: false },
  { path: "mods/helper.jar", size: 1_048_576, loaded: true },
  { path: "mods/legacy/old.jar", size: 512, loaded: false },
];

let view: Rendered | undefined;
let footer: HTMLDivElement;

const flush = () =>
  act(async () => {
    await settle();
  });

/** 打开着的弹窗：关闭后在退场动画期间仍挂着，带 data-exiting 的不算。 */
function openDialogs(): HTMLElement[] {
  return [...document.querySelectorAll<HTMLElement>('[role="dialog"]')].filter((el) => el.closest("[data-exiting]") === null);
}

function dialogTitled(title: string): HTMLElement {
  const found = openDialogs().find((d) => d.querySelector("h2")?.textContent === title);
  if (found === undefined) throw new Error(`没有打开标题为 ${title} 的弹窗`);
  return found;
}

/** 一份清单里每行的文字：落点、可选的「不在 mods 目录」、大小。 */
function rows(root: ParentNode, label: string): string[] {
  const list = root.querySelector(`ul[aria-label="${label}"]`);
  if (list === null) throw new Error(`没有清单 ${label}`);
  return [...list.querySelectorAll(":scope > li")].map((li) => li.textContent ?? "");
}

const EXPECTED_ROWS = ["config/tools/Patcher.JAR不在 mods 目录2.0 KB", "mods/helper.jar1.0 MB", "mods/legacy/old.jar不在 mods 目录512 B"];

function preview(bundled: BundledJar[]): ModpackPreviewDto {
  return {
    format: "modrinth",
    name: "樱落",
    version: "1.0.0",
    summary: null,
    author: null,
    minecraft: "1.21.1",
    loader: { kind: "fabric", version: "0.16.9" },
    remote_files: 1,
    mod_files: 2,
    remote_bytes: 4096,
    override_files: 5,
    override_bytes: 8192,
    mods: [
      { path: "mods/helper.jar", file_name: "helper.jar", origin: "override", optional: false, project_id: null, file_id: null, availability: "bundled" },
      { path: "mods/sodium.jar", file_name: "sodium.jar", origin: "remote", optional: false, project_id: null, file_id: null, availability: "download" },
    ],
    optional_extras: [{ path: "resourcepacks/extra.zip", file_name: "extra.zip", origin: "remote", optional: true, project_id: null, file_id: null, availability: "download" }],
    blocked_files: [],
    bundled_jars: bundled,
    left_out: [],
  };
}

beforeEach(() => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  stubMatchMedia(false);
  stubCanvas();
  stubResizeObserver();
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  footer = document.createElement("div");
  document.body.append(footer);
  bootOverrides(ipc);
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("list_manifest", () => ({ latest: { release: "1.21.1", snapshot: "24w14a" }, versions: [], loader_errors: [], stale_since: null, fetch_error: null }));
});

afterEach(async () => {
  view?.unmount();
  view = undefined;
  footer.remove();
  await drainFrames();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("本地导入的确认步", () => {
  const REQUEST: ImportRequest = { file: "D:\\Downloads\\樱落.mrpack" };

  async function openConfirm(): Promise<HTMLElement> {
    view = render(
      <LauncherProvider>
        <ShellProvider>
          <ImportModpackDialog request={REQUEST} onClose={() => undefined} online fitInstance={null} />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>,
    );
    await flush();
    const dialog = dialogTitled("导入整合包文件");
    if (dialog.querySelector('ul[aria-label="包内 Mod"]') === null) throw new Error("没有进入确认步");
    return dialog;
  }

  const sectionTitles = (dialog: HTMLElement) => [...dialog.querySelectorAll("section h3")].map((h) => h.textContent);

  it("有随包自带的 jar：在包内 Mod 之后单独成节，节首说明未经平台验证，每行落点与大小，不在 mods/ 直下的标出来", async () => {
    ipc.overrides.set("preview_modpack", () => preview(JARS));
    const dialog = await openConfirm();
    expect(sectionTitles(dialog)).toEqual(["包内 Mod · 2", "包内自带的 jar · 3", "其他可选文件"]);
    const section = dialog.querySelector('section[aria-label="包内自带的 jar"]');
    if (section === null) throw new Error("没有随包自带的 jar 这一节");
    expect(section.textContent).toContain(NOTE);
    expect(rows(section, "包内自带的 jar")).toEqual(EXPECTED_ROWS);
    // 原来的 Mod 清单不动：覆盖层 mods/ 直下的 jar 仍以「包内自带」列在里面
    expect(rows(dialog, "包内 Mod")).toEqual(["helper.jar包内自带", "sodium.jar"]);
  });

  it("没有随包自带的 jar：不出这一节，也没有未经验证的说明", async () => {
    ipc.overrides.set("preview_modpack", () => preview([]));
    const dialog = await openConfirm();
    expect(sectionTitles(dialog)).toEqual(["包内 Mod · 2", "其他可选文件"]);
    expect(dialog.querySelector('ul[aria-label="包内自带的 jar"]')).toBeNull();
    expect(dialog.textContent).not.toContain(NOTE);
  });

  it("假后端的预览：按夹具覆盖层算出的 jar 列出来，上层盖掉下层的那一份只列一次", async () => {
    const dialog = await openConfirm();
    expect(rows(dialog, "包内自带的 jar").map((text) => text.replace(/[\d.]+ [KM]?B$/, ""))).toEqual([
      "kubejs/libs/Script-Utils.JAR不在 mods 目录",
      "mods/config-helper.jar",
      "mods/legacy/old-helper.jar不在 mods 目录",
      "mods/pack-tweaks.jar",
    ]);
  });

  it("包里写着却不导入的内容列在最后一节，组件与对组件的修改沿用从其他启动器导入的写法", async () => {
    ipc.overrides.set("preview_modpack", () => ({
      ...preview([]),
      left_out: [{ kind: "jvm_args" }, { kind: "commands" }, { kind: "update_server" }, { kind: "component", name: "OptiFine" }, { kind: "customized", name: "Minecraft" }],
    }));
    const dialog = await openConfirm();
    expect(sectionTitles(dialog)).toEqual(["包内 Mod · 2", "其他可选文件", "以下内容不会导入"]);
    expect(dialog.querySelector('section[aria-label="以下内容不会导入"] p')?.textContent).toBe(
      "JVM 参数、启动前后执行的命令、服务器自动更新地址、OptiFine、Minecraft 的自定义修改",
    );
  });

  it("布局签名随有没有这一节变，个数变了而有无没变时不变", () => {
    const shape = { reread: false, blocked: 0, extras: 1, bundled: 0 };
    expect(importLayoutKey({ ...shape, bundled: 2 }, null)).not.toBe(importLayoutKey(shape, null));
    expect(importLayoutKey({ ...shape, bundled: 2 }, null)).toBe(importLayoutKey({ ...shape, bundled: 5 }, null));
  });
});

describe("平台整合包面板", () => {
  const LATEST = modVersion("mp-2", { project_id: "MP1", version_number: "2.0.0", loaders: ["fabric"], game_versions: ["1.21.1"] });
  const DETAIL: ProjectDetail = {
    platform: "modrinth",
    project_id: "MP1",
    slug: "sakura",
    title: "樱落",
    zh_name: null,
    summary: "整合包",
    body: "",
    body_format: "markdown",
    author: "作者",
    downloads: 100,
    follows: 1,
    icon_url: null,
    gallery: [],
    hue: 330,
    categories: [],
    resource_type: "modpack",
    loaders: ["fabric"],
    game_versions: ["1.21.1"],
    date_published: null,
    date_modified: null,
    page_url: null,
    source_url: null,
    issues_url: null,
    wiki_url: null,
    latest_version: LATEST,
    dependencies: [],
    distribution_allowed: true,
  };
  const VERSIONS: ResourceResult<ModVersionList> = {
    status: "ready",
    data: { versions: [LATEST], truncated: false },
    error: null,
    refreshing: false,
    reload: () => undefined,
    refresh: () => undefined,
  };
  const summary = (bundled: BundledJar[]): ModpackSummaryDto => ({
    format: "modrinth",
    name: "樱落",
    version: "2.0.0",
    minecraft: "1.21.1",
    loader: { kind: "fabric", version: "0.16.9" },
    pack_bytes: 1_048_576,
    remote_files: 48,
    mod_files: 41,
    remote_bytes: 9 * 1_048_576,
    override_files: 3,
    override_bytes: 512,
    bundled_jars: bundled,
  });
  const LINE = "包内自带 3 个 jar，未经平台验证";

  async function mountPanel() {
    view = render(
      <LauncherProvider>
        <ShellProvider>
          <ModpackPanel detail={DETAIL} origins={[]} versions={VERSIONS} pinned={null} onPin={() => undefined} online showingPrevious={false} footerHost={footer} onClose={() => undefined} />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>,
    );
    await flush();
  }

  const panel = () => {
    const el = document.querySelector("aside");
    if (el === null) throw new Error("面板没有挂上");
    return el;
  };

  it("摘要列出随包自带的 jar：清单下多一行未经平台验证，「查看」打开同样的清单", async () => {
    ipc.overrides.set("summarize_platform_modpack", () => summary(JARS));
    await mountPanel();
    expect(panel().textContent).toContain("41 个 Mod");
    expect(panel().textContent).toContain(LINE);
    const open = [...panel().querySelectorAll("button")].find((b) => b.textContent === "查看");
    if (open === undefined) throw new Error("提醒行上没有「查看」");

    act(() => open.click());
    await flush();
    const list = dialogTitled("包内自带的 jar · 3");
    expect(list.textContent).toContain(NOTE);
    expect(rows(list, "包内自带的 jar")).toEqual(EXPECTED_ROWS);
  });

  it("没有随包自带的 jar：不出这一行", async () => {
    ipc.overrides.set("summarize_platform_modpack", () => summary([]));
    await mountPanel();
    expect(panel().textContent).toContain("41 个 Mod");
    expect(panel().textContent).not.toContain("未经平台验证");
  });
});
