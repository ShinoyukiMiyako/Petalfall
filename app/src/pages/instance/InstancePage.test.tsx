// @vitest-environment jsdom
// @module-tag heavy-page
import { act, type ReactNode } from "react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { ICON_PATHS } from "../../art/icon-paths";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import type { CrashReportDto, LaunchLogDto } from "../../ipc/diagnostics";
import { IpcError } from "../../ipc/errors";
import type { HistoryEvent } from "../../ipc/history";
import type { WorldDataPacksDto } from "../../ipc/data-packs";
import { loadNameCharset, type InstallResultDto, type InstanceContentDto, type InstanceDto, type InstanceSettingsDto, type LaunchHooksDto, type RepairResultDto, type TemplateInfoDto, type WorldBackupDto, type WorldBackupListDto } from "../../ipc/instances";
import type { JavaInstallationDto } from "../../ipc/java";
import { GAME_EXIT_EVENT } from "../../ipc/launch";
import type { InstalledMod, ModUpdatesDto, UpdateCandidate } from "../../ipc/mods";
import type { PackGateVerdictDto } from "../../ipc/pack-gate";
import type { MemoryAdviceDto } from "../../ipc/system";
import { APP_NAME } from "../../lib/app-info";
import { COMPLETION_HOLD_S, SPEED_REFRESH_MS } from "../../lib/progress-display";
import { OverlayRoot } from "../../shell/overlay";
import { pickFile, pickFiles, pickSaveFile } from "../../shell/platform";
import { MOCK_DOWNLOADS_DIR, reset as resetModpackMock, seedMockDownloads } from "../../ipc/mock/handlers/modpack";
import { PickFolderProvider } from "../discover/platform";
import { ShellProvider, useNav, type NavApi } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider, useLauncher, useLauncherSelector, type LauncherApi } from "../../state/launcher";
import type { PlaceRequest } from "../../domain/local-files";
import { routeKey, type InstanceTab } from "../../state/route";
import { sessionOf } from "../../state/selectors";
import { fakeAnimate, focusByKeyboard, keydown, render, stepFrames, stubMatchMedia, stubResizeObserver, type Rendered, type ResizeObserverStub, type StubAnimation } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { emulateFocusFixup } from "../../test/focus-fixup";
import { CORE_EVENT } from "../../ipc/tasks";
import { bootOverrides, callsOf, configDto, deferred, emit, instanceDto, memoryAdviceDto, resetRecorder, settle, unreadableJson, type Deferred } from "../../test/launcher";
import { invalidate, resources } from "../../state/resource";
import { RemoteImageProvider } from "../../ui/remote-image";
import type { ModpackSyncOutcomeDto } from "../../ipc/modpack-sync";
import { modpackSyncOutcomeDto } from "../../test/modpack-update";
import { INSTANCE_NAME_UNREADABLE } from "../../copy/flows";
import { INSTALL_STAGE_COPY } from "../../copy/install-stage";
import { HERO_COPY } from "./copy";
import InstancePage from "./index";
import { InstallStageTab } from "./InstallStage";
import { creationRef, creationRefEqual, installStage } from "./model";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));
// 让位挂到了哪些容器上、走哪条弹簧：jsdom 不做布局，让位本身在这里测不了，只核对它挂对了地方；挂载照常交给真实现，
// 当场补跑的 sync 也原样交出
const reflowed = vi.hoisted(() => new Map<Element, string>());
vi.mock("../../lib/reflow", async (orig) => {
  const mod = await orig<typeof import("../../lib/reflow")>();
  const { useMemo } = await import("react");
  return {
    ...mod,
    useReflow: <T extends HTMLElement>(spring: Parameters<typeof mod.useReflow>[0] = "settle") => {
      const real = mod.useReflow<T>(spring);
      return useMemo(
        () =>
          Object.assign(
            (el: T | null) => {
              if (el !== null) reflowed.set(el, spring);
              return real(el);
            },
            { sync: real.sync },
          ),
        [real, spring],
      );
    },
  };
});
// 系统保存、选择文件对话框的替身：各用例按需改写返回值
vi.mock("../../shell/platform", async (orig) => {
  const actual = await orig<typeof import("../../shell/platform")>();
  return { ...actual, pickSaveFile: vi.fn(actual.pickSaveFile), pickFile: vi.fn(actual.pickFile), pickFiles: vi.fn(actual.pickFiles) };
});
// 按可访问名称数进度条的渲染次数：计数外壳直接调用原组件函数，父级带来的重渲染都记在它上面。进度条的平滑走动画值，不自己重渲染
const barRenders = vi.hoisted(() => new Map<string, number>());
vi.mock("../../ui/ProgressBar", async (orig) => {
  const mod = await orig<typeof import("../../ui/ProgressBar")>();
  return {
    ...mod,
    ProgressBar: (props: Parameters<typeof mod.ProgressBar>[0]) => {
      if (props.label !== undefined) {
        const seen = barRenders.get(props.label);
        barRenders.set(props.label, seen === undefined ? 1 : seen + 1);
      }
      return mod.ProgressBar(props);
    },
  };
});

const ID = "樱花生存";
const DAY = 24 * 3600 * 1000;
const NOW = new Date(2026, 9, 31, 12, 0, 0).getTime();

let view: Rendered | undefined;
let nav: NavApi;
let launcher: LauncherApi;
let sizes: ResizeObserverStub;
let instances: InstanceDto[];
let settings: InstanceSettingsDto;
let mods: InstalledMod[];
let updates: UpdateCandidate[];
let crash: CrashReportDto | null;
let history: HistoryEvent[];
let template: TemplateInfoDto;

const NO_TEMPLATE: TemplateInfoDto = { present: false, files: [], source_instance: null, saved_at: null, enabled: true };

function Probe() {
  nav = useNav();
  launcher = useLauncher();
  return null;
}

/** 与外壳的装法一致：页面按路由键挂载，路由来自外壳的导航。 */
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
            <PickFolderProvider value={() => Promise.resolve(MOCK_DOWNLOADS_DIR)}>
              {children}
              <OverlayRoot />
            </PickFolderProvider>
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

async function open(tab: InstanceTab, id = ID) {
  view = render(
    <Providers>
      <Probe />
      <Routed />
    </Providers>,
  );
  await flush();
  act(() => nav.go({ page: "instance", id, tab }));
  await flush();
}

/** 元素节点的 textContent 只会是字符串；拿到 null 说明选错了节点，直接报错。 */
function textOf(node: Node): string {
  const t = node.textContent;
  if (t === null) throw new Error("节点没有文本内容");
  return t;
}

const text = () => textOf(document.body);

const nameOf = (el: Element): string => {
  const label = el.getAttribute("aria-label");
  return label === null ? textOf(el) : label;
};

function byRole(role: string, name: string | RegExp): HTMLElement {
  const all = [...document.querySelectorAll<HTMLElement>(`[role="${role}"]`)];
  const found = all.find((el) => {
    const label = nameOf(el);
    return typeof name === "string" ? label === name : name.test(label);
  });
  if (found === undefined) throw new Error(`找不到 role=${role} 名为 ${String(name)} 的元素`);
  return found;
}

function button(name: string | RegExp, root: ParentNode = document): HTMLButtonElement {
  const all = [...root.querySelectorAll<HTMLButtonElement>("button")];
  const found = all.find((b) => {
    const label = nameOf(b);
    // 文案槽（LabelSlot）里叠着全部候选，文字内容是几条拼起来的，看得见的只有标着 data-current 的那条
    return typeof name === "string" ? label === name || b.textContent === name || b.querySelector("[data-current]")?.textContent === name : name.test(label);
  });
  if (found === undefined) throw new Error(`找不到按钮 ${String(name)}`);
  return found;
}

function dialog(): HTMLElement {
  const el = document.querySelector<HTMLElement>('[role="dialog"]');
  if (el === null) throw new Error("没有打开的对话框");
  return el;
}

function click(el: HTMLElement) {
  act(() => el.click());
}

function typeInto(el: HTMLInputElement | HTMLTextAreaElement, value: string) {
  const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  const descriptor = Object.getOwnPropertyDescriptor(proto, "value");
  if (descriptor === undefined || descriptor.set === undefined) throw new Error("取不到 value 的 setter");
  const setter = descriptor.set;
  act(() => {
    setter.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

function toastTitles(): string[] {
  return launcher.state.toasts.map((t) => t.title);
}

function modDto(fileName: string, name: string, over: Partial<InstalledMod> = {}): InstalledMod {
  return {
    path: `D:/Games/.minecraft/versions/${ID}/mods/${fileName}`,
    file_name: fileName,
    enabled: !fileName.endsWith(".disabled"),
    size: 1258291,
    modified_ms: 1,
    metadata: {
      mod_id: name.toLowerCase().replace(/\s+/g, "_"),
      name,
      version: "0.6.0",
      description: `${name} 的简介`,
      authors: ["Someone"],
      depends: [],
      minecraft_version: null,
      icon: null,
      loader: "fabric",
      format: "fabric",
    },
    icon_url: null,
    source: null,
    ...over,
  };
}

function java(path: string, major: number, over: Partial<JavaInstallationDto> = {}): JavaInstallationDto {
  return { path, version: { major, minor: 0, security: 5, patch: 0, build: 0, raw: `${major}.0.5` }, is_64bit: true, vendor: "Microsoft", source: "registry", missing_files: [], ...over };
}

function contentDto(): InstanceContentDto {
  return {
    resource_packs: [{ file_name: "Faithful.zip", is_dir: false, size_bytes: 10, modified_at: null, load_order: 1 }],
    shader_packs: [{ file_name: "Complementary.zip", is_dir: false, size_bytes: 10, modified_at: null, active: true }],
    worlds: [
      { dir_name: "w1", level_status: "ok", level_error: null, name: "旧世界", mode: "creative", last_played: NOW - 10 * DAY, game_version: null, size_bytes: 1024 * 1024, modified_at: null },
      { dir_name: "w2", level_status: "ok", level_error: null, name: "新世界", mode: "hardcore", last_played: NOW - 60_000, game_version: null, size_bytes: 2 * 1024 * 1024, modified_at: null },
    ],
  };
}

// 没改写的命令落到假后端，它第一次用到时才动态引入，这是真实的异步，假定时器推不动：
// 不先引入好，用例过不过就取决于前面有没有别的用例跑过
beforeAll(async () => {
  await import("../../ipc/mock");
});

/** 后端查的是检查那一刻 mods 目录里的文件：查过的照此刻的列表给（启用态文件名），可更新的是 found。 */
function checkResult(found: UpdateCandidate[]): ModUpdatesDto {
  return { checked: [...new Set(mods.map((m) => m.file_name.replace(/\.disabled$/, "")))].sort(), candidates: found };
}

beforeEach(() => {
  vi.useFakeTimers({ now: NOW });
  resetRecorder(ipc);
  vi.mocked(pickSaveFile).mockReset();
  vi.mocked(pickSaveFile).mockRejectedValue(new Error("这个用例不该弹保存对话框"));
  stubMatchMedia(false);
  sizes = stubResizeObserver();
  stubCanvas();
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  instances = [
    instanceDto(ID, { loaders: [{ kind: "fabric", version: "0.16.10" }], mod_count: 2, playtime_min: 130, last_played_at: NOW - 2 * DAY, created_at: NOW - 30 * DAY }),
    instanceDto("创造", {}),
  ];
  settings = {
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
  };
  mods = [
    modDto("sodium.jar", "Sodium", { source: { platform: "modrinth", project_id: "AANobbMI", version_id: "v1", version_number: "0.6.0", title: "Sodium", dependency_of: null, installed_at: 1_780_000_000, update_hold: null } }),
    modDto("fabric-api.jar", "Fabric API", {
      source: { platform: "modrinth", project_id: "P7dR8mSH", version_id: "v2", version_number: "0.100", title: "Fabric API", dependency_of: "AANobbMI", installed_at: 1_780_000_000, update_hold: null },
    }),
  ];
  updates = [];
  crash = null;
  history = [];
  template = NO_TEMPLATE;
  bootOverrides(ipc, { instances, config: configDto({ memory: { max_mb: 4096, min_mb: null, auto: false } }) });
  ipc.overrides.set("list_instances", () => instances);
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("get_instance_settings", () => settings);
  ipc.overrides.set("set_instance_settings", (args) => {
    settings = args.settings as InstanceSettingsDto;
    return settings;
  });
  ipc.overrides.set("list_mods", () => mods);
  ipc.overrides.set("check_updates", () => checkResult(updates));
  ipc.overrides.set("list_instance_content", () => contentDto());
  ipc.overrides.set("detect_java", () => [java("C:/Java/jdk-21/bin/java.exe", 21), java("C:/Java/jdk-17/bin/java.exe", 17)]);
  ipc.overrides.set("memory_advice", () => memoryAdviceDto({ version_id: ID }));
  ipc.overrides.set("last_crash", () => crash);
  ipc.overrides.set("last_launch_log", () => null);
  ipc.overrides.set("list_history", () => history);
  ipc.overrides.set("rollback_checks", () =>
    history.map((e) => ({ event_id: e.id, can_rollback: e.kind === "update", reason: e.kind === "update" ? null : { kind: e.kind } })),
  );
  ipc.overrides.set("rollback", () => null);
  // 没有升级过：头图菜单不给「回滚升级」
  ipc.overrides.set("get_upgrade_record", () => null);
  // 没有被应用过别的实例的游戏设置：头图菜单不给「恢复应用前的游戏设置」
  ipc.overrides.set("game_settings_backup", () => null);
  ipc.overrides.set("template_info", () => template);
  ipc.overrides.set("save_instance_as_template", (args) => {
    template = { present: true, files: [{ name: "options.txt", size: 2048 }], source_instance: String(args.id), saved_at: Date.now(), enabled: true };
    return template;
  });
  ipc.overrides.set("clear_template", () => {
    template = NO_TEMPLATE;
    return template;
  });
  ipc.overrides.set("open_folder", () => null);
  ipc.overrides.set("set_sidebar_pins", (args) => args.pins);
  ipc.overrides.set("set_mod_enabled", (args) => `${String(args.fileName)}.disabled`);
  ipc.overrides.set("remove_mod", () => null);
  ipc.overrides.set("preview_instance_deletion", () => ({
    id: ID,
    worlds: contentDto().worlds,
    size_bytes: 3 * 1024 * 1024,
    file_count: 10,
    dependents: [],
    activity: null,
  }));
  ipc.overrides.set("delete_instance", () => {
    instances = instances.filter((i) => i.id !== ID);
    return { existed: true };
  });
  ipc.overrides.set("rename_instance", (args) => {
    const newName = String(args.newName);
    instances = instances.map((i) => (i.id === args.id ? { ...i, id: newName } : i));
    return { id: newName };
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("实例详情：头图与标签", () => {
  it("头图用实例摘要画出名称、眉题与版本标签；Mod 标签带可更新数", async () => {
    updates = [
      {
        file_name: "sodium.jar",
        title: "Sodium",
        current_version_id: "v1",
        current_version_number: "0.6.0",
        latest: {
          version_id: "v9",
          project_id: "AANobbMI",
          platform: "modrinth",
          name: "0.7.0",
          version_number: "0.7.0",
          release_channel: "release",
          game_versions: [],
          loaders: [],
          file_name: "sodium-0.7.jar",
          file_size: null,
          sha1: null,
          download_url: null,
          date_published: "",
          dependencies: [],
        },
      },
    ];
    await open("overview");
    expect(document.querySelector("h1")?.textContent).toBe(ID);
    expect(text()).toContain("自建 Mod 实例 · 已游玩 2 小时 10 分钟");
    expect(byRole("tab", /^Mod/).textContent).toBe("Mod1 更新");
    expect(text()).toContain("1 个有更新");
  });

  it("头图底纹的花瓣全部落在让开左侧文字区的区间里：viewBox 宽 320 里的 [176, 232)", async () => {
    await open("overview");
    const scope = document.querySelector("h1")?.closest("section");
    if (!scope) throw new Error("没有头图");
    const petals = [...scope.querySelectorAll<SVGElement>("[data-lane] svg[data-glyph]")].map((p) => Number(p.style.getPropertyValue("--px")));
    expect(petals).toHaveLength(4);
    expect(Math.min(...petals)).toBeGreaterThanOrEqual(176);
    // 这个实例不让开时有一片落在 298
    expect(Math.max(...petals)).toBeLessThan(232);
  });

  it("更新数晚到：Mod 标签原先没有徽标时只由标签条的徽标外壳弹出，里层不再叠一层缩放；原先挂着计数时换上来的「N 更新」由里层弹出", async () => {
    const sodiumUpdate = (): UpdateCandidate => ({
      file_name: "sodium.jar",
      title: "Sodium",
      current_version_id: "v1",
      current_version_number: "0.6.0",
      latest: {
        version_id: "v9",
        project_id: "AANobbMI",
        platform: "modrinth",
        name: "0.7.0",
        version_number: "0.7.0",
        release_channel: "release",
        game_versions: [],
        loaders: [],
        file_name: "sodium-0.7.jar",
        file_size: null,
        sha1: null,
        download_url: null,
        date_published: "",
        dependencies: [],
      },
    });
    /** 「N 更新」那一层挂载时的起点：弹出的从透明起，不弹的一挂上就是终态。 */
    const chipOpacity = async (modCount: number | null) => {
      const pending = deferred<ModUpdatesDto>();
      ipc.overrides.set("check_updates", () => pending.promise);
      instances = instances.map((i) => (i.id === ID ? { ...i, mod_count: modCount } : i));
      resetRecorderKeepOverrides();
      await open("overview");
      expect(byRole("tab", /^Mod/).textContent).toBe(modCount === null ? "Mod" : `Mod${modCount}`);
      await act(async () => {
        pending.resolve(checkResult([sodiumUpdate()]));
        await settle(20);
      });
      expect(byRole("tab", /^Mod/).textContent).toBe("Mod1 更新");
      const chip = byRole("tab", /^Mod/).querySelector<HTMLElement>('[class*="_tabBadge_"]');
      if (chip === null) throw new Error("Mod 标签上没有「N 更新」");
      const opacity = chip.style.opacity;
      view?.unmount();
      view = undefined;
      return opacity;
    };
    expect(await chipOpacity(null)).not.toBe("0");
    expect(await chipOpacity(2)).toBe("0");
  });

  it("整合包实例：眉题写来源平台，信息标签与实例信息写整合包名与版本", async () => {
    instances = instances.map((i) =>
      i.id === ID ? { ...i, modpack: { platform: "modrinth", project_id: "rlc", version_id: "v1", name: "RLCraft", version: "2.9.3" } } : i,
    );
    await open("overview");
    expect(text()).toContain("整合包 · Modrinth · 已游玩 2 小时 10 分钟");
    const chips = document.querySelector("h1")?.parentElement?.textContent;
    expect(chips).toContain("RLCraft 2.9.3");
    expect(text()).toContain("整合包RLCraft 2.9.3");
  });

  it("从本地文件导入的整合包眉题写本地文件；自建实例的整合包一栏写无", async () => {
    instances = instances.map((i) =>
      i.id === ID ? { ...i, modpack: { platform: null, project_id: null, version_id: null, name: "空岛生存", version: null } } : i,
    );
    await open("overview");
    expect(text()).toContain("整合包 · 本地文件");
    view?.unmount();
    instances = instances.map((i) => (i.id === ID ? { ...i, modpack: null } : i));
    resetRecorderKeepOverrides();
    await open("overview");
    expect(text()).toContain("整合包无（自行组装）");
    view?.unmount();
    instances = instances.map((i) => (i.id === ID ? { ...i, modpack: null, modpack_error: { kind: "json", path: "modpack.json", error: "EOF" } } : i));
    resetRecorderKeepOverrides();
    await open("overview");
    expect(text()).toContain("整合包无法解析 modpack.json：EOF");
  });

  it("游玩记录读不出：眉题、累计游玩与上次游玩都写读不到，原因写在四格下面，不写 0 分钟与从未", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, playtime_min: null, last_played_at: null, play_error: { kind: "play_records", path: "playtime.json", error: "EOF" } } : i));
    await open("overview");
    expect(document.querySelector("h1")?.parentElement?.textContent).toContain("自建 Mod 实例 · 无法读取游玩时长");
    expect(byRole("group", "累计游玩 无法读取").textContent).toBe("累计游玩无法读取");
    expect(byRole("group", "上次游玩 无法读取").textContent).toBe("上次游玩无法读取");
    expect(text()).toContain("无法读取游玩记录：游玩记录无法解析：playtime.json：EOF");
    expect(text()).not.toContain("尚未游玩");
    expect(text()).not.toContain("启动一次后即开始记录");
    expect(text()).not.toContain("0分钟");
  });

  it("没玩过的实例仍写 0 分钟与从未，没有读不到的提示", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, playtime_min: 0, last_played_at: null } : i));
    await open("overview");
    expect(byRole("group", "累计游玩 0 分钟，尚未游玩").textContent).toContain("0分钟");
    expect(byRole("group", "上次游玩 从未，启动一次后即开始记录").textContent).toContain("从未");
    expect(text()).not.toContain("无法读取");
    expect(text()).not.toContain("读不出来");
  });

  it("玩过但创建时间无法读取：不写还没开始玩，也不写平均每周", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, playtime_min: 125, created_at: null } : i));
    await open("overview");
    expect(byRole("group", "累计游玩 2 小时 5 分").textContent).toBe("累计游玩2小时 5 分");
    expect(text()).not.toContain("尚未游玩");
    expect(text()).not.toContain("平均每周");
  });

  it("实例目录读不出：Mod 数写读不出来，原因写在四格下面；与游玩记录同时坏时一条提示里各占一行", async () => {
    instances = instances.map((i) =>
      i.id === ID ? { ...i, mod_count: null, world_count: null, isolated: null, dir_error: { kind: "io", path: "mods", error: "拒绝访问" }, playtime_min: null, last_played_at: null, play_error: { kind: "play_records", path: "playtime.json", error: "EOF" } } : i,
    );
    ipc.overrides.set("list_mods", () => {
      throw new IpcError("io", "mods 读不出来");
    });
    await open("overview");
    expect(text()).toContain("无法读取 Mod 数量");
    const lines = [...document.querySelectorAll<HTMLElement>("[class*=statsNotice] div div")].map((line) => line.textContent);
    expect(lines).toEqual(["无法读取游玩记录：游玩记录无法解析：playtime.json：EOF", "无法读取实例目录：文件 IO 失败: mods：拒绝访问"]);
  });

  it("玩过但累计不足一分钟：累计格不写还没开始玩，从没启动过才写", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, playtime_min: 0, last_played_at: NOW - 1000 } : i));
    await open("overview");
    expect(text()).toContain("1 秒前");
    expect(text()).toContain("已游玩，不足 1 分钟");
    expect(text()).not.toContain("尚未游玩");
    view?.unmount();
    instances = instances.map((i) => (i.id === ID ? { ...i, playtime_min: 0, last_played_at: null } : i));
    resetRecorderKeepOverrides();
    await open("overview");
    expect(text()).toContain("尚未游玩");
  });

  it("页面开着时游戏退出：上次游玩跟着真实时间走，不停在 1 秒前等 30 秒一跳的时钟", async () => {
    const lastPlayed = () => byRole("group", /^上次游玩/).getAttribute("aria-label");
    const pass = (ms: number) =>
      act(async () => {
        await vi.advanceTimersByTimeAsync(ms);
      });
    await open("overview");
    expect(lastPlayed()).toContain("2 天前");

    await pass(10_000);
    const exitedAt = Date.now();
    instances = instances.map((i) => (i.id === ID ? { ...i, last_played_at: exitedAt } : i));
    // 这一局不是在这个渲染进程里启动的：没有对应的会话，退出照样让实例列表重读
    act(() => emit(GAME_EXIT_EVENT, { session_id: "launch-elsewhere", version_id: ID, exit_code: 0, crashed: false, killed: false, duration_ms: 3 * 60_000 }));
    await flush();
    expect(lastPlayed()).toContain("1 秒前");

    await pass(5_000);
    expect(lastPlayed()).toContain("5 秒前");
    await pass(14_000);
    expect(lastPlayed()).toContain("19 秒前");
    await pass(41_000);
    expect(lastPlayed()).toContain("1 分钟前");
  });

  it("切标签用 replace：路由换成新标签，面板随之切换", async () => {
    await open("overview");
    click(byRole("tab", "设置"));
    await flush();
    expect(nav.route).toEqual({ page: "instance", id: ID, tab: "settings" });
    expect(nav.canBack).toBe(true);
    act(() => nav.back());
    expect(nav.route).toEqual({ page: "home" });
  });

  it("F2 就地改名：重名时报错并禁止保存，回车提交新名字", async () => {
    await open("overview");
    const scope = document.querySelector("h1")?.closest("section");
    if (!scope) throw new Error("没有头图");
    keydown(scope, "F2");
    const input = document.querySelector<HTMLInputElement>('input[aria-label="实例名称"]');
    if (input === null) throw new Error("F2 没有进入改名");
    expect(input.maxLength).toBe(32);
    typeInto(input, "创造");
    expect(text()).toContain("已存在同名实例，请使用其他名称");
    expect(button("保存名称").disabled).toBe(true);
    typeInto(input, "  樱花生存二周目 ");
    keydown(input, "Enter");
    await flush();
    expect(callsOf(ipc, "rename_instance")).toEqual([{ id: ID, newName: "樱花生存二周目" }]);
    expect(toastTitles()).toContain("已重命名为「樱花生存二周目」");
  });

  it("点「保存名称」后改名进行中：按钮保持可聚焦，焦点留在它上面，再按不重复提交", async () => {
    onTestFinished(emulateFocusFixup());
    const pending = deferred<{ id: string }>();
    ipc.overrides.set("rename_instance", () => pending.promise);
    await open("overview");
    const scope = document.querySelector("h1")?.closest("section");
    if (!scope) throw new Error("没有头图");
    keydown(scope, "F2");
    const input = document.querySelector<HTMLInputElement>('input[aria-label="实例名称"]');
    if (input === null) throw new Error("F2 没有进入改名");
    typeInto(input, "樱花生存二周目");
    const save = button("保存名称");
    act(() => save.focus());
    act(() => {
      save.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
    });
    await flush();
    expect(callsOf(ipc, "rename_instance")).toHaveLength(1);
    expect(button("保存名称")).toBe(save);
    expect(save.getAttribute("aria-disabled")).toBe("true");
    expect(document.activeElement).toBe(save);
    act(() => {
      save.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
    });
    await flush();
    expect(callsOf(ipc, "rename_instance")).toHaveLength(1);
  });

  it("改名进行中名字变成不合法、改名随后失败：保存按钮仍是可聚焦的禁用，焦点不丢回 body", async () => {
    onTestFinished(emulateFocusFixup());
    const pending = deferred<{ id: string }>();
    ipc.overrides.set("rename_instance", () => pending.promise);
    await open("overview");
    const scope = document.querySelector("h1")?.closest("section");
    if (!scope) throw new Error("没有头图");
    keydown(scope, "F2");
    const input = document.querySelector<HTMLInputElement>('input[aria-label="实例名称"]');
    if (input === null) throw new Error("F2 没有进入改名");
    typeInto(input, "樱花生存二周目");
    const save = button("保存名称");
    act(() => save.focus());
    act(() => {
      save.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
    });
    await flush();
    typeInto(input, "创造");
    expect(text()).toContain("已存在同名实例，请使用其他名称");

    pending.reject(new IpcError("io", "改名失败"));
    await flush();

    expect(button("保存名称")).toBe(save);
    expect(save.disabled).toBe(false);
    expect(save.getAttribute("aria-disabled")).toBe("true");
    expect(document.activeElement).toBe(save);
    act(() => {
      save.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
    });
    await flush();
    expect(callsOf(ipc, "rename_instance")).toHaveLength(1);
  });
});

describe("实例详情：后端正在改动实例", () => {
  const reason = (what: string) => `正在改动此实例的 Mod、资源或设置，完成后才能${what}`;

  it.each([
    ["compact", 1024, ["重命名", "固定到侧栏", "打开实例文件夹", "导出整合包…", "移动到其他游戏目录…", "复制实例…", "将游戏设置应用到其他实例…", "升级游戏版本…", "发布为服务器整合包…", "创建桌面快捷方式", "补全游戏文件", "删除实例"]],
    ["regular", 1200, ["重命名", "打开实例文件夹", "导出整合包…", "移动到其他游戏目录…", "复制实例…", "将游戏设置应用到其他实例…", "升级游戏版本…", "发布为服务器整合包…", "创建桌面快捷方式", "补全游戏文件", "删除实例"]],
    ["wide", 1440, ["重命名", "打开实例文件夹", "导出整合包…", "移动到其他游戏目录…", "复制实例…", "将游戏设置应用到其他实例…", "升级游戏版本…", "发布为服务器整合包…", "创建桌面快捷方式", "补全游戏文件", "删除实例"]],
  ])("%s 档：头图菜单的重命名、移动、补全与删除提前禁用，每项只写标签、原因放进悬停的提示气泡；F2 不进入改名", async (_tier, width, labels) => {
    vi.stubGlobal("innerWidth", width);
    instances = instances.map((i) => (i.id === ID ? { ...i, activity: "modifying" } : i));
    await open("overview");
    expect(document.querySelector('h1 button[aria-label="重命名"]')).toBeNull();
    keydown(document.body, "F2");
    expect(document.querySelector('input[aria-label="实例名称"]')).toBeNull();
    click(button("更多操作"));
    const items = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')];
    // 原因不再挤在标签右侧：每项的文字就是标签本身
    expect(items.map(textOf)).toEqual(labels);
    for (const [label, what] of [
      ["重命名", "重命名"],
      ["移动到其他游戏目录…", "移动"],
      ["复制实例…", "复制"],
      ["升级游戏版本…", "升级"],
      ["补全游戏文件", "补全"],
      ["删除实例", "删除"],
    ]) {
      const item = items.find((el) => textOf(el) === label);
      if (item === undefined) throw new Error(`菜单里没有「${label}」`);
      expect(item.getAttribute("aria-disabled")).toBe("true");
      act(() => {
        item.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1000);
      });
      const tipId = item.getAttribute("aria-describedby");
      if (tipId === null) throw new Error(`「${label}」悬停后没有关联提示气泡`);
      expect(document.getElementById(tipId)?.textContent).toBe(reason(what));
    }
    click(items[items.length - 1]);
    await flush();
    expect(callsOf(ipc, "preview_instance_deletion")).toEqual([]);
  });

  it("compact 档侧栏已固定满：菜单里的固定项禁用，标签完整，原因放进提示气泡；点了不改固定列表", async () => {
    vi.stubGlobal("innerWidth", 1024);
    const others = ["一", "二", "三", "四", "五"].map((n) => instanceDto(`固定${n}`));
    instances = [...instances, ...others];
    bootOverrides(ipc, { instances, pins: others.map((i) => i.id), config: configDto({ memory: { max_mb: 4096, min_mb: null, auto: false } }) });
    ipc.overrides.set("list_instances", () => instances);
    await open("overview");
    click(button("更多操作"));
    const pin = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((el) => textOf(el) === "固定到侧栏");
    if (pin === undefined) throw new Error("菜单里没有只写标签的「固定到侧栏」");
    expect(pin.getAttribute("aria-disabled")).toBe("true");
    act(() => {
      pin.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tipId = pin.getAttribute("aria-describedby");
    if (tipId === null) throw new Error("固定项悬停后没有关联提示气泡");
    expect(document.getElementById(tipId)?.textContent).toBe("侧栏最多固定 5 个实例，请先取消固定一个实例");
    click(pin);
    await flush();
    expect(callsOf(ipc, "set_sidebar_pins")).toEqual([]);
  });

  it("侧栏已固定满：头图图钉名称换成上限那一句，外观同禁用；点了只给上限提示，不改固定列表", async () => {
    vi.stubGlobal("innerWidth", 1200);
    const others = ["一", "二", "三", "四", "五"].map((n) => instanceDto(`固定${n}`));
    instances = [...instances, ...others];
    bootOverrides(ipc, { instances, pins: others.map((i) => i.id), config: configDto({ memory: { max_mb: 4096, min_mb: null, auto: false } }) });
    ipc.overrides.set("list_instances", () => instances);
    await open("overview");
    const pin = button("侧栏最多固定 5 个实例，请先取消固定一个实例");
    expect([pin.getAttribute("aria-pressed"), pin.getAttribute("aria-disabled"), pin.dataset.disabled]).toEqual(["false", "true", "true"]);
    click(pin);
    await flush();
    expect(callsOf(ipc, "set_sidebar_pins")).toEqual([]);
    expect(launcher.state.toasts.map((t) => [t.tone, t.title])).toEqual([["warning", "侧栏最多固定 5 个实例，请先取消固定一个实例"]]);
  });

  it("设置页的重命名与删除按钮带原因禁用，Mod 开关照常可用", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, activity: "modifying" } : i));
    await open("settings");
    expect(button("重命名").getAttribute("aria-disabled")).toBe("true");
    click(button("删除实例"));
    await flush();
    expect(callsOf(ipc, "preview_instance_deletion")).toEqual([]);
    click(byRole("tab", /^Mod/));
    await flush();
    expect(byRole("switch", "停用 Sodium").getAttribute("aria-disabled")).toBeNull();
  });

  it("依赖的实例正在运行：头图菜单的补全带原因禁用，点了不排任务也就不留失败任务；重命名与删除不碰基底，照常可用", async () => {
    vi.stubGlobal("innerWidth", 1200);
    instances = instances.map((i) => (i.id === ID ? { ...i, base_busy: { id: "1.21.1", activity: "running" } } : i));
    await open("overview");
    click(button("更多操作"));
    const items = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')];
    const item = (label: string) => {
      const found = items.find((el) => textOf(el) === label);
      if (found === undefined) throw new Error(`菜单里没有「${label}」`);
      return found;
    };
    const repair = item("补全游戏文件");
    expect(repair.getAttribute("aria-disabled")).toBe("true");
    act(() => {
      repair.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tipId = repair.getAttribute("aria-describedby");
    if (tipId === null) throw new Error("「补全游戏文件」悬停后没有关联提示气泡");
    expect(document.getElementById(tipId)?.textContent).toBe("它依赖的实例「1.21.1」正在运行，结束后才能补全");
    expect(item("重命名").getAttribute("aria-disabled")).toBeNull();
    expect(item("删除实例").getAttribute("aria-disabled")).toBeNull();
    click(repair);
    await flush();
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
    expect(launcher.state.tasks.filter((t) => t.spec.command === "repair_instance")).toEqual([]);
  });

  it("别的实例正以它为基底：头图菜单的重命名、移动、补全与删除带上是谁在用的原因禁用，Mod 开关照常可用", async () => {
    vi.stubGlobal("innerWidth", 1200);
    instances = instances.map((i) => (i.id === ID ? { ...i, activity: "inherited", used_by: "Fabric 整合" } : i));
    await open("overview");
    click(button("更多操作"));
    const items = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')];
    for (const [label, what] of [
      ["重命名", "重命名"],
      ["移动到其他游戏目录…", "移动"],
      ["补全游戏文件", "补全"],
      ["删除实例", "删除"],
    ]) {
      const item = items.find((el) => textOf(el) === label);
      if (item === undefined) throw new Error(`菜单里没有「${label}」`);
      expect(item.getAttribute("aria-disabled")).toBe("true");
      act(() => {
        item.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1000);
      });
      const tipId = item.getAttribute("aria-describedby");
      if (tipId === null) throw new Error(`「${label}」悬停后没有关联提示气泡`);
      expect(document.getElementById(tipId)?.textContent).toBe(`实例「Fabric 整合」正在使用它，结束后才能${what}`);
    }
    click(items[items.length - 1]);
    await flush();
    expect(callsOf(ipc, "preview_instance_deletion")).toEqual([]);
    keydown(document.body, "Escape");
    click(byRole("tab", /^Mod/));
    await flush();
    expect(byRole("switch", "停用 Sodium").getAttribute("aria-disabled")).toBeNull();
  });

  it("头图状态标签：后端占着存档时（备份、恢复，也可能是导入、复制存档或切换隔离）写「正在处理存档」，改动 Mod 时不写", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, activity: "modifying" } : i));
    await open("overview");
    const hero = () => document.querySelector("section");
    expect(hero()?.textContent).not.toContain("正在处理存档");
    instances = instances.map((i) => (i.id === ID ? { ...i, activity: "backing_up" } : i));
    await act(async () => {
      await launcher.actions.refreshInstances();
    });
    await flush();
    expect(hero()?.textContent).toContain("正在处理存档…");
    expect(hero()?.textContent).not.toContain("正在备份存档");
  });

  it("后端在备份或恢复存档（含游戏退出后的自动备份）：重命名、删除带备份的原因禁用，Mod 开关照常可用", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, activity: "backing_up" } : i));
    await open("settings");
    for (const [label, what] of [
      ["重命名", "重命名"],
      ["删除实例", "删除"],
    ]) {
      const el = button(label);
      expect(el.getAttribute("aria-disabled")).toBe("true");
      act(() => {
        el.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1000);
      });
      const tipId = el.getAttribute("aria-describedby");
      if (tipId === null) throw new Error(`「${label}」悬停后没有关联提示气泡`);
      expect(document.getElementById(tipId)?.textContent).toBe(`正在处理此实例的存档，完成后才能${what}`);
    }
    click(button("删除实例"));
    await flush();
    expect(callsOf(ipc, "preview_instance_deletion")).toEqual([]);
    click(byRole("tab", /^Mod/));
    await flush();
    expect(byRole("switch", "停用 Sodium").getAttribute("aria-disabled")).toBeNull();
  });
});

