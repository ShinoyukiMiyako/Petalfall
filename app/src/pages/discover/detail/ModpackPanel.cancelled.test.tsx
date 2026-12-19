// @vitest-environment jsdom
// @module-tag heavy-page
// 整合包安装取消后面板上的说明：开始下载过的提已下载的文件留着，排队时就取消的不提。
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../../art/illustrations/test-canvas";
import { DEFAULT_COVER } from "../../../art/iso/covers";
import { MAX_PARALLEL_TASKS } from "../../../domain/limits";
import { OverlayRoot } from "../../../shell/overlay";
import { ShellProvider } from "../../../shell/shell";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../../state/launcher";
import type { ModVersionList, ProjectDetail } from "../../../state/queries/discover";
import type { ResourceResult } from "../../../state/resource";
import { drainFrames, render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../../test/dom";
import type { IpcArgs, IpcRecorder } from "../../../test/fake-bridge";
import { bootOverrides, cancelledError, deferred, instanceDto, resetRecorder, settle, type Deferred } from "../../../test/launcher";
import { MODPACK_COPY } from "../copy";
import { modVersion } from "../fixtures";
import { ModpackPanel } from "./ModpackPanel";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../../ipc/bridge", async (orig) => (await import("../../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const PACK = "樱落";
const VERSION = modVersion("mp-1", { project_id: "MP1", version_number: "2.0.0", loaders: ["fabric"], game_versions: ["1.21.1"] });

const DETAIL: ProjectDetail = {
  platform: "modrinth",
  project_id: "MP1",
  slug: "sakura",
  title: PACK,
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
  latest_version: VERSION,
  dependencies: [],
  distribution_allowed: true,
};

const VERSIONS: ResourceResult<ModVersionList> = {
  status: "ready",
  data: { versions: [VERSION], truncated: false },
  error: null,
  refreshing: false,
  reload: () => undefined,
  refresh: () => undefined,
};

let view: Rendered | undefined;
let footer: HTMLDivElement;
let launcher: LauncherApi | undefined;
/** 各个新实例名下的导入：取消时以「已取消」结束。 */
let imports: Map<string, Deferred<unknown>>;

const flush = () =>
  act(async () => {
    await settle();
  });

function Probe() {
  launcher = useLauncher();
  return null;
}

function api(): LauncherApi {
  if (launcher === undefined) throw new Error("还没有挂载");
  return launcher;
}

async function mount() {
  view = render(
    <LauncherProvider>
      <ShellProvider>
        <ModpackPanel detail={DETAIL} origins={[]} versions={VERSIONS} pinned={null} onPin={() => undefined} online showingPrevious={false} footerHost={footer} onClose={() => undefined} />
        <Probe />
        <OverlayRoot />
      </ShellProvider>
    </LauncherProvider>,
  );
  await flush();
}

async function clickInstall() {
  const install = [...footer.querySelectorAll("button")].find((b) => b.textContent === MODPACK_COPY.install);
  if (install === undefined) throw new Error("底栏没有安装按钮");
  act(() => install.click());
  await flush();
}

/** 面板这次安装的任务：新实例名就是整合包名。 */
function panelTask() {
  const task = api().state.tasks.find((t) => t.instanceId === PACK);
  if (task === undefined) throw new Error("面板的安装没有进任务表");
  return task;
}

/** 面板上还在场的取消说明，两种写法里出现的那几条。 */
function cancelNotes(): string[] {
  const texts: readonly string[] = [MODPACK_COPY.cancelled, MODPACK_COPY.cancelledQueued];
  return [...document.querySelectorAll("*")]
    .filter((el) => el.closest("[inert]") === null && el.children.length === 0)
    .map((el) => el.textContent)
    .filter((text): text is string => text !== null && texts.includes(text));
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
  launcher = undefined;
  imports = new Map();
  bootOverrides(ipc, { instances: [instanceDto("生存")] });
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("list_manifest", () => ({ latest: { release: "1.21.1", snapshot: "24w14a" }, versions: [], loader_errors: [], stale_since: null, fetch_error: null }));
  ipc.overrides.set("summarize_platform_modpack", () => new Promise(() => {}));
  ipc.overrides.set("install_modpack", (args: IpcArgs) => {
    const d = deferred<unknown>();
    imports.set(String(args.name), d);
    return d.promise;
  });
  // 只有面板这次安装会在下载中被取消
  ipc.overrides.set("cancel_task", () => {
    const running = imports.get(PACK);
    if (running === undefined) throw new Error("面板的安装还没开始，却收到了取消");
    running.reject(cancelledError());
    return true;
  });
});

afterEach(async () => {
  view?.unmount();
  view = undefined;
  footer.remove();
  await drainFrames();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("整合包面板：取消后的说明", () => {
  it("下载中取消：说明已下载的文件保留 7 天", async () => {
    await mount();
    await clickInstall();
    expect(panelTask().status).toBe("running");
    await act(() => api().actions.cancelTask(panelTask().id));
    await flush();
    expect([panelTask().status, cancelNotes()]).toEqual(["cancelled", [MODPACK_COPY.cancelled]]);
  });

  it("排队时就取消：还没下载过，不提保留文件", async () => {
    await mount();
    // 先占满同时进行的名额，面板这次安装只能排队
    for (let i = 0; i < MAX_PARALLEL_TASKS; i++) {
      await act(() =>
        api().actions.installModpack({
          source: { kind: "platform", platform: "modrinth", project_id: `P${i}`, version_id: `v${i}` },
          name: `占位${i}`,
          cover: DEFAULT_COVER.block,
          packName: `占位${i}`,
          packVersion: "1.0.0",
          modCount: null,
          mcVersion: "1.21.1",
          loader: "fabric",
          loaderVersion: null,
          excludedOptional: [],
        }),
      );
    }
    await clickInstall();
    expect(panelTask().status).toBe("queued");
    await act(() => api().actions.cancelTask(panelTask().id));
    await flush();
    expect([panelTask().status, cancelNotes()]).toEqual(["cancelled", [MODPACK_COPY.cancelledQueued]]);
  });
});
