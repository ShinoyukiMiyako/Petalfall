import { describe, expect, it } from "vitest";
import type { BrokenReasonDto } from "../ipc/instances";
import { brokenReasonText, DELETE_INSTANCE_COPY, lockReason, unrepairableReasonText } from "./instance-state";

const BAD_JSON: BrokenReasonDto = { kind: "parse", message: "version.json 不是合法的 UTF-8：invalid utf-8", cause: "invalid utf-8" };

describe("繁体的实例状态句子", () => {
  it("版本 JSON 用不了与补全修不好的原因只取路径与底层原因，不带后端的简体原文", () => {
    expect(brokenReasonText({ kind: "unreadable", message: "文件 IO 失败: a.json：拒绝访问。 (os error 5)", path: "a.json", cause: "Access is denied. (os error 5)" })).toBe("無法讀取版本 JSON（a.json）：Access is denied. (os error 5)");
    expect(unrepairableReasonText({ kind: "no_record", rename_to: null }, BAD_JSON)).toBe("版本 JSON 已損毀（invalid utf-8），且未記錄原先安裝的內容");
    expect(unrepairableReasonText({ kind: "no_record", rename_to: "1.20.1" }, { kind: "missing_json" })).toBe(
      "缺少版本 JSON，且未記錄原先安裝的內容。資料夾中有名為 1.20.1.json 的版本檔案，將實例重新命名為 1.20.1 後即可辨識",
    );
  });

  it("有实例依赖它、删不了：点名最多两个，其余写总数", () => {
    expect(DELETE_INSTANCE_COPY.blocked("1.21", ["A", "B", "C"])).toBe("無法刪除「1.21」：實例「A」「B」等 3 個依賴它。請先刪除依賴它的實例。");
  });

  it("依赖的实例正忙：写明它在做什么", () => {
    expect(lockReason({ kind: "base_busy", base: "1.21", activity: "running" }, "repair")).toBe("它依賴的實例「1.21」正在執行，結束後才能補齊檔案");
  });
});
