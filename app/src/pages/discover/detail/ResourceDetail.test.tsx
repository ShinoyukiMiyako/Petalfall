// @vitest-environment jsdom
// @module-tag heavy-page
import { MotionConfig } from "framer-motion";
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../../art/illustrations/test-canvas";
import { formatBytes } from "../../../domain/format";
import { LOADING_DELAY_MS } from "../../../domain/limits";
import type { HitSource } from "../../../ipc/discover";
import { IpcError } from "../../../ipc/errors";
import { REFLOW_PAUSED_ATTR } from "../../../lib/reflow";
import { OverlayRoot } from "../../../shell/overlay";
import { ShellProvider, useShell, type ShellApi } from "../../../shell/shell";
import { LauncherProvider } from "../../../state/launcher";
import type { InstanceMatch, ModVersionList, ProjectDetail } from "../../../state/queries/discover";
import { focusByKeyboard, render, stepFrames, stubMatchMedia, stubResizeObserver, type Rendered } from "../../../test/dom";
import type { IpcArgs, IpcRecorder } from "../../../test/fake-bridge";
import { bootOverrides, callsOf, configDto, deferred, instanceDto, resetRecorder, settle, type Deferred } from "../../../test/launcher";
import { DETAIL_COPY, INSTALL_COPY, MODPACK_COPY } from "../copy";
import { PACK_LINK_COPY } from "../../../copy/pack-follow";
import type { PackLinkPreviewDto } from "../../../ipc/pack-gate";
import { resources } from "../../../state/resource";
import type { DiscoverSubscribe } from "../../../state/route";
import { match, modVersion } from "../fixtures";
import { PickFolderProvider } from "../platform";
import * as zhNames from "../zh-names";
import styles from "./detail.module.css";
import { ResourceDetail, type DetailTarget } from "./ResourceDetail";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../../ipc/bridge", async (orig) => (await import("../../../test/fake-bridge")).fakeBridge(await orig(), ipc));
// 此刻挂着让位的容器：jsdom 不做布局，让位本身在这里测不了，只核对挂在了哪里、摘下时有没有停；挂载照常交给真实现
const reflowing = vi.hoisted(() => new Set<Element>());
vi.mock("../../../lib/reflow", async (orig) => {
  const real = await orig<typeof import("../../../lib/reflow")>();
  const { useCallback } = await import("react");
  return {
    ...real,
    useReflow: <T extends HTMLElement>(spring?: Parameters<typeof real.useReflow>[0]) => {
      const ref = real.useReflow<T>(spring);
      return useCallback(
        (el: T | null) => {
          if (el === null) return;
          reflowing.add(el);
          const stop = ref(el);
          return () => {
            reflowing.delete(el);
            if (typeof stop === "function") stop();
          };
        },
        [ref],
      );
    },
  };
});

const CF_ID = "394468";

function source(platform: HitSource["platform"], projectId: string): HitSource {
  return { platform, project_id: projectId, slug: "sodium", page_url: null, downloads: 100, follows: 1 };
}

function detail(platform: ProjectDetail["platform"], projectId: string, title: string): ProjectDetail {
  return {
    platform,
    project_id: projectId,
    slug: "sodium",
    title,
    summary: `${title} 的简介`,
    body: "",
    body_format: "markdown",
    author: "作者",
    downloads: 100,
    follows: 1,
    icon_url: null,
    gallery: [],
    hue: 200,
    categories: [],
    resource_type: "mod",
    loaders: ["fabric"],
    game_versions: ["1.21.1"],
    date_published: null,
    date_modified: null,
    page_url: null,
    source_url: null,
    issues_url: null,
    wiki_url: null,
    latest_version: null,
    dependencies: [],
    distribution_allowed: true,
    zh_name: null,
  };
}

const TARGET: DetailTarget = { platform: "modrinth", projectId: "AANobbMI", sources: [source("modrinth", "AANobbMI"), source("curseforge", CF_ID)], listedType: "mod" };

let view: Rendered | undefined;
let curseforge: Deferred<ProjectDetail>;

const flush = () =>
  act(async () => {
    await settle();
  });

async function mount(detailTarget: DetailTarget = TARGET, reducedMotion: "always" | "never" = "never") {
  view = render(
    <MotionConfig reducedMotion={reducedMotion}>
      <LauncherProvider>
        <ShellProvider>
          <ResourceDetail target={detailTarget} onClose={() => undefined} fitInstance={null} online />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    </MotionConfig>,
  );
  await flush();
}

function dialog(): HTMLElement {
  const el = document.querySelector<HTMLElement>('[role="dialog"]');
  if (el === null) throw new Error("弹窗没有打开");
  return el;
}

function radio(label: string): HTMLButtonElement {
  const el = [...dialog().querySelectorAll<HTMLButtonElement>('[role="radio"]')].find((b) => b.textContent === label);
  if (el === undefined) throw new Error(`找不到来源 ${label}`);
  return el;
}

function target(instance: string): HTMLElement {
  const el = dialog().querySelector<HTMLElement>(`[role="checkbox"][aria-label^="${instance}，"]`);
  if (el === null) throw new Error(`目标列表里没有 ${instance}`);
  return el;
}

/**
 * 弹窗里还在场的文字。退场中的块（inert）还在文档里淡出：jsdom 不出帧，它会一直留着，按文字断言「已经不在」时要去掉它。
 */
function liveText(): string {
  const copy = dialog().cloneNode(true);
  if (!(copy instanceof HTMLElement)) throw new Error("弹窗克隆出来不是元素");
  for (const leaving of copy.querySelectorAll("[inert]")) leaving.remove();
  const text = copy.textContent;
  if (text === null) throw new Error("元素的 textContent 不该是 null");
  return text;
}

/**
 * 按钮上显示的文案。主按钮的文案槽（LabelSlot）把全部候选叠在同一格，文字内容是几条拼起来的，
 * 看得见的只有标着 data-current 的那条。
 */
function labelOf(button: HTMLButtonElement): string | null {
  const current = button.querySelector("[data-current]");
  return current === null ? button.textContent : current.textContent;
}

/** 主按钮文案槽里叠着的全部候选，按 DOM 先后；宽度取其中最宽的那条。 */
function slotOptions(button: HTMLButtonElement): (string | null)[] {
  const current = button.querySelector("[data-current]");
  if (current === null || current.parentElement === null) throw new Error("按钮里没有文案槽");
  return [...current.parentElement.children].map((option) => option.textContent);
}

/**
 * 显示的文案恰为 text 的按钮。骨架里的（aria-hidden）不算：
 * 骨架换成内容时叠在上面淡出，jsdom 不出帧，它会一直留着。
 */
function buttonsByText(text: string): HTMLButtonElement[] {
  return [...dialog().querySelectorAll<HTMLButtonElement>("button")].filter((b) => labelOf(b) === text && b.closest('[aria-hidden="true"]') === null);
}

const heroTitle = () => {
  const h = dialog().querySelector("h2");
  if (h === null) throw new Error("头图没有标题");
  return h.textContent;
};

/** 头图标签行紧贴在标题上方：类型、平台、分类。 */
const heroTags = () => {
  const row = dialog().querySelector("h2")?.previousElementSibling;
  if (row === null || row === undefined) throw new Error("头图没有标签行");
  return [...row.children].map((tag) => tag.textContent);
};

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
  const fabric = { loaders: [{ kind: "fabric" as const, version: "0.16.5" }] };
  bootOverrides(ipc, { instances: [instanceDto("生存", fabric), instanceDto("创造", fabric)], config: configDto({ selected_version: "生存" }) });
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("list_manifest", () => ({ latest: { release: "1.21.1", snapshot: "24w14a" }, versions: [], loader_errors: [], stale_since: null, fetch_error: null }));
  curseforge = deferred<ProjectDetail>();
  ipc.overrides.set("project_detail", (args: IpcArgs) => (args.platform === "modrinth" ? detail("modrinth", "AANobbMI", "Sodium") : curseforge.promise));
  const version = (args: IpcArgs) => modVersion(`${String(args.platform)}-v1`, { platform: args.platform === "curseforge" ? "curseforge" : "modrinth", project_id: String(args.projectId) });
  ipc.overrides.set("list_mod_versions", (args: IpcArgs) => ({ versions: [version(args)], truncated: false }));
  ipc.overrides.set("match_instances", (args: IpcArgs) => [match("生存", { best_version: version(args) }), match("创造", { best_version: version(args) })]);
  ipc.overrides.set("plan_install", () => ({ items: [], optional: [], skipped: [] }));
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("资源详情：头图标签行", () => {
  it("分类写中文名；认不出的分类不显示也不占名额，最多 3 个", async () => {
    ipc.overrides.set("project_detail", () => ({
      ...detail("modrinth", "AANobbMI", "Sodium"),
      categories: ["brand-new-tag", "equipment", "Technology", "game-mechanics", "colored-lighting", "bloom"],
    }));
    await mount();
    expect(heroTags()).toEqual(["Mod", "Modrinth", "CurseForge", "装备", "游戏机制", "彩色光照"]);
  });

  it("分类全都认不出时只留类型与平台标，英文原文不出现", async () => {
    ipc.overrides.set("project_detail", () => ({ ...detail("modrinth", "AANobbMI", "Sodium"), categories: ["Performance", "Utility & QoL"] }));
    await mount();
    expect(heroTags()).toEqual(["Mod", "Modrinth", "CurseForge"]);
    expect(dialog().textContent).not.toContain("Performance");
  });

  it("类型标跟结果卡走：数据包结果点进同时发布成 Mod 的工程标数据包，安装仍按详情给的类型判定", async () => {
    await mount({ ...TARGET, listedType: "data_pack" });
    expect(heroTags()[0]).toBe("数据包");
    expect(callsOf(ipc, "match_instances").map((a) => a.resourceType)).toEqual(["mod"]);
  });

  it("没有结果卡（路由直开、前置点进来）时按详情给的类型标", async () => {
    await mount({ ...TARGET, listedType: null });
    expect(heroTags()[0]).toBe("Mod");
  });

  it("合并卡切到另一个平台后看的是那边的工程，按它自己的类型标", async () => {
    await mount({ ...TARGET, listedType: "data_pack" });
    act(() => radio("CurseForge").click());
    await act(async () => {
      curseforge.resolve(detail("curseforge", CF_ID, "Sodium（CurseForge）"));
      await settle();
    });
    expect(heroTitle()).toBe("Sodium（CurseForge）");
    expect(heroTags()[0]).toBe("Mod");
  });

  it("没有预览图时，底纹的花瓣全部落在左侧文字区（卡面左 55%，viewBox 宽 320 里的 176）以外", async () => {
    await mount();
    const petals = [...dialog().querySelectorAll<SVGElement>("[data-lane] svg[data-glyph]")].map((p) => Number(p.style.getPropertyValue("--px")));
    expect(petals).toHaveLength(4);
    expect(Math.min(...petals)).toBeGreaterThanOrEqual(176);
  });
});

