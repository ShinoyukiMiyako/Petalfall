// @vitest-environment jsdom
// @module-tag heavy-page
// 存档卡头的「从备份恢复」：存档全删光时入口照样在；弹窗先列本实例里已删除的存档，再列别的实例与已删除实例留下的；
// 选一份备份确认后入队一个带来源的恢复任务，弹窗关上。
import { act, type ReactNode } from "react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import type { InstanceContentDto, InstanceDto, RecoverableWorldsDto, WorldBackupDto } from "../../ipc/instances";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider, useNav, type NavApi } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider } from "../../state/launcher";
import { routeKey } from "../../state/route";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, callsOf, instanceDto, resetRecorder, settle } from "../../test/launcher";
import { RemoteImageProvider } from "../../ui/remote-image";
import InstancePage from "./index";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const ID = "樱花生存";
const NOW = new Date(2026, 9, 31, 12, 0, 0).getTime();
const HOUR = 3600 * 1000;
const DAY = 24 * HOUR;
const MB = 1024 * 1024;

let view: Rendered | undefined;
let nav: NavApi;
let instances: InstanceDto[];
let content: InstanceContentDto;
let found: RecoverableWorldsDto;

function backup(file: string, kind: WorldBackupDto["kind"], createdAt: number, levelName: string | null): WorldBackupDto {
  return { file, kind, created_at: createdAt, size_bytes: 400 * MB, level_name: levelName };
}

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

function button(name: string, root: ParentNode = document): HTMLButtonElement {
  const found = [...root.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.getAttribute("aria-label") === name || b.textContent === name);
  if (found === undefined) throw new Error(`找不到按钮 ${name}`);
  return found;
}

/** 在场的对话框，后开的在后；退场中的带 inert。 */
const dialogs = () => [...document.querySelectorAll<HTMLElement>('[role="dialog"], [role="alertdialog"]')].filter((d) => d.closest("[inert]") === null);

function recoverDialog(): HTMLElement {
  const found = dialogs().find((d) => d.querySelector("h2")?.textContent === "从备份恢复");
  if (found === undefined) throw new Error("「从备份恢复」弹窗没有打开");
  return found;
}

/** 在场的行：收起的行还在原地淡出，自己或外层已经标了 inert。 */
const rows = () => [...recoverDialog().querySelectorAll("li")].filter((li) => li.closest("[inert]") === null);

async function openRecover() {
  view = render(
    <Providers>
      <Probe />
      <Routed />
    </Providers>,
  );
  await flush();
  act(() => nav.go({ page: "instance", id: ID, tab: "overview" }));
  await flush();
  act(() => button("从备份恢复").click());
  await flush();
}

