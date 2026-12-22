import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { listen } from "./bridge";
import { addGameDirectory } from "./config";
import {
  FOREIGN_INSTANCE_INVALID,
  FOREIGN_INSTANCE_UNSUPPORTED,
  applyLauncherSettings,
  importForeignInstance,
  previewForeignImport,
  previewLauncherSettings,
  scanForeignFolder,
  scanForeignLaunchers,
  type ForeignInstanceRef,
} from "./foreign";
import { getInstanceSettings, listInstances, setInstanceSettings } from "./instances";
import { resetMocks } from "./mock";
import { clearMockEventListeners } from "./mock/events";
import { mockGameDir } from "./mock/handlers/config";
import { seedMockLauncherSettings } from "./mock/handlers/foreign";
import { acquireMockInstance } from "./mock/handlers/instances";
import { CORE_EVENT, cancelTask, type CoreEvent } from "./tasks";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

const PRISM_ROOT = "C:\\Users\\player\\AppData\\Roaming\\PrismLauncher";
const PRISM_FABRIC_DIR = `${PRISM_ROOT}\\instances\\樱花小镇`;
const PRISM_FABRIC: ForeignInstanceRef = { kind: "folder", launcher: "prism", dir: PRISM_FABRIC_DIR };
const MODRINTH: ForeignInstanceRef = { kind: "modrinth_app", data_dir: "C:\\Users\\player\\AppData\\Roaming\\ModrinthApp", profile: "科技生存" };
const OFFICIAL_ROOT = "C:\\Users\\player\\AppData\\Roaming\\.minecraft";