describe("资源详情：默认勾选", () => {
  const fabric = { loaders: [{ kind: "fabric" as const, version: "0.16.5" }] };
  const SINGLE: DetailTarget = { platform: "modrinth", projectId: "AANobbMI", sources: [], listedType: "mod" };
  const best = modVersion("modrinth-v1", { project_id: "AANobbMI" });
  const checked = (instance: string) => target(instance).getAttribute("aria-checked");

  /** 实例列表已经读到之后才打开详情：用户点开卡片时都是这样。 */
  async function openAfterBoot() {
    const app = (open: DetailTarget | null) => (
      <LauncherProvider>
        <ShellProvider>
          <ResourceDetail target={open} onClose={() => undefined} fitInstance={null} online />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    );
    view = render(app(null));
    await flush();
    view.rerender(app(SINGLE));
    await flush();
  }

  /** 看过一次这个资源，缓存里留下只有「生存」的矩阵；之后建好新实例并选中它，再打开同一个资源。 */
  async function reopenAfterCreating(reloaded: Deferred<InstanceMatch[]>) {
    bootOverrides(ipc, { instances: [instanceDto("生存", fabric)], config: configDto({ selected_version: "生存" }) });
    ipc.overrides.set("match_instances", () => [match("生存", { best_version: best })]);
    await openAfterBoot();
    view?.unmount();

    bootOverrides(ipc, { instances: [instanceDto("生存", fabric), instanceDto("新世界", fabric)], config: configDto({ selected_version: "新世界" }) });
    ipc.overrides.set("match_instances", () => reloaded.promise);
    await openAfterBoot();
  }

  it("缓存的矩阵早于新实例：等重取回来覆盖到它再落定，新实例第一次打开就被勾上", async () => {
    const reloaded = deferred<InstanceMatch[]>();
    await reopenAfterCreating(reloaded);
    expect(checked("新世界")).toBe("false");
    expect(dialog().textContent).toContain("请勾选实例后安装");

    await act(async () => {
      reloaded.resolve([match("生存", { best_version: best }), match("新世界", { best_version: best })]);
      await settle();
    });
    expect([checked("新世界"), checked("生存")]).toEqual(["true", "false"]);
    expect(dialog().textContent).toContain("已选 1 个实例");
  });

  it("等重取期间用户自己勾了别的实例：默认勾选不再落定，不盖掉用户的选择", async () => {
    const reloaded = deferred<InstanceMatch[]>();
    await reopenAfterCreating(reloaded);
    act(() => target("生存").click());
    await act(async () => {
      reloaded.resolve([match("生存", { best_version: best }), match("新世界", { best_version: best })]);
      await settle();
    });
    expect([checked("新世界"), checked("生存")]).toEqual(["false", "true"]);
  });

  it("重取后矩阵里仍没有的实例不拦着默认勾选，也不反复重取", async () => {
    bootOverrides(ipc, { instances: [instanceDto("生存", fabric), instanceDto("占位", fabric)], config: configDto({ selected_version: "生存" }) });
    ipc.overrides.set("match_instances", () => [match("生存", { best_version: best })]);
    await openAfterBoot();
    expect([checked("生存"), checked("占位")]).toEqual(["true", "false"]);
    expect(callsOf(ipc, "match_instances")).toHaveLength(2);
  });

  it("实例列表还没读到时不落定：矩阵先到也要等列表，当前实例照样被勾上", async () => {
    const list = deferred<ReturnType<typeof instanceDto>[]>();
    ipc.overrides.set("list_instances", () => list.promise);
    ipc.overrides.set("match_instances", () => [match("生存", { best_version: best })]);
    ipc.overrides.set("get_config", () => configDto({ selected_version: "生存" }));
    await mount(SINGLE);
    expect(callsOf(ipc, "match_instances")).toHaveLength(1);

    await act(async () => {
      list.resolve([instanceDto("生存", fabric)]);
      await settle();
    });
    expect(checked("生存")).toBe("true");
  });
});

describe("资源详情：合并卡切换来源", () => {
  it("新平台的详情到达前接着显示旧详情并标出正在切换；焦点一直在来源分段控件上，安装面板的勾选不丢", async () => {
    await mount();
    expect(heroTitle()).toBe("Sodium");
    act(() => target("创造").click());
    expect([target("生存").getAttribute("aria-checked"), target("创造").getAttribute("aria-checked")]).toEqual(["true", "true"]);

    const cf = radio("CurseForge");
    act(() => cf.focus());
    act(() => cf.click());
    await flush();
    expect(cf.isConnected).toBe(true);
    expect(document.activeElement).toBe(cf);
    expect(cf.getAttribute("aria-checked")).toBe("true");
    expect(heroTitle()).toBe("Sodium");
    expect(dialog().querySelector('[aria-busy="true"]')).not.toBeNull();
    // 加载指示照加载门延迟出现，切换很快时不闪
    expect(dialog().querySelector('[role="status"]')).toBeNull();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(LOADING_DELAY_MS);
    });
    expect(dialog().querySelector('[role="status"]')).not.toBeNull();
    expect(document.activeElement).toBe(cf);

    await act(async () => {
      curseforge.resolve(detail("curseforge", CF_ID, "Sodium（CurseForge）"));
      await settle();
    });
    expect(heroTitle()).toBe("Sodium（CurseForge）");
    expect(document.activeElement).toBe(cf);
    expect(dialog().querySelector('[aria-busy="true"]')).toBeNull();
    expect(dialog().querySelector('[role="status"]')).toBeNull();
    expect([target("生存").getAttribute("aria-checked"), target("创造").getAttribute("aria-checked")]).toEqual(["true", "true"]);
    expect(callsOf(ipc, "project_detail")).toEqual([
      { platform: "modrinth", projectId: "AANobbMI" },
      { platform: "curseforge", projectId: CF_ID },
    ]);
    expect(callsOf(ipc, "match_instances").map((a) => a.platform)).toContain("curseforge");
  });

  it("统计条的下载量与关注数写明是哪个平台的，换来源后随新平台的详情一起换", async () => {
    const counts = () => [...dialog().querySelectorAll(`.${styles.stat}`)].slice(0, 2).map((stat) => [...stat.children].map((part) => part.textContent));
    await mount();
    expect(counts()).toEqual([
      ["Modrinth 下载量", "100"],
      ["Modrinth 关注数", "1"],
    ]);

    act(() => radio("CurseForge").click());
    await flush();
    // 新平台的详情还没到，显示的仍是 Modrinth 的数，标签不能先换
    expect(counts()[0]).toEqual(["Modrinth 下载量", "100"]);
    await act(async () => {
      curseforge.resolve({ ...detail("curseforge", CF_ID, "Sodium"), downloads: 41, follows: null });
      await settle();
    });
    expect(counts()).toEqual([
      ["CurseForge 下载量", "41"],
      ["CurseForge 关注数", "平台未提供"],
    ]);
  });

  it("换来源后介绍正文整段重挂：新平台的段落是新元素，不复用旧段落（让位会把旧段落当成同一段变高了去滑）", async () => {
    ipc.overrides.set("project_detail", (args: IpcArgs) =>
      args.platform === "modrinth" ? { ...detail("modrinth", "AANobbMI", "Sodium"), body: "Modrinth 第一段\n\nModrinth 第二段" } : curseforge.promise,
    );
    await mount();
    const paragraphs = () => [...dialog().querySelectorAll<HTMLElement>('[role="tabpanel"] p')];
    const before = paragraphs();
    expect(before.map((p) => p.textContent)).toEqual(["Modrinth 第一段", "Modrinth 第二段"]);

    act(() => radio("CurseForge").click());
    await act(async () => {
      curseforge.resolve({ ...detail("curseforge", CF_ID, "Sodium（CurseForge）"), body: "CurseForge 第一段\n\nCurseForge 第二段\n\nCurseForge 第三段" });
      await settle();
    });
    const after = paragraphs();
    expect(after.map((p) => p.textContent)).toEqual(["CurseForge 第一段", "CurseForge 第二段", "CurseForge 第三段"]);
    expect(before.map((p) => p.isConnected)).toEqual([false, false]);
  });

  it("切换后选定的版本回到「自动」：上一个平台的版本 id 在新平台上不存在", async () => {
    await mount();
    const versionsTab = [...dialog().querySelectorAll<HTMLElement>('[role="tab"]')].find((t) => t.textContent === "版本");
    if (versionsTab === undefined) throw new Error("没有版本标签");
    act(() => versionsTab.click());
    await flush();
    const row = [...dialog().querySelectorAll<HTMLElement>('[role="option"]')].find((o) => o.textContent !== null && o.textContent.includes("modrinth-v1"));
    if (row === undefined) throw new Error("版本列表里没有 modrinth-v1");
    act(() => row.click());
    await flush();
    expect(callsOf(ipc, "match_instances").map((a) => a.modVersionId)).toContain("modrinth-v1");

    act(() => radio("CurseForge").click());
    curseforge.resolve(detail("curseforge", CF_ID, "Sodium（CurseForge）"));
    await flush();
    const cfMatches = callsOf(ipc, "match_instances").filter((a) => a.platform === "curseforge");
    expect(cfMatches.map((a) => a.modVersionId)).toEqual([null]);
  });

  it("新平台的详情到达前与没取到时，版本列表是上一个平台的：整块点不到，没取到时也不标正在读；切回原平台后恢复，点选照常记下", async () => {
    await mount();
    const versionsTab = [...dialog().querySelectorAll<HTMLElement>('[role="tab"]')].find((t) => t.textContent === "版本");
    if (versionsTab === undefined) throw new Error("没有版本标签");
    act(() => versionsTab.click());
    await flush();
    const list = () => {
      const found = [...dialog().querySelectorAll<HTMLElement>(`.${styles.versions}.${styles.dimmable}`)];
      if (found.length !== 1) throw new Error(`版本标签里应只有一份列表，实际有 ${found.length} 份`);
      return found[0];
    };
    const pinnedTo = () => callsOf(ipc, "match_instances").map((a) => a.modVersionId);
    expect(list().hasAttribute("inert")).toBe(false);

    act(() => radio("CurseForge").click());
    await flush();
    expect(list().textContent).toContain("modrinth-v1");
    expect(list().hasAttribute("inert")).toBe(true);

    await act(async () => {
      curseforge.reject(new IpcError("network_failed", "CurseForge 暂时没有响应"));
      await settle();
    });
    expect(radio("CurseForge").getAttribute("aria-checked")).toBe("true");
    expect(list().textContent).toContain("modrinth-v1");
    expect(list().hasAttribute("inert")).toBe(true);
    expect(list().hasAttribute("aria-busy")).toBe(false);

    act(() => radio("Modrinth").click());
    await flush();
    expect(list().hasAttribute("inert")).toBe(false);
    expect(pinnedTo()).not.toContain("modrinth-v1");
    const row = [...list().querySelectorAll<HTMLElement>('[role="option"]')].find((o) => o.textContent !== null && o.textContent.includes("modrinth-v1"));
    if (row === undefined) throw new Error("版本列表里没有 modrinth-v1");
    act(() => row.click());
    await flush();
    expect(pinnedTo()).toContain("modrinth-v1");
  });

  it("新平台的判定到达前沿用旧判定，但不拿旧平台的版本去算新平台的安装计划：预览接着显示上一份，不闪失败", async () => {
    const cfMatches = deferred<InstanceMatch[]>();
    const version = (platform: ProjectDetail["platform"], projectId: string) => modVersion(`${platform}-v1`, { platform, project_id: projectId });
    ipc.overrides.set("match_instances", (args: IpcArgs) =>
      args.platform === "curseforge"
        ? cfMatches.promise
        : [match("生存", { best_version: version("modrinth", "AANobbMI") }), match("创造", { best_version: version("modrinth", "AANobbMI") })],
    );
    // 后端按平台与工程去找版本：版本 id 不属于这个平台时找不到，计划算不出来
    ipc.overrides.set("plan_install", (args: IpcArgs) => {
      const platform = String(args.platform);
      if (!String(args.modVersionId).startsWith(`${platform}-`)) throw new IpcError("not_found", `${platform} 上没有版本 ${String(args.modVersionId)}`);
      const main = version(platform === "curseforge" ? "curseforge" : "modrinth", String(args.projectId));
      const dep = modVersion(`${platform}-fabric-api`, { platform: main.platform, project_id: `${platform}-fabric-api` });
      return {
        items: [
          { version: main, title: "Sodium", icon_url: null, required_by: null, already_satisfied: false },
          { version: dep, title: `Fabric API（${platform}）`, icon_url: null, required_by: main.project_id, already_satisfied: false },
        ],
        optional: [],
        skipped: [],
      };
    });
    const plans = () => callsOf(ipc, "plan_install").map((a) => `${String(a.versionId)}:${String(a.platform)}:${String(a.projectId)}:${String(a.modVersionId)}`);
    await mount();
    expect(target("生存").getAttribute("aria-checked")).toBe("true");
    expect(plans()).toEqual(["生存:modrinth:AANobbMI:modrinth-v1"]);
    expect(liveText()).toContain("Fabric API（modrinth）");

    act(() => radio("CurseForge").click());
    await act(async () => {
      curseforge.resolve(detail("curseforge", CF_ID, "Sodium（CurseForge）"));
      await settle();
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(LOADING_DELAY_MS);
    });
    expect(heroTitle()).toBe("Sodium（CurseForge）");
    expect(target("生存").getAttribute("aria-checked")).toBe("true");
    expect(plans()).toEqual(["生存:modrinth:AANobbMI:modrinth-v1"]);
    expect(liveText()).not.toContain("无法计算需要一并安装的文件");
    expect(liveText()).toContain("Fabric API（modrinth）");

    await act(async () => {
      cfMatches.resolve([match("生存", { best_version: version("curseforge", CF_ID) }), match("创造", { best_version: version("curseforge", CF_ID) })]);
      await settle();
    });
    expect(plans()).toEqual(["生存:modrinth:AANobbMI:modrinth-v1", `生存:curseforge:${CF_ID}:curseforge-v1`]);
    expect(liveText()).not.toContain("无法计算需要一并安装的文件");
    expect(liveText()).toContain("Fabric API（curseforge）");
  });

  it("资源包换来源、新平台的判定还没到：底栏与 Mod 一样写「正在计算」，不报另一个平台那个文件的大小", async () => {
    const cfMatches = deferred<InstanceMatch[]>();
    const pack = (platform: ProjectDetail["platform"], projectId: string, title: string): ProjectDetail => ({ ...detail(platform, projectId, title), resource_type: "resource_pack", loaders: [] });
    const file = (platform: ProjectDetail["platform"], projectId: string, size: number) => modVersion(`${platform}-rp`, { platform, project_id: projectId, loaders: [], file_size: size });
    ipc.overrides.set("project_detail", (args: IpcArgs) => (args.platform === "modrinth" ? pack("modrinth", "AANobbMI", "柔光") : curseforge.promise));
    ipc.overrides.set("list_mod_versions", (args: IpcArgs) => ({
      versions: [args.platform === "curseforge" ? file("curseforge", CF_ID, 4096) : file("modrinth", "AANobbMI", 1024)],
      truncated: false,
    }));
    ipc.overrides.set("match_instances", (args: IpcArgs) =>
      args.platform === "curseforge" ? cfMatches.promise : [match("生存", { best_version: file("modrinth", "AANobbMI", 1024) }), match("创造", { best_version: file("modrinth", "AANobbMI", 1024) })],
    );
    const footNote = () => {
      const notes = [...dialog().querySelectorAll<HTMLElement>(`.${styles.footerHost} .${styles.footNote}`)];
      if (notes.length !== 1) throw new Error(`底栏应只有一条说明，实际有 ${notes.length} 条`);
      return notes[0].textContent;
    };
    await mount({ ...TARGET, listedType: "resource_pack" });
    expect(target("生存").getAttribute("aria-checked")).toBe("true");
    expect(footNote()).toBe(`已选 1 个实例 · 共 1 个文件待下载 · 约 ${formatBytes(1024)}`);

    act(() => radio("CurseForge").click());
    await act(async () => {
      curseforge.resolve(pack("curseforge", CF_ID, "柔光（CurseForge）"));
      await settle();
    });
    expect(heroTitle()).toBe("柔光（CurseForge）");
    expect(footNote()).toBe("已选 1 个实例 · 正在计算需要下载的文件…");

    await act(async () => {
      cfMatches.resolve([match("生存", { best_version: file("curseforge", CF_ID, 4096) }), match("创造", { best_version: file("curseforge", CF_ID, 4096) })]);
      await settle();
    });
    expect(footNote()).toBe(`已选 1 个实例 · 共 1 个文件待下载 · 约 ${formatBytes(4096)}`);
  });

  it("新平台的详情没取到：旧详情留着，原位报错并能重试，也能切回原来的平台", async () => {
    await mount();
    act(() => radio("CurseForge").click());
    await act(async () => {
      curseforge.reject(new IpcError("network_failed", "CurseForge 暂时没有响应"));
      await settle();
    });
    expect(heroTitle()).toBe("Sodium");
    expect(dialog().textContent).toContain("无法加载资源详情");
    expect(dialog().textContent).toContain("CurseForge 暂时没有响应");

    curseforge = deferred<ProjectDetail>();
    const retry = [...dialog().querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === "重试");
    if (retry === undefined) throw new Error("没有重试按钮");
    act(() => retry.click());
    await flush();
    // 说明块撤下时退场淡出，这段时间已不可交互
    expect(liveText()).not.toContain("CurseForge 暂时没有响应");
    expect(dialog().querySelector('[aria-busy="true"]')).not.toBeNull();

    act(() => radio("Modrinth").click());
    await flush();
    expect(heroTitle()).toBe("Sodium");
    expect(dialog().querySelector('[aria-busy="true"]')).toBeNull();
    expect(liveText()).not.toContain("无法加载资源详情");
  });

  it("加载指示常驻一个槽位：出现与淡出都在槽里，分段控件不被挤开；等得久时旧的统计与正文淡下去，到达后淡回来", async () => {
    await mount();
    const slot = dialog().querySelector<HTMLElement>(`.${styles.switchSlot}`);
    if (slot === null) throw new Error("来源切换旁没有常驻的指示槽");
    expect(slot.childElementCount).toBe(0);
    const stale = () => [...dialog().querySelectorAll(`.${styles.dimmable}[data-stale]`)].map((el) => el.className.split(" ")[0]);

    act(() => radio("CurseForge").click());
    await flush();
    expect(stale()).toEqual([]);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(LOADING_DELAY_MS);
    });
    expect(slot.querySelector('[role="status"]')).not.toBeNull();
    expect(stale()).toEqual([styles.heroInner, styles.stats, styles.dimmable, styles.sideColumn]);

    await act(async () => {
      curseforge.resolve(detail("curseforge", CF_ID, "Sodium（CurseForge）"));
      await settle();
    });
    // 退场中的指示还在槽里淡出，但已不是状态通告
    expect(slot.childElementCount).toBe(1);
    expect(slot.querySelector('[role="status"]')).toBeNull();
    expect(stale()).toEqual([]);
  });
});

