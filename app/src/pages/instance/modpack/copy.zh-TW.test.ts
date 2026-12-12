// 繁体里按有无换写法的句子，以及由模型挑句子的几处；覆盖测试查不到函数产出的文字。
import { expect, it } from "vitest";
import type { ConfirmReasonDto } from "../../../state/queries/modpack";
import { modpackPlanDto, modpackVersionDto } from "../../../test/modpack-update";
import { otherLineText } from "./card-model";
import { loaderSummary, reasonLines } from "./plan-model";

const line = (gameVersions: string[], loaders: ("fabric" | "quilt")[]) => otherLineText({ ...modpackVersionDto().version, game_versions: gameVersions, loaders });

it("需要确认的理由按规则取说法，每条恰好留出一处路径", () => {
  const reasons: ConfirmReasonDto[] = (["mods_dir", "binary_header", "code_in_pack", "executable_ext"] as const).map((rule) => ({ key: rule, kind: "content", path: "a/b", rule }));
  expect(reasonLines({ reasons }).map((r) => [r.lead, r.path, r.tail])).toEqual([
    ["整合包內附的模組檔案：", "a/b", ""],
    ["整合包內附的壓縮檔或程式：", "a/b", ""],
    ["資源包或光影中含有 Java 程式：", "a/b", ""],
    ["整合包內附的執行檔：", "a/b", ""],
  ]);
});

it("其他线的版本：游戏版本与加载器知道哪样写哪样", () => {
  expect(line(["1.21.4", "1.21.5"], ["quilt", "fabric"])).toBe("此整合包另有適用於 1.21.4、1.21.5 Quilt 的版本");
  expect(line(["1.21.4"], [])).toBe("此整合包另有適用於 1.21.4 的版本");
  expect(line([], ["fabric"])).toBe("此整合包另有適用於 Fabric 的版本");
});

it("加载器的变化：不知道的那一端注明版本未知", () => {
  const fabric = { minecraft: "1.21.1", loader: "fabric" } as const;
  const plan = modpackPlanDto({ line: { from: fabric, to: fabric, change: "loader_version", loader_from: null, loader_to: "0.16.10" } });
  expect(loaderSummary(plan)).toBe("Fabric 版本未知 → Fabric 0.16.10，將隨更新自動安裝");
});
