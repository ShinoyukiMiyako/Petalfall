// 损坏实例上导出、移动与进入存档被挡住的原因：点修复有没有用决定说法，修不好的不承诺「修复后才能……」。
import { describe, expect, it } from "vitest";
import { instanceFromDto, type InstanceSummary } from "../../domain/adapt";
import { locksOf } from "../../domain/instance-locks";
import type { InstanceDto } from "../../ipc/instances";
import { instanceDto, unreadableJson } from "../../test/launcher";
import { addLoaderReason } from "./AddLoaderModal";
import { addLoaderLockReason, brokenBlockReason, exportReason, moveReason, publishReason, repairReason, upgradeEntryReason, upgradeReason } from "./ops";

const idle = { pins: [] as string[], busyTaskInstanceIds: new Set<string>() };
const LOST = "缺少版本 JSON，且未记录原先安装的内容";
const REIMPORT = "整合包导入未完成，补全无法补回缺失的 Mod 与配置。请删除此实例后重新导入。";
const MODPACK_PENDING: InstanceDto["incomplete"] = { kind: "modpack", outcome: "pending", started_at: 1_700_000_000_000, spec: null, error: null };
const INSTALL_PENDING: InstanceDto["incomplete"] = {
  kind: "install",
  outcome: "pending",
  started_at: 1_700_000_000_000,
  spec: { mc_version: "1.21.1", loader: "fabric", loader_version: "0.16.10", optifine: null },
  error: null,
};
const UNREADABLE = "无法读取版本 JSON：文件 IO 失败: D:\\Games\\.minecraft\\versions\\生存\\生存.json：另一个程序正在使用此文件，进程无法访问。 (os error 32)";
const LOCKED = unreadableJson("D:\\Games\\.minecraft\\versions\\生存\\生存.json", "另一个程序正在使用此文件，进程无法访问。 (os error 32)");
const RENAMABLE = `${LOST}。目录中有名为 1.20.1-NeoForge.json 的版本文件，将实例重命名为 1.20.1-NeoForge 后即可识别`;

const of = (over: Partial<InstanceDto>): InstanceSummary => instanceFromDto(instanceDto("生存", over), idle);
const lost = () => of({ status: "broken", broken_reason: { kind: "missing_json" }, unrepairable: { kind: "no_record", rename_to: null }, mc_version: null });
// 读不出来的带着记下安装内容的安装标记：有记录也修不好
const unreadable = () =>
  of({ status: "broken", broken_reason: LOCKED, unrepairable: { kind: "unreadable" }, incomplete: INSTALL_PENDING, mc_version: null });
const renamable = () =>
  of({ status: "broken", broken_reason: { kind: "missing_json" }, unrepairable: { kind: "no_record", rename_to: "1.20.1-NeoForge" }, mc_version: null });
const reasons = (inst: InstanceSummary) => ({
  enter: brokenBlockReason(inst, "实例需要先修复"),
  export: exportReason(inst, null),
  move: moveReason(inst, locksOf(inst, false)),
});