describe("资源详情：加载占位", () => {
  const SINGLE: DetailTarget = { platform: "modrinth", projectId: "AANobbMI", sources: [], listedType: "mod" };
  let pending: Deferred<ProjectDetail>;

  beforeEach(() => {
    pending = deferred<ProjectDetail>();
    ipc.overrides.set("project_detail", () => pending.promise);
  });

  /** 底栏里的按钮（页脚挂载点里的）：文字与是否禁用。 */
  const footerButtons = () =>
    [...dialog().querySelectorAll<HTMLButtonElement>("button")].filter((b) => b.closest(`.${styles.footerHost}`) !== null).map((b) => [labelOf(b), b.disabled] as const);

  it("详情没到时：骨架照正文的结构占位（头图、5 格统计条、标签行），300 ms 内只占位不现身；底栏照安装面板占好取消与主按钮", async () => {
    await mount(SINGLE);
    const skeleton = dialog().querySelector<HTMLElement>("[data-pending]");
    if (skeleton === null) throw new Error("加载门的等待期没有占位");
    expect(skeleton.querySelectorAll(`.${styles.stats} > .${styles.stat}`)).toHaveLength(5);
    expect(skeleton.querySelector(`.${styles.tabsRow} > .${styles.tabsSkeleton}`)).not.toBeNull();
    expect(footerButtons()).toEqual([
      ["取消", false],
      ["安装", true],
    ]);
    // 主按钮按最长的「安装到 n 个实例」占宽（两个实例）：详情到达后面板的主按钮也是这个宽度
    expect(buttonsByText("安装").map(slotOptions)).toEqual([["安装", "安装到 2 个实例"]]);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(LOADING_DELAY_MS);
    });
    expect(dialog().querySelector("[data-pending]")).toBeNull();
    expect(dialog().querySelector('[aria-busy="true"]')).not.toBeNull();

    await act(async () => {
      pending.resolve(detail("modrinth", "AANobbMI", "Sodium"));
      await settle();
    });
    // 骨架现身过就至少停留一个加载门时长，之后才换成正文
    expect(dialog().querySelector("h2")).toBeNull();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(LOADING_DELAY_MS);
    });
    expect(heroTitle()).toBe("Sodium");
    // 占位的底栏撤下，换成面板自己的：同样是取消与主按钮，只此一份
    expect(buttonsByText("安装").map(slotOptions)).toEqual([["安装", "安装到 2 个实例"]]);
    expect(buttonsByText("取消")).toHaveLength(1);
  });

  it("头图上的关闭不在对读屏隐藏的骨架层里，等待期就能用；详情到达后还是同一个按钮，焦点不丢", async () => {
    await mount(SINGLE);
    const close = () => {
      const found = [...dialog().querySelectorAll<HTMLButtonElement>('button[aria-label="关闭"]')];
      if (found.length !== 1) throw new Error(`头图上应只有一个关闭按钮，实际有 ${found.length} 个`);
      return found[0];
    };
    expect(dialog().querySelector("[data-pending]")).not.toBeNull();
    const waiting = close();
    expect(waiting.closest('[aria-hidden="true"]')).toBeNull();
    act(() => waiting.focus());

    await act(async () => {
      pending.resolve(detail("modrinth", "AANobbMI", "Sodium"));
      await settle();
    });
    expect(heroTitle()).toBe("Sodium");
    expect(close()).toBe(waiting);
    expect(document.activeElement).toBe(waiting);
  });

  it("从整合包结果卡点开：占位的底栏按新实例面板写", async () => {
    await mount({ ...SINGLE, listedType: "modpack" });
    expect(footerButtons()).toEqual([
      ["取消", false],
      ["安装为新实例", true],
    ]);
  });
});

