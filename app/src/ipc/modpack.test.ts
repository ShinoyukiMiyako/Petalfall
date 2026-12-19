import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { mockGameDir } from "./mock/handlers/config";
import { invoke, listen } from "./bridge";
import { IpcError } from "./errors";
import { instanceBusyFromError } from "../domain/instance-busy";
import { INSTANCE_NAME_MAX_UNITS, deleteInstance, getInstanceSettings, listInstances, previewInstanceDeletion, renameInstance, repairInstance, revealInFolder, setInstanceSettings } from "./instances";
import { resetMocks } from "./mock";
import { clearMockEventListeners } from "./mock/events";
import { acquireMockInstance, setMockVersionDirData } from "./mock/handlers/instances";
import { reset as resetLaunchMock } from "./mock/handlers/launch";
import { MOCK_DOWNLOADS_DIR, mockBundledJars, seedMockDownloads, setMockModpackPace } from "./mock/handlers/modpack";
import { mockRevealedPaths } from "./mock/handlers/instances";
import {
  EXPORT_EXTRAS,
  blockedFilesOf,
  checkModpackUpdate,
  claimBlockedFiles,
  claimBlockedFilesFromDownloads,
  downloadsFolder,
  exportModpack,
  installModpack,
  previewModpack,
  previewModpackExport,
  summarizePlatformModpack,
  type BlockedFileDto,
  type BundledJarDto,
  type ModpackExportOptions,
  type ModpackSource,
} from "./modpack";
import { listMods, setModUpdateHold, setModsEnabled } from "./mods";
import { updateConfig } from "./config";
import { CORE_EVENT, cancelTask, type CoreEvent } from "./tasks";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

const local: ModpackSource = { kind: "file", path: "D:/下载/我的整合包.mrpack" };
/** 假后端夹具覆盖层里的 jar：client-overrides 的 mods/pack-tweaks.jar 盖掉 overrides 的 mods/Pack-Tweaks.jar。 */
const MOCK_PACK_JARS: BundledJarDto[] = [
  { path: "kubejs/libs/Script-Utils.JAR", size: 30_720, loaded: false },
  { path: "mods/config-helper.jar", size: 48_128, loaded: true },
  { path: "mods/legacy/old-helper.jar", size: 20_480, loaded: false },
  { path: "mods/pack-tweaks.jar", size: 13_312, loaded: true },
];
const platform: ModpackSource = { kind: "platform", platform: "modrinth", project_id: "1KVo5zza", version_id: "v14" };

