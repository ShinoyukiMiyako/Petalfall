import { describe, expect, it } from "vitest";
import type { ClonePreviewWire, ModMigrationWire, UpgradePreviewWire } from "../ipc/clone-upgrade";
import type { IncompleteDto } from "../ipc/instances";
import { clonePreviewFromWire, upgradePreviewFromWire } from "./blockers";

const FAILED_INSTALL: IncompleteDto = {
  kind: "install",
  outcome: "failed",
  started_at: 1_700_000_000_000,
  spec: { mc_version: "1.21.1", loader: null, loader_version: null, optifine: null },
  error: { code: "network_failed", message: "连接超时" },
};

const clone = (blockers: ClonePreviewWire["blockers"]): ClonePreviewWire => ({ id: "生存", bytes: 1, files: 1, available_bytes: 2, isolated: true, blockers });

describe("复制与升级的拦截项：原因写成句子", () => {
  it("复制：先修复的原因与实例列表上的同一句，其余拦截项原样带过", () => {
    const space = { kind: "insufficient_space", needed: 2, available: 1 } as const;
    expect(clonePreviewFromWire(clone([{ kind: "not_ready", reason: { kind: "parse", message: "EOF", cause: "EOF" } }, space])).blockers).toEqual([{ kind: "not_ready", reason: "版本 JSON 损坏：EOF" }, space]);
    expect(clonePreviewFromWire(clone([{ kind: "not_ready", reason: { kind: "incomplete", incomplete: FAILED_INSTALL } }])).blockers).toEqual([{ kind: "not_ready", reason: "安装未完成：连接超时" }]);
  });

  it("升级：读不出当前装的是什么也写成句子，里面那份复制预检一并转", () => {
    const preview = {
      mods: [],
      clone: clone([{ kind: "not_ready", reason: { kind: "missing_json" } }]),
      blockers: [
        { kind: "not_ready", reason: { kind: "missing_json" } },
        { kind: "current_unknown", reason: { kind: "loader_version", loader: "Fabric" } },
        { kind: "current_unknown", reason: { kind: "game_version" } },
        { kind: "current_unknown", reason: { kind: "missing_json" } },
        { kind: "not_isolated" },
      ],
    } as unknown as UpgradePreviewWire;
    const shown = upgradePreviewFromWire(preview);
    expect(shown.clone.blockers).toEqual([{ kind: "not_ready", reason: "缺少版本 JSON" }]);
    expect(shown.blockers).toEqual([
      { kind: "not_ready", reason: "缺少版本 JSON" },
      { kind: "current_unknown", reason: "无法读取 Fabric 的版本号" },
      { kind: "current_unknown", reason: "无法识别游戏版本号" },
      { kind: "current_unknown", reason: "缺少版本 JSON" },
      { kind: "not_isolated" },
    ]);
  });

  it("升级：Mod 没查出结果的原因写成句子，查询报错的带上原因链，其余结论原样带过", () => {
    const item = (file_name: string, migration: ModMigrationWire) => ({ file_name, enabled: true, title: null, source: null, migration });
    const error = { code: "mod_platform_failed", message: "请求失败", detail: { causes: ["连接被重置"] } };
    const preview = {
      mods: [item("a.jar", { kind: "keep" }), item("b.jar", { kind: "lookup_failed", reason: { kind: "truncated" } }), item("c.jar", { kind: "lookup_failed", reason: { kind: "error", error } })],
      clone: clone([]),
      blockers: [],
    } as unknown as UpgradePreviewWire;
    expect(upgradePreviewFromWire(preview).mods).toEqual([
      { file_name: "a.jar", enabled: true, title: null, source: null, migration: { kind: "keep" } },
      { file_name: "b.jar", enabled: true, title: null, source: null, migration: { kind: "lookup_failed", reason: "平台上的版本过多，未能全部读取" } },
      { file_name: "c.jar", enabled: true, title: null, source: null, migration: { kind: "lookup_failed", reason: "请求失败：连接被重置" } },
    ]);
  });
});
