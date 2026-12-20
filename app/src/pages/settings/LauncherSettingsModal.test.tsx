// @vitest-environment jsdom
// @module-tag heavy-page
// 读取其他启动器版本设置的弹窗：各实例将写入、保留、不迁移的项与读不出的文件，空状态，只提交有改动的实例，
// 写入后通知并关闭、实例设置随之改变，写入失败时弹窗不关，以及每次打开都按此刻的盘面重读。走假后端。
import { act } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { FOREIGN_ACTION_ERROR } from "../../copy/flows";
import { IpcError } from "../../ipc/errors";
import { FOREIGN_INSTANCE_INVALID, type MappedSettingsDto } from "../../ipc/foreign";
import type { InstanceSettingsDto } from "../../ipc/instances";
import { mockInvoke, resetMocks } from "../../ipc/mock";
import { mockGameDir } from "../../ipc/mock/handlers/config";
import { seedMockLauncherSettings, type MockLauncherSettingsFile } from "../../ipc/mock/handlers/foreign";
import { APP_NAME } from "../../lib/app-info";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../state/launcher";
import { render, stubMatchMedia, stubResizeObserver } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { callsOf, resetRecorder, settle } from "../../test/launcher";
import { LauncherSettingsEntry, pendingIds } from "./LauncherSettingsModal";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const ENTRY = "读取 PCL、HMCL 版本设置";
const SUBMIT = "写入设置";
const UNREADABLE_PATH = "D:\\Games\\.minecraft\\versions\\RLCraft\\PCL\\Setup.ini";

let launcher: LauncherApi;

/** 没有不迁移的项，所以既能当后端给的，也能当交给组件的。 */
function none(): MappedSettingsDto<never> {
  return { memory_mb: null, java: null, jvm_args: null, resolution: null, fullscreen: null, isolation: null, description: null, ignored: [] };
}

/**
 * 假后端种子里「1.21.1」「1.21」各项都是默认值，「樱花生存」自定义了最大内存（6144 MB）。
 * 1.21 那份只有不迁移的项，RLCraft 那份读不出。
 */
const FILES: readonly MockLauncherSettingsFile[] = [
  {
    kind: "readable",
    id: "1.21.1",
    source: "pcl",
    mapped: { ...none(), memory_mb: 4096, jvm_args: "-XX:+UseG1GC", isolation: "disabled", ignored: [{ key: "VersionAdvanceGame", reason: { kind: "no_counterpart" } }] },
  },
  {
    kind: "readable",
    id: "樱花生存",
    source: "hmcl",
    mapped: { ...none(), memory_mb: 4096, java: "C:\\Program Files\\Java\\jdk-21\\bin\\javaw.exe", resolution: { width: 1600, height: 900 } },
  },
  { kind: "readable", id: "1.21", source: "pcl", mapped: { ...none(), ignored: [{ key: "VersionArgumentJavaV2", reason: { kind: "pcl_java_elsewhere" } }] } },
  { kind: "unreadable", id: "RLCraft", path: UNREADABLE_PATH, reason: { kind: "not_utf8" } },
];

function Probe() {
  launcher = useLauncher();
  return null;
}

const flush = () =>
  act(async () => {
    await settle(20);
  });

async function mount() {
  render(
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          <LauncherSettingsEntry />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>,
  );
  await flush();
}

function textOf(node: Node): string {
  const text = node.textContent;
  if (text === null) throw new Error("节点没有文本内容");
  return text;
}

/** 在场的对话框：退场中的（inert）还在文档里淡出，不算。 */
function liveDialog(): HTMLElement | null {
  return [...document.querySelectorAll<HTMLElement>('[role="dialog"]')].find((el) => el.closest("[inert]") === null) ?? null;
}

function dialog(): HTMLElement {
  const found = liveDialog();
  if (found === null) throw new Error("没有打开的对话框");
  return found;
}

function button(label: string, root: ParentNode = document): HTMLButtonElement {
  const found = [...root.querySelectorAll<HTMLButtonElement>("button")].find((b) => textOf(b).trim() === label || b.getAttribute("aria-label") === label);
  if (found === undefined) throw new Error(`找不到按钮「${label}」`);
  return found;
}