beforeEach(() => {
  vi.clearAllMocks();
  resetMocks();
  clearMockEventListeners();
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("Tauri 里命令名与参数键与 Rust 形参一致", () => {
  beforeEach(() => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
  });

  it("六条命令：顶层键 camelCase，source 内部为 snake_case，只读的扫描与预览不带 gameDir", async () => {
    for (let i = 0; i < 6; i++) vi.mocked(tauriInvoke).mockResolvedValueOnce(null);
    const dir = "D:\\Games\\.minecraft";
    await scanForeignLaunchers();
    await scanForeignFolder("D:\\备份\\PrismLauncher");
    await previewForeignImport(PRISM_FABRIC);
    await importForeignInstance("t-import", dir, MODRINTH, "科技生存", true);
    await previewLauncherSettings();
    await applyLauncherSettings(dir, ["1.21.1", "樱花生存"]);
    expect(vi.mocked(tauriInvoke).mock.calls).toEqual([
      ["scan_foreign_launchers", undefined],
      ["scan_foreign_folder", { path: "D:\\备份\\PrismLauncher" }],
      ["preview_foreign_import", { source: { kind: "folder", launcher: "prism", dir: PRISM_FABRIC_DIR }, skipSaves: false }],
      [
        "import_foreign_instance",
        { taskId: "t-import", gameDir: dir, source: { kind: "modrinth_app", data_dir: "C:\\Users\\player\\AppData\\Roaming\\ModrinthApp", profile: "科技生存" }, name: "科技生存", skipSaves: true },
      ],
      ["preview_launcher_settings", undefined],
      ["apply_launcher_settings", { gameDir: dir, ids: ["1.21.1", "樱花生存"] }],
    ]);
  });
});

describe("从其他启动器导入的 mock", () => {
  it("默认位置：prism 两个实例与两条读不出（一条是 Legacy Fabric），modrinth_app 一个 NeoForge 实例，官方启动器三个安装配置与一条读不出", async () => {
    const sources = await scanForeignLaunchers();
    expect(sources.map((s) => [s.launcher, s.root, s.instances.map((i) => i.name), s.broken.length])).toEqual([
      ["prism", PRISM_ROOT, ["樱花小镇", "机械动力"], 2],
      ["modrinth_app", "C:\\Users\\player\\AppData\\Roaming\\ModrinthApp", ["科技生存"], 0],
      ["official", OFFICIAL_ROOT, ["", "fabric-loader-1.21.1", "生存服务器"], 1],
    ]);
    expect(sources[2].instances[0]).toMatchObject({ minecraft: "1.21.4", loader: null, profile: { kind: "latest_release" } });
    expect(sources[2].broken[0].profile).toEqual({ id: "mixed", name: "混合加载器", kind: "custom" });
    const legacy = `${PRISM_ROOT}\\instances\\怀旧服 1.8.9`;
    expect(sources[0].broken[1]).toEqual({ dir: legacy, reason: { kind: "foreign_unsupported", dir: legacy, reason: { kind: "prism_loader", name: "Legacy Fabric" } }, profile: null });
    expect(sources[0].instances[1]).toMatchObject({ minecraft: "1.20.1", loader: { kind: "forge", version: "47.3.0" }, unsupported: [{ kind: "component", name: "OptiFine" }] });
    expect(sources[1].instances[0]).toMatchObject({ source: MODRINTH, loader: { kind: "neoforge" } });
  });

  it("选文件夹：以 \\empty 结尾的认不出，以 \\.minecraft 结尾的是其他启动器的游戏目录；别的文件夹是一个实例，预览按同一引用读得到；路径须为绝对路径", async () => {
    const empty = await scanForeignFolder("D:\\Games\\empty").catch((e: unknown) => e);
    expect(empty).toMatchObject({ code: FOREIGN_INSTANCE_UNSUPPORTED, detail: { dir: "D:\\Games\\empty", reason: { kind: "unrecognized" } } });
    const gameDir = await scanForeignFolder("D:\\PCL2\\.minecraft").catch((e: unknown) => e);
    expect(gameDir).toMatchObject({ code: FOREIGN_INSTANCE_UNSUPPORTED, detail: { dir: "D:\\PCL2\\.minecraft", reason: { kind: "game_directory" } } });
    // 选的正好是夹具里官方启动器的 .minecraft 时仍回夹具本身
    expect(await scanForeignFolder(OFFICIAL_ROOT)).toMatchObject({ launcher: "official", root: OFFICIAL_ROOT });
    const source = await scanForeignFolder("  E:\\CurseForge\\Instances\\空岛  ");
    expect(source).toMatchObject({ launcher: "curseforge", root: "E:\\CurseForge\\Instances\\空岛", broken: [] });
    expect(source.instances).toHaveLength(1);
    const preview = await previewForeignImport(source.instances[0].source);
    expect(preview.instance).toEqual(source.instances[0]);
    expect(preview.instance.game_dir).toBe("E:\\CurseForge\\Instances\\空岛");
    expect(await scanForeignFolder("Games\\Prism").catch((e: unknown) => e)).toMatchObject({ code: "invalid_argument", detail: { field: "path" } });
  });

  it("选文件夹：选的已是当前或设置里已添加的游戏目录时不称作其他启动器的，两种分开说", async () => {
    const current = await scanForeignFolder(`${mockGameDir()}\\`).catch((e: unknown) => e);
    expect(current).toMatchObject({ code: FOREIGN_INSTANCE_UNSUPPORTED, detail: { reason: { kind: "current_game_directory" } } });
    expect((current as Error).message).toBe(`无法导入 ${mockGameDir()}\\：此文件夹已是当前游戏目录，其中的版本已显示在实例库中`);
    await addGameDirectory("HMCL", "D:\\HMCL\\.minecraft");
    const added = await scanForeignFolder("d:\\hmcl\\.minecraft").catch((e: unknown) => e);
    expect(added).toMatchObject({ code: FOREIGN_INSTANCE_UNSUPPORTED, detail: { dir: "d:\\hmcl\\.minecraft", reason: { kind: "added_game_directory" } } });
    // 没添加过的同类文件夹照旧是其他启动器的游戏目录
    const other = await scanForeignFolder("D:\\PCL2\\.minecraft").catch((e: unknown) => e);
    expect(other).toMatchObject({ detail: { reason: { kind: "game_directory" } } });
  });

  it("引用的取值按命令层的规则校验：未知启动器、相对路径、带分隔符的 profile 报 invalid_argument 并指出哪一项；形状不对是 Tauri 的参数错误", async () => {
    const field = async (source: unknown) => ((await previewForeignImport(source as ForeignInstanceRef).catch((e: unknown) => e)) as { detail?: { field?: string } }).detail?.field;
    expect(await field({ kind: "folder", launcher: "modrinth_app", dir: "C:\\a" })).toBe("launcher");
    expect(await field({ kind: "folder", launcher: "prism", dir: "instances\\a" })).toBe("dir");
    expect(await field({ kind: "modrinth_app", data_dir: " ", profile: "a" })).toBe("data_dir");
    expect(await field({ kind: "modrinth_app", data_dir: "C:\\m", profile: "..\\a" })).toBe("profile");
    expect(await previewForeignImport({ kind: "zip", path: "C:\\a" } as never).catch((e: unknown) => e)).toMatchObject({ code: "unknown" });
  });

  it("导入预览：复制量、不复制的链接与映射后的设置", async () => {
    expect(await previewForeignImport(PRISM_FABRIC)).toMatchObject({
      files: 1_284,
      links: ["resourcepacks/共享资源包"],
      mapped: { memory_mb: 4096, jvm_args: "-XX:+UseG1GC -XX:MaxGCPauseMillis=50", isolation: null, ignored: [{ key: "MinMemAlloc" }] },
    });
  });

  it("官方启动器的安装配置：不复制存档时复制量减去存档；配置文件里没有的报不支持；引用取值不合格指出哪一项", async () => {
    const [, , official] = await scanForeignLaunchers();
    const source = official.instances[1].source;
    expect(await previewForeignImport(source)).toMatchObject({ files: 512, bytes: 252 * 1_048_576 });
    expect(await previewForeignImport(source, true)).toMatchObject({ files: 110, bytes: 47 * 1_048_576 });
    const gone = await previewForeignImport({ kind: "official", data_dir: OFFICIAL_ROOT, file: "standard", profile: "gone" }).catch((e: unknown) => e);
    expect(gone).toMatchObject({ code: FOREIGN_INSTANCE_UNSUPPORTED, detail: { dir: OFFICIAL_ROOT, reason: { kind: "profile_not_found" } } });
    const field = async (raw: unknown) => ((await previewForeignImport(raw as ForeignInstanceRef).catch((e: unknown) => e)) as { detail?: { field?: string } }).detail?.field;
    expect(await field({ kind: "official", data_dir: OFFICIAL_ROOT, file: "launcher_profiles.json", profile: "a" })).toBe("file");
    expect(await field({ kind: "official", data_dir: OFFICIAL_ROOT, file: "standard", profile: "" })).toBe("profile");

    const outcome = await importForeignInstance("t-official", mockGameDir(), source, "Fabric", true);
    expect(outcome).toMatchObject({ launcher: "official", copied_files: 110, copied_bytes: 47 * 1_048_576 });
  });

  it("导入为新实例：步骤表以读来源开头、复制在后，新实例隔离并写入映射到的设置；再导入同名报重名", async () => {
    const events: CoreEvent[] = [];
    const off = await listen<CoreEvent>(CORE_EVENT, (e) => events.push(e));
    const outcome = await importForeignInstance("t-1", mockGameDir(), PRISM_FABRIC, "  樱花小镇  ");
    off();
    expect(outcome).toEqual({
      version_id: "樱花小镇",
      version_dir: `${mockGameDir()}\\versions\\樱花小镇`,
      launcher: "prism",
      copied_files: 1_284,
      copied_bytes: 412 * 1_048_576,
      skipped_links: ["resourcepacks/共享资源包"],
      ignored: [{ key: "MinMemAlloc", reason: { kind: "max_memory_only" } }],
    });
    const phases = events.filter((e) => e.kind === "phase");
    expect(phases[0]).toMatchObject({ task_id: "t-1", plan: ["foreign_read", "metadata", "downloads", "foreign_copy", "template"], index: 0 });
    expect(phases.map((e) => (e.kind === "phase" ? e.index : -1))).toEqual([0, 1, 2, 3, 4]);
    // 原版与 Fabric 的库在下载那一步合成一批，进度从头到尾是同一份总量
    const start = events.findIndex((e) => e.kind === "phase" && e.index === 2);
    const end = events.findIndex((e) => e.kind === "phase" && e.index === 3);
    const downloads = events.slice(start + 1, end);
    expect(downloads.length).toBeGreaterThan(0);
    expect(downloads.every((e) => e.kind === "download" && e.total === 1_264 && e.total_bytes === 53_411_840)).toBe(true);
    expect(downloads.at(-1)).toMatchObject({ finished: 1_264, bytes: 53_411_840 });
    expect(events.every((e) => e.task_id === "t-1")).toBe(true);
    expect((await listInstances()).find((i) => i.id === "樱花小镇")).toMatchObject({ mc_version: "1.21.1", loaders: [{ kind: "fabric", version: "0.16.9" }], modpack: null });
    expect(await getInstanceSettings("樱花小镇")).toMatchObject({
      isolation: "enabled",
      memory_mb: 4096,
      jvm_args: "-XX:+UseG1GC -XX:MaxGCPauseMillis=50",
      description: "和朋友一起建的小镇",
      java: "auto",
    });
    const again = await importForeignInstance("t-2", mockGameDir(), PRISM_FABRIC, "樱花小镇").catch((e: unknown) => e);
    expect(again).toMatchObject({ code: "instance_name_invalid", detail: { rule: "duplicate" } });
    const asVersion = await importForeignInstance("t-3", mockGameDir(), MODRINTH, "1.21.1").catch((e: unknown) => e);
    expect(asVersion).toMatchObject({ code: "instance_name_invalid", detail: { rule: "duplicate" } });
  });

  it("导入核对游戏目录；途中取消以 cancelled 结束，不留实例，名字也没被占住", async () => {
    expect(await importForeignInstance("t-dir", "E:\\别处\\.minecraft", MODRINTH, "科技生存").catch((e: unknown) => e)).toMatchObject({ code: "game_dir_changed" });
    const running = importForeignInstance("t-cancel", mockGameDir(), MODRINTH, "科技生存").catch((e: unknown) => e);
    expect(await cancelTask("t-cancel")).toBe(true);
    expect(await running).toMatchObject({ code: "cancelled" });
    expect((await listInstances()).some((i) => i.id === "科技生存")).toBe(false);
    const events: CoreEvent[] = [];
    const off = await listen<CoreEvent>(CORE_EVENT, (e) => events.push(e));
    expect((await importForeignInstance("t-retry", mockGameDir(), MODRINTH, "科技生存")).version_id).toBe("科技生存");
    off();
    // NeoForge 下载完还要排队、跑处理器
    expect(events.find((e) => e.kind === "phase")).toMatchObject({
      plan: ["foreign_read", "metadata", "downloads", "loader_queue", "loader_processors", "foreign_copy", "template"],
    });
    expect(await getInstanceSettings("科技生存")).toMatchObject({ memory_mb: 8192, resolution: { width: 1600, height: 900 }, isolation: "enabled" });
  });
});

describe("其他启动器版本设置的 mock", () => {
  it("预览按此刻的设置现算：已自定义的内存保留；写入后再预览无需写入，再写入没有改动", async () => {
    const preview = await previewLauncherSettings();
    expect(preview.game_dir).toBe(mockGameDir());
    expect(preview.broken).toEqual([]);
    expect(preview.entries.map((e) => [e.id, e.source, e.kept])).toEqual([
      ["1.21.1", "pcl", []],
      ["樱花生存", "hmcl", ["memory_mb"]],
    ]);
    expect(preview.entries[1].changes).toMatchObject({ memory_mb: null, isolation: "enabled", resolution: { width: 1600, height: 900 } });

    expect(await applyLauncherSettings(mockGameDir(), ["樱花生存", "1.21.1", "1.20.1-Fabric"])).toEqual({ applied: ["樱花生存", "1.21.1"] });
    expect(await getInstanceSettings("樱花生存")).toMatchObject({ memory_mb: 6144, isolation: "enabled", java: "C:\\Program Files\\Java\\jdk-21\\bin\\javaw.exe" });
    expect(await getInstanceSettings("1.21.1")).toMatchObject({ memory_mb: 4096, isolation: "disabled", jvm_args: "-XX:+UseG1GC" });

    const after = await previewLauncherSettings();
    expect(after.entries.every((e) => Object.entries(e.changes).every(([k, v]) => k === "ignored" || v === null))).toBe(true);
    expect(await applyLauncherSettings(mockGameDir(), ["1.21.1", "樱花生存"])).toEqual({ applied: [] });
  });

  it("窗口跟随全局的实例写入尺寸后改为单独设置，存着的全屏不带进来；单独设置成默认窗口的保留", async () => {
    const own = await getInstanceSettings("樱花生存");
    await setInstanceSettings("樱花生存", { ...own, fullscreen: true, window_follows_global: true });
    await applyLauncherSettings(mockGameDir(), ["樱花生存"]);
    expect(await getInstanceSettings("樱花生存")).toMatchObject({ resolution: { width: 1600, height: 900 }, fullscreen: false, window_follows_global: false });

    await setInstanceSettings("樱花生存", { ...own, window_follows_global: false });
    expect((await previewLauncherSettings()).entries.find((e) => e.id === "樱花生存")?.kept).toEqual(["memory_mb", "resolution"]);
  });

  it("写入：ids 为空报 invalid_argument；实例正忙报 instance_busy；读不出的设置文件报 foreign_instance_invalid", async () => {
    expect(await applyLauncherSettings(mockGameDir(), []).catch((e: unknown) => e)).toMatchObject({ code: "invalid_argument", detail: { field: "ids" } });
    const hold = acquireMockInstance("1.21.1", "installing");
    expect(await applyLauncherSettings(mockGameDir(), ["1.21.1"]).catch((e: unknown) => e)).toMatchObject({ code: "instance_busy" });
    hold.release();

    const path = `${mockGameDir()}\\versions\\1.21.1\\PCL\\Setup.ini`;
    seedMockLauncherSettings([{ kind: "unreadable", id: "1.21.1", path, reason: { kind: "not_utf8" } }]);
    expect((await previewLauncherSettings()).broken).toEqual([{ id: "1.21.1", path, reason: { kind: "foreign_invalid", path, reason: { kind: "not_utf8" } } }]);
    expect(await applyLauncherSettings(mockGameDir(), ["1.21.1"]).catch((e: unknown) => e)).toMatchObject({ code: FOREIGN_INSTANCE_INVALID, detail: { path } });
    seedMockLauncherSettings([]);
    expect(await previewLauncherSettings()).toEqual({ game_dir: mockGameDir(), entries: [], broken: [] });
  });
});
