// 任务文案挑句子的逻辑在繁体界面下给出的句子。
import { describe, expect, it } from "vitest";
import { moveBlockerReason, TASK_TEXT, TASK_TOAST, taskFailureReason, taskPhaseText, taskStatusLabel } from "./tasks";

describe("繁体界面的任务文案", () => {
  it("状态标签与分步名", () => {
    expect(taskStatusLabel({ kind: "world_restore", status: "running" })).toBe("還原中");
    expect(taskPhaseText({ plan: ["metadata", "downloads"], index: 1 }, "long")).toBe("第 2 步，共 2 步：下載所需檔案");
    expect(taskPhaseText({ plan: ["metadata", "downloads"], index: 1 }, "short")).toBe("下載所需檔案 · 第 2/2 步");
  });

  it("改名时换掉详情里的实例名，用英文界面写下的旧详情也认得", () => {
    expect(TASK_TEXT.renamedDetail(TASK_TEXT.installDetail("生存", 3), "生存", "創造")).toBe("到「創造」，含 3 個前置");
    expect(TASK_TEXT.renamedDetail("To “生存”, with 3 dependencies", "生存", "創造")).toBe("To “創造”, with 3 dependencies");
  });

  it("拦截原因：名字与路径多了写总数", () => {
    expect(moveBlockerReason({ kind: "has_dependents", dependents: ["甲", "乙", "丙"] })).toBe("實例「甲」「乙」等 3 個依賴此實例，請先移動或刪除這些實例");
    expect(moveBlockerReason({ kind: "links", paths: ["saves/a", "saves/b", "saves/c", "saves/d"] })).toBe(
      "實例中有符號連結或目錄連接點：saves/a、saves/b、saves/c 等 4 處。複製與刪除原始檔案時都無法處理這類連結，請先改為一般資料夾",
    );
  });

  it("失败原因与合并通知", () => {
    expect(taskFailureReason({ code: "world_backup_corrupt", message: "" })).toBe("備份檔案已損毀，無法還原");
    expect(TASK_TOAST.failedMany(2, ["甲", "乙"])).toEqual({ title: "2 個下載失敗", body: "原因各不相同" });
  });

  it("装好资源包、光影、数据包：换下旧文件时说明去向，光影没在用时不说成目前使用", () => {
    expect(TASK_TOAST.resourcePack("X", { replaced: ["old.zip"], active: true })).toEqual({ title: "已更新資源包 X", body: "此資源包已啟用。舊檔案已移至資源回收筒" });
    expect(TASK_TOAST.shader("X", "生存", { replaced: [], active: false })).toEqual({ title: "已安裝光影 X", body: "已放入「生存」，請進入遊戲後在光影清單中選擇" });
    expect(TASK_TOAST.datapack("X", "w1", { replaced: ["old.zip"], active: null })).toEqual({ title: "已更新資料包 X", body: "已放入存檔「w1」。舊檔案已移至資源回收筒" });
  });

  it("落地时目录已换、移动的跟进项与升级结果", () => {
    expect(TASK_TOAST.importedElsewhere("生存", "D:\\mc", false, true).body).toBe("該實例位於遊戲目錄 D:\\mc，目前已切換至其他目錄，未釘選到側邊欄。請切換回該目錄後啟動");
    expect(TASK_TOAST.moveFollowUps("生存", [{ kind: "play_records", reason: "甲" }, { kind: "cleanup", path: "D:\\a", reason: "乙" }])).toEqual({
      title: "「生存」已移動，有 2 項需要注意",
      body: "遊玩記錄未能隨實例移動：甲。原位置仍留有 D:\\a，未能刪除：乙",
    });
    expect(TASK_TOAST.upgraded("生存", "1.21.1", 0, 2, 1).body).toBe("已停用 2 個模組，1 個更新失敗");
  });
});