describe("资源详情：安装面板", () => {
  const SINGLE: DetailTarget = { platform: "modrinth", projectId: "AANobbMI", sources: [], listedType: "mod" };

  /** 底栏里带文案槽的那颗按钮就是安装主按钮。 */
  function primary(): HTMLButtonElement {
    const found = [...dialog().querySelectorAll<HTMLButtonElement>(`.${styles.footerHost} button`)].filter((b) => b.querySelector("[data-current]") !== null);
    if (found.length !== 1) throw new Error(`底栏应只有一颗安装主按钮，实际有 ${found.length} 颗`);
    return found[0];
  }

  it("现有实例都装不了这个 Mod：提醒里给出新建，向导按 Mod 支持的游戏版本与加载器预设好", async () => {
    let shell: ShellApi | undefined;
    function ShellProbe() {
      shell = useShell();
      return null;
    }
    bootOverrides(ipc, { instances: [instanceDto("原版")], config: configDto({ selected_version: "原版" }) });
    ipc.overrides.set("list_manifest", () => ({
      latest: { release: "1.21.1", snapshot: "24w14a" },
      versions: [{ id: "1.21.1", release_type: "release", release_time: "2024-08-08T00:00:00Z", loaders: ["fabric", "quilt", "forge", "neoforge"] }],
      loader_errors: [],
      stale_since: null,
      fetch_error: null,
    }));
    ipc.overrides.set("match_instances", () => [match("原版", { state: "incompatible", loaders: [], compatibility: { kind: "mismatch", reason: { kind: "no_mod_loader" } }, best_version: null })]);
    view = render(
      <LauncherProvider>
        <ShellProvider>
          <ShellProbe />
          <ResourceDetail target={SINGLE} onClose={() => undefined} fitInstance={null} online />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>,
    );
    await flush();
    expect(liveText()).toContain(INSTALL_COPY.noneSuits);
    const [create] = buttonsByText(INSTALL_COPY.createForMod);
    act(() => create.click());
    if (shell === undefined) throw new Error("没有拿到外壳");
    expect(shell.createInstance).toEqual({ open: true, preset: { mcVersion: "1.21.1", loaders: ["fabric"], onCreated: expect.any(Function) } });
  });

  it("现有实例只能经 Connector 安装：没勾时提醒说不原生支持、也可经 Connector 安装，仍给新建；勾上后提醒收起", async () => {
    bootOverrides(ipc, { instances: [instanceDto("创造", { mc_version: "1.20.1", loaders: [{ kind: "forge", version: "47.3.0" }] })], config: configDto({ selected_version: "创造" }) });
    ipc.overrides.set("list_manifest", () => ({
      latest: { release: "1.21.1", snapshot: "24w14a" },
      versions: [{ id: "1.21.1", release_type: "release", release_time: "2024-08-08T00:00:00Z", loaders: ["fabric", "quilt", "forge", "neoforge"] }],
      loader_errors: [],
      stale_since: null,
      fetch_error: null,
    }));
    const fabric = modVersion("fabric-1201", { project_id: "AANobbMI", game_versions: ["1.20.1"], loaders: ["fabric"] });
    ipc.overrides.set("match_instances", () => [
      match("创造", {
        mc_version: "1.20.1",
        loaders: ["forge"],
        state: "incompatible",
        compatibility: { kind: "mismatch", reason: { kind: "loader_mismatch", needed: ["fabric"], installed: ["forge"] } },
        best_version: null,
        bridge: { version: fabric, connector_installed: false },
      }),
    ]);
    await mount(SINGLE);
    expect(liveText()).toContain(INSTALL_COPY.noneSuitsBridgeable);
    expect(liveText()).not.toContain(INSTALL_COPY.noneSuits);
    expect(buttonsByText(INSTALL_COPY.createForMod)).toHaveLength(1);

    const box = [...dialog().querySelectorAll<HTMLElement>('[role="checkbox"]')].find((el) => el.textContent === INSTALL_COPY.withConnector);
    if (box === undefined) throw new Error("没有出现「经 Sinytra Connector 安装」");
    act(() => box.click());
    await flush();
    expect(liveText()).not.toContain(INSTALL_COPY.noneSuitsBridgeable);
    expect(liveText()).not.toContain(INSTALL_COPY.noneSuits);
  });

  it("「另存为…」：「自动」时不可用并说明要先选版本；选定版本后从下载文件夹打开选择框，选好就排一个另存任务", async () => {
    const pickFolder = vi.fn((defaultPath: string, title: string) => Promise.resolve<string | null>(`${defaultPath}\\服务器 Mod|${title}`));
    view = render(
      <LauncherProvider>
        <ShellProvider>
          <PickFolderProvider value={pickFolder}>
            <ResourceDetail target={SINGLE} onClose={() => undefined} fitInstance={null} online />
          </PickFolderProvider>
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>,
    );
    await flush();
    const [saveAs] = buttonsByText(INSTALL_COPY.saveAs);
    expect(saveAs.getAttribute("aria-disabled")).toBe("true");
    focusByKeyboard(saveAs);
    expect(document.querySelector('[role="tooltip"]')?.textContent).toBe(INSTALL_COPY.saveAsNeedsVersion);
    act(() => saveAs.click());
    await flush();
    expect(pickFolder).not.toHaveBeenCalled();

    const versionsTab = [...dialog().querySelectorAll<HTMLElement>('[role="tab"]')].find((t) => t.textContent === "版本");
    if (versionsTab === undefined) throw new Error("没有版本标签");
    act(() => versionsTab.click());
    await flush();
    const row = [...dialog().querySelectorAll<HTMLElement>('[role="option"]')].find((o) => o.textContent !== null && o.textContent.includes("modrinth-v1"));
    if (row === undefined) throw new Error("版本列表里没有 modrinth-v1");
    act(() => row.click());
    await flush();
    expect(saveAs.hasAttribute("aria-disabled")).toBe(false);
    act(() => saveAs.click());
    await flush();
    const downloads = callsOf(ipc, "downloads_folder");
    expect(downloads).toHaveLength(1);
    expect(pickFolder).toHaveBeenCalledTimes(1);
    const [defaultPath, title] = pickFolder.mock.calls[0];
    expect(title).toBe(INSTALL_COPY.saveAsTitle);
    expect(callsOf(ipc, "save_resource_file")).toEqual([
      { taskId: expect.any(String), folder: `${defaultPath}\\服务器 Mod|${title}`, platform: "modrinth", projectId: "AANobbMI", fileVersionId: "modrinth-v1" },
    ]);
  });

  it("主按钮的文案随勾选数换，占宽始终是最长的一条", async () => {
    await mount(SINGLE);
    const button = primary();
    // 文案槽里始终叠着最长的「安装到 2 个实例」：只勾一个时它在槽里占宽，勾满两个时它就是当前文案
    expect([labelOf(button), slotOptions(button)]).toEqual(["安装", ["安装", "安装到 2 个实例"]]);
    act(() => target("创造").click());
    expect([labelOf(button), slotOptions(button)]).toEqual(["安装到 2 个实例", ["安装到 2 个实例"]]);
    // 同一颗按钮换字，不重挂
    expect(primary()).toBe(button);
    act(() => target("创造").click());
    expect([labelOf(button), slotOptions(button)]).toEqual(["安装", ["安装", "安装到 2 个实例"]]);
  });

  it("换版本后新矩阵到达前沿用上一份判定：勾选与判定不先变回「正在判断」，这段时间不能安装，等得久了淡下去", async () => {
    const pinnedMatches = deferred<InstanceMatch[]>();
    const best = modVersion("modrinth-v1", { project_id: "AANobbMI" });
    ipc.overrides.set("match_instances", (args: IpcArgs) =>
      args.modVersionId === null ? [match("生存", { best_version: best }), match("创造", { best_version: best })] : pinnedMatches.promise,
    );
    await mount(SINGLE);
    expect(target("生存").getAttribute("aria-checked")).toBe("true");
    expect(primary().disabled).toBe(false);

    const versionsTab = [...dialog().querySelectorAll<HTMLElement>('[role="tab"]')].find((t) => t.textContent === "版本");
    if (versionsTab === undefined) throw new Error("没有版本标签");
    act(() => versionsTab.click());
    await flush();
    const row = [...dialog().querySelectorAll<HTMLElement>('[role="option"]')].find((o) => o.textContent !== null && o.textContent.includes("modrinth-v1"));
    if (row === undefined) throw new Error("版本列表里没有 modrinth-v1");
    act(() => row.click());
    await flush();
    expect(callsOf(ipc, "match_instances").map((a) => a.modVersionId)).toContain("modrinth-v1");

    const targets = () => {
      const el = dialog().querySelector<HTMLElement>('[role="group"][aria-busy="true"]');
      if (el === null) throw new Error("新矩阵在路上时目标列表没有标出正在读");
      return el;
    };
    expect(target("生存").getAttribute("aria-checked")).toBe("true");
    expect(target("生存").getAttribute("aria-label")).toMatch(/^生存，兼容/);
    expect(primary().disabled).toBe(true);
    expect(targets().hasAttribute("data-stale")).toBe(false);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(LOADING_DELAY_MS);
    });
    expect(targets().hasAttribute("data-stale")).toBe(true);

    await act(async () => {
      pinnedMatches.resolve([match("生存", { best_version: best }), match("创造", { best_version: best })]);
      await settle();
    });
    expect(dialog().querySelector('[role="group"][data-stale]')).toBeNull();
    expect(target("生存").getAttribute("aria-checked")).toBe("true");
    expect(primary().disabled).toBe(false);
  });

  it("合并卡换来源、新平台的详情到达前：右栏点不到、主按钮禁用，点安装不发出安装请求；来源切换控件不在点不到的区域里，焦点留在它上面", async () => {
    const pack = (platform: ProjectDetail["platform"], projectId: string, title: string): ProjectDetail => ({ ...detail(platform, projectId, title), resource_type: "resource_pack", loaders: [] });
    const file = (platform: ProjectDetail["platform"], projectId: string) => modVersion(`${platform}-rp`, { platform, project_id: projectId, loaders: [] });
    const fileOf = (args: IpcArgs) => (args.platform === "curseforge" ? file("curseforge", CF_ID) : file("modrinth", "AANobbMI"));
    ipc.overrides.set("project_detail", (args: IpcArgs) => (args.platform === "modrinth" ? pack("modrinth", "AANobbMI", "柔光") : curseforge.promise));
    ipc.overrides.set("list_mod_versions", (args: IpcArgs) => ({ versions: [fileOf(args)], truncated: false }));
    ipc.overrides.set("match_instances", (args: IpcArgs) => [match("生存", { best_version: fileOf(args) }), match("创造", { best_version: fileOf(args) })]);
    ipc.overrides.set("install_resource", () => new Promise(() => {}));
    const installs = () => callsOf(ipc, "install_resource").map((a) => `${String(a.versionId)}:${String(a.platform)}:${String(a.projectId)}`);
    const side = () => {
      const el = dialog().querySelector<HTMLElement>(`.${styles.sideColumn}`);
      if (el === null) throw new Error("详情里没有右栏");
      return el;
    };
    await mount({ ...TARGET, listedType: "resource_pack" });
    expect(target("生存").getAttribute("aria-checked")).toBe("true");
    expect(side().hasAttribute("inert")).toBe(false);
    expect(primary().disabled).toBe(false);

    const cf = radio("CurseForge");
    act(() => cf.focus());
    act(() => cf.click());
    await flush();
    expect(heroTitle()).toBe("柔光");
    expect(side().hasAttribute("inert")).toBe(true);
    expect(cf.closest("[inert]")).toBeNull();
    expect(document.activeElement).toBe(cf);
    expect(primary().disabled).toBe(true);
    act(() => primary().click());
    await flush();
    expect(installs()).toEqual([]);

    await act(async () => {
      curseforge.resolve(pack("curseforge", CF_ID, "柔光（CurseForge）"));
      await settle();
    });
    expect(heroTitle()).toBe("柔光（CurseForge）");
    expect(side().hasAttribute("inert")).toBe(false);
    expect(document.activeElement).toBe(cf);
    expect(primary().disabled).toBe(false);
    act(() => primary().click());
    await flush();
    expect(installs()).toEqual([`生存:curseforge:${CF_ID}`]);
  });

  it("整合包合并卡换来源、新平台的详情到达前：「安装为新实例」禁用，点了不导入上一个平台的包", async () => {
    const v = (platform: ProjectDetail["platform"], projectId: string) => modVersion(`${platform}-mp`, { platform, project_id: projectId, loaders: ["fabric"], game_versions: ["1.21.1"] });
    const modpack = (platform: ProjectDetail["platform"], projectId: string, title: string): ProjectDetail => ({ ...detail(platform, projectId, title), resource_type: "modpack", latest_version: v(platform, projectId) });
    ipc.overrides.set("project_detail", (args: IpcArgs) => (args.platform === "modrinth" ? modpack("modrinth", "MP1", "樱落") : curseforge.promise));
    ipc.overrides.set("list_mod_versions", (args: IpcArgs) => ({ versions: [args.platform === "curseforge" ? v("curseforge", CF_ID) : v("modrinth", "MP1")], truncated: false }));
    ipc.overrides.set("summarize_platform_modpack", () => new Promise(() => {}));
    ipc.overrides.set("install_modpack", () => new Promise(() => {}));
    const imports = () =>
      callsOf(ipc, "install_modpack").map((a) => {
        const src = a.source as { platform: string; project_id: string };
        return `${src.platform}:${src.project_id}`;
      });
    const install = () => {
      const found = buttonsByText("安装为新实例");
      if (found.length !== 1) throw new Error(`底栏应只有一个「安装为新实例」，实际有 ${found.length} 个`);
      return found[0];
    };
    await mount({ platform: "modrinth", projectId: "MP1", sources: [source("modrinth", "MP1"), source("curseforge", CF_ID)], listedType: "modpack" });
    expect(install().disabled).toBe(false);

    act(() => radio("CurseForge").click());
    await flush();
    expect(heroTitle()).toBe("樱落");
    expect(install().disabled).toBe(true);
    act(() => install().click());
    await flush();
    expect(imports()).toEqual([]);

    await act(async () => {
      curseforge.resolve(modpack("curseforge", CF_ID, "樱落（CurseForge）"));
      await settle();
    });
    expect(heroTitle()).toBe("樱落（CurseForge）");
    expect(install().disabled).toBe(false);
    act(() => install().click());
    await flush();
    expect(imports()).toEqual([`curseforge:${CF_ID}`]);
  });

  it("合并卡换来源、新平台的详情没取到：右栏照样点不到、主按钮禁用，点安装不装上一个平台那一份；重试在左栏可用；切回原平台立刻恢复，装的是原平台的", async () => {
    const pack = (platform: ProjectDetail["platform"], projectId: string, title: string): ProjectDetail => ({ ...detail(platform, projectId, title), resource_type: "resource_pack", loaders: [] });
    const file = (platform: ProjectDetail["platform"], projectId: string) => modVersion(`${platform}-rp`, { platform, project_id: projectId, loaders: [] });
    const fileOf = (args: IpcArgs) => (args.platform === "curseforge" ? file("curseforge", CF_ID) : file("modrinth", "AANobbMI"));
    ipc.overrides.set("project_detail", (args: IpcArgs) => (args.platform === "modrinth" ? pack("modrinth", "AANobbMI", "柔光") : curseforge.promise));
    ipc.overrides.set("list_mod_versions", (args: IpcArgs) => ({ versions: [fileOf(args)], truncated: false }));
    ipc.overrides.set("match_instances", (args: IpcArgs) => [match("生存", { best_version: fileOf(args) }), match("创造", { best_version: fileOf(args) })]);
    ipc.overrides.set("install_resource", () => new Promise(() => {}));
    const installs = () => callsOf(ipc, "install_resource").map((a) => `${String(a.versionId)}:${String(a.platform)}:${String(a.projectId)}`);
    const side = () => {
      const el = dialog().querySelector<HTMLElement>(`.${styles.sideColumn}`);
      if (el === null) throw new Error("详情里没有右栏");
      return el;
    };
    await mount({ ...TARGET, listedType: "resource_pack" });
    expect(target("生存").getAttribute("aria-checked")).toBe("true");
    expect(primary().disabled).toBe(false);

    act(() => radio("CurseForge").click());
    await act(async () => {
      curseforge.reject(new IpcError("network_failed", "CurseForge 暂时没有响应"));
      await settle();
    });
    expect(heroTitle()).toBe("柔光");
    expect(liveText()).toContain("CurseForge 暂时没有响应");
    expect(radio("CurseForge").getAttribute("aria-checked")).toBe("true");
    expect(side().hasAttribute("inert")).toBe(true);
    const retry = buttonsByText("重试");
    expect(retry).toHaveLength(1);
    expect(retry[0].closest("[inert]")).toBeNull();
    expect(primary().disabled).toBe(true);
    act(() => primary().click());
    await flush();
    expect(installs()).toEqual([]);

    act(() => radio("Modrinth").click());
    await flush();
    expect(radio("Modrinth").getAttribute("aria-checked")).toBe("true");
    expect(side().hasAttribute("inert")).toBe(false);
    expect(primary().disabled).toBe(false);
    act(() => primary().click());
    await flush();
    expect(installs()).toEqual(["生存:modrinth:AANobbMI"]);
  });

  it("整合包合并卡换来源、新平台的详情没取到：「安装为新实例」照样禁用，点了不导入上一个平台的包；切回原平台恢复", async () => {
    const v = (platform: ProjectDetail["platform"], projectId: string) => modVersion(`${platform}-mp`, { platform, project_id: projectId, loaders: ["fabric"], game_versions: ["1.21.1"] });
    const modpack = (platform: ProjectDetail["platform"], projectId: string, title: string): ProjectDetail => ({ ...detail(platform, projectId, title), resource_type: "modpack", latest_version: v(platform, projectId) });
    ipc.overrides.set("project_detail", (args: IpcArgs) => (args.platform === "modrinth" ? modpack("modrinth", "MP1", "樱落") : curseforge.promise));
    ipc.overrides.set("list_mod_versions", (args: IpcArgs) => ({ versions: [args.platform === "curseforge" ? v("curseforge", CF_ID) : v("modrinth", "MP1")], truncated: false }));
    ipc.overrides.set("summarize_platform_modpack", () => new Promise(() => {}));
    ipc.overrides.set("install_modpack", () => new Promise(() => {}));
    const imports = () =>
      callsOf(ipc, "install_modpack").map((a) => {
        const src = a.source as { platform: string; project_id: string };
        return `${src.platform}:${src.project_id}`;
      });
    const install = () => {
      const found = buttonsByText("安装为新实例");
      if (found.length !== 1) throw new Error(`底栏应只有一个「安装为新实例」，实际有 ${found.length} 个`);
      return found[0];
    };
    await mount({ platform: "modrinth", projectId: "MP1", sources: [source("modrinth", "MP1"), source("curseforge", CF_ID)], listedType: "modpack" });
    expect(install().disabled).toBe(false);

    act(() => radio("CurseForge").click());
    await act(async () => {
      curseforge.reject(new IpcError("network_failed", "CurseForge 暂时没有响应"));
      await settle();
    });
    expect(heroTitle()).toBe("樱落");
    expect(radio("CurseForge").getAttribute("aria-checked")).toBe("true");
    expect(install().disabled).toBe(true);
    act(() => install().click());
    await flush();
    expect(imports()).toEqual([]);

    act(() => radio("Modrinth").click());
    await flush();
    expect(install().disabled).toBe(false);
    act(() => install().click());
    await flush();
    expect(imports()).toEqual(["modrinth:MP1"]);
  });

  it("「加载更多」接上的那一页让位暂停：按钮与截断说明直接落到新的末尾，不从指针下面滑过新来的行；切筛选照常滑", async () => {
    const many = Array.from({ length: 45 }, (_, i) => modVersion(`modrinth-v${i}`, { project_id: "AANobbMI" }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: many, truncated: true }));
    await mount(SINGLE);
    const versionsTab = [...dialog().querySelectorAll<HTMLElement>('[role="tab"]')].find((t) => t.textContent === "版本");
    if (versionsTab === undefined) throw new Error("没有版本标签");
    act(() => versionsTab.click());
    await flush();
    const list = dialog().querySelector<HTMLElement>('[role="listbox"][aria-label="全部版本"]');
    const container = list === null ? null : list.closest<HTMLElement>(`.${styles.versions}`);
    if (list === null || container === null) throw new Error("版本标签里没有列表");
    const options = () => list.querySelectorAll('[role="option"]:not([inert])').length;
    expect(options()).toBe(30);
    // 开关只在那一次提交里开着：读出开关的增删记录
    const switches = new MutationObserver(() => undefined);
    switches.observe(container, { attributes: true, attributeFilter: [REFLOW_PAUSED_ATTR], attributeOldValue: true });

    const more = buttonsByText("加载更多");
    expect(more).toHaveLength(1);
    act(() => more[0].click());
    expect(options()).toBe(45);
    expect(switches.takeRecords().map((r) => r.oldValue)).toEqual([null, ""]);
    expect(container.hasAttribute(REFLOW_PAUSED_ATTR)).toBe(false);

    const onlyFits = [...dialog().querySelectorAll<HTMLElement>('[role="checkbox"]')].find((c) => c.textContent === "仅显示可安装到已有实例的版本");
    if (onlyFits === undefined) throw new Error("版本标签里没有筛选勾选");
    act(() => onlyFits.click());
    expect(switches.takeRecords()).toEqual([]);
    switches.disconnect();
  });

  it("版本列表被截断、「加载更多」后面还跟着截断说明时，按钮照样带居中的类，不靠排在最后才居中", async () => {
    const many = Array.from({ length: 45 }, (_, i) => modVersion(`modrinth-v${i}`, { project_id: "AANobbMI" }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: many, truncated: true }));
    await mount(SINGLE);
    const versionsTab = [...dialog().querySelectorAll<HTMLElement>('[role="tab"]')].find((t) => t.textContent === "版本");
    if (versionsTab === undefined) throw new Error("没有版本标签");
    act(() => versionsTab.click());
    await flush();
    const more = buttonsByText("加载更多");
    expect(more).toHaveLength(1);
    const host = more[0].closest("[data-tooltip-host]");
    if (host === null) throw new Error("「加载更多」外面没有提示宿主");
    expect(host.nextElementSibling?.textContent).toBe(DETAIL_COPY.versionsTruncated);
    expect(more[0].classList.contains(styles.loadMore)).toBe(true);
  });

  it("换来源后新平台的版本列表到达前，版本标签接着显示上一份且点不到，不塌成骨架", async () => {
    const cfVersions = deferred<ModVersionList>();
    ipc.overrides.set("list_mod_versions", (args: IpcArgs) =>
      args.platform === "curseforge" ? cfVersions.promise : { versions: [modVersion("modrinth-v1", { project_id: "AANobbMI" })], truncated: false },
    );
    await mount();
    const versionsTab = [...dialog().querySelectorAll<HTMLElement>('[role="tab"]')].find((t) => t.textContent === "版本");
    if (versionsTab === undefined) throw new Error("没有版本标签");
    act(() => versionsTab.click());
    await flush();

    act(() => radio("CurseForge").click());
    await act(async () => {
      curseforge.resolve(detail("curseforge", CF_ID, "Sodium（CurseForge）"));
      await settle();
    });
    const list = () => {
      const el = dialog().querySelector<HTMLElement>('[role="listbox"][aria-label="全部版本"]');
      if (el === null) throw new Error("版本标签里没有列表");
      return el;
    };
    expect(list().textContent).toContain("modrinth-v1");
    // 行尾写出加载器名称，不只是圆点
    expect(list().querySelector(`.${styles.versionLoaders}`)?.textContent).toBe("Fabric");
    expect(list().closest("[inert]")).not.toBeNull();
    expect(dialog().querySelector(`[role="tabpanel"] .${styles.rowSkeleton}`)).toBeNull();

    await act(async () => {
      cfVersions.resolve({ versions: [modVersion("curseforge-v1", { platform: "curseforge", project_id: CF_ID })], truncated: false });
      await settle();
    });
    expect(list().closest("[inert]")).toBeNull();
    expect([...list().querySelectorAll('[role="option"]:not([inert])')].map((o) => o.getAttribute("data-value"))).toEqual(["curseforge-v1"]);
  });

  it("CurseForge 的整份列表被截断时按各实例的游戏版本补拉：较早游戏版本的实例能用的版本出现在「只看可安装」的列表里", async () => {
    const fabric = { loaders: [{ kind: "fabric" as const, version: "0.16.5" }] };
    bootOverrides(ipc, { instances: [instanceDto("生存", fabric), instanceDto("旧档", { ...fabric, mc_version: "1.20.1" })], config: configDto({ selected_version: "生存" }) });
    const cf = (id: string, game: string, date: string) => modVersion(id, { platform: "curseforge", project_id: CF_ID, game_versions: [game], date_published: date });
    const NEW = cf("cf-new", "1.21.1", "2026-10-01T00:00:00Z");
    const MID = cf("cf-mid", "1.21.1", "2025-06-01T00:00:00Z");
    const OLD = cf("cf-old", "1.20.1", "2024-01-01T00:00:00Z");
    ipc.overrides.set("project_detail", () => detail("curseforge", CF_ID, "Sodium"));
    // 整份只翻到较新的文件；按游戏版本问时平台给得出页外的那些
    const byGame: Record<string, ModVersionList> = { "1.21.1": { versions: [NEW, MID], truncated: false }, "1.20.1": { versions: [OLD], truncated: false } };
    ipc.overrides.set("list_mod_versions", (args: IpcArgs) => {
      const games = args.gameVersions as string[];
      if (games.length === 0) return { versions: [NEW], truncated: true };
      const found = byGame[games[0]];
      if (found === undefined) throw new Error(`没有准备 ${games[0]} 的版本列表`);
      return found;
    });
    ipc.overrides.set("match_instances", () => [match("生存", { best_version: NEW }), match("旧档", { best_version: OLD })]);
    await mount({ platform: "curseforge", projectId: CF_ID, sources: [], listedType: "mod" });
    const versionsTab = [...dialog().querySelectorAll<HTMLElement>('[role="tab"]')].find((t) => t.textContent === "版本");
    if (versionsTab === undefined) throw new Error("没有版本标签");
    act(() => versionsTab.click());
    await flush();

    expect(callsOf(ipc, "list_mod_versions").map((a) => a.gameVersions)).toEqual([[], ["1.20.1"], ["1.21.1"]]);
    const list = dialog().querySelector<HTMLElement>('[role="listbox"][aria-label="全部版本"]');
    if (list === null) throw new Error("版本标签里没有列表");
    expect([...list.querySelectorAll('[role="option"]:not([inert])')].map((o) => o.getAttribute("data-value"))).toEqual(["cf-new", "cf-mid", "cf-old"]);
    // 补过仍不全：别的游戏版本的老文件还在页外，截断说明照旧
    expect(liveText()).toContain(DETAIL_COPY.versionsTruncated);
  });
});