describe("实例详情：实例跟随全局、全局固定了默认 Java", () => {
  const pinGlobal = (path: string) => {
    bootOverrides(ipc, { instances, config: configDto({ default_java: path, memory: { max_mb: 4096, min_mb: null, auto: false } }) });
    ipc.overrides.set("list_instances", () => instances);
  };

  it("固定的默认 Java 低于要求：说明出在默认 Java 上，不给改不了任何东西的「改用自动」，按钮去设置的 Java 分区", async () => {
    pinGlobal("C:/Java/jdk-17/bin/java.exe");
    await open("settings");
    expect(text()).toContain("低于要求的 Java 21，游戏无法启动");
    expect(text()).toContain("此实例跟随设置中固定的默认 Java。请将默认 Java 改回自动选择，或在上方为此实例单独选择 Java。");
    expect(text()).not.toContain("请改用自动选择，或安装对应版本的 Java。");
    expect([...document.querySelectorAll("button")].some((b) => b.textContent === "改用自动")).toBe(false);
    click(button("更改默认 Java"));
    await flush();
    expect(nav.route).toEqual({ page: "settings", section: "java" });
    expect(callsOf(ipc, "set_instance_settings")).toEqual([]);
  });

  it("固定的默认 Java 已不在本机：标题说是设置里的默认 Java，同样给去设置的按钮", async () => {
    pinGlobal("C:/Java/gone/bin/java.exe");
    await open("settings");
    expect(text()).toContain("设置中固定的默认 Java 已不在本机");
    expect(text()).not.toContain("之前选择的 Java 已不在本机");
    click(button("更改默认 Java"));
    await flush();
    expect(nav.route).toEqual({ page: "settings", section: "java" });
  });

  it("概览的实例信息写跟随的默认 Java；它找不到时说找不到，不说启动时下载", async () => {
    pinGlobal("C:/Java/jdk-17/bin/java.exe");
    await open("overview");
    expect(text()).toContain("跟随默认 · Java 17 · 要求 21");
    view?.unmount();
    view = undefined;
    pinGlobal("C:/Java/gone/bin/java.exe");
    await open("overview");
    expect(text()).toContain("设置中固定的默认 Java 已不在本机");
    expect(text()).not.toContain("自动 · 启动时下载");
  });
});

describe("实例详情：设置页 Java 卡读不出来时标题说对是哪一样", () => {
  const cardOf = (title: string): HTMLElement => {
    const heading = [...document.querySelectorAll("h2, h3")].find((h) => h.textContent === title);
    const found = heading === undefined ? null : heading.closest<HTMLElement>("[data-pad]");
    if (found === null) throw new Error(`找不到卡片 ${title}`);
    return found;
  };

  it("版本要求的 Java 读不出来写「无法读取此版本要求的 Java」，不说成本机 Java 列表读不出来", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, java_major: null } : i));
    ipc.overrides.set("required_java", () => {
      throw new IpcError("network_failed", "版本清单下载失败");
    });
    await open("settings");
    expect(cardOf("Java 运行时").textContent).toContain("无法读取此版本要求的 Java");
    expect(cardOf("Java 运行时").textContent).not.toContain("无法读取本机的 Java 列表");
  });

  it("本机 Java 列表读不出来写「无法读取本机的 Java 列表」", async () => {
    ipc.overrides.set("detect_java", () => {
      throw new IpcError("io", "注册表读不出来");
    });
    await open("settings");
    expect(cardOf("Java 运行时").textContent).toContain("无法读取本机的 Java 列表");
  });
});

describe("实例详情：新建还没落盘的实例", () => {
  // 安装命令一直不返回：实例只是状态层里的占位项，磁盘上还没有它的目录，后端打开哪个文件夹都只会报「未安装」
  const pending = "新建的实例尚未安装完成，完成后才能打开文件夹";

  async function openPlaceholder(tab: InstanceTab) {
    ipc.overrides.set("install_version", () => new Promise(() => undefined));
    await open("overview");
    await act(async () => {
      await launcher.actions.createInstance({ name: "周末生存", mcVersion: "1.21.1", loader: "vanilla", loaderVersion: null, cover: "cherry_planks" });
      await settle();
    });
    expect(launcher.state.instances.find((i) => i.id === "周末生存")?.placeholder).toBe(true);
    act(() => nav.go({ page: "instance", id: "周末生存", tab }));
    await flush();
  }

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

  it("头图菜单的「导出整合包」带原因禁用，点了不读导出预览、不开弹窗", async () => {
    await openPlaceholder("overview");
    click(button("更多操作"));
    const item = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((el) => textOf(el) === "导出整合包…");
    if (item === undefined) throw new Error("菜单里没有「导出整合包」");
    expect(item.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(item)).toBe("新建的实例尚未安装完成，完成后才能导出");
    click(item);
    await flush();
    expect(callsOf(ipc, "preview_modpack_export")).toEqual([]);
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  });

  it("头图菜单的「打开实例文件夹」带原因禁用，点了不发命令、不报错", async () => {
    await openPlaceholder("overview");
    click(button("更多操作"));
    const item = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((el) => textOf(el) === "打开实例文件夹");
    if (item === undefined) throw new Error("菜单里没有只写标签的「打开实例文件夹」");
    expect(item.getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(item)).toBe(pending);
    click(item);
    await flush();
    expect(callsOf(ipc, "open_folder")).toEqual([]);
    expect(launcher.state.toasts.filter((t) => t.tone === "error")).toEqual([]);
  });
});

describe("实例详情：导入中的整合包占位项", () => {
  // 导入命令一直不返回：实例目录建好之前后端不认这个名字，与新建的占位项一样只改装好后要不要固定，不写固定列表
  const PACK = "周末联机";

  async function openImporting(tab: InstanceTab) {
    ipc.overrides.set("install_modpack", () => new Promise(() => undefined));
    ipc.overrides.set("install_version", () => new Promise(() => undefined));
    await open("overview");
    await act(async () => {
      await launcher.actions.installModpack({
        source: { kind: "file", path: "D:/整合包/周末联机.mrpack" },
        name: PACK,
        cover: "grass",
        packName: PACK,
        packVersion: "1.0.0",
        modCount: 12,
        mcVersion: "1.21.1",
        loader: "fabric",
        loaderVersion: "0.16.10",
        excludedOptional: [],
      });
      await launcher.actions.createInstance({ name: "周末生存", mcVersion: "1.21.1", loader: "vanilla", loaderVersion: null, cover: "cherry_planks" });
      await settle();
    });
    expect(launcher.state.tasks.filter((t) => t.kind === "modpack").map((t) => t.status)).toEqual(["running"]);
    expect(launcher.state.instances.find((i) => i.id === PACK)?.placeholder).toBe(true);
    act(() => nav.go({ page: "instance", id: PACK, tab }));
    await flush();
  }

  async function tipOf(el: HTMLElement): Promise<string | null | undefined> {
    act(() => {
      el.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tipId = el.getAttribute("aria-describedby");
    if (tipId === null) throw new Error(`「${nameOf(el)}」悬停后没有关联提示气泡`);
    return document.getElementById(tipId)?.textContent;
  }

  it("头图的图钉入队就按已固定画、照常可点：提示只写名称，点了只改装好后要不要固定，不写固定列表；新建的占位项同样", async () => {
    vi.stubGlobal("innerWidth", 1200);
    await openImporting("overview");
    const before = callsOf(ipc, "set_sidebar_pins").length;
    const pin = button("从侧栏取消固定");
    expect(pin.getAttribute("aria-disabled")).toBeNull();
    expect(pin.getAttribute("aria-pressed")).toBe("true");
    expect(await tipOf(pin)).toBe("从侧栏取消固定");
    click(pin);
    await flush();
    expect(launcher.state.instances.find((i) => i.id === PACK)).toMatchObject({ placeholder: true, pinned: false });
    expect(button("固定到侧栏").getAttribute("aria-pressed")).toBe("false");
    expect(callsOf(ipc, "set_sidebar_pins")).toHaveLength(before);
    expect(launcher.state.toasts.filter((t) => t.tone === "error")).toEqual([]);

    // 设置标签在导入期间换成安装说明，里面没有「固定到侧栏」开关
    click(byRole("tab", /^设置/));
    await flush();
    expect(text()).toContain("安装完成后可用");
    expect(document.querySelector('[role="switch"][aria-label="固定到侧栏"]')).toBeNull();

    act(() => nav.go({ page: "instance", id: "周末生存", tab: "overview" }));
    await flush();
    expect(button("从侧栏取消固定").getAttribute("aria-disabled")).toBeNull();
  });

  it("compact 档：头图菜单里的固定项照常可点，只改装好后要不要固定，不写固定列表", async () => {
    vi.stubGlobal("innerWidth", 1024);
    await openImporting("overview");
    const before = callsOf(ipc, "set_sidebar_pins").length;
    click(button("更多操作"));
    const item = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((el) => textOf(el) === "从侧栏取消固定");
    if (item === undefined) throw new Error("菜单里没有只写标签的「从侧栏取消固定」");
    expect(item.getAttribute("aria-disabled")).toBeNull();
    click(item);
    await flush();
    expect(launcher.state.instances.find((i) => i.id === PACK)).toMatchObject({ placeholder: true, pinned: false });
    expect(callsOf(ipc, "set_sidebar_pins")).toHaveLength(before);
    expect(launcher.state.toasts.filter((t) => t.tone === "error")).toEqual([]);
  });
});

describe("实例详情：新建与导入还没装好", () => {
  const NAME = "周末生存";
  const TITLE = "安装 1.21.1 + Fabric 0.16.10";
  const AVAILABLE_LATER = "安装完成后可用";
  const RUNNING = `正在${TITLE}。进度可在下载任务中查看。`;
  /** 概览安装横幅没有任务可画时的标题。 */
  const OVERVIEW_QUEUED = "安装任务排队中";
  const SLOW = "比平时慢一些，仍在加载…";
  const TABS: readonly InstanceTab[] = ["overview", "mods", "resources", "settings", "logs", "crash"];
  /** 页面按需发的查询：盘上没有装好的实例目录时一条都不该发。 */
  const QUERIES = new Set(["list_mods", "check_updates", "list_instance_content", "list_packs", "get_instance_settings", "memory_advice", "last_launch_log", "list_history", "rollback_checks", "last_crash"]);
  // 看得见的骨架：加载门等待期里占位的骨架（data-pending）是透明的，在等待期读到时同一次提交就离开文档，不算出了骨架
  const skeletons = () => [...document.querySelectorAll('[class*="_skeleton_"]')].filter((el) => el.closest("[data-pending]") === null).length;
  const queriesFor = (id: string) => ipc.calls.filter((c) => QUERIES.has(c.cmd) && Object.values(c.args).includes(id)).map((c) => c.cmd);
  const installResult = (): InstallResultDto => ({ id: NAME, mc_version: "1.21.1", loader: { kind: "fabric", version: "0.16.10" }, libraries: 40, assets: 3000, natives: 2, template: null });
  const fabric: InstanceDto["loaders"] = [{ kind: "fabric", version: "0.16.10" }];
  /** 后端建好了目录、还在往里装：之后任何一次重扫都会扫到这样一份（占着实例名，未完成标记还在进行中）。 */
  const halfInstalled = (): InstanceDto =>
    instanceDto(NAME, {
      status: "broken",
      mc_version: null,
      java_major: null,
      mod_count: null,
      world_count: null,
      activity: "installing",
      incomplete: { kind: "install", outcome: "pending", started_at: NOW, spec: { mc_version: "1.21.1", loader: "fabric", loader_version: "0.16.10", optifine: null }, error: null },
    });
  let install: Deferred<InstallResultDto>;

  beforeEach(() => {
    install = deferred<InstallResultDto>();
    ipc.overrides.set("install_version", () => install.promise);
    ipc.overrides.set("list_mods", (args) => (args.versionId === NAME ? [] : mods));
  });

  /** 任务刚完成时页面留一拍收尾（概览的安装横幅把进度推满）：推过这一拍。 */
  const passHold = () =>
    act(async () => {
      await vi.advanceTimersByTimeAsync(COMPLETION_HOLD_S * 1000);
    });

  async function create(name: string, loader: "fabric" | "vanilla" = "fabric") {
    await act(async () => {
      await launcher.actions.createInstance({ name, mcVersion: "1.21.1", loader, loaderVersion: loader === "fabric" ? "0.16.10" : null, cover: "cherry_planks" });
      await settle();
    });
  }

  async function openCreating(tab: InstanceTab, loader: "fabric" | "vanilla" = "fabric") {
    await open("overview");
    await create(NAME, loader);
    act(() => nav.go({ page: "instance", id: NAME, tab }));
    await flush();
  }

  /** 安装到一半有一次无关的重扫（例如别的实例的任务结束）：扫到了半成品目录，实例不再是占位项。 */
  async function rescanMidInstall() {
    instances = [...instances, halfInstalled()];
    await act(async () => {
      await launcher.actions.reload("instances");
      await settle(20);
    });
    const inst = launcher.state.instances.find((i) => i.id === NAME);
    if (inst === undefined || inst.placeholder) throw new Error("重扫后应扫到半成品目录");
  }

  it.each(TABS)("%s 标签：占位期间过了 10 秒也不出骨架与慢提示，写明在装什么、进度去哪看，不发按需查询", async (tab) => {
    await openCreating(tab);
    expect(launcher.state.instances.find((i) => i.id === NAME)?.placeholder).toBe(true);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(11_000);
    });
    expect(skeletons()).toBe(0);
    expect(text()).not.toContain(SLOW);
    expect(text()).toContain(AVAILABLE_LATER);
    if (tab === "overview") {
      // 横幅写任务标题与进度，下面只说装好后有什么，不再重复一遍在装什么
      expect(byRole("progressbar", TITLE).getAttribute("aria-valuenow")).toBe("0");
      expect(text()).toContain("安装完成后，此处将显示存档、Mod 与实例信息。");
      expect(text()).not.toContain(RUNNING);
    } else {
      expect(text()).toContain(RUNNING);
    }
    expect(queriesFor(NAME)).toEqual([]);
  });

  it("「查看下载任务」去下载任务页", async () => {
    await openCreating("settings");
    click(button("查看下载任务"));
    await flush();
    expect(nav.route).toEqual({ page: "tasks" });
  });

  it("概览的安装进度跟着下载事件走：百分比、速度与总量", async () => {
    await openCreating("overview");
    const task = launcher.state.tasks.find((t) => t.instanceId === NAME);
    if (task === undefined || task.status !== "running") throw new Error("新建任务应在进行中");
    act(() => emit(CORE_EVENT, { kind: "download", task_id: `${task.id}#1`, total: 40, finished: 20, bytes: 20_480, total_bytes: 40_960, speed: 1_048_576 }));
    await flush();
    expect(byRole("progressbar", TITLE).getAttribute("aria-valuenow")).toBe("50");
    // 首批快照从空开始，百分数与进度条沿弹簧走上去，不一帧到位
    await stepFrames(30);
    expect(text()).toContain("50% · 1.0 MB/s · 共 40.0 KB");
  });

  it("头图的安装标签：排队时就是「等待安装」本身的宽度，不为百分比留白；开始之后按「100%」与已暂停的满格占住、居中", async () => {
    const installTag = () => {
      const chips = [...document.querySelectorAll<HTMLElement>('section [class*="_heroChip_"]')].filter((el) => el.closest("[inert]") === null);
      const found = chips.find((el) => /等待安装|安装中/.test(textOf(el)));
      if (found === undefined) throw new Error("头图上没有安装标签");
      return found;
    };
    ipc.overrides.set("install_version", () => new Promise(() => undefined));
    await open("overview");
    for (const name of ["甲", "乙", "丙"]) await create(name);
    await create(NAME);
    act(() => nav.go({ page: "instance", id: NAME, tab: "overview" }));
    await flush();
    expect(launcher.state.tasks.find((t) => t.instanceId === NAME)?.status).toBe("queued");
    expect(textOf(installTag())).toBe("等待安装");
    expect(installTag().querySelector("[data-align]")).toBeNull();
    view?.unmount();

    resetRecorderKeepOverrides();
    await openCreating("overview");
    expect(launcher.state.tasks.find((t) => t.instanceId === NAME)?.status).toBe("running");
    const slot = installTag().querySelector("[data-align]");
    expect(slot?.getAttribute("data-align")).toBe("center");
    expect([...(slot === null ? [] : slot.children)].map(textOf)).toEqual(["安装中 0%", "安装中 100%", "已暂停 100%"]);
  });

  it("头图的安装标签：下载暂停着写「已暂停」、换成 warn 色调，与概览横幅一致；继续后换回安装中", async () => {
    const installTag = () => {
      const chips = [...document.querySelectorAll<HTMLElement>('section [class*="_heroChip_"]')].filter((el) => el.closest("[inert]") === null);
      const found = chips.find((el) => /安装中|已暂停/.test(textOf(el)));
      const tag = found?.querySelector<HTMLElement>("[data-tone]");
      const current = found?.querySelector("[data-current]");
      if (tag === undefined || tag === null || current === undefined || current === null) throw new Error("头图上没有安装标签");
      return [textOf(current), tag.getAttribute("data-tone")];
    };
    await openCreating("overview");
    const task = launcher.state.tasks.find((t) => t.instanceId === NAME);
    if (task === undefined || task.status !== "running") throw new Error("新建任务应在进行中");
    act(() => emit(CORE_EVENT, { kind: "download", task_id: `${task.id}#1`, total: 40, finished: 16, bytes: 16_384, total_bytes: 40_960, speed: 1_048_576 }));
    await flush();
    expect(installTag()).toEqual(["安装中 40%", "info"]);
    await act(async () => {
      await launcher.actions.pauseTask(task.id);
      await settle();
    });
    expect(installTag()).toEqual(["已暂停 40%", "warn"]);
    expect(byRole("progressbar", TITLE).getAttribute("data-tone")).toBe("warn");
    await act(async () => {
      await launcher.actions.resumeTask(task.id);
      await settle();
    });
    expect(installTag()).toEqual(["安装中 40%", "info"]);
  });

  it("排在前面的任务占满了通道：写排队中，不说正在安装", async () => {
    ipc.overrides.set("install_version", () => new Promise(() => undefined));
    await open("overview");
    for (const name of ["甲", "乙", "丙"]) await create(name);
    await create(NAME);
    expect(launcher.state.tasks.find((t) => t.instanceId === NAME)?.status).toBe("queued");
    act(() => nav.go({ page: "instance", id: NAME, tab: "logs" }));
    await flush();
    expect(text()).toContain("安装任务排队中，前面的任务完成后将自动开始。进度可在下载任务中查看。");
    expect(text()).not.toContain(RUNNING);
  });

  it("原版实例的 Mod 标签同样给安装说明：装了一半的目录扫出来都像原版，不按加载器提前下结论", async () => {
    await openCreating("mods", "vanilla");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(11_000);
    });
    expect(text()).toContain(AVAILABLE_LATER);
    expect(text()).toContain("正在安装 1.21.1。进度可在下载任务中查看。");
    expect(text()).not.toContain("原版实例不加载 Mod");
    expect(skeletons()).toBe(0);
  });

  it("装到一半重扫扫到了半成品目录：仍是安装中的说明，不对半成品发查询；装好、重扫后留在实例页并换成正常内容", async () => {
    await openCreating("mods");
    await rescanMidInstall();
    expect(text()).toContain(RUNNING);
    expect(queriesFor(NAME)).toEqual([]);

    instances = instances.map((i) => (i.id === NAME ? instanceDto(NAME, { loaders: fabric }) : i));
    await act(async () => {
      install.resolve(installResult());
      await settle(20);
    });
    // 落地重扫已经回来，刚装完的那一拍仍按在跑画，过了才换成正常内容
    expect(text()).toContain(RUNNING);
    await passHold();
    expect(nav.route).toEqual({ page: "instance", id: NAME, tab: "mods" });
    expect(text()).not.toContain(AVAILABLE_LATER);
    expect(text()).toContain("尚未安装 Mod");
    expect(queriesFor(NAME)).toContain("list_mods");
    expect(skeletons()).toBe(0);
  });

  it("装到一半重扫扫到了半成品目录、之后安装失败：换成失败原因与「修复实例」，修复照当初的内容重装；头图菜单可以删除", async () => {
    await openCreating("overview");
    await rescanMidInstall();
    expect(text()).toContain(AVAILABLE_LATER);

    instances = instances.map((i) =>
      i.id === NAME
        ? instanceDto(NAME, {
            status: "broken",
            mc_version: null,
            java_major: null,
            incomplete: { kind: "install", outcome: "failed", started_at: NOW, spec: { mc_version: "1.21.1", loader: "fabric", loader_version: "0.16.10", optifine: null }, error: { code: "network_failed", message: "连接超时" } },
          })
        : i,
    );
    await act(async () => {
      install.reject(new IpcError("network_failed", "连接超时"));
      await settle(20);
    });
    expect(nav.route).toEqual({ page: "instance", id: NAME, tab: "overview" });
    expect(text()).not.toContain(AVAILABLE_LATER);
    expect(text()).toContain("实例文件不完整，暂时无法启动");
    expect(text()).toContain("安装未完成：连接超时");

    click(button("更多操作"));
    const remove = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((el) => textOf(el) === "删除实例");
    if (remove === undefined) throw new Error("头图菜单里没有「删除实例」");
    expect(remove.getAttribute("aria-disabled")).not.toBe("true");
    keydown(document.activeElement === null ? document.body : document.activeElement, "Escape");

    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    click(button("修复实例"));
    await flush();
    expect(callsOf(ipc, "repair_instance").map((a) => a.id)).toEqual([NAME]);
  });

  /** 之后的实例列表请求挂起，直到调用返回的函数：模拟落地重扫还没回来。 */
  function holdScans(): () => void {
    let release: (() => void) | null = null;
    const held = new Promise<void>((resolve) => {
      release = resolve;
    });
    ipc.overrides.set("list_instances", async () => {
      await held;
      return instances;
    });
    return () => {
      if (release === null) throw new Error("挂起的重扫没有放行函数");
      release();
    };
  }

  it("装的过程中没有重扫：装好之后、落地重扫回来之前留在实例页并说明正在刷新；重扫回来后换成正常内容", async () => {
    await openCreating("mods");
    const release = holdScans();
    instances = [...instances, instanceDto(NAME, { loaders: fabric })];
    await act(async () => {
      install.resolve(installResult());
      await settle(20);
    });
    expect(launcher.state.tasks.find((t) => t.instanceId === NAME)?.status).toBe("done");
    // 刚装完的那一拍照旧按在跑画（概览的横幅在这一拍里推满进度），过了才换成落地说明
    expect(text()).toContain(RUNNING);
    await passHold();
    expect(nav.route).toEqual({ page: "instance", id: NAME, tab: "mods" });
    expect(text()).toContain("安装任务已结束，正在刷新实例列表…");
    // 读实例设置的那一次是状态层落地时写封面，不是页面的按需查询
    expect(queriesFor(NAME)).toEqual(["get_instance_settings"]);

    await act(async () => {
      release();
      await settle(20);
    });
    expect(nav.route).toEqual({ page: "instance", id: NAME, tab: "mods" });
    expect(text()).toContain("尚未安装 Mod");
    expect(queriesFor(NAME)).toContain("list_mods");
  });

  it("头图的安装标签：装好之后、落地重扫回来之前写「安装中 100%」，不翻回「等待安装」；重扫回来后退场", async () => {
    const live = (el: Element) => el.closest("[inert]") === null;
    const installChips = () => [...document.querySelectorAll<HTMLElement>('section [class*="_heroChip_"]')].filter((el) => live(el) && /等待安装|安装中/.test(textOf(el)));
    const installLabel = () => {
      const [chip] = installChips();
      if (chip === undefined) throw new Error("头图上没有安装标签");
      const current = chip.querySelector("[data-current]");
      return textOf(current === null ? chip : current);
    };
    await openCreating("overview");
    const task = launcher.state.tasks.find((t) => t.instanceId === NAME);
    if (task === undefined || task.status !== "running") throw new Error("新建任务应在进行中");
    act(() => emit(CORE_EVENT, { kind: "download", task_id: `${task.id}#1`, total: 40, finished: 16, bytes: 16_384, total_bytes: 40_960, speed: 1_048_576 }));
    await flush();
    expect(installLabel()).toBe("安装中 40%");

    const release = holdScans();
    instances = [...instances, instanceDto(NAME, { loaders: fabric })];
    await act(async () => {
      install.resolve(installResult());
      await settle(20);
    });
    expect(launcher.state.tasks.find((t) => t.id === task.id)?.status).toBe("done");
    expect(installLabel()).toBe("安装中 100%");
    // 收尾那一拍过了、概览换成「正在刷新」时，头图仍是同一句，不与说明卡对不上
    await passHold();
    expect(text()).toContain("安装任务已结束，正在刷新实例列表…");
    expect(installLabel()).toBe("安装中 100%");
    expect(installChips()).toHaveLength(1);

    await act(async () => {
      release();
      await settle(20);
    });
    expect(installChips()).toHaveLength(0);
  });

  it("装的过程中没有重扫、安装失败且盘上留了目录：留在实例页，换成失败原因与「修复实例」", async () => {
    await openCreating("overview");
    const release = holdScans();
    instances = [
      ...instances,
      instanceDto(NAME, {
        status: "broken",
        mc_version: null,
        java_major: null,
        incomplete: { kind: "install", outcome: "failed", started_at: NOW, spec: { mc_version: "1.21.1", loader: "fabric", loader_version: "0.16.10", optifine: null }, error: { code: "network_failed", message: "连接超时" } },
      }),
    ];
    await act(async () => {
      install.reject(new IpcError("network_failed", "连接超时"));
      await settle(20);
    });
    expect(nav.route).toEqual({ page: "instance", id: NAME, tab: "overview" });

    await act(async () => {
      release();
      await settle(20);
    });
    expect(nav.route).toEqual({ page: "instance", id: NAME, tab: "overview" });
    expect(text()).toContain("安装未完成：连接超时");
    expect(button("修复实例")).toBeDefined();
  });

  it("状态层在任务失败后留着占位项时：说明没装完与原因，「重试」把同一个任务重新排进队列", async () => {
    let attempts = 0;
    ipc.overrides.set("install_version", () => {
      attempts += 1;
      return attempts === 1 ? Promise.reject(new IpcError("network_failed", "连接超时")) : new Promise(() => undefined);
    });
    // 页面拿到的就是这样一份：占位项加上这个名字下的新建任务
    function KeptPlaceholder() {
      const creation = useLauncherSelector((s) => creationRef(s.tasks, NAME), creationRefEqual);
      if (creation === null) return null;
      const stage = installStage({ id: NAME, placeholder: true, activity: "installing" }, creation, false);
      return stage.kind === "none" ? null : <InstallStageTab tab="crash" instanceId={NAME} stage={stage} />;
    }
    view = render(
      <Providers>
        <Probe />
        <KeptPlaceholder />
      </Providers>,
    );
    await flush();
    await create(NAME);
    expect(launcher.state.tasks.find((t) => t.instanceId === NAME)?.status).toBe("failed");
    expect(text()).toContain("安装失败");
    expect(text()).toContain("网络连接失败。");

    // 断网时重试必然又失败一次：与下载任务页同一个口径，带原因禁用，点了不重排
    const onLine = vi.spyOn(navigator, "onLine", "get").mockReturnValue(false);
    onTestFinished(() => onLine.mockRestore());
    act(() => {
      window.dispatchEvent(new Event("offline"));
    });
    expect(button("重试").getAttribute("aria-disabled")).toBe("true");
    click(button("重试"));
    await flush();
    expect(attempts).toBe(1);
    onLine.mockReturnValue(true);
    act(() => {
      window.dispatchEvent(new Event("online"));
    });

    click(button("重试"));
    await flush();
    expect(attempts).toBe(2);
    expect(launcher.state.tasks.filter((t) => t.instanceId === NAME).map((t) => [t.status, t.attempt])).toEqual([["running", 2]]);
    expect(text()).toContain(RUNNING);
    expect(text()).not.toContain("安装失败");
  });

  it("失败后换了游戏目录：失败说明里的重试置灰、聚焦写明发起于哪个目录，点了不重排；切回去后照常可点", async () => {
    const other = "E:\\HMCL\\.minecraft";
    let attempts = 0;
    ipc.overrides.set("install_version", () => {
      attempts += 1;
      return attempts === 1 ? Promise.reject(new IpcError("network_failed", "连接超时")) : new Promise(() => undefined);
    });
    function KeptPlaceholder() {
      const creation = useLauncherSelector((s) => creationRef(s.tasks, NAME), creationRefEqual);
      if (creation === null) return null;
      const stage = installStage({ id: NAME, placeholder: true, activity: "installing" }, creation, false);
      return stage.kind === "none" ? null : <InstallStageTab tab="crash" instanceId={NAME} stage={stage} />;
    }
    view = render(
      <Providers>
        <Probe />
        <KeptPlaceholder />
      </Providers>,
    );
    await flush();
    await create(NAME);
    const origin = launcher.state.tasks.find((t) => t.instanceId === NAME)?.gameDir;
    if (origin === undefined || origin === null) throw new Error("新建任务没有记下发起时的游戏目录");
    expect(button("重试").getAttribute("aria-disabled")).toBeNull();

    ipc.overrides.set("set_game_directory", () => null);
    ipc.overrides.set("get_config", () => configDto({ game_dir: other, memory: { max_mb: 4096, min_mb: null, auto: false } }));
    await act(() => launcher.actions.setGameDirectory(other));
    await flush();
    expect(text()).toContain("安装失败");
    const retry = button("重试");
    expect(retry.getAttribute("aria-disabled")).toBe("true");
    focusByKeyboard(retry);
    expect(document.querySelector('[role="tooltip"]')?.textContent).toBe(`此任务发起于游戏目录 ${origin}，请切换回该目录后重试`);
    click(retry);
    await flush();
    expect(attempts).toBe(1);
    expect(launcher.state.tasks.filter((t) => t.instanceId === NAME).map((t) => [t.status, t.attempt])).toEqual([["failed", 1]]);

    ipc.overrides.set("get_config", () => configDto({ game_dir: origin, memory: { max_mb: 4096, min_mb: null, auto: false } }));
    await act(() => launcher.actions.setGameDirectory(origin));
    await flush();
    expect(button("重试").getAttribute("aria-disabled")).toBeNull();
  });

  it("导入撞上实例自己的版本文件：说明块只写原因、不说可以重试，重试置灰写明结果不会变，点了不重排", async () => {
    const message = `整合包里的 overrides/${NAME}.json 落在实例「${NAME}」自己的版本文件（版本 JSON、主 jar 或 natives 目录）上，换一个实例名再导入`;
    let attempts = 0;
    ipc.overrides.set("install_modpack", () => {
      attempts += 1;
      return Promise.reject(new IpcError("modpack_unsafe_path", message, { path: `overrides/${NAME}.json` }));
    });
    function KeptPlaceholder() {
      const creation = useLauncherSelector((s) => creationRef(s.tasks, NAME), creationRefEqual);
      if (creation === null) return null;
      const stage = installStage({ id: NAME, placeholder: true, activity: "installing" }, creation, false);
      return stage.kind === "none" ? null : <InstallStageTab tab="crash" instanceId={NAME} stage={stage} />;
    }
    view = render(
      <Providers>
        <Probe />
        <KeptPlaceholder />
      </Providers>,
    );
    await flush();
    await act(async () => {
      await launcher.actions.installModpack({
        source: { kind: "file", path: `D:/整合包/${NAME}.mrpack` },
        name: NAME,
        cover: "grass",
        packName: NAME,
        packVersion: "1.0.0",
        modCount: 12,
        mcVersion: "1.21.1",
        loader: "fabric",
        loaderVersion: "0.16.10",
        excludedOptional: [],
      });
      await settle();
    });
    expect(text()).toContain("导入失败");
    expect(text()).toContain(`${message}。`);
    expect(text()).not.toContain("可以重试");

    const retry = button("重试");
    expect(retry.getAttribute("aria-disabled")).toBe("true");
    focusByKeyboard(retry);
    expect(document.querySelector('[role="tooltip"]')?.textContent).toContain("按原样重试将得到相同结果");
    click(retry);
    await flush();
    expect(attempts).toBe(1);
    expect(launcher.state.tasks.filter((t) => t.instanceId === NAME).map((t) => [t.status, t.attempt])).toEqual([["failed", 1]]);

    // 断网时说的仍是这个原因，不是「联网后才能重试」：联网之后它照样点不了
    const onLine = vi.spyOn(navigator, "onLine", "get").mockReturnValue(false);
    onTestFinished(() => onLine.mockRestore());
    act(() => {
      window.dispatchEvent(new Event("offline"));
    });
    focusByKeyboard(button("重试"));
    expect(document.querySelector('[role="tooltip"]')?.textContent).toBe("按原样重试将得到相同结果");
  });

  it("没装成是因为有文件要手动下载：说明块不提重试，「查看这些文件」打开清单，都找到后重新安装", async () => {
    resetModpackMock();
    const FILE = {
      project_id: 9,
      file_id: 90,
      file_name: "locked.jar",
      web_url: "https://www.curseforge.com/minecraft/mc-mods/locked/files/90",
      destination: "mods/locked.jar",
      sha1: "a".repeat(40),
      fingerprint: 0,
      size: 3,
    };
    let attempts = 0;
    ipc.overrides.set("install_version", () => {
      attempts += 1;
      return attempts === 1 ? Promise.reject(new IpcError("distribution_blocked", "原文", { files: [FILE] })) : new Promise(() => undefined);
    });
    function KeptPlaceholder() {
      const creation = useLauncherSelector((s) => creationRef(s.tasks, NAME), creationRefEqual);
      if (creation === null) return null;
      const stage = installStage({ id: NAME, placeholder: true, activity: "installing" }, creation, false);
      return stage.kind === "none" ? null : <InstallStageTab tab="crash" instanceId={NAME} stage={stage} />;
    }
    view = render(
      <Providers>
        <Probe />
        <KeptPlaceholder />
      </Providers>,
    );
    await flush();
    await create(NAME);
    expect(text()).toContain("有 1 个文件需要到 CurseForge 网页手动下载。");
    expect(text()).not.toContain("可以重试");
    expect([...document.querySelectorAll("button")].some((b) => b.textContent === "重试")).toBe(false);

    click(button("查看这些文件"));
    await flush();
    seedMockDownloads(["locked.jar"]);
    click(button("已下载，重新检查"));
    await flush();
    click(button("重新安装"));
    await flush();
    expect(attempts).toBe(2);
    expect(launcher.state.tasks.filter((t) => t.instanceId === NAME).map((t) => [t.status, t.attempt])).toEqual([["running", 2]]);
    expect(text()).not.toContain("安装失败");
  });

  it("清单里「重新安装」时断网：只提示联网后才能重试，任务不重排；联网后再点才重排", async () => {
    resetModpackMock();
    const FILE = {
      project_id: 9,
      file_id: 90,
      file_name: "locked.jar",
      web_url: "https://www.curseforge.com/minecraft/mc-mods/locked/files/90",
      destination: "mods/locked.jar",
      sha1: "a".repeat(40),
      fingerprint: 0,
      size: 3,
    };
    let attempts = 0;
    ipc.overrides.set("install_version", () => {
      attempts += 1;
      return attempts === 1 ? Promise.reject(new IpcError("distribution_blocked", "原文", { files: [FILE] })) : new Promise(() => undefined);
    });
    function KeptPlaceholder() {
      const creation = useLauncherSelector((s) => creationRef(s.tasks, NAME), creationRefEqual);
      if (creation === null) return null;
      const stage = installStage({ id: NAME, placeholder: true, activity: "installing" }, creation, false);
      return stage.kind === "none" ? null : <InstallStageTab tab="crash" instanceId={NAME} stage={stage} />;
    }
    view = render(
      <Providers>
        <Probe />
        <KeptPlaceholder />
      </Providers>,
    );
    await flush();
    await create(NAME);
    const offlineToasts = () => launcher.state.toasts.filter((t) => t.body === "联网后才能重试").map((t) => [t.tone, t.title]);
    // 测试里退场动画不会自己放完，上一次关掉的清单还留着退场的那一层：按钮只在开着的那层里找
    const openLayer = () => {
      const layer = document.querySelector<HTMLElement>("[data-sk-modal-layer]:not([data-exiting])");
      if (layer === null) throw new Error("清单应当开着");
      return layer;
    };
    const reachReinstall = async () => {
      click(button("查看这些文件"));
      await flush();
      click(button("已下载，重新检查", openLayer()));
      await flush();
    };
    seedMockDownloads(["locked.jar"]);
    await reachReinstall();

    // 清单是联网时打开的，点「重新安装」那一刻已经断网：重排只会再失败一次
    const onLine = vi.spyOn(navigator, "onLine", "get").mockReturnValue(false);
    onTestFinished(() => onLine.mockRestore());
    act(() => {
      window.dispatchEvent(new Event("offline"));
    });
    expect(offlineToasts()).toEqual([]);
    click(button("重新安装", openLayer()));
    await flush();
    expect(attempts).toBe(1);
    expect(launcher.state.tasks.filter((t) => t.instanceId === NAME).map((t) => [t.status, t.attempt])).toEqual([["failed", 1]]);
    expect(offlineToasts()).toEqual([["warning", "无网络连接"]]);

    onLine.mockReturnValue(true);
    act(() => {
      window.dispatchEvent(new Event("online"));
    });
    await reachReinstall();
    click(button("重新安装", openLayer()));
    await flush();
    expect(attempts).toBe(2);
    expect(launcher.state.tasks.filter((t) => t.instanceId === NAME).map((t) => [t.status, t.attempt])).toEqual([["running", 2]]);
    expect(offlineToasts()).toEqual([["warning", "无网络连接"]]);
  });

  it("带手动下载清单的失败后换了游戏目录：「查看这些文件」置灰、聚焦写明发起于哪个目录，点了不开清单；切回去后可点；断网不置灰", async () => {
    resetModpackMock();
    const other = "E:\\HMCL\\.minecraft";
    const FILE = {
      project_id: 9,
      file_id: 90,
      file_name: "locked.jar",
      web_url: "https://www.curseforge.com/minecraft/mc-mods/locked/files/90",
      destination: "mods/locked.jar",
      sha1: "a".repeat(40),
      fingerprint: 0,
      size: 3,
    };
    ipc.overrides.set("install_version", () => Promise.reject(new IpcError("distribution_blocked", "原文", { files: [FILE] })));
    function KeptPlaceholder() {
      const creation = useLauncherSelector((s) => creationRef(s.tasks, NAME), creationRefEqual);
      if (creation === null) return null;
      const stage = installStage({ id: NAME, placeholder: true, activity: "installing" }, creation, false);
      return stage.kind === "none" ? null : <InstallStageTab tab="crash" instanceId={NAME} stage={stage} />;
    }
    view = render(
      <Providers>
        <Probe />
        <KeptPlaceholder />
      </Providers>,
    );
    await flush();
    await create(NAME);
    const origin = launcher.state.tasks.find((t) => t.instanceId === NAME)?.gameDir;
    if (origin === undefined || origin === null) throw new Error("新建任务没有记下发起时的游戏目录");
    const openDialogs = () => document.querySelectorAll('[role="dialog"]').length;

    // 断网不挡：清单里看文件、认领文件不用联网
    const onLine = vi.spyOn(navigator, "onLine", "get").mockReturnValue(false);
    onTestFinished(() => onLine.mockRestore());
    act(() => {
      window.dispatchEvent(new Event("offline"));
    });
    expect(button("查看这些文件").getAttribute("aria-disabled")).toBeNull();
    onLine.mockReturnValue(true);
    act(() => {
      window.dispatchEvent(new Event("online"));
    });

    ipc.overrides.set("set_game_directory", () => null);
    ipc.overrides.set("get_config", () => configDto({ game_dir: other, memory: { max_mb: 4096, min_mb: null, auto: false } }));
    await act(() => launcher.actions.setGameDirectory(other));
    await flush();
    const entry = button("查看这些文件");
    expect(entry.getAttribute("aria-disabled")).toBe("true");
    focusByKeyboard(entry);
    expect(document.querySelector('[role="tooltip"]')?.textContent).toBe(`此任务发起于游戏目录 ${origin}，请切换回该目录后重试`);
    click(entry);
    await flush();
    expect(openDialogs()).toBe(0);

    ipc.overrides.set("get_config", () => configDto({ game_dir: origin, memory: { max_mb: 4096, min_mb: null, auto: false } }));
    await act(() => launcher.actions.setGameDirectory(origin));
    await flush();
    expect(button("查看这些文件").getAttribute("aria-disabled")).toBeNull();
    click(button("查看这些文件"));
    await flush();
    expect(textOf(dialog())).toContain("locked.jar");
  });

  it("概览上「全部找到」后任务重新排队：说明卡不卸载，被拦文件的清单还挂着放完退场，不在同一帧连遮罩一起消失", async () => {
    resetModpackMock();
    const FILE = {
      project_id: 9,
      file_id: 90,
      file_name: "locked.jar",
      web_url: "https://www.curseforge.com/minecraft/mc-mods/locked/files/90",
      destination: "mods/locked.jar",
      sha1: "a".repeat(40),
      fingerprint: 0,
      size: 3,
    };
    let attempts = 0;
    ipc.overrides.set("install_version", () => {
      attempts += 1;
      return attempts === 1 ? Promise.reject(new IpcError("distribution_blocked", "原文", { files: [FILE] })) : new Promise(() => undefined);
    });
    function KeptPlaceholder() {
      const creation = useLauncherSelector((s) => creationRef(s.tasks, NAME), creationRefEqual);
      if (creation === null) return null;
      const stage = installStage({ id: NAME, placeholder: true, activity: "installing" }, creation, false);
      return stage.kind === "none" ? null : <InstallStageTab tab="overview" instanceId={NAME} stage={stage} />;
    }
    view = render(
      <Providers>
        <Probe />
        <KeptPlaceholder />
      </Providers>,
    );
    await flush();
    await create(NAME);
    const card = [...document.querySelectorAll("h2")].find((h) => h.textContent === "安装失败")?.closest("[data-pad]");
    if (card === undefined || card === null) throw new Error("失败时应有说明卡");

    click(button("查看这些文件"));
    await flush();
    seedMockDownloads(["locked.jar"]);
    click(button("已下载，重新检查"));
    await flush();
    click(button("重新安装"));
    await flush();
    expect(attempts).toBe(2);
    expect(document.body.contains(card)).toBe(true);
    expect(text()).toContain("安装完成后，此处将显示存档、Mod 与实例信息。");
    expect(document.querySelector("[data-sk-modal-layer][data-exiting]")).not.toBeNull();
  });

  it("概览：任务结束时安装横幅先把进度推满、停一拍；之后落地重扫回来之前，说明卡原位换成正在刷新，横幅退场，不整块换掉", async () => {
    await openCreating("overview");
    const card = [...document.querySelectorAll("h2")].find((h) => h.textContent === AVAILABLE_LATER)?.closest("[data-pad]");
    if (card === undefined || card === null) throw new Error("安装中应有说明卡");
    const task = launcher.state.tasks.find((t) => t.instanceId === NAME);
    if (task === undefined || task.status !== "running") throw new Error("新建任务应在进行中");
    act(() => emit(CORE_EVENT, { kind: "download", task_id: `${task.id}#1`, total: 40, finished: 20, bytes: 20_480, total_bytes: 40_960, speed: 1_048_576 }));
    await flush();
    const bars = () => [...document.querySelectorAll(`[role="progressbar"][aria-label="${TITLE}"]`)];
    const liveBars = () => bars().filter((bar) => bar.closest("[inert]") === null);
    expect(liveBars().map((bar) => bar.getAttribute("aria-valuenow"))).toEqual(["50"]);

    const release = holdScans();
    instances = [...instances, instanceDto(NAME, { loaders: fabric })];
    await act(async () => {
      install.resolve(installResult());
      await settle(20);
    });
    // 收尾这一拍：同一条横幅还在场、进度满格，速度停在完成前的值（后端完成时已把速度归零），说明卡还是装好后有什么
    expect(launcher.state.tasks.find((t) => t.id === task.id)?.status).toBe("done");
    expect(liveBars().map((bar) => bar.getAttribute("aria-valuenow"))).toEqual(["100"]);
    expect(text()).toContain(" · 1.0 MB/s · 共 40.0 KB");
    expect(text()).not.toContain(OVERVIEW_QUEUED);
    expect(text()).toContain("安装完成后，此处将显示存档、Mod 与实例信息。");
    expect(text()).not.toContain("安装任务已结束，正在刷新实例列表…");

    await act(async () => {
      await vi.advanceTimersByTimeAsync(COMPLETION_HOLD_S * 1000);
    });
    expect(text()).toContain("安装任务已结束，正在刷新实例列表…");
    expect(document.body.contains(card)).toBe(true);
    expect(bars()).toHaveLength(1);
    expect(liveBars()).toHaveLength(0);
    await act(async () => {
      release();
      await settle(20);
    });
  });

  describe("减少动画", () => {
    const bars = () => [...document.querySelectorAll('[role="progressbar"]')];
    const shown = (list: Element[]) => list.map((bar) => [bar.getAttribute("aria-label"), bar.getAttribute("aria-valuenow")]);
    const liveBars = () => bars().filter((bar) => bar.closest("[inert]") === null);
    const exitingBars = () => bars().filter((bar) => bar.closest("[inert]") !== null);

    /** 开着减少动画进概览、新建任务下到一半。 */
    async function halfway() {
      stubMatchMedia(true);
      await openCreating("overview");
      const task = launcher.state.tasks.find((t) => t.instanceId === NAME);
      if (task === undefined || task.status !== "running") throw new Error("新建任务应在进行中");
      act(() => emit(CORE_EVENT, { kind: "download", task_id: `${task.id}#1`, total: 40, finished: 20, bytes: 20_480, total_bytes: 40_960, speed: 1_048_576 }));
      await flush();
      expect(shown(liveBars())).toEqual([[TITLE, "50"]]);
      return task;
    }

    it("任务一完成横幅就退场；退场的那一条接着画这个已完成的任务（满格、完成前的速度），不翻回排队中", async () => {
      const task = await halfway();
      const release = holdScans();
      instances = [...instances, instanceDto(NAME, { loaders: fabric })];
      await act(async () => {
        install.resolve(installResult());
        await settle(20);
      });
      // 没有收尾那一拍：完成的同一次提交里横幅就撤下，说明卡直接换成正在刷新
      expect(launcher.state.tasks.find((t) => t.id === task.id)?.status).toBe("done");
      expect(text()).toContain("安装任务已结束，正在刷新实例列表…");
      expect(liveBars()).toEqual([]);
      expect(shown(exitingBars())).toEqual([[TITLE, "100"]]);
      expect(text()).toContain(" · 1.0 MB/s · 共 40.0 KB");
      expect(text()).not.toContain(OVERVIEW_QUEUED);
      await act(async () => {
        release();
        await settle(20);
      });
    });

    it("任务失败时退场的那一条不按满格画：失败没有推满这回事", async () => {
      await halfway();
      const release = holdScans();
      instances = [
        ...instances,
        instanceDto(NAME, {
          status: "broken",
          mc_version: null,
          java_major: null,
          incomplete: { kind: "install", outcome: "failed", started_at: NOW, spec: { mc_version: "1.21.1", loader: "fabric", loader_version: "0.16.10", optifine: null }, error: { code: "network_failed", message: "连接超时" } },
        }),
      ];
      await act(async () => {
        install.reject(new IpcError("network_failed", "连接超时"));
        await settle(20);
      });
      expect(liveBars()).toEqual([]);
      expect(exitingBars().map((bar) => bar.getAttribute("aria-valuenow"))).toEqual(["0"]);
      await act(async () => {
        release();
        await settle(20);
      });
    });
  });
});

