// @vitest-environment jsdom
// @module-tag heavy-page
// 「从其他启动器导入」弹窗：从实例库页头打开，走假后端的扫描、选文件夹、导入前确认，提交后入队导入任务。
// 系统选择文件夹对话框只在 Tauri 里有，按账户页换皮肤的写法桩掉；导入命令本身由用例改写成一直不返回，
// 只看任务有没有排进任务表。
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { FOREIGN_ACTION_ERROR, INSTANCE_NAME_ERROR } from "../../copy/flows";
import type { GameDirectoryDto } from "../../ipc/config";
import { IpcError } from "../../ipc/errors";
import { FOREIGN_INSTANCE_UNSUPPORTED, type ForeignInstanceUnsupportedDetail } from "../../ipc/foreign";
import { APP_NAME } from "../../lib/app-info";
import { OverlayRoot } from "../../shell/overlay";
import { pickFolder } from "../../shell/platform";
import { ShellProvider, useNav, type NavApi } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../state/launcher";
import { DEFAULT_UI_SHAPE, UiShapeProvider } from "../../state/ui-shape";
import { MODAL_CLOSE_LABEL } from "../../ui/Modal";
import { focusByKeyboard, render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, callsOf, deferred, instanceDto, resetRecorder, settle } from "../../test/launcher";
import { LAUNCHER_SETTINGS_COPY } from "../settings/launcher-settings-copy";
import { LIBRARY_COPY } from "./copy";
import { IMPORT_LAUNCHER_COPY } from "./import-launcher-copy";
import LibraryPage from "./index";
import { resetLibraryView } from "./view-state";

// jsdom 没有 requestAnimationFrame，动画库在模块加载时取不到就把帧循环设成空操作，退场永远放不完。
vi.hoisted(() => {
  globalThis.requestAnimationFrame = (callback: FrameRequestCallback) => setTimeout(() => callback(performance.now()), 16) as unknown as number;
  globalThis.cancelAnimationFrame = (handle: number) => clearTimeout(handle);
});
const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));
// 默认照真实实现在测试里拒绝，用例改成返回选中的文件夹
vi.mock("../../shell/platform", async (orig) => {
  const actual = await orig<typeof import("../../shell/platform")>();
  return { ...actual, pickFolder: vi.fn(actual.pickFolder) };
});

const NOW = Date.UTC(2026, 11, 2, 12);
/** 假后端里 Prism Launcher 的数据目录。 */
const PRISM_ROOT = "C:\\Users\\player\\AppData\\Roaming\\PrismLauncher";
/** 假后端里官方启动器的 .minecraft。 */
const OFFICIAL_ROOT = "C:\\Users\\player\\AppData\\Roaming\\.minecraft";

let view: Rendered | undefined;
let launcher: LauncherApi;
let nav: NavApi;

function Probe() {
  launcher = useLauncher();
  nav = useNav();
  return null;
}

async function mount() {
  view = render(
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <UiShapeProvider initial={DEFAULT_UI_SHAPE}>
        <LauncherProvider>
          <ShellProvider>
            <Probe />
            <LibraryPage />
            <OverlayRoot />
          </ShellProvider>
        </LauncherProvider>
      </UiShapeProvider>
    </AppearanceProvider>,
  );
  await flush();
}

const flush = () =>
  act(async () => {
    await settle();
  });

/** 等进出场与交叉淡化放完：退场中的节点在这段时间里仍留在 DOM 里。 */
const afterMotion = () =>
  act(async () => {
    await vi.advanceTimersByTimeAsync(1000);
  });

function click(el: Element) {
  act(() => {
    el.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 }));
  });
}