describe("资源详情：版本列表按资源种类取", () => {
  it("数据包工程的版本标签与版本下拉只要能当数据包装的版本：别种资源的版本选不到", async () => {
    const dv = modVersion("kind-dp-1", { project_id: "KIND-DP", loaders: [] });
    ipc.overrides.set("project_detail", () => ({ ...detail("modrinth", "KIND-DP", "地形"), resource_type: "data_pack", loaders: [] }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [dv], truncated: false }));
    ipc.overrides.set("match_instances", () => [match("生存", { best_version: dv, world_copies: [] }), match("创造", { best_version: dv, world_copies: [] })]);
    await mount({ platform: "modrinth", projectId: "KIND-DP", sources: [], listedType: "data_pack" });
    expect(callsOf(ipc, "list_mod_versions")).toEqual([{ platform: "modrinth", projectId: "KIND-DP", gameVersions: [], loaders: [], resourceType: "data_pack" }]);
  });

  it("整合包的版本同样标 Mod 加载器：不按种类筛", async () => {
    const v = modVersion("kind-mp-1", { project_id: "KIND-MP", loaders: ["fabric"], game_versions: ["1.21.1"] });
    ipc.overrides.set("project_detail", () => ({ ...detail("modrinth", "KIND-MP", "樱落"), resource_type: "modpack", latest_version: v }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [v], truncated: false }));
    ipc.overrides.set("summarize_platform_modpack", () => new Promise(() => {}));
    await mount({ platform: "modrinth", projectId: "KIND-MP", sources: [], listedType: "modpack" });
    expect(callsOf(ipc, "list_mod_versions")).toEqual([{ platform: "modrinth", projectId: "KIND-MP", gameVersions: [], loaders: [], resourceType: null }]);
  });
});