describe("实例详情：整合包的更新与回滚借安装中的占用", () => {
  const PACK = { instanceId: ID, packName: "Fabulously Optimized" };
  const update = () =>
    launcher.actions.updateModpack({
      ...PACK,
      fromVersion: "6.4.1",
      target: { versionId: "fo-650", versionNumber: "6.5.0" },
      planDigest: "digest-1",
      confirmed: [],
      choices: { restore_missing: [], keep_missing: [], adopt_pack: [] },
    });
  const live = (el: Element) => el.closest("[inert]") === null;
  const installChips = () => [...document.querySelectorAll<HTMLElement>('section [class*="_heroChip_"]')].filter((el) => live(el) && /等待安装|安装中|更新中|回滚中|恢复配置中|处理中/.test(textOf(el)));
  /** 头图安装标签里的候选：第一条是正在显示的，后面是占宽的满格（同一说法与已暂停）。 */
  const tagOptions = () => {
    const [chip] = installChips();
    const slot = chip?.querySelector("[data-align]");
    if (slot === null || slot === undefined) throw new Error("头图上没有带百分比的安装标签");
    return [...slot.children].map(textOf);
  };
  const progress = (taskId: string) =>
    act(() => emit(CORE_EVENT, { kind: "download", task_id: `${taskId}#1`, total: 10, finished: 0, bytes: 40_000, total_bytes: 100_000, speed: 1_000 }));

  it.each([
    ["更新", "update_modpack", update, HERO_COPY.updating],
    ["回滚", "rollback_modpack", () => launcher.actions.rollbackModpack({ ...PACK, fromVersion: "6.5.0", toVersion: "6.4.1", backupId: "bk-641", allowUnlisted: false }), HERO_COPY.rollingBack],
    ["继续完成中断的更新", "finish_modpack_update", () => launcher.actions.finishModpackUpdate({ ...PACK, mode: "complete", pendingKind: "update", pendingFrom: "6.4.1", pendingTo: "6.5.0" }), HERO_COPY.updating],
    ["回到中断前的版本", "finish_modpack_update", () => launcher.actions.finishModpackUpdate({ ...PACK, mode: "revert", pendingKind: "update", pendingFrom: "6.4.1", pendingTo: "6.5.0" }), HERO_COPY.rollingBack],
    [
      "中断的改用配置回到中断前",
      "finish_modpack_update",
      () => launcher.actions.finishModpackUpdate({ ...PACK, mode: "revert", pendingKind: "adopt", pendingFrom: "6.4.1", pendingTo: "6.4.1" }),
      HERO_COPY.restoringConfig,
    ],
    ["继续完成中断的回滚", "finish_modpack_update", () => launcher.actions.finishModpackUpdate({ ...PACK, mode: "complete", pendingKind: "rollback", pendingFrom: "6.5.0", pendingTo: "6.4.1" }), HERO_COPY.rollingBack],
    ["中断的回滚回到中断前", "finish_modpack_update", () => launcher.actions.finishModpackUpdate({ ...PACK, mode: "revert", pendingKind: "rollback", pendingFrom: "6.5.0", pendingTo: "6.4.1" }), HERO_COPY.updating],
    ["不知道中断的是哪种操作", "finish_modpack_update", () => launcher.actions.finishModpackUpdate({ ...PACK, mode: "complete", pendingKind: "unknown", pendingFrom: null, pendingTo: "6.5.0" }), HERO_COPY.processing],
    ["补全（照旧）", "repair_instance", () => launcher.actions.repairInstance(ID), HERO_COPY.installing],
  ])("%s在跑：头图标签按任务写，按同一说法与已暂停的满格占宽", async (_name, command, start, label) => {
    ipc.overrides.set(command, () => new Promise(() => undefined));
    await open("overview");
    await act(async () => {
      await start();
      await settle(20);
    });
    const task = launcher.state.tasks.find((t) => t.instanceId === ID);
    if (task === undefined || task.status !== "running") throw new Error(`${command} 应在进行中`);
    progress(task.id);
    await flush();
    expect(installChips()).toHaveLength(1);
    expect(tagOptions()).toEqual([label("40%"), label("100%"), HERO_COPY.paused("100%")]);
  });

  it.each([
    ["更新", "update_modpack", update, ["modpack_sync_plan", "modpack_sync_fetch", "modpack_sync_apply"]],
    ["回滚", "rollback_modpack", () => launcher.actions.rollbackModpack({ ...PACK, fromVersion: "6.5.0", toVersion: "6.4.1", backupId: "bk-641", allowUnlisted: false }), ["modpack_sync_restore"]],
    ["中断后的收尾", "finish_modpack_update", () => launcher.actions.finishModpackUpdate({ ...PACK, mode: "complete", pendingKind: "update", pendingFrom: "6.4.1", pendingTo: "6.5.0" }), ["modpack_sync_resume"]],
  ])("%s的第一步到达、重扫报着 installing：标签照常画，不换成安装说明", async (_name, command, start, plan) => {
    ipc.overrides.set(command, () => new Promise(() => undefined));
    await open("overview");
    await act(async () => {
      await start();
      await settle(20);
    });
    const task = launcher.state.tasks.find((t) => t.instanceId === ID);
    if (task === undefined || task.status !== "running") throw new Error(`${command} 应在进行中`);
    // 后端占住实例之后才报第一步，第一步一到状态层重扫，扫到的就是 installing
    instances = instances.map((i) => (i.id === ID ? { ...i, activity: "installing" } : i));
    act(() => emit(CORE_EVENT, { kind: "phase", task_id: `${task.id}#1`, plan, index: 0 }));
    await flush();
    expect(launcher.state.instances.find((i) => i.id === ID)?.activity).toBe("installing");
    expect(text()).not.toContain(INSTALL_STAGE_COPY.landing);
    expect(text()).not.toContain(INSTALL_STAGE_COPY.title);
    // 概览照常画：安装横幅写着这条任务
    expect(document.querySelector(`[role="progressbar"][aria-label="${task.title}"]`)).not.toBeNull();
  });

  it("更新做完、落地重扫回来之前写「更新中 100%」，不翻回「等待安装」；重扫回来后退场", async () => {
    const pending = deferred<ModpackSyncOutcomeDto>();
    ipc.overrides.set("update_modpack", () => pending.promise);
    await open("overview");
    await act(async () => {
      await update();
      await settle(20);
    });
    const task = launcher.state.tasks.find((t) => t.instanceId === ID);
    if (task === undefined || task.status !== "running") throw new Error("更新任务应在进行中");
    progress(task.id);
    await flush();
    expect(tagOptions()[0]).toBe(HERO_COPY.updating("40%"));

    let release: (() => void) | null = null;
    const held = new Promise<void>((resolve) => {
      release = resolve;
    });
    ipc.overrides.set("list_instances", async () => {
      await held;
      return instances;
    });
    await act(async () => {
      pending.resolve(modpackSyncOutcomeDto({ instance_id: ID }));
      await settle(20);
    });
    expect(launcher.state.tasks.find((t) => t.id === task.id)?.status).toBe("done");
    expect(installChips()).toHaveLength(1);
    expect(tagOptions()[0]).toBe(HERO_COPY.updating("100%"));

    await act(async () => {
      if (release === null) throw new Error("挂起的重扫没有放行函数");
      release();
      await settle(20);
    });
    expect(installChips()).toHaveLength(0);
  });
});

describe("实例详情：导出整合包入口", () => {
  function exportItem(): HTMLElement {
    const item = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((el) => textOf(el) === "导出整合包…");
    if (item === undefined) throw new Error("菜单里没有「导出整合包」");
    return item;
  }

  async function tipOf(el: HTMLElement): Promise<string | null | undefined> {
    act(() => {
      el.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tipId = el.getAttribute("aria-describedby");
    if (tipId === null) throw new Error("「导出整合包」悬停后没有关联提示气泡");
    return document.getElementById(tipId)?.textContent;
  }

  it("菜单项排在「打开实例文件夹」之后、分隔线之前", async () => {
    await open("overview");
    click(button("更多操作"));
    const labels = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].map(textOf);
    expect(labels.indexOf("导出整合包…")).toBe(labels.indexOf("打开实例文件夹") + 1);
    expect(exportItem().getAttribute("aria-disabled")).toBeNull();
  });

  it.each<[string, Partial<InstanceDto>, string]>([
    ["补全进行中", { activity: "repairing" }, "安装任务正在写入此实例的文件夹，完成后才能导出"],
    ["正在重命名", { activity: "renaming" }, "正在重命名此实例，完成后才能导出"],
    ["正在删除", { activity: "deleting" }, "正在删除此实例"],
    ["文件不完整", { status: "broken", broken_reason: { kind: "missing_json" } }, "实例文件不完整，修复后才能导出"],
  ])("%s：菜单项带原因禁用，点了不读导出预览", async (_case, patch, reason) => {
    instances = instances.map((i) => (i.id === ID ? { ...i, ...patch } : i));
    await open("overview");
    click(button("更多操作"));
    const item = exportItem();
    expect(item.getAttribute("aria-disabled")).toBe("true");
    expect(await tipOf(item)).toBe(reason);
    click(item);
    await flush();
    expect(callsOf(ipc, "preview_modpack_export")).toEqual([]);
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  });

  it.each<[string, Partial<InstanceDto>]>([
    ["游戏运行中", { activity: "running" }],
    ["正在备份或恢复存档", { activity: "backing_up" }],
    ["正在装 Mod", { activity: "modifying" }],
  ])("%s：导出读的是此刻的文件，照常可用", async (_case, patch) => {
    instances = instances.map((i) => (i.id === ID ? { ...i, ...patch } : i));
    await open("overview");
    click(button("更多操作"));
    expect(exportItem().getAttribute("aria-disabled")).toBeNull();
  });

  it("本实例的补全任务排着队时同样禁用", async () => {
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    await open("overview");
    await act(async () => {
      await launcher.actions.repairInstance(ID);
      await settle();
    });
    click(button("更多操作"));
    const item = exportItem();
    expect(item.getAttribute("aria-disabled")).toBe("true");
    expect(await tipOf(item)).toBe("安装任务正在写入此实例的文件夹，完成后才能导出");
  });
});

describe("实例详情：工作目录与实例设置的占用", () => {
  // 打开 mods、saves、logs 这类工作子目录（缺了要先建）与写实例设置时后端会占住实例，与安装、补全、改名、删除互斥
  const folderReason = "安装任务正在写入此实例的文件夹，完成后才能打开";
  const settingsReason = "安装任务正在写入此实例的文件夹，完成后才能更改设置";
  const lastLog = (): LaunchLogDto => ({
    path: "latest.log",
    started_at: NOW - DAY,
    lines: [{ at: NOW - DAY, level: "info", source: "game", text: "第 0 行" }],
    omitted: 0,
    ended: { at: NOW - DAY + 60_000, outcome: "exited" },
  });
  const iconButton = (label: string) => {
    const found = [...document.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.getAttribute("aria-label") === label);
    if (found === undefined) throw new Error(`找不到图标按钮 ${label}`);
    return found;
  };
  /** 带原因禁用的图标按钮：名称只是标签，可聚焦、不是原生禁用，悬停后关联的提示气泡里写着原因。 */
  const expectLockedWith = async (el: HTMLButtonElement, reason: string) => {
    expect(el.disabled).toBe(false);
    expect(el.getAttribute("aria-disabled")).toBe("true");
    act(() => {
      el.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tipId = el.getAttribute("aria-describedby");
    if (tipId === null) throw new Error(`「${el.getAttribute("aria-label")}」悬停后没有关联提示气泡`);
    expect(document.getElementById(tipId)?.textContent).toContain(reason);
    act(() => {
      el.dispatchEvent(new PointerEvent("pointerout", { bubbles: true, relatedTarget: document.body }));
    });
  };

  beforeEach(() => {
    crash = report([{ category: "out_of_memory" }], NOW - 60_000);
    ipc.overrides.set("last_launch_log", () => lastLog());
  });

  it("补全进行中：打开 mods、存档、日志文件夹的按钮置灰并写明原因，点了不发命令；打开实例文件夹与单个存档照常", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, activity: "repairing" } : i));
    await open("overview");
    const saves = iconButton("打开存档文件夹");
    await expectLockedWith(saves, folderReason);
    click(saves);
    expect(iconButton("打开「新世界」所在文件夹").disabled).toBe(false);
    click(iconButton("打开「新世界」所在文件夹"));
    await flush();
    expect(callsOf(ipc, "open_folder")).toEqual([{ target: "world", id: ID, world: "w2" }]);

    click(byRole("tab", /^Mod/));
    await flush();
    const modsFolder = iconButton("打开 mods 文件夹");
    await expectLockedWith(modsFolder, folderReason);
    click(modsFolder);

    click(byRole("tab", /^日志与历史/));
    await flush();
    expect(text()).toContain("最近一次启动");
    const consoleFolder = iconButton("打开游戏日志文件夹");
    await expectLockedWith(consoleFolder, folderReason);
    click(consoleFolder);

    click(byRole("tab", /^崩溃诊断/));
    await flush();
    const logsFolder = iconButton("打开");
    await expectLockedWith(logsFolder, folderReason);
    click(logsFolder);

    click(button("更多操作"));
    const openInstance = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((el) => textOf(el) === "打开实例文件夹");
    if (openInstance === undefined) throw new Error("菜单里没有「打开实例文件夹」");
    expect(openInstance.getAttribute("aria-disabled")).toBeNull();
    click(openInstance);
    await flush();
    expect(callsOf(ipc, "open_folder").map((a) => a.target)).toEqual(["world", "instance"]);
  });

  it("补全进行中：设置页说明原因，立即保存的控件与 JVM 参数的保存都禁用，改了不发命令", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, activity: "repairing" } : i));
    await open("settings");
    expect(text()).toContain(settingsReason);
    const custom = byRole("radio", "为此实例单独设置");
    expect((custom as HTMLButtonElement).disabled).toBe(true);
    click(custom);
    const fullscreen = byRole("switch", "全屏启动");
    expect(fullscreen.getAttribute("aria-disabled")).toBe("true");
    click(fullscreen);
    expect(document.querySelector<HTMLInputElement>('input[aria-label="窗口宽度"]')?.disabled).toBe(true);
    expect(byRole("radio", "开启").hasAttribute("disabled")).toBe(true);
    const area = document.querySelector<HTMLTextAreaElement>('textarea[aria-label="JVM 参数"]');
    if (area === null) throw new Error("没有 JVM 参数框");
    typeInto(area, "-XX:+UseG1GC");
    const save = button("保存参数");
    expect(save.getAttribute("aria-disabled")).toBe("true");
    click(save);
    keydown(area, "Enter", { ctrlKey: true });
    // 补全会挪动实例目录：保存为默认同样带原因禁用
    const asTemplate = button("保存为默认");
    expect(asTemplate.getAttribute("aria-disabled")).toBe("true");
    click(asTemplate);
    await flush();
    expect(callsOf(ipc, "set_instance_settings")).toEqual([]);
    expect(callsOf(ipc, "save_instance_as_template")).toEqual([]);
  });

  it("补全进行中：Mod 标签的「检查更新」带原因禁用，点了不再查", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, activity: "repairing" } : i));
    await open("mods");
    // 检查更新会把反查到的身份回写卷宗，后端照改动 Mod 占住实例，与补全互斥
    const asked = callsOf(ipc, "check_updates").length;
    const check = button("检查更新");
    await expectLockedWith(check, "安装任务正在写入此实例的文件夹，完成后才能检查更新");
    click(check);
    await flush();
    expect(callsOf(ipc, "check_updates")).toHaveLength(asked);
  });

  it("崩溃诊断：补全进行中改实例设置的一键尝试带原因禁用", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, activity: "repairing" } : i));
    await open("crash");
    const raise = button("调到 6 GB");
    expect(raise.getAttribute("aria-disabled")).toBe("true");
    click(raise);
    await flush();
    expect(callsOf(ipc, "set_instance_settings")).toEqual([]);
  });

  it("后端正在改名这个实例：打开工作子目录与改设置同样提前禁用", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, activity: "renaming" } : i));
    await open("settings");
    expect(text()).toContain("正在重命名此实例，完成后才能更改设置");
    expect(byRole("switch", "全屏启动").getAttribute("aria-disabled")).toBe("true");
    click(byRole("tab", "概览"));
    await flush();
    await expectLockedWith(iconButton("打开存档文件夹"), "正在重命名此实例，完成后才能打开");
  });

  it("游戏运行中：打开这些文件夹与改实例设置照常可用", async () => {
    ipc.overrides.set("launch_game", () => ({ pid: 42 }));
    await open("overview");
    await act(async () => {
      await launcher.actions.launch(ID);
      await settle(20);
    });
    expect(sessionOf(launcher.state, ID)?.phase).toBe("running");
    click(iconButton("打开存档文件夹"));
    click(byRole("tab", /^Mod/));
    await flush();
    click(iconButton("打开 mods 文件夹"));
    click(byRole("tab", /^日志与历史/));
    await flush();
    click(iconButton("打开游戏日志文件夹"));
    click(byRole("tab", /^崩溃诊断/));
    await flush();
    click(iconButton("打开"));
    await flush();
    expect(callsOf(ipc, "open_folder")).toEqual([
      { target: "saves", id: ID, world: null },
      { target: "mods", id: ID, world: null },
      { target: "logs", id: ID, world: null },
      { target: "session_logs", id: ID, world: null },
    ]);
    click(byRole("tab", "设置"));
    await flush();
    expect(text()).toContain("游戏正在运行，此处的改动将在下次启动时生效。");
    click(byRole("switch", "全屏启动"));
    await flush();
    expect(callsOf(ipc, "set_instance_settings").map((a) => (a.settings as InstanceSettingsDto).fullscreen)).toEqual([true]);
  });
});

describe("实例详情：版本隔离说明", () => {
  it("跟随全局、策略本不隔离但后端已强制隔离：写清是实例文件夹里的内容留住了它，不写和策略相反的一句空话", async () => {
    instances = instances.map((i) => (i.id === "创造" ? { ...i, isolated: true } : i));
    await open("settings", "创造");
    expect(text()).toContain("此实例的文件夹中已有存档或 Mod，仍单独存放。");
    expect(text()).not.toContain("此实例独立存放存档与配置。");
    expect(text()).not.toContain("此实例与其他未隔离的实例共用存档与配置。");
  });

  it("跟随全局、策略本来就隔离：写独立存放，不提强制", async () => {
    instances = instances.map((i) => (i.id === "创造" ? { ...i, release_type: "snapshot", isolated: true } : i));
    await open("settings", "创造");
    expect(text()).toContain("此实例独立存放存档与配置。");
    expect(text()).not.toContain("仍单独存放");
  });

  it("后端也说不隔离时写共用", async () => {
    instances = instances.map((i) => (i.id === "创造" ? { ...i, isolated: false } : i));
    await open("settings", "创造");
    expect(text()).toContain("此实例与其他未隔离的实例共用存档与配置。");
  });

  it("设成关闭、但实例文件夹里已有存档或 Mod：后端仍然隔离，说明写实情，不写共用", async () => {
    settings = { ...settings, isolation: "disabled" };
    instances = instances.map((i) => (i.id === "创造" ? { ...i, isolated: true } : i));
    await open("settings", "创造");
    expect(text()).toContain("此实例的文件夹中已有存档或 Mod，仍单独存放。");
    expect(text()).not.toContain("与其他未隔离的实例共用 .minecraft 下的存档与配置。");
  });

  it("设成关闭且后端确实不隔离：写共用", async () => {
    settings = { ...settings, isolation: "disabled" };
    instances = instances.map((i) => (i.id === "创造" ? { ...i, isolated: false } : i));
    await open("settings", "创造");
    expect(text()).toContain("与其他未隔离的实例共用 .minecraft 下的存档与配置。");
  });
});

