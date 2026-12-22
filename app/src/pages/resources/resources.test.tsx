// @vitest-environment jsdom
// @module-tag heavy-page

import { act } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import type { InstanceDto } from "../../ipc/instances";
import { mockInvoke, resetMocks } from "../../ipc/mock";
import { acquireMockInstance } from "../../ipc/mock/handlers/instances";
import type { GlobalPackCatalogDto, GlobalPackItemDto, GlobalPackMountDto, GlobalScreenshotDto } from "../../ipc/resource-hub";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider, useNav } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider } from "../../state/launcher";
import { DEFAULT_UI_SHAPE, UiShapeProvider } from "../../state/ui-shape";
import { render, stubMatchMedia, stubResizeObserver, waitForFrames } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { callsOf, instanceDto, resetRecorder } from "../../test/launcher";
import { RemoteImageProvider } from "../../ui/remote-image";
import ResourcesPage from "./index";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

function Harness({ initialTab }: { initialTab?: "screenshots" | "resourcepacks" | "shaders" }) {
  const { route } = useNav();
  const tab = route.page === "resources" ? route.tab : initialTab;
  return (
    <>
      <ResourcesPage route={{ page: "resources", tab }} />
      <OverlayRoot />
    </>
  );
}

function mountPage(initialTab?: "screenshots" | "resourcepacks" | "shaders") {
  return render(
    <AppearanceProvider initial={{ ...DEFAULT_APPEARANCE, reduceMotion: true, petals: false }}>
      <UiShapeProvider initial={DEFAULT_UI_SHAPE}>
        <RemoteImageProvider resolve={(url) => Promise.resolve(url)}>
          <LauncherProvider>
            <ShellProvider>
              <Harness initialTab={initialTab} />
            </ShellProvider>
          </LauncherProvider>
        </RemoteImageProvider>
      </UiShapeProvider>
    </AppearanceProvider>,
  );
}

function buttonWithText(label: string): HTMLButtonElement {
  const btn = [...document.querySelectorAll("button")].find((el) => !el.closest("[inert]") && el.textContent?.trim() === label);
  if (btn === undefined) throw new Error(`找不到按钮：${label}`);
  return btn;
}

