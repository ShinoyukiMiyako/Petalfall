// 英文表里随数量、名字个数换写法的条目，以及按实例在忙什么拼出的禁用原因。
import { describe, expect, it } from "vitest";
import { EXPORT_COPY, MOVE_COPY, OVERVIEW_COPY, PAGE_COPY, WORLD_BACKUP_COPY } from "./overview-copy";
import { worldLockReasons, type WorldLockInput } from "./WorldBackupsModal";

const IDLE: WorldLockInput = { name: "Sakura", status: "ready", activity: null, sessionActive: false, repairTask: false, upgradeTask: false, worldTask: false, savesExport: false, autoBackup: true };

describe("单复数", () => {
  it("只有 1 用单数，0 与其余用复数", () => {
    expect([0, 1, 3].map(PAGE_COPY.updatesBadge)).toEqual(["0 updates", "1 update", "3 updates"]);
    expect([0, 1, 3].map(OVERVIEW_COPY.modsCount)).toEqual(["0 mods", "1 mod", "3 mods"]);
    expect(MOVE_COPY.backupsValue(0, 0)).toBe("None");
    expect(MOVE_COPY.backupsValue(1, 1024)).toBe("1 backup · 1.0 KB");
    expect(WORLD_BACKUP_COPY.modalSubtitle(2, 2048)).toBe("2 backups · 2.0 KB in total");
  });

  it("整句里的动词与代词跟着数量变", () => {
    expect(MOVE_COPY.missingInSource(1)).toBe("The original game directory is also missing 1 shared file. It will be downloaded the first time this instance is launched after the move.");
    expect(MOVE_COPY.missingInSource(4)).toBe("The original game directory is also missing 4 shared files. They will be downloaded the first time this instance is launched after the move.");
    expect(EXPORT_COPY.skipped(1)).toBe("1 file has a name that isn't safe on Windows and will be skipped");
    expect(EXPORT_COPY.skipped(2)).toBe("2 files have names that aren't safe on Windows and will be skipped");
  });
});

describe("有新版本的 Mod 提示", () => {
  it("列得全时逐个写出，列不全时写还有几个", () => {
    expect(OVERVIEW_COPY.outdatedHint(["Sodium"], 1)).toBe("Sodium has an update");
    expect(OVERVIEW_COPY.outdatedHint(["Sodium", "Iris"], 2)).toBe("Sodium and Iris have updates");
    expect(OVERVIEW_COPY.outdatedHint(["Sodium", "Iris", "JEI"], 3)).toBe("Sodium, Iris, and JEI have updates");
    expect(OVERVIEW_COPY.outdatedHint(["Sodium", "Iris", "JEI"], 8)).toBe("Sodium, Iris, JEI, and 5 more have updates");
  });
});

describe("存档操作的禁用原因", () => {
  it("写明实例在忙什么；游戏开着时说退出后才能做", () => {
    expect(worldLockReasons({ ...IDLE, activity: "renaming" }).backup).toBe("“Sakura” is being renamed. Try again when it finishes");
    expect(worldLockReasons({ ...IDLE, worldTask: true }).restore).toBe("“Sakura” is backing up or restoring a world. Try again when it finishes");
    expect(worldLockReasons({ ...IDLE, savesExport: true })).toEqual({ backup: undefined, restore: "“Sakura” is being exported as a modpack. Try again when it finishes" });
    expect(worldLockReasons({ ...IDLE, sessionActive: true })).toEqual({
      backup: "Can't back up until the game exits. A backup will be made automatically when it does",
      restore: "Can't restore until the game exits",
    });
  });
});