/** 列表里按实例名找行。 */
function row(id: string): HTMLElement {
  const found = [...dialog().querySelectorAll<HTMLElement>("li")].find((li) => li.firstElementChild?.firstElementChild?.textContent === id);
  if (found === undefined) throw new Error(`找不到实例「${id}」那一行`);
  return found;
}

/** 一行里将写入的项，写成「键=值」。 */
function changes(id: string): string[] {
  return [...row(id).querySelectorAll("dl > div")].map((pair) => `${textOf(pair.children[0])}=${textOf(pair.children[1])}`);
}

async function open() {
  act(() => button(ENTRY).click());
  await flush();
}

async function submit() {
  act(() => button(SUBMIT, dialog()).click());
  await flush();
}

async function instanceSettings(id: string): Promise<InstanceSettingsDto> {
  return mockInvoke<InstanceSettingsDto>("get_instance_settings", { id });
}

beforeEach(() => {
  vi.useFakeTimers();
  resetMocks();
  resetRecorder(ipc);
  stubResizeObserver();
  stubMatchMedia(false);
  seedMockLauncherSettings(FILES);
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  vi.spyOn(console, "info").mockImplementation(() => undefined);
});

describe("读取 PCL、HMCL 版本设置 · 列表", () => {
  it("逐个实例列出来源、将写入的项、保留的项与不迁移的项，读不出的文件单列路径与原因", async () => {
    await mount();
    await open();
    expect(textOf(dialog())).toContain(
      `将 PCL、HMCL 中为各版本单独设置的版本隔离、最大内存、Java、JVM 参数与窗口写入当前游戏目录中同名实例的设置。已在${APP_NAME}中更改过的项保持不变。`,
    );

    const pcl = row("1.21.1");
    expect(textOf(pcl)).toContain("PCL");
    expect(textOf(pcl)).toContain("将写入 3 项");
    expect(changes("1.21.1")).toEqual(["版本隔离=关闭", "最大内存=4 GB", "JVM 参数=-XX:+UseG1GC"]);
    expect(textOf(pcl)).toContain(`以下设置不迁移VersionAdvanceGame：${APP_NAME}没有对应的设置项`);
    expect(textOf(pcl)).not.toContain("已保留");

    // 已自定义了最大内存：这一项保留，不在将写入的项里
    const hmcl = row("樱花生存");
    expect(textOf(hmcl)).toContain("HMCL");
    expect(changes("樱花生存")).toEqual(["Java=C:\\Program Files\\Java\\jdk-21\\bin\\javaw.exe", "窗口大小=1600 × 900"]);
    expect(textOf(hmcl)).toContain(`已保留${APP_NAME}中的设置：最大内存`);

    const idle = row("1.21");
    expect(textOf(idle)).toContain("无需写入");
    expect(changes("1.21")).toEqual([]);
    expect(textOf(idle)).toContain(`VersionArgumentJavaV2：PCL 将此项保存在其他文件中，${APP_NAME}无法读取`);

    const broken = row("RLCraft");
    expect(textOf(broken)).toContain("无法读取");
    expect(textOf(broken)).toContain(UNREADABLE_PATH);
    expect(textOf(broken)).toContain(`无法解析 ${UNREADABLE_PATH}：文件不是 UTF-8 编码的文本`);

    expect(button(SUBMIT, dialog()).getAttribute("aria-disabled")).toBeNull();
  });

  it("当前游戏目录里没有版本设置文件时显示空状态，写入键带原因禁用", async () => {
    seedMockLauncherSettings([]);
    await mount();
    await open();
    expect(textOf(dialog())).toContain("当前游戏目录中暂无 PCL 或 HMCL 的版本设置");
    expect(textOf(dialog())).toContain("如需读取其他游戏目录，请先切换游戏目录。");
    expect(dialog().querySelector("li")).toBeNull();
    expect(button(SUBMIT, dialog()).getAttribute("aria-disabled")).toBe("true");
  });

  it("全部无需写入时写入键同样禁用", async () => {
    seedMockLauncherSettings([FILES[2]]);
    await mount();
    await open();
    expect(textOf(row("1.21"))).toContain("无需写入");
    expect(button(SUBMIT, dialog()).getAttribute("aria-disabled")).toBe("true");
    act(() => button(SUBMIT, dialog()).click());
    await flush();
    expect(callsOf(ipc, "apply_launcher_settings")).toEqual([]);
  });

  it("每次打开都按此刻的盘面重读：关上后盘面变了，再打开列的是新的", async () => {
    await mount();
    await open();
    expect(row("1.21.1")).toBeDefined();
    act(() => button("取消", dialog()).click());
    await flush();
    expect(liveDialog()).toBeNull();

    seedMockLauncherSettings([FILES[1]]);
    await open();
    expect(callsOf(ipc, "preview_launcher_settings")).toHaveLength(2);
    expect(() => row("1.21.1")).toThrow("找不到实例「1.21.1」那一行");
    expect(changes("樱花生存")).toEqual(["Java=C:\\Program Files\\Java\\jdk-21\\bin\\javaw.exe", "窗口大小=1600 × 900"]);
  });
});

