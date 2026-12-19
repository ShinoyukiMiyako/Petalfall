import { describe, expect, it } from "vitest";
import type { DependencyRepairPlan, ModDependencyNode, ModDependencyReport } from "../../state/queries/instance";
import type { PlannedItem } from "../../ipc/mods";
import { dependentsOf, depsView, hasDepsFindings, modRelations, repairSummary } from "./deps-model";
import type { ModRow } from "./model";

function row(fileName: string, name: string, over: Partial<ModRow> = {}): ModRow {
  return {
    fileName,
    enabled: !fileName.endsWith(".disabled"),
    name,
    version: "1.0",
    author: null,
    summary: null,
    iconUrl: null,
    seed: name,
    platform: null,
    projectId: null,
    versionId: null,
    dependencyOf: null,
    dependencyOfProject: null,
    update: null,
    size: 1000,
    modId: name.toLowerCase(),
    addedAt: 0,
    hold: null,
    pack: null,
    ...over,
  };
}

function node(fileName: string, over: Partial<ModDependencyNode> = {}): ModDependencyNode {
  return {
    file_name: fileName,
    enabled: !fileName.endsWith(".disabled"),
    mod_id: fileName.replace(/\.jar(\.disabled)?$/, ""),
    requires: [],
    required_by: [],
    dependency_of: null,
    ...over,
  };
}

const report = (over: Partial<ModDependencyReport> = {}): ModDependencyReport => ({ nodes: [], issues: [], orphans: [], ...over });

function planned(title: string | null, fileName: string, size: number | null): PlannedItem {
  return {
    version: {
      version_id: `${fileName}-v`,
      project_id: `${fileName}-p`,
      platform: "modrinth",
      name: fileName,
      version_number: "1.0",
      release_channel: "release",
      game_versions: [],
      loaders: [],
      file_name: fileName,
      file_size: size,
      sha1: null,
      download_url: null,
      date_published: "",
      dependencies: [],
    },
    title,
    icon_url: null,
    required_by: "iris-p",
    already_satisfied: false,
  };
}

const ROWS = [row("iris.jar", "Iris"), row("sodium.jar.disabled", "Sodium"), row("cloth.jar", "Cloth Config", { size: 2500 }), row("lib.jar", "Lib", { size: 500 })];

