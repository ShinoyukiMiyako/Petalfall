// 繁体表里随名字个数换写法的条目、游戏自己的模式译名，以及按实例在忙什么拼出的禁用原因。
import { expect, it } from "vitest";
import { OVERVIEW_COPY } from "./overview-copy";
import { worldLockReasons, type WorldLockInput } from "./WorldBackupsModal";

const IDLE: WorldLockInput = { name: "櫻花生存", status: "ready", activity: null, sessionActive: false, repairTask: false, upgradeTask: false, worldTask: false, savesExport: false, autoBackup: false };

it("有新版本的 Mod 列不全时写总数", () => {
  expect(OVERVIEW_COPY.outdatedHint(["Sodium", "Iris"], 2)).toBe("Sodium、Iris 有新版本");
  expect(OVERVIEW_COPY.outdatedHint(["Sodium", "Iris", "JEI"], 8)).toBe("Sodium、Iris、JEI 等 8 個有新版本");
});

it("游戏模式用游戏的繁体译名", () => {
  expect(OVERVIEW_COPY.mode).toEqual({ survival: "生存", creative: "創造", adventure: "冒險", spectator: "旁觀者", hardcore: "極限" });
});

it("存档操作的禁用原因写明实例在忙什么", () => {
  const reason = "「櫻花生存」正在移動到其他遊戲目錄，完成後請重試";
  expect(worldLockReasons({ ...IDLE, activity: "moving" })).toEqual({ backup: reason, restore: reason });
  expect(worldLockReasons({ ...IDLE, activity: "running" })).toEqual({ backup: "遊戲結束後才能備份", restore: "遊戲結束後才能還原" });
});