function setInput(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  if (!setter) throw new Error("jsdom 没有 input.value 的 setter");
  act(() => {
    setter.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

function dialog(): HTMLElement {
  const el = document.querySelector<HTMLElement>('[role="dialog"]:not([inert])');
  if (el === null) throw new Error("弹窗没有打开");
  return el;
}

/** 弹窗里没在退场的元素。 */
const live = <T extends Element>(selector: string): T[] => [...dialog().querySelectorAll<T>(selector)].filter((el) => el.closest("[inert]") === null);

function button(text: string): HTMLButtonElement {
  const found = live<HTMLButtonElement>("button").find((b) => b.textContent === text);
  if (found === undefined) throw new Error(`弹窗里没有文字为「${text}」的按钮`);
  return found;
}

/** 某个实例或安装配置的勾选框，按称呼认。 */
const pickBoxes = (title: string) => live<HTMLButtonElement>('[role="checkbox"]').filter((b) => b.getAttribute("aria-label") === title);

function pickBox(title: string): HTMLButtonElement {
  const found = pickBoxes(title);
  if (found.length === 0) throw new Error(`弹窗里没有「${title}」的勾选框`);
  return found[0];
}

/** 某个实例或安装配置所在的那一行。 */
function instanceRow(title: string): HTMLLIElement {
  const row = pickBox(title).closest("li");
  if (row === null) throw new Error(`「${title}」的勾选框不在列表行里`);
  return row;
}

/** 确认页里某个实例的那一块。 */
function confirmBlock(title: string) {
  const found = live("section").find((el) => el.getAttribute("aria-label") === title);
  if (found === undefined) throw new Error(`确认页里没有「${title}」这一块`);
  return found.textContent;
}

/** 各组的标题（来源启动器的名字），按显示顺序。 */
const groupTitles = () => live("h3").map((h) => h.textContent);
const text = () => dialog().textContent;

async function openDialog() {
  const entry = [...document.querySelectorAll<HTMLButtonElement>("header button")].find((b) => b.textContent === LIBRARY_COPY.importLauncher);
  if (entry === undefined) throw new Error("页头没有「从其他启动器导入」");
  click(entry);
  await flush();
  await afterMotion();
}

/** 勾上几个实例，按「下一步」进入确认。 */
async function choose(...names: string[]) {
  for (const name of names) click(pickBox(name));
  await next();
}

async function next() {
  click(button(IMPORT_LAUNCHER_COPY.next));
  await flush();
  await afterMotion();
}

beforeEach(() => {
  vi.useFakeTimers({ now: NOW });
  resetRecorder(ipc);
  resetLibraryView();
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
  bootOverrides(ipc, { instances: [instanceDto("机械动力", { mc_version: "1.20.1", loaders: [{ kind: "forge", version: "47.3.0" }] }), instanceDto("樱花生存")] });
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("list_game_directories", (): GameDirectoryDto[] => [{ name: "默认目录", path: "D:\\Games\\Launcher\\.minecraft", is_current: true, available: true, version_count: 2 }]);
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  act(() => {
    vi.advanceTimersByTime(200);
  });
  vi.mocked(pickFolder).mockReset();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("从其他启动器导入：选实例", () => {
  it("可直接读取当前目录的版本设置，查看预览时不会写入", async () => {
    ipc.overrides.set("preview_launcher_settings", () => ({ game_dir: "D:/Games/.minecraft", entries: [], broken: [] }));
    await mount();
    await openDialog();
    click(button(IMPORT_LAUNCHER_COPY.readSettings));
    await flush();
    await afterMotion();
    expect(dialog().querySelector("h2")?.textContent).toBe(LAUNCHER_SETTINGS_COPY.entry);
    expect(text()).toContain(LAUNCHER_SETTINGS_COPY.emptyTitle);
    expect(callsOf(ipc, "apply_launcher_settings")).toEqual([]);
  });

  it("按来源分组列出默认位置的实例：版本与加载器、部分组件不导入的标签，读不出的单列原因", async () => {
    await mount();
    await openDialog();
    expect(groupTitles()).toEqual(["Prism Launcher", "Modrinth App", "官方启动器"]);
    // 读屏读到的列表名：名称以字母结尾时与「中的实例」之间留空格，以汉字结尾时不留
    expect(live("ul[aria-label]").map((ul) => ul.getAttribute("aria-label"))).toEqual(["Prism Launcher 中的实例", "Modrinth App 中的实例", "官方启动器中的实例"]);
    expect(text()).toContain(PRISM_ROOT);
    expect(instanceRow("樱花小镇").textContent).toBe("樱花小镇1.21.1 · Fabric");
    expect(instanceRow("机械动力").textContent).toBe(`机械动力1.20.1 · Forge${IMPORT_LAUNCHER_COPY.partialTag}`);
    expect(instanceRow("科技生存").textContent).toBe("科技生存1.21.1 · NeoForge");
    const broken = live("li").find((li) => li.textContent !== null && li.textContent.startsWith("旧版整合包"));
    expect(broken?.textContent).toBe(`旧版整合包无法读取：无法解析 ${PRISM_ROOT}\\instances\\旧版整合包\\mmc-pack.json：只支持格式版本 1`);
    const legacy = live("li").find((li) => li.textContent !== null && li.textContent.startsWith("怀旧服 1.8.9"));
    // 导入不了的一行，标题已是实例名：原因只写不支持什么，不再重复「无法导入」与实例路径
    expect(legacy?.textContent).toBe("怀旧服 1.8.9无法读取：不支持加载器 Legacy Fabric");
  });

  it("默认位置一个实例也没有时给出空状态，指向选择文件夹", async () => {
    ipc.overrides.set("scan_foreign_launchers", () => []);
    await mount();
    await openDialog();
    expect(text()).toContain(IMPORT_LAUNCHER_COPY.emptyTitle);
    expect(text()).toContain("未在默认位置找到 Prism Launcher、MultiMC、Modrinth App、CurseForge 或官方启动器的实例。请选择其他启动器或实例所在的文件夹。");
    expect(button(IMPORT_LAUNCHER_COPY.pickFolder)).toBeDefined();
  });

  it("选择的文件夹读到的来源排在最上面；与默认位置是同一个文件夹时只列一次", async () => {
    await mount();
    await openDialog();
    vi.mocked(pickFolder).mockResolvedValueOnce("D:\\Games\\MultiMC\\instances\\空岛");
    click(button(IMPORT_LAUNCHER_COPY.pickFolder));
    await flush();
    await afterMotion();
    expect(vi.mocked(pickFolder)).toHaveBeenCalledWith("选择其他启动器或实例所在的文件夹");
    expect(callsOf(ipc, "scan_foreign_folder")).toEqual([{ path: "D:\\Games\\MultiMC\\instances\\空岛" }]);
    expect(groupTitles()).toEqual(["MultiMC", "Prism Launcher", "Modrinth App", "官方启动器"]);
    expect(instanceRow("空岛").textContent).toBe("空岛1.20.1 · Fabric");

    // 再选 Prism 的数据目录：换掉上一个文件夹，Prism 这一组只出现在最上面
    vi.mocked(pickFolder).mockResolvedValueOnce(`${PRISM_ROOT}\\`);
    click(button(IMPORT_LAUNCHER_COPY.pickFolder));
    await flush();
    await afterMotion();
    expect(groupTitles()).toEqual(["Prism Launcher", "Modrinth App", "官方启动器"]);
    expect(pickBoxes("樱花小镇")).toHaveLength(1);
  });

  it("各家的实例都是勾选：一个也没勾时「下一步」不可用并说明原因，点了也不进确认；勾上即可用", async () => {
    await mount();
    await openDialog();
    expect(live<HTMLButtonElement>('[role="checkbox"]').map((b) => b.getAttribute("aria-label"))).toEqual([
      "樱花小镇",
      "机械动力",
      "科技生存",
      "最新版本",
      "fabric-loader-1.21.1",
      "生存服务器",
    ]);
    const nextButton = button(IMPORT_LAUNCHER_COPY.next);
    expect(nextButton.getAttribute("aria-disabled")).toBe("true");
    focusByKeyboard(nextButton);
    expect(document.querySelector('[role="tooltip"]')?.textContent).toBe("请先勾选要导入的实例");
    await next();
    expect(callsOf(ipc, "preview_foreign_import")).toEqual([]);

    click(pickBox("樱花小镇"));
    expect(pickBox("樱花小镇").getAttribute("aria-checked")).toBe("true");
    expect(nextButton.getAttribute("aria-disabled")).toBeNull();
    click(pickBox("樱花小镇"));
    expect(nextButton.getAttribute("aria-disabled")).toBe("true");
  });

  it("选择的文件夹是默认位置里的某一个实例：两处的行是同一个勾选，只导入一份", async () => {
    await mount();
    await openDialog();
    vi.mocked(pickFolder).mockResolvedValueOnce(`${PRISM_ROOT}\\instances\\樱花小镇`);
    click(button(IMPORT_LAUNCHER_COPY.pickFolder));
    await flush();
    await afterMotion();
    expect(pickBoxes("樱花小镇")).toHaveLength(2);
    click(pickBox("樱花小镇"));
    expect(pickBoxes("樱花小镇").map((b) => b.getAttribute("aria-checked"))).toEqual(["true", "true"]);
    await next();
    expect(live<HTMLInputElement>("input").map((input) => input.value)).toEqual(["樱花小镇"]);
  });

  it("选择的文件夹认不出：报查找失败与后端原文，默认位置的列表照旧", async () => {
    await mount();
    await openDialog();
    vi.mocked(pickFolder).mockResolvedValueOnce("D:\\Games\\empty");
    click(button(IMPORT_LAUNCHER_COPY.pickFolder));
    await flush();
    await afterMotion();
    const alert = live('[role="alert"]')[0];
    expect(alert.textContent).toBe(`${FOREIGN_ACTION_ERROR.scan}无法导入 D:\\Games\\empty：未识别出其他启动器的实例`);
    expect(groupTitles()).toEqual(["Prism Launcher", "Modrinth App", "官方启动器"]);
  });

  it("选择的文件夹是其他启动器的游戏目录：不报查找失败，提示去游戏目录；点按钮关闭弹窗、到设置的游戏分区", async () => {
    const dir = "D:\\PCL2\\.minecraft";
    ipc.overrides.set("scan_foreign_folder", () => {
      const detail: ForeignInstanceUnsupportedDetail = { dir, reason: { kind: "game_directory" } };
      throw new IpcError(FOREIGN_INSTANCE_UNSUPPORTED, `无法导入 ${dir}：此文件夹是其他启动器的游戏目录。请在「游戏目录」中切换到或添加此文件夹，其中的版本将直接作为实例显示`, detail);
    });
    await mount();
    await openDialog();
    vi.mocked(pickFolder).mockResolvedValueOnce(dir);
    click(button(IMPORT_LAUNCHER_COPY.pickFolder));
    await flush();
    await afterMotion();
    expect(live('[role="alert"]')).toEqual([]);
    const hint = live('[role="status"]')[0];
    expect(hint.textContent).toBe(
      `${IMPORT_LAUNCHER_COPY.gameDirTitle}请在「游戏目录」中切换到或添加 D:\\PCL2\\.minecraft，其中的版本将直接作为实例显示，无需导入。${IMPORT_LAUNCHER_COPY.goGameDir}`,
    );
    expect(text()).not.toContain(FOREIGN_ACTION_ERROR.scan);
    expect(groupTitles()).toEqual(["Prism Launcher", "Modrinth App", "官方启动器"]);

    click(button(IMPORT_LAUNCHER_COPY.goGameDir));
    await flush();
    await afterMotion();
    expect(document.querySelector('[role="dialog"]:not([inert])')).toBeNull();
    expect(nav.route).toEqual({ page: "settings", section: "storage" });
  });

  it("选择的文件夹已是当前或已添加的游戏目录：当前的只说明版本已在实例库中、没有按钮；已添加的提示切换过去，按钮同样去游戏目录", async () => {
    const current = "D:\\Games\\Launcher\\.minecraft";
    const added = "D:\\HMCL\\.minecraft";
    ipc.overrides.set("scan_foreign_folder", (args) => {
      const dir = args.path as string;
      const kind = dir === current ? "current_game_directory" : "added_game_directory";
      const detail: ForeignInstanceUnsupportedDetail = { dir, reason: { kind } };
      throw new IpcError(FOREIGN_INSTANCE_UNSUPPORTED, `无法导入 ${dir}`, detail);
    });
    await mount();
    await openDialog();

    vi.mocked(pickFolder).mockResolvedValueOnce(current);
    click(button(IMPORT_LAUNCHER_COPY.pickFolder));
    await flush();
    await afterMotion();
    expect(live('[role="alert"]')).toEqual([]);
    expect(live('[role="status"]')[0].textContent).toBe(`此文件夹已是${APP_NAME}的当前游戏目录其中的版本已显示在实例库中，无需导入。`);
    expect(live<HTMLButtonElement>("button").map((b) => b.textContent)).not.toContain(IMPORT_LAUNCHER_COPY.goGameDir);
    expect(text()).not.toContain("其他启动器的游戏目录");
    expect(groupTitles()).toEqual(["Prism Launcher", "Modrinth App", "官方启动器"]);

    vi.mocked(pickFolder).mockResolvedValueOnce(added);
    click(button(IMPORT_LAUNCHER_COPY.pickFolder));
    await flush();
    await afterMotion();
    expect(live('[role="status"]')[0].textContent).toBe(
      `此文件夹已是${APP_NAME}的游戏目录请在「游戏目录」中切换到 D:\\HMCL\\.minecraft，其中的版本将直接作为实例显示，无需导入。${IMPORT_LAUNCHER_COPY.goGameDir}`,
    );
    click(button(IMPORT_LAUNCHER_COPY.goGameDir));
    await flush();
    await afterMotion();
    expect(document.querySelector('[role="dialog"]:not([inert])')).toBeNull();
    expect(nav.route).toEqual({ page: "settings", section: "storage" });
  });

  it("关闭弹窗重开后再次选择同一个文件夹会重新扫描，不复用上次的就绪缓存", async () => {
    const folderPath = "D:\\CustomLauncherData";
    let ready = false;
    ipc.overrides.set("scan_foreign_folder", () =>
      ready
        ? {
            launcher: "modrinth_app",
            root: folderPath,
            instances: [
              {
                source: { kind: "modrinth_app", data_dir: folderPath, profile: "新建整合包" },
                name: "新建整合包",
                game_dir: `${folderPath}\\profiles\\新建整合包`,
                minecraft: "1.21.1",
                loader: { kind: "fabric", version: "0.16.9" },
                unsupported: [],
                profile: null,
              },
            ],
            broken: [],
          }
        : {
            launcher: "modrinth_app",
            root: folderPath,
            instances: [],
            broken: [{ dir: `${folderPath}\\profiles\\新建整合包`, reason: { kind: "other", text: "尚未安装完成" }, profile: null }],
          },
    );

    await mount();
    await openDialog();
    vi.mocked(pickFolder).mockResolvedValueOnce(folderPath);
    click(button(IMPORT_LAUNCHER_COPY.pickFolder));
    await flush();
    await afterMotion();
    expect(callsOf(ipc, "scan_foreign_folder")).toHaveLength(1);
    expect(text()).toContain("无法读取：尚未安装完成");
    expect(() => instanceRow("新建整合包")).toThrow();

    // 关闭弹窗会清掉当前选中的文件夹状态，重开后首次再选同一路径仍要按盘面重读
    const closeBtn = dialog().querySelector<HTMLButtonElement>(`button[aria-label="${MODAL_CLOSE_LABEL}"]`);
    if (closeBtn === null) throw new Error("弹窗没有关闭按钮");
    click(closeBtn);
    await flush();
    await afterMotion();
    expect(document.querySelector('[role="dialog"]:not([inert])')).toBeNull();

    ready = true;
    await openDialog();
    vi.mocked(pickFolder).mockResolvedValueOnce(folderPath);
    click(button(IMPORT_LAUNCHER_COPY.pickFolder));
    await flush();
    await afterMotion();
    expect(callsOf(ipc, "scan_foreign_folder")).toHaveLength(2);
    expect(instanceRow("新建整合包").textContent).toBe("新建整合包1.21.1 · Fabric");
    expect(text()).not.toContain("尚未安装完成");

    // 弹窗未关闭时再选同一个文件夹同样会触发重读
    vi.mocked(pickFolder).mockResolvedValueOnce(folderPath);
    click(button(IMPORT_LAUNCHER_COPY.pickFolder));
    await flush();
    await afterMotion();
    expect(callsOf(ipc, "scan_foreign_folder")).toHaveLength(3);
  });
});

describe("从其他启动器导入：确认", () => {
  it("列出复制量、不复制的链接、迁移与不迁移的设置；默认名称取来源里的名字", async () => {
    await mount();
    await openDialog();
    await choose("樱花小镇");
    expect(callsOf(ipc, "preview_foreign_import")).toEqual([{ source: { kind: "folder", launcher: "prism", dir: `${PRISM_ROOT}\\instances\\樱花小镇` }, skipSaves: false }]);
    expect(live<HTMLInputElement>("input")[0].value).toBe("樱花小镇");
    expect(text()).toContain("将复制 1,284 个文件，共 412 MB");
    expect(text()).toContain("1 个链接不会复制");
    expect(text()).not.toContain("resourcepacks/共享资源包");
    click(button(IMPORT_LAUNCHER_COPY.showLinks + IMPORT_LAUNCHER_COPY.hideLinks));
    await afterMotion();
    expect(live(`[aria-label="${IMPORT_LAUNCHER_COPY.linksLabel}"] li`).map((li) => li.textContent)).toEqual(["resourcepacks/共享资源包"]);
    const settings = live("dl > div").map((row) => [row.querySelector("dt")?.textContent, row.querySelector("dd")?.textContent]);
    expect(settings).toEqual([
      ["最大内存", "4 GB"],
      ["JVM 参数", "-XX:+UseG1GC -XX:MaxGCPauseMillis=50"],
      ["介绍", "和朋友一起建的小镇"],
    ]);
    expect(text()).toContain(IMPORT_LAUNCHER_COPY.ignored);
    expect(text()).toContain(`MinMemAlloc：${APP_NAME}只设置最大内存`);
    expect(text()).not.toContain(IMPORT_LAUNCHER_COPY.unsupported);
    expect(text()).toContain(IMPORT_LAUNCHER_COPY.keepSource);
  });

  it("来源里有不导入的组件时单列出来", async () => {
    await mount();
    await openDialog();
    await choose("科技生存");
    expect(text()).not.toContain(IMPORT_LAUNCHER_COPY.unsupported);
    click(button(IMPORT_LAUNCHER_COPY.back));
    await afterMotion();
    click(pickBox("科技生存"));
    await choose("机械动力");
    expect(text()).toContain(`${IMPORT_LAUNCHER_COPY.unsupported}OptiFine`);
    expect(text()).toContain(IMPORT_LAUNCHER_COPY.noSettings);
  });

  it("提交后入队导入任务、通知已开始并关闭弹窗", async () => {
    const running = deferred<never>();
    ipc.overrides.set("import_foreign_instance", () => running.promise);
    await mount();
    await openDialog();
    await choose("樱花小镇");
    click(button(IMPORT_LAUNCHER_COPY.submit));
    await flush();
    await afterMotion();
    const task = launcher.state.tasks.find((t) => t.spec.command === "import_foreign_instance");
    expect(task?.spec.args).toEqual({ source: { kind: "folder", launcher: "prism", dir: `${PRISM_ROOT}\\instances\\樱花小镇` }, name: "樱花小镇" });
    expect(task?.kind).toBe("modpack");
    expect(task?.title).toBe("从 Prism Launcher 导入 樱花小镇");
    expect(launcher.state.toasts.map((t) => `${t.tone}:${t.title}`)).toContain("info:已开始导入「樱花小镇」");
    expect(document.querySelector('[role="dialog"]:not([inert])')).toBeNull();
  });

  it("与已有实例或游戏版本重名时提交键置灰；默认名称已避开重名", async () => {
    await mount();
    await openDialog();
    await choose("机械动力");
    const input = live<HTMLInputElement>("input")[0];
    expect(input.value).toBe("机械动力 2");
    expect(button(IMPORT_LAUNCHER_COPY.submit).disabled).toBe(false);
    setInput(input, "机械动力");
    expect(button(IMPORT_LAUNCHER_COPY.submit).disabled).toBe(true);
    expect(text()).toContain(INSTANCE_NAME_ERROR.duplicate);
    setInput(input, "1.20.1");
    expect(button(IMPORT_LAUNCHER_COPY.submit).disabled).toBe(true);
    setInput(input, "机械动力 重制");
    expect(button(IMPORT_LAUNCHER_COPY.submit).disabled).toBe(false);
    // 错误行的退场放完再卸载
    await afterMotion();
  });

  it("几个来源的实例一起勾选：各一块、各入队一个任务，默认名称避开已有实例", async () => {
    const running = deferred<never>();
    ipc.overrides.set("import_foreign_instance", () => running.promise);
    await mount();
    await openDialog();
    await choose("机械动力", "科技生存", "生存服务器");
    expect(live<HTMLInputElement>("input").map((input) => input.value)).toEqual(["机械动力 2", "科技生存", "生存服务器"]);
    expect(confirmBlock("机械动力")).toContain(`${IMPORT_LAUNCHER_COPY.unsupported}OptiFine`);
    expect(confirmBlock("科技生存")).not.toContain(IMPORT_LAUNCHER_COPY.unsupported);
    expect(text()).toContain("Prism Launcher、Modrinth App、官方启动器");
    expect(text()).toContain(IMPORT_LAUNCHER_COPY.keepSource);
    expect(text()).not.toContain(IMPORT_LAUNCHER_COPY.sharedNote);

    click(button(IMPORT_LAUNCHER_COPY.submitMany(3)));
    await flush();
    await afterMotion();
    const tasks = launcher.state.tasks.filter((t) => t.spec.command === "import_foreign_instance");
    expect(tasks.map((t) => t.title)).toEqual(["从 Prism Launcher 导入 机械动力 2", "从 Modrinth App 导入 科技生存", "从官方启动器导入 生存服务器"]);
    expect(launcher.state.toasts.map((t) => `${t.tone}:${t.title}`)).toContain("info:已开始导入 3 个实例");
  });

  it("返回后再次进入确认按最新盘面重读预览，确认页与提交任务都取新结果", async () => {
    const running = deferred<never>();
    ipc.overrides.set("import_foreign_instance", () => running.promise);
    const source = { kind: "folder" as const, launcher: "prism" as const, dir: `${PRISM_ROOT}\\instances\\樱花小镇` };
    const noMapping = { memory_mb: null, java: null, jvm_args: null, resolution: null, fullscreen: null, isolation: null, description: null, ignored: [] };
    let updated = false;
    ipc.overrides.set("preview_foreign_import", () =>
      updated
        ? {
            instance: {
              source,
              name: "樱花小镇",
              game_dir: `${PRISM_ROOT}\\instances\\樱花小镇\\minecraft`,
              minecraft: "1.21.4",
              loader: { kind: "fabric", version: "0.16.10" },
              unsupported: [],
              profile: null,
            },
            files: 2_000,
            bytes: 800 * 1_048_576,
            links: [],
            mapped: { ...noMapping, memory_mb: 8192, java: "D:\\jdk\\bin\\javaw.exe" },
          }
        : {
            instance: {
              source,
              name: "樱花小镇",
              game_dir: `${PRISM_ROOT}\\instances\\樱花小镇\\minecraft`,
              minecraft: "1.20.1",
              loader: { kind: "fabric", version: "0.15.0" },
              unsupported: [],
              profile: null,
            },
            files: 1_284,
            bytes: 412 * 1_048_576,
            links: [],
            mapped: { ...noMapping, memory_mb: 4096, ignored: [{ key: "JavaPath", reason: { kind: "java_not_found", path: "D:\\jdk\\bin\\javaw.exe" } }] },
          },
    );

    await mount();
    await openDialog();
    await choose("樱花小镇");
    expect(callsOf(ipc, "preview_foreign_import")).toHaveLength(1);
    expect(text()).toContain("4 GB");
    expect(text()).toContain("未找到 D:\\jdk\\bin\\javaw.exe");

    // 返回列表后勾选还在；来源实例在盘上被改动，再次进入确认不能命中上次的就绪缓存
    click(button(IMPORT_LAUNCHER_COPY.back));
    await afterMotion();
    expect(pickBox("樱花小镇").getAttribute("aria-checked")).toBe("true");
    updated = true;
    await next();
    expect(callsOf(ipc, "preview_foreign_import")).toHaveLength(2);
    expect(text()).toContain("8 GB");
    expect(text()).toContain("D:\\jdk\\bin\\javaw.exe");
    expect(text()).not.toContain("未找到 D:\\jdk\\bin\\javaw.exe");
    expect(text()).toContain("1.21.4");

    click(button(IMPORT_LAUNCHER_COPY.submit));
    await flush();
    await afterMotion();
    const task = launcher.state.tasks.find((t) => t.spec.command === "import_foreign_instance");
    expect(task?.detail).toBe("1.21.4 · Fabric");
    expect(launcher.state.instances.find((inst) => inst.id === "樱花小镇")).toMatchObject({ placeholder: true, mcVersion: "1.21.4", loaderVersion: "0.16.10" });
  });
});

describe("从其他启动器导入：官方启动器", () => {
  it("安装配置是勾选行：没有名字的按所选版本称呼，列出游戏文件夹；读不出的按配置名单列", async () => {
    await mount();
    await openDialog();
    expect(text()).toContain(IMPORT_LAUNCHER_COPY.profilesHint);
    expect(instanceRow("最新版本").textContent).toBe("最新版本1.21.4 · 原版 · 默认游戏文件夹");
    expect(instanceRow("fabric-loader-1.21.1").textContent).toBe("fabric-loader-1.21.11.21.1 · Fabric · 默认游戏文件夹");
    expect(instanceRow("生存服务器").textContent).toBe("生存服务器1.20.1 · Forge · 生存服务器");
    const broken = live("li").find((li) => li.textContent !== null && li.textContent.startsWith("混合加载器"));
    expect(broken?.textContent).toBe("混合加载器无法读取：实例同时使用了多个加载器：Fabric、Quilt");
  });

  it("共用 .minecraft 的两个安装配置：存档只随最近游玩的那个导入，另一个按不复制存档预览与入队；名称互相重名时置灰", async () => {
    const running = deferred<never>();
    ipc.overrides.set("import_foreign_instance", () => running.promise);
    await mount();
    await openDialog();
    await choose("最新版本", "fabric-loader-1.21.1", "生存服务器");

    const official = (profile: string) => ({ kind: "official", data_dir: OFFICIAL_ROOT, file: "standard", profile });
    const latest = official("8c4a1e5f0b6d4c2a9e7f3b1d5a6c8e0f");
    const fabric = official("fabric-loader-1.21.1");
    const server = official("c0ffee00c0ffee00c0ffee00c0ffee00");
    expect(callsOf(ipc, "preview_foreign_import")).toEqual([
      { source: latest, skipSaves: false },
      { source: fabric, skipSaves: true },
      { source: server, skipSaves: false },
    ]);
    expect(live<HTMLInputElement>("input").map((input) => input.value)).toEqual(["最新版本", "fabric-loader-1.21.1", "生存服务器"]);
    expect(text()).toContain(IMPORT_LAUNCHER_COPY.sharedNote);
    expect(confirmBlock("最新版本")).toContain(IMPORT_LAUNCHER_COPY.latest(false, "1.21.4"));
    expect(confirmBlock("最新版本")).toContain(IMPORT_LAUNCHER_COPY.savesHere(["fabric-loader-1.21.1"]));
    expect(confirmBlock("最新版本")).toContain("将复制 486 个文件，共 238 MB");
    expect(confirmBlock("fabric-loader-1.21.1")).toContain(IMPORT_LAUNCHER_COPY.savesElsewhere("最新版本"));
    expect(confirmBlock("fabric-loader-1.21.1")).toContain("将复制 110 个文件，共 47.0 MB");
    expect(confirmBlock("生存服务器")).toContain(IMPORT_LAUNCHER_COPY.gameFolder("D:\\Games\\生存服务器"));
    expect(confirmBlock("生存服务器")).not.toContain(IMPORT_LAUNCHER_COPY.savesElsewhere("最新版本"));
    expect(text()).toContain(IMPORT_LAUNCHER_COPY.keepProfiles);

    const submit = button(IMPORT_LAUNCHER_COPY.submitMany(3));
    expect(submit.disabled).toBe(false);
    setInput(live<HTMLInputElement>("input")[1], "最新版本");
    expect(submit.disabled).toBe(true);
    expect(text()).toContain(INSTANCE_NAME_ERROR.duplicate);
    setInput(live<HTMLInputElement>("input")[1], "Fabric");
    expect(submit.disabled).toBe(false);

    click(submit);
    await flush();
    await afterMotion();
    const tasks = launcher.state.tasks.filter((t) => t.spec.command === "import_foreign_instance");
    expect(tasks.map((t) => t.spec.args)).toEqual([
      { source: latest, name: "最新版本" },
      { source: fabric, name: "Fabric", skipSaves: true },
      { source: server, name: "生存服务器" },
    ]);
    expect(tasks.map((t) => t.title)).toEqual(["从官方启动器导入 最新版本", "从官方启动器导入 Fabric", "从官方启动器导入 生存服务器"]);
    expect(launcher.state.toasts.map((t) => `${t.tone}:${t.title}`)).toContain("info:已开始导入 3 个实例");
    expect(document.querySelector('[role="dialog"]:not([inert])')).toBeNull();
  });
});