describe("depsView", () => {
  it("缺前置：要求方对成显示名；停用的提供方对成列表行，体检与列表启停态不一致时按启用态对齐", () => {
    const view = depsView(
      report({
        issues: [
          { kind: "missing", id: "sodium", required_by: ["iris.jar"], disabled_providers: ["sodium.jar"] },
          { kind: "missing", id: "trinkets", required_by: ["iris.jar", "gone.jar"], disabled_providers: [] },
        ],
      }),
      ROWS,
    );
    expect(view.missing).toEqual([
      { id: "sodium", requiredBy: ["Iris"], disabledProviders: [ROWS[1]], enable: ROWS[1] },
      // 两次读取之间被挪走的要求方对不上列表行：显示名退回文件名去掉扩展名
      { id: "trinkets", requiredBy: ["Iris", "gone"], disabledProviders: [], enable: null },
    ]);
    expect(view.repairable).toBe(true);
    expect(hasDepsFindings(view)).toBe(true);
  });

  it("几份停用的文件都能提供缺的 id：「启用」只挑一份，顶层就是这个 id 的优先，同档取版本较新的", () => {
    const rows = [
      row("iris.jar", "Iris"),
      row("sodium-0.5.3.jar.disabled", "Sodium", { modId: "sodium", version: "0.5.3", addedAt: 2 }),
      row("sodium-0.5.10.jar.disabled", "Sodium", { modId: "sodium", version: "0.5.10", addedAt: 1 }),
      row("create.jar.disabled", "Create", { modId: "create", version: "6.0.4" }),
      row("flywheel.jar.disabled", "Flywheel", { modId: "Flywheel", version: "1.0.0" }),
    ];
    const view = depsView(
      report({
        issues: [
          { kind: "missing", id: "flywheel", required_by: ["iris.jar"], disabled_providers: ["create.jar.disabled", "flywheel.jar.disabled"] },
          { kind: "missing", id: "sodium", required_by: ["iris.jar"], disabled_providers: ["sodium-0.5.3.jar.disabled", "sodium-0.5.10.jar.disabled"] },
        ],
      }),
      rows,
    );
    // 两份 Sodium 一起启用就成了重复 Mod；内嵌 Flywheel 的 Create 不跟单独的 Flywheel 抢
    expect(view.missing.map((m) => [m.id, m.disabledProviders.length, m.enable])).toEqual([
      ["flywheel", 2, rows[4]],
      ["sodium", 2, rows[2]],
    ]);

    // 只有外层 Mod 内嵌提供时启用它
    const nested = depsView(report({ issues: [{ kind: "missing", id: "flywheel", required_by: ["iris.jar"], disabled_providers: ["create.jar.disabled"] }] }), rows);
    expect(nested.missing[0].enable).toBe(rows[3]);
  });

  it("缺的前置都只是停用了：没有可安装的，不给补装", () => {
    const view = depsView(report({ issues: [{ kind: "missing", id: "sodium", required_by: ["iris.jar"], disabled_providers: ["sodium.jar.disabled"] }] }), ROWS);
    expect(view.repairable).toBe(false);
  });

  it("版本不符与重复：版本不符对成显示名并带约束原文，重复保留磁盘文件名", () => {
    const view = depsView(
      report({
        issues: [
          { kind: "version_unsatisfied", id: "cloth-config", version: ">=12.0", found: "11.1.0", provider: "cloth.jar", required_by: "iris.jar" },
          { kind: "duplicate", id: "lib", files: ["lib.jar", "lib-old.jar"] },
        ],
      }),
      ROWS,
    );
    expect(view.versions).toEqual([
      {
        key: ["iris.jar", "cloth-config", ">=12.0", "11.1.0", "cloth.jar"].join("\0"),
        id: "cloth-config",
        constraint: ">=12.0",
        found: "11.1.0",
        provider: "Cloth Config",
        requiredBy: "Iris",
      },
    ]);
    expect(view.duplicates).toEqual([{ id: "lib", files: ["lib.jar", "lib-old.jar"] }]);
    expect(view.missing).toEqual([]);
    expect(view.repairable).toBe(false);
    expect(hasDepsFindings(view)).toBe(true);
  });

  it("显示名相同的两份文件各报同一前置版本不符：各自有互不相同的 key", () => {
    const rows = [row("iris-1.6.jar", "Iris"), row("iris-1.7.jar", "Iris"), row("sodium.jar", "Sodium")];
    const view = depsView(
      report({
        issues: [
          { kind: "version_unsatisfied", id: "sodium", version: ">=0.5.5", found: "0.5.3", provider: "sodium.jar", required_by: "iris-1.6.jar" },
          { kind: "version_unsatisfied", id: "sodium", version: ">=0.5.8", found: "0.5.3", provider: "sodium.jar", required_by: "iris-1.7.jar" },
        ],
      }),
      rows,
    );
    expect(view.versions.map((v) => v.requiredBy)).toEqual(["Iris", "Iris"]);
    expect(new Set(view.versions.map((v) => v.key)).size).toBe(2);
  });

  it("孤儿前置：对成列表行并合计大小；对不上列表行的不列，不按体检里的旧名字去移除", () => {
    const view = depsView(report({ orphans: ["cloth.jar", "lib.jar", "gone.jar"] }), ROWS);
    expect(view.orphans).toEqual([ROWS[2], ROWS[3]]);
    expect(view.orphanBytes).toBe(3000);
    expect(hasDepsFindings(view)).toBe(true);
  });

  it("没有问题也没有孤儿：不出现依赖检查卡", () => {
    const view = depsView(report({ nodes: [node("iris.jar")] }), ROWS);
    expect(hasDepsFindings(view)).toBe(false);
  });
});

