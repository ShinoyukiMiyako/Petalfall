// @vitest-environment jsdom
// 升级游戏版本弹窗：选目标即预检、Mod 按结论分组与默认去留、「在副本上升级」勾选前后的说明、主按钮的禁用原因、
// 提交后入队的任务与参数；原版实例安装加载器走的是同一个升级任务，也在这里。
import { MotionGlobalConfig } from "framer-motion";
import { act, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { formatBytes } from "../../domain/format";
import type { ModMigrationItemWire, UpgradePreviewWire, UpgradeTargetArg } from "../../ipc/clone-upgrade";
import type { CrashReportDto } from "../../ipc/diagnostics";
import type { InstanceDto, ManifestDto, WorldDto } from "../../ipc/instances";
import type { ModVersionInfo } from "../../ipc/mods";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider, useNav, type NavApi } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../state/launcher";
import { routeKey } from "../../state/route";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, callsOf, deferred, instanceDto, memoryAdviceDto, resetRecorder, settle, type Deferred } from "../../test/launcher";
import { RemoteImageProvider } from "../../ui/remote-image";
import InstancePage from "./index";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const ID = "樱花生存";
const NOW = new Date(2026, 11, 2, 12, 0, 0).getTime();
const MENU_LABEL = "升级游戏版本…";
const TARGET: UpgradeTargetArg = { mc_version: "1.21.1", loader: "fabric", loader_version: "0.16.14" };

const MANIFEST: ManifestDto = {
  latest: { release: "1.21.1", snapshot: "24w14a" },
  versions: [
    { id: "24w14a", release_type: "snapshot", release_time: "2024-04-03T00:00:00Z", loaders: ["fabric"] },
    { id: "1.21.1", release_type: "release", release_time: "2024-08-08T00:00:00Z", loaders: ["fabric", "quilt", "forge", "neoforge"] },
    { id: "1.20.1", release_type: "release", release_time: "2023-06-12T00:00:00Z", loaders: ["fabric", "quilt", "forge"] },
    { id: "1.19.2", release_type: "release", release_time: "2022-08-05T00:00:00Z", loaders: ["fabric", "forge"] },
  ],
  loader_errors: [],
  stale_since: null,
  fetch_error: null,
};

let view: Rendered | undefined;
let nav: NavApi;
let launcher: LauncherApi;
let instances: InstanceDto[];
let previews: Map<string, Deferred<UpgradePreviewWire>>;

function versionInfo(id: string, number: string): ModVersionInfo {
  return {
    version_id: id,
    project_id: id,
    platform: "modrinth",
    name: number,
    version_number: number,
    release_channel: "release",
    game_versions: ["1.21.1"],
    loaders: ["fabric"],
    file_name: `${id}.jar`,
    file_size: null,
    sha1: null,
    download_url: null,
    date_published: "",
    dependencies: [],
  };
}

function mod(fileName: string, title: string | null, migration: ModMigrationItemWire["migration"], enabled = true): ModMigrationItemWire {
  const identified = migration.kind !== "unidentified";
  return {
    file_name: fileName,
    enabled,
    title,
    source: identified
      ? { platform: "modrinth", project_id: fileName, version_id: `${fileName}-v1`, version_number: "1.0.0", title, dependency_of: null, installed_at: 1_700_000_000, update_hold: null }
      : null,
    optifine: false,
    migration,
  };
}

/** mods 里没有来源的 OptiFine：换了游戏版本时后端判它未适配。 */
function optifineMod(fileName: string, title: string | null): ModMigrationItemWire {
  return { file_name: fileName, enabled: true, title, source: null, optifine: true, migration: { kind: "unadapted" } };
}

const MODS: ModMigrationItemWire[] = [
  mod("sodium.jar", "Sodium", { kind: "migrate", to: versionInfo("sodium-new", "0.6.0"), unverified: false }),
  mod("lithium.jar.disabled", "Lithium", { kind: "migrate", to: versionInfo("lithium-new", "0.14.0"), unverified: true }, false),
  mod("modmenu.jar", "Mod Menu", { kind: "keep" }),
  mod("old.jar", "Old Mod", { kind: "unadapted" }),
  mod("local.jar", null, { kind: "unidentified" }),
  mod("cf.jar", "CF Mod", { kind: "lookup_failed", reason: { kind: "error", error: { code: "curseforge_key_missing", message: "未配置 CurseForge API Key" } } }),
];

function previewDto(target: UpgradeTargetArg, over: Partial<UpgradePreviewWire> = {}): UpgradePreviewWire {
  return {
    id: ID,
    current: { mc_version: "1.20.1", loader: "fabric", loader_version: "0.16.10", optifine: null },
    target: { ...target, optifine: null },
    isolated: true,
    worlds: ["主世界", "空岛"],
    saves_bytes: 300 * 1_048_576,
    mods: MODS,
    blockers: [],
    clone: { id: ID, bytes: 420 * 1_048_576, files: 1830, available_bytes: 100 * 1_073_741_824, isolated: true, blockers: [] },
    ...over,
  };
}