describe("资源详情：数据包目标的顺序", () => {
  it("存档陆续读回来期间行不换位，判定原地换；全部读完后按判定整批排一次", async () => {
    // 最近游玩：一号 > 二号 > 三号。存档读回来之前三行都是「正在读取存档」，按最近游玩排
    bootOverrides(ipc, {
      instances: [instanceDto("一号", { last_played_at: 3_000 }), instanceDto("二号", { last_played_at: 2_000 }), instanceDto("三号", { last_played_at: 1_000 })],
      config: configDto({ selected_version: "一号" }),
    });
    const dv = modVersion("dp-1", { project_id: "DP1", loaders: [] });
    ipc.overrides.set("project_detail", () => ({ ...detail("modrinth", "DP1", "地形"), resource_type: "data_pack", loaders: [] }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [dv], truncated: false }));
    ipc.overrides.set("match_instances", () => ["一号", "二号", "三号"].map((id) => match(id, { best_version: dv, world_copies: [] })));
    const waiting = new Map<string, Deferred<unknown>>();
    ipc.overrides.set("list_instance_content", (args: IpcArgs) => {
      const d = deferred<unknown>();
      waiting.set(String(args.id), d);
      return d.promise;
    });
    const world = { dir_name: "w", level_status: "ok", level_error: null, name: "主世界", mode: null, last_played: null, game_version: null, size_bytes: 0, modified_at: null };
    const read = async (id: string, worlds: (typeof world)[]) => {
      const d = waiting.get(id);
      if (d === undefined) throw new Error(`「${id}」的存档还没开始读`);
      await act(async () => {
        d.resolve({ resource_packs: [], shader_packs: [], worlds });
        await settle();
      });
    };
    /** 目标列表从上到下：实例名与判定。 */
    const order = () => [...dialog().querySelectorAll<HTMLElement>('[role="group"] [role="checkbox"]')].map((el) => el.getAttribute("aria-label")?.split("，").slice(0, 2).join("，"));

    await mount({ platform: "modrinth", projectId: "DP1", sources: [], listedType: "data_pack" });
    expect(order()).toEqual(["一号，不可用", "二号，不可用", "三号，不可用"]);

    // 二号先读完、可以装了：一号还在读，二号不跳到最前面
    await read("二号", [world]);
    expect(order()).toEqual(["一号，不可用", "二号，兼容", "三号，不可用"]);
    await read("一号", []);
    expect(order()).toEqual(["一号，不可用", "二号，兼容", "三号，不可用"]);

    // 最后一个读完：能装的排到前面
    await read("三号", [world]);
    expect(order()).toEqual(["二号，兼容", "三号，兼容", "一号，不可用"]);
  });
});

describe("资源详情：前置层", () => {
  const DEP_ID = "P7lTUWxE";

  beforeEach(() => {
    ipc.overrides.set("project_detail", (args: IpcArgs) =>
      args.projectId === DEP_ID
        ? detail("modrinth", DEP_ID, "Fabric API")
        : { ...detail("modrinth", "AANobbMI", "Sodium"), dependencies: [{ platform: "modrinth", project_id: DEP_ID, title: "Fabric API", icon_url: null, author: "作者", latest_version: "0.92.2" }] },
    );
  });

  it("点进前置从新资源的开头看起，返回回到点进去之前看到的位置", async () => {
    await mount({ platform: "modrinth", projectId: "AANobbMI", sources: [], listedType: "mod" });
    const layer = dialog().querySelector<HTMLElement>('[data-layer-dir="0"]');
    const body = layer === null ? null : layer.parentElement;
    if (body === null) throw new Error("前置层不在弹窗主体里");
    // jsdom 不处理 CSS Modules，弹窗主体的滚动写成内联样式，滚动祖先才找得到它
    body.style.overflowY = "auto";
    body.scrollTop = 240;

    const dep = dialog().querySelector<HTMLButtonElement>('button[aria-label="查看前置 Fabric API"]');
    if (dep === null) throw new Error("介绍里没有前置");
    act(() => dep.click());
    await flush();
    expect(heroTitle()).toBe("Fabric API");
    expect(body.scrollTop).toBe(0);

    body.scrollTop = 90;
    const back = buttonsByText("返回 Sodium");
    expect(back).toHaveLength(1);
    act(() => back[0].click());
    await flush();
    expect(heroTitle()).toBe("Sodium");
    expect(body.scrollTop).toBe(240);
  });

  it("点进前置时新的一层从右边滑进来，返回时从左边滑进来；打开弹窗的第一层不另外滑", async () => {
    await mount({ platform: "modrinth", projectId: "AANobbMI", sources: [], listedType: "mod" });
    const layer = (dir: number) => {
      const el = dialog().querySelector<HTMLElement>(`[data-layer-dir="${dir}"]`);
      if (el === null) throw new Error(`没有方向为 ${dir} 的层`);
      return el;
    };
    expect(layer(0).style.transform).not.toContain("translateX");

    const dep = dialog().querySelector<HTMLButtonElement>('button[aria-label="查看前置 Fabric API"]');
    if (dep === null) throw new Error("介绍里没有前置");
    act(() => dep.click());
    await flush();
    expect(heroTitle()).toBe("Fabric API");
    expect(layer(1).style.transform).toContain("translateX(16px)");

    const back = buttonsByText("返回 Sodium");
    expect(back).toHaveLength(1);
    act(() => back[0].click());
    await flush();
    expect(heroTitle()).toBe("Sodium");
    expect(layer(-1).style.transform).toContain("translateX(-16px)");
  });
});

describe("资源详情：中文名", () => {
  const PROJECT_ID = "LNytGWDc";
  const DEP_ID = "P7lTUWxE";
  const MCMOD_URL = "https://www.mcmod.cn/class/2021.html";
  const SINGLE: DetailTarget = { platform: "modrinth", projectId: PROJECT_ID, sources: [], listedType: "mod" };
  const dependency = { platform: "modrinth" as const, project_id: DEP_ID, title: "Fabric API", icon_url: null, author: "作者", latest_version: "0.92.2" };
  let zhName: ProjectDetail["zh_name"];

  beforeEach(() => {
    zhName = { kind: "mod", mcmod_id: 2021, zh: "机械动力", en: "Create", mcmod_url: MCMOD_URL };
    ipc.overrides.set("project_detail", (args: IpcArgs) =>
      args.projectId === DEP_ID ? detail("modrinth", DEP_ID, "Fabric API") : { ...detail("modrinth", PROJECT_ID, "Create"), zh_name: zhName, dependencies: [dependency] },
    );
    ipc.overrides.set("plugin:opener|open_url", () => undefined);
  });

  /** 大标题下那一行（原名、分隔号、出处链接）；没有这一行为 null。 */
  const origin = () => {
    const h = dialog().querySelector("h2");
    if (h === null) throw new Error("头图没有标题");
    const next = h.nextElementSibling;
    return next !== null && next.classList.contains(styles.heroOrigin) ? next : null;
  };

  function sourceLink(): HTMLAnchorElement {
    const line = origin();
    const link = line === null ? null : line.querySelector("a");
    if (link === null) throw new Error("标题下没有出处链接");
    return link;
  }

  /** 点进前置，返回按钮上写的上一层名称就是详情回传的标题。 */
  async function backLabelAfterDependency(): Promise<string[]> {
    const dep = dialog().querySelector<HTMLButtonElement>('button[aria-label="查看前置 Fabric API"]');
    if (dep === null) throw new Error("介绍里没有前置");
    act(() => dep.click());
    await flush();
    return [...dialog().querySelectorAll<HTMLButtonElement>("button")].map(labelOf).filter((label): label is string => label !== null && label.startsWith("返回 "));
  }

  it("大标题用中文名；标题下一行写平台上的原名与出处，出处链接指向 MC 百科条目页", async () => {
    await mount(SINGLE);
    expect(heroTitle()).toBe("机械动力");
    const line = origin();
    if (line === null) throw new Error("标题下没有原名与出处那一行");
    expect([...line.children].map((part) => part.textContent)).toEqual(["Create", "·", "中文名来自 MC 百科"]);
    expect([sourceLink().getAttribute("href"), sourceLink().textContent]).toEqual([MCMOD_URL, "中文名来自 MC 百科"]);
  });

  it("点出处链接交给系统浏览器打开条目页，不在启动器窗口里跳转", async () => {
    await mount(SINGLE);
    const click = new MouseEvent("click", { bubbles: true, cancelable: true });
    act(() => {
      sourceLink().dispatchEvent(click);
    });
    await flush();
    expect(click.defaultPrevented).toBe(true);
    expect(callsOf(ipc, "plugin:opener|open_url")).toEqual([{ url: MCMOD_URL }]);
  });

  it("回传的标题是中文名：点进前置后返回按钮写中文名", async () => {
    await mount(SINGLE);
    expect(await backLabelAfterDependency()).toEqual(["返回 机械动力"]);
  });

  it("没有中文名时大标题与回传的标题照旧是原名，不加原名与出处那一行", async () => {
    zhName = null;
    await mount(SINGLE);
    expect(heroTitle()).toBe("Create");
    expect(origin()).toBeNull();
    expect(dialog().querySelector(`a[href="${MCMOD_URL}"]`)).toBeNull();
    expect(await backLabelAfterDependency()).toEqual(["返回 Create"]);
  });

  it("界面文案不是简体中文时有中文名也显示原名", async () => {
    vi.spyOn(zhNames, "showsZhName").mockReturnValue(false);
    await mount(SINGLE);
    expect(heroTitle()).toBe("Create");
    expect(origin()).toBeNull();
    expect(await backLabelAfterDependency()).toEqual(["返回 Create"]);
  });
});

describe("资源详情：合并卡点进前置再返回", () => {
  const DEP_ID = "P7lTUWxE";
  const dependency = { platform: "modrinth" as const, project_id: DEP_ID, title: "Fabric API", icon_url: null, author: "作者", latest_version: "0.92.2" };

  beforeEach(() => {
    ipc.overrides.set("project_detail", (args: IpcArgs) => {
      if (args.projectId === DEP_ID) return detail("modrinth", DEP_ID, "Fabric API");
      if (args.platform === "curseforge") return curseforge.promise;
      return { ...detail("modrinth", "AANobbMI", "Sodium"), dependencies: [dependency] };
    });
  });

  const checkedSources = () => [radio("Modrinth").getAttribute("aria-checked"), radio("CurseForge").getAttribute("aria-checked")];

  async function intoDependencyAndBack(backLabel: string) {
    const dep = dialog().querySelector<HTMLButtonElement>('button[aria-label="查看前置 Fabric API"]');
    if (dep === null) throw new Error("介绍里没有前置");
    act(() => dep.click());
    await flush();
    expect(heroTitle()).toBe("Fabric API");
    const back = buttonsByText(backLabel);
    expect(back).toHaveLength(1);
    act(() => back[0].click());
    await flush();
  }

  it("切到 CurseForge 后点进前置再返回，仍看 CurseForge 那份；再切回 Modrinth 进出一次，回来的是 Modrinth", async () => {
    await mount();
    act(() => radio("CurseForge").click());
    await act(async () => {
      curseforge.resolve({ ...detail("curseforge", CF_ID, "Sodium（CurseForge）"), dependencies: [dependency] });
      await settle();
    });
    expect(heroTitle()).toBe("Sodium（CurseForge）");

    await intoDependencyAndBack("返回 Sodium（CurseForge）");
    expect(heroTitle()).toBe("Sodium（CurseForge）");
    expect(checkedSources()).toEqual(["false", "true"]);
    // CurseForge 那份还在缓存里：返回时直接换上，不再请求，也不去取 Modrinth 那份
    expect(callsOf(ipc, "project_detail")).toEqual([
      { platform: "modrinth", projectId: "AANobbMI" },
      { platform: "curseforge", projectId: CF_ID },
      { platform: "modrinth", projectId: DEP_ID },
    ]);

    act(() => radio("Modrinth").click());
    await flush();
    expect(heroTitle()).toBe("Sodium");
    await intoDependencyAndBack("返回 Sodium");
    expect(heroTitle()).toBe("Sodium");
    expect(checkedSources()).toEqual(["true", "false"]);
  });

  it("没切换过来源时点进前置再返回，照旧是默认的 Modrinth", async () => {
    await mount();
    await intoDependencyAndBack("返回 Sodium");
    expect(heroTitle()).toBe("Sodium");
    expect(checkedSources()).toEqual(["true", "false"]);
  });
});