describe("读取 PCL、HMCL 版本设置 · 写入", () => {
  it("只提交有改动的实例；写入后通知、关闭弹窗，实例设置按预览改好，已自定义的项不变", async () => {
    await mount();
    await open();
    await submit();

    const calls = callsOf(ipc, "apply_launcher_settings");
    expect(calls).toHaveLength(1);
    expect(calls[0]).toEqual({ gameDir: mockGameDir(), ids: ["1.21.1", "樱花生存"] });
    expect(launcher.state.toasts.map((t) => t.title)).toContain("已写入 2 个实例的设置");
    expect(liveDialog()).toBeNull();

    const written = await instanceSettings("1.21.1");
    expect(written.memory_mb).toBe(4096);
    expect(written.jvm_args).toBe("-XX:+UseG1GC");
    expect(written.isolation).toBe("disabled");
    const kept = await instanceSettings("樱花生存");
    expect(kept.memory_mb).toBe(6144);
    expect(kept.java).toBe("C:\\Program Files\\Java\\jdk-21\\bin\\javaw.exe");
    expect(kept.resolution).toEqual({ width: 1600, height: 900 });
  });

  it("写入失败时弹窗不关，通知里是失败标题与后端原文，可重新提交", async () => {
    // 预览之后设置文件被改坏：写入时后端按盘面重算，读不出即报错
    const path = "D:\\Games\\.minecraft\\versions\\1.21.1\\PCL\\Setup.ini";
    ipc.overrides.set("apply_launcher_settings", () => {
      throw new IpcError(FOREIGN_INSTANCE_INVALID, `无法解析 ${path}：文件不是有效的 UTF-8`, { path, reason: { kind: "not_utf8" } });
    });
    await mount();
    await open();
    await submit();

    const toast = launcher.state.toasts.find((t) => t.title === FOREIGN_ACTION_ERROR.applySettings);
    expect(toast?.tone).toBe("error");
    expect(toast?.body).toBe(`无法解析 ${path}：文件不是有效的 UTF-8`);
    expect(liveDialog()).not.toBeNull();
    expect(textOf(row("1.21.1"))).toContain("将写入 3 项");
    expect(button(SUBMIT, dialog()).getAttribute("aria-disabled")).toBeNull();
    expect(button(SUBMIT, dialog()).getAttribute("aria-busy")).toBeNull();
  });
});

describe("pendingIds", () => {
  it("只取将写入的项不为空的实例，按预览顺序", () => {
    const entry = (id: string, mapped: MappedSettingsDto) => ({ id, source: "pcl" as const, changes: mapped, kept: [] });
    const ids = pendingIds({
      game_dir: "D:\\Games\\.minecraft",
      entries: [
        entry("甲", { ...none(), fullscreen: false }),
        entry("乙", { ...none(), ignored: [{ key: "VersionAdvanceGame", reason: "无" }] }),
        entry("丙", { ...none(), description: "介绍" }),
      ],
      broken: [{ id: "丁", path: "D:\\x", reason: "无" }],
    });
    expect(ids).toEqual(["甲", "丙"]);
  });
});
