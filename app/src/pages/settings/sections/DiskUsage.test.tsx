// @vitest-environment jsdom
// @module-tag heavy-page
// 设置页存储分区的「磁盘占用」卡：三组占用与各组合计、实例按占用排列；不再使用的文件写出个数与大小，确认后清理并重新
// 计算，通知写出清理结果；有版本推不出用到的文件时列出这些版本与各自的去处、「清理」不可用。
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../../art/illustrations/test-canvas";
import type { CleanupOutcomeDto, DiskUsageDto, SkippedCacheDto } from "../../../ipc/disk-usage";
import { IpcError } from "../../../ipc/errors";
import { resetMocks } from "../../../ipc/mock";
import { APP_NAME } from "../../../lib/app-info";
import { OverlayRoot } from "../../../shell/overlay";
import { ShellProvider, useNav, type NavApi } from "../../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../../state/launcher";
import { resources } from "../../../state/resource";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../../test/dom";
import type { IpcRecorder } from "../../../test/fake-bridge";
import { callsOf, resetRecorder, settle } from "../../../test/launcher";
import { DISK_USAGE_COPY as c } from "../copy";
import SettingsPage from "../index";
import styles from "./DiskUsage.module.css";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../../ipc/bridge", async (orig) => (await import("../../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const MB = 1024 * 1024;

let view: Rendered | undefined;
let nav: NavApi;
let launcher: LauncherApi;

function Probe() {
  launcher = useLauncher();
  return null;
}

function Harness() {
  nav = useNav();
  return nav.route.page === "settings" ? <SettingsPage route={nav.route} /> : null;
}

const flush = () =>
  act(async () => {
    await settle(20);
  });

async function mountStorage() {
  view = render(
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          <Harness />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>,
  );
  await flush();
  act(() => nav.go({ page: "settings", section: "storage" }));
  await flush();
}

function usageOf(overrides: Partial<DiskUsageDto> = {}): DiskUsageDto {
  return {
    instances: [
      { id: "整合包", bytes: 600 * MB },
      { id: "生存", bytes: 40 * MB },
    ],
    base_versions_bytes: 30 * MB,
    libraries_bytes: 500 * MB,
    assets_bytes: 800 * MB,
    other_bytes: 30 * MB,
    java_bytes: 200 * MB,
    world_backups_bytes: 100 * MB,
    cache_bytes: 12 * MB,
    unused: { files: 1200, bytes: 300 * MB },
    unresolved: [],
    ...overrides,
  };
}

let usage: DiskUsageDto;
let outcome: CleanupOutcomeDto;

function card(): HTMLElement {
  const heading = [...document.querySelectorAll("h2, h3")].find((h) => h.textContent === "磁盘占用");
  const found = heading?.closest<HTMLElement>("[data-pad]");
  if (found === undefined || found === null) throw new Error("找不到「磁盘占用」卡片");
  return found;
}

function buttonIn(root: HTMLElement, label: string): HTMLButtonElement {
  const found = [...root.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.trim() === label);
  if (found === undefined) throw new Error(`找不到按钮「${label}」`);
  return found;
}

function dialog(): HTMLElement {
  const found = document.querySelector<HTMLElement>('[role="alertdialog"], [role="dialog"]');
  if (found === null) throw new Error("没有弹出确认框");
  return found;
}

const click = async (el: HTMLElement) => {
  act(() => el.click());
  await flush();
};

/** 一组的组名、合计与各行键值。 */
function group(title: string): { head: string; rows: string[][] } {
  const section = card().querySelector<HTMLElement>(`section[aria-label="${title}"]`);
  if (section === null) throw new Error(`找不到「${title}」一组`);
  return {
    head: section.firstElementChild?.textContent ?? "",
    rows: [...section.querySelectorAll("dl > div")].map((row) => [row.querySelector("dt")?.textContent ?? "", row.querySelector("dd")?.textContent ?? ""]),
  };
}

