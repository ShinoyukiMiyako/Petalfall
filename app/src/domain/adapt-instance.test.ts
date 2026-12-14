import { describe, expect, it } from "vitest";
import type { IncompleteDto, InstanceDto } from "../ipc/instances";
import { unreadableJson } from "../test/launcher";
import { instanceFromDto, knownReleaseType } from "./adapt";

function instanceDto(id: string, overrides: Partial<InstanceDto> = {}): InstanceDto {
  return {
    id,
    status: "ready",
    broken_reason: null,
    unrepairable: null,
    mc_version: "1.21.1",
    loaders: [],
    release_type: "release",
    is_release: true,
    java_major: 21,
    quick_play: { singleplayer: true, multiplayer: true },
    mod_count: 0,
    world_count: 0,
    resource_pack_count: 0,
    isolated: false,
    name_on_java_path: true,
    description: null,
    cover: null,
    cover_image: null,
    cover_image_hue: null,
    background: "follow",
    background_image: null,
    memory_mb: null,
    isolation: "follow_global",
    settings_error: null,
    modpack: null,
    modpack_error: null,
    last_crash_at: null,
    last_crash_error: null,
    incomplete: null,
    created_at: 1_700_000_000_000,
    activity: null,
    used_by: null,
    base_busy: null,
    playtime_min: 0,
    last_played_at: null,
    play_error: null,
    dir_error: null,
    ...overrides,
  };
}

const idle = { pins: [] as string[], busyTaskInstanceIds: new Set<string>() };

const BAD_JSON: InstanceDto["broken_reason"] = { kind: "parse", message: "expected value at line 1 column 1", cause: "expected value at line 1 column 1" };

const incomplete = (overrides: Partial<IncompleteDto>): IncompleteDto => ({
  kind: "install",
  outcome: "failed",
  started_at: 1_700_000_000_000,
  spec: { mc_version: "1.20.1", loader: "forge", loader_version: "47.3.0", optifine: null },
  error: { code: "network_failed", message: "连接超时" },
  ...overrides,
});

describe("实例 DTO 适配：加载器", () => {
  it("主加载器按 NeoForge > Forge > Fabric > Quilt 取第一个，OptiFine 与 LiteLoader 只作附加标签", () => {
    const loaders: InstanceDto["loaders"] = [
      { kind: "optifine", version: "HD_U_I6" },
      { kind: "fabric", version: "0.16.5" },
      { kind: "forge", version: "47.3.0" },
      { kind: "liteloader", version: null },
    ];
    const inst = instanceFromDto(instanceDto("Pack", { loaders }), idle);
    expect(inst.loader).toBe("forge");
    expect(inst.loaderVersion).toBe("47.3.0");
    expect(inst.extraLoaders).toEqual([
      { kind: "optifine", version: "HD_U_I6" },
      { kind: "liteloader", version: null },
    ]);
  });

  it("只有附加加载器时按原版算", () => {
    const inst = instanceFromDto(instanceDto("OF", { loaders: [{ kind: "optifine", version: "HD_U_J1" }] }), idle);
    expect(inst.loader).toBe("vanilla");
    expect(inst.loaderVersion).toBeNull();
  });

  it("未知加载器抛错；old_alpha 归为 old", () => {
    expect(() => instanceFromDto(instanceDto("X", { loaders: [{ kind: "rift" as never, version: null }] }), idle)).toThrow("未知的加载器：rift");
    expect(instanceFromDto(instanceDto("Alpha", { release_type: "old_alpha" }), idle).releaseType).toBe("old");
  });

  it("已装实例的版本类型来自它自己的 JSON，认不出时当不知道，其余字段照常；版本清单仍按契约抛错", () => {
    const inst = instanceFromDto(instanceDto("别的启动器装的", { release_type: "modified" }), idle);
    expect(inst).toMatchObject({ id: "别的启动器装的", status: "ready", releaseType: null, mcVersion: "1.21.1" });
    expect(knownReleaseType("pending")).toBeNull();
  });
});