describe("dependentsOf", () => {
  const deps = report({
    nodes: [
      node("iris.jar", { requires: ["sodium.jar.disabled"] }),
      node("sodium.jar.disabled", { required_by: ["iris.jar", "cloth.jar"] }),
      node("cloth.jar", { requires: ["sodium.jar.disabled"] }),
      node("lib.jar"),
    ],
  });

  it("按体检的 required_by 列出以它为前置的 Mod", () => {
    expect(dependentsOf(deps, ROWS, [ROWS[1]])).toEqual(["Iris", "Cloth Config"]);
    expect(dependentsOf(deps, ROWS, [ROWS[3]])).toEqual([]);
  });

  it("批量移除时一起选中的不算，名字去重", () => {
    expect(dependentsOf(deps, ROWS, [ROWS[1], ROWS[2]])).toEqual(["Iris"]);
  });

  it("体检里没有某个选中的文件：返回 null，由调用方沿用卷宗口径", () => {
    expect(dependentsOf(deps, [...ROWS, row("new.jar", "New")], [row("new.jar", "New")])).toBeNull();
  });
});

describe("modRelations", () => {
  const deps = report({
    nodes: [
      node("iris.jar", { requires: ["sodium.jar.disabled"] }),
      node("sodium.jar.disabled", { required_by: ["iris.jar"] }),
      node("cloth.jar"),
      node("lib.jar"),
    ],
    issues: [
      { kind: "missing", id: "sodium", required_by: ["iris.jar"], disabled_providers: ["sodium.jar.disabled"] },
      { kind: "missing", id: "trinkets", required_by: ["iris.jar"], disabled_providers: [] },
      { kind: "missing", id: "other", required_by: ["cloth.jar"], disabled_providers: [] },
    ],
  });

  it("前置带启停态；缺的只列没有任何文件提供的 id，停用的提供方已在前置里", () => {
    expect(modRelations(deps, ROWS, ROWS[0])).toEqual({
      requires: [{ fileName: "sodium.jar.disabled", name: "Sodium", enabled: false }],
      requiredBy: [],
      missing: ["trinkets"],
    });
  });

  it("被依赖的一方：右栏列出要求方", () => {
    expect(modRelations(deps, ROWS, ROWS[1])).toEqual({ requires: [], requiredBy: [{ fileName: "iris.jar", name: "Iris", enabled: true }], missing: [] });
  });

  it("体检里还没有这个文件：null", () => {
    expect(modRelations(deps, ROWS, row("new.jar", "New"))).toBeNull();
  });
});

describe("repairSummary", () => {
  const plan = (over: Partial<DependencyRepairPlan>): DependencyRepairPlan => ({ targets: [], items: [], skipped: [], unresolved: [], ...over });
  const target = { platform: "modrinth" as const, project_id: "iris-p", version_id: "iris-v", file_name: "iris.jar", title: "Iris", download_bytes: 300 };

  it("前置名单取标题，没有标题取文件名去掉扩展名；下载量按去重后的前置合计", () => {
    const summary = repairSummary(plan({ targets: [target, { ...target, project_id: "b" }], items: [planned("Sodium", "sodium-0.5.jar", 100), planned(null, "cloth-config-11.jar", 200)] }));
    expect(summary).toEqual({ targets: 2, prerequisites: ["Sodium", "cloth-config-11"], downloadBytes: 300, unresolved: [] });
  });

  it("有一项平台没给大小：下载量未知", () => {
    expect(repairSummary(plan({ targets: [target], items: [planned("A", "a.jar", 100), planned("B", "b.jar", null)] })).downloadBytes).toBeNull();
  });

  it("无法自动安装的 id 按出现顺序去重", () => {
    const summary = repairSummary(
      plan({
        unresolved: [
          { id: "trinkets", required_by: ["iris.jar"], reason: "local_dependent" },
          { id: "cardinal", required_by: ["a.jar"], reason: "not_declared" },
          { id: "trinkets", required_by: ["b.jar"], reason: "version_gone" },
        ],
      }),
    );
    expect(summary).toEqual({ targets: 0, prerequisites: [], downloadBytes: 0, unresolved: ["trinkets", "cardinal"] });
  });
});
