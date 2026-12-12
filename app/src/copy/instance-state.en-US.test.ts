import { describe, expect, it } from "vitest";
import type { BrokenReasonDto } from "../ipc/instances";
import { brokenReasonText, currentUnknownText, DELETE_INSTANCE_COPY, incompleteReason, lockReason, unrepairableReasonText } from "./instance-state";

const BAD_JSON: BrokenReasonDto = { kind: "parse", message: "version.json 不是合法的 UTF-8：invalid utf-8", cause: "invalid utf-8" };
const LOCKED: BrokenReasonDto = { kind: "unreadable", message: "文件 IO 失败: a.json：Access is denied. (os error 5)", path: "a.json", cause: "Access is denied. (os error 5)" };

describe("英文的实例状态句子", () => {
  it("版本 JSON 用不了的原因只取路径与底层原因，不带后端的中文原文", () => {
    expect(brokenReasonText({ kind: "missing_json" })).toBe("The version JSON is missing");
    expect(brokenReasonText(BAD_JSON)).toBe("The version JSON is corrupted: invalid utf-8");
    expect(brokenReasonText(LOCKED)).toBe("Couldn't read the version JSON (a.json): Access is denied. (os error 5)");
  });

  it("补全修不好的原因：没有记录的接上改名提示，读不出来的就是读盘那句", () => {
    expect(unrepairableReasonText({ kind: "no_record", rename_to: null }, BAD_JSON)).toBe("The version JSON is corrupted (invalid utf-8), and there's no record of what was installed");
    expect(unrepairableReasonText({ kind: "no_record", rename_to: "1.20.1" }, { kind: "missing_json" })).toBe(
      "The version JSON is missing, and there's no record of what was installed. The folder contains a version file named 1.20.1.json; rename the instance to 1.20.1 to have it recognized",
    );
    expect(unrepairableReasonText({ kind: "unreadable" }, LOCKED)).toBe(brokenReasonText(LOCKED));
    expect(unrepairableReasonText({ kind: "unknown_loader", source: "record", loader: "rift" }, { kind: "missing_json" })).toBe("The installation record lists an unknown loader: rift");
  });

  it("读不出当前装的是什么：加载器、游戏版本各有一句，版本 JSON 用不了的用它自己的那句", () => {
    expect(currentUnknownText({ kind: "loader_version", loader: "Fabric" })).toBe("Couldn't read the Fabric version");
    expect(currentUnknownText({ kind: "game_version" })).toBe("Couldn't identify the game version");
    expect(currentUnknownText({ kind: "missing_json" })).toBe("The version JSON is missing");
  });

  it("未完成标记读不出来时写明是哪个文件；没说是哪个文件是契约破了，抛错", () => {
    const error = { code: "marker_unreadable", message: "解析 m.json 失败" };
    expect(incompleteReason({ kind: "unknown", outcome: "unknown", error: { ...error, detail: { path: "m.json", cause: "EOF" } } })).toBe("Couldn't read the record of the unfinished installation (m.json): EOF");
    expect(() => incompleteReason({ kind: "unknown", outcome: "unknown", error })).toThrow("未完成标记读不出来，却没说是哪个文件：解析 m.json 失败");
  });

  it("有实例依赖它、删不了：点名最多两个，其余写总数，动词随个数变", () => {
    expect(DELETE_INSTANCE_COPY.blocked("1.21", ["A"])).toBe("Can't delete “1.21”: “A” depends on it. Delete that instance first.");
    expect(DELETE_INSTANCE_COPY.blocked("1.21", ["A", "B"])).toBe("Can't delete “1.21”: “A” and “B” depend on it. Delete those instances first.");
    expect(DELETE_INSTANCE_COPY.hasDependents("1.21", ["A", "B", "C"]).body).toBe("“A”, “B”, and 1 other instance depend on it. Delete those instances first");
    expect(DELETE_INSTANCE_COPY.hasDependents("1.21", ["A", "B", "C", "D"]).body).toBe("“A”, “B”, and 2 other instances depend on it. Delete those instances first");
  });

  it("依赖的实例正忙：写明是哪个操作、它在做什么", () => {
    expect(lockReason({ kind: "base_busy", base: "1.21", activity: "running" }, "repair")).toBe("Can't repair while “1.21”, which this instance depends on, is running");
    expect(lockReason({ kind: "base_busy", base: "1.21", activity: "installing" }, "modpackUpdate")).toBe("Can't update the modpack while “1.21”, which this instance depends on, is being installed");
  });
});