describe("实例详情：整合包没导入完", () => {
  beforeEach(() => {
    instances = instances.map((i) =>
      i.id === ID
        ? {
            ...i,
            status: "broken",
            incomplete: { kind: "modpack", outcome: "failed", started_at: NOW - DAY, spec: null, error: { code: "network_failed", message: "连接被重置" } },
            modpack: { platform: "curseforge", project_id: "285109", version_id: "4", name: "RLCraft", version: "2.9.3" },
          }
        : i,
    );
  });

  const NOTE = "整合包导入未完成，补全无法补回缺失的 Mod 与配置。请删除此实例后重新导入。";

  /** 此刻在场（不在退场中）的重新导入横幅的正文；没有这条横幅时报错。 */
  const reimportBody = (): string | null | undefined => {
    const title = [...document.querySelectorAll("div")].find((el) => el.childElementCount === 0 && el.textContent === "实例文件不完整，暂时无法启动" && el.closest("[inert]") === null);
    if (title === undefined) throw new Error("没有重新导入的横幅");
    return title.nextElementSibling?.textContent;
  };

  it("概览横幅与头图菜单不给补全，改为重新导入与删除", async () => {
    await open("overview");
    expect(reimportBody()).toBe(NOTE);
    expect(() => button("修复实例")).toThrow();
    click(button("更多操作"));
    const labels = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].map(textOf);
    expect(labels).not.toContain("补全游戏文件");
    expect(labels).toContain("重新导入整合包");
    act(() => document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
    click(button("重新导入"));
    expect(nav.route).toEqual({ page: "discover", kind: "modpack", open: { platform: "curseforge", projectId: "285109" } });
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
  });

  it("导入在写版本 JSON 之前就被中断：损坏原因是缺少版本 JSON，横幅正文照样是重新导入的说明，与导出的禁用原因同一句", async () => {
    instances = instances.map((i) =>
      i.id === ID
        ? {
            ...i,
            broken_reason: { kind: "missing_json" },
            unrepairable: { kind: "modpack" },
            mc_version: null,
          }
        : i,
    );
    await open("overview");
    expect(reimportBody()).toBe(NOTE);
    expect(text()).not.toContain("缺少版本 JSON");
    click(button("更多操作"));
    const exportItem = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((el) => textOf(el) === "导出整合包…");
    if (exportItem === undefined) throw new Error("菜单里没有「导出整合包」");
    act(() => {
      exportItem.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tipId = exportItem.getAttribute("aria-describedby");
    if (tipId === null) throw new Error("「导出整合包」悬停后没有关联提示气泡");
    expect(document.getElementById(tipId)?.textContent).toBe(NOTE);
  });

  it("头图启动胶囊写「重新导入整合包」，点了去发现页打开那个整合包，不发补全", async () => {
    await open("overview");
    expect(() => button("修复并启动")).toThrow();
    click(button("重新导入整合包"));
    await flush();
    expect(nav.route).toEqual({ page: "discover", kind: "modpack", open: { platform: "curseforge", projectId: "285109" } });
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
    expect(launcher.state.tasks).toEqual([]);
  });

  it("设置页的补全行换成重新导入", async () => {
    await open("settings");
    expect(() => button("补全")).toThrow();
    expect(text()).toContain("整合包导入未完成，补全无法补回缺失的 Mod 与配置。请删除此实例后重新导入。");
    click(button("重新导入"));
    expect(nav.route).toEqual({ page: "discover", kind: "modpack", open: { platform: "curseforge", projectId: "285109" } });
  });

  it("崩溃页本地库缺失的一键尝试：「补全游戏文件」带重新导入的说明禁用，点了不发补全", async () => {
    crash = report([{ category: "native_library_missing" }], NOW - 60_000);
    await open("crash");
    const repair = button("补全游戏文件");
    expect(repair.getAttribute("aria-disabled")).toBe("true");
    act(() => {
      repair.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tipId = repair.getAttribute("aria-describedby");
    if (tipId === null) throw new Error("「补全游戏文件」悬停后没有关联提示气泡");
    expect(document.getElementById(tipId)?.textContent).toBe("整合包导入未完成，补全无法补回缺失的 Mod 与配置。请删除此实例后重新导入。");
    click(repair);
    await flush();
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
  });
});

describe("实例详情：补全修不好的损坏实例", () => {
  const UNREPAIRABLE = "缺少版本 JSON，且未记录原先安装的内容";
  const live = (el: Element) => el.closest("[inert]") === null;

  /** 悬停后关联的提示气泡里的文字；没有关联气泡时报错。 */
  const tipOf = async (el: HTMLElement): Promise<string | null | undefined> => {
    act(() => {
      el.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tipId = el.getAttribute("aria-describedby");
    if (tipId === null) throw new Error(`「${textOf(el)}」悬停后没有关联提示气泡`);
    return document.getElementById(tipId)?.textContent;
  };

  beforeEach(() => {
    instances = instances.map((i) => (i.id === ID ? instanceDto(ID, { status: "broken", broken_reason: { kind: "missing_json" }, unrepairable: { kind: "no_record", rename_to: null }, mc_version: null }) : i));
  });

  it("概览横幅：标题不说暂时，正文是后端给的原因原文而不是损坏原因，不给「修复实例」，给「删除实例」", async () => {
    await open("overview");
    const title = [...document.querySelectorAll("div")].find((el) => el.childElementCount === 0 && el.textContent === "实例文件不完整，无法通过补全修复" && live(el));
    if (title === undefined) throw new Error("没有损坏横幅");
    expect(text()).not.toContain("暂时无法启动");
    expect(title.nextElementSibling?.textContent).toBe(UNREPAIRABLE);
    const banner = title.closest<HTMLElement>('[class*="_banner_"]');
    if (banner === null) throw new Error("损坏横幅的标题不在横幅里");
    expect([...banner.querySelectorAll("button")].map(textOf)).toEqual(["删除实例"]);
    expect(() => button("修复实例")).toThrow("找不到按钮");
  });

  it("实例信息的加载器写「未识别」，不写原版", async () => {
    await open("overview");
    const key = [...document.querySelectorAll("dt")].find((dt) => dt.textContent === "加载器");
    expect(key?.nextElementSibling?.textContent).toBe("未识别");
  });

  it("头图与概览的卡片都不按原版说：名称上面写「未识别」，Mod 卡写无法识别加载器，不给安装加载器", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, mod_count: 2 } : i));
    await open("overview");
    expect(textOf(document.querySelector<HTMLElement>('[class*="_heroEyebrow_"]') as HTMLElement).startsWith("未识别")).toBe(true);
    expect(text()).toContain("无法识别加载器，因此无法列出 Mod。");
    expect(text()).toContain("加载器未识别");
    expect(text()).not.toContain("原版");
    expect(() => button("安装加载器")).toThrow("找不到按钮");
  });

  it("Mod 页说明版本信息读不出来与原因，不说原版；给的「删除实例」与概览横幅同一个动作", async () => {
    await open("mods");
    expect(text()).toContain("无法读取此实例的版本信息");
    expect(text()).toContain(`无法识别加载器，因此无法列出 Mod。${UNREPAIRABLE}。`);
    expect(text()).not.toContain("原版实例不加载 Mod");
    expect(() => button("安装加载器")).toThrow("找不到按钮");
    expect(callsOf(ipc, "list_mods")).toEqual([]);
    click(button("删除实例"));
    await flush();
    expect(callsOf(ipc, "preview_instance_deletion")).toEqual([{ id: ID }]);
  });

  it("Mod 页：补全修得好的给「修复实例」，点了补全这个实例；补全进行中写正在补全，按钮带原因禁用", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, unrepairable: null } : i));
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    await open("mods");
    expect(text()).toContain("无法识别加载器，因此无法列出 Mod。缺少版本 JSON。");
    expect(() => button("删除实例")).toThrow("找不到按钮");
    click(button("修复实例"));
    await flush();
    expect(callsOf(ipc, "repair_instance")).toHaveLength(1);
    expect(callsOf(ipc, "repair_instance")[0]).toMatchObject({ id: ID });
    expect(text()).toContain("无法识别加载器，因此无法列出 Mod。实例正在补全文件。");
    expect(button("修复实例").getAttribute("aria-disabled")).toBe("true");
  });

  it("概览横幅的「删除实例」走删除确认：先问后端删除预览，确认框写着要删的实例，确认后删的就是它，不发补全", async () => {
    await open("overview");
    const title = [...document.querySelectorAll("div")].find((el) => el.childElementCount === 0 && el.textContent === "实例文件不完整，无法通过补全修复" && live(el));
    const banner = title === undefined ? null : title.closest<HTMLElement>('[class*="_banner_"]');
    if (banner === null) throw new Error("没有损坏横幅");
    const remove = button("删除实例", banner);
    expect(remove.getAttribute("aria-disabled")).toBeNull();
    click(remove);
    await flush();
    expect(callsOf(ipc, "preview_instance_deletion")).toEqual([{ id: ID }]);
    expect(dialog().querySelector("h2")?.textContent).toBe(`删除「${ID}」？`);
    expect(callsOf(ipc, "delete_instance")).toEqual([]);
    click(button("删除实例和 2 个存档", dialog()));
    await flush();
    expect(callsOf(ipc, "delete_instance")).toEqual([{ id: ID }]);
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
  });

  it("实例被别的实例当作基底时，概览横幅的「删除实例」带原因禁用：点了不问删除预览、不开确认框", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, activity: "inherited", used_by: "Fabric 整合" } : i));
    await open("overview");
    const title = [...document.querySelectorAll("div")].find((el) => el.childElementCount === 0 && el.textContent === "实例文件不完整，无法通过补全修复" && live(el));
    const banner = title === undefined ? null : title.closest<HTMLElement>('[class*="_banner_"]');
    if (banner === null) throw new Error("没有损坏横幅");
    const remove = button("删除实例", banner);
    expect(remove.getAttribute("aria-disabled")).toBe("true");
    expect(await tipOf(remove)).toBe("实例「Fabric 整合」正在使用它，结束后才能删除");
    const errorsBefore = launcher.state.toasts.filter((t) => t.tone === "error");
    click(remove);
    await flush();
    // 没占用时同一个按钮一点就问删除预览（见上一条）：这里没问、也没多出错误通知，说明点击在按钮上就被拦下了
    expect(callsOf(ipc, "preview_instance_deletion")).toEqual([]);
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(launcher.state.toasts.filter((t) => t.tone === "error")).toEqual(errorsBefore);
  });

  describe("修不好时按剩下的出路给按钮", () => {
    const UNREADABLE = `无法读取版本 JSON：文件 IO 失败: D:\\Games\\.minecraft\\versions\\${ID}\\${ID}.json：另一个程序正在使用此文件，进程无法访问。 (os error 32)`;
    const LOCKED = unreadableJson(`D:\\Games\\.minecraft\\versions\\${ID}\\${ID}.json`, "另一个程序正在使用此文件，进程无法访问。 (os error 32)");
    const RENAMABLE = "缺少版本 JSON，且未记录原先安装的内容。目录中有名为 1.20.1-NeoForge.json 的版本文件，将实例重命名为 1.20.1-NeoForge 后即可识别";
    // 有安装记录也修不好：读不出来时补全不照记录重装
    const INSTALL_RECORD: InstanceDto["incomplete"] = {
      kind: "install",
      outcome: "pending",
      started_at: NOW - DAY,
      spec: { mc_version: "1.21.1", loader: "fabric", loader_version: "0.16.10", optifine: null },
      error: null,
    };
    const unreadable = (over: Partial<InstanceDto> = {}) =>
      instanceDto(ID, { status: "broken", broken_reason: LOCKED, unrepairable: { kind: "unreadable" }, incomplete: INSTALL_RECORD, mc_version: null, ...over });
    const renamable = (over: Partial<InstanceDto> = {}) =>
      instanceDto(ID, { status: "broken", broken_reason: { kind: "missing_json" }, unrepairable: { kind: "no_record", rename_to: "1.20.1-NeoForge" }, mc_version: null, ...over });

    /** 标题为 title、此刻在场（不在退场中）的横幅的标题节点；没有时报错。 */
    const titleOf = (title: string): Element => {
      const el = [...document.querySelectorAll("div")].find((d) => d.childElementCount === 0 && d.textContent === title && live(d));
      if (el === undefined) throw new Error(`没有标题为「${title}」的横幅`);
      return el;
    };
    const bannerOf = (title: string): HTMLElement => {
      const banner = titleOf(title).closest<HTMLElement>('[class*="_banner_"]');
      if (banner === null) throw new Error(`「${title}」不在横幅里`);
      return banner;
    };
    const errorToasts = () => launcher.state.toasts.filter((t) => t.tone === "error").map((t) => [t.title, t.body]);

    // 扫描只重读版本 JSON、不动未完成标记：带着标记的读得出来以后照样判成要修复，提示不能说扫描就恢复
    it.each<[string, InstanceDto["incomplete"], string]>([
      ["没有未完成标记：扫描就能恢复", null, "请关闭占用该文件的程序或修复读取权限，重新扫描后即可恢复。"],
      ["带着新建的未完成标记：扫描后还要再修复一次", INSTALL_RECORD, "请关闭占用该文件的程序或修复读取权限，然后重新扫描。扫描后需要再修复一次。"],
      [
        "带着补全的未完成标记：同样要再修复一次",
        { kind: "repair", outcome: "failed", started_at: NOW - DAY, spec: null, error: { code: "network_failed", message: "下载失败" } },
        "请关闭占用该文件的程序或修复读取权限，然后重新扫描。扫描后需要再修复一次。",
      ],
    ])("无法读取版本 JSON、%s：标题说暂时无法启动、不说文件不完整，正文是后端原因接上这句提示，只给「重新扫描」", async (_name, incomplete, hint) => {
      instances = instances.map((i) => (i.id === ID ? unreadable({ incomplete }) : i));
      await open("overview");
      expect(titleOf("版本 JSON 读取失败，暂时无法启动").nextElementSibling?.textContent).toBe(`${UNREADABLE}。${hint}`);
      expect([...bannerOf("版本 JSON 读取失败，暂时无法启动").querySelectorAll("button")].map(textOf)).toEqual(["重新扫描"]);
      expect(text()).not.toContain("实例文件不完整");
      expect(text()).not.toContain("补全修不好");
      expect(() => button("修复实例")).toThrow("找不到按钮");
    });

    it("带着未完成标记的「重新扫描」：版本 JSON 读得出来了，标记还在，横幅换成要修复的那条，给「修复实例」", async () => {
      instances = instances.map((i) => (i.id === ID ? unreadable() : i));
      await open("overview");
      instances = instances.map((i) => (i.id === ID ? instanceDto(ID, { incomplete: INSTALL_RECORD }) : i));
      click(button("重新扫描", bannerOf("版本 JSON 读取失败，暂时无法启动")));
      await flush();
      expect(() => titleOf("版本 JSON 读取失败，暂时无法启动")).toThrow("没有标题为");
      expect(launcher.state.instances.find((i) => i.id === ID)?.status).toBe("broken");
      expect(button("修复实例", bannerOf("实例文件不完整，暂时无法启动")).getAttribute("aria-disabled")).toBeNull();
    });

    it("头图的损坏标签：读不出来的写「无法读取版本 JSON」，不写文件不完整；带改名目标的照旧写文件不完整", async () => {
      const heroChips = () => [...document.querySelectorAll<HTMLElement>('section [class*="_heroChip_"]')].filter(live).map(textOf);
      instances = instances.map((i) => (i.id === ID ? unreadable() : i));
      await open("overview");
      expect(heroChips()).toEqual(["无法读取版本 JSON"]);
      view?.unmount();
      instances = instances.map((i) => (i.id === ID ? renamable() : i));
      await open("overview");
      expect(heroChips()).toEqual(["文件不完整"]);
    });

    it("「重新扫描」重读实例列表：占用放开后读得出来了，横幅撤下，不报错", async () => {
      instances = instances.map((i) => (i.id === ID ? unreadable() : i));
      await open("overview");
      const scans = callsOf(ipc, "list_instances").length;
      const errorsBefore = errorToasts();
      instances = instances.map((i) => (i.id === ID ? instanceDto(ID) : i));
      click(button("重新扫描", bannerOf("版本 JSON 读取失败，暂时无法启动")));
      await flush();
      expect(callsOf(ipc, "list_instances")).toHaveLength(scans + 1);
      expect(() => titleOf("版本 JSON 读取失败，暂时无法启动")).toThrow("没有标题为");
      expect(launcher.state.instances.find((i) => i.id === ID)?.status).toBe("ready");
      expect(errorToasts()).toEqual(errorsBefore);
    });

    it("「重新扫描」读取失败：没回来时按钮转圈、再按不多扫一次；失败后按无法刷新实例列表报错，横幅留着，按钮又能按", async () => {
      instances = instances.map((i) => (i.id === ID ? unreadable() : i));
      await open("overview");
      const errorsBefore = errorToasts();
      const scans = callsOf(ipc, "list_instances").length;
      const pending = deferred<InstanceDto[]>();
      ipc.overrides.set("list_instances", () => pending.promise);
      const rescan = button("重新扫描", bannerOf("版本 JSON 读取失败，暂时无法启动"));
      click(rescan);
      await flush();
      expect(rescan.getAttribute("aria-busy")).toBe("true");
      click(rescan);
      await flush();
      // 状态层的重读不合并并发请求：点击漏过去的话这里会是两次
      expect(callsOf(ipc, "list_instances")).toHaveLength(scans + 1);
      await act(async () => {
        pending.reject(new IpcError("io", "游戏目录读不出来"));
        await settle(20);
      });
      expect(errorToasts()).toEqual([...errorsBefore, ["无法刷新实例列表", "游戏目录读不出来"]]);
      expect(button("重新扫描", bannerOf("版本 JSON 读取失败，暂时无法启动"))).toBe(rescan);
      expect(rescan.getAttribute("aria-busy")).toBeNull();
    });

    it("目录里有一份改个名就认得出的版本 JSON：先给「重命名为」，删除退到次一级；点了照改名流程改成那个名字，成了完好的实例", async () => {
      instances = instances.map((i) => (i.id === ID ? renamable() : i));
      ipc.overrides.set("rename_instance", (args) => {
        const to = String(args.newName);
        instances = instances.map((i) => (i.id === args.id ? instanceDto(to, { mc_version: "1.20.1", loaders: [{ kind: "neoforge", version: "47.1.106" }], java_major: 17 }) : i));
        return { id: to };
      });
      await open("overview");
      expect(titleOf("实例文件不完整，无法通过补全修复").nextElementSibling?.textContent).toBe(RENAMABLE);
      const banner = bannerOf("实例文件不完整，无法通过补全修复");
      expect([...banner.querySelectorAll("button")].map((b) => [textOf(b), b.dataset.variant])).toEqual([
        ["重命名为「1.20.1-NeoForge」", "secondary"],
        ["删除实例", "ghost"],
      ]);
      click(button("重命名为「1.20.1-NeoForge」", banner));
      await flush();
      expect(callsOf(ipc, "rename_instance")).toEqual([{ id: ID, newName: "1.20.1-NeoForge" }]);
      expect(toastTitles()).toContain("已重命名为「1.20.1-NeoForge」");
      expect(nav.route).toEqual({ page: "instance", id: "1.20.1-NeoForge", tab: "overview" });
      expect(() => titleOf("实例文件不完整，无法通过补全修复")).toThrow("没有标题为");
      expect(callsOf(ipc, "preview_instance_deletion")).toEqual([]);
    });

    it("改名失败：没回来时按钮转圈、再按不多发一次改名；失败后按无法重命名实例报错，横幅留着，改名按钮又能按", async () => {
      instances = instances.map((i) => (i.id === ID ? renamable() : i));
      const pending = deferred<{ id: string }>();
      ipc.overrides.set("rename_instance", () => pending.promise);
      await open("overview");
      const errorsBefore = errorToasts();
      const rename = button("重命名为「1.20.1-NeoForge」", bannerOf("实例文件不完整，无法通过补全修复"));
      click(rename);
      await flush();
      expect(rename.getAttribute("aria-busy")).toBe("true");
      click(rename);
      await flush();
      expect(callsOf(ipc, "rename_instance")).toEqual([{ id: ID, newName: "1.20.1-NeoForge" }]);
      await act(async () => {
        pending.reject(new IpcError("io", "目标文件夹被占用"));
        await settle(20);
      });
      expect(errorToasts()).toEqual([...errorsBefore, ["无法重命名实例", "目标文件夹被占用"]]);
      expect(rename.isConnected).toBe(true);
      expect(rename.getAttribute("aria-busy")).toBeNull();
      expect(nav.route).toEqual({ page: "instance", id: ID, tab: "overview" });
    });

    it("被别的实例当作基底时：「重命名为」与「删除实例」都带原因禁用，点了不改名、不开删除确认", async () => {
      instances = instances.map((i) => (i.id === ID ? renamable({ activity: "inherited", used_by: "Fabric 整合" }) : i));
      await open("overview");
      const banner = bannerOf("实例文件不完整，无法通过补全修复");
      const rename = button("重命名为「1.20.1-NeoForge」", banner);
      const remove = button("删除实例", banner);
      expect([rename.getAttribute("aria-disabled"), remove.getAttribute("aria-disabled")]).toEqual(["true", "true"]);
      expect(await tipOf(rename)).toBe("实例「Fabric 整合」正在使用它，结束后才能重命名");
      expect(await tipOf(remove)).toBe("实例「Fabric 整合」正在使用它，结束后才能删除");
      const errorsBefore = errorToasts();
      click(rename);
      click(remove);
      await flush();
      expect(callsOf(ipc, "rename_instance")).toEqual([]);
      expect(callsOf(ipc, "preview_instance_deletion")).toEqual([]);
      expect(document.querySelector('[role="dialog"]')).toBeNull();
      // 点击漏下去的话改名与删除预览照常发出（没占用时同一按钮会发，见上面的用例）；也不该多出错误通知
      expect(errorToasts()).toEqual(errorsBefore);
    });

    it("改名目标已被排队中的新建占着（盘上还没有它的目录）：「重命名为」带重名的原因禁用，点了不改名、不弹错误；删除照常能按", async () => {
      instances = instances.map((i) => (i.id === ID ? renamable() : i));
      ipc.overrides.set("install_version", () => new Promise(() => undefined));
      await open("overview");
      await act(async () => {
        await launcher.actions.createInstance({ name: "1.20.1-NeoForge", mcVersion: "1.21.1", loader: "vanilla", loaderVersion: null, cover: "cherry_planks" });
        await settle();
      });
      expect(launcher.state.instances.find((i) => i.id === "1.20.1-NeoForge")?.placeholder).toBe(true);
      const banner = bannerOf("实例文件不完整，无法通过补全修复");
      const rename = button("重命名为「1.20.1-NeoForge」", banner);
      // 带原因的禁用仍可聚焦，读屏读出不可用
      expect([rename.disabled, rename.getAttribute("aria-disabled")]).toEqual([false, "true"]);
      expect(await tipOf(rename)).toBe("已存在同名实例，请使用其他名称");
      const errorsBefore = errorToasts();
      click(rename);
      await flush();
      expect(callsOf(ipc, "rename_instance")).toEqual([]);
      // 状态层改名前的校验同样拦得住，但会弹「无法重命名实例」：没有新的错误通知才说明点击在按钮上就被拦下了
      expect(errorToasts()).toEqual(errorsBefore);
      expect(button("删除实例", banner).getAttribute("aria-disabled")).toBeNull();
    });

    // 名字改不成是状态容器发请求之前先拒的，锁放开了照样改不成：两样都在时说名字，不让玩家白等备份结束；与实例库横幅同一个先后
    it.each<[string, InstanceDto["activity"], boolean, string]>([
      ["正在备份存档、同时改名目标已被排队中的新建占着：说重名，不说等备份完成", "backing_up", true, "已存在同名实例，请使用其他名称"],
      ["只在备份存档：说等存档处理完成", "backing_up", false, "正在处理此实例的存档，完成后才能重命名"],
      ["只有改名目标被排队中的新建占着：说重名", null, true, "已存在同名实例，请使用其他名称"],
    ])("「重命名为」此刻改不成，%s；点了不改名", async (_name, activity, taken, reason) => {
      instances = instances.map((i) => (i.id === ID ? renamable({ activity }) : i));
      ipc.overrides.set("install_version", () => new Promise(() => undefined));
      await open("overview");
      if (taken) {
        await act(async () => {
          await launcher.actions.createInstance({ name: "1.20.1-NeoForge", mcVersion: "1.21.1", loader: "vanilla", loaderVersion: null, cover: "cherry_planks" });
          await settle();
        });
      }
      expect(launcher.state.instances.find((i) => i.id === ID)?.activity).toBe(activity);
      expect(launcher.state.instances.some((i) => i.id === "1.20.1-NeoForge")).toBe(taken);
      const rename = button("重命名为「1.20.1-NeoForge」", bannerOf("实例文件不完整，无法通过补全修复"));
      expect(rename.getAttribute("aria-disabled")).toBe("true");
      expect(await tipOf(rename)).toBe(reason);
      click(rename);
      await flush();
      expect(callsOf(ipc, "rename_instance")).toEqual([]);
    });
  });

  it("头图菜单的「补全游戏文件」带原因禁用，悬停写后端给的原因；点了不发补全、不留任务", async () => {
    await open("overview");
    click(button("更多操作"));
    const repair = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((el) => textOf(el) === "补全游戏文件");
    if (repair === undefined) throw new Error("菜单里没有「补全游戏文件」");
    expect(repair.getAttribute("aria-disabled")).toBe("true");
    expect(await tipOf(repair)).toBe(UNREPAIRABLE);
    click(repair);
    await flush();
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
    expect(launcher.state.tasks).toEqual([]);
  });

  it("崩溃页本地库缺失的一键尝试：「补全游戏文件」带后端给的原因禁用，点了不发补全", async () => {
    crash = report([{ category: "native_library_missing" }], NOW - 60_000);
    await open("crash");
    const repair = button("补全游戏文件");
    expect(repair.getAttribute("aria-disabled")).toBe("true");
    expect(await tipOf(repair)).toBe(UNREPAIRABLE);
    click(repair);
    await flush();
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
    expect(launcher.state.tasks).toEqual([]);
  });

  it("修得好的损坏实例照旧：崩溃页的「补全游戏文件」能点，发出补全", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, unrepairable: null } : i));
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    crash = report([{ category: "native_library_missing" }], NOW - 60_000);
    await open("crash");
    const repair = button("补全游戏文件");
    expect(repair.getAttribute("aria-disabled")).toBeNull();
    click(repair);
    await flush();
    expect(callsOf(ipc, "repair_instance").map((a) => a.id)).toEqual([ID]);
  });
});

