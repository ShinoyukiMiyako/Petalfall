// 繁体界面上的通知与确认对话框：引号嵌套，以及按状态挑的那几句。
import { expect, it } from "vitest";
import { APP_NAME_ZH_TW } from "../lib/app-info";
import { ACTION_ERROR, CONFIRM_COPY, gameDirSwitchReason, TOAST_COPY } from "./notices";

it("任务标题自己带直角引号时，内层换成『』", () => {
  expect(CONFIRM_COPY.cancelRepair("補齊「生存」的遊戲檔案", "生存").title).toBe("取消「補齊『生存』的遊戲檔案」？");
});

it("资源文件没补全而波及整局：后果几项用顿号并列", () => {
  expect(TOAST_COPY.assetsMissingInGame("生存", ["glyphs", "language"])).toEqual({
    title: "「生存」的部分資源檔案未下載完成",
    body: "本次遊戲可能中文顯示為方塊、介面變為英文。下次啟動前將再次補齊",
  });
});

it("启用、停用失败各一句；拼接处汉字与英文、数字之间空一格", () => {
  expect([TOAST_COPY.modsToggleFailed(2, true), TOAST_COPY.modsToggleFailed(2, false)]).toEqual(["2 個模組啟用失敗", "2 個模組停用失敗"]);
  expect(TOAST_COPY.settingChanged("生存", "Java", "Java 21").title).toBe("「生存」的 Java 已變更為 Java 21");
  expect(ACTION_ERROR.landTask("安裝 1.21")).toBe("安裝 1.21 已完成，後續設定未寫入");
});

it("全部取消的正文按新建、修复与下载挑", () => {
  const body = (creating: number, repairing: number, downloads: number) => CONFIRM_COPY.cancelAll(3, creating, repairing, downloads).body;
  expect(body(1, 2, 3)).toBe("正在建立的 1 個實例將被刪除，正在修復的 2 個實例將維持檔案不完整。");
  expect(body(1, 0, 3)).toBe("正在建立的 1 個實例將被刪除。");
  expect(body(0, 2, 3)).toBe("正在修復的 2 個實例將維持檔案不完整。");
  expect([body(0, 0, 3), body(0, 0, 0)]).toEqual(["已下載的部分將被捨棄。", "尚未完成的部分將被捨棄。"]);
});

it("关闭确认：一局不写局数，全是下载才说下载，几句直接相接", () => {
  expect(CONFIRM_COPY.closeWithSessions(1)).toBe(`遊戲將繼續執行。遊戲結束前重新開啟${APP_NAME_ZH_TW}可重新連接本次遊戲，否則不會記錄本次遊戲的遊玩時間與崩潰診斷。`);
  expect(CONFIRM_COPY.closeBody([CONFIRM_COPY.closeWithTasks(2, 2), CONFIRM_COPY.closeWithTasks(3, 1)])).toBe(
    "仍有 2 個下載未完成，關閉後將中斷。下次開啟時可重試。仍有 3 個任務未完成，關閉後將中斷。下次開啟時可重試。",
  );
});

it("切不到目录的原因：先说进行中的游戏与下载", () => {
  expect([gameDirSwitchReason(true, false), gameDirSwitchReason(false, false), gameDirSwitchReason(false, true)]).toEqual(["有遊戲正在執行，或有任務正在使用目前的遊戲目錄，結束後才能切換", "無法存取此位置，不能切換", undefined]);
});