beforeEach(() => {
  vi.clearAllMocks();
  resetMocks();
  clearMockEventListeners();
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("Tauri 里参数键与 Rust 形参一致", () => {
  beforeEach(() => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
  });

  it("认领与下载文件夹：folder、files 原样传，下载文件夹不带参数", async () => {
    vi.mocked(tauriInvoke).mockResolvedValueOnce({ claimed: [], missing: [5] }).mockResolvedValueOnce("C:\\Users\\a\\Downloads");
    const file: BlockedFileDto = { project_id: 1, file_id: 5, file_name: "a.jar", web_url: "https://x/files/5", destination: "mods/a.jar", sha1: null, fingerprint: 7, size: null };
    await claimBlockedFiles("D:\\dl", [file]);
    await downloadsFolder();
    expect(vi.mocked(tauriInvoke).mock.calls).toEqual([
      ["claim_blocked_files", { folder: "D:\\dl", files: [file] }],
      ["downloads_folder", undefined],
    ]);
  });

  it("自动识别下载文件夹：只传 files，文件夹由后端自己取", async () => {
    vi.mocked(tauriInvoke).mockResolvedValueOnce({ claimed: [], missing: [5] });
    const file: BlockedFileDto = { project_id: 1, file_id: 5, file_name: "a.jar", web_url: "https://x/files/5", destination: "mods/a.jar", sha1: "ab", fingerprint: 0, size: 3 };
    expect(await claimBlockedFilesFromDownloads([file])).toEqual({ claimed: [], missing: [5] });
    expect(vi.mocked(tauriInvoke).mock.calls).toEqual([["claim_blocked_files_from_downloads", { files: [file] }]]);
  });

  it("导出：顶层键 camelCase，options 内部为 snake_case；在资源管理器里选中文件走后端命令，参数键为 path", async () => {
    vi.mocked(tauriInvoke).mockResolvedValueOnce(null).mockResolvedValueOnce(null).mockResolvedValueOnce(null);
    const options: ModpackExportOptions = {
      destination: "D:\\分享\\樱花 1.0.0.mrpack",
      name: "樱花",
      version: "1.0.0",
      summary: null,
      extras: ["config", "saves"],
      include_disabled: true,
    };
    await previewModpackExport("樱花生存");
    await exportModpack("t-ex", mockGameDir(), "樱花生存", options);
    await revealInFolder("D:\\分享\\樱花 1.0.0.mrpack");
    expect(vi.mocked(tauriInvoke).mock.calls).toEqual([
      ["preview_modpack_export", { id: "樱花生存" }],
      ["export_modpack", { taskId: "t-ex", gameDir: mockGameDir(), id: "樱花生存", options }],
      ["reveal_in_folder", { path: "D:\\分享\\樱花 1.0.0.mrpack" }],
    ]);
  });

  it("source 是带 kind 的对象，内部字段为 snake_case", async () => {
    vi.mocked(tauriInvoke).mockResolvedValueOnce(null).mockResolvedValueOnce(null).mockResolvedValueOnce(null);
    await previewModpack("D:/a.zip");
    await summarizePlatformModpack("modrinth", "1KVo5zza", "v14");
    await installModpack("t-mp", mockGameDir(), platform, null, ["mods/a.jar"]);
    expect(vi.mocked(tauriInvoke).mock.calls).toEqual([
      ["preview_modpack", { path: "D:/a.zip" }],
      ["summarize_platform_modpack", { platform: "modrinth", projectId: "1KVo5zza", versionId: "v14" }],
      ["install_modpack", { taskId: "t-mp", gameDir: mockGameDir(), source: { kind: "platform", platform: "modrinth", project_id: "1KVo5zza", version_id: "v14" }, name: null, excludedOptional: ["mods/a.jar"] }],
    ]);
  });

  it("新版本检查：以 versionId 调 check_modpack_update", async () => {
    vi.mocked(tauriInvoke).mockResolvedValueOnce({ kind: "not_checked" });
    await checkModpackUpdate("樱花整合包");
    expect(vi.mocked(tauriInvoke).mock.calls).toEqual([["check_modpack_update", { versionId: "樱花整合包" }]]);
  });
});

describe("整合包 mock", () => {
  it("平台整合包摘要：两种格式都给出 Mod 数与远程字节；目录里没有的工程报 mod_version_not_found", async () => {
    expect(await summarizePlatformModpack("modrinth", "1KVo5zza", "fo-641")).toEqual({
      format: "modrinth",
      name: "Fabulously Optimized",
      version: "6.4.1",
      minecraft: "1.21.1",
      loader: { kind: "fabric", version: "0.16.9" },
      pack_bytes: 2_412_544,
      remote_files: 48,
      mod_files: 41,
      remote_bytes: 96_468_992,
      override_files: 57,
      override_bytes: 364_233,
      bundled_jars: MOCK_PACK_JARS,
    });
    // 同一个包的旧版本是另一份清单
    expect(await summarizePlatformModpack("modrinth", "1KVo5zza", "fo-5120")).toMatchObject({ version: "5.12.0", minecraft: "1.20.1", mod_files: 38 });
    expect(await summarizePlatformModpack("curseforge", "396246", "5880001")).toMatchObject({ format: "curseforge", remote_files: 46, mod_files: 41, remote_bytes: 95_420_416 });
    expect(await summarizePlatformModpack("modrinth", "nope", "v1").catch((e: unknown) => e)).toMatchObject({ code: "mod_version_not_found" });
    expect(await summarizePlatformModpack("modrinth", "1KVo5zza", "nope").catch((e: unknown) => e)).toMatchObject({ code: "mod_version_not_found" });
  });

  it("预览按扩展名认格式，两种格式都给出 Mod 数与远程字节；其它扩展名报 modpack_unsupported_extension", async () => {
    expect(await previewModpack("D:/下载/我的整合包.mrpack")).toMatchObject({ format: "modrinth", name: "我的整合包", mod_files: 41, remote_bytes: 96_468_992 });
    expect(await previewModpack("D:/下载/Pack.ZIP")).toMatchObject({ format: "curseforge", name: "Pack", mod_files: 41, remote_bytes: 96_468_992 });
    const jar = await previewModpack("D:/下载/sodium.jar").catch((e: unknown) => e);
    expect(jar).toMatchObject({ code: "modpack_unsupported_extension", detail: { path: "D:/下载/sodium.jar" } });
    expect(await previewModpack(" ").catch((e: unknown) => e)).toMatchObject({ code: "invalid_argument" });
  });

  it("平台整合包导入为新实例：名字缺省取整合包名，记下来源，事件带本任务 id", async () => {
    const events: CoreEvent[] = [];
    const off = await listen<CoreEvent>(CORE_EVENT, (e) => events.push(e));
    const outcome = await installModpack("t-1", mockGameDir(), { ...platform, version_id: "fo-641" }, null, []);
    off();
    expect(outcome.version_id).toBe("Fabulously Optimized");
    expect(outcome.version_dir).toBe("D:\\Games\\Launcher\\.minecraft\\versions\\Fabulously Optimized");
    expect(outcome.modpack).toMatchObject({ format: "modrinth", platform: "modrinth", project_id: "1KVo5zza", version_id: "fo-641", name: "Fabulously Optimized", version: "6.4.1" });
    // 导入的实例出现在实例列表里，设置为强制隔离。
    expect((await listInstances()).map((i) => i.id)).toContain("Fabulously Optimized");
    expect((await getInstanceSettings("Fabulously Optimized")).isolation).toBe("enabled");
    expect(events.every((e) => e.task_id === "t-1")).toBe(true);
    expect(events.at(-1)).toEqual({ task_id: "t-1", kind: "stage", message: "整合包已导入为实例 Fabulously Optimized" });

    // 同名再导入一次：不区分大小写的重名。
    const again = await installModpack("t-2", mockGameDir(), { ...platform, version_id: "fo-641" }, "fabulously optimized", []).catch((e: unknown) => e);
    expect(again).toMatchObject({ code: "instance_name_invalid", detail: { name: "fabulously optimized", rule: "duplicate" } });
  });

  it("本地文件的整合包信息不带平台；去掉首尾空白后的名字作为实例名", async () => {
    const outcome = await installModpack("t-3", mockGameDir(), local, "  周末联机  ", []);
    expect(outcome.version_id).toBe("周末联机");
    expect(outcome.modpack).toMatchObject({ platform: null, project_id: null, version_id: null, name: "我的整合包", format: "modrinth" });
  });

  it("导入得到的实例不继承已经不在的同名旧实例留下的游玩记录，别的实例的记录不动", async () => {
    // 浏览器里刷新时实例从存储里恢复、游玩记录重新播种：删掉的 1.21 不在了，它的记录却又回来了
    await deleteInstance("1.21");
    resetLaunchMock();
    await installModpack("t-again", mockGameDir(), local, "1.21", []);
    const list = await listInstances();
    expect(list.find((i) => i.id === "1.21")).toMatchObject({ playtime_min: 0, last_played_at: null });
    expect(list.find((i) => i.id === "1.20.1-Fabric")?.playtime_min).toBe(180);
  });

  it("实例名规则与后端一致", async () => {
    const cases: [string, string][] = [
      ["", "empty"],
      ["   ", "empty"],
      ["樱".repeat(INSTANCE_NAME_MAX_UNITS + 1), "too_long"],
      ["\u{1F338}".repeat(17), "too_long"],
      ["a/b", "illegal_char"],
      ["a:b", "illegal_char"],
      [".hidden", "leading_dot"],
      ["pack.", "reserved"],
      ["a\u{7}b", "reserved"],
      ["CON", "reserved"],
      ["com1.txt", "reserved"],
      ["樱花生存", "duplicate"],
      ["1.21.1-fabric", "duplicate"],
      ["1.21.1", "duplicate"],
    ];
    for (const [name, rule] of cases) {
      const error = await installModpack(`t-${rule}-${name.length}`, mockGameDir(), local, name, []).catch((e: unknown) => e);
      expect(error, name).toBeInstanceOf(IpcError);
      expect(error, name).toMatchObject({ code: "instance_name_invalid", detail: { rule } });
    }
    expect((await installModpack("t-ok", mockGameDir(), local, "樱".repeat(INSTANCE_NAME_MAX_UNITS), [])).version_id).toHaveLength(INSTANCE_NAME_MAX_UNITS);
    expect((await installModpack("t-units", mockGameDir(), local, "\u{1F338}".repeat(16), [])).version_id).toHaveLength(INSTANCE_NAME_MAX_UNITS);
    expect((await installModpack("t-com0", mockGameDir(), local, "COM0", [])).version_id).toBe("COM0");
  });

  it("来源不对：平台上没有这个整合包报 mod_version_not_found，形状不对报 unknown，空字段报 invalid_argument", async () => {
    const notPack = await installModpack("t-a", mockGameDir(), { kind: "platform", platform: "modrinth", project_id: "AANobbMI", version_id: "v" }, null, []).catch(
      (e: unknown) => e,
    );
    expect(notPack).toMatchObject({ code: "mod_version_not_found", detail: { project_id: "AANobbMI" } });
    const malformed = await installModpack("t-b", mockGameDir(), { kind: "url" } as never, null, []).catch((e: unknown) => e);
    expect(malformed).toMatchObject({ code: "unknown" });
    const blank = await installModpack("t-c", mockGameDir(), { kind: "file", path: " " }, null, []).catch((e: unknown) => e);
    expect(blank).toMatchObject({ code: "invalid_argument" });
  });

  it("导入期间连同将要继承的原版一起占住：原版的删除、改名、补全报 instance_busy 并说明是谁在用，导入结束即放开", async () => {
    const running = installModpack("t-base", mockGameDir(), { ...platform, version_id: "fo-641" }, "周末联机", []);
    await vi.waitFor(async () => {
      expect((await listInstances()).find((i) => i.id === "1.21.1")).toMatchObject({ activity: "inherited", used_by: "周末联机" });
    });
    const rejected = (work: Promise<unknown>) => work.then(() => { throw new Error("应被拒绝"); }, (e: unknown) => e);
    for (const work of [deleteInstance("1.21.1"), renameInstance("1.21.1", "改个名"), repairInstance("t-repair-base", mockGameDir(), "1.21.1")]) {
      const error = await rejected(work);
      if (!(error instanceof IpcError)) throw error;
      expect(error.message).toBe("实例 1.21.1 正在被实例 周末联机 使用，请稍后重试");
      expect(instanceBusyFromError(error)).toEqual({ id: "1.21.1", activity: "inherited", usedBy: "周末联机" });
    }
    expect(await previewInstanceDeletion("1.21.1")).toMatchObject({ id: "1.21.1", activity: "inherited", used_by: "周末联机" });
    // 别的实例的占用不受影响
    expect((await listInstances()).find((i) => i.id === "樱花生存")).toMatchObject({ activity: null, used_by: null });

    expect((await running).version_id).toBe("周末联机");
    expect((await listInstances()).find((i) => i.id === "1.21.1")).toMatchObject({ activity: null, used_by: null });
    // 占用放开了，实例 JSON 也写好了：之后挡住它的是依赖检查
    const after = await rejected(renameInstance("1.21.1", "1.21.1 原版"));
    expect(after).toMatchObject({ code: "instance_has_dependents", detail: { id: "1.21.1", dependents: ["周末联机"] } });
  });

  it("原版被当作基底时照样能备份它的存档，先备份再导入也放行：列表报备份，used_by 不丢", async () => {
    const running = installModpack("t-base-backup", mockGameDir(), { ...platform, version_id: "fo-641" }, "周末联机", []);
    await vi.waitFor(async () => {
      expect((await listInstances()).find((i) => i.id === "1.21.1")).toMatchObject({ activity: "inherited", used_by: "周末联机" });
    });
    const backup = acquireMockInstance("1.21.1", "backing_up");
    expect((await listInstances()).find((i) => i.id === "1.21.1")).toMatchObject({ activity: "backing_up", used_by: "周末联机" });
    expect((await running).version_id).toBe("周末联机");

    expect((await installModpack("t-after-backup", mockGameDir(), { ...platform, version_id: "fo-641" }, "第二个包", [])).version_id).toBe("第二个包");
    backup.release();
    expect((await listInstances()).find((i) => i.id === "1.21.1")).toMatchObject({ activity: null, used_by: null });
  });

  it("导入途中取消以 cancelled 结束，名字没有被占用", async () => {
    const running = installModpack("t-cancel", mockGameDir(), local, "取消的包", []).catch((e: unknown) => e);
    expect(await cancelTask("t-cancel")).toBe(true);
    expect(await running).toMatchObject({ code: "cancelled" });
    expect((await installModpack("t-retry", mockGameDir(), local, "取消的包", [])).version_id).toBe("取消的包");
  });
});

const FILE_A: BlockedFileDto = {
  project_id: 900001,
  file_id: 5000001,
  file_name: "blocked-a.jar",
  web_url: "https://www.curseforge.com/minecraft/mc-mods/blocked-a/files/5000001",
  destination: "mods/blocked-a.jar",
  sha1: "3f786850e387550fdab836ed7e6dc881de23001b",
  fingerprint: 0,
  size: 1024,
};

describe("blockedFilesOf", () => {
  it("只认 distribution_blocked：别的错误码与前端自身的错误都是 null", () => {
    expect(blockedFilesOf(new IpcError("network_failed", "x", { files: [FILE_A] }))).toBeNull();
    expect(blockedFilesOf(new Error("distribution_blocked"))).toBeNull();
    expect(blockedFilesOf("distribution_blocked")).toBeNull();
  });

  it("逐项校验并原样给出清单；可空字段可以是 null，指纹取到 u32 上限", () => {
    const b: BlockedFileDto = { ...FILE_A, project_id: 0, file_id: 4_294_967_295, file_name: "b.zip", destination: "resourcepacks/b.zip", sha1: null, fingerprint: 4_294_967_295, size: null };
    expect(blockedFilesOf(new IpcError("distribution_blocked", "m", { files: [FILE_A, b] }))).toEqual([FILE_A, b]);
  });

  it("形状不对就抛错：没有 detail、旧的文件名数组、空清单、缺字段、负数与小数", () => {
    const cases: [unknown, string][] = [
      [undefined, "没有带 detail"],
      [{ files: ["blocked-a.jar"] }, "[0] 应是对象"],
      [{ files: [] }, "是空的"],
      [{ files: "blocked-a.jar" }, "应是数组"],
      [{ files: [{ ...FILE_A, web_url: undefined }] }, "web_url 应是非空字符串"],
      [{ files: [(({ sha1: _, ...rest }) => rest)(FILE_A)] }, "缺少 sha1"],
      [{ files: [{ ...FILE_A, file_id: -1 }] }, "file_id 应是非负整数"],
      [{ files: [{ ...FILE_A, size: 1.5 }] }, "size 应是非负整数"],
      [{ files: [{ ...FILE_A, file_name: "" }] }, "file_name 应是非空字符串"],
    ];
    for (const [detail, message] of cases) {
      expect(() => blockedFilesOf(new IpcError("distribution_blocked", "m", detail)), message).toThrow(message);
    }
  });
});

describe("整合包 mock：可选文件与需要手动下载的文件", () => {
  const MRPACK: ModpackSource = { kind: "file", path: "D:\\Downloads\\生存.mrpack" };
  const BLOCKED: ModpackSource = { kind: "file", path: "D:\\Downloads\\Blocked-Pack.zip" };
  const capture = async () => {
    const events: CoreEvent[] = [];
    const off = await listen<CoreEvent>(CORE_EVENT, (e) => events.push(e));
    return { events, off };
  };

  it("平台整合包本体受限：摘要与导入都报只有这个包的清单，不建实例；手动下载并认领后两边都放行", async () => {
    const source: ModpackSource = { kind: "platform", platform: "curseforge", project_id: "285109", version_id: "4501122" };
    const body = {
      project_id: 285109,
      file_id: 4501122,
      file_name: "285109-2.9.2.zip",
      web_url: "https://www.curseforge.com/minecraft/modpacks/rlcraft/files/4501122",
      destination: "285109-2.9.2.zip",
      sha1: null,
      fingerprint: 2718281828,
      size: 56_623_104,
    };
    const blockedBy = async (attempt: Promise<unknown>) => blockedFilesOf(await attempt.then(() => null, (error: unknown) => error));

    expect(await blockedBy(summarizePlatformModpack("curseforge", "285109", "4501122"))).toEqual([body]);
    expect(await blockedBy(installModpack("t-body-1", mockGameDir(), source, "受限包", []))).toEqual([body]);
    expect((await listInstances()).map((i) => i.id)).not.toContain("受限包");

    seedMockDownloads(["285109-2.9.2.zip"]);
    expect(await claimBlockedFiles(MOCK_DOWNLOADS_DIR, [body])).toMatchObject({ missing: [] });

    expect(await summarizePlatformModpack("curseforge", "285109", "4501122")).toMatchObject({ version: "2.9.2", mod_files: 178 });
    await installModpack("t-body-2", mockGameDir(), source, "受限包", []);
    expect((await listInstances()).find((i) => i.id === "受限包")?.modpack).toMatchObject({ project_id: "285109", version_id: "4501122", version: "2.9.2" });
  });

  it("预览：Mod 清单条数等于 mod_files，按落点排序；.mrpack 带一个可选 Mod 与一个可选资源包，CurseForge 包没有可选文件", async () => {
    const mrpack = await previewModpack("D:\\Downloads\\生存.mrpack");
    expect(mrpack.mods).toHaveLength(mrpack.mod_files);
    expect(mrpack.mods.map((m) => m.path)).toEqual([...mrpack.mods.map((m) => m.path)].sort());
    expect(mrpack.mods.filter((m) => m.optional).map((m) => m.path)).toEqual(["mods/optional-helper.jar"]);
    expect(mrpack.mods.filter((m) => m.availability === "bundled").map((m) => [m.path, m.origin])).toEqual([
      ["mods/config-helper.jar", "override"],
      ["mods/pack-tweaks.jar", "override"],
    ]);
    expect(mrpack.optional_extras).toEqual([
      { path: "resourcepacks/optional-pack.zip", file_name: "optional-pack.zip", origin: "remote", optional: true, project_id: null, file_id: null, availability: "download" },
    ]);
    expect(mrpack.blocked_files).toEqual([]);

    const zip = await previewModpack("D:\\Downloads\\Pack.zip");
    expect(zip.mods).toHaveLength(zip.mod_files);
    expect(zip.mods.some((m) => m.optional)).toBe(false);
    expect(zip.optional_extras).toEqual([]);
    expect(zip.blocked_files).toEqual([]);
  });

  it("随包自带的 jar：本地预览与平台摘要给出同一份清单，mods/ 直下的那几个与 Mod 清单里标「包内自带」的一一对应", async () => {
    const mrpack = await previewModpack("D:\\Downloads\\生存.mrpack");
    expect(mrpack.bundled_jars).toEqual(MOCK_PACK_JARS);
    expect((await previewModpack("D:\\Downloads\\Pack.zip")).bundled_jars).toEqual(MOCK_PACK_JARS);
    expect((await summarizePlatformModpack("curseforge", "396246", "5880001")).bundled_jars).toEqual(MOCK_PACK_JARS);
    expect(mrpack.bundled_jars.filter((j) => j.loaded).map((j) => j.path)).toEqual(mrpack.mods.filter((m) => m.availability === "bundled").map((m) => m.path));
  });

  it("随包自带的 jar 与后端同一口径：任意深度、扩展名不分大小写，上层按落点不分大小写盖掉下层，只有 mods/ 直下的会加载", () => {
    const jars = mockBundledJars([
      { layer: "client-overrides/", path: "mods/A.jar", size: 4 },
      { layer: "overrides/", path: "mods/a.jar", size: 1 },
      { layer: "overrides/", path: "config/b.JAR", size: 2 },
      { layer: "overrides/", path: "mods/sub/c.jar", size: 3 },
      { layer: "overrides/", path: "README.md", size: 5 },
      { layer: "overrides/", path: "mods/notes.txt", size: 6 },
    ]);
    expect(jars).toEqual([
      { path: "config/b.JAR", size: 2, loaded: false },
      { path: "mods/A.jar", size: 4, loaded: true },
      { path: "mods/sub/c.jar", size: 3, loaded: false },
    ]);
  });

  it("带受限文件的包：两个文件进 blocked_files，Mod 清单里标 blocked；认领一个后只剩另一个，那一个标 claimed", async () => {
    const path = "D:\\Downloads\\Blocked-Pack.zip";
    const before = await previewModpack(path);
    expect(before.blocked_files.map((f) => [f.file_id, f.file_name, f.destination, f.web_url])).toEqual([
      [5000001, "blocked-a.jar", "mods/blocked-a.jar", "https://www.curseforge.com/minecraft/mc-mods/blocked-a/files/5000001"],
      [5000002, "blocked-b.jar", "mods/blocked-b.jar", "https://www.curseforge.com/minecraft/mc-mods/blocked-b/files/5000002"],
    ]);
    expect(before.mods).toHaveLength(before.mod_files);
    expect(before.mods.filter((m) => m.availability === "blocked").map((m) => [m.path, m.project_id, m.file_id])).toEqual([
      ["mods/blocked-a.jar", 900001, 5000001],
      ["mods/blocked-b.jar", 900002, 5000002],
    ]);

    seedMockDownloads(["BLOCKED-A.JAR"]);
    expect(await claimBlockedFiles(MOCK_DOWNLOADS_DIR.toUpperCase(), before.blocked_files)).toEqual({
      claimed: [{ file_id: 5000001, source_path: `${MOCK_DOWNLOADS_DIR.toUpperCase()}\\blocked-a.jar` }],
      missing: [5000002],
    });
    const after = await previewModpack(path);
    expect(after.blocked_files.map((f) => f.file_id)).toEqual([5000002]);
    expect(after.mods.filter((m) => m.availability !== "download" && m.availability !== "bundled").map((m) => [m.file_name, m.availability])).toEqual([
      ["blocked-a.jar", "claimed"],
      ["blocked-b.jar", "blocked"],
    ]);
  });

  it("认领：选的不是下载文件夹时都找不到；认领过的文件换个文件夹也算找到（暂存位里有）", async () => {
    seedMockDownloads(["blocked-a.jar", "blocked-b.jar"]);
    const files = (await previewModpack("D:\\Downloads\\blocked.zip")).blocked_files;
    expect(await claimBlockedFiles("D:\\别处", files)).toEqual({ claimed: [], missing: [5000001, 5000002] });
    // 后端去掉文件夹首尾的空白再找，认领到的源路径也按去掉之后的写
    expect(await claimBlockedFiles(`  ${MOCK_DOWNLOADS_DIR} `, [files[0]])).toEqual({ claimed: [{ file_id: 5000001, source_path: `${MOCK_DOWNLOADS_DIR}\\blocked-a.jar` }], missing: [] });
    seedMockDownloads([]);
    expect(await claimBlockedFiles("D:\\别处", files)).toEqual({
      claimed: [{ file_id: 5000001, source_path: "D:\\Games\\Launcher\\cache\\modpacks\\claims\\curseforge-5000001\\blocked-a.jar" }],
      missing: [5000002],
    });
  });

  it("认领的参数校验：文件夹为空、清单为空、文件名带路径、file_id 重复报 invalid_argument，正文与后端同文；清单形状不对是 Tauri 的参数错误", async () => {
    const err = (folder: string, files: unknown) => invoke("claim_blocked_files", { folder, files }).catch((e: unknown) => e);
    expect(await err("  ", [FILE_A])).toMatchObject({ code: "invalid_argument", message: "folder 不能为空" });
    expect(await err(MOCK_DOWNLOADS_DIR, [])).toMatchObject({ code: "invalid_argument", message: "files 不能为空" });
    expect(await err(MOCK_DOWNLOADS_DIR, [{ ...FILE_A, file_name: "..\\x.jar" }])).toMatchObject({ code: "invalid_argument", message: "file_name 不是单个文件名：..\\x.jar" });
    expect(await err(MOCK_DOWNLOADS_DIR, [{ ...FILE_A, file_name: "a.jar." }])).toMatchObject({ code: "invalid_argument", message: "file_name 不是单个文件名：a.jar." });
    expect(await err(MOCK_DOWNLOADS_DIR, [FILE_A, { ...FILE_A, file_name: "other.jar" }])).toMatchObject({ code: "invalid_argument", message: "file_id 重复：5000001" });
    expect(await err(MOCK_DOWNLOADS_DIR, ["blocked-a.jar"])).toMatchObject({ code: "unknown" });
    expect(await downloadsFolder()).toBe(MOCK_DOWNLOADS_DIR);
  });

  it("自动识别下载文件夹：设置关着报 invalid_argument 且不认领；开着时下载文件夹里同名的被认领，来源是下载文件夹里的路径", async () => {
    const files = (await previewModpack(BLOCKED.path)).blocked_files;
    seedMockDownloads(["Blocked-A.jar"]);
    expect(await claimBlockedFilesFromDownloads(files).catch((e: unknown) => e)).toMatchObject({
      code: "invalid_argument",
      message: "未开启 watch_downloads_for_curseforge_files",
    });
    // 关着时那一次没有认领：换到别的文件夹手动检查仍找不到
    expect(await claimBlockedFiles("D:\\别处", files)).toEqual({ claimed: [], missing: [5000001, 5000002] });

    await updateConfig({ watchDownloadsForCurseforgeFiles: true });
    expect(await claimBlockedFilesFromDownloads(files)).toEqual({
      claimed: [{ file_id: 5000001, source_path: `${MOCK_DOWNLOADS_DIR}\\blocked-a.jar` }],
      missing: [5000002],
    });
    // 已认领的来源给暂存路径；下载文件夹里后来出现的另一个照常找到
    seedMockDownloads(["blocked-b.jar"]);
    expect(await claimBlockedFilesFromDownloads(files)).toEqual({
      claimed: [
        { file_id: 5000001, source_path: "D:\\Games\\Launcher\\cache\\modpacks\\claims\\curseforge-5000001\\blocked-a.jar" },
        { file_id: 5000002, source_path: `${MOCK_DOWNLOADS_DIR}\\blocked-b.jar` },
      ],
      missing: [],
    });
  });

  it("自动识别下载文件夹的参数校验：与手动认领同文，且先于开关判断", async () => {
    const err = (files: unknown) => invoke("claim_blocked_files_from_downloads", { files }).catch((e: unknown) => e);
    // 关着时入参不合法报的是入参错误
    expect(await err([])).toMatchObject({ code: "invalid_argument", message: "files 不能为空" });
    await updateConfig({ watchDownloadsForCurseforgeFiles: true });
    expect(await err([])).toMatchObject({ code: "invalid_argument", message: "files 不能为空" });
    expect(await err([{ ...FILE_A, file_name: "..\\x.jar" }])).toMatchObject({ code: "invalid_argument", message: "file_name 不是单个文件名：..\\x.jar" });
    expect(await err([FILE_A, { ...FILE_A, file_name: "other.jar" }])).toMatchObject({ code: "invalid_argument", message: "file_id 重复：5000001" });
    expect(await err(["blocked-a.jar"])).toMatchObject({ code: "unknown" });
  });

  it("导入带受限文件的包：还有没认领的就以 distribution_blocked 失败，清单只列没认领的；都认领后放入手动下载的文件并导入成功", async () => {
    const first = await installModpack("t-b1", mockGameDir(), BLOCKED, "受限包", []).catch((e: unknown) => e);
    expect(first).toBeInstanceOf(IpcError);
    expect(blockedFilesOf(first)?.map((f) => f.file_name)).toEqual(["blocked-a.jar", "blocked-b.jar"]);
    expect((first as IpcError).message).toBe("这些文件的作者不允许启动器直接下载，请在 CurseForge 网页手动下载：blocked-a.jar、blocked-b.jar");
    expect((await listInstances()).map((i) => i.id)).not.toContain("受限包");

    seedMockDownloads(["blocked-a.jar"]);
    await claimBlockedFiles(MOCK_DOWNLOADS_DIR, blockedFilesOf(first) ?? []);
    const second = await installModpack("t-b2", mockGameDir(), BLOCKED, "受限包", []).catch((e: unknown) => e);
    expect(blockedFilesOf(second)?.map((f) => f.file_id)).toEqual([5000002]);

    seedMockDownloads(["blocked-b.jar"]);
    await claimBlockedFiles(MOCK_DOWNLOADS_DIR, blockedFilesOf(second) ?? []);
    const { events, off } = await capture();
    const outcome = await installModpack("t-b3", mockGameDir(), BLOCKED, "受限包", []);
    off();
    expect(outcome.version_id).toBe("受限包");
    expect(events.filter((e) => e.kind === "stage").map((e) => e.message)).toContain("放入 2 个手动下载的文件");
  });

  it("打开自动下载受限文件：预览不列受限文件、那两个文件标 download；不认领也导入成功，阶段里没有放入手动下载的文件，实例与 Mod 照常落下", async () => {
    await updateConfig({ downloadRestrictedCurseforgeFiles: true });
    const preview = await previewModpack(BLOCKED.path);
    expect(preview.blocked_files).toEqual([]);
    expect(preview.mods).toHaveLength(41);
    expect(preview.mods.filter((m) => m.path.startsWith("mods/blocked-")).map((m) => [m.path, m.project_id, m.file_id, m.availability])).toEqual([
      ["mods/blocked-a.jar", 900001, 5000001, "download"],
      ["mods/blocked-b.jar", 900002, 5000002, "download"],
    ]);

    const { events, off } = await capture();
    const outcome = await installModpack("t-derived", mockGameDir(), BLOCKED, "受限包", []);
    off();
    expect(outcome.version_id).toBe("受限包");
    expect(outcome.modpack).toMatchObject({ format: "curseforge", platform: null, project_id: null, version_id: null, name: "Blocked-Pack", version: "1.0.0", remote_files: 48, override_files: 57 });
    expect(events.filter((e) => e.kind === "stage").map((e) => e.message)).toEqual([
      "读取整合包 Blocked-Pack：48 个远程文件，57 个覆盖文件",
      "下载 48 个整合包文件",
      "解压 57 个覆盖文件",
      "整合包已导入为实例 受限包",
    ]);
    expect((await listInstances()).find((i) => i.id === "受限包")?.modpack).toMatchObject({ platform: null, name: "Blocked-Pack", version: "1.0.0" });
    const mods = (await listMods("受限包")).map((m) => m.file_name);
    expect(mods).toHaveLength(41);
    expect([mods[0], mods[40]]).toEqual(["pack-mod-001.jar", "pack-mod-041.jar"]);
  });

  it("自动下载受限文件开了又关：关回去后预览重新列出两个受限文件，导入照旧以 distribution_blocked 失败、不建实例", async () => {
    await updateConfig({ downloadRestrictedCurseforgeFiles: true });
    expect((await previewModpack(BLOCKED.path)).blocked_files).toEqual([]);
    await updateConfig({ downloadRestrictedCurseforgeFiles: false });

    const preview = await previewModpack(BLOCKED.path);
    expect(preview.blocked_files.map((f) => f.file_id)).toEqual([5000001, 5000002]);
    expect(preview.mods.filter((m) => m.path.startsWith("mods/blocked-")).map((m) => m.availability)).toEqual(["blocked", "blocked"]);
    const failed = await installModpack("t-off", mockGameDir(), BLOCKED, "受限包", []).catch((e: unknown) => e);
    expect(blockedFilesOf(failed)?.map((f) => f.file_name)).toEqual(["blocked-a.jar", "blocked-b.jar"]);
    expect((await listInstances()).map((i) => i.id)).not.toContain("受限包");
  });

  it("打开自动下载受限文件：平台整合包本体受限也不用认领，摘要与导入都直接放行", async () => {
    await updateConfig({ downloadRestrictedCurseforgeFiles: true });
    const source: ModpackSource = { kind: "platform", platform: "curseforge", project_id: "285109", version_id: "4501122" };
    expect(await summarizePlatformModpack("curseforge", "285109", "4501122")).toMatchObject({ format: "curseforge", version: "2.9.2", mod_files: 178, pack_bytes: 56_623_104 });
    const outcome = await installModpack("t-body-derived", mockGameDir(), source, "受限包", []);
    expect(outcome.modpack).toMatchObject({ platform: "curseforge", project_id: "285109", version_id: "4501122", version: "2.9.2" });
    expect((await listMods("受限包")).length).toBe(178);
  });

  it("跳过可选文件：只能跳过包里的可选文件（落点不分大小写），空路径在登记任务前就拒绝；旧日志里没有这个参数照常导入", async () => {
    expect((await installModpack("t-o1", mockGameDir(), MRPACK, "可选一", ["MODS/Optional-Helper.jar", "resourcepacks/optional-pack.zip"])).version_id).toBe("可选一");
    const stray = await installModpack("t-o2", mockGameDir(), MRPACK, "可选二", ["mods/pack-mod-01.jar"]).catch((e: unknown) => e);
    expect(stray).toMatchObject({ code: "invalid_argument", detail: { path: "mods/pack-mod-01.jar" } });
    const zip = await installModpack("t-o3", mockGameDir(), { kind: "file", path: "D:\\Downloads\\Pack.zip" }, "可选三", ["mods/optional-helper.jar"]).catch((e: unknown) => e);
    expect(zip).toMatchObject({ code: "invalid_argument", detail: { path: "mods/optional-helper.jar" } });
    const platformPack = await installModpack("t-o4", mockGameDir(), { ...platform, version_id: "fo-641" }, "可选四", ["mods/optional-helper.jar"]).catch((e: unknown) => e);
    expect(platformPack).toMatchObject({ code: "invalid_argument" });

    // 空路径不占任务 id：同一个 id 随后照常登记
    const blank = await installModpack("t-o5", mockGameDir(), MRPACK, "可选五", [" "]).catch((e: unknown) => e);
    expect(blank).toMatchObject({ code: "invalid_argument", message: "excludedOptional 中有空路径" });
    expect((await installModpack("t-o5", mockGameDir(), MRPACK, "可选五", [])).version_id).toBe("可选五");

    expect((await invoke<{ version_id: string }>("install_modpack", { taskId: "t-o6", gameDir: mockGameDir(), source: MRPACK, name: "旧日志" })).version_id).toBe("旧日志");
  });
});

describe("整合包 mock：导入的步骤事件", () => {
  type PhaseEvent = Extract<CoreEvent, { kind: "phase" }>;
  type DownloadEvent = Extract<CoreEvent, { kind: "download" }>;
  const FABULOUSLY: ModpackSource = { ...platform, version_id: "fo-641" };
  const RLCRAFT: ModpackSource = { kind: "platform", platform: "curseforge", project_id: "285109", version_id: "4612979" };
  const BLOCKED: ModpackSource = { kind: "file", path: "D:\\Downloads\\Blocked-Pack.zip" };
  // 与后端 import_prelude_plan 同一份预排的表：读到包之前按没有加载器、有覆盖文件排
  const PRELUDE_FILE = ["modpack_read", "downloads", "modpack_overrides"];
  const PRELUDE_PLATFORM = ["modpack_download", ...PRELUDE_FILE];
  // 种子配置里「新实例沿用默认设置」是开着的，确切的表以套默认设置收尾
  const PACK_TAIL = ["modpack_overrides", "template"];
  const FABRIC_FILE = ["modpack_read", "downloads", ...PACK_TAIL];
  const FABRIC_PLATFORM = ["modpack_download", ...FABRIC_FILE];
  const FORGE_PLATFORM = ["modpack_download", "modpack_read", "downloads", "loader_queue", "loader_processors", ...PACK_TAIL];
  // 游戏本体（版本 JSON 与客户端 2、库 40、资源 1200）加上加载器库 24；Forge 另有安装器 1
  const FABRIC_RUNTIME = [2 + 40 + 1_200 + 24, 196_608 + 20_971_520 + 24_576_000 + 7_864_320];
  const FORGE_RUNTIME = [FABRIC_RUNTIME[0] + 1, FABRIC_RUNTIME[1] + 6_291_456];

  async function run(taskId: string, source: ModpackSource, name: string | null): Promise<{ result: unknown; events: CoreEvent[] }> {
    const events: CoreEvent[] = [];
    const off = await listen<CoreEvent>(CORE_EVENT, (e) => events.push(e));
    const result = await installModpack(taskId, mockGameDir(), source, name, []).catch((e: unknown) => e);
    off();
    return { result, events };
  }

  const phasesOf = (events: readonly CoreEvent[]) => events.filter((e): e is PhaseEvent => e.kind === "phase");
  const walkedOf = (events: readonly CoreEvent[]) => phasesOf(events).map((p) => p.plan[p.index]);

  /** 每一步与记在它上面的下载快照：快照归它前面最近那条步骤事件的那一步。 */
  function downloadsByStep(events: readonly CoreEvent[]): [string, DownloadEvent[]][] {
    const steps: [string, DownloadEvent[]][] = [];
    for (const e of events) {
      if (e.kind === "phase") steps.push([e.plan[e.index], []]);
      if (e.kind !== "download") continue;
      const current = steps.at(-1);
      if (current === undefined) throw new Error("进入第一步之前就有下载快照");
      current[1].push(e);
    }
    return steps;
  }

  const snapshotCounts = (events: readonly CoreEvent[]) => downloadsByStep(events).map(([key, batch]) => [key, batch.length]);
  const batchSizes = (events: readonly CoreEvent[]) => downloadsByStep(events).flatMap(([, batch]) => (batch.length === 0 ? [] : [[batch[0].total, batch[0].total_bytes]]));
  /** 记在某一步上的下载快照；没走到这一步就抛错。 */
  function downloadsIn(events: readonly CoreEvent[], key: string): DownloadEvent[] {
    const step = downloadsByStep(events).find(([k]) => k === key);
    if (step === undefined) throw new Error(`没有走到 ${key}`);
    return step[1];
  }
  /** 一批快照先后报过的总量（文件数与总字节），相邻相同的只记一次。 */
  const totalsOf = (batch: readonly DownloadEvent[]) =>
    batch.map((b) => [b.total, b.total_bytes]).filter((size, i, all) => i === 0 || size[0] !== all[i - 1][0] || size[1] !== all[i - 1][1]);

  /** 协议的规则：下标严格变大，已走过的步骤（上一条的第 0 步到它当时那一步）与上一条原样相同。 */
  function expectWalkRules(phases: readonly PhaseEvent[]): void {
    for (let i = 1; i < phases.length; i++) {
      const before = phases[i - 1];
      expect(phases[i].index, `第 ${i} 条`).toBeGreaterThan(before.index);
      expect(phases[i].plan.slice(0, before.index + 1), `第 ${i} 条`).toEqual(before.plan.slice(0, before.index + 1));
    }
  }

  it("平台整合包：下载与读包两步带预排的表，读完包换成确切的表；下标逐条加一，已走过的步骤不变，最后一步是表里的最后一步", async () => {
    const { result, events } = await run("t-steps", FABULOUSLY, null);
    expect(result).toMatchObject({ version_id: "Fabulously Optimized" });
    const phases = phasesOf(events);
    expect(phases.slice(0, 2)).toEqual([
      { task_id: "t-steps", kind: "phase", plan: PRELUDE_PLATFORM, index: 0 },
      { task_id: "t-steps", kind: "phase", plan: PRELUDE_PLATFORM, index: 1 },
    ]);
    expect(phases.slice(2).map((p) => p.plan)).toEqual(Array.from({ length: FABRIC_PLATFORM.length - 2 }, () => FABRIC_PLATFORM));
    expect(phases.map((p) => p.index)).toEqual(FABRIC_PLATFORM.map((_, i) => i));
    expect(walkedOf(events)).toEqual(FABRIC_PLATFORM);
    expectWalkRules(phases);
    // 读包的阶段文字夹在读包与下载所需文件两步之间，最后一条仍是导入完成
    const read = events.findIndex((e) => e.kind === "stage" && e.message === "读取整合包 Fabulously Optimized：48 个远程文件，57 个覆盖文件");
    expect(read).toBeGreaterThan(events.indexOf(phases[1]));
    expect(read).toBeLessThan(events.indexOf(phases[2]));
    expect(events.at(-1)).toEqual({ task_id: "t-steps", kind: "stage", message: "整合包已导入为实例 Fabulously Optimized" });
  });

  it("整合包自己那几步的阶段文字照后端：拿包先报下载整合包再推快照，下载所需文件报下载几个整合包文件，解覆盖文件报解出几个", async () => {
    const { events } = await run("t-stages", FABULOUSLY, "阶段文字");
    /** 这一步里除下载快照以外的事件：它的步骤事件之后、下一条步骤事件之前。 */
    const stagesIn = (key: string) => {
      const start = events.findIndex((e) => e.kind === "phase" && e.plan[e.index] === key);
      if (start === -1) throw new Error(`没有走到 ${key}`);
      const end = events.findIndex((e, i) => i > start && e.kind === "phase");
      return events.slice(start + 1, end === -1 ? undefined : end).filter((e) => e.kind !== "download");
    };
    expect(stagesIn("modpack_download")).toEqual([{ task_id: "t-stages", kind: "stage", message: "下载整合包 1KVo5zza-6.4.1.mrpack" }]);
    // 阶段文字排在这一步的快照之前
    const download = events.findIndex((e) => e.kind === "stage" && e.message === "下载整合包 1KVo5zza-6.4.1.mrpack");
    expect(events.findIndex((e) => e.kind === "download")).toBeGreaterThan(download);
    expect(stagesIn("downloads")).toEqual([{ task_id: "t-stages", kind: "stage", message: "下载 48 个整合包文件" }]);
    expect(stagesIn("modpack_overrides")).toEqual([{ task_id: "t-stages", kind: "stage", message: "解压 57 个覆盖文件" }]);
  });

  it("平台整合包本体用的是认领到的副本：拿包这一步只报使用手动下载的整合包，不推下载快照；打开自动下载后照常下载本体", async () => {
    const BODY_BLOCKED: ModpackSource = { kind: "platform", platform: "curseforge", project_id: "285109", version_id: "4501122" };
    const body = blockedFilesOf(await summarizePlatformModpack("curseforge", "285109", "4501122").then(() => null, (e: unknown) => e));
    if (body === null) throw new Error("本体应要手动下载");
    seedMockDownloads(["285109-2.9.2.zip"]);
    expect(await claimBlockedFiles(MOCK_DOWNLOADS_DIR, body)).toMatchObject({ missing: [] });

    const claimed = await run("t-body-claimed", BODY_BLOCKED, "认领本体");
    expect(claimed.result).toMatchObject({ version_id: "认领本体" });
    expect(snapshotCounts(claimed.events)[0]).toEqual(["modpack_download", 0]);
    const at = (events: readonly CoreEvent[], key: string) => events.findIndex((e) => e.kind === "phase" && e.plan[e.index] === key);
    expect(claimed.events.slice(at(claimed.events, "modpack_download") + 1, at(claimed.events, "modpack_read"))).toEqual([
      { task_id: "t-body-claimed", kind: "stage", message: "使用手动下载的整合包 285109-2.9.2.zip" },
    ]);

    await updateConfig({ downloadRestrictedCurseforgeFiles: true });
    const derived = await run("t-body-derived", BODY_BLOCKED, "直接下载本体");
    expect(snapshotCounts(derived.events)[0]).toEqual(["modpack_download", 5]);
    expect(derived.events.find((e) => e.kind === "stage")).toEqual({ task_id: "t-body-derived", kind: "stage", message: "下载整合包 285109-2.9.2.zip" });
  });

  it("下载所需文件一步推一批合并的快照：同一个批次号，先只有整合包文件的总量，随后加上游戏本体与加载器的；读包、解覆盖文件、套默认设置只报步骤", async () => {
    const { events } = await run("t-batches", FABULOUSLY, "下载批次");
    expect(snapshotCounts(events)).toEqual([
      ["modpack_download", 5],
      ["modpack_read", 0],
      ["downloads", 30],
      ["modpack_overrides", 0],
      ["template", 0],
    ]);
    // 整合包本体是目录里这个版本的文件大小
    expect(batchSizes(events)[0]).toEqual([1, 2_412_544]);
    const batch = downloadsIn(events, "downloads");
    // 下载过本体，合并的那一批是这次命令里的第二批
    expect(new Set(batch.map((b) => b.batch))).toEqual(new Set([1]));
    // 头 5 条只有清单里的 48 个远程文件，之后加上游戏本体与 Fabric 库，总量只变大一次
    expect(totalsOf(batch)).toEqual([
      [48, 96_468_992],
      [48 + FABRIC_RUNTIME[0], 96_468_992 + FABRIC_RUNTIME[1]],
    ]);
    expect(batch.slice(0, 5).every((b) => b.total === 48)).toBe(true);
    const [first] = batch;
    const last = batch[batch.length - 1];
    // 第一条还没下完（前端不认一出现就下完的批次），字节与文件数只增不减，最后一条才全部下完
    expect(first.finished).toBeLessThan(first.total);
    expect(first.bytes).toBeGreaterThan(0);
    const bytes = batch.map((b) => b.bytes);
    expect(bytes).toEqual([...bytes].sort((a, b) => a - b));
    const finished = batch.map((b) => b.finished);
    expect(finished).toEqual([...finished].sort((a, b) => a - b));
    expect(batch.slice(0, -1).every((b) => b.finished < b.total)).toBe(true);
    expect(last).toMatchObject({ finished: last.total, bytes: last.total_bytes, transferred: last.total_bytes });
  });

  it("本地文件：没有下载整合包本体这一步，读包是第 0 步；Fabric 的确切表在下载所需文件之后没有加载器的步骤", async () => {
    const { events } = await run("t-local-steps", local, null);
    const phases = phasesOf(events);
    expect(phases[0]).toEqual({ task_id: "t-local-steps", kind: "phase", plan: PRELUDE_FILE, index: 0 });
    expect(phases.slice(1).map((p) => p.plan)).toEqual(Array.from({ length: FABRIC_FILE.length - 1 }, () => FABRIC_FILE));
    expect(walkedOf(events)).toEqual(FABRIC_FILE);
    expect(phases.flatMap((p) => p.plan)).not.toContain("modpack_download");
    expectWalkRules(phases);
    // 没有下载本体，合并的那一批是第一批
    const batch = downloadsIn(events, "downloads");
    expect(new Set(batch.map((b) => b.batch))).toEqual(new Set([0]));
    expect(totalsOf(batch)[0]).toEqual([48, 96_468_992]);
  });

  it("Forge 整合包：确切的表在下载所需文件之后排进排队与处理器，这两步只报步骤；合并的那一批另有加载器安装器", async () => {
    const { result, events } = await run("t-forge", RLCRAFT, "硬核生存");
    expect(result).toMatchObject({ version_id: "硬核生存" });
    const phases = phasesOf(events);
    expect(phases.slice(0, 2).map((p) => p.plan)).toEqual([PRELUDE_PLATFORM, PRELUDE_PLATFORM]);
    expect(phases.slice(2).map((p) => p.plan)).toEqual(Array.from({ length: FORGE_PLATFORM.length - 2 }, () => FORGE_PLATFORM));
    expect(walkedOf(events)).toEqual(FORGE_PLATFORM);
    expectWalkRules(phases);
    expect(snapshotCounts(events)).toEqual([
      ["modpack_download", 5],
      ["modpack_read", 0],
      ["downloads", 30],
      ["loader_queue", 0],
      ["loader_processors", 0],
      ["modpack_overrides", 0],
      ["template", 0],
    ]);
    expect(batchSizes(events)[0]).toEqual([1, 57_671_680]);
    expect(totalsOf(downloadsIn(events, "downloads"))).toEqual([
      [182, 524_288_000],
      [182 + FORGE_RUNTIME[0], 524_288_000 + FORGE_RUNTIME[1]],
    ]);
  });

  it("关掉「新实例沿用默认设置」：确切的表没有套默认设置，以解覆盖文件收尾", async () => {
    await updateConfig({ newInstanceTemplate: false });
    const { events } = await run("t-no-template", { kind: "file", path: "D:\\Downloads\\Pack.zip" }, null);
    const exact = FABRIC_FILE.filter((key) => key !== "template");
    expect(walkedOf(events)).toEqual(exact);
    expect(phasesOf(events).at(-1)).toEqual({ task_id: "t-no-template", kind: "phase", plan: exact, index: exact.length - 1 });
  });

  it("受限文件没认领完：读包时整体失败，只报过读包那一步；都认领后放入手动下载的文件与远程文件的下载都在下载所需文件这一步里", async () => {
    const first = await run("t-blocked-steps", BLOCKED, "受限包");
    const files = blockedFilesOf(first.result);
    if (files === null) throw new Error("应以 distribution_blocked 失败");
    expect(files.map((f) => f.file_id)).toEqual([5000001, 5000002]);
    expect(first.events).toEqual([
      { task_id: "t-blocked-steps", kind: "phase", plan: PRELUDE_FILE, index: 0 },
      { task_id: "t-blocked-steps", kind: "stage", message: "读取整合包 Blocked-Pack：48 个远程文件，57 个覆盖文件" },
    ]);

    seedMockDownloads(["blocked-a.jar", "blocked-b.jar"]);
    expect(await claimBlockedFiles(MOCK_DOWNLOADS_DIR, files)).toMatchObject({ missing: [] });
    const second = await run("t-blocked-steps-2", BLOCKED, "受限包");
    expect(second.result).toMatchObject({ version_id: "受限包" });
    expect(walkedOf(second.events)).toEqual(FABRIC_FILE);
    const at = (key: string) => second.events.findIndex((e) => e.kind === "phase" && e.plan[e.index] === key);
    const filesStep = second.events.slice(at("downloads") + 1, at("modpack_overrides"));
    // 认领到的 2 个文件是复制进来的，下载的那一批只有其余 46 个整合包文件，总字节也扣掉它们
    expect(filesStep.filter((e) => e.kind !== "download")).toEqual([
      { task_id: "t-blocked-steps-2", kind: "stage", message: "放入 2 个手动下载的文件" },
      { task_id: "t-blocked-steps-2", kind: "stage", message: "下载 46 个整合包文件" },
    ]);
    expect(totalsOf(filesStep.filter((e): e is DownloadEvent => e.kind === "download"))).toEqual([
      [46, 96_466_944],
      [46 + FABRIC_RUNTIME[0], 96_466_944 + FABRIC_RUNTIME[1]],
    ]);
    expect(second.events.filter((e) => e.kind === "stage" && e.message === "放入 2 个手动下载的文件")).toHaveLength(1);
  });

  it("下载所需文件下到一半时取消：这一拍就以 cancelled 结束，之后不再报步骤与下载，不建实例，名字照常可用", async () => {
    const events: CoreEvent[] = [];
    const cancel: { pending: Promise<boolean> | null } = { pending: null };
    const off = await listen<CoreEvent>(CORE_EVENT, (e) => {
      events.push(e);
      // 游戏本体与加载器的文件已经加进这一批之后才取消
      if (e.kind === "download" && e.total > 48 && cancel.pending === null) cancel.pending = cancelTask("t-mid");
    });
    const error = await installModpack("t-mid", mockGameDir(), local, "半途", []).catch((e: unknown) => e);
    off();
    expect(error).toMatchObject({ code: "cancelled" });
    expect(await cancel.pending).toBe(true);
    expect(walkedOf(events)).toEqual(["modpack_read", "downloads"]);
    const last = events.at(-1);
    expect(last).toMatchObject({ task_id: "t-mid", kind: "download", total: 48 + FABRIC_RUNTIME[0] });
    expect(events.filter((e) => e.kind === "download" && e.total > 48)).toHaveLength(1);
    expect((await listInstances()).map((i) => i.id)).not.toContain("半途");
    expect((await installModpack("t-after-mid", mockGameDir(), local, "半途", [])).version_id).toBe("半途");
  });

  it("节奏：默认的快节奏在假时钟上也走得完、步数最多的 Forge 平台包不超过原来的 60 ms；预览节奏下下载本体 1.5 秒、下载所需文件 9 秒、别的步骤 0.6 秒，整次 13.5 秒", async () => {
    // 先在真实计时器下走一趟桥：假后端经动态 import 载入，假时钟推不动那段 I/O
    await listInstances();
    vi.useFakeTimers();
    const start = Date.now();
    const fastAt: number[] = [];
    const fast = installModpack("t-fast", mockGameDir(), RLCRAFT, "快节奏", []).then(() => fastAt.push(Date.now()));
    // 开着假计时器的别的用例按原来的 4 拍 x 15 ms 推进时钟
    await vi.advanceTimersByTimeAsync(60);
    expect(fastAt).toHaveLength(1);
    expect(fastAt[0] - start).toBeLessThanOrEqual(60);
    await fast;

    setMockModpackPace("preview");
    try {
      const marks: [string, number][] = [];
      const off = await listen<CoreEvent>(CORE_EVENT, (e) => {
        if (e.kind === "phase") marks.push([e.plan[e.index], Date.now()]);
        if (e.kind === "stage" && e.message === "整合包已导入为实例 慢节奏") marks.push(["done", Date.now()]);
      });
      const begin = Date.now();
      const slow = installModpack("t-preview", mockGameDir(), RLCRAFT, "慢节奏", []);
      await vi.advanceTimersByTimeAsync(20_000);
      expect((await slow).version_id).toBe("慢节奏");
      off();
      expect(marks[0]).toEqual(["modpack_download", begin]);
      expect(marks.slice(0, -1).map(([key, at], i) => [key, marks[i + 1][1] - at])).toEqual([
        ["modpack_download", 1500],
        ["modpack_read", 600],
        ["downloads", 9000],
        ["loader_queue", 600],
        ["loader_processors", 600],
        ["modpack_overrides", 600],
        ["template", 600],
      ]);
      expect(marks[marks.length - 1]).toEqual(["done", begin + 13_500]);
    } finally {
      setMockModpackPace("fast");
    }
  });
});

describe("导出整合包 mock", () => {
  const FABRIC = "1.20.1-Fabric";
  const DEST = "D:\\分享\\测试包 2.0.mrpack";
  const base: ModpackExportOptions = { destination: DEST, name: "测试包", version: "2.0", summary: null, extras: ["config", "options"], include_disabled: true };
  const errorOf = (p: Promise<unknown>) => p.then(() => null, (e: unknown) => e);
  // 与后端同一份步骤表，每次导出都报全
  const EXPORT_PLAN = ["export_hash", "export_identify", "export_pack", "export_verify"];
  type PhaseEvent = Extract<CoreEvent, { kind: "phase" }>;
  const phasesOf = (events: readonly CoreEvent[]) => events.filter((e): e is PhaseEvent => e.kind === "phase");

  /**
   * 订阅好之后给出「这次导出走到 key 那一步」时兑现的 Promise。快节奏每拍只让出一次事件循环，等计时器会等过整次导出；
   * 步骤事件是同步推出的，它兑现时导出还停在这一步里。
   */
  async function untilPhase(taskId: string, key: string): Promise<{ reached: Promise<void> }> {
    let reach = (): void => {
      throw new Error("Promise 的执行函数同步运行，reach 应已换成 resolve");
    };
    const reached = new Promise<void>((resolve) => {
      reach = resolve;
    });
    const off = await listen<CoreEvent>(CORE_EVENT, (e) => {
      if (e.task_id !== taskId || e.kind !== "phase" || e.plan[e.index] !== key) return;
      off();
      reach();
    });
    return { reached };
  }

  it("预览按卷宗分组：Modrinth 来源的进索引，没有来源的打包进文件，停用的单列；额外项的默认勾选与后端同一规则", async () => {
    const preview = await previewModpackExport(FABRIC);
    expect(preview.name).toBe(FABRIC);
    expect(preview.version).toBe("1.0.0");
    expect(preview.minecraft).toBe("1.20.1");
    expect(preview.loader).toEqual({ kind: "fabric", version: "0.15.11" });
    expect(preview.indexed.map((m) => [m.file_name, m.project_id, m.version_id, m.title, m.matched_by])).toEqual([
      ["AANobbMI-0.5.3.jar", "AANobbMI", "sodium-053", "Sodium", "ledger"],
      ["P7dR8mSH-0.92.2.jar", "P7dR8mSH", "fapi-0922", "Fabric API", "ledger"],
    ]);
    expect(preview.bundled).toEqual([{ file_name: "handmade-1.0.jar", path: "D:\\Games\\Launcher\\.minecraft\\versions\\1.20.1-Fabric\\mods\\handmade-1.0.jar", size: 4096, reason: "unlisted" }]);
    expect(preview.disabled.map((m) => [m.file_name, m.size, m.reason])).toEqual([["gvQqBUqZ-0.11.2.jar.disabled", 524_288, "disabled"]]);
    expect(preview.extras.map((e) => e.extra)).toEqual([...EXPORT_EXTRAS]);
    expect(preview.extras.map((e) => [e.extra, e.files, e.default_selected])).toEqual([
      ["config", 37, true],
      ["defaultconfigs", 0, false],
      ["kubejs", 0, false],
      ["scripts", 0, false],
      ["datapacks", 0, false],
      ["resourcepacks", 2, true],
      ["shaderpacks", 1, true],
      ["tacz", 0, false],
      ["options", 1, true],
      // 这个实例没有存档：0 个文件，不勾
      ["saves", 0, false],
    ]);
    expect(preview.mod_skipped).toEqual([]);
    expect(preview.extras.flatMap((e) => e.skipped)).toEqual([]);
  });

  it("预览：整合包实例默认取记下的名字与版本；有存档时存档也不默认勾选", async () => {
    const pack = await previewModpackExport("RLCraft");
    expect([pack.name, pack.version]).toEqual(["RLCraft", "2.9.3"]);
    expect(pack.indexed).toEqual([]);
    expect(pack.bundled).toHaveLength(182);
    const worlds = await previewModpackExport("1.21.1-Fabric");
    expect(worlds.extras.find((e) => e.extra === "saves")).toEqual({ extra: "saves", files: 2, bytes: 80 * 1_048_576, default_selected: false, skipped: [] });
  });

  it("预览：实例不存在报 version_not_installed，没装完的报 modpack_export_unsupported 与原因", async () => {
    expect(await errorOf(previewModpackExport("不存在"))).toMatchObject({ code: "version_not_installed", detail: { id: "不存在" } });
    expect(await errorOf(previewModpackExport("没装完"))).toMatchObject({
      code: "modpack_export_unsupported",
      message: "实例尚未安装完整，请修复后再导出",
      detail: { id: "没装完", reason: "incomplete" },
    });
  });

  it("导出动手前就被拒（实例不存在、没装完）：以同样的错误结束，一步都不报", async () => {
    for (const [id, code] of [
      ["不存在", "version_not_installed"],
      ["没装完", "modpack_export_unsupported"],
    ] as const) {
      const taskId = `t-rejected-${id}`;
      const events: CoreEvent[] = [];
      const off = await listen<CoreEvent>(CORE_EVENT, (e) => {
        if (e.task_id === taskId) events.push(e);
      });
      const error = await errorOf(exportModpack(taskId, mockGameDir(), id, base));
      off();
      expect(error, id).toMatchObject({ code });
      expect(phasesOf(events), id).toEqual([]);
    }
  });

  it("参数非法时报 invalid_argument，detail 给出 field 与 rule，不登记任务也不占实例", async () => {
    const cases: [Partial<ModpackExportOptions>, Record<string, unknown>][] = [
      [{ name: "   " }, { field: "pack_name", rule: "empty" }],
      [{ name: "樱".repeat(65) }, { field: "pack_name", rule: "too_long", max: 64 }],
      [{ name: "a\tb" }, { field: "pack_name", rule: "control_char" }],
      [{ version: "" }, { field: "version", rule: "empty" }],
      [{ version: "1".repeat(33) }, { field: "version", rule: "too_long", max: 32 }],
      [{ version: "1.0\u0007x" }, { field: "version", rule: "control_char" }],
      [{ summary: "简".repeat(257) }, { field: "summary", rule: "too_long", max: 256 }],
      [{ extras: ["config", "mods"] as never }, { field: "extras", rule: "unknown", value: "mods" }],
      [{ destination: "分享\\包.mrpack" }, { field: "destination", rule: "relative" }],
      [{ destination: "D:\\分享\\包.zip" }, { field: "destination", rule: "extension" }],
    ];
    for (const [patch, detail] of cases) {
      const error = await errorOf(exportModpack(`t-bad-${String(detail.field)}-${String(detail.rule)}`, mockGameDir(), FABRIC, { ...base, ...patch }));
      expect(error, JSON.stringify(patch)).toBeInstanceOf(IpcError);
      expect(error, JSON.stringify(patch)).toMatchObject({ code: "invalid_argument", detail });
    }
    // 参数非法的调用没有占住实例：随后改名照常占得到
    expect(() => acquireMockInstance(FABRIC, "renaming").release()).not.toThrow();
    // 边界值：正好到上限的名称、版本号与简介可以导出，大写扩展名与 UNC 路径都认，重复的打包项去重
    const edge = await exportModpack("t-edge", mockGameDir(), FABRIC, {
      ...base,
      name: "樱".repeat(64),
      version: "1".repeat(32),
      summary: "简".repeat(256),
      extras: ["options", "options"],
      include_disabled: false,
      destination: "\\\\nas\\share\\包.MRPACK",
    });
    expect(edge).toMatchObject({ name: "樱".repeat(64), version: "1".repeat(32), path: "\\\\nas\\share\\包.MRPACK", override_files: 2 });
  });

  it("options 的形状不对是 Tauri 的参数错误，归一为 unknown", async () => {
    const stray = await errorOf(invoke("export_modpack", { taskId: "t-x", id: FABRIC, options: { ...base, author: "我" } }));
    expect(stray).toMatchObject({ code: "unknown" });
    expect((stray as IpcError).message).toContain("unknown field `author`");
    const missing = await errorOf(invoke("export_modpack", { taskId: "t-y", id: FABRIC, options: { destination: DEST, name: "a", version: "1" } }));
    expect(missing).toMatchObject({ code: "unknown" });
  });

  it("同实例正在改名时报 instance_busy；导出进行中改名也报 instance_busy，活动为 modifying", async () => {
    const renaming = acquireMockInstance(FABRIC, "renaming");
    expect(await errorOf(exportModpack("t-busy", mockGameDir(), FABRIC, base))).toMatchObject({ code: "instance_busy", detail: { id: FABRIC, activity: "renaming" } });
    renaming.release();

    const { reached } = await untilPhase("t-hold", "export_pack");
    const running = exportModpack("t-hold", mockGameDir(), FABRIC, base);
    // 命令经异步的桥才到假后端：等它占住实例、停在打包这一步上
    await reached;
    expect(() => acquireMockInstance(FABRIC, "renaming")).toThrow(expect.objectContaining({ code: "instance_busy", detail: { id: FABRIC, activity: "modifying" } }));
    // 与游戏启动兼容
    expect(() => acquireMockInstance(FABRIC, "launching").release()).not.toThrow();
    await running;
    expect(() => acquireMockInstance(FABRIC, "renaming").release()).not.toThrow();
  });

  it("存档备份或恢复进行中：带存档的报 instance_busy，活动为 backing_up，不登记任务、不留占用；没勾存档的照常", async () => {
    const withSaves: ModpackExportOptions = { ...base, extras: ["config", "saves"] };
    const backingUp = acquireMockInstance(FABRIC, "backing_up");
    expect(await errorOf(exportModpack("t-backup", mockGameDir(), FABRIC, withSaves))).toMatchObject({ code: "instance_busy", detail: { id: FABRIC, activity: "backing_up" } });
    expect(await cancelTask("t-backup")).toBe(false);
    expect(await exportModpack("t-plain", mockGameDir(), FABRIC, base)).toMatchObject({ path: base.destination });
    backingUp.release();
    // 被拒的那一次没有留下「改动中」：补全这类与改动中互斥的事照常能占
    expect(() => acquireMockInstance(FABRIC, "repairing").release()).not.toThrow();
    expect(await exportModpack("t-after", mockGameDir(), FABRIC, withSaves)).toMatchObject({ path: base.destination });
  });

  it("共用存档：另一个不隔离的实例在备份或恢复时带存档的报 instance_busy，指向那个实例，不登记任务、不留占用；自己隔离时不挡", async () => {
    // 1.21.1 是原版正式版，跟随全局时不隔离；Fabric 实例的 Mod 放在共用的 .minecraft 里时，关掉隔离后两者共用 .minecraft/saves
    const OTHER = "1.21.1";
    const withSaves: ModpackExportOptions = { ...base, extras: ["config", "saves"] };
    const settings = await getInstanceSettings(FABRIC);
    setMockVersionDirData(FABRIC, false);
    await setInstanceSettings(FABRIC, { ...settings, isolation: "disabled" });
    const backingUp = acquireMockInstance(OTHER, "backing_up");
    expect(await errorOf(exportModpack("t-shared", mockGameDir(), FABRIC, withSaves))).toMatchObject({ code: "instance_busy", detail: { id: OTHER, activity: "backing_up" } });
    expect(await cancelTask("t-shared")).toBe(false);
    expect(() => acquireMockInstance(FABRIC, "repairing").release()).not.toThrow();

    await setInstanceSettings(FABRIC, { ...settings, isolation: "enabled" });
    expect(await exportModpack("t-isolated", mockGameDir(), FABRIC, withSaves)).toMatchObject({ path: base.destination });
    backingUp.release();
  });

  it("导出进行中批量启停与忽略更新照常可用；改过的盘面在下一次预览里体现，忽略更新的 Mod 仍走索引", async () => {
    const { reached } = await untilPhase("t-mods", "export_pack");
    const running = exportModpack("t-mods", mockGameDir(), FABRIC, base);
    await reached;
    expect(await setModsEnabled(FABRIC, ["AANobbMI-0.5.3.jar"], false)).toEqual([
      { status: "ok", file_name: "AANobbMI-0.5.3.jar", path: "D:\\Games\\Launcher\\.minecraft\\versions\\1.20.1-Fabric\\mods\\AANobbMI-0.5.3.jar.disabled" },
    ]);
    await setModUpdateHold(FABRIC, "P7dR8mSH-0.92.2.jar", { kind: "ignored" });
    expect((await running).path).toBe(DEST);

    const preview = await previewModpackExport(FABRIC);
    expect(preview.indexed.map((m) => [m.file_name, m.matched_by])).toEqual([["P7dR8mSH-0.92.2.jar", "ledger"]]);
    expect(preview.disabled.map((m) => m.file_name)).toEqual(["AANobbMI-0.5.3.jar.disabled", "gvQqBUqZ-0.11.2.jar.disabled"]);
  });

  it("取消后以 cancelled 结束并放开实例", async () => {
    const running = errorOf(exportModpack("t-cancel", mockGameDir(), FABRIC, base));
    expect(await cancelTask("t-cancel")).toBe(true);
    expect(await running).toMatchObject({ code: "cancelled" });
    expect(() => acquireMockInstance(FABRIC, "renaming").release()).not.toThrow();
  });

  it("成功：打包进文件的是勾选的额外项、不在 Modrinth 上的 Mod 与带上的停用 Mod，事件都带本任务 id", async () => {
    const events: CoreEvent[] = [];
    const off = await listen<CoreEvent>(CORE_EVENT, (e) => events.push(e));
    const outcome = await exportModpack("t-ok", mockGameDir(), FABRIC, { ...base, name: "  测试包  ", summary: "  " });
    off();
    // config 37 个 412 KB + options 1 个 6 KB + handmade 4096 + 停用的 lithium 524288
    const bytes = 412 * 1024 + 6 * 1024 + 4096 + 524_288;
    expect(outcome).toEqual({
      path: DEST,
      name: "测试包",
      version: "2.0",
      bytes: bytes + 512 * 3,
      indexed_files: 2,
      override_files: 40,
      bundled_mods: ["handmade-1.0.jar"],
      disabled_mods: 1,
      skipped: [],
    });
    expect(events.every((e) => e.task_id === "t-ok")).toBe(true);
    expect(events.filter((e) => e.kind === "warning").map((e) => (e.kind === "warning" ? e.message : ""))).toEqual(["1 个 Mod 不在 Modrinth 上，已直接打包进文件"]);
    const progress = events.filter((e) => e.kind === "download");
    expect(progress).toHaveLength(5);
    expect(progress.at(-1)).toEqual({ task_id: "t-ok", kind: "download", total: 40, finished: 40, bytes, total_bytes: bytes, transferred: 0, speed: 8 * 1_048_576 });
    expect(events.at(-1)).toEqual({ task_id: "t-ok", kind: "stage", message: `已导出到 ${DEST}` });

    // 不带停用的 Mod、不带额外项：只剩不在 Modrinth 上的那一个
    const without = await exportModpack("t-ok2", mockGameDir(), FABRIC, { ...base, include_disabled: false, extras: [] });
    expect([without.override_files, without.disabled_mods, without.bytes]).toEqual([1, 0, 4096 + 512 * 3]);
  });

  it("步骤事件：固定四步按表报全、下标依次 0 到 3；每一步排在它那条阶段文字之前，打包快照都落在打包与校验两步之间", async () => {
    const events: CoreEvent[] = [];
    const off = await listen<CoreEvent>(CORE_EVENT, (e) => events.push(e));
    await exportModpack("t-steps", mockGameDir(), FABRIC, base);
    off();
    const step = (index: number) => ({ task_id: "t-steps", kind: "phase", plan: EXPORT_PLAN, index });
    const stage = (message: string) => ({ task_id: "t-steps", kind: "stage", message });
    expect(phasesOf(events)).toEqual([step(0), step(1), step(2), step(3)]);
    // 3 个 Mod 里 2 个走索引、1 个不在 Modrinth 上；打包 config 37 个、options 1 个、那个 Mod 与 1 个停用的 Mod
    expect(events.filter((e) => e.kind !== "download")).toEqual([
      step(0),
      stage("读取 3 个 Mod 文件"),
      step(1),
      stage("向 Modrinth 查询 3 个 Mod"),
      step(2),
      { task_id: "t-steps", kind: "warning", message: "1 个 Mod 不在 Modrinth 上，已直接打包进文件" },
      stage("打包 40 个文件"),
      step(3),
      stage("校验导出的整合包"),
      stage(`已导出到 ${DEST}`),
    ]);
    const at = (index: number) => events.findIndex((e) => e.kind === "phase" && e.index === index);
    const packing = events.slice(at(2) + 1, at(3));
    expect(packing.map((e) => e.kind)).toEqual(["warning", "stage", "download", "download", "download", "download", "download"]);
    expect(packing.flatMap((e) => (e.kind === "download" ? [[e.finished, e.total]] : []))).toEqual([
      [0, 40],
      [10, 40],
      [20, 40],
      [30, 40],
      [40, 40],
    ]);
    expect(events.filter((e) => e.kind === "download")).toHaveLength(5);
  });

  it("没有 Mod、不打包任何文件的导出：四步照样按表报全", async () => {
    const VANILLA = "1.21";
    const preview = await previewModpackExport(VANILLA);
    expect([preview.indexed.length, preview.bundled.length]).toEqual([0, 0]);
    const events: CoreEvent[] = [];
    const off = await listen<CoreEvent>(CORE_EVENT, (e) => events.push(e));
    const outcome = await exportModpack("t-empty", mockGameDir(), VANILLA, { ...base, extras: [], include_disabled: false });
    off();
    expect([outcome.indexed_files, outcome.override_files]).toEqual([0, 0]);
    expect(phasesOf(events)).toEqual(EXPORT_PLAN.map((_, index) => ({ task_id: "t-empty", kind: "phase", plan: EXPORT_PLAN, index })));
    expect(events.some((e) => e.kind === "warning")).toBe(false);
  });

  it.each([
    ["export_identify", ["export_hash", "export_identify"], 0],
    ["export_pack", ["export_hash", "export_identify", "export_pack"], 1],
  ] as const)("走到 %s 时取消：这一拍就以 cancelled 结束，之后不再报步骤，打包进度停在原处，实例放开", async (key, walked, snapshots) => {
    const events: CoreEvent[] = [];
    const cancel: { pending: Promise<boolean> | null } = { pending: null };
    const off = await listen<CoreEvent>(CORE_EVENT, (e) => {
      events.push(e);
      if (e.kind === "phase" && e.plan[e.index] === key) cancel.pending = cancelTask("t-mid");
    });
    const error = await errorOf(exportModpack("t-mid", mockGameDir(), FABRIC, base));
    off();
    expect(error).toMatchObject({ code: "cancelled" });
    expect(await cancel.pending).toBe(true);
    expect(phasesOf(events).map((p) => p.plan[p.index])).toEqual(walked);
    const afterStep = events.slice(events.findIndex((e) => e.kind === "phase" && e.plan[e.index] === key) + 1);
    expect(afterStep.some((e) => e.kind === "phase")).toBe(false);
    expect(events.filter((e) => e.kind === "download")).toHaveLength(snapshots);
    expect(events.some((e) => e.kind === "stage" && e.message === "校验导出的整合包")).toBe(false);
    expect(() => acquireMockInstance(FABRIC, "renaming").release()).not.toThrow();
  });

  it("节奏：默认的快节奏在假时钟上也走得完、不超过原来的 60 ms；预览节奏下不报进度的三步各 0.6 秒、打包一步按拍推 1.2 秒，整次 3 秒", async () => {
    // 先在真实计时器下走一趟桥：假后端经动态 import 载入，假时钟推不动那段 I/O
    await listInstances();
    vi.useFakeTimers();
    const start = Date.now();
    const fastAt: number[] = [];
    const fast = exportModpack("t-fast", mockGameDir(), FABRIC, base).then(() => fastAt.push(Date.now()));
    // 开着假计时器的别的用例按原来的 4 拍 x 15 ms 推进时钟
    await vi.advanceTimersByTimeAsync(60);
    expect(fastAt).toHaveLength(1);
    expect(fastAt[0] - start).toBeLessThanOrEqual(60);
    await fast;

    setMockModpackPace("preview");
    try {
      const marks: [string, number][] = [];
      const packed: number[] = [];
      const off = await listen<CoreEvent>(CORE_EVENT, (e) => {
        if (e.kind === "phase") marks.push([e.plan[e.index], Date.now()]);
        if (e.kind === "download") packed.push(Date.now());
        if (e.kind === "stage" && e.message === `已导出到 ${DEST}`) marks.push(["done", Date.now()]);
      });
      const begin = Date.now();
      const slow = exportModpack("t-preview", mockGameDir(), FABRIC, base);
      await vi.advanceTimersByTimeAsync(5_000);
      expect((await slow).path).toBe(DEST);
      off();
      expect(marks.map(([key, at]) => [key, at - begin])).toEqual([
        ["export_hash", 0],
        ["export_identify", 600],
        ["export_pack", 1200],
        ["export_verify", 2400],
        ["done", 3000],
      ]);
      expect(packed.map((at) => at - begin)).toEqual([1200, 1500, 1800, 2100, 2400]);
    } finally {
      setMockModpackPace("fast");
    }
  });

  it("在资源管理器里选中：与后端一样只放行这次导出写成的文件与备份区里的路径，别的路径、相对路径报 invalid_argument", async () => {
    const notOurs = await errorOf(revealInFolder(DEST));
    expect(notOurs).toMatchObject({ code: "invalid_argument", detail: { field: "path", reason: "not_launcher_output" } });
    expect(mockRevealedPaths).toEqual([]);
    await exportModpack("t-reveal", mockGameDir(), FABRIC, base);
    await revealInFolder(DEST);
    // 备份区在当前游戏目录 D:\Games\Launcher\.minecraft 下，分隔符写成哪种都认
    await revealInFolder("D:/Games/Launcher/.minecraft/.petalfall/backups/instances/樱花生存");
    expect(mockRevealedPaths).toEqual([DEST, "D:/Games/Launcher/.minecraft/.petalfall/backups/instances/樱花生存"]);
    expect(await errorOf(revealInFolder("D:/Games/Launcher/.minecraft/.petalfall/backups/../config.json"))).toMatchObject({ detail: { reason: "not_launcher_output" } });
    expect(await errorOf(revealInFolder("分享/测试包.mrpack"))).toMatchObject({ code: "invalid_argument", detail: { field: "path", reason: "relative" } });
    resetMocks();
    expect(mockRevealedPaths).toEqual([]);
    expect(await errorOf(revealInFolder(DEST))).toMatchObject({ detail: { reason: "not_launcher_output" } });
  });
});