describe("实例详情：损坏实例上进入存档、导出与移动的原因", () => {
  const LOST = "缺少版本 JSON，且未记录原先安装的内容";
  const REIMPORT = "整合包导入未完成，补全无法补回缺失的 Mod 与配置。请删除此实例后重新导入。";
  const UNREADABLE = `无法读取版本 JSON：文件 IO 失败: D:\\Games\\.minecraft\\versions\\${ID}\\${ID}.json：拒绝访问。 (os error 5)`;

  /** 悬停后关联的提示气泡里的文字；没有关联气泡时报错。 */
  const tipOf = async (el: HTMLElement): Promise<string | null | undefined> => {
    act(() => {
      el.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tipId = el.getAttribute("aria-describedby");
    if (tipId === null) throw new Error(`「${nameOf(el)}」悬停后没有关联提示气泡`);
    return document.getElementById(tipId)?.textContent;
  };
  const menuItem = (label: string): HTMLElement => {
    const item = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((el) => textOf(el) === label);
    if (item === undefined) throw new Error(`菜单里没有「${label}」`);
    return item;
  };

  it.each<[string, Partial<InstanceDto>, { enter: string; export: string; move: string }]>([
    [
      "补全修得好：照旧说修复后才能做",
      { status: "broken", broken_reason: { kind: "missing_json" } },
      { enter: "实例需要先修复", export: "实例文件不完整，修复后才能导出", move: "实例文件不完整，修复后才能移动" },
    ],
    [
      "补全修不好：不承诺修复，写明后端给的原因",
      { status: "broken", broken_reason: { kind: "missing_json" }, unrepairable: { kind: "no_record", rename_to: null }, mc_version: null },
      { enter: `实例文件不完整，无法通过补全修复：${LOST}`, export: `实例文件不完整，无法通过补全修复：${LOST}`, move: `实例文件不完整，无法通过补全修复：${LOST}` },
    ],
    [
      "整合包没导入完：指向重新导入",
      { incomplete: { kind: "modpack", outcome: "pending", started_at: NOW - DAY, spec: null, error: null } },
      { enter: REIMPORT, export: REIMPORT, move: REIMPORT },
    ],
    [
      "无法读取版本 JSON：不说文件不完整，直接用后端原因",
      {
        status: "broken",
        broken_reason: unreadableJson(`D:\\Games\\.minecraft\\versions\\${ID}\\${ID}.json`, "拒绝访问。 (os error 5)"),
        unrepairable: { kind: "unreadable" },
        mc_version: null,
      },
      { enter: UNREADABLE, export: UNREADABLE, move: UNREADABLE },
    ],
  ])("%s", async (_name, patch, expected) => {
    instances = instances.map((i) => (i.id === ID ? { ...i, ...patch } : i));
    await open("overview");
    const play = [...document.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.getAttribute("aria-label") === "进入「新世界」");
    if (play === undefined) throw new Error("找不到「进入「新世界」」");
    expect(play.getAttribute("aria-disabled")).toBe("true");
    // 图标按钮的提示气泡先写按钮名，再写禁用原因
    expect(await tipOf(play)).toBe(`进入「新世界」${expected.enter}`);
    // 点击漏进状态容器的话，启动拦截在发出 launch_game 之前就抛错，同样不启动，却会多一条启动失败的错误通知：
    // 没有新的错误通知才说明点击在按钮上就被拦下了
    const errorsBefore = launcher.state.toasts.filter((t) => t.tone === "error");
    click(play);
    await flush();
    expect(callsOf(ipc, "launch_game")).toEqual([]);
    expect(launcher.state.toasts.filter((t) => t.tone === "error")).toEqual(errorsBefore);

    click(button("更多操作"));
    for (const [label, reason] of [
      ["导出整合包…", expected.export],
      ["移动到其他游戏目录…", expected.move],
    ]) {
      const item = menuItem(label);
      expect(item.getAttribute("aria-disabled")).toBe("true");
      expect(await tipOf(item)).toBe(reason);
    }
  });
});

describe("实例详情：概览", () => {
  const LOST = "加载器自带的库 fabric-loader-0.16.10.jar 缺失或已损坏。该库只能由加载器安装器生成，需要重新安装加载器";

  it("启动败在加载器自带的库上：失败横幅给出重新安装加载器，点了排重装任务", async () => {
    ipc.overrides.set("launch_game", () => {
      throw new IpcError("loader_library_missing", LOST, { path: "D:/mc/libraries/fabric-loader-0.16.10.jar" });
    });
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    await open("overview");
    await act(async () => {
      await launcher.actions.launch(ID);
      await settle(20);
    });
    expect(text()).toContain("上次启动失败：加载器文件缺失");
    expect(text()).toContain("只能由加载器安装器生成");
    click(button("重新安装加载器"));
    await flush();
    expect(callsOf(ipc, "repair_instance")).toMatchObject([{ id: ID, reinstallLoader: true }]);
  });

  it("补全败在加载器自带的库上：修复横幅的按钮直接写重新安装加载器，不再是刚失败过的「修复实例」", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, incomplete: { kind: "repair", outcome: "failed", started_at: NOW, spec: null, error: { code: "loader_library_missing", message: LOST } } } : i));
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    await open("overview");
    expect(text()).toContain("实例文件不完整，暂时无法启动");
    expect(() => button("修复实例")).toThrow("找不到按钮");
    click(button("重新安装加载器"));
    await flush();
    expect(callsOf(ipc, "repair_instance")).toMatchObject([{ id: ID, reinstallLoader: true }]);
  });

  it("别的原因损坏：修复横幅仍是「修复实例」，命令不带 reinstallLoader", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, incomplete: { kind: "repair", outcome: "failed", started_at: NOW, spec: null, error: { code: "network_failed", message: "连接超时" } } } : i));
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    await open("overview");
    expect(() => button("重新安装加载器")).toThrow("找不到按钮");
    click(button("修复实例"));
    await flush();
    expect(callsOf(ipc, "repair_instance").map((a) => a.reinstallLoader)).toEqual([undefined]);
  });

  it("一个存档都没有：概览的存档数写「暂无存档」", async () => {
    ipc.overrides.set("list_instance_content", () => ({ ...contentDto(), worlds: [] }));
    await open("overview");
    expect(text()).toContain("暂无存档");
    expect(text()).not.toContain("世界 ·");
  });

  it("存档与截图都没有时：卡头只有标题，说明只在正文写一遍", async () => {
    ipc.overrides.set("list_instance_content", () => ({ ...contentDto(), worlds: [] }));
    ipc.overrides.set("list_screenshots", () => []);
    await open("overview");
    for (const [title, body] of [
      ["存档", "启动游戏并创建世界后，存档将显示在此处。"],
      ["截图", "在游戏中按 F2 截图后，截图将显示在此处。"],
    ]) {
      const heading = [...document.querySelectorAll("h3")].find((h) => h.textContent === title);
      const card = heading?.closest("[data-pad]");
      if (heading === undefined || card === undefined || card === null) throw new Error(`找不到${title}卡`);
      expect(heading.parentElement?.childElementCount).toBe(1);
      expect(textOf(card).split("将显示在此处")).toHaveLength(2);
      expect(textOf(card)).toContain(body);
    }
  });

  it("两列各自往下排：左列存档、Mod，右列实例信息、资源包，每列各自挂让位", async () => {
    await open("overview");
    const columns = [...document.querySelectorAll('[class*="_overviewColumn_"]')];
    expect(columns.map((column) => [...column.children].map((card) => card.querySelector("h3")?.textContent))).toEqual([
      ["存档", "Mod"],
      ["实例信息", "资源包与光影"],
    ]);
    expect(columns.map((column) => reflowed.get(column))).toEqual(["settle", "settle"]);
  });

  it("存档按最近游玩排序，极限模式标红；资源包与「资源」标签同序，启用的越优先越靠上，未启用的在后", async () => {
    ipc.overrides.set("list_instance_content", () => ({
      ...contentDto(),
      resource_packs: [
        { file_name: "Faithful.zip", is_dir: false, size_bytes: 10, modified_at: null, load_order: 1 },
        { file_name: "Old.zip", is_dir: false, size_bytes: 10, modified_at: null, load_order: null },
        { file_name: "Fresh.zip", is_dir: false, size_bytes: 10, modified_at: null, load_order: 2 },
      ],
    }));
    await open("overview");
    const rows = [...document.querySelectorAll("li")].map(textOf);
    const worldRows = rows.filter((r) => r.includes("世界"));
    expect(worldRows[0]).toContain("新世界");
    expect(worldRows[0]).toContain("最近");
    expect(worldRows[0]).toContain("极限 · 1 分钟前");
    expect(worldRows[1]).toContain("创造 · 10 天前");
    expect(text()).toContain("2 个存档 · 3.0 MB");
    expect(text()).toContain("Complementary.zip");
    expect(rows.filter((r) => r.includes("资源包 · "))).toEqual(["Fresh.zip资源包 · 已启用", "Faithful.zip资源包 · 已启用", "Old.zip资源包 · 未启用"]);
  });

  it("补全连跑两批下载：安装横幅的进度条第二批从当批进度重新走，不停在上一批的满格", async () => {
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    await open("overview");
    await act(async () => {
      await launcher.actions.repairInstance(ID);
      await settle(20);
    });
    const [task] = launcher.state.tasks;
    const bar = () => {
      const el = document.querySelector<HTMLElement>(`[role="progressbar"][aria-label="${task.title}"]`);
      if (el === null) throw new Error("安装横幅里没有进度条");
      return el;
    };
    act(() => emit(CORE_EVENT, { kind: "download", task_id: `${task.id}#1`, total: 3, finished: 3, bytes: 3_000, total_bytes: 3_000, speed: 1_000 }));
    await flush();
    expect(bar().getAttribute("aria-valuenow")).toBe("100");
    act(() => emit(CORE_EVENT, { kind: "download", task_id: `${task.id}#1`, total: 40, finished: 2, bytes: 5_000, total_bytes: 100_000, speed: 1_000 }));
    await flush();
    expect(bar().getAttribute("aria-valuenow")).toBe("5");
  });

  it("存档读得慢才出骨架，超过 10 秒追加「比平时慢」；读到后换成存档列表", async () => {
    const pending = deferred<InstanceContentDto>();
    ipc.overrides.set("list_instance_content", () => pending.promise);
    await open("overview");
    // 其余查询都已读完，骨架只会来自等着内容列表的存档卡、资源包卡与四格数据的存档格。
    // 前 300 ms 骨架照常占位、只是不可见（data-pending），数据一到也不会先 0 高再撑开
    const shown = () => [...document.querySelectorAll('[class*="_skeleton_"]')].filter((el) => el.closest("[data-pending]") === null).length;
    const placeholders = () => document.querySelectorAll("[aria-busy='true'] > [data-pending]").length;
    expect(shown()).toBe(0);
    expect(placeholders()).toBe(3);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(299);
    });
    expect(shown()).toBe(0);
    expect(placeholders()).toBe(3);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    expect(shown()).toBeGreaterThan(0);
    expect(placeholders()).toBe(0);
    expect(text()).not.toContain("比平时慢一些，仍在加载…");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10_000);
    });
    expect(text()).toContain("比平时慢一些，仍在加载…");
    await act(async () => {
      pending.resolve(contentDto());
      await settle(20);
    });
    expect(text()).toContain("2 个存档 · 3.0 MB");
    expect(text()).not.toContain("比平时慢一些，仍在加载…");
  });

  it("实例信息按生效值写 Java 与内存：自动挑到本机的 Java 21，跟随全局的固定 4 GB", async () => {
    await open("overview");
    expect(text()).toContain("自动 · Java 21 · 要求 21");
    expect(text()).toContain("4 GB · 跟随全局");
  });

  it("Java 与内存两格的值落在加载层里：值是那一层里的行内文字，由那一层出省略号", async () => {
    await open("overview");
    for (const label of ["Java", "最大内存"]) {
      const key = [...document.querySelectorAll("dt")].find((dt) => dt.textContent === label);
      const value = key?.nextElementSibling;
      if (value === undefined || value === null) throw new Error(`实例信息里没有 ${label} 一格`);
      const layer = [...value.querySelectorAll("div")].find((div) => /_kvLoaded_/.test(div.className));
      if (layer === undefined) throw new Error(`${label} 一格的值不在自己出省略号的那一层里`);
      expect(layer.closest("[aria-busy]")).toBeNull();
      expect([...layer.children].map((child) => child.tagName)).toEqual(["SPAN"]);
    }
  });

  it("存档无法读取：卡头不留副标题那一行空白，读到之前才占位", async () => {
    ipc.overrides.set("list_instance_content", () => {
      throw new IpcError("io", "saves 读不出来");
    });
    await open("overview");
    const heading = [...document.querySelectorAll("h3")].find((h) => h.textContent === "存档");
    const card = heading?.closest("[data-pad]");
    if (card === undefined || card === null) throw new Error("找不到存档卡");
    expect(card.textContent).toContain("saves 读不出来");
    expect(card.querySelector("[data-reserve]")).toBeNull();
  });

  it("头图的「上次崩溃」按实例列表里的崩溃时刻先画出来，不等崩溃报告", async () => {
    const pending = deferred<CrashReportDto | null>();
    ipc.overrides.set("last_crash", () => pending.promise);
    instances = instances.map((i) => (i.id === ID ? { ...i, last_crash_at: NOW - DAY, last_played_at: NOW - DAY } : i));
    await open("settings");
    expect(document.querySelector("section")?.textContent).toContain("上次崩溃");
    view?.unmount();
    instances = instances.map((i) => (i.id === ID ? { ...i, last_crash_at: NOW - 2 * DAY, last_played_at: NOW - DAY } : i));
    resetRecorderKeepOverrides();
    await open("settings");
    expect(document.querySelector("section")?.textContent).not.toContain("上次崩溃");
  });

  it("崩溃之后没再玩过：危险横幅与头图「上次崩溃」；之后正常玩过就不再提示", async () => {
    crash = report([{ category: "out_of_memory" }], NOW - 2 * DAY);
    await open("overview");
    expect(text()).toContain("上次启动崩溃 · 2 天前");
    expect(text()).toContain("日志指向内存不足，诊断中有可一键尝试的处理办法。");
    expect(text()).toContain("上次崩溃");
    view?.unmount();
    instances = instances.map((i) => (i.id === ID ? { ...i, last_played_at: NOW - DAY } : i));
    resetRecorderKeepOverrides();
    await open("overview");
    expect(text()).not.toContain("上次启动崩溃 · ");
  });

  it("补全装完：安装横幅推满进度后留到列表重读回来再走；这期间状态层手里还是补全前扫的那份，原先损坏的实例不冒出损坏横幅", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, status: "broken", broken_reason: { kind: "missing_json" } } : i));
    const repair = deferred<RepairResultDto>();
    ipc.overrides.set("repair_instance", () => repair.promise);
    const live = (el: Element) => el.closest("[inert]") === null;
    const bannerTitle = (title: string) => [...document.querySelectorAll("div")].filter((el) => el.childElementCount === 0 && el.textContent === title && live(el));
    const liveBars = () => [...document.querySelectorAll('[role="progressbar"]')].filter(live);
    const heroChips = () => [...document.querySelectorAll<HTMLElement>('section [class*="_heroChip_"]')].filter(live).map(textOf);
    await open("overview");
    expect(bannerTitle("实例文件不完整，暂时无法启动")).toHaveLength(1);

    await act(async () => {
      await launcher.actions.repairInstance(ID);
      await settle(20);
    });
    const task = launcher.state.tasks.find((t) => t.instanceId === ID);
    if (task === undefined || task.status !== "running") throw new Error("补全任务应在进行中");
    act(() => emit(CORE_EVENT, { kind: "download", task_id: `${task.id}#1`, total: 40, finished: 30, bytes: 30_720, total_bytes: 40_960, speed: 2_097_152 }));
    await flush();
    expect(bannerTitle(task.title)).toHaveLength(1);
    expect(bannerTitle("实例文件不完整，暂时无法启动")).toHaveLength(0);

    // 装完之后的列表重读挂起：状态层这时只有补全之前扫的那份（损坏）
    let release: (() => void) | null = null;
    const held = new Promise<void>((resolve) => {
      release = resolve;
    });
    ipc.overrides.set("list_instances", async () => {
      await held;
      return instances;
    });
    instances = instances.map((i) => (i.id === ID ? { ...i, status: "ready", broken_reason: null } : i));
    await act(async () => {
      repair.resolve({ reinstalled: false, libraries: 40, assets: 0, natives: 0 });
      await settle(20);
    });
    expect(launcher.state.tasks.find((t) => t.id === task.id)?.status).toBe("done");
    expect(bannerTitle(task.title)).toHaveLength(1);
    expect(bannerTitle("实例文件不完整，暂时无法启动")).toHaveLength(0);
    expect(liveBars().map((bar) => bar.getAttribute("aria-valuenow"))).toContain("100");
    expect(text()).toContain(" · 2.0 MB/s · 共 40.0 KB");

    // 收尾过了、重读还没回来：实例照旧按安装中派生，安装横幅接着按满格画，损坏横幅与头图的「文件不完整」都不冒出来。
    // 头图标签在这一段不写百分比：补全不按新建那样写「安装中 100%」
    await act(async () => {
      await vi.advanceTimersByTimeAsync(COMPLETION_HOLD_S * 1000);
    });
    expect(bannerTitle(task.title)).toHaveLength(1);
    expect(liveBars().map((bar) => bar.getAttribute("aria-valuenow"))).toContain("100");
    expect(bannerTitle("实例文件不完整，暂时无法启动")).toHaveLength(0);
    expect(heroChips()).not.toContain("文件不完整");
    expect(heroChips().join()).not.toContain("100%");
    // 重读回来：安装横幅退场，也没有损坏横幅
    await act(async () => {
      if (release === null) throw new Error("挂起的重读没有放行函数");
      release();
      await settle(20);
    });
    expect(bannerTitle(task.title)).toHaveLength(0);
    expect(bannerTitle("实例文件不完整，暂时无法启动")).toHaveLength(0);
    expect(heroChips()).not.toContain("文件不完整");
  });

  it("减少动画：补全一完成安装横幅就退场，退场的那一条按满格画这个已完成的任务，不翻回排队中", async () => {
    stubMatchMedia(true);
    const repair = deferred<RepairResultDto>();
    ipc.overrides.set("repair_instance", () => repair.promise);
    const bars = () => [...document.querySelectorAll('[role="progressbar"]')];
    const shown = (list: Element[]) => list.map((bar) => [bar.getAttribute("aria-label"), bar.getAttribute("aria-valuenow")]);
    await open("overview");
    await act(async () => {
      await launcher.actions.repairInstance(ID);
      await settle(20);
    });
    const task = launcher.state.tasks.find((t) => t.instanceId === ID);
    if (task === undefined || task.status !== "running") throw new Error("补全任务应在进行中");
    act(() => emit(CORE_EVENT, { kind: "download", task_id: `${task.id}#1`, total: 40, finished: 30, bytes: 30_720, total_bytes: 40_960, speed: 2_097_152 }));
    await flush();
    expect(shown(bars())).toEqual([[task.title, "75"]]);
    // 横幅是概览挂上之后才出现的一项，先停在看不见的起点，画出第一帧之后才淡入；还没起步就撤掉的不播退场、当场移除。
    // 先推几帧让它淡入起步，完成时才有一段退场可看
    const item = bars()[0].closest('[class*="_banner_"]')?.parentElement;
    if (item === null || item === undefined) throw new Error("安装横幅没有出入场的包裹层");
    expect(item.style.opacity).toBe("0");
    await stepFrames(3);
    expect(Number(item.style.opacity)).toBeGreaterThan(0);

    await act(async () => {
      repair.resolve({ reinstalled: false, libraries: 40, assets: 0, natives: 0 });
      await settle(20);
    });
    expect(launcher.state.tasks.find((t) => t.id === task.id)?.status).toBe("done");
    expect(item.isConnected).toBe(true);
    expect(item.hasAttribute("inert")).toBe(true);
    expect(bars().filter((bar) => bar.closest("[inert]") === null)).toEqual([]);
    expect(shown(bars().filter((bar) => bar.closest("[inert]") !== null))).toEqual([[task.title, "100"]]);
    expect(text()).toContain(" · 2.0 MB/s · 共 40.0 KB");
    expect(text()).not.toContain("安装任务排队中");
  });

  it("减少动画：补全装完、列表重读还没回来时，原先损坏的实例照旧按安装中画，不在这一段冒出损坏横幅", async () => {
    stubMatchMedia(true);
    instances = instances.map((i) => (i.id === ID ? { ...i, status: "broken", broken_reason: { kind: "missing_json" } } : i));
    const repair = deferred<RepairResultDto>();
    ipc.overrides.set("repair_instance", () => repair.promise);
    const live = (el: Element) => el.closest("[inert]") === null;
    const bannerTitle = (title: string) => [...document.querySelectorAll("div")].filter((el) => el.childElementCount === 0 && el.textContent === title && live(el));
    await open("overview");
    expect(bannerTitle("实例文件不完整，暂时无法启动")).toHaveLength(1);
    await act(async () => {
      await launcher.actions.repairInstance(ID);
      await settle(20);
    });
    const task = launcher.state.tasks.find((t) => t.instanceId === ID);
    if (task === undefined || task.status !== "running") throw new Error("补全任务应在进行中");

    let release: (() => void) | null = null;
    const held = new Promise<void>((resolve) => {
      release = resolve;
    });
    ipc.overrides.set("list_instances", async () => {
      await held;
      return instances;
    });
    instances = instances.map((i) => (i.id === ID ? { ...i, status: "ready", broken_reason: null } : i));
    await act(async () => {
      repair.resolve({ reinstalled: false, libraries: 40, assets: 0, natives: 0 });
      await settle(20);
    });
    // 减少动画没有收尾那一拍：任务完成的这一刻到重读回来之间，横幅照旧是安装横幅、按满格画
    expect(launcher.state.tasks.find((t) => t.id === task.id)?.status).toBe("done");
    expect(bannerTitle(task.title)).toHaveLength(1);
    expect(bannerTitle("实例文件不完整，暂时无法启动")).toHaveLength(0);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(COMPLETION_HOLD_S * 1000);
    });
    expect(bannerTitle(task.title)).toHaveLength(1);
    expect(bannerTitle("实例文件不完整，暂时无法启动")).toHaveLength(0);
    await act(async () => {
      if (release === null) throw new Error("挂起的重读没有放行函数");
      release();
      await settle(20);
    });
    expect(bannerTitle(task.title)).toHaveLength(0);
    expect(bannerTitle("实例文件不完整，暂时无法启动")).toHaveLength(0);
  });

  it("安装横幅的速度到点补字：只重画速度那一段文字，进度条连同横幅都不重渲染", async () => {
    const MB = 1024 * 1024;
    const repair = deferred<RepairResultDto>();
    ipc.overrides.set("repair_instance", () => repair.promise);
    await open("overview");
    await act(async () => {
      await launcher.actions.repairInstance(ID);
      await settle(20);
    });
    const task = launcher.state.tasks.find((t) => t.instanceId === ID);
    if (task === undefined || task.status !== "running") throw new Error("补全任务应在进行中");
    const progress = (speed: number) =>
      act(() => {
        emit(CORE_EVENT, { kind: "download", task_id: `${task.id}#1`, total: 40, finished: 30, bytes: 30_720, total_bytes: 40_960, speed });
      });
    // 从 0 起步的速度直接换上；同一拍里再报一个快得多的，字先停在上一拍
    progress(2 * MB);
    progress(6 * MB);
    expect(text()).toContain(" · 2.0 MB/s · 共 40.0 KB");
    const before = barRenders.get(task.title);
    if (before === undefined) throw new Error("安装横幅没有画进度条");
    act(() => void vi.advanceTimersByTime(SPEED_REFRESH_MS));
    // 间隔满时补上平滑后的值：6 - (6 - 2) * e^-0.5 ≈ 3.57 MB/s
    expect(text()).toContain(" · 3.6 MB/s · 共 40.0 KB");
    expect(barRenders.get(task.title)).toBe(before);
  });

  it("停在页面上又玩了一局、正常退出：实例列表重读出上次游玩之前，横幅与头图的「上次崩溃」不再亮回来", async () => {
    crash = report([{ category: "out_of_memory" }], NOW - 2 * DAY);
    ipc.overrides.set("launch_game", () => ({ pid: 42 }));
    // 退场中的横幅与标签还挂在文档里，那一层带 inert，不算在场
    const live = (el: Element) => el.closest("[inert]") === null;
    const bannerTitles = () => [...document.querySelectorAll("div")].filter((el) => el.childElementCount === 0 && textOf(el).startsWith("上次启动崩溃 · ") && live(el));
    const heroMarks = () => [...document.querySelectorAll('section [class*="_heroChip_"]')].filter((el) => textOf(el) === "上次崩溃" && live(el));
    await open("overview");
    expect(bannerTitles()).toHaveLength(1);
    expect(heroMarks()).toHaveLength(1);

    await act(async () => {
      await launcher.actions.launch(ID);
      await settle(20);
    });
    const run = sessionOf(launcher.state, ID);
    expect(run?.phase).toBe("running");
    if (run === null) throw new Error("启动后应有会话");
    expect(bannerTitles()).toHaveLength(0);
    expect(heroMarks()).toHaveLength(0);

    // 退出后的实例列表重读挂起：上次游玩还是崩溃那一局的时刻
    let release: (() => void) | null = null;
    const held = new Promise<void>((resolve) => {
      release = resolve;
    });
    ipc.overrides.set("list_instances", async () => {
      await held;
      return instances;
    });
    instances = instances.map((i) => (i.id === ID ? { ...i, last_played_at: Date.now() } : i));
    act(() => emit(GAME_EXIT_EVENT, { session_id: run.taskId, version_id: ID, exit_code: 0, crashed: false, killed: false, duration_ms: 3 * 60_000 }));
    await flush();
    expect(sessionOf(launcher.state, ID)?.phase).toBe("stopped");
    expect(launcher.state.instances.find((i) => i.id === ID)?.lastPlayedAt).toBe(NOW - 2 * DAY);
    expect(bannerTitles()).toHaveLength(0);
    expect(heroMarks()).toHaveLength(0);

    await act(async () => {
      if (release === null) throw new Error("挂起的重读没有放行函数");
      release();
      await settle(20);
    });
    expect(launcher.state.instances.find((i) => i.id === ID)?.lastPlayedAt).not.toBe(NOW - 2 * DAY);
    expect(bannerTitles()).toHaveLength(0);
    expect(heroMarks()).toHaveLength(0);
  });

  it("崩溃报告晚到：横幅按列表里的崩溃时刻先画出来、正文写正在读取，报告到了原位换成诊断，不再晚一步插进顶上", async () => {
    const pending = deferred<CrashReportDto | null>();
    ipc.overrides.set("last_crash", () => pending.promise);
    instances = instances.map((i) => (i.id === ID ? { ...i, last_crash_at: NOW - 2 * DAY, last_played_at: NOW - 3 * DAY } : i));
    await open("overview");
    const title = [...document.querySelectorAll("div")].find((el) => el.childElementCount === 0 && el.textContent === "上次启动崩溃 · 2 天前");
    if (title === undefined) throw new Error("报告没到时就该有崩溃横幅");
    expect(text()).toContain("正在读取崩溃报告…");

    await act(async () => {
      pending.resolve(report([{ category: "out_of_memory" }], NOW - 2 * DAY));
      await settle(20);
    });
    expect(document.body.contains(title)).toBe(true);
    expect(text()).toContain("日志指向内存不足，诊断中有可一键尝试的处理办法。");
    expect(text()).not.toContain("正在读取崩溃报告…");
  });

  it("崩溃报告读出来是空的：不留一条正在读取的横幅", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, last_crash_at: NOW - 2 * DAY, last_played_at: NOW - 3 * DAY } : i));
    await open("overview");
    const live = [...document.querySelectorAll("div")].filter((el) => el.textContent === "正在读取崩溃报告…" && el.closest("[inert]") === null);
    expect(live).toEqual([]);
  });

  it("存档读到之前按实例列表里的存档数占位：多于 5 个时占 5 行加展开钮那一栏，没有存档时占空状态的轮廓", async () => {
    const card = () => {
      const heading = [...document.querySelectorAll("h3")].find((h) => h.textContent === "存档");
      const found = heading?.closest("[data-pad]");
      if (found === undefined || found === null) throw new Error("找不到存档卡");
      return found;
    };
    const pending = deferred<InstanceContentDto>();
    ipc.overrides.set("list_instance_content", () => pending.promise);
    instances = instances.map((i) => (i.id === ID ? { ...i, world_count: 7 } : i));
    await open("overview");
    const placeholder = card().querySelector("[aria-busy='true'] > [data-pending]");
    if (placeholder === null) throw new Error("存档卡读到之前没有占位");
    expect(placeholder.querySelectorAll('[class*="_row_"]')).toHaveLength(5);
    expect(placeholder.querySelectorAll('[class*="_cardFoot_"]')).toHaveLength(1);
    // 副标题那一行先占着
    expect(card().querySelector("[data-reserve]")).not.toBeNull();
    // 等待期里读到：还没显出来的占位同一次提交就离开文档，不叠在内容上淡出（下面几处只数可见骨架的写法靠的就是这一点）
    await act(async () => {
      pending.resolve(contentDto());
      await settle(20);
    });
    expect(document.body.contains(placeholder)).toBe(false);
    expect(card().querySelector("[data-pending]")).toBeNull();
    view?.unmount();

    instances = instances.map((i) => (i.id === ID ? { ...i, world_count: 0 } : i));
    const next = deferred<InstanceContentDto>();
    ipc.overrides.set("list_instance_content", () => next.promise);
    resources.clear();
    resetRecorderKeepOverrides();
    await open("overview");
    const empty = card().querySelector("[aria-busy='true'] > [data-pending]");
    expect(empty?.querySelectorAll('[class*="_emptySkeleton_"]')).toHaveLength(1);
    expect(empty?.querySelectorAll('[class*="_row_"]')).toHaveLength(0);
    // 读到后也没有副标题，不先占一行再收回去
    expect(card().querySelector("[data-reserve]")).toBeNull();
  });

  it("资源包与光影读到之前按实例列表里的资源包数占位：光影一行加每个资源包一行，读到之后行数不变；没有资源包或数不出来时占两行", async () => {
    const card = () => {
      const heading = [...document.querySelectorAll("h3")].find((h) => h.textContent === "资源包与光影");
      const found = heading?.closest("[data-pad]");
      if (found === undefined || found === null) throw new Error("找不到资源包与光影卡");
      return found;
    };
    const placeholderRows = () => {
      const placeholder = card().querySelector("[aria-busy='true'] > [data-pending]");
      if (placeholder === null) throw new Error("资源包与光影卡读到之前没有占位");
      return placeholder.querySelectorAll('[class*="_row_"]').length;
    };
    const packs = ["Faithful.zip", "旧材质", "Stay True.zip", "Fresh Animations.zip"].map((file_name, i) => ({
      file_name,
      is_dir: !file_name.endsWith(".zip"),
      size_bytes: 10,
      modified_at: null,
      load_order: i === 1 ? null : i + 1,
    }));
    const pending = deferred<InstanceContentDto>();
    ipc.overrides.set("list_instance_content", () => pending.promise);
    instances = instances.map((i) => (i.id === ID ? { ...i, resource_pack_count: packs.length } : i));
    await open("overview");
    expect(placeholderRows()).toBe(5);
    await act(async () => {
      pending.resolve({ ...contentDto(), resource_packs: packs });
      await settle(20);
    });
    expect(card().querySelector("[data-pending]")).toBeNull();
    const rows = [...card().querySelectorAll("li")].filter((li) => li.closest("[inert]") === null);
    expect(rows).toHaveLength(5);
    expect(rows.map(textOf).filter((t) => t.includes("资源包"))).toHaveLength(4);

    for (const [count, expected] of [
      [0, 2],
      [null, 2],
    ] as const) {
      view?.unmount();
      instances = instances.map((i) => (i.id === ID ? { ...i, resource_pack_count: count } : i));
      ipc.overrides.set("list_instance_content", () => new Promise<InstanceContentDto>(() => undefined));
      resources.clear();
      resetRecorderKeepOverrides();
      await open("overview");
      expect(placeholderRows(), `资源包数 ${String(count)}`).toBe(expected);
    }
  });

  it("头图的启动胶囊、更多钮在同一行，这一行按胶囊的 morph 弹簧让位；更多钮直接以提示气泡宿主排在行里，不另垫一层盒子", async () => {
    await open("overview");
    const capsule = document.querySelector(`[role="group"][aria-label="启动「${ID}」"]`);
    const row = capsule?.closest("[data-reflow-skip]")?.parentElement;
    if (row === undefined || row === null) throw new Error("找不到启动胶囊所在的行");
    expect(reflowed.get(row)).toBe("morph");
    // 宿主是 display: contents，让位越过它直接挪里面的按钮：行的直接子项就是宿主，按钮是宿主的直接子项。
    // 图钉在最窄一档并进更多菜单，测试环境的窗口就是这一档；宽档里它与更多钮是同一种图标钮、同一种排法
    const more = button("更多操作", row);
    const slot = [...row.children].find((child) => child.contains(more));
    if (slot === undefined) throw new Error("更多钮不在胶囊那一行里");
    expect(slot.hasAttribute("data-tooltip-host")).toBe(true);
    expect(more.parentElement).toBe(slot);
    // 名称、标签所在的文字列也是这一行的直接子项：胶囊变宽时它变窄，文字列变高时它在行里重新居中
    expect([...row.children].some((child) => child.querySelector("h1") !== null)).toBe(true);
  });

  it("胶囊的形变一起步，头图这一行当场补跑让位：图钉与更多钮跟胶囊左缘同一刻起步，不等尺寸观察；尺寸观察随后报到时不再起第二段", async () => {
    // 图钉只在不是最窄一档时排在行里
    vi.stubGlobal("innerWidth", 1200);
    // 胶囊变宽多少随机取：图钉与更多钮各被往左挤这么多。尺寸观察报到之前假时钟走多少也随机
    const grow = 100 + Math.round(Math.random() * 200);
    const resizeAfter = 1 + Math.round(Math.random() * 14);
    const played: { el: Element; frames: Keyframe[]; animation: StubAnimation }[] = [];
    // jsdom 没有 Web Animations，装上之后让位才开始观察，所以要在挂载之前装
    Object.defineProperty(HTMLElement.prototype, "animate", {
      configurable: true,
      value: fakeAnimate((el, frames, _options, animation) => played.push({ el, frames, animation })),
    });
    onTestFinished(() => {
      delete (HTMLElement.prototype as { animate?: unknown }).animate;
    });
    // 启动一直不返回：胶囊停在加载面
    ipc.overrides.set("launch_game", () => new Promise(() => undefined));
    await open("overview");

    const capsule = document.querySelector<HTMLElement>(`[role="group"][aria-label="启动「${ID}」"]`);
    const row = capsule?.closest("[data-reflow-skip]")?.parentElement;
    if (capsule === null || row === null || row === undefined) throw new Error("找不到启动胶囊所在的行");
    const pin = button("固定到侧栏", row);
    const more = button("更多操作", row);
    // jsdom 不做布局：胶囊外框的宽度（布局动画据此认出它变宽），与两枚图标钮在行里的位置（行宽定死、胶囊贴右，
    // 文字列吸收宽度变化），都按胶囊展开与否给出
    const ROW_WIDTH = 900;
    const ICON = 48;
    const GAP = 12;
    const width = () => (capsule.hasAttribute("data-expanded") ? 148 + grow : 148);
    const leftOf = new Map<HTMLElement, () => number>([
      [more, () => ROW_WIDTH - width() - GAP - ICON],
      [pin, () => ROW_WIDTH - width() - 2 * (GAP + ICON)],
    ]);
    capsule.getBoundingClientRect = () => {
      const w = width();
      return { left: ROW_WIDTH - w, top: 0, right: ROW_WIDTH, bottom: 56, width: w, height: 56, x: ROW_WIDTH - w, y: 0, toJSON: () => ({}) } as DOMRect;
    };
    vi.spyOn(HTMLElement.prototype, "offsetParent", "get").mockImplementation(function (this: HTMLElement) {
      return leftOf.has(this) ? row : null;
    });
    vi.spyOn(HTMLElement.prototype, "offsetLeft", "get").mockImplementation(function (this: HTMLElement) {
      const left = leftOf.get(this);
      return left === undefined ? 0 : left();
    });
    // 提示气泡的宿主在模块样式里是 display: contents，jsdom 读不到模块样式
    for (const icon of [pin, more]) {
      const host = icon.parentElement;
      if (host === null || !host.hasAttribute("data-tooltip-host")) throw new Error("图标钮外面应是提示气泡的宿主");
      host.style.display = "contents";
    }
    // 尺寸观察开始观察时先报一次：让位记下起点
    sizes.resize(row, 0);
    const slides = (el: Element) => played.filter((p) => p.el === el);
    expect([slides(pin), slides(more)]).toEqual([[], []]);

    click(button("启动游戏", capsule));
    expect(capsule.hasAttribute("data-expanded")).toBe(true);
    // 布局在提交后的微任务里冲刷，形变在那时起步；这之前假时钟不走、一帧也没走，尺寸观察也还没报
    const morphAt = performance.now();
    await act(async () => {
      await Promise.resolve();
    });
    for (const icon of [pin, more]) {
      expect(slides(icon)).toHaveLength(1);
      const [slide] = slides(icon);
      expect(String(slide.frames[0].translate)).toBe(`${grow}px 0px`);
      expect([slide.animation.startTime, slide.animation.fill, slide.animation.playState]).toEqual([morphAt, "backwards", "running"]);
    }

    // 尺寸观察要到下一帧的渲染步骤才报：位置已在形变起步时记过，不再起一段
    await act(async () => {
      await vi.advanceTimersByTimeAsync(resizeAfter);
    });
    sizes.resize(row, 0);
    expect([slides(pin).length, slides(more).length]).toEqual([1, 1]);
  });

  it("全局关了自动下载 Java、本机又没有要求的版本：实例信息的 Java 写自动下载已关闭，不说启动时下载", async () => {
    bootOverrides(ipc, { instances, config: configDto({ auto_download_java: false, memory: { max_mb: 4096, min_mb: null, auto: false } }) });
    ipc.overrides.set("list_instances", () => instances);
    ipc.overrides.set("detect_java", () => [java("D:/Portable/jdk-17/bin/java.exe", 17, { source: "manual" })]);
    await open("overview");
    expect(text()).toContain("自动 · 本机未安装，自动下载已关闭 · 要求 21");
    expect(text()).not.toContain("启动时下载");
  });

  it("自动下载 Java 开着、本机没有要求的版本：实例信息的 Java 仍写启动时下载", async () => {
    ipc.overrides.set("detect_java", () => [java("D:/Portable/jdk-17/bin/java.exe", 17, { source: "manual" })]);
    await open("overview");
    expect(text()).toContain("自动 · 启动时下载 · 要求 21");
    expect(text()).not.toContain("自动下载已关闭");
  });

  it("导出整合包在跑、补全排在它后面：安装横幅画补全任务、写排队中，不把导出的标题与进度画成安装", async () => {
    ipc.overrides.set("export_modpack", () => new Promise(() => undefined));
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    const live = (el: Element) => el.closest("[inert]") === null;
    const bannerTitle = (title: string) => [...document.querySelectorAll("div")].filter((el) => el.childElementCount === 0 && el.textContent === title && live(el));
    await open("overview");
    await act(async () => {
      await launcher.actions.exportModpack(ID, { destination: "D:/out/樱花.mrpack", name: "樱花", version: "1.0.0", summary: null, extras: ["config"], include_disabled: false } as never);
      await settle(20);
    });
    const exporting = launcher.state.tasks.find((t) => t.spec.command === "export_modpack");
    if (exporting === undefined || exporting.status !== "running") throw new Error("导出任务应在进行中");
    await act(async () => {
      await launcher.actions.repairInstance(ID);
      await settle(20);
    });
    await flush();
    const repair = launcher.state.tasks.find((t) => t.spec.command === "repair_instance");
    if (repair === undefined || repair.status !== "queued") throw new Error("补全任务应排在导出后面");
    expect(bannerTitle(repair.title)).toHaveLength(1);
    expect(bannerTitle(exporting.title)).toHaveLength(0);
    expect(text()).toContain("前面的任务完成后将自动开始");
  });

  it("标签条那一行是换标签时外壳滚回的锚点", async () => {
    await open("overview");
    const anchors = document.querySelectorAll("[data-nav-anchor]");
    expect(anchors).toHaveLength(1);
    expect(anchors[0].querySelector('[role="tablist"]')).not.toBeNull();
  });

  it("路由带 open=rename（启动失败的「重命名实例」）：进页就在改名，标记随即从路由里去掉，取消后不再冒出来", async () => {
    await open("overview");
    act(() => nav.go({ page: "instance", id: ID, tab: "overview", open: "rename" }));
    expect(document.querySelector<HTMLInputElement>('input[aria-label="实例名称"]')?.value).toBe(ID);
    expect(nav.route).toEqual({ page: "instance", id: ID, tab: "overview" });
    act(() => {
      document.querySelector<HTMLButtonElement>(`button[aria-label="${HERO_COPY.cancelRename}"]`)?.click();
    });
    expect(document.querySelector('input[aria-label="实例名称"]')).toBeNull();
  });

  it("名字此刻不在交给 Java 的路径上时，Java 读不了的字符只提示：输入行的提示不是错误，保存按钮可用", async () => {
    ipc.overrides.set("get_name_charset", () => "樱花生存");
    await loadNameCharset();
    onTestFinished(async () => {
      ipc.overrides.set("get_name_charset", () => null);
      await loadNameCharset();
    });
    instances = instances.map((i) => (i.id === ID ? { ...i, name_on_java_path: false } : i));
    await open("overview");
    act(() => nav.go({ page: "instance", id: ID, tab: "overview", open: "rename" }));
    const input = document.querySelector<HTMLInputElement>('input[aria-label="实例名称"]');
    if (input === null) throw new Error("没有进入改名");
    typeInto(input, "생존");
    expect(document.querySelector('[class*="_renameNote_"]')?.textContent).toBe(INSTANCE_NAME_UNREADABLE.note("생"));
    expect(input.hasAttribute("aria-invalid")).toBe(false);
    expect(document.querySelector<HTMLButtonElement>(`button[aria-label="${HERO_COPY.saveName}"]`)?.disabled).toBe(false);
  });

  it("改名输入出错：错误挂在输入行上（不进流，叠在标签行的位置），输入行带出错标记；改回合法后标记撤掉", async () => {
    await open("overview");
    const scope = document.querySelector("h1")?.closest("section");
    if (!scope) throw new Error("没有头图");
    keydown(scope, "F2");
    const input = document.querySelector<HTMLInputElement>('input[aria-label="实例名称"]');
    if (input === null) throw new Error("F2 没有进入改名");
    const renameRow = input.closest('[class*="_renameRow_"]');
    if (renameRow === null) throw new Error("找不到改名输入行");
    expect(renameRow.hasAttribute("data-noted")).toBe(false);
    typeInto(input, "创造");
    expect(renameRow.hasAttribute("data-noted")).toBe(true);
    const alert = [...renameRow.querySelectorAll('[role="alert"]')].find((el) => el.textContent === "已存在同名实例，请使用其他名称");
    if (alert === undefined) throw new Error("没有改名错误");
    // 错误单行截断，窄的文字列里放不下时悬停看全文
    expect(alert.querySelector('[class*="_ellipsis_"]')?.getAttribute("title")).toBe("已存在同名实例，请使用其他名称");
    typeInto(input, "樱花生存二周目");
    expect(renameRow.hasAttribute("data-noted")).toBe(false);
  });
});

describe("实例详情：Mod 管理", () => {
  it("停用一个 Mod：带上磁盘文件名调后端，并说明文件被改名", async () => {
    await open("mods");
    click(byRole("switch", "停用 Sodium"));
    await flush();
    expect(callsOf(ipc, "set_mod_enabled")).toEqual([{ versionId: ID, fileName: "sodium.jar", enabled: false }]);
    const toast = launcher.state.toasts.find((t) => t.title === "已停用 Sodium");
    expect(toast?.body).toBe("文件已重命名为 sodium.jar.disabled");
  });

  it("同一帧里连点两下开关：只发一次启停，不拿旧名字再发第二次", async () => {
    const pending = deferred<string>();
    ipc.overrides.set("set_mod_enabled", () => pending.promise);
    await open("mods");
    const toggle = byRole("switch", "停用 Sodium");
    act(() => {
      toggle.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
      toggle.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
    });
    await flush();
    expect(callsOf(ipc, "set_mod_enabled")).toEqual([{ versionId: ID, fileName: "sodium.jar", enabled: false }]);
    pending.resolve("sodium.jar.disabled");
    await flush();
    expect(callsOf(ipc, "set_mod_enabled")).toHaveLength(1);
  });

  it.each(["renaming", "deleting"] as const)("后端报 %s：行内开关与移除提前禁用，不等 instance_busy", async (activity) => {
    instances = instances.map((i) => (i.id === ID ? { ...i, activity } : i));
    await open("mods");
    expect(byRole("switch", "停用 Sodium").getAttribute("aria-disabled")).toBe("true");
    const remove = button("移除 Sodium");
    expect(remove.getAttribute("aria-disabled")).toBe("true");
    click(byRole("switch", "停用 Sodium"));
    click(remove);
    await flush();
    expect(callsOf(ipc, "set_mod_enabled")).toEqual([]);
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  });

  it("开关的启停还没回来：移除带原因禁用、点了不开确认框，回来后恢复", async () => {
    const pending = deferred<string>();
    ipc.overrides.set("set_mod_enabled", () => pending.promise);
    await open("mods");
    click(byRole("switch", "停用 Sodium"));
    await flush();
    const remove = button("移除 Sodium");
    expect(remove.getAttribute("aria-disabled")).toBe("true");
    click(remove);
    await flush();
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    pending.resolve("sodium.jar.disabled");
    await flush();
    expect(button("移除 Sodium").getAttribute("aria-disabled")).toBeNull();
  });

  it("移除前确认，并说明它带进来的前置会保留", async () => {
    await open("mods");
    click(button("移除 Sodium"));
    await flush();
    expect(dialog().querySelector("h2")?.textContent).toBe("移除 Sodium？");
    expect(dialog().textContent).toContain("sodium.jar（1.2 MB）将移至回收站，需要时可从回收站还原。");
    expect(dialog().textContent).toContain("由此 Mod 带入的前置 Fabric API 将保留");
    click(button("移除", dialog()));
    await flush();
    expect(callsOf(ipc, "remove_mod")).toEqual([{ versionId: ID, fileName: "sodium.jar" }]);
    expect(toastTitles()).toContain("已移除 Sodium");
  });

  it("游戏运行中锁住全部 Mod 文件操作：开关不发命令，页面说明原因", async () => {
    ipc.overrides.set("launch_game", () => ({ pid: 42 }));
    await open("mods");
    await act(async () => {
      await launcher.actions.launch(ID);
      await settle(20);
    });
    expect(sessionOf(launcher.state, ID)?.phase).toBe("running");
    expect(text()).toContain("游戏正在运行，Mod 文件被占用。结束游戏后才能启用、停用、更新或移除。");
    const toggle = byRole("switch", "停用 Sodium");
    expect(toggle.getAttribute("aria-disabled")).toBe("true");
    click(toggle);
    await flush();
    expect(callsOf(ipc, "set_mod_enabled")).toEqual([]);
    const remove = button("移除 Sodium");
    expect(remove.getAttribute("aria-disabled")).toBe("true");
    click(remove);
    await flush();
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(callsOf(ipc, "remove_mod")).toEqual([]);
  });

  it("「全部更新」先打开更新预览，确认后进行中：这几个 Mod 的更新按钮转圈、点了不再单独入队，摘要行给出这个任务的进度", async () => {
    vi.stubGlobal("innerWidth", 1440);
    const candidate = (fileName: string, title: string, projectId: string, from: string, to: string): UpdateCandidate => ({
      file_name: fileName,
      title,
      current_version_id: from,
      current_version_number: null,
      latest: {
        version_id: to,
        project_id: projectId,
        platform: "modrinth",
        name: to,
        version_number: to,
        release_channel: "release",
        game_versions: [],
        loaders: [],
        file_name: `${to}-${fileName}`,
        file_size: 1000,
        sha1: null,
        download_url: null,
        date_published: "",
        dependencies: [],
      },
    });
    updates = [candidate("sodium.jar", "Sodium", "AANobbMI", "v1", "v9"), candidate("fabric-api.jar", "Fabric API", "P7dR8mSH", "v2", "v8")];
    ipc.overrides.set("update_mod", () => new Promise(() => undefined));
    await open("mods");
    click(button("全部更新 · 2"));
    await flush();
    // 先到更新预览：默认全选，确认前不入队
    expect(dialog().textContent).toContain("已勾选 2/2");
    expect(launcher.state.tasks).toEqual([]);
    click(button("更新 2 个", dialog()));
    await flush();
    const composite = launcher.state.tasks.filter((t) => t.spec.command === "update_mods");
    expect(composite.map((t) => t.status)).toEqual(["running"]);
    // 预览按名称升序列出，勾选项按这个顺序逐项更新
    expect(callsOf(ipc, "update_mod").map((c) => c.fileName)).toEqual(["fabric-api.jar"]);
    // 组合任务还在跑，两行都算在更新中：按钮转圈，点了不另起一个同文件的单个更新
    const sodium = button("更新 Sodium");
    expect(sodium.getAttribute("aria-busy")).toBe("true");
    expect(button("更新 Fabric API").getAttribute("aria-busy")).toBe("true");
    click(sodium);
    await flush();
    expect(launcher.state.tasks.filter((t) => t.spec.command === "update_mod")).toEqual([]);
    expect(button("全部更新 · 2").getAttribute("aria-busy")).toBe("true");
    const bar = document.querySelector<HTMLElement>('[role="progressbar"][aria-label="更新 2 个 Mod"]');
    if (bar === null) throw new Error("摘要行没有「全部更新」任务的进度条");
  });

  it("搜索不分大小写，没有结果时给清除筛选", async () => {
    await open("mods");
    const search = document.querySelector<HTMLInputElement>('input[placeholder="名称、作者或文件"]');
    if (search === null) throw new Error("没有搜索框");
    typeInto(search, "FABRIC");
    // 筛掉的行还在淡出，已经标了 inert，不算表格的行
    const shownRows = [...document.querySelectorAll('[role="grid"] [role="row"]:not([inert])')].map((r) => r.textContent).join(" ");
    expect(shownRows).toContain("Fabric API");
    expect(shownRows).not.toContain("Sodium 的简介");
    typeInto(search, "nothing-here");
    expect(text()).toContain("列出的 Mod 中未找到与「nothing-here」相关的结果。");
    click(button("清除筛选"));
    expect(search.value).toBe("");
  });

  it("停用后列表还没重扫回来又点回启用：按盘上已改好的文件名调后端，不对着旧名空转", async () => {
    ipc.overrides.set("set_mod_enabled", (args) => {
      const fileName = String(args.fileName);
      return args.enabled === true ? fileName.replace(/\.disabled$/, "") : `${fileName}.disabled`;
    });
    await open("mods");
    // 扫 mods 目录要读每个 jar 的元数据，大实例要好一阵：重扫期间行还是旧的 sodium.jar，开关是乐观值
    const rescan = deferred<InstalledMod[]>();
    ipc.overrides.set("list_mods", () => rescan.promise);
    click(byRole("switch", "停用 Sodium"));
    await flush();
    click(byRole("switch", "启用 Sodium"));
    await flush();
    expect(callsOf(ipc, "set_mod_enabled")).toEqual([
      { versionId: ID, fileName: "sodium.jar", enabled: false },
      { versionId: ID, fileName: "sodium.jar.disabled", enabled: true },
    ]);
    expect(toastTitles()).toEqual(expect.arrayContaining(["已停用 Sodium", "已启用 Sodium"]));
  });

  it("停用后列表还没重扫回来就移除：确认框与后端都用盘上改好的文件名", async () => {
    await open("mods");
    const rescan = deferred<InstalledMod[]>();
    ipc.overrides.set("list_mods", () => rescan.promise);
    click(byRole("switch", "停用 Sodium"));
    await flush();
    click(button("移除 Sodium"));
    await flush();
    expect(dialog().textContent).toContain("sodium.jar.disabled（1.2 MB）将移至回收站，需要时可从回收站还原。");
    click(button("移除", dialog()));
    await flush();
    expect(callsOf(ipc, "remove_mod")).toEqual([{ versionId: ID, fileName: "sodium.jar.disabled" }]);
  });

  it("停用请求还没回来时开关带原因禁用：第二下不发命令", async () => {
    await open("mods");
    const pending = deferred<string>();
    ipc.overrides.set("set_mod_enabled", () => pending.promise);
    click(byRole("switch", "停用 Sodium"));
    await flush();
    const toggle = byRole("switch", "启用 Sodium");
    expect(toggle.getAttribute("aria-disabled")).toBe("true");
    click(toggle);
    await flush();
    expect(callsOf(ipc, "set_mod_enabled")).toHaveLength(1);
    await act(async () => {
      pending.resolve("sodium.jar.disabled");
      await settle(20);
    });
    expect(byRole("switch", "启用 Sodium").getAttribute("aria-disabled")).toBeNull();
  });

  describe("单个 Mod 的更新还在跑", () => {
    const candidate = (fileName: string, title: string, projectId: string, from: string, to: string): UpdateCandidate => ({
      file_name: fileName,
      title,
      current_version_id: from,
      current_version_number: null,
      latest: {
        version_id: to,
        project_id: projectId,
        platform: "modrinth",
        name: to,
        version_number: to,
        release_channel: "release",
        game_versions: [],
        loaders: [],
        file_name: `${to}-${fileName}`,
        file_size: 1000,
        sha1: null,
        download_url: null,
        date_published: "",
        dependencies: [],
      },
    });

    beforeEach(() => {
      vi.stubGlobal("innerWidth", 1440);
      updates = [candidate("sodium.jar", "Sodium", "AANobbMI", "v1", "v9"), candidate("fabric-api.jar", "Fabric API", "P7dR8mSH", "v2", "v8")];
      ipc.overrides.set("update_mod", () => new Promise(() => undefined));
    });

    it("Mod 标签的「全部更新」转圈，点了不把同一个文件再排进组合任务", async () => {
      await open("mods");
      click(button("更新 Sodium"));
      await flush();
      expect(launcher.state.tasks.filter((t) => t.spec.command === "update_mod").map((t) => t.status)).toEqual(["running"]);
      const all = button("全部更新 · 2");
      expect(all.getAttribute("aria-busy")).toBe("true");
      click(all);
      await flush();
      expect(launcher.state.tasks.filter((t) => t.spec.command === "update_mods")).toEqual([]);
    });

    it("概览 Mod 速览里的「全部更新」同样转圈，点了不入队", async () => {
      await open("mods");
      click(button("更新 Sodium"));
      await flush();
      click(byRole("tab", "概览"));
      await flush();
      const all = button("全部更新");
      expect(all.getAttribute("aria-busy")).toBe("true");
      click(all);
      await flush();
      expect(launcher.state.tasks.filter((t) => t.spec.command === "update_mods")).toEqual([]);
      expect(document.querySelector('[role="dialog"]')).toBeNull();
    });
  });

  it("自建实例的列表就是全部：摘要数与列表对不上时以列表为准，不说「其余由整合包统一管理」", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, mod_count: 12 } : i));
    await open("mods");
    expect(nameOf(byRole("radio", /^全部，/))).toBe("全部，2 个");
    expect(text()).not.toContain("其余由整合包统一管理");
    click(byRole("tab", "概览"));
    await flush();
    expect(text()).toContain("共 2 个");
    expect(text()).not.toContain("此处展示");
  });

  it("整合包实例的列表不全时说明其余由整合包统一管理，总数取摘要里的数", async () => {
    instances = instances.map((i) =>
      i.id === ID ? { ...i, mod_count: 12, modpack: { platform: "modrinth", project_id: "rlc", version_id: "v1", name: "RLCraft", version: "2.9.3" } } : i,
    );
    await open("mods");
    expect(text()).toContain("整合包「RLCraft」共 12 个 Mod，此处列出 2 个代表。其余由整合包统一管理、随整合包版本更新。");
    click(byRole("tab", "概览"));
    await flush();
    expect(text()).toContain("共 12 个 · 此处展示 2 个代表");
  });

  it("原版实例整页换成空状态，不请求 Mod 列表", async () => {
    await open("mods", "创造");
    expect(text()).toContain("原版实例不加载 Mod");
    expect(callsOf(ipc, "list_mods")).toEqual([]);
  });
});