/** 一组各行细条的长度：占满长的百分数，保留一位小数；没有占用的行写「空」。 */
function bars(title: string): string[] {
  const fills = [...card().querySelectorAll<HTMLElement>(`section[aria-label="${title}"] .${styles.fill}`)];
  return fills.map((fill) => (fill.hasAttribute("data-empty") ? "空" : (Number(fill.style.getPropertyValue("--share")) * 100).toFixed(1)));
}

const toasts = () => launcher.state.toasts.map((t) => [t.tone, t.title, t.body]);

async function tooltipOf(el: HTMLElement): Promise<string | null | undefined> {
  act(() => {
    el.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
  });
  await act(async () => {
    await vi.advanceTimersByTimeAsync(1000);
  });
  return document.querySelector('[role="tooltip"]')?.textContent;
}

beforeEach(() => {
  vi.useFakeTimers();
  resetMocks();
  resetRecorder(ipc);
  stubResizeObserver();
  stubMatchMedia(false);
  stubCanvas();
  usage = usageOf();
  outcome = { deleted_files: 1200, deleted_bytes: 300 * MB, failed_files: 0, unresolved: [] };
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("disk_usage", () => usage);
  ipc.overrides.set("clean_unused_files", () => {
    usage = usageOf({ libraries_bytes: 200 * MB, unused: { files: 0, bytes: 0 } });
    return outcome;
  });
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  vi.spyOn(console, "info").mockImplementation(() => undefined);
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("设置 · 存储与目录：磁盘占用", () => {
  it("游戏目录、实例与启动器自身的文件三组，各组写出合计；实例按后端给的顺序列出", async () => {
    await mountStorage();
    expect(group("游戏目录")).toEqual({
      head: "游戏目录共 2.1 GB",
      rows: [
        ["实例（2 个）", "640 MB"],
        ["依赖版本", "30.0 MB"],
        ["库文件", "500 MB"],
        ["资源文件", "800 MB"],
        ["存档备份", "100 MB"],
        ["其他文件", "30.0 MB"],
      ],
    });
    expect(group("实例").rows).toEqual([
      ["整合包", "600 MB"],
      ["生存", "40.0 MB"],
    ]);
    expect(group(`${APP_NAME}的文件`)).toEqual({
      head: `${APP_NAME}的文件共 212 MB`,
      rows: [
        ["Java", "200 MB"],
        ["缓存", "12.0 MB"],
      ],
    });
    expect(card().textContent).toContain("1200 个文件，共 300 MB");
  });

  it("可清理的缓存与不再使用的文件排在各组明细之前，各写出大小与清理按钮；缓存为空时写明暂无可清理", async () => {
    await mountStorage();
    const text = card().textContent ?? "";
    const parts = ["缓存清理后，需要的文件将在下次使用时重新下载。共 12.0 MB", "不再使用的文件", "游戏目录共 2.1 GB", "整合包", `${APP_NAME}的文件共 212 MB`];
    const at = parts.map((part) => text.indexOf(part));
    expect(at).not.toContain(-1);
    expect(at).toEqual([...at].sort((a, b) => a - b));
    const gameDir = card().querySelector('section[aria-label="游戏目录"]');
    if (gameDir === null) throw new Error("找不到「游戏目录」一组");
    for (const label of [c.cleanCache, c.clean]) {
      expect(buttonIn(card(), label).compareDocumentPosition(gameDir) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    }
    usage = usageOf({ cache_bytes: 0 });
    await click(buttonIn(card(), "重新计算"));
    expect(card().textContent).toContain("缓存清理后，需要的文件将在下次使用时重新下载。暂无可清理的缓存");
  });

  it("每行的细条按字节数定长，以本组合计为满长；没有占用的行是空轨道", async () => {
    usage = usageOf({ base_versions_bytes: 0, java_bytes: 36 * MB });
    await mountStorage();
    // 游戏目录合计 640 + 0 + 500 + 800 + 100 + 30 = 2070 MB
    expect(bars("游戏目录")).toEqual(["30.9", "空", "24.2", "38.6", "4.8", "1.4"]);
    expect(bars("实例")).toEqual(["93.8", "6.3"]);
    expect(bars(`${APP_NAME}的文件`)).toEqual(["75.0", "25.0"]);
  });

  it("展开的实例沿用全部实例的合计定长，整组没有占用时各行都是空轨道", async () => {
    usage = usageOf({ instances: [40, 20, 10, 10, 10, 5, 5].map((mb, i) => ({ id: `实例 ${i}`, bytes: mb * MB })), java_bytes: 0, cache_bytes: 0 });
    await mountStorage();
    expect(bars("实例")).toEqual(["40.0", "20.0", "10.0", "10.0", "10.0"]);
    await click(buttonIn(card(), "显示全部 7 个收起"));
    expect(bars("实例")).toEqual(["40.0", "20.0", "10.0", "10.0", "10.0", "5.0", "5.0"]);
    expect(bars(`${APP_NAME}的文件`)).toEqual(["空", "空"]);
  });

  it("实例多于 5 个时只列占用最大的 5 个，其余收起，展开后按原顺序列出全部", async () => {
    const ids = ["甲", "乙", "丙", "丁", "戊", "己", "庚"];
    usage = usageOf({ instances: ids.map((id, i) => ({ id, bytes: (70 - i * 10) * MB })) });
    await mountStorage();
    expect(group("游戏目录").rows[0]).toEqual(["实例（7 个）", "280 MB"]);
    expect(group("实例").rows.map(([id]) => id)).toEqual(["甲", "乙", "丙", "丁", "戊"]);
    const toggle = card().querySelector<HTMLButtonElement>('section[aria-label="实例"] button[aria-expanded]');
    if (toggle === null) throw new Error("实例一组没有展开键");
    expect(toggle.getAttribute("aria-label")).toBe("显示全部 7 个");
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    await click(toggle);
    expect(group("实例").rows).toEqual(ids.map((id, i) => [id, `${70 - i * 10}.0 MB`]));
    expect(toggle.getAttribute("aria-label")).toBe("收起");
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
  });

  it("「重新计算」再统计一次", async () => {
    await mountStorage();
    const reads = callsOf(ipc, "disk_usage").length;
    await click(buttonIn(card(), "重新计算"));
    expect(callsOf(ipc, "disk_usage")).toHaveLength(reads + 1);
  });

  it("清理缓存须先确认，重读占用后禁用按钮，按实际释放量通知", async () => {
    ipc.overrides.set("clean_launcher_cache", () => {
      usage = usageOf({ cache_bytes: 0 });
      return { files: 2, bytes: 11 * MB, failed_files: 0, skipped: [] };
    });
    await mountStorage();
    await click(buttonIn(card(), c.cleanCache));
    expect(dialog().textContent).toContain(c.cacheBody(12 * MB));
    expect(callsOf(ipc, "clean_launcher_cache")).toEqual([]);
    const reads = callsOf(ipc, "disk_usage").length;
    await click(buttonIn(dialog(), c.cacheConfirm));
    expect(callsOf(ipc, "clean_launcher_cache")).toHaveLength(1);
    expect(callsOf(ipc, "clean_unused_files")).toEqual([]);
    expect(callsOf(ipc, "disk_usage")).toHaveLength(reads + 1);
    expect(toasts()).toContainEqual(["success", c.cacheDone, c.cleanedBody(11 * MB)]);
    expect(await tooltipOf(buttonIn(card(), c.cleanCache))).toBe(c.cacheEmpty);
  });

  it("缓存清理成功后，皮肤与披风的信息失效重取；没清成时留着", async () => {
    const read = vi.fn(async () => "读到的信息");
    const load = async () => {
      await resources.read("skin:甲", read);
      await resources.read("capes:甲", read);
    };
    ipc.overrides.set("clean_launcher_cache", () => {
      throw new IpcError("internal", "后端没有应答");
    });
    await mountStorage();
    await load();

    await click(buttonIn(card(), c.cleanCache));
    await click(buttonIn(dialog(), c.cacheConfirm));
    await load();
    expect(read).toHaveBeenCalledTimes(2);

    ipc.overrides.set("clean_launcher_cache", () => ({ files: 2, bytes: 11 * MB, failed_files: 0, skipped: [] }));
    await click(buttonIn(card(), c.cleanCache));
    await click(buttonIn(dialog(), c.cacheConfirm));
    expect(callsOf(ipc, "clean_launcher_cache")).toHaveLength(2);
    await load();
    expect(read).toHaveBeenCalledTimes(4);
  });

  it("有缓存文件夹跳过没清理：不报已清理，卡片列出各处与原因；再清理一次都清了就收起", async () => {
    let skipped: SkippedCacheDto[] = [
      { path: "D:\\缓存\\modpacks", reason: "linked" },
      { path: "D:\\游戏\\meta", reason: "protected" },
    ];
    ipc.overrides.set("clean_launcher_cache", () => ({ files: 2, bytes: 11 * MB, failed_files: 0, skipped }));
    const cleanCache = async () => {
      await click(buttonIn(card(), c.cleanCache));
      await click(buttonIn(dialog(), c.cacheConfirm));
    };
    const lines = () => [...card().querySelectorAll('[data-tone="warn"] span')].map((line) => line.textContent).filter((text) => text !== "");
    await mountStorage();
    await cleanCache();
    expect(toasts()).toEqual([["warning", "2 处缓存未清理", "已释放 11.0 MB"]]);
    expect(lines()).toEqual(["2 处缓存未清理", "D:\\缓存\\modpacks：是目录联接或符号链接", "D:\\游戏\\meta：与实例、存档等文件夹重叠"]);
    skipped = [];
    await cleanCache();
    expect(toasts()).toContainEqual(["success", c.cacheDone, "已释放 11.0 MB"]);
    expect(lines()).toEqual([]);
  });

  it("有缓存文件删不掉：警告通知写出清理了几个、跳过了几个；同时有文件夹没清理时两样都写", async () => {
    let skipped: SkippedCacheDto[] = [];
    ipc.overrides.set("clean_launcher_cache", () => ({ files: 40, bytes: 11 * MB, failed_files: 2, skipped }));
    const cleanCache = async () => {
      await click(buttonIn(card(), c.cleanCache));
      await click(buttonIn(dialog(), c.cacheConfirm));
    };
    await mountStorage();
    await cleanCache();
    expect(toasts()).toEqual([["warning", "已清理 40 个文件", "已释放 11.0 MB。2 个文件无法删除，已跳过"]]);
    skipped = [{ path: "D:\\缓存\\modpacks", reason: "linked" }];
    await cleanCache();
    expect(toasts()).toContainEqual(["warning", "1 处缓存未清理", "已释放 11.0 MB。2 个文件无法删除，已跳过"]);
  });

  it("确认框写出个数、大小、不经回收站与联接共用的目录同样受影响；确认后清理、重新计算，通知写出清理了几个、释放多少", async () => {
    await mountStorage();
    await click(buttonIn(card(), "清理"));
    const box = dialog();
    expect(box.textContent).toContain("清理不再使用的文件？");
    expect(box.textContent).toContain(
      "将删除 1200 个库文件与资源文件，共 300 MB。这些文件不移至回收站，之后安装或启动用到时将重新下载。如有其他游戏目录以目录联接共用此处的库文件与资源文件，该目录中的版本用到的文件同样将被删除。",
    );
    const reads = callsOf(ipc, "disk_usage").length;
    await click(buttonIn(box, "清理 1200 个文件"));
    expect(callsOf(ipc, "clean_unused_files")).toHaveLength(1);
    expect(callsOf(ipc, "disk_usage")).toHaveLength(reads + 1);
    expect(toasts()).toContainEqual(["success", "已清理 1200 个文件", "已释放 300 MB"]);
    expect(card().textContent).toContain("暂无不再使用的文件");
    const clean = buttonIn(card(), "清理");
    expect(clean.getAttribute("aria-disabled")).toBe("true");
    expect(await tooltipOf(clean)).toBe("暂无可清理的文件");
  });

  it("有文件删不掉：警告通知写出跳过了几个", async () => {
    outcome = { deleted_files: 1198, deleted_bytes: 299 * MB, failed_files: 2, unresolved: [] };
    await mountStorage();
    await click(buttonIn(card(), "清理"));
    await click(buttonIn(dialog(), "清理 1200 个文件"));
    expect(toasts()).toContainEqual(["warning", "已清理 1198 个文件", "已释放 299 MB。2 个文件无法删除，已跳过"]);
  });

  it("有版本推不出用到的文件：列出这些版本、原因与去处，「清理」不可用并说明原因", async () => {
    usage = usageOf({
      unused: null,
      unresolved: [
        { id: "坏的", reason: "version_json", kind: "instance" },
        { id: "缺前置", reason: "missing_parent", kind: "base_version" },
        { id: "成环", reason: "files", kind: "instance" },
      ],
    });
    await mountStorage();
    const warn = card().querySelector<HTMLElement>('[data-tone="warn"]');
    expect(warn?.textContent).toBe(
      "无法判断哪些文件不再使用「坏的」：版本 JSON 无法读取，请在实例库中修复或删除此实例「缺前置」：继承的版本缺失，请先在「依赖版本」中清理此版本「成环」：继承的版本无法读取或资源索引已损坏，请在实例库中修复或删除此实例请修复或删除这些版本后重新计算。",
    );
    const clean = buttonIn(card(), "清理");
    expect(clean.getAttribute("aria-disabled")).toBe("true");
    expect(await tooltipOf(clean)).toBe("部分版本无法判断使用哪些文件，暂不能清理");
    await click(clean);
    expect(callsOf(ipc, "clean_unused_files")).toEqual([]);
  });

  it("继承的版本缺失的实例指向实例库，不指向「依赖版本」；以目录联接放进来、版本 JSON 损坏的指向文件夹", async () => {
    usage = usageOf({
      unused: null,
      unresolved: [
        { id: "外部", reason: "version_json", kind: "linked" },
        { id: "缺前置", reason: "missing_parent", kind: "instance" },
        { id: "联接缺前置", reason: "missing_parent", kind: "linked" },
      ],
    });
    await mountStorage();
    const lines = [...card().querySelectorAll<HTMLElement>('[data-tone="warn"] span')].map((line) => line.textContent);
    expect(lines.slice(1, 4)).toEqual([
      "「外部」：版本 JSON 无法读取。此版本是 versions 文件夹中的目录联接，实例库中不显示，请在该文件夹中修复或移除",
      "「缺前置」：继承的版本缺失，请在实例库中修复或删除此实例",
      "「联接缺前置」：继承的版本缺失。此版本是 versions 文件夹中的目录联接，实例库中不显示，请在该文件夹中修复或移除",
    ]);
  });

  it("「依赖版本」卡清理不了的依赖版本指向继承它的实例，不指向「依赖版本」", async () => {
    usage = usageOf({
      unused: null,
      unresolved: [
        { id: "fabric-loader-0.16.10-1.20.1", reason: "missing_parent", kind: "base_version_in_use" },
        { id: "PCL 生存", reason: "missing_parent", kind: "instance" },
      ],
    });
    await mountStorage();
    const lines = [...card().querySelectorAll<HTMLElement>('[data-tone="warn"] span')].map((line) => line.textContent);
    expect(lines.slice(1, 3)).toEqual(["「fabric-loader-0.16.10-1.20.1」：继承的版本缺失，请在实例库中修复或删除继承它的实例", "「PCL 生存」：继承的版本缺失，请在实例库中修复或删除此实例"]);
  });

  it("统计失败：说明块写出原因，重试后显示结果", async () => {
    ipc.overrides.set("disk_usage", () => {
      throw new Error("拒绝访问 libraries");
    });
    await mountStorage();
    const alert = card().querySelector<HTMLElement>('[data-tone="danger"]');
    expect(alert?.textContent).toBe("无法统计磁盘占用拒绝访问 libraries重试");
    ipc.overrides.set("disk_usage", () => usage);
    if (alert === null) throw new Error("没有说明块");
    await click(buttonIn(alert, "重试"));
    expect(card().querySelector('[data-tone="danger"]')).toBeNull();
    expect(group("游戏目录").rows).toHaveLength(6);
  });
});