describe("资源详情：滚动条槽位", () => {
  it("弹窗主体常驻滚动条槽位：介绍与版本高矮不一，换标签时主体在溢出与不溢出之间来回，主体还是同一个、槽位一直留着", async () => {
    await mount({ platform: "modrinth", projectId: "AANobbMI", sources: [], listedType: "mod" });
    const body = () => {
      const layer = dialog().querySelector<HTMLElement>("[data-layer-dir]");
      const el = layer === null ? null : layer.parentElement;
      if (el === null) throw new Error("详情层不在弹窗主体里");
      return el;
    };
    const intro = body();
    expect(intro.hasAttribute("data-gutter")).toBe(true);

    const versionsTab = [...dialog().querySelectorAll<HTMLElement>('[role="tab"]')].find((t) => t.textContent === "版本");
    if (versionsTab === undefined) throw new Error("没有版本标签");
    act(() => versionsTab.click());
    await flush();
    expect(body()).toBe(intro);
    expect(body().hasAttribute("data-gutter")).toBe(true);
  });
});

describe("资源详情：标签面板", () => {
  const SINGLE: DetailTarget = { platform: "modrinth", projectId: "AANobbMI", sources: [], listedType: "mod" };
  const panel = () => {
    const found = [...dialog().querySelectorAll<HTMLElement>('[role="tabpanel"]')];
    if (found.length !== 1) throw new Error(`应只有一个标签面板，实际有 ${found.length} 个`);
    return found[0];
  };
  const tab = (label: string) => {
    const found = [...dialog().querySelectorAll<HTMLElement>('[role="tab"]')].find((t) => t.textContent === label);
    if (found === undefined) throw new Error(`没有「${label}」标签`);
    return found;
  };

  it("弹窗打开时面板不另播入场，跟着弹窗与加载层一起出现；换标签后新面板从它在标签条上的那一侧横移淡入", async () => {
    await mount(SINGLE);
    const intro = panel();
    expect(intro.id).toMatch(/-panel-intro$/);
    expect(intro.style.opacity).toBe("1");
    expect(intro.style.transform).toBe("none");

    // 版本排在介绍右边：从右边来
    act(() => tab("版本").click());
    const versions = panel();
    expect(versions.id).toMatch(/-panel-versions$/);
    expect(versions.style.opacity).toBe("0");
    expect(versions.style.transform).toBe("translateX(8px)");

    // 回到左边的介绍：从左边来
    act(() => tab("介绍").click());
    const back = panel();
    expect(back.id).toMatch(/-panel-intro$/);
    expect(back).not.toBe(intro);
    expect(back.style.opacity).toBe("0");
    expect(back.style.transform).toBe("translateX(-8px)");
  });

  /** 换到版本标签后走几帧：横移这时还在半路（不减少动画时），透明度也还没到 1。 */
  async function switchedMidway(reducedMotion: "always" | "never") {
    await mount(SINGLE, reducedMotion);
    act(() => tab("版本").click());
    await stepFrames(3);
    const versions = panel();
    const opacity = Number(versions.style.opacity);
    expect(opacity).toBeGreaterThan(0);
    expect(opacity).toBeLessThan(1);
    return versions.style.transform;
  }

  it("不减少动画时，换标签几帧后新面板还在从右侧横移过来的半路上", async () => {
    const shift = /^translateX\((.+)px\)$/.exec(await switchedMidway("never"));
    if (shift === null) throw new Error("新面板没有横移");
    expect(Number(shift[1])).toBeGreaterThan(0);
    expect(Number(shift[1])).toBeLessThan(8);
  });

  it("减少动画时换标签只淡入：同一时刻横移已一步到位，透明度照常过渡", async () => {
    expect(await switchedMidway("always")).toBe("none");
  });
});

describe("资源详情：正文两栏的让位", () => {
  const SINGLE: DetailTarget = { platform: "modrinth", projectId: "AANobbMI", sources: [], listedType: "mod" };
  const column = (className: string) => {
    const el = dialog().querySelector<HTMLElement>(`.${className}`);
    if (el === null) throw new Error(`弹窗里没有 .${className}`);
    return el;
  };

  // jsdom 的窗口默认宽 1024，按外壳的分档是紧凑档
  it.each([
    ["紧凑档", 1024],
    ["常规档", 1440],
  ])("%s两栏并排、右栏吸顶：正文网格不挂让位，吸住的右栏随滚动换位置，挂上会被当成位移从滚动前的位置滑回来", async (_tier, width) => {
    vi.stubGlobal("innerWidth", width);
    await mount(SINGLE);
    expect(reflowing.has(column(styles.bodyGrid))).toBe(false);
    expect(reflowing.has(column(styles.mainColumn))).toBe(true);
  });
});

describe("资源详情：整合包安装进度", () => {
  it("点安装后排队中是静态的空轨道，不是循环横扫的不定进度", async () => {
    const v = modVersion("mp-1", { project_id: "MP1", version_number: "2.0.0", loaders: ["fabric"], game_versions: ["1.21.1"] });
    ipc.overrides.set("project_detail", () => ({ ...detail("modrinth", "MP1", "樱落"), resource_type: "modpack", latest_version: v }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [v], truncated: false }));
    ipc.overrides.set("summarize_platform_modpack", () => new Promise(() => {}));
    ipc.overrides.set("install_modpack", () => new Promise(() => {}));
    await mount({ platform: "modrinth", projectId: "MP1", sources: [], listedType: "modpack" });
    const install = buttonsByText("安装为新实例");
    expect(install).toHaveLength(1);
    act(() => install[0].click());
    await flush();
    const bar = dialog().querySelector<HTMLElement>('[role="progressbar"]');
    if (bar === null) throw new Error("点安装后面板没有进度条");
    expect(bar.hasAttribute("data-indeterminate")).toBe(false);
    expect(bar.getAttribute("aria-valuenow")).toBe("0");
  });
});

describe("资源详情：整合包清单", () => {
  it("清单读取中 Mod 数与下载量各占一行骨架，读到后在同一行换上文字，下面的行不被推下去", async () => {
    const v = modVersion("mp-1", { project_id: "MP1", version_number: "2.0.0", loaders: ["fabric"], game_versions: ["1.21.1"] });
    ipc.overrides.set("project_detail", () => ({ ...detail("modrinth", "MP1", "樱落"), resource_type: "modpack", latest_version: v }));
    ipc.overrides.set("list_mod_versions", () => ({ versions: [v], truncated: false }));
    const summary = deferred<unknown>();
    ipc.overrides.set("summarize_platform_modpack", () => summary.promise);
    await mount({ platform: "modrinth", projectId: "MP1", sources: [], listedType: "modpack" });
    const lines = () => {
      const list = dialog().querySelector("aside ul");
      if (list === null) throw new Error("整合包面板里没有清单");
      return [...list.children];
    };
    const reading = lines();
    expect(reading).toHaveLength(4);
    expect(reading.slice(0, 2).map((li) => li.textContent)).toEqual(["", ""]);
    expect(reading[2].textContent).toMatch(/^内存跟随全局设置/);
    expect(dialog().querySelector("aside ul")?.getAttribute("aria-busy")).toBe("true");
    expect(dialog().textContent).not.toContain("正在读取整合包清单");

    await act(async () => {
      summary.resolve({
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
        bundled_jars: [],
      });
      await settle();
    });
    const read = lines();
    expect(read.map((li) => li.textContent).slice(0, 2)).toEqual(["41 个 Mod", "下载约 10.0 MB"]);
    expect(read.slice(0, 3)).toEqual(reading.slice(0, 3));
    expect(dialog().querySelector("aside ul")?.hasAttribute("aria-busy")).toBe(false);
  });
});

describe("资源详情：前置说明", () => {
  it("计划里跳过的前置逐条列出，提示框不截成两行", async () => {
    const lines = ["前置 Roughly Enough Items (REI) 没有适配该实例的版本，未加入计划", "工具类关联 Mod Menu 未自动安装"];
    const skipped = [
      { kind: "no_compatible_version", project: "Roughly Enough Items (REI)" },
      { kind: "tool", project: "Mod Menu" },
    ];
    ipc.overrides.set("plan_install", () => ({ items: [], optional: [], skipped }));
    await mount({ platform: "modrinth", projectId: "AANobbMI", sources: [], listedType: "mod" });
    expect(target("生存").getAttribute("aria-checked")).toBe("true");

    const note = [...dialog().querySelectorAll<HTMLElement>('[data-tone="warn"]')].find((el) => el.textContent?.startsWith("前置说明") === true);
    if (note === undefined) throw new Error("没有前置说明");
    const text = note.querySelector<HTMLElement>("[data-full]");
    if (text === null) throw new Error("前置说明仍按两行截断");
    expect([...text.children].map((line) => line.textContent)).toEqual(["前置说明：", ...lines]);
  });
});