describe("资源库主页面", () => {
  beforeEach(() => {
    stubMatchMedia(false);
    stubResizeObserver();
    stubCanvas();
    vi.stubGlobal(
      "IntersectionObserver",
      class {
        observe() {}
        unobserve() {}
        disconnect() {}
      },
    );
    resetMocks();
    resetRecorder(ipc);
  });

  it("打开共用截图文件夹前确认一次，取消不改设置；关闭时不再确认", async () => {
    mountPage("screenshots");
    await waitForFrames(() => {
      expect(document.querySelector("#resources-title")?.textContent).toBe("资源库");
      expect(document.body.textContent).toContain("2026-12-18_19.30.00.png");
      expect(buttonWithText("共用文件夹").getAttribute("aria-expanded")).toBe("false");
    });

    // 开关与说明收在工具栏按钮的浮层里；浮层与确认框不同时在场，按标题区分
    const dialogs = () => [...document.querySelectorAll('[role="alertdialog"]:not([inert]), [role="dialog"]:not([inert])')];
    const toggle = () => dialogs().flatMap((el) => [...el.querySelectorAll<HTMLElement>('[role="switch"]')])[0];
    const openPanel = async (button: string) => {
      act(() => buttonWithText(button).click());
      await waitForFrames(() => {
        expect(dialogs().map((el) => el.getAttribute("aria-label"))).toEqual(["隔离实例共用截图文件夹"]);
      });
    };
    expect(dialogs()).toHaveLength(0);

    await openPanel("共用文件夹");
    expect(dialogs()[0].textContent).toContain("关闭后，已移入的截图不会移回");
    expect(toggle().getAttribute("aria-checked")).toBe("false");
    act(() => toggle().click());
    await waitForFrames(() => {
      expect(dialogs()).toHaveLength(1);
      expect(dialogs()[0].textContent).toContain("开启共用截图文件夹？");
      expect(dialogs()[0].textContent).toContain("关闭此设置后也不会移回");
    });
    act(() => buttonWithText("取消").click());
    await waitForFrames(() => {
      expect(dialogs()).toHaveLength(0);
    });
    expect(callsOf(ipc, "update_config")).toHaveLength(0);

    await openPanel("共用文件夹");
    act(() => toggle().click());
    await waitForFrames(() => {
      expect(dialogs()[0]?.textContent).toContain("开启共用截图文件夹？");
    });
    act(() => buttonWithText("开启").click());
    await waitForFrames(() => {
      expect(dialogs()).toHaveLength(0);
      expect(buttonWithText("共用文件夹：已开启")).toBeDefined();
    });
    expect(callsOf(ipc, "update_config")).toEqual([{ sharedScreenshots: true }]);

    await openPanel("共用文件夹：已开启");
    expect(toggle().getAttribute("aria-checked")).toBe("true");
    act(() => toggle().click());
    await waitForFrames(() => {
      expect(toggle().getAttribute("aria-checked")).toBe("false");
      expect(buttonWithText("共用文件夹")).toBeDefined();
    });
    expect(callsOf(ipc, "update_config")).toEqual([{ sharedScreenshots: true }, { sharedScreenshots: false }]);
  });

  it("截图卡只在有归属实例时另标「共用」，没有归属实例时左侧文字已写明", async () => {
    const shot = (n: number, instanceIds: string[], shared: boolean): GlobalScreenshotDto => ({
      key: String(n).repeat(40),
      file_name: `${n}.png`,
      instance_ids: instanceIds,
      shared,
      size_bytes: 1024,
      modified_ms: new Date(2026, 11, 18, 19, n).getTime(),
      width: 1920,
      height: 1080,
    });
    ipc.overrides.set("list_all_screenshots", () => [shot(1, [], true), shot(2, ["甲", "乙"], true), shot(3, ["甲"], false)]);
    mountPage("screenshots");
    const card = (label: string) => document.querySelector(`button[aria-label="${label}"]`)?.textContent;
    await waitForFrames(() => {
      expect(card("1.png，共用")).toBe("共用1.png");
    });
    expect(card("2.png，甲 +1")).toBe("甲 +12.png共用");
    expect(card("3.png，甲")).toBe("甲3.png");
  });

  it("切换到资源包页签，列出共享池与各实例条目并支持管理挂载实例弹窗", async () => {
    mountPage("resourcepacks");
    await waitForFrames(() => {
      expect(document.body.textContent).toContain("Stay_True_1.21.zip");
      expect(document.body.textContent).toContain("已共享");
      expect(document.body.textContent).toContain("Faithful 32x.zip");
    });

    const manageBtn = buttonWithText("管理挂载…");
    act(() => {
      manageBtn.click();
    });
    await waitForFrames(() => {
      expect(document.querySelector('[role="dialog"]:not([inert])')).not.toBeNull();
      expect(document.body.textContent).toContain("挂载到实例");
    });

    const saveBtn = buttonWithText("保存挂载");
    act(() => {
      saveBtn.click();
    });
    await waitForFrames(() => {
      expect(document.querySelector('[role="dialog"]:not([inert])')).toBeNull();
    });
  });

  it("切换到光影页签，显示跨实例光影列表与转入共享池操作", async () => {
    mountPage("shaders");
    await waitForFrames(() => {
      expect(document.body.textContent).toContain("BSL_v8.2.09.zip");
      expect(document.body.textContent).toContain("ComplementaryReimagined_r5.3.zip");
    });

    const promoteBtn = buttonWithText("加入共享…");
    act(() => {
      promoteBtn.click();
    });
    await waitForFrames(() => {
      expect(document.querySelector('[role="dialog"]:not([inert])')).not.toBeNull();
      expect(document.body.textContent).toContain("加入共享池");
    });
  });
});

