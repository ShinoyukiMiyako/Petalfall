// 升级游戏版本弹窗的纯逻辑：每个 Mod 的默认去留与可选项、升级计划的拼装、两种升级方式的拦截项、降级判断、
// 目标的拼法与主按钮禁用原因的先后。
import { describe, expect, it } from "vitest";
import type { GameVersion } from "../../domain/game-versions";
import type { CloneBlockerDto, ClonePreviewDto, ModMigrationDto, ModMigrationItemDto, UpgradeBlockerDto, UpgradePreviewDto } from "../../ipc/clone-upgrade";
import type { ModSource, ModVersionInfo } from "../../ipc/mods";
import {
  blockerReason,
  blockersFor,
  choiceOptions,
  defaultChoice,
  effectiveChoice,
  effectiveLoader,
  effectiveLoaderVersion,
  groupMods,
  isDowngrade,
  listedVersions,
  planFromChoices,
  targetReason,
  upgradeSubmitReason,
  upgradeTarget,
  type ModChoice,
} from "./upgrade-model";

function versionInfo(id: string, number: string): ModVersionInfo {
  return {
    version_id: id,
    project_id: "sodium",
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

function source(projectId: string, versionNumber: string | null): ModSource {
  return {
    platform: "modrinth",
    project_id: projectId,
    version_id: `${projectId}-old`,
    version_number: versionNumber,
    title: projectId,
    dependency_of: null,
    installed_at: 1_700_000_000,
    update_hold: null,
  };
}

function item(fileName: string, migration: ModMigrationDto, enabled = true): ModMigrationItemDto {
  return { file_name: fileName, enabled, title: fileName, source: migration.kind === "unidentified" ? null : source(fileName, "1.0"), optifine: false, migration };
}

const MIGRATE = item("sodium.jar", { kind: "migrate", to: versionInfo("sodium-new", "0.6.0"), unverified: false });
const MIGRATE_DISABLED = item("lithium.jar.disabled", { kind: "migrate", to: versionInfo("lithium-new", "0.14.0"), unverified: true }, false);
const KEEP = item("modmenu.jar", { kind: "keep" });
const UNADAPTED = item("old.jar", { kind: "unadapted" });
const UNADAPTED_DISABLED = item("gone.jar.disabled", { kind: "unadapted" }, false);
const UNIDENTIFIED = item("local.jar", { kind: "unidentified" });
const FAILED = item("cf.jar", { kind: "lookup_failed", reason: "未配置 CurseForge API Key" });

function clonePreview(over: Partial<ClonePreviewDto> = {}): ClonePreviewDto {
  return { id: "生存", bytes: 400, files: 20, available_bytes: 10_000, isolated: true, blockers: [], ...over };
}

function preview(over: Partial<UpgradePreviewDto> = {}): UpgradePreviewDto {
  return {
    id: "生存",
    current: { mc_version: "1.20.1", loader: "fabric", loader_version: "0.16.10", optifine: null },
    target: { mc_version: "1.21.1", loader: "fabric", loader_version: "0.16.14", optifine: null },
    isolated: true,
    worlds: ["主世界"],
    saves_bytes: 1024,
    mods: [MIGRATE, MIGRATE_DISABLED, KEEP, UNADAPTED, UNADAPTED_DISABLED, UNIDENTIFIED, FAILED],
    blockers: [],
    clone: clonePreview(),
    ...over,
  };
}

function gameVersion(id: string, type: GameVersion["type"] = "release", loaders: GameVersion["loaders"] = ["fabric", "quilt", "forge", "neoforge"]): GameVersion {
  return { id, type, releasedAt: 0, loaders };
}

/** 清单从新到旧排。 */
const VERSIONS = [gameVersion("24w14a", "snapshot"), gameVersion("1.21.1"), gameVersion("1.20.1"), gameVersion("1.7.10", "release", ["forge"]), gameVersion("b1.7.3", "old", [])];

describe("每个 Mod 的去留", () => {
  it("默认：查到目标版本的更新（已停用的也更新），未适配且启用的停用，其余保留", () => {
    expect([MIGRATE, MIGRATE_DISABLED, KEEP, UNADAPTED, UNADAPTED_DISABLED, UNIDENTIFIED, FAILED].map(defaultChoice)).toEqual([
      "update",
      "update",
      "keep",
      "disable",
      "keep",
      "keep",
      "keep",
    ]);
  });

  it("可选项：只有查到目标版本的能更新；已停用的不再列「停用」；已停用又不能更新的只剩保留", () => {
    expect(choiceOptions(MIGRATE)).toEqual(["update", "disable", "keep"]);
    expect(choiceOptions(MIGRATE_DISABLED)).toEqual(["update", "keep"]);
    expect(choiceOptions(KEEP)).toEqual(["disable", "keep"]);
    expect(choiceOptions(FAILED)).toEqual(["disable", "keep"]);
    expect(choiceOptions(UNADAPTED_DISABLED)).toEqual(["keep"]);
  });

  it("选过的取选过的；换了目标后选过的「更新」已不可选时回到默认", () => {
    const picked = new Map<string, ModChoice>([
      ["sodium.jar", "keep"],
      ["old.jar", "keep"],
    ]);
    expect(effectiveChoice(MIGRATE, picked)).toBe("keep");
    expect(effectiveChoice(UNADAPTED, picked)).toBe("keep");
    // 同一个文件在新目标上不再有可更新的版本：选过的「更新」作废，未适配的默认停用
    const nowUnadapted = { ...MIGRATE, migration: { kind: "unadapted" } as const };
    expect(effectiveChoice(nowUnadapted, new Map([["sodium.jar", "update"]]))).toBe("disable");
  });

  it("按结论分组：将更新、保持不变、未适配、无法识别、查询失败依次排，空组不列，组内沿用预检的次序", () => {
    expect(groupMods([FAILED, KEEP, MIGRATE, UNADAPTED, MIGRATE_DISABLED]).map((g) => [g.kind, g.items.map((i) => i.file_name)])).toEqual([
      ["migrate", ["sodium.jar", "lithium.jar.disabled"]],
      ["keep", ["modmenu.jar"]],
      ["unadapted", ["old.jar"]],
      ["lookup_failed", ["cf.jar"]],
    ]);
  });
});

describe("升级计划", () => {
  it("按默认去留：更新的进 migrations（带目标版本 id），未适配且启用的进 disable；目标取预检报的那一个", () => {
    expect(planFromChoices(preview(), new Map(), "生存 副本", null)).toEqual({
      id: "生存",
      target: { mc_version: "1.21.1", loader: "fabric", loader_version: "0.16.14" },
      migrations: [
        { file_name: "sodium.jar", mod_version_id: "sodium-new" },
        { file_name: "lithium.jar.disabled", mod_version_id: "lithium-new" },
      ],
      disable: ["old.jar"],
      cloneAs: "生存 副本",
      carryWorlds: null,
    });
  });

  it("玩家改过的去留照改：一个 Mod 只落进一边，migrations 与 disable 不相交；就地升级 cloneAs 为 null", () => {
    const choices = new Map<string, ModChoice>([
      ["sodium.jar", "disable"],
      ["lithium.jar.disabled", "keep"],
      ["modmenu.jar", "disable"],
      ["old.jar", "keep"],
    ]);
    const plan = planFromChoices(preview(), choices, null, null);
    expect(plan.migrations).toEqual([]);
    expect(plan.disable).toEqual(["sodium.jar", "modmenu.jar"]);
    expect(plan.cloneAs).toBeNull();
    const migrated = new Set(plan.migrations.map((m) => m.file_name));
    expect(plan.disable.filter((f) => migrated.has(f))).toEqual([]);
  });

  it("原版目标：加载器与加载器版本照预检写 null", () => {
    const plan = planFromChoices(preview({ target: { mc_version: "1.21.1", loader: null, loader_version: null, optifine: null }, mods: [] }), new Map(), null, null);
    expect(plan.target).toEqual({ mc_version: "1.21.1", loader: null, loader_version: null });
  });

  it("带着共用存档转隔离：勾选的存档原样进 carryWorlds，就地升级与在副本上升级都带", () => {
    const shared = preview({ isolated: false, mods: [], blockers: [{ kind: "not_isolated" }] });
    expect(planFromChoices(shared, new Map(), null, ["主世界"]).carryWorlds).toEqual(["主世界"]);
    expect(planFromChoices(shared, new Map(), "生存 副本", [])).toMatchObject({ cloneAs: "生存 副本", carryWorlds: [] });
  });
});

describe("拦截项", () => {
  const dependents: UpgradeBlockerDto = { kind: "has_dependents", dependents: ["生存 光影版"] };
  const notIsolated: UpgradeBlockerDto = { kind: "not_isolated" };
  const space: CloneBlockerDto = { kind: "insufficient_space", needed: 2 * 1024 ** 3, available: 1024 ** 3 };

  it("就地升级：照升级的拦截项原样列出，被依赖也拦；复制的拦截项不看", () => {
    const p = preview({ blockers: [dependents, notIsolated], clone: clonePreview({ blockers: [space] }) });
    expect(blockersFor(p, false, false)).toEqual([
      { source: "upgrade", blocker: dependents },
      { source: "upgrade", blocker: notIsolated },
    ]);
    expect(blockerReason(blockersFor(p, false, false)[0])).toBe("实例「生存 光影版」依赖此实例，无法升级");
  });

  it("在副本上升级：复制的拦截项排在前面，被依赖不算（依赖的是原实例），其余升级的照列", () => {
    const p = preview({ blockers: [dependents, notIsolated], clone: clonePreview({ blockers: [space] }) });
    expect(blockersFor(p, true, false)).toEqual([
      { source: "clone", blocker: space },
      { source: "upgrade", blocker: notIsolated },
    ]);
    expect(blockerReason(blockersFor(p, true, false)[0])).toMatch(/^磁盘空间不足：需要 /);
    expect(blockersFor(preview({ blockers: [dependents] }), true, false)).toEqual([]);
  });

  it("带着共用存档转隔离：不隔离不再拦着，就地升级与在副本上升级都是；别的拦截项照列", () => {
    const p = preview({ isolated: false, blockers: [dependents, notIsolated], clone: clonePreview({ blockers: [space] }) });
    expect(blockersFor(p, false, true)).toEqual([{ source: "upgrade", blocker: dependents }]);
    expect(blockersFor(p, true, true)).toEqual([{ source: "clone", blocker: space }]);
    expect(blockersFor(preview({ isolated: false, blockers: [notIsolated] }), true, true)).toEqual([]);
  });

  it("在副本上升级时两边都报未就绪：只留复制的那一条", () => {
    const p = preview({ blockers: [{ kind: "not_ready", reason: "版本文件缺失" }], clone: clonePreview({ blockers: [{ kind: "not_ready", reason: "版本文件缺失" }] }) });
    expect(blockersFor(p, true, false).map(blockerReason)).toEqual(["实例需要先修复：版本文件缺失"]);
    expect(blockersFor(p, false, false).map(blockerReason)).toEqual(["实例需要先修复：版本文件缺失"]);
  });
});

describe("目标", () => {
  it("降级按清单顺序比：目标排在当前之后才算；同一版本、更新的版本、不在清单里的都不算", () => {
    expect(isDowngrade(VERSIONS, "1.21.1", "1.20.1")).toBe(true);
    expect(isDowngrade(VERSIONS, "1.20.1", "1.21.1")).toBe(false);
    expect(isDowngrade(VERSIONS, "1.20.1", "24w14a")).toBe(false);
    expect(isDowngrade(VERSIONS, "1.20.1", "1.20.1")).toBe(false);
    expect(isDowngrade(VERSIONS, "1.20.1-custom", "1.7.10")).toBe(false);
    expect(isDowngrade(VERSIONS, null, "1.7.10")).toBe(false);
  });

  it("版本下拉：只列正式版，勾了快照再加快照；当前版本与已选的目标被筛掉时照样列出", () => {
    expect(listedVersions(VERSIONS, false, [null]).map((v) => v.id)).toEqual(["1.21.1", "1.20.1", "1.7.10"]);
    expect(listedVersions(VERSIONS, true, [null]).map((v) => v.id)).toEqual(["24w14a", "1.21.1", "1.20.1", "1.7.10"]);
    expect(listedVersions(VERSIONS, false, ["b1.7.3", "24w14a"]).map((v) => v.id)).toEqual(["24w14a", "1.21.1", "1.20.1", "1.7.10", "b1.7.3"]);
  });

  it("所选游戏版本不支持当前加载器时回到未选，不换成原版；原版与没选游戏版本时照旧", () => {
    expect(effectiveLoader(gameVersion("1.7.10", "release", ["forge"]), "fabric")).toBeNull();
    expect(effectiveLoader(gameVersion("1.7.10", "release", ["forge"]), "forge")).toBe("forge");
    expect(effectiveLoader(gameVersion("1.7.10", "release", ["forge"]), "vanilla")).toBe("vanilla");
    expect(effectiveLoader(undefined, "fabric")).toBe("fabric");
  });

  it("加载器版本：选过的只对当时的加载器与游戏版本有效，否则取推荐版（最新的稳定版）", () => {
    const available = [
      { version: "0.17.0-beta.1", stable: false },
      { version: "0.16.14", stable: true },
      { version: "0.16.10", stable: true },
    ];
    const pick = { loader: "fabric", mcVersion: "1.21.1", version: "0.16.10" } as const;
    expect(effectiveLoaderVersion("fabric", "1.21.1", pick, available)).toBe("0.16.10");
    expect(effectiveLoaderVersion("fabric", "1.20.1", pick, available)).toBe("0.16.14");
    expect(effectiveLoaderVersion("quilt", "1.21.1", pick, available)).toBe("0.16.14");
    expect(effectiveLoaderVersion("fabric", "1.21.1", null, undefined)).toBeNull();
    expect(effectiveLoaderVersion("vanilla", "1.21.1", null, available)).toBeNull();
  });

  it("目标拼法：三项都定下来才有；原版不带加载器版本", () => {
    expect(upgradeTarget("1.21.1", "fabric", "0.16.14")).toEqual({ mc_version: "1.21.1", loader: "fabric", loader_version: "0.16.14" });
    expect(upgradeTarget("1.21.1", "vanilla", null)).toEqual({ mc_version: "1.21.1", loader: null, loader_version: null });
    expect(upgradeTarget("1.21.1", "fabric", null)).toBeNull();
    expect(upgradeTarget(null, "fabric", "0.16.14")).toBeNull();
    expect(upgradeTarget("1.21.1", null, null)).toBeNull();
  });

  it("目标拼不出来的原因：没选游戏版本、没选加载器、加载器版本在读、读失败、没有适用的版本", () => {
    const ready = { status: "ready", data: [] } as const;
    expect(targetReason(null, "fabric", null, ready)).toBe("请选择游戏版本");
    expect(targetReason("1.21.1", null, null, ready)).toBe("请选择加载器");
    expect(targetReason("1.21.1", "fabric", null, { status: "loading" })).toBe("正在读取加载器版本");
    expect(targetReason("1.21.1", "fabric", null, { status: "error" })).toBe("无法读取加载器版本。请重试后再升级");
    expect(targetReason("1.21.1", "neoforge", null, ready)).toBe("暂无适用于 1.21.1 的 NeoForge 版本");
    expect(targetReason("1.21.1", "vanilla", null, { status: "loading" })).toBeUndefined();
    expect(targetReason("1.21.1", "fabric", "0.16.14", ready)).toBeUndefined();
  });
});

describe("主按钮的禁用原因", () => {
  const base = { lockReason: undefined, targetReason: undefined, preview: { status: "ready", data: preview() }, cloneFirst: true, nameError: null, carryWorlds: null } as const;

  it("实例被锁、目标没选完、预检中、预检失败、拦截项、副本名不合法依次挡住；都没有时能点", () => {
    const blocked = preview({ blockers: [{ kind: "same_as_current" }] });
    expect(upgradeSubmitReason({ ...base, lockReason: "游戏正在运行，结束后才能升级", targetReason: "请选择游戏版本", nameError: "请输入实例名称" })).toBe("游戏正在运行，结束后才能升级");
    expect(upgradeSubmitReason({ ...base, targetReason: "请选择游戏版本", preview: { status: "loading" } })).toBe("请选择游戏版本");
    expect(upgradeSubmitReason({ ...base, preview: { status: "loading" } })).toBe("正在检查升级");
    expect(upgradeSubmitReason({ ...base, preview: { status: "error" } })).toBe("升级检查失败。请重试后再升级");
    expect(upgradeSubmitReason({ ...base, preview: { status: "ready", data: blocked }, nameError: "请输入实例名称" })).toBe("目标与当前版本相同");
    expect(upgradeSubmitReason({ ...base, nameError: "已存在同名实例，请使用其他名称" })).toBe("已存在同名实例，请使用其他名称");
    expect(upgradeSubmitReason(base)).toBeUndefined();
  });

  it("就地升级不看副本名；被依赖只在就地升级时挡住", () => {
    const depended = preview({ blockers: [{ kind: "has_dependents", dependents: ["生存 光影版"] }] });
    expect(upgradeSubmitReason({ ...base, cloneFirst: false, nameError: "请输入实例名称" })).toBeUndefined();
    expect(upgradeSubmitReason({ ...base, cloneFirst: false, preview: { status: "ready", data: depended } })).toBe("实例「生存 光影版」依赖此实例，无法升级");
    expect(upgradeSubmitReason({ ...base, preview: { status: "ready", data: depended } })).toBeUndefined();
  });

  it("不隔离、带着共用存档转隔离：不隔离不挡；存档列表读失败、还在读时挡住，先于副本名", () => {
    const shared = { status: "ready", data: preview({ isolated: false, mods: [], blockers: [{ kind: "not_isolated" }] }) } as const;
    expect(upgradeSubmitReason({ ...base, preview: shared })).toBe("此实例未启用版本隔离，Mod 与存档和其他实例共用，无法单独升级");
    expect(upgradeSubmitReason({ ...base, preview: shared, carryWorlds: "ready" })).toBeUndefined();
    expect(upgradeSubmitReason({ ...base, preview: shared, cloneFirst: false, carryWorlds: "ready" })).toBeUndefined();
    expect(upgradeSubmitReason({ ...base, preview: shared, carryWorlds: "error", nameError: "请输入实例名称" })).toBe("无法读取存档列表。请重试后再升级");
    expect(upgradeSubmitReason({ ...base, preview: shared, carryWorlds: "loading", nameError: "请输入实例名称" })).toBe("正在读取存档列表");
  });
});