describe("资源详情：可选前置", () => {
  const SINGLE: DetailTarget = { platform: "modrinth", projectId: "AANobbMI", sources: [], listedType: "mod" };
  const REI = "nfn13YXA";
  const V1 = modVersion("modrinth-v1", { project_id: "AANobbMI" });
  const V2 = modVersion("modrinth-v2", { project_id: "AANobbMI" });
  const REI_VERSION = modVersion("rei-16", { project_id: REI, file_size: 2048 });
  /** 设上时计划请求等它放行才返回：看新计划到达之前的样子。 */
  let hold: Deferred<void> | null;

  beforeEach(() => {
    hold = null;
    ipc.overrides.set("list_mod_versions", () => ({ versions: [V2, V1], truncated: false }));
    ipc.overrides.set("match_instances", (args: IpcArgs) => {
      const best = args.modVersionId === V1.version_id ? V1 : V2;
      return [match("生存", { best_version: best }), match("创造", { best_version: best })];
    });
    // 与后端同一口径：声明的可选前置都列在 optional 里；勾选了的解析进 items，由声明它的那一项带出
    ipc.overrides.set("plan_install", async (args: IpcArgs) => {
      if (hold !== null) await hold.promise;
      const main = args.modVersionId === V1.version_id ? V1 : V2;
      const picked = (args.optional as string[]).includes(REI);
      return {
        items: [
          { version: main, title: "Sodium", icon_url: null, required_by: null, already_satisfied: false },
          ...(picked ? [{ version: REI_VERSION, title: "Roughly Enough Items", icon_url: null, required_by: "AANobbMI", already_satisfied: false }] : []),
        ],
        optional: [{ project_id: REI, title: "Roughly Enough Items", declared_by: "AANobbMI" }],
        skipped: [],
      };
    });
    // 下载一直在跑：只看发出去的参数
    ipc.overrides.set("install_mod", () => new Promise(() => {}));
  });

  /** 预览里 REI 那一行的复选框，无障碍名带实例名：勾了几个实例时各组都有这一行；退场中的（inert）不算。 */
  const optionalBox = () => {
    const found = [...dialog().querySelectorAll<HTMLElement>('[role="checkbox"][aria-label="生存：一并安装 Roughly Enough Items"]')].filter((el) => el.closest("[inert]") === null);
    if (found.length !== 1) throw new Error(`预览里应只有一个 REI 的复选框，实际有 ${found.length} 个`);
    return found[0];
  };
  const rowOf = (el: HTMLElement) => {
    const row = el.closest<HTMLElement>(`.${styles.previewRow}`);
    if (row === null) throw new Error("复选框不在预览行里");
    return row;
  };
  const rowText = (el: HTMLElement) => rowOf(el).textContent;
  /** 悬停在这一行的标签上，取气泡里的字。 */
  const tagTip = async (el: HTMLElement) => {
    const tag = rowOf(el).querySelector<HTMLElement>('[data-tone="outline"]');
    if (tag === null) throw new Error("这一行没有标签");
    act(() => {
      tag.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tip = [...document.querySelectorAll<HTMLElement>('[role="tooltip"]')].at(-1);
    act(() => {
      tag.dispatchEvent(new PointerEvent("pointerout", { bubbles: true, relatedTarget: document.body }));
    });
    if (tip === undefined) throw new Error("悬停后没有提示气泡");
    return tip.textContent;
  };
  const footNote = () => {
    const notes = [...dialog().querySelectorAll<HTMLElement>(`.${styles.footerHost} .${styles.footNote}`)];
    if (notes.length !== 1) throw new Error(`底栏应只有一条说明，实际有 ${notes.length} 条`);
    return notes[0].textContent;
  };
  const optionals = () => callsOf(ipc, "plan_install").map((a) => a.optional);

  it("计划带可选前置时列成没勾上的复选框；勾上后带着它重算，到达后这一行写出版本、底栏把它算进去，焦点一直在复选框上；取消后恢复", async () => {
    await mount(SINGLE);
    expect(target("生存").getAttribute("aria-checked")).toBe("true");
    const box = optionalBox();
    expect(box.getAttribute("aria-checked")).toBe("false");
    // 标签只写「可选前置」：声明方的名字写进标签会把这一行的名称挤没，是谁的可选前置在提示里
    expect(rowText(box)).toBe("Roughly Enough Items可选前置");
    expect(await tagTip(box)).toBe("Sodium 的可选前置");
    expect(liveText()).not.toContain("未自动安装");
    expect(footNote()).toBe(`已选 1 个实例 · 共 1 个文件待下载 · 约 ${formatBytes(1024)}`);
    expect(optionals()).toEqual([[]]);

    const pending = deferred<void>();
    hold = pending;
    act(() => box.focus());
    act(() => box.click());
    await flush();
    // 复选框取自勾选集合：新计划还没到，它已经勾上
    expect(box.getAttribute("aria-checked")).toBe("true");
    expect(optionals()).toEqual([[], [REI]]);
    await act(async () => {
      hold = null;
      pending.resolve();
      await settle();
    });
    expect(optionalBox()).toBe(box);
    expect(document.activeElement).toBe(box);
    expect(rowText(box)).toBe("Roughly Enough Items可选前置rei-16");
    expect(footNote()).toBe(`已选 1 个实例 · 共 2 个文件待下载 · 约 ${formatBytes(1024 + 2048)}`);

    act(() => box.click());
    await flush();
    expect(optionalBox()).toBe(box);
    expect(box.getAttribute("aria-checked")).toBe("false");
    expect(rowText(box)).toBe("Roughly Enough Items可选前置");
    expect(footNote()).toBe(`已选 1 个实例 · 共 1 个文件待下载 · 约 ${formatBytes(1024)}`);
  });

  it("必需前置的标签只写「前置」，是谁的前置在标签的提示里", async () => {
    ipc.overrides.set("plan_install", () => ({
      items: [
        { version: V2, title: "Sodium", icon_url: null, required_by: null, already_satisfied: false },
        { version: REI_VERSION, title: "Roughly Enough Items", icon_url: null, required_by: "AANobbMI", already_satisfied: false },
      ],
      optional: [],
      skipped: [],
    }));
    await mount(SINGLE);
    const name = [...dialog().querySelectorAll<HTMLElement>(`.${styles.previewName}`)].find((el) => el.textContent === "Roughly Enough Items");
    if (name === undefined) throw new Error("预览里没有 REI 这一行");
    expect(rowText(name)).toBe("Roughly Enough Items前置rei-16");
    expect(await tagTip(name)).toBe("Sodium 的前置");
  });

  it("换版本后上一版的勾选不带进新请求；点安装时按计划排任务，用的是预览里同一份勾选", async () => {
    await mount(SINGLE);
    act(() => optionalBox().click());
    await flush();
    expect(optionals()).toEqual([[], [REI]]);

    const versionsTab = [...dialog().querySelectorAll<HTMLElement>('[role="tab"]')].find((t) => t.textContent === "版本");
    if (versionsTab === undefined) throw new Error("没有版本标签");
    act(() => versionsTab.click());
    await flush();
    const row = [...dialog().querySelectorAll<HTMLElement>('[role="option"]')].find((o) => o.textContent !== null && o.textContent.includes("modrinth-v1"));
    if (row === undefined) throw new Error("版本列表里没有 modrinth-v1");
    act(() => row.click());
    await flush();
    const plans = callsOf(ipc, "plan_install");
    expect(plans[plans.length - 1]).toEqual({ versionId: "生存", platform: "modrinth", projectId: "AANobbMI", modVersionId: "modrinth-v1", optional: [] });
    expect(optionalBox().getAttribute("aria-checked")).toBe("false");

    act(() => optionalBox().click());
    await flush();
    const install = [...dialog().querySelectorAll<HTMLButtonElement>(`.${styles.footerHost} button`)].filter((b) => b.querySelector("[data-current]") !== null);
    if (install.length !== 1) throw new Error(`底栏应只有一颗安装主按钮，实际有 ${install.length} 颗`);
    const before = callsOf(ipc, "plan_install").length;
    act(() => install[0].click());
    await flush();
    expect(callsOf(ipc, "plan_install").slice(before)).toEqual([{ versionId: "生存", platform: "modrinth", projectId: "AANobbMI", modVersionId: "modrinth-v1", optional: [REI] }]);
  });
});

describe("资源详情：后端原文不截断", () => {
  const SINGLE: DetailTarget = { platform: "modrinth", projectId: "AANobbMI", sources: [], listedType: "mod" };

  /** 以 prefix 开头的提示框里的文字容器；带 data-full 才说明它按实际行数显示，而不是截成两行。 */
  function fullTextOf(tone: "warn" | "danger", prefix: string): HTMLElement {
    const box = [...dialog().querySelectorAll<HTMLElement>(`[data-tone="${tone}"]`)].find((el) => el.textContent?.startsWith(prefix) === true);
    if (box === undefined) throw new Error(`没有以「${prefix}」开头的提示框`);
    const text = box.querySelector<HTMLElement>("[data-full]");
    if (text === null) throw new Error(`「${prefix}」提示框仍按两行截断`);
    return text;
  }

  it("版本列表没取到：失败原因整句列出，提示框不截成两行", async () => {
    const reason = "Modrinth 接口返回 503：服务暂时不可用，版本列表请求在重试三次后仍然失败，请稍后再试或检查网络代理设置是否拦截了 api.modrinth.com";
    ipc.overrides.set("list_mod_versions", () => {
      throw new IpcError("network_failed", reason);
    });
    await mount(SINGLE);
    const versionsTab = [...dialog().querySelectorAll<HTMLElement>('[role="tab"]')].find((t) => t.textContent === "版本");
    if (versionsTab === undefined) throw new Error("没有版本标签");
    act(() => versionsTab.click());
    await flush();

    expect(fullTextOf("danger", "无法加载版本列表").textContent).toBe(`无法加载版本列表${reason}`);
  });

  it("面板上的提醒：标题后面的失败原因整句列出，提示框不截成两行", async () => {
    const reason = "Modrinth 接口返回 503：服务暂时不可用，请稍后再试或检查网络代理设置是否拦截了 api.modrinth.com";
    ipc.overrides.set("match_instances", () => {
      throw new IpcError("network_failed", reason);
    });
    await mount(SINGLE);

    expect(fullTextOf("danger", "无法判断可安装到哪些实例").textContent).toBe(`无法判断可安装到哪些实例${reason}`);
  });

  it("安装计划没算出来：失败原因整句列出，提示框不截成两行", async () => {
    const reason = "前置 Fabric API 的版本 0.92.2 要求 Minecraft 1.20.1，与实例「生存」的 1.21.1 不符，平台上也没有找到任何一个同时满足其余前置约束的候选版本";
    ipc.overrides.set("plan_install", () => {
      throw new IpcError("plan_failed", reason);
    });
    await mount(SINGLE);
    expect(target("生存").getAttribute("aria-checked")).toBe("true");

    expect(fullTextOf("danger", "无法计算需要一并安装的文件").textContent).toBe(`无法计算需要一并安装的文件${reason}`);
  });

  it("勾上只是可能可行的实例：后端给的原因整句列出，提示框不截成两行", async () => {
    const best = modVersion("modrinth-v1", { project_id: "AANobbMI" });
    ipc.overrides.set("match_instances", () => [
      match("生存", { state: "maybe", compatibility: { kind: "unknown", reason: { kind: "instance_version_unknown" } }, best_version: best }),
      match("创造", { best_version: best }),
    ]);
    await mount(SINGLE);
    // 可能可行的实例不会被默认勾上，提醒只在用户自己勾选后出现
    expect(target("生存").getAttribute("aria-checked")).toBe("false");
    act(() => target("生存").click());
    await flush();
    expect(target("生存").getAttribute("aria-checked")).toBe("true");

    expect(fullTextOf("warn", "「生存」").textContent).toBe("「生存」只是可能可行：未能识别该实例基于的 MC 版本，无法确认是否适配");
  });
});

describe("资源详情：平台链接订阅上下文", () => {
  const PACK_TARGET: DetailTarget = { platform: "modrinth", projectId: "MP-SUB", sources: [], listedType: "modpack" };
  const PACK_V2 = modVersion("mp-v2", { project_id: "MP-SUB", version_number: "2.0.0", loaders: ["fabric"], game_versions: ["1.21.1"] });
  const PACK_V1 = modVersion("mp-v1", { project_id: "MP-SUB", version_number: "1.0.0", loaders: ["fabric"], game_versions: ["1.21.1"] });

  const packDetail = (): ProjectDetail => ({
    ...detail("modrinth", "MP-SUB", "樱落整合包"),
    resource_type: "modpack",
    latest_version: PACK_V2,
  });

  const linkPreview = (overrides: Partial<PackLinkPreviewDto> = {}): PackLinkPreviewDto => ({
    platform: "modrinth",
    project_id: "MP-SUB",
    slug: "sakura-pack",
    resolved_from_slug: true,
    version_id: "mp-v1",
    version_label: "1.0.0",
    pack_hash_prefix: "0123456789abcdef0123456789abcdef",
    pack_hash_matches: true,
    title: "樱落整合包",
    author: "作者",
    members: ["作者"],
    organization: null,
    created_at: "2025-02-01T00:00:00Z",
    downloads: 5_000,
    page_url: "https://modrinth.com/modpack/sakura-pack",
    input_url: "https://modrinth.com/modpack/sakura-pack/version/mp-v1#petalfall-pack=0123456789abcdef0123456789abcdef",
    ...overrides,
  });

  it("挂载订阅核对面板并预选链接指定的版本", async () => {
    resources.clear();
    const sub: DiscoverSubscribe = {
      url: "https://modrinth.com/modpack/sakura-pack/version/mp-v1#petalfall-pack=0123456789abcdef0123456789abcdef",
      versionId: "mp-v1",
      packHash: "0123456789abcdef0123456789abcdef",
      follow: "prompt",
    };
    ipc.overrides.set("project_detail", () => packDetail());
    ipc.overrides.set("list_mod_versions", (): ModVersionList => ({ versions: [PACK_V2, PACK_V1], truncated: false }));
    ipc.overrides.set("summarize_platform_modpack", () => ({
      minecraft: "1.21.1",
      loader: { kind: "fabric", version: "0.16.10" },
      mod_files: 12,
      pack_bytes: 1024,
      remote_bytes: 2048,
      bundled_jars: [],
    }));
    ipc.overrides.set("resolve_pack_link", () => linkPreview());

    view = render(
      <MotionConfig reducedMotion="always">
        <LauncherProvider>
          <ShellProvider>
            <ResourceDetail target={PACK_TARGET} onClose={() => undefined} fitInstance={null} online subscribe={sub} />
            <OverlayRoot />
          </ShellProvider>
        </LauncherProvider>
      </MotionConfig>,
    );
    await flush();

    const text = liveText();
    expect(text).toContain(PACK_LINK_COPY.factsTitle);
    expect(text).toContain(PACK_LINK_COPY.slugNotice);
    expect(text).toContain("MP-SUB");
    expect(text).toContain("https://modrinth.com/modpack/sakura-pack");
    // 预选链接里的 mp-v1（1.0.0）而非默认最新 mp-v2（2.0.0）
    const versionTrigger = dialog().querySelector<HTMLButtonElement>(`[aria-label="${MODPACK_COPY.version}"]`);
    expect(versionTrigger?.textContent).toContain("1.0.0");
  });

  it("包哈希不匹配时显示警告并禁用安装按钮", async () => {
    resources.clear();
    const sub: DiscoverSubscribe = {
      url: "https://modrinth.com/modpack/sakura-pack/version/mp-v1#petalfall-pack=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
      versionId: "mp-v1",
      packHash: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
      follow: "prompt",
    };
    ipc.overrides.set("project_detail", () => packDetail());
    ipc.overrides.set("list_mod_versions", (): ModVersionList => ({ versions: [PACK_V2, PACK_V1], truncated: false }));
    ipc.overrides.set("summarize_platform_modpack", () => ({
      minecraft: "1.21.1",
      loader: { kind: "fabric", version: "0.16.10" },
      mod_files: 12,
      pack_bytes: 1024,
      remote_bytes: 2048,
      bundled_jars: [],
    }));
    ipc.overrides.set("resolve_pack_link", () => linkPreview({ input_url: sub.url, pack_hash_matches: false }));

    view = render(
      <MotionConfig reducedMotion="always">
        <LauncherProvider>
          <ShellProvider>
            <ResourceDetail target={PACK_TARGET} onClose={() => undefined} fitInstance={null} online subscribe={sub} />
            <OverlayRoot />
          </ShellProvider>
        </LauncherProvider>
      </MotionConfig>,
    );
    await flush();

    expect(liveText()).toContain(PACK_LINK_COPY.hashMismatchTitle);
    const installBtn = [...dialog().querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === MODPACK_COPY.install);
    expect(installBtn?.disabled).toBe(true);
  });
});
