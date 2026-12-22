// @vitest-environment jsdom
// @module-tag heavy-page
// 设置页「存储与目录」分区的「依赖版本」卡：每行的状态文字与「文件不完整」标签、汇总数字；清理名单只收可清理且没被占用的，
// 名单为空时按钮不可用并说明原因；确认后按名单顺序逐个清理、遇到失败即停，结束后重读列表，成功通知只算清理成功的。
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../../art/illustrations/test-canvas";
import type { HiddenVersionDto } from "../../../ipc/hidden-versions";
import { IpcError } from "../../../ipc/errors";
import { resetMocks } from "../../../ipc/mock";
import { OverlayRoot } from "../../../shell/overlay";
import { ShellProvider, useNav, type NavApi } from "../../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../../state/launcher";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../../test/dom";
import type { IpcArgs, IpcRecorder } from "../../../test/fake-bridge";
import { callsOf, instanceDto, resetRecorder, settle } from "../../../test/launcher";
import rowStyles from "../../../ui/ListRow.module.css";
import { HIDDEN_VERSIONS_COPY } from "../copy";
import SettingsPage from "../index";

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

async function mountGame() {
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

function hidden(id: string, overrides: Partial<HiddenVersionDto> = {}): HiddenVersionDto {
  return { id, mc_version: id, loaders: [], broken: false, size_bytes: MB, recorded: true, used_by: [], removable: true, activity: null, ...overrides };
}

/** 五种行各一：可见实例在用的原版、可清理的加载器、半截目录、被占着的、记录之外只被继承的加载器层。 */
const MIXED: readonly HiddenVersionDto[] = [
  hidden("1.19.2", { mc_version: null, broken: true, size_bytes: 2 * MB }),
  hidden("1.20.1", { size_bytes: 25 * MB, used_by: ["创造", "生存", "空岛"], removable: false }),
  hidden("1.20.1-forge-47.2.0", { mc_version: "1.20.1", loaders: [{ kind: "forge", version: "47.2.0" }], size_bytes: MB }),
  hidden("fabric-loader-0.16.9-1.21.1", { mc_version: "1.21.1", loaders: [{ kind: "fabric", version: "0.16.9" }], size_bytes: 512 * 1024, recorded: false, removable: false }),
  hidden("neoforge-21.1.77", { mc_version: "1.21.1", loaders: [{ kind: "neoforge", version: "21.1.77" }], size_bytes: 3 * MB, activity: "inherited" }),
];

let listed: HiddenVersionDto[];

function card(): HTMLElement {
  const heading = [...document.querySelectorAll("h2, h3")].find((h) => h.textContent === "依赖版本");
  const found = heading?.closest<HTMLElement>("[data-pad]");
  if (found === undefined || found === null) throw new Error("找不到「依赖版本」卡片");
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

/** 在场的每行：标题（含标签）与元信息。退场中的行（inert）还在文档里淡出，假定时器下走不完，不算。 */
const rows = () =>
  [...card().querySelectorAll("li")]
    .filter((li) => li.closest("[inert]") === null)
    .map((li) => [li.querySelector(`.${rowStyles.title}`)?.textContent, li.querySelector(`.${rowStyles.meta}`)?.textContent]);

const deletes = () => callsOf(ipc, "delete_hidden_version").map((args) => args.id);
const toasts = () => launcher.state.toasts.map((t) => [t.tone, t.title, t.body]);

beforeEach(() => {
  vi.useFakeTimers();
  resetMocks();
  resetRecorder(ipc);
  stubResizeObserver();
  stubMatchMedia(false);
  stubCanvas();
  listed = [...MIXED];
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("list_hidden_versions", () => listed);
  ipc.overrides.set("delete_hidden_version", (args: IpcArgs) => {
    listed = listed.filter((v) => v.id !== args.id);
    return { existed: true };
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

describe("设置 · 游戏：依赖版本的列表", () => {
  it("每行写出加载器、原版号（与 id 相同时不写）、大小与状态；状态按「正在使用」「使用中」「无实例使用」「其他版本继承」的先后取", async () => {
    await mountGame();
    expect(rows()).toEqual([
      // 版本 JSON 用不了：标「文件不完整」，不画加载器标签
      ["1.19.2文件不完整", "2.0 MB · 无实例使用"],
      ["1.20.1", "原版25.0 MB · 「创造」「生存」等 3 个实例使用中"],
      ["1.20.1-forge-47.2.0", "Forge47.2.01.20.1 · 1.0 MB · 无实例使用"],
      ["fabric-loader-0.16.9-1.21.1", "Fabric0.16.91.21.1 · 512 KB · 其他版本继承了此版本"],
      ["neoforge-21.1.77", "NeoForge21.1.771.21.1 · 3.0 MB · 正在使用"],
    ]);
    const broken = [...card().querySelectorAll<HTMLElement>('[data-tone="warn"]')].map((el) => el.textContent);
    expect(broken).toEqual(["文件不完整"]);
  });

  it("汇总写出总数与总占用，有可清理的再写出其中几个、共多大；被占着的不算可清理", async () => {
    await mountGame();
    expect(card().textContent).toContain("共 5 个，占用 31.5 MB，其中 2 个无实例使用，共 3.0 MB");
    expect(card().textContent).toContain("大小只计版本文件夹，不含共用的库文件与资源文件");
  });

  it("使用者只有一两个时直接写出名字", () => {
    expect(HIDDEN_VERSIONS_COPY.usedBy(["生存"])).toBe("「生存」使用中");
    expect(HIDDEN_VERSIONS_COPY.usedBy(["创造", "生存"])).toBe("「创造」「生存」使用中");
  });

  it("没有隐藏的依赖版本：空状态，汇总不出现，「清理」不可用", async () => {
    listed = [];
    await mountGame();
    expect(card().textContent).toContain("暂无依赖版本");
    expect(card().textContent).toContain("导入整合包后，安装的原版与加载器版本将列在此处");
    expect(card().textContent).not.toContain("共 0 个");
    expect(buttonIn(card(), "清理").getAttribute("aria-disabled")).toBe("true");
  });

  it("读取失败：说明块写出原因，重试后列出", async () => {
    ipc.overrides.set("list_hidden_versions", () => {
      throw new Error("拒绝访问 versions");
    });
    await mountGame();
    const alert = card().querySelector<HTMLElement>('[data-tone="danger"]');
    expect(alert?.textContent).toBe("无法读取依赖版本拒绝访问 versions重试");
    ipc.overrides.set("list_hidden_versions", () => listed);
    if (alert === null) throw new Error("没有说明块");
    await click(buttonIn(alert, "重试"));
    expect(card().querySelector('[data-tone="danger"]')).toBeNull();
    expect(rows()).toHaveLength(5);
  });
});

describe("设置 · 游戏：清理依赖版本", () => {
  it("名单里只有可清理又没被占着的：都不是时「清理」不可用，悬停说明原因，点了不弹确认框", async () => {
    listed = MIXED.filter((v) => !v.removable || v.activity !== null);
    await mountGame();
    const clean = buttonIn(card(), "清理");
    expect(clean.getAttribute("aria-disabled")).toBe("true");
    act(() => {
      clean.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(document.querySelector('[role="tooltip"]')?.textContent).toBe("暂无可清理的版本");
    await click(clean);
    expect(document.querySelector('[role="alertdialog"], [role="dialog"]')).toBeNull();
    expect(deletes()).toEqual([]);
  });

  it("确认框列出名单与总大小；确认后按顺序只清理名单里的，结束后重读列表，通知写出清理了几个、多大", async () => {
    await mountGame();
    await click(buttonIn(card(), "清理"));
    const box = dialog();
    expect(box.textContent).toContain("清理依赖版本？");
    expect(box.textContent).toContain("以下 2 个版本文件夹将移至回收站，共 3.0 MB：");
    expect([...box.querySelectorAll("li")].map((li) => li.textContent)).toEqual(["1.19.2", "1.20.1-forge-47.2.0"]);
    expect(box.textContent).toContain("需要时可从回收站还原。导入使用这些版本的整合包时，将重新下载。");

    const reads = callsOf(ipc, "list_hidden_versions").length;
    await click(buttonIn(box, "清理 2 个版本"));
    expect(deletes()).toEqual(["1.19.2", "1.20.1-forge-47.2.0"]);
    expect(callsOf(ipc, "list_hidden_versions")).toHaveLength(reads + 1);
    expect(toasts()).toContainEqual(["success", "已清理 2 个依赖版本", "3.0 MB 已移至回收站"]);
    expect(rows().map(([title]) => title)).toEqual(["1.20.1", "fabric-loader-0.16.9-1.21.1", "neoforge-21.1.77"]);
    expect(buttonIn(card(), "清理").getAttribute("aria-disabled")).toBe("true");
  });

  it("第二个被占着（instance_busy）：第三个不再清理，报错通知点名那一个，成功通知只算第一个", async () => {
    listed = [hidden("a", { size_bytes: MB }), hidden("b", { size_bytes: 2 * MB }), hidden("c", { size_bytes: 4 * MB })];
    ipc.overrides.set("delete_hidden_version", (args: IpcArgs) => {
      // 形状同后端：导入或启动正以它为基底时，占用是 inherited，detail 带上正在用它的实例
      if (args.id === "b") throw new IpcError("instance_busy", "实例 b 正在被实例 生存 使用，请稍后重试", { id: "b", activity: "inherited", used_by: "生存" });
      listed = listed.filter((v) => v.id !== args.id);
      return { existed: true };
    });
    await mountGame();
    await click(buttonIn(card(), "清理"));
    await click(buttonIn(dialog(), "清理 3 个版本"));
    expect(deletes()).toEqual(["a", "b"]);
    expect(toasts()).toContainEqual(["error", "无法清理「b」", "实例「生存」正在使用它"]);
    expect(toasts()).toContainEqual(["success", "已清理 1 个依赖版本", "1.0 MB 已移至回收站"]);
    expect(rows().map(([title]) => title)).toEqual(["b", "c"]);
  });

  it("目录在列表读出后已经没了：照样算清理了一个，但没有东西移至回收站", async () => {
    listed = [hidden("a", { size_bytes: MB })];
    ipc.overrides.set("delete_hidden_version", () => {
      listed = [];
      return { existed: false };
    });
    await mountGame();
    await click(buttonIn(card(), "清理"));
    await click(buttonIn(dialog(), "清理 1 个版本"));
    expect(toasts()).toContainEqual(["success", "已清理 1 个依赖版本", "0 B 已移至回收站"]);
  });

  it("取消确认：什么都不清理，也不重读", async () => {
    await mountGame();
    const reads = callsOf(ipc, "list_hidden_versions").length;
    await click(buttonIn(card(), "清理"));
    await click(buttonIn(dialog(), "取消"));
    expect(deletes()).toEqual([]);
    expect(callsOf(ipc, "list_hidden_versions")).toHaveLength(reads);
    expect(toasts().filter(([tone]) => tone === "success")).toEqual([]);
  });

  it("实例增删后后台重读：删掉在用的实例，原版随即列为可清理", async () => {
    let instances = [instanceDto("创造"), instanceDto("生存")];
    ipc.overrides.set("list_instances", () => instances);
    ipc.overrides.set("delete_instance", (args: IpcArgs) => {
      instances = instances.filter((i) => i.id !== args.id);
      return { existed: true };
    });
    await mountGame();
    const reads = callsOf(ipc, "list_hidden_versions").length;
    listed = listed.map((v) => (v.id === "1.20.1" ? { ...v, used_by: [], removable: true } : v));
    await act(async () => {
      await launcher.actions.deleteInstance("生存", 0);
      await settle(20);
    });
    expect(callsOf(ipc, "list_hidden_versions").length).toBeGreaterThan(reads);
    expect(card().textContent).toContain("其中 3 个无实例使用");
  });

  it("导入结束、实例 id 不变：安装状态一退出就后台重读，放开的基底占用随即列为可清理", async () => {
    let instances = [instanceDto("创造"), instanceDto("新整合包", { activity: "installing" })];
    ipc.overrides.set("list_instances", () => instances);
    await mountGame();
    expect(card().textContent).toContain("其中 2 个无实例使用");
    const reads = callsOf(ipc, "list_hidden_versions").length;
    instances = [instanceDto("创造"), instanceDto("新整合包")];
    listed = listed.map((v) => (v.id === "neoforge-21.1.77" ? { ...v, activity: null } : v));
    await act(async () => {
      await launcher.actions.refreshInstances();
      await settle(20);
    });
    expect(callsOf(ipc, "list_hidden_versions").length).toBeGreaterThan(reads);
    expect(card().textContent).toContain("其中 3 个无实例使用");
  });
});
