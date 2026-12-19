// @vitest-environment jsdom
// @module-tag heavy-page
// 整合包导入失败之后的面板：原样重试必然同样失败的（与失败通知不给重试的是同一套错误码），表单与取消后一样放开、
// 底栏换成「取消」加「重新安装」；其余失败表单只读、给重试。
// 假定时器下帧不走，退场中的旧块一直挂着（带 inert），找控件时只看不在 inert 里的。
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../../art/illustrations/test-canvas";
import { IpcError } from "../../../ipc/errors";
import { PACK_HASH_MISMATCH, type PackLinkPreviewDto } from "../../../ipc/pack-gate";
import { PACK_LINK_COPY } from "../../../copy/pack-follow";
import { resources } from "../../../state/resource";
import type { DiscoverSubscribe } from "../../../state/route";
import { OverlayRoot } from "../../../shell/overlay";
import { ShellProvider } from "../../../shell/shell";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../../state/launcher";
import type { ModVersionList, ProjectDetail } from "../../../state/queries/discover";
import type { ResourceResult } from "../../../state/resource";
import { REPEATS_ON_RETRY_CODES } from "../../../state/tasks";
import { drainFrames, render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../../test/dom";
import type { IpcArgs, IpcRecorder } from "../../../test/fake-bridge";
import { bootOverrides, callsOf, resetRecorder, settle } from "../../../test/launcher";
import { MODPACK_COPY } from "../copy";
import { modVersion } from "../fixtures";
import { ModpackPanel } from "./ModpackPanel";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../../ipc/bridge", async (orig) => (await import("../../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const PACK = "樱落";
const RENAMED = "樱落 二号";
const LATEST = modVersion("mp-2", { project_id: "MP1", version_number: "2.0.0", loaders: ["fabric"], game_versions: ["1.21.1"] });
const OLDER = modVersion("mp-1", { project_id: "MP1", version_number: "1.0.0", loaders: ["fabric"], game_versions: ["1.20.1"] });
const COLLISION = `整合包里的 overrides/${PACK}.json 落在实例「${PACK}」自己的版本文件（版本 JSON、主 jar 或 natives 目录）上，换一个实例名再导入`;
const DUPLICATE = "已存在同名实例，请使用其他名称";

const DETAIL: ProjectDetail = {
  platform: "modrinth",
  project_id: "MP1",
  slug: "sakura",
  title: PACK,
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
  game_versions: ["1.21.1", "1.20.1"],
  date_published: null,
  date_modified: null,
  page_url: null,
  source_url: null,
  issues_url: null,
  wiki_url: null,
  latest_version: LATEST,
  dependencies: [],
  distribution_allowed: true,
  zh_name: null,
};

const VERSIONS: ResourceResult<ModVersionList> = {
  status: "ready",
  data: { versions: [LATEST, OLDER], truncated: false },
  error: null,
  refreshing: false,
  reload: () => undefined,
  refresh: () => undefined,
};

let view: Rendered | undefined;
let footer: HTMLDivElement;
let launcher: LauncherApi | undefined;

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

function panel(pinned: string | null) {
  return (
    <LauncherProvider>
      <ShellProvider>
        <ModpackPanel detail={DETAIL} origins={[]} versions={VERSIONS} pinned={pinned} onPin={() => undefined} online showingPrevious={false} footerHost={footer} onClose={() => undefined} />
        <Probe />
        <OverlayRoot />
      </ShellProvider>
    </LauncherProvider>
  );
}

/** 第一次安装按 failure 失败，之后换了名字的安装一直在跑。 */
function failFirstInstall(failure: IpcError) {
  ipc.overrides.set("install_modpack", (args: IpcArgs) => {
    if (args.name === PACK) throw failure;
    return new Promise(() => {});
  });
}

const click = (button: HTMLButtonElement) => act(() => button.click());

async function mountAndInstall() {
  view = render(panel(null));
  await flush();
  click(footerButton(MODPACK_COPY.install));
  await flush();
  expect(callsOf(ipc, "install_modpack").map((a) => a.name)).toEqual([PACK]);
}

const footerLabels = () => [...footer.querySelectorAll("button")].map((b) => b.textContent);

function footerButton(label: string): HTMLButtonElement {
  const found = [...footer.querySelectorAll("button")].find((b) => b.textContent === label);
  if (found === undefined) throw new Error(`底栏没有按钮 ${label}，只有 ${footerLabels().join("、")}`);
  return found;
}

/** 面板里还在场的控件：退场中的旧块带 inert，不算。 */
function live<E extends Element>(selector: string): E[] {
  return [...document.querySelectorAll<E>(`aside ${selector}`)].filter((el) => el.closest("[inert]") === null);
}

function nameInput(): HTMLInputElement {
  const inputs = live<HTMLInputElement>("input");
  if (inputs.length !== 1) throw new Error(`面板里应有 1 个名称框，实际 ${inputs.length} 个`);
  return inputs[0];
}

/** 「启动前自动更新」；收起后找不到。 */
const autoUpdateBoxes = () => live<HTMLButtonElement>('[role="checkbox"]').filter((el) => el.textContent === MODPACK_COPY.autoUpdate);

function autoUpdateBox(): HTMLButtonElement {
  const boxes = autoUpdateBoxes();
  if (boxes.length !== 1) throw new Error(`面板里应有 1 个「启动前自动更新」，实际 ${boxes.length} 个`);
  return boxes[0];
}

function typeInto(input: HTMLInputElement, value: string) {
  const descriptor = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  if (descriptor === undefined || descriptor.set === undefined) throw new Error("jsdom 的 input 没有 value 设置器");
  const set = descriptor.set;
  act(() => {
    set.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

const failedNotes = () => live<HTMLElement>('[data-tone="danger"]').map((el) => el.textContent);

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
  bootOverrides(ipc);
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("list_manifest", () => ({ latest: { release: "1.21.1", snapshot: "24w14a" }, versions: [], loader_errors: [], stale_since: null, fetch_error: null }));
  ipc.overrides.set("summarize_platform_modpack", () => new Promise(() => {}));
  ipc.overrides.set("set_sidebar_pins", (args: IpcArgs) => args.pins);
  vi.spyOn(console, "error").mockImplementation(() => undefined);
});

afterEach(async () => {
  view?.unmount();
  view = undefined;
  footer.remove();
  await drainFrames();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("整合包面板：导入失败之后", () => {
  it.each([...REPEATS_ON_RETRY_CODES])("%s：原样重试必然同样失败，表单放开，底栏与取消后一样是「取消」加「重新安装」", async (code) => {
    failFirstInstall(new IpcError(code, `后端原文：${code}`));
    await mountAndInstall();
    expect(api().state.tasks.map((t) => [t.status, t.error === null ? null : t.error.code])).toEqual([["failed", code]]);
    expect(failedNotes()).toHaveLength(1);
    expect(footerLabels()).toEqual([MODPACK_COPY.cancel, MODPACK_COPY.reinstall]);
    expect(nameInput().value).toBe(PACK);
  });

  it.each([
    ["network_failed", undefined],
    ["modpack_manifest_invalid", undefined],
    ["modpack_corrupt", undefined],
    ["modpack_base_occupied", { id: "1.21.1", inherited_by: [] }],
  ])("%s：重试可能成，表单只读，底栏是「关闭」加「重试」", async (code, detail) => {
    failFirstInstall(new IpcError(code, `后端原文：${code}`, detail));
    await mountAndInstall();
    expect(api().state.tasks.map((t) => [t.status, t.error === null ? null : t.error.code])).toEqual([["failed", code]]);
    expect(footerLabels()).toEqual([MODPACK_COPY.close, MODPACK_COPY.retry]);
    expect(live("input")).toEqual([]);
  });

  it("落点撞名：改名后「重新安装」排一个新任务，失败的那个原样留着、不重排，面板跟着新任务走", async () => {
    failFirstInstall(new IpcError("modpack_unsafe_path", COLLISION, { path: `overrides/${PACK}.json` }));
    await mountAndInstall();
    expect(failedNotes()).toEqual([`安装失败：${COLLISION}`]);

    typeInto(nameInput(), RENAMED);
    await flush();
    click(footerButton(MODPACK_COPY.reinstall));
    await flush();

    expect(callsOf(ipc, "install_modpack").map((a) => [a.name, (a.source as { version_id: string }).version_id])).toEqual([
      [PACK, "mp-2"],
      [RENAMED, "mp-2"],
    ]);
    expect(api().state.tasks.map((t) => [t.instanceId, t.status, t.attempt])).toEqual([
      [PACK, "failed", 1],
      [RENAMED, "running", 1],
    ]);
    // 新任务在跑：表单回到只读，底栏是进度态的那一组，失败的说明撤下
    expect(live("input")).toEqual([]);
    expect(footerLabels()).toEqual([MODPACK_COPY.close, MODPACK_COPY.viewInstance]);
    expect(failedNotes()).toEqual([]);
  });

  it("失败任务自己的占位项随落地重扫撤下：原名不报重名、可以原名重新安装；与已有实例同名照样报重名", async () => {
    failFirstInstall(new IpcError("modpack_unsafe_path", COLLISION, { path: `overrides/${PACK}.json` }));
    await mountAndInstall();
    expect(api().state.instances.map((i) => i.id)).toEqual(["生存", "创造"]);
    expect(nameInput().value).toBe(PACK);
    expect(document.body.textContent).not.toContain(DUPLICATE);
    expect(footerButton(MODPACK_COPY.reinstall).disabled).toBe(false);

    typeInto(nameInput(), "生存");
    await flush();
    expect(document.body.textContent).toContain(DUPLICATE);
    expect(footerButton(MODPACK_COPY.reinstall).disabled).toBe(true);
  });

  it("与取消后一样，面板上不再出版本下拉；版本 Tab 里改选的版本照样是重新安装要装的", async () => {
    failFirstInstall(new IpcError("modpack_unsafe_path", COLLISION, { path: `overrides/${PACK}.json` }));
    await mountAndInstall();
    expect(live('[role="combobox"]')).toEqual([]);

    if (view === undefined) throw new Error("还没有挂载");
    view.rerender(panel(OLDER.version_id));
    await flush();
    typeInto(nameInput(), RENAMED);
    await flush();
    click(footerButton(MODPACK_COPY.reinstall));
    await flush();
    expect(callsOf(ipc, "install_modpack").map((a) => [a.name, (a.source as { version_id: string }).version_id])).toEqual([
      [PACK, "mp-2"],
      [RENAMED, "mp-1"],
    ]);
  });
});

describe("整合包安装面板：平台链接订阅参数与包哈希校验", () => {
  const HASH = "0123456789abcdef0123456789abcdef";

  function mockPreview(overrides: Partial<PackLinkPreviewDto> = {}) {
    resources.clear();
    ipc.overrides.set("resolve_pack_link", (): PackLinkPreviewDto => ({
      platform: "modrinth",
      project_id: "MP1",
      slug: "sakura",
      resolved_from_slug: false,
      version_id: null,
      version_label: null,
      pack_hash_prefix: null,
      pack_hash_matches: null,
      title: PACK,
      author: "作者",
      members: ["作者"],
      organization: null,
      created_at: "2025-01-01T00:00:00Z",
      downloads: 100,
      page_url: "https://modrinth.com/modpack/sakura",
      input_url: "https://modrinth.com/modpack/sakura",
      ...overrides,
    }));
  }

  function renderWithSubscribe(subscribe: DiscoverSubscribe, versions: ResourceResult<ModVersionList> = VERSIONS) {
    return render(
      <LauncherProvider>
        <ShellProvider>
          <ModpackPanel
            detail={DETAIL}
            origins={[]}
            versions={versions}
            pinned={null}
            onPin={() => undefined}
            online
            showingPrevious={false}
            footerHost={footer}
            onClose={() => undefined}
            subscribe={subscribe}
          />
          <Probe />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>,
    );
  }

  it("工程链接安装时携带 followAfter: 'auto' 与 expectedPackHash；版本链接预选版本并携带 followAfter: null", async () => {
    mockPreview();
    const projectSub: DiscoverSubscribe = {
      url: "https://modrinth.com/modpack/sakura",
      versionId: null,
      packHash: null,
      follow: "auto",
    };
    view = renderWithSubscribe(projectSub);
    await flush();

    const spy = vi.spyOn(api().actions, "installModpack");
    ipc.overrides.set("install_modpack", () => new Promise(() => {}));
    click(footerButton(MODPACK_COPY.install));
    await flush();
    expect(spy).toHaveBeenCalledWith(expect.objectContaining({ expectedPackHash: null, followAfter: "auto" }));
    view.unmount();

    const versionUrl = `https://modrinth.com/modpack/sakura/version/mp-1#petalfall-pack=${HASH}`;
    mockPreview({ version_id: "mp-1", version_label: "1.0.0", pack_hash_prefix: HASH, pack_hash_matches: true, input_url: versionUrl });
    view = renderWithSubscribe({
      url: versionUrl,
      versionId: "mp-1",
      packHash: HASH,
      follow: "prompt",
    });
    await flush();

    const spy2 = vi.spyOn(api().actions, "installModpack");
    click(footerButton(MODPACK_COPY.install));
    await flush();
    expect(spy2).toHaveBeenCalledWith(
      expect.objectContaining({
        source: expect.objectContaining({ version_id: "mp-1" }),
        expectedPackHash: HASH,
        followAfter: null,
      }),
    );
  });

  it("工程链接进来时「启动前自动更新」预先勾上，取消勾选后安装不再请求确认自动跟随", async () => {
    mockPreview();
    view = renderWithSubscribe({ url: "https://modrinth.com/modpack/sakura", versionId: null, packHash: null, follow: "auto" });
    await flush();
    expect(autoUpdateBox().getAttribute("aria-checked")).toBe("true");

    const spy = vi.spyOn(api().actions, "installModpack");
    ipc.overrides.set("install_modpack", () => new Promise(() => {}));
    click(autoUpdateBox());
    await flush();
    click(footerButton(MODPACK_COPY.install));
    await flush();
    expect(spy).toHaveBeenCalledWith(expect.objectContaining({ followAfter: null }));
  });

  it("预览已检出包哈希不匹配时禁用安装按钮", async () => {
    const versionUrl = `https://modrinth.com/modpack/sakura/version/mp-1#petalfall-pack=${HASH}`;
    mockPreview({ version_id: "mp-1", version_label: "1.0.0", pack_hash_prefix: HASH, pack_hash_matches: false, input_url: versionUrl });
    view = renderWithSubscribe({
      url: versionUrl,
      versionId: "mp-1",
      packHash: HASH,
      follow: "prompt",
    });
    await flush();

    expect(footerButton(MODPACK_COPY.install).disabled).toBe(true);
  });

  it("导入任务报 pack_hash_mismatch 时显示与预览一致的篡改说明", async () => {
    const versionUrl = `https://modrinth.com/modpack/sakura/version/mp-1#petalfall-pack=${HASH}`;
    mockPreview({ version_id: "mp-1", version_label: "1.0.0", pack_hash_prefix: HASH, pack_hash_matches: null, input_url: versionUrl });
    failFirstInstall(new IpcError(PACK_HASH_MISMATCH, "包哈希不一致", { expected: HASH, actual: "ffffffffffffffffffffffffffffffff" }));
    view = renderWithSubscribe({
      url: versionUrl,
      versionId: "mp-1",
      packHash: HASH,
      follow: "prompt",
    });
    await flush();

    click(footerButton(MODPACK_COPY.install));
    await flush();

    expect(failedNotes()).toEqual([`${PACK_LINK_COPY.hashMismatchTitle}${PACK_LINK_COPY.hashMismatchBody}`]);
  });

  it("带指定版本打开详情且版本列表仍在加载时，绝不回退到默认最新版并禁用安装按钮", async () => {
    const versionUrl = `https://modrinth.com/modpack/sakura/version/mp-1#petalfall-pack=${HASH}`;
    mockPreview({ version_id: "mp-1", version_label: "1.0.0", pack_hash_prefix: HASH, pack_hash_matches: null, input_url: versionUrl });
    const loadingVersions: ResourceResult<ModVersionList> = {
      status: "loading",
      data: undefined,
      error: null,
      refreshing: false,
      reload: () => undefined,
      refresh: () => undefined,
    };
    view = renderWithSubscribe(
      {
        url: versionUrl,
        versionId: "mp-1",
        packHash: HASH,
        follow: "prompt",
      },
      loadingVersions,
    );
    await flush();

    expect(footerButton(MODPACK_COPY.install).disabled).toBe(true);
    expect(document.querySelector("aside")?.textContent).toContain(PACK_LINK_COPY.subscribedVersionLoading);
    expect(callsOf(ipc, "summarize_platform_modpack")).toEqual([]);
  });

  it("带指定版本打开详情但版本列表不含该版本时，绝不静默回退到默认最新版，给出缺失提示并禁用安装", async () => {
    const versionUrl = `https://modrinth.com/modpack/sakura/version/mp-missing#petalfall-pack=${HASH}`;
    mockPreview({ version_id: "mp-missing", version_label: "0.9.0", pack_hash_prefix: HASH, pack_hash_matches: null, input_url: versionUrl });
    view = renderWithSubscribe({
      url: versionUrl,
      versionId: "mp-missing",
      packHash: HASH,
      follow: "prompt",
    });
    await flush();

    expect(footerButton(MODPACK_COPY.install).disabled).toBe(true);
    expect(document.querySelector("aside")?.textContent).toContain(PACK_LINK_COPY.subscribedVersionMissing);
    expect(callsOf(ipc, "summarize_platform_modpack")).toEqual([]);
  });
});

describe("整合包面板：启动前自动更新", () => {
  it("默认不勾，照常安装不请求确认自动跟随", async () => {
    ipc.overrides.set("install_modpack", () => new Promise(() => {}));
    view = render(panel(null));
    await flush();
    expect(autoUpdateBox().getAttribute("aria-checked")).toBe("false");

    const spy = vi.spyOn(api().actions, "installModpack");
    click(footerButton(MODPACK_COPY.install));
    await flush();
    expect(spy).toHaveBeenCalledWith(expect.objectContaining({ followAfter: null }));
  });

  it("勾上后安装请求确认自动跟随，开始安装后选项随表单收起", async () => {
    ipc.overrides.set("install_modpack", () => new Promise(() => {}));
    view = render(panel(null));
    await flush();

    const spy = vi.spyOn(api().actions, "installModpack");
    click(autoUpdateBox());
    await flush();
    expect(autoUpdateBox().getAttribute("aria-checked")).toBe("true");
    click(footerButton(MODPACK_COPY.install));
    await flush();
    expect(spy).toHaveBeenCalledWith(expect.objectContaining({ followAfter: "auto" }));
    expect(autoUpdateBoxes()).toEqual([]);
  });
});
