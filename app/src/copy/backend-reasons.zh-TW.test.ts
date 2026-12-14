import { describe, expect, it } from "vitest";
import { APP_NAME_ZH_TW } from "../lib/app-info";
import { failureReasonText, foreignBrokenReasonText, foreignInvalidErrorText, foreignUnsupportedErrorText, ignoredReasonText, moveFollowUpReasonText, publishStageText, rollbackBlockText, stampProblemText, versionsTruncatedText } from "./backend-reasons";

const IO = { kind: "io", path: "D:\\mc", error: "存取被拒。 (os error 5)" } as const;

describe("后端原因的繁体说法", () => {
  it("从其他启动器导入的几种原因", () => {
    expect(ignoredReasonText({ kind: "max_memory_only" })).toBe(`${APP_NAME_ZH_TW}只設定最大記憶體`);
    expect(foreignInvalidErrorText("D:\\a.json", { kind: "launch_settings", fault: "syntax", line: 2, column: 7 })).toBe("無法解析 D:\\a.json：實例的啟動設定無效（JSON 格式無效（第 2 行第 7 欄））");
    expect(foreignUnsupportedErrorText("D:\\a", { kind: "several_loaders", names: ["Fabric Loader", "Forge"] })).toBe("無法匯入 D:\\a：實例同時使用了多個載入器：Fabric Loader、Forge");
    expect(foreignBrokenReasonText({ kind: "foreign_unsupported", dir: "D:\\a", reason: { kind: "several_loaders", names: ["Fabric Loader", "Forge"] } })).toBe("實例同時使用了多個載入器：Fabric Loader、Forge");
  });

  it("变更历史不可回滚的原因与升级预检的截断", () => {
    expect(rollbackBlockText({ kind: "superseded", file_name: "lib-1.1.jar" })).toBe("lib-1.1.jar 之後又更新過，請先回復之後的那次更新");
    expect(rollbackBlockText({ kind: "backup_missing", backup: "lib-1.0.jar.old" })).toBe("備份檔案 lib-1.0.jar.old 已不在 mods 資料夾中");
    expect(versionsTruncatedText()).toBe("平台上的版本過多，未能全部讀取");
  });

  it("游玩记录与崩溃报告读不懂、格式版本不认识", () => {
    expect(failureReasonText({ kind: "crash_report", path: "D:\\c.json", error: "EOF" })).toBe("無法解析 D:\\c.json 中的崩潰報告：EOF");
    expect(failureReasonText({ kind: "other", text: "实例目录不存在" })).toBe(`讀取或處理失敗，詳細原因請見${APP_NAME_ZH_TW}的記錄檔`);
    expect(failureReasonText({ kind: "record_format", path: "D:\\p.json", record: "play_records", found: 9, supported: [1, 2] })).toBe(
      `D:\\p.json 中的遊玩記錄使用格式版本 9，此版本的${APP_NAME_ZH_TW}只支援 1 與 2`,
    );
  });

  it("移动没跟过去的原因、格式记录与发布进度", () => {
    expect(moveFollowUpReasonText({ kind: "instance_unreachable", cause: IO })).toBe("無法存取目標中的實例（無法讀寫 D:\\mc：存取被拒。 (os error 5)），已保留原始檔案");
    expect(stampProblemText({ kind: "not_object", found: "null" })).toBe("不是 JSON 物件，而是 null");
    expect(stampProblemText({ kind: "not_integer", found: "string" })).toBe("data_format 是字串，不是整數");
    expect(publishStageText({ kind: "query_modrinth", count: 5 })).toBe("向 Modrinth 查詢 5 個模組");
  });
});