describe("挂载弹窗里共用游戏目录的实例", () => {
  const PACK = "Shared.zip";

  beforeEach(() => {
    stubMatchMedia(false);
    stubResizeObserver();
    stubCanvas();
    resetMocks();
    resetRecorder(ipc);
  });

  /** 甲、乙未隔离，丙隔离，丁的隔离状态读不出。 */
  function fourInstances(running: string | null = null): InstanceDto[] {
    const dtos = [
      instanceDto("甲"),
      instanceDto("乙"),
      instanceDto("丙", { isolated: true }),
      instanceDto("丁", { isolated: null, dir_error: { kind: "io", path: "mods", error: "拒绝访问" }, mod_count: null, world_count: null, resource_pack_count: null }),
    ];
    return dtos.map((d) => (d.id === running ? { ...d, activity: "running" } : d));
  }

  function mount(id: string, sharedWorkdir: boolean): GlobalPackMountDto {
    return { instance_id: id, file_name: PACK, active: false, linked_to_pool: true, shared_workdir: sharedWorkdir };
  }

  async function openDialog(instances: InstanceDto[], mounts: GlobalPackMountDto[], inPool = true) {
    const item: GlobalPackItemDto = {
      key: "sha1:1",
      file_name: PACK,
      description: null,
      icon: null,
      is_dir: false,
      size_bytes: 1024,
      in_pool: inPool,
      pool_file_name: inPool ? PACK : null,
      instances: mounts,
      reclaimable_bytes: 0,
    };
    const catalog: GlobalPackCatalogDto = { items: [item], total_items: 1, pooled_items: inPool ? 1 : 0, total_reclaimable_bytes: 0 };
    ipc.overrides.set("list_instances", () => instances);
    ipc.overrides.set("list_global_packs", () => catalog);
    ipc.overrides.set("set_shared_pack_instances", () => null);
    ipc.overrides.set("promote_pack_to_shared", () => null);
    mountPage("resourcepacks");
    await waitForFrames(() => {
      expect(document.body.textContent).toContain(PACK);
    });
    act(() => buttonWithText(inPool ? "管理挂载…" : "加入共享…").click());
    await waitForFrames(() => {
      expect(box("甲")).not.toBeNull();
    });
  }

  function box(name: string): HTMLButtonElement {
    const el = document.querySelector<HTMLButtonElement>(`[role="dialog"] [role="checkbox"][aria-label="${name}"]`);
    if (el === null) throw new Error(`找不到复选框：${name}`);
    return el;
  }

  const checkedNames = () => ["甲", "乙", "丙", "丁"].filter((n) => box(n).getAttribute("aria-checked") === "true");
  const click = (el: HTMLElement) => act(() => el.click());

  async function submitted(button: string, cmd: string): Promise<string[]> {
    click(buttonWithText(button));
    await waitForFrames(() => {
      expect(callsOf(ipc, cmd)).toHaveLength(1);
    });
    return [...(callsOf(ipc, cmd)[0].instanceIds as string[])].sort();
  }

  it("取消其中一个，整组一起取消，没有列出的未完成实例也一并去掉", async () => {
    const unfinished = instanceDto("没装完", {
      incomplete: { kind: "repair", outcome: "cancelled", started_at: 1, spec: null, error: null },
    });
    await openDialog([...fourInstances(), unfinished], [mount("甲", true), mount("乙", true), mount("没装完", true), mount("丙", false)]);
    expect(checkedNames()).toEqual(["甲", "乙", "丙"]);
    click(box("甲"));
    expect(checkedNames()).toEqual(["丙"]);
    expect(await submitted("保存挂载", "set_shared_pack_instances")).toEqual(["丙"]);
  });

  it("实例列表里隔离状态未知的未列出实例，按挂载记录的 shared_workdir 归入同组", async () => {
    const broken = instanceDto("坏的", { status: "broken", broken_reason: { kind: "missing_json" }, isolated: null });
    await openDialog([...fourInstances(), broken], [mount("甲", true), mount("乙", true), mount("坏的", true)]);
    click(box("乙"));
    expect(await submitted("保存挂载", "set_shared_pack_instances")).toEqual([]);
  });

  it("勾选其中一个，整组一起勾选；隔离与隔离状态读不出的实例各自独立", async () => {
    await openDialog(fourInstances(), []);
    click(box("丁"));
    expect(checkedNames()).toEqual(["丁"]);
    click(box("乙"));
    expect(checkedNames()).toEqual(["甲", "乙", "丁"]);
    expect(await submitted("保存挂载", "set_shared_pack_instances")).toEqual(["甲", "乙", "丁"].sort());
  });

  it("组里有实例在运行时整组锁定，全选与全不选都不改动，并写明原因", async () => {
    await openDialog(fourInstances("甲"), [mount("甲", true), mount("乙", true)]);
    expect(box("甲").disabled).toBe(true);
    expect(box("乙").disabled).toBe(true);
    expect(box("丙").disabled).toBe(false);
    expect(document.body.textContent).toContain("共用游戏目录的实例「甲」正在运行游戏，暂不可更改");
    click(buttonWithText("全选"));
    expect(checkedNames()).toEqual(["甲", "乙", "丙", "丁"]);
    click(buttonWithText("全不选"));
    expect(checkedNames()).toEqual(["甲", "乙"]);
    expect(await submitted("保存挂载", "set_shared_pack_instances")).toEqual(["甲", "乙"].sort());
  });

  it("组里有实例在运行且未挂载时，全选不会带上这一组", async () => {
    await openDialog(fourInstances("乙"), []);
    click(buttonWithText("全选"));
    expect(await submitted("保存挂载", "set_shared_pack_instances")).toEqual(["丙", "丁"].sort());
  });

  it("加入共享池时，来源所在的组默认勾选且不能取消", async () => {
    await openDialog(fourInstances(), [mount("甲", true)], false);
    expect(checkedNames()).toEqual(["甲", "乙"]);
    expect(box("乙").disabled).toBe(true);
    click(buttonWithText("全不选"));
    expect(await submitted("加入共享池", "promote_pack_to_shared")).toEqual(["甲", "乙"].sort());
  });
});

