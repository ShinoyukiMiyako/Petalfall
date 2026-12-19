import { describe, expect, it } from "vitest";
import type { WorldDto } from "../../state/queries/instance";
import { match, modVersion, summary } from "./fixtures";
import type { InstalledCopy } from "../../state/queries/discover";
import { dataPackLabel, defaultPick, defaultWorlds, effectiveSelection, primaryLabel, sortTargets, sumPlans, targetVerdict, type TargetRow, type WorldPlan } from "./verdict";

function world(dir: string, lastPlayed: number | null): WorldDto {
  return { dir_name: dir, level_status: "ok", level_error: null, name: dir, mode: null, last_played: lastPlayed, game_version: null, size_bytes: 0, modified_at: null };
}

describe("单个目标的判定", () => {
  it("兼容：可勾选，装矩阵给的最佳版本", () => {
    const v = targetVerdict({ instance: summary("生存"), match: match("生存"), resourceType: "mod", bridging: false });
    expect([v.kind, v.selectable, v.reason, v.version?.version_id]).toEqual(["compatible", true, null, "v2"]);
  });

  it("可能可行与不兼容带后端原因；不兼容不可勾选且没有版本", () => {
    const maybe = targetVerdict({ instance: summary("a"), match: match("a", { state: "maybe", compatibility: { kind: "unknown", reason: "平台没标注加载器" } }), resourceType: "mod", bridging: false });
    expect([maybe.kind, maybe.selectable, maybe.reason]).toEqual(["maybe", true, "平台没标注加载器"]);
    const bad = targetVerdict({ instance: summary("b"), match: match("b", { state: "incompatible", compatibility: { kind: "mismatch", reason: "需要 Forge" }, best_version: null }), resourceType: "mod", bridging: false });
    expect([bad.kind, bad.selectable, bad.reason, bad.version]).toEqual(["incompatible", false, "需要 Forge", null]);
  });

  it("已装且矩阵给出另一个更合适的版本：可更新，原因写出新旧版本号", () => {
    const v = targetVerdict({
      instance: summary("a"),
      match: match("a", { state: "installed", installed: { file_name: "x.jar", version_id: "v1", version_number: "1.0.0", world: null }, best_version: modVersion("v2", { version_number: "1.1.0" }) }),
      resourceType: "mod",
      bridging: false,
    });
    expect([v.kind, v.selectable, v.reason, v.version?.version_id]).toEqual(["updatable", true, "已安装 1.0.0，将更换为 1.1.0", "v2"]);
  });

  it("已装的就是最佳版本、或最佳版本不匹配：已安装，不可勾选", () => {
    const same = targetVerdict({ instance: summary("a"), match: match("a", { state: "installed", installed: { file_name: "x.jar", version_id: "v2", version_number: null, world: null } }), resourceType: "mod", bridging: false });
    expect([same.kind, same.selectable]).toEqual(["installed", false]);
    const mismatch = targetVerdict({
      instance: summary("a"),
      match: match("a", { state: "installed", compatibility: { kind: "mismatch", reason: "x" }, installed: { file_name: "x.jar", version_id: "v1", version_number: null, world: null } }),
      resourceType: "mod",
      bridging: false,
    });
    expect(mismatch.kind).toBe("installed");
  });

  it("实例正在安装、已损坏、矩阵还没覆盖到：不可用，原因各不相同", () => {
    const m = match("a");
    expect(targetVerdict({ instance: summary("a", { status: "installing" }), match: m, resourceType: "mod", bridging: false }).reason).toBe("实例正在安装");
    expect(targetVerdict({ instance: summary("a", { status: "broken" }), match: m, resourceType: "mod", bridging: false }).reason).toBe("实例已损坏，请先修复");
    const judging = targetVerdict({ instance: summary("a"), match: null, resourceType: "mod", bridging: false });
    expect([judging.kind, judging.selectable, judging.reason]).toEqual(["unavailable", false, "正在判断能否安装…"]);
  });

  describe("损坏实例：只有补全修得好的才叫人先修复", () => {
    const LOST = "缺少版本 JSON，且未记录原先安装的内容";
    const marker = (kind: "install" | "repair" | "modpack" | "unknown") => ({ kind, outcome: "failed" as const, startedAt: null, spec: null, error: null });
    const broken = (overrides: Parameters<typeof summary>[1]) => summary("旧电脑拷来的", { status: "broken", brokenReason: "缺少版本 JSON", mcVersion: null, ...overrides });
    const judge = (instance: ReturnType<typeof summary>) => targetVerdict({ instance, match: match("旧电脑拷来的"), resourceType: "mod", bridging: false });

    it("修得好的（没有标记、上次安装或补全没做完）仍是「实例已损坏，请先修复」", () => {
      for (const incomplete of [null, marker("install"), marker("repair"), marker("unknown")]) {
        const v = judge(broken({ incomplete }));
        expect([v.kind, v.selectable, v.reason, v.version]).toEqual(["unavailable", false, "实例已损坏，请先修复", null]);
      }
    });

    it("补全修不好的不叫人先修复，原样写出后端给的原因，连同后面那句提示", () => {
      const lost = judge(broken({ unrepairableReason: LOST }));
      expect([lost.kind, lost.selectable, lost.reason, lost.version]).toEqual(["unavailable", false, `实例已损坏：${LOST}`, null]);
      expect(lost.reason).not.toContain("修复");
      const file = `1.${20 + Math.floor(Math.random() * 10)}.1.json`;
      const hinted = `${LOST}。目录里有一份叫 ${file} 的版本文件`;
      expect(judge(broken({ incomplete: marker("unknown"), unrepairableReason: hinted })).reason).toBe(`实例已损坏：${hinted}`);
      // 修不好的哪怕是当前实例也不会被默认勾上
      const rows = [{ instance: broken({ unrepairableReason: LOST }), verdict: lost }];
      expect(defaultPick(rows, null, "旧电脑拷来的")).toEqual([]);
      expect(effectiveSelection(rows, new Set(["旧电脑拷来的"]))).toEqual([]);
    });

    it("整合包没导入完的指向重新导入，不论后端报没报原因", () => {
      const packReason = "整合包未导入完成，缺失的 Mod 与配置无法补全。请删除此实例后重新导入";
      for (const unrepairableReason of [null, packReason]) {
        const v = judge(broken({ brokenReason: "整合包导入未完成，请删除此实例后重新导入", incomplete: marker("modpack"), unrepairableReason }));
        expect([v.kind, v.selectable, v.reason]).toEqual(["unavailable", false, "整合包导入未完成，请删除后重新导入"]);
      }
    });
  });

  it("实例正在移到别的游戏目录：不论矩阵怎么判、装哪一类资源都不可用，不带版本，也不会被默认勾上", () => {
    const moving = summary("生存", { activity: "moving" });
    for (const resourceType of ["mod", "resource_pack"] as const) {
      const v = targetVerdict({ instance: moving, match: match("生存"), resourceType, bridging: false });
      expect([v.kind, v.selectable, v.reason, v.version]).toEqual(["unavailable", false, "正在移动到其他游戏目录", null]);
    }
    // 矩阵还没覆盖到时也直接说在移动，不写「正在判断」
    expect(targetVerdict({ instance: moving, match: null, resourceType: "mod", bridging: false }).reason).toBe("正在移动到其他游戏目录");
    // 数据包、光影不必等存档与 Iris 的结果
    expect(targetVerdict({ instance: moving, match: match("生存"), resourceType: "data_pack", bridging: false, worlds: { status: "ready", worlds: [world("w", 1)] } }).reason).toBe("正在移动到其他游戏目录");
    expect(targetVerdict({ instance: moving, match: match("生存"), resourceType: "shader", bridging: false, shaderLoader: true }).kind).toBe("unavailable");
    const rows = [{ instance: moving, verdict: targetVerdict({ instance: moving, match: match("生存"), resourceType: "mod", bridging: false }) }];
    expect(defaultPick(rows, null, "生存")).toEqual([]);
    expect(effectiveSelection(rows, new Set(["生存"]))).toEqual([]);
    // 别的活动（运行、改动、备份）照常按矩阵判定
    for (const activity of ["running", "modifying", "backing_up"] as const) {
      expect(targetVerdict({ instance: summary("生存", { activity }), match: match("生存"), resourceType: "mod", bridging: false }).kind).toBe("compatible");
    }
  });

  it("实例正在复制：与移动一样不论矩阵与资源类型都不可用，写「正在复制」，不会被默认勾上", () => {
    const cloning = summary("生存", { activity: "cloning" });
    for (const resourceType of ["mod", "resource_pack"] as const) {
      const v = targetVerdict({ instance: cloning, match: match("生存"), resourceType, bridging: false });
      expect([v.kind, v.selectable, v.reason, v.version]).toEqual(["unavailable", false, "正在复制", null]);
    }
    expect(targetVerdict({ instance: cloning, match: null, resourceType: "mod", bridging: false }).reason).toBe("正在复制");
    expect(targetVerdict({ instance: cloning, match: match("生存"), resourceType: "data_pack", bridging: false, worlds: { status: "loading" } }).reason).toBe("正在复制");
    expect(targetVerdict({ instance: cloning, match: match("生存"), resourceType: "shader", bridging: false, shaderLoader: false }).reason).toBe("正在复制");
    const rows = [{ instance: cloning, verdict: targetVerdict({ instance: cloning, match: match("生存"), resourceType: "mod", bridging: false }) }];
    expect(defaultPick(rows, null, "生存")).toEqual([]);
    expect(effectiveSelection(rows, new Set(["生存"]))).toEqual([]);
  });

  it("实例正在升级游戏版本：实例摘要已是安装中，按「实例正在安装」判不可用", () => {
    const v = targetVerdict({ instance: summary("生存", { status: "installing", activity: "upgrading" }), match: match("生存"), resourceType: "mod", bridging: false });
    expect([v.kind, v.selectable, v.reason, v.version]).toEqual(["unavailable", false, "实例正在安装", null]);
  });

  it("数据包：存档读取中、读不出、没有存档都不可用；有存档才按矩阵判定", () => {
    const base = { instance: summary("a"), match: match("a", { world_copies: [] }), resourceType: "data_pack" as const, bridging: false, running: false };
    expect(targetVerdict({ ...base, worlds: { status: "loading" } }).reason).toBe("正在读取存档…");
    expect(targetVerdict({ ...base, worlds: { status: "error", message: "拒绝访问" } }).reason).toBe("无法读取存档：拒绝访问");
    expect(targetVerdict({ ...base, worlds: { status: "ready", worlds: [] } }).reason).toBe("暂无存档，请先在游戏中创建世界");
    expect(targetVerdict({ ...base, worlds: { status: "ready", worlds: [world("w", 1)] } }).kind).toBe("compatible");
    expect(() => targetVerdict(base)).toThrow(/存档/);
  });

  describe("数据包逐个存档判断", () => {
    const worlds = { status: "ready" as const, worlds: [{ ...world("Alpha", 9), name: "阿尔法" }, { ...world("Beta", 1), name: null }, world("Gamma", 5)] };
    const copy = (dir: string, versionId: "dp-1" | "dp-2"): InstalledCopy => ({ file_name: `${versionId}.zip`, version_id: versionId, version_number: versionId === "dp-1" ? "1.0" : "2.0", world: dir });
    const judge = (copies: InstalledCopy[], running = false, compatibility: "match" | "unknown" | "mismatch" = "match") =>
      targetVerdict({
        instance: summary("a"),
        match: match("a", {
          state: copies.length > 0 ? "installed" : compatibility === "unknown" ? "maybe" : "compatible",
          compatibility: compatibility === "match" ? { kind: "match" } : { kind: compatibility, reason: "平台没标注游戏版本" },
          best_version: compatibility === "mismatch" ? null : modVersion("dp-2", { version_number: "2.0" }),
          installed: copies.length === 0 ? null : copies[0],
          world_copies: copies,
        }),
        resourceType: "data_pack",
        bridging: false,
        running,
        worlds,
      });
    const kinds = (v: ReturnType<typeof judge>) => (v.worlds === null ? null : v.worlds.map((p) => p.kind));

    it("哪个存档都没装：兼容，每个存档都能装", () => {
      const v = judge([]);
      expect([v.kind, v.selectable, v.reason, v.version?.version_id, kinds(v)]).toEqual(["compatible", true, null, "dp-2", ["install", "install", "install"]]);
    });

    it("一个存档装着这一版：别的存档仍能装，原因写出装在哪个存档，没有名字时写目录名", () => {
      const named = judge([copy("Alpha", "dp-2")]);
      expect([named.kind, named.selectable, named.reason, kinds(named)]).toEqual(["compatible", true, "已安装到存档「阿尔法」", ["current", "install", "install"]]);
      expect(judge([copy("Beta", "dp-2")]).reason).toBe("已安装到存档「Beta」");
      // 矩阵里有、存档列表里已经没有的存档不算
      expect([judge([copy("Gone", "dp-2")]).reason, kinds(judge([copy("Gone", "dp-2")]))]).toEqual([null, ["install", "install", "install"]]);
    });

    it("装着旧版本的存档可更新；每个存档都装着这一版时已安装，写出存档个数", () => {
      const up = judge([copy("Alpha", "dp-1"), copy("Beta", "dp-1"), copy("Gamma", "dp-2")]);
      expect([up.kind, up.selectable, up.reason, kinds(up)]).toEqual(["updatable", true, "已安装 1.0，将更换为 2.0", ["update", "update", "current"]]);
      const all = judge([copy("Alpha", "dp-2"), copy("Beta", "dp-2"), copy("Gamma", "dp-2")]);
      expect([all.kind, all.selectable, all.reason, all.worlds]).toEqual(["installed", false, "已安装到 3 个存档", null]);
    });

    it("游戏运行中：装着旧版本的存档不能更新，没装的存档照常能装；没有能装的存档时不可用", () => {
      const partly = judge([copy("Alpha", "dp-1")], true);
      expect([partly.kind, partly.reason, kinds(partly)]).toEqual(["compatible", "已安装到存档「阿尔法」", ["held", "install", "install"]]);
      const held = judge([copy("Alpha", "dp-1"), copy("Beta", "dp-1"), copy("Gamma", "dp-2")], true);
      expect([held.kind, held.selectable, held.reason]).toEqual(["unavailable", false, "游戏正在运行，退出后才能更新"]);
    });

    it("拿不准时可能可行并写后端原因；平台上没有适合的版本时哪个存档都不能装", () => {
      const maybe = judge([], false, "unknown");
      expect([maybe.kind, maybe.reason, kinds(maybe)]).toEqual(["maybe", "平台没标注游戏版本", ["install", "install", "install"]]);
      const none = judge([copy("Alpha", "dp-1")], false, "mismatch");
      expect([none.kind, none.selectable, none.reason]).toEqual(["installed", false, "已安装到存档「阿尔法」"]);
    });

    it("矩阵没给各存档的情况时直接报错", () => {
      expect(() => targetVerdict({ instance: summary("a"), match: match("a"), resourceType: "data_pack", bridging: false, running: false, worlds })).toThrow(/各存档/);
    });
  });

  it("资源包已安装不写原因", () => {
    const rp = targetVerdict({
      instance: summary("a"),
      match: match("a", { state: "installed", best_version: modVersion("rp-1"), installed: { file_name: "r.zip", version_id: "rp-1", version_number: null, world: null } }),
      resourceType: "resource_pack",
      bridging: false,
    });
    expect([rp.kind, rp.reason]).toEqual(["installed", null]);
  });

  it("游戏运行中：资源包、光影不能更新并写明原因，首次安装照常；Mod 的更新不受影响", () => {
    const outdated = match("a", { state: "installed", best_version: modVersion("v2"), installed: { file_name: "x.zip", version_id: "v1", version_number: "1.0", world: null } });
    const judge = (resourceType: "mod" | "resource_pack" | "shader", running: boolean, found = outdated) =>
      targetVerdict({ instance: summary("a"), match: found, resourceType, bridging: false, running, shaderLoader: true });
    for (const type of ["resource_pack", "shader"] as const) {
      expect([judge(type, true).kind, judge(type, true).reason]).toEqual(["unavailable", "游戏正在运行，退出后才能更新"]);
      expect(judge(type, false).kind).toBe("updatable");
      expect(judge(type, true, match("a")).kind).toBe("compatible");
    }
    expect(judge("mod", true).kind).toBe("updatable");
  });

  it("光影：没有 Iris、Oculus 或 OptiFine 时兼容降为可能可行；有加载器或不兼容时不改", () => {
    const base = { instance: summary("a"), resourceType: "shader" as const, bridging: false };
    const down = targetVerdict({ ...base, match: match("a"), shaderLoader: false });
    expect([down.kind, down.selectable, down.reason]).toEqual(["maybe", true, "需要先安装 Iris、Oculus 或 OptiFine 才能加载光影"]);
    expect(targetVerdict({ ...base, match: match("a"), shaderLoader: true }).kind).toBe("compatible");
    expect(targetVerdict({ ...base, match: match("a"), shaderLoader: null }).kind).toBe("compatible");
    const bad = targetVerdict({ ...base, match: match("a", { state: "incompatible", compatibility: { kind: "mismatch", reason: "版本不对" }, best_version: null }), shaderLoader: false });
    expect([bad.kind, bad.reason]).toEqual(["incompatible", "版本不对"]);
  });

  describe("经 Sinytra Connector 安装 Fabric 构建", () => {
    const forge = summary("机械动力", { loader: "forge", mcVersion: "1.20.1" });
    const fabric = modVersion("fabric-12", { version_number: "1.2.0", game_versions: ["1.20.1"], loaders: ["fabric"] });
    const native = (connectorInstalled: boolean) =>
      match("机械动力", {
        mc_version: "1.20.1",
        loaders: ["forge"],
        state: "incompatible",
        compatibility: { kind: "mismatch", reason: "需要 Fabric，该实例安装的是 Forge" },
        best_version: null,
        bridge: { version: fabric, connector_installed: connectorInstalled },
      });
    const installedAs = (versionId: string, connectorInstalled: boolean) =>
      match("机械动力", {
        state: "installed",
        best_version: null,
        installed: { file_name: "x.jar", version_id: versionId, version_number: "1.0.0", world: null },
        bridge: { version: fabric, connector_installed: connectorInstalled },
      });

    it("不勾时按原生判不兼容；勾上后判为可能可行，装矩阵给的 Fabric 构建", () => {
      const off = targetVerdict({ instance: forge, match: native(false), resourceType: "mod", bridging: false });
      expect([off.kind, off.selectable, off.reason, off.version, off.bridged]).toEqual(["incompatible", false, "需要 Fabric，该实例安装的是 Forge", null, false]);
      const on = targetVerdict({ instance: forge, match: native(false), resourceType: "mod", bridging: true });
      expect([on.kind, on.selectable, on.reason, on.version?.version_id, on.bridged]).toEqual(["maybe", true, "经 Sinytra Connector 运行，可能无法正常工作", "fabric-12", true]);
    });

    it("实例里已启用 Connector：不勾也按桥接判为可能可行", () => {
      const v = targetVerdict({ instance: forge, match: native(true), resourceType: "mod", bridging: false });
      expect([v.kind, v.selectable, v.reason, v.version?.version_id, v.bridged]).toEqual(["maybe", true, "经 Sinytra Connector 运行，可能无法正常工作", "fabric-12", true]);
    });

    it("已装经桥接跑的旧版、实例里有 Connector：可更新到矩阵给的 Fabric 构建；已是这一版或没有 Connector 时仍是已安装", () => {
      const up = targetVerdict({ instance: forge, match: installedAs("fabric-10", true), resourceType: "mod", bridging: false });
      expect([up.kind, up.selectable, up.reason, up.version?.version_id, up.bridged]).toEqual(["updatable", true, "已安装 1.0.0，将更换为 1.2.0", "fabric-12", true]);
      const same = targetVerdict({ instance: forge, match: installedAs("fabric-12", true), resourceType: "mod", bridging: true });
      expect([same.kind, same.selectable, same.bridged]).toEqual(["installed", false, false]);
      const noConnector = targetVerdict({ instance: forge, match: installedAs("fabric-10", false), resourceType: "mod", bridging: true });
      expect([noConnector.kind, noConnector.selectable, noConnector.bridged]).toEqual(["installed", false, false]);
    });

    it("实例本身不可用时勾上也不可用；不是 Mod 的资源不看桥接", () => {
      const moving = targetVerdict({ instance: summary("机械动力", { loader: "forge", activity: "moving" }), match: native(true), resourceType: "mod", bridging: true });
      expect([moving.kind, moving.reason, moving.bridged]).toEqual(["unavailable", "正在移动到其他游戏目录", false]);
      const pack = targetVerdict({ instance: forge, match: native(true), resourceType: "resource_pack", bridging: true });
      expect([pack.kind, pack.selectable, pack.version, pack.bridged]).toEqual(["incompatible", false, null, false]);
    });
  });

  it("后端契约被破坏时直接报错：判为可装却没有版本、判为不兼容却没有原因", () => {
    expect(() => targetVerdict({ instance: summary("a"), match: match("a", { best_version: null }), resourceType: "mod", bridging: false })).toThrow(/a/);
    expect(() => targetVerdict({ instance: summary("a"), match: match("a", { state: "incompatible", compatibility: { kind: "match" } }), resourceType: "mod", bridging: false })).toThrow(/原因/);
  });
});

