// @vitest-environment jsdom
// @module-tag heavy-page

import { act } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import type { InstanceDto } from "../../ipc/instances";
import { mockInvoke, resetMocks } from "../../ipc/mock";
import { acquireMockInstance, mockPackContent } from "../../ipc/mock/handlers/instances";
import type { GlobalPackCatalogDto, GlobalPackItemDto, GlobalPackMountDto, GlobalScreenshotDto, GlobalScreenshotListDto } from "../../ipc/resource-hub";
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

  it("截图卡只在有归属实例时另标「共用」并念出，没有归属实例时左侧文字已写明", async () => {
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
    ipc.overrides.set("list_all_screenshots", () => ({ items: [shot(1, [], true), shot(2, ["甲", "乙"], true), shot(3, ["甲"], false)], unreadable: [] }));
    mountPage("screenshots");
    const card = (label: string) => document.querySelector(`button[aria-label="${label}"]`)?.textContent;
    await waitForFrames(() => {
      expect(card("1.png，共用")).toBe("共用1.png");
    });
    expect(card("2.png，甲 +1，共用")).toBe("甲 +12.png共用");
    expect(card("3.png，甲")).toBe("甲3.png");
  });

  it("没打开过的页签不请求数据也不显示角标，打开之后角标留着；切换共用截图不丢资源包的角标", async () => {
    const tabText = () => [...document.querySelectorAll('[role="tab"]')].map((el) => el.textContent?.trim());
    const switchTab = (name: string) => {
      const target = [...document.querySelectorAll<HTMLElement>('[role="tab"]')].find((el) => el.textContent?.startsWith(name));
      if (target === undefined) throw new Error(`找不到页签：${name}`);
      act(() => target.click());
    };
    const shots = (await mockInvoke<GlobalScreenshotListDto>("list_all_screenshots")).items.length;
    const packs = (await mockInvoke<GlobalPackCatalogDto>("list_global_packs", { kind: "resource_pack" })).total_items;

    mountPage();
    await waitForFrames(() => {
      expect(tabText()).toEqual([`截图${shots}`, "资源包", "光影"]);
    });
    expect(callsOf(ipc, "list_global_packs")).toEqual([]);

    switchTab("资源包");
    await waitForFrames(() => {
      expect(tabText()).toEqual([`截图${shots}`, `资源包${packs}`, "光影"]);
    });
    expect(callsOf(ipc, "list_global_packs")).toEqual([{ kind: "resource_pack" }]);

    switchTab("截图");
    await waitForFrames(() => {
      expect(buttonWithText("共用文件夹")).toBeDefined();
    });
    act(() => buttonWithText("共用文件夹").click());
    await waitForFrames(() => {
      expect(document.querySelector('[role="switch"]')).not.toBeNull();
    });
    act(() => document.querySelector<HTMLElement>('[role="switch"]')!.click());
    await waitForFrames(() => {
      expect(document.querySelectorAll('[role="dialog"]').length).toBeGreaterThan(0);
      expect(buttonWithText("开启")).toBeDefined();
    });
    act(() => buttonWithText("开启").click());
    await waitForFrames(() => {
      expect(buttonWithText("共用文件夹：已开启")).toBeDefined();
      expect(callsOf(ipc, "list_all_screenshots")).toHaveLength(2);
    });
    expect(tabText()[1]).toBe(`资源包${packs}`);
    expect(callsOf(ipc, "list_global_packs")).toHaveLength(1);
  });

  it("切换到资源包页签，列出共享池与各实例条目并支持选择使用的实例", async () => {
    mountPage("resourcepacks");
    await waitForFrames(() => {
      expect(document.body.textContent).toContain("Stay_True_1.21.zip");
      expect(document.body.textContent).toContain("在共享池中");
      expect(document.body.textContent).toContain("暂无实例使用");
      expect(document.body.textContent).toContain("Faithful 32x.zip");
    });
    const rows = [...document.querySelectorAll('ul[aria-label="资源包"] > li')];
    const row = rows.find((el) => el.textContent?.includes("Faithful 32x.zip"));
    expect(row?.textContent).toContain("Faithful 32x for 1.21");
    expect([...(row?.querySelectorAll("button") ?? [])].map((b) => b.textContent)).toContain("樱花生存· 已启用");

    const search = document.querySelector<HTMLInputElement>('input[placeholder="搜索名称、说明或实例"]');
    expect(search?.getAttribute("aria-label")).toBe("搜索资源包名称、说明或所在实例");

    const manageBtn = buttonWithText("选择使用的实例…");
    act(() => {
      manageBtn.click();
    });
    await waitForFrames(() => {
      expect(document.querySelector('[role="dialog"]:not([inert])')?.textContent).toContain("选择使用「Stay_True_1.21.zip」的实例");
    });

    act(() => document.querySelector<HTMLButtonElement>('[role="dialog"] [role="checkbox"][aria-label="1.20.1-Forge"]')!.click());
    const saveBtn = buttonWithText("保存");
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

    const promoteBtn = buttonWithText("加入共享池…");
    act(() => {
      promoteBtn.click();
    });
    await waitForFrames(() => {
      expect(document.querySelector('[role="dialog"]:not([inert])')?.textContent).toContain("将「ComplementaryReimagined_r5.3.zip」加入共享池");
    });
  });

  it("设置读不出的实例写在列表上方，其余条目照常列出", async () => {
    const reason = (id: string) => ({ kind: "instance_settings", path: `${id}\\settings.json`, error: "EOF" });
    const unreadable = ["甲", "乙"].map((id) => ({ instance_id: id, reason: reason(id) }));
    ipc.overrides.set("list_all_screenshots", async () => ({
      ...(await mockInvoke<GlobalScreenshotListDto>("list_all_screenshots", {})),
      unreadable,
    }));
    ipc.overrides.set("list_global_packs", async (args) => ({
      ...(await mockInvoke<GlobalPackCatalogDto>("list_global_packs", args)),
      unreadable: args.kind === "shader" ? unreadable.slice(0, 1) : [],
    }));
    const notice = () => [...document.querySelectorAll<HTMLElement>('[data-tone="warn"]')].find((el) => !el.closest("[inert]"));

    mountPage("screenshots");
    await waitForFrames(() => {
      expect(document.body.textContent).toContain("2026-12-18_19.30.00.png");
      expect(notice()?.textContent).toContain("2 个实例的设置无法读取，未列出：甲、乙");
      expect(notice()?.textContent).toContain("甲\\settings.json：EOF");
    });

    act(() => document.querySelectorAll<HTMLElement>('[role="tab"]')[2].click());
    await waitForFrames(() => {
      expect(document.body.textContent).toContain("BSL_v8.2.09.zip");
      expect(notice()?.textContent).toContain("1 个实例的设置无法读取，未列出：甲");
    });

    act(() => document.querySelectorAll<HTMLElement>('[role="tab"]')[1].click());
    await waitForFrames(() => {
      expect(document.body.textContent).toContain("Stay_True_1.21.zip");
      expect(notice()).toBeUndefined();
    });
  });
});