describe("实例 DTO 适配：状态", () => {
  it("有排队或进行中的任务、或后端报告正在安装 / 修复时为安装中，即使目录里有未完成标记", () => {
    const marked = instanceDto("New", { incomplete: incomplete({ outcome: "pending", error: null }) });
    expect(instanceFromDto(marked, { pins: [], busyTaskInstanceIds: new Set(["New"]) })).toMatchObject({ status: "installing", brokenReason: null });
    expect(instanceFromDto(instanceDto("R", { activity: "repairing" }), idle).status).toBe("installing");
    expect(instanceFromDto(instanceDto("I", { activity: "installing" }), idle).status).toBe("installing");
  });

  it("后端报损坏时用它给的原因；没给原因时用未完成标记推出的原因；都没有抛错", () => {
    expect(instanceFromDto(instanceDto("B", { status: "broken", broken_reason: { kind: "missing_json" } }), idle)).toMatchObject({ status: "broken", brokenReason: "缺少版本 JSON" });
    const byMarker = instanceFromDto(instanceDto("C", { status: "broken", broken_reason: null, incomplete: incomplete({}) }), idle);
    expect(byMarker.brokenReason).toBe("安装未完成：连接超时");
    expect(() => instanceFromDto(instanceDto("D", { status: "broken", broken_reason: null }), idle)).toThrow("实例 D 标为损坏却没有原因");
  });

  it("补全修不好的原因随损坏一起给出（含后面跟着的提示）；修得好的损坏、就绪但带标记的为 null，安装中不带", () => {
    const reason = "缺少版本 JSON，且未记录原先安装的内容。目录中有名为 1.20.1.json 的版本文件，将实例重命名为 1.20.1 后即可识别";
    const lost = instanceDto("Lost", { status: "broken", broken_reason: { kind: "missing_json" }, unrepairable: { kind: "no_record", rename_to: "1.20.1" } });
    expect(instanceFromDto(lost, idle)).toMatchObject({ status: "broken", brokenReason: "缺少版本 JSON", unrepairableReason: reason });
    expect(instanceFromDto(instanceDto("C", { status: "broken", broken_reason: { kind: "missing_json" }, incomplete: incomplete({}) }), idle).unrepairableReason).toBeNull();
    expect(instanceFromDto(instanceDto("E", { incomplete: incomplete({ kind: "repair", outcome: "cancelled", error: null }) }), idle)).toMatchObject({ status: "broken", unrepairableReason: null });
    expect(instanceFromDto(lost, { pins: [], busyTaskInstanceIds: new Set(["Lost"]) })).toMatchObject({ status: "installing", brokenReason: null, unrepairableReason: null });
    expect(instanceFromDto({ ...lost, activity: "repairing" }, idle)).toMatchObject({ status: "installing", unrepairableReason: null });
  });

  it("补全修不好的种类与改名目标随原因一起给出：读不出来、没有记录带改名、整合包没导入完各自成立", () => {
    const unreadable = "无法读取版本 JSON：文件 IO 失败: D:\\Games\\.minecraft\\versions\\锁着的\\锁着的.json：拒绝访问。 (os error 5)";
    const locked = unreadableJson("D:\\Games\\.minecraft\\versions\\锁着的\\锁着的.json", "拒绝访问。 (os error 5)");
    expect(instanceFromDto(instanceDto("锁着的", { status: "broken", broken_reason: locked, unrepairable: { kind: "unreadable" } }), idle)).toMatchObject({
      status: "broken",
      brokenReason: unreadable,
      unrepairableReason: unreadable,
      unrepairableKind: "unreadable",
      renameTo: null,
    });
    // 读不出来时有安装标记也修不好：标记照常带过，种类不因它变
    const marked = instanceFromDto(
      instanceDto("锁着的", { status: "broken", broken_reason: locked, unrepairable: { kind: "unreadable" }, incomplete: incomplete({ outcome: "pending", error: null }) }),
      idle,
    );
    expect(marked).toMatchObject({ status: "broken", unrepairableKind: "unreadable", renameTo: null, incomplete: { kind: "install", outcome: "pending" } });

    const hinted = "缺少版本 JSON，且未记录原先安装的内容。目录中有名为 1.20.1-Fabric.json 的版本文件，将实例重命名为 1.20.1-Fabric 后即可识别";
    expect(
      instanceFromDto(instanceDto("改过名的", { status: "broken", broken_reason: { kind: "missing_json" }, unrepairable: { kind: "no_record", rename_to: "1.20.1-Fabric" } }), idle),
    ).toMatchObject({ unrepairableReason: hinted, unrepairableKind: "no_record", renameTo: "1.20.1-Fabric" });
    const lost = "版本 JSON 损坏：expected value at line 1 column 1，且未记录原先安装的内容";
    expect(instanceFromDto(instanceDto("坏了的", { status: "broken", broken_reason: BAD_JSON, unrepairable: { kind: "no_record", rename_to: null } }), idle)).toMatchObject({
      brokenReason: "版本 JSON 损坏：expected value at line 1 column 1",
      unrepairableReason: lost,
      unrepairableKind: "no_record",
      renameTo: null,
    });

    const pack = "整合包未导入完成，缺失的 Mod 与配置无法补全。请删除此实例后重新导入";
    const half = instanceDto("半个整合包", {
      status: "broken",
      broken_reason: { kind: "missing_json" },
      unrepairable: { kind: "modpack" },
      incomplete: incomplete({ kind: "modpack", outcome: "failed", spec: null }),
    });
    expect(instanceFromDto(half, idle)).toMatchObject({ unrepairableReason: pack, unrepairableKind: "modpack", renameTo: null });
  });

  it("记着安装内容却认不出其中的加载器：出路与没有记录的一样，原因写明是哪份记录里的哪个加载器", () => {
    const of = (source: "marker" | "record") =>
      instanceFromDto(instanceDto("认不出的", { status: "broken", broken_reason: { kind: "missing_json" }, unrepairable: { kind: "unknown_loader", source, loader: "rift" } }), idle);
    expect(of("marker")).toMatchObject({ brokenReason: "缺少版本 JSON", unrepairableReason: "未完成标记中的加载器 rift 无法识别", unrepairableKind: "no_record", renameTo: null });
    expect(of("record")).toMatchObject({ unrepairableReason: "安装记录中的加载器 rift 无法识别", unrepairableKind: "no_record", renameTo: null });
  });

  it("排上任务或后端在装、在补时三者一起不带；就绪但带标记的也都为 null", () => {
    const lost = instanceDto("Lost", { status: "broken", broken_reason: { kind: "missing_json" }, unrepairable: { kind: "no_record", rename_to: "1.20.1" } });
    const cleared = { status: "installing", unrepairableReason: null, unrepairableKind: null, renameTo: null };
    expect(instanceFromDto(lost, { pins: [], busyTaskInstanceIds: new Set(["Lost"]) })).toMatchObject(cleared);
    expect(instanceFromDto({ ...lost, activity: "repairing" }, idle)).toMatchObject(cleared);
    expect(instanceFromDto({ ...lost, activity: "installing" }, idle)).toMatchObject(cleared);
    expect(instanceFromDto(instanceDto("E", { incomplete: incomplete({ kind: "repair", outcome: "cancelled", error: null }) }), idle)).toMatchObject({
      status: "broken",
      unrepairableReason: null,
      unrepairableKind: null,
      renameTo: null,
    });
  });

  it("种类不认识、没说版本 JSON 为什么用不了、读不出来却说没有记录、说整合包却没有整合包标记，都是契约破了，抛错", () => {
    const locked = unreadableJson("X.json", "拒绝访问。 (os error 5)");
    const broken = { status: "broken" as const, broken_reason: locked };
    expect(() => instanceFromDto(instanceDto("X", { ...broken, unrepairable: { kind: "locked" } as never }), idle)).toThrow("未知的补全修不好的种类：locked");
    expect(() => instanceFromDto(instanceDto("Y", { status: "broken", broken_reason: null, unrepairable: { kind: "unreadable" }, incomplete: incomplete({}) }), idle)).toThrow(
      "实例 Y 说补全修不好（unreadable），却没说版本 JSON 为什么用不了",
    );
    // 放过去的话，读不出来的实例会被引去删除
    expect(() => instanceFromDto(instanceDto("Z", { ...broken, unrepairable: { kind: "no_record", rename_to: null } }), idle)).toThrow("版本 JSON 读不出来，却说没有安装记录可照着重装");
    expect(() => instanceFromDto(instanceDto("V", { ...broken, unrepairable: { kind: "modpack" }, incomplete: incomplete({ kind: "install" }) }), idle)).toThrow("实例 V 说整合包没有导入完，却没有整合包的未完成标记");
    expect(() => instanceFromDto(instanceDto("U", { ...broken, unrepairable: { kind: "modpack" } }), idle)).toThrow("实例 U 说整合包没有导入完，却没有整合包的未完成标记");
  });

  it("没有损坏却说补全修不好是契约破了，抛错；排着任务也一样", () => {
    const ready = instanceDto("R", { unrepairable: { kind: "no_record", rename_to: null } });
    expect(() => instanceFromDto(ready, idle)).toThrow("实例 R 没有损坏，却说补全修不好：no_record");
    expect(() => instanceFromDto(ready, { pins: [], busyTaskInstanceIds: new Set(["R"]) })).toThrow("实例 R 没有损坏");
  });

  it("就绪但带未完成标记的按损坏处理（上次补全被取消）", () => {
    const inst = instanceFromDto(instanceDto("E", { incomplete: incomplete({ kind: "repair", outcome: "cancelled", error: null }) }), idle);
    expect(inst).toMatchObject({ status: "broken", brokenReason: "补全已取消，文件仍不完整" });
    expect(inst.incomplete).toMatchObject({ kind: "repair", outcome: "cancelled", spec: { mcVersion: "1.20.1", loader: "forge", loaderVersion: "47.3.0" } });
  });

  it("整合包导入中断的实例按损坏处理，原因指向删掉重新导入，不论结局是进行中还是失败", () => {
    for (const outcome of ["pending", "failed", "cancelled"] as const) {
      const inst = instanceFromDto(instanceDto("Pack", { incomplete: incomplete({ kind: "modpack", outcome, spec: null, error: null }) }), idle);
      expect(inst).toMatchObject({ status: "broken", brokenReason: "整合包导入未完成，请删除此实例后重新导入" });
      expect(inst.incomplete).toMatchObject({ kind: "modpack", outcome, spec: null });
    }
    expect(() => instanceFromDto(instanceDto("X", { incomplete: incomplete({ kind: "rift" as never }) }), idle)).toThrow();
  });

  it("未完成标记读不出来：原因写的是这份文件，不是标记里的错误", () => {
    const error = { code: "marker_unreadable", message: "解析 D:/i/petalfall-incomplete.json 失败：EOF", detail: { path: "D:/i/petalfall-incomplete.json", cause: "EOF" } };
    const inst = instanceFromDto(instanceDto("M", { incomplete: incomplete({ kind: "unknown", outcome: "unknown", started_at: null, spec: null, error }) }), idle);
    expect(inst).toMatchObject({ status: "broken", brokenReason: "无法读取未完成标记：解析 D:/i/petalfall-incomplete.json 失败：EOF" });
  });

  it("未知状态抛错", () => {
    expect(() => instanceFromDto(instanceDto("F", { status: "zombie" as InstanceDto["status"] }), idle)).toThrow("未知的实例状态：zombie");
  });

  it("固定与否由侧栏固定列表推出；名称就是 id；统计字段原样带过", () => {
    const inst = instanceFromDto(instanceDto("生存 1.21", { playtime_min: 754, last_played_at: 1_720_000_000_000, mod_count: 0 }), { pins: ["生存 1.21"], busyTaskInstanceIds: new Set() });
    expect(inst).toMatchObject({ id: "生存 1.21", name: "生存 1.21", pinned: true, playtimeMin: 754, lastPlayedAt: 1_720_000_000_000, modCount: 0, placeholder: false });
    expect(instanceFromDto(instanceDto("Other"), { pins: ["生存 1.21"], busyTaskInstanceIds: new Set() }).pinned).toBe(false);
  });

  it("存档数、资源包数、隔离生效值、自定内存与最近崩溃原样带过，读不出的原因各自写成一句", () => {
    const inst = instanceFromDto(
      instanceDto("隔离", { world_count: 3, resource_pack_count: 4, isolated: true, memory_mb: 6144, isolation: "disabled", last_crash_at: 1_720_000_000_000, modpack_error: { kind: "json", path: "modpack.json", error: "EOF" } }),
      idle,
    );
    expect(inst).toMatchObject({ worldCount: 3, resourcePackCount: 4, isolated: true, memoryMb: 6144, isolationSetting: "disabled", lastCrashAt: 1_720_000_000_000, lastCrashError: null, modpack: null, modpackError: "无法解析 modpack.json：EOF" });
    const unread = instanceFromDto(
      instanceDto("坏", {
        world_count: null,
        resource_pack_count: null,
        isolated: null,
        isolation: null,
        settings_error: { kind: "instance_settings", path: "settings.json", error: "EOF" },
        last_crash_error: { kind: "record_format", path: "last-crash.json", record: "crash_report", found: 9, supported: [1, 2] },
      }),
      idle,
    );
    expect(unread).toMatchObject({
      worldCount: null,
      resourcePackCount: null,
      isolated: null,
      memoryMb: null,
      isolationSetting: null,
      settingsError: "解析 版本设置 失败: settings.json：EOF",
      lastCrashAt: null,
      lastCrashError: "解析 崩溃报告 失败: last-crash.json：格式版本为 9，当前只支持 [1, 2]",
    });
  });

  it("游玩记录读不出：时长为 null、原因带过；实例目录读不出的原因同样带过", () => {
    const unread = instanceFromDto(instanceDto("坏", { playtime_min: null, last_played_at: null, play_error: { kind: "play_records", path: "playtime.json", error: "EOF" } }), idle);
    expect(unread).toMatchObject({ playtimeMin: null, lastPlayedAt: null, playError: "解析 游玩记录 失败: playtime.json：EOF", dirError: null });
    const dir = instanceFromDto(instanceDto("目录", { mod_count: null, world_count: null, resource_pack_count: null, isolated: null, dir_error: { kind: "io", path: "mods", error: "拒绝访问" } }), idle);
    expect(dir).toMatchObject({ modCount: null, worldCount: null, resourcePackCount: null, isolated: null, dirError: "文件 IO 失败: mods：拒绝访问", playtimeMin: 0, playError: null });
  });

  it("继承链上的基底正忙：是哪个基底、在做什么原样带过；基底闲着为 null", () => {
    expect(instanceFromDto(instanceDto("Fabric"), idle).baseBusy).toBeNull();
    expect(instanceFromDto(instanceDto("Fabric", { base_busy: { id: "1.21.1", activity: "running" } }), idle).baseBusy).toEqual({ id: "1.21.1", activity: "running" });
  });

  it("基底的改动与备份挡不住基底占用，报这样的基底正忙是契约破了", () => {
    expect(() => instanceFromDto(instanceDto("Fabric", { base_busy: { id: "1.21.1", activity: "modifying" } }), idle)).toThrow("modifying");
  });

  it("时长与读取错误对不上是契约破了：不让界面在 0 和读不到之间猜", () => {
    expect(() => instanceFromDto(instanceDto("X", { playtime_min: null }), idle)).toThrow("实例 X 的游玩时长与它的读取错误对不上");
    expect(() => instanceFromDto(instanceDto("Y", { playtime_min: 3, play_error: { kind: "play_records", path: "playtime.json", error: "EOF" } }), idle)).toThrow("实例 Y 的游玩时长与它的读取错误对不上");
  });

  it("封面方块图片的色调随取图键带过，两端都收；没有取图键却有色调、不是 0-359 的整数是契约破了，抛错", () => {
    const key = "0123456789abcdef0123456789abcdef01234567";
    for (const hue of [0, 359, null]) {
      expect(instanceFromDto(instanceDto("A", { cover_image: key, cover_image_hue: hue }), idle).coverImageHue).toBe(hue);
    }
    expect(instanceFromDto(instanceDto("B"), idle).coverImageHue).toBeNull();
    expect(() => instanceFromDto(instanceDto("C", { cover_image_hue: 120 }), idle)).toThrow("实例 C 的封面方块图片色调不对");
    for (const hue of [360, -1, 12.5]) {
      expect(() => instanceFromDto(instanceDto("D", { cover_image: key, cover_image_hue: hue }), idle), String(hue)).toThrow("实例 D 的封面方块图片色调不对");
    }
  });

  it("直达能力逐位带过：旧版只能加入服务器、读不出版本信息为 null", () => {
    expect(instanceFromDto(instanceDto("新版"), idle).quickPlay).toEqual({ singleplayer: true, multiplayer: true });
    expect(instanceFromDto(instanceDto("1.12.2", { quick_play: { singleplayer: false, multiplayer: true } }), idle).quickPlay).toEqual({ singleplayer: false, multiplayer: true });
    expect(instanceFromDto(instanceDto("1.5.2", { quick_play: { singleplayer: false, multiplayer: false } }), idle).quickPlay).toEqual({ singleplayer: false, multiplayer: false });
    expect(instanceFromDto(instanceDto("断链", { quick_play: null, java_major: null }), idle).quickPlay).toBeNull();
  });
});