describe("实例详情：设置", () => {
  it("JVM 参数：预设切换片加入片段，自带 -Xmx 时提示覆盖，保存时去掉首尾空白", async () => {
    await open("settings");
    const area = document.querySelector<HTMLTextAreaElement>('textarea[aria-label="JVM 参数"]');
    if (area === null) throw new Error("没有 JVM 参数框");
    typeInto(area, "  -Xmx8G ");
    expect(text()).toContain("此处的 -Xmx / -Xms 将覆盖上方的内存设置");
    expect(text()).toContain("未保存");
    click(button("G1 回收器"));
    expect(area.value).toBe("-Xmx8G -XX:+UseG1GC");
    click(button("保存参数"));
    await flush();
    const saved = callsOf(ipc, "set_instance_settings");
    expect(saved).toHaveLength(1);
    expect((saved[0].settings as InstanceSettingsDto).jvm_args).toBe("-Xmx8G -XX:+UseG1GC");
    expect(toastTitles()).toContain("JVM 参数已保存");
  });

  it("盘上的 JVM 参数带首尾空白（手改过 settings.json）：读进来不算未保存，保存按钮不亮", async () => {
    settings = { ...settings, jvm_args: " -Xmx4G\n" };
    await open("settings");
    expect(text()).not.toContain("未保存");
    expect(button("保存参数").disabled).toBe(true);
    const area = document.querySelector<HTMLTextAreaElement>('textarea[aria-label="JVM 参数"]');
    if (area === null) throw new Error("没有 JVM 参数框");
    typeInto(area, "-Xmx4G -XX:+UseG1GC");
    expect(text()).toContain("未保存");
    expect(button("保存参数").disabled).toBe(false);
  });

  it("启动前后命令与环境变量：两张卡各自保存、只提交自己那几项，另一张没保存的草稿不被冲掉；变量有问题时指出第几行，保存不可用", async () => {
    let hooks: LaunchHooksDto = { pre_launch: null, wait_pre_launch: true, post_exit: null, env: [] };
    ipc.overrides.set("get_launch_hooks", () => hooks);
    ipc.overrides.set("set_launch_hooks", (args) => {
      hooks = args.hooks as LaunchHooksDto;
      return hooks;
    });
    await open("settings");
    expect(text()).toContain("请勿粘贴他人提供、自己不理解的命令");
    expect(text()).toContain("未能重新连接的游戏退出时不执行");
    const env = document.querySelector<HTMLTextAreaElement>('textarea[aria-label="环境变量"]');
    if (env === null) throw new Error("没有环境变量框");
    typeInto(env, "A=1\npath=C:/x");
    expect(text()).toContain(`第 2 行的 path 由${APP_NAME}管理，不能在此设置`);
    expect(button("保存变量").disabled).toBe(true);
    typeInto(env, "A = 1");
    expect(button("保存变量").disabled).toBe(false);

    const label = [...document.querySelectorAll("label")].find((l) => l.textContent === "启动前命令");
    if (label === undefined) throw new Error("没有启动前命令框");
    const pre = document.getElementById(label.htmlFor);
    if (!(pre instanceof HTMLInputElement)) throw new Error("启动前命令的标签没有指向输入框");
    typeInto(pre, "  update-pack.bat ");
    click(button("保存命令"));
    await flush();
    expect(callsOf(ipc, "set_launch_hooks")).toEqual([{ id: ID, hooks: { pre_launch: "update-pack.bat", wait_pre_launch: true, post_exit: null, env: [] } }]);
    expect(env.value).toBe("A = 1");

    click(button("保存变量"));
    await flush();
    expect(callsOf(ipc, "set_launch_hooks")[1]).toEqual({ id: ID, hooks: { pre_launch: "update-pack.bat", wait_pre_launch: true, post_exit: null, env: [{ name: "A", value: "1" }] } });
    expect(toastTitles()).toEqual(expect.arrayContaining(["命令已保存", "环境变量已保存"]));
    expect(button("保存命令").disabled).toBe(true);
    expect(button("保存变量").disabled).toBe(true);
  });

  it("Java 下拉：手动添加的写明来源；不完整的禁用、提示写「不完整」，自动选择也跳过它", async () => {
    ipc.overrides.set("detect_java", () => [
      java("C:/Java/jdk-21/bin/java.exe", 21, { missing_files: ["release", "lib/modules"] }),
      java("D:/Portable/jdk-17/bin/java.exe", 17, { source: "manual" }),
    ]);
    await open("settings");
    click(byRole("combobox", "Java 运行时"));
    await flush();
    const options = [...document.querySelectorAll<HTMLElement>('[role="option"]')];
    const option = (start: string) => {
      const found = options.find((o) => textOf(o).startsWith(start));
      if (found === undefined) throw new Error(`Java 下拉里没有「${start}」`);
      return found;
    };
    expect(option("Java 21").getAttribute("aria-disabled")).toBe("true");
    expect(textOf(option("Java 21"))).toContain("21.0.5 · 不完整");
    expect(option("Java 17").getAttribute("aria-disabled")).toBeNull();
    expect(textOf(option("Java 17"))).toContain("17.0.5 · 手动添加");
    expect(textOf(option("自动选择"))).toContain("本机未安装 Java 21，启动时自动下载");
    click(option("Java 21"));
    await flush();
    expect(callsOf(ipc, "set_instance_settings")).toEqual([]);
  });

  it("Java 下拉：Java 8 的版本号写成 8u421，与设置页 Java 分区的写法一致", async () => {
    const legacy = { major: 8, minor: 0, security: 0, patch: 0, build: 421, raw: "1.8.0_421" };
    ipc.overrides.set("detect_java", () => [
      java("C:/Java/jre-8/bin/java.exe", 8, { version: legacy }),
      java("D:/Broken/jre-8/bin/java.exe", 8, { version: legacy, vendor: "Oracle", missing_files: ["release"] }),
    ]);
    await open("settings");
    click(byRole("combobox", "Java 运行时"));
    await flush();
    const hints = [...document.querySelectorAll<HTMLElement>('[role="option"]')].filter((o) => textOf(o).startsWith("Java 8")).map(textOf);
    expect(hints).toEqual(["Java 8 · Microsoft8u421 · 注册表 · 版本过低", "Java 8 · Oracle8u421 · 不完整"]);
  });

  it("全局关了自动下载 Java、本机又没有要求的版本：自动选择项的提示写自动下载已关闭，与下面的说明一致，不说启动时下载", async () => {
    bootOverrides(ipc, { instances, config: configDto({ auto_download_java: false, memory: { max_mb: 4096, min_mb: null, auto: false } }) });
    ipc.overrides.set("list_instances", () => instances);
    ipc.overrides.set("detect_java", () => [java("D:/Portable/jdk-17/bin/java.exe", 17, { source: "manual" })]);
    await open("settings");
    expect(text()).toContain("本机未安装 Java 21，自动下载已关闭");
    click(byRole("combobox", "Java 运行时"));
    await flush();
    const auto = [...document.querySelectorAll<HTMLElement>('[role="option"]')].find((o) => textOf(o).startsWith("自动选择"));
    if (auto === undefined) throw new Error("Java 下拉里没有「自动选择」");
    expect(textOf(auto)).toContain("本机未安装 Java 21，自动下载已关闭");
    expect(textOf(auto)).not.toContain("启动时自动下载");
  });

  it("Java 下拉：实例已经固定成不完整的 Java 时照常显示为当前值", async () => {
    settings = { ...settings, java: "C:/Java/jdk-21/bin/java.exe" };
    ipc.overrides.set("detect_java", () => [java("C:/Java/jdk-21/bin/java.exe", 21, { missing_files: ["release", "lib/modules"] })]);
    await open("settings");
    expect(textOf(byRole("combobox", "Java 运行时"))).toBe("Java 21 · Microsoft");
    click(byRole("combobox", "Java 运行时"));
    await flush();
    const current = [...document.querySelectorAll<HTMLElement>('[role="option"]')].find((o) => textOf(o).startsWith("Java 21"));
    expect(current?.getAttribute("aria-disabled")).toBeNull();
    expect(current?.getAttribute("aria-selected")).toBe("true");
  });

  it("固定成不完整的 Java：说明块提示缺哪些文件而不是「匹配」，「改用自动」把实例改回自动选择", async () => {
    settings = { ...settings, java: "C:/Java/jdk-21/bin/java.exe" };
    ipc.overrides.set("detect_java", () => [java("C:/Java/jdk-21/bin/java.exe", 21, { missing_files: ["release", "lib/modules"] })]);
    await open("settings");
    expect(text()).toContain("此 Java 缺少 release、lib/modules，可能未完整安装");
    expect(text()).toContain("启动时仍照常使用此 Java。如启动失败，请更换 Java 或重新安装。");
    expect(text()).not.toContain("与要求的 Java 21 匹配");
    click(button("改用自动"));
    await flush();
    expect(callsOf(ipc, "set_instance_settings").map((a) => (a.settings as InstanceSettingsDto).java)).toEqual(["auto"]);
  });

  it("固定成版本过低又不完整的 Java：先报版本过低", async () => {
    settings = { ...settings, java: "C:/Java/jdk-17/bin/java.exe" };
    ipc.overrides.set("detect_java", () => [java("C:/Java/jdk-17/bin/java.exe", 17, { missing_files: ["release"] })]);
    await open("settings");
    expect(text()).toContain("低于要求的 Java 21，游戏无法启动");
    expect(text()).not.toContain("可能未完整安装");
  });

  it("分代 ZGC 按实际生效的 Java：自动挑到 21 时带 ZGenerational", async () => {
    await open("settings");
    click(button("分代 ZGC"));
    const area = document.querySelector<HTMLTextAreaElement>('textarea[aria-label="JVM 参数"]');
    expect(area?.value).toBe("-XX:+UseZGC -XX:+ZGenerational");
  });

  it("整页一个加载门：等待期八块骨架照常占位、只是看不见；本机内存读得慢时 300 ms 后一起显出骨架，读到后一起换成内容", async () => {
    const advice = deferred<MemoryAdviceDto>();
    ipc.overrides.set("memory_advice", () => advice.promise);
    await open("settings");
    // 加载中的卡体：外层 aria-busy，骨架层是它的直接子项；等待期骨架层带 data-pending（占着尺寸、不可见）
    const layers = () => [...document.querySelectorAll<HTMLElement>('[aria-busy="true"] > [aria-hidden="true"]')];
    const hidden = () => layers().filter((layer) => layer.hasAttribute("data-pending")).length;
    expect(layers()).toHaveLength(8);
    expect(hidden()).toBe(8);
    expect(layers().every((layer) => layer.querySelector('[class*="_skeleton_"]') !== null)).toBe(true);
    expect(document.querySelector('textarea[aria-label="JVM 参数"]')).toBeNull();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(layers()).toHaveLength(8);
    expect(hidden()).toBe(0);
    await act(async () => {
      advice.resolve(memoryAdviceDto({ version_id: ID }));
      await settle(20);
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(layers()).toHaveLength(0);
    expect(document.querySelector('textarea[aria-label="JVM 参数"]')).not.toBeNull();
    expect(text()).toContain("全局固定值");
  });

  describe("重新安装加载器", () => {
    const patchInstance = (patch: Partial<InstanceDto>) => {
      instances = instances.map((i) => (i.id === ID ? { ...i, ...patch } : i));
    };

    it("点了排一个带 reinstallLoader 的补全任务，并通知进度在哪；任务进行中两行都写「进行中」，再点不重复排", async () => {
      ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
      await open("settings");
      expect(text()).toContain("游戏版本、加载器版本、Mod、配置与存档均保持不变。");
      const reinstall = button("重新安装");
      click(reinstall);
      await flush();
      expect(callsOf(ipc, "repair_instance")).toMatchObject([{ id: ID, reinstallLoader: true }]);
      expect(launcher.state.toasts.find((t) => t.title === `已开始重新安装「${ID}」的加载器`)).toMatchObject({ tone: "info", body: "进度见下载任务" });
      expect(launcher.state.tasks.filter((t) => t.spec.command === "repair_instance")).toMatchObject([{ kind: "repair", title: `重新安装「${ID}」的加载器` }]);
      expect([...document.querySelectorAll("button")].filter((b) => b.textContent === "进行中")).toHaveLength(2);
      expect(reinstall.getAttribute("aria-disabled")).toBe("true");
      click(reinstall);
      await flush();
      expect(callsOf(ipc, "repair_instance")).toHaveLength(1);
    });

    it.each<[string, Partial<InstanceDto>]>([
      ["原版实例没有加载器可装", { loaders: [] }],
      ["Forge 上叠着 OptiFine，重装会把它丢掉", { loaders: [{ kind: "forge", version: "52.0.20" }, { kind: "optifine", version: "1.21.1_HD_U_J1" }] }],
      ["Fabric 上叠着 LiteLoader，重装会把它丢掉", { loaders: [{ kind: "fabric", version: "0.16.10" }, { kind: "liteloader", version: "1.12.2" }] }],
    ])("%s：没有这一行，补全照常", async (_name, patch) => {
      patchInstance(patch);
      await open("settings");
      expect(text()).not.toContain("重新安装加载器");
      expect(button("补全").disabled).toBe(false);
    });

    it("单独安装的 OptiFine 也能重新安装：排的是同一个带 reinstallLoader 的补全任务", async () => {
      ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
      patchInstance({ loaders: [{ kind: "optifine", version: "1.21.1_HD_U_J1" }] });
      await open("settings");
      expect(text()).toContain("重新安装加载器");
      click(button("重新安装"));
      await flush();
      expect(callsOf(ipc, "repair_instance")).toMatchObject([{ id: ID, reinstallLoader: true }]);
    });

    it("整合包没导入完：这里只给重新导入，重装加载器补不回缺的 Mod", async () => {
      patchInstance({ incomplete: { kind: "modpack", outcome: "failed", started_at: NOW, spec: null, error: null } });
      await open("settings");
      expect(text()).toContain("重新导入");
      expect(text()).not.toContain("重新安装加载器");
    });

    it("游戏运行中：说明换成要先结束游戏，点了什么也不排", async () => {
      ipc.overrides.set("launch_game", () => ({ pid: 42 }));
      await open("settings");
      await act(async () => {
        await launcher.actions.launch(ID);
        await settle(20);
      });
      expect(text()).toContain("游戏正在运行，结束后才能重新安装。");
      expect(text()).not.toContain("游戏版本、加载器版本、Mod、配置与存档均保持不变。");
      const reinstall = button("重新安装");
      expect(reinstall.getAttribute("aria-disabled")).toBe("true");
      click(reinstall);
      await flush();
      expect(callsOf(ipc, "repair_instance")).toEqual([]);
    });

    it.each([
      ["正在改动 Mod", { activity: "modifying" as const }],
      ["正在备份存档", { activity: "backing_up" as const }],
      ["被别的实例当作基底", { activity: "inherited" as const, used_by: "整合包" }],
      ["依赖的实例正在运行", { base_busy: { id: "1.21.1", activity: "running" as const } }],
    ])("%s：与补全同一把锁，按钮带原因禁用", async (_name, patch) => {
      patchInstance(patch);
      await open("settings");
      const reinstall = button("重新安装");
      expect(reinstall.getAttribute("aria-disabled")).toBe("true");
      click(reinstall);
      await flush();
      expect(callsOf(ipc, "repair_instance")).toEqual([]);
    });
  });

  describe("设为新实例的默认设置", () => {
    const NOTE = "将本实例的 options.txt（键位、视距等）与服务器列表复制一份，新建实例时可沿用。";
    const row = () => {
      const title = [...document.querySelectorAll("span")].find((el) => el.textContent === "设为新实例的默认设置");
      const found = title?.parentElement?.parentElement;
      if (found === undefined || found === null) throw new Error("实例管理卡里没有「设为新实例的默认设置」一行");
      return found;
    };
    /** 「清除」常驻占位：没有默认设置时它在不可交互（inert）的槽里。 */
    const clearHidden = () => button("清除", row()).closest("[inert]") !== null;

    it("没有默认设置：说明位只有第一行，只有「保存为默认」；保存后命令收到实例 id，说明位改为当前默认取自本实例，可以清除", async () => {
      await open("settings");
      expect(row().textContent).toContain(NOTE);
      expect(row().textContent).not.toContain("当前默认");
      expect(clearHidden()).toBe(true);

      click(button("保存为默认", row()));
      await flush();
      expect(callsOf(ipc, "save_instance_as_template")).toEqual([{ id: ID }]);
      expect(toastTitles()).toContain(`已将「${ID}」的设置保存为默认`);
      expect(launcher.state.toasts.find((t) => t.title === `已将「${ID}」的设置保存为默认`)?.body).toBe("新建实例时可在确认步沿用");
      expect(row().textContent).toContain(`当前默认取自「${ID}」，1 秒前保存`);
      expect(clearHidden()).toBe(false);

      click(button("清除", row()));
      await flush();
      expect(callsOf(ipc, "clear_template")).toHaveLength(1);
      expect(toastTitles()).toContain("已清除默认设置");
      expect(row().textContent).toContain(NOTE);
      expect(row().textContent).not.toContain("当前默认");
      expect(clearHidden()).toBe(true);
    });

    it.each([
      ["保存为默认", "save_instance_as_template"],
      ["清除", "clear_template"],
    ])("点「%s」后请求在途：按钮保持可聚焦，焦点留在它上面，两个按钮都按不了", async (label, command) => {
      onTestFinished(emulateFocusFixup());
      template = { present: true, files: [{ name: "options.txt", size: 2048 }], source_instance: "创造", saved_at: NOW - 3 * DAY, enabled: true };
      const pending = deferred<TemplateInfoDto>();
      ipc.overrides.set(command, () => pending.promise);
      await open("settings");
      const pressed = button(label, row());
      const other = button(label === "清除" ? "保存为默认" : "清除", row());
      act(() => pressed.focus());
      click(pressed);
      await flush();
      expect(pressed.disabled).toBe(false);
      expect(pressed.getAttribute("aria-busy")).toBe("true");
      expect(document.activeElement).toBe(pressed);
      expect(other.getAttribute("aria-disabled")).toBe("true");
      click(pressed);
      await flush();
      expect(callsOf(ipc, command)).toHaveLength(1);
    });

    it("清除成功：「清除」消失后焦点交给「保存为默认」，不掉回 body；清除失败时焦点留在「清除」上", async () => {
      template = { present: true, files: [{ name: "options.txt", size: 2048 }], source_instance: "创造", saved_at: NOW - 3 * DAY, enabled: true };
      ipc.overrides.set("clear_template", () => {
        throw new IpcError("config_write_failed", "默认设置文件删不掉");
      });
      await open("settings");
      const clear = button("清除", row());
      act(() => clear.focus());
      click(clear);
      await flush();
      expect(button("清除", row())).toBe(clear);
      expect(document.activeElement).toBe(clear);

      ipc.overrides.set("clear_template", () => {
        template = NO_TEMPLATE;
        return template;
      });
      click(clear);
      await flush();
      expect(clearHidden()).toBe(true);
      expect(document.activeElement).toBe(button("保存为默认", row()));
    });

    it("焦点在别处时清除成功：不把焦点抢到「保存为默认」上", async () => {
      template = { present: true, files: [{ name: "options.txt", size: 2048 }], source_instance: "创造", saved_at: NOW - 3 * DAY, enabled: true };
      await open("settings");
      const elsewhere = button("删除实例");
      act(() => elsewhere.focus());
      click(button("清除", row()));
      await flush();
      expect(clearHidden()).toBe(true);
      expect(document.activeElement).toBe(elsewhere);
    });

    it("已有别的实例存的默认设置写出来源与时刻，手放的写来源不明；没进过游戏时保存失败用后端原文报错，原来的不动", async () => {
      template = { present: true, files: [{ name: "options.txt", size: 2048 }], source_instance: "创造", saved_at: NOW - 3 * DAY, enabled: true };
      ipc.overrides.set("save_instance_as_template", (args) => {
        throw new IpcError("template_source_empty", `实例 ${String(args.id)} 的游戏目录中尚无 options.txt 或服务器列表。请启动一次游戏后再保存`, { id: args.id, files: ["options.txt"] });
      });
      await open("settings");
      expect(row().textContent).toContain("当前默认取自「创造」，3 天前保存");
      click(button("保存为默认", row()));
      await flush();
      const failed = launcher.state.toasts.find((t) => t.tone === "error");
      expect([failed?.title, failed?.body]).toEqual(["无法保存默认设置", `实例 ${ID} 的游戏目录中尚无 options.txt 或服务器列表。请启动一次游戏后再保存`]);
      expect(row().textContent).toContain("当前默认取自「创造」，3 天前保存");
      view?.unmount();
      view = undefined;

      template = { ...template, source_instance: null, saved_at: null };
      resources.clear();
      await open("settings");
      expect(row().textContent).toContain("当前默认来自数据目录中的文件");
    });

    it("读取中第二行是文本骨架、按钮照常可点；游戏运行中也能保存", async () => {
      const pending = deferred<TemplateInfoDto>();
      ipc.overrides.set("template_info", () => pending.promise);
      ipc.overrides.set("launch_game", () => ({ pid: 42 }));
      await open("settings");
      expect(row().querySelector('[class*="_skeleton_"]')).not.toBeNull();
      await act(async () => {
        await launcher.actions.launch(ID);
        await settle(20);
      });
      expect(sessionOf(launcher.state, ID)?.phase).toBe("running");
      const save = button("保存为默认", row());
      expect(save.getAttribute("aria-disabled")).toBeNull();
      click(save);
      await flush();
      expect(callsOf(ipc, "save_instance_as_template")).toEqual([{ id: ID }]);
      await act(async () => {
        pending.resolve(NO_TEMPLATE);
        await settle(20);
      });
    });
  });

  it("内存改为单独设置时以全局生效值为初值", async () => {
    await open("settings");
    click(byRole("radio", "为此实例单独设置"));
    await flush();
    const saved = callsOf(ipc, "set_instance_settings");
    expect((saved[0].settings as InstanceSettingsDto).memory_mb).toBe(4096);
  });

  describe("内存的估算依据", () => {
    const BASIS = "Fabric 1.21.1 · 2 个 Mod · Distant Horizons";
    /** 8 GB 的机器上需要 13 GB 的实例：自动分配被物理内存总量封顶在 8 GB。 */
    const CAPPED = { total_mb: 8192, available_mb: 4096, need_mb: 13312, limit: { mb: 8192, reason: "physical" as const }, recommended_mb: 8192 };

    const memoryCard = (): HTMLElement => {
      const heading = [...document.querySelectorAll("h2, h3")].find((h) => h.textContent === "内存");
      const card = heading === undefined ? null : heading.closest<HTMLElement>("[data-pad]");
      if (card === null) throw new Error("找不到内存卡片");
      return card;
    };
    const usage = (): string => {
      const line = [...memoryCard().querySelectorAll("p")].find((p) => textOf(p).startsWith("占系统内存"));
      if (line === undefined) throw new Error("内存卡片里没有占用说明");
      return textOf(line);
    };
    const autoGlobal = () => ipc.overrides.set("get_config", () => configDto({ memory: { max_mb: 4096, min_mb: null, auto: true } }));

    it("跟随全局且全局自动分配：生效值下面写依据整句，没被封顶不提示", async () => {
      autoGlobal();
      await open("settings");
      expect(memoryCard().textContent).toContain(`6 GB自动分配：${BASIS}，建议 6 GB`);
      expect(memoryCard().querySelector('[data-tone="warn"]')).toBeNull();
    });

    it("跟随全局且全局自动分配：被封顶时提示需要多少、本机最多给多少", async () => {
      autoGlobal();
      ipc.overrides.set("memory_advice", () => memoryAdviceDto({ version_id: ID, ...CAPPED }));
      await open("settings");
      expect(memoryCard().textContent).toContain(`8 GB自动分配：${BASIS}，建议 8 GB`);
      expect(memoryCard().querySelector('[data-tone="warn"]')?.textContent).toBe("需要 13 GB，本机最多可分配 8 GB（物理内存总量），内存可能不足。");
    });

    it("跟随全局但全局是固定值：只写「全局固定值」，被封顶也不提示", async () => {
      ipc.overrides.set("memory_advice", () => memoryAdviceDto({ version_id: ID, ...CAPPED }));
      await open("settings");
      expect(memoryCard().textContent).toContain("4 GB全局固定值");
      expect(memoryCard().textContent).not.toContain("自动分配：");
      expect(memoryCard().querySelector('[data-tone="warn"]')).toBeNull();
    });

    it("单独设置低于建议值：按后端给的依据提醒偏少", async () => {
      settings = { ...settings, memory_mb: 4096 };
      await open("settings");
      expect(usage()).toBe(`占系统内存 13%（共 32 GB） · ${BASIS}，建议 6 GB，当前偏少`);
      expect(memoryCard().querySelector('p [data-tone="warn"]')?.textContent).toBe(` · ${BASIS}，建议 6 GB，当前偏少`);
    });

    it("单独设置不低于建议值：说当前足够", async () => {
      settings = { ...settings, memory_mb: 6144 };
      await open("settings");
      expect(usage()).toBe(`占系统内存 19%（共 32 GB） · ${BASIS}，建议 6 GB，当前足够`);
      expect(memoryCard().querySelector('p [data-tone="warn"]')).toBeNull();
    });

    it("实例摘要无法读取 Mod 数量时也照后端的依据给建议，不再空着", async () => {
      settings = { ...settings, memory_mb: 4096 };
      instances = instances.map((i) => (i.id === ID ? { ...i, mod_count: null, dir_error: { kind: "io", path: "mods", error: "拒绝访问" } } : i));
      await open("settings");
      expect(usage()).toBe(`占系统内存 13%（共 32 GB） · ${BASIS}，建议 6 GB，当前偏少`);
    });

    it("被封顶时单独设到建议值（即本机上限）、仍不到需求：说估算需要多少，不说足够；本机分配得下、设到需求才说足够", async () => {
      ipc.overrides.set("memory_advice", () => memoryAdviceDto({ version_id: ID, ...CAPPED }));
      settings = { ...settings, memory_mb: 8192 };
      await open("settings");
      expect(usage()).toBe("占系统内存 100%（共 8 GB） · 估算需要 13 GB，当前仍偏少");
      // 本机上限是物理内存总量，必然越过一半：滑杆照常出它自己的警示条
      expect(memoryCard().querySelector('[role="alert"]')?.textContent).toBe("超过物理内存一半，系统与浏览器可能因内存不足而卡顿");
      view?.unmount();
      ipc.overrides.set("memory_advice", () => memoryAdviceDto({ version_id: ID, total_mb: 16384, need_mb: 13312, limit: { mb: 16384, reason: "physical" }, recommended_mb: 13312 }));
      settings = { ...settings, memory_mb: 13312 };
      resources.clear();
      await open("settings");
      expect(usage()).toBe(`占系统内存 81%（共 16 GB） · ${BASIS}，建议 13 GB，当前足够`);
    });
  });

  it("删除实例：点了马上开框，确认键等后端预览到了才可按；确认框按预览列出会一起移入回收站的存档，确认后删除", async () => {
    const pending = deferred<unknown>();
    ipc.overrides.set("preview_instance_deletion", () => pending.promise);
    await open("settings");
    click(button("删除实例"));
    await flush();
    expect(callsOf(ipc, "preview_instance_deletion")).toEqual([{ id: ID }]);
    expect(dialog().querySelector("h2")?.textContent).toBe("删除「樱花生存」？");
    const early = button("删除实例", dialog());
    expect(early.getAttribute("aria-disabled")).toBe("true");
    click(early);
    await flush();
    expect(callsOf(ipc, "delete_instance")).toEqual([]);
    await act(async () => {
      pending.resolve({ id: ID, worlds: contentDto().worlds, size_bytes: 3 * 1024 * 1024, file_count: 10, dependents: [], activity: null });
      await settle(20);
    });
    expect(dialog().textContent).toContain("实例文件夹将移至回收站，其中的 2 个存档（共 3.0 MB）也将一并删除：");
    expect([...dialog().querySelectorAll("li")].map(textOf)).toEqual(["旧世界", "新世界"]);
    click(button("删除实例和 2 个存档", dialog()));
    await flush();
    expect(callsOf(ipc, "delete_instance")).toEqual([{ id: ID }]);
  });

  it("删除说明只数随实例删除的存档：不隔离的实例共用 .minecraft/saves，删除时不受影响", async () => {
    await open("settings");
    expect(text()).toContain("此实例没有存档，实例文件夹将移至回收站。");
    view?.unmount();
    instances = instances.map((i) => (i.id === ID ? { ...i, isolated: true, world_count: 2 } : i));
    resetRecorderKeepOverrides();
    await open("settings");
    expect(text()).toContain("连同 2 个存档一起移至回收站。");
  });

  it("点「补全」后任务排上：按钮换成「进行中」，还是同一个节点、保持可聚焦，焦点留在它上面，再按不重复排", async () => {
    onTestFinished(emulateFocusFixup());
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    await open("settings");
    const repair = button("补全");
    act(() => repair.focus());
    click(repair);
    await flush();
    expect(button("进行中")).toBe(repair);
    expect(repair.disabled).toBe(false);
    expect(repair.getAttribute("aria-disabled")).toBe("true");
    expect(document.activeElement).toBe(repair);
    click(repair);
    await flush();
    expect(callsOf(ipc, "repair_instance")).toHaveLength(1);
  });

  it("有实例依赖它：预览里就看出删不了，确认框里说明是谁依赖它，确认键一直不可按，只能关掉，不发删除", async () => {
    ipc.overrides.set("preview_instance_deletion", () => ({ id: ID, worlds: [], size_bytes: 0, file_count: 0, dependents: ["Fabric 整合"], activity: null }));
    await open("settings");
    click(button("删除实例"));
    await flush();
    expect(dialog().textContent).toContain(`无法删除「${ID}」：实例「Fabric 整合」依赖它。请先删除依赖它的实例。`);
    const confirm = button("删除实例", dialog());
    expect(confirm.getAttribute("aria-disabled")).toBe("true");
    click(confirm);
    await flush();
    expect(launcher.state.toasts.filter((t) => t.tone === "warning")).toEqual([]);
    click(button("关闭", dialog()));
    await flush();
    expect(document.querySelectorAll("[data-sk-modal-layer]:not([data-exiting])")).toHaveLength(0);
    expect(callsOf(ipc, "delete_instance")).toEqual([]);
  });

  it("实例上还挂着任务：确认框说明会先取消任务", async () => {
    ipc.overrides.set("preview_instance_deletion", () => ({ id: ID, worlds: [], size_bytes: 0, file_count: 0, dependents: [], activity: null }));
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    await open("settings");
    await act(async () => {
      await launcher.actions.repairInstance(ID);
      await settle(20);
    });
    expect(launcher.state.tasks.filter((t) => t.spec.command === "repair_instance")).toHaveLength(1);
    click(button("删除实例"));
    await flush();
    expect(dialog().textContent).toContain("此实例没有存档。实例文件夹、Mod 与配置将一并移至回收站。");
    expect(dialog().textContent).toContain("将先取消正在进行的安装任务。");
  });
});

describe("实例详情：日志与历史", () => {
  it("启动器在那一局中途退出、什么都没记下：说清原因，不是一个空列表", async () => {
    ipc.overrides.set("last_launch_log", (): LaunchLogDto => ({ path: "latest.log", started_at: NOW - DAY, lines: [], omitted: 0, ended: null }));
    await open("logs");
    expect(text()).toContain("本次游戏未记录输出");
    expect(text()).not.toContain("当前筛选下暂无日志行");
  });

  it("记下过内容的一局没有结局也照常显示", async () => {
    ipc.overrides.set(
      "last_launch_log",
      (): LaunchLogDto => ({ path: "latest.log", started_at: NOW - DAY, lines: [{ at: NOW - DAY, level: "info", source: "launcher", text: "检查游戏文件" }], omitted: 0, ended: null }),
    );
    await open("logs");
    expect(text()).toContain("全部1警告及以上0");
    expect(text()).not.toContain("本次游戏未记录输出");
  });

  it("时间线最新在前；可回滚的更新一键回滚，安装事件写明原因", async () => {
    history = [
      { kind: "install", id: "100-000", at: Math.floor(NOW / 1000) - 3600, files: ["sodium-0.5.jar"] },
      {
        kind: "update",
        id: "200-000",
        at: Math.floor(NOW / 1000) - 60,
        file_name: "sodium.jar",
        old_file: "sodium-0.5.jar",
        from_version: "v05",
        to_version: "v06",
        title: "Sodium",
        from_version_number: "0.5.0",
        to_version_number: "0.6.0",
      },
    ];
    await open("logs");
    const items = [...document.querySelectorAll("ol > li")].map(textOf);
    expect(items[0]).toContain("更新 Sodium");
    expect(items[1]).toContain("安装 sodium-0.5");
    expect(items[1]).toContain("安装事件不支持回滚，请直接移除对应文件");
    expect(text()).toContain("2 条记录 · 1 条可回滚");
    click(button("回滚到 0.5.0"));
    await flush();
    expect(callsOf(ipc, "rollback")).toEqual([{ versionId: ID, eventId: "200-000" }]);
  });

  it("从没启动过：控制台位置给空状态", async () => {
    await open("logs");
    expect(text()).toContain("暂无日志");
    expect(text()).toContain("暂无启动记录");
  });

  it("最近一次启动的日志：无关的状态变化不重建日志行，计数照常", async () => {
    const at = NOW - DAY;
    const lines: LaunchLogDto["lines"] = Array.from({ length: 40 }, (_, i) => ({
      at: at + i * 1000,
      level: i === 0 ? "error" : i % 4 === 0 ? "warn" : "info",
      source: i % 2 === 0 ? "game" : "launcher",
      text: `第 ${i} 行`,
    }));
    ipc.overrides.set("last_launch_log", (): LaunchLogDto => ({ path: "latest.log", started_at: at, lines, omitted: 0, ended: { at: at + 60_000, outcome: "exited" } }));
    // jsdom 不做布局：给日志区一个视口高，虚拟列表才会画出行
    vi.spyOn(Element.prototype, "clientHeight", "get").mockImplementation(function (this: Element) {
      return this.getAttribute("role") === "log" ? 220 : 0;
    });
    await open("logs");
    const row = () => document.querySelector('[role="log"] [data-index="0"]');
    const first = row();
    expect(first?.textContent).toContain("第 0 行");
    expect(byRole("radio", /^警告及以上/).textContent).toBe("警告及以上10");
    act(() => {
      launcher.actions.toast("info", "无关的通知");
    });
    await flush();
    expect(row()).toBe(first);
    expect(byRole("radio", /^错误/).textContent).toBe("错误1");
    // 唯一的错误行来自游戏：只看启动器的错误时一行不剩，说明写在日志区里
    click(byRole("radio", APP_NAME));
    expect(byRole("radio", /^错误/).textContent).toBe("错误0");
    click(byRole("radio", /^错误/));
    expect(document.querySelector('[role="log"]')?.textContent).toContain("当前筛选下暂无日志行");
  });
});

describe("实例详情：崩溃诊断", () => {
  it("内存不足：一键调到 当前 + 2 GB，并可撤销回跟随全局", async () => {
    crash = report([{ category: "out_of_memory" }], NOW - 60_000);
    await open("crash");
    expect(text()).toContain("找到 1 条线索，日志指向内存不足");
    expect(text()).toContain("本次的最大内存为 4 GB，日志中出现了内存耗尽。");
    expect(text()).toContain("当前最大内存 4 GB（跟随全局），只更改此实例");
    click(button("调到 6 GB"));
    await flush();
    const first = callsOf(ipc, "set_instance_settings");
    expect((first[0].settings as InstanceSettingsDto).memory_mb).toBe(6144);
    const toast = launcher.state.toasts.find((t) => t.title === "「樱花生存」的内存已更改为 6 GB");
    expect(toast?.body).toBe("下次启动生效");
    expect(text()).toContain("已调整为 6 GB，下次启动生效");
    click(button("撤销"));
    await flush();
    const all = callsOf(ipc, "set_instance_settings");
    expect((all[1].settings as InstanceSettingsDto).memory_mb).toBeNull();
    expect(text()).toContain("当前最大内存 4 GB（跟随全局），只更改此实例");
  });

  it("Java 版本不匹配、本机没有要求的版本：下载 Java N，装好后固定给这个实例", async () => {
    crash = report([{ category: "java_version_mismatch", detail: "has been compiled by a more recent version of the Java Runtime (class file version 66.0)" }], NOW - 60_000);
    ipc.overrides.set("install_java", () => ({ component: "java-runtime-delta", version: { major: 22, minor: 0, security: 2, patch: 0, build: 9, raw: "22.0.2+9" }, java_executable: "C:/Petal/runtime/22/bin/java.exe" }));
    await open("crash");
    expect(text()).toContain("本机未安装 Java 22，下载后此实例固定使用它");
    click(button("下载 Java 22"));
    await flush();
    expect(callsOf(ipc, "install_java").map((a) => a.requiredMajor)).toEqual([22]);
    expect(text()).toContain("已加入下载队列，下载后此实例固定使用它");
    const pinned = callsOf(ipc, "set_instance_settings").map((a) => (a.settings as InstanceSettingsDto).java);
    expect(pinned).toEqual(["C:/Petal/runtime/22/bin/java.exe"]);
    expect(callsOf(ipc, "set_instance_settings")[0].id).toBe(ID);
    expect(toastTitles()).toContain("Java 22 已就绪");
  });

  it("复制日志路径：复制的是这一局的会话日志；写入成功原位换成「已复制」；失败只报一次错，按钮保持原样", async () => {
    crash = report([{ category: "out_of_memory" }], NOW - 60_000);
    const writeText = vi.fn(() => Promise.resolve());
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
    await open("crash");
    click(button("复制日志路径"));
    await flush();
    expect(writeText).toHaveBeenCalledWith(`D:/Games/.minecraft/versions/${ID}/logs/latest.log`);
    expect(button("已复制").getAttribute("aria-label")).toBe("已复制");
    act(() => {
      vi.advanceTimersByTime(2000);
    });
    writeText.mockImplementation(() => Promise.reject(new Error("剪贴板被占用")));
    click(button("复制日志路径"));
    await flush();
    expect(toastTitles().filter((t) => t === "复制失败")).toHaveLength(1);
    expect(() => button("已复制")).toThrow();
  });

  it("没有崩溃记录时是空状态，按钮去日志页", async () => {
    await open("crash");
    expect(text()).toContain("暂无崩溃记录");
    click(button("查看启动日志"));
    await flush();
    expect(nav.route).toEqual({ page: "instance", id: ID, tab: "logs" });
  });

  it("日志指向的 Mod：对上已装文件的给开关，停用后提示再启动一次", async () => {
    crash = { ...report([{ category: "mixin_failure" }], NOW - 60_000), suspects: [{ mod_id: "sodium", file_name: "sodium.jar" }, { mod_id: "ghost", file_name: null }] };
    await open("crash");
    expect(text()).toContain("不在列表中");
    expect(text()).toContain("日志中未包含文件名");
    click(byRole("switch", "停用 Sodium"));
    await flush();
    expect(callsOf(ipc, "set_mod_enabled")).toEqual([{ versionId: ID, fileName: "sodium.jar", enabled: false }]);
    const toast = launcher.state.toasts.find((t) => t.title === "已停用 Sodium");
    expect(toast?.body).toBe("再启动一次，查看问题是否仍存在");
  });

  it("前置装着、版本不对：线索不说缺少，一键尝试不给停用，带去 Mod 页", async () => {
    const api = modDto("fabric-api-0.83.0.jar", "Fabric API");
    if (api.metadata === null) throw new Error("modDto 总带元数据");
    mods = [{ ...api, metadata: { ...api.metadata, mod_id: "fabric-api" } }, modDto("yacl.jar", "YACL")];
    crash = report(
      [
        { category: "game_version_mismatch", detail: "fabric-api" },
        { category: "dependency_version_mismatch", detail: "fabric-api" },
      ],
      NOW - 60_000,
    );
    await open("crash");
    expect(text()).toContain("找到 2 条线索，日志指向版本不符与前置版本不匹配");
    expect(text()).toContain("日志指向 fabric-api 已安装，但版本不匹配。");
    expect(text()).not.toContain("缺少");
    expect(() => button("停用 Fabric API")).toThrow();
    expect(text()).toContain("其他 Mod 依赖 Fabric API 才能启动，请在 Mod 页更新，不建议停用");
    click(button("查看 Mod"));
    await flush();
    expect(nav.route).toEqual({ page: "instance", id: ID, tab: "mods" });
  });

  it("前置版本不对、列表里找不到它：去发现页按 id 查找，安装目标预选这个实例", async () => {
    crash = report([{ category: "dependency_version_mismatch", detail: "cloth-config" }], NOW - 60_000);
    await open("crash");
    click(button("在发现页查找"));
    await flush();
    expect(nav.route).toEqual({ page: "discover", query: "cloth-config", kind: "mod", forInstance: ID });
  });

  it("停在诊断页时又崩了一次：一键尝试按新报告重新推，不留着上一份的完成态", async () => {
    crash = report([{ category: "out_of_memory" }], NOW - 60_000);
    await open("crash");
    click(button("调到 6 GB"));
    await flush();
    expect(text()).toContain("已调整为 6 GB，下次启动生效");
    crash = report([{ category: "mixin_failure", detail: "sodium" }], NOW);
    await act(async () => {
      invalidate(`crash:${ID}`);
      await settle(20);
    });
    expect(text()).toContain("找到 1 条线索，日志指向 Mixin 注入失败");
    expect(button("停用 Sodium").textContent).toBe("停用 Sodium");
    expect(text()).not.toContain("已调整为 6 GB");
    expect(() => button("撤销")).toThrow();
  });

  it("版本要求的 Java 无法读取：一键尝试原位报错并能重试，不一直停在骨架", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, java_major: null } : i));
    let fail = true;
    ipc.overrides.set("required_java", () => {
      if (fail) throw new IpcError("network_failed", "版本清单下载失败");
      return 21;
    });
    crash = report([{ category: "out_of_memory" }], NOW - 60_000);
    await open("crash");
    expect(text()).toContain("版本清单下载失败");
    fail = false;
    click(button("重试"));
    await flush();
    expect(text()).not.toContain("版本清单下载失败");
    expect(button("调到 6 GB").textContent).toBe("调到 6 GB");
  });

  it("Mod 列表无法读取：一键尝试与日志指向的 Mod 都原位报错，不一直停在骨架", async () => {
    let fail = true;
    ipc.overrides.set("list_mods", () => {
      if (fail) throw new IpcError("io", "mods 目录读不出来");
      return mods;
    });
    crash = report([{ category: "out_of_memory" }], NOW - 60_000);
    await open("crash");
    expect(text().split("mods 目录读不出来").length - 1).toBe(2);
    fail = false;
    click(button("重试"));
    await flush();
    expect(text()).not.toContain("mods 目录读不出来");
    expect(button("调到 6 GB").textContent).toBe("调到 6 GB");
  });

  describe("一键尝试要的某一样无法读取：标题照实说是哪一样", () => {
    /** 卡片按标题找：一键尝试与日志指向的 Mod 各是一张（卡片根带 data-pad）。 */
    const cardOf = (title: string): HTMLElement => {
      const heading = [...document.querySelectorAll("h2, h3")].find((h) => h.textContent === title);
      const found = heading === undefined ? null : heading.closest<HTMLElement>("[data-pad]");
      if (found === null) throw new Error(`找不到卡片 ${title}`);
      return found;
    };
    const cases: { what: string; title: string; arrange(): void }[] = [
      {
        what: "实例设置",
        title: "无法读取实例设置",
        arrange: () =>
          ipc.overrides.set("get_instance_settings", () => {
            throw new IpcError("io", "instance.json 读不出来");
          }),
      },
      {
        what: "本机内存",
        title: "无法读取本机内存",
        arrange: () =>
          ipc.overrides.set("memory_advice", () => {
            throw new IpcError("io", "查询物理内存失败");
          }),
      },
      {
        what: "本机的 Java 列表",
        title: "无法读取本机的 Java 列表",
        arrange: () =>
          ipc.overrides.set("detect_java", () => {
            throw new IpcError("io", "注册表读不出来");
          }),
      },
      {
        what: "版本要求的 Java",
        title: "无法读取此版本要求的 Java",
        arrange: () => {
          instances = instances.map((i) => (i.id === ID ? { ...i, java_major: null } : i));
          ipc.overrides.set("required_java", () => {
            throw new IpcError("network_failed", "版本清单下载失败");
          });
        },
      },
      {
        what: "Mod 列表",
        title: "无法读取 Mod 列表",
        arrange: () =>
          ipc.overrides.set("list_mods", () => {
            throw new IpcError("io", "mods 目录读不出来");
          }),
      },
    ];

    for (const c of cases) {
      it(`${c.what}读不出来时写「${c.title}」，不写读不到崩溃报告`, async () => {
        c.arrange();
        crash = report([{ category: "out_of_memory" }], NOW - 60_000);
        await open("crash");
        const fixes = cardOf("一键尝试");
        expect(fixes.textContent).toContain(c.title);
        expect(fixes.textContent).not.toContain("无法读取崩溃报告");
      });
    }

    it("Mod 列表读不出来时「日志指向的 Mod」同样写无法读取 Mod 列表", async () => {
      ipc.overrides.set("list_mods", () => {
        throw new IpcError("io", "mods 目录读不出来");
      });
      crash = { ...report([{ category: "mixin_failure" }], NOW - 60_000), suspects: [{ mod_id: "sodium", file_name: "sodium.jar" }] };
      await open("crash");
      expect(text()).not.toContain("无法读取崩溃报告");
      expect(text().split("无法读取 Mod 列表").length - 1).toBe(2);
    });
  });

  describe("Mod 启停在重扫回来之前", () => {
    const SUSPECT_SODIUM = [{ mod_id: "sodium", file_name: "sodium.jar" }];
    /** 一键尝试的按钮：与「日志指向的 Mod」的开关同名，按不是开关的那个找。 */
    const fixButton = (name: string): HTMLButtonElement => {
      const found = [...document.querySelectorAll<HTMLButtonElement>('button:not([role="switch"])')].find((b) => b.textContent === name);
      if (found === undefined) throw new Error(`找不到一键尝试按钮 ${name}`);
      return found;
    };

    it("停用请求还没回来时开关带原因禁用：第二下不发命令", async () => {
      crash = { ...report([{ category: "mixin_failure" }], NOW - 60_000), suspects: SUSPECT_SODIUM };
      const disk = modDisk();
      await open("crash");
      const pending = deferred<string>();
      ipc.overrides.set("set_mod_enabled", () => pending.promise);
      click(byRole("switch", "停用 Sodium"));
      await flush();
      const toggle = byRole("switch", "启用 Sodium");
      expect(toggle.getAttribute("aria-disabled")).toBe("true");
      click(toggle);
      await flush();
      expect(callsOf(ipc, "set_mod_enabled")).toEqual([{ versionId: ID, fileName: "sodium.jar", enabled: false }]);
      disk.files.delete("sodium.jar");
      disk.files.add("sodium.jar.disabled");
      await act(async () => {
        pending.resolve("sodium.jar.disabled");
        await settle(20);
      });
      expect(byRole("switch", "启用 Sodium").getAttribute("aria-disabled")).toBeNull();
    });

    it("同一帧里连点两下开关：开关还没重渲染成禁用，第二下也不发命令", async () => {
      crash = { ...report([{ category: "mixin_failure" }], NOW - 60_000), suspects: SUSPECT_SODIUM };
      const disk = modDisk();
      await open("crash");
      const pending = deferred<string>();
      ipc.overrides.set("set_mod_enabled", () => pending.promise);
      const toggle = byRole("switch", "停用 Sodium");
      act(() => {
        toggle.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
        toggle.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
      });
      await flush();
      expect(callsOf(ipc, "set_mod_enabled")).toEqual([{ versionId: ID, fileName: "sodium.jar", enabled: false }]);
      disk.files.delete("sodium.jar");
      disk.files.add("sodium.jar.disabled");
      await act(async () => {
        pending.resolve("sodium.jar.disabled");
        await settle(20);
      });
      expect(callsOf(ipc, "set_mod_enabled")).toHaveLength(1);
      expect(toastTitles()).toEqual(["已停用 Sodium"]);
    });

    it("停用后列表还没重扫回来又点回启用：按盘上已改好的文件名调后端，不报冲突", async () => {
      crash = { ...report([{ category: "mixin_failure" }], NOW - 60_000), suspects: SUSPECT_SODIUM };
      const disk = modDisk();
      await open("crash");
      disk.hold();
      click(byRole("switch", "停用 Sodium"));
      await flush();
      click(byRole("switch", "启用 Sodium"));
      await flush();
      expect(callsOf(ipc, "set_mod_enabled")).toEqual([
        { versionId: ID, fileName: "sodium.jar", enabled: false },
        { versionId: ID, fileName: "sodium.jar.disabled", enabled: true },
      ]);
      expect(toastTitles()).toEqual(["已停用 Sodium", "已启用 Sodium"]);
      await disk.release();
      expect([...disk.files].sort()).toEqual(["fabric-api.jar", "sodium.jar"]);
      expect(byRole("switch", "停用 Sodium").getAttribute("aria-checked")).toBe("true");
    });

    it("一键尝试停用之后、列表还没重扫回来：开关跟着显示已停用，点回启用用盘上的新名字", async () => {
      crash = { ...report([{ category: "mixin_failure", detail: "sodium" }], NOW - 60_000), suspects: SUSPECT_SODIUM };
      const disk = modDisk();
      await open("crash");
      disk.hold();
      click(fixButton("停用 Sodium"));
      await flush();
      const toggle = byRole("switch", "启用 Sodium");
      expect(toggle.getAttribute("aria-checked")).toBe("false");
      click(toggle);
      await flush();
      expect(callsOf(ipc, "set_mod_enabled")).toEqual([
        { versionId: ID, fileName: "sodium.jar", enabled: false },
        { versionId: ID, fileName: "sodium.jar.disabled", enabled: true },
      ]);
      expect(toastTitles()).not.toContain("Mod 开关未生效");
    });

    it("开关停用、重扫回来之后再点一键尝试的「停用」：按盘上的名字调后端，不拿推荐时的旧名报冲突", async () => {
      crash = { ...report([{ category: "mixin_failure", detail: "sodium" }], NOW - 60_000), suspects: SUSPECT_SODIUM };
      const disk = modDisk();
      await open("crash");
      click(byRole("switch", "停用 Sodium"));
      await flush();
      expect(byRole("switch", "启用 Sodium").getAttribute("aria-checked")).toBe("false");
      click(fixButton("停用 Sodium"));
      await flush();
      expect(callsOf(ipc, "set_mod_enabled")).toEqual([
        { versionId: ID, fileName: "sodium.jar", enabled: false },
        { versionId: ID, fileName: "sodium.jar.disabled", enabled: false },
      ]);
      expect(toastTitles()).not.toContain("Mod 开关未生效");
      expect([...disk.files].sort()).toEqual(["fabric-api.jar", "sodium.jar.disabled"]);
      expect(text()).toContain("已停用 1 个文件");
    });
  });
});