describe("挂载弹窗里共用包文件夹的实例", () => {
  const PACK = "Shared.zip";
  const ROOT_GROUP = ["甲", "乙"];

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

  async function openDialog(instances: InstanceDto[], mounts: GlobalPackMountDto[], sharedFolders: string[][] = [ROOT_GROUP], inPool = true) {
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
    const catalog: GlobalPackCatalogDto = {
      items: [item],
      total_items: 1,
      pooled_items: inPool ? 1 : 0,
      total_reclaimable_bytes: 0,
      shared_folders: sharedFolders,
      unreadable: [],
    };
    ipc.overrides.set("list_instances", () => instances);
    ipc.overrides.set("list_global_packs", () => catalog);
    ipc.overrides.set("set_shared_pack_instances", () => null);
    ipc.overrides.set("promote_pack_to_shared", () => null);
    mountPage("resourcepacks");
    await waitForFrames(() => {
      expect(document.body.textContent).toContain(PACK);
    });
    act(() => buttonWithText(inPool ? "选择使用的实例…" : "加入共享池…").click());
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
    await openDialog(
      [...fourInstances(), unfinished],
      [mount("甲", true), mount("乙", true), mount("没装完", true), mount("丙", false)],
      [[...ROOT_GROUP, "没装完"]],
    );
    expect(checkedNames()).toEqual(["甲", "乙", "丙"]);
    click(box("甲"));
    expect(checkedNames()).toEqual(["丙"]);
    expect(await submitted("保存", "set_shared_pack_instances")).toEqual(["丙"]);
  });

  it("文件夹联接到同一处的隔离实例另成一组，与未隔离的一组互不牵连", async () => {
    await openDialog(fourInstances("丁"), [mount("甲", true), mount("乙", true)], [ROOT_GROUP, ["丙", "丁"]]);
    expect(box("丙").disabled).toBe(true);
    expect(document.body.textContent).toContain("与其他实例共用资源包文件夹，勾选会同步");
    expect(document.body.textContent).toContain("共用资源包文件夹的实例「丁」正在运行游戏，暂不可更改");
    click(box("乙"));
    expect(checkedNames()).toEqual([]);
    expect(await submitted("保存", "set_shared_pack_instances")).toEqual([]);
  });

  it("勾选其中一个隔离实例，文件夹联接到同一处的另一个一起勾选", async () => {
    await openDialog(fourInstances(), [], [ROOT_GROUP, ["丙", "丁"]]);
    click(box("丙"));
    expect(checkedNames()).toEqual(["丙", "丁"]);
    expect(await submitted("保存", "set_shared_pack_instances")).toEqual(["丙", "丁"].sort());
  });

  it("勾选其中一个，整组一起勾选；不在组里的实例各自独立", async () => {
    await openDialog(fourInstances(), []);
    click(box("丁"));
    expect(checkedNames()).toEqual(["丁"]);
    click(box("乙"));
    expect(checkedNames()).toEqual(["甲", "乙", "丁"]);
    expect(await submitted("保存", "set_shared_pack_instances")).toEqual(["甲", "乙", "丁"].sort());
  });

  it("组里有实例在运行时整组锁定，全选与全不选都不改动，并写明原因", async () => {
    await openDialog(fourInstances("甲"), [mount("甲", true), mount("乙", true)]);
    expect(box("甲").disabled).toBe(true);
    expect(box("乙").disabled).toBe(true);
    expect(box("丙").disabled).toBe(false);
    expect(document.body.textContent).toContain("共用资源包文件夹的实例「甲」正在运行游戏，暂不可更改");
    click(buttonWithText("全选"));
    expect(checkedNames()).toEqual(["甲", "乙", "丙", "丁"]);
    click(buttonWithText("全不选"));
    expect(checkedNames()).toEqual(["甲", "乙"]);
    click(box("丙"));
    expect(await submitted("保存", "set_shared_pack_instances")).toEqual(["甲", "乙", "丙"].sort());
  });

  it("管理挂载时勾选与打开时一致就不能保存，改动后才可提交", async () => {
    await openDialog(fourInstances(), [mount("丙", false)]);
    const save = buttonWithText("保存");
    expect(save.dataset.variant).toBe("primary");
    expect(save.getAttribute("aria-disabled")).toBe("true");
    click(save);
    click(box("丁"));
    expect(save.getAttribute("aria-disabled")).toBeNull();
    click(box("丁"));
    expect(save.getAttribute("aria-disabled")).toBe("true");
    expect(callsOf(ipc, "set_shared_pack_instances")).toHaveLength(0);
    click(box("丙"));
    expect(await submitted("保存", "set_shared_pack_instances")).toEqual([]);
  });

  it("组里有实例在运行且未挂载时，全选不会带上这一组", async () => {
    await openDialog(fourInstances("乙"), []);
    click(buttonWithText("全选"));
    expect(await submitted("保存", "set_shared_pack_instances")).toEqual(["丙", "丁"].sort());
  });

  it("实例标签写明已启用或未启用，独立副本另外标出", async () => {
    await openDialog(fourInstances(), [
      { ...mount("甲", true), active: true },
      mount("丙", false),
      { ...mount("丁", false), linked_to_pool: false },
    ]);
    const chip = (name: string) =>
      [...document.querySelectorAll("button")].find((el) => !el.closest('[role="dialog"]') && el.textContent?.startsWith(`${name}·`))?.textContent;
    expect(chip("甲")).toBe("甲· 已启用");
    expect(chip("丙")).toBe("丙· 未启用");
    expect(chip("丁")).toBe("丁· 未启用· 独立副本");
  });

  it("共享池里文件夹形式的包不能选择使用的实例，后端只挂载 .zip", async () => {
    const folder: GlobalPackItemDto = {
      key: "dir:shared:旧材质",
      file_name: "旧材质",
      description: null,
      icon: null,
      is_dir: true,
      size_bytes: 1024,
      in_pool: true,
      pool_file_name: "旧材质",
      instances: [{ ...mount("丙", false), file_name: "旧材质" }],
      reclaimable_bytes: 0,
    };
    ipc.overrides.set("list_global_packs", () => ({
      items: [folder],
      total_items: 1,
      pooled_items: 1,
      total_reclaimable_bytes: 0,
      shared_folders: [],
      unreadable: [],
    }));
    mountPage("resourcepacks");
    await waitForFrames(() => {
      expect(document.body.textContent).toContain("旧材质");
    });
    click(buttonWithText("选择使用的实例…"));
    expect(buttonWithText("选择使用的实例…").getAttribute("aria-disabled")).toBe("true");
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  });

  it("加入共享池时，来源所在的组默认勾选且不能取消", async () => {
    await openDialog(fourInstances(), [mount("甲", true)], [ROOT_GROUP], false);
    expect(checkedNames()).toEqual(["甲", "乙"]);
    expect(box("乙").disabled).toBe(true);
    click(buttonWithText("全不选"));
    expect(await submitted("加入共享池", "promote_pack_to_shared")).toEqual(["甲", "乙"].sort());
  });

  const rowNames = () => [...document.querySelectorAll('[role="dialog"] li [role="checkbox"]')].map((el) => el.getAttribute("aria-label"));

  it("已挂载的实例排在最前，勾选过程中不重排，已选个数随勾选更新", async () => {
    await openDialog(fourInstances(), [mount("丁", false)]);
    expect(rowNames()).toEqual(["丁", "甲", "乙", "丙"]);
    expect(document.body.textContent).toContain("已选 1 个，共 4 个");
    click(box("丙"));
    click(box("丁"));
    click(box("甲"));
    expect(rowNames()).toEqual(["丁", "甲", "乙", "丙"]);
    expect(document.body.textContent).toContain("已选 3 个，共 4 个");
  });

  it("加入共享池时来源实例排第一，其余已有此包的实例随后", async () => {
    await openDialog(fourInstances(), [mount("丙", false), mount("乙", true)], [ROOT_GROUP], false);
    expect(rowNames()).toEqual(["丙", "甲", "乙", "丁"]);
    expect(document.body.textContent).toContain("已选 3 个，共 4 个");
  });

  it.each([
    { name: "第一个实例在运行，改取没在运行的", running: "甲", folders: [], source: "乙" },
    { name: "与运行中的实例共用包文件夹的也跳过", running: "甲", folders: [["甲", "乙"]], source: "丙" },
    { name: "来源都没在运行时取第一个", running: "丁", folders: [["甲", "乙"]], source: "甲" },
    { name: "全都占用时仍取第一个，由后端报原因", running: "丙", folders: [["甲", "乙", "丙"]], source: "甲" },
  ])("加入共享池的来源：$name，并按它自己的文件名提交", async ({ running, folders, source }) => {
    const mounts = ["甲", "乙", "丙"].map((id) => ({ ...mount(id, false), file_name: id === "甲" ? PACK : `${id}-${PACK}` }));
    await openDialog(fourInstances(running), mounts, folders, false);
    expect(document.querySelector('[role="dialog"]')?.textContent).toContain(`来自实例「${source}」`);
    await submitted("加入共享池", "promote_pack_to_shared");
    expect(callsOf(ipc, "promote_pack_to_shared")[0]).toMatchObject({
      sourceInstance: source,
      fileName: source === "甲" ? PACK : `${source}-${PACK}`,
    });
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
  const linkedOf = async (name: string): Promise<Record<string, boolean>> => {
    const catalog = await mockInvoke<GlobalPackCatalogDto>("list_global_packs", { kind: "resource_pack" });
    const item = catalog.items.find((i) => i.pool_file_name === name);
    if (item === undefined) throw new Error(`共享池里没有 ${name}`);
    return Object.fromEntries(item.instances.map((m) => [m.instance_id, m.linked_to_pool]));
  };
  const addOwnCopy = (id: string, name: string) => {
    mockPackContent(id).resource_packs.push({ file_name: name, is_dir: false, size_bytes: 1024, modified_at: 0, load_order: null });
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

  it("运行中的实例持有独立副本，保持勾选时原样留着，不影响给别的实例挂载", async () => {
    addOwnCopy("1.20.1-Forge", PACK);
    const game = acquireMockInstance("1.20.1-Forge", "running");
    await set(["1.20.1-Forge", "1.21"]);
    expect(await linkedOf(PACK)).toEqual({ "1.20.1-Forge": false, "1.21": true, "1.21.1": true });
    await expect(set(["1.21"])).rejects.toMatchObject({ code: "instance_busy" });
    game.release();
    await set(["1.20.1-Forge", "1.21"]);
    expect(await linkedOf(PACK)).toEqual({ "1.20.1-Forge": true, "1.21": true, "1.21.1": true });
  });

  it("加入共享池时，别的运行中实例留着独立副本，来源在运行则拒绝", async () => {
    addOwnCopy("1.20.1-Forge", "p.zip");
    addOwnCopy("1.21", "p.zip");
    addOwnCopy("1.21.1", "p.zip");
    const promote = (sourceInstance: string) =>
      mockInvoke<void>("promote_pack_to_shared", {
        kind: "resource_pack",
        sourceInstance,
        fileName: "p.zip",
        instanceIds: ["1.20.1-Forge", "1.21", "1.21.1"],
      });
    const game = acquireMockInstance("1.20.1-Forge", "running");
    await expect(promote("1.20.1-Forge")).rejects.toMatchObject({ code: "instance_busy" });
    await promote("1.21");
    game.release();
    expect(await linkedOf("p.zip")).toEqual({ "1.20.1-Forge": false, "1.21": true, "1.21.1": true });
  });

  it("取消勾选持有独立副本的实例，副本一并移除", async () => {
    addOwnCopy("1.20.1-Forge", PACK);
    expect(await linkedOf(PACK)).toEqual({ "1.20.1-Forge": false });
    await set([]);
    expect(await linkedOf(PACK)).toEqual({});
  });

  it("组里另一个实例在运行时拒绝改动", async () => {
    const game = acquireMockInstance("1.21", "running");
    await expect(set(["1.21.1"])).rejects.toMatchObject({ code: "instance_busy" });
    game.release();
    expect(await mounted()).toEqual([]);
  });
});
