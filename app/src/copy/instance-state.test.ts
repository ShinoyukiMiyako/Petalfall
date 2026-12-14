import { expect, it } from "vitest";
import { repairRefusedText } from "./instance-state";

// 与后端 CoreError::NotRepairable 的 Display 逐字相同（crates/petalfall-core 的 instance_install.rs）
it("补全、重新安装加载器被拒的整句", () => {
  expect(repairRefusedText("生存", { kind: "unrepairable", unrepairable: { kind: "no_record", rename_to: null }, broken_reason: { kind: "missing_json" } })).toBe("实例 生存 无法补全：缺少版本 JSON，且未记录原先安装的内容");
  expect(repairRefusedText("生存", { kind: "external_loader", loader: "OptiFine" })).toBe("实例 生存 无法补全：已安装 OptiFine。重新安装只支持 Fabric、Quilt、Forge、NeoForge 与单独安装的 OptiFine 正式版，该加载器将丢失");
  expect(repairRefusedText("生存", { kind: "no_loader" })).toBe("实例 生存 无法补全：未安装加载器，无需重新安装");
  expect(repairRefusedText("生存", { kind: "loader_version", loader: "Forge" })).toBe("实例 生存 无法补全：无法读取 Forge 的版本号，不能按原样重新安装");
  expect(repairRefusedText("生存", { kind: "game_version" })).toBe("实例 生存 无法补全：无法读取游戏版本号，不能按原样重新安装");
});