describe("损坏实例被挡住的原因", () => {
  it("补全修得好的照旧说修复后才能做", () => {
    expect(reasons(of({ status: "broken", broken_reason: { kind: "missing_json" } }))).toEqual({
      enter: "实例需要先修复",
      export: "实例文件不完整，修复后才能导出",
      move: "实例文件不完整，修复后才能移动",
    });
  });

  it("后端说补全修不好的不承诺修复，写明后端给的原因", () => {
    const line = `实例文件不完整，无法通过补全修复：${LOST}`;
    expect(reasons(lost())).toEqual({ enter: line, export: line, move: line });
  });

  it("原因已带句末标点或后面跟着一句提示：原样接在末尾，不改写也不补句号", () => {
    expect(reasons(renamable()).enter).toBe(`实例文件不完整，无法通过补全修复：${RENAMABLE}`);
    // 句末标点随机取一种（含没有）：有没有都照原文，不多也不少
    const tail = ["", "。", ".", "！", "?"][Math.floor(Math.random() * 5)];
    const reason = `Version JSON is missing ${Math.floor(Math.random() * 1000)}${tail}`;
    expect(reasons({ ...lost(), unrepairableReason: reason }).export).toBe(`实例文件不完整，无法通过补全修复：${reason}`);
  });

  it("无法读取版本 JSON的不说文件不完整：直接用后端原因，不冠「补全修不好」的前缀", () => {
    expect(reasons(unreadable())).toEqual({ enter: UNREADABLE, export: UNREADABLE, move: UNREADABLE });
  });

  it("带改名目标的照旧冠上前缀，后面是后端原因连同改名提示", () => {
    const line = `实例文件不完整，无法通过补全修复：${RENAMABLE}`;
    expect(reasons(renamable())).toEqual({ enter: line, export: line, move: line });
  });

  it("整合包没导入完的指向重新导入；后端同时报了原因也先说重新导入，与页面上给的入口一致", () => {
    expect(reasons(of({ incomplete: MODPACK_PENDING }))).toEqual({ enter: REIMPORT, export: REIMPORT, move: REIMPORT });
    const both = of({ status: "broken", broken_reason: { kind: "missing_json" }, unrepairable: { kind: "no_record", rename_to: null }, incomplete: MODPACK_PENDING });
    expect(reasons(both)).toEqual({ enter: REIMPORT, export: REIMPORT, move: REIMPORT });
  });

  it("补全按钮的原因：整合包没导入完、后端也给了它的那句原因时，同样先说前端的重新导入说明", () => {
    const pack = of({ status: "broken", broken_reason: { kind: "missing_json" }, unrepairable: { kind: "modpack" }, incomplete: MODPACK_PENDING, mc_version: null });
    expect(repairReason(pack, locksOf(pack, false))).toBe(REIMPORT);
    // 版本 JSON 还在、后端没报原因的同一种情况：说的是同一句
    const intact = of({ incomplete: MODPACK_PENDING });
    expect(repairReason(intact, locksOf(intact, false))).toBe(REIMPORT);
    expect(repairReason(lost(), locksOf(lost(), false))).toBe(LOST);
    const repairable = of({ status: "broken", broken_reason: { kind: "missing_json" } });
    expect(repairReason(repairable, locksOf(repairable, false))).toBeUndefined();
  });

  it("同一实例的补全原因与被挡住的原因取自同一判定：修不好的那句一字不差，只按出路决定冠不冠前缀", () => {
    const cases: [string, InstanceSummary, { repair: string | undefined; blocked: string }][] = [
      ["修得好", of({ status: "broken", broken_reason: { kind: "missing_json" } }), { repair: undefined, blocked: "实例需要先修复" }],
      // 后端那句与前端的重新导入说明措辞不同：两边都得是前端那句，任何一边自己另判先后都会在这里分叉
      [
        "整合包没导入完、后端也报了原因",
        of({ status: "broken", broken_reason: { kind: "missing_json" }, unrepairable: { kind: "modpack" }, incomplete: MODPACK_PENDING, mc_version: null }),
        { repair: REIMPORT, blocked: REIMPORT },
      ],
      ["读不出来", unreadable(), { repair: UNREADABLE, blocked: UNREADABLE }],
      ["带改名目标", renamable(), { repair: RENAMABLE, blocked: `实例文件不完整，无法通过补全修复：${RENAMABLE}` }],
      ["没有记录", lost(), { repair: LOST, blocked: `实例文件不完整，无法通过补全修复：${LOST}` }],
    ];
    for (const [name, inst, expected] of cases) {
      expect({ name, repair: repairReason(inst, locksOf(inst, false)), blocked: brokenBlockReason(inst, "实例需要先修复") }).toEqual({ name, ...expected });
    }
  });

  it("没坏的实例导出、发布与移动照常可用", () => {
    const ready = of({});
    expect(exportReason(ready, null)).toBeUndefined();
    expect(publishReason(ready, null)).toBeUndefined();
    expect(moveReason(ready, locksOf(ready, false))).toBeUndefined();
  });

  it("发布为服务器整合包的不可用原因：占位、工作锁与损坏实例", () => {
    const ready = of({});
    expect(publishReason({ ...ready, placeholder: true }, null)).toBe("新建的实例尚未安装完成，完成后才能发布");
    expect(publishReason(ready, "installing")).toBe("安装任务正在写入此实例的文件夹，完成后才能发布");
    expect(publishReason(ready, "renaming")).toBe("正在重命名此实例，完成后才能发布");
    expect(publishReason(of({ status: "broken", broken_reason: { kind: "missing_json" } }), null)).toBe("实例文件不完整，修复后才能发布");
    expect(publishReason(lost(), null)).toBe(`实例文件不完整，无法通过补全修复：${LOST}`);
  });

  it("安装加载器的不可用原因：挡它的与升级相同，说的是安装加载器而不是升级", () => {
    const ready = of({});
    const reason = (inst: InstanceSummary, busy = false) => addLoaderLockReason(inst, locksOf(inst, busy));
    expect(reason(ready)).toBeUndefined();
    expect(reason(ready, true)).toBe("游戏正在运行，结束后才能安装加载器");
    expect(upgradeReason(ready, locksOf(ready, true))).toBe("游戏正在运行，结束后才能升级");
    expect(reason({ ...ready, status: "installing" })).toBe("安装任务正在写入此实例的文件夹，完成后才能安装加载器");
    expect(reason({ ...ready, activity: "backing_up" })).toBe("正在处理此实例的存档，完成后才能安装加载器");
    expect(reason({ ...ready, activity: "moving" })).toBe("实例正在移动到其他游戏目录，完成后才能安装加载器");
    expect(reason({ ...ready, usedBy: "整合包" })).toBe("实例「整合包」正在使用它，结束后才能安装加载器");
    expect(reason({ ...ready, placeholder: true })).toBe("新建的实例尚未安装完成，完成后才能安装加载器");
    expect(reason(of({ status: "broken", broken_reason: { kind: "missing_json" } }))).toBe("实例文件不完整，修复后才能安装加载器");
  });

  it("装着 OptiFine 或 LiteLoader：升级与安装加载器的入口不等预检直接禁用，原因与预检的拦截项同一句；实例被锁时先说锁", () => {
    const optifine = of({ loaders: [{ kind: "optifine", version: "1.20.1_HD_U_I6" }] });
    const forgeOptifine = of({ loaders: [{ kind: "forge", version: "47.2.0" }, { kind: "optifine", version: "1.20.1_HD_U_I6" }] });
    const liteloader = of({ mc_version: "1.12.2", loaders: [{ kind: "liteloader", version: "1.12.2" }] });
    expect(upgradeEntryReason(optifine, undefined)).toBe("已安装 OptiFine，升级只支持 Fabric、Quilt、Forge 与 NeoForge");
    expect(upgradeEntryReason(forgeOptifine, undefined)).toBe("已安装 OptiFine，升级只支持 Fabric、Quilt、Forge 与 NeoForge");
    expect(upgradeEntryReason(liteloader, undefined)).toBe("已安装 LiteLoader，升级只支持 Fabric、Quilt、Forge 与 NeoForge");
    expect(addLoaderReason(optifine, undefined)).toBe("已安装 OptiFine，无法再安装其他加载器");
    expect(addLoaderReason(liteloader, undefined)).toBe("已安装 LiteLoader，无法再安装其他加载器");
    expect(upgradeEntryReason(optifine, "游戏正在运行，结束后才能升级")).toBe("游戏正在运行，结束后才能升级");
    expect(addLoaderReason(optifine, "游戏正在运行，结束后才能安装加载器")).toBe("游戏正在运行，结束后才能安装加载器");
    // 没装这两样的照旧：升级入口不挡，原版读不出游戏版本时才挡安装加载器
    expect(upgradeEntryReason(of({}), undefined)).toBeUndefined();
    expect(addLoaderReason(of({ loaders: [] }), undefined)).toBeUndefined();
    expect(addLoaderReason(of({ loaders: [], mc_version: null }), undefined)).toBe("无法识别此实例的游戏版本");
  });
});