/**
 * 按盘上的文件名应答启停与重扫，规则与后端一致：已是目标状态原样返回，目标名已存在报 mod_state_conflict。
 * hold() 之后的重扫停在半路直到 release()，模拟大实例扫 mods 目录要好一阵。
 */
function modDisk(): { files: Set<string>; hold(): void; release(): Promise<void> } {
  const keyOf = (fileName: string) => fileName.replace(/\.disabled$/, "");
  const byKey = new Map(mods.map((m) => [keyOf(m.file_name), m]));
  const files = new Set(mods.map((m) => m.file_name));
  let gate: Deferred<void> | null = null;
  ipc.overrides.set("list_mods", async () => {
    if (gate !== null) await gate.promise;
    return [...files].map((f) => {
      const base = byKey.get(keyOf(f));
      if (base === undefined) throw new Error(`盘上多出一个测试没有准备的文件 ${f}`);
      return { ...base, file_name: f, enabled: !f.endsWith(".disabled") };
    });
  });
  ipc.overrides.set("set_mod_enabled", (args) => {
    const fileName = String(args.fileName);
    const target = args.enabled === true ? keyOf(fileName) : `${keyOf(fileName)}.disabled`;
    if (target === fileName) return fileName;
    if (files.has(target)) throw new IpcError("mod_state_conflict", `模组启禁状态切换失败: 目标文件已存在 ${target}`);
    if (!files.has(fileName)) throw new IpcError("mod_platform_failed", `文件 IO 失败: ${fileName}`);
    files.delete(fileName);
    files.add(target);
    return target;
  });
  return {
    files,
    hold: () => {
      gate = deferred<void>();
    },
    release: async () => {
      const held = gate;
      gate = null;
      await act(async () => {
        if (held !== null) held.resolve();
        await settle(20);
      });
    },
  };
}

describe("实例详情：存档直达", () => {
  const playButton = (name: string) => {
    const found = [...document.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.getAttribute("aria-label") === `进入「${name}」`);
    if (found === undefined) throw new Error(`找不到「进入「${name}」」`);
    return found;
  };
  /** 悬停后关联的提示气泡里的文字；没有关联气泡时报错。 */
  const hoverTip = async (el: HTMLButtonElement): Promise<string> => {
    act(() => {
      el.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tipId = el.getAttribute("aria-describedby");
    if (tipId === null) throw new Error(`「${el.getAttribute("aria-label")}」悬停后没有关联提示气泡`);
    const tip = document.getElementById(tipId);
    if (tip === null) throw new Error("提示气泡不在文档里");
    return textOf(tip);
  };

  it("「进入」以世界文件夹名直达：launch_game 的 quickPlay 是 singleplayer 加文件夹名，不是 level 里的世界名", async () => {
    ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
    await open("overview");
    click(playButton("新世界"));
    await flush();
    const calls = callsOf(ipc, "launch_game");
    expect(calls).toHaveLength(1);
    expect(calls[0]).toMatchObject({ versionId: ID, offlineName: null });
    expect(calls[0].quickPlay).toEqual({ kind: "singleplayer", world_dir_name: "w2" });
    expect(launcher.state.sessions).toMatchObject([{ instanceId: ID, quickPlay: { kind: "singleplayer", world_dir_name: "w2" } }]);
  });

  it("1.20 之前的版本：「进入」可聚焦但 aria-disabled，悬停写明原因，点了不启动；打开文件夹照常", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, mc_version: "1.12.2", quick_play: { singleplayer: false, multiplayer: true } } : i));
    await open("overview");
    const play = playButton("新世界");
    expect(play.disabled).toBe(false);
    expect(play.getAttribute("aria-disabled")).toBe("true");
    expect(await hoverTip(play)).toContain("1.20 之前的版本无法直接进入存档");
    click(play);
    await flush();
    expect(callsOf(ipc, "launch_game")).toHaveLength(0);
    expect(launcher.state.sessions).toEqual([]);
    const folder = [...document.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.getAttribute("aria-label") === "打开「新世界」所在文件夹");
    expect(folder?.getAttribute("aria-disabled")).toBeNull();
  });

  it("后端在备份或恢复存档（含游戏退出后的自动备份）：每行「进入」写明正在处理存档，点了不发 launch_game；打开文件夹照常", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, activity: "backing_up" } : i));
    await open("overview");
    for (const name of ["新世界", "旧世界"]) {
      expect(playButton(name).getAttribute("aria-disabled")).toBe("true");
      expect(await hoverTip(playButton(name))).toContain("正在处理存档，完成后才能启动");
    }
    click(playButton("新世界"));
    await flush();
    expect(callsOf(ipc, "launch_game")).toHaveLength(0);
    expect(launcher.state.sessions).toEqual([]);
    const folder = [...document.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.getAttribute("aria-label") === "打开「新世界」所在文件夹");
    expect(folder?.getAttribute("aria-disabled")).toBeNull();
  });

  it("后端在备份或恢复存档：头图的启动胶囊带原因禁用、保持可聚焦，点了不发 launch_game；备份结束后恢复可点", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, activity: "backing_up" } : i));
    await open("overview");
    const capsule = () => {
      const found = document.querySelector<HTMLButtonElement>(`[role="group"][aria-label="启动「${ID}」"] button`);
      if (found === null) throw new Error("找不到启动胶囊的按钮");
      return found;
    };
    expect(capsule().textContent).toBe("启动游戏");
    expect(capsule().getAttribute("aria-disabled")).toBe("true");
    expect(capsule().disabled).toBe(false);
    expect(await hoverTip(capsule())).toBe("正在处理存档，完成后才能启动");
    click(capsule());
    await flush();
    expect(callsOf(ipc, "launch_game")).toHaveLength(0);
    expect(launcher.state.sessions).toEqual([]);

    instances = instances.map((i) => (i.id === ID ? { ...i, activity: null } : i));
    await act(async () => {
      await launcher.actions.refreshInstances();
    });
    await flush();
    expect(capsule().getAttribute("aria-disabled")).toBeNull();
  });

  it("别的实例正以它为基底：每行「进入」写明是哪个实例在用，与启动入口同一句，点了不发 launch_game", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, activity: "inherited", used_by: "Fabric 整合" } : i));
    await open("overview");
    for (const name of ["新世界", "旧世界"]) {
      expect(playButton(name).getAttribute("aria-disabled")).toBe("true");
      expect(await hoverTip(playButton(name))).toContain("实例「Fabric 整合」正在使用它，结束后才能启动");
    }
    click(playButton("新世界"));
    await flush();
    expect(callsOf(ipc, "launch_game")).toHaveLength(0);
  });

  it("读不出版本信息：每行都写「此实例的版本信息不完整」", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, quick_play: null } : i));
    await open("overview");
    for (const name of ["新世界", "旧世界"]) {
      expect(playButton(name).getAttribute("aria-disabled")).toBe("true");
      expect(await hoverTip(playButton(name))).toContain("此实例的版本信息不完整");
    }
  });

  it("本实例在启动、在运行：分别写「正在启动此实例」「游戏正在运行」，点了不再发 launch_game", async () => {
    const launched = deferred<{ pid: number }>();
    ipc.overrides.set("launch_game", () => launched.promise);
    await open("overview");
    const play = playButton("新世界");
    focusByKeyboard(play);
    click(play);
    await flush();
    expect(play.getAttribute("aria-busy")).toBe("true");
    expect(play.querySelector('[data-glyph="spinner"]')).not.toBeNull();
    expect(playButton("旧世界").querySelector('[data-glyph="play"]')).not.toBeNull();
    expect(playButton("旧世界").getAttribute("aria-busy")).toBeNull();
    expect(document.activeElement).toBe(play);
    expect(await hoverTip(playButton("旧世界"))).toContain("正在启动此实例");
    click(play);
    click(playButton("旧世界"));
    launched.resolve({ pid: 1 });
    await flush();
    expect(play.getAttribute("aria-busy")).toBeNull();
    expect(play.querySelector('[data-glyph="play"]')).not.toBeNull();
    expect(play.getAttribute("aria-disabled")).toBe("true");
    expect(document.activeElement).toBe(play);
    expect(await hoverTip(playButton("旧世界"))).toContain("游戏正在运行");
    click(playButton("旧世界"));
    await flush();
    expect(callsOf(ipc, "launch_game")).toHaveLength(1);
  });

  it("存档直达的整合包预检只在目标行显示进度，取消后恢复且不启动游戏", async () => {
    const check = deferred<{ kind: "proceed"; notice: null }>();
    instances = instances.map((i) =>
      i.id === ID ? { ...i, modpack: { platform: "modrinth", project_id: "rlc", version_id: "v1", name: "RLCraft", version: "2.9.3" } } : i,
    );
    ipc.overrides.set("pack_gate_check", () => check.promise);
    await open("overview");
    click(playButton("旧世界"));
    await flush();
    expect(callsOf(ipc, "pack_gate_check")).toEqual([{ id: ID, mode: "full" }]);
    expect(playButton("旧世界").querySelector('[data-glyph="spinner"]')).not.toBeNull();
    expect(playButton("新世界").querySelector('[data-glyph="play"]')).not.toBeNull();
    expect(playButton("新世界").getAttribute("aria-disabled")).toBe("true");

    act(() => launcher.actions.cancelPackCheck(ID));
    check.resolve({ kind: "proceed", notice: null });
    await flush();
    expect(playButton("旧世界").getAttribute("aria-busy")).toBeNull();
    expect(playButton("旧世界").querySelector('[data-glyph="play"]')).not.toBeNull();
    expect(playButton("新世界").getAttribute("aria-disabled")).toBeNull();
    expect(callsOf(ipc, "launch_game")).toEqual([]);
  });

  it.each(["成功", "失败"])("存档直达在整合包自动对齐后的重扫%s时续接或恢复进度标记", async (scanResult) => {
    const check = deferred<PackGateVerdictDto>();
    const checkLocal = deferred<PackGateVerdictDto>();
    const synced = deferred<ModpackSyncOutcomeDto>();
    const scan = deferred<InstanceDto[]>();
    const launched = deferred<{ pid: number }>();
    instances = instances.map((i) =>
      i.id === ID ? { ...i, modpack: { platform: "modrinth", project_id: "rlc", version_id: "v1", name: "RLCraft", version: "2.9.3" } } : i,
    );
    ipc.overrides.set("pack_gate_check", ({ mode }) => (mode === "full" ? check.promise : checkLocal.promise));
    ipc.overrides.set("update_modpack", () => synced.promise);
    ipc.overrides.set("launch_game", () => launched.promise);
    await open("overview");
    const progress = () => playButton("新世界").querySelector('[data-glyph="spinner"]');
    click(playButton("新世界"));
    await flush();
    const marker = progress();
    expect(marker).not.toBeNull();

    check.resolve({ kind: "update", version_id: "v2", version_label: "3.0", plan_digest: "digest" });
    await flush();
    expect(callsOf(ipc, "update_modpack")).toEqual([expect.objectContaining({ id: ID, versionId: "v2" })]);
    expect(progress()).toBe(marker);
    expect(playButton("旧世界").getAttribute("aria-busy")).toBeNull();
    expect(playButton("旧世界").getAttribute("aria-disabled")).toBe("true");

    ipc.overrides.set("list_instances", () => scan.promise);
    synced.resolve(modpackSyncOutcomeDto({ instance_id: ID }));
    await flush();
    expect(launcher.state.tasks.find((task) => task.instanceId === ID)?.status).toBe("done");
    expect(progress()).toBe(marker);
    if (scanResult === "失败") {
      scan.reject(new IpcError("network_failed", "重扫实例失败"));
      await flush();
      expect(progress()).toBeNull();
      expect(playButton("新世界").querySelector('[data-glyph="play"]')).not.toBeNull();
      expect(launcher.state.landingTaskIds).toEqual([]);
      expect(callsOf(ipc, "launch_game")).toEqual([]);
      return;
    }
    scan.resolve(instances);
    await flush();
    expect(callsOf(ipc, "pack_gate_check")).toEqual([{ id: ID, mode: "full" }, { id: ID, mode: "local_only" }]);
    expect(progress()).toBe(marker);

    checkLocal.resolve({ kind: "proceed", notice: null });
    await flush();
    expect(callsOf(ipc, "launch_game")).toEqual([expect.objectContaining({ quickPlay: { kind: "singleplayer", world_dir_name: "w2" } })]);
    expect(progress()).toBe(marker);
    launched.resolve({ pid: 1 });
    await flush();
    expect(progress()).toBeNull();
    expect(playButton("新世界").querySelector('[data-glyph="play"]')).not.toBeNull();
  });

  it.each(["普通启动", "另一个实例直达同名存档"])("%s时，本实例的存档按钮仍显示播放图标", async (kind) => {
    const launched = deferred<{ pid: number }>();
    ipc.overrides.set("launch_game", () => launched.promise);
    await open("overview");
    act(() => {
      if (kind === "普通启动") void launcher.actions.launch(ID);
      else void launcher.actions.quickPlay("创造", { kind: "singleplayer", world_dir_name: "w2" });
    });
    await flush();
    expect(callsOf(ipc, "launch_game")).toHaveLength(1);
    const play = playButton("新世界");
    expect(play.getAttribute("aria-disabled")).toBe("true");
    expect(play.getAttribute("aria-busy")).toBeNull();
    expect(play.querySelector('[data-glyph="play"]')).not.toBeNull();
    launched.resolve({ pid: 1 });
    await flush();
  });

  it.each([
    ["spawn_failed", "failed"],
    ["cancelled", "stopped"],
  ])("存档直达以 %s 结束后，目标行恢复播放图标并可再次启动", async (code, phase) => {
    const launched = deferred<{ pid: number }>();
    ipc.overrides.set("launch_game", () => launched.promise);
    await open("overview");
    click(playButton("新世界"));
    await flush();
    expect(playButton("新世界").getAttribute("aria-busy")).toBe("true");

    launched.reject(new IpcError(code, "启动结束", code === "spawn_failed" ? { message: "进程未能启动" } : undefined));
    await flush();
    expect(sessionOf(launcher.state, ID)?.phase).toBe(phase);
    expect(playButton("新世界").getAttribute("aria-busy")).toBeNull();
    expect(playButton("新世界").querySelector('[data-glyph="play"]')).not.toBeNull();
    expect(playButton("新世界").getAttribute("aria-disabled")).toBeNull();
  });

  it("另一个实例在运行、此实例隔离：「进入」照常可点，以这次的 quickPlay 再开一局，两局并存", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, isolated: true } : i));
    ipc.overrides.set("launch_game", () => ({ pid: 1 }));
    await open("overview");
    await act(async () => {
      await launcher.actions.launch("创造");
    });
    await flush();
    const play = playButton("旧世界");
    expect(play.getAttribute("aria-disabled")).toBeNull();
    click(play);
    await flush();
    expect(launcher.state.launchPrompt).toBeNull();
    expect(callsOf(ipc, "launch_game").map((a) => [a.versionId, a.quickPlay])).toEqual([
      ["创造", null],
      [ID, { kind: "singleplayer", world_dir_name: "w1" }],
    ]);
    expect(launcher.state.sessions.map((s) => [s.instanceId, s.phase])).toEqual([
      ["创造", "running"],
      [ID, "running"],
    ]);
  });

  it("另一个实例在运行、两者都不隔离：「进入」写明共用游戏目录，点了不发 launch_game", async () => {
    ipc.overrides.set("launch_game", () => ({ pid: 1 }));
    await open("overview");
    await act(async () => {
      await launcher.actions.launch("创造");
    });
    await flush();
    const play = playButton("旧世界");
    expect(play.getAttribute("aria-disabled")).toBe("true");
    expect(await hoverTip(play)).toContain("「创造」正在运行，与此实例共用游戏目录。请为其中一个实例开启隔离后再同时运行");
    click(play);
    await flush();
    expect(callsOf(ipc, "launch_game").map((a) => a.versionId)).toEqual(["创造"]);
    expect(launcher.state.sessions.map((s) => [s.instanceId, s.phase])).toEqual([["创造", "running"]]);
  });

  it("启动时发现版本文件没了：重扫实例列表，入口才换得成修复并启动", async () => {
    ipc.overrides.set("launch_game", () => {
      throw new IpcError("version_not_installed", `本地未安装版本 ${ID}`, { id: ID });
    });
    await open("overview");
    const before = callsOf(ipc, "list_instances").length;
    await act(async () => {
      await expect(launcher.actions.launch(ID)).rejects.toThrow(`本地未安装版本 ${ID}`);
    });
    await flush();
    expect(launcher.state.sessions).toEqual([]);
    expect(callsOf(ipc, "list_instances").length).toBeGreaterThan(before);
  });

  it("直达失败（存档已被移走）：外层报「无法启动」类错误，正文是后端原文，会话回到启动前", async () => {
    ipc.overrides.set("launch_game", () => {
      throw new IpcError("world_not_found", `未找到实例 ${ID} 中的存档 w2`, { version_id: ID, world: "w2" });
    });
    await open("overview");
    click(playButton("新世界"));
    await flush();
    expect(launcher.state.sessions).toEqual([]);
    expect(launcher.state.toasts.filter((t) => t.tone === "error").map((t) => [t.title, t.body])).toEqual([[`「${ID}」启动失败`, `未找到实例 ${ID} 中的存档 w2`]]);
  });
});

function report(diagnoses: { category: CrashReportDto["diagnoses"][number]["category"]; detail?: string }[], at: number): CrashReportDto {
  return {
    at,
    exit_code: -1,
    session_started_at: at - 600_000,
    log_path: `D:/Games/.minecraft/versions/${ID}/logs/latest.log`,
    diagnoses: diagnoses.map((d, i) => ({
      category: d.category,
      summary: "",
      advice: "",
      detail: d.detail === undefined ? null : d.detail,
      matched: "java.lang.OutOfMemoryError: Java heap space",
      line: 18 + i,
      context: ["[19:04:10] [Render thread/INFO]: x", "[19:04:11] [Render thread/WARN]: y"],
      source: "session_log",
    })),
    suspects: [],
    java: { major: 21, path: "C:/Java/jdk-21/bin/java.exe", is_64bit: true },
    max_memory_mb: 4096,
    warnings: [],
    exit_code_note: null,
    scanned_files: [],
  };
}

/** 重新挂载前清掉调用记录与资源缓存，保留本用例的改写。 */
function resetRecorderKeepOverrides() {
  const saved = new Map(ipc.overrides);
  resetRecorder(ipc);
  for (const [k, v] of saved) ipc.overrides.set(k, v);
}

