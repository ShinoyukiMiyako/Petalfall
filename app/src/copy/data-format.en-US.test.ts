// 英文界面上数据格式的几种说法：知道是哪一版时带上产品名，格式记录读不懂时写出原因。
import { expect, it } from "vitest";
import { APP_NAME_EN } from "../lib/app-info";
import { stampProblemText } from "./backend-reasons";
import { updateChannelLabel } from "./common";
import { DATA_FORMAT_TASK_FAILURE, dataFormatUnreadableText, dataWriterName, gameDirDataTooNewText, moveTargetDataFormatUnreadableReason, moveTargetDataTooNewReason, newerVersionToInstall } from "./data-format";

const WRITER = { written_by: "1.1.0-dev.57", written_by_channel: "dev" } as const;
const UNKNOWN_WRITER = { written_by: null, written_by_channel: null } as const;
const TOO_NEW = { path: "D:\\Games\\.minecraft", found: 2, supported: 1 };
const NAME = `${APP_NAME_EN} ${updateChannelLabel("dev")} 1.1.0-dev.57`;

it("知道是哪一版用过：写产品名、通道与版本", () => {
  expect(dataWriterName(WRITER)).toBe(NAME);
  expect(newerVersionToInstall(WRITER)).toBe(`${NAME} or later`);
  expect(gameDirDataTooNewText({ ...TOO_NEW, ...WRITER })).toBe(
    `The game directory D:\\Games\\.minecraft has been used by ${NAME}, and this version can't read the instances in it. Install ${NAME} or later, or choose a different game directory.`,
  );
  expect(moveTargetDataTooNewReason(WRITER)).toBe(`The target game directory has been used by ${NAME}, so this version can't move instances into it`);
});

it("不知道是哪一版：只说更新的版本", () => {
  expect(dataWriterName(UNKNOWN_WRITER)).toBe(`a newer version of ${APP_NAME_EN}`);
  expect(newerVersionToInstall(UNKNOWN_WRITER)).toBe("a newer version");
  expect(gameDirDataTooNewText({ ...TOO_NEW, ...UNKNOWN_WRITER })).toBe(
    `The game directory D:\\Games\\.minecraft has been used by a newer version of ${APP_NAME_EN}, and this version can't read the instances in it. Install a newer version, or choose a different game directory.`,
  );
  expect(moveTargetDataTooNewReason(UNKNOWN_WRITER)).toBe(`The target game directory has been used by a newer version of ${APP_NAME_EN}, so this version can't move instances into it`);
});

it("记号读不懂：原因填在括号里", () => {
  const reason = stampProblemText({ kind: "no_number" });
  expect(dataFormatUnreadableText({ path: "D:\\Games\\.minecraft", reason })).toBe(
    "The data format record in the game directory D:\\Games\\.minecraft can't be read (data_format is missing). The directory wasn't opened, to avoid damaging the instances in it.",
  );
  expect(moveTargetDataFormatUnreadableReason(reason)).toBe("The data format record in the target game directory can't be read (data_format is missing). Nothing will be moved there, to avoid damaging the instances in it");
  expect(DATA_FORMAT_TASK_FAILURE.data_format_unreadable).toBe("The data format record in the current game directory can't be read. The directory wasn't changed, to avoid damaging the instances in it");
});