function row(id: string, kind: TargetRow["verdict"]["kind"], lastPlayedAt: number | null = null): TargetRow {
  const selectable = kind === "compatible" || kind === "updatable" || kind === "maybe";
  return { instance: summary(id, { lastPlayedAt }), verdict: { instanceId: id, kind, selectable, reason: null, version: selectable ? modVersion("v") : null, bridged: false, worlds: null } };
}

describe("目标列表", () => {
  it("按判定分组排序，组内最近游玩在前，没玩过的按名称排在后面", () => {
    const sorted = sortTargets([row("乙", "installed"), row("甲", "compatible"), row("丙", "compatible", 500), row("丁", "maybe"), row("戊", "compatible", 900), row("己", "incompatible")]);
    expect(sorted.map((r) => r.instance.id)).toEqual(["戊", "丙", "甲", "丁", "乙", "己"]);
  });

  it("默认勾选：适配实例优先于当前实例，只在兼容或可更新时勾上", () => {
    const rows = [row("生存", "compatible"), row("创造", "updatable"), row("测试", "maybe")];
    expect(defaultPick(rows, "创造", "生存")).toEqual(["创造"]);
    expect(defaultPick(rows, null, "生存")).toEqual(["生存"]);
    expect(defaultPick(rows, "测试", "生存")).toEqual([]);
    expect(defaultPick(rows, null, null)).toEqual([]);
    expect(defaultPick(rows, "不存在", "生存")).toEqual([]);
  });

  it("已勾选但变得不可勾选的自动去掉", () => {
    const rows = [row("a", "compatible"), row("b", "installed"), row("c", "maybe")];
    expect(effectiveSelection(rows, new Set(["a", "b", "c", "gone"])).map((r) => r.instance.id)).toEqual(["a", "c"]);
  });

  it("主按钮：全是可更新写「更新」，一个写「安装」，多个写实例数", () => {
    expect(primaryLabel([])).toBe("安装");
    expect(primaryLabel([row("a", "updatable"), row("b", "updatable")])).toBe("更新");
    expect(primaryLabel([row("a", "compatible")])).toBe("安装");
    expect(primaryLabel([row("a", "compatible"), row("b", "updatable"), row("c", "maybe")])).toBe("安装到 3 个实例");
  });

  const plan = (dir: string, lastPlayed: number | null, kind: WorldPlan["kind"]): WorldPlan => ({ world: world(dir, lastPlayed), kind, copy: null });

  it("数据包默认勾最近游玩的、可以新装的存档，都没有游玩时刻时取第一个；没有能装的存档时报错", () => {
    expect(defaultWorlds([plan("旧", 1, "install"), plan("新", 9, "install"), plan("已装", 20, "current"), plan("从没玩", null, "install")])).toEqual(["新"]);
    expect(defaultWorlds([plan("甲", null, "install"), plan("乙", null, "install")])).toEqual(["甲"]);
    expect(() => defaultWorlds([plan("已装", 1, "current"), plan("运行中", 2, "held")])).toThrow();
  });

  it("数据包有装着旧版本的存档时，默认勾上全部这些存档", () => {
    expect(defaultWorlds([plan("旧", 1, "update"), plan("新", 9, "install"), plan("也旧", null, "update")])).toEqual(["旧", "也旧"]);
  });

  it("数据包的主按钮按存档计数：全是更新写「更新」，一个写「安装」，几个写存档数", () => {
    expect(dataPackLabel([])).toBe("安装");
    expect(dataPackLabel([plan("甲", 1, "update"), plan("乙", 1, "update")])).toBe("更新");
    expect(dataPackLabel([plan("甲", 1, "install")])).toBe("安装");
    expect(dataPackLabel([plan("甲", 1, "install"), plan("乙", 1, "update")])).toBe("安装到 2 个存档");
  });

  it("底栏合计：任一组没算出时为 null，任一组不知道大小时字节为 null", () => {
    expect(sumPlans([])).toEqual({ files: 0, bytes: 0 });
    expect(sumPlans([{ files: 2, bytes: 100 }, { files: 3, bytes: 50 }])).toEqual({ files: 5, bytes: 150 });
    expect(sumPlans([{ files: 2, bytes: 100 }, { files: 1, bytes: null }])).toEqual({ files: 3, bytes: null });
    expect(sumPlans([{ files: 2, bytes: 100 }, null])).toBeNull();
  });
});
