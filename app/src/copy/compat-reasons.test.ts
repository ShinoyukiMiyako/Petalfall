import { expect, it } from "vitest";
import type { CompatReasonDto } from "../ipc/mods";
import { compatReasonText } from "./compat-reasons";

it.each<[CompatReasonDto, string]>([
  [{ kind: "no_mod_loader" }, "该实例未安装 Mod 加载器"],
  [{ kind: "loader_mismatch", needed: ["fabric", "quilt"], installed: ["forge"] }, "需要 Fabric/Quilt，该实例安装的是 Forge"],
  [{ kind: "loader_mismatch", needed: ["liteloader"], installed: ["forge", "neoforge"] }, "需要 LiteLoader，该实例安装的是 Forge/NeoForge"],
  [{ kind: "game_version_mismatch", mc_version: "1.20.1" }, "不支持 MC 1.20.1"],
  [{ kind: "no_versions" }, "该工程暂无可用版本"],
  [{ kind: "loaders_unlisted" }, "平台未标注此版本支持的加载器"],
  [{ kind: "game_versions_unlisted" }, "平台未标注此版本支持的 MC 版本"],
  [{ kind: "instance_version_unknown" }, "未能识别该实例基于的 MC 版本，无法确认是否适配"],
])("落位判定的原因：$0.kind", (reason, line) => {
  expect(compatReasonText(reason)).toBe(line);
});