beforeAll(async () => {
  await import("../../ipc/mock");
});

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
  instances = [instanceDto(ID, { loaders: [{ kind: "fabric", version: "0.16.10" }] })];
  content = { resource_packs: [], shader_packs: [], worlds: [] };
  found = {
    worlds: [
      { world: "删掉的", source: { scope: "instance", id: ID }, missing: true, instance_deleted: false, backups: [backup("m1.zip", "auto", NOW - 2 * HOUR, "樱花谷")], total_bytes: 400 * MB },
      {
        world: "New World",
        source: { scope: "instance", id: "旧服" },
        missing: false,
        instance_deleted: true,
        backups: [backup("o3.zip", "auto", NOW - DAY, "主城"), backup("o2.zip", "manual", NOW - 2 * DAY, "主城"), backup("o1.zip", "auto", NOW - 3 * DAY, null)],
        total_bytes: 1200 * MB,
      },
      { world: "共用", source: { scope: "shared" }, missing: false, instance_deleted: false, backups: [backup("s1.zip", "manual", NOW - 4 * DAY, null)], total_bytes: 400 * MB },
    ],
    unreadable: ["D:/Games/.minecraft/.petalfall/backups/instances/坏的/x"],
  };
  bootOverrides(ipc, { instances });
  ipc.overrides.set("list_instances", () => instances);
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("get_instance_settings", () => ({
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
  }));
  ipc.overrides.set("list_mods", () => []);
  ipc.overrides.set("check_updates", () => ({ checked: [], candidates: [] }));
  ipc.overrides.set("list_instance_content", () => content);
  ipc.overrides.set("last_crash", () => null);
  ipc.overrides.set("last_launch_log", () => null);
  ipc.overrides.set("get_upgrade_record", () => null);
  ipc.overrides.set("list_recoverable_worlds", () => found);
  ipc.overrides.set("restore_world_backup", () => new Promise(() => undefined));
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("从备份恢复", () => {
  it("存档全删光只剩空状态时卡头照样有入口；弹窗先列本实例已删除的，再列别处的，写明来源与读不出的清单", async () => {
    await openRecover();
    expect(callsOf(ipc, "list_recoverable_worlds")).toEqual([{ id: ID }]);
    const dlg = recoverDialog();
    expect([...dlg.querySelectorAll("h3")].map((h) => h.textContent)).toEqual(["此实例中已删除的存档", "其他实例的存档"]);
    const texts = rows().map((li) => li.textContent);
    expect(texts).toHaveLength(3);
    expect(texts[0]).toContain("樱花谷");
    expect(texts[0]).toContain("2026年10月31日 10:00 · 2 小时前");
    expect(texts[0]).not.toContain("实例「");
    expect(texts[1]).toContain("主城");
    expect(texts[1]).toContain("2026年10月30日 12:00 · 昨天");
    // 来源单独成段，放不下时只截它、不截后面的时刻，悬停看全名
    const source = (li: Element, label: string) => li.querySelector(`[title="${label}"]`)?.textContent;
    expect(source(rows()[1], "已删除的实例「旧服」")).toBe("已删除的实例「旧服」");
    // level.dat 读不出名字的用文件夹名
    expect(texts[2]).toContain("共用");
    expect(source(rows()[2], "共用存档")).toBe("共用存档");
    expect(dlg.textContent).toContain("无法解析 1 个存档的备份清单，这些存档未列出。");
  });

  it("展开较早的备份、选一份恢复：确认框写明作为新存档、不替换现有存档；确认后入队带来源的恢复，弹窗关上", async () => {
    await openRecover();
    act(() => button("显示较早的 2 份备份", recoverDialog()).click());
    await flush();
    expect(rows()).toHaveLength(5);
    expect(button("收起较早的备份", recoverDialog()).getAttribute("aria-expanded")).toBe("true");

    act(() => button("恢复「主城」2026年10月29日 12:00 的备份", recoverDialog()).click());
    await flush();
    const confirm = dialogs().at(-1);
    if (confirm === undefined) throw new Error("没有确认框");
    expect(confirm.querySelector("h2")?.textContent).toBe("恢复「主城」？");
    expect(confirm.textContent).toContain("存档将恢复到 2026年10月29日 12:00 备份时的状态，作为「樱花生存」中的新存档。现有存档不受影响。");
    expect(callsOf(ipc, "restore_world_backup")).toHaveLength(0);
    act(() => button("恢复存档", confirm).click());
    await flush();

    const calls = callsOf(ipc, "restore_world_backup");
    expect(calls).toHaveLength(1);
    expect(calls[0]).toMatchObject({ gameDir: "D:/Games/.minecraft", id: ID, world: "New World", file: "o2.zip", source: { scope: "instance", id: "旧服" } });
    expect(dialogs().some((d) => d.querySelector("h2")?.textContent === "从备份恢复")).toBe(false);
  });

  it("实例正在重命名时入口不可用并写明原因，点了不去读能找回的存档", async () => {
    instances = [{ ...instances[0], activity: "renaming" }];
    bootOverrides(ipc, { instances });
    await openRecover();
    const entry = button("从备份恢复");
    expect(entry.getAttribute("aria-disabled")).toBe("true");
    expect(dialogs().some((d) => d.querySelector("h2")?.textContent === "从备份恢复")).toBe(false);
    expect(callsOf(ipc, "list_recoverable_worlds")).toHaveLength(0);
    act(() => {
      entry.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tipId = entry.getAttribute("aria-describedby");
    // 气泡第一行是按钮名，第二行是原因
    expect(tipId === null ? null : document.getElementById(tipId)?.textContent).toBe("从备份恢复「樱花生存」正在重命名，完成后请重试");
    act(() => entry.click());
    await flush();
    expect(callsOf(ipc, "list_recoverable_worlds")).toHaveLength(0);
  });

  it.each<[string, InstanceDto["activity"], string]>([
    ["补全进行中", "repairing", "修复"],
    ["升级游戏版本进行中", "upgrading", "升级游戏版本"],
  ])("%s：入口的原因与存档行同一说法，不笼统说正在安装", async (_case, activity, doing) => {
    instances = [{ ...instances[0], activity }];
    bootOverrides(ipc, { instances });
    await openRecover();
    const entry = button("从备份恢复");
    expect(entry.getAttribute("aria-disabled")).toBe("true");
    act(() => {
      entry.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tipId = entry.getAttribute("aria-describedby");
    expect(tipId === null ? null : document.getElementById(tipId)?.textContent).toBe(`从备份恢复「樱花生存」正在${doing}，完成后请重试`);
    expect(callsOf(ipc, "list_recoverable_worlds")).toHaveLength(0);
  });

  it("什么都找不回：空状态说明会列出哪些存档", async () => {
    found = { worlds: [], unreadable: [] };
    await openRecover();
    const dlg = recoverDialog();
    expect(dlg.textContent).toContain("暂无可恢复的存档");
    expect(dlg.textContent).toContain("已删除的存档与其他实例的存档有备份时，将显示在此处。");
    expect(dlg.querySelectorAll("h3")).toHaveLength(0);
  });

  it("只有无法解析的备份清单：只提示无法解析，不显示空状态", async () => {
    found = { worlds: [], unreadable: found.unreadable };
    await openRecover();
    const dlg = recoverDialog();
    expect(dlg.textContent).toContain("无法解析 1 个存档的备份清单，这些存档未列出。");
    expect(dlg.textContent).not.toContain("暂无可恢复的存档");
  });
});