describe("模拟后端的 set_shared_pack_instances", () => {
  const PACK = "Stay_True_1.21.zip";
  // 模拟数据里 1.21.1 与 1.21 是未隔离的原版，1.20.1-Forge 是隔离的
  const set = (instanceIds: string[]) =>
    mockInvoke<void>("set_shared_pack_instances", { kind: "resource_pack", poolFileName: PACK, instanceIds });
  const mounted = async () => {
    const catalog = await mockInvoke<GlobalPackCatalogDto>("list_global_packs", { kind: "resource_pack" });
    return catalog.items.find((i) => i.pool_file_name === PACK)?.instances.map((m) => m.instance_id);
  };

  beforeEach(() => resetMocks());

  it("同一工作目录有一个勾选就整组保留，全部取消才移除", async () => {
    await set(["1.21.1", "1.20.1-Forge"]);
    const all = await mounted();
    expect(all).toEqual(expect.arrayContaining(["1.21.1", "1.21", "1.20.1-Forge"]));
    await set(["1.21"]);
    expect(await mounted()).toEqual(all?.filter((id) => id !== "1.20.1-Forge"));
    await set([]);
    expect(await mounted()).toEqual([]);
  });

  it("已经挂载好、保持勾选的实例在运行，不影响给别的实例挂载", async () => {
    await set(["1.20.1-Forge"]);
    const game = acquireMockInstance("1.20.1-Forge", "running");
    await set(["1.20.1-Forge", "1.21"]);
    game.release();
    expect((await mounted())?.sort()).toEqual(["1.20.1-Forge", "1.21", "1.21.1"]);
  });

  it("组里另一个实例在运行时拒绝改动", async () => {
    const game = acquireMockInstance("1.21", "running");
    await expect(set(["1.21.1"])).rejects.toMatchObject({ code: "instance_busy" });
    game.release();
    expect(await mounted()).toEqual([]);
  });
});
