// 英文界面上的通知与确认对话框：单复数、引号嵌套，以及按状态挑的那几句。
import { expect, it } from "vitest";
import { APP_NAME_EN } from "../lib/app-info";
import { ACTION_ERROR, CONFIRM_COPY, GAME_DIR_SWITCH_COPY, gameDirSwitchReason, TOAST_COPY } from "./notices";

it("数量的单复数", () => {
  expect([TOAST_COPY.modsEnabled(1), TOAST_COPY.modsEnabled(3)]).toEqual(["Enabled 1 mod", "Enabled 3 mods"]);
  expect([TOAST_COPY.modsToggleFailed(1, true), TOAST_COPY.modsToggleFailed(2, false)]).toEqual(["Couldn't enable 1 mod", "Couldn't disable 2 mods"]);
  expect([TOAST_COPY.modsAddFailed(0, 1), TOAST_COPY.modsAddFailed(1, 2)]).toEqual(["Couldn't add 1 mod", "Added 1 mod, 2 couldn't be added"]);
  expect(TOAST_COPY.instanceDeleted("Survival", 1)).toEqual({ title: "Deleted “Survival”", body: "1 world was moved to the Recycle Bin" });
  expect(TOAST_COPY.instanceDeleted("Survival", 0)).toEqual({ title: "Deleted “Survival”" });
  expect(TOAST_COPY.networkRestored(2)).toEqual({ title: "Back online", body: "2 downloads failed" });
  expect([GAME_DIR_SWITCH_COPY.emptyBody("PCL2", 1), GAME_DIR_SWITCH_COPY.emptyBody("PCL2", 0)]).toEqual(["“PCL2” has 1 version. Switching won't move any files.", "“PCL2” has 0 versions. Switching won't move any files."]);
});

it("资源文件没补全而波及整局：后果几项并列，带冠词与介词才读得通", () => {
  expect(TOAST_COPY.assetsMissingInGame("Survival", ["glyphs", "language", "sound"])).toEqual({
    title: "Some asset files for “Survival” weren't downloaded",
    body: "This session may have Chinese text shown as boxes, an English interface, and no sound. Missing files will be downloaded again before the next launch",
  });
  expect(TOAST_COPY.assetsMissingInGame("Survival", ["sound"]).body).toBe("This session may have no sound. Missing files will be downloaded again before the next launch");
});

it("任务标题自己带双引号时，放进标题里换成单引号", () => {
  expect(CONFIRM_COPY.cancelRepair("Download missing files for “Survival”", "Survival").title).toBe("Cancel “Download missing files for ‘Survival’”?");
  expect(ACTION_ERROR.landTask("Install 1.21")).toBe("Done, but follow-up settings weren't saved: Install 1.21");
});

it("全部取消的正文：新建与修复的后果优先，其次是丢弃下载", () => {
  const body = (creating: number, repairing: number, downloads: number) => CONFIRM_COPY.cancelAll(3, creating, repairing, downloads).body;
  expect(body(1, 2, 3)).toBe("1 instance being created will be deleted, and 2 instances being repaired will be left with incomplete files.");
  expect(body(2, 0, 3)).toBe("2 instances being created will be deleted.");
  expect(body(0, 1, 3)).toBe("1 instance being repaired will be left with incomplete files.");
  expect(body(0, 0, 3)).toBe("Anything downloaded so far will be discarded.");
  expect(body(0, 0, 0)).toBe("Any unfinished work will be discarded.");
  expect([CONFIRM_COPY.cancelAll(3, 0, 0, 0).title, CONFIRM_COPY.cancelAll(1, 0, 0, 0).title]).toEqual(["Cancel all 3 tasks?", "Cancel 1 task?"]);
});

it("关闭确认：一局不写局数，全是下载才说下载，几句之间空一格", () => {
  expect(CONFIRM_COPY.closeWithSessions(1)).toBe(`The game will keep running. Reopen ${APP_NAME_EN} before the game ends to reconnect to it. Otherwise, playtime and crash diagnosis for this session won't be recorded.`);
  expect(CONFIRM_COPY.closeWithSessions(2)).toBe(`2 games will keep running. Reopen ${APP_NAME_EN} before they end to reconnect to them. Otherwise, their playtime and crash diagnosis won't be recorded.`);
  expect(() => CONFIRM_COPY.closeWithSessions(0)).toThrow("局数为 0");
  expect(CONFIRM_COPY.closeWithTasks(1, 1)).toBe(`1 download hasn't finished and will be interrupted if you close now. You can retry it the next time you open ${APP_NAME_EN}.`);
  expect(CONFIRM_COPY.closeWithTasks(3, 1)).toBe(`3 tasks haven't finished and will be interrupted if you close now. You can retry them the next time you open ${APP_NAME_EN}.`);
  expect(CONFIRM_COPY.closeBody(["One.", "Two."])).toBe("One. Two.");
});

it("切不到目录的原因：先说进行中的游戏与下载", () => {
  expect(gameDirSwitchReason(true, false)).toBe("A game is running, or a task is using the current game directory. You can switch once that finishes");
  expect(gameDirSwitchReason(false, false)).toBe("This location can't be accessed, so you can't switch to it");
  expect(gameDirSwitchReason(false, true)).toBeUndefined();
});