describe("实例详情：存档备份", () => {
  const MB = 1024 * 1024;
  const HOUR = 3600 * 1000;
  let list: WorldBackupListDto;

  function backup(file: string, kind: WorldBackupDto["kind"], createdAt: number, sizeBytes: number, levelName: string | null): WorldBackupDto {
    return { file, kind, created_at: createdAt, size_bytes: sizeBytes, level_name: levelName };
  }

  beforeEach(() => {
    // 故意不按时间排：界面自己按 created_at 倒序
    list = {
      world: "w2",
      scope: "instance",
      dir: `D:/Games/.minecraft/.petalfall/backups/instances/${ID}/w2`,
      backups: [
        backup("b-old.zip", "auto", NOW - 3 * DAY, 300 * MB, "新世界"),
        backup("b-new.zip", "auto", NOW - 2 * HOUR, 412 * MB, "新世界"),
        backup("b-mid.zip", "manual", NOW - DAY - 2 * HOUR, 405 * MB, "最早的名字"),
      ],
      total_bytes: 1117 * MB,
    };
    ipc.overrides.set("list_world_backups", () => list);
    ipc.overrides.set("restore_world_backup", () => new Promise(() => undefined));
    ipc.overrides.set("backup_world", () => new Promise(() => undefined));
    ipc.overrides.set("export_world", () => new Promise(() => undefined));
    ipc.overrides.set("delete_world_backup", (args) => {
      list = { ...list, backups: list.backups.filter((b) => b.file !== args.file) };
      return null;
    });
  });

  const rowMenu = (world: string) => button(`「${world}」的更多操作`);
  const menuItems = () => [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')];
  const menuItem = (label: string) => {
    const found = menuItems().find((el) => textOf(el) === label);
    if (found === undefined) throw new Error(`菜单里没有「${label}」`);
    return found;
  };
  const dialogs = () => [...document.querySelectorAll<HTMLElement>('[role="dialog"]')].filter((d) => d.closest("[data-exiting]") === null);
  const backupsDialog = () => {
    const found = dialogs().find((d) => d.querySelector("h2")?.textContent === "「新世界」的备份");
    if (found === undefined) throw new Error("备份列表弹窗没有打开");
    return found;
  };
  // 删掉的备份那一行还在淡出，已经标了 inert，不算列表的行
  const rows = () => [...backupsDialog().querySelectorAll("li:not([inert])")];

  async function hoverReason(el: HTMLElement): Promise<string> {
    act(() => {
      el.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const tip = [...document.querySelectorAll<HTMLElement>('[role="tooltip"]')].at(-1);
    act(() => {
      el.dispatchEvent(new PointerEvent("pointerout", { bubbles: true, relatedTarget: document.body }));
    });
    if (tip === undefined) throw new Error("悬停后没有提示气泡");
    return textOf(tip);
  }

  async function openBackups() {
    await open("overview");
    click(rowMenu("新世界"));
    click(menuItem("查看备份"));
    await flush();
  }

  async function startGame() {
    ipc.overrides.set("launch_game", () => ({ pid: 42 }));
    await act(async () => {
      await launcher.actions.launch(ID);
      await settle(20);
    });
    expect(sessionOf(launcher.state, ID)?.phase).toBe("running");
  }

  it("存档行的更多菜单：备份存档、查看备份、导出存档、复制存档、重命名、数据包、创建桌面快捷方式，末尾隔开移至回收站，平时都能用", async () => {
    await open("overview");
    click(rowMenu("新世界"));
    expect(menuItems().map(textOf)).toEqual(["备份存档", "查看备份", "导出存档", "复制存档", "重命名", "数据包…", "创建桌面快捷方式", "移至回收站"]);
    expect(menuItem("备份存档").querySelector("svg path")?.getAttribute("d")).toBe(ICON_PATHS.archive.s);
    expect(menuItems().map((el) => el.getAttribute("aria-disabled"))).toEqual([null, null, null, null, null, null, null, null]);
    click(menuItem("备份存档"));
    await flush();
    expect(callsOf(ipc, "backup_world")).toEqual([{ gameDir: "D:/Games/.minecraft", id: ID, world: "w2", taskId: `${launcher.state.tasks[0].id}#1` }]);
    expect(launcher.state.tasks[0]).toMatchObject({ kind: "world_backup", title: "备份「新世界」" });
    expect(toastTitles()).toContain("已开始备份「新世界」");
  });

  it("创建桌面快捷方式：按存档文件夹名直接进入，快捷方式名写成「实例名 - 存档名」", async () => {
    ipc.overrides.set("create_desktop_shortcut", () => `C:\\Users\\Player\\Desktop\\${ID} - 新世界.lnk`);
    await open("overview");
    click(rowMenu("新世界"));
    click(menuItem("创建桌面快捷方式"));
    await flush();
    expect(callsOf(ipc, "create_desktop_shortcut")).toEqual([{ versionId: ID, quickPlay: { kind: "singleplayer", world_dir_name: "w2" }, name: `${ID} - 新世界` }]);
    expect(toastTitles()).toContain(`已在桌面创建「${ID} - 新世界」的快捷方式`);
  });

  it("版本不支持直接进入存档：存档行的「创建桌面快捷方式」禁用，原因与「进入」相同", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, mc_version: "1.12.2", quick_play: { singleplayer: false, multiplayer: true } } : i));
    await open("overview");
    click(rowMenu("新世界"));
    expect(menuItem("创建桌面快捷方式").getAttribute("aria-disabled")).toBe("true");
    click(menuItem("创建桌面快捷方式"));
    await flush();
    expect(callsOf(ipc, "create_desktop_shortcut")).toEqual([]);
  });

  it.each([
    ["「游戏启动后」选了关闭", { after_launch: "close" as const }],
    ["自动备份关着", { world_backup: { auto: false, keep_per_world: 5, max_total_gb: 20 } }],
  ])("%s：游戏运行中的禁用原因不说退出时会自动备份", async (_name, overrides) => {
    bootOverrides(ipc, { instances, config: configDto({ memory: { max_mb: 4096, min_mb: null, auto: false }, ...overrides }) });
    ipc.overrides.set("list_instances", () => instances);
    await open("overview");
    await startGame();
    click(rowMenu("新世界"));
    expect(await hoverReason(menuItem("备份存档"))).toBe("游戏退出后才能备份");
  });

  it("游戏运行中：备份与导出禁用并写明原因，查看备份照常；点了不发命令", async () => {
    await open("overview");
    await startGame();
    click(rowMenu("新世界"));
    expect(menuItem("备份存档").getAttribute("aria-disabled")).toBe("true");
    expect(menuItem("导出存档").getAttribute("aria-disabled")).toBe("true");
    expect(menuItem("查看备份").getAttribute("aria-disabled")).toBeNull();
    expect(await hoverReason(menuItem("备份存档"))).toBe("游戏退出后才能备份。退出时将自动备份一份");
    expect(await hoverReason(menuItem("导出存档"))).toBe("游戏退出后才能备份。退出时将自动备份一份");
    click(menuItem("备份存档"));
    await flush();
    expect(callsOf(ipc, "backup_world")).toEqual([]);
    expect(launcher.state.tasks).toEqual([]);
  });

  it("后端报实例正在改名：备份与导出禁用，原因写实例名与活动", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, activity: "renaming" } : i));
    await open("overview");
    click(rowMenu("新世界"));
    expect(menuItem("备份存档").getAttribute("aria-disabled")).toBe("true");
    expect(await hoverReason(menuItem("备份存档"))).toBe("「樱花生存」正在重命名，完成后请重试");
  });

  it("游戏运行中：复制、重命名、移至回收站与导入都禁用，原因写游戏退出后才能管理存档", async () => {
    await open("overview");
    await startGame();
    click(rowMenu("新世界"));
    for (const label of ["复制存档", "重命名", "移至回收站"]) expect(menuItem(label).getAttribute("aria-disabled"), label).toBe("true");
    expect(await hoverReason(menuItem("重命名"))).toBe("游戏退出后才能管理存档");
    expect(await hoverReason(menuItem("复制存档"))).toBe("游戏退出后才能管理存档");
    click(rowMenu("新世界"));
    click(button("导入存档"));
    expect(menuItem("从压缩包导入").getAttribute("aria-disabled")).toBe("true");
    expect(await hoverReason(menuItem("从文件夹导入"))).toBe("游戏退出后才能管理存档");
  });

  it("重命名：去掉首尾空白后调用 rename_world，只改显示名；空名不能提交", async () => {
    ipc.overrides.set("rename_world", () => null);
    await open("overview");
    click(rowMenu("新世界"));
    click(menuItem("重命名"));
    await flush();
    const dlg = dialogs().at(-1);
    if (dlg === undefined) throw new Error("没有重命名弹窗");
    expect(dlg.querySelector("h2")?.textContent).toBe("重命名存档");
    const input = dlg.querySelector("input");
    if (input === null) throw new Error("没有名称输入框");
    expect(input.value).toBe("新世界");
    typeInto(input, "   ");
    expect(button("重命名", dlg).getAttribute("aria-disabled")).toBe("true");
    expect(dlg.textContent).toContain("请输入存档名称");
    typeInto(input, "  海岛据点 ");
    click(button("重命名", dlg));
    await flush();
    expect(callsOf(ipc, "rename_world")).toEqual([{ id: ID, world: "w2", name: "海岛据点" }]);
  });

  it("移至回收站先确认：确认前不调用，确认后调用 trash_world 并提示", async () => {
    ipc.overrides.set("trash_world", () => null);
    await open("overview");
    click(rowMenu("新世界"));
    click(menuItem("移至回收站"));
    await flush();
    const confirm = dialogs().at(-1);
    if (confirm === undefined) throw new Error("没有确认框");
    expect(confirm.querySelector("h2")?.textContent).toBe("将「新世界」移至回收站？");
    expect(confirm.textContent).toContain("需要时可从回收站还原。此存档的备份将保留。");
    expect(callsOf(ipc, "trash_world")).toHaveLength(0);
    click(button("移至回收站", confirm));
    await flush();
    expect(callsOf(ipc, "trash_world")).toEqual([{ id: ID, world: "w2" }]);
    expect(toastTitles()).toContain("已将「新世界」移至回收站");
  });

  it("从压缩包导入：列出包里的存档并默认全选；较新版本存过的给提醒，与已有文件夹重名的提一句；导入入队 import_worlds", async () => {
    instances = instances.map((i) => (i.id === ID ? { ...i, mc_version: "1.20.1" } : i));
    vi.mocked(pickFile).mockResolvedValueOnce("D:/下载/maps.zip");
    ipc.overrides.set("find_importable_worlds", () => [
      { path: "maps/Sky", folder: "Sky", name: "空岛", mode: "survival", last_played: NOW - DAY, game_version: "1.21.1", size_bytes: 3 * MB },
      { path: "maps/w1", folder: "w1", name: "跑酷", mode: "adventure", last_played: null, game_version: "1.20.1", size_bytes: MB },
    ]);
    ipc.overrides.set("import_worlds", () => new Promise(() => undefined));
    await open("overview");
    click(button("导入存档"));
    click(menuItem("从压缩包导入"));
    await flush();
    expect(callsOf(ipc, "find_importable_worlds")).toEqual([{ source: "D:/下载/maps.zip" }]);
    const dlg = dialogs().at(-1);
    if (dlg === undefined) throw new Error("没有导入弹窗");
    expect(dlg.textContent).toContain("来自 maps.zip");
    expect(dlg.textContent).toContain("已勾选 2/2");
    expect(dlg.textContent).toContain("「空岛」由 1.21.1 保存，目标实例为 1.20.1。在较旧的版本中打开可能损坏存档。");
    expect(dlg.textContent).toContain("已有同名的存档文件夹");
    click(byRole("checkbox", "选择 跑酷"));
    await flush();
    expect(dlg.textContent).toContain("已勾选 1/2");
    expect(dlg.textContent).not.toContain("已有同名的存档文件夹");
    click(button("导入", dlg));
    await flush();
    expect(callsOf(ipc, "import_worlds")).toEqual([{ gameDir: "D:/Games/.minecraft", id: ID, source: "D:/下载/maps.zip", worlds: ["maps/Sky"], taskId: `${launcher.state.tasks[0].id}#1` }]);
    expect(launcher.state.tasks[0]).toMatchObject({ kind: "world_import", title: "导入存档「空岛」" });
  });

  it("导入时什么都没勾：导入键带原因禁用", async () => {
    vi.mocked(pickFile).mockResolvedValueOnce("D:/下载/maps.zip");
    ipc.overrides.set("find_importable_worlds", () => [
      { path: "a", folder: "a", name: "甲", mode: null, last_played: null, game_version: null, size_bytes: MB },
      { path: "b", folder: "b", name: "乙", mode: null, last_played: null, game_version: null, size_bytes: MB },
    ]);
    await open("overview");
    click(button("导入存档"));
    click(menuItem("从压缩包导入"));
    await flush();
    const dlg = dialogs().at(-1);
    if (dlg === undefined) throw new Error("没有导入弹窗");
    click(byRole("checkbox", "全选"));
    expect(dlg.textContent).toContain("已勾选 0/2");
    expect(await hoverReason(button("导入", dlg))).toBe("请至少勾选一个存档");
  });

  it("复制存档：默认只勾当前行、复制到本实例；换成别的实例后入队 copy_worlds", async () => {
    ipc.overrides.set("copy_worlds", () => new Promise(() => undefined));
    await open("overview");
    click(rowMenu("新世界"));
    click(menuItem("复制存档"));
    await flush();
    const dlg = dialogs().at(-1);
    if (dlg === undefined) throw new Error("没有复制弹窗");
    expect(dlg.textContent).toContain("已勾选 1/2");
    const target = dlg.querySelector<HTMLElement>('[role="combobox"]');
    if (target === null) throw new Error("没有目标下拉");
    expect(textOf(target)).toContain("樱花生存（此实例）");
    click(target);
    await flush();
    const other = [...document.querySelectorAll<HTMLElement>('[role="option"]')].find((o) => textOf(o).startsWith("创造"));
    if (other === undefined) throw new Error("目标下拉里没有「创造」");
    click(other);
    await flush();
    // 两个实例都不隔离：复制进的是同一个存档文件夹，按复制到本实例说重名，另说两者共用存档
    expect(dlg.textContent).toContain("「创造」与此实例均未开启版本隔离，共用同一个存档文件夹。复制的存档将同时出现在两个实例中。");
    expect(dlg.textContent).toContain("复制的存档将在名称后加序号，不覆盖原存档。");
    expect(dlg.textContent).not.toContain("目标实例中已有同名的存档文件夹");
    click(button("复制", dlg));
    await flush();
    expect(callsOf(ipc, "copy_worlds")).toEqual([{ gameDir: "D:/Games/.minecraft", id: ID, worlds: ["w2"], target: "创造", taskId: `${launcher.state.tasks[0].id}#1` }]);
    expect(launcher.state.tasks[0]).toMatchObject({ kind: "world_copy", title: "复制「新世界」", detail: "「樱花生存」 → 「创造」" });
  });

  it("备份列表：按时间倒序列出，自动与手动各带 Tag，写大小、时刻与改名前的存档名；副标题写份数与总量", async () => {
    await openBackups();
    const dlg = backupsDialog();
    expect(dlg.textContent).toContain("3 份 · 共 1.1 GB");
    expect(rows()).toHaveLength(3);
    const tags = rows().map((li) => li.querySelector("[data-tone]"));
    expect(tags.map((t) => (t === null ? null : [textOf(t), t.getAttribute("data-tone")]))).toEqual([
      ["自动", "neutral"],
      ["手动", "accent"],
      ["自动", "neutral"],
    ]);
    const texts = rows().map(textOf);
    expect(texts[0]).toContain("2026年10月31日 10:00 · 2 小时前");
    expect(texts[0]).toContain("412 MB");
    expect(texts[1]).toContain("2026年10月30日 10:00 · 昨天");
    expect(texts[1]).toContain("当时名为「最早的名字」");
    expect(texts[2]).toContain("2026年10月28日 12:00 · 3 天前");
    expect(texts[2]).toContain("300 MB");
    // 存档名没变过的那几份不写「当时名为」
    expect(texts[0]).not.toContain("当时名为");
    expect(callsOf(ipc, "list_world_backups")).toEqual([{ id: ID, world: "w2" }]);
    expect(dlg.textContent).toContain("游戏退出后将自动备份游玩过的存档。每个存档保留 5 份自动备份。");
  });

  it("恢复先确认：确认前不调用 restore_world_backup，确认后调用一次，参数为实例、存档与那一份备份", async () => {
    await openBackups();
    click(button("恢复 2026年10月30日 10:00 的备份", backupsDialog()));
    await flush();
    const confirm = dialogs().at(-1);
    if (confirm === undefined) throw new Error("没有确认框");
    expect(confirm.querySelector("h2")?.textContent).toBe("恢复「新世界」的备份？");
    expect(confirm.textContent).toContain("存档将恢复到 2026年10月30日 10:00 备份时的状态。当前存档将移至回收站，需要时可从回收站还原。");
    expect(callsOf(ipc, "restore_world_backup")).toHaveLength(0);
    click(button("恢复备份", confirm));
    await flush();
    const calls = callsOf(ipc, "restore_world_backup");
    expect(calls).toHaveLength(1);
    expect(calls[0]).toEqual({ gameDir: "D:/Games/.minecraft", id: ID, world: "w2", file: "b-mid.zip", taskId: `${launcher.state.tasks[0].id}#1` });
    expect(launcher.state.tasks[0]).toMatchObject({ kind: "world_restore", title: "恢复「新世界」" });
  });

  it("恢复的确认框取消：什么都不做", async () => {
    await openBackups();
    click(button("恢复 2026年10月31日 10:00 的备份", backupsDialog()));
    await flush();
    const confirm = dialogs().at(-1);
    if (confirm === undefined) throw new Error("没有确认框");
    click(button("取消", confirm));
    await flush();
    expect(callsOf(ipc, "restore_world_backup")).toEqual([]);
    expect(launcher.state.tasks).toEqual([]);
  });

  it("这个存档有任务在进行：各行的恢复与删除禁用，原因写正在处理此存档", async () => {
    await openBackups();
    click(button("备份存档", backupsDialog()));
    await flush();
    expect(callsOf(ipc, "backup_world")).toHaveLength(1);
    const restore = button("恢复 2026年10月31日 10:00 的备份", backupsDialog());
    const remove = button("删除 2026年10月31日 10:00 的备份", backupsDialog());
    expect(restore.getAttribute("aria-disabled")).toBe("true");
    expect(remove.getAttribute("aria-disabled")).toBe("true");
    expect(await hoverReason(restore)).toBe("正在处理此存档");
    expect(button("备份存档", backupsDialog()).getAttribute("aria-disabled")).toBe("true");
    click(remove);
    await flush();
    expect(callsOf(ipc, "delete_world_backup")).toEqual([]);
  });

  it("导出带存档的整合包进行中：恢复带原因禁用、点了不发命令；只读存档的备份照常；不带存档的导出不挡恢复", async () => {
    const exporting = deferred<unknown>();
    ipc.overrides.set("export_modpack", () => exporting.promise);
    const options = (extras: string[]) => ({ destination: "D:/out/樱花.mrpack", name: "樱花", version: "1.0.0", summary: null, extras, include_disabled: false }) as never;
    await openBackups();
    await act(async () => {
      await launcher.actions.exportModpack(ID, options(["config"]));
    });
    await flush();
    const restore = () => button("恢复 2026年10月31日 10:00 的备份", backupsDialog());
    expect(restore().getAttribute("aria-disabled")).toBeNull();

    await act(async () => {
      await launcher.actions.exportModpack(ID, options(["config", "saves"]));
    });
    await flush();
    expect(restore().getAttribute("aria-disabled")).toBe("true");
    expect(await hoverReason(restore())).toBe("「樱花生存」正在导出整合包，完成后请重试");
    click(restore());
    await flush();
    expect(dialogs()).toHaveLength(1);
    expect(callsOf(ipc, "restore_world_backup")).toEqual([]);
    expect(button("备份存档", backupsDialog()).getAttribute("aria-disabled")).toBeNull();
  });

  it("弹窗里点「备份存档」后任务在进行：按钮转圈、还是同一个节点，焦点留在它上面，再按不重复入队", async () => {
    onTestFinished(emulateFocusFixup());
    await openBackups();
    const start = button("备份存档", backupsDialog());
    act(() => start.focus());
    click(start);
    await flush();
    expect(button("备份存档", backupsDialog())).toBe(start);
    expect(start.getAttribute("aria-busy")).toBe("true");
    expect(start.disabled).toBe(false);
    expect(document.activeElement).toBe(start);
    click(start);
    await flush();
    expect(callsOf(ipc, "backup_world")).toHaveLength(1);
  });

  it("别的存档有任务在进行：弹窗里的「备份存档」不转圈，写明实例正在处理存档", async () => {
    await openBackups();
    await act(async () => {
      await launcher.actions.backupWorld(ID, "w1", "旧世界");
      await settle(20);
    });
    const start = button("备份存档", backupsDialog());
    expect(start.getAttribute("aria-busy")).toBeNull();
    expect(await hoverReason(start)).toBe("「樱花生存」正在处理存档，完成后请重试");
  });

  it("删除请求还没回来：这一行的删除转圈，再按不重复发；失败后恢复可点，错误照常报出", async () => {
    const pending = deferred<null>();
    ipc.overrides.set("delete_world_backup", () => pending.promise);
    await openBackups();
    const remove = button("删除 2026年10月31日 10:00 的备份", backupsDialog());
    click(remove);
    await flush();
    expect(remove.getAttribute("aria-busy")).toBe("true");
    expect(button("删除 2026年10月30日 10:00 的备份", backupsDialog()).getAttribute("aria-busy")).toBeNull();
    click(remove);
    await flush();
    expect(callsOf(ipc, "delete_world_backup")).toHaveLength(1);
    await act(async () => {
      pending.reject(new IpcError("world_backup_not_found", "备份已经不在了"));
      await settle(20);
    });
    expect(remove.getAttribute("aria-busy")).toBeNull();
    expect(toastTitles()).toContain("无法删除此备份");
  });

  it("备份列表还没读到：「打开备份文件夹」是可聚焦的禁用，读到后恢复可用", async () => {
    const pending = deferred<WorldBackupListDto>();
    ipc.overrides.set("list_world_backups", () => pending.promise);
    await openBackups();
    const openDir = button("打开备份文件夹", backupsDialog());
    expect(openDir.disabled).toBe(false);
    expect(openDir.getAttribute("aria-disabled")).toBe("true");
    await act(async () => {
      pending.resolve(list);
      await settle(20);
    });
    expect(button("打开备份文件夹", backupsDialog()).getAttribute("aria-disabled")).toBeNull();
  });

  it("游戏运行中：恢复与备份存档禁用并写原因，删除照常（不占实例）", async () => {
    await open("overview");
    await startGame();
    click(rowMenu("新世界"));
    click(menuItem("查看备份"));
    await flush();
    const restore = button("恢复 2026年10月31日 10:00 的备份", backupsDialog());
    expect(await hoverReason(restore)).toBe("游戏退出后才能恢复");
    expect(await hoverReason(button("备份存档", backupsDialog()))).toBe("游戏退出后才能备份。退出时将自动备份一份");
    click(button("删除 2026年10月31日 10:00 的备份", backupsDialog()));
    await flush();
    expect(callsOf(ipc, "delete_world_backup")).toEqual([{ id: ID, world: "w2", file: "b-new.zip" }]);
  });

  it("删除不确认：移入回收站后列表去掉这一行，提示已移入回收站", async () => {
    await openBackups();
    click(button("删除 2026年10月31日 10:00 的备份", backupsDialog()));
    await flush();
    expect(dialogs()).toHaveLength(1);
    expect(callsOf(ipc, "delete_world_backup")).toEqual([{ id: ID, world: "w2", file: "b-new.zip" }]);
    expect(rows()).toHaveLength(2);
    expect(toastTitles()).toContain("已删除一份备份");
  });

  it("打开备份文件夹：在文件管理器里定位到列表给的目录；还没有备份时禁用", async () => {
    ipc.overrides.set("reveal_in_folder", () => null);
    await openBackups();
    click(button("打开备份文件夹", backupsDialog()));
    await flush();
    expect(callsOf(ipc, "reveal_in_folder")).toEqual([{ path: list.dir }]);
    view?.unmount();
    list = { ...list, backups: [], total_bytes: 0 };
    resetRecorderKeepOverrides();
    await openBackups();
    const openDir = button("打开备份文件夹", backupsDialog());
    expect(await hoverReason(openDir)).toBe("暂无备份，备份目录尚未创建");
    click(openDir);
    await flush();
    expect(callsOf(ipc, "reveal_in_folder")).toEqual([]);
  });

  it("没有备份：副标题与空状态都说暂无备份；共用存档的副标题注明所有共用的实例看到同一份", async () => {
    list = { ...list, scope: "shared", backups: [], total_bytes: 0 };
    await openBackups();
    const dlg = backupsDialog();
    expect(dlg.textContent).toContain("暂无备份 · 所有共用存档的实例共享这些备份");
    expect(dlg.textContent).toContain("游戏退出时将自动备份游玩过的存档，也可立即备份一份。");
    expect(rows()).toHaveLength(0);
  });

  it("「游戏启动后」选了关闭：开着自动备份也不会发生，注记说清楚并带到设置的常规分区，空状态不再许诺自动备份", async () => {
    list = { ...list, backups: [], total_bytes: 0 };
    bootOverrides(ipc, { instances, config: configDto({ after_launch: "close", memory: { max_mb: 4096, min_mb: null, auto: false } }) });
    ipc.overrides.set("list_instances", () => instances);
    await openBackups();
    const dlg = backupsDialog();
    expect(dlg.textContent).toContain(`「游戏启动后」已选择「关闭${APP_NAME}」，游戏退出时将不会自动备份存档。可在「设置 · 常规」中更改。`);
    expect(dlg.textContent).toContain("可立即备份一份。");
    expect(dlg.textContent).not.toContain("将自动备份游玩过的存档");
    click(button("去设置", dlg));
    await flush();
    expect(nav.route).toEqual({ page: "settings", section: "general" });
  });

  it("自动备份关着：空状态不说会自动备份", async () => {
    list = { ...list, backups: [], total_bytes: 0 };
    bootOverrides(ipc, { instances, config: configDto({ memory: { max_mb: 4096, min_mb: null, auto: false }, world_backup: { auto: false, keep_per_world: 5, max_total_gb: 20 } }) });
    ipc.overrides.set("list_instances", () => instances);
    await openBackups();
    expect(backupsDialog().textContent).toContain("可立即备份一份。");
    expect(backupsDialog().textContent).not.toContain("将自动备份游玩过的存档");
  });

  it("读不到列表：原位报错写原因，「重试」重新请求", async () => {
    let fail = true;
    ipc.overrides.set("list_world_backups", () => {
      if (fail) throw new IpcError("json_file_invalid", "index.json 不是合法的 JSON", { path: "D:/b/index.json" });
      return list;
    });
    await openBackups();
    expect(backupsDialog().textContent).toContain("无法读取备份列表");
    expect(backupsDialog().textContent).toContain("index.json 不是合法的 JSON");
    fail = false;
    click(button("重试", backupsDialog()));
    await flush();
    expect(rows()).toHaveLength(3);
    expect(callsOf(ipc, "list_world_backups")).toHaveLength(2);
  });

  it("自动备份关着：注记换成去设置，点了关掉弹窗并打开设置的游戏分区", async () => {
    bootOverrides(ipc, { instances, config: configDto({ memory: { max_mb: 4096, min_mb: null, auto: false }, world_backup: { auto: false, keep_per_world: 5, max_total_gb: 20 } }) });
    ipc.overrides.set("list_instances", () => instances);
    await openBackups();
    expect(backupsDialog().textContent).toContain("自动备份已关闭，可在「设置 · 存储与目录」中开启。");
    click(button("去设置", backupsDialog()));
    await flush();
    expect(nav.route).toEqual({ page: "settings", section: "storage" });
  });

  it("导出：弹系统保存对话框（默认文件名是存档文件夹名），选定后入队导出；取消对话框什么都不做", async () => {
    const pick = vi.mocked(pickSaveFile);
    pick.mockResolvedValue(null);
    await open("overview");
    click(rowMenu("新世界"));
    click(menuItem("导出存档"));
    await flush();
    expect(pick).toHaveBeenCalledWith({ title: "导出「新世界」", defaultPath: "w2.zip", filter: { name: "存档压缩包（*.zip）", extensions: ["zip"] } });
    expect(callsOf(ipc, "export_world")).toEqual([]);
    expect(launcher.state.tasks).toEqual([]);

    pick.mockResolvedValueOnce("E:\\导出\\新世界.zip");
    click(rowMenu("新世界"));
    click(menuItem("导出存档"));
    await flush();
    expect(callsOf(ipc, "export_world")).toEqual([{ gameDir: "D:/Games/.minecraft", id: ID, world: "w2", dest: "E:\\导出\\新世界.zip", taskId: `${launcher.state.tasks[0].id}#1` }]);
    expect(launcher.state.tasks[0]).toMatchObject({ kind: "world_backup", title: "导出「新世界」" });
  });

  it("导出：对话框给回的路径没带扩展名时补上 .zip，后端只收 .zip", async () => {
    vi.mocked(pickSaveFile).mockResolvedValue("E:\\导出\\新世界");
    await open("overview");
    click(rowMenu("新世界"));
    click(menuItem("导出存档"));
    await flush();
    expect(callsOf(ipc, "export_world")).toMatchObject([{ id: ID, world: "w2", dest: "E:\\导出\\新世界.zip" }]);
  });

  it("删除实例的确认：有备份时说备份留在哪、不随实例删除；没有备份时指向存档菜单", async () => {
    const preview = (backupCount: number) => () => ({
      id: ID,
      worlds: contentDto().worlds,
      size_bytes: 3 * MB,
      file_count: 10,
      dependents: [],
      activity: null,
      backups_dir: `D:/Games/.minecraft/.petalfall/backups/instances/${ID}`,
      backup_count: backupCount,
    });
    ipc.overrides.set("preview_instance_deletion", preview(4));
    await open("settings");
    click(button("删除实例"));
    await flush();
    expect(dialog().textContent).toContain(`这些存档已有 4 份备份，保留在 D:/Games/.minecraft/.petalfall/backups/instances/${ID}，不会随实例删除。`);
    expect(dialog().textContent).not.toContain("如需保留存档");
    click(button("取消", dialog()));
    await flush();

    ipc.overrides.set("preview_instance_deletion", preview(0));
    click(button("删除实例"));
    await flush();
    expect(dialog().textContent).toContain("如需保留存档，请先在概览的存档菜单中选择「备份存档」。");
    expect(dialog().textContent).not.toContain("份备份，保留在");
    click(button("取消", dialog()));
    await flush();

    // 路径再长也写全文，换行点只在两级目录之间
    const long = `D:\\Users\\player\\Games\\Minecraft\\.minecraft\\.petalfall\\backups\\instances\\${ID}`;
    ipc.overrides.set("preview_instance_deletion", () => ({ ...preview(2)(), backups_dir: long }));
    click(button("删除实例"));
    await flush();
    expect(dialog().textContent).toContain(`这些存档已有 2 份备份，保留在 ${long}，不会随实例删除。`);
    const shown = dialog().querySelector("wbr")?.parentElement;
    if (!shown) throw new Error("备份目录里没有换行点");
    expect(shown.innerHTML.split("<wbr>")).toEqual(["D:\\", "Users\\", "player\\", "Games\\", "Minecraft\\", ".minecraft\\", ".petalfall\\", "backups\\", "instances\\", ID]);
    click(button("取消", dialog()));
    await flush();

    // 实例已经没有存档，备份还在：照常说明备份留在哪，不提「先备份」
    ipc.overrides.set("preview_instance_deletion", () => ({ ...preview(3)(), worlds: [] }));
    click(button("删除实例"));
    await flush();
    expect(dialog().textContent).toContain("此实例没有存档。");
    expect(dialog().textContent).toContain(`此实例以前的存档仍有 3 份备份，保留在 D:/Games/.minecraft/.petalfall/backups/instances/${ID}，不会随实例删除。`);
    expect(dialog().textContent).not.toContain("如需保留存档");
    click(button("取消", dialog()));
    await flush();

    ipc.overrides.set("preview_instance_deletion", () => ({ ...preview(0)(), worlds: [] }));
    click(button("删除实例"));
    await flush();
    expect(dialog().textContent).toContain("此实例没有存档。");
    expect(dialog().textContent).not.toContain("份备份");
  });

  describe("存档里的数据包", () => {
    let packs: WorldDataPacksDto;
    beforeEach(() => {
      packs = {
        recorded: true,
        packs: [
          { file_name: "a.zip", is_dir: false, size_bytes: 1024, modified_at: null, enabled: true, meta: { kind: "read", description: "更多的树" }, icon: null },
          { file_name: "b.zip", is_dir: false, size_bytes: 2048, modified_at: null, enabled: false, meta: { kind: "read", description: null }, icon: null },
          { file_name: "坏的", is_dir: true, size_bytes: 0, modified_at: null, enabled: true, meta: { kind: "missing" }, icon: null },
        ],
      };
      ipc.overrides.set("list_data_packs", () => packs);
      ipc.overrides.set("set_data_pack_enabled", (args) => {
        packs = { ...packs, packs: packs.packs.map((p) => (p.file_name === args.fileName ? { ...p, enabled: args.enabled === true } : p)) };
        return null;
      });
      ipc.overrides.set("trash_data_pack", (args) => {
        packs = { ...packs, packs: packs.packs.filter((p) => p.file_name !== args.fileName) };
        return null;
      });
    });

    const packsDialog = () => {
      const found = dialogs().find((d) => d.querySelector("h2")?.textContent === "「新世界」的数据包");
      if (found === undefined) throw new Error("数据包弹窗没有打开");
      return found;
    };
    const packRows = () => [...packsDialog().querySelectorAll("li:not([inert])")];

    async function openPacks() {
      await open("overview");
      click(rowMenu("新世界"));
      click(menuItem("数据包…"));
      await flush();
    }

    it("列出包里的说明，游戏不会加载的写原因；启停写进存档后列表重读，移至回收站后那一行退场", async () => {
      await openPacks();
      expect(packsDialog().textContent).toContain("3 个 · 共 3.0 KB");
      expect(packRows().map(textOf)).toEqual([expect.stringContaining("更多的树"), expect.stringContaining("2.0 KB"), expect.stringContaining("缺少 pack.mcmeta")]);

      click(byRole("switch", "停用 a.zip"));
      await flush();
      expect(callsOf(ipc, "set_data_pack_enabled")).toEqual([{ id: ID, world: "w2", fileName: "a.zip", enabled: false }]);
      expect(byRole("switch", "启用 a.zip").getAttribute("aria-checked")).toBe("false");

      click(button("将 b.zip 移至回收站"));
      await flush();
      expect(callsOf(ipc, "trash_data_pack")).toEqual([{ id: ID, world: "w2", fileName: "b.zip" }]);
      expect(toastTitles()).toContain("已将 b.zip 移至回收站");
      expect(packRows()).toHaveLength(2);
    });

    it("游戏运行中：启停、移除与添加都禁用并写明原因，点了不发命令", async () => {
      await open("overview");
      await startGame();
      click(rowMenu("新世界"));
      click(menuItem("数据包…"));
      await flush();
      const toggle = byRole("switch", "停用 a.zip");
      expect(await hoverReason(toggle)).toBe("游戏正在运行，退出后才能更改数据包");
      expect(await hoverReason(button("添加数据包"))).toBe("游戏正在运行，退出后才能更改数据包");
      click(toggle);
      click(button("将 b.zip 移至回收站"));
      await flush();
      expect(callsOf(ipc, "set_data_pack_enabled")).toEqual([]);
      expect(callsOf(ipc, "trash_data_pack")).toEqual([]);
    });

    it("存档没记着启用状态时说明原因，不给启停开关", async () => {
      packs = { ...packs, recorded: false };
      await openPacks();
      expect(packsDialog().textContent).toContain("此存档尚未记录数据包的启用状态");
      expect(packsDialog().querySelector('[role="switch"]')).toBeNull();
    });

    it("检查更新：有新版本的包带「更新」，点了排一个装进这个存档的安装任务", async () => {
      const version = (id: string, number: string) => ({
        version_id: id,
        project_id: "trees",
        platform: "modrinth" as const,
        name: number,
        version_number: number,
        release_channel: "release" as const,
        game_versions: ["1.21.1"],
        loaders: ["minecraft"],
        file_name: `a-${number}.zip`,
        file_size: 1024,
        sha1: null,
        download_url: null,
        date_published: "2026-10-01T00:00:00Z",
        dependencies: [],
      });
      ipc.overrides.set("check_data_pack_updates", () => [
        { file_name: "a.zip", platform: "modrinth", project_id: "trees", title: "更多的树", current: version("v1", "1.0"), latest: version("v2", "2.0") },
      ]);
      ipc.overrides.set("install_resource", () => new Promise(() => undefined));
      await openPacks();
      click(button("检查更新"));
      await flush();
      expect(packRows()[0].textContent).toContain("可更新到 2.0");
      click(button("更新 a.zip"));
      await flush();
      expect(launcher.state.tasks.map((t) => t.spec.args)).toEqual([
        expect.objectContaining({ versionId: ID, resourceType: "data_pack", world: "w2", platform: "modrinth", projectId: "trees", fileVersionId: "v2" }),
      ]);
      // 新版本可能与旧文件同名，装好后还是这一行：排上任务就不再标「可更新」
      expect(packRows()[0].textContent).not.toContain("可更新到 2.0");
      expect(packsDialog().querySelector('[aria-label="更新 a.zip"]')).toBeNull();
    });

    it("从本地添加：一次选中的几个文件一起交给后端，逐个通知", async () => {
      ipc.overrides.set("add_data_packs", (args) => (args.paths as string[]).map((p) => p.split("/").at(-1)));
      vi.mocked(pickFiles).mockClear();
      vi.mocked(pickFiles).mockResolvedValueOnce(["D:/下载/Terralith.zip", "D:/下载/Incendium.zip"]);
      await openPacks();
      click(button("添加数据包"));
      await flush();
      expect(vi.mocked(pickFiles).mock.calls).toEqual([[{ title: "选择数据包", filter: { name: "数据包（*.zip）", extensions: ["zip"] } }]]);
      expect(callsOf(ipc, "add_data_packs")).toEqual([{ id: ID, world: "w2", paths: ["D:/下载/Terralith.zip", "D:/下载/Incendium.zip"] }]);
      expect(toastTitles()).toEqual(expect.arrayContaining(["已添加数据包 Terralith.zip", "已添加数据包 Incendium.zip"]));
    });
  });

  describe("拖进窗口的文件放进实例", () => {
    /** 外壳认出种类后带着请求进页（见 shell 的 placeLocalFiles）。 */
    async function place(request: PlaceRequest, tab: InstanceTab = "overview") {
      await open(tab);
      act(() => nav.replace({ page: "instance", id: ID, tab, place: request }));
      await flush();
    }
    const placeDialog = () => {
      const found = dialogs().at(-1);
      if (found === undefined) throw new Error("放进实例的弹窗没有打开");
      return found;
    };
    const combos = (dlg: HTMLElement) => [...dlg.querySelectorAll<HTMLElement>('[role="combobox"]')];
    const choose = async (combo: HTMLElement, name: string) => {
      click(combo);
      await flush();
      const option = [...document.querySelectorAll<HTMLElement>('[role="option"]')].find((o) => textOf(o).startsWith(name));
      if (option === undefined) throw new Error(`下拉里没有「${name}」`);
      click(option);
      await flush();
    };

    it("存档：导入存档弹窗默认放进本实例，接手后路由里不再带请求；改放进别的实例后按那个实例导入", async () => {
      ipc.overrides.set("find_importable_worlds", () => [{ path: "Sky", folder: "Sky", name: "空岛", mode: "survival", last_played: null, game_version: null, size_bytes: MB }]);
      ipc.overrides.set("import_worlds", () => new Promise(() => undefined));
      await place({ kind: "world", file: "D:/下载/Skyblock.zip" });
      expect(nav.route).toEqual({ page: "instance", id: ID, tab: "overview" });
      const dlg = placeDialog();
      expect(dlg.querySelector("h2")?.textContent).toBe("导入存档");
      expect(dlg.textContent).toContain("来自 Skyblock.zip");
      expect(combos(dlg).map(textOf)).toEqual([expect.stringContaining("樱花生存（此实例）")]);
      expect(callsOf(ipc, "find_importable_worlds")).toEqual([{ source: "D:/下载/Skyblock.zip" }]);

      await choose(combos(dlg)[0], "创造");
      click(button("导入", dlg));
      await flush();
      expect(callsOf(ipc, "import_worlds")).toEqual([expect.objectContaining({ id: "创造", source: "D:/下载/Skyblock.zip", worlds: ["Sky"] })]);
    });

    it("资源包与光影：列出文件与种类，添加交给本地添加", async () => {
      ipc.overrides.set("add_local_packs", (args) => (args.paths as string[]).map((source) => ({ status: "ok", source, file_name: source.split("/").at(-1), kind: "resource_pack" })));
      await place(
        {
          kind: "packs",
          files: [
            { path: "D:/下载/Faithful.zip", kind: "resource_pack" },
            { path: "D:/下载/BSL.zip", kind: "shader" },
          ],
        },
        "resources",
      );
      const dlg = placeDialog();
      expect(dlg.querySelector("h2")?.textContent).toBe("添加资源包与光影");
      expect([...dlg.querySelectorAll("li")].map(textOf)).toEqual(["Faithful.zip资源包", "BSL.zip光影"]);
      click(button("添加", dlg));
      await flush();
      expect(callsOf(ipc, "add_local_packs")).toEqual([{ id: ID, paths: ["D:/下载/Faithful.zip", "D:/下载/BSL.zip"] }]);
      expect(dialogs()).toHaveLength(0);
    });

    it("数据包：默认放进最近游玩的存档，换了存档后放进所选的存档", async () => {
      ipc.overrides.set("add_data_packs", () => ["Terralith.zip"]);
      await place({ kind: "data_packs", files: ["D:/下载/Terralith.zip"] });
      const dlg = placeDialog();
      expect(dlg.querySelector("h2")?.textContent).toBe("添加数据包");
      expect(dlg.textContent).toContain("将添加数据包「Terralith.zip」。");
      expect(combos(dlg).map(textOf)).toEqual([expect.stringContaining("樱花生存（此实例）"), expect.stringContaining("新世界")]);

      await choose(combos(dlg)[1], "旧世界");
      click(button("添加", dlg));
      await flush();
      expect(callsOf(ipc, "add_data_packs")).toEqual([{ id: ID, world: "w1", paths: ["D:/下载/Terralith.zip"] }]);
      expect(toastTitles()).toContain("已添加数据包 Terralith.zip");
    });

    it("数据包：实例里还没有存档时说明，不能添加", async () => {
      ipc.overrides.set("list_instance_content", () => ({ ...contentDto(), worlds: [] }));
      await place({ kind: "data_packs", files: ["D:/下载/Terralith.zip"] });
      const dlg = placeDialog();
      expect(dlg.textContent).toContain("此实例暂无存档。数据包需要放入存档。");
      expect(await hoverReason(button("添加", dlg))).toBe("此实例暂无存档");
    });
  });
});