describe("实例 DTO 适配：被当作基底", () => {
  it("正以它为基底的实例原样带过；它自己在运行时活动报运行，usedBy 仍在", () => {
    expect(instanceFromDto(instanceDto("1.20.1", { activity: "inherited", used_by: "FAB" }), idle)).toMatchObject({ activity: "inherited", usedBy: "FAB" });
    expect(instanceFromDto(instanceDto("1.20.1", { activity: "running", used_by: "FAB" }), idle)).toMatchObject({ activity: "running", usedBy: "FAB" });
    expect(instanceFromDto(instanceDto("1.20.1"), idle).usedBy).toBeNull();
  });

  it("报 inherited 却没说谁在用、说了谁在用却没有任何占用，都是契约破了，抛错", () => {
    expect(() => instanceFromDto(instanceDto("1.20.1", { activity: "inherited", used_by: null }), idle)).toThrow("实例 1.20.1 被当作基底占着，却没说是哪个实例在用");
    expect(() => instanceFromDto(instanceDto("1.20.1", { activity: null, used_by: "FAB" }), idle)).toThrow("实例 1.20.1 正被 FAB 使用，却没有报出占用");
  });
});

describe("实例 DTO 适配：整合包来源", () => {
  it("平台整合包带平台、工程与版本；本地文件导入的平台为 null", () => {
    const fromPlatform = instanceFromDto(
      instanceDto("FO", { modpack: { platform: "modrinth", project_id: "1KVo5zza", version_id: "abc123", name: "Fabulously Optimized", version: "6.4.0" } }),
      idle,
    );
    expect(fromPlatform.modpack).toEqual({ platform: "modrinth", projectId: "1KVo5zza", versionId: "abc123", name: "Fabulously Optimized", version: "6.4.0" });
    const fromFile = instanceFromDto(instanceDto("本地", { modpack: { platform: null, project_id: null, version_id: null, name: "私服整合包", version: null } }), idle);
    expect(fromFile.modpack).toEqual({ platform: null, projectId: null, versionId: null, name: "私服整合包", version: null });
  });

  it("未知平台抛错", () => {
    const dto = instanceDto("X", { modpack: { platform: "ftb" as never, project_id: "1", version_id: "2", name: "X", version: null } });
    expect(() => instanceFromDto(dto, idle)).toThrow("未知的整合包来源平台：ftb");
  });
});
