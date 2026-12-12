// 繁体界面上数据格式的几种说法：知道与不知道是哪一版，后端给的简体原因不写出来。
import { expect, it } from "vitest";
import { APP_NAME_ZH_TW } from "../lib/app-info";
import { updateChannelLabel } from "./common";
import { dataFormatUnreadableText, dataWriterName, gameDirDataTooNewText, moveTargetDataTooNewReason, newerVersionToInstall } from "./data-format";

const WRITER = { written_by: "1.1.0-dev.57", written_by_channel: "dev" } as const;
const UNKNOWN_WRITER = { written_by: null, written_by_channel: null } as const;
const NAME = `${updateChannelLabel("dev")} 1.1.0-dev.57`;

it("知道与不知道是哪一版用过", () => {
  expect(gameDirDataTooNewText({ path: "D:\\Games\\.minecraft", found: 2, supported: 1, ...WRITER })).toBe(
    `遊戲目錄 D:\\Games\\.minecraft 曾由${NAME} 使用，此版本無法讀取該目錄中的實例。請安裝${NAME} 或更新的版本，或更換遊戲目錄。`,
  );
  expect(newerVersionToInstall(WRITER)).toBe(`${NAME} 或更新的版本`);
  expect(dataWriterName(UNKNOWN_WRITER)).toBe(`較新版本的${APP_NAME_ZH_TW}`);
  expect(moveTargetDataTooNewReason(UNKNOWN_WRITER)).toBe(`目標遊戲目錄曾由較新版本的${APP_NAME_ZH_TW}使用，此版本無法移入`);
});

it("记号读不懂：不写出后端的简体原因", () => {
  expect(dataFormatUnreadableText({ path: "D:\\Games\\.minecraft", reason: "缺 data_format" })).toBe("無法解析遊戲目錄 D:\\Games\\.minecraft 中的資料格式記錄。為避免損壞目錄中的實例，這次沒有開啟該目錄。");
});