function Probe() {
  nav = useNav();
  launcher = useLauncher();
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

/** 等退场走完（收起的下拉、换掉的说明行）、加载门放行。 */
const elapse = () =>
  act(async () => {
    await vi.advanceTimersByTimeAsync(1000);
  });

async function openPage() {
  view = render(
    <Providers>
      <Probe />
      <Routed />
    </Providers>,
  );
  await flush();
  act(() => nav.go({ page: "instance", id: ID, tab: "overview" }));
  await flush();
}

function textOf(node: Node): string {
  const t = node.textContent;
  if (t === null) throw new Error("节点没有文本内容");
  return t;
}

function dialog(): HTMLElement {
  const el = document.querySelector<HTMLElement>('[role="dialog"]');
  if (el === null) throw new Error("没有打开的对话框");
  return el;
}

function button(name: string, root: ParentNode = document): HTMLButtonElement {
  const found = [...root.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.getAttribute("aria-label") === name || b.textContent === name);
  if (found === undefined) throw new Error(`找不到按钮 ${name}`);
  return found;
}

function click(el: HTMLElement) {
  act(() => el.click());
}

function menuItem(label: string): HTMLElement {
  const found = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((el) => textOf(el) === label);
  if (found === undefined) throw new Error(`菜单里没有「${label}」`);
  return found;
}

/** 悬停后关联的提示气泡写着什么：禁用原因放在气泡里。 */
async function reasonOf(el: HTMLElement): Promise<string | null | undefined> {
  act(() => {
    el.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
  });
  await act(async () => {
    await vi.advanceTimersByTimeAsync(1000);
  });
  const tipId = el.getAttribute("aria-describedby");
  if (tipId === null) throw new Error(`「${textOf(el)}」悬停后没有关联提示气泡`);
  return document.getElementById(tipId)?.textContent;
}

function typeInto(el: HTMLInputElement, value: string) {
  const descriptor = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  if (descriptor === undefined || descriptor.set === undefined) throw new Error("取不到 value 的 setter");
  const setter = descriptor.set;
  act(() => {
    setter.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

/** 表单里某个标签指向的控件。 */
function control(label: string): HTMLElement {
  const found = [...dialog().querySelectorAll<HTMLLabelElement>("label")].find((l) => textOf(l) === label);
  if (found === undefined) throw new Error(`弹窗里没有「${label}」`);
  const el = document.getElementById(found.htmlFor);
  if (el === null) throw new Error(`「${label}」没有关联控件`);
  return el;
}

async function pick(label: string, option: string) {
  click(control(label));
  await flush();
  const found = [...document.querySelectorAll<HTMLElement>('[role="option"]')].find((o) => textOf(o) === option);
  if (found === undefined) throw new Error(`「${label}」的下拉里没有「${option}」`);
  click(found);
  await flush();
}

async function optionLabels(label: string): Promise<string[]> {
  click(control(label));
  const labels = [...document.querySelectorAll<HTMLElement>('[role="option"]')].map(textOf);
  click(control(label));
  await elapse();
  return labels;
}

async function openUpgrade() {
  click(button("更多操作"));
  click(menuItem(MENU_LABEL));
  await flush();
}

function targetKey(target: UpgradeTargetArg): string {
  return `${target.mc_version}|${target.loader === null ? "vanilla" : target.loader}|${target.loader_version === null ? "" : target.loader_version}`;
}

/** 让某个目标的预检回来。 */
async function answer(target: UpgradeTargetArg, dto: UpgradePreviewWire) {
  const pending = previews.get(targetKey(target));
  if (pending === undefined) throw new Error(`没有对 ${targetKey(target)} 发过预检`);
  pending.resolve(dto);
  await flush();
  // 加载门的骨架至少停留一段时间，等它放行
  await elapse();
}

/** 选 1.21.1、加载器版本取推荐的 0.16.14，预检回来。 */
async function previewTo(dto: UpgradePreviewWire = previewDto(TARGET)) {
  await pick("游戏版本", "1.21.1");
  await answer(TARGET, dto);
}

/** 各组的标题，按出现的次序。 */
function groupTitles(): string[] {
  return [...dialog().querySelectorAll("h4")].map(textOf);
}

/** 某个 Mod 那一行的去留控件。 */
function choiceGroup(name: string): HTMLElement {
  const found = dialog().querySelector<HTMLElement>(`[role="radiogroup"][aria-label="「${name}」的处理方式"]`);
  if (found === null) throw new Error(`「${name}」没有去留控件`);
  return found;
}

function choiceOf(name: string): { options: string[]; checked: string } {
  const group = choiceGroup(name);
  const radios = [...group.querySelectorAll<HTMLElement>('[role="radio"]')];
  const checked = radios.find((r) => r.getAttribute("aria-checked") === "true");
  if (checked === undefined) throw new Error(`「${name}」没有选中项`);
  return { options: radios.map(textOf), checked: textOf(checked) };
}

function choose(name: string, option: string) {
  const radio = [...choiceGroup(name).querySelectorAll<HTMLElement>('[role="radio"]')].find((r) => textOf(r) === option);
  if (radio === undefined) throw new Error(`「${name}」没有「${option}」`);
  click(radio);
}

/** 「在副本上升级」或「在副本上安装」的复选框：标签与说明同属这一个复选框。 */
function cloneCheckbox(): HTMLElement {
  const found = [...dialog().querySelectorAll<HTMLElement>('[role="checkbox"]')].find((box) => textOf(box).startsWith("在副本上"));
  if (found === undefined) throw new Error("没有「在副本上升级」或「在副本上安装」复选框");
  return found;
}

beforeEach(() => {
  MotionGlobalConfig.skipAnimations = true;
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
  instances = [instanceDto(ID, { mc_version: "1.20.1", loaders: [{ kind: "fabric", version: "0.16.10" }], isolated: true, world_count: 2 }), instanceDto("创造")];
  previews = new Map();
  bootOverrides(ipc, { instances, pins: [ID] });
  ipc.overrides.set("list_instances", () => instances);
  ipc.overrides.set("list_manifest", () => MANIFEST);
  ipc.overrides.set("list_loader_versions", (args) =>
    args.loader === "fabric"
      ? [
          { version: "0.17.0-beta.1", stable: false },
          { version: "0.16.14", stable: true },
          { version: "0.16.10", stable: true },
        ]
      : [{ version: "1.0.0", stable: true }],
  );
  ipc.overrides.set("preview_instance_upgrade", (args) => {
    const pending = deferred<UpgradePreviewWire>();
    previews.set(targetKey(args.target as UpgradeTargetArg), pending);
    return pending.promise;
  });
  ipc.overrides.set("clone_instance", () => new Promise(() => undefined));
  ipc.overrides.set("upgrade_instance", () => new Promise(() => undefined));
  ipc.overrides.set("get_upgrade_record", () => null);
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
  ipc.overrides.set("list_instance_content", () => ({ resource_packs: [], shader_packs: [], worlds: [] }));
  ipc.overrides.set("last_crash", () => null);
  ipc.overrides.set("last_launch_log", () => null);
});

afterEach(() => {
  MotionGlobalConfig.skipAnimations = false;
  view?.unmount();
  view = undefined;
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("升级游戏版本：选目标与预检", () => {
  it("游戏版本列正式版并标出当前版本，勾「显示快照」再列快照；加载器默认是当前的，所选版本不支持的禁用", async () => {
    await openPage();
    await openUpgrade();
    expect(dialog().querySelector("h2 + p")?.textContent).toBe("樱花生存 · 当前版本 1.20.1 · Fabric 0.16.10");
    expect(await optionLabels("游戏版本")).toEqual(["1.21.1", "1.20.1（当前）", "1.19.2"]);
    click(dialog().querySelector<HTMLElement>('[role="checkbox"]') as HTMLElement);
    expect(await optionLabels("游戏版本")).toEqual(["24w14a", "1.21.1", "1.20.1（当前）", "1.19.2"]);
    expect(textOf(control("加载器"))).toContain("Fabric");
    await pick("游戏版本", "1.19.2");
    click(control("加载器"));
    const quilt = [...document.querySelectorAll<HTMLElement>('[role="option"]')].find((o) => textOf(o).startsWith("Quilt"));
    if (quilt === undefined) throw new Error("加载器下拉里没有 Quilt");
    expect(quilt.getAttribute("aria-disabled")).toBe("true");
    expect(textOf(quilt)).toContain("不支持所选游戏版本");
    click(control("加载器"));
    // 早于当前版本：提醒降级可能损坏存档
    expect(textOf(dialog())).toContain("降级可能损坏存档。");
  });

  it("选定游戏版本即按推荐的加载器版本预检；Mod 按结论分组，默认去留与标签对，查询失败写原因", async () => {
    await openPage();
    await openUpgrade();
    expect(callsOf(ipc, "preview_instance_upgrade")).toEqual([]);
    await pick("游戏版本", "1.21.1");
    expect(textOf(control("加载器版本"))).toContain("0.16.14（推荐）");
    expect(callsOf(ipc, "preview_instance_upgrade")).toEqual([{ id: ID, target: TARGET }]);
    expect(await reasonOf(button("升级", dialog()))).toBe("正在检查升级");
    await answer(TARGET, previewDto(TARGET));
    expect(textOf(dialog())).not.toContain("降级可能损坏存档。");

    expect(groupTitles()).toEqual(["将更新 · 2", "保持不变 · 1", "未适配 · 1", "无法识别 · 1", "查询失败 · 1"]);
    expect(choiceOf("Sodium")).toEqual({ options: ["更新", "停用", "保留"], checked: "更新" });
    // 已停用的不再给「停用」，照样默认更新；平台没注明支持目标版本的带「未核实」，组下说明它的意思
    expect(choiceOf("Lithium")).toEqual({ options: ["更新", "保留"], checked: "更新" });
    expect(textOf(dialog())).toContain("标有「未核实」的版本未在平台上注明支持目标游戏版本与加载器。");
    expect(choiceOf("Mod Menu")).toEqual({ options: ["停用", "保留"], checked: "保留" });
    expect(choiceOf("Old Mod")).toEqual({ options: ["停用", "保留"], checked: "停用" });
    // 没有标题的写文件名
    expect(choiceOf("local.jar")).toEqual({ options: ["停用", "保留"], checked: "保留" });
    expect(choiceOf("CF Mod")).toEqual({ options: ["停用", "保留"], checked: "保留" });
    const lithium = choiceGroup("Lithium").closest("li");
    if (lithium === null) throw new Error("Lithium 不在列表行里");
    expect(textOf(lithium)).toContain("已停用");
    expect(textOf(lithium)).toContain("未核实");
    expect(textOf(lithium)).toContain("1.0.0 → 0.14.0");
    const failed = choiceGroup("CF Mod").closest("li");
    expect(failed === null ? "" : textOf(failed)).toContain("未配置 CurseForge API Key");
    expect(button("升级", dialog()).getAttribute("aria-disabled")).toBeNull();
  });

  it("mods 里的 OptiFine 换了游戏版本时列在未适配里、默认停用，这一行写明要另装适用于目标版本的 OptiFine", async () => {
    await openPage();
    await openUpgrade();
    await previewTo(previewDto(TARGET, { mods: [optifineMod("OptiFine_1.20.1_HD_U_I6.jar", "OptiFine"), optifineMod("of.jar", null), mod("old.jar", "Old Mod", { kind: "unadapted" })] }));
    expect(groupTitles()).toEqual(["未适配 · 3"]);
    expect(choiceOf("OptiFine")).toEqual({ options: ["停用", "保留"], checked: "停用" });
    expect(choiceOf("of.jar")).toEqual({ options: ["停用", "保留"], checked: "停用" });
    const rowText = (name: string) => {
      const row = choiceGroup(name).closest("li");
      if (row === null) throw new Error(`${name} 不在列表行里`);
      return textOf(row);
    };
    expect(rowText("OptiFine")).toContain("请另行安装适用于 1.21.1 的 OptiFine");
    expect(rowText("OptiFine")).not.toContain("OptiFine_1.20.1_HD_U_I6.jar");
    expect(rowText("of.jar")).toContain("请另行安装适用于 1.21.1 的 OptiFine");
    // 别的未适配照旧写已安装的版本号
    expect(rowText("Old Mod")).toContain("1.0.0");
    expect(rowText("Old Mod")).not.toContain("OptiFine");
    click(cloneCheckbox());
    await elapse();
    click(button("升级", dialog()));
    await flush();
    const upgrade = launcher.state.tasks.find((t) => t.kind === "instance_upgrade");
    if (upgrade === undefined) throw new Error("没有入队升级任务");
    expect(upgrade.spec.args).toMatchObject({ disable: ["OptiFine_1.20.1_HD_U_I6.jar", "of.jar", "old.jar"] });
  });

  it("预检失败：写出原因并给重试，重试再发一次预检；失败期间主按钮禁用", async () => {
    await openPage();
    await openUpgrade();
    await pick("游戏版本", "1.21.1");
    const pending = previews.get(targetKey(TARGET));
    if (pending === undefined) throw new Error("没有发预检");
    pending.reject(new Error("Modrinth 无响应"));
    await flush();
    await elapse();
    expect(textOf(dialog())).toContain("升级检查失败：Modrinth 无响应");
    expect(await reasonOf(button("升级", dialog()))).toBe("升级检查失败。请重试后再升级");
    click(button("重试", dialog()));
    await flush();
    expect(callsOf(ipc, "preview_instance_upgrade")).toHaveLength(2);
  });
});

describe("升级游戏版本：升级方式与禁用原因", () => {
  it("默认在副本上升级：说明原实例不变、给默认的副本名；关掉后说明先备份几个存档再就地升级；资源包说明一直在", async () => {
    await openPage();
    await openUpgrade();
    expect(cloneCheckbox().getAttribute("aria-checked")).toBe("true");
    // 点底栏的「升级」才生效：是复选框，说明属于它的标签；弹窗里没有开关
    expect(textOf(cloneCheckbox())).toBe("在副本上升级先复制此实例，再升级副本。原实例保持不变。");
    expect(dialog().querySelector('[role="switch"]')).toBeNull();
    expect((control("副本名称") as HTMLInputElement).value).toBe("樱花生存 副本");
    expect(textOf(dialog())).toContain("资源包、光影与数据包不随升级更新。");
    click(cloneCheckbox());
    await elapse();
    // 预检还没回来：不知道几个存档
    expect(textOf(dialog())).toContain("将先备份每个存档，再就地升级。");
    expect(() => control("副本名称")).toThrow();
    await previewTo();
    expect(textOf(dialog())).toContain(`将先备份 2 个存档（约 ${formatBytes(300 * 1_048_576)}），再就地升级。`);
    expect(textOf(dialog())).toContain("资源包、光影与数据包不随升级更新。");
    click(cloneCheckbox());
    await elapse();
    expect(textOf(dialog())).not.toContain("再就地升级");
    expect((control("副本名称") as HTMLInputElement).value).toBe("樱花生存 副本");
  });

  it("没选游戏版本时说请选择；被依赖只在就地升级时挡住；副本名重名时说重名", async () => {
    await openPage();
    await openUpgrade();
    expect(await reasonOf(button("升级", dialog()))).toBe("请选择游戏版本");
    await previewTo(previewDto(TARGET, { blockers: [{ kind: "has_dependents", dependents: ["樱花生存 光影版"] }] }));
    expect(button("升级", dialog()).getAttribute("aria-disabled")).toBeNull();
    click(cloneCheckbox());
    expect(await reasonOf(button("升级", dialog()))).toBe("实例「樱花生存 光影版」依赖此实例，无法升级");
    expect(textOf(dialog())).toContain("当前无法升级");
    click(cloneCheckbox());
    await elapse();
    expect(textOf(dialog())).not.toContain("当前无法升级");
    typeInto(control("副本名称") as HTMLInputElement, "创造");
    expect(await reasonOf(button("升级", dialog()))).toBe("已存在同名实例，请使用其他名称");
    expect(textOf(dialog())).toContain("已存在同名实例，请使用其他名称");
  });

  it("复制的拦截项在副本上升级时挡住，原因取第一条", async () => {
    await openPage();
    await openUpgrade();
    await previewTo(previewDto(TARGET, { clone: { id: ID, bytes: 420 * 1_048_576, files: 1830, available_bytes: 0, isolated: true, blockers: [{ kind: "links", paths: ["mods/link"] }] } }));
    expect(await reasonOf(button("升级", dialog()))).toBe("实例文件夹中有符号链接或目录联接，无法复制");
    click(cloneCheckbox());
    expect(button("升级", dialog()).getAttribute("aria-disabled")).toBeNull();
  });

  it("游戏在运行时菜单项禁用，原因放进提示气泡", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, activity: "running" } : i));
    await openPage();
    click(button("更多操作"));
    const item = menuItem(MENU_LABEL);
    expect(item.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(item)).toBe("游戏正在运行，结束后才能升级");
  });
});

describe("升级游戏版本：提交", () => {
  it("在副本上升级：先入队复制、再在副本上入队升级（不备份存档），参数按每个 Mod 的去留；弹窗关上", async () => {
    await openPage();
    await openUpgrade();
    await previewTo();
    choose("Sodium", "保留");
    choose("Mod Menu", "停用");
    click(button("升级", dialog()));
    await flush();
    const clone = launcher.state.tasks.find((t) => t.kind === "instance_clone");
    const upgrade = launcher.state.tasks.find((t) => t.kind === "instance_upgrade");
    if (clone === undefined || upgrade === undefined) throw new Error("没有入队复制与升级两个任务");
    expect(clone.spec.args).toEqual({ id: ID, newName: "樱花生存 副本" });
    expect(upgrade.spec.args).toEqual({
      id: "樱花生存 副本",
      target: TARGET,
      migrations: [{ file_name: "lithium.jar.disabled", mod_version_id: "lithium-new" }],
      disable: ["modmenu.jar", "old.jar"],
      backupWorlds: false,
    });
    await elapse();
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  });

  it("就地升级：只入队一个升级任务，先备份存档；副本名改过也不带", async () => {
    await openPage();
    await openUpgrade();
    typeInto(control("副本名称") as HTMLInputElement, "不会用到");
    click(cloneCheckbox());
    await previewTo();
    click(button("升级", dialog()));
    await flush();
    expect(launcher.state.tasks.filter((t) => t.kind === "instance_clone")).toEqual([]);
    const upgrade = launcher.state.tasks.find((t) => t.kind === "instance_upgrade");
    if (upgrade === undefined) throw new Error("没有入队升级任务");
    expect(upgrade.spec.args).toEqual({
      id: ID,
      target: TARGET,
      migrations: [
        { file_name: "sodium.jar", mod_version_id: "sodium-new" },
        { file_name: "lithium.jar.disabled", mod_version_id: "lithium-new" },
      ],
      disable: ["old.jar"],
      backupWorlds: true,
    });
  });
});

describe("升级游戏版本：不隔离的实例", () => {
  const SHARED = "原版共用";
  const TO_RELEASE: UpgradeTargetArg = { mc_version: "1.21.1", loader: null, loader_version: null };

  function world(name: string): WorldDto {
    return { dir_name: name, level_status: "ok", level_error: null, name, mode: "survival", last_played: NOW - 3_600_000, game_version: "1.20.1", size_bytes: 20 * 1_048_576, modified_at: NOW };
  }

  async function openShared() {
    instances.push(instanceDto(SHARED, { mc_version: "1.20.1", loaders: [], isolated: false, world_count: 2 }));
    ipc.overrides.set("list_instance_content", (args) => ({ resource_packs: [], shader_packs: [], worlds: args.id === SHARED ? [world("家"), world("空岛")] : [] }));
    await openPage();
    act(() => nav.go({ page: "instance", id: SHARED, tab: "overview" }));
    await flush();
    await openUpgrade();
    // 加载器默认是当前的原版
    await pick("游戏版本", "1.21.1");
    await answer(TO_RELEASE, previewDto(TO_RELEASE, { id: SHARED, current: { mc_version: "1.20.1", loader: null, loader_version: null, optifine: null }, isolated: false, worlds: ["家", "空岛"], mods: [], blockers: [{ kind: "not_isolated" }] }));
  }

  it("列出共用的存档、默认全选，不隔离不再挡着；说明不会复制哪些，在副本上升级时说的是副本", async () => {
    await openShared();
    expect(textOf(dialog())).not.toContain("当前无法升级");
    expect(textOf(dialog())).toContain("副本将使用独立的文件夹，不再与其他实例共用存档。请勾选要复制到副本的存档，游戏目录中的原存档保持不变。");
    expect(textOf(dialog())).toContain("游戏设置（键位、视距等）、服务器列表与 OptiFine 设置将一并复制。");
    expect(textOf(dialog())).toContain("共用文件夹里的 Mod、资源包、光影与 config 不会复制。");
    expect(button("升级", dialog()).getAttribute("aria-disabled")).toBeNull();
    click(cloneCheckbox());
    await elapse();
    expect(textOf(dialog())).toContain("升级后，此实例将使用独立的文件夹，不再与其他实例共用存档。请勾选要复制到此实例的存档，游戏目录中的原存档保持不变。");
    // 转隔离时不备份存档
    expect(textOf(dialog())).not.toContain("再就地升级");
  });

  it("在副本上升级：先入队复制，副本的升级带上勾选的存档，不备份", async () => {
    await openShared();
    click(button("选择 空岛", dialog()));
    click(button("升级", dialog()));
    await flush();
    const clone = launcher.state.tasks.find((t) => t.kind === "instance_clone");
    const upgrade = launcher.state.tasks.find((t) => t.kind === "instance_upgrade");
    if (clone === undefined || upgrade === undefined) throw new Error("没有入队复制与升级两个任务");
    expect(clone.spec.args).toEqual({ id: SHARED, newName: "原版共用 副本" });
    expect(upgrade.spec.args).toEqual({ id: "原版共用 副本", target: TO_RELEASE, migrations: [], disable: [], backupWorlds: false, carryWorlds: ["家"] });
  });

  it("就地升级：只入队升级，带上勾选的存档、不另做备份", async () => {
    await openShared();
    click(cloneCheckbox());
    await elapse();
    click(button("升级", dialog()));
    await flush();
    expect(launcher.state.tasks.filter((t) => t.kind === "instance_clone")).toEqual([]);
    const upgrade = launcher.state.tasks.find((t) => t.kind === "instance_upgrade");
    if (upgrade === undefined) throw new Error("没有入队升级任务");
    expect(upgrade.spec.args).toEqual({ id: SHARED, target: TO_RELEASE, migrations: [], disable: [], backupWorlds: false, carryWorlds: ["家", "空岛"] });
  });
});

describe("升级游戏版本：从崩溃页更新加载器", () => {
  const SAME_GAME: UpgradeTargetArg = { mc_version: "1.20.1", loader: "fabric", loader_version: "0.16.14" };
  const REPORT: CrashReportDto = {
    at: NOW - 60_000,
    exit_code: 1,
    session_started_at: NOW - 3 * 60_000,
    log_path: null,
    diagnoses: [
      {
        category: "game_version_mismatch",
        summary: "",
        advice: "",
        detail: "fabric-api",
        matched: "- Mod 'Fabric API' (fabric-api) 0.92.2 requires version 0.16.12 or later of 'Fabric Loader' (fabricloader), but only the wrong version is present: 0.16.10!",
        line: 12,
        context: [],
        source: "session_log",
      },
    ],
    suspects: [],
    java: null,
    max_memory_mb: null,
    warnings: [],
    exit_code_note: null,
    scanned_files: [],
  };

  async function openFromCrash() {
    ipc.overrides.set("last_crash", () => REPORT);
    ipc.overrides.set("memory_advice", () => memoryAdviceDto({ version_id: ID }));
    await openPage();
    act(() => nav.go({ page: "instance", id: ID, tab: "crash" }));
    await flush();
    click(button("更新加载器"));
    await flush();
  }

  it("目标预选为当前游戏版本加推荐的加载器版本，就地升级；确认后入队，崩溃页那一行变完成态", async () => {
    await openFromCrash();
    expect(textOf(control("游戏版本"))).toContain("1.20.1（当前）");
    expect(textOf(control("加载器"))).toContain("Fabric");
    expect(textOf(control("加载器版本"))).toContain("0.16.14（推荐）");
    expect(cloneCheckbox().getAttribute("aria-checked")).toBe("false");

    await answer(SAME_GAME, previewDto(SAME_GAME, { mods: [mod("fabric-api.jar", "Fabric API", { kind: "keep" })] }));
    expect(textOf(dialog())).toContain("将先备份 2 个存档");
    click(button("升级", dialog()));
    await flush();
    const upgrade = launcher.state.tasks.find((t) => t.kind === "instance_upgrade");
    if (upgrade === undefined) throw new Error("没有入队升级任务");
    expect(upgrade.spec.args).toEqual({ id: ID, target: SAME_GAME, migrations: [], disable: [], backupWorlds: true });
    await elapse();
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(textOf(document.body)).toContain("已加入下载队列，升级完成后下次启动生效");
  });

  it("改成在副本上升级：此实例没有变，崩溃页那一行不变完成态", async () => {
    await openFromCrash();
    await answer(SAME_GAME, previewDto(SAME_GAME, { mods: [] }));
    click(cloneCheckbox());
    click(button("升级", dialog()));
    await flush();
    const upgrade = launcher.state.tasks.find((t) => t.kind === "instance_upgrade");
    if (upgrade === undefined) throw new Error("没有入队升级任务");
    expect(upgrade.spec.args).toMatchObject({ target: SAME_GAME, backupWorlds: false });
    await elapse();
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(button("更新加载器")).toBeDefined();
    expect(textOf(document.body)).not.toContain("升级完成后下次启动生效");
  });

  it("Forge 加 OptiFine 的实例：「更新加载器」与头图菜单的「升级游戏版本」一样直接禁用并说明原因，不发预检", async () => {
    instances[0] = instanceDto(ID, { mc_version: "1.20.1", loaders: [{ kind: "forge", version: "47.0.1" }, { kind: "optifine", version: "1.20.1_HD_U_I6" }], isolated: true });
    const [clue] = REPORT.diagnoses;
    ipc.overrides.set("last_crash", () => ({
      ...REPORT,
      diagnoses: [{ ...clue, detail: "create", matched: "\tMod ID: 'forge', Requested by: 'create', Expected range: '[47.1.3,)', Actual version: '47.0.1'" }],
    }));
    ipc.overrides.set("memory_advice", () => memoryAdviceDto({ version_id: ID }));
    await openPage();
    act(() => nav.go({ page: "instance", id: ID, tab: "crash" }));
    await flush();
    const update = button("更新加载器");
    expect(await reasonOf(update)).toBe("已安装 OptiFine，升级只支持 Fabric、Quilt、Forge 与 NeoForge");
    click(update);
    await flush();
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(callsOf(ipc, "preview_instance_upgrade")).toEqual([]);
  });
});

describe("原版实例安装加载器", () => {
  const VANILLA = "原版";
  const TO_FABRIC: UpgradeTargetArg = { mc_version: "1.21.1", loader: "fabric", loader_version: "0.16.14" };

  function world(name: string): WorldDto {
    return { dir_name: name, level_status: "ok", level_error: null, name, mode: "survival", last_played: NOW - 3_600_000, game_version: "1.21.1", size_bytes: 20 * 1_048_576, modified_at: NOW };
  }

  it("不隔离时列出共用的存档、默认全选；选好加载器后入队就地升级，带上勾选的存档、不另做备份", async () => {
    instances.push(instanceDto(VANILLA, { mc_version: "1.21.1", loaders: [], isolated: false, world_count: 2 }));
    ipc.overrides.set("list_instance_content", (args) => ({ resource_packs: [], shader_packs: [], worlds: args.id === VANILLA ? [world("家"), world("空岛")] : [] }));
    await openPage();
    act(() => nav.go({ page: "instance", id: VANILLA, tab: "mods" }));
    await flush();
    click(button("安装加载器"));
    await flush();
    await elapse();
    expect(dialog().querySelector("h2 + p")?.textContent).toBe("原版 · 游戏版本 1.21.1");
    expect(await reasonOf(button("安装", dialog()))).toBe("请选择加载器");
    await pick("加载器", "Fabric");
    expect(textOf(control("加载器版本"))).toContain("0.16.14（推荐）");
    await answer(TO_FABRIC, previewDto(TO_FABRIC, { id: VANILLA, current: { mc_version: "1.21.1", loader: null, loader_version: null, optifine: null }, isolated: false, mods: [], blockers: [{ kind: "not_isolated" }] }));
    expect(textOf(dialog())).toContain("游戏设置（键位、视距等）、服务器列表与 OptiFine 设置将一并复制。");
    expect(textOf(dialog())).toContain("共用文件夹里的 Mod、资源包、光影与 config 不会复制。");
    // 改成在副本上安装时，转隔离的是副本
    click(cloneCheckbox());
    await elapse();
    expect(textOf(dialog())).toContain("副本将使用独立的文件夹，不再与其他实例共用存档。");
    click(cloneCheckbox());
    await elapse();
    expect(textOf(dialog())).toContain("安装加载器后，此实例将使用独立的文件夹");
    click(button("选择 空岛", dialog()));
    click(button("安装", dialog()));
    await flush();
    const upgrade = launcher.state.tasks.find((t) => t.kind === "instance_upgrade");
    if (upgrade === undefined) throw new Error("没有入队升级任务");
    expect(upgrade.spec.args).toEqual({ id: VANILLA, target: TO_FABRIC, migrations: [], disable: [], backupWorlds: false, carryWorlds: ["家"], addLoader: true });
    await elapse();
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  });

  it("拦截原因按安装加载器说，不写升级", async () => {
    instances.push(instanceDto(VANILLA, { mc_version: "1.21.1", loaders: [], isolated: true }));
    await openPage();
    act(() => nav.go({ page: "instance", id: VANILLA, tab: "mods" }));
    await flush();
    click(button("安装加载器"));
    await flush();
    await elapse();
    await pick("加载器", "Fabric");
    await answer(TO_FABRIC, previewDto(TO_FABRIC, { id: VANILLA, current: { mc_version: "1.21.1", loader: null, loader_version: null, optifine: null }, mods: [], blockers: [{ kind: "has_dependents", dependents: ["甲"] }] }));
    expect(textOf(dialog())).toContain("实例「甲」依赖此实例，无法安装加载器");
    expect(await reasonOf(button("安装", dialog()))).toBe("实例「甲」依赖此实例，无法安装加载器");
  });

  it("被其他实例依赖时改为在副本上安装：不再拦着，先入队复制、再为副本安装，弹窗关上", async () => {
    instances.push(instanceDto(VANILLA, { mc_version: "1.21.1", loaders: [], isolated: true }));
    await openPage();
    act(() => nav.go({ page: "instance", id: VANILLA, tab: "mods" }));
    await flush();
    click(button("安装加载器"));
    await flush();
    await elapse();
    expect(cloneCheckbox().getAttribute("aria-checked")).toBe("false");
    expect(textOf(cloneCheckbox())).toBe("在副本上安装先复制此实例，再为副本安装加载器。原实例保持不变。");
    expect(dialog().querySelector('[role="switch"]')).toBeNull();
    await pick("加载器", "Fabric");
    await answer(TO_FABRIC, previewDto(TO_FABRIC, { id: VANILLA, current: { mc_version: "1.21.1", loader: null, loader_version: null, optifine: null }, mods: [], blockers: [{ kind: "has_dependents", dependents: ["甲"] }] }));
    click(cloneCheckbox());
    await elapse();
    expect(textOf(dialog())).not.toContain("当前无法安装加载器");
    expect((control("副本名称") as HTMLInputElement).value).toBe("原版 副本");
    typeInto(control("副本名称") as HTMLInputElement, "创造");
    expect(await reasonOf(button("安装", dialog()))).toBe("已存在同名实例，请使用其他名称");
    typeInto(control("副本名称") as HTMLInputElement, "原版 Fabric");
    click(button("安装", dialog()));
    await flush();
    const clone = launcher.state.tasks.find((t) => t.kind === "instance_clone");
    const upgrade = launcher.state.tasks.find((t) => t.kind === "instance_upgrade");
    if (clone === undefined || upgrade === undefined) throw new Error("没有入队复制与安装两个任务");
    expect(clone.spec.args).toEqual({ id: VANILLA, newName: "原版 Fabric" });
    expect(upgrade.spec.args).toEqual({ id: "原版 Fabric", target: TO_FABRIC, migrations: [], disable: [], backupWorlds: false, addLoader: true });
    await elapse();
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  });

  it("入队后任务行与头图标签都按安装加载器说", async () => {
    instances.push(instanceDto(VANILLA, { mc_version: "1.21.1", loaders: [], isolated: true }));
    ipc.overrides.set("upgrade_instance", () => new Promise(() => undefined));
    await openPage();
    act(() => nav.go({ page: "instance", id: VANILLA, tab: "mods" }));
    await flush();
    click(button("安装加载器"));
    await flush();
    await elapse();
    await pick("加载器", "Fabric");
    await answer(TO_FABRIC, previewDto(TO_FABRIC, { id: VANILLA, current: { mc_version: "1.21.1", loader: null, loader_version: null, optifine: null }, mods: [] }));
    click(button("安装", dialog()));
    await flush();
    await elapse();
    expect(launcher.state.tasks.map((t) => [t.title, t.detail])).toEqual([["为「原版」安装 Fabric", "1.21.1 · Fabric 0.16.14"]]);
    expect(textOf(document.body)).toContain("安装加载器中 0%");
    expect(textOf(document.body)).not.toContain("升级中");
  });

  it("单独装着 OptiFine 的实例：概览与 Mod 页的说明换成已安装 OptiFine，安装加载器与升级游戏版本的入口直接禁用，不发预检", async () => {
    const OPTIFINE = "光影";
    instances.push(instanceDto(OPTIFINE, { mc_version: "1.21.1", loaders: [{ kind: "optifine", version: "1.21.1_HD_U_J1" }], isolated: true }));
    await openPage();
    act(() => nav.go({ page: "instance", id: OPTIFINE, tab: "overview" }));
    await flush();
    expect(textOf(document.body)).toContain("此实例已安装 OptiFine，无法再安装其他加载器。如需安装 Sodium、JEI 等 Mod，请新建带加载器的实例。");
    expect(textOf(document.body)).not.toContain("原版实例不加载 Mod");
    expect(await reasonOf(button("安装加载器"))).toBe("已安装 OptiFine，无法再安装其他加载器");
    click(button("更多操作"));
    const item = menuItem(MENU_LABEL);
    expect(item.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(item)).toBe("已安装 OptiFine，升级只支持 Fabric、Quilt、Forge 与 NeoForge");
    act(() => nav.go({ page: "instance", id: OPTIFINE, tab: "mods" }));
    await flush();
    expect(textOf(document.body)).toContain("此实例无法安装加载器");
    expect(textOf(document.body)).toContain("「光影」已安装 OptiFine，无法再安装其他加载器。如需使用 Mod，请新建带加载器的实例。");
    expect(textOf(document.body)).not.toContain("未安装加载器");
    const add = button("安装加载器");
    expect(await reasonOf(add)).toBe("已安装 OptiFine，无法再安装其他加载器");
    click(add);
    await flush();
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(callsOf(ipc, "preview_instance_upgrade")).toEqual([]);
  });
});
