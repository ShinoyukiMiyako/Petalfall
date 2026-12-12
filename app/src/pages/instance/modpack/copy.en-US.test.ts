// 英文的单复数、按有无换写法的句子，以及由模型挑句子的几处；覆盖测试查不到函数产出的文字。
import { describe, expect, it } from "vitest";
import type { ConfirmReasonDto } from "../../../state/queries/modpack";
import { modpackPlanDto, modpackVersionDto } from "../../../test/modpack-update";
import { otherLineText, unfinishedBody } from "./card-model";
import { MODPACK_CARD_COPY, MODPACK_CHANGES_COPY, MODPACK_PLAN_COPY, MODPACK_ROLLBACK_COPY } from "./copy";
import { loaderSummary, reasonLines, restoreLabel } from "./plan-model";

const line = (gameVersions: string[], loaders: ("fabric" | "quilt")[]) => otherLineText({ ...modpackVersionDto().version, game_versions: gameVersions, loaders });

describe("单复数", () => {
  it("1 用单数，0 与其余用复数", () => {
    expect([0, 1, 2].map((n) => MODPACK_CARD_COPY.backups("2.5 MB", n))).toEqual(["2.5 MB · 0 old versions", "2.5 MB · 1 old version", "2.5 MB · 2 old versions"]);
    expect([1, 3].map(MODPACK_CHANGES_COPY.packFiles)).toEqual(["1 file included in the modpack changed", "3 files included in the modpack changed"]);
    expect([1, 3].map(MODPACK_CHANGES_COPY.scripts)).toEqual(["1 script changed", "3 scripts changed"]);
  });

  it("变旧的 Mod 数：更新前与回滚前说同一句", () => {
    expect(MODPACK_PLAN_COPY.downgradeWarn(1)).toBe("1 mod will change to an older version. This may damage worlds, and you may not be able to join servers.");
    expect(MODPACK_ROLLBACK_COPY.modsOlder(3)).toBe("3 mods will change to older versions. This may damage worlds, and you may not be able to join servers.");
  });
});

describe("需要确认的理由", () => {
  it("整合包自带的文件按规则取说法，每条恰好留出一处路径", () => {
    const reasons: ConfirmReasonDto[] = (["mods_dir", "binary_header", "code_in_pack", "executable_ext"] as const).map((rule) => ({ key: rule, kind: "content", path: "a/b", rule }));
    expect(reasonLines({ reasons }).map((r) => [r.lead, r.path, r.tail])).toEqual([
      ["Mod file included in the modpack: ", "a/b", ""],
      ["Archive or program included in the modpack: ", "a/b", ""],
      ["Java program inside a resource pack or shader pack: ", "a/b", ""],
      ["Executable file included in the modpack: ", "a/b", ""],
    ]);
  });

  it("大量删除写出两个数", () => {
    expect(reasonLines({ reasons: [{ key: "mass", kind: "mass_delete", removed: 30, tracked: 41 }] })[0].lead).toBe("More than half of the files in the modpack record will be removed (30 of 41)");
  });
});

describe("拼接的句子", () => {
  it("其他线的版本：游戏版本与加载器知道哪样写哪样", () => {
    expect(line(["1.21.4", "1.21.5"], ["quilt", "fabric"])).toBe("This modpack also has a version for 1.21.4, 1.21.5 with Quilt");
    expect(line(["1.21.4"], [])).toBe("This modpack also has a version for 1.21.4");
    expect(line([], ["fabric"])).toBe("This modpack also has a version for Fabric");
  });

  it("加载器的变化：不知道的那一端注明版本未知", () => {
    const fabric = { minecraft: "1.21.1", loader: "fabric" } as const;
    const plan = modpackPlanDto({ line: { from: fabric, to: fabric, change: "loader_version", loader_from: null, loader_to: "0.16.10" } });
    expect(loaderSummary(plan)).toBe("Fabric (unknown version) → Fabric 0.16.10, installed automatically with the update");
  });

  it("中断的操作写出两端的版本，缺失文件的复选框名带上路径", () => {
    const version = (id: string, number: string) => ({ version_id: id, version_number: number, name: null, published_at: null });
    expect(unfinishedBody({ kind: "update", from: version("a", "6.4.1"), to: version("b", "6.5.0"), created_at: 1 })).toBe(
      "It was interrupted (6.4.1 → 6.5.0). Continue it, or revert to the version before the interruption.",
    );
    expect(restoreLabel("mods/b.jar")).toBe("Add back mods/b.jar");
  });
});
